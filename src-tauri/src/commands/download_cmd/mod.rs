use crate::settings::store::DEFAULT_DOWNLOAD_NAME_TEMPLATE;
use crate::state::AppState;
use futures_util::StreamExt;
use neri_common::error::{AppError, AppResult};
use neri_library::lyrics::manager::LyricsManager;
use neri_library::lyrics::parser::LyricLine;
use neri_model::ServerSongRef;
use neri_platform::api::subsonic::resource;
use neri_platform::api::transport::FallbackHttp;
use neri_platform::api::youtube::client::YtStreamType;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::io::AsyncWriteExt;

mod extension;
pub(crate) mod handover;
mod parallel_range;
mod publish;
pub(crate) use parallel_range::parse_content_range;
mod recovery;
mod reservation;
mod resume;
mod sidecars;
mod validation;

use extension::{audio_extension, ext_from_content_type};
use reservation::{NameLock, Reservation};
use sidecars::{has_ambiguous_legacy_sidecar, remove_download_artifacts_strict};
use validation::{sweep_stale_download_markers, validate_manifest_files};

pub(crate) use neri_library::download_metadata as metadata;
use neri_library::downloads::{validate_download_audio, DownloadedTrack};
use neri_library::lyrics::lrc_text::build_translation_lrc_text;
use neri_platform::api::netease::album_placement::AlbumPlacement;

mod artwork;

pub(crate) mod catalog;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadManifestValidation {
    pub tracks: Vec<DownloadedTrack>,
    pub removed_count: usize,
    pub integrity_mismatch_count: usize,
}

/// 流式下载的空闲超时：超过该时长收不到任何数据视为连接假死。
/// 半开 TCP 下 `stream.next()` 会永久阻塞——任务卡死且因注册表判
/// "downloading" 无法重试，必须有兜底
const STREAM_STALL_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct DownloadArtifacts {
    part: Option<PathBuf>,
    /// 半截文件删掉之后才放开文件名
    reservations: Vec<Reservation>,
    /// 备好音频、标签、歌词和封面的目录，没放进下载目录就随它一起删掉
    staging: Option<tempfile::TempDir>,
}

impl Drop for DownloadArtifacts {
    fn drop(&mut self) {
        // 取消会直接丢弃 transfer future，清理不能依赖下一次网络回调
        if let Some(part) = &self.part {
            let _ = std::fs::remove_file(part);
        }
    }
}

/// 阻塞线程上的重试不会随下载任务一起停：取消后再改名，会把刚清理掉的文件又放回来
fn stop_if_cancelled(cancelled: &AtomicBool) -> std::io::Result<()> {
    if cancelled.load(Ordering::Acquire) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Interrupted,
            "Download cancelled",
        ));
    }
    Ok(())
}

/// 下载以错误结束时，是用户取消的还是真的失败。取消后先冒出来的可能是别的错误（占用、断网），以取消标志为准
fn ended_by_cancellation(cancelled: &AtomicBool, message: &str) -> bool {
    let message = message.to_lowercase();
    cancelled.load(Ordering::Acquire)
        || message.contains("cancelled")
        || message.contains("canceled")
}

fn register_download_task(
    registry: &parking_lot::Mutex<
        std::collections::HashMap<String, crate::state::DownloadTaskControl>,
    >,
    track_id: String,
    launch: impl FnOnce() -> crate::state::DownloadTaskControl,
) -> AppResult<()> {
    let mut tasks = registry.lock();
    if tasks
        .get(&track_id)
        .is_some_and(|task| !task.handle.is_finished())
    {
        return Err(AppError::Other("Track is already downloading".into()));
    }
    tasks.retain(|_, control| !control.handle.is_finished());
    // 检查和启动登记共用一把锁，第二个同曲目请求不能覆盖第一个取消句柄
    tasks.insert(track_id, launch());
    Ok(())
}

fn finish_download_task(
    registry: &parking_lot::Mutex<
        std::collections::HashMap<String, crate::state::DownloadTaskControl>,
    >,
    track_id: &str,
    identity: &Arc<AtomicBool>,
) -> Option<crate::state::DownloadTaskControl> {
    let mut tasks = registry.lock();
    if tasks
        .get(track_id)
        .is_some_and(|task| Arc::ptr_eq(&task.cancel_flag, identity))
    {
        tasks.remove(track_id)
    } else {
        None
    }
}

const YOUTUBE_RESOLVE_TIMEOUT: Duration = Duration::from_secs(18);

async fn refresh_youtube_download_source(
    app: AppHandle,
    video_id: String,
    quality: String,
    avoid_direct: bool,
) -> AppResult<recovery::Source> {
    let auth = app.state::<AppState>().auth.lock().youtube.clone();
    let playback_source = crate::settings::store::load_settings(&app)?
        .settings
        .youtube_playback_source;
    let mut last_error = None;
    for (force_refresh, require_direct) in recovery::resolve_plan(true, avoid_direct) {
        // 截止时间一并交给解析：交出直链前的尾字节探测要在它之前收尾，不能把已拿到的直链拖到超时
        let deadline = tokio::time::Instant::now() + YOUTUBE_RESOLVE_TIMEOUT;
        let result = tokio::time::timeout_at(
            deadline,
            neri_platform::api::youtube::playback::resolve_audio_streams_with_source(
                &video_id,
                auth.as_ref().filter(|auth| auth.has_login()),
                Some(&crate::platform_webview::youtube_host(&app)),
                force_refresh,
                avoid_direct,
                &playback_source,
                Some(deadline),
            ),
        )
        .await;
        match result {
            Ok(Ok(streams)) => {
                if let Some(stream) = recovery::select_stream(streams, &quality, require_direct) {
                    return Ok(stream);
                }
            }
            Ok(Err(error)) => last_error = Some(error),
            Err(_) => {
                last_error = Some(AppError::Other(
                    "YouTube download source resolution timed out".into(),
                ))
            }
        }
    }
    Err(last_error
        .unwrap_or_else(|| AppError::NotFound("No supported YouTube download source".into())))
}

/// 下载撞上 403 的链接交回解析端，播放和下载共用同一份拒绝记录与流缓存
fn report_rejected_youtube_download_source(app: &AppHandle, video_id: &str, url: &str) -> bool {
    let auth = app.state::<AppState>().auth.lock().youtube.clone();
    neri_platform::api::youtube::playback::report_rejected_stream(
        video_id,
        url,
        auth.as_ref().filter(|auth| auth.has_login()),
        Some(&crate::platform_webview::youtube_host(app)),
    )
}

/// 文件名 stem 的最大字节数（UTF-8）：为扩展名与 " (n)" 后缀留余量，
/// 避免超出各文件系统 255 字节单文件名 / Windows MAX_PATH 限制
const MAX_FILENAME_STEM_BYTES: usize = 180;

/// Windows 设备保留名：即使带扩展名（如 CON.mp3）也会创建失败或写入设备
const WINDOWS_RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// 按字节数截断，绝不切断多字节字符
fn truncate_at_char_boundary(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut cut = max_bytes;
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    &s[..cut]
}

/// 清理文件名中的非法字符
///
/// 覆盖：路径分隔/Windows 非法字符、控制字符（0x00-0x1F 等）、结尾的
/// `.`/空格（Windows 非法）、Windows 设备保留名（加 `_` 前缀）、
/// 180 字节截断（扩展名由调用方追加）
fn sanitize_filename(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            _ => c,
        })
        .collect();
    let cleaned = truncate_at_char_boundary(cleaned.trim(), MAX_FILENAME_STEM_BYTES)
        .trim_end_matches(['.', ' '])
        .to_string();
    // 保留名按首个 `.` 之前的 stem 判定（CON 与 CON.tail 都保留给设备）
    let stem = cleaned.split('.').next().unwrap_or("");
    let reserved = WINDOWS_RESERVED_NAMES
        .iter()
        .any(|name| stem.eq_ignore_ascii_case(name));
    if reserved {
        format!("_{cleaned}")
    } else {
        cleaned
    }
}

/// 根据模板渲染下载文件名（不含扩展名）
/// 支持占位符：{title}, {artist}, {album}, {source}, {id}, {audioId}, {subAudioId}（%%写法同）
fn render_download_filename(
    title: &str,
    artist: &str,
    album: &str,
    source: &str,
    track_id: &str,
    template: Option<&str>,
) -> String {
    let tpl = template
        .filter(|t| !t.is_empty())
        .unwrap_or(DEFAULT_DOWNLOAD_NAME_TEMPLATE);
    // audioId = 去平台前缀的 id；subAudioId = bilibili album 中的 cid（"Bilibili|<cid>"）
    let audio_id = track_id.split_once(':').map(|(_, r)| r).unwrap_or(track_id);
    let sub_audio_id = album
        .strip_prefix("Bilibili|")
        .map(|s| s.split('|').next().unwrap_or(s))
        .unwrap_or("");
    let identity = metadata::DownloadMetadata::for_track(&DownloadedTrack {
        id: track_id.to_string(),
        title: title.to_string(),
        artist: artist.to_string(),
        album: album.to_string(),
        duration_ms: 0,
        cover_url: None,
        source: source.to_string(),
        file_path: String::new(),
        file_size: 0,
        downloaded_at: 0,
    });
    let song_id = identity
        .song_id
        .map(|id| id.to_string())
        .unwrap_or_else(|| audio_id.to_string());
    let identity_hash = {
        use sha2::Digest;
        let key = identity.stable_key.as_deref().unwrap_or(track_id);
        hex::encode(sha2::Sha256::digest(key.as_bytes()))[..12].to_string()
    };
    let album = metadata::normalized_album(album);
    let source = if source == "youtube" {
        "youtubeMusic"
    } else {
        source
    };
    let rendered = tpl
        .replace("{title}", title)
        .replace("{artist}", artist)
        .replace("{album}", &album)
        .replace("{source}", source)
        .replace("{id}", &song_id)
        .replace("{audioId}", audio_id)
        .replace("{subAudioId}", sub_audio_id)
        .replace("{hash}", &identity_hash)
        .replace("%title%", title)
        .replace("%artist%", artist)
        .replace("%album%", &album)
        .replace("%source%", source)
        .replace("%id%", &song_id)
        .replace("%audioId%", audio_id)
        .replace("%subAudioId%", sub_audio_id)
        .replace("%hash%", &identity_hash);
    // 折叠占位符替换为空后残留的多余分隔符与空括号（SC-5）
    let rendered = collapse_empty_name_separators(&rendered);
    let sanitized = sanitize_filename(&rendered);
    if sanitized.is_empty() {
        sanitize_filename(title)
    } else {
        sanitized
    }
}

