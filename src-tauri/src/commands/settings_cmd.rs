use crate::commands::{lyrics_api_cmd, tray_cmd};
use crate::settings::media_cache;
use crate::settings::store::{self, AppSettings, SettingsLoadResult};
use crate::startup;
use crate::state::AppState;
use neri_common::error::{AppError, AppResult};
use neri_platform::api::bilibili::client::{
    bili_quality_key, is_lossless_stream, BiliAudioStream, BiliClient, BiliVideoInfo,
};
use neri_platform::api::netease::client::NeteasePlaybackUnavailableReason;
use neri_platform::api::network::{parse_doh_endpoint, NetworkRoute, ProxyEndpoint};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};

/// 平台连通性探针
///
/// 语义只测传输层：收到任何 HTTP 响应（哪怕 401/业务错误码）都算连通，
/// 只有连接建立失败才算不通。此前探针调的是「取某个具体视频的播放地址」，
/// 视频下架/缺 cid/地区限制这类业务失败全被误报成「不能连通」。
/// 走与真实请求相同的 FallbackHttp，代理兜底的可达性也如实反映。
#[tauri::command]
pub async fn probe_platform_connectivity(
    state: State<'_, AppState>,
    platform: String,
) -> AppResult<bool> {
    // 轻量端点：不依赖特定内容存在、未登录也有响应
    let url = match platform.as_str() {
        "netease" => "https://music.163.com/api/pub/search/keyword/get",
        "bilibili" => "https://api.bilibili.com/x/web-interface/nav",
        "youtube" => "https://www.youtube.com/generate_204",
        other => {
            return Err(AppError::Api(format!("unknown probe platform: {other}")));
        }
    };
    let transport = state.transport("probe");
    match transport.send(|client| client.get(url)).await {
        Ok(_response) => Ok(true),
        Err(error) => {
            log::warn!(target: "probe", "{platform} unreachable: {error}");
            Ok(false)
        }
    }
}

#[tauri::command]
pub async fn get_settings(app: AppHandle) -> AppResult<SettingsLoadResult> {
    let loaded = store::load_settings(&app)?;
    apply_runtime_settings(&app, &loaded.settings);
    Ok(loaded)
}

#[tauri::command]
pub fn ui_scale_supported() -> bool {
    #[cfg(target_os = "macos")]
    {
        objc2::available!(macos = 11.0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// macOS：前端告知自绘顶栏的实际高度（pt，随界面缩放变化），原生红绿灯据此垂直居中；
/// 其他平台没有原生红绿灯，调用无副作用
#[tauri::command]
pub fn align_traffic_lights(app: AppHandle, titlebar_height: f64) {
    crate::macos_traffic_lights::set_titlebar_height(titlebar_height);
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if let Some((x, _)) = crate::macos_traffic_lights::configured_position(&app) {
        crate::macos_traffic_lights::apply(&window, x);
    }
}

#[tauri::command]
pub async fn save_settings(app: AppHandle, mut settings: AppSettings) -> AppResult<AppSettings> {
    let (saved, previous_cache_limit) = {
        let _write = media_cache::settings_write_lock();
        // 读不出原设置时不保存，否则自定义的缓存位置会被默认值盖掉
        let previous = store::load_settings(&app)?.settings;
        // 缓存位置要连同旧缓存一起搬，只能经 set_media_cache_dir 修改；前端快照可能是旧值
        settings.media_cache_dir = previous.media_cache_dir;
        (
            store::save_settings(&app, settings)?,
            previous.max_cache_size,
        )
    };
    apply_runtime_settings(&app, &saved);
    // 调小缓存上限后立刻按新上限裁剪，而不是等下一首下载完成
    if saved.max_cache_size < previous_cache_limit {
        let app = app.clone();
        let limit = saved.max_cache_size;
        tauri::async_runtime::spawn_blocking(move || {
            super::player_cmd::prune_media_caches(&app, limit)
        });
    }
    Ok(saved)
}

/// 把需要后端立即生效的设置推到各子系统
pub fn apply_runtime_settings(app: &AppHandle, settings: &AppSettings) {
    crate::app_icon::apply(app, &settings.app_icon);
    media_cache::set_custom_root(&settings.media_cache_dir);
    lyrics_api_cmd::apply(app, settings);
    neri_platform::api::youtube::set_locale_preferences(
        settings.internationalization_enabled,
        &settings.locale,
    );
    neri_platform::api::youtube::set_content_preferences(
        neri_platform::api::youtube::content::ContentPreferences {
            language: settings.youtube_content_language.clone(),
            country: settings.youtube_content_country.clone(),
            hide_explicit: settings.youtube_hide_explicit,
            hide_music_videos: settings.youtube_hide_music_videos,
        },
    );
}

const BACKGROUND_DIR: &str = "background";
const MAX_BACKGROUND_BYTES: u64 = 64 * 1024 * 1024;
const BACKGROUND_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif"];

fn background_dir(app: &AppHandle) -> AppResult<std::path::PathBuf> {
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|error| AppError::Other(error.to_string()))?
        .join(BACKGROUND_DIR))
}

/// 自定义背景复制进应用数据目录再使用：对话框只给原文件本次运行的访问权，
/// 资源作用域外（例如其他盘符）或之后被移动的原图，重启后都会显示不出来。
/// 已在受管目录里的路径原样返回，前端可在启动时对旧设置重复调用。
#[tauri::command]
pub async fn import_background_image(app: AppHandle, source: String) -> AppResult<String> {
    let dir = background_dir(&app)?;
    let source = std::path::PathBuf::from(source.trim());
    tauri::async_runtime::spawn_blocking(move || copy_background_into(&dir, &source))
        .await
        .map_err(|error| AppError::Other(error.to_string()))?
}

fn copy_background_into(dir: &std::path::Path, source: &std::path::Path) -> AppResult<String> {
    if source.parent() == Some(dir) && source.is_file() {
        return Ok(source.to_string_lossy().into_owned());
    }
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .filter(|value| BACKGROUND_EXTENSIONS.contains(&value.as_str()))
        .ok_or_else(|| AppError::Other("unsupported background image type".into()))?;
    let metadata = std::fs::metadata(source)?;
    if !metadata.is_file() || metadata.len() > MAX_BACKGROUND_BYTES {
        return Err(AppError::Other(
            "background image is missing or too large".into(),
        ));
    }
    std::fs::create_dir_all(dir)?;
    let destination = dir.join(format!(
        "background-{}.{extension}",
        chrono::Utc::now().timestamp_millis()
    ));
    std::fs::copy(source, &destination)?;
    remove_backgrounds_except(dir, Some(&destination));
    Ok(destination.to_string_lossy().into_owned())
}

fn remove_backgrounds_except(dir: &std::path::Path, keep: Option<&std::path::Path>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if Some(path.as_path()) == keep || !path.is_file() {
            continue;
        }
        if let Err(error) = std::fs::remove_file(&path) {
            log::warn!(target: "settings", "删除旧背景图失败 {}: {error}", path.display());
        }
    }
}

/// 清除自定义背景时一并删除受管目录里的副本
#[tauri::command]
pub async fn clear_background_images(app: AppHandle) -> AppResult<()> {
    let dir = background_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || remove_backgrounds_except(&dir, None))
        .await
        .map_err(|error| AppError::Other(error.to_string()))
}

#[tauri::command]
pub async fn get_app_data_dir(app: tauri::AppHandle) -> AppResult<String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| AppError::Other(e.to_string()))?;
    Ok(dir.to_string_lossy().to_string())
}

#[tauri::command]
pub async fn get_log_dir() -> AppResult<String> {
    Ok(crate::logging::log_dir().to_string_lossy().to_string())
}

/// 获取网易云歌曲播放 URL
#[derive(Serialize)]
pub struct SongUrlResult {
    pub url: Option<String>,
    pub bitrate: u64,
    pub format: String,
    pub expected_content_length: Option<u64>,
    pub is_preview: bool,
    pub unavailable_reason: Option<NeteasePlaybackUnavailableReason>,
    pub level: Option<String>,
    pub expected_content_md5: Option<String>,
    pub duration_ms: Option<u64>,
    pub song_id: Option<u64>,
}

#[tauri::command]
pub async fn get_netease_song_url(
    song_id: u64,
    quality: String,
    request_generation: Option<u64>,
    state: State<'_, AppState>,
) -> AppResult<SongUrlResult> {
    // 快速切歌时，过期请求直接中止，释放连接池
    if let Some(gen) = request_generation {
        if state
            .playback_generation
            .load(std::sync::atomic::Ordering::Acquire)
            > gen
        {
            return Err(AppError::Audio("Playback request superseded".into()));
        }
    }
    let client = state.netease();
    let result = client.get_song_url(song_id, &quality).await?;
    Ok(SongUrlResult {
        url: result.url,
        bitrate: result.br,
        format: result.r#type,
        expected_content_length: (result.size > 0).then_some(result.size),
        is_preview: result.is_preview,
        unavailable_reason: result.unavailable_reason,
        level: result.level,
        expected_content_md5: result.content_md5,
        duration_ms: result.duration_ms,
        song_id: result.song_id,
    })
}

