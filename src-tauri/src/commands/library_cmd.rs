use crate::state::{AppState, TrackInfo, TrackSource};
use neri_common::error::{AppError, AppResult};
use neri_library::library::{
    added_time, favorite_playlist, lyric_offsets,
    playlist::{self, PlaylistStore},
    playlist_member, scanner,
};
use neri_library::sync::{edited_info, manager};
use neri_model::mod_song::ModSongRef;
use neri_model::sync::local_files::is_local_media_uri;
use neri_model::sync::models::SyncCausalToken;
use neri_model::sync::models::SyncFavoritePlaylist;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::time::Instant;
use tauri::{AppHandle, Emitter, State};

#[tauri::command]
pub async fn scan_music_directory(
    dir: String,
    name_template: Option<String>,
) -> AppResult<scanner::ScanResult> {
    tokio::task::spawn_blocking(move || scanner::scan_directory(&dir, name_template.as_deref()))
        .await
        .map_err(|e| AppError::Other(e.to_string()))?
}

#[tauri::command]
pub async fn get_playlist_usage_stats() -> AppResult<Value> {
    tokio::task::spawn_blocking(|| {
        let usage = neri_library::db::user_db()?
            .read(neri_library::sync::storage::load_usage_extensions)?;
        playlist_usage_stats_value(&usage)
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))?
}

fn playlist_usage_stats_value(extensions: &serde_json::Map<String, Value>) -> AppResult<Value> {
    let Some(usage) = extensions.get("playlistUsageStats") else {
        return Ok(serde_json::json!([]));
    };
    let mut usage = usage.clone();
    let entries = usage
        .as_array_mut()
        .ok_or_else(|| AppError::Other("Playlist usage stats must be an array".into()))?;
    for entry in entries {
        let entry = entry
            .as_object_mut()
            .ok_or_else(|| AppError::Other("Playlist usage entries must be objects".into()))?;
        // Android 的 Long 身份字段可能超过 JavaScript 安全整数范围
        for field in ["id", "fid", "mid"] {
            let Some(value) = entry.get_mut(field) else {
                continue;
            };
            match value {
                Value::Number(number) if number.is_i64() || number.is_u64() => {
                    *value = Value::String(number.to_string());
                }
                Value::String(_) | Value::Null => {}
                _ => {
                    return Err(AppError::Other(format!(
                        "Playlist usage {field} must be an integer or string"
                    )))
                }
            }
        }
    }
    Ok(usage)
}

