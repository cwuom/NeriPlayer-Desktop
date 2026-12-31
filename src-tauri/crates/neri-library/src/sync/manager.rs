// 同步管理器：协调 GitHub/WebDAV 同步流程
#[cfg(test)]
use super::github_api::GitHubApiClient;
use super::merge;
use super::models::*;
#[cfg(test)]
use super::serializer;
use super::state_store::{SyncStateStore, CAUSAL_COUNTER_KEY, DEVICE_ID_KEY};
use crate::library::playlist::{self, Playlist, PlaylistStore};
use neri_common::error::{AppError, AppResult};
use neri_model::sync::local_files::is_local_media_uri;
use neri_model::{ModSongRef, ServerSongRef, TrackInfo, TrackSource};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::OnceLock;
use tokio::sync::{Mutex as TokioMutex, MutexGuard};

static SYNC_LOCK: OnceLock<TokioMutex<()>> = OnceLock::new();
static SYNC_CAUSAL_TOKEN_LOCK: OnceLock<std::sync::Mutex<()>> = OnceLock::new();

async fn acquire_sync_lock() -> MutexGuard<'static, ()> {
    SYNC_LOCK.get_or_init(|| TokioMutex::new(())).lock().await
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncHistoryEntry {
    pub track: TrackInfo,
    pub played_at: i64,
    /// 长音频续播位置；None 表示本机还不知道
    #[serde(default)]
    pub resume_position_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncHistoryDeletion {
    pub track: TrackInfo,
    pub deleted_at: i64,
}

/// 本地播放统计快照，由 stats 模块产出后注入同步信封
#[derive(Debug, Clone, Default)]
pub struct SyncStatsPayload {
    pub stats: Vec<SyncTrackStat>,
    pub buckets: Vec<SyncPlaybackStatBucket>,
    pub cleared_at: i64,
}

/// 同步产物：调用方需要合并结果才能把统计回写本地
pub struct SyncOutcome {
    pub result: SyncResult,
    pub merged: SyncData,
    /// 合并结果相对本地数据是否有实际内容变化
    ///
    /// 命令层据此决定要不要 emit `playlists-changed`：无条件 emit 会被
    /// 前端的"事件 → 防抖自动同步"监听放大成 5s 自激同步环
    pub local_changed: bool,
}

/// GitHub 归档以单个分支 CAS 发布完整对象闭包
pub async fn sync_github(
    http: &reqwest::Client,
    config: &GitHubSyncConfig,
    local_data: &SyncData,
    playlist_epoch: u64,
    finish: impl FnOnce(super::cloud::Completed) -> AppResult<SyncOutcome>,
) -> AppResult<SyncOutcome> {
    let _guard = acquire_sync_lock().await;
    let completed = super::cloud::github(http, config, local_data, playlist_epoch).await?;
    finish(completed)
}

/// 严格读取远端快照，仅当两种格式都 404 时才视为首次同步
/// 远端正文是否为空
///
/// 不能对字节直接 `trim`：省流备份是 GZIP 二进制。只判「空或全是 ASCII 空白」，
/// 二进制正文里出现的 0x20 之类字节不会让整份被误判成空。
#[cfg(test)]
fn is_blank_payload(content: &[u8]) -> bool {
    content
        .iter()
        .all(|byte| matches!(byte, b' ' | b'\n' | b'\r' | b'\t'))
}

#[cfg(test)]
async fn fetch_remote_snapshot(
    api: &GitHubApiClient,
    config: &GitHubSyncConfig,
    preferred_file: &str,
    data_saver: bool,
) -> AppResult<Option<SyncData>> {
    let alternative_file = serializer::get_filename(!data_saver);
    let (content, _sha, _actual_file) = match api
        .get_file_content(&config.owner, &config.repo, preferred_file)
        .await
        .map_err(AppError::from)?
    {
        Some((content, sha)) => (content, sha, preferred_file.to_string()),
        None => match api
            .get_file_content(&config.owner, &config.repo, alternative_file)
            .await
            .map_err(AppError::from)?
        {
            Some((content, sha)) => (content, sha, alternative_file.to_string()),
            None => return Ok(None),
        },
    };

    if is_blank_payload(&content) {
        return Err(AppError::Other("Remote backup file is empty".into()));
    }

    let data = serializer::deserialize(&content)?;
    Ok(Some(data))
}

/// WebDAV 在条件清单发布和租约释放确认后推进本地状态
pub async fn sync_webdav(
    http: &reqwest::Client,
    config: &WebDavSyncConfig,
    local_data: &SyncData,
    playlist_epoch: u64,
    finish: impl FnOnce(super::cloud::Completed) -> AppResult<SyncOutcome>,
) -> AppResult<SyncOutcome> {
    let _guard = acquire_sync_lock().await;
    let completed = super::cloud::webdav(http, config, local_data, playlist_epoch).await?;
    finish(completed)
}

pub fn complete_cloud_sync(
    completed: &super::cloud::Completed,
    local: &SyncData,
    epoch: u64,
) -> AppResult<SyncOutcome> {
    let bili_video_skip_rules =
        crate::library::bili_video_skip::rules_from_extensions(&completed.merged.extensions)?;
    let lyric_offsets = apply_cloud_sync_locally(local, completed, epoch)?;
    let previous_playlists = completed
        .remote
        .as_ref()
        .map(|data| data.playlists.len())
        .unwrap_or(0);
    let previous_songs = completed
        .remote
        .as_ref()
        .map(|data| {
            data.playlists
                .iter()
                .map(|playlist| playlist.songs.len())
                .sum::<usize>()
        })
        .unwrap_or(0);
    let result = with_history(
        SyncResult {
            success: true,
            message: if !completed.uploaded {
                "Already up to date"
            } else if completed.remote.is_none() {
                "Initial upload complete"
            } else {
                "Sync complete"
            }
            .into(),
            playlists_added: completed
                .merged
                .playlists
                .len()
                .saturating_sub(previous_playlists) as i32,
            songs_added: completed
                .merged
                .playlists
                .iter()
                .map(|playlist| playlist.songs.len())
                .sum::<usize>()
                .saturating_sub(previous_songs) as i32,
            lyric_offsets,
            bili_video_skip_rules: Some(bili_video_skip_rules),
            pending_renames: pending_renames(completed),
            ..Default::default()
        },
        &completed.merged,
    );
    Ok(SyncOutcome {
        result,
        merged: completed.merged.clone(),
        local_changed: merge::has_data_changed(local, &completed.merged),
    })
}

fn pending_renames(completed: &super::cloud::Completed) -> Vec<PendingRename> {
    let pending = &completed.pending_renames;
    let playlists = completed.merged.playlists.iter();
    playlists
        .filter_map(|playlist| {
            Some(PendingRename {
                local_name: playlist.name.clone(),
                remote_name: pending.get(&playlist.id)?.clone(),
            })
        })
        .collect()
}

/// 把云端合并结果整体落到本地：归档扩展、歌单与收藏、最近播放快照、合并基线和逐曲
/// 歌词偏移校正在同一个事务里提交，任何一步失败都不会留下只应用了一半的同步结果
///
/// 返回校正后的歌词偏移映射（没有改动时为 None）
fn apply_cloud_sync_locally(
    local: &SyncData,
    completed: &super::cloud::Completed,
    epoch: u64,
) -> AppResult<Option<std::collections::BTreeMap<String, i64>>> {
    let (merged, scope) = (&completed.merged, &completed.scope);
    let _guard = playlist::lock_io();
    ensure_local_playlist_epoch(epoch)?;
    let store = merged_playlist_store(merged, PlaylistStore::load()?, &HashMap::new());
    let synced_offsets = synced_lyric_offsets(local, merged);
    let lyric_offsets = crate::db::user_db()?.write(|transaction| {
        super::storage::save_archive_metadata(transaction, merged)?;
        store.save_into(transaction)?;
        crate::library::favorites::save_into(transaction, &merged.favorite_playlists)?;
        super::storage::save_recent_play_history(transaction, merged)?;
        super::storage::save_base_snapshot(transaction, merged, &completed.pending_renames, scope)?;
        crate::library::lyric_offsets::reconcile_with_synced(transaction, &synced_offsets)
    })?;
    playlist::mark_io_changed();
    Ok(lyric_offsets)
}

/// 合并后各歌单副本里出现过的非 0 逐曲歌词偏移，按本机记录的键汇总；别的设备恢复了默认的歌只有一个 0
///
/// 只看本地歌单：Android 改偏移时会写回所有包含该曲的本地歌单，收藏的在线歌单只是快照
fn synced_lyric_offsets(local: &SyncData, merged: &SyncData) -> HashMap<String, Vec<i64>> {
    let mut offsets: HashMap<String, Vec<i64>> = HashMap::new();
    for (_, song) in live_playlist_songs(merged).filter(|(_, song)| song.user_lyric_offset_ms != 0)
    {
        let values = offsets.entry(offset_key(song)).or_default();
        if !values.contains(&song.user_lyric_offset_ms) {
            values.push(song.user_lyric_offset_ms);
        }
    }
    for song in songs_reset_to_default(local, merged) {
        offsets.entry(offset_key(song)).or_insert_with(|| vec![0]);
    }
    offsets
}

fn offset_key(song: &SyncSong) -> String {
    crate::library::lyric_offsets::track_key(&sync_song_to_track(song))
}

/// 同一个歌单里的这首歌原来有偏移、合并后成了 0，才是别的设备恢复了默认。
/// 歌单里本来就是 0 的不算：那首歌可能是加进歌单之前在本机调的，只有本机记着
fn songs_reset_to_default<'a>(local: &SyncData, merged: &'a SyncData) -> Vec<&'a SyncSong> {
    let adjusted: HashSet<(&str, String)> = live_playlist_songs(local)
        .filter(|(_, song)| song.user_lyric_offset_ms != 0)
        .map(|(playlist, song)| (playlist, song.identity().stable_key()))
        .collect();
    if adjusted.is_empty() {
        return Vec::new();
    }
    live_playlist_songs(merged)
        .filter(|(_, song)| song.user_lyric_offset_ms == 0)
        .filter(|(playlist, song)| adjusted.contains(&(*playlist, song.identity().stable_key())))
        .map(|(_, song)| song)
        .collect()
}

fn live_playlist_songs(data: &SyncData) -> impl Iterator<Item = (&str, &SyncSong)> {
    data.playlists
        .iter()
        .filter(|playlist| !playlist.is_deleted)
        .flat_map(|playlist| {
            let id = playlist.id.as_str();
            playlist.songs.iter().map(move |song| (id, song))
        })
}

/// 读取旧版同步侧车里的统计来源（仅供旧版统计导入使用）
pub(crate) fn load_saved_stats_provenance(path: &std::path::Path) -> AppResult<SyncStatsPayload> {
    let metadata: super::storage::ArchiveMetadata =
        read_optional_json(path, "Android sync metadata")?.unwrap_or_default();
    Ok(SyncStatsPayload {
        stats: metadata.playback_stats,
        buckets: metadata.playback_stat_buckets,
        cleared_at: metadata.playback_stats_cleared_at,
    })
}

/// 构建本地同步数据（歌单、收藏、同步元数据均来自用户数据库）
pub fn build_local_sync_data(
    state: &dyn SyncStateStore,
    history_entries: Option<&[SyncHistoryEntry]>,
    history_deletions: Option<&[SyncHistoryDeletion]>,
    stats: Option<SyncStatsPayload>,
) -> AppResult<SyncData> {
    let device_id = get_or_create_device_id(state);
    let hostname = whoami::fallible::hostname().unwrap_or_else(|_| "Desktop".into());

    // 歌单、删除墓碑、收藏与同步元数据来自同一次读取，不能读到前后不一致的库
    let (store, favorites, stored, metadata, moods) = crate::db::user_db()?.read(|connection| {
        Ok((
            PlaylistStore::load_from(connection)?,
            crate::library::favorites::load_from(connection, true)?,
            super::storage::load_recent_play_history(connection)?,
            super::storage::load_archive_metadata(connection)?,
            stats
                .as_ref()
                .map(|_| crate::insight::known_moods(connection)),
        ))
    })?;
    let mut recent_plays = history_entries
        .map(|entries| history_entries_to_sync(entries, &device_id, &stored.recent_plays))
        .unwrap_or_else(|| stored.recent_plays.clone());
    let mut recent_play_deletions = history_deletions
        .map(|deletions| history_deletions_to_sync(deletions, &device_id))
        .unwrap_or_else(|| stored.recent_play_deletions.clone());
    recent_play_deletions =
        merge::merge_recent_play_deletions(&recent_play_deletions, &stored.recent_play_deletions);
    recent_plays =
        merge::merge_recent_plays(&recent_plays, &stored.recent_plays, &recent_play_deletions);
    let mut stats = stats.unwrap_or_default();
    match moods {
        Some(Ok(moods)) => attach_moods(&mut stats.stats, moods),
        // 情绪读不出来时照样同步统计
        Some(Err(error)) => {
            log::warn!(target: "sync", "moods found on this device are left out: {error}")
        }
        None => {}
    }
    let cleared_at = stats.cleared_at.max(metadata.playback_stats_cleared_at);
    let buckets =
        merge::merge_stat_buckets(&stats.buckets, &metadata.playback_stat_buckets, cleared_at);
    let merged_stats =
        merge::merge_playback_stats(&stats.stats, &metadata.playback_stats, cleared_at);

    Ok(SyncData {
        version: "2.0".into(),
        device_id,
        device_name: format!("NeriPlayer Desktop ({})", hostname),
        last_modified: chrono::Utc::now().timestamp_millis(),
        playlists: local_sync_playlists(&store),
        favorite_playlists: favorites,
        recent_plays,
        sync_log: Vec::new(),
        recent_play_deletions,
        playback_stats: merge::lift_stats_to_bucket_totals(&merged_stats, &buckets),
        playback_stats_cleared_at: cleared_at,
        playback_stat_buckets: buckets,
        playlist_song_deletions: local_playlist_song_deletions(&store),
        extensions: metadata.extensions,
    }
    .without_local_files())
}

