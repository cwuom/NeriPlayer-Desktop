// 前端用户状态（播放历史、播放队列、逐曲歌词偏移）的数据库命令
//
// 启动时前端一次性拉取快照再创建 store，恢复保持同步语义；旧版 localStorage
// 数据由 import_legacy_user_data 按数据域各导入一次
use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Map, Value};
use tauri::{AppHandle, Emitter, State};

use crate::state::AppState;
use neri_common::error::{AppError, AppResult};
use neri_library::db::{self, meta, UserDatabase};
use neri_library::library::{
    bili_video_skip, lyric_offsets, play_history, playback_queue, playlist_member,
};
use neri_library::sync::{merge, storage};
use neri_platform::api::bilibili::sponsorblock::{
    BiliSponsorBlockClient, BiliSponsorBlockSegment, BiliSponsorBlockTarget,
};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyMigrationState {
    pub playback_state: bool,
    pub history: bool,
    pub lyric_offsets: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserDataSnapshot {
    pub playback_state: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tray_restore: Option<super::tray_cmd::lightweight::TrayRestore>,
    pub history: play_history::PlayHistory,
    pub lyric_offsets: BTreeMap<String, i64>,
    pub bili_video_skip_rules: Vec<bili_video_skip::BiliVideoSkipRule>,
    pub disliked_artists: Vec<merge::DislikeEntry>,
    pub migrated: LegacyMigrationState,
}

fn snapshot_from(database: &UserDatabase) -> AppResult<UserDataSnapshot> {
    database.read(|connection| {
        Ok(UserDataSnapshot {
            playback_state: playback_queue::load_from(connection)?,
            tray_restore: None,
            history: play_history::load_from(connection)?,
            lyric_offsets: lyric_offsets::load_from(connection)?,
            bili_video_skip_rules: bili_video_skip::load_from(connection)?,
            disliked_artists: load_disliked_artists(connection)?,
            migrated: LegacyMigrationState {
                playback_state: meta::is_flag_set(connection, playback_queue::LEGACY_IMPORT_KEY)?,
                history: meta::is_flag_set(connection, play_history::LEGACY_IMPORT_KEY)?,
                lyric_offsets: meta::is_flag_set(connection, lyric_offsets::LEGACY_IMPORT_KEY)?,
            },
        })
    })
}

fn load_disliked_artists(connection: &rusqlite::Connection) -> AppResult<Vec<merge::DislikeEntry>> {
    let metadata = storage::load_archive_metadata(connection)?;
    Ok(merge::disliked_artists(&metadata.extensions))
}

async fn blocking<T: Send + 'static>(
    operation: impl FnOnce(&'static UserDatabase) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tokio::task::spawn_blocking(move || operation(db::user_db()?))
        .await
        .map_err(|error| AppError::Other(error.to_string()))?
}

#[tauri::command]
pub async fn load_user_data_snapshot(state: State<'_, AppState>) -> AppResult<UserDataSnapshot> {
    let mut snapshot = blocking(snapshot_from).await?;
    snapshot.tray_restore = super::tray_cmd::lightweight::restore_state(&state).await;
    Ok(snapshot)
}

/// 导入旧版 localStorage 数据；没有旧数据的数据域同样写入迁移标记，
/// 之后残留或回滚产生的旧数据都不会再覆盖数据库
#[tauri::command]
pub async fn import_legacy_user_data(
    playback_state: Option<playback_queue::PlaybackStateInput>,
    history: Option<play_history::PlayHistory>,
    lyric_offsets: Option<BTreeMap<String, i64>>,
) -> AppResult<UserDataSnapshot> {
    blocking(move |database| {
        import_legacy(database, playback_state, history, lyric_offsets)?;
        snapshot_from(database)
    })
    .await
}

fn import_legacy(
    database: &UserDatabase,
    playback_state: Option<playback_queue::PlaybackStateInput>,
    history: Option<play_history::PlayHistory>,
    offsets: Option<BTreeMap<String, i64>>,
) -> AppResult<()> {
    database.write(|transaction| {
        let now = chrono::Utc::now().timestamp_millis();
        if !meta::is_flag_set(transaction, playback_queue::LEGACY_IMPORT_KEY)? {
            if let Some(state) = &playback_state {
                playback_queue::save_into(transaction, state)?;
            }
            meta::set_i64(transaction, playback_queue::LEGACY_IMPORT_KEY, now)?;
        }
        if !meta::is_flag_set(transaction, play_history::LEGACY_IMPORT_KEY)? {
            if let Some(history) = &history {
                play_history::replace(transaction, history)?;
            }
            meta::set_i64(transaction, play_history::LEGACY_IMPORT_KEY, now)?;
        }
        if !meta::is_flag_set(transaction, lyric_offsets::LEGACY_IMPORT_KEY)? {
            if let Some(offsets) = &offsets {
                lyric_offsets::replace(transaction, offsets)?;
            }
            meta::set_i64(transaction, lyric_offsets::LEGACY_IMPORT_KEY, now)?;
        }
        Ok(())
    })
}

#[tauri::command]
pub async fn save_playback_state(state: playback_queue::PlaybackStateInput) -> AppResult<()> {
    blocking(move |database| {
        database.write(|transaction| playback_queue::save_into(transaction, &state))
    })
    .await
}

#[tauri::command]
pub async fn record_play_history(
    track: Value,
    played_at: i64,
    resume_position_ms: Option<i64>,
) -> AppResult<()> {
    blocking(move |database| {
        database.write(|transaction| {
            play_history::record(transaction, &track, played_at, resume_position_ms).map(|_| ())
        })
    })
    .await
}

#[tauri::command]
pub async fn update_play_history_metadata(
    entries: Vec<play_history::HistoryEntry>,
) -> AppResult<()> {
    blocking(move |database| {
        database.write(|transaction| play_history::update_metadata(transaction, &entries))
    })
    .await
}

#[tauri::command]
pub async fn remove_play_history(identity_key: String, deleted_at: i64) -> AppResult<()> {
    blocking(move |database| {
        database.write(|transaction| {
            play_history::remove(transaction, &identity_key, deleted_at).map(|_| ())
        })
    })
    .await
}

#[tauri::command]
pub async fn clear_play_history(deleted_at: i64) -> AppResult<()> {
    blocking(move |database| {
        database.write(|transaction| play_history::clear(transaction, deleted_at).map(|_| ()))
    })
    .await
}

#[tauri::command]
pub async fn replace_play_history(history: play_history::PlayHistory) -> AppResult<()> {
    blocking(move |database| {
        database.write(|transaction| play_history::replace(transaction, &history))
    })
    .await
}

#[tauri::command]
pub async fn set_lyric_offset(track_key: String, offset_ms: i64) -> AppResult<()> {
    write_lyric_offsets(move |transaction| lyric_offsets::set(transaction, &track_key, offset_ms))
        .await
}

#[tauri::command]
pub async fn replace_lyric_offsets(
    app: AppHandle,
    offsets: BTreeMap<String, i64>,
) -> AppResult<()> {
    let playlists_changed = write_lyric_offsets(move |transaction| {
        playlist_member::rebase_lyric_offsets(transaction, &offsets)
    })
    .await?;
    if playlists_changed {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(())
}

/// 与同步共用写入版本：正在进行的同步是按旧值合并的，写回时不能盖掉这次调整
async fn write_lyric_offsets<T: Send + 'static>(
    write: impl FnOnce(&rusqlite::Transaction<'_>) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    blocking(move |database| {
        let _guard = neri_library::library::playlist::lock_io();
        let written = database.write(write)?;
        neri_library::library::playlist::mark_io_changed();
        Ok(written)
    })
    .await
}