#[tauri::command]
pub async fn get_qq_song_url(
    song_mid: String,
    quality: String,
    request_generation: Option<u64>,
    state: State<'_, AppState>,
) -> AppResult<SongUrlResult> {
    if let Some(gen) = request_generation {
        if state
            .playback_generation
            .load(std::sync::atomic::Ordering::Acquire)
            > gen
        {
            return Err(AppError::Audio("Playback request superseded".into()));
        }
    }
    let client = state.qq();
    let result = client.get_song_url(&song_mid, &quality).await?;
    Ok(SongUrlResult {
        url: result.url,
        bitrate: result.bitrate,
        format: result.format,
        expected_content_length: None,
        is_preview: false,
        unavailable_reason: None,
        level: None,
        expected_content_md5: None,
        duration_ms: None,
        song_id: None,
    })
}

/// 获取B站音频流 URL
#[derive(Serialize)]
pub struct BiliAudioResult {
    pub bvid: String,
    pub cid: u64,
    pub url: String,
    pub bandwidth: u64,
    pub codecs: String,
    pub candidates: Vec<BiliAudioCandidate>,
    pub quality_key: String,
    pub mime_type: String,
    /// 实际分 P 的时长（view 给出），社区跳过片段用它核对视频版本
    pub duration_ms: Option<u64>,
    /// 视频只有一个分 P：没写明分 P 的歌放的一定是它
    pub single_part: bool,
}

#[derive(Serialize)]
pub struct BiliAudioCandidate {
    pub url: String,
    pub bandwidth: u64,
    pub codecs: String,
    pub quality_key: String,
    pub mime_type: String,
}

const LEGACY_BILI_ID_MULTIPLIER: u64 = 10_000;
const BILI_PART_MISMATCH: &str = "Requested Bilibili part does not belong to this video";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LegacyBiliSongId {
    avid: u64,
    page: u64,
}

/// 缺 cid 时判断分 P 要用到的歌曲信息（对齐 Android resolveBiliSong）
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BiliSongHints {
    /// 歌名：用来确认 avid 指向的就是这首歌，并按分 P 名挑分 P；缺省时沿用首 P
    title: Option<String>,
    /// 没有 audioId 的 Android 旧版歌曲，id 可能是 avid * 10000 + 分 P 号
    legacy_id: bool,
}

impl BiliSongHints {
    fn names(&self, text: &str) -> bool {
        self.title
            .as_deref()
            .map(str::trim)
            .is_some_and(|title| !title.is_empty() && text.trim() == title)
    }
}

/// 解析只依赖 view 接口，抽成 trait 才能脱离网络验证各条回退分支
pub(crate) trait BiliVideoLookup {
    async fn video_by_bvid(&self, bvid: &str) -> AppResult<BiliVideoInfo>;
    async fn video_by_avid(&self, avid: u64) -> AppResult<BiliVideoInfo>;
}

impl BiliVideoLookup for BiliClient {
    async fn video_by_bvid(&self, bvid: &str) -> AppResult<BiliVideoInfo> {
        self.get_video_info(bvid).await
    }

    async fn video_by_avid(&self, avid: u64) -> AppResult<BiliVideoInfo> {
        self.get_video_info_by_avid(avid).await
    }
}

/// 记下解析途中取到的 view：解析完按实际分 P 取时长，不必再请求一次
struct RecordedViews<'a, L> {
    lookup: &'a L,
    seen: parking_lot::Mutex<Vec<BiliVideoInfo>>,
}

impl<'a, L: BiliVideoLookup> RecordedViews<'a, L> {
    fn new(lookup: &'a L) -> Self {
        Self {
            lookup,
            seen: parking_lot::Mutex::new(Vec::new()),
        }
    }

    fn record(&self, info: AppResult<BiliVideoInfo>) -> AppResult<BiliVideoInfo> {
        if let Ok(info) = &info {
            self.seen.lock().push(info.clone());
        }
        info
    }

    fn has_single_part(&self, bvid: &str) -> bool {
        self.seen
            .lock()
            .iter()
            .any(|info| info.bvid == bvid && info.pages.len() == 1)
    }

    fn page_duration_ms(&self, bvid: &str, cid: u64) -> Option<u64> {
        self.seen
            .lock()
            .iter()
            .filter(|info| info.bvid == bvid)
            .flat_map(|info| &info.pages)
            .find(|page| page.cid == cid)
            .map(|page| page.duration.saturating_mul(1000))
            .filter(|duration| *duration > 0)
    }
}

impl<L: BiliVideoLookup> BiliVideoLookup for RecordedViews<'_, L> {
    async fn video_by_bvid(&self, bvid: &str) -> AppResult<BiliVideoInfo> {
        self.record(self.lookup.video_by_bvid(bvid).await)
    }

    async fn video_by_avid(&self, avid: u64) -> AppResult<BiliVideoInfo> {
        self.record(self.lookup.video_by_avid(avid).await)
    }
}

/// `bvid` 在 avid 路径下是歌曲里存的 BV，只用于和 view 并行预取 playurl，解析仍以 avid 为准
#[tauri::command]
pub async fn get_bili_audio_url(
    bvid: String,
    avid: Option<u64>,
    cid: Option<u64>,
    quality: Option<String>,
    request_generation: Option<u64>,
    hints: Option<BiliSongHints>,
    state: State<'_, AppState>,
) -> AppResult<BiliAudioResult> {
    if let Some(gen) = request_generation {
        if state
            .playback_generation
            .load(std::sync::atomic::Ordering::Acquire)
            > gen
        {
            return Err(AppError::Audio("Playback request superseded".into()));
        }
    }
    let client = state.bilibili();
    let hints = hints.unwrap_or_default();
    let stored = stored_bili_playback_ids(&bvid, cid);
    let client_ref = &client;
    let views = RecordedViews::new(&client);
    let resolution = resolve_with_speculative_playurl(
        stored,
        async {
            // 视频信息取不到时带固定前缀，前端据此提示「暂时无法获取视频音频信息」（对齐 Android）
            resolve_bili_playback_target(&views, bvid, avid, cid, &hints)
                .await
                .map_err(|error| AppError::Api(format!("{BILI_VIDEO_INFO_UNAVAILABLE}: {error}")))
        },
        move |bvid, cid| async move { client_ref.get_audio_url(&bvid, cid).await },
    );
    // 切歌后旧请求连同预取一起丢弃，不再占着连接等它返回
    let ((real_bvid, real_cid), streams) = await_current_playback_resolution(
        resolution,
        request_generation,
        &state.playback_generation,
    )
    .await?;

    let best = select_bili_audio_stream(streams.clone(), quality.as_deref())
        .ok_or_else(|| AppError::Api("No audio stream found".into()))?;
    let mut fallback_streams = vec![best.clone()];
    fallback_streams.extend(streams.into_iter().filter(|stream| stream.url != best.url));
    let candidates = build_bili_audio_candidates(&fallback_streams);
    let quality_key = bili_quality_key(&best).to_string();
    let duration_ms = views.page_duration_ms(&real_bvid, real_cid);
    let single_part = views.has_single_part(&real_bvid);
    Ok(BiliAudioResult {
        bvid: real_bvid,
        cid: real_cid,
        url: best.url,
        bandwidth: best.bandwidth,
        codecs: best.codecs,
        candidates,
        quality_key,
        mime_type: best.mime_type,
        duration_ms,
        single_part,
    })
}

const BILI_VIDEO_INFO_UNAVAILABLE: &str = "Bilibili video info unavailable";

/// 歌曲里同时存着合法的 bvid 和 cid 时，解析前就能确定要请求的分 P
fn stored_bili_playback_ids(bvid: &str, cid: Option<u64>) -> Option<(String, u64)> {
    let bvid = bvid.trim();
    let cid = cid.filter(|cid| *cid > 0)?;
    let valid = bvid.len() == 12
        && bvid.starts_with("BV")
        && bvid.chars().all(|c| c.is_ascii_alphanumeric());
    valid.then(|| (bvid.to_string(), cid))
}

/// 已存 bvid 和 cid 时 playurl 与 view 同时发出，省掉起播时一次串行往返（对齐 Android）。
/// 以 view 为准：解析到别的视频或分 P 时丢弃预取重新请求；view 失败时预取随之 drop，不等它返回
async fn resolve_with_speculative_playurl<T, Fut>(
    stored: Option<(String, u64)>,
    resolve: impl std::future::Future<Output = AppResult<(String, u64)>>,
    fetch: impl Fn(String, u64) -> Fut,
) -> AppResult<((String, u64), T)>
where
    Fut: std::future::Future<Output = AppResult<T>>,
{
    let Some(stored) = stored else {
        let target = resolve.await?;
        let streams = fetch(target.0.clone(), target.1).await?;
        return Ok((target, streams));
    };
    let mut speculative = Box::pin(fetch(stored.0.clone(), stored.1));
    let mut resolve = std::pin::pin!(resolve);
    // 预取的失败先存着：只有 view 确认要用这份结果时才报出来
    let (target, prefetched) = tokio::select! {
        target = &mut resolve => (target?, None),
        prefetched = &mut speculative => (resolve.await?, Some(prefetched)),
    };
    if target == stored {
        let streams = match prefetched {
            Some(result) => result?,
            None => speculative.await?,
        };
        return Ok((target, streams));
    }
    drop(speculative);
    let streams = fetch(target.0.clone(), target.1).await?;
    Ok((target, streams))
}

