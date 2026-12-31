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

/// 旧版只存在本机的「不喜欢」歌曲已并入同步归档
const DISLIKED_SONGS_IMPORT_KEY: &str = "legacy_import.disliked_songs";
/// 上次并进来的那份名单，确认旧位置已经清掉之前一直留着
const IMPORTED_DISLIKES_KEY: &str = "legacy_import.disliked_songs_list";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyMigrationState {
    pub playback_state: bool,
    pub history: bool,
    pub lyric_offsets: bool,
    pub disliked_songs: bool,
    /// 还记着上次并进来的名单，旧位置已经清掉时要再调用一次导入
    pub disliked_songs_remembered: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserDataSnapshot {
    pub playback_state: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tray_restore: Option<super::tray_cmd::lightweight::TrayRestore>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub damaged_database: Option<String>,
    pub history: play_history::PlayHistory,
    pub lyric_offsets: BTreeMap<String, i64>,
    pub bili_video_skip_rules: Vec<bili_video_skip::BiliVideoSkipRule>,
    pub dislikes: Vec<merge::DislikeEntry>,
    pub migrated: LegacyMigrationState,
}

fn snapshot_from(database: &UserDatabase) -> AppResult<UserDataSnapshot> {
    database.read(|connection| {
        Ok(UserDataSnapshot {
            playback_state: playback_queue::load_from(connection)?,
            tray_restore: None,
            damaged_database: None,
            history: play_history::load_from(connection)?,
            lyric_offsets: lyric_offsets::load_from(connection)?,
            bili_video_skip_rules: bili_video_skip::load_from(connection)?,
            dislikes: load_dislikes(connection)?,
            migrated: LegacyMigrationState {
                playback_state: meta::is_flag_set(connection, playback_queue::LEGACY_IMPORT_KEY)?,
                history: meta::is_flag_set(connection, play_history::LEGACY_IMPORT_KEY)?,
                lyric_offsets: meta::is_flag_set(connection, lyric_offsets::LEGACY_IMPORT_KEY)?,
                disliked_songs: meta::is_flag_set(connection, DISLIKED_SONGS_IMPORT_KEY)?,
                disliked_songs_remembered: meta::get_document::<Vec<String>>(
                    connection,
                    IMPORTED_DISLIKES_KEY,
                )?
                .is_some(),
            },
        })
    })
}

fn load_dislikes(connection: &rusqlite::Connection) -> AppResult<Vec<merge::DislikeEntry>> {
    let metadata = storage::load_archive_metadata(connection)?;
    Ok(merge::dislikes(&metadata.extensions))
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
    snapshot.damaged_database = db::take_damaged_file();
    snapshot.tray_restore = super::tray_cmd::lightweight::restore_state(&state).await;
    Ok(snapshot)
}

/// 导入旧版 localStorage 数据；没有旧数据的数据域同样写入迁移标记，
/// 之后残留或回滚产生的旧数据都不会再覆盖数据库。
/// 「不喜欢」名单是并进来而不是覆盖，退回旧版期间新标的歌下次升级还能并进来
#[tauri::command]
pub async fn import_legacy_user_data(
    playback_state: Option<playback_queue::PlaybackStateInput>,
    history: Option<play_history::PlayHistory>,
    lyric_offsets: Option<BTreeMap<String, i64>>,
    disliked_songs: Option<Vec<String>>,
) -> AppResult<UserDataSnapshot> {
    blocking(move |database| {
        import_legacy(database, playback_state, history, lyric_offsets)?;
        import_dislikes_and_load(database, disliked_songs.as_deref())
    })
    .await
}

/// 名单没并进来时留在旧位置，下次启动再试。其余数据已经写进数据库，照常交给前端，
/// 否则这次新增的记录会写回旧位置，下次启动又被当成迁移过的清掉
fn import_dislikes_and_load(
    database: &UserDatabase,
    disliked_songs: Option<&[String]>,
) -> AppResult<UserDataSnapshot> {
    let imported = import_legacy_dislikes(database, disliked_songs);
    let mut snapshot = snapshot_from(database)?;
    if let Err(error) = imported {
        log::warn!(target: "sync", "disliked songs were not imported: {error}");
        snapshot.migrated.disliked_songs = false;
    }
    Ok(snapshot)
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

/// 并完就会清掉旧位置，所以之后又出现的名单是退回旧版时新标的。没来得及清掉的那份不能再并一次，
/// 否则这期间取消的标记会回来；旧版只在末尾追加，跟在它后面的才是新标的
fn import_legacy_dislikes(database: &UserDatabase, keys: Option<&[String]>) -> AppResult<()> {
    // 与同步共用写入版本，同步期间并进来的标记不能被旧快照覆盖
    let _guard = neri_library::library::playlist::lock_io();
    let changed = database.write(|transaction| {
        let now = chrono::Utc::now().timestamp_millis();
        let mut changed = false;
        if let Some(keys) = keys {
            let known: Option<Vec<String>> =
                meta::get_document(transaction, IMPORTED_DISLIKES_KEY)?;
            let marked = known
                .and_then(|known| keys.strip_prefix(known.as_slice()))
                .unwrap_or(keys);
            if !marked.is_empty() {
                storage::update_archive_extensions(transaction, |extensions| {
                    changed = merge::import_disliked_songs(extensions, marked, now)?;
                    Ok(())
                })?;
            }
            meta::set_document(transaction, IMPORTED_DISLIKES_KEY, keys)?;
        } else {
            meta::remove_document(transaction, IMPORTED_DISLIKES_KEY)?;
        }
        meta::set_i64(transaction, DISLIKED_SONGS_IMPORT_KEY, now)?;
        Ok(changed)
    })?;
    if changed {
        neri_library::library::playlist::mark_io_changed();
    }
    Ok(())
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
pub async fn rebase_lyric_offsets(
    app: AppHandle,
    changes: BTreeMap<String, lyric_offsets::OffsetChange>,
) -> AppResult<()> {
    let playlists_changed = write_lyric_offsets(move |transaction| {
        playlist_member::rebase_lyric_offsets(transaction, &changes)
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

/// 「不喜欢」名单，和 Android 共用同步归档里的同一份
#[tauri::command]
pub async fn get_dislikes() -> AppResult<Vec<merge::DislikeEntry>> {
    blocking(|database| database.read(load_dislikes)).await
}

/// `key` 是曲目 id，歌名和歌手给手机上的名单页显示
#[tauri::command]
pub async fn set_song_dislike(
    app: AppHandle,
    key: String,
    title: String,
    artist: String,
    disliked: bool,
) -> AppResult<Vec<merge::DislikeEntry>> {
    edit_dislikes(app, move |extensions, now| {
        let changed = if disliked {
            merge::mark_disliked_song(extensions, &key, &title, &artist, now)?
        } else {
            merge::unmark_disliked_songs(extensions, &[key], now)?
        };
        Ok((changed, merge::dislikes(extensions)))
    })
    .await
}

/// 标记时只写 `keys` 的第一个；取消时把命中的键一起移除，旧键留着仍会拦下这位歌手的歌
#[tauri::command]
pub async fn set_artist_dislike(
    app: AppHandle,
    keys: Vec<String>,
    name: String,
    disliked: bool,
) -> AppResult<Vec<merge::DislikeEntry>> {
    edit_dislikes(app, move |extensions, now| {
        let changed = if disliked {
            let key = keys.first().map_or("", String::as_str);
            merge::mark_disliked_artist(extensions, key, &name, now)?
        } else {
            merge::unmark_disliked_artists(extensions, &keys, now)?
        };
        Ok((changed, merge::dislikes(extensions)))
    })
    .await
}

#[derive(Debug, Serialize)]
pub struct DislikeOutcome {
    pub entries: Vec<merge::DislikeEntry>,
    /// 次数刚用完、需要提示一次的条目
    pub released: Vec<merge::DislikeEntry>,
}

/// 名单拦下一批歌、换成别的歌以后，给按次数屏蔽的条目记一次跳过
#[tauri::command]
pub async fn record_dislike_outcome(
    app: AppHandle,
    rejected: Vec<merge::DislikeEntry>,
    released: Vec<merge::DislikeEntry>,
) -> AppResult<DislikeOutcome> {
    edit_dislikes(app, move |extensions, now| {
        let (changed, released) =
            merge::record_dislike_outcome(extensions, &rejected, &released, now)?;
        let entries = merge::dislikes(extensions);
        Ok((changed, DislikeOutcome { entries, released }))
    })
    .await
}

async fn edit_dislikes<T: Send + 'static>(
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
    fn snapshot_lists_disliked_songs_and_artists_from_the_synced_archive() {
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
        assert_eq!(snapshot["dislikes"].as_array().unwrap().len(), 2);
        assert_eq!(snapshot["dislikes"][0]["key"], "netease-artist:7");
        assert_eq!(snapshot["dislikes"][0]["suppressCount"], Value::Null);
        assert_eq!(snapshot["dislikes"][1]["key"], "netease:1");
    }

    fn listed_songs(database: &UserDatabase) -> Vec<String> {
        let snapshot = serde_json::to_value(snapshot_from(database).unwrap()).unwrap();
        let entries = snapshot["dislikes"].as_array().unwrap();
        entries
            .iter()
            .map(|entry| entry["key"].as_str().unwrap().to_string())
            .collect()
    }

    /// 旧版写在 `neri:heartbeat-disliked` 里的样子，从旧到新
    fn old_list(raw: &str) -> Vec<String> {
        serde_json::from_str(raw).unwrap()
    }

    fn unmark(database: &UserDatabase, key: &str) {
        database
            .write(|transaction| {
                storage::update_archive_extensions(transaction, |extensions| {
                    let now = chrono::Utc::now().timestamp_millis();
                    merge::unmark_disliked_songs(extensions, &[key.into()], now).map(|_| ())
                })
            })
            .unwrap();
    }

    #[test]
    fn the_old_local_song_list_moves_into_the_archive_exactly_once() {
        let database = UserDatabase::open_in_memory().unwrap();
        let old = old_list(r#"["netease:2","netease:1"]"#);
        assert!(!snapshot_from(&database).unwrap().migrated.disliked_songs);
        let loaded = import_dislikes_and_load(&database, Some(&old)).unwrap();
        assert!(loaded.migrated.disliked_songs && loaded.migrated.disliked_songs_remembered);
        assert_eq!(listed_songs(&database), old);

        // 取消以后，没来得及清掉的旧名单不能让它回来；跟在后面的是退回旧版时新标的
        unmark(&database, "netease:2");
        import_dislikes_and_load(&database, Some(&old)).unwrap();
        assert_eq!(listed_songs(&database), ["netease:1"]);
        let longer = old_list(r#"["netease:2","netease:1","netease:3"]"#);
        import_dislikes_and_load(&database, Some(&longer)).unwrap();
        assert_eq!(listed_songs(&database), ["netease:1", "netease:3"]);
    }

    /// 回归：升级后又退回旧版，那段时间标的歌在下次升级时没有并进来，旧位置却照样清掉
    #[test]
    fn marks_made_after_going_back_to_the_old_version_are_imported_too() {
        let database = UserDatabase::open_in_memory().unwrap();
        let first = old_list(r#"["netease:1","netease:2"]"#);
        import_dislikes_and_load(&database, Some(&first)).unwrap();
        unmark(&database, "netease:1");
        unmark(&database, "netease:2");
        // 下次启动时旧位置已经空了
        let loaded = import_dislikes_and_load(&database, None).unwrap();
        assert!(loaded.migrated.disliked_songs && !loaded.migrated.disliked_songs_remembered);
        assert!(listed_songs(&database).is_empty());

        let again = old_list(r#"["netease:1","netease:9"]"#);
        import_dislikes_and_load(&database, Some(&again)).unwrap();
        assert_eq!(listed_songs(&database), ["netease:1", "netease:9"]);
    }

    /// 回归：名单没写进去时整份快照都不给前端，这次新增的播放历史写回了旧位置，下次启动被清掉
    #[test]
    fn a_failed_list_import_does_not_hold_back_the_other_data() {
        let database = UserDatabase::open_in_memory().unwrap();
        let history: play_history::PlayHistory = serde_json::from_value(json!({
            "entries": [{"track": {"id": "netease:1", "title": "A"}, "playedAt": 5}],
            "deletions": []
        }))
        .unwrap();
        import_legacy(&database, None, Some(history), None).unwrap();
        let run = |sql: &str| {
            database
                .write(|transaction| Ok(transaction.execute_batch(sql)?))
                .unwrap()
        };
        run("CREATE TRIGGER broken BEFORE INSERT ON sync_metadata
             WHEN NEW.key LIKE '%disliked%' BEGIN SELECT RAISE(ABORT, 'disk error'); END");
        let old = old_list(r#"["netease:1"]"#);
        let loaded = import_dislikes_and_load(&database, Some(&old)).unwrap();
        assert_eq!(loaded.history.entries.len(), 1);
        assert!(loaded.migrated.history && !loaded.migrated.disliked_songs);
        assert!(listed_songs(&database).is_empty());

        run("DROP TRIGGER broken");
        let loaded = import_dislikes_and_load(&database, Some(&old)).unwrap();
        assert!(loaded.migrated.disliked_songs);
        assert_eq!(listed_songs(&database), old);
    }

    #[test]
    fn an_unreadable_list_keeps_the_old_marks_for_the_next_start() {
        let database = UserDatabase::open_in_memory().unwrap();
        let set_entries = |entries: Value| {
            database
                .write(|transaction| {
                    storage::update_archive_extensions(transaction, |extensions| {
                        extensions.insert("dislikeEntries".into(), entries);
                        Ok(())
                    })
                })
                .unwrap();
        };
        set_entries(json!([{"key": "netease:5", "kind": "SONG", "suppressCount": "many"}]));
        let old = old_list(r#"["netease:1"]"#);
        let loaded = import_dislikes_and_load(&database, Some(&old)).unwrap();
        assert!(!loaded.migrated.disliked_songs);
        set_entries(json!([]));
        import_dislikes_and_load(&database, Some(&old)).unwrap();
        assert_eq!(listed_songs(&database), old);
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