#[tauri::command]
pub async fn get_bili_video_skip_rules() -> AppResult<Vec<bili_video_skip::BiliVideoSkipRule>> {
    blocking(|database| database.read(bili_video_skip::load_from)).await
}

#[tauri::command]
pub async fn get_bili_video_skip_targets(
    bvid: String,
    state: State<'_, AppState>,
) -> AppResult<Vec<bili_video_skip::BiliVideoSkipTargetOption>> {
    let bvid = bvid.trim();
    if bvid.is_empty() {
        return Ok(Vec::new());
    }
    let info = state.bilibili().get_video_info(bvid).await?;
    Ok(bili_video_skip::target_options(&info))
}

/// 查询当前分 P 的 BilibiliSponsorBlock 片段（对齐 Android）：第三方只收到 BV 号哈希前缀，
/// 不走 B 站客户端、不带账号 Cookie；查询失败时返回空列表
#[tauri::command]
pub async fn get_bili_sponsor_segments(
    bvid: String,
    cid: u64,
    duration_ms: Option<u64>,
    state: State<'_, AppState>,
) -> AppResult<Vec<BiliSponsorBlockSegment>> {
    let client = BiliSponsorBlockClient::new(state.transport("bilibili_sponsorblock"));
    let target = BiliSponsorBlockTarget {
        bvid,
        cid,
        duration_ms: duration_ms.unwrap_or(0),
    };
    Ok(client.load_auto_skip_segments(&target).await)
}