/// 清理占位符替换后残留的空括号、连续分隔符与首尾分隔符
fn collapse_empty_name_separators(s: &str) -> String {
    let mut out = s.to_string();
    // 移除空的 []/() 及其内部空白
    for _ in 0..3 {
        out = out.replace("[]", "").replace("()", "");
        out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    // 折叠连续 " - " 分隔符并去首尾分隔符/空白
    while out.contains("-  -") || out.contains("- -") {
        out = out.replace("-  -", "-").replace("- -", "-");
    }
    out.trim()
        .trim_matches(|c| c == '-' || c == ' ')
        .trim()
        .to_string()
}

fn extract_netease_id(track_id: &str) -> Option<u64> {
    track_id
        .strip_prefix("netease:")
        .and_then(|id| id.parse::<u64>().ok())
}

fn extract_qq_song_mid(track_id: &str) -> Option<&str> {
    track_id.strip_prefix("qq:").filter(|id| !id.is_empty())
}

async fn fetch_original_download_lyrics(
    client: &reqwest::Client,
    track: &DownloadedTrack,
) -> Option<(String, Option<String>, Option<String>)> {
    let acceptable = |content: &str| {
        let lines = neri_library::lyrics::parser::parse_auto(content);
        !lines.is_empty()
            && neri_library::lyrics::manager::lyrics_duration_acceptable(&lines, track.duration_ms)
    };
    if let Some(id) = extract_netease_id(&track.id) {
        let netease = neri_platform::api::netease::client::NeteaseClient::new(client);
        let bundle = tokio::time::timeout(Duration::from_secs(15), netease.get_lyrics(id))
            .await
            .ok()?
            .ok()?;
        let original = bundle
            .yrc
            .filter(|content| acceptable(content))
            .or_else(|| bundle.lrc.filter(|content| acceptable(content)))?;
        let translation = bundle
            .ytlrc
            .filter(|content| !content.trim().is_empty())
            .or_else(|| bundle.tlyric.filter(|content| !content.trim().is_empty()));
        Some((
            original,
            translation,
            bundle.romalrc.filter(|content| !content.trim().is_empty()),
        ))
    } else if let Some(mid) = extract_qq_song_mid(&track.id) {
        let qq = neri_platform::api::qq::client::QqMusicClient::new(client);
        let (original, translation) =
            tokio::time::timeout(Duration::from_secs(15), qq.get_lyrics(mid))
                .await
                .ok()?
                .ok()?;
        Some((
            original.filter(|content| acceptable(content))?,
            translation.filter(|content| !content.trim().is_empty()),
            None,
        ))
    } else {
        None
    }
}

/// 音频已经下好了，不能为了几个标签一直等
const ALBUM_PLACEMENT_TIMEOUT: Duration = Duration::from_secs(5);

/// 查不到、超时或来自其他平台时标签照写，下载不算失败
async fn fetch_album_placement(client: &reqwest::Client, track_id: &str) -> Option<AlbumPlacement> {
    let id = extract_netease_id(track_id)?;
    let netease = neri_platform::api::netease::client::NeteaseClient::new(client);
    match tokio::time::timeout(ALBUM_PLACEMENT_TIMEOUT, netease.get_album_placement(id)).await {
        Ok(Ok(placement)) => placement,
        Ok(Err(error)) => {
            log::warn!(target: "download", "album placement lookup failed: {error}");
            None
        }
        Err(_) => {
            log::warn!(target: "download", "album placement lookup timed out");
            None
        }
    }
}

/// 自建服务器和模组的歌本来就可能没有封面，给的也可能是空的或坏的
fn is_optional_cover(url: &str) -> bool {
    resource::is_server_resource(url) || neri_platform::api::mod_media::is_cover(url)
}

/// 可以没有的封面没取到就不要求嵌入，原文件自带的封面保持不变
fn embeddable_metadata(metadata: &metadata::DownloadMetadata) -> metadata::DownloadMetadata {
    let mut embeddable = metadata.clone();
    if metadata.cover_path.is_none() && metadata.cover_url.as_deref().is_some_and(is_optional_cover)
    {
        embeddable.cover_url = None;
    }
    embeddable
}

async fn write_download_sidecars(
    app: &AppHandle,
    client: &reqwest::Client,
    file_path: &std::path::Path,
    track: &DownloadedTrack,
    metadata: &mut metadata::DownloadMetadata,
    require_cover: bool,
) -> AppResult<()> {
    let root = file_path
        .parent()
        .ok_or_else(|| AppError::Metadata("下载路径无效".into()))?;
    let stem = file_path
        .file_stem()
        .ok_or_else(|| AppError::Metadata("下载文件名无效".into()))?
        .to_string_lossy();
    let lyrics_dir = root.join("Lyrics");
    let covers_dir = root.join("Covers");
    std::fs::create_dir_all(&lyrics_dir)?;
    std::fs::create_dir_all(&covers_dir)?;
    let fetch_cover = async {
        match track
            .cover_url
            .as_deref()
            .filter(|url| !url.trim().is_empty())
        {
            Some(url) => match artwork::fetch_cover(&cover_client(app, client, url), url).await {
                Ok(cover) => Ok(Some(cover)),
                // 不能因为封面丢掉已经下好的音频
                Err(error) if !require_cover || is_optional_cover(url) => {
                    log::warn!(target: "download", "optional download cover failed: {error}");
                    Ok(None)
                }
                Err(error) => Err(error),
            },
            None => Ok(None),
        }
    };
    let fetch_lyrics = async {
        let lyrics_manager = LyricsManager::new(client);
        let youtube_video_id = track
            .id
            .strip_prefix("youtube:")
            .filter(|id| !id.is_empty());
        let original_bundle = fetch_original_download_lyrics(client, track).await;
        let lyrics = if let Some((original, _, _)) = &original_bundle {
            neri_library::lyrics::parser::parse_auto(original)
        } else if ServerSongRef::from_track_id(&track.id).is_some() {
            server_download_lyrics(app, track).await
        } else {
            tokio::time::timeout(
                Duration::from_secs(60),
                lyrics_manager.fetch_lyrics(
                    &track.title,
                    &track.artist,
                    track.duration_ms / 1000,
                    None,
                    extract_netease_id(&track.id),
                    extract_qq_song_mid(&track.id),
                    youtube_video_id,
                ),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .map(|fetched| fetched.lines)
            .unwrap_or_default()
        };
        Ok::<_, AppError>((original_bundle, lyrics))
    };
    let fetch_placement = async {
        // 关掉元数据补齐时不写标签，不用查
        if !require_cover {
            return Ok(None);
        }
        Ok(fetch_album_placement(client, &track.id).await)
    };
    let (cover, (original_bundle, lyrics), placement) =
        tokio::try_join!(fetch_cover, fetch_lyrics, fetch_placement)?;
    metadata.album_placement = placement;
    if let Some(lrc_text) = original_bundle
        .as_ref()
        .map(|bundle| bundle.0.clone())
        .or_else(|| metadata::original_lyrics(&lyrics))
    {
        let lrc_path = lyrics_dir.join(format!("{stem}.lrc"));
        neri_common::fsutil::atomic_write(&lrc_path, lrc_text.as_bytes())?;
        metadata.lyric_path = Some(lrc_path.to_string_lossy().to_string());
        metadata.original_lyric = Some(lrc_text);
    }
    if let Some(tlrc_text) = original_bundle
        .as_ref()
        .and_then(|bundle| bundle.1.clone())
        .or_else(|| build_translation_lrc_text(&lyrics))
    {
        let tlrc_path = lyrics_dir.join(format!("{stem}_trans.lrc"));
        neri_common::fsutil::atomic_write(&tlrc_path, tlrc_text.as_bytes())?;
        metadata.translated_lyric_path = Some(tlrc_path.to_string_lossy().to_string());
        metadata.original_translated_lyric = Some(tlrc_text);
    }
    if let Some(roman_text) = original_bundle
        .as_ref()
        .and_then(|bundle| bundle.2.clone())
        .or_else(|| metadata::romanized_lyrics(&lyrics))
    {
        let roman_path = lyrics_dir.join(format!("{stem}_roma.lrc"));
        neri_common::fsutil::atomic_write(&roman_path, roman_text.as_bytes())?;
        metadata.romanized_lyric_path = Some(roman_path.to_string_lossy().to_string());
        metadata.original_romanized_lyric = Some(roman_text);
    }
    if let Some((bytes, ext)) = cover {
        let key = metadata.stable_key.as_deref().unwrap_or(&track.id);
        let cover_path = covers_dir.join(format!("{stem}-{}.{ext}", metadata::cover_suffix(key)));
        neri_common::fsutil::atomic_write(&cover_path, &bytes)?;
        metadata.cover_path = Some(cover_path.to_string_lossy().to_string());
    }
    Ok(())
}

/// 自建服务器的封面要用它自己的通路取，不管音频来自哪里
fn cover_client(app: &AppHandle, media: &reqwest::Client, url: &str) -> reqwest::Client {
    if resource::is_server_resource(url) {
        super::player_cmd::media_client(&app.state::<AppState>(), url)
    } else {
        media.clone()
    }
}

async fn server_download_lyrics(app: &AppHandle, track: &DownloadedTrack) -> Vec<LyricLine> {
    let state = app.state::<AppState>();
    let query = super::subsonic_cmd::LyricsQuery {
        track_id: &track.id,
        title: &track.title,
        artist: &track.artist,
        album: &track.album,
        duration_ms: track.duration_ms,
        prefer_word_timed: true,
    };
    let fetched = tokio::time::timeout(
        Duration::from_secs(60),
        super::subsonic_cmd::server_lyrics(&state, query),
    )
    .await;
    fetched
        .ok()
        .and_then(Result::ok)
        .map(|fetched| fetched.lines)
        .unwrap_or_default()
}

/// 获取下载目录，不存在则创建
/// 如果提供了 custom_dir 且有效，则使用自定义目录；否则 fallback 到默认目录
fn downloads_dir(app: &AppHandle, custom_dir: Option<&str>) -> AppResult<PathBuf> {
    let dir = if let Some(cd) = custom_dir {
        if !cd.is_empty() {
            let p = PathBuf::from(cd);
            // 旧版本把网络共享存成了相对路径（UNC\server\share），照用会落到程序的工作目录里；
            // 和打不开的目录一样回退并提示，用户重新选一次即可
            if !p.is_absolute() || !p.exists() {
                if p.is_absolute() && std::fs::create_dir_all(&p).is_ok() {
                    return Ok(p);
                }
                // 创建失败(U盘拔出/权限变更): 静默回退默认目录会让用户以为文件落在
                // 所选目录、实际散落 AppData。回退前告知前端（DL-11）
                let _ = app.emit(
                    "download-dir-fallback",
                    serde_json::json!({ "requestedDir": cd }),
                );
            } else {
                return Ok(p);
            }
        }
        // 空字符串或无效路径，fallback
        default_downloads_dir(app)?
    } else {
        default_downloads_dir(app)?
    };
    if !dir.exists() {
        std::fs::create_dir_all(&dir).map_err(AppError::Io)?;
    }
    Ok(dir)
}

/// 默认下载目录
pub(super) fn default_downloads_dir(app: &AppHandle) -> AppResult<PathBuf> {
    if let Some(music) = dirs_next::audio_dir() {
        Ok(music.join("NeriPlayer"))
    } else {
        legacy_downloads_dir(app)
    }
}

pub(super) fn legacy_downloads_dir(app: &AppHandle) -> AppResult<PathBuf> {
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|e| AppError::Other(e.to_string()))?
        .join("downloads"))
}

