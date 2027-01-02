// 播放统计命令：与 Android 播放统计页对齐
use std::collections::VecDeque;

use parking_lot::Mutex;
use tauri::{AppHandle, State};

use crate::state::{AppState, TrackSource};
use neri_common::error::{AppError, AppResult};
use neri_library::stats::{
    self, PlaybackHistory, PlaybackSession, PlaybackStatsSummary, StatsPeriod, TrackPlays,
};
use neri_library::sync::manager;

pub mod moods;

/// 记住多少条已入账的凭据；重新加载的页面只重发离开那一刻还没确认的几条
const RECEIPT_HISTORY: usize = 64;

/// 本进程内已入账的收听凭据。页面重新加载时进程还在，重发的同一段收听据此只算一次
static RECEIPTS: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// 登记一条收听，返回是否第一次送达；没有凭据的不去重
fn first_delivery(receipts: &mut VecDeque<String>, receipt: Option<&str>) -> bool {
    let Some(receipt) = receipt else {
        return true;
    };
    if receipts.iter().any(|seen| seen == receipt) {
        return false;
    }
    if receipts.len() >= RECEIPT_HISTORY {
        receipts.pop_front();
    }
    receipts.push_back(receipt.to_owned());
    true
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 前端上报的一次收听增量
///
/// 身份键由后端从 TrackInfo 派生，前端不需要重复实现各平台的哈希规则，
/// 也就不会出现两端算出不同 key 导致统计分裂。
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackSessionInput {
    pub track: crate::state::TrackInfo,
    #[serde(default)]
    pub listened_ms: i64,
    #[serde(default)]
    pub play_count_increment: i32,
    /// 这首歌是从哪个本地歌单开始的队列里播的
    #[serde(default)]
    pub local_playlist_id: Option<String>,
    /// 页面给每次上报的编号。离页时没等到确认的会由重新加载的页面原样重发
    #[serde(default)]
    pub receipt: Option<String>,
    /// 这段收听结算的时刻（Unix 毫秒），只有重发的才带
    #[serde(default)]
    pub settled_at_ms: Option<i64>,
}

/// 重发的收听结算在清除统计之前：再入账会把用户清掉的记录写回来，还会同步到其他设备
fn settled_before_clear(input: &PlaybackSessionInput, cleared_at: i64) -> bool {
    input
        .settled_at_ms
        .is_some_and(|settled_at| settled_at <= cleared_at)
}

/// 计入播放的本地歌单 id（对齐 Android countedLocalPlaylistId：只有算一次播放时才计歌单）
fn counted_local_playlist_id(input: &PlaybackSessionInput) -> Option<i64> {
    if input.play_count_increment <= 0 {
        return None;
    }
    input
        .local_playlist_id
        .as_deref()?
        .trim()
        .parse()
        .ok()
        .filter(|id| *id != 0)
}

/// 本地歌单播放计数写进同步扩展段（对齐 Android LocalPlaylistPlaybackStatsRepository.recordPlayNow）
async fn record_local_playlist_plays(device_id: String, playlist_ids: Vec<i64>, played_at: i64) {
    if playlist_ids.is_empty() {
        return;
    }
    let result = tokio::task::spawn_blocking(move || -> AppResult<()> {
        // 与同步回写共用歌单锁并推进写入版本：进行中的同步会推迟，而不是用旧快照的扩展段覆盖这次计数
        let _guard = neri_library::library::playlist::lock_io();
        let day_start_at = stats::day_start_at(played_at);
        neri_library::db::user_db()?.write(|transaction| {
            neri_library::sync::storage::update_usage_extensions(transaction, |extensions| {
                for &playlist_id in &playlist_ids {
                    neri_library::sync::merge::record_local_playlist_play(
                        extensions,
                        playlist_id,
                        day_start_at,
                        &device_id,
                        played_at,
                    );
                }
            })
        })?;
        neri_library::library::playlist::mark_io_changed();
        Ok(())
    })
    .await;
    // 统计失败不能影响播放
    match result {
        Ok(Err(error)) => log::warn!("record local playlist play failed: {error}"),
        Err(error) => log::warn!("record local playlist play task failed: {error}"),
        Ok(Ok(())) => {}
    }
}

fn to_session(input: &PlaybackSessionInput) -> PlaybackSession {
    let track = &input.track;
    // 对齐 Android：本地歌曲在统计里记下文件位置，统计页才能直接播放
    // 服务器歌曲带上完整引用和同一个数字编号，Android 才能从统计页找回是哪台服务器的哪首歌
    let server = neri_model::ServerSongRef::from_track_id(&track.id);
    let from_mod = neri_model::ModSongRef::from_track_id(&track.id);
    let media_uri = match track.source {
        TrackSource::Local => Some(track.url.clone()).filter(|url| !url.trim().is_empty()),
        TrackSource::Mod => from_mod.as_ref().map(|song| song.media_uri()),
        _ => server.as_ref().map(|song| song.media_uri()),
    };
    PlaybackSession {
        identity_key: manager::playback_stats_identity_key_pub(track),
        id: server
            .map(|song| song.numeric_id())
            .or_else(|| from_mod.map(|song| song.numeric_id()))
            .map_or_else(|| track.id.clone(), |id| id.to_string()),
        name: track.title.clone(),
        artist: track.artist.clone(),
        album: track.album.clone(),
        album_id: String::new(),
        cover_url: track.cover_url.clone(),
        media_uri,
        duration_ms: track.duration_ms as i64,
        listened_ms: input.listened_ms,
        play_count_increment: input.play_count_increment,
    }
}

/// 上报一次收听增量（由前端 PlaybackStatsTracker 产出）
#[tauri::command]
pub async fn record_playback_session(
    session: PlaybackSessionInput,
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<()> {
    if !first_delivery(&mut RECEIPTS.lock(), session.receipt.as_deref()) {
        return Ok(());
    }
    let device_id = manager::get_or_create_device_id_pub(&crate::sync_state::TauriSyncState(&app));
    let played_at = now_ms();
    {
        let mut store = state.stats.lock();
        if !settled_before_clear(&session, store.cleared_at) {
            store.record(&to_session(&session), &device_id, played_at);
            stats::save(&store);
        }
    }
    let playlists = counted_local_playlist_id(&session).into_iter().collect();
    record_local_playlist_plays(device_id, playlists, played_at).await;
    Ok(())
}

/// 批量上报，退出前一次性 flush 用
#[tauri::command]
pub async fn record_playback_sessions(
    sessions: Vec<PlaybackSessionInput>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<()> {
    if sessions.is_empty() {
        return Ok(());
    }
    let device_id = manager::get_or_create_device_id_pub(&crate::sync_state::TauriSyncState(&app));
    let played_at = now_ms();
    {
        let mut store = state.stats.lock();
        for session in &sessions {
            store.record(&to_session(session), &device_id, played_at);
        }
        stats::save(&store);
    }
    let playlists = sessions
        .iter()
        .filter_map(counted_local_playlist_id)
        .collect();
    record_local_playlist_plays(device_id, playlists, played_at).await;
    Ok(())
}

#[tauri::command]
pub async fn get_playback_stats(
    period: StatsPeriod,
    state: State<'_, AppState>,
) -> AppResult<PlaybackStatsSummary> {
    let store = state.stats.lock();
    Ok(store.summarize(period, now_ms()))
}

/// 一次性返回全部区间，避免切换 tab 时来回 IPC
#[tauri::command]
pub async fn get_playback_stats_overview(
    state: State<'_, AppState>,
) -> AppResult<Vec<PlaybackStatsSummary>> {
    let now = now_ms();
    let store = state.stats.lock();
    Ok([
        StatsPeriod::Day,
        StatsPeriod::Week,
        StatsPeriod::Month,
        StatsPeriod::Year,
        StatsPeriod::All,
    ]
    .into_iter()
    .map(|period| store.summarize(period, now))
    .collect())
}

/// 一首歌的累计统计（对齐 Android 播放页「更多」里的播放统计）；没听过时返回 null
#[tauri::command]
pub async fn get_track_playback_stat(
    track: crate::state::TrackInfo,
    state: State<'_, AppState>,
) -> AppResult<Option<neri_model::sync::models::SyncTrackStat>> {
    let identity_key = manager::playback_stats_identity_key_pub(&track);
    Ok(state.stats.lock().track_total(&identity_key).cloned())
}

/// 歌单按播放情况排序用：一次读完整张歌单，顺序和传入的一致，没听过的为 null
#[tauri::command]
pub async fn get_tracks_playback_plays(
    tracks: Vec<crate::state::TrackInfo>,
    state: State<'_, AppState>,
) -> AppResult<Vec<Option<TrackPlays>>> {
    let identity_keys: Vec<String> = tracks
        .iter()
        .map(manager::playback_stats_identity_key_pub)
        .collect();
    Ok(state.stats.lock().track_plays(&identity_keys))
}

/// 模组读收听记录用：头尾两天都算在内，写成 `2026-12-23`，空着表示不限
#[tauri::command]
pub async fn query_playback_history(
    from_day: Option<String>,
    to_day: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<PlaybackHistory> {
    let (from, to) = (parse_day(from_day)?, parse_day(to_day)?);
    Ok(state.stats.lock().history(from, to))
}

fn parse_day(text: Option<String>) -> AppResult<Option<chrono::NaiveDate>> {
    let day = text.map(|text| text.parse()).transpose();
    day.map_err(|error| AppError::Other(format!("invalid day: {error}")))
}

#[tauri::command]
pub async fn clear_playback_stats(state: State<'_, AppState>) -> AppResult<()> {
    let mut store = state.stats.lock();
    store.clear(now_ms());
    stats::save(&store);
    Ok(())
}

#[tauri::command]
pub async fn remove_playback_stats(
    identity_keys: Vec<String>,
    state: State<'_, AppState>,
) -> AppResult<()> {
    let mut store = state.stats.lock();
    store.remove_tracks(&identity_keys);
    stats::save(&store);
    Ok(())
}

/// 把一条统计还原成可播放的曲目（对齐 Android 统计页点歌即播）
///
/// 本机记下的统计 id 带平台前缀（`netease:123`）；Android 同步来的是同步模型的
/// 裸 id + album/mediaUri 标记，交给同步歌单同一套 SyncSong -> TrackInfo 规则解析
fn stat_to_track(
    stat: &neri_model::sync::models::SyncTrackStat,
) -> Option<crate::state::TrackInfo> {
    use crate::state::TrackInfo;
    let id = stat.id.trim();
    let media_uri = stat.media_uri.clone().unwrap_or_default();
    let prefixed = id.split_once(':').and_then(|(prefix, rest)| {
        let source = match prefix {
            "netease" => TrackSource::Netease,
            "qq" => TrackSource::Qq,
            "bilibili" => TrackSource::Bilibili,
            "youtube" => TrackSource::Youtube,
            "subsonic" => TrackSource::Subsonic,
            "mod" => TrackSource::Mod,
            "local" => TrackSource::Local,
            _ => return None,
        };
        (!rest.is_empty()).then_some(source)
    });
    if let Some(source) = prefixed {
        let url = if source == TrackSource::Local {
            if media_uri.trim().is_empty() {
                id.trim_start_matches("local:").to_string()
            } else {
                media_uri
            }
        } else {
            String::new()
        };
        return Some(TrackInfo {
            id: id.to_string(),
            title: stat.name.clone(),
            artist: stat.artist.clone(),
            album: stat.album.clone(),
            duration_ms: stat.duration_ms.max(0) as u64,
            source,
            url,
            cover_url: stat.cover_url.clone(),
            added_at: 0,
            sync_payload: None,
            playlist_key: None,
        });
    }
    if id.is_empty() && media_uri.trim().is_empty() {
        return None;
    }
    let song = neri_model::sync::models::SyncSong {
        id: id.to_string(),
        name: stat.name.clone(),
        artist: stat.artist.clone(),
        album: stat.album.clone(),
        album_id: stat.album_id.clone(),
        duration_ms: stat.duration_ms,
        cover_url: stat.cover_url.clone().unwrap_or_default(),
        media_uri: media_uri.clone(),
        ..Default::default()
    };
    let mut track = manager::sync_song_to_track_pub(&song);
    if track.source == TrackSource::Local {
        track.url = media_uri;
    }
    Some(track)
}

/// 按传入顺序还原多条统计；还原不了的（无 id 的旧记录等）原位返回 null
#[tauri::command]
pub async fn get_playback_stat_tracks(
    identity_keys: Vec<String>,
    state: State<'_, AppState>,
) -> AppResult<Vec<Option<crate::state::TrackInfo>>> {
    let store = state.stats.lock();
    let by_key: std::collections::HashMap<&str, &neri_model::sync::models::SyncTrackStat> = store
        .stats
        .iter()
        .map(|stat| (stat.identity_key.as_str(), stat))
        .collect();
    Ok(identity_keys
        .iter()
        .map(|key| {
            by_key
                .get(key.as_str())
                .and_then(|stat| stat_to_track(stat))
        })
        .collect())
}

/// 计算曲目的统计身份键，供前端上报时使用
#[tauri::command]
pub async fn playback_stats_identity_key(track: crate::state::TrackInfo) -> AppResult<String> {
    Ok(manager::playback_stats_identity_key_pub(&track))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resent_session_is_recorded_once() {
        let mut receipts = VecDeque::new();
        assert!(first_delivery(&mut receipts, Some("a")));
        assert!(!first_delivery(&mut receipts, Some("a")));
        assert!(first_delivery(&mut receipts, Some("b")));
        assert!(first_delivery(&mut receipts, None));
        assert!(
            first_delivery(&mut receipts, None),
            "没有凭据的上报不受影响"
        );

        for index in 0..RECEIPT_HISTORY * 2 {
            first_delivery(&mut receipts, Some(&index.to_string()));
        }
        assert_eq!(receipts.len(), RECEIPT_HISTORY, "凭据不能无限增长");
    }

    /// 入参契约：track 必须是 toBackendTrack 产出的 snake_case 结构
    /// （TrackInfo 的 duration_ms/url 必填且无 camelCase 别名）
    #[test]
    fn session_input_accepts_to_backend_track_shape() {
        let payload = serde_json::json!({
            "track": {
                "id": "netease:2161589xxx",
                "title": "Song",
                "artist": "Artist",
                "album": "Album",
                "duration_ms": 200_000,
                "cover_url": "https://cover",
                "url": "",
                "source": "netease",
                "added_at": 0,
                "sync_payload": null,
                "playlist_key": null,
            },
            "listenedMs": 15_000,
            "playCountIncrement": 1,
        });

        let input: PlaybackSessionInput =
            serde_json::from_value(payload).expect("snake_case track 必须可反序列化");
        let session = to_session(&input);
        assert!(!session.identity_key.trim().is_empty(), "身份键不得为空");
        assert_eq!(session.listened_ms, 15_000);
        assert_eq!(session.play_count_increment, 1);
        assert_eq!(session.duration_ms, 200_000);
        assert_eq!(session.media_uri, None, "在线歌曲不记录播放地址");
    }

    /// 重发的收听可能在别的设备清除统计、同步过来之后才第一次送达
    #[test]
    fn resent_session_does_not_bring_back_cleared_stats() {
        let input = |settled_at: Option<i64>| -> PlaybackSessionInput {
            serde_json::from_value(serde_json::json!({
                "track": {
                    "id": "netease:1", "title": "Song", "artist": "Artist", "album": "",
                    "duration_ms": 200_000, "cover_url": null, "url": "", "source": "netease",
                },
                "listenedMs": 15_000,
                "playCountIncrement": 1,
                "receipt": "r-1",
                "settledAtMs": settled_at,
            }))
            .unwrap()
        };
        assert!(settled_before_clear(&input(Some(1_000)), 1_000));
        assert!(!settled_before_clear(&input(Some(1_001)), 1_000));
        assert!(
            !settled_before_clear(&input(None), i64::MAX),
            "正常上报的收听不受其他设备的时钟影响"
        );
    }

    #[test]
    fn local_session_keeps_file_path_for_replay() {
        let payload = serde_json::json!({
            "track": {
                "id": "local:D:\\Music\\song.flac",
                "title": "Song",
                "artist": "Artist",
                "album": "",
                "duration_ms": 180_000,
                "cover_url": null,
                "url": "D:\\Music\\song.flac",
                "source": "local",
            },
            "listenedMs": 30_000,
            "playCountIncrement": 1,
        });
        let input: PlaybackSessionInput = serde_json::from_value(payload).unwrap();
        assert_eq!(
            to_session(&input).media_uri.as_deref(),
            Some("D:\\Music\\song.flac")
        );
    }

    #[test]
    fn server_session_keeps_the_reference_android_needs_to_replay_it() {
        const PROFILE: &str = "0f5a9f0e-3c52-4f0b-9a36-0b6c1b6f0c11";
        let payload = serde_json::json!({
            "track": {
                "id": format!("subsonic:v1:{PROFILE}:QWJD"),
                "title": "Song",
                "artist": "Artist",
                "album": "",
                "duration_ms": 180_000,
                "cover_url": null,
                "url": "",
                "source": "subsonic",
            },
            "listenedMs": 30_000,
            "playCountIncrement": 1,
        });
        let input: PlaybackSessionInput = serde_json::from_value(payload).unwrap();
        let session = to_session(&input);
        assert_eq!(
            session.media_uri,
            Some(format!("neri-server://{PROFILE}/song/QWJD"))
        );
        let song = neri_model::ServerSongRef::from_track_id(&input.track.id).unwrap();
        assert_eq!(session.id.parse(), Ok(song.numeric_id()));
    }

    /// 回归：前端曾直接上送 camelCase TrackInfo，反序列化失败被前端
    /// catch 静默吞掉，导致播放统计从未落盘（全 0）。此测试钉死该形状
    /// 必须被拒绝——若未来给 TrackInfo 加别名放行，请同步删除本测试
    #[test]
    fn session_input_rejects_frontend_camelcase_track() {
        let payload = serde_json::json!({
            "track": {
                "id": "netease:2161589xxx",
                "title": "Song",
                "artist": "Artist",
                "album": "Album",
                "durationMs": 200_000,
                "coverUrl": "https://cover",
                "audioUrl": "",
                "source": "netease",
            },
            "listenedMs": 15_000,
            "playCountIncrement": 1,
        });

        let error = serde_json::from_value::<PlaybackSessionInput>(payload)
            .expect_err("camelCase track 形状必须被拒绝");
        assert!(
            error.to_string().contains("missing field"),
            "失败原因应为缺字段, 实际: {error}"
        );
    }
}