fn attach_moods(stats: &mut [SyncTrackStat], mut moods: HashMap<String, Vec<SyncTrackMood>>) {
    for stat in stats {
        if let Some(own) = moods.remove(&stat.identity_key) {
            stat.moods = own;
        }
    }
}

/// 前端历史转成同步条目
///
/// 与存档里同一次播放（同曲目同时间）对应的条目沿用存档的进度和设备；本机还不知道进度的
/// 条目（升级前留下的）沿用存档里该曲目最新的进度，不能当成 0 盖掉其它设备记住的位置
fn history_entries_to_sync(
    entries: &[SyncHistoryEntry],
    device_id: &str,
    stored: &[SyncRecentPlay],
) -> Vec<SyncRecentPlay> {
    let mut stored_by_song: HashMap<String, Vec<&SyncRecentPlay>> = HashMap::new();
    for previous in stored {
        stored_by_song
            .entry(previous.song.identity().stable_key())
            .or_default()
            .push(previous);
    }
    entries
        .iter()
        .filter(|entry| entry.track.source != TrackSource::Local && !entry.track.id.is_empty())
        .map(|entry| {
            let song = track_to_sync_song(&entry.track);
            let same_song = stored_by_song
                .get(&song.identity().stable_key())
                .map_or(&[][..], Vec::as_slice);
            let same_play = same_song
                .iter()
                .find(|previous| previous.played_at == entry.played_at);
            let resume_position_ms = match (same_play, entry.resume_position_ms) {
                (Some(previous), _) => previous.resume_position_ms,
                (None, Some(position)) => position.max(0),
                (None, None) => same_song
                    .iter()
                    .max_by_key(|previous| previous.played_at)
                    .map_or(0, |previous| previous.resume_position_ms),
            };
            SyncRecentPlay {
                song_id: song.id.clone(),
                song,
                played_at: entry.played_at.max(0),
                device_id: same_play.map_or_else(
                    || device_id.to_string(),
                    |previous| previous.device_id.clone(),
                ),
                resume_position_ms,
            }
        })
        .collect()
}

fn history_deletions_to_sync(
    deletions: &[SyncHistoryDeletion],
    device_id: &str,
) -> Vec<SyncRecentPlayDeletion> {
    deletions
        .iter()
        .filter(|deletion| {
            deletion.track.source != TrackSource::Local && !deletion.track.id.is_empty()
        })
        .map(|deletion| {
            let song = track_to_sync_song(&deletion.track);
            let identity = song_deletion_identity(&song);
            SyncRecentPlayDeletion {
                song_id: identity.id,
                album: identity.album,
                media_uri: identity.media_uri,
                deleted_at: deletion.deleted_at.max(0),
                device_id: device_id.to_string(),
            }
        })
        .collect()
}

fn with_history(mut result: SyncResult, data: &SyncData) -> SyncResult {
    let entries: Vec<SyncHistoryEntry> = data
        .recent_plays
        .iter()
        .map(|entry| SyncHistoryEntry {
            track: sync_song_to_track(&entry.song),
            played_at: entry.played_at,
            resume_position_ms: Some(entry.resume_position_ms.max(0)),
        })
        .collect();
    let deletions: Vec<_> = data
        .recent_play_deletions
        .iter()
        .map(|deletion| {
            let mut payload = serde_json::json!(deletion);
            // B 站分 P 身份使用 i64 哈希，传给前端时保留精确值
            if deletion.album.eq_ignore_ascii_case("bilibili")
                || bilibili_cid_from_album(&deletion.album).is_some()
            {
                payload["songId"] = serde_json::Value::String(deletion.song_id.clone());
            }
            payload
        })
        .collect();
    result.history = Some(serde_json::json!({
        "entries": entries,
        "deletions": deletions,
    }));
    result
}

/// 获取或创建设备 ID；存储不可用时退回本次进程内的临时 ID
fn get_or_create_device_id(state: &dyn SyncStateStore) -> String {
    let stored = state.get(DEVICE_ID_KEY);
    if let Ok(Some(id)) = &stored {
        if let Some(id) = id.as_str() {
            return id.to_owned();
        }
    }

    let id = uuid::Uuid::new_v4().to_string();
    if stored.is_ok() {
        let _ = state.set(DEVICE_ID_KEY, serde_json::json!(id));
    }
    id
}

pub fn get_or_create_device_id_pub(state: &dyn SyncStateStore) -> String {
    get_or_create_device_id(state)
}

pub fn next_sync_causal_tokens_pub(
    state: &dyn SyncStateStore,
    count: usize,
) -> AppResult<Vec<SyncCausalToken>> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let _counter_guard = SYNC_CAUSAL_TOKEN_LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .map_err(|_| AppError::Other("Sync causal counter lock is poisoned".into()))?;

    let stored_counter = state.get(CAUSAL_COUNTER_KEY)?;
    let device_id = get_or_create_device_id(state);
    let current = stored_counter
        .and_then(|value| value.as_i64())
        .unwrap_or_default()
        .max(0);
    let count = i64::try_from(count)
        .map_err(|_| AppError::Other("Sync causal token count is too large".into()))?;
    let next = current
        .checked_add(count)
        .ok_or_else(|| AppError::Other("Sync causal counter overflow".into()))?;
    state.set(CAUSAL_COUNTER_KEY, serde_json::json!(next))?;
    state.save()?;

    Ok((1..=count)
        .map(|offset| SyncCausalToken {
            device_id: device_id.clone(),
            counter: current + offset,
        })
        .collect())
}

pub fn attach_sync_membership_token_pub(track: &mut TrackInfo, token: SyncCausalToken) {
    let mut payload = track_to_sync_song(track);
    payload.added_at = track.added_at.max(0);
    payload.sync_membership_tokens = vec![token];
    payload.sync_metadata_version = CURRENT_SYNC_METADATA_VERSION;
    track.playlist_key = Some(payload.identity().stable_key());
    track.sync_payload = Some(payload);
}

pub fn tracks_to_sync_songs_pub(tracks: &[TrackInfo]) -> Vec<SyncSong> {
    tracks_to_sync_songs(tracks)
}

/// 播放统计身份键：与 Android SongItem.stableKey() 同源
///
/// 本地文件也要计入统计，所以不能像同步那样直接过滤掉 Local 源。
pub fn playback_stats_identity_key_pub(track: &TrackInfo) -> String {
    if track.source == TrackSource::Local {
        let identity = SongIdentity {
            id: numeric_id_or_zero(&track.id).to_string(),
            album: track.album.clone(),
            media_uri: track.id.clone(),
        };
        return identity.stable_key();
    }
    track_to_sync_song(track).identity().stable_key()
}

pub fn playlist_track_identity_key_pub(track: &TrackInfo) -> String {
    if track.source == TrackSource::Local {
        return track
            .playlist_key
            .clone()
            .filter(|key| !key.trim().is_empty())
            .unwrap_or_else(|| track.id.clone());
    }
    track_to_sync_song(track).identity().stable_key()
}

fn tracks_to_sync_songs(tracks: &[TrackInfo]) -> Vec<SyncSong> {
    tracks
        .iter()
        .filter(|track| track.source != TrackSource::Local)
        .map(track_to_sync_song)
        .collect()
}

pub fn track_to_playlist_song_deletion_pub(
    playlist_id: i64,
    track: &TrackInfo,
    device_id: String,
) -> SyncPlaylistSongDeletion {
    let song = track_to_sync_song(track);
    let identity = song_deletion_identity(&song);
    SyncPlaylistSongDeletion {
        playlist_id: playlist_id.to_string(),
        song_id: identity.id,
        album: identity.album,
        // 在线歌曲的载荷里可能记着本机的缓存文件，云端那份没有，留着就对不上
        media_uri: Some(identity.media_uri).filter(|uri| {
            !uri.is_empty() && (track.source == TrackSource::Local || !is_local_media_uri(uri))
        }),
        deleted_at: chrono::Utc::now().timestamp_millis(),
        device_id,
        removed_membership_tokens: song.sync_membership_tokens,
    }
}

fn song_deletion_identity(song: &SyncSong) -> SongIdentity {
    let identity = song.identity();
    // 旧 B 站载荷的 album 可能为空，墓碑使用分 P 身份以匹配回填前后的记录；
    // 服务器和模组歌曲各端存的专辑名不一样，墓碑与 Android 一样写完整引用
    let by_reference = song.server_song().is_some() || song.mod_song().is_some();
    if by_reference || identity.album == "bilibili" {
        identity
    } else {
        song.raw_identity()
    }
}

/// TrackInfo -> SyncSong 转换（内部使用）
pub fn track_to_sync_song(track: &TrackInfo) -> SyncSong {
    if let Some(payload) = &track.sync_payload {
        let mut preserved = payload.normalized_for_sync();
        fill_missing_identity(track, &mut preserved);
        if preserved.name.trim().is_empty() {
            fill_missing_display_info(track, &mut preserved);
        }
        if track.source == TrackSource::Bilibili
            || track.id.starts_with("bilibili:")
            || trimmed_text(preserved.channel_id.as_deref())
                .is_some_and(|channel| channel.eq_ignore_ascii_case("bilibili"))
        {
            fill_bilibili_sync_metadata(track, &mut preserved);
        }
        preserved.added_at = track.added_at.max(0);
        // 有完整载荷时标记为 CURRENT, 对齐 Android SyncSong.fromSongItem
        if preserved.sync_metadata_version < CURRENT_SYNC_METADATA_VERSION {
            preserved.sync_metadata_version = CURRENT_SYNC_METADATA_VERSION;
        }
        return preserved;
    }

    let platform = sync_platform_identity(track);

    // 本地/未知来源无 payload 时的兜底身份：把唯一路径写进 media_uri，
    // 否则同专辑本地曲目 stable_key 全部坍缩为 "0|album|"（SC-3/SC-4：
    // 视图去重只剩 1 首、按 key 删除会连带删同专辑全部）
    let media_uri = match platform.media_uri {
        Some(uri) => uri,
        None if platform.channel_id.is_none() => track.id.clone(),
        None => String::new(),
    };

    SyncSong {
        id: platform.id,
        name: track.title.clone(),
        artist: track.artist.clone(),
        album: track.album.clone(),
        album_id: String::new(),
        duration_ms: track.duration_ms as i64,
        cover_url: track.cover_url.clone().unwrap_or_default(),
        media_uri,
        added_at: track.added_at.max(0),
        matched_lyric: None,
        matched_translated_lyric: None,
        matched_lyric_source: None,
        matched_song_id: None,
        user_lyric_offset_ms: 0,
        custom_cover_url: None,
        custom_name: None,
        custom_artist: None,
        original_cover_url: None,
        original_name: None,
        original_artist: None,
        original_lyric: None,
        original_translated_lyric: None,
        channel_id: platform.channel_id,
        audio_id: platform.audio_id,
        sub_audio_id: platform.sub_audio_id,
        playlist_context_id: None,
        sync_membership_tokens: Vec::new(),
        // 无历史载荷时仍用 LEGACY, 让 merge fill-missing 可补齐云端歌词
        sync_metadata_version: LEGACY_SYNC_METADATA_VERSION,
        legacy_added_at: None,
        ..Default::default()
    }
}

/// 搜索和在线歌单里的歌没有载荷，播放时调了歌词偏移或改了歌曲信息，载荷里就只有改动的几项。
/// 不补上身份的话，这些歌会变成同一首没有歌名的歌，合并时只剩一首。
/// 认得出平台的载荷不动：云端的删除记录按它原来的编号和专辑匹配
fn fill_missing_identity(track: &TrackInfo, song: &mut SyncSong) {
    let has_id = !song.id.is_empty() && song.id != "0";
    let identified = has_id || song.audio_id.is_some() || !song.media_uri.is_empty();
    if identified || track.source == TrackSource::Local {
        return;
    }
    let platform = sync_platform_identity(track);
    song.id = platform.id;
    song.channel_id = platform.channel_id;
    song.audio_id = platform.audio_id;
    song.sub_audio_id = song.sub_audio_id.take().or(platform.sub_audio_id);
    song.media_uri = platform.media_uri.unwrap_or_default();
    if song.album.trim().is_empty() {
        song.album.clone_from(&track.album);
    }
}