/// 验证并设置下载目录
#[tauri::command]
pub async fn set_download_dir(app: AppHandle, path: String) -> AppResult<String> {
    // 网络盘可能很慢，不占用异步线程
    tokio::task::spawn_blocking(move || {
        let chosen = prepare_download_dir(std::path::Path::new(&path))?;
        crate::startup::asset_scope::allow_folder(&app, std::path::Path::new(&chosen));
        Ok(chosen)
    })
    .await
    .map_err(|e| AppError::Other(e.to_string()))?
}

/// 创建目录并确认可写，返回规范化路径
fn prepare_download_dir(path: &std::path::Path) -> AppResult<String> {
    if !path.is_absolute() {
        return Err(AppError::Other(
            "Download directory must be an absolute path".into(),
        ));
    }
    std::fs::create_dir_all(path)
        .map_err(|e| AppError::Other(format!("Cannot create directory: {}", e)))?;
    if !crate::settings::media_cache::is_writable_dir(path) {
        return Err(AppError::Other("Directory is not writable".into()));
    }
    Ok(crate::settings::media_cache::normalized(path)
        .to_string_lossy()
        .into_owned())
}

/// 获取默认下载目录路径
#[tauri::command]
pub async fn get_default_download_dir(app: AppHandle) -> AppResult<String> {
    let dir = default_downloads_dir(&app)?;
    Ok(dir.to_string_lossy().to_string())
}

/// 下载并发信号量（进程级，上限 8，对齐 Android DownloadParallelism）
fn download_semaphore() -> &'static tokio::sync::Semaphore {
    static SEM: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SEM.get_or_init(|| tokio::sync::Semaphore::new(8))
}

/// 服务器限流时愿意原地等的最长时间
const MAX_REQUESTED_WAIT: Duration = Duration::from_secs(60);

fn should_retry_plain_download(error: &AppError) -> bool {
    match error {
        error if resource::is_transient_failure(error) => true,
        AppError::Api(message) => message
            .strip_prefix("HTTP ")
            .and_then(|status| status.split_ascii_whitespace().next())
            .and_then(|status| status.parse::<u16>().ok())
            .is_some_and(|status| matches!(status, 408 | 425 | 429 | 500..=599)),
        AppError::Network(error) => error.is_connect() || error.is_timeout() || error.is_body(),
        AppError::Other(message) => {
            message.starts_with("Download stalled:")
                || message.starts_with(recovery::RANGE_INTERRUPTED)
                || message.starts_with(recovery::RANGE_INTEGRITY)
        }
        _ => false,
    }
}

async fn retry_plain_download<T, D, DF>(
    source: recovery::Source,
    cancel: &Arc<AtomicBool>,
    delay_unit: Duration,
    mut download: D,
) -> AppResult<T>
where
    D: FnMut(recovery::Source) -> DF,
    DF: std::future::Future<Output = AppResult<T>>,
{
    for attempt in 0..3 {
        match recovery::cancellable(cancel, download(source.clone())).await {
            Ok(result) => return Ok(result),
            Err(error) if attempt < 2 && should_retry_plain_download(&error) => {
                let requested = resource::requested_wait(&error).unwrap_or_default();
                // 等待期间占着一个下载名额，要等太久就先报失败，由用户决定什么时候再下
                if requested > MAX_REQUESTED_WAIT {
                    return Err(error);
                }
                let wait = delay_unit.saturating_mul(1 << attempt).max(requested);
                log::warn!(target: "download", "transient download failure, retry {} in {wait:?}: {}", attempt + 1, error);
                recovery::cancellable(cancel, async {
                    tokio::time::sleep(wait).await;
                    Ok(())
                })
                .await?;
            }
            Err(error) => return Err(error),
        }
    }
    unreachable!("the third download attempt returns its result")
}

/// 旧版下载清单位置（始终在默认下载目录，与自定义目录无关），仅用于一次性导入
fn legacy_manifest_path(app: &AppHandle) -> AppResult<PathBuf> {
    Ok(legacy_downloads_dir(app)?.join("manifest.json"))
}

fn catalog_database(app: &AppHandle) -> AppResult<&'static neri_library::db::UserDatabase> {
    let database = neri_library::db::user_db()?;
    catalog::ensure_imported(database, &legacy_manifest_path(app)?)?;
    Ok(database)
}

fn download_sidecar_path(audio_path: &std::path::Path, suffix: &str) -> Option<PathBuf> {
    let file_name = audio_path.file_name()?;
    let mut sidecar_name = file_name.to_os_string();
    sidecar_name.push(format!(".{suffix}"));
    Some(audio_path.with_file_name(sidecar_name))
}

fn reserve_path_for(audio_path: &std::path::Path) -> Option<PathBuf> {
    download_sidecar_path(audio_path, "reserve")
}

fn path_exists_including_broken_symlink(path: &std::path::Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// 保留文件名时不算碰撞的、本任务自己的文件，否则同一首歌会被挤成 "(2)"
#[derive(Default, Clone, Copy)]
struct OwnFiles<'a> {
    /// 按内容改扩展名重新保留时，原来的保留标记
    reservation: Option<&'a std::path::Path>,
    /// 重新下载时即将被换掉的旧音频
    previous: Option<&'a std::path::Path>,
}

/// 保留按主文件名生效（封面、歌词按它命名），与扩展名无关
fn reserve_download_path(
    dir: &std::path::Path,
    base_name: &str,
    ext: &str,
    own: OwnFiles<'_>,
) -> AppResult<(PathBuf, Reservation)> {
    static LOCK: std::sync::OnceLock<parking_lot::Mutex<()>> = std::sync::OnceLock::new();
    let _guard = LOCK.get_or_init(|| parking_lot::Mutex::new(())).lock();
    let names = NameLock::acquire(dir);
    let mut file_path = dir.join(format!("{base_name}.{ext}"));
    let mut collision_suffix = 2_u32;
    loop {
        let replaces = |path: &std::path::Path| {
            own.previous
                .is_some_and(|previous| publish::is_same_entry(previous, path))
        };
        if (path_exists_including_broken_symlink(&file_path) && !replaces(&file_path))
            || has_ambiguous_legacy_sidecar(&file_path, own.previous)
            || std::fs::read_dir(dir).is_ok_and(|entries| {
                entries.flatten().any(|entry| {
                    let candidate = entry.path();
                    candidate.extension().is_some_and(|ext| ext == "reserve")
                        && own.reservation != Some(candidate.as_path())
                        && candidate
                            .file_stem()
                            .map(std::path::Path::new)
                            .and_then(std::path::Path::file_stem)
                            == file_path.file_stem()
                        && !names.clear_abandoned(&candidate)
                })
            })
        {
            file_path = dir.join(format!("{base_name} ({collision_suffix}).{ext}"));
            collision_suffix += 1;
            if collision_suffix > 1_000 {
                return Err(AppError::Other("Too many filename collisions".into()));
            }
            continue;
        }
        let Some(candidate_reserve) = reserve_path_for(&file_path) else {
            return Err(AppError::Other("无法为下载文件创建保留标记".into()));
        };
        match Reservation::create(candidate_reserve) {
            Ok(reservation) => return Ok((file_path, reservation)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                file_path = dir.join(format!("{base_name} ({collision_suffix}).{ext}"));
                collision_suffix += 1;
                if collision_suffix > 1_000 {
                    return Err(AppError::Other("Too many filename collisions".into()));
                }
            }
            Err(e) => return Err(AppError::Io(e)),
        }
    }
}

/// 读取下载目录；数据库不可用时报错，绝不能当成空表（后续写入会抹掉全部下载记录）
fn read_manifest(app: &AppHandle) -> AppResult<Vec<DownloadedTrack>> {
    catalog_database(app)?.read(catalog::load_from)
}

/// 整表替换下载目录（单事务提交，不会留下半截清单）
fn write_manifest(app: &AppHandle, tracks: &[DownloadedTrack]) -> AppResult<()> {
    catalog_database(app)?.write(|transaction| catalog::save_into(transaction, tracks))
}

fn manifest_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    match LOCK.get_or_init(|| std::sync::Mutex::new(())).lock() {
        Ok(guard) => guard,
        Err(poisoned) => {
            log::warn!(target: "download", "manifest lock was poisoned, recovering");
            poisoned.into_inner()
        }
    }
}