/// 字幕轨道只要 bvid + cid：两者都已保存时直接请求 player/v2，省掉一次 view（对齐 Android）
pub(crate) async fn resolve_bili_subtitle_target(
    client: &impl BiliVideoLookup,
    bvid: String,
    avid: Option<u64>,
    cid: Option<u64>,
    hints: &BiliSongHints,
) -> AppResult<(String, u64)> {
    if avid.is_none() {
        if let Some(stored) = stored_bili_playback_ids(&bvid, cid) {
            return Ok(stored);
        }
    }
    resolve_bili_playback_target(client, bvid, avid, cid, hints).await
}

/// Resolve legacy AV/BV metadata and an optional part CID to the IDs required by player APIs.
pub(crate) async fn resolve_bili_playback_target(
    client: &impl BiliVideoLookup,
    bvid: String,
    avid: Option<u64>,
    cid: Option<u64>,
    hints: &BiliSongHints,
) -> AppResult<(String, u64)> {
    if let Some(aid) = avid {
        return resolve_bili_numeric_source(client, aid, cid, hints).await;
    }
    let info = client.video_by_bvid(&bvid).await?;
    if let Some(cid) = cid {
        if !info.pages.iter().any(|page| page.cid == cid) {
            return Err(AppError::Api(BILI_PART_MISMATCH.into()));
        }
        return Ok((bvid, cid));
    }
    // 没存分 P 时按歌名找分 P，找不到才用首 P（对齐 Android selectBiliPlaybackPage）
    let page = info.pages.iter().find(|page| hints.names(&page.part));
    Ok((bvid, page.map_or(info.cid, |page| page.cid)))
}

async fn resolve_bili_numeric_source(
    client: &impl BiliVideoLookup,
    aid: u64,
    cid: Option<u64>,
    hints: &BiliSongHints,
) -> AppResult<(String, u64)> {
    let Some(cid) = cid else {
        return resolve_bili_numeric_without_cid(client, aid, hints).await;
    };
    match client.video_by_avid(aid).await {
        Ok(info) if info.pages.iter().any(|page| page.cid == cid) => Ok((info.bvid, cid)),
        Ok(_) => {
            let legacy = split_legacy_bili_song_id(aid)
                .ok_or_else(|| AppError::Api(BILI_PART_MISMATCH.into()))?;
            let info = client.video_by_avid(legacy.avid).await?;
            if !info.pages.iter().any(|page| page.cid == cid) {
                return Err(AppError::Api(BILI_PART_MISMATCH.into()));
            }
            Ok((info.bvid, cid))
        }
        Err(direct_error) => {
            let Some(legacy) = split_legacy_bili_song_id(aid) else {
                return Err(direct_error);
            };
            match client.video_by_avid(legacy.avid).await {
                Ok(info) if info.pages.iter().any(|page| page.cid == cid) => Ok((info.bvid, cid)),
                _ => Err(direct_error),
            }
        }
    }
}

/// 没有 cid 时 avid 可能是真实 avid，也可能是旧版打包 id，两种解释都要和歌名对得上才采用：
/// 旧版歌曲先按打包 id 解析，其余先按 avid 解析（对齐 Android resolveBiliSong）
async fn resolve_bili_numeric_without_cid(
    client: &impl BiliVideoLookup,
    aid: u64,
    hints: &BiliSongHints,
) -> AppResult<(String, u64)> {
    let mut first_error = None;
    if hints.legacy_id {
        if let Some(target) = resolve_bili_legacy(client, aid, hints, &mut first_error).await {
            return Ok(target);
        }
    }
    match client.video_by_avid(aid).await {
        Ok(info) => {
            let named = info.pages.iter().find(|page| hints.names(&page.part));
            // 不知道歌名时无从核对，保持按 avid 解析
            let looks_direct = hints.title.is_none()
                || named.is_some()
                || hints.names(&info.title)
                || info.pages.len() == 1;
            if looks_direct {
                let page = named.or_else(|| info.pages.first());
                return Ok((info.bvid, page.map_or(info.cid, |page| page.cid)));
            }
        }
        Err(error) => {
            first_error.get_or_insert(error);
        }
    }
    if !hints.legacy_id {
        if let Some(target) = resolve_bili_legacy(client, aid, hints, &mut first_error).await {
            return Ok(target);
        }
    }
    Err(first_error.unwrap_or_else(|| {
        AppError::Api("Bilibili video does not match the requested song".into())
    }))
}

/// 旧版打包 id：先按编码里的分 P 号找，没有这个分 P 才按分 P 名匹配，都缺时放弃，不退回首 P。
/// 首 P 名常和歌名（视频标题）相同，两个条件一起找会把其它分 P 的旧歌放成首 P
async fn resolve_bili_legacy(
    client: &impl BiliVideoLookup,
    aid: u64,
    hints: &BiliSongHints,
    first_error: &mut Option<AppError>,
) -> Option<(String, u64)> {
    let legacy = split_legacy_bili_song_id(aid)?;
    let info = match client.video_by_avid(legacy.avid).await {
        Ok(info) => info,
        Err(error) => {
            first_error.get_or_insert(error);
            return None;
        }
    };
    let page = info
        .pages
        .iter()
        .find(|page| page.page == legacy.page)
        .or_else(|| info.pages.iter().find(|page| hints.names(&page.part)))?;
    Some((info.bvid.clone(), page.cid))
}

fn split_legacy_bili_song_id(id: u64) -> Option<LegacyBiliSongId> {
    let avid = id / LEGACY_BILI_ID_MULTIPLIER;
    let page = id % LEGACY_BILI_ID_MULTIPLIER;
    (avid > 0 && page > 0).then_some(LegacyBiliSongId { avid, page })
}

fn select_bili_audio_stream(
    mut streams: Vec<BiliAudioStream>,
    quality: Option<&str>,
) -> Option<BiliAudioStream> {
    streams.sort_by_key(|stream| std::cmp::Reverse(stream.bandwidth));
    let regular: Vec<_> = streams
        .iter()
        .filter(|stream| stream.quality_tag.is_none())
        .collect();
    let ordered: Vec<_> = regular
        .iter()
        .copied()
        .chain(streams.iter().filter(|stream| stream.quality_tag.is_some()))
        .collect();
    let qualities = ["dolby", "hires", "lossless", "high", "medium", "low"];
    let preferred = quality.unwrap_or("high").trim().to_ascii_lowercase();
    let start = qualities
        .iter()
        .position(|key| *key == preferred)
        .unwrap_or(3);
    for key in &qualities[start..] {
        let selected = match *key {
            "dolby" => ordered
                .iter()
                .copied()
                .find(|stream| stream.quality_tag.as_deref() == Some("dolby")),
            "hires" => ordered
                .iter()
                .copied()
                .find(|stream| stream.quality_tag.as_deref() == Some("hires")),
            "lossless" => ordered
                .iter()
                .copied()
                .find(|stream| is_lossless_stream(stream))
                .or_else(|| {
                    regular
                        .iter()
                        .copied()
                        .find(|stream| (500_000..1_000_000).contains(&stream.bandwidth))
                }),
            "high" => regular
                .iter()
                .copied()
                .find(|stream| (180_000..500_000).contains(&stream.bandwidth)),
            "medium" => regular
                .iter()
                .copied()
                .find(|stream| (120_000..180_000).contains(&stream.bandwidth)),
            _ => regular
                .iter()
                .copied()
                .find(|stream| (60_000..120_000).contains(&stream.bandwidth)),
        };
        if let Some(stream) = selected {
            return Some(stream.clone());
        }
    }
    ordered.first().map(|stream| (**stream).clone())
}

fn build_bili_audio_candidates(streams: &[BiliAudioStream]) -> Vec<BiliAudioCandidate> {
    let mut candidates = Vec::new();
    for stream in streams {
        for url in std::iter::once(&stream.url).chain(stream.candidate_urls.iter()) {
            if !candidates
                .iter()
                .any(|candidate: &BiliAudioCandidate| candidate.url == *url)
            {
                candidates.push(BiliAudioCandidate {
                    url: url.clone(),
                    bandwidth: stream.bandwidth,
                    codecs: stream.codecs.clone(),
                    quality_key: bili_quality_key(stream).into(),
                    mime_type: stream.mime_type.clone(),
                });
            }
        }
    }
    candidates
}

/// 获取 YouTube 音频流 URL
#[derive(Serialize)]
pub struct YtAudioResult {
    pub url: String,
    pub bitrate: u64,
    pub mime_type: String,
    pub content_length: u64,
    pub stream_type: neri_platform::api::youtube::client::YtStreamType,
}

/// 一次播放解析的总时限。慢网下首页、播放器脚本、验签、铸令牌、探测依次走完约 50 秒，留到 60 秒；
/// 再久就是连不上，各步自己的超时会累加成好几分钟
const YOUTUBE_PLAYBACK_RESOLVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