/// 外层曲目显示的可能是用户改过的名字和封面，记着原来的就用原来的。
/// 改过歌手或封面又没记着原来的，说明原来就是空的，补上的话还原不回去
fn fill_missing_display_info(track: &TrackInfo, song: &mut SyncSong) {
    let fill = |value: &mut String, original: &Option<String>, shown: &str| {
        if value.trim().is_empty() {
            *value = original.clone().unwrap_or_else(|| shown.to_string());
        }
    };
    let unless_custom = |custom: &Option<String>, shown| match trimmed_text(custom.as_deref()) {
        Some(_) => "",
        None => shown,
    };
    let artist = unless_custom(&song.custom_artist, track.artist.as_str());
    let cover = track.cover_url.as_deref().unwrap_or_default();
    let cover = unless_custom(&song.custom_cover_url, cover);
    fill(&mut song.name, &song.original_name, &track.title);
    fill(&mut song.artist, &song.original_artist, artist);
    fill(&mut song.cover_url, &song.original_cover_url, cover);
    if song.duration_ms <= 0 {
        song.duration_ms = track.duration_ms.try_into().unwrap_or(i64::MAX);
    }
}

/// 歌单里的一首歌编辑后的载荷。`edited` 是界面送来的原文
///
/// 编辑不会换歌：身份、令牌和加入时间都以已存的为准。同一首歌在别的歌单里另有一份令牌，
/// 混用的话移出后同步又会回来；B 站整集也不能变成正在播放的那个分 P。
/// 正在播放的那一份可能比歌单里的旧，只取其中编辑的几项，其余沿用已存的
pub fn edited_sync_payload(
    stored: &TrackInfo,
    edited: &serde_json::Map<String, serde_json::Value>,
) -> AppResult<SyncSong> {
    let membership = track_to_sync_song(stored);
    let before = serde_json::to_value(&membership)?;
    let mut merged = before.clone();
    for (key, value) in edited.iter().filter(|(key, _)| is_user_edit(key)) {
        merged[key] = value.clone();
    }
    super::edited_info::keep_own_originals(stored, &before, edited, &mut merged);
    super::edited_info::keep_own_original_lyrics(&before, edited, &mut merged);
    let mut payload: SyncSong = serde_json::from_value(merged)?;
    payload.id = membership.id;
    payload.album = membership.album;
    payload.media_uri = membership.media_uri;
    payload.channel_id = membership.channel_id;
    payload.audio_id = membership.audio_id;
    payload.sub_audio_id = membership.sub_audio_id;
    payload.sync_membership_tokens = membership.sync_membership_tokens;
    payload.legacy_added_at = membership.legacy_added_at;
    payload.sync_metadata_version = payload
        .sync_metadata_version
        .max(CURRENT_SYNC_METADATA_VERSION);
    Ok(payload)
}

fn is_user_edit(field: &str) -> bool {
    field == "userLyricOffsetMs"
        || ["custom", "original", "matched", "lyricSync"]
            .iter()
            .any(|prefix| field.starts_with(prefix))
}

/// 同一个视频的两个不同分 P：同步回来的曲目 id 里没有 cid，只比 id 会当成同一首
pub fn are_different_video_parts(left: &TrackInfo, right: &TrackInfo) -> bool {
    matches!((video_part(left), video_part(right)), (Some(left), Some(right)) if left != right)
}

/// B 站视频的哪一个分 P；还不知道时为 None
pub fn video_part(track: &TrackInfo) -> Option<&str> {
    let song = track.sync_payload.as_ref();
    song.and_then(|song| trimmed_text(song.sub_audio_id.as_deref()))
        .or_else(|| song.and_then(|song| bilibili_cid_from_album(&song.album)))
        .or_else(|| bilibili_cid_from_album(&track.album))
}

fn fill_bilibili_sync_metadata(track: &TrackInfo, song: &mut SyncSong) {
    // 分 P 曲目的载荷可能只有平台身份，显示信息仍在外层曲目上
    fill_missing_display_info(track, song);
    if song.album.trim().is_empty() {
        song.album.clone_from(&track.album);
    }
    if bilibili_bvid_from_album(&song.album).is_none() {
        let cid = trimmed_text(song.sub_audio_id.as_deref())
            .or_else(|| bilibili_cid_from_album(&song.album));
        let bvid = bilibili_bvid_from_album(&track.album)
            .or_else(|| {
                song.audio_id
                    .as_deref()
                    .and_then(bilibili_bvid_from_audio_id)
            })
            .or_else(|| {
                track
                    .id
                    .strip_prefix("bilibili:")
                    .and_then(bilibili_bvid_from_audio_id)
            });
        if let (Some(cid), Some(bvid)) = (cid, bvid) {
            song.album = format!("Bilibili|{cid}|{bvid}");
        }
    }
}

struct SyncPlatformIdentity {
    id: String,
    media_uri: Option<String>,
    channel_id: Option<String>,
    audio_id: Option<String>,
    sub_audio_id: Option<String>,
}

fn sync_platform_identity(track: &TrackInfo) -> SyncPlatformIdentity {
    if let Some(server) = ServerSongRef::from_track_id(&track.id) {
        return SyncPlatformIdentity {
            id: server.numeric_id().to_string(),
            media_uri: Some(server.media_uri()),
            channel_id: Some(ServerSongRef::CHANNEL.into()),
            audio_id: Some(server.audio_id()),
            sub_audio_id: None,
        };
    }

    if let Some(song) = ModSongRef::from_track_id(&track.id) {
        return SyncPlatformIdentity {
            id: song.numeric_id().to_string(),
            media_uri: Some(song.media_uri()),
            channel_id: Some(ModSongRef::CHANNEL.into()),
            audio_id: Some(song.audio_id()),
            sub_audio_id: None,
        };
    }

    if let Some(nid) = track.id.strip_prefix("netease:") {
        return SyncPlatformIdentity {
            id: nid.to_string(),
            media_uri: None,
            channel_id: Some("netease".into()),
            audio_id: Some(nid.to_string()),
            sub_audio_id: None,
        };
    }

    if let Some(mid) = track.id.strip_prefix("qq:") {
        return SyncPlatformIdentity {
            id: stable_remote_android_id("qq", mid, "").to_string(),
            media_uri: None,
            channel_id: Some("qq".into()),
            audio_id: Some(mid.to_string()),
            sub_audio_id: None,
        };
    }

    if let Some(vid) = track.id.strip_prefix("youtube:") {
        return SyncPlatformIdentity {
            id: stable_sync_identity_id(vid).to_string(),
            media_uri: Some(build_youtube_music_media_uri(vid)),
            channel_id: Some("youtube_music".into()),
            audio_id: Some(vid.to_string()),
            sub_audio_id: None,
        };
    }

    if let Some(bili_id) = track.id.strip_prefix("bilibili:") {
        let audio_id = bilibili_bvid_from_album(&track.album)
            .unwrap_or_else(|| bili_id.split(':').next().unwrap_or(bili_id).trim());
        let sub_audio_id = bilibili_cid_from_album(&track.album);
        let sub_audio = sub_audio_id.unwrap_or("");
        return SyncPlatformIdentity {
            id: stable_remote_android_id("bilibili", audio_id, sub_audio).to_string(),
            media_uri: None,
            channel_id: Some("bilibili".into()),
            audio_id: Some(audio_id.to_owned()),
            sub_audio_id: sub_audio_id.map(str::to_owned),
        };
    }

    SyncPlatformIdentity {
        id: numeric_id_or_zero(&track.id).to_string(),
        media_uri: None,
        channel_id: None,
        audio_id: None,
        sub_audio_id: None,
    }
}

fn stable_remote_android_id(channel: &str, audio: &str, sub_audio: &str) -> i64 {
    if channel == "netease" {
        return audio
            .parse::<i64>()
            .unwrap_or_else(|_| stable_sync_identity_id(&format!("{channel}|{audio}")));
    }
    stable_sync_identity_id(&format!("{channel}|{audio}|{sub_audio}"))
}

fn numeric_id_or_zero(value: &str) -> i64 {
    value.parse::<i64>().unwrap_or(0)
}

fn bilibili_cid_from_album(album: &str) -> Option<&str> {
    album
        .strip_prefix("Bilibili|")
        .and_then(|identity| identity.split('|').next())
        .map(str::trim)
        .filter(|cid| !cid.is_empty())
}

fn bilibili_bvid_from_album(album: &str) -> Option<&str> {
    album
        .strip_prefix("Bilibili|")
        .and_then(|identity| identity.split('|').nth(1))
        .map(str::trim)
        .filter(|bvid| !bvid.is_empty())
}

fn bilibili_bvid_from_audio_id(audio_id: &str) -> Option<&str> {
    let bvid = audio_id.split(':').next()?.trim();
    let (prefix, suffix) = bvid.split_at_checked(2)?;
    (prefix.eq_ignore_ascii_case("BV")
        && !suffix.is_empty()
        && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()))
    .then_some(bvid)
}

/// SyncSong -> TrackInfo 转换
/// Android 端格式：
///   - 网易云: mediaUri 为空，id 为纯数字
///   - YouTube: mediaUri = "ytmusic://video/{videoId}"
///   - B站: album 以 "Bilibili" 开头，id 可能含 channelId 信息
///   - 本地: mediaUri 在同步时被清除
pub fn sync_song_to_track_pub(song: &SyncSong) -> TrackInfo {
    sync_song_to_track(song)
}

/// 不认识模组或服务器歌曲的旧版把同步来的歌存成了本地歌曲；认得出引用的换回本来的来源，其余返回 None
pub(crate) fn recognize_synced_track(track: &TrackInfo) -> Option<TrackInfo> {
    let song = track
        .sync_payload
        .as_ref()
        .filter(|_| track.source == TrackSource::Local)?;
    if song.server_song().is_none() && song.mod_song().is_none() {
        return None;
    }
    let known = sync_song_to_track(song);
    Some(TrackInfo {
        id: known.id,
        source: known.source,
        playlist_key: known.playlist_key,
        ..track.clone()
    })
}

fn sync_song_to_track(song: &SyncSong) -> TrackInfo {
    use neri_model::TrackSource;

    let channel = trimmed_text(song.channel_id.as_deref())
        .unwrap_or("")
        .to_ascii_lowercase();
    let audio_id = trimmed_text(song.audio_id.as_deref());
    let is_youtube = channel == "youtube_music"
        || channel == "youtubemusic"
        || channel == "youtube"
        || song.media_uri.starts_with("ytmusic://");
    let is_bilibili = channel == "bilibili" || song.album.starts_with("Bilibili");
    let is_qq = channel == "qq";
    let is_netease = channel == "netease" || (!song.id.is_empty() && song.media_uri.is_empty());

    let (full_id, source) = if let Some(server) = song.server_song() {
        (server.track_id(), TrackSource::Subsonic)
    } else if let Some(song) = song.mod_song() {
        (song.track_id(), TrackSource::Mod)
    } else if is_youtube {
        // ytmusic://video/{videoId}?playlistId=... -> 提取 videoId
        let video_id = audio_id
            .or_else(|| song.media_uri.strip_prefix("ytmusic://video/"))
            .unwrap_or(&song.id)
            .split('?')
            .next()
            .unwrap_or(&song.id);
        (format!("youtube:{}", video_id), TrackSource::Youtube)
    } else if is_bilibili {
        let bili_id = audio_id.unwrap_or(&song.id);
        (format!("bilibili:{}", bili_id), TrackSource::Bilibili)
    } else if is_qq {
        let qq_id = audio_id.unwrap_or(&song.id);
        (format!("qq:{}", qq_id), TrackSource::Qq)
    } else if is_netease {
        let netease_id = audio_id.unwrap_or(&song.id);
        (format!("netease:{}", netease_id), TrackSource::Netease)
    } else {
        // 无法识别来源
        (song.id.clone(), TrackSource::Local)
    };

    let display_cover = song
        .custom_cover_url
        .as_ref()
        .filter(|url| !url.trim().is_empty())
        .cloned()
        .or_else(|| (!song.cover_url.is_empty()).then(|| song.cover_url.clone()));
    let playback_album = if is_bilibili {
        let cid = trimmed_text(song.sub_audio_id.as_deref())
            .or_else(|| bilibili_cid_from_album(&song.album));
        let bvid = bilibili_bvid_from_album(&song.album)
            .or_else(|| audio_id.and_then(bilibili_bvid_from_audio_id))
            .or_else(|| bilibili_bvid_from_audio_id(&song.id));
        match (cid, bvid) {
            (Some(cid), Some(bvid)) => format!("Bilibili|{cid}|{bvid}"),
            (Some(cid), None) => format!("Bilibili|{cid}"),
            _ => song.album.clone(),
        }
    } else {
        song.album.clone()
    };
    let playlist_key = song.identity().stable_key();
    TrackInfo {
        id: full_id,
        title: song
            .custom_name
            .clone()
            .unwrap_or_else(|| song.name.clone()),
        artist: song
            .custom_artist
            .clone()
            .unwrap_or_else(|| song.artist.clone()),
        album: playback_album,
        duration_ms: song.duration_ms.max(0) as u64,
        source,
        url: String::new(), // URL 在播放时动态获取
        cover_url: display_cover,
        added_at: song.added_at.max(0),
        sync_payload: Some(song.normalized_for_sync()),
        playlist_key: Some(playlist_key),
    }
}