pub(crate) fn edit_download_metadata(
    app: &AppHandle,
    audio: &std::path::Path,
    title: &str,
    artist: &str,
    album: &str,
    edit: impl FnOnce() -> AppResult<()>,
) -> AppResult<()> {
    let _guard = manifest_lock();
    let mut tracks = read_manifest(app)?;
    let canonical = audio.canonicalize()?;
    let index = tracks.iter().position(|track| {
        std::path::Path::new(&track.file_path)
            .canonicalize()
            .ok()
            .as_ref()
            == Some(&canonical)
    });
    let backup = if index.is_some() {
        let directory = audio
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join(".tmp");
        std::fs::create_dir_all(&directory)?;
        let backup = tempfile::Builder::new()
            .prefix("tag-backup-")
            .suffix(".part")
            .tempfile_in(directory)?;
        std::fs::copy(audio, backup.path())?;
        backup.as_file().sync_all()?;
        Some(backup)
    } else {
        None
    };
    let sidecar = metadata::metadata_path(audio)
        .ok_or_else(|| AppError::Metadata("本地文件名无效".into()))?;
    let previous_sidecar = if index.is_some() {
        match std::fs::read(&sidecar) {
            Ok(contents) => Some(contents),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(AppError::Io(error)),
        }
    } else {
        None
    };
    let result = (|| {
        edit()?;
        if let Some(index) = index {
            let track = &mut tracks[index];
            track.title = title.to_string();
            track.artist = artist.to_string();
            track.album = album.to_string();
            track.file_size = std::fs::metadata(audio)?.len();
            write_manifest(app, &tracks)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        if let Some(backup) = backup {
            metadata::replace_audio(backup, audio, || Ok(()))
                .map_err(|restore| AppError::Other(format!("{error}; 音频回滚失败: {restore}")))?;
            if let Some(contents) = previous_sidecar {
                neri_common::fsutil::atomic_write(&sidecar, contents).map_err(|restore| {
                    AppError::Other(format!("{error}; 元信息回滚失败: {restore}"))
                })?;
            } else if let Err(restore) = std::fs::remove_file(&sidecar) {
                if restore.kind() != std::io::ErrorKind::NotFound {
                    return Err(AppError::Other(format!(
                        "{error}; 元信息回滚失败: {restore}"
                    )));
                }
            }
        }
        return Err(error);
    }
    if index.is_some() {
        let _ = app.emit("downloads-changed", ());
    }
    Ok(())
}

/// 只按时间节流：按字节数触发的话，网速越快下载页重绘越频繁。收完的那次总要发出
fn progress_due(received: u64, total: Option<u64>, since_last: Duration) -> bool {
    total.is_some_and(|total| received >= total) || since_last >= Duration::from_millis(200)
}

fn emit_download_progress(
    app: &AppHandle,
    track_id: &str,
    status: &str,
    message: Option<&str>,
    file_size: Option<u64>,
    downloaded_bytes: Option<u64>,
    total_bytes: Option<u64>,
) {
    let mut payload = serde_json::json!({
        "trackId": track_id,
        "status": status,
    });
    if let Some(msg) = message {
        payload["message"] = serde_json::Value::String(msg.to_string());
    }
    if let Some(size) = file_size {
        payload["fileSize"] = serde_json::json!(size);
    }
    if let Some(downloaded) = downloaded_bytes {
        payload["downloadedBytes"] = serde_json::json!(downloaded);
    }
    if let Some(total) = total_bytes {
        payload["totalBytes"] = serde_json::json!(total);
    }
    let _ = app.emit("download-progress", payload);
}

// 播放/下载编排函数的参数都是相互独立的运行时上下文，聚成结构体只是换个地方堆字段
#[allow(clippy::too_many_arguments)]
async fn perform_download(
    app: AppHandle,
    client: reqwest::Client,
    cancel_flag: Arc<AtomicBool>,
    url: String,
    track_id: String,
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
    cover_url: Option<String>,
    source: String,
    download_dir: Option<String>,
    name_template: Option<String>,
    stream_type: YtStreamType,
    hls_http: FallbackHttp,
    expected_content_length: Option<u64>,
    expected_content_md5: Option<String>,
    replace_existing: bool,
    resume: Arc<resume::ResumeSlot>,
) -> AppResult<DownloadedTrack> {
    if cancel_flag.load(Ordering::Relaxed) {
        return Err(AppError::Other("Download cancelled".into()));
    }
    // 检查是否已下载
    let existing = {
        let _manifest_guard = manifest_lock();
        read_manifest(&app)?
    };
    let previous = existing
        .into_iter()
        .find(|track| track.id == track_id)
        .map(|track| PathBuf::from(track.file_path));
    if previous.is_some() && !replace_existing {
        emit_download_progress(&app, &track_id, "already_exists", None, None, None, None);
        return Err(AppError::Other("Track already downloaded".into()));
    }

    let referer = super::player_cmd::playback_referer(&url);

    // YouTube googlevideo CDN 校验拉流 UA 与直链 `c=` 客户端一致, 不一致 403;
    // 故 googlevideo 直链按客户端选匹配 UA, 其它平台用桌面 Chrome UA (对齐 player_cmd)
    let user_agent = if url.contains("googlevideo.com") || url.contains("youtube.com") {
        neri_platform::api::youtube::playback::stream_user_agent_for_url(&url)
    } else {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36"
    };

    // 带 lmt/clen 的 googlevideo 签名直链分块并发下载，其余直链仍是一次整文件 GET；两者都能接上次的前缀
    let parallel_total = (stream_type == YtStreamType::Direct)
        .then(|| parallel_range::signed_googlevideo_total(&url))
        .flatten();
    let resume_from = resume.peek();
    let resp = if stream_type == YtStreamType::Hls || parallel_total.is_some() {
        None
    } else {
        Some(resume::start_direct(&client, &url, referer, user_agent, resume_from.as_ref()).await?)
    };
    let offset = match (&resp, &resume_from) {
        (Some(start), _) => start.offset(),
        (None, Some(previous)) if parallel_total.is_some() => {
            resume::resumable_bytes(previous, &url).unwrap_or(0)
        }
        _ => 0,
    };

    if cancel_flag.load(Ordering::Relaxed) {
        return Err(AppError::Other("Download cancelled".into()));
    }

    // 从 Content-Type 推断扩展名；分块下载没有整文件响应，看直链的 mime 参数
    let content_type = resp
        .as_ref()
        .and_then(resume::DirectStart::response)
        .and_then(|response| response.headers().get("content-type"))
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        .or_else(|| resume::query_value(&url, "mime"))
        .unwrap_or_else(|| "audio/mpeg".into());
    let (etag, last_modified) = match resp.as_ref().and_then(resume::DirectStart::response) {
        Some(response) => resume::validators(response),
        None => (None, None),
    };
    let served_from = resp.as_ref().and_then(resume::DirectStart::served_from);
    let total_bytes = resp
        .as_ref()
        .map_or(parallel_total, resume::DirectStart::total);
    let ext = if stream_type == YtStreamType::Hls {
        "m4a"
    } else {
        ext_from_content_type(&content_type)
    };
    // 音源刚解析过，这时读还在缓存里；等下载完再问，服务器可能已经断开
    let registered_suffix =
        super::subsonic_cmd::registered_suffix(&app.state::<AppState>(), &track_id).await;

    // 构造文件名：使用模板
    let base_name = render_download_filename(
        &title,
        &artist,
        &album,
        &source,
        &track_id,
        name_template.as_deref(),
    );

    let dir = downloads_dir(&app, download_dir.as_deref())?;
    std::fs::create_dir_all(dir.join(".tmp"))?;
    // 每次下载开始顺带清扫目标目录的崩溃遗留 .part 和 .reserve: validate 的 sweep
    // 集合拿不到前端配置的自定义目录, 自定义目录首次下载即崩溃会残留标记（DL-9）
    {
        let _manifest_guard = manifest_lock();
        publish::recover_interrupted(&dir, &read_manifest(&app)?);
    }
    let swept = sweep_stale_download_markers(std::iter::once(dir.clone()));
    if swept > 0 {
        log::info!(target: "download", "swept {} stale download markers in target dir", swept);
    }
    // 同名碰撞：除了重新下载要换掉的旧文件，目标文件若已存在则必属于其它曲目、
    // 用户自己或历史遗留。用独立 .reserve 文件做原子保留，
    // 避免两个渲染名相同的并发任务选到同一最终名后互相覆盖或争用同一 .part
    // .reserve 不会成为 rename 目标，兼容 Windows 对目标已存在的限制
    let own_files = OwnFiles {
        reservation: None,
        previous: previous.as_deref(),
    };
    let (mut target_path, reservation) = reserve_download_path(&dir, &base_name, ext, own_files)?;
    let reserve_path = reservation.path().to_path_buf();
    let mut artifacts = DownloadArtifacts {
        reservations: vec![reservation],
        part: None,
        staging: None,
    };
    // 先写 `<final>.part` 临时文件，在 .tmp 里备齐后才放到最终位置：
    // 失败/取消/崩溃只会留下可识别清扫的文件，不会产生半截"成品"，也不会动已有的文件
    let part_path = {
        let mut name = target_path
            .file_name()
            .map(|n| n.to_os_string())
            .unwrap_or_default();
        name.push(".part");
        dir.join(".tmp").join(name)
    };
    let mut file = if stream_type == YtStreamType::Hls {
        None
    } else {
        let file = resume::open_part(&resume, &part_path, offset).await?;
        artifacts.part = Some(part_path.clone());
        Some(file)
    };

    let mut stream = resp
        .and_then(resume::DirectStart::into_response)
        .map(reqwest::Response::bytes_stream);
    emit_download_progress(
        &app,
        &track_id,
        "downloading",
        None,
        None,
        Some(offset),
        total_bytes,
    );
    let parallel = parallel_total.map(|total| parallel_range::ParallelJob {
        client: &client,
        url: &url,
        referer,
        user_agent,
        total,
        tuning: parallel_range::TUNING,
        durable: std::sync::atomic::AtomicU64::new(offset),
        last_modified: parking_lot::Mutex::new(
            resume_from
                .as_ref()
                .filter(|_| offset > 0)
                .and_then(|previous| previous.last_modified.clone()),
        ),
    });
    let mut file_size = offset;
    let mut last_emit_at = Instant::now() - Duration::from_millis(500);
    let mut emit_progress = |received: u64| {
        if progress_due(received, total_bytes, last_emit_at.elapsed()) {
            emit_download_progress(
                &app,
                &track_id,
                "downloading",
                None,
                None,
                Some(received),
                total_bytes,
            );
            last_emit_at = Instant::now();
        }
    };
    // 集中收敛写入阶段的所有失败出口，统一在块外清理 .part
    let stream_outcome: AppResult<u64> = if stream_type == YtStreamType::Hls {
        drop(file.take());
        neri_playback::hls::download_hls_to_file(
            hls_http,
            url.clone(),
            part_path.clone(),
            cancel_flag.clone(),
        )
        .await
    } else if let Some(job) = &parallel {
        let written = job
            .transfer(
                offset,
                file.as_mut().expect("parallel download file"),
                &mut emit_progress,
            )
            .await;
        written
            .map(|()| job.total)
            .map_err(parallel_range::SliceError::into_app_error)
    } else {
        async {
            // 续传时前缀已经是完整文件就没有响应体可读
            while let Some(stream) = stream.as_mut() {
                // 空闲超时兜底：半开 TCP 下 next() 会永久挂起（见 STREAM_STALL_TIMEOUT）
                let next = match tokio::time::timeout(STREAM_STALL_TIMEOUT, stream.next()).await {
                    Ok(item) => item,
                    Err(_) => {
                        return Err(AppError::Other(
                            "Download stalled: no data received for 30s".into(),
                        ));
                    }
                };
                let Some(chunk) = next else { break };
                if cancel_flag.load(Ordering::Relaxed) {
                    return Err(AppError::Other("Download cancelled".into()));
                }
                let chunk = chunk.map_err(|error| AppError::Network(error.without_url()))?;
                if chunk.is_empty() {
                    continue;
                }
                file.as_mut()
                    .expect("direct download file")
                    .write_all(&chunk)
                    .await?;
                file_size += chunk.len() as u64;
                emit_progress(file_size);
            }
            file.as_mut().expect("direct download file").flush().await?;

            if cancel_flag.load(Ordering::Relaxed) {
                return Err(AppError::Other("Download cancelled".into()));
            }
            if file_size == 0 {
                return Err(AppError::Audio("Empty audio data received".into()));
            }
            // Content-Length 已知且实际字节数不足 => 截断流（HTTP/2 半关、代理提前 EOF、
            // CDN 改写 CL 等）。删 .part 报错, 不 rename 成品, 对齐 Android isTransferSizeComplete
            // （DL-1）。音频直链不启用压缩, 正常情况 file_size 应等于 total
            if let Some(total) = total_bytes {
                if total > 0 && file_size != total {
                    return Err(AppError::Audio(format!(
                        "下载文件不完整: 期望 {total} 字节, 实际 {file_size} 字节"
                    )));
                }
            }
            Ok(file_size)
        }
        .await
    };
    let file_size = match stream_outcome {
        Ok(size) => {
            drop(file);
            artifacts.part = Some(part_path.clone());
            size
        }
        Err(error) => {
            // 同一任务的下一次尝试（重试或刷新直链后）从这里接着下
            let (bytes, etag, last_modified, served_from) = match &parallel {
                Some(job) => (
                    job.durable.load(Ordering::Acquire),
                    None,
                    job.last_modified.lock().clone(),
                    None,
                ),
                None => (
                    file_size,
                    etag.or(resume_from
                        .filter(|_| offset > 0)
                        .and_then(|previous| previous.etag)),
                    last_modified,
                    served_from,
                ),
            };
            let checkpoint = resume::Checkpoint {
                part: part_path.clone(),
                bytes,
                url: url.clone(),
                etag,
                last_modified,
                total: total_bytes,
                served_from,
            };
            if resume::keep_after_failure(&resume, &error, file, checkpoint).await {
                artifacts.part = None;
            }
            return Err(error);
        }
    };
    let validation_path = part_path.clone();
    let validation_cancel = cancel_flag.clone();
    // 自建服务器给的是曲库登记的大小，文件改过而曲库还没重新扫描时是旧的；响应自己报了长度就以响应为准
    let registered_length_only = ServerSongRef::from_track_id(&track_id).is_some();
    let source_length = expected_content_length.filter(|_| {
        stream_type == YtStreamType::Direct && !(registered_length_only && total_bytes.is_some())
    });
    let validation = tokio::task::spawn_blocking(move || {
        validate_download_audio(
            &validation_path,
            source_length,
            expected_content_md5.as_deref(),
            duration_ms,
            &validation_cancel,
        )
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))
    .and_then(|result| result);
    let verified_duration_ms = match validation {
        Ok(duration) => duration,
        Err(error) => {
            let _ = tokio::fs::remove_file(&part_path).await;
            return Err(error);
        }
    };
    let duration_ms = if verified_duration_ms > 0 {
        verified_duration_ms
    } else {
        duration_ms
    };
    // 扩展名按实际内容定：HLS 拼出来的是 AAC 还是 MP4 要看分片；直链的 Content-Type 不可靠
    let detected_ext = if stream_type == YtStreamType::Hls {
        neri_playback::hls::detect_hls_audio_extension(&part_path).map(Some)
    } else {
        Ok(audio_extension(&part_path, registered_suffix.as_deref()))
    };
    let final_target = detected_ext.and_then(|actual_ext| match actual_ext {
        Some(actual_ext) if actual_ext != ext => {
            log::info!(
                target: "download",
                "download saved as .{actual_ext} by its content (content-type suggested .{ext})",
            );
            let own_files = OwnFiles {
                reservation: Some(&reserve_path),
                ..own_files
            };
            reserve_download_path(&dir, &base_name, actual_ext, own_files).map(Some)
        }
        _ => Ok(None),
    });
    match final_target {
        Ok(Some((actual_path, actual_reserve))) => {
            artifacts.reservations.push(actual_reserve);
            target_path = actual_path;
        }
        Ok(None) => {}
        Err(error) => return Err(error),
    }
    if cancel_flag.load(Ordering::Relaxed) {
        return Err(AppError::Other("Download cancelled".into()));
    }
    let staging = publish::staging_dir(&dir)?;
    let file_path = staging
        .path()
        .join(target_path.file_name().unwrap_or_default());
    // 取消时这里直接被丢弃，改名却可能已经完成，要先登记好由谁清理
    artifacts.staging = Some(staging);
    let (from, to, cancelled) = (part_path.clone(), file_path.clone(), cancel_flag.clone());
    tokio::task::spawn_blocking(move || {
        neri_common::fsutil::retry_while_held(|| {
            stop_if_cancelled(&cancelled)?;
            std::fs::rename(&from, &to)
        })
    })
    .await
    .unwrap_or_else(|error| Err(std::io::Error::other(error)))?;
    artifacts.part = None;

    if cancel_flag.load(Ordering::Relaxed) {
        return Err(AppError::Other("Download cancelled".into()));
    }

    emit_download_progress(
        &app,
        &track_id,
        "processing",
        None,
        None,
        Some(file_size),
        total_bytes,
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let mut track = DownloadedTrack {
        id: track_id.clone(),
        title,
        artist,
        album,
        duration_ms,
        cover_url,
        source,
        file_path: target_path.to_string_lossy().to_string(),
        file_size,
        downloaded_at: now,
    };
    let mut metadata = metadata::DownloadMetadata::for_track(&track);
    let settings = crate::settings::store::load_settings(&app)?.settings;
    if let Err(e) = write_download_sidecars(
        &app,
        &client,
        &file_path,
        &track,
        &mut metadata,
        settings.download_auto_fill_metadata,
    )
    .await
    {
        if settings.download_auto_fill_metadata {
            return Err(e);
        }
        log::warn!(
            target: "download",
            "write sidecars failed: track_id={}, title={}, error={}",
            track_id, track.title, e
        );
    }

    metadata.metadata_embedding_state = Some(
        if !settings.download_auto_fill_metadata {
            "USER_DISABLED"
        } else {
            let audio = file_path.clone();
            let tag_metadata = embeddable_metadata(&metadata);
            let standardized = settings.download_embed_lyrics;
            let cancelled = cancel_flag.clone();
            let prepared = tokio::task::spawn_blocking(move || {
                if !metadata::supports_audio_tags(&audio) {
                    return Ok(None);
                }
                stop_if_cancelled(&cancelled)?;
                metadata::prepare_audio_tags(&audio, &tag_metadata, standardized).map(Some)
            })
            .await
            .map_err(|error| AppError::Metadata(error.to_string()))??;
            if cancel_flag.load(Ordering::Relaxed) {
                return Err(AppError::Other("Download cancelled".into()));
            }
            if let Some(prepared) = prepared {
                let (audio, cancelled) = (file_path.clone(), cancel_flag.clone());
                tokio::task::spawn_blocking(move || {
                    metadata::replace_audio(prepared, &audio, || stop_if_cancelled(&cancelled))
                })
                .await
                .map_err(|error| AppError::Metadata(error.to_string()))??;
                "EMBEDDED_VERIFIED"
            } else {
                "UNSUPPORTED_CONTAINER"
            }
        }
        .into(),
    );
    // 旧文件可能正在播放，换之前请界面放开它，换完再从新文件接着播
    let released = match previous {
        Some(_) => {
            handover::wait_for_release(&track_id, || {
                emit_download_progress(&app, &track_id, "replacing", None, None, None, None);
            })
            .await
        }
        None => None,
    };
    // 中途没有等待点：取消要么赶在放文件之前，要么等清单写完，不会停在一半
    tokio::task::block_in_place(|| {
        let _manifest_guard = manifest_lock();
        let mut manifest = read_manifest(&app)?;
        stop_if_cancelled(&cancel_flag)?;
        if !replace_existing && manifest.iter().any(|item| item.id == track.id) {
            return Err(AppError::Other("Track already downloaded".into()));
        }
        publish::commit(
            &mut manifest,
            &file_path,
            &mut track,
            &mut metadata,
            |tracks| write_manifest(&app, tracks),
        )
    })?;
    if let Some(released) = released {
        let _ = released.send(track.file_path.clone());
    }
    let file_size = track.file_size;

    emit_download_progress(
        &app,
        &track_id,
        "complete",
        None,
        Some(file_size),
        Some(file_size),
        total_bytes.or(Some(file_size)),
    );
    Ok(track)
}

/// 下载音频文件并保存到本地。`replace_existing` 为真时是重新下载：新文件全部备好才换掉旧文件
// Tauri 命令签名由 IPC 契约决定：参数必须平铺，改成结构体会同时改掉前端调用点
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn download_track(
    app: AppHandle,
    state: State<'_, AppState>,
    url: String,
    track_id: String,
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
    cover_url: Option<String>,
    source: String,
    download_dir: Option<String>,
    name_template: Option<String>,
    stream_type: Option<YtStreamType>,
    expected_content_length: Option<u64>,
    expected_content_md5: Option<String>,
    youtube_video_id: Option<String>,
    youtube_quality: Option<String>,
    replace_existing: Option<bool>,
) -> AppResult<()> {
    let app_handle = app.clone();
    let task_track_id = track_id.clone();
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let task_cancel_flag = cancel_flag.clone();
    register_download_task(&state.download_tasks, track_id, || {
        emit_download_progress(&app, &task_track_id, "queued", None, None, None, None);
        let task_identity = task_cancel_flag.clone();
        let handle = tokio::spawn(async move {
            // 全局并发上限（对齐 Android MAX_DOWNLOAD_PARALLELISM=8）：批量下载时其余任务
            // 在此排队，避免数百并发流打崩带宽 / 触发平台风控（DL-8）
            let initial = recovery::Source {
                url,
                stream_type: stream_type.unwrap_or_default(),
                content_length: expected_content_length,
                content_md5: expected_content_md5,
            };
            let result = async {
                let _permit = recovery::cancellable(&task_cancel_flag, async {
                    download_semaphore()
                        .acquire()
                        .await
                        .map_err(|error| AppError::Other(error.to_string()))
                })
                .await?;
                emit_download_progress(
                    &app_handle,
                    &task_track_id,
                    "start",
                    None,
                    None,
                    None,
                    None,
                );
                // 各次尝试之间交接已下载的前缀，任务结束时没被接走的随它删掉
                let resume = Arc::new(resume::ResumeSlot::default());
                let transfer = |candidate: recovery::Source| {
                    // 排队或刷新直链期间路由记忆和代理设置都可能变了，每次传输按当下的直链现选客户端
                    let app_state = app_handle.state::<AppState>();
                    let client = super::player_cmd::media_client(&app_state, &candidate.url);
                    let hls_http = app_state.hls_transport();
                    perform_download(
                        app_handle.clone(),
                        client,
                        task_cancel_flag.clone(),
                        candidate.url,
                        task_track_id.clone(),
                        title.clone(),
                        artist.clone(),
                        album.clone(),
                        duration_ms,
                        cover_url.clone(),
                        source.clone(),
                        download_dir.clone(),
                        name_template.clone(),
                        candidate.stream_type,
                        hls_http,
                        candidate.content_length,
                        candidate.content_md5,
                        replace_existing.unwrap_or_default(),
                        Arc::clone(&resume),
                    )
                };
                if let Some(video_id) = youtube_video_id.filter(|_| source == "youtube") {
                    let quality = youtube_quality.unwrap_or_else(|| "high".into());
                    recovery::run(
                        initial,
                        task_cancel_flag.clone(),
                        Duration::from_secs(1),
                        |avoid_direct| {
                            refresh_youtube_download_source(
                                app_handle.clone(),
                                video_id.clone(),
                                quality.clone(),
                                avoid_direct,
                            )
                        },
                        transfer,
                        |url| report_rejected_youtube_download_source(&app_handle, &video_id, url),
                    )
                    .await
                } else {
                    retry_plain_download(
                        initial,
                        &task_cancel_flag,
                        Duration::from_secs(1),
                        transfer,
                    )
                    .await
                }
            }
            .await;

            if let Err(err) = result {
                let message = err.to_string();
                if ended_by_cancellation(&task_cancel_flag, &message) {
                    emit_download_progress(
                        &app_handle,
                        &task_track_id,
                        "cancelled",
                        None,
                        None,
                        None,
                        None,
                    );
                } else if !message.contains("Track already downloaded") {
                    emit_download_progress(
                        &app_handle,
                        &task_track_id,
                        "error",
                        Some(&message),
                        None,
                        None,
                        None,
                    );
                }
            }

            let _ = finish_download_task(
                &app_handle.state::<AppState>().download_tasks,
                &task_track_id,
                &task_identity,
            );
        });
        crate::state::DownloadTaskControl {
            cancel_flag,
            handle,
        }
    })
}

/// 列出所有已下载的曲目
#[tauri::command]
pub async fn list_downloads(app: AppHandle) -> AppResult<Vec<DownloadedTrack>> {
    Ok(validate_manifest_files(&app)?.tracks)
}

/// 校验下载清单，自动移除文件已被删除的记录；下载盘没挂载时记录原样保留
#[tauri::command]
pub async fn validate_downloads(app: AppHandle) -> AppResult<DownloadManifestValidation> {
    validate_manifest_files(&app)
}

/// 删除已下载的曲目（文件 + manifest 记录）
#[tauri::command]
pub async fn delete_download(app: AppHandle, track_id: String) -> AppResult<()> {
    let snapshot_app = app.clone();
    let snapshot_id = track_id.clone();
    let target = tokio::task::spawn_blocking(move || {
        let _guard = manifest_lock();
        read_manifest(&snapshot_app)?
            .into_iter()
            .find(|track| track.id == snapshot_id)
            .ok_or_else(|| AppError::NotFound("Download not found".into()))
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))??;
    super::player_cmd::release_player_file(
        Arc::clone(&app.state::<AppState>().player),
        target.file_path.clone(),
    )
    .await?;
    tokio::task::spawn_blocking(move || {
        let _manifest_guard = manifest_lock();
        let mut manifest = read_manifest(&app)?;
        let i = manifest
            .iter()
            .position(|track| track.id == track_id)
            .ok_or_else(|| AppError::NotFound("Download not found".into()))?;
        // 等待播放器释放期间清单可能更新，不能误删新下载的同名曲目
        if manifest[i].file_path != target.file_path
            || manifest[i].downloaded_at != target.downloaded_at
        {
            return Err(AppError::Other(
                "Downloaded track changed during deletion".into(),
            ));
        }
        let deletion =
            remove_download_artifacts_strict(std::path::Path::new(&manifest[i].file_path))?;
        manifest.remove(i);
        if let Err(error) = write_manifest(&app, &manifest) {
            deletion
                .rollback()
                .map_err(|restore| AppError::Other(format!("{error}; {restore}")))?;
            return Err(error);
        }
        deletion.commit()
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))?
}

/// 取消单个下载任务
#[tauri::command]
pub async fn cancel_download(
    app: AppHandle,
    state: State<'_, AppState>,
    track_id: String,
) -> AppResult<bool> {
    let tasks = state.download_tasks.lock();
    if let Some(control) = tasks.get(&track_id) {
        control.cancel_flag.store(true, Ordering::Relaxed);
        Ok(true)
    } else {
        let _ = app;
        Ok(false)
    }
}

/// 取消全部下载任务
#[tauri::command]
pub async fn cancel_all_downloads(app: AppHandle, state: State<'_, AppState>) -> AppResult<usize> {
    let tasks = state.download_tasks.lock();
    let cancelled = tasks.len();
    for (_track_id, control) in tasks.iter() {
        control.cancel_flag.store(true, Ordering::Relaxed);
    }
    let _ = app;
    Ok(cancelled)
}

/// 在系统文件管理器中显示并选中文件（Windows 资源管理器、macOS Finder、Linux 走 FileManager1 D-Bus 接口）
#[tauri::command]
pub async fn reveal_file(path: String) -> AppResult<()> {
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        return Err(AppError::NotFound("File not found".into()));
    }
    tauri::async_runtime::spawn_blocking(move || tauri_plugin_opener::reveal_item_in_dir(path))
        .await
        .map_err(|error| AppError::Other(error.to_string()))?
        .map_err(|error| AppError::Other(format!("reveal failed: {error}")))
}

#[cfg(test)]
mod tests {
    use super::sidecars::own_sidecars;
    use super::*;

    fn delete_download_files(audio: &std::path::Path) {
        remove_download_artifacts_strict(audio)
            .unwrap()
            .commit()
            .unwrap();
    }

    #[test]
    fn explicit_download_deletion_reports_io_errors_and_only_ignores_missing_files() {
        let root = tempfile::tempdir().unwrap();
        let audio = root.path().join("Song.aac");
        std::fs::create_dir(&audio).unwrap();
        assert!(remove_download_artifacts_strict(&audio).is_err());
        assert!(audio.is_dir());
        std::fs::remove_dir(&audio).unwrap();
        assert!(remove_download_artifacts_strict(&audio).is_ok());
        std::fs::write(&audio, b"audio").unwrap();
        std::fs::create_dir(root.path().join("Song.aac.npmeta.json")).unwrap();
        assert!(remove_download_artifacts_strict(&audio).is_err());
        assert_eq!(std::fs::read(&audio).unwrap(), b"audio");
    }

    #[test]
    fn deleting_a_legacy_download_keeps_shared_stem_lyrics_for_the_other_container() {
        let root = tempfile::tempdir().unwrap();
        let mp3 = root.path().join("Song.mp3");
        let flac = root.path().join("Song.flac");
        std::fs::write(&mp3, b"mp3").unwrap();
        std::fs::write(&flac, b"flac").unwrap();
        let directory = root.path().join("Lyrics");
        std::fs::create_dir(&directory).unwrap();
        let shared = directory.join("Song.lrc");
        std::fs::write(&shared, "[00:01.00]shared").unwrap();
        metadata::DownloadMetadata {
            lyric_path: Some(shared.to_string_lossy().into_owned()),
            original_lyric: Some("[00:01.00]shared".into()),
            ..Default::default()
        }
        .write(&mp3)
        .unwrap();
        delete_download_files(&mp3);
        assert!(!mp3.exists());
        assert!(flac.exists());
        assert!(shared.exists());
    }

    #[test]
    fn audio_delete_failure_keeps_classified_lyrics_cover_and_metadata_and_staging_can_roll_back() {
        let root = tempfile::tempdir().unwrap();
        let audio = root.path().join("Song.aac");
        std::fs::create_dir(&audio).unwrap();
        let lyrics = root.path().join("Lyrics").join("Song.lrc");
        let cover = root
            .path()
            .join("Covers")
            .join(format!("Song-{}.jpg", metadata::cover_suffix("42|album|")));
        let mut metadata = metadata::DownloadMetadata {
            stable_key: Some("42|album|".into()),
            lyric_path: Some(lyrics.to_string_lossy().into_owned()),
            original_lyric: Some("lyrics".into()),
            cover_path: Some(cover.to_string_lossy().into_owned()),
            ..Default::default()
        };
        metadata.write(&audio).unwrap();
        std::fs::create_dir_all(lyrics.parent().unwrap()).unwrap();
        std::fs::create_dir_all(cover.parent().unwrap()).unwrap();
        std::fs::write(&lyrics, b"lyrics").unwrap();
        std::fs::write(&cover, b"cover").unwrap();
        assert!(remove_download_artifacts_strict(&audio).is_err());
        assert_eq!(std::fs::read(&lyrics).unwrap(), b"lyrics");
        assert_eq!(std::fs::read(&cover).unwrap(), b"cover");
        assert!(metadata::metadata_path(&audio).unwrap().is_file());
        std::fs::remove_dir(&audio).unwrap();
        std::fs::write(&audio, b"audio").unwrap();
        let staged = remove_download_artifacts_strict(&audio).unwrap();
        assert!(!audio.exists());
        assert!(!lyrics.exists());
        staged.rollback().unwrap();
        assert_eq!(std::fs::read(&audio).unwrap(), b"audio");
        assert_eq!(std::fs::read(&lyrics).unwrap(), b"lyrics");
        assert_eq!(std::fs::read(&cover).unwrap(), b"cover");
        assert!(metadata::metadata_path(&audio).unwrap().is_file());
    }

    #[tokio::test]
    async fn plain_download_retries_transient_failures_but_never_retries_integrity_errors() {
        let initial = recovery::Source {
            url: "fixture:retry".into(),
            stream_type: YtStreamType::Direct,
            content_length: None,
            content_md5: None,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        retry_plain_download(initial.clone(), &cancel, Duration::ZERO, |_| async {
            if attempts.fetch_add(1, Ordering::Relaxed) < 2 {
                Err(AppError::Api("HTTP 503 Service Unavailable".into()))
            } else {
                Ok(())
            }
        })
        .await
        .unwrap();
        assert_eq!(attempts.load(Ordering::Relaxed), 3);
        attempts.store(0, Ordering::Relaxed);
        let result: AppResult<()> =
            retry_plain_download(initial, &cancel, Duration::ZERO, |_| async {
                attempts.fetch_add(1, Ordering::Relaxed);
                Err(AppError::Audio(
                    "Download MD5 does not match the resolved source".into(),
                ))
            })
            .await;
        assert!(result.is_err());
        assert_eq!(attempts.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn rate_limited_downloads_wait_as_long_as_the_server_asks_unless_it_is_too_long() {
        let source = recovery::Source {
            url: "fixture:rate-limit".into(),
            stream_type: YtStreamType::Direct,
            content_length: None,
            content_md5: None,
        };
        let cancel = Arc::new(AtomicBool::new(false));
        for (requested_ms, attempts, waited_ms) in [(60, 3, 120), (3_600_000, 1, 0)] {
            let made = std::sync::atomic::AtomicUsize::new(0);
            let started = Instant::now();
            let result: AppResult<()> =
                retry_plain_download(source.clone(), &cancel, Duration::ZERO, |_| async {
                    made.fetch_add(1, Ordering::Relaxed);
                    Err(AppError::Api(format!(
                        "subsonic:rate_limit retry_after_ms={requested_ms}"
                    )))
                })
                .await;
            assert!(result.is_err());
            assert_eq!(made.load(Ordering::Relaxed), attempts);
            assert!(started.elapsed() >= Duration::from_millis(waited_ms));
            assert!(started.elapsed() < Duration::from_secs(30));
        }
    }

    /// 回归：服务器没有这张封面时，已经下好的原文件曾因为“封面尚未获取”被整个删掉
    #[test]
    fn a_missing_server_cover_does_not_block_tagging_the_downloaded_file() {
        let root = tempfile::tempdir().unwrap();
        let audio = root.path().join("Song.flac");
        let flac: &[u8] = include_bytes!(
            "../../../crates/neri-playback/src/fixtures/ffmpeg/flac-s16-stereo-0.5s.flac"
        );
        std::fs::write(&audio, flac).unwrap();
        let with_cover = |url: &str| metadata::DownloadMetadata {
            stable_key: Some("1|subsonic|".into()),
            name: Some("Song".into()),
            cover_url: Some(url.into()),
            ..Default::default()
        };
        let server = with_cover(&format!(
            "https://nas.test/rest/getCoverArt.view?id=al-1&size=600#neri-cover=v1:{}",
            "0".repeat(64)
        ));
        assert!(metadata::prepare_audio_tags(&audio, &server, false).is_err());
        assert!(metadata::prepare_audio_tags(&audio, &embeddable_metadata(&server), false).is_ok());

        // 其它平台的封面照旧必须取到
        let platform = with_cover("https://cdn.test/cover.jpg");
        assert!(
            metadata::prepare_audio_tags(&audio, &embeddable_metadata(&platform), false).is_err()
        );
    }

    #[test]
    fn android_artifact_cleanup_removes_only_this_download_and_cross_container_names_are_unique() {
        let root = tempfile::tempdir().unwrap();
        let (audio, reservation) =
            reserve_download_path(root.path(), "Song", "aac", OwnFiles::default()).unwrap();
        let (other_audio, other_reservation) =
            reserve_download_path(root.path(), "Song", "flac", OwnFiles::default()).unwrap();
        assert_eq!(other_audio.file_name().unwrap(), "Song (2).flac");
        std::fs::write(&audio, b"audio").unwrap();
        let cover = root
            .path()
            .join("Covers")
            .join(format!("Song-{}.jpg", metadata::cover_suffix("42|album|")));
        std::fs::create_dir_all(cover.parent().unwrap()).unwrap();
        std::fs::write(&cover, b"cover").unwrap();
        let lyrics = root.path().join("Lyrics");
        std::fs::create_dir_all(&lyrics).unwrap();
        // 下载目录搬走后记录里还是原来的绝对路径，按文件名在现在的目录里认
        let mut metadata = metadata::DownloadMetadata {
            stable_key: Some("42|album|".into()),
            lyric_path: Some("/moved/Lyrics/Song.lrc".into()),
            original_lyric: Some("lyrics".into()),
            translated_lyric_path: Some("/moved/Lyrics/Song_trans.lrc".into()),
            original_translated_lyric: Some("lyrics".into()),
            romanized_lyric_path: Some("/moved/Lyrics/Song_roma.lrc".into()),
            original_romanized_lyric: Some("lyrics".into()),
            cover_path: Some(cover.to_string_lossy().into_owned()),
            ..Default::default()
        };
        metadata.write(&audio).unwrap();
        for suffix in [".lrc", "_trans.lrc", "_roma.lrc"] {
            std::fs::write(lyrics.join(format!("Song{suffix}")), b"lyrics").unwrap();
        }
        let unrelated = lyrics.join("Keep.lrc");
        std::fs::write(&unrelated, b"keep").unwrap();
        delete_download_files(&audio);
        assert!(!audio.exists());
        assert!(!cover.exists());
        assert!(!metadata::metadata_path(&audio).unwrap().exists());
        for suffix in [".lrc", "_trans.lrc", "_roma.lrc"] {
            assert!(!lyrics.join(format!("Song{suffix}")).exists(), "{suffix}");
        }
        assert!(unrelated.exists());
        drop(reservation);
        drop(other_reservation);
    }

    #[tokio::test]
    async fn concurrent_download_registration_starts_only_one_job() {
        let registry = Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new()));
        let ready = Arc::new(std::sync::Barrier::new(2));
        let launched = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let runtime = tokio::runtime::Handle::current();
        let mut threads = Vec::new();
        for _ in 0..2 {
            let registry = registry.clone();
            let ready = ready.clone();
            let launched = launched.clone();
            let runtime = runtime.clone();
            threads.push(std::thread::spawn(move || {
                ready.wait();
                register_download_task(&registry, "youtube:same".into(), || {
                    launched.fetch_add(1, Ordering::AcqRel);
                    crate::state::DownloadTaskControl {
                        cancel_flag: Arc::new(AtomicBool::new(false)),
                        handle: runtime.spawn(std::future::pending()),
                    }
                })
            }));
        }
        let results: Vec<_> = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert_eq!(launched.load(Ordering::Acquire), 1);
        assert_eq!(registry.lock().len(), 1);
        let controls = std::mem::take(&mut *registry.lock());
        for control in controls.into_values() {
            control.handle.abort();
            let _ = control.handle.await;
        }
    }

    #[tokio::test]
    async fn stale_download_completion_cannot_remove_a_replacement_operation() {
        let registry = parking_lot::Mutex::new(std::collections::HashMap::new());
        let previous = Arc::new(AtomicBool::new(false));
        let replacement = Arc::new(AtomicBool::new(false));
        let handle = tokio::spawn(std::future::pending());
        registry.lock().insert(
            "youtube:same".into(),
            crate::state::DownloadTaskControl {
                cancel_flag: replacement.clone(),
                handle,
            },
        );
        assert!(finish_download_task(&registry, "youtube:same", &previous).is_none());
        assert!(Arc::ptr_eq(
            &registry.lock().get("youtube:same").unwrap().cancel_flag,
            &replacement
        ));
        let current = finish_download_task(&registry, "youtube:same", &replacement).unwrap();
        assert!(registry.lock().is_empty());
        current.handle.abort();
        let _ = current.handle.await;
    }

    #[tokio::test]
    async fn ranged_hls_http_errors_keep_their_download_recovery_policy() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let serve = tokio::spawn(async move {
            for status in ["403 Forbidden", "410 Gone"] {
                let (mut socket, _) = server.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut chunk = [0u8; 1024];
                    let length = socket.read(&mut chunk).await.unwrap();
                    assert!(length > 0 && request.len() + length <= 8192);
                    request.extend_from_slice(&chunk[..length]);
                }
                assert!(String::from_utf8(request)
                    .unwrap()
                    .to_ascii_lowercase()
                    .contains("range: bytes=0-7"));
                socket
                    .write_all(
                        format!(
                            "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            }
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        for policy in [recovery::Retry::Playable, recovery::Retry::Refresh] {
            let response = client
                .get(format!("http://{address}/fragment"))
                .header(reqwest::header::RANGE, "bytes=0-7")
                .send()
                .await
                .unwrap();
            let error =
                neri_playback::hls::validate_response_status(response.status(), true).unwrap_err();
            assert_eq!(recovery::retry(&error), policy);
        }
        serve.await.unwrap();
        assert!(neri_playback::hls::validate_response_status(
            reqwest::StatusCode::PARTIAL_CONTENT,
            true
        )
        .is_ok());
        assert!(
            neri_playback::hls::validate_response_status(reqwest::StatusCode::OK, true)
                .unwrap_err()
                .to_string()
                .contains("server ignored byte range")
        );
    }

    #[tokio::test]
    async fn youtube_download_cancel_drops_inflight_transfer_and_owned_markers() {
        let root = tempfile::tempdir().unwrap();
        let part = root.path().join("cancel.aac.part");
        let reservation = root.path().join("cancel.aac.reserve");
        let other = root.path().join("unrelated.aac.part");
        std::fs::write(&other, b"keep").unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let stop = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(25)).await;
            flag.store(true, Ordering::Release);
        });
        let part_for_transfer = part.clone();
        let reserve_for_transfer = reservation.clone();
        let result: AppResult<()> = recovery::run(
            recovery::Source {
                url: "fixture:waiting".into(),
                stream_type: YtStreamType::Direct,
                content_length: None,
                content_md5: None,
            },
            cancel,
            Duration::ZERO,
            |_| async { panic!("cancelled transfer must not resolve") },
            move |_| {
                let part = part_for_transfer.clone();
                let reservation = reserve_for_transfer.clone();
                async move {
                    let file = std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&part)
                        .unwrap();
                    let artifacts = DownloadArtifacts {
                        part: Some(part),
                        reservations: vec![Reservation::create(reservation).unwrap()],
                        staging: None,
                    };
                    let _: () = std::future::pending().await;
                    drop(file);
                    drop(artifacts);
                    Ok(())
                }
            },
            |_| panic!("cancelled transfer must not report"),
        )
        .await;
        stop.await.unwrap();
        assert!(result.unwrap_err().to_string().contains("cancelled"));
        assert!(!part.exists());
        assert!(!reservation.exists());
        assert_eq!(std::fs::read(other).unwrap(), b"keep");
    }

    /// 回归：取消撞上改名或写标签时，前端收到的是失败，还算进了批量下载的失败数
    #[test]
    fn a_download_cancelled_while_committing_is_not_reported_as_failed() {
        let (running, cancelled) = (AtomicBool::new(false), AtomicBool::new(true));
        assert!(stop_if_cancelled(&running).is_ok());
        let stopped = AppError::Io(stop_if_cancelled(&cancelled).unwrap_err()).to_string();
        assert!(ended_by_cancellation(&running, &stopped), "{stopped}");

        let held = AppError::Io(std::io::ErrorKind::PermissionDenied.into()).to_string();
        assert!(ended_by_cancellation(&cancelled, &held));
        assert!(!ended_by_cancellation(&running, &held));
    }

    /// 没放进下载目录的备料随任务一起删掉，目录里已有的文件一个都不碰
    #[test]
    fn an_unfinished_download_is_discarded_without_touching_the_download_folder() {
        let root = tempfile::tempdir().unwrap();
        let existing = root.path().join("Song.aac");
        let lyrics = root.path().join("Lyrics").join("Song.lrc");
        std::fs::create_dir(lyrics.parent().unwrap()).unwrap();
        std::fs::write(&existing, b"old").unwrap();
        std::fs::write(&lyrics, b"mine").unwrap();
        let staging = publish::staging_dir(root.path()).unwrap();
        let staged = staging.path().to_path_buf();
        std::fs::write(staged.join("Song.aac"), b"new").unwrap();
        std::fs::create_dir(staged.join("Lyrics")).unwrap();
        std::fs::write(staged.join("Lyrics").join("Song.lrc"), b"downloaded").unwrap();
        drop(DownloadArtifacts {
            part: None,
            reservations: vec![],
            staging: Some(staging),
        });
        assert!(!staged.exists());
        assert_eq!(std::fs::read(&existing).unwrap(), b"old");
        assert_eq!(std::fs::read(&lyrics).unwrap(), b"mine");
    }

    /// 非法字符、控制字符替换为下划线，键盘可见字符原样保留
    #[test]
    fn sanitize_replaces_illegal_and_control_chars() {
        assert_eq!(
            sanitize_filename("a/b\\c:d*e?f\"g<h>i|j"),
            "a_b_c_d_e_f_g_h_i_j"
        );
        assert_eq!(
            sanitize_filename("bad\u{0}name\u{1f}\ttail"),
            "bad_name__tail"
        );
        assert_eq!(
            sanitize_filename("正常 - 歌名 (Live)"),
            "正常 - 歌名 (Live)"
        );
    }

    /// Windows 不允许结尾的点与空格
    #[test]
    fn sanitize_strips_trailing_dots_and_spaces() {
        assert_eq!(sanitize_filename("track name. . ."), "track name");
        assert_eq!(sanitize_filename("  spaced  "), "spaced");
    }

    /// Windows 设备保留名（含带扩展名的 stem）必须加前缀，大小写不敏感
    #[test]
    fn sanitize_prefixes_windows_reserved_names() {
        assert_eq!(sanitize_filename("CON"), "_CON");
        assert_eq!(sanitize_filename("con"), "_con");
        assert_eq!(sanitize_filename("Com1"), "_Com1");
        assert_eq!(sanitize_filename("NUL.mp3"), "_NUL.mp3");
        assert_eq!(sanitize_filename("LPT9.flac"), "_LPT9.flac");
        // 相似但不保留的名字不受影响
        assert_eq!(sanitize_filename("CONCERT"), "CONCERT");
        assert_eq!(sanitize_filename("COM10"), "COM10");
    }

    /// stem 超长时按字节截断到 180，且绝不切断多字节字符
    #[test]
    fn sanitize_truncates_stem_to_180_bytes_at_char_boundary() {
        let long_ascii = "a".repeat(400);
        assert_eq!(
            sanitize_filename(&long_ascii).len(),
            MAX_FILENAME_STEM_BYTES
        );

        // 中文 3 字节/字：180/3=60 字整除；用 61+ 字验证边界处理
        let long_cjk = "歌".repeat(100);
        let out = sanitize_filename(&long_cjk);
        assert!(out.len() <= MAX_FILENAME_STEM_BYTES);
        assert!(out.chars().all(|c| c == '歌'), "不得出现被切断的乱码字符");

        // 2 字节字符错位对齐：179 字节处落在字符中间也要安全回退
        let mixed = format!("{}é", "a".repeat(179));
        let out = sanitize_filename(&mixed);
        assert!(out.len() <= MAX_FILENAME_STEM_BYTES);
        assert!(out.is_char_boundary(out.len()));
    }

    /// 下载目录多半就是用户的音乐文件夹：旁边同名的歌词、封面、文本不是下载写的，不能一起删
    #[test]
    fn files_next_to_a_download_that_it_did_not_write_are_kept() {
        let root = tempfile::tempdir().unwrap();
        let audio = root.path().join("Song.flac");
        let users_files = [
            root.path().join("Song.txt"),
            root.path().join("Song.jpg"),
            root.path().join("Song.lrc"),
            root.path().join("Lyrics").join("Song.lrc"),
            root.path().join("Covers").join("Song.jpg"),
        ];
        for path in &users_files {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"mine").unwrap();
        }
        let untouched = || {
            users_files
                .iter()
                .all(|path| std::fs::read(path).unwrap() == b"mine")
        };

        // 已完成、带元数据的下载，没有记录写过歌词和封面
        std::fs::write(&audio, b"audio").unwrap();
        metadata::DownloadMetadata::default().write(&audio).unwrap();
        delete_download_files(&audio);
        assert!(!audio.exists() && !metadata::metadata_path(&audio).unwrap().exists());
        assert!(untouched());

        // 元数据文件损坏了就分不清附属文件是谁的，只删音频和元数据文件
        std::fs::write(&audio, b"audio").unwrap();
        std::fs::write(metadata::metadata_path(&audio).unwrap(), b"{broken").unwrap();
        delete_download_files(&audio);
        assert!(!audio.exists() && !metadata::metadata_path(&audio).unwrap().exists());
        assert!(untouched());

        // 旧版本的下载没有元数据，只有带完整音频名的附属文件能确认是它写的
        let own = download_sidecar_path(&audio, "lrc").unwrap();
        std::fs::write(&audio, b"audio").unwrap();
        std::fs::write(&own, b"lyrics").unwrap();
        delete_download_files(&audio);
        assert!(!audio.exists() && !own.exists());
        assert!(untouched());
    }

    /// 回归：下载写过歌词，但用户后来改过或换成了自己的，删除下载时按文件名一起删掉了
    #[test]
    fn deleting_a_download_keeps_the_lyrics_the_user_edited() {
        let root = tempfile::tempdir().unwrap();
        let audio = root.path().join("Song.flac");
        let directory = root.path().join("Lyrics");
        std::fs::create_dir(&directory).unwrap();
        let [edited, unchanged] = ["Song.lrc", "Song_trans.lrc"].map(|name| directory.join(name));
        std::fs::write(&audio, b"audio").unwrap();
        std::fs::write(&edited, "[00:01.50]mine").unwrap();
        std::fs::write(&unchanged, "[00:01.00]translated").unwrap();
        metadata::DownloadMetadata {
            lyric_path: Some(edited.to_string_lossy().into_owned()),
            original_lyric: Some("[00:01.00]downloaded".into()),
            translated_lyric_path: Some(unchanged.to_string_lossy().into_owned()),
            original_translated_lyric: Some("[00:01.00]translated".into()),
            ..Default::default()
        }
        .write(&audio)
        .unwrap();
        delete_download_files(&audio);
        assert!(!audio.exists() && !unchanged.exists());
        assert_eq!(std::fs::read(&edited).unwrap(), b"[00:01.50]mine");
    }

    #[test]
    fn choosing_a_download_folder_leaves_its_files_alone_and_needs_a_full_path() {
        let root = tempfile::tempdir().unwrap();
        let users_file = root.path().join(".neri_write_test");
        std::fs::write(&users_file, b"mine").unwrap();
        let chosen = prepare_download_dir(&root.path().join("Music")).unwrap();
        assert!(std::path::Path::new(&chosen).is_dir());
        prepare_download_dir(root.path()).unwrap();
        assert_eq!(std::fs::read(&users_file).unwrap(), b"mine");
        assert!(prepare_download_dir(std::path::Path::new("Music")).is_err());
    }

    #[test]
    fn progress_is_throttled_by_time_alone_and_completion_always_reports() {
        let soon = Duration::from_millis(20);
        assert!(!progress_due(64 * 1024 * 1024, Some(u64::MAX), soon));
        assert!(!progress_due(64 * 1024 * 1024, None, soon));
        assert!(progress_due(1, Some(100), Duration::from_millis(200)));
        assert!(progress_due(100, Some(100), Duration::ZERO));
    }

    #[test]
    fn sidecars_are_scoped_to_full_audio_name_when_stems_collide() {
        let dir = std::env::temp_dir().join(format!("neri-sidecar-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let m4a = dir.join("Song.m4a");
        let flac = dir.join("Song.flac");
        std::fs::write(&m4a, b"audio").unwrap();
        std::fs::write(&flac, b"audio").unwrap();

        let m4a_sidecars = own_sidecars(&m4a);
        assert!(m4a_sidecars.contains(&dir.join("Song.m4a.lrc")));
        assert!(m4a_sidecars.contains(&dir.join("Song.m4a.jpg")));
        assert!(!m4a_sidecars.contains(&dir.join("Song.lrc")));
        assert!(!m4a_sidecars.contains(&dir.join("Song.flac.lrc")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reserve_download_path_is_atomic_and_collision_safe() {
        let dir = std::env::temp_dir().join(format!("neri-reserve-path-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let (first, first_reserve) =
            reserve_download_path(&dir, "Song", "m4a", OwnFiles::default()).unwrap();
        let (second, second_reserve) =
            reserve_download_path(&dir, "Song", "m4a", OwnFiles::default()).unwrap();
        assert_eq!(first, dir.join("Song.m4a"));
        assert_eq!(first_reserve.path(), dir.join("Song.m4a.reserve"));
        assert_eq!(second, dir.join("Song (2).m4a"));
        assert_eq!(second_reserve.path(), dir.join("Song (2).m4a.reserve"));
        assert!(first_reserve.path().is_file());
        assert!(second_reserve.path().is_file());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink("missing-target", dir.join("Song (3).m4a")).unwrap();
            let (third, _) =
                reserve_download_path(&dir, "Song", "m4a", OwnFiles::default()).unwrap();
            assert_eq!(third, dir.join("Song (4).m4a"));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 回归：按内容改扩展名时自己的 .mp3 保留不算碰撞，FLAC 不该被挤成 "(2)"
    #[test]
    fn correcting_the_extension_keeps_the_reserved_name() {
        fn own(reservation: &std::path::Path) -> OwnFiles<'_> {
            OwnFiles {
                reservation: Some(reservation),
                previous: None,
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let (_, mp3_reserve) =
            reserve_download_path(dir.path(), "Song", "mp3", OwnFiles::default()).unwrap();
        let (flac, flac_reserve) =
            reserve_download_path(dir.path(), "Song", "flac", own(mp3_reserve.path())).unwrap();
        assert_eq!(flac, dir.path().join("Song.flac"));
        assert_eq!(flac_reserve.path(), dir.path().join("Song.flac.reserve"));

        // 别的任务的保留照样算碰撞
        let (other, _other_reserve) =
            reserve_download_path(dir.path(), "Tune", "mp3", OwnFiles::default()).unwrap();
        assert_eq!(other, dir.path().join("Tune.mp3"));
        let (_, reserve) =
            reserve_download_path(dir.path(), "Tune (2)", "mp3", OwnFiles::default()).unwrap();
        let (moved, _) =
            reserve_download_path(dir.path(), "Tune", "flac", own(reserve.path())).unwrap();
        assert_eq!(moved, dir.path().join("Tune (2).flac"));
    }

    /// 回归：下载途中退出，一小时内重开续传时，留下的标记被当成别的下载，文件名多出 "(2)"
    #[tokio::test]
    async fn a_download_interrupted_by_quitting_gets_its_name_back() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join(".tmp").join("Song.flac.part");
        std::fs::create_dir(part.parent().unwrap()).unwrap();
        std::fs::write(dir.path().join("Song.flac.reserve"), reservation::MARKER).unwrap();
        std::fs::write(&part, b"half").unwrap();

        let (path, reserve) =
            reserve_download_path(dir.path(), "Song", "flac", OwnFiles::default()).unwrap();
        assert_eq!(path, dir.path().join("Song.flac"));
        // 上次的半截文件不能挡住这次的
        resume::open_part(&resume::ResumeSlot::default(), &part, 0)
            .await
            .unwrap();
        assert_eq!(std::fs::metadata(&part).unwrap().len(), 0);

        // 还在下载的照样避开
        let (other, _) =
            reserve_download_path(dir.path(), "Song", "mp3", OwnFiles::default()).unwrap();
        assert_eq!(other, dir.path().join("Song (2).mp3"));
        drop(reserve);
    }

    /// 回归：共用下载目录时，占名字和清理要排队。否则一方锁住的是另一方已经删掉的旧标记，
    /// 再按路径删，删掉的却是新标记和正在写的文件
    #[test]
    fn a_name_is_only_taken_while_no_other_process_is_taking_one() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".tmp")).unwrap();
        let abandoned = dir.path().join("Song.flac.reserve");
        std::fs::write(&abandoned, reservation::MARKER).unwrap();
        let other = NameLock::acquire(dir.path());
        std::thread::scope(|scope| {
            let taking = scope
                .spawn(|| reserve_download_path(dir.path(), "Song", "mp3", OwnFiles::default()));
            std::thread::sleep(Duration::from_millis(100));
            assert!(abandoned.exists() && !dir.path().join("Song.mp3.reserve").exists());
            drop(other);
            let (path, reserve) = taking.join().unwrap().unwrap();
            assert_eq!(path, dir.path().join("Song.mp3"));
            assert!(reserve.path().exists() && !abandoned.exists());
        });
    }

    /// 重新下载时旧文件还在原处：它不算碰撞，换了格式也还叫原来的名字；别人的同名文件照样要避开
    #[test]
    fn a_redownload_keeps_the_name_of_the_file_it_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let previous = dir.path().join("Song.mp3");
        std::fs::write(&previous, b"old").unwrap();
        let replacing = OwnFiles {
            reservation: None,
            previous: Some(&previous),
        };
        for (name, ext) in [("Song", "mp3"), ("Song", "flac"), ("song", "mp3")] {
            let (path, reserve) = reserve_download_path(dir.path(), name, ext, replacing).unwrap();
            assert_eq!(path, dir.path().join(format!("{name}.{ext}")));
            drop(reserve);
        }
        let (other, reserve) =
            reserve_download_path(dir.path(), "Song", "flac", OwnFiles::default()).unwrap();
        assert_eq!(other, dir.path().join("Song (2).flac"));
        drop(reserve);

        std::fs::write(dir.path().join("Song.wav"), b"another song").unwrap();
        let (moved, _) = reserve_download_path(dir.path(), "Song", "flac", replacing).unwrap();
        assert_eq!(moved, dir.path().join("Song (2).flac"));
    }
}