#[tauri::command]
pub async fn get_youtube_audio_url(
    video_id: String,
    playback_source: Option<String>,
    force_refresh: Option<bool>,
    avoid_direct: Option<bool>,
    request_generation: Option<u64>,
    rejected_stream_url: Option<String>,
    app: tauri::AppHandle,
) -> AppResult<Vec<YtAudioResult>> {
    let state = app.state::<AppState>();
    // 平台取流层按客户端隔离匿名与登录请求，CDN 拉流不附带登录 Cookie
    let yt_auth = {
        let auth = state.auth.lock();
        auth.youtube.clone()
    };
    let youtube_host = crate::platform_webview::youtube_host(&app);
    // 播放撞上 403 的直链先交回解析端：作废它的令牌和这首歌的缓存，并让被拒的客户端往后排。
    // 快速切歌时丢弃过期解析, 与网易云/QQ/B站一致
    report_rejected_then_check_current(
        rejected_stream_url.as_deref(),
        |url| {
            neri_platform::api::youtube::playback::report_rejected_stream(
                &video_id,
                url,
                yt_auth.as_ref().filter(|a| a.has_login()),
                Some(&youtube_host),
            );
        },
        &state.playback_generation,
        request_generation,
    )?;
    let playback_source = match playback_source {
        Some(source) => source,
        None => store::load_settings(&app)?.settings.youtube_playback_source,
    };
    let deadline = tokio::time::Instant::now() + YOUTUBE_PLAYBACK_RESOLVE_TIMEOUT;
    let resolution = neri_platform::api::youtube::playback::resolve_audio_streams_with_source(
        &video_id,
        yt_auth.as_ref().filter(|a| a.has_login()),
        Some(&youtube_host),
        force_refresh.unwrap_or(false),
        avoid_direct.unwrap_or(false),
        &playback_source,
        Some(deadline),
    );
    let streams = await_current_playback_resolution(
        resolve_before(deadline, resolution),
        request_generation,
        &state.playback_generation,
    )
    .await?;
    if let Some(gen) = request_generation {
        if state
            .playback_generation
            .load(std::sync::atomic::Ordering::Acquire)
            > gen
        {
            return Err(AppError::Audio("Playback request superseded".into()));
        }
    }
    Ok(streams
        .into_iter()
        .map(|s| YtAudioResult {
            url: s.url,
            bitrate: s.bitrate,
            mime_type: s.mime_type,
            content_length: s.content_length,
            stream_type: s.stream_type,
        })
        .collect())
}

/// 被拒直链的回报不随解析一起作废：前端交出后就删了记录，先判断是否被取代再处理就再也报不上来
fn report_rejected_then_check_current(
    rejected_stream_url: Option<&str>,
    report: impl FnOnce(&str),
    active_generation: &std::sync::atomic::AtomicU64,
    request_generation: Option<u64>,
) -> AppResult<()> {
    if let Some(url) = rejected_stream_url {
        report(url);
    }
    if request_generation.is_some_and(|generation| {
        active_generation.load(std::sync::atomic::Ordering::Acquire) > generation
    }) {
        return Err(AppError::Audio("Playback request superseded".into()));
    }
    Ok(())
}

async fn resolve_before<T>(
    deadline: tokio::time::Instant,
    resolution: impl std::future::Future<Output = AppResult<T>>,
) -> AppResult<T> {
    tokio::time::timeout_at(deadline, resolution)
        .await
        .unwrap_or_else(|_| {
            Err(AppError::Api(
                "YouTube playback resolution timed out".into(),
            ))
        })
}

async fn await_current_playback_resolution<T>(
    resolution: impl std::future::Future<Output = AppResult<T>>,
    request_generation: Option<u64>,
    active_generation: &std::sync::atomic::AtomicU64,
) -> AppResult<T> {
    tokio::select! {
        result = resolution => result,
        _ = async {
            let Some(generation) = request_generation else {
                return std::future::pending::<()>().await;
            };
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                if active_generation.load(std::sync::atomic::Ordering::Acquire) > generation {
                    return;
                }
            }
        } => Err(AppError::Audio("Playback request superseded".into())),
    }
}

/// 将字节数据保存到本地文件（供前端封面保存等场景使用）
#[tauri::command]
pub async fn save_file_bytes(path: String, data: Vec<u8>) -> AppResult<()> {
    std::fs::write(&path, &data).map_err(|e| AppError::Other(e.to_string()))
}

/// 设置绕过代理（前端保存设置后通知后端重建 HTTP Client）
#[tauri::command]
pub async fn set_bypass_proxy(bypass: bool, state: State<'_, AppState>) -> AppResult<()> {
    state.rebuild_http(bypass);
    Ok(())
}

/// 规范化后的自定义代理与 DoH 地址，空串表示关闭
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkEndpoints {
    pub proxy_endpoint: String,
    pub doh_endpoint: String,
}

/// 设置自定义代理与 DoH：校验后立即重建客户端，返回规范化的值供前端写进设置
#[tauri::command]
pub async fn set_network_endpoints(
    proxy_endpoint: String,
    doh_endpoint: String,
    state: State<'_, AppState>,
) -> AppResult<NetworkEndpoints> {
    let (proxy, doh) = parse_network_endpoints(&proxy_endpoint, &doh_endpoint)?;
    let endpoints = NetworkEndpoints {
        proxy_endpoint: proxy.as_ref().map(ProxyEndpoint::uri).unwrap_or_default(),
        doh_endpoint: doh.as_ref().map(ToString::to_string).unwrap_or_default(),
    };
    state.set_network_endpoints(proxy, doh);
    Ok(endpoints)
}

fn parse_network_endpoints(
    proxy_endpoint: &str,
    doh_endpoint: &str,
) -> AppResult<(Option<ProxyEndpoint>, Option<url::Url>)> {
    let proxy = match proxy_endpoint.trim() {
        "" => None,
        value => Some(
            ProxyEndpoint::parse(value)
                .ok_or_else(|| AppError::Api("invalid proxy endpoint".into()))?,
        ),
    };
    let doh = match doh_endpoint.trim() {
        "" => None,
        value => Some(
            parse_doh_endpoint(value)
                .ok_or_else(|| AppError::Api("invalid DNS over HTTPS endpoint".into()))?,
        ),
    };
    Ok((proxy, doh))
}

/// 设置里的网络路由；无效的代理或 DoH 地址按关闭处理
pub fn network_route(settings: &AppSettings) -> NetworkRoute {
    NetworkRoute {
        bypass_proxy: settings.bypass_proxy,
        proxy: ProxyEndpoint::parse(&settings.network_proxy_endpoint),
        doh: parse_doh_endpoint(&settings.network_doh_endpoint),
    }
}

/// 获取构建信息
#[derive(Serialize)]
pub struct BuildInfo {
    /// package.json / Cargo.toml 语义版本，如 1.0.0
    pub app_version: String,
    /// 构建指纹 UUID，可用于对齐 CI 产物
    pub build_uuid: String,
    pub build_timestamp: String,
    /// 构建版本：短 git sha + 时区时间戳，如 361c08f.07140636
    pub version: String,
}

/// Linux 图形兼容状态：前端据此关闭整页过渡，避免 WebKitGTK 在大面积重绘时闪烁。
/// Linux graphics compatibility state; the frontend uses it to disable full-page
/// transitions that make WebKitGTK flicker during large repaints.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinuxGraphicsCompat {
    /// 兼容层是否生效 / whether the workaround layer actually ran
    pub nvidia: bool,
    pub dmabuf_atlas_disabled: bool,
    pub dmabuf_shm_forced: bool,
    pub dmabuf_disabled: bool,
    pub software_compositing: bool,
}

#[tauri::command]
pub fn get_linux_graphics_compat() -> LinuxGraphicsCompat {
    #[cfg(target_os = "linux")]
    if let Some(quirk) = crate::linux_graphics::apply_nvidia_webkit_workarounds() {
        return LinuxGraphicsCompat {
            nvidia: true,
            dmabuf_atlas_disabled: quirk.dmabuf_atlas_disabled,
            dmabuf_shm_forced: quirk.dmabuf_shm_forced,
            dmabuf_disabled: quirk.dmabuf_disabled,
            software_compositing: quirk.software_compositing,
        };
    }
    LinuxGraphicsCompat {
        nvidia: false,
        dmabuf_atlas_disabled: false,
        dmabuf_shm_forced: false,
        dmabuf_disabled: false,
        software_compositing: false,
    }
}

/// 前端挂载完、主窗口已显示：这次启动算成功，启动守护清掉未完成记录。
/// `failed` 表示主脚本没跑起来、只显示了错误说明：没有页面能接手播放，托盘会话留在原生端
#[tauri::command]
pub fn startup_ready(app: AppHandle, failed: Option<bool>) {
    startup::guard::mark_ready();
    // 安装包的冒烟测试（scripts/smoke/launch-app.mjs）按这两句判断界面有没有起来
    if failed == Some(true) {
        log::error!(target: "startup", "interface failed to load");
        return;
    }
    log::info!(target: "startup", "interface ready");
    tray_cmd::lightweight::ready(&app);
}

