// 推荐 & 用户数据命令
use crate::platform_webview::netease_comment_token::mint_comment_token;
use crate::state::{AppState, TrackInfo, TrackSource};
use neri_common::error::{AppError, AppResult};
use neri_platform::api::bilibili::client::{
    BiliFavoriteFolderContents, BiliFavoriteVideo, BiliMusicRank, BiliMusicRankPeriod,
    BiliWatchLaterList,
};
use neri_platform::api::netease::playlist_sync::{
    NeteaseRemotePlaylist, NeteaseSyncPlan, NeteaseSyncResult, NeteaseSyncSong, SYNC_LOGIN_REQUIRED,
};
use neri_platform::api::youtube::account::YouTubeAccountProfileResult;
use neri_platform::api::youtube::client::RequestLocale;
use neri_platform::auth::state::AuthState;
use serde::Serialize;
use serde_json::Value;
use std::future::Future;
use tauri::State;

#[tauri::command]
pub async fn get_netease_home_section(
    source: String,
    limit: Option<u32>,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    state
        .netease()
        .get_home_section(&source, limit, state.bypasses_system_proxy())
        .await
}

/// 私人漫游的下一批歌
#[tauri::command]
pub async fn get_netease_roaming_songs(
    mode: String,
    sub_mode: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    state
        .netease()
        .get_roaming_songs(&mode, sub_mode.as_deref())
        .await
}

/// 历史日推可选的日期（黑胶会员功能）
#[tauri::command]
pub async fn get_netease_daily_history_dates(state: State<'_, AppState>) -> AppResult<Value> {
    state.netease().get_daily_history_dates().await
}

/// 某一天的历史日推
#[tauri::command]
pub async fn get_netease_daily_history_songs(
    date: String,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    state.netease().get_daily_history_songs(&date).await
}

/// 获取网易云个性化推荐歌单（需登录）
#[tauri::command]
pub async fn get_recommended_playlists(
    limit: Option<u32>,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    let client = state.netease();
    client.get_recommended_playlists(limit.unwrap_or(30)).await
}

/// 获取网易云每日推荐歌曲（需登录）
#[tauri::command]
pub async fn get_recommended_songs(state: State<'_, AppState>) -> AppResult<Value> {
    let client = state.netease();
    client.get_recommended_songs().await
}

/// 获取用户歌单列表（多平台）
#[tauri::command]
pub async fn get_user_playlists(
    app: tauri::AppHandle,
    platform: String,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    match platform.as_str() {
        "netease" => {
            // 在独立作用域内取值，确保 MutexGuard 在 await 前释放
            let uid = {
                let auth = state.auth.lock();
                auth.netease
                    .as_ref()
                    .and_then(|a| a.user_id)
                    .ok_or_else(|| AppError::Api("Netease not logged in".into()))?
            };
            let client = state.netease();
            client.get_user_playlists(uid).await
        }
        "bilibili" => {
            let mid = {
                let auth = state.auth.lock();
                auth.bilibili
                    .as_ref()
                    .and_then(|a| a.mid)
                    .ok_or_else(|| AppError::Api("Bilibili not logged in".into()))?
            };
            let client = state.bilibili();
            let mut resp = client.get_user_favorites(mid).await?;

            // For folders with empty cover but non-zero media_count,
            // concurrently fetch the first item's cover as fallback.
            if let Some(list) = resp["data"]["list"].as_array() {
                let mut futures = Vec::new();
                for (idx, folder) in list.iter().enumerate() {
                    let cover = folder["cover"].as_str().unwrap_or("");
                    let media_count = folder["media_count"].as_u64().unwrap_or(0);
                    if cover.is_empty() && media_count > 0 {
                        if let Some(media_id) = folder["id"].as_u64() {
                            let c = state.bilibili();
                            futures.push(async move {
                                let pic = c
                                    .get_fav_folder_info(media_id)
                                    .await
                                    .ok()
                                    .and_then(|r| {
                                        r["data"]["cover"].as_str().map(|s| s.to_string())
                                    })
                                    .unwrap_or_default();
                                (idx, pic)
                            });
                        }
                    }
                }

                let results = futures_util::future::join_all(futures).await;
                if let Some(list) = resp["data"]["list"].as_array_mut() {
                    for (idx, cover) in results {
                        if !cover.is_empty() {
                            if let Some(folder) = list.get_mut(idx) {
                                folder["cover"] = serde_json::Value::String(cover);
                            }
                        }
                    }
                }
            }

            // 对齐 Android：订阅的收藏夹和合集拉取失败不影响自建收藏夹；
            // 失败时不写 collected，前端据此保留缓存里的订阅，而不是当成空列表覆盖掉
            match fetch_collected_favorites(&state, mid).await {
                Ok(collected) => {
                    if let Some(data) = resp.get_mut("data").and_then(Value::as_object_mut) {
                        data.insert("collected".into(), Value::Array(collected));
                    }
                }
                Err(e) => {
                    log::warn!(target: "recommend", "bilibili collected favorites failed: {}", e);
                }
            }

            Ok(resp)
        }
        "youtube" => {
            crate::commands::auth_cmd::maybe_refresh_youtube_session(&app, state.inner(), false)
                .await;
            let (operation, yt_auth) =
                crate::commands::auth_cmd::youtube_catalog_session(state.inner());
            let yt_auth = yt_auth.ok_or_else(|| AppError::Api("YouTube not logged in".into()))?;
            let client =
                crate::commands::auth_cmd::youtube_catalog_client(&app, state.inner(), operation);
            let (data, refreshed_auth) = client.get_library_playlists(&yt_auth).await?;
            crate::commands::auth_cmd::commit_youtube_catalog_session(
                &app,
                state.inner(),
                operation,
                refreshed_auth,
            );
            Ok(data)
        }
        _ => Err(AppError::Api(format!("Unknown platform: {}", platform))),
    }
}