/// 本地歌单转换为同步格式
///
/// 读取失败必须中止同步：以空库继续会把"空态"推上云端，
/// 经 base-snapshot 删除检测放大为全设备数据丢失
fn local_sync_playlists(store: &PlaylistStore) -> Vec<SyncPlaylist> {
    let mut playlists: Vec<SyncPlaylist> = store
        .playlists
        .iter()
        .map(|pl| {
            let sync_id = sync_playlist_id(pl.id, &pl.name);
            SyncPlaylist {
                id: sync_id,
                name: pl.name.clone(),
                songs: tracks_to_sync_songs(&pl.tracks),
                created_at: pl.id,
                modified_at: pl.modified_at as i64,
                is_deleted: false,
                song_order_version: DISPLAY_ORDER_SONG_ORDER_VERSION,
            }
        })
        .collect();

    let existing_ids: HashSet<String> = playlists
        .iter()
        .map(|playlist| playlist.id.clone())
        .collect();
    for &deleted_id in &store.deleted_playlist_ids {
        let id = deleted_id.to_string();
        if existing_ids.contains(&id) {
            continue;
        }
        playlists.push(SyncPlaylist {
            id,
            name: String::new(),
            songs: Vec::new(),
            created_at: deleted_id,
            // 墓碑以删除时间作为修改时间（对齐 Android SyncPlaylistSnapshotMapping），每次快照都相同
            modified_at: store
                .deletion_time(deleted_id)
                .unwrap_or_else(|| chrono::Utc::now().timestamp_millis()),
            is_deleted: true,
            song_order_version: DISPLAY_ORDER_SONG_ORDER_VERSION,
        });
    }
    playlists
}

pub fn sync_playlist_id(id: i64, name: &str) -> String {
    system_playlist_id(id, name).unwrap_or(id).to_string()
}

/// 系统歌单 ID（对齐 Android FavoritesPlaylist / LocalFilesPlaylist）
pub const SYSTEM_FAVORITES_ID: i64 = -1001;
pub(crate) const SYSTEM_LOCAL_ID: i64 = -1002;

/// 识别系统歌单的候选名称，忽略大小写（对齐 Android buildSystemPlaylistCandidateNames）
const FAVORITES_NAMES: &[&str] = &[
    "我喜欢的音乐",
    "我喜歡的音樂",
    "お気に入りの曲",
    "Liked Songs",
    "My Favorite Music",
];
const LOCAL_NAMES: &[&str] = &[
    "本地文件",
    "Local Files",
    "本地音乐",
    "本機音樂",
    "ローカル音楽",
    "Local Music",
];

fn matches_any(names: &[&str], name: &str) -> bool {
    let name = name.trim().to_lowercase();
    !name.is_empty()
        && names
            .iter()
            .any(|candidate| candidate.to_lowercase() == name)
}

pub(crate) fn is_favorites_name(name: &str) -> bool {
    matches_any(FAVORITES_NAMES, name)
}
pub(crate) fn is_local_name(name: &str) -> bool {
    matches_any(LOCAL_NAMES, name)
}

/// 用户新建或改名时不能占用的名字（对齐 Android SystemLocalPlaylists.matchesReservedName）
pub(crate) fn is_reserved_playlist_name(name: &str) -> bool {
    is_favorites_name(name) || is_local_name(name)
}

/// 对齐 Android：固定 id 一定是系统歌单，名字只对负数 id 生效，
/// 用户自建的同名歌单（正数 id）仍是普通歌单，不会和系统歌单撞成同一个同步 id
pub(crate) fn system_playlist_id(id: i64, name: &str) -> Option<i64> {
    if id == SYSTEM_FAVORITES_ID || (id < 0 && is_favorites_name(name)) {
        Some(SYSTEM_FAVORITES_ID)
    } else if id == SYSTEM_LOCAL_ID || (id < 0 && is_local_name(name)) {
        Some(SYSTEM_LOCAL_ID)
    } else {
        None
    }
}

/// 系统歌单（我喜欢的音乐 / 本地文件）固定首尾，不参与自定义排序，也不能删除或改名
pub fn is_system_playlist(id: i64, name: &str) -> bool {
    system_playlist_id(id, name).is_some()
}

pub fn is_local_files_playlist(id: i64, name: &str) -> bool {
    system_playlist_id(id, name) == Some(SYSTEM_LOCAL_ID)
}

/// 解析 SyncPlaylist ID，识别系统歌单
fn resolve_system_id(sp_id: &str, sp_name: &str) -> i64 {
    if let Ok(id) = sp_id.parse::<i64>() {
        if id == SYSTEM_FAVORITES_ID {
            return SYSTEM_FAVORITES_ID;
        }
        if id == SYSTEM_LOCAL_ID {
            return SYSTEM_LOCAL_ID;
        }
        if id > 0 {
            return id;
        }
    }
    if is_favorites_name(sp_name) {
        return SYSTEM_FAVORITES_ID;
    }
    if is_local_name(sp_name) {
        return SYSTEM_LOCAL_ID;
    }
    0 // 需要分配新 ID
}

/// 在同一把歌单锁内读取本地快照、修改并写回：快照在锁外取的话，期间的本地编辑会被旧快照覆盖。
/// `edit` 返回换了 id 的歌单（新 id → 被它取代的本地 id），本地文件和封面照样从原来那份接过来
pub fn update_synced_playlists(
    state: &dyn SyncStateStore,
    edit: impl FnOnce(&mut SyncData) -> AppResult<HashMap<String, String>>,
) -> AppResult<()> {
    let _guard = playlist::lock_io();
    let mut data = build_local_sync_data(state, None, None, None)?;
    let replaced = edit(&mut data)?;
    save_synced_playlists_locked(&data, &replaced)
}

const LOCAL_CHANGED_DURING_SYNC: &str =
    "Local playlists changed during sync; remote result was not applied";

/// 仅在同步期间没有本地歌单写入时应用合并结果
///
/// 网络请求可能持续数秒，期间用户仍可编辑歌单。epoch 变化时拒绝回写，
/// 保留用户刚写入的数据，下一轮同步再合并远端结果，避免静默覆盖本地编辑
pub(super) fn ensure_local_playlist_epoch(expected_epoch: u64) -> AppResult<()> {
    if playlist::io_epoch() != expected_epoch {
        return Err(AppError::Other(LOCAL_CHANGED_DURING_SYNC.into()));
    }
    Ok(())
}

/// 这类失败没有写回任何本地数据，命令层应返回 deferred 结果让前端补一轮同步，而不是报错
pub fn is_local_change_conflict(error: &AppError) -> bool {
    matches!(error, AppError::Other(message) if message == LOCAL_CHANGED_DURING_SYNC)
}

/// 将同步合并后的歌单回写到本地存储（对齐 Android applyMergedDataToLocal），调用方持有歌单锁
fn save_synced_playlists_locked(
    merged: &SyncData,
    replaced: &HashMap<String, String>,
) -> AppResult<()> {
    let store = merged_playlist_store(merged, PlaylistStore::load()?, replaced);
    // 歌单与收藏（含删除墓碑）在同一事务里落库，不会出现只写了一半的同步结果；
    // 写失败必须上抛，静默吞掉会让用户以为已同步
    crate::db::user_db()?.write(|transaction| {
        store.save_into(transaction)?;
        crate::library::favorites::save_into(transaction, &merged.favorite_playlists)
    })?;
    playlist::mark_io_changed();
    Ok(())
}

/// 以本地歌单库为基底构建合并后的歌单库（保留本地 ID 映射与本地文件曲目）。
/// 本地库读取失败时调用方必须中止回写：在空库上重建会把用户本地独有的歌单 ID 映射全部丢弃
fn merged_playlist_store(
    merged: &SyncData,
    mut store: PlaylistStore,
    replaced: &HashMap<String, String>,
) -> PlaylistStore {
    let existing_playlists = store.playlists.clone();

    let mut new_playlists: Vec<Playlist> = Vec::new();
    let mut max_id: i64 = existing_playlists
        .iter()
        .map(|p| p.id)
        .filter(|&id| id > 0)
        .max()
        .unwrap_or(0);
    let mut active_ids = HashSet::new();
    let mut deleted_ids = HashMap::new();

    for sp in &merged.playlists {
        if sp.is_deleted {
            if let Ok(id) = sp.id.parse::<i64>() {
                deleted_ids.insert(id, sp.modified_at);
            }
            continue;
        }
        let playlist = sp.normalized_for_display_order();

        let mut local_id = resolve_system_id(&playlist.id, &playlist.name);
        if local_id == 0 {
            local_id = playlist
                .id
                .parse::<i64>()
                .ok()
                .filter(|&id| id > 0)
                .or_else(|| {
                    existing_playlists
                        .iter()
                        .find(|p| p.name == playlist.name)
                        .map(|p| p.id)
                })
                .unwrap_or_else(|| {
                    max_id += 1;
                    max_id
                });
        }

        // 检查 ID 冲突
        if new_playlists.iter().any(|p| p.id == local_id) {
            max_id += 1;
            local_id = max_id;
        }
        active_ids.insert(local_id);

        let previous_id = replaced.get(&playlist.id).unwrap_or(&playlist.id);
        let current_playlist = existing_playlists.iter().find(|current| {
            current.id == local_id || sync_playlist_id(current.id, &current.name) == *previous_id
        });
        let mut seen_song_keys = HashSet::new();
        let mut tracks: Vec<TrackInfo> = playlist
            .songs
            .iter()
            .filter(|song| {
                let keys = song.identity_keys();
                if keys.iter().any(|key| seen_song_keys.contains(key)) {
                    return false;
                }
                seen_song_keys.extend(keys);
                true
            })
            .map(sync_song_to_track)
            .filter(|track| !track.id.is_empty())
            .collect();
        if let Some(current) = current_playlist {
            restore_local_covers(&mut tracks, &current.tracks);
            tracks = keep_local_tracks_in_place(tracks, &current.tracks);
        }

        new_playlists.push(Playlist {
            id: local_id,
            name: playlist.name,
            tracks,
            modified_at: playlist.modified_at.max(0) as u64,
        });
    }

    for (id, deleted_at) in deleted_ids {
        if active_ids.contains(&id) {
            continue;
        }
        store.record_playlist_deletion(id, deleted_at);
    }
    // 比墓碑新的活歌单赢了合并（对齐 Android shouldKeepPlaylistDeleted），本地墓碑随之撤销
    store
        .deleted_playlist_ids
        .retain(|id| !active_ids.contains(id));
    store
        .deleted_playlist_times
        .retain(|id, _| !active_ids.contains(id));

    // 排序：我喜欢的音乐始终第一，本地文件始终最后，其余保持原序
    new_playlists.sort_by(|a, b| {
        let rank = |p: &Playlist| -> i32 {
            if p.id == SYSTEM_FAVORITES_ID {
                -1
            } else if p.id == SYSTEM_LOCAL_ID {
                i32::MAX
            } else {
                0
            }
        };
        rank(a).cmp(&rank(b))
    });

    store.playlists = new_playlists;
    store.playlist_song_deletions = merged
        .playlist_song_deletions
        .iter()
        .map(|deletion| {
            let mut normalized = deletion.clone();
            normalized.removed_membership_tokens =
                normalize_sync_causal_tokens(&deletion.removed_membership_tokens);
            normalized
        })
        .collect();
    store.fix_next_id();
    store
}