/// 只有开机静默启动或轻量模式在后台接管队列时，才需要把新页面留在托盘。
#[tauri::command]
pub fn startup_stays_in_tray(app: AppHandle) -> bool {
    // 页面挂载完之前用户已经从托盘打开了主窗口，就照常显示
    let visible = app
        .get_webview_window("main")
        .and_then(|window| window.is_visible().ok())
        .unwrap_or(false);
    let stay_hidden = tray_cmd::lightweight::stays_in_tray()
        .unwrap_or_else(|| startup::autostart::stays_in_tray(visible));
    if visible || !stay_hidden {
        return false;
    }
    tray_cmd::keep_main_window_in_tray(&app);
    log::info!(target: "startup", "staying in the tray");
    true
}

/// 开机自启是否开启，以系统里的登记为准。读注册表、问 launchd 不放在主线程上
#[tauri::command]
pub async fn get_autostart_status(
    app: AppHandle,
) -> AppResult<startup::autostart::AutostartStatus> {
    startup::autostart::status(&app)
}

#[tauri::command]
pub async fn set_autostart_enabled(
    app: AppHandle,
    enabled: bool,
) -> AppResult<startup::autostart::AutostartStatus> {
    startup::autostart::set_enabled(&app, enabled)
}

/// 渲染方式：保存的设置、这次实际用的，以及最近一次启动失败的原因
#[tauri::command]
pub fn get_graphics_status() -> startup::guard::GraphicsStatus {
    startup::guard::status()
}

/// 保存渲染方式；`restart` 为真时立即重启使之生效
#[tauri::command]
pub fn set_graphics_mode(
    app: AppHandle,
    mode: startup::guard::GraphicsMode,
    restart: bool,
) -> startup::guard::GraphicsStatus {
    startup::guard::set_saved_mode(mode);
    log::info!(target: "startup", "graphics mode set to {mode:?} by the user (restart now: {restart})");
    if restart {
        super::tray_cmd::quit::request_restart(&app);
    }
    startup::guard::status()
}

/// 自动切到兼容渲染、或按住 Shift 启动后，界面要说明一次；读过即清
#[tauri::command]
pub fn take_graphics_notice() -> Option<startup::guard::NoticeReason> {
    startup::guard::take_notice()
}

/// Linux 高刷新率：保存的开关与这次启动是否已生效
#[tauri::command]
pub fn get_high_refresh_status() -> crate::linux_high_refresh::HighRefreshStatus {
    crate::linux_high_refresh::status()
}

/// 保存 Linux 高刷新率开关；`restart` 为真时立即重启使之生效
#[tauri::command]
pub fn set_high_refresh_enabled(
    app: AppHandle,
    enabled: bool,
    restart: bool,
) -> AppResult<crate::linux_high_refresh::HighRefreshStatus> {
    crate::linux_high_refresh::set_saved_enabled(enabled)?;
    log::info!(target: "startup", "high refresh rate set to {enabled} by the user (restart now: {restart})");
    if restart {
        super::tray_cmd::quit::request_restart(&app);
    }
    Ok(crate::linux_high_refresh::status())
}

/// “Linux 首次运行提示已展示过”的标记文件，放在应用数据目录。
/// Marker file in the app data directory recording that the Linux first-run notice was
/// already shown.
const LINUX_FIRST_RUN_NOTICE_FILE: &str = "linux-first-run-notice-shown";

/// 认领“Linux 首次运行总提示”：第一次调用创建标记并返回 `true`，之后一直 `false`。
///
/// 启动流程用它弹一次总提示并把动态背景默认关掉（WebKitGTK 下渲染不稳，动态背景的
/// 闪烁是光敏性癫痫风险），用户之后仍可在设置里手动打开，那时会弹严重警告。用空文件
/// 而不是设置字段，是为了完全不碰设置快照与它的同步信封；`create_new` 保证同时调用时
/// 只有一个能认领成功。
/// Claim the one-and-only Linux first-run notice: the first call creates the marker and
/// returns `true`, every later call returns `false`. Startup uses it to show one notice
/// and disable the dynamic background (WebKitGTK rendering is unstable here and the
/// background's flicker is a photosensitivity risk); the user can still enable it by hand
/// in Settings, where a severe warning appears. An empty file instead of a settings field
/// keeps the settings snapshot and its sync envelope untouched, and `create_new` makes the
/// claim atomic when calls overlap.
#[tauri::command]
pub fn claim_linux_first_run_notice(app: AppHandle) -> AppResult<bool> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| AppError::Other(error.to_string()))?;
    std::fs::create_dir_all(&dir)?;
    // 旧版本的标记文件（只有 NVIDIA 时用过）顺手清掉，免得在数据目录里留垃圾喵
    // Drop the marker the NVIDIA-only build used, so no orphan file is left behind.
    let _ = std::fs::remove_file(dir.join("shader-flicker-notice-shown"));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(LINUX_FIRST_RUN_NOTICE_FILE))
    {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error.into()),
    }
}

#[tauri::command]
pub async fn get_build_info() -> AppResult<BuildInfo> {
    Ok(BuildInfo {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        build_uuid: env!("BUILD_UUID").to_string(),
        build_timestamp: env!("BUILD_TIMESTAMP").to_string(),
        version: env!("BUILD_VERSION").to_string(),
    })
}

/// 读取系统强调色，供「自动跟随系统取色」使用，返回 "rgb(r, g, b)"。
/// Windows 从注册表 Explorer\Accent 读取 SystemAccentColor（ABGR，Win10 1903+），
/// 旧系统回退 AccentColorMenu；其余平台返回 None（由前端 CSS accent 关键字兜底）。
#[tauri::command]
pub fn get_system_accent_color() -> Option<String> {
    system_accent_color()
}

#[cfg(target_os = "windows")]
fn system_accent_color() -> Option<String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let accent = hkcu
        .open_subkey(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\Accent")
        .ok()?;
    let raw: u32 = accent
        .get_value("SystemAccentColor")
        .or_else(|_| accent.get_value("AccentColorMenu"))
        .ok()?;
    Some(accent_rgb(raw))
}

#[cfg(not(target_os = "windows"))]
fn system_accent_color() -> Option<String> {
    None
}

/// 注册表里的颜色是 ABGR：低字节是红色
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn accent_rgb(abgr: u32) -> String {
    let r = abgr & 0xFF;
    let g = (abgr >> 8) & 0xFF;
    let b = (abgr >> 16) & 0xFF;
    format!("rgb({r}, {g}, {b})")
}

#[cfg(test)]
mod tests {
    use super::{
        accent_rgb, await_current_playback_resolution, report_rejected_then_check_current,
    };
    use neri_common::error::AppResult;

    #[test]
    fn accent_colors_are_read_as_abgr() {
        assert_eq!(accent_rgb(0xFF_D7_78_00), "rgb(0, 120, 215)");
        assert_eq!(accent_rgb(0x00_00_00_FF), "rgb(255, 0, 0)");
    }

    #[test]
    fn network_endpoints_are_validated_and_empty_values_turn_them_off() {
        let (proxy, doh) = super::parse_network_endpoints(
            " http://代理.example:8080 ",
            " https://cloudflare-dns.com/dns-query ",
        )
        .unwrap();
        assert_eq!(
            proxy.map(|endpoint| endpoint.uri()).as_deref(),
            Some("http://xn--mnq481g.example:8080")
        );
        assert_eq!(
            doh.map(String::from).as_deref(),
            Some("https://cloudflare-dns.com/dns-query")
        );
        assert_eq!(
            super::parse_network_endpoints("", " ").unwrap(),
            (None, None)
        );
        assert!(super::parse_network_endpoints("http://proxy.example", "").is_err());
        assert!(super::parse_network_endpoints("", "http://dns.google/dns-query").is_err());
    }

    #[test]
    fn saved_network_settings_become_the_route_and_ignore_invalid_endpoints() {
        let mut settings = crate::settings::store::AppSettings {
            bypass_proxy: false,
            network_proxy_endpoint: "socks5://127.0.0.1:1080".into(),
            network_doh_endpoint: "https://dns.quad9.net/dns-query".into(),
            ..Default::default()
        };
        let route = super::network_route(&settings);
        assert!(!route.bypass_proxy);
        assert_eq!(
            route.proxy.map(|endpoint| endpoint.uri()).as_deref(),
            Some("socks5://127.0.0.1:1080")
        );
        assert_eq!(
            route.doh.map(String::from).as_deref(),
            Some("https://dns.quad9.net/dns-query")
        );

        settings.network_proxy_endpoint = "socks5://127.0.0.1".into();
        settings.network_doh_endpoint = "dns.quad9.net".into();
        let route = super::network_route(&settings);
        assert_eq!((route.proxy, route.doh), (None, None));
    }