/// 获取用户账号信息（多平台）
#[tauri::command]
pub async fn get_user_account(platform: String, state: State<'_, AppState>) -> AppResult<Value> {
    match platform.as_str() {
        "netease" => {
            let client = state.netease();
            client.get_user_account().await
        }
        "bilibili" => {
            let client = state.bilibili();
            client.get_user_info().await
        }
        "youtube" => {
            let auth = {
                let auth_state = state.auth.lock();
                auth_state
                    .youtube
                    .as_ref()
                    .filter(|value| value.has_login())
                    .cloned()
                    .ok_or_else(|| AppError::Api("YouTube not logged in".into()))?
            };
            let client = state.youtube();
            match client.get_account_profile(&auth).await? {
                YouTubeAccountProfileResult::Loaded(profile) => {
                    serde_json::to_value(profile).map_err(Into::into)
                }
                YouTubeAccountProfileResult::SignedOut => Err(AppError::Api(
                    "YouTube returned a signed-out page for the saved session".into(),
                )),
                YouTubeAccountProfileResult::Unavailable => Err(AppError::Api(
                    "YouTube account menu did not contain the current account".into(),
                )),
            }
        }
        _ => Err(AppError::Api(format!("Unsupported platform: {}", platform))),
    }
}

/// YouTube Music 首页信息流的一页，连同实际使用的 locale：前端续页时原样交回
#[derive(Debug, serde::Serialize)]
pub struct HomeFeedPage {
    data: Value,
    locale: RequestLocale,
}

/// 获取 YouTube Music 首页信息流的一页：有 Music 会话取个性化首页，没有就取游客首页（对齐 Android getHomeFeedPage）
#[tauri::command]
pub async fn get_home_feed(
    app: tauri::AppHandle,
    continuation: Option<String>,
    locale: Option<RequestLocale>,
    state: State<'_, AppState>,
) -> AppResult<HomeFeedPage> {
    // 首屏前机会式保鲜 YouTube 会话(未登录、冷却/熔断内会自动跳过)，续页不再重复
    if continuation.is_none() {
        crate::commands::auth_cmd::maybe_refresh_youtube_session(&app, state.inner(), false).await;
    }
    let (operation, yt_auth) = crate::commands::auth_cmd::youtube_catalog_session(state.inner());
    let client = crate::commands::auth_cmd::youtube_catalog_client(&app, state.inner(), operation);
    let (data, locale, refreshed_auth) = client
        .get_home_feed_page(yt_auth.as_ref(), continuation.as_deref(), locale.as_ref())
        .await?;
    // 续页命令会重新读存档，轮换出的 *PSIDTS 不写回的话下一页还会带旧 Cookie
    crate::commands::auth_cmd::commit_youtube_catalog_session(
        &app,
        state.inner(),
        operation,
        refreshed_auth,
    );
    Ok(HomeFeedPage { data, locale })
}

/// 获取网易云精品歌单（按分类，无需登录）
#[tauri::command]
pub async fn get_high_quality_playlists(
    cat: Option<String>,
    limit: Option<u32>,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    let client = state.netease();
    client
        .get_high_quality_playlists(cat.as_deref().unwrap_or("全部"), limit.unwrap_or(30))
        .await
}

/// 获取精品歌单分类标签
#[tauri::command]
pub async fn get_high_quality_tags(state: State<'_, AppState>) -> AppResult<Value> {
    let client = state.netease();
    client.get_high_quality_tags().await
}

/// 喜欢/取消喜欢歌曲（网易云）
#[tauri::command]
pub async fn like_song(song_id: u64, like: bool, state: State<'_, AppState>) -> AppResult<Value> {
    let client = state.netease();
    client.like_song(song_id, like).await
}

fn netease_uid(state: &AppState) -> Option<u64> {
    state.auth.lock().netease.as_ref().and_then(|a| a.user_id)
}

/// 当前网易云账号自建、可以添加歌曲的歌单，供同步与收藏选择目标
#[tauri::command]
pub async fn get_netease_sync_playlists(
    state: State<'_, AppState>,
) -> AppResult<Vec<NeteaseRemotePlaylist>> {
    let uid = netease_uid(&state).ok_or_else(|| AppError::Api(SYNC_LOGIN_REQUIRED.into()))?;
    state.netease().sync_target_playlists(uid).await
}

/// 与云端歌单比对，返回还需要同步的歌；`target_playlist_id` 为空表示「我喜欢的音乐」
#[tauri::command]
pub async fn prepare_netease_sync_plan(
    target_playlist_id: Option<u64>,
    songs: Vec<NeteaseSyncSong>,
    state: State<'_, AppState>,
) -> AppResult<NeteaseSyncPlan> {
    let uid = netease_uid(&state);
    Ok(state
        .netease()
        .prepare_playlist_sync(uid, target_playlist_id, &songs)
        .await)
}