#[derive(Serialize)]
pub struct PlaylistInfo {
    pub id: i64,
    pub name: String,
    pub track_count: usize,
    pub modified_at: u64,
    pub cover_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum PlaylistId {
    Number(i64),
    Decimal(String),
}

impl PlaylistId {
    fn into_i64(self) -> AppResult<i64> {
        match self {
            Self::Number(id) => Ok(id),
            Self::Decimal(id) => id.parse::<i64>().map_err(|_| {
                AppError::Other("Playlist id must be a signed 64-bit decimal integer".into())
            }),
        }
    }
}

#[tauri::command]
pub async fn get_home_local_playlists() -> AppResult<Value> {
    home_local_playlists_value(list_playlists().await?)
}

fn home_local_playlists_value(playlists: Vec<PlaylistInfo>) -> AppResult<Value> {
    let items = playlists
        .into_iter()
        .map(|playlist| {
            let id = playlist.id.to_string();
            let mut item = serde_json::to_value(playlist)?;
            item["id"] = Value::String(id);
            Ok(item)
        })
        .collect::<AppResult<Vec<_>>>()?;
    Ok(Value::Array(items))
}

#[tauri::command]
pub async fn list_playlists() -> AppResult<Vec<PlaylistInfo>> {
    let started = Instant::now();
    log::info!(target: "playlist-io", "list begin");
    let queued_at = Instant::now();
    let playlists = tokio::task::spawn_blocking(move || {
        let worker_started = Instant::now();
        log::info!(
            target: "playlist-io",
            "list worker started queued_ms={}",
            queued_at.elapsed().as_millis(),
        );
        let result = list_playlists_blocking();
        log::info!(
            target: "playlist-io",
            "list worker finished ok={}, worker_ms={}",
            result.is_ok(),
            worker_started.elapsed().as_millis(),
        );
        result
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))??;
    log::info!(
        target: "playlist-io",
        "list end count={}, elapsed_ms={}",
        playlists.len(),
        started.elapsed().as_millis(),
    );
    Ok(playlists)
}

/// 列表每次刷新都会检查同名歌单，同一个歌单每次运行只提示一次
static WARNED_DUPLICATE_PLAYLISTS: std::sync::Mutex<std::collections::BTreeSet<i64>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

fn list_playlists_blocking() -> AppResult<Vec<PlaylistInfo>> {
    let summaries = playlist::list_summaries()?;

    // 同名歌单不再自动删除：旧逻辑「同名只保留曲目最多的一个并落盘」会在
    // 多设备同步/导入并存的场景下静默销毁用户数据（曲目数不是新旧的可靠
    // 判据）。现在仅记录警告并全部保留，由用户自行处置
    {
        let mut seen_names: std::collections::HashSet<String> = std::collections::HashSet::new();
        for pl in &summaries {
            let name = pl.name.trim().to_string();
            let first_report = || {
                WARNED_DUPLICATE_PLAYLISTS
                    .lock()
                    .map_or(true, |mut warned| warned.insert(pl.id))
            };
            if !seen_names.insert(name.clone()) && first_report() {
                log::warn!(
                    target: "playlist-io",
                    "发现同名歌单未合并: name={:?}, id={}, tracks={} (全部保留, 不自动删除)",
                    name,
                    pl.id,
                    pl.track_count,
                );
            }
        }
    }

    Ok(summaries
        .into_iter()
        .map(|summary| PlaylistInfo {
            id: summary.id,
            name: summary.name,
            track_count: summary.track_count,
            modified_at: summary.modified_at,
            cover_url: summary.cover_url,
        })
        .collect())
}

#[tauri::command]
pub async fn create_playlist(app: AppHandle, name: String) -> AppResult<PlaylistInfo> {
    let info = PlaylistStore::update(|store| {
        let name = store.sanitized_name(&name, None)?;
        let pl = store.create(name);
        let info = PlaylistInfo {
            id: pl.id,
            name: pl.name.clone(),
            track_count: 0,
            modified_at: pl.modified_at,
            cover_url: None,
        };
        Ok((info, true))
    })?;
    let _ = app.emit("playlists-changed", ());
    Ok(info)
}

/// 取"我喜欢的音乐"，不存在时以固定 id -1001 创建（对齐 Android FavoritesPlaylist）
#[tauri::command]
pub async fn ensure_favorites_playlist(app: AppHandle, name: String) -> AppResult<PlaylistInfo> {
    let (info, created) = PlaylistStore::update(|store| {
        let (playlist, created) = store.ensure_system_playlist(manager::SYSTEM_FAVORITES_ID, &name);
        let (track_count, cover_url) =
            neri_library::library::playlist::summarize_tracks(&playlist.tracks);
        let info = PlaylistInfo {
            id: playlist.id,
            name: playlist.name.clone(),
            track_count,
            modified_at: playlist.modified_at,
            cover_url,
        };
        Ok(((info, created), created))
    })?;
    if created {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(info)
}

#[tauri::command]
pub async fn delete_playlist(app: AppHandle, id: i64) -> AppResult<bool> {
    let deleted = PlaylistStore::update(|store| {
        let deleted = store.delete(id);
        Ok((deleted, deleted))
    })?;
    if deleted {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(deleted)
}

#[tauri::command]
pub async fn rename_playlist(app: AppHandle, id: i64, name: String) -> AppResult<bool> {
    let renamed = PlaylistStore::update(|store| {
        let Some(current) = store.playlists.iter().find(|p| p.id == id) else {
            return Ok((false, false));
        };
        // 系统歌单按各端语言显示自己的名字，改名没有意义且会被同步覆盖（对齐 Android）
        if manager::is_system_playlist(current.id, &current.name) {
            return Ok((false, false));
        }
        let name = store.sanitized_name(&name, Some(id))?;
        let pl = store
            .playlists
            .iter_mut()
            .find(|p| p.id == id)
            .expect("playlist found above");
        if pl.name == name {
            return Ok((true, false));
        }
        pl.name = name;
        pl.touch(chrono::Utc::now().timestamp_millis());
        Ok((true, true))
    })?;
    if renamed {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(renamed)
}

/// 重排本地歌单（对齐 Android LocalPlaylistRepository.reorderPlaylists）
///
/// 系统歌单固定首尾不参与排序；未列出的歌单保持相对顺序追加在后。顺序确有
/// 变化时统一刷新被排序歌单的 modified_at，同步才能感知并跨端保留自定义顺序
#[tauri::command]
pub async fn reorder_playlists(app: AppHandle, ordered_ids: Vec<PlaylistId>) -> AppResult<bool> {
    let ordered_ids = ordered_ids
        .into_iter()
        .map(PlaylistId::into_i64)
        .collect::<AppResult<Vec<_>>>()?;
    let changed = PlaylistStore::update(|store| {
        let changed =
            reorder_store_playlists(store, &ordered_ids, chrono::Utc::now().timestamp_millis());
        Ok((changed, changed))
    })?;
    if changed {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(changed)
}

fn reorder_store_playlists(store: &mut PlaylistStore, ordered_ids: &[i64], now: i64) -> bool {
    let (system, others): (Vec<_>, Vec<_>) = std::mem::take(&mut store.playlists)
        .into_iter()
        .partition(|playlist| manager::is_system_playlist(playlist.id, &playlist.name));
    let original: Vec<i64> = others.iter().map(|playlist| playlist.id).collect();
    let mut remaining = others;
    let mut ordered = Vec::with_capacity(remaining.len());
    for id in ordered_ids {
        if let Some(index) = remaining.iter().position(|playlist| playlist.id == *id) {
            ordered.push(remaining.remove(index));
        }
    }
    ordered.extend(remaining);
    let changed = ordered
        .iter()
        .map(|playlist| playlist.id)
        .collect::<Vec<_>>()
        != original;
    if changed {
        for playlist in &mut ordered {
            playlist.touch(now);
        }
    }
    let (local, favorites): (Vec<_>, Vec<_>) = system
        .into_iter()
        .partition(|playlist| manager::is_local_files_playlist(playlist.id, &playlist.name));
    store.playlists = favorites.into_iter().chain(ordered).chain(local).collect();
    changed
}

#[tauri::command]
pub async fn get_playlist_tracks(
    id: PlaylistId,
    identity_only: Option<bool>,
) -> AppResult<tauri::ipc::Response> {
    let id = id.into_i64()?;
    let started = Instant::now();
    log::info!(target: "playlist-io", "tracks begin playlist_id={}", id);
    let (count, json) = tokio::task::spawn_blocking(move || {
        if identity_only.unwrap_or(false) {
            playlist::playlist_identities_json(id)
        } else {
            playlist::playlist_tracks_json(id)
        }
    })
    .await
    .map_err(|e| AppError::Other(e.to_string()))??;
    log::info!(
        target: "playlist-io",
        "tracks end playlist_id={}, count={}, bytes={}, elapsed_ms={}",
        id,
        count,
        json.len(),
        started.elapsed().as_millis(),
    );
    Ok(tauri::ipc::Response::new(json))
}

#[tauri::command]
pub async fn add_to_playlist(app: AppHandle, playlist_id: i64, track: TrackInfo) -> AppResult<()> {
    let added = playlist_member::add_member(playlist_id, track, |mut track, added_at| {
        lyric_offsets::forget_reset(std::slice::from_mut(&mut track))?;
        let token =
            manager::next_sync_causal_tokens_pub(&crate::sync_state::TauriSyncState(&app), 1)?
                .into_iter()
                .next()
                .expect("one causal token must be allocated");
        Ok(stamp_track_for_playlist_insert(track, added_at, token))
    })?;
    if added {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(())
}

/// `keep_added_at` 为真时沿用歌曲自带的加入时间，见 [`Placement::AddedTime`]
#[tauri::command]
pub async fn add_tracks_to_playlist(
    app: AppHandle,
    playlist_id: i64,
    mut tracks: Vec<TrackInfo>,
    keep_added_at: Option<bool>,
) -> AppResult<usize> {
    let placement = Placement::keeping_added_at(keep_added_at);
    let added = PlaylistStore::update(|store| {
        lyric_offsets::forget_reset(&mut tracks)?;
        let added = insert_tracks(store, playlist_id, tracks, placement, |count| {
            sync_tokens(&app, count)
        })?;
        Ok((added, added > 0))
    })?;
    if added > 0 {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(added)
}

/// 新建歌单并放入歌曲，返回 (歌单 id, 实际名字, 加入的歌曲数)
///
/// 两步在同一次歌单读写里完成：加歌失败时什么都不保存，不会留下一个空歌单
pub(crate) fn create_playlist_with_tracks(
    app: &AppHandle,
    name: &str,
    tracks: Vec<TrackInfo>,
) -> AppResult<(i64, String, usize)> {
    let created = PlaylistStore::update(|store| {
        let created = create_with_tracks(store, name, tracks, |count| sync_tokens(app, count))?;
        Ok((created, true))
    })?;
    let _ = app.emit("playlists-changed", ());
    Ok(created)
}

fn create_with_tracks(
    store: &mut PlaylistStore,
    name: &str,
    tracks: Vec<TrackInfo>,
    next_tokens: impl FnOnce(usize) -> AppResult<Vec<SyncCausalToken>>,
) -> AppResult<(i64, String, usize)> {
    let name = store.sanitized_name(name, None)?;
    let id = store.create(name.clone()).id;
    let added = insert_tracks(store, id, tracks, Placement::Top, next_tokens)?;
    Ok((id, name, added))
}

pub(super) fn sync_tokens(app: &AppHandle, count: usize) -> AppResult<Vec<SyncCausalToken>> {
    manager::next_sync_causal_tokens_pub(&crate::sync_state::TauriSyncState(app), count)
}

/// 新加入的歌放在歌单的什么位置
#[derive(Clone, Copy)]
pub(super) enum Placement {
    /// 算作刚刚加入，放在最前面
    Top,
    /// 整张平台歌单导入：沿用在平台上的加入时间，和歌单里原有的歌一起按时间排。
    /// 平台一首的时间都没给时和 `Top` 一样
    AddedTime,
}

impl Placement {
    pub(super) fn keeping_added_at(keep: Option<bool>) -> Self {
        if keep.unwrap_or_default() {
            Self::AddedTime
        } else {
            Self::Top
        }
    }
}

/// 把歌单里还没有的歌曲按给定顺序加进去，返回加入的数量
pub(super) fn insert_tracks(
    store: &mut PlaylistStore,
    playlist_id: i64,
    tracks: Vec<TrackInfo>,
    placement: Placement,
    next_tokens: impl FnOnce(usize) -> AppResult<Vec<SyncCausalToken>>,
) -> AppResult<usize> {
    let new_tracks: Vec<TrackInfo> = {
        let pl = store
            .playlists
            .iter()
            .find(|p| p.id == playlist_id)
            .ok_or_else(|| AppError::NotFound("Playlist not found".into()))?;
        let mut seen: std::collections::HashSet<String> =
            pl.tracks.iter().map(playlist_track_key).collect();
        tracks
            .into_iter()
            .filter(|track| !track.id.is_empty() && seen.insert(playlist_track_key(track)))
            .collect()
    };

    let added = new_tracks.len();
    if added == 0 {
        return Ok(0);
    }
    let newest_added_at = {
        let pl = store
            .playlists
            .iter()
            .find(|p| p.id == playlist_id)
            .ok_or_else(|| AppError::NotFound("Playlist not found".into()))?;
        next_track_added_at(&pl.tracks, added)
    };
    let kept_times = match placement {
        Placement::Top => None,
        Placement::AddedTime => {
            let times: Vec<i64> = new_tracks.iter().map(|track| track.added_at).collect();
            added_time::newest_first_times(&times)
        }
    };
    let added_times = kept_times.unwrap_or_else(|| {
        (0..added as i64)
            .map(|index| newest_added_at.saturating_sub(index))
            .collect()
    });
    let tokens = next_tokens(added)?;
    let stamped_tracks: Vec<TrackInfo> = new_tracks
        .into_iter()
        .zip(added_times)
        .zip(tokens)
        .map(|((track, added_at), token)| stamp_track_for_playlist_insert(track, added_at, token))
        .collect();
    store.clear_playlist_song_deletions(
        &playlist_id.to_string(),
        &manager::tracks_to_sync_songs_pub(&stamped_tracks),
    );
    let pl = store
        .playlists
        .iter_mut()
        .find(|p| p.id == playlist_id)
        .ok_or_else(|| AppError::NotFound("Playlist not found".into()))?;
    // 刚加入的时间比原有的都晚，自然排在最前
    pl.tracks = added_time::place_by_added_time(std::mem::take(&mut pl.tracks), stamped_tracks);
    // 歌单是现在改的，和歌曲的加入时间无关：同步靠它判断哪边改得更晚
    pl.touch(newest_added_at);
    Ok(added)
}

fn stamp_track_for_playlist_insert(
    mut track: TrackInfo,
    added_at: i64,
    token: SyncCausalToken,
) -> TrackInfo {
    track.added_at = added_at.max(1);
    manager::attach_sync_membership_token_pub(&mut track, token);
    track
}

fn playlist_track_key(track: &TrackInfo) -> String {
    manager::playlist_track_identity_key_pub(track)
}

fn next_track_added_at(tracks: &[TrackInfo], count: usize) -> i64 {
    let existing_max = tracks.iter().map(|track| track.added_at).max().unwrap_or(0);
    playlist_member::next_added_at(existing_max, count)
}

/// 记一次歌单打开（对齐 Android PlaylistUsageRepository.recordOpen）：首页「继续播放」按它排序，
/// 计数随同步合并到其它设备。返回是否有记录变化
#[tauri::command]
pub async fn record_playlist_open(
    app: AppHandle,
    state: State<'_, AppState>,
    mut open: neri_library::library::playlist_usage::PlaylistOpen,
) -> AppResult<bool> {
    if open.source == "bili"
        && open
            .subtype
            .as_deref()
            .is_none_or(|subtype| subtype.trim().is_empty())
    {
        let own_mid = state
            .auth
            .lock()
            .bilibili
            .as_ref()
            .and_then(|auth| auth.mid);
        open.subtype =
            Some(neri_library::library::playlist_usage::bili_favorite_kind(&open, own_mid).into());
    }
    let Some(usage) = open.resolve() else {
        return Ok(false);
    };
    let device_id = manager::get_or_create_device_id_pub(&crate::sync_state::TauriSyncState(&app));
    let now = chrono::Utc::now().timestamp_millis();
    let changed = tokio::task::spawn_blocking(move || -> AppResult<bool> {
        // 与同步回写共用歌单锁并推进写入版本：进行中的同步会推迟，而不是用旧快照的扩展段覆盖这条记录
        let _guard = neri_library::library::playlist::lock_io();
        let mut changed = false;
        neri_library::db::user_db()?.write(|transaction| {
            neri_library::sync::storage::update_usage_extensions(transaction, |extensions| {
                changed = neri_library::sync::merge::record_playlist_open(
                    extensions, &usage, &device_id, now,
                );
            })
        })?;
        if changed {
            neri_library::library::playlist::mark_io_changed();
        }
        Ok(changed)
    })
    .await
    .map_err(|error| AppError::Other(format!("record_playlist_open task failed: {error}")))??;
    if changed {
        let _ = app.emit("playlist-usage-changed", ());
    }
    Ok(changed)
}

/// 用户改过的歌词记成覆盖记录：不在任何歌单里、只在队列或历史里的歌也能同步出去
/// （对齐 Android SyncLyricOverrideStore）。返回最后记下的歌词，歌单里也存这一份；不用同步的歌没有
#[tauri::command]
pub async fn record_lyric_override(
    track: TrackInfo,
    untouched: neri_library::sync::merge::UntouchedLyrics,
) -> AppResult<Option<serde_json::Value>> {
    let song = manager::track_to_sync_song(&track);
    // 覆盖记录只用来同步，本地文件不参与。扫描到的本地歌曲编辑后，载荷里没有路径，要看来源
    let is_local = track.source == TrackSource::Local || is_local_media_uri(&song.media_uri);
    if song.lyric_sync_revision <= 0 || is_local {
        return Ok(None);
    }
    tokio::task::spawn_blocking(move || {
        // 与同步回写共用歌单锁并推进写入版本：进行中的同步会推迟，而不是用旧快照的扩展段覆盖这条记录
        let _guard = neri_library::library::playlist::lock_io();
        let mut saved = song.clone();
        neri_library::db::user_db()?.write(|transaction| {
            neri_library::sync::storage::update_archive_extensions(transaction, |extensions| {
                use neri_library::sync::merge::record_lyric_override;
                saved = record_lyric_override(extensions, &song, &untouched)?;
                Ok(())
            })
        })?;
        neri_library::library::playlist::mark_io_changed();
        Ok(Some(serde_json::json!({
            "matchedLyric": saved.matched_lyric,
            "matchedTranslatedLyric": saved.matched_translated_lyric,
            "matchedRomanizedLyric": saved.matched_romanized_lyric,
            "originalLyric": saved.original_lyric,
            "originalTranslatedLyric": saved.original_translated_lyric,
            "originalRomanizedLyric": saved.original_romanized_lyric,
            "matchedLyricSource": saved.matched_lyric_source,
            "lyricSyncRevision": saved.lyric_sync_revision,
        })))
    })
    .await
    .map_err(|error| AppError::Other(format!("record_lyric_override task failed: {error}")))?
}

/// 按 track id / playlist_key 更新本地歌单中的曲目元数据(含 sync_payload)
/// 用于歌词编辑、偏移写入等需要回写 Android 对齐字段的场景
#[tauri::command]
pub async fn update_playlist_track(
    app: AppHandle,
    playlist_id: Option<PlaylistId>,
    track: serde_json::Value,
) -> AppResult<usize> {
    let playlist_id = playlist_id.map(PlaylistId::into_i64).transpose()?;
    // 载荷要留着原文：解析后就分不清哪些项没带、哪些是有意清空的
    let payload = track["sync_payload"].as_object().cloned();
    let track: TrackInfo = serde_json::from_value(track)?;
    let now = chrono::Utc::now().timestamp_millis().max(1) as u64;
    let updated = playlist_member::update_members(playlist_id, &track, now, |existing| {
        updated_playlist_track(existing, &track, payload.as_ref())
    })?;
    if updated > 0 {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(updated)
}

/// 编辑不会换歌：id、专辑、加入时间和 playlist_key 保持不变，只覆盖展示字段与 sync_payload。
/// 载荷没提到的名字和封面，照歌单里的留着：正在播放的那一份可能更旧
fn updated_playlist_track(
    existing: &TrackInfo,
    track: &TrackInfo,
    payload: Option<&serde_json::Map<String, serde_json::Value>>,
) -> AppResult<TrackInfo> {
    let mut updated = TrackInfo {
        title: track.title.clone(),
        artist: track.artist.clone(),
        cover_url: track.cover_url.clone(),
        duration_ms: track.duration_ms,
        url: track.url.clone(),
        ..existing.clone()
    };
    if updated.playlist_key.is_none() {
        updated.playlist_key = Some(playlist_track_key(existing));
    }
    let Some(payload) = payload else {
        return Ok(updated);
    };
    (updated.title, updated.artist, updated.cover_url) =
        edited_info::shown_after_edit(existing, payload, track);
    updated.sync_payload = Some(manager::edited_sync_payload(existing, payload)?);
    Ok(updated)
}

#[tauri::command]
pub async fn remove_from_playlist(
    app: AppHandle,
    playlist_id: PlaylistId,
    track_id: String,
) -> AppResult<()> {
    let playlist_id = playlist_id.into_i64()?;
    let removed = playlist_member::remove_member(playlist_id, &track_id, |track| {
        manager::track_to_playlist_song_deletion_pub(
            playlist_id,
            track,
            manager::get_or_create_device_id_pub(&crate::sync_state::TauriSyncState(&app)),
        )
    })?;
    if removed {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(())
}

#[tauri::command]
pub async fn remove_tracks_from_playlist(
    app: AppHandle,
    playlist_id: PlaylistId,
    track_ids: Vec<String>,
) -> AppResult<usize> {
    let playlist_id = playlist_id.into_i64()?;
    let ids: std::collections::HashSet<String> = track_ids.into_iter().collect();
    let removed = PlaylistStore::update(|store| {
        let pl = store
            .playlists
            .iter_mut()
            .find(|p| p.id == playlist_id)
            .ok_or_else(|| AppError::NotFound("Playlist not found".into()))?;
        if ids.is_empty() {
            return Ok((0, false));
        }
        let matches =
            |track: &TrackInfo| ids.contains(&playlist_track_key(track)) || ids.contains(&track.id);
        let removed_tracks: Vec<TrackInfo> = pl
            .tracks
            .iter()
            .filter(|track| matches(track))
            .cloned()
            .collect();
        let before = pl.tracks.len();
        pl.tracks.retain(|track| !matches(track));
        let removed = before.saturating_sub(pl.tracks.len());
        if removed == 0 {
            return Ok((0, false));
        }
        pl.touch(chrono::Utc::now().timestamp_millis());
        let device_id =
            manager::get_or_create_device_id_pub(&crate::sync_state::TauriSyncState(&app));
        store.record_playlist_song_deletions(removed_tracks.iter().map(|track| {
            manager::track_to_playlist_song_deletion_pub(playlist_id, track, device_id.clone())
        }));
        Ok((removed, true))
    })?;
    if removed > 0 {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(removed)
}

/// 拖动预览之后歌单又变了（同步写入、其它窗口修改），这次重排作废
pub const PLAYLIST_ORDER_CHANGED: &str = "PLAYLIST_ORDER_CHANGED";

/// 重排本地歌单内歌曲顺序（仅本地歌单支持）
///
/// 前端传入按新顺序排列的 playlist_key 列表；未包含的歌曲保持相对顺序追加到末尾。
/// 重排后按递减序列重新戳 added_at（对齐 Android stampSongsForDisplayOrder；桌面同步
/// 按 added_at 排序，这样自定义顺序才能跨端持久化）
///
/// 给了 expected_keys（拖动时看到的顺序）时，当前顺序必须与它一致且新顺序只是它的重排，
/// 否则拒绝并不做任何修改（对齐 Android reorderSongs expectedOrder）
#[tauri::command]
pub async fn reorder_playlist_tracks(
    app: AppHandle,
    playlist_id: PlaylistId,
    ordered_keys: Vec<String>,
    expected_keys: Option<Vec<String>>,
) -> AppResult<usize> {
    let playlist_id = playlist_id.into_i64()?;
    let count = PlaylistStore::update(|store| {
        let pl = store
            .playlists
            .iter_mut()
            .find(|p| p.id == playlist_id)
            .ok_or_else(|| AppError::NotFound("Playlist not found".into()))?;
        pl.touch(chrono::Utc::now().timestamp_millis());
        // 加入时间跟着版本走：时钟偏慢时用本机时间，歌会显得比旧删除记录还早，同步时被当成删掉的
        let newest = pl.modified_at as i64;
        let tracks = std::mem::take(&mut pl.tracks);
        pl.tracks = reorder_tracks(tracks, &ordered_keys, expected_keys.as_deref(), newest)?;
        Ok((pl.tracks.len(), true))
    })?;

    let _ = app.emit("playlists-changed", ());
    log::info!(
        target: "playlist-io",
        "reorder end playlist_id={}, count={}",
        playlist_id,
        count,
    );
    Ok(count)
}

fn reorder_tracks(
    tracks: Vec<TrackInfo>,
    ordered_keys: &[String],
    expected_keys: Option<&[String]>,
    now: i64,
) -> AppResult<Vec<TrackInfo>> {
    if let Some(expected) = expected_keys {
        let current_matches = tracks.len() == expected.len()
            && tracks
                .iter()
                .zip(expected)
                .all(|(track, key)| playlist_track_order_aliases(track).contains(key));
        let unique: HashSet<&String> = ordered_keys.iter().collect();
        let mut ordered_sorted: Vec<&String> = ordered_keys.iter().collect();
        let mut expected_sorted: Vec<&String> = expected.iter().collect();
        ordered_sorted.sort();
        expected_sorted.sort();
        if !current_matches
            || unique.len() != ordered_keys.len()
            || ordered_sorted != expected_sorted
        {
            return Err(AppError::Other(PLAYLIST_ORDER_CHANGED.into()));
        }
    }

    let order_index: HashMap<&String, usize> = ordered_keys
        .iter()
        .enumerate()
        .map(|(idx, key)| (key, idx))
        .collect();
    // 稳定排序：命中 key 用目标位次，未命中用末位并保留原相对序，保证不丢歌
    let fallback = ordered_keys.len();
    let mut indexed: Vec<(usize, usize, TrackInfo)> = tracks
        .into_iter()
        .enumerate()
        .map(|(orig_idx, track)| {
            let rank = playlist_track_order_aliases(&track)
                .iter()
                .find_map(|key| order_index.get(key).copied())
                .unwrap_or(fallback);
            (rank, orig_idx, track)
        })
        .collect();
    indexed.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    Ok(indexed
        .into_iter()
        .enumerate()
        .map(|(idx, (_, _, mut track))| {
            track.added_at = (now - idx as i64).max(1);
            track
        })
        .collect())
}

fn playlist_track_order_aliases(track: &TrackInfo) -> Vec<String> {
    let mut aliases = vec![playlist_track_key(track)];
    if let Some(key) = track
        .playlist_key
        .as_ref()
        .filter(|key| !key.trim().is_empty())
    {
        aliases.push(key.clone());
    }
    if !track.id.is_empty() {
        aliases.push(track.id.clone());
        aliases.push(format!("{}|{}", track.id, track.album));
        aliases.push(format!("{}|{}|", track.id, track.album));
    }
    aliases
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::TrackSource;

    fn track(id: &str, album: &str, playlist_key: Option<&str>) -> TrackInfo {
        TrackInfo {
            id: id.to_string(),
            title: "Title".to_string(),
            artist: "Artist".to_string(),
            album: album.to_string(),
            duration_ms: 0,
            source: TrackSource::Local,
            url: String::new(),
            cover_url: None,
            added_at: 0,
            sync_payload: None,
            playlist_key: playlist_key.map(str::to_string),
        }
    }

    fn playlist(id: i64, name: &str) -> neri_library::library::playlist::Playlist {
        neri_library::library::playlist::Playlist {
            id,
            name: name.into(),
            tracks: Vec::new(),
            modified_at: 1,
        }
    }

    #[test]
    fn creating_with_tracks_fails_as_a_whole() {
        let mut store = PlaylistStore::default();
        // PlaylistStore::update 只在闭包返回 Ok 时保存：取同步令牌失败必须让整次新建失败
        let failed = create_with_tracks(&mut store, "Mix", vec![track("a", "A", None)], |_| {
            Err(AppError::Other("sync state".into()))
        });
        assert!(failed.is_err());

        let mut store = PlaylistStore::default();
        store.playlists = vec![playlist(1, "Mix")];
        let tokens = |count: usize| Ok((0..count).map(|_| SyncCausalToken::default()).collect());
        let tracks = ["a", "b", "a"].map(|id| track(id, "A", None)).to_vec();
        let (id, name, added) = create_with_tracks(&mut store, "Mix", tracks, tokens).unwrap();
        assert_eq!((name.as_str(), added), ("Mix_2", 2));
        let created = store.playlists.iter().find(|p| p.id == id).unwrap();
        let ids: Vec<_> = created.tracks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(
            ids,
            ["a", "b"],
            "list order is kept and repeats are dropped"
        );
    }

    #[test]
    fn an_edit_leaves_the_names_it_does_not_change() {
        let online = |title: &str| TrackInfo {
            title: title.into(),
            source: TrackSource::Netease,
            ..track("netease:1", "Album", None)
        };
        let payload = |value: serde_json::Value| value.as_object().cloned().unwrap();
        let mut stored = online("Mine");
        stored.added_at = 5;
        stored.sync_payload = serde_json::from_value(
            serde_json::json!({ "id": 1, "name": "Song", "customName": "Mine" }),
        )
        .unwrap();
        let played = online("Song");

        let offset = payload(serde_json::json!({ "userLyricOffsetMs": 500 }));
        let updated = updated_playlist_track(&stored, &played, Some(&offset)).unwrap();
        assert_eq!((updated.title.as_str(), updated.added_at), ("Mine", 5));
        let song = updated.sync_payload.unwrap();
        assert_eq!(
            (song.name.as_str(), song.user_lyric_offset_ms),
            ("Song", 500)
        );

        let rename = payload(serde_json::json!({ "customName": "New" }));
        let updated = updated_playlist_track(&stored, &online("New"), Some(&rename)).unwrap();
        assert_eq!(updated.title, "New");

        // 在编辑页清空名字就是不要自定义的了，显示歌曲自己的
        let blank = payload(serde_json::json!({ "customName": null }));
        let updated = updated_playlist_track(&stored, &online("Old name"), Some(&blank)).unwrap();
        assert_eq!(updated.title, "Song");
        assert_eq!(updated.sync_payload.unwrap().custom_name, None);

        // 还原信息时写成 null，歌单里存着的自定义名字也要清掉
        let cleared = payload(serde_json::json!({ "customName": null, "originalName": null }));
        let updated = updated_playlist_track(&stored, &played, Some(&cleared)).unwrap();
        assert_eq!(updated.title, "Song");
        assert_eq!(updated.sync_payload.unwrap().custom_name, None);

        // 只改歌手：正在播放的那一份里旧的歌名不能写回来
        let mut plain = online("Song");
        plain.sync_payload = None;
        let artist = payload(serde_json::json!({ "customArtist": "Me" }));
        let mut played_before = online("Old name");
        played_before.artist = "Me".into();
        let updated = updated_playlist_track(&plain, &played_before, Some(&artist)).unwrap();
        assert_eq!(
            (updated.title.as_str(), updated.artist.as_str()),
            ("Song", "Me")
        );

        // 只存歌词：正在播放的那一份里旧的歌名和偏移不能写回来
        let lyrics = payload(serde_json::json!({ "matchedLyric": "new", "originalLyric": "old" }));
        let updated = updated_playlist_track(&stored, &online("Old name"), Some(&lyrics)).unwrap();
        assert_eq!(updated.title, "Mine");
        let song = updated.sync_payload.unwrap();
        assert_eq!(song.matched_lyric.as_deref(), Some("new"));
        assert_eq!(song.custom_name.as_deref(), Some("Mine"));
    }

    /// 收藏的是整集，播放时补上了当前分 P 的 cid，曲目 id 不变
    #[test]
    fn editing_while_a_part_plays_leaves_the_whole_video_as_it_was() {
        let video = |album: &str| TrackInfo {
            source: TrackSource::Bilibili,
            ..track("bilibili:BV1", album, None)
        };
        let whole = video("");
        let offset = serde_json::json!({ "userLyricOffsetMs": 500 });
        let updated =
            updated_playlist_track(&whole, &video("Bilibili|2|BV1"), offset.as_object()).unwrap();
        assert_eq!(playlist_track_key(&updated), playlist_track_key(&whole));
        assert_eq!(updated.sync_payload.unwrap().user_lyric_offset_ms, 500);
    }

    #[test]
    fn inserted_tracks_go_on_top_once_and_lift_only_their_own_legacy_deletions() {
        let online = |id: u32| TrackInfo {
            source: TrackSource::Netease,
            ..track(&format!("netease:{id}"), "", None)
        };
        let mut store = PlaylistStore::default();
        store.playlists = vec![playlist(1, "Mix")];
        store.playlists[0].tracks = vec![online(9), online(1)];
        let deletion = |id: u32, token: Option<i64>| {
            let mut deletion =
                manager::track_to_playlist_song_deletion_pub(1, &online(id), "phone".into());
            deletion.removed_membership_tokens = token
                .map(|counter| SyncCausalToken {
                    device_id: "phone".into(),
                    counter,
                })
                .into_iter()
                .collect();
            deletion
        };
        store.record_playlist_song_deletions([
            deletion(2, None),
            deletion(2, Some(1)),
            deletion(4, None),
        ]);

        let tokens = |count: usize| {
            Ok((1..=count)
                .map(|counter| SyncCausalToken {
                    device_id: "desktop".into(),
                    counter: counter as i64,
                })
                .collect())
        };
        let tracks = [1, 2, 3, 2].map(online).to_vec();
        assert_eq!(
            insert_tracks(&mut store, 1, tracks, Placement::Top, tokens).unwrap(),
            2
        );

        let tracks = &store.playlists[0].tracks;
        let ids: Vec<_> = tracks.iter().map(|track| track.id.as_str()).collect();
        assert_eq!(ids, ["netease:2", "netease:3", "netease:9", "netease:1"]);
        assert!(tracks[0].added_at > tracks[1].added_at);
        let left: Vec<_> = store
            .playlist_song_deletions
            .iter()
            .map(|deletion| {
                let causal = !deletion.removed_membership_tokens.is_empty();
                (deletion.song_id.as_str(), causal)
            })
            .collect();
        assert_eq!(left, [("2", true), ("4", false)]);
    }

    #[test]
    fn importing_a_platform_playlist_keeps_its_times_and_leaves_the_other_songs_alone() {
        let online = |id: u32, added_at: i64| TrackInfo {
            source: TrackSource::Netease,
            added_at,
            ..track(&format!("netease:{id}"), "", None)
        };
        let tokens = |count: usize| {
            let token = |counter| SyncCausalToken {
                device_id: "desktop".into(),
                counter,
            };
            Ok((1..=count as i64).map(token).collect())
        };
        let times = |store: &PlaylistStore| -> Vec<(String, i64)> {
            let tracks = store.playlists[0].tracks.iter();
            tracks.map(|it| (it.id.clone(), it.added_at)).collect()
        };
        let song = |id: u32, added_at: i64| (format!("netease:{id}"), added_at);
        let mut store = PlaylistStore::default();
        store.playlists = vec![playlist(1, "Mix")];
        store.playlists[0].tracks = vec![online(9, 800), online(1, 300)];

        // 歌单里已有的 1 在平台上的时间不同，也不能改它
        let incoming = vec![
            online(2, 900),
            online(1, 700),
            online(3, 500),
            online(4, 100),
        ];
        let before = chrono::Utc::now().timestamp_millis() as u64;
        let added = insert_tracks(&mut store, 1, incoming, Placement::AddedTime, tokens);
        assert_eq!(added.unwrap(), 3);
        let expected = [
            song(2, 900),
            song(9, 800),
            song(3, 500),
            song(1, 300),
            song(4, 100),
        ];
        assert_eq!(times(&store), expected);
        assert!(store.playlists[0].modified_at >= before);

        // 同步会按加入时间重排，结果要和这里看到的一样
        let synced = manager::tracks_to_sync_songs_pub(&store.playlists[0].tracks);
        assert!(synced
            .windows(2)
            .all(|pair| pair[0].added_at > pair[1].added_at));

        // 别的设备在导入之前删过这首歌：加入时间比删除还早，也不能当成已经删掉的
        let deletion =
            manager::track_to_playlist_song_deletion_pub(1, &online(3, 500), "phone".into());
        assert!(deletion.deleted_at > 500);
        let deleted = neri_library::sync::merge::deleted_members("1", &synced, &[deletion]);
        assert!(deleted.is_empty());

        // 平台没给时间：保持给定顺序，放在最前面
        let untimed = vec![online(6, 0), online(5, 0)];
        insert_tracks(&mut store, 1, untimed, Placement::AddedTime, tokens).unwrap();
        let after = times(&store);
        assert_eq!(
            (after[0].0.as_str(), after[1].0.as_str()),
            ("netease:6", "netease:5")
        );
        assert!(after[0].1 as u64 >= before);
        assert_eq!(after[1].1, after[0].1 - 1);
        assert_eq!(after[2..], expected);
    }

    #[test]
    fn reorder_keeps_system_playlists_pinned_and_stamps_changed_order() {
        let mut store = PlaylistStore::default();
        store.playlists = vec![
            playlist(-1001, "我喜欢的音乐"),
            playlist(1, "A"),
            playlist(2, "B"),
            playlist(3, "C"),
            playlist(-1002, "本地音乐"),
        ];

        assert!(reorder_store_playlists(&mut store, &[3, -1002, 1], 500));
        let ids: Vec<i64> = store.playlists.iter().map(|playlist| playlist.id).collect();
        assert_eq!(ids, vec![-1001, 3, 1, 2, -1002]);
        assert!(store.playlists[1..4]
            .iter()
            .all(|playlist| playlist.modified_at == 500));
        assert_eq!(store.playlists[0].modified_at, 1);
        assert_eq!(store.playlists[4].modified_at, 1);

        assert!(!reorder_store_playlists(&mut store, &[3, 1, 2], 900));
        assert!(store
            .playlists
            .iter()
            .all(|playlist| playlist.modified_at != 900));
    }

    /// 回归：手机时钟更快时，在本机的改动会把歌单版本改小，拖好的顺序和之后的删除都会被同步撤销
    #[test]
    fn edits_on_a_slow_clock_stay_newer_than_the_synced_version() {
        let phone = chrono::Utc::now().timestamp_millis() as u64 + 600_000;
        let mut store = PlaylistStore::default();
        store.playlists = vec![playlist(1, "A"), playlist(2, "B")];
        store.playlists[0].modified_at = phone;

        let now = chrono::Utc::now().timestamp_millis();
        assert!(reorder_store_playlists(&mut store, &[2, 1], now));
        assert_eq!(store.playlists[0].modified_at, now as u64);
        assert_eq!(store.playlists[1].modified_at, phone + 1);

        let tokens = |count: usize| Ok((0..count).map(|_| SyncCausalToken::default()).collect());
        let songs = vec![track("a", "A", None)];
        assert_eq!(
            insert_tracks(&mut store, 1, songs, Placement::Top, tokens).unwrap(),
            1
        );
        assert_eq!(store.playlists[1].modified_at, phone + 2);
    }

    #[test]
    fn playlist_track_order_aliases_cover_current_and_legacy_keys() {
        let track = track("local-file-id", "Album", Some("stable|playlist|key"));
        let aliases = playlist_track_order_aliases(&track);

        assert!(aliases.iter().any(|key| key == "stable|playlist|key"));
        assert!(aliases.iter().any(|key| key == "local-file-id"));
        assert!(aliases.iter().any(|key| key == "local-file-id|Album"));
        assert!(aliases.iter().any(|key| key == "local-file-id|Album|"));
    }

    #[test]
    fn track_reorder_is_rejected_when_the_previewed_order_is_outdated() {
        let tracks = || {
            vec![
                track("a", "", Some("ka")),
                track("b", "", Some("kb")),
                track("c", "", Some("kc")),
            ]
        };
        let keys = |list: &[&str]| list.iter().map(|key| key.to_string()).collect::<Vec<_>>();
        let ids = |list: &[TrackInfo]| {
            list.iter()
                .map(|track| track.id.clone())
                .collect::<Vec<_>>()
        };

        let reordered = reorder_tracks(
            tracks(),
            &keys(&["kc", "ka", "kb"]),
            Some(&keys(&["ka", "kb", "kc"])),
            100,
        )
        .unwrap();
        assert_eq!(ids(&reordered), ["c", "a", "b"]);
        assert_eq!(
            reordered
                .iter()
                .map(|track| track.added_at)
                .collect::<Vec<_>>(),
            [100, 99, 98]
        );

        let mut synced_in = tracks();
        synced_in.push(track("d", "", Some("kd")));
        for (current, ordered, expected, why) in [
            (
                synced_in,
                keys(&["kc", "ka", "kb"]),
                keys(&["ka", "kb", "kc"]),
                "a song arrived after the preview",
            ),
            (
                tracks(),
                keys(&["kc", "ka", "kb"]),
                keys(&["kb", "ka", "kc"]),
                "the order changed after the preview",
            ),
            (
                tracks(),
                keys(&["kc", "ka", "ka"]),
                keys(&["ka", "kb", "kc"]),
                "the new order repeats a song",
            ),
            (
                tracks(),
                keys(&["kc", "ka"]),
                keys(&["ka", "kb", "kc"]),
                "the new order drops a song",
            ),
        ] {
            let error = reorder_tracks(current, &ordered, Some(&expected), 100).unwrap_err();
            assert_eq!(error.to_string(), PLAYLIST_ORDER_CHANGED, "{why}");
        }

        let without_expectation = reorder_tracks(tracks(), &keys(&["kc"]), None, 100).unwrap();
        assert_eq!(
            ids(&without_expectation),
            ["c", "a", "b"],
            "unlisted songs keep their order at the end"
        );
    }
}

/// 收藏歌单 + 已转换为播放格式的曲目
/// songs 是同步内部模型 (camelCase), 前端无法直接播放; tracks 走统一的 SyncSong -> TrackInfo 转换
#[derive(serde::Serialize)]
pub struct FavoritePlaylistWithTracks {
    #[serde(flatten)]
    pub favorite: SyncFavoritePlaylist,
    pub tracks: Vec<crate::state::TrackInfo>,
}

/// 获取收藏歌单列表
#[tauri::command]
pub async fn list_favorite_playlists() -> AppResult<Vec<FavoritePlaylistWithTracks>> {
    Ok(neri_library::sync::manager::load_favorite_playlists()?
        .into_iter()
        .map(|favorite| {
            let tracks = favorite
                .songs
                .iter()
                .map(neri_library::sync::manager::sync_song_to_track_pub)
                .collect();
            FavoritePlaylistWithTracks { favorite, tracks }
        })
        .collect())
}

/// 模组音源的歌单、专辑和歌手也存在收藏里，来源写着归哪个模组，与 Android 的 `SavedSource` 一致
fn mod_favorite(source: &str, browse_id: &str) -> Option<ModSongRef> {
    const MAX_ID_CHARS: usize = 512;
    let mod_id = ["mod-playlist:", "mod-album:", "mod-artist:"]
        .iter()
        .find_map(|prefix| source.strip_prefix(prefix))?;
    if browse_id.chars().count() > MAX_ID_CHARS {
        return None;
    }
    let target = ModSongRef {
        mod_id: mod_id.to_owned(),
        song_id: browse_id.to_owned(),
    };
    // 模组编号写错、内容编号空着的都还原不出来
    ModSongRef::from_audio_id(&target.audio_id())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistFavoriteInput {
    pub source: String,
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub cover_url: String,
    #[serde(default)]
    pub track_count: i32,
    #[serde(default)]
    pub browse_id: Option<String>,
    #[serde(default)]
    pub subtitle: Option<String>,
}

impl ArtistFavoriteInput {
    fn normalized(mut self) -> AppResult<Self> {
        self.name = self.name.trim().to_string();
        if self.name.is_empty() {
            return Err(AppError::Other("Artist name must not be empty".into()));
        }
        match self.source.as_str() {
            "neteaseArtist" | "biliArtist" => {
                let id = self
                    .id
                    .parse::<i64>()
                    .ok()
                    .filter(|id| *id > 0)
                    .ok_or_else(|| AppError::Other("Artist id must be positive".into()))?;
                self.id = id.to_string();
            }
            "youtubeMusicArtist" => {
                let browse_id = self.browse_id.as_deref().unwrap_or_default().trim();
                if browse_id.is_empty() {
                    return Err(AppError::Other(
                        "YouTube artist browseId is required".into(),
                    ));
                }
                let digest = Sha256::digest(browse_id.as_bytes());
                let id = i64::from_be_bytes(digest[..8].try_into().expect("SHA-256 prefix"));
                self.id = if id == 0 { 1 } else { id }.to_string();
                self.browse_id = Some(browse_id.to_string());
            }
            source => {
                let browse_id = self.browse_id.as_deref().unwrap_or_default();
                let target = mod_favorite(source, browse_id)
                    .ok_or_else(|| AppError::Other("Unsupported artist source".into()))?;
                self.id = target.numeric_id().to_string();
            }
        }
        self.track_count = self.track_count.max(0);
        Ok(self)
    }

    fn matches(&self, favorite: &SyncFavoritePlaylist) -> bool {
        favorite.source == self.source
            && (favorite.id == self.id
                || (self.finds_by_browse_id() && favorite.browse_id == self.browse_id))
    }

    /// 数字编号由平台自己的编号算出来，认同一项以原来的编号为准
    fn finds_by_browse_id(&self) -> bool {
        self.source == "youtubeMusicArtist" || self.source.starts_with("mod-")
    }

    fn into_favorite(self, now: i64) -> SyncFavoritePlaylist {
        SyncFavoritePlaylist {
            id: self.id,
            name: self.name,
            source: self.source,
            cover_url: self.cover_url,
            track_count: self.track_count,
            browse_id: self.browse_id,
            subtitle: self.subtitle,
            songs: Vec::new(),
            added_time: now,
            modified_at: now,
            sort_order: now,
            is_deleted: false,
            playlist_id: None,
        }
    }
}

#[tauri::command]
pub async fn set_artist_favorite(
    app: AppHandle,
    artist: ArtistFavoriteInput,
    following: bool,
) -> AppResult<bool> {
    let artist = artist.normalized()?;
    let now = chrono::Utc::now().timestamp_millis();
    manager::update_favorite_playlists(|favorites| {
        if let Some(existing) = favorites
            .iter_mut()
            .find(|favorite| artist.matches(favorite))
        {
            let was_deleted = existing.is_deleted;
            existing.is_deleted = !following;
            existing.modified_at = now.max(existing.modified_at.saturating_add(1));
            if following {
                if was_deleted {
                    existing.added_time = existing.modified_at;
                    existing.sort_order = existing.modified_at;
                }
                existing.name = artist.name;
                if !artist.cover_url.is_empty() {
                    existing.cover_url = artist.cover_url;
                }
                existing.subtitle = artist.subtitle.or_else(|| existing.subtitle.clone());
                existing.browse_id = artist.browse_id.or_else(|| existing.browse_id.clone());
                existing.track_count = existing.track_count.max(artist.track_count);
            } else {
                existing.songs.clear();
                existing.track_count = 0;
            }
        } else {
            let mut favorite = artist.into_favorite(now);
            favorite.is_deleted = !following;
            favorites.push(favorite);
        }
        Ok(())
    })?;
    let _ = app.emit("playlists-changed", ());
    Ok(following)
}

fn resolve_playlist_favorite(
    state: &AppState,
    playlist: &favorite_playlist::PlaylistFavoriteInput,
) -> AppResult<favorite_playlist::ResolvedPlaylistFavorite> {
    let own_bili_mid = state
        .auth
        .lock()
        .bilibili
        .as_ref()
        .and_then(|auth| auth.mid);
    playlist.resolve(own_bili_mid)
}

/// 收藏 / 取消收藏平台歌单；曲目快照一起存下，同步到其它设备后离线也能打开
#[tauri::command]
pub async fn set_playlist_favorite(
    app: AppHandle,
    state: State<'_, AppState>,
    playlist: favorite_playlist::PlaylistFavoriteInput,
    tracks: Vec<TrackInfo>,
    favorite: bool,
) -> AppResult<bool> {
    let resolved = resolve_playlist_favorite(&state, &playlist)?;
    let now = chrono::Utc::now().timestamp_millis();
    let songs = manager::tracks_to_sync_songs_pub(&tracks);
    let changed = manager::update_favorite_playlists(|favorites| {
        if favorite {
            favorite_playlist::add(favorites, resolved, songs, now);
            Ok(true)
        } else {
            Ok(favorite_playlist::remove(
                favorites,
                &resolved.source,
                &resolved.id,
                now,
            ))
        }
    })?;
    if changed {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(favorite)
}

/// 已收藏的歌单打开后同步最新的名称、封面与曲目；未收藏时什么也不做
#[tauri::command]
pub async fn refresh_playlist_favorite(
    app: AppHandle,
    state: State<'_, AppState>,
    playlist: favorite_playlist::PlaylistFavoriteInput,
    tracks: Vec<TrackInfo>,
) -> AppResult<bool> {
    let resolved = resolve_playlist_favorite(&state, &playlist)?;
    let now = chrono::Utc::now().timestamp_millis();
    let songs = manager::tracks_to_sync_songs_pub(&tracks);
    // 每次打开歌单都会调用：先在副本上试算，没变化就不写库，也不让进行中的同步快照失效
    let mut preview = manager::load_favorite_playlists()?;
    if !favorite_playlist::refresh(&mut preview, resolved.clone(), songs.clone(), now) {
        return Ok(false);
    }
    let changed = manager::update_favorite_playlists(|favorites| {
        Ok(favorite_playlist::refresh(favorites, resolved, songs, now))
    })?;
    if changed {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(changed)
}

#[tauri::command]
pub async fn is_playlist_favorite(
    state: State<'_, AppState>,
    playlist: favorite_playlist::PlaylistFavoriteInput,
) -> AppResult<bool> {
    let resolved = resolve_playlist_favorite(&state, &playlist)?;
    let favorites = manager::load_favorite_playlists()?;
    Ok(favorite_playlist::is_favorite(
        &favorites,
        &resolved.source,
        &resolved.id,
    ))
}

fn merge_followed_artists(
    favorites: &mut Vec<SyncFavoritePlaylist>,
    artists: Vec<ArtistFavoriteInput>,
    started_at: i64,
    now: i64,
) -> AppResult<usize> {
    let mut imported = 0;
    let mut seen = std::collections::HashSet::new();
    for artist in artists {
        let artist = artist.normalized()?;
        if !seen.insert(format!("{}:{}", artist.source, artist.id)) {
            continue;
        }
        if let Some(existing) = favorites
            .iter_mut()
            .find(|favorite| artist.matches(favorite))
        {
            // 远端拉取只能添加，不能覆盖当前关注或拉取期间发生的取消关注
            if !existing.is_deleted || existing.modified_at >= started_at {
                continue;
            }
            *existing = artist.into_favorite(now.max(existing.modified_at.saturating_add(1)));
        } else {
            favorites.push(artist.into_favorite(now));
        }
        imported += 1;
    }
    Ok(imported)
}

fn artist_account_fingerprint(state: &AppState, source: &str) -> Option<Vec<(String, String)>> {
    if source == "youtubeMusicArtist" {
        let operations = state.auth_operations.lock();
        let auth = state.auth.lock();
        let generation = operations
            .current(neri_platform::auth::coordination::AuthPlatform::Youtube)
            .generation();
        return auth
            .youtube
            .as_ref()
            .filter(|auth| auth.has_login())
            .map(|auth| youtube_account_fingerprint(generation, auth));
    }
    let auth = state.auth.lock();
    let cookies = match source {
        "neteaseArtist" => {
            &auth
                .netease
                .as_ref()
                .filter(|auth| auth.has_login())?
                .cookies
        }
        _ => return None,
    };
    let mut identity: Vec<_> = cookies
        .iter()
        .filter(|cookie| cookie.name == "MUSIC_U")
        .map(|cookie| (cookie.name.clone(), cookie.value.clone()))
        .collect();
    identity.sort();
    Some(identity)
}

/// 换号必然开启新的操作代际；SID、LOGIN_INFO 会随拉取时提交的会话更新正常轮换，不能拿来判断换号
fn youtube_account_fingerprint(
    generation: u64,
    auth: &neri_platform::auth::state::YouTubeAuth,
) -> Vec<(String, String)> {
    vec![
        ("generation".into(), generation.to_string()),
        (
            "SAPISID".into(),
            auth.get_sapisid().unwrap_or_default().to_string(),
        ),
        (
            "authuser".into(),
            auth.selected_auth_user().unwrap_or("0").to_string(),
        ),
    ]
}

#[tauri::command]
pub async fn import_followed_artists(
    app: AppHandle,
    source: String,
    state: State<'_, AppState>,
) -> AppResult<usize> {
    let started_at = chrono::Utc::now().timestamp_millis();
    let account = artist_account_fingerprint(&state, &source)
        .ok_or_else(|| AppError::Other("请先登录该平台".into()))?;
    let artists = match source.as_str() {
        "neteaseArtist" => load_netease_followed_artists(&state).await?,
        "youtubeMusicArtist" => {
            let (operation, auth) = crate::commands::auth_cmd::youtube_catalog_session(&state);
            let auth = auth.ok_or_else(|| AppError::Other("请先登录 YouTube".into()))?;
            let (artists, refreshed_auth) =
                crate::commands::auth_cmd::youtube_catalog_client(&app, &state, operation)
                    .get_followed_artists(&auth)
                    .await?;
            crate::commands::auth_cmd::commit_youtube_catalog_session(
                &app,
                &state,
                operation,
                refreshed_auth,
            );
            artists
                .into_iter()
                .map(|artist| ArtistFavoriteInput {
                    source: source.clone(),
                    id: String::new(),
                    name: artist.name,
                    cover_url: artist.cover_url.unwrap_or_default(),
                    track_count: 0,
                    browse_id: Some(artist.browse_id),
                    subtitle: Some(artist.subtitle),
                })
                .collect()
        }
        _ => return Err(AppError::Other("Unsupported artist source".into())),
    };
    let count = manager::update_favorite_playlists(|favorites| {
        if artist_account_fingerprint(&state, &source).as_ref() != Some(&account) {
            return Err(AppError::Other("拉取期间账号已变更，请重试".into()));
        }
        merge_followed_artists(
            favorites,
            artists,
            started_at,
            chrono::Utc::now().timestamp_millis(),
        )
    })?;
    if count > 0 {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(count)
}

async fn load_netease_followed_artists(state: &AppState) -> AppResult<Vec<ArtistFavoriteInput>> {
    let client = state.netease();
    let mut offset = 0_u32;
    let mut visited = std::collections::HashSet::new();
    let mut artists = Vec::new();
    for _ in 0..200 {
        let page = client.get_followed_artists(offset, 50).await?;
        let (items, has_more, raw_count) = parse_netease_followed_artist_page(&page)?;
        let page_ids: Vec<_> = items.iter().map(|artist| artist.id.clone()).collect();
        if raw_count > 0 && !visited.insert(page_ids) {
            return Err(AppError::Api("Repeated artist subscription page".into()));
        }
        artists.extend(items);
        if !has_more {
            return Ok(artists);
        }
        offset = offset
            .checked_add(raw_count)
            .ok_or_else(|| AppError::Api("Artist pagination overflow".into()))?;
    }
    Err(AppError::Api("Artist pagination exceeded budget".into()))
}

fn parse_netease_followed_artist_page(
    page: &Value,
) -> AppResult<(Vec<ArtistFavoriteInput>, bool, u32)> {
    if page["code"].as_i64() != Some(200) {
        return Err(AppError::Api("Artist subscriptions request failed".into()));
    }
    let raw = page["data"]
        .as_array()
        .ok_or_else(|| AppError::Api("Artist subscriptions have no data array".into()))?;
    let has_more = page["hasMore"]
        .as_bool()
        .ok_or_else(|| AppError::Api("Artist subscriptions have no pagination state".into()))?;
    if has_more && raw.is_empty() {
        return Err(AppError::Api(
            "Artist subscription pagination did not advance".into(),
        ));
    }
    let artists = raw
        .iter()
        .filter_map(|artist| {
            let id = artist["id"].as_i64().filter(|id| *id > 0)?;
            let name = artist["name"].as_str()?.trim();
            if name.is_empty() {
                return None;
            }
            let cover_url = ["picUrl", "img1v1Url", "cover"]
                .iter()
                .find_map(|key| artist[key].as_str().filter(|url| !url.trim().is_empty()))
                .unwrap_or_default();
            let aliases = artist["alias"].as_array().map(|aliases| {
                aliases
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|alias| !alias.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join(" / ")
            });
            Some(ArtistFavoriteInput {
                source: "neteaseArtist".into(),
                id: id.to_string(),
                name: name.into(),
                cover_url: normalize_artist_cover(cover_url),
                track_count: artist["musicSize"]
                    .as_i64()
                    .unwrap_or(0)
                    .clamp(0, i32::MAX as i64) as i32,
                browse_id: None,
                subtitle: aliases,
            })
        })
        .collect();
    Ok((
        artists,
        has_more,
        raw.len()
            .try_into()
            .map_err(|_| AppError::Api("Artist page exceeds budget".into()))?,
    ))
}

fn normalize_artist_cover(value: &str) -> String {
    if value.starts_with("//") {
        format!("https:{value}")
    } else if let Some(path) = value.strip_prefix("http://") {
        format!("https://{path}")
    } else {
        value.to_string()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiliArtistHeader {
    pub name: String,
    pub cover_url: String,
    pub banner_url: String,
    pub description: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiliArtistDetail {
    pub header: BiliArtistHeader,
    pub tracks: Vec<TrackInfo>,
    pub page: u32,
    pub total: u64,
    pub has_more: bool,
}

#[tauri::command]
pub async fn get_bili_artist_detail(
    mid: u64,
    page: Option<u32>,
    state: State<'_, AppState>,
) -> AppResult<BiliArtistDetail> {
    if mid == 0 {
        return Err(AppError::Other("Uploader mid must be positive".into()));
    }
    let page = page.unwrap_or(1).max(1);
    let client = state.bilibili();
    let (profile, videos) = tokio::try_join!(
        client.get_uploader_profile(mid),
        client.get_uploader_videos(mid, page)
    )?;
    Ok(parse_bili_artist_detail(&profile, &videos, page))
}

fn parse_bili_artist_detail(profile: &Value, videos: &Value, page: u32) -> BiliArtistDetail {
    let profile = &profile["data"];
    let header = BiliArtistHeader {
        name: profile["name"].as_str().unwrap_or_default().into(),
        cover_url: normalize_artist_cover(profile["face"].as_str().unwrap_or_default()),
        banner_url: normalize_artist_cover(profile["top_photo"].as_str().unwrap_or_default()),
        description: profile["sign"].as_str().unwrap_or_default().into(),
    };
    let items = videos["data"]["list"]["vlist"].as_array();
    let tracks = items
        .into_iter()
        .flatten()
        .filter_map(|video| {
            let bvid = video["bvid"].as_str().filter(|bvid| !bvid.is_empty())?;
            let title = video["title"].as_str().filter(|title| !title.is_empty())?;
            let duration = video["length"]
                .as_str()
                .unwrap_or_default()
                .split(':')
                .try_fold(0_u64, |total, part| {
                    part.parse::<u64>()
                        .ok()
                        .and_then(|part| total.checked_mul(60)?.checked_add(part))
                })
                .unwrap_or(0);
            Some(TrackInfo {
                id: format!("bilibili:{bvid}"),
                title: title.into(),
                artist: video["author"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                    .unwrap_or(&header.name)
                    .into(),
                album: String::new(),
                duration_ms: duration.saturating_mul(1000),
                source: TrackSource::Bilibili,
                url: String::new(),
                cover_url: Some(normalize_artist_cover(
                    video["pic"].as_str().unwrap_or_default(),
                )),
                added_at: 0,
                sync_payload: None,
                playlist_key: None,
            })
        })
        .collect::<Vec<_>>();
    let total = videos["data"]["page"]["count"]
        .as_u64()
        .unwrap_or(tracks.len() as u64);
    BiliArtistDetail {
        header,
        tracks,
        page,
        total,
        has_more: u64::from(page).saturating_mul(30) < total,
    }
}

#[tauri::command]
pub async fn get_youtube_artist_detail(
    app: AppHandle,
    browse_id: String,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    let (operation, auth) = youtube_artist_session(&app, &state).await;
    let (data, refreshed_auth) =
        crate::commands::auth_cmd::youtube_catalog_client(&app, &state, operation)
            .get_creator_detail(&browse_id, auth.as_ref())
            .await?;
    crate::commands::auth_cmd::commit_youtube_catalog_session(
        &app,
        &state,
        operation,
        refreshed_auth,
    );
    Ok(data)
}

#[tauri::command]
pub async fn get_youtube_artist_items(
    app: AppHandle,
    browse_id: String,
    params: Option<String>,
    continuation: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<Value> {
    let (operation, auth) = youtube_artist_session(&app, &state).await;
    let (data, refreshed_auth) =
        crate::commands::auth_cmd::youtube_catalog_client(&app, &state, operation)
            .get_creator_items(
                &browse_id,
                params.as_deref(),
                continuation.as_deref(),
                auth.as_ref(),
            )
            .await?;
    crate::commands::auth_cmd::commit_youtube_catalog_session(
        &app,
        &state,
        operation,
        refreshed_auth,
    );
    Ok(data)
}

/// 登录态歌手页先按节奏保鲜再取会话和操作代际（对齐 Android getCreatorDetail 的 refreshIfNeeded(force = false)）
async fn youtube_artist_session(
    app: &AppHandle,
    state: &AppState,
) -> (
    neri_platform::auth::coordination::AuthOperation,
    Option<neri_platform::auth::state::YouTubeAuth>,
) {
    let logged_in = state
        .auth
        .lock()
        .youtube
        .as_ref()
        .is_some_and(neri_platform::auth::state::YouTubeAuth::has_login);
    if logged_in {
        crate::commands::auth_cmd::maybe_refresh_youtube_session(app, state, false).await;
    }
    crate::commands::auth_cmd::youtube_catalog_session(state)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiliArtistContent {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub cover_url: String,
    pub description: String,
    pub total: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiliArtistContents {
    pub collections: Vec<BiliArtistContent>,
    pub series: Vec<BiliArtistContent>,
    pub page: u32,
    pub has_more: bool,
}

#[tauri::command]
pub async fn get_bili_artist_contents(
    mid: u64,
    page: Option<u32>,
    state: State<'_, AppState>,
) -> AppResult<BiliArtistContents> {
    if mid == 0 {
        return Err(AppError::Other("Uploader mid must be positive".into()));
    }
    let page = page.unwrap_or(1).max(1);
    let raw = state.bilibili().get_uploader_contents(mid, page).await?;
    Ok(parse_bili_artist_contents(&raw, page))
}

fn parse_bili_artist_contents(raw: &Value, page: u32) -> BiliArtistContents {
    let lists = &raw["data"]["items_lists"];
    let parse = |key: &str, kind: &str, id_key: &str| {
        lists[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|value| {
                let meta = value.get("meta").unwrap_or(value);
                let id = meta[id_key].as_u64().filter(|id| *id > 0)?;
                let name = meta["name"]
                    .as_str()
                    .or_else(|| meta["title"].as_str())
                    .filter(|name| !name.is_empty())?;
                Some(BiliArtistContent {
                    id: id.to_string(),
                    kind: kind.into(),
                    name: name.into(),
                    cover_url: normalize_artist_cover(meta["cover"].as_str().unwrap_or_default()),
                    description: meta["description"].as_str().unwrap_or_default().into(),
                    total: meta["total"].as_u64().unwrap_or_default(),
                })
            })
            .collect::<Vec<_>>()
    };
    let collections = parse("seasons_list", "collection", "season_id");
    let series = parse("series_list", "series", "series_id");
    let total = lists["page"]["total"]
        .as_u64()
        .unwrap_or((collections.len() + series.len()) as u64);
    BiliArtistContents {
        collections,
        series,
        page,
        has_more: u64::from(page).saturating_mul(20) < total,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiliArtistCollection {
    pub tracks: Vec<TrackInfo>,
    pub page: u32,
    pub total: u64,
    pub has_more: bool,
}

#[tauri::command]
pub async fn get_bili_artist_collection(
    mid: u64,
    content_id: u64,
    kind: String,
    page: Option<u32>,
    state: State<'_, AppState>,
) -> AppResult<BiliArtistCollection> {
    if mid == 0 || content_id == 0 {
        return Err(AppError::Other(
            "Uploader content id must be positive".into(),
        ));
    }
    let page = page.unwrap_or(1).max(1);
    let raw = state
        .bilibili()
        .get_uploader_collection(mid, content_id, &kind, page)
        .await?;
    Ok(parse_bili_artist_collection(&raw, page))
}

fn parse_bili_artist_collection(raw: &Value, page: u32) -> BiliArtistCollection {
    let tracks = raw["data"]["archives"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|video| {
            let bvid = video["bvid"].as_str().filter(|bvid| !bvid.is_empty())?;
            let title = video["title"].as_str().filter(|title| !title.is_empty())?;
            Some(TrackInfo {
                id: format!("bilibili:{bvid}"),
                title: title.into(),
                artist: String::new(),
                album: String::new(),
                duration_ms: video["duration"]
                    .as_u64()
                    .unwrap_or_default()
                    .saturating_mul(1000),
                source: TrackSource::Bilibili,
                url: String::new(),
                cover_url: Some(normalize_artist_cover(
                    video["pic"].as_str().unwrap_or_default(),
                )),
                added_at: 0,
                sync_payload: None,
                playlist_key: None,
            })
        })
        .collect::<Vec<_>>();
    let total = raw["data"]["page"]["total"]
        .as_u64()
        .or_else(|| raw["data"]["meta"]["total"].as_u64())
        .unwrap_or(tracks.len() as u64);
    BiliArtistCollection {
        tracks,
        page,
        total,
        has_more: u64::from(page).saturating_mul(30) < total,
    }
}

#[cfg(test)]
mod artist_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn youtube_artist_import_treats_session_rotation_as_the_same_account() {
        use neri_platform::auth::state::{CookieEntry, YouTubeAuth};
        let auth = |sapisid: &str, sid: &str, auth_user: Option<&str>| YouTubeAuth {
            cookies: [("SAPISID", sapisid), ("SID", sid), ("LOGIN_INFO", sid)]
                .into_iter()
                .map(|(name, value)| CookieEntry {
                    name: name.into(),
                    value: value.into(),
                    domain: ".youtube.com".into(),
                })
                .collect(),
            nickname: None,
            avatar_url: None,
            auth_user: auth_user.map(String::from),
        };
        let before = youtube_account_fingerprint(3, &auth("account", "sid-old", None));
        // 拉取期间提交的会话更新换了 SID / LOGIN_INFO，账号没变
        assert_eq!(
            youtube_account_fingerprint(3, &auth("account", "sid-new", Some("0"))),
            before
        );
        for changed in [
            youtube_account_fingerprint(4, &auth("account", "sid-old", None)),
            youtube_account_fingerprint(3, &auth("other", "sid-old", None)),
            youtube_account_fingerprint(3, &auth("account", "sid-old", Some("1"))),
        ] {
            assert_ne!(changed, before);
        }
    }

    fn artist(id: &str) -> ArtistFavoriteInput {
        ArtistFavoriteInput {
            source: "neteaseArtist".into(),
            id: id.into(),
            name: "New remote name".into(),
            cover_url: String::new(),
            track_count: 0,
            browse_id: None,
            subtitle: None,
        }
    }

    #[test]
    fn followed_artist_merge_preserves_active_and_concurrent_deleted_favorites() {
        let mut active = artist("1").into_favorite(10);
        active.name = "Local display name".into();
        let mut recent_delete = artist("2").into_favorite(150);
        recent_delete.is_deleted = true;
        let mut old_delete = artist("3").into_favorite(50);
        old_delete.is_deleted = true;
        let mut favorites = vec![active, recent_delete, old_delete];
        let count = merge_followed_artists(
            &mut favorites,
            vec![
                artist("1"),
                artist("2"),
                artist("3"),
                artist("4"),
                artist("4"),
            ],
            100,
            200,
        )
        .unwrap();
        assert_eq!(count, 2);
        assert_eq!(favorites[0].name, "Local display name");
        assert_eq!(favorites[0].modified_at, 10);
        assert!(favorites[1].is_deleted);
        assert!(!favorites[2].is_deleted);
        assert_eq!(favorites.len(), 4);
    }

    #[test]
    fn followed_artist_page_requires_real_pagination_and_preserves_aliases() {
        let (artists, more, raw) = parse_netease_followed_artist_page(&json!({
            "code": 200, "hasMore": false, "data": [{"id": 12, "name": " Artist ", "picUrl": "http://cover/a", "musicSize": 8, "alias": ["Alias"]}, {"id": 0}]
        })).unwrap();
        assert_eq!(artists.len(), 1);
        assert_eq!(artists[0].cover_url, "https://cover/a");
        assert_eq!(artists[0].subtitle.as_deref(), Some("Alias"));
        assert_eq!(raw, 2);
        assert!(!more);
        for invalid in [
            json!({"code": 301}),
            json!({"code":200,"data":[]}),
            json!({"code":200,"data":[],"hasMore":true}),
        ] {
            assert!(parse_netease_followed_artist_page(&invalid).is_err());
        }
    }

    #[test]
    fn youtube_artist_id_uses_android_signed_sha256_long() {
        let mut input = artist("unsafe JS id");
        input.source = "youtubeMusicArtist".into();
        input.browse_id = Some("UCdemoCreator".into());
        let normalized = input.normalized().unwrap();
        let expected =
            i64::from_be_bytes(Sha256::digest(b"UCdemoCreator")[..8].try_into().unwrap());
        assert_eq!(normalized.id, expected.to_string());
        assert!(artist("0").normalized().is_err());
    }

    #[test]
    fn mod_favorites_use_the_id_android_computes() {
        let input = |source: &str, browse_id: Option<&str>| {
            let mut input = artist("");
            input.source = source.into();
            input.browse_id = browse_id.map(String::from);
            input
        };
        for source in [
            "mod-playlist:com.example.a",
            "mod-album:com.example.a",
            "mod-artist:com.example.a",
        ] {
            let saved = input(source, Some("x")).normalized().unwrap();
            assert_eq!(saved.id, "-7929072905583768619");
            let mut favorite = saved.clone().into_favorite(1);
            favorite.id = "1".into();
            assert!(saved.matches(&favorite));
            favorite.browse_id = Some("y".into());
            assert!(!saved.matches(&favorite));
        }
        let long = "x".repeat(513);
        for (source, browse_id) in [
            ("mod-playlist:com.example.a", None),
            ("mod-playlist:com.example.a", Some("")),
            ("mod-playlist:com.example.a", Some(long.as_str())),
            ("mod-playlist:", Some("x")),
            ("mod-song:com.example.a", Some("x")),
        ] {
            assert!(input(source, browse_id).normalized().is_err());
        }
    }

    #[test]
    fn bili_artist_detail_preserves_video_ids_duration_and_pagination() {
        let detail = parse_bili_artist_detail(
            &json!({"data":{"name":"UP","face":"//avatar/a","top_photo":"http://banner/a","sign":"About"}}),
            &json!({"data":{"page":{"count":31},"list":{"vlist":[{"bvid":"BV1demo","title":"Demo","length":"1:02:03","pic":"//cover/a"},{"bvid":"","title":"invalid"}]}}}),
            1,
        );
        assert_eq!(detail.tracks.len(), 1);
        assert_eq!(detail.tracks[0].id, "bilibili:BV1demo");
        assert_eq!(detail.tracks[0].duration_ms, 3_723_000);
        assert_eq!(detail.tracks[0].artist, "UP");
        assert_eq!(detail.header.cover_url, "https://avatar/a");
        assert!(detail.has_more);
    }

    #[test]
    fn bili_artist_contents_preserve_collection_series_kind_and_archive_pagination() {
        let contents = parse_bili_artist_contents(
            &json!({"data":{"items_lists":{
                "page":{"total":21},"seasons_list":[{"meta":{"season_id":12,"name":"Collection","cover":"//cover/collection"}}],
                "series_list":[{"meta":{"series_id":13,"name":"Series"}}]
            }}}),
            1,
        );
        assert_eq!(contents.collections[0].kind, "collection");
        assert_eq!(contents.series[0].kind, "series");
        assert!(contents.has_more);
        let archive = parse_bili_artist_collection(
            &json!({"data":{"page":{"total":31},"archives":[
                {"bvid":"BVcollection","title":"Episode","duration":201,"pic":"http://cover/episode"}
            ]}}),
            1,
        );
        assert_eq!(archive.tracks[0].id, "bilibili:BVcollection");
        assert_eq!(archive.tracks[0].duration_ms, 201000);
        assert!(archive.has_more);
    }
}

#[cfg(test)]
mod playlist_usage_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn playlist_ids_accept_legacy_numbers_and_precise_decimal_strings() {
        for (value, expected) in [
            (json!(42), 42),
            (json!(-1001), -1001),
            (json!("9007199254740993"), 9007199254740993),
            (json!("9223372036854775807"), i64::MAX),
            (json!("-9223372036854775808"), i64::MIN),
        ] {
            let id = serde_json::from_value::<PlaylistId>(value).unwrap();
            assert_eq!(id.into_i64().unwrap(), expected);
        }
    }

    #[test]
    fn playlist_ids_reject_invalid_and_out_of_range_values() {
        for value in [
            "",
            "invalid",
            "1.5",
            "9223372036854775808",
            "-9223372036854775809",
        ] {
            let id = serde_json::from_value::<PlaylistId>(json!(value)).unwrap();
            assert!(id.into_i64().is_err());
        }
        for value in [
            json!(true),
            json!(null),
            json!(1.5),
            json!(9223372036854775808_u64),
        ] {
            assert!(serde_json::from_value::<PlaylistId>(value).is_err());
        }
    }

    #[test]
    fn home_local_playlists_preserve_long_ids_and_snake_case_summary_fields() {
        let playlist = PlaylistInfo {
            id: 9007199254740993,
            name: "Local playlist".into(),
            track_count: 12,
            modified_at: 1720000000000,
            cover_url: Some("https://example.test/cover".into()),
        };
        let original = serde_json::to_value(&playlist).unwrap();
        let home = home_local_playlists_value(vec![playlist]).unwrap();

        assert_eq!(original["id"].as_i64(), Some(9007199254740993));
        assert_eq!(
            home,
            json!([{
                "id": "9007199254740993",
                "name": "Local playlist",
                "track_count": 12,
                "modified_at": 1720000000000_u64,
                "cover_url": "https://example.test/cover",
            }])
        );
    }

    #[test]
    fn metadata_without_playlist_usage_returns_an_empty_array() {
        assert_eq!(
            playlist_usage_stats_value(&serde_json::Map::new()).unwrap(),
            json!([])
        );
        let extensions = json!({"lyricOverrides": []});
        assert_eq!(
            playlist_usage_stats_value(extensions.as_object().unwrap()).unwrap(),
            json!([])
        );
    }

    #[test]
    fn synced_usage_preserves_android_long_ids_and_camel_case_fields() {
        let metadata: neri_library::sync::storage::ArchiveMetadata = serde_json::from_str(r#"{"extensions":{"playlistUsageStats":[{"playlistKey":"youtubeMusic:VLdemo","source":"youtubeMusic","id":9223372036854775807,"fid":9007199254740993,"mid":-9223372036854775808,"browseId":"VLdemo","playlistId":"demo","name":"Music","coverUrl":"https://example.test/cover","trackCount":12,"firstOpenedAt":1710000000000,"lastOpenedAt":1720000000000,"openCount":3,"counterShards":[]}],"localPlaylistPlaybackStats":[{"playlistId":7,"totalPlayCount":8}]},"playbackStats":[]}"#).unwrap();
        let stored = serde_json::to_string(&metadata).unwrap();
        let reloaded: neri_library::sync::storage::ArchiveMetadata =
            serde_json::from_str(&stored).unwrap();

        let usage = playlist_usage_stats_value(&reloaded.extensions).unwrap();
        assert_eq!(usage.as_array().unwrap().len(), 1);
        assert_eq!(usage[0]["id"], "9223372036854775807");
        assert_eq!(usage[0]["fid"], "9007199254740993");
        assert_eq!(usage[0]["mid"], "-9223372036854775808");
        assert_eq!(usage[0]["browseId"], "VLdemo");
        assert_eq!(usage[0]["playlistId"], "demo");
        assert_eq!(usage[0]["trackCount"], 12);
        assert_eq!(usage[0]["lastOpenedAt"], 1720000000000_i64);
        assert_eq!(usage[0]["openCount"], 3);
        assert_eq!(
            reloaded.extensions["playlistUsageStats"][0]["id"],
            json!(9223372036854775807_i64)
        );
    }

    #[test]
    fn invalid_usage_shapes_return_an_error() {
        for extensions in [
            json!({"playlistUsageStats": {}}),
            json!({"playlistUsageStats": [null]}),
            json!({"playlistUsageStats": [{"id": 1.5}]}),
        ] {
            assert!(playlist_usage_stats_value(extensions.as_object().unwrap()).is_err());
        }
    }
}