/// 本地文件不参与同步，回写时仍跟在原来的前一首后面，不能每轮同步都被挤到歌单末尾；
/// 同一处新同步来的歌按加入时间与它们排先后
fn keep_local_tracks_in_place(synced: Vec<TrackInfo>, current: &[TrackInfo]) -> Vec<TrackInfo> {
    let mut positions: HashMap<&str, usize> = HashMap::new();
    for (index, track) in synced.iter().enumerate() {
        positions.entry(track.id.as_str()).or_insert(index);
    }
    // 旧版认不出来源的歌也存成了本地歌曲，新版认出来后同步的就是它，留着会变成两首
    let synced_keys: HashSet<&str> = synced
        .iter()
        .filter_map(|track| track.playlist_key.as_deref())
        .collect();
    let is_synced = |track: &TrackInfo| {
        track
            .sync_payload
            .as_ref()
            .is_some_and(|song| synced_keys.contains(song.identity().stable_key().as_str()))
    };
    let mut known = HashSet::new();
    let mut placed = HashSet::new();
    // 第 0 组排在最前，第 n 组跟在 synced 的第 n 首后面
    let mut groups: Vec<Vec<TrackInfo>> = vec![Vec::new(); synced.len() + 1];
    let mut group = 0;
    for track in current {
        if let Some(index) = positions.get(track.id.as_str()) {
            known.insert(*index);
            group = index + 1;
        } else if track.source == TrackSource::Local
            && !is_synced(track)
            && placed.insert(track.id.as_str())
        {
            groups[group].push(track.clone());
        }
    }
    let mut groups = groups.into_iter();
    let mut waiting: VecDeque<TrackInfo> = groups.next().unwrap_or_default().into();
    let mut tracks = Vec::with_capacity(synced.len() + placed.len());
    for ((index, track), following) in synced.into_iter().enumerate().zip(groups) {
        let newest_first = |local: &TrackInfo| track.added_at <= local.added_at;
        while waiting
            .front()
            .is_some_and(|local| known.contains(&index) || newest_first(local))
        {
            tracks.extend(waiting.pop_front());
        }
        tracks.push(track);
        waiting.extend(following);
    }
    tracks.extend(waiting);
    tracks
}

/// 上传时去掉了只在本机有效的封面，回写本地时按曲目把本机原来的补回来（对齐 Android SyncCoverMapping）
fn restore_local_covers(tracks: &mut [TrackInfo], previous: &[TrackInfo]) {
    use super::models::is_shareable_cover_url;
    let previous: HashMap<&str, &TrackInfo> = previous
        .iter()
        .map(|track| (track.id.as_str(), track))
        .collect();
    let local_only = |value: &Option<String>| {
        value
            .as_deref()
            .is_some_and(|url| !url.trim().is_empty() && !is_shareable_cover_url(url))
    };
    for track in tracks.iter_mut() {
        let Some(before) = previous.get(track.id.as_str()) else {
            continue;
        };
        if let (Some(payload), Some(before_payload)) =
            (track.sync_payload.as_mut(), before.sync_payload.as_ref())
        {
            if payload.cover_url.is_empty()
                && !before_payload.cover_url.is_empty()
                && !is_shareable_cover_url(&before_payload.cover_url)
            {
                payload.cover_url = before_payload.cover_url.clone();
            }
            if payload.original_cover_url.is_none()
                && local_only(&before_payload.original_cover_url)
            {
                payload.original_cover_url = before_payload.original_cover_url.clone();
            }
            if payload.custom_cover_url.is_none() && local_only(&before_payload.custom_cover_url) {
                payload.custom_cover_url = before_payload.custom_cover_url.clone();
                // 自定义封面优先显示，与 sync_song_to_track 一致
                track.cover_url = payload.custom_cover_url.clone();
                continue;
            }
        }
        if track
            .cover_url
            .as_deref()
            .is_none_or(|url| url.trim().is_empty())
            && local_only(&before.cover_url)
        {
            track.cover_url = before.cover_url.clone();
        }
    }
}

/// 读取收藏歌单（供 list 命令调用，隐藏墓碑）
pub fn load_favorite_playlists() -> AppResult<Vec<SyncFavoritePlaylist>> {
    crate::library::favorites::load(false)
}

pub fn update_favorite_playlists<T>(
    update: impl FnOnce(&mut Vec<SyncFavoritePlaylist>) -> AppResult<T>,
) -> AppResult<T> {
    crate::library::favorites::update(update)
}

fn local_playlist_song_deletions(store: &PlaylistStore) -> Vec<SyncPlaylistSongDeletion> {
    store
        .playlist_song_deletions
        .iter()
        .cloned()
        .map(|mut deletion| {
            deletion.removed_membership_tokens =
                normalize_sync_causal_tokens(&deletion.removed_membership_tokens);
            deletion
        })
        .collect()
}

/// 加载这个同步目标上次同步后的歌单先后和每个歌单里的歌（三方合并的基线）
pub fn load_base_snapshot(scope: &str) -> AppResult<merge::SyncBase> {
    crate::db::user_db()?.read(|connection| super::storage::load_base_snapshot(connection, scope))
}

pub(super) fn note_publishing(
    local: &SyncData,
    published: &SyncData,
    pending: &merge::PendingRenames,
    scope: &str,
) -> AppResult<()> {
    crate::db::user_db()?.write(|transaction| {
        super::storage::note_publishing(transaction, local, published, pending, scope)
    })
}

pub(super) fn confirm_published(
    local: &SyncData,
    published: &SyncData,
    pending: &merge::PendingRenames,
    scope: &str,
) -> AppResult<()> {
    crate::db::user_db()?.write(|transaction| {
        super::storage::confirm_published(transaction, local, published, pending, scope)
    })
}