    #[test]
    fn a_rejected_stream_is_reported_even_when_its_resolve_was_superseded() {
        use std::sync::atomic::AtomicU64;
        let active = AtomicU64::new(2);
        let mut reported = Vec::new();
        let result = report_rejected_then_check_current(
            Some("https://rr1.googlevideo.com/videoplayback?pot=rejected"),
            |url| reported.push(url.to_owned()),
            &active,
            Some(1),
        );
        assert!(result.unwrap_err().to_string().contains("superseded"));
        assert_eq!(
            reported,
            ["https://rr1.googlevideo.com/videoplayback?pot=rejected"]
        );
        assert!(
            report_rejected_then_check_current(None, |_| unreachable!(), &active, Some(2)).is_ok()
        );
        assert!(
            report_rejected_then_check_current(None, |_| unreachable!(), &active, None).is_ok()
        );
    }

    #[test]
    fn background_import_copies_into_managed_dir_and_keeps_one_copy() {
        let root = tempfile::tempdir().unwrap();
        let managed = root.path().join("background");
        let original = root.path().join("Wallpaper.JPG");
        std::fs::write(&original, b"jpeg").unwrap();

        let first = super::copy_background_into(&managed, &original).unwrap();
        let first = std::path::PathBuf::from(first);
        assert_eq!(first.parent(), Some(managed.as_path()));
        assert_eq!(
            first.extension().and_then(|value| value.to_str()),
            Some("jpg")
        );
        assert_eq!(std::fs::read(&first).unwrap(), b"jpeg");

        // 已受管的路径原样返回，不再复制
        let again = super::copy_background_into(&managed, &first).unwrap();
        assert_eq!(std::path::PathBuf::from(again), first);

        std::thread::sleep(std::time::Duration::from_millis(2));
        let other = root.path().join("next.png");
        std::fs::write(&other, b"png").unwrap();
        let second =
            std::path::PathBuf::from(super::copy_background_into(&managed, &other).unwrap());
        assert!(!first.exists(), "the previous copy is removed");
        assert_eq!(std::fs::read_dir(&managed).unwrap().count(), 1);
        assert!(second.exists());

        let text = root.path().join("notes.txt");
        std::fs::write(&text, b"x").unwrap();
        assert!(super::copy_background_into(&managed, &text).is_err());
    }

    #[tokio::test]
    async fn a_youtube_resolution_that_never_finishes_stops_at_the_deadline() {
        use std::time::Duration;
        let after = |delay| tokio::time::Instant::now() + delay;
        let stuck = super::resolve_before(
            after(Duration::from_millis(20)),
            std::future::pending::<AppResult<()>>(),
        );
        let error = tokio::time::timeout(Duration::from_secs(5), stuck)
            .await
            .expect("a stuck resolution must end at its deadline")
            .unwrap_err();
        assert!(error.to_string().contains("timed out"));
        let finished =
            super::resolve_before(after(Duration::from_secs(60)), std::future::ready(Ok(7)));
        assert_eq!(finished.await.unwrap(), 7);
    }