/// 把歌曲写入网易云歌单（对齐 Android syncSongsToNeteasePlaylist）；遇到 524 时取评论同款的易盾令牌，
/// 同步途中换号则后续写请求一律放弃
#[tauri::command]
pub async fn sync_to_netease_playlist(
    target_playlist_id: Option<u64>,
    songs: Vec<NeteaseSyncSong>,
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> AppResult<NeteaseSyncResult> {
    let uid = netease_uid(&state);
    Ok(state
        .netease()
        .sync_songs_to_playlist(uid, target_playlist_id, &songs, || mint_comment_token(&app))
        .await)
}

/// 获取用户喜欢的歌曲 ID 列表（网易云）
#[tauri::command]
pub async fn get_liked_song_ids(state: State<'_, AppState>) -> AppResult<Value> {
    let uid = {
        let auth = state.auth.lock();
        auth.netease
            .as_ref()
            .and_then(|a| a.user_id)
            .ok_or_else(|| AppError::Api("Netease not logged in".into()))?
    };
    let client = state.netease();
    client.get_liked_song_ids(uid).await
}

/// 获取专辑详情（网易云）
#[tauri::command]
pub async fn get_album_detail(album_id: u64, state: State<'_, AppState>) -> AppResult<Value> {
    let client = state.netease();
    client.get_album_detail(album_id).await
}

/// 获取歌曲详情（网易云）
#[tauri::command]
pub async fn get_netease_song_detail(song_id: u64, state: State<'_, AppState>) -> AppResult<Value> {
    let client = state.netease();
    client.get_song_detail(&[song_id]).await
}

static ENCYCLOPEDIA_CACHE: parking_lot::Mutex<
    neri_platform::api::netease::encyclopedia::EncyclopediaCache,
> = parking_lot::Mutex::new(neri_platform::api::netease::encyclopedia::EncyclopediaCache::new());

/// 网易云歌曲百科；返回 null 表示这首歌没有百科资料，报错时前端可以重试
#[tauri::command]
pub async fn get_netease_song_encyclopedia(
    song_id: u64,
    state: State<'_, AppState>,
) -> AppResult<Option<neri_platform::api::netease::encyclopedia::SongEncyclopedia>> {
    let now = std::time::Instant::now();
    if let Some(cached) = ENCYCLOPEDIA_CACHE.lock().get(song_id, now) {
        return Ok(Some(cached));
    }
    let data = state.netease().get_song_encyclopedia(song_id).await?;
    if let Some(data) = &data {
        ENCYCLOPEDIA_CACHE
            .lock()
            .put(data.clone(), std::time::Instant::now());
    }
    Ok(data)
}

/// 获取用户收藏的专辑列表（网易云）
#[tauri::command]
pub async fn get_user_stared_albums(
    offset: Option<u32>,
    limit: Option<u32>,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    let client = state.netease();
    client
        .get_user_stared_albums(offset.unwrap_or(0), limit.unwrap_or(50))
        .await
}

/// 网易云云盘单页，由前端顺序翻页并识别重复页（对齐 Android NeteaseCloudViewModel）
#[tauri::command]
pub async fn get_netease_cloud_page(
    offset: u32,
    state: State<'_, AppState>,
) -> AppResult<neri_platform::api::netease::cloud::NeteaseCloudPage> {
    state.netease().get_cloud_page(offset).await
}

/// 获取 B站收藏夹详情
#[tauri::command]
pub async fn get_bili_fav_folder_info(
    media_id: u64,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    let client = state.bilibili();
    client.get_fav_folder_info(media_id).await
}

/// 获取 B站收藏夹内容
#[tauri::command]
pub async fn get_bili_favorite_items(
    media_id: u64,
    page: Option<u32>,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    let client = state.bilibili();
    client.get_favorite_items(media_id, page.unwrap_or(1)).await
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiliFavoriteFolderLoad {
    info: Value,
    signature: String,
    unchanged: bool,
    tracks: Vec<TrackInfo>,
    missing_pages: u32,
    capped: bool,
    has_collections: bool,
}

impl From<BiliFavoriteFolderContents> for BiliFavoriteFolderLoad {
    fn from(contents: BiliFavoriteFolderContents) -> Self {
        Self {
            info: contents.info,
            signature: contents.signature,
            unchanged: contents.unchanged,
            tracks: contents
                .videos
                .into_iter()
                .map(bili_favorite_track)
                .collect(),
            missing_pages: contents.missing_pages,
            capped: contents.capped,
            has_collections: contents.has_collections,
        }
    }
}

fn bili_favorite_track(video: BiliFavoriteVideo) -> TrackInfo {
    TrackInfo {
        id: format!("bilibili:{}", video.bvid),
        title: video.title,
        artist: video.uploader,
        album: String::new(),
        duration_ms: video.duration_sec.saturating_mul(1000),
        source: TrackSource::Bilibili,
        url: String::new(),
        cover_url: Some(video.cover).filter(|cover| !cover.is_empty()),
        added_at: 0,
        sync_payload: None,
        playlist_key: None,
    }
}

const BILI_DETAIL_LOAD_SUPERSEDED: &str = "Bilibili detail load superseded";

/// 收藏夹 / 稍后再看详情页的整夹加载同一时间只留一轮（对齐 Android cancelLoads）：
/// 新一轮开始即取代旧的，离开详情页时前端按 load_id 取消。几轮叠加会突破 3 页一组的并发上限、
/// 更容易触发 412，所以被取代的一轮连同在途分页一起丢弃，而不是跑完再由前端丢掉结果
pub struct BiliDetailLoads(tokio::sync::watch::Sender<Option<u64>>);

impl Default for BiliDetailLoads {
    fn default() -> Self {
        Self(tokio::sync::watch::Sender::new(None))
    }
}

impl BiliDetailLoads {
    async fn run<T>(&self, load_id: u64, load: impl Future<Output = AppResult<T>>) -> AppResult<T> {
        self.0.send_replace(Some(load_id));
        let mut active = self.0.subscribe();
        tokio::select! {
            result = load => result,
            _ = async {
                let _ = active.wait_for(|active| *active != Some(load_id)).await;
            } => Err(AppError::Api(BILI_DETAIL_LOAD_SUPERSEDED.into())),
        }
    }

    fn cancel(&self, load_id: u64) {
        self.0.send_if_modified(|active| {
            let current = *active == Some(load_id);
            if current {
                *active = None;
            }
            current
        });
    }
}

/// 获取 B站收藏夹完整内容：分页并发受限、碰到风控止损，收藏的合集展开成视频；
/// 第 1 页签名与 cached_signature 一致时不再翻页（对齐 Android）
#[tauri::command]
pub async fn get_bili_favorite_folder(
    media_id: u64,
    cached_signature: Option<String>,
    load_id: u64,
    state: State<'_, AppState>,
    loads: State<'_, BiliDetailLoads>,
) -> AppResult<BiliFavoriteFolderLoad> {
    let client = state.bilibili();
    let contents = loads
        .run(
            load_id,
            client.get_favorite_folder_contents(media_id, cached_signature.as_deref()),
        )
        .await?;
    Ok(contents.into())
}

/// 离开详情页：停下 load_id 这一轮还在翻页的加载；已被新一轮取代时什么也不做
#[tauri::command]
pub fn cancel_bili_detail_load(load_id: u64, loads: State<'_, BiliDetailLoads>) {
    loads.cancel(load_id);
}

/// 前端按它识别账号已切换（与 src/modules/library/biliWatchLater.ts 一致）
const BILI_WATCH_LATER_ACCOUNT_CHANGED: &str = "Bilibili watch later account changed";

/// 已登录 B 站账号的 mid（对齐 Android biliLoginAccountMid）：要有 SESSDATA，
/// mid 来自登录时的 DedeUserID 或 nav 补齐；还没拿到时为空
fn bili_login_account_mid(auth: &AuthState) -> Option<u64> {
    auth.bilibili
        .as_ref()
        .filter(|auth| auth.has_login())
        .and_then(|auth| auth.mid)
        .filter(|mid| *mid > 0)
}

/// 媒体库的稍后再看入口按这个账号展示，详情页读缓存前也拿它核对
#[tauri::command]
pub async fn get_bili_account_mid(state: State<'_, AppState>) -> AppResult<Option<u64>> {
    Ok(bili_login_account_mid(&state.auth.lock()))
}

/// 接口按当前 Cookie 取数据、不带列表 id：请求前后都要核对登录账号仍是入口所属账号，
/// 否则切换账号后旧入口拿到的是新账号的列表（对齐 Android ensureWatchLaterAccount）
async fn load_for_watch_later_account<T>(
    expected_mid: u64,
    active_mid: impl Fn() -> Option<u64>,
    load: impl Future<Output = AppResult<T>>,
) -> AppResult<T> {
    let ensure_account = || {
        if active_mid() == Some(expected_mid) {
            Ok(())
        } else {
            Err(AppError::Api(BILI_WATCH_LATER_ACCOUNT_CHANGED.into()))
        }
    };
    ensure_account()?;
    let loaded = load.await?;
    ensure_account()?;
    Ok(loaded)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiliWatchLaterLoad {
    tracks: Vec<TrackInfo>,
    missing_pages: u32,
    capped: bool,
}

impl From<BiliWatchLaterList> for BiliWatchLaterLoad {
    fn from(list: BiliWatchLaterList) -> Self {
        Self {
            tracks: list.videos.into_iter().map(bili_favorite_track).collect(),
            missing_pages: list.missing_pages,
            capped: list.capped,
        }
    }
}

/// 获取 expected_mid 账号的稍后再看：分页并发受限、碰到风控止损，番剧和课堂不进列表
#[tauri::command]
pub async fn get_bili_watch_later(
    expected_mid: u64,
    load_id: u64,
    state: State<'_, AppState>,
    loads: State<'_, BiliDetailLoads>,
) -> AppResult<BiliWatchLaterLoad> {
    let client = state.bilibili();
    let list = loads
        .run(
            load_id,
            load_for_watch_later_account(
                expected_mid,
                || bili_login_account_mid(&state.auth.lock()),
                client.get_watch_later(),
            ),
        )
        .await?;
    Ok(list.into())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiliMusicRankLoad {
    period: BiliMusicRankPeriod,
    tracks: Vec<TrackInfo>,
}

impl From<BiliMusicRank> for BiliMusicRankLoad {
    fn from(rank: BiliMusicRank) -> Self {
        Self {
            period: rank.period,
            tracks: rank.videos.into_iter().map(bili_favorite_track).collect(),
        }
    }
}

/// 首页 B 站版权音乐榜的最新一期：list_type 1 为热门榜、2 为原创榜（对齐 Android）
#[tauri::command]
pub async fn get_bili_music_rank(
    list_type: u32,
    state: State<'_, AppState>,
) -> AppResult<BiliMusicRankLoad> {
    Ok(state
        .bilibili()
        .get_latest_music_rank(list_type)
        .await?
        .into())
}

/// 首页 B 站音乐分区热门视频榜
#[tauri::command]
pub async fn get_bili_music_hot(state: State<'_, AppState>) -> AppResult<Vec<TrackInfo>> {
    let videos = state.bilibili().get_music_hot_rank_videos().await?;
    Ok(videos.into_iter().map(bili_favorite_track).collect())
}

/// 获取网易云歌单完整详情（含大歌单分页补全）
#[tauri::command]
pub async fn get_netease_playlist_detail(
    playlist_id: u64,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    let client = state.netease();
    let mut detail = client.get_playlist(playlist_id).await?;

    // 若 trackIds 数量 > tracks 数量，分页补全
    let track_ids: Vec<u64> = detail["playlist"]["trackIds"]
        .as_array()
        .map(|arr| arr.iter().filter_map(|v| v["id"].as_u64()).collect())
        .unwrap_or_default();

    let existing_count = detail["playlist"]["tracks"]
        .as_array()
        .map(|a| a.len())
        .unwrap_or(0);

    if track_ids.len() > existing_count {
        // 取缺失部分的 ID，每批 300 个
        let missing_ids: Vec<u64> = track_ids[existing_count..].to_vec();
        let mut all_extra_songs: Vec<Value> = Vec::new();
        let mut complete = true;

        for chunk in missing_ids.chunks(300) {
            match client.get_song_detail(chunk).await {
                Ok(batch) => {
                    if !append_song_batch(&mut all_extra_songs, &batch) {
                        log::warn!(target: "recommend", "get_song_detail batch rejected: code={}", batch["code"]);
                        complete = false;
                    }
                }
                Err(e) => {
                    log::warn!(target: "recommend", "get_song_detail batch failed: {}", e);
                    complete = false;
                }
            }
        }

        merge_extra_tracks(&mut detail, all_extra_songs, complete);
    }

    Ok(detail)
}

/// 补全的曲目有批次失败时打上的标记：前端仍展示已拿到的曲目，但不能把这份残缺列表存成收藏快照
const NETEASE_TRACKS_INCOMPLETE_FLAG: &str = "_neriTracksIncomplete";

/// 追加一批歌曲详情；接口在 HTTP 200 里返回错误码或缺 songs 时视为这批没拿到
fn append_song_batch(out: &mut Vec<Value>, batch: &Value) -> bool {
    let ok = batch["code"].as_i64().is_none_or(|code| code == 200);
    match batch["songs"].as_array() {
        Some(songs) if ok => {
            out.extend(songs.iter().cloned());
            true
        }
        _ => false,
    }
}

fn merge_extra_tracks(detail: &mut Value, extra: Vec<Value>, complete: bool) {
    if let Some(tracks) = detail["playlist"]["tracks"].as_array_mut() {
        tracks.extend(extra);
    }
    if !complete {
        if let Some(object) = detail.as_object_mut() {
            object.insert(NETEASE_TRACKS_INCOMPLETE_FLAG.into(), Value::Bool(true));
        }
    }
}

/// 歌手头部信息 (名称/封面/头像/别名/简介/统计)
#[tauri::command]
pub async fn get_netease_artist_detail(
    artist_id: u64,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    state.netease().get_artist_detail(artist_id).await
}

/// 歌手专辑最多自动翻页数 (60 张/页)
const NETEASE_ARTIST_ALBUM_MAX_PAGES: usize = 10;

/// 歌手全部专辑, 自动翻页合并
#[tauri::command]
pub async fn get_netease_artist_albums(
    artist_id: u64,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    let client = state.netease();
    let page_size: u32 = 60;
    let mut all_albums: Vec<Value> = Vec::new();
    let mut offset: u32 = 0;

    for page_index in 0..NETEASE_ARTIST_ALBUM_MAX_PAGES {
        let page = match client.get_artist_albums(artist_id, offset, page_size).await {
            Ok(page) => page,
            Err(e) if page_index == 0 => return Err(e),
            Err(e) => {
                log::warn!(target: "recommend", "get_artist_albums page failed: {}", e);
                break;
            }
        };
        let albums = page["hotAlbums"].as_array().cloned().unwrap_or_default();
        let count = albums.len();
        all_albums.extend(albums);
        let more = page["more"].as_bool().unwrap_or(false);
        if !more || count == 0 {
            break;
        }
        offset += count as u32;
    }

    Ok(serde_json::json!({ "hotAlbums": all_albums }))
}

/// 歌手歌曲最多自动翻页数 (100 首/页)
const NETEASE_ARTIST_MAX_PAGES: usize = 20;

/// 歌手全部歌曲, 自动翻页合并 (对齐 Android NeteaseArtistDetail)
#[tauri::command]
pub async fn get_netease_artist_songs(
    artist_id: u64,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    let client = state.netease();
    let page_size: u32 = 100;
    let mut all_songs: Vec<Value> = Vec::new();
    let mut offset: u32 = 0;

    for page_index in 0..NETEASE_ARTIST_MAX_PAGES {
        let page = match client
            .get_artist_songs(artist_id, "hot", offset, page_size)
            .await
        {
            Ok(page) => page,
            Err(e) if page_index == 0 => return Err(e),
            Err(e) => {
                // 后续页失败时保留已取到的部分, 不让整页报错
                log::warn!(target: "recommend", "get_artist_songs page failed: {}", e);
                break;
            }
        };
        let songs = page["songs"].as_array().cloned().unwrap_or_default();
        let count = songs.len();
        all_songs.extend(songs);
        let more = page["more"].as_bool().unwrap_or(false);
        if !more || count == 0 {
            break;
        }
        offset += count as u32;
    }

    Ok(serde_json::json!({ "songs": all_songs }))
}

/// 单次歌单详情最多展开的 continuation 页数
const YOUTUBE_PLAYLIST_MAX_PAGES: usize = 80;

/// 调用方只要首屏（如资料库补曲目数）时可以少翻页，但不能突破单次上限
fn youtube_playlist_page_limit(requested: Option<usize>) -> usize {
    requested.map_or(YOUTUBE_PLAYLIST_MAX_PAGES, |pages| {
        pages.clamp(1, YOUTUBE_PLAYLIST_MAX_PAGES)
    })
}

/// 获取 YouTube Music 歌单详情(自动展开 continuation 分页 + 会话刷新)；
/// 未登录或只有 www 会话时按游客浏览公开歌单和专辑
#[tauri::command]
pub async fn get_youtube_playlist_detail(
    app: tauri::AppHandle,
    browse_id: String,
    max_pages: Option<usize>,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    // 加载前机会式保鲜 YouTube 会话(冷却/熔断内会自动跳过，未登录时直接返回)
    crate::commands::auth_cmd::maybe_refresh_youtube_session(&app, state.inner(), false).await;
    let (operation, yt_auth) = crate::commands::auth_cmd::youtube_catalog_session(state.inner());
    let browse_id = neri_platform::api::youtube::playlist::ensure_browse_id(&browse_id)?;
    let client = crate::commands::auth_cmd::youtube_catalog_client(&app, state.inner(), operation);
    let (detail, refreshed_auth) =
        neri_platform::api::youtube::playlist::fetch_playlist_detail_pages(
            &client,
            &browse_id,
            yt_auth.as_ref(),
            youtube_playlist_page_limit(max_pages),
        )
        .await?;

    // 分页结果复用会话提交入口，拒绝加载期间已换号或轮换的旧快照；游客路径没有会话可写回
    crate::commands::auth_cmd::commit_youtube_catalog_session(
        &app,
        state.inner(),
        operation,
        refreshed_auth,
    );

    Ok(detail)
}

/// 当前 YouTube Music 曲目所属专辑（#118），正在播放页据此把歌名做成专辑链接；
/// 官方 MV、单独上传的视频没有专辑时返回 None
#[tauri::command]
pub async fn get_youtube_track_album(
    video_id: String,
    state: State<'_, AppState>,
) -> AppResult<Option<neri_platform::api::youtube::playlist::TrackAlbum>> {
    let video_id = video_id.trim();
    if video_id.is_empty() {
        return Ok(None);
    }
    state.youtube().get_track_album(video_id).await
}

/// 验证平台登录状态是否仍有效
#[tauri::command]
pub async fn validate_auth(platform: String, state: State<'_, AppState>) -> AppResult<bool> {
    match platform.as_str() {
        "netease" => {
            let client = state.netease();
            match client.get_user_account().await {
                Ok(v) => Ok(v["profile"]["userId"].as_u64().is_some()),
                Err(_) => Ok(false),
            }
        }
        "bilibili" => {
            let client = state.bilibili();
            client.validate_session().await
        }
        "youtube" => {
            // YouTube 通过尝试加载首页来验证
            let yt_auth = {
                let auth = state.auth.lock();
                auth.youtube.as_ref().cloned()
            };
            match yt_auth {
                Some(auth) => {
                    let client = state.youtube();
                    match client.get_home_feed(&auth).await {
                        Ok(_) => Ok(true),
                        Err(_) => Ok(false),
                    }
                }
                None => Ok(false),
            }
        }
        _ => Err(AppError::Api(format!("Unknown platform: {}", platform))),
    }
}

const BILI_COLLECTED_PAGE_SIZE: u32 = 20;
/// 防止接口 count 异常时无限翻页
const BILI_COLLECTED_MAX_PAGES: u32 = 50;

async fn fetch_collected_favorites(state: &State<'_, AppState>, mid: u64) -> AppResult<Vec<Value>> {
    let client = state.bilibili();
    let mut out = Vec::new();
    for page in 1..=BILI_COLLECTED_MAX_PAGES {
        let resp = client
            .get_user_collected_favorites(mid, page, BILI_COLLECTED_PAGE_SIZE)
            .await?;
        if !append_collected_page(&mut out, &resp) {
            break;
        }
    }
    Ok(out)
}

/// 追加一页订阅列表，返回是否还需要翻下一页
fn append_collected_page(out: &mut Vec<Value>, resp: &Value) -> bool {
    let data = &resp["data"];
    let items = data["list"].as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        return false;
    }
    out.extend(items);
    match data["has_more"].as_bool() {
        Some(more) => more,
        None => out.len() < data["count"].as_u64().unwrap_or(0) as usize,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        append_collected_page, append_song_batch, bili_login_account_mid,
        load_for_watch_later_account, merge_extra_tracks, youtube_playlist_page_limit, AppError,
        AppResult, AuthState, BiliDetailLoads, BiliFavoriteFolderContents, BiliFavoriteFolderLoad,
        BiliFavoriteVideo, BiliMusicRank, BiliMusicRankLoad, BiliMusicRankPeriod,
        BiliWatchLaterList, BiliWatchLaterLoad, BILI_DETAIL_LOAD_SUPERSEDED,
        BILI_WATCH_LATER_ACCOUNT_CHANGED, YOUTUBE_PLAYLIST_MAX_PAGES,
    };
    use neri_platform::auth::state::{BiliAuth, CookieEntry};
    use serde_json::json;
    use std::cell::Cell;

    fn is_superseded<T>(result: AppResult<T>) -> bool {
        matches!(result, Err(AppError::Api(message)) if message == BILI_DETAIL_LOAD_SUPERSEDED)
    }

    /// 被丢弃时置位：加载的 future 一旦 drop，在途请求和后面的分页都不会再发
    struct DroppedFlag<'a>(&'a Cell<bool>);

    impl Drop for DroppedFlag<'_> {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }

    #[tokio::test]
    async fn a_new_detail_load_drops_the_running_one_with_its_in_flight_pages() {
        let loads = BiliDetailLoads::default();
        let (requested, dropped) = (Cell::new(0), Cell::new(false));
        let previous = loads.run(1, async {
            let _in_flight = DroppedFlag(&dropped);
            requested.set(requested.get() + 1);
            std::future::pending::<AppResult<u32>>().await
        });
        let next = async {
            tokio::task::yield_now().await;
            loads.run(2, async { Ok(2) }).await
        };

        let (previous, next) = tokio::join!(previous, next);

        assert!(is_superseded(previous));
        assert!(dropped.get());
        assert_eq!(requested.get(), 1);
        assert_eq!(next.unwrap(), 2);
    }

    #[tokio::test]
    async fn leaving_the_page_cancels_only_the_load_it_started() {
        let loads = BiliDetailLoads::default();
        // 旧页面的取消晚于新一轮开始到达：新一轮照常完成
        let kept = loads
            .run(2, async {
                loads.cancel(1);
                tokio::task::yield_now().await;
                Ok(5)
            })
            .await;
        assert_eq!(kept.unwrap(), 5);

        let cancelled = loads
            .run(3, async {
                loads.cancel(3);
                std::future::pending::<AppResult<u32>>().await
            })
            .await;
        assert!(is_superseded(cancelled));
    }

    #[test]
    fn bili_favorite_folder_load_serializes_playable_tracks() {
        let video = |bvid: &str, cover: &str| BiliFavoriteVideo {
            aid: 5,
            bvid: bvid.into(),
            title: "Archive".into(),
            uploader: "UP".into(),
            uploader_mid: 7,
            cover: cover.into(),
            duration_sec: 61,
        };
        let load = BiliFavoriteFolderLoad::from(BiliFavoriteFolderContents {
            info: json!({ "title": "默认收藏夹" }),
            signature: "2#".into(),
            unchanged: false,
            videos: vec![video("BV5", "https://i0.hdslb.com/5.jpg"), video("BV6", "")],
            missing_pages: 1,
            capped: false,
            has_collections: true,
        });
        let value = serde_json::to_value(load).unwrap();
        assert_eq!(value["hasCollections"], true);

        assert_eq!(value["missingPages"], 1);
        assert_eq!(value["signature"], "2#");
        assert_eq!(value["info"]["title"], "默认收藏夹");
        assert_eq!(value["tracks"][0]["id"], "bilibili:BV5");
        assert_eq!(value["tracks"][0]["artist"], "UP");
        assert_eq!(value["tracks"][0]["duration_ms"], 61_000);
        assert_eq!(
            value["tracks"][0]["cover_url"],
            "https://i0.hdslb.com/5.jpg"
        );
        assert!(value["tracks"][1]["cover_url"].is_null());
    }

    #[test]
    fn bili_music_rank_load_keeps_the_period_and_the_rank_order() {
        let video = |aid: u64| BiliFavoriteVideo {
            aid,
            bvid: format!("BV{aid}"),
            title: format!("Song {aid}"),
            uploader: "官方账号".into(),
            uploader_mid: 6,
            cover: String::new(),
            duration_sec: 180,
        };
        let load = BiliMusicRankLoad::from(BiliMusicRank {
            period: BiliMusicRankPeriod {
                id: 262,
                period_number: 48,
                publish_time_sec: 1_795_000_000,
            },
            videos: vec![video(2), video(1)],
        });
        let value = serde_json::to_value(load).unwrap();

        assert_eq!(
            value["period"],
            json!({ "id": 262, "periodNumber": 48, "publishTimeSec": 1_795_000_000_u64 })
        );
        assert_eq!(value["tracks"][0]["id"], "bilibili:BV2");
        assert_eq!(value["tracks"][1]["id"], "bilibili:BV1");
        assert_eq!(value["tracks"][0]["artist"], "官方账号");
    }

    fn bili_auth(cookies: &[(&str, &str)], mid: Option<u64>) -> AuthState {
        AuthState {
            bilibili: Some(BiliAuth {
                cookies: cookies
                    .iter()
                    .map(|(name, value)| CookieEntry {
                        name: (*name).into(),
                        value: (*value).into(),
                        domain: ".bilibili.com".into(),
                    })
                    .collect(),
                mid,
                nickname: None,
                avatar_url: None,
            }),
            ..AuthState::default()
        }
    }

    #[test]
    fn bili_login_mid_needs_both_a_session_and_a_known_account_id() {
        // 移植自 Android BiliLoginAccountMidTest
        let session = [("SESSDATA", "fixture")];
        assert_eq!(
            bili_login_account_mid(&bili_auth(&session, Some(7))),
            Some(7)
        );
        assert_eq!(bili_login_account_mid(&bili_auth(&session, None)), None);
        assert_eq!(bili_login_account_mid(&bili_auth(&session, Some(0))), None);
        assert_eq!(
            bili_login_account_mid(&bili_auth(&[("SESSDATA", "")], Some(7))),
            None
        );
        assert_eq!(
            bili_login_account_mid(&bili_auth(&[("DedeUserID", "7")], Some(7))),
            None
        );
        assert_eq!(bili_login_account_mid(&AuthState::default()), None);
    }

    #[tokio::test]
    async fn watch_later_of_a_previous_account_is_rejected_before_requesting() {
        let requested = Cell::new(false);
        let error = load_for_watch_later_account(7, || Some(8), async {
            requested.set(true);
            Ok(())
        })
        .await
        .unwrap_err();

        assert!(error.to_string().contains(BILI_WATCH_LATER_ACCOUNT_CHANGED));
        assert!(!requested.get());
    }

    #[tokio::test]
    async fn an_account_switch_during_the_watch_later_request_discards_the_result() {
        let active = Cell::new(Some(7));
        let error = load_for_watch_later_account(7, || active.get(), async {
            active.set(Some(8));
            Ok(vec!["BV1"])
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains(BILI_WATCH_LATER_ACCOUNT_CHANGED));

        // 登出后 mid 为空，同样不能把结果交给旧入口
        let active = Cell::new(Some(7));
        let error = load_for_watch_later_account(7, || active.get(), async {
            active.set(None);
            Ok(())
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains(BILI_WATCH_LATER_ACCOUNT_CHANGED));
    }

    #[tokio::test]
    async fn watch_later_of_the_signed_in_account_is_returned_with_its_tracks() {
        let loaded = load_for_watch_later_account(7, || Some(7), async {
            Ok(BiliWatchLaterList {
                videos: vec![BiliFavoriteVideo {
                    aid: 1,
                    bvid: "BV1".into(),
                    title: "Video 1".into(),
                    uploader: "Up".into(),
                    uploader_mid: 3,
                    cover: "https://i0.hdslb.com/1.jpg".into(),
                    duration_sec: 60,
                }],
                missing_pages: 2,
                capped: false,
            })
        })
        .await
        .unwrap();
        let value = serde_json::to_value(BiliWatchLaterLoad::from(loaded)).unwrap();

        assert_eq!(value["missingPages"], 2);
        assert_eq!(value["capped"], false);
        assert_eq!(value["tracks"][0]["id"], "bilibili:BV1");
        assert_eq!(value["tracks"][0]["artist"], "Up");
        assert_eq!(value["tracks"][0]["duration_ms"], 60_000);
    }

    #[test]
    fn youtube_playlist_page_limit_stays_within_one_to_the_detail_cap() {
        assert_eq!(
            youtube_playlist_page_limit(None),
            YOUTUBE_PLAYLIST_MAX_PAGES
        );
        assert_eq!(youtube_playlist_page_limit(Some(0)), 1);
        assert_eq!(youtube_playlist_page_limit(Some(1)), 1);
        assert_eq!(
            youtube_playlist_page_limit(Some(usize::MAX)),
            YOUTUBE_PLAYLIST_MAX_PAGES
        );
    }

    #[test]
    fn song_batch_with_an_api_error_counts_as_missing() {
        let mut out = Vec::new();
        assert!(append_song_batch(
            &mut out,
            &json!({ "code": 200, "songs": [{ "id": 1 }] })
        ));
        assert!(!append_song_batch(
            &mut out,
            &json!({ "code": 301, "msg": "need login" })
        ));
        assert!(!append_song_batch(&mut out, &json!({ "code": 200 })));
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn netease_detail_is_flagged_when_a_track_batch_failed() {
        let mut detail = json!({ "playlist": { "tracks": [{ "id": 1 }] } });
        merge_extra_tracks(&mut detail, vec![json!({ "id": 2 })], true);
        assert_eq!(
            detail["playlist"]["tracks"].as_array().map(Vec::len),
            Some(2)
        );
        assert!(detail.get("_neriTracksIncomplete").is_none());

        merge_extra_tracks(&mut detail, Vec::new(), false);
        assert_eq!(detail["_neriTracksIncomplete"], json!(true));
    }

    #[test]
    fn collected_paging_stops_when_count_reached() {
        let mut out = Vec::new();
        let page = json!({"data": {"count": 3, "list": [{"id": 1}, {"id": 2}]}});
        assert!(append_collected_page(&mut out, &page));
        let last = json!({"data": {"count": 3, "list": [{"id": 3, "type": 21}]}});
        assert!(!append_collected_page(&mut out, &last));
        assert_eq!(out.len(), 3);
    }

    #[test]
    fn collected_paging_stops_on_empty_or_missing_data() {
        let mut out = Vec::new();
        assert!(!append_collected_page(
            &mut out,
            &json!({"code": -101, "data": null})
        ));
        assert!(!append_collected_page(
            &mut out,
            &json!({"data": {"count": 9, "list": []}})
        ));
        assert!(out.is_empty());
    }

    #[test]
    fn collected_paging_respects_has_more_flag() {
        let mut out = Vec::new();
        let page = json!({"data": {"count": 0, "has_more": true, "list": [{"id": 1}]}});
        assert!(append_collected_page(&mut out, &page));
        let last = json!({"data": {"count": 0, "has_more": false, "list": [{"id": 2}]}});
        assert!(!append_collected_page(&mut out, &last));
    }
}

/// 红心歌单 id 在同一账号登录期间不变；心动模式每次补歌都要用，按 uid 记住，换号自然失效
static LIKED_PLAYLIST_CACHE: parking_lot::Mutex<Option<(u64, u64)>> = parking_lot::Mutex::new(None);

/// 心动模式批量取歌（对齐 Android NeteasePlaymodeIntelligenceRepository.fetchSongBatch）。
/// 从不因接口失败报错：未登录、没有红心歌单、接口异常都折算成状态，由前端按原队列继续播放
#[tauri::command]
pub async fn get_netease_heartbeat_songs(
    seed_song_id: u64,
    limit: u32,
    exclude_ids: Vec<u64>,
    state: State<'_, AppState>,
) -> AppResult<neri_platform::api::netease::playmode::PlaymodeBatch> {
    use neri_platform::api::netease::playmode::{
        collect_playmode_batch, LikedPlaylist, PlaymodeBatch, PlaymodeBatchStatus,
        PLAYMODE_PAGE_SIZE,
    };
    let uid = {
        let auth = state.auth.lock();
        auth.netease.as_ref().and_then(|auth| auth.user_id)
    };
    let Some(uid) = uid else {
        return Ok(PlaymodeBatch::with_status(
            PlaymodeBatchStatus::LoginRequired,
        ));
    };
    if seed_song_id == 0 || limit == 0 {
        return Ok(PlaymodeBatch::with_status(PlaymodeBatchStatus::Empty));
    }
    let client = state.netease();
    let cached = *LIKED_PLAYLIST_CACHE.lock();
    let playlist_id = match cached {
        Some((owner, id)) if owner == uid => id,
        _ => match client.get_liked_playlist(uid).await {
            Ok(LikedPlaylist::Found(id)) => {
                *LIKED_PLAYLIST_CACHE.lock() = Some((uid, id));
                id
            }
            Ok(LikedPlaylist::Missing) => {
                log::warn!(target: "netease", "heartbeat skipped: liked playlist not found");
                return Ok(PlaymodeBatch::with_status(PlaymodeBatchStatus::Empty));
            }
            Ok(LikedPlaylist::Unavailable(status)) => {
                log::warn!(target: "netease", "heartbeat liked playlist unavailable: {status:?}");
                return Ok(PlaymodeBatch::with_status(status));
            }
            Err(error) => {
                log::warn!(target: "netease", "heartbeat liked playlist lookup failed: {error}");
                return Ok(PlaymodeBatch::with_status(PlaymodeBatchStatus::Failed));
            }
        },
    };
    let excluded = exclude_ids.into_iter().collect();
    let batch = collect_playmode_batch(seed_song_id, limit.min(50) as usize, &excluded, |seed| {
        let client = &client;
        async move {
            client
                .get_playmode_intelligence(seed, playlist_id, seed, PLAYMODE_PAGE_SIZE)
                .await
        }
    })
    .await;
    log::debug!(
        target: "netease",
        "heartbeat batch: status={:?}, songs={}",
        batch.status,
        batch.songs.len()
    );
    Ok(batch)
}