/// 读取可选 JSON 文件：不存在表示首次运行，损坏则隔离现场并失败。
/// 把解析错误当空数据会在下一轮同步中覆盖原文件并扩散错误状态（SY-4）。
fn read_optional_json<T>(path: &std::path::Path, label: &str) -> AppResult<Option<T>>
where
    T: serde::de::DeserializeOwned,
{
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(AppError::Other(format!("读取 {label} 失败: {error}"))),
    };

    match serde_json::from_str::<T>(&content) {
        Ok(value) => Ok(Some(value)),
        Err(error) => {
            let quarantined = neri_common::fsutil::quarantine_corrupt_file(path);
            log::error!(
                target: "sync",
                "{label} 解析失败, 现场已隔离到 {:?}: {error}",
                quarantined
            );
            Err(AppError::Other(format!(
                "{label} 已损坏, 原文件已隔离到 {:?}: {error}",
                quarantined
            )))
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use neri_model::{TrackInfo, TrackSource};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn local_covers_stripped_for_upload_come_back_on_write_back() {
        let local_track = |cover: Option<&str>, payload: SyncSong| TrackInfo {
            id: "netease:1".into(),
            title: "Song".into(),
            artist: String::new(),
            album: String::new(),
            duration_ms: 0,
            source: TrackSource::Netease,
            url: String::new(),
            cover_url: cover.map(String::from),
            added_at: 0,
            sync_payload: Some(payload),
            playlist_key: None,
        };
        let before = local_track(
            Some("D:\\custom.png"),
            SyncSong {
                custom_cover_url: Some("D:\\custom.png".into()),
                cover_url: "https://p1.music.126.net/a.jpg".into(),
                ..Default::default()
            },
        );
        let mut synced = vec![local_track(
            Some("https://p1.music.126.net/a.jpg"),
            SyncSong {
                cover_url: "https://p1.music.126.net/a.jpg".into(),
                ..Default::default()
            },
        )];
        restore_local_covers(&mut synced, std::slice::from_ref(&before));
        assert_eq!(synced[0].cover_url.as_deref(), Some("D:\\custom.png"));
        assert_eq!(
            synced[0]
                .sync_payload
                .as_ref()
                .unwrap()
                .custom_cover_url
                .as_deref(),
            Some("D:\\custom.png")
        );

        // 另一端换了可以分享的自定义封面时，以它为准
        let mut replaced = vec![local_track(
            Some("https://p1.music.126.net/new.jpg"),
            SyncSong {
                custom_cover_url: Some("https://p1.music.126.net/new.jpg".into()),
                ..Default::default()
            },
        )];
        restore_local_covers(&mut replaced, std::slice::from_ref(&before));
        assert_eq!(
            replaced[0].cover_url.as_deref(),
            Some("https://p1.music.126.net/new.jpg")
        );
    }

    /// 记录取自合并结果，下次却拿本机歌单库读出来的去比：没有人动过时两者必须一样，
    /// 否则每个歌单都会被当成本机改过
    #[test]
    fn an_untouched_playlist_still_matches_its_record_after_the_local_library() {
        let song = |id: &str, album: &str, channel: Option<&str>, uri: &str, added_at| SyncSong {
            id: id.into(),
            name: "Song".into(),
            album: album.into(),
            media_uri: uri.into(),
            channel_id: channel.map(String::from),
            added_at,
            ..Default::default()
        };
        let songs = vec![
            song("5", "Album", None, "", 60),
            song("4", "Bilibili|7|BV1xx", None, "", 50),
            song("3", "Bilibili", Some("bilibili"), "", 40),
            song("0", "Album", None, "ytmusic://video/abc?playlistId=p", 30),
            SyncSong {
                audio_id: Some("mid".into()),
                ..song("2", "Album", Some("qq"), "", 20)
            },
            song("1", "netease", Some("netease"), "", 0),
        ];
        let playlist = SyncPlaylist {
            id: "7".into(),
            name: " 歌单 ".into(),
            songs,
            created_at: 7,
            modified_at: 60,
            is_deleted: false,
            song_order_version: DISPLAY_ORDER_SONG_ORDER_VERSION,
        };
        let data = SyncData {
            playlists: vec![playlist],
            ..Default::default()
        };
        let merged = merge::three_way_merge(&data, &data, 0, &Default::default());

        let database = crate::db::UserDatabase::open_in_memory().unwrap();
        let store = merged_playlist_store(&merged, PlaylistStore::default(), &HashMap::new());
        database
            .write(|transaction| store.save_into(transaction))
            .unwrap();
        let stored = database.read(PlaylistStore::load_from).unwrap();

        assert_eq!(
            merge::record_playlists(
                &local_sync_playlists(&stored),
                &Default::default(),
                Default::default()
            ),
            merge::record_playlists(&merged.playlists, &Default::default(), Default::default())
        );
    }

    #[test]
    fn tombstones_keep_their_deletion_time_across_snapshots() {
        let mut store = playlist::PlaylistStore::default();
        store.record_playlist_deletion(77, 1_234);
        let first = local_sync_playlists(&store);
        let second = local_sync_playlists(&store);
        assert!(first[0].is_deleted);
        assert_eq!(
            first[0].modified_at, 1_234,
            "the tombstone carries the deletion time, not the upload time"
        );
        assert_eq!(second[0].modified_at, first[0].modified_at);
    }

    #[test]
    fn only_fixed_or_negative_ids_are_system_playlists() {
        assert_eq!(
            system_playlist_id(-1001, "Renamed elsewhere"),
            Some(SYSTEM_FAVORITES_ID)
        );
        assert_eq!(
            system_playlist_id(-5, "my favorite music"),
            Some(SYSTEM_FAVORITES_ID)
        );
        assert_eq!(system_playlist_id(-7, "Local Files"), Some(SYSTEM_LOCAL_ID));
        assert_eq!(system_playlist_id(42, "Liked Songs"), None);
        assert_eq!(system_playlist_id(43, "本地文件"), None);

        let mut store = playlist::PlaylistStore::default();
        store.playlists = vec![
            playlist::Playlist {
                id: -1001,
                name: "我喜欢的音乐".into(),
                tracks: Vec::new(),
                modified_at: 1,
            },
            playlist::Playlist {
                id: 42,
                name: "Liked Songs".into(),
                tracks: Vec::new(),
                modified_at: 1,
            },
        ];
        let ids: Vec<_> = local_sync_playlists(&store)
            .into_iter()
            .map(|playlist| playlist.id)
            .collect();
        assert_eq!(
            ids,
            vec!["-1001", "42"],
            "a look-alike user playlist must not collide with favorites"
        );
    }

    #[test]
    fn synced_lyric_offsets_come_from_live_local_playlists_only() {
        let song = |id: &str, offset| SyncSong {
            id: id.into(),
            name: "Song".into(),
            user_lyric_offset_ms: offset,
            ..Default::default()
        };
        let playlist = |id: &str, songs, is_deleted| crate::sync::models::SyncPlaylist {
            id: id.into(),
            name: id.into(),
            songs,
            created_at: 1,
            modified_at: 1,
            is_deleted,
            song_order_version: 0,
        };
        let data = SyncData {
            playlists: vec![
                playlist("1", vec![song("100", -200), song("101", 0)], false),
                playlist("2", vec![song("100", 300), song("100", -200)], false),
                playlist("3", vec![song("102", 50)], true),
            ],
            ..Default::default()
        };
        let offsets = synced_lyric_offsets(&data, &data);
        assert_eq!(offsets.get("netease:100"), Some(&vec![-200, 300]));
        assert!(
            !offsets.contains_key("netease:101"),
            "0 carries no information"
        );
        assert!(
            !offsets.contains_key("netease:102"),
            "deleted playlists do not count"
        );
    }

    #[test]
    fn synced_lyric_offsets_tell_the_parts_of_one_video_apart() {
        let part = |cid: &str, offset| SyncSong {
            channel_id: Some("bilibili".into()),
            audio_id: Some("170001".into()),
            sub_audio_id: Some(cid.into()),
            user_lyric_offset_ms: offset,
            ..Default::default()
        };
        let data = SyncData {
            playlists: vec![SyncPlaylist {
                id: "1".into(),
                name: "Videos".into(),
                songs: vec![part("11", 300), part("22", -200)],
                created_at: 1,
                modified_at: 1,
                is_deleted: false,
                song_order_version: 0,
            }],
            ..Default::default()
        };
        let expected = [("bilibili:170001:11", 300), ("bilibili:170001:22", -200)]
            .map(|(key, offset)| (key.to_string(), vec![offset]));
        assert_eq!(synced_lyric_offsets(&data, &data), HashMap::from(expected));
    }

    #[test]
    fn only_an_offset_that_this_sync_cleared_counts_as_reset() {
        let song = |id: &str, offset| SyncSong {
            id: id.into(),
            name: "Song".into(),
            user_lyric_offset_ms: offset,
            ..Default::default()
        };
        let data = |playlists: Vec<(&str, Vec<SyncSong>)>| SyncData {
            playlists: playlists
                .into_iter()
                .map(|(id, songs)| crate::sync::models::SyncPlaylist {
                    id: id.into(),
                    name: id.into(),
                    songs,
                    created_at: 1,
                    modified_at: 1,
                    is_deleted: false,
                    song_order_version: 0,
                })
                .collect(),
            ..Default::default()
        };
        let local = data(vec![
            ("1", vec![song("reset", 500), song("kept", 500)]),
            ("2", vec![song("kept", 500), song("never", 0)]),
            ("3", vec![song("moved", 500)]),
            ("4", vec![song("moved", 0)]),
        ]);
        let merged = data(vec![
            ("1", vec![song("reset", 0), song("kept", 0)]),
            ("2", vec![song("kept", 500), song("never", 0)]),
            // 有偏移的那一份移出了歌单，剩下的一份本来就是 0
            ("3", vec![]),
            ("4", vec![song("moved", 0)]),
        ]);
        let expected = [("netease:reset", vec![0]), ("netease:kept", vec![500])]
            .map(|(id, values)| (id.to_string(), values));
        assert_eq!(
            synced_lyric_offsets(&local, &merged),
            HashMap::from(expected)
        );
    }

    #[test]
    fn rebuilding_frontend_history_keeps_remote_resume_until_the_desktop_knows_it() {
        let track = TrackInfo {
            id: "netease:1".into(),
            title: "Episode".into(),
            artist: String::new(),
            album: String::new(),
            duration_ms: 1_800_000,
            source: TrackSource::Netease,
            url: String::new(),
            cover_url: None,
            added_at: 0,
            sync_payload: None,
            playlist_key: None,
        };
        let song = track_to_sync_song(&track);
        let remote = SyncRecentPlay {
            song_id: song.id.clone(),
            song,
            played_at: 100,
            device_id: "android".into(),
            resume_position_ms: 600_000,
        };
        let stored = std::slice::from_ref(&remote);
        let entry = |played_at, resume_position_ms| SyncHistoryEntry {
            track: track.clone(),
            played_at,
            resume_position_ms,
        };

        let same_play = history_entries_to_sync(&[entry(100, Some(0))], "desktop", stored);
        assert_eq!(
            (
                same_play[0].resume_position_ms,
                same_play[0].device_id.as_str()
            ),
            (600_000, "android")
        );

        let unknown = history_entries_to_sync(&[entry(200, None)], "desktop", stored);
        assert_eq!(
            (unknown[0].resume_position_ms, unknown[0].device_id.as_str()),
            (600_000, "desktop"),
            "a replay recorded before the desktop knew the position must not erase it"
        );

        let reset = history_entries_to_sync(&[entry(200, Some(0))], "desktop", stored);
        assert_eq!(
            reset[0].resume_position_ms, 0,
            "a position the desktop reset wins on recency"
        );
    }

    #[test]
    fn history_lookup_by_song_matches_scanning_every_stored_play() {
        let track = |id: u64| TrackInfo {
            id: format!("netease:{id}"),
            title: format!("Song {id}"),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_ms: 1_000,
            source: TrackSource::Netease,
            url: String::new(),
            cover_url: None,
            added_at: 0,
            sync_payload: None,
            playlist_key: None,
        };
        let stored: Vec<SyncRecentPlay> = (0..60)
            .map(|index| {
                let song = track_to_sync_song(&track(index % 7));
                SyncRecentPlay {
                    song_id: song.id.clone(),
                    song,
                    played_at: (index as i64 * 13) % 40,
                    device_id: format!("device-{index}"),
                    resume_position_ms: index as i64,
                }
            })
            .collect();
        let entries: Vec<SyncHistoryEntry> = (0..80)
            .map(|index| SyncHistoryEntry {
                track: track(index % 9),
                played_at: index as i64 % 40,
                resume_position_ms: (index % 3 == 0).then_some(index as i64 - 5),
            })
            .collect();

        let converted = history_entries_to_sync(&entries, "desktop", &stored);
        assert_eq!(converted.len(), entries.len());
        for (entry, converted) in entries.iter().zip(&converted) {
            let key = converted.song.identity().stable_key();
            let same_song: Vec<&SyncRecentPlay> = stored
                .iter()
                .filter(|play| play.song.identity().stable_key() == key)
                .collect();
            let same_play = same_song
                .iter()
                .find(|play| play.played_at == entry.played_at);
            let latest = same_song.iter().max_by_key(|play| play.played_at);
            let position = match (same_play, entry.resume_position_ms) {
                (Some(play), _) => play.resume_position_ms,
                (None, Some(position)) => position.max(0),
                (None, None) => latest.map_or(0, |play| play.resume_position_ms),
            };
            let device = same_play.map_or("desktop", |play| play.device_id.as_str());
            assert_eq!(
                (converted.resume_position_ms, converted.device_id.as_str()),
                (position, device)
            );
        }
    }

    /// 回归：导入的歌单按名字取代本地那个并换了 id，回写时找不到原歌单，里面的本地文件丢失
    #[test]
    fn a_playlist_replaced_under_another_id_keeps_its_local_files() {
        let track = |id: &str, source| TrackInfo {
            id: id.into(),
            title: id.into(),
            artist: String::new(),
            album: String::new(),
            duration_ms: 1_000,
            source,
            url: String::new(),
            cover_url: None,
            added_at: 1,
            sync_payload: None,
            playlist_key: None,
        };
        let store = || {
            let mut store = PlaylistStore::default();
            store.playlists = vec![Playlist {
                id: 2,
                name: "Mix".into(),
                tracks: vec![track("local:song", TrackSource::Local)],
                modified_at: 30,
            }];
            store
        };
        let merged = SyncData {
            playlists: vec![SyncPlaylist {
                id: "10".into(),
                name: "Mix".into(),
                songs: Vec::new(),
                created_at: 1,
                modified_at: 10,
                is_deleted: false,
                song_order_version: 1,
            }],
            ..SyncData::default()
        };
        let written = |replaced: &[(&str, &str)]| {
            let replaced = replaced
                .iter()
                .map(|(new, old)| (new.to_string(), old.to_string()))
                .collect();
            merged_playlist_store(&merged, store(), &replaced)
                .playlists
                .into_iter()
                .map(|playlist| (playlist.id, playlist.tracks.len()))
                .collect::<Vec<_>>()
        };
        assert_eq!(written(&[("10", "2")]), [(10, 1)]);
        // 普通同步里的同名歌单互不相干
        assert_eq!(written(&[]), [(10, 0)]);
    }

    /// 不认识模组歌曲的旧版存下的样子：来源是本地，编号是纯数字，键和现在算的不同
    fn stored_by_an_older_release(song: &SyncSong) -> TrackInfo {
        TrackInfo {
            id: song.id.clone(),
            source: TrackSource::Local,
            playlist_key: Some("1|mod|".into()),
            ..sync_song_to_track(song)
        }
    }

    fn mod_track(song_id: &str, added_at: i64) -> TrackInfo {
        let mut song = track(&format!("mod:v1:com.example.radio:{song_id}"), added_at);
        song.source = TrackSource::Mod;
        song
    }

    /// 回归：旧版把模组歌曲存成本地歌曲，更新后同步又加了一份，歌单里同一首歌出现两次
    #[test]
    fn a_song_an_older_release_took_for_a_local_file_is_not_doubled_by_the_next_sync() {
        let song = track_to_sync_song(&mod_track("U29uZw", 7));
        let local_file = TrackInfo {
            source: TrackSource::Local,
            ..track("local:song", 3)
        };
        let mut store = PlaylistStore::default();
        store.ensure_system_playlist(SYSTEM_FAVORITES_ID, "我喜欢的音乐");
        store.playlists[0].tracks = vec![stored_by_an_older_release(&song), local_file];
        let merged = SyncData {
            playlists: vec![SyncPlaylist {
                id: SYSTEM_FAVORITES_ID.to_string(),
                name: "我喜欢的音乐".into(),
                songs: vec![song],
                created_at: 1,
                modified_at: 10,
                is_deleted: false,
                song_order_version: 1,
            }],
            ..SyncData::default()
        };

        let written = merged_playlist_store(&merged, store, &HashMap::new());
        let ids: Vec<&str> = written.playlists[0]
            .tracks
            .iter()
            .map(|track| track.id.as_str())
            .collect();
        assert_eq!(ids, ["mod:v1:com.example.radio:U29uZw", "local:song"]);
    }

    #[test]
    fn only_songs_with_a_known_reference_leave_the_local_source() {
        let song = track_to_sync_song(&mod_track("U29uZw", 7));
        let stored = TrackInfo {
            title: "Renamed".into(),
            added_at: 9,
            ..stored_by_an_older_release(&song)
        };
        let found = recognize_synced_track(&stored).unwrap();
        assert_eq!(found.id, "mod:v1:com.example.radio:U29uZw");
        assert_eq!(found.source, TrackSource::Mod);
        assert_eq!((found.title.as_str(), found.added_at), ("Renamed", 9));
        assert_eq!(
            found.playlist_key,
            Some(playlist_track_identity_key_pub(&found))
        );
        assert!(recognize_synced_track(&found).is_none());

        let mut local_file = track("local:song", 3);
        local_file.source = TrackSource::Local;
        assert!(recognize_synced_track(&local_file).is_none());
        local_file.sync_payload = Some(track_to_sync_song(&local_file));
        assert!(recognize_synced_track(&local_file).is_none());
    }

    #[test]
    fn local_files_keep_their_place_when_a_sync_is_written_back() {
        let track = |id: &str, added_at: i64| TrackInfo {
            id: id.into(),
            title: id.into(),
            artist: String::new(),
            album: String::new(),
            duration_ms: 1_000,
            source: if id.starts_with("local:") {
                TrackSource::Local
            } else {
                TrackSource::Netease
            },
            url: String::new(),
            cover_url: None,
            added_at,
            sync_payload: None,
            playlist_key: None,
        };
        let current = [
            track("local:top", 90),
            track("netease:1", 80),
            track("local:middle", 70),
            track("netease:2", 60),
            track("netease:3", 50),
            track("local:end", 40),
        ];
        let ids = |synced: &[(&str, i64)]| -> Vec<String> {
            let synced = synced.iter().map(|(id, at)| track(id, *at)).collect();
            let kept = keep_local_tracks_in_place(synced, &current);
            kept.into_iter().map(|track| track.id).collect()
        };

        assert_eq!(
            ids(&[("netease:1", 80), ("netease:2", 60), ("netease:3", 50)]),
            current
                .iter()
                .map(|track| track.id.clone())
                .collect::<Vec<_>>(),
            "a sync without changes keeps the order"
        );
        assert_eq!(
            ids(&[
                ("netease:new", 95),
                ("netease:older", 85),
                ("netease:1", 80),
                ("netease:3", 50)
            ]),
            [
                "netease:new",
                "local:top",
                "netease:older",
                "netease:1",
                "local:middle",
                "netease:3",
                "local:end"
            ],
            "new songs are placed by time, and a removed neighbour does not move the local file"
        );
        assert_eq!(ids(&[]), ["local:top", "local:middle", "local:end"]);
    }

    async fn mock_github_server(responses: Vec<String>) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            for response in responses {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0_u8; 4096];
                let _ = socket.read(&mut request).await.unwrap();
                socket.write_all(response.as_bytes()).await.unwrap();
                socket.shutdown().await.unwrap();
            }
        });
        (format!("http://{}", address), handle)
    }

    /// 同 github_api 测试：mock server 在回环地址，必须绕开系统代理
    fn loopback_client() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("failed to build loopback test client")
    }

    fn github_response(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            status,
            body.len(),
            body
        )
    }

    fn github_config() -> GitHubSyncConfig {
        GitHubSyncConfig {
            owner: "owner".into(),
            repo: "repo".into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn remote_api_failure_is_not_treated_as_initial_sync() {
        let (base, server) = mock_github_server(vec![github_response(
            "500 Internal Server Error",
            r#"{"message":"temporary failure"}"#,
        )])
        .await;
        let api = GitHubApiClient::new_with_api_base(&loopback_client(), "token", &base);

        let error = fetch_remote_snapshot(&api, &github_config(), "backup.bin", true)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("500"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn initial_sync_requires_both_remote_formats_to_be_missing() {
        let (base, server) = mock_github_server(vec![
            github_response("404 Not Found", "{}"),
            github_response("404 Not Found", "{}"),
        ])
        .await;
        let api = GitHubApiClient::new_with_api_base(&loopback_client(), "token", &base);

        let snapshot = fetch_remote_snapshot(&api, &github_config(), "backup.bin", true)
            .await
            .unwrap();

        assert!(snapshot.is_none());
        server.await.unwrap();
    }

    #[test]
    fn stale_playlist_epoch_rejects_sync_before_remote_upload() {
        let expected_epoch = playlist::io_epoch().wrapping_add(1);
        let error = ensure_local_playlist_epoch(expected_epoch)
            .expect_err("a stale local epoch must reject before remote upload");

        assert!(error
            .to_string()
            .contains("Local playlists changed during sync"));
        assert!(is_local_change_conflict(&error));
        assert!(!is_local_change_conflict(&AppError::Other(
            "Sync failed".into()
        )));
    }

    #[test]
    fn corrupt_optional_json_is_quarantined_and_returns_error() {
        let dir = std::env::temp_dir().join(format!(
            "neri-sync-optional-json-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("favorites.json");
        std::fs::write(&path, b"{not-json").unwrap();

        let error = read_optional_json::<Vec<SyncFavoritePlaylist>>(&path, "favorites.json")
            .expect_err("corrupt optional JSON must stop the read");

        assert!(error.to_string().contains("favorites.json"));
        assert!(!path.exists());
        let quarantined: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("favorites.json.corrupt-")
            })
            .collect();
        assert_eq!(quarantined.len(), 1);
        assert_eq!(std::fs::read(quarantined[0].path()).unwrap(), b"{not-json");

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sync_song_conversion_preserves_playlist_added_at() {
        let songs = tracks_to_sync_songs_pub(&[track("netease:1", 123), track("netease:2", 0)]);

        assert_eq!(
            songs.iter().map(|song| song.added_at).collect::<Vec<_>>(),
            vec![123, 0]
        );

        let imported = sync_song_to_track(&SyncSong {
            id: "42".into(),
            name: "Remote".into(),
            album: "netease".into(),
            added_at: 777,
            channel_id: Some("netease".into()),
            audio_id: Some("42".into()),
            ..Default::default()
        });
        let roundtrip = tracks_to_sync_songs_pub(&[imported]);

        assert_eq!(roundtrip[0].added_at, 777);
    }

    fn with_payload(id: &str, payload: serde_json::Value) -> TrackInfo {
        TrackInfo {
            source: match id.split(':').next() {
                Some("qq") => TrackSource::Qq,
                Some("youtube") => TrackSource::Youtube,
                Some("bilibili") => TrackSource::Bilibili,
                _ => TrackSource::Netease,
            },
            sync_payload: serde_json::from_value(payload).unwrap(),
            ..track(id, 123)
        }
    }

    #[test]
    fn a_payload_with_only_edits_keeps_the_song_it_belongs_to() {
        for id in ["netease:1", "qq:mid", "youtube:abc", "bilibili:170001"] {
            let untouched = track_to_sync_song(&with_payload(id, serde_json::Value::Null));
            let edited = track_to_sync_song(&with_payload(
                id,
                serde_json::json!({ "userLyricOffsetMs": 500, "syncMetadataVersion": 1 }),
            ));
            assert_eq!(edited.identity(), untouched.identity(), "{id}");
            assert_eq!(edited.raw_identity(), untouched.raw_identity(), "{id}");
            assert_eq!(
                (&edited.name, &edited.artist, &edited.cover_url),
                (&untouched.name, &untouched.artist, &untouched.cover_url),
                "{id}"
            );
            assert_eq!(edited.user_lyric_offset_ms, 500);
        }
    }

    /// 云端的删除记录按这些载荷原来的编号和专辑匹配，补上别的就删不掉了
    #[test]
    fn a_payload_that_names_its_platform_keeps_its_own_identity() {
        for (id, payload) in [
            (
                "youtube:abc",
                serde_json::json!({ "id": "0", "name": "Song", "mediaUri": "ytmusic://video/abc",
                    "channelId": "youtube_music", "audioId": "abc" }),
            ),
            (
                "netease:1",
                serde_json::json!({ "channelId": "netease", "audioId": "1" }),
            ),
        ] {
            let track = with_payload(id, payload);
            let song = track_to_sync_song(&track);
            let sent = track.sync_payload.unwrap();
            assert_eq!(song.raw_identity(), sent.raw_identity(), "{id}");
            assert_eq!(song.identity(), sent.identity(), "{id}");
            assert!(!song.name.is_empty(), "{id}");
        }
    }

    #[test]
    fn a_renamed_song_without_its_own_details_is_not_given_the_new_name_as_its_own() {
        let mut renamed = with_payload(
            "netease:1",
            serde_json::json!({ "customName": "Mine", "originalName": "Theirs" }),
        );
        renamed.title = "Mine".into();
        let song = track_to_sync_song(&renamed);
        assert_eq!(song.name, "Theirs");
        assert_eq!(song.custom_name.as_deref(), Some("Mine"));
    }

    #[test]
    fn a_complete_payload_is_not_touched_by_what_the_track_shows() {
        let payload = serde_json::json!({
            "id": 7, "name": "Song", "artist": "", "album": "Album", "coverUrl": "",
            "channelId": "netease", "audioId": "7",
        });
        let song = track_to_sync_song(&with_payload("netease:7", payload));
        assert_eq!(
            (
                song.name.as_str(),
                song.artist.as_str(),
                song.cover_url.as_str()
            ),
            ("Song", "", "")
        );
    }

    #[test]
    fn an_edit_keeps_the_membership_and_everything_it_did_not_change() {
        let token = |counter| SyncCausalToken {
            device_id: "desktop".into(),
            counter,
        };
        let mut stored = with_payload(
            "netease:1",
            serde_json::json!({
                "id": 1, "name": "Song", "matchedLyric": "[00:01]词", "customName": "Mine",
                "legacyAddedAt": 5,
            }),
        );
        stored.sync_payload.as_mut().unwrap().sync_membership_tokens = vec![token(1)];
        let edit = |payload: serde_json::Value| {
            edited_sync_payload(&stored, payload.as_object().unwrap()).unwrap()
        };

        let partial = edit(serde_json::json!({ "userLyricOffsetMs": 500 }));
        assert_eq!(partial.user_lyric_offset_ms, 500);
        assert_eq!(partial.matched_lyric.as_deref(), Some("[00:01]词"));
        assert_eq!(partial.custom_name.as_deref(), Some("Mine"));
        assert_eq!((partial.id.as_str(), partial.name.as_str()), ("1", "Song"));

        let cleared = edit(serde_json::json!({ "matchedLyric": "" }));
        assert_eq!(cleared.matched_lyric.as_deref(), Some(""));

        // 从别的歌单播放的同一首歌带着那边的令牌
        let other = edit(serde_json::json!({
            "id": 1, "name": "Other", "addedAt": 3, "syncMembershipTokens": [token(2)],
            "legacyAddedAt": 9, "channelId": "bilibili", "audioId": "170001", "subAudioId": "2",
        }));
        assert_eq!(other.name, "Song");
        assert_eq!(other.custom_name.as_deref(), Some("Mine"));
        assert_eq!(other.identity(), partial.identity());
        assert_eq!(other.sub_audio_id, None);

        // YouTube 和一起听的载荷由界面拼出，有编号也不完整
        let online = edit(serde_json::json!({
            "id": "abc", "name": "Other", "audioId": "abc", "customArtist": "Me",
        }));
        assert_eq!((online.id.as_str(), online.name.as_str()), ("1", "Song"));
        assert_eq!(online.custom_artist.as_deref(), Some("Me"));
        assert_eq!(online.matched_lyric.as_deref(), Some("[00:01]词"));
        for song in [partial, cleared, other, online] {
            assert_eq!(song.sync_membership_tokens, [token(1)]);
            assert_eq!(song.legacy_added_at, Some(5));
            assert_eq!(song.sync_metadata_version, CURRENT_SYNC_METADATA_VERSION);
        }
    }

    /// 载荷原样保留首尾空白，播放标识不能带上它，也不能因此认错平台
    #[test]
    fn padded_platform_fields_still_select_the_right_source() {
        let song = |channel: &str, audio: &str| SyncSong {
            id: "42".into(),
            name: "Song".into(),
            channel_id: Some(format!(" {channel} ")),
            audio_id: Some(format!(" {audio} ")),
            ..Default::default()
        };
        for (channel, audio, id, source) in [
            ("qq", "MID", "qq:MID", TrackSource::Qq),
            ("netease", "7", "netease:7", TrackSource::Netease),
            (
                "youtube_music",
                "video",
                "youtube:video",
                TrackSource::Youtube,
            ),
            ("bilibili", "BV1", "bilibili:BV1", TrackSource::Bilibili),
        ] {
            let padded = song(channel, audio);
            let track = sync_song_to_track(&padded);
            assert_eq!((track.id.as_str(), track.source), (id, source));
            let payload = track.sync_payload.unwrap();
            assert_eq!(payload.channel_id, padded.channel_id);
            assert_eq!(payload.audio_id, padded.audio_id);
        }
        let mut part = song("bilibili", "BV1");
        part.sub_audio_id = Some(" 9 ".into());
        let track = sync_song_to_track(&part);
        assert_eq!(track.album, "Bilibili|9|BV1");
        part.album.clear();
        let payload = TrackInfo {
            sync_payload: Some(part),
            ..track
        };
        assert_eq!(track_to_sync_song(&payload).album, "Bilibili|9|BV1");
    }

    #[test]
    fn sync_song_conversion_preserves_complete_metadata_payload() {
        let original = SyncSong {
            id: "42".into(),
            name: "Original".into(),
            artist: "Artist".into(),
            album: "netease".into(),
            cover_url: "https://example.com/base.jpg".into(),
            added_at: 777,
            matched_lyric: Some("[00:01.00]lyric".into()),
            matched_translated_lyric: Some("[00:01.00]translation".into()),
            custom_cover_url: Some("https://example.com/custom.jpg".into()),
            custom_name: Some("Custom title".into()),
            original_name: Some("Original".into()),
            channel_id: Some("netease".into()),
            audio_id: Some("42".into()),
            playlist_context_id: Some("context".into()),
            sync_membership_tokens: vec![SyncCausalToken {
                device_id: "android".into(),
                counter: 1,
            }],
            sync_metadata_version: CURRENT_SYNC_METADATA_VERSION,
            ..Default::default()
        };

        let imported = sync_song_to_track(&original);
        let expected_playlist_key = original.identity().stable_key();
        assert_eq!(
            imported.cover_url.as_deref(),
            Some("https://example.com/custom.jpg")
        );
        assert_eq!(
            imported.playlist_key.as_deref(),
            Some(expected_playlist_key.as_str())
        );
        let roundtrip = tracks_to_sync_songs_pub(&[imported]);

        assert_eq!(roundtrip[0].matched_lyric, original.matched_lyric);
        assert_eq!(
            roundtrip[0].matched_translated_lyric,
            original.matched_translated_lyric
        );
        assert_eq!(roundtrip[0].custom_name, original.custom_name);
        assert_eq!(roundtrip[0].custom_cover_url, original.custom_cover_url);
        assert_eq!(roundtrip[0].original_name, original.original_name);
        assert_eq!(
            roundtrip[0].playlist_context_id,
            original.playlist_context_id
        );
        assert_eq!(
            roundtrip[0].sync_membership_tokens,
            original.sync_membership_tokens
        );
        assert_eq!(
            roundtrip[0].sync_metadata_version,
            CURRENT_SYNC_METADATA_VERSION
        );
    }

    #[test]
    fn imported_and_fresh_tracks_share_playlist_identity_key() {
        let imported = sync_song_to_track(&SyncSong {
            id: "42".into(),
            name: "Song".into(),
            album: "netease".into(),
            channel_id: Some("netease".into()),
            audio_id: Some("42".into()),
            ..Default::default()
        });
        let fresh = track("netease:42", 0);

        assert_eq!(
            playlist_track_identity_key_pub(&imported),
            playlist_track_identity_key_pub(&fresh)
        );
    }

    /// 与 Android 互通：编号区分大小写，任何一步转成小写都会变成另一首歌
    #[test]
    fn server_songs_survive_a_sync_round_trip_with_their_exact_reference() {
        const PROFILE: &str = "0f5a9f0e-3c52-4f0b-9a36-0b6c1b6f0c11";
        let mut original = track(&format!("subsonic:v1:{PROFILE}:QWJDZA"), 7);
        original.source = TrackSource::Subsonic;

        let song = track_to_sync_song(&original);
        assert_eq!(song.channel_id.as_deref(), Some("subsonic"));
        assert_eq!(
            song.audio_id.as_deref(),
            Some(&*format!("v1:{PROFILE}:QWJDZA"))
        );
        assert_eq!(
            song.media_uri,
            format!("neri-server://{PROFILE}/song/QWJDZA")
        );
        assert!(song.id.parse::<i64>().unwrap() < 0);

        let restored = sync_song_to_track(&song);
        assert_eq!(restored.id, original.id);
        assert_eq!(restored.source, TrackSource::Subsonic);
        assert!(restored.url.is_empty());
        assert_eq!(
            playlist_track_identity_key_pub(&restored),
            playlist_track_identity_key_pub(&original)
        );
        let other = track(&format!("subsonic:v1:{PROFILE}:qwjdza"), 7);
        assert_ne!(
            playlist_track_identity_key_pub(&other),
            playlist_track_identity_key_pub(&original)
        );
    }

    #[test]
    fn mod_songs_survive_a_sync_round_trip_with_their_exact_reference() {
        let reference = "com.example.my_mod:5q2MIC8gMT8mOnt9";
        let mut original = track(&format!("mod:v1:{reference}"), 7);
        original.source = TrackSource::Mod;

        let song = track_to_sync_song(&original);
        assert_eq!(song.channel_id.as_deref(), Some("mod"));
        assert_eq!(song.audio_id.as_deref(), Some(&*format!("v1:{reference}")));
        assert_eq!(
            song.media_uri,
            "neri-mod://com.example.my_mod/song/5q2MIC8gMT8mOnt9"
        );
        assert!(song.id.parse::<i64>().unwrap() < 0);

        let restored = sync_song_to_track(&song);
        assert_eq!(restored.id, original.id);
        assert_eq!(restored.source, TrackSource::Mod);
        assert_eq!(
            playlist_track_identity_key_pub(&restored),
            playlist_track_identity_key_pub(&original)
        );
    }

    /// 回归：删除记录写了丢过精度的编号和专辑名，手机按编号找不到那首歌，删掉的歌又回来
    #[test]
    fn deleting_a_mod_song_names_it_the_way_android_does() {
        let mut played = mod_track("U29uZw", 7);
        let exact = track_to_sync_song(&played);
        let rounded = (exact.id.parse::<i64>().unwrap() as f64) as i64;
        assert_ne!(rounded.to_string(), exact.id);
        played.sync_payload = Some(SyncSong {
            id: rounded.to_string(),
            sync_membership_tokens: vec![SyncCausalToken {
                device_id: "phone".into(),
                counter: 3,
            }],
            ..exact.clone()
        });

        let deletion = track_to_playlist_song_deletion_pub(17, &played, "desktop".into());
        assert_eq!(deletion.song_id, exact.id);
        assert_eq!(deletion.album, "mod");
        assert_eq!(
            deletion.media_uri.as_deref(),
            Some("neri-mod://com.example.radio/song/U29uZw")
        );
        assert_eq!(deletion.removed_membership_tokens.len(), 1);
        assert_eq!(track_to_sync_song(&played).id, exact.id);
    }

    /// 回归：编号经过网页端会丢精度，删除记录因此对不上存档里的那首，下次同步又冒出来
    #[test]
    fn a_server_song_deleted_from_history_stays_deleted_after_its_id_lost_precision() {
        const PROFILE: &str = "0f5a9f0e-3c52-4f0b-9a36-0b6c1b6f0c11";
        let mut played = track(&format!("subsonic:v1:{PROFILE}:QWJDZA"), 7);
        played.source = TrackSource::Subsonic;
        let exact = track_to_sync_song(&played);
        let rounded = (exact.id.parse::<i64>().unwrap() as f64) as i64;
        assert_ne!(rounded.to_string(), exact.id);
        played.sync_payload = Some(SyncSong {
            id: rounded.to_string(),
            ..exact.clone()
        });

        let deletions = history_deletions_to_sync(
            &[SyncHistoryDeletion {
                track: played.clone(),
                deleted_at: 500,
            }],
            "desktop",
        );
        assert_eq!(deletions[0].song_id, exact.id);
        let membership = track_to_playlist_song_deletion_pub(17, &played, "desktop".into());
        assert!(membership.matches_song("17", &exact));

        let archived = SyncRecentPlay {
            song_id: exact.id.clone(),
            song: exact,
            played_at: 400,
            device_id: "android".into(),
            resume_position_ms: 0,
        };
        assert!(crate::sync::merge::merge_recent_plays(&[archived], &[], &deletions).is_empty());
    }

    #[test]
    fn bilibili_resolved_album_uses_exact_bvid_and_cid_for_sync_identity() {
        let mut resolved = track("bilibili:12529502280002", 0);
        resolved.source = TrackSource::Bilibili;
        resolved.album = "Bilibili|987654|BV1actual".into();
        let song = track_to_sync_song(&resolved);
        assert_eq!(song.audio_id.as_deref(), Some("BV1actual"));
        assert_eq!(song.sub_audio_id.as_deref(), Some("987654"));
        assert_eq!(
            song.id,
            stable_remote_android_id("bilibili", "BV1actual", "987654").to_string()
        );
        assert_eq!(song.album, resolved.album);
    }

    #[test]
    fn bilibili_legacy_album_keeps_cid_and_removes_page_suffix_from_audio_id() {
        let mut resolved = track("bilibili:BV1legacy:2", 0);
        resolved.source = TrackSource::Bilibili;
        resolved.album = "Bilibili|987654".into();
        let song = track_to_sync_song(&resolved);
        assert_eq!(song.audio_id.as_deref(), Some("BV1legacy"));
        assert_eq!(song.sub_audio_id.as_deref(), Some("987654"));
    }

    #[test]
    fn bilibili_partial_payload_keeps_part_metadata_and_existing_sync_identity() {
        let mut selected = track("bilibili:12529502280002:987654", 100);
        selected.source = TrackSource::Bilibili;
        selected.album = "Bilibili|987654|BV1actual".into();
        selected.cover_url = Some("https://example.com/bili.jpg".into());
        let payload = SyncSong {
            id: "-123456".into(),
            name: " ".into(),
            album: "Bilibili|987654".into(),
            channel_id: Some("bilibili".into()),
            audio_id: Some("12529502280002".into()),
            sub_audio_id: Some("987654".into()),
            matched_lyric: Some("[00:00.00]Part song".into()),
            sync_membership_tokens: vec![SyncCausalToken {
                device_id: "desktop".into(),
                counter: 1,
            }],
            ..Default::default()
        };
        selected.sync_payload = Some(payload.clone());

        let song = track_to_sync_song(&selected);
        assert_eq!(song.name, "Song");
        assert_eq!(song.artist, "Artist");
        assert_eq!(song.album, "Bilibili|987654|BV1actual");
        assert_eq!(song.cover_url, "https://example.com/bili.jpg");
        assert_eq!(song.duration_ms, 1_000);
        assert_eq!(song.id, payload.id);
        assert_eq!(song.identity(), payload.identity());
        assert_eq!(song.matched_lyric, payload.matched_lyric);
        assert_eq!(song.sync_membership_tokens, payload.sync_membership_tokens);

        let imported = sync_song_to_track(&song);
        assert_eq!(imported.id, "bilibili:12529502280002");
        assert_eq!(imported.album, selected.album);
        assert_eq!(imported.artist, selected.artist);
        assert_eq!(imported.cover_url, selected.cover_url);
    }

    #[test]
    fn bilibili_part_deletions_match_the_same_song_before_album_was_restored() {
        let legacy = SyncSong {
            id: "0".into(),
            channel_id: Some("bilibili".into()),
            audio_id: Some("114".into()),
            sub_audio_id: Some("1002".into()),
            ..Default::default()
        };
        let selected = sync_song_to_track(&legacy);
        assert_eq!(selected.album, "Bilibili|1002");
        let membership = track_to_playlist_song_deletion_pub(17, &selected, "desktop".into());
        assert!(membership.matches_song("17", &legacy));
        let deletions = history_deletions_to_sync(
            &[SyncHistoryDeletion {
                track: selected,
                deleted_at: 500,
            }],
            "desktop",
        );
        assert_eq!(deletions[0].identity(), legacy.identity());
        let other_part = SyncSong {
            sub_audio_id: Some("1001".into()),
            ..legacy.clone()
        };
        assert!(!membership.matches_song("17", &other_part));
        assert_ne!(deletions[0].identity(), other_part.identity());

        let data = SyncData {
            recent_play_deletions: deletions,
            ..Default::default()
        };
        let payload = with_history(SyncResult::default(), &data).history.unwrap();
        assert_eq!(
            payload["deletions"][0]["songId"].as_str(),
            Some(legacy.identity().id.as_str())
        );
    }

    #[test]
    fn sync_song_conversion_restores_bilibili_cid_for_playback() {
        let imported = sync_song_to_track(&SyncSong {
            id: "-123456".into(),
            name: "Bilibili song".into(),
            album: "Synced album".into(),
            channel_id: Some("bilibili".into()),
            audio_id: Some("BV1sync".into()),
            sub_audio_id: Some("987654".into()),
            ..Default::default()
        });

        assert_eq!(imported.id, "bilibili:BV1sync");
        assert_eq!(imported.album, "Bilibili|987654|BV1sync");
        assert_eq!(
            imported
                .sync_payload
                .as_ref()
                .and_then(|payload| payload.sub_audio_id.as_deref()),
            Some("987654")
        );
    }

    #[test]
    fn sync_song_conversion_accepts_legacy_bilibili_album_without_bvid() {
        let imported = sync_song_to_track(&SyncSong {
            id: "-1".into(),
            name: "Legacy part".into(),
            album: "Bilibili|987654".into(),
            channel_id: Some("bilibili".into()),
            audio_id: Some("12529502280002".into()),
            ..Default::default()
        });
        assert_eq!(imported.id, "bilibili:12529502280002");
        assert_eq!(imported.album, "Bilibili|987654");
    }

    #[test]
    fn sync_song_conversion_accepts_backup_source_aliases_without_optional_cid() {
        let bilibili = sync_song_to_track(&SyncSong {
            id: "-1".into(),
            name: "Bilibili song".into(),
            album: "Bilibili".into(),
            channel_id: Some("bilibili".into()),
            audio_id: Some("1252950228".into()),
            ..Default::default()
        });
        let youtube = sync_song_to_track(&SyncSong {
            id: "-2".into(),
            name: "YouTube song".into(),
            channel_id: Some("youtubeMusic".into()),
            audio_id: Some("video-id".into()),
            ..Default::default()
        });

        assert_eq!(bilibili.id, "bilibili:1252950228");
        assert_eq!(bilibili.album, "Bilibili");
        assert_eq!(bilibili.source, TrackSource::Bilibili);
        assert_eq!(youtube.id, "youtube:video-id");
        assert_eq!(youtube.source, TrackSource::Youtube);
    }

    #[test]
    fn legacy_track_is_upgraded_only_after_complete_payload_is_attached() {
        let mut existing = track("netease:42", 100);
        assert_eq!(
            track_to_sync_song(&existing).sync_metadata_version,
            LEGACY_SYNC_METADATA_VERSION
        );

        let token = SyncCausalToken {
            device_id: "desktop".into(),
            counter: 1,
        };
        attach_sync_membership_token_pub(&mut existing, token.clone());
        let upgraded = track_to_sync_song(&existing);

        assert_eq!(
            upgraded.sync_metadata_version,
            CURRENT_SYNC_METADATA_VERSION
        );
        assert_eq!(upgraded.sync_membership_tokens, vec![token]);
    }

    fn track(id: &str, added_at: i64) -> TrackInfo {
        TrackInfo {
            id: id.into(),
            title: "Song".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_ms: 1_000,
            source: TrackSource::Netease,
            url: String::new(),
            cover_url: None,
            added_at,
            sync_payload: None,
            playlist_key: None,
        }
    }

    #[test]
    fn causal_tokens_continue_from_the_persisted_counter_and_reuse_the_device_id() {
        use super::super::state_store::memory::MemoryStateStore;
        let store = MemoryStateStore::default();
        assert!(next_sync_causal_tokens_pub(&store, 0).unwrap().is_empty());
        assert_eq!(*store.saves.lock().unwrap(), 0, "空请求不应落盘");

        let first = next_sync_causal_tokens_pub(&store, 2).unwrap();
        let second = next_sync_causal_tokens_pub(&store, 1).unwrap();
        let counters: Vec<i64> = first
            .iter()
            .chain(&second)
            .map(|token| token.counter)
            .collect();
        assert_eq!(counters, vec![1, 2, 3]);
        assert!(first
            .iter()
            .chain(&second)
            .all(|token| token.device_id == first[0].device_id));
        assert_eq!(get_or_create_device_id_pub(&store), first[0].device_id);
        assert_eq!(
            *store.saves.lock().unwrap(),
            2,
            "每次发令牌前都要落盘计数器"
        );
        assert_eq!(
            store.get(CAUSAL_COUNTER_KEY).unwrap(),
            Some(serde_json::json!(3))
        );
    }
}