    #[tokio::test]
    async fn superseded_youtube_resolution_drops_its_pending_resources() {
        use std::sync::{
            atomic::{AtomicBool, AtomicU64, Ordering},
            Arc,
        };
        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let dropped = Arc::new(AtomicBool::new(false));
        let flag = DropFlag(dropped.clone());
        let active = AtomicU64::new(1);
        let resolution = async move {
            let _flag = flag;
            std::future::pending::<AppResult<()>>().await
        };
        let (result, ()) = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            tokio::join!(
                await_current_playback_resolution(resolution, Some(1), &active),
                async {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    active.store(2, Ordering::Release);
                }
            )
        })
        .await
        .expect("an old stream must stop without waiting for its network timeout");
        assert!(result.unwrap_err().to_string().contains("superseded"));
        assert!(dropped.load(Ordering::Acquire));
    }

    use super::{
        build_bili_audio_candidates, select_bili_audio_stream, split_legacy_bili_song_id,
        LegacyBiliSongId,
    };
    use neri_platform::api::bilibili::client::BiliAudioStream;

    fn stream(url: &str, bandwidth: u64, codecs: &str, quality_id: u32) -> BiliAudioStream {
        BiliAudioStream {
            url: url.to_string(),
            bandwidth,
            codecs: codecs.to_string(),
            quality_id,
            mime_type: if codecs == "flac" {
                "audio/flac"
            } else {
                "audio/mp4"
            }
            .into(),
            quality_tag: match quality_id {
                30251 => Some("hires".into()),
                30250 => Some("dolby".into()),
                _ => None,
            },
            candidate_urls: vec![url.to_string()],
        }
    }

    #[test]
    fn bili_candidates_keep_all_fallback_streams() {
        let streams = vec![
            stream("https://audio/high", 320_000, "flac", 30251),
            stream("https://audio/medium", 192_000, "mp4a.40.2", 30280),
        ];

        let candidates = build_bili_audio_candidates(&streams);
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].url, "https://audio/high");
        assert_eq!(candidates[1].bandwidth, 192_000);
    }

    #[test]
    fn bili_quality_falls_back_to_available_stream() {
        let streams = vec![stream("https://audio/high", 320_000, "flac", 30251)];

        let selected = select_bili_audio_stream(streams, Some("dolby"));
        assert_eq!(
            selected.map(|stream| stream.url),
            Some("https://audio/high".into())
        );
    }

    #[test]
    fn splits_android_legacy_bili_song_id() {
        assert_eq!(
            split_legacy_bili_song_id(12_345_678_900_007),
            Some(LegacyBiliSongId {
                avid: 1_234_567_890,
                page: 7,
            })
        );
        assert_eq!(split_legacy_bili_song_id(123_450_000), None);
    }

    use super::{
        resolve_bili_playback_target, resolve_bili_subtitle_target,
        resolve_with_speculative_playurl, stored_bili_playback_ids, BiliSongHints, BiliVideoLookup,
        RecordedViews,
    };
    use neri_common::error::AppError;
    use neri_platform::api::bilibili::client::{BiliVideoInfo, BiliVideoPage};
    use std::sync::{Arc, Mutex};

    /// 按 avid / bvid 返回预置 view 结果并记录请求顺序，没预置的当作 view 失败
    #[derive(Default)]
    struct FakeViews {
        by_avid: std::collections::HashMap<u64, BiliVideoInfo>,
        by_bvid: std::collections::HashMap<String, BiliVideoInfo>,
        calls: Mutex<Vec<String>>,
    }

    impl FakeViews {
        fn with_avid(mut self, info: BiliVideoInfo) -> Self {
            self.by_avid.insert(info.aid, info);
            self
        }

        fn with_bvid(mut self, info: BiliVideoInfo) -> Self {
            self.by_bvid.insert(info.bvid.clone(), info);
            self
        }

        fn take_calls(&self) -> Vec<String> {
            std::mem::take(&mut *self.calls.lock().unwrap())
        }
    }

    impl BiliVideoLookup for FakeViews {
        async fn video_by_bvid(&self, bvid: &str) -> AppResult<BiliVideoInfo> {
            self.calls.lock().unwrap().push(bvid.to_string());
            self.by_bvid
                .get(bvid)
                .cloned()
                .ok_or_else(|| AppError::Api(format!("view {bvid} unavailable")))
        }

        async fn video_by_avid(&self, avid: u64) -> AppResult<BiliVideoInfo> {
            self.calls.lock().unwrap().push(format!("av{avid}"));
            self.by_avid
                .get(&avid)
                .cloned()
                .ok_or_else(|| AppError::Api(format!("view av{avid} unavailable")))
        }
    }

    fn page(cid: u64, page: u64, part: &str) -> BiliVideoPage {
        BiliVideoPage {
            cid,
            page,
            part: part.into(),
            duration: 0,
        }
    }

    // 与 Android BiliSongResolverFallbackTest 相同的三个分 P，第二个分 P 名就是歌名
    fn intro() -> BiliVideoPage {
        page(11, 1, "Intro")
    }

    fn chorus() -> BiliVideoPage {
        page(22, 2, "song")
    }

    fn outro() -> BiliVideoPage {
        page(33, 3, "Outro")
    }

    fn video(aid: u64, title: &str, pages: Vec<BiliVideoPage>) -> BiliVideoInfo {
        BiliVideoInfo {
            bvid: format!("BV{aid}"),
            aid,
            title: title.into(),
            owner: String::new(),
            owner_mid: 0,
            owner_face: String::new(),
            cover: String::new(),
            cid: pages.first().map_or(0, |page| page.cid),
            duration: 0,
            pages,
            ugc_season: None,
        }
    }

    fn song(legacy_id: bool) -> BiliSongHints {
        BiliSongHints {
            title: Some("song".into()),
            legacy_id,
        }
    }

    fn target(bvid: &str, cid: u64) -> (String, u64) {
        (bvid.to_string(), cid)
    }

    #[tokio::test]
    async fn bili_bvid_without_stored_part_selects_the_page_by_name() {
        let views = FakeViews::default().with_bvid(BiliVideoInfo {
            bvid: "BV1abc".into(),
            ..video(123, "Video title", vec![intro(), chorus()])
        });
        let named = song(false);
        let other_name = BiliSongHints {
            title: Some("Whole video title".into()),
            legacy_id: false,
        };
        let resolve =
            |cid, hints| resolve_bili_playback_target(&views, "BV1abc".into(), None, cid, hints);

        assert_eq!(resolve(None, &named).await.unwrap(), target("BV1abc", 22));
        assert_eq!(
            resolve(None, &other_name).await.unwrap(),
            target("BV1abc", 11)
        );
        // 已指定分 P 时绝不退回首 P 或同名分 P
        assert!(resolve(Some(99), &named).await.is_err());
        assert_eq!(views.take_calls(), ["BV1abc", "BV1abc", "BV1abc"]);
    }

    #[tokio::test]
    async fn bili_direct_avid_without_cid_needs_a_title_or_single_page_match() {
        let views = FakeViews::default()
            .with_avid(video(101, "song", vec![intro(), outro()]))
            .with_avid(video(102, "Other", vec![outro()]))
            .with_avid(video(103, "song", vec![]))
            .with_avid(video(104, "Other", vec![intro(), outro()]));
        let hints = song(false);
        let resolve =
            |aid| resolve_bili_playback_target(&views, String::new(), Some(aid), None, &hints);

        assert_eq!(resolve(101).await.unwrap(), target("BV101", 11));
        assert_eq!(resolve(102).await.unwrap(), target("BV102", 33));
        assert_eq!(resolve(103).await.unwrap(), target("BV103", 0));
        assert!(resolve(104).await.is_err());
    }

    #[tokio::test]
    async fn bili_canonical_avid_without_cid_resolves_once_without_legacy_lookup() {
        let views =
            FakeViews::default().with_avid(video(123_001, "Other", vec![page(456, 1, "Other")]));

        let resolved =
            resolve_bili_playback_target(&views, String::new(), Some(123_001), None, &song(false))
                .await
                .unwrap();

        assert_eq!(resolved, target("BV123001", 456));
        assert_eq!(views.take_calls(), ["av123001"]);
    }

    #[tokio::test]
    async fn bili_legacy_ids_resolve_by_page_number_or_part_name_before_the_direct_avid() {
        let views = FakeViews::default()
            .with_avid(video(123, "Video title", vec![intro(), outro()]))
            .with_avid(video(456, "Video title", vec![intro(), chorus(), outro()]))
            .with_avid(video(
                789,
                "Video title",
                vec![intro(), page(44, 2, "Bridge")],
            ))
            .with_avid(video(7_890_002, "song", vec![page(55, 1, "song")]))
            .with_avid(video(
                321,
                "song",
                vec![page(66, 1, "song"), page(88, 2, "Part two")],
            ));
        let hints = song(true);
        let resolve =
            |aid| resolve_bili_playback_target(&views, String::new(), Some(aid), None, &hints);

        assert_eq!(resolve(1_230_003).await.unwrap(), target("BV123", 33));
        assert_eq!(resolve(4_560_009).await.unwrap(), target("BV456", 22));
        // 打包 id 恰好也是真实 avid 时，旧版歌曲以旧版解析为准
        assert_eq!(resolve(7_890_002).await.unwrap(), target("BV789", 44));
        // 首 P 名和歌名相同，也要放编码里的第 2 P
        assert_eq!(resolve(3_210_002).await.unwrap(), target("BV321", 88));
        assert_eq!(views.take_calls(), ["av123", "av456", "av789", "av321"]);
    }

    #[tokio::test]
    async fn bili_legacy_misses_keep_the_direct_result_or_give_up() {
        let views = FakeViews::default()
            .with_avid(video(1_230_000, "song", vec![intro(), outro()]))
            .with_avid(video(4_560_002, "song", vec![intro(), outro()]))
            .with_avid(video(7_890_005, "Other", vec![intro(), outro()]))
            .with_avid(video(789, "Video title", vec![intro(), outro()]));
        let hints = song(true);
        let resolve =
            |aid| resolve_bili_playback_target(&views, String::new(), Some(aid), None, &hints);

        assert_eq!(resolve(1_230_000).await.unwrap(), target("BV1230000", 11));
        assert_eq!(resolve(4_560_002).await.unwrap(), target("BV4560002", 11));
        assert!(resolve(7_890_005).await.is_err());
        assert_eq!(
            views.take_calls(),
            ["av1230000", "av456", "av4560002", "av789", "av7890005"]
        );
    }

    #[tokio::test]
    async fn bili_canonical_avid_mismatch_still_tries_the_legacy_page() {
        let views = FakeViews::default()
            .with_avid(video(1_230_002, "Other", vec![intro(), outro()]))
            .with_avid(video(
                123,
                "Video title",
                vec![intro(), page(77, 2, "Verse")],
            ));

        let resolved = resolve_bili_playback_target(
            &views,
            String::new(),
            Some(1_230_002),
            None,
            &song(false),
        )
        .await
        .unwrap();

        assert_eq!(resolved, target("BV123", 77));
        assert_eq!(views.take_calls(), ["av1230002", "av123"]);
    }

    #[tokio::test]
    async fn bili_explicit_cid_never_falls_back_to_first_part_or_another_video() {
        let views = FakeViews::default()
            .with_avid(video(123, "song", vec![page(999, 1, "song")]))
            .with_avid(video(456, "song", vec![page(456, 1, "song")]));

        let hints = BiliSongHints::default();
        let resolve =
            |aid| resolve_bili_playback_target(&views, String::new(), Some(aid), Some(456), &hints);

        assert!(resolve(123).await.is_err());
        assert_eq!(views.take_calls(), ["av123"]);
        assert_eq!(resolve(4_560_002).await.unwrap(), target("BV456", 456));
        assert_eq!(views.take_calls(), ["av4560002", "av456"]);
    }

    #[tokio::test]
    async fn bili_unknown_song_title_keeps_resolving_the_avid_first_part() {
        let views =
            FakeViews::default().with_avid(video(1_230_002, "Other", vec![intro(), outro()]));
        let hints = BiliSongHints::default();

        let resolved =
            resolve_bili_playback_target(&views, String::new(), Some(1_230_002), None, &hints);

        assert_eq!(resolved.await.unwrap(), target("BV1230002", 11));
        assert_eq!(views.take_calls(), ["av1230002"]);
    }

    #[test]
    fn bili_song_hints_follow_the_frontend_field_names() {
        let hints: BiliSongHints =
            serde_json::from_value(serde_json::json!({ "title": "song", "legacyId": true }))
                .unwrap();
        assert_eq!(hints.title.as_deref(), Some("song"));
        assert!(hints.legacy_id);
        let empty: BiliSongHints = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(empty.title.is_none() && !empty.legacy_id);
    }

    #[test]
    fn bili_stored_ids_need_a_valid_bvid_and_cid() {
        assert_eq!(
            stored_bili_playback_ids(" BV1xx411c7mD ", Some(22)),
            Some(target("BV1xx411c7mD", 22))
        );
        for (bvid, cid) in [
            ("BV1xx411c7mD", None),
            ("BV1xx411c7mD", Some(0)),
            ("", Some(22)),
            ("170001", Some(22)),
            ("BV1xx411c7m", Some(22)),
            ("BV1xx411c7m!", Some(22)),
        ] {
            assert_eq!(
                stored_bili_playback_ids(bvid, cid),
                None,
                "{bvid:?} {cid:?}"
            );
        }
    }

    #[tokio::test]
    async fn bili_subtitles_skip_the_view_only_when_bvid_and_cid_are_stored() {
        const BVID: &str = "BV1xx411c7mD";
        let views = FakeViews::default()
            .with_bvid(BiliVideoInfo {
                bvid: BVID.into(),
                ..video(170_001, "Video title", vec![intro(), chorus()])
            })
            .with_avid(video(170_001, "Video title", vec![intro(), chorus()]));
        let hints = song(false);

        let stored = resolve_bili_subtitle_target(&views, BVID.into(), None, Some(22), &hints);
        assert_eq!(stored.await.unwrap(), target(BVID, 22));
        assert!(views.take_calls().is_empty());

        let named = resolve_bili_subtitle_target(&views, BVID.into(), None, None, &hints);
        assert_eq!(named.await.unwrap(), target(BVID, 22));
        let by_avid =
            resolve_bili_subtitle_target(&views, String::new(), Some(170_001), Some(11), &hints);
        assert_eq!(by_avid.await.unwrap(), target("BV170001", 11));
        assert_eq!(views.take_calls(), [BVID, "av170001"]);
    }

    #[tokio::test]
    async fn bili_resolution_reports_the_duration_of_the_page_it_actually_resolved() {
        let timed = |cid, page_number, part: &str, duration| BiliVideoPage {
            duration,
            ..page(cid, page_number, part)
        };
        // 先按 avid 取到的视频对不上歌名，再按旧版打包 id 解析到另一个视频的第 2 P
        let fake = FakeViews::default()
            .with_avid(video(
                1_230_002,
                "Other",
                vec![timed(11, 1, "Intro", 30), timed(22, 2, "Outro", 999)],
            ))
            .with_avid(video(
                123,
                "Video title",
                vec![timed(11, 1, "Intro", 30), timed(22, 2, "song", 245)],
            ));
        let views = RecordedViews::new(&fake);
        let hints = song(false);

        let resolved =
            resolve_bili_playback_target(&views, String::new(), Some(1_230_002), None, &hints);

        assert_eq!(resolved.await.unwrap(), target("BV123", 22));
        assert_eq!(fake.take_calls(), ["av1230002", "av123"]);
        // 被放弃的视频里有同一个 cid，也不能借用它的时长
        assert_eq!(views.page_duration_ms("BV123", 22), Some(245_000));
        assert_eq!(views.page_duration_ms("BV123", 99), None);
        assert!(!views.has_single_part("BV123"));

        let untimed = FakeViews::default().with_avid(video(456, "song", vec![intro()]));
        let views = RecordedViews::new(&untimed);
        resolve_bili_playback_target(&views, String::new(), Some(456), None, &song(false))
            .await
            .unwrap();
        assert_eq!(views.page_duration_ms("BV456", 11), None, "时长未知时不猜");
        assert!(views.has_single_part("BV456"));
    }

    const SPEC_BVID: &str = "BV1uVRiBXETe";
    const OTHER_BVID: &str = "BV1xx411c7mD";

    /// playurl 假实现：记录每次请求，`fail_stored` 时已存的那组 id 返回 412
    fn recording_fetch(
        requests: &Arc<Mutex<Vec<(String, u64)>>>,
        fail_stored: bool,
    ) -> impl Fn(String, u64) -> std::pin::Pin<Box<dyn std::future::Future<Output = AppResult<String>>>>
    {
        let requests = requests.clone();
        move |bvid, cid| {
            requests.lock().unwrap().push((bvid.clone(), cid));
            Box::pin(async move {
                if fail_stored && bvid == SPEC_BVID && cid == 22 {
                    return Err(AppError::Api("playurl -412".into()));
                }
                Ok(format!("streams:{bvid}:{cid}"))
            })
        }
    }

    /// view 至少挂起一次，让并行的 playurl 先发出，和真实网络请求的时序一致
    async fn view(result: AppResult<(String, u64)>) -> AppResult<(String, u64)> {
        tokio::task::yield_now().await;
        result
    }

    struct DropFlag(Arc<std::sync::atomic::AtomicBool>);

    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    #[tokio::test]
    async fn bili_stored_ids_request_playurl_before_the_view_returns_and_reuse_it() {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (view_tx, view_rx) = tokio::sync::oneshot::channel();
        let (result, ()) = tokio::join!(
            resolve_with_speculative_playurl(
                Some(target(SPEC_BVID, 22)),
                async { view_rx.await.unwrap() },
                recording_fetch(&requests, false),
            ),
            async {
                tokio::task::yield_now().await;
                assert_eq!(*requests.lock().unwrap(), [target(SPEC_BVID, 22)]);
                view_tx.send(Ok(target(SPEC_BVID, 22))).unwrap();
            }
        );

        assert_eq!(
            result.unwrap(),
            (target(SPEC_BVID, 22), format!("streams:{SPEC_BVID}:22"))
        );
        assert_eq!(*requests.lock().unwrap(), [target(SPEC_BVID, 22)]);
    }

    #[tokio::test]
    async fn bili_stale_stored_cid_or_bvid_is_discarded_and_refetched_with_the_view_result() {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stale_cid = resolve_with_speculative_playurl(
            Some(target(SPEC_BVID, 22)),
            view(Ok(target(SPEC_BVID, 33))),
            recording_fetch(&requests, true),
        );
        assert_eq!(
            stale_cid.await.unwrap().1,
            format!("streams:{SPEC_BVID}:33")
        );
        assert_eq!(
            std::mem::take(&mut *requests.lock().unwrap()),
            [target(SPEC_BVID, 22), target(SPEC_BVID, 33)]
        );

        let stale_bvid = resolve_with_speculative_playurl(
            Some(target(SPEC_BVID, 22)),
            view(Ok(target(OTHER_BVID, 22))),
            recording_fetch(&requests, false),
        );
        assert_eq!(
            stale_bvid.await.unwrap(),
            (target(OTHER_BVID, 22), format!("streams:{OTHER_BVID}:22"))
        );
        assert_eq!(
            *requests.lock().unwrap(),
            [target(SPEC_BVID, 22), target(OTHER_BVID, 22)]
        );
    }

    #[tokio::test]
    async fn bili_failed_view_or_stale_ids_drop_a_stalled_playurl_without_waiting() {
        for view_result in [
            Err(AppError::Api("view failed".into())),
            Ok(target(SPEC_BVID, 33)),
        ] {
            let dropped = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let fetch = |bvid: String, cid: u64| {
                let flag = (cid == 22).then(|| DropFlag(dropped.clone()));
                async move {
                    if let Some(_flag) = flag {
                        return std::future::pending::<AppResult<String>>().await;
                    }
                    Ok(format!("streams:{bvid}:{cid}"))
                }
            };
            let expect_error = view_result.is_err();
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(1),
                resolve_with_speculative_playurl(
                    Some(target(SPEC_BVID, 22)),
                    view(view_result),
                    fetch,
                ),
            )
            .await
            .expect("a discarded playurl must not hold the result");

            if expect_error {
                assert!(result.unwrap_err().to_string().contains("view failed"));
            } else {
                assert_eq!(result.unwrap().1, format!("streams:{SPEC_BVID}:33"));
            }
            assert!(dropped.load(std::sync::atomic::Ordering::Acquire));
        }
    }

    #[tokio::test]
    async fn bili_without_stored_ids_playurl_waits_for_the_view() {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (view_tx, view_rx) = tokio::sync::oneshot::channel();
        let (result, ()) = tokio::join!(
            resolve_with_speculative_playurl(
                None,
                async { view_rx.await.unwrap() },
                recording_fetch(&requests, false),
            ),
            async {
                tokio::task::yield_now().await;
                assert!(requests.lock().unwrap().is_empty());
                view_tx.send(Ok(target(SPEC_BVID, 22))).unwrap();
            }
        );

        assert_eq!(result.unwrap().1, format!("streams:{SPEC_BVID}:22"));
        assert_eq!(*requests.lock().unwrap(), [target(SPEC_BVID, 22)]);
    }

    #[tokio::test]
    async fn bili_confirmed_speculative_failure_is_reported_without_a_second_request() {
        let requests = Arc::new(Mutex::new(Vec::new()));

        let result = resolve_with_speculative_playurl(
            Some(target(SPEC_BVID, 22)),
            view(Ok(target(SPEC_BVID, 22))),
            recording_fetch(&requests, true),
        )
        .await;

        assert!(result.unwrap_err().to_string().contains("playurl -412"));
        assert_eq!(*requests.lock().unwrap(), [target(SPEC_BVID, 22)]);
    }

    #[test]
    fn android_alignment_bili_medium_uses_bitrate_band_instead_of_list_midpoint() {
        let streams = vec![
            stream("https://audio/high", 192_000, "mp4a.40.2", 30280),
            stream("https://audio/medium", 132_000, "mp4a.40.2", 30232),
            stream("https://audio/medium-low", 125_000, "mp4a.40.2", 30232),
            stream("https://audio/low", 64_000, "mp4a.40.2", 30216),
            stream("https://audio/lowest", 32_000, "mp4a.40.2", 30216),
        ];
        assert_eq!(
            select_bili_audio_stream(streams, Some("medium"))
                .unwrap()
                .url,
            "https://audio/medium"
        );
    }

    #[test]
    fn android_alignment_bili_dolby_missing_degrades_to_hires_before_regular_highest_bitrate() {
        let streams = vec![
            stream("https://audio/regular", 1_500_000, "mp4a.40.2", 30280),
            stream("https://audio/hires", 1_000_000, "flac", 30251),
        ];
        assert_eq!(
            select_bili_audio_stream(streams, Some("dolby"))
                .unwrap()
                .url,
            "https://audio/hires"
        );
    }

    #[test]
    fn android_alignment_bili_realistic_bitrates_follow_android_low_band() {
        let streams = vec![
            stream("https://audio/lowest", 48_000, "mp4a.40.2", 30216),
            stream("https://audio/medium", 92_000, "mp4a.40.2", 30232),
            stream("https://audio/high", 200_000, "mp4a.40.2", 30280),
        ];
        assert_eq!(
            select_bili_audio_stream(streams.clone(), Some("high"))
                .unwrap()
                .url,
            "https://audio/high"
        );
        assert_eq!(
            select_bili_audio_stream(streams.clone(), Some("medium"))
                .unwrap()
                .url,
            "https://audio/medium"
        );
        assert_eq!(
            select_bili_audio_stream(streams, Some("low")).unwrap().url,
            "https://audio/medium"
        );
    }

    #[test]
    fn android_alignment_bili_candidates_preserve_selected_cdn_metadata() {
        let mut selected = stream("https://audio/medium", 132_000, "mp4a.40.2", 30232);
        selected.candidate_urls.push("https://backup/medium".into());
        let lower = stream("https://audio/low", 64_000, "mp4a.40.2", 30216);
        let candidates = build_bili_audio_candidates(&[selected, lower]);
        assert_eq!(candidates.len(), 3);
        assert_eq!(candidates[1].url, "https://backup/medium");
        assert_eq!(candidates[1].quality_key, "medium");
        assert_eq!(candidates[1].bandwidth, 132_000);
        assert_eq!(candidates[2].quality_key, "low");
        assert_eq!(candidates[2].mime_type, "audio/mp4");
    }
}