#[tauri::command]
pub async fn set_bili_video_skip_rule(
    app: AppHandle,
    bvid: String,
    cid: i64,
    intervals: Vec<bili_video_skip::BiliVideoSkipInterval>,
    duration_ms: Option<i64>,
) -> AppResult<Option<bili_video_skip::BiliVideoSkipRule>> {
    let (rule, changed) = blocking(move |database| {
        // 与同步共用写入版本，网络请求期间保存的区间不能被旧快照覆盖
        let _guard = neri_library::library::playlist::lock_io();
        let result = database.write(|transaction| {
            bili_video_skip::set(
                transaction,
                &bvid,
                cid,
                &intervals,
                duration_ms.unwrap_or(0),
                chrono::Utc::now().timestamp_millis(),
            )
        })?;
        if result.1 {
            neri_library::library::playlist::mark_io_changed();
        }
        Ok(result)
    })
    .await?;
    if changed {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(rule)
}

/// 心动模式「不喜欢」名单里的歌手，和 Android 共用同步归档里的同一份名单
#[tauri::command]
pub async fn get_disliked_artists() -> AppResult<Vec<merge::DislikeEntry>> {
    blocking(|database| database.read(load_disliked_artists)).await
}

/// 标记时只写 `keys` 的第一个；取消时把命中的键一起移除，旧键留着仍会拦下这位歌手的歌
#[tauri::command]
pub async fn set_artist_dislike(
    app: AppHandle,
    keys: Vec<String>,
    name: String,
    disliked: bool,
) -> AppResult<Vec<merge::DislikeEntry>> {
    edit_disliked_artists(app, move |extensions, now| {
        let changed = if disliked {
            let key = keys.first().map_or("", String::as_str);
            merge::mark_disliked_artist(extensions, key, &name, now)?
        } else {
            merge::unmark_disliked_artists(extensions, &keys, now)?
        };
        Ok((changed, merge::disliked_artists(extensions)))
    })
    .await
}

#[derive(Debug, Serialize)]
pub struct ArtistDislikeOutcome {
    pub entries: Vec<merge::DislikeEntry>,
    /// 次数刚用完、需要提示一次的歌手
    pub released: Vec<merge::DislikeEntry>,
}

/// 一批心动推荐进了队列后，给按次数屏蔽的歌手记一次跳过
#[tauri::command]
pub async fn record_artist_dislike_outcome(
    app: AppHandle,
    rejected: Vec<merge::DislikeEntry>,
    released: Vec<merge::DislikeEntry>,
) -> AppResult<ArtistDislikeOutcome> {
    edit_disliked_artists(app, move |extensions, now| {
        let (changed, released) =
            merge::record_disliked_artist_outcome(extensions, &rejected, &released, now)?;
        let entries = merge::disliked_artists(extensions);
        Ok((changed, ArtistDislikeOutcome { entries, released }))
    })
    .await
}

async fn edit_disliked_artists<T: Send + 'static>(
    app: AppHandle,
    edit: impl FnOnce(&mut Map<String, Value>, i64) -> AppResult<(bool, T)> + Send + 'static,
) -> AppResult<T> {
    let (changed, value) = blocking(move |database| {
        // 与同步共用写入版本，同步期间的标记不能被旧快照覆盖
        let _guard = neri_library::library::playlist::lock_io();
        let mut output = None;
        database.write(|transaction| {
            storage::update_archive_extensions(transaction, |extensions| {
                output = Some(edit(extensions, chrono::Utc::now().timestamp_millis())?);
                Ok(())
            })
        })?;
        let output =
            output.ok_or_else(|| AppError::Other("Dislike list edit did not run".into()))?;
        if output.0 {
            neri_library::library::playlist::mark_io_changed();
        }
        Ok(output)
    })
    .await?;
    if changed {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn snapshot_includes_bili_skip_rules_without_requiring_legacy_migration() {
        let database = UserDatabase::open_in_memory().unwrap();
        let rules = json!([{
            "bvid": "BV1test",
            "cid": 9,
            "intervals": [{"startMs": 1000, "endMs": 2500}],
            "modifiedAt": 10,
            "isDeleted": false
        }]);
        database
            .write(|transaction| {
                neri_library::sync::storage::update_archive_extensions(transaction, |extensions| {
                    extensions.insert("biliVideoSkipRules".into(), rules.clone());
                    Ok(())
                })
            })
            .unwrap();
        let snapshot = serde_json::to_value(snapshot_from(&database).unwrap()).unwrap();
        assert_eq!(snapshot["biliVideoSkipRules"], rules);
    }

    #[test]
    fn snapshot_lists_disliked_artists_from_the_synced_archive() {
        let database = UserDatabase::open_in_memory().unwrap();
        database
            .write(|transaction| {
                storage::update_archive_extensions(transaction, |extensions| {
                    extensions.insert(
                        "dislikeEntries".into(),
                        json!([
                            {"key": "netease-artist:7", "kind": "ARTIST", "permanent": true, "title": "Alpha"},
                            {"key": "netease:1", "kind": "SONG", "permanent": true}
                        ]),
                    );
                    Ok(())
                })
            })
            .unwrap();
        let snapshot = serde_json::to_value(snapshot_from(&database).unwrap()).unwrap();
        assert_eq!(snapshot["dislikedArtists"].as_array().unwrap().len(), 1);
        assert_eq!(snapshot["dislikedArtists"][0]["key"], "netease-artist:7");
        assert_eq!(snapshot["dislikedArtists"][0]["suppressCount"], Value::Null);
    }

    #[test]
    fn legacy_import_runs_once_per_domain_even_without_data() {
        let database = UserDatabase::open_in_memory().unwrap();
        let history: play_history::PlayHistory = serde_json::from_value(json!({
            "entries": [{"track": {"id": "netease:1", "title": "A"}, "playedAt": 5}],
            "deletions": []
        }))
        .unwrap();
        import_legacy(&database, None, Some(history), None).unwrap();
        let snapshot = snapshot_from(&database).unwrap();
        assert!(
            snapshot.migrated.playback_state
                && snapshot.migrated.history
                && snapshot.migrated.lyric_offsets
        );
        assert_eq!(snapshot.history.entries.len(), 1);

        let stale: play_history::PlayHistory =
            serde_json::from_value(json!({"entries": [], "deletions": []})).unwrap();
        import_legacy(
            &database,
            None,
            Some(stale),
            Some(BTreeMap::from([("qq:1".into(), 5)])),
        )
        .unwrap();
        let snapshot = snapshot_from(&database).unwrap();
        assert_eq!(
            snapshot.history.entries.len(),
            1,
            "stale legacy data must never overwrite the database"
        );
        assert!(snapshot.lyric_offsets.is_empty());
    }
}
