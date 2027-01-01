//! 歌单 JSON 导入导出（兼容 Android BackupData）

use super::*;
use std::collections::{BTreeSet, HashSet};

/// 导出播放列表为 JSON（Android BackupData 兼容格式）
#[tauri::command]
pub async fn export_playlists(app: AppHandle) -> AppResult<Value> {
    use neri_library::library::playlist::PlaylistStore;
    let store = PlaylistStore::load()?;

    // 转换为 SyncPlaylist 格式（Android 兼容）
    let sync_playlists: Vec<neri_model::sync::models::SyncPlaylist> = store
        .playlists
        .iter()
        .map(|pl| neri_model::sync::models::SyncPlaylist {
            id: pl.id.to_string(),
            name: pl.name.clone(),
            songs: neri_library::sync::manager::tracks_to_sync_songs_pub(&pl.tracks),
            created_at: pl.modified_at as i64,
            modified_at: pl.modified_at as i64,
            is_deleted: false,
            song_order_version: 1,
        })
        .collect();

    let backup_data = serde_json::json!({
        "version": "2.0",
        "timestamp": chrono::Utc::now().timestamp_millis(),
        "exportDate": chrono::Utc::now().format("%Y-%m-%d_%H-%M-%S").to_string(),
        "playlists": sync_playlists,
    });

    let json_data = serde_json::to_string_pretty(&backup_data)
        .map_err(|e| AppError::Other(format!("Serialize failed: {}", e)))?;

    let Some(path) = pick_file_path(&app, Some("neriplayer-playlists.json".into())).await? else {
        return Ok(dialog_cancelled());
    };
    neri_common::fsutil::atomic_write(&path, &json_data)
        .map_err(|e| AppError::Other(format!("Write failed: {}", e)))?;
    Ok(serde_json::json!({ "success": true, "count": store.playlists.len() }))
}

/// 弹出文件对话框，且不占住 async 运行时
///
/// `blocking_save_file` / `blocking_pick_file` 会一直阻塞到用户选完，
/// 可能是几分钟。直接在 `#[tauri::command] async fn` 里调用等于霸占一个
/// tokio worker，插件文档也明确警告这么用会死锁。挪到阻塞线程池里执行。
///
/// 返回的 `FilePath` 可能是 `Url`（`file://`、Android `content://`），
/// `as_path()` 对它返回 `None`——之前那里直接 unwrap，用户从虚拟位置选文件
/// 就会 panic。`into_path()` 能把 `file://` 正确还原成路径。
pub(super) async fn pick_file_path(
    app: &AppHandle,
    save_as: Option<String>,
) -> AppResult<Option<std::path::PathBuf>> {
    use tauri_plugin_dialog::DialogExt;

    let dialog = app.dialog().clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        let builder = dialog.file().add_filter("JSON", &["json"]);
        match save_as {
            Some(name) => builder.set_file_name(name).blocking_save_file(),
            None => builder.blocking_pick_file(),
        }
    })
    .await
    .map_err(|error| AppError::Other(format!("File dialog failed: {error}")))?;

    let Some(picked) = picked else {
        return Ok(None);
    };
    picked
        .into_path()
        .map(Some)
        .map_err(|error| AppError::Other(format!("Unsupported file location: {error}")))
}

/// 取消选择时统一的返回体，避免各处自己拼 JSON 拼歪
pub(super) fn dialog_cancelled() -> Value {
    serde_json::json!({ "success": false, "reason": "cancelled" })
}

/// 合并导入歌单到本地快照（修复 SY-1）
///
/// 旧实现把导入的歌单当作全量集合直接回写，而回写会以
/// merged.playlists 全量替换 store.playlists、以 merged.favorite_playlists 覆盖
/// favorites 文件、以 merged.playlist_song_deletions 覆盖删除墓碑——传入的
/// SyncData 除 playlists 外全为空，于是本地独有歌单 / 收藏 / 删除墓碑被一并清空。
///
/// 正确语义：以本地完整快照为基底，导入项按身份（sync id / 名称）覆盖匹配项，
/// 本地独有歌单必须保留；导入不传播删除墓碑，避免误删本地歌单。
fn import_sync_playlists(
    app: &AppHandle,
    imported: Vec<neri_model::sync::models::SyncPlaylist>,
) -> AppResult<()> {
    let state = crate::sync_state::TauriSyncState(app);
    neri_library::sync::manager::update_synced_playlists(&state, |data| {
        let before = members(&data.playlists);
        let now = chrono::Utc::now().timestamp_millis();
        let replaced = merge_imported_playlists(&mut data.playlists, imported, now);
        renew_deleted_memberships(data, &before, |count| {
            neri_library::sync::manager::next_sync_causal_tokens_pub(&state, count)
        })?;
        Ok(replaced)
    })
}

type Member = (String, String);

/// 每个歌单里有哪些歌
pub(super) fn members(playlists: &[neri_model::sync::models::SyncPlaylist]) -> HashSet<Member> {
    playlists
        .iter()
        .filter(|playlist| !playlist.is_deleted)
        .flat_map(|playlist| {
            let songs = playlist.songs.iter();
            songs.map(|song| (playlist.id.clone(), song.identity().stable_key()))
        })
        .collect()
}

/// 备份里的歌后来删过：删除记录还在，照原来的标识写回，下次同步又会被它删掉。
/// 用户要的是恢复，当成重新加了一次。导入 `before` 时本机没有的歌也算：删除记录可能还在云端没同步过来。
/// 备份里的标识也留着，云端那次加入可能还有效，以后删掉这首歌时要一起收回
pub(super) fn renew_deleted_memberships(
    data: &mut neri_model::sync::models::SyncData,
    before: &HashSet<Member>,
    allocate: impl FnOnce(usize) -> AppResult<Vec<neri_model::sync::models::SyncCausalToken>>,
) -> AppResult<()> {
    let deletions = &data.playlist_song_deletions;
    let mut deleted = Vec::new();
    for (at, playlist) in data.playlists.iter().enumerate() {
        if !playlist.is_deleted {
            let songs = neri_library::sync::merge::deleted_members(
                &playlist.id,
                &playlist.songs,
                deletions,
            );
            let restored = playlist.songs.iter().enumerate().filter(|(_, song)| {
                !before.contains(&(playlist.id.clone(), song.identity().stable_key()))
            });
            let songs: BTreeSet<usize> = songs
                .into_iter()
                .chain(restored.map(|(index, _)| index))
                .collect();
            deleted.extend(songs.into_iter().map(|song| (at, song)));
        }
    }
    let removed: Vec<_> = data
        .playlist_song_deletions
        .iter()
        .flat_map(|deletion| deletion.removed_membership_tokens.iter().cloned())
        .collect();
    for ((playlist, song), token) in deleted.iter().zip(allocate(deleted.len())?) {
        let tokens = &mut data.playlists[*playlist].songs[*song].sync_membership_tokens;
        tokens.retain(|old| !removed.contains(old));
        tokens.push(token);
        *tokens = neri_model::sync::models::normalize_sync_causal_tokens(tokens);
    }
    Ok(())
}

/// id 对得上的先归位，剩下的才按名字找还没被本次导入占用的歌单；
/// 否则备份里两个同名歌单会先后覆盖同一项，只剩最后一个。
/// 系统歌单只按 id 对应：旧备份里的其他负数 id 先换成固定 id，用户自建的同名歌单仍是普通歌单。
/// 按名字取代的歌单用备份里的 id（沿用本地 id 会撞上云端那个 id 的删除记录，下次同步又被删掉），
/// 返回它们各自取代了哪个本地 id。版本写成 `now`（对齐 Android）：云端可能删过这个歌单，而这台设备还不知道
pub(super) fn merge_imported_playlists(
    playlists: &mut Vec<neri_model::sync::models::SyncPlaylist>,
    imported: Vec<neri_model::sync::models::SyncPlaylist>,
    now: i64,
) -> std::collections::HashMap<String, String> {
    let mut replaced = std::collections::HashMap::new();
    let known_ids: std::collections::HashSet<String> = playlists
        .iter()
        .filter(|playlist| !playlist.is_deleted)
        .map(|playlist| playlist.id.clone())
        .collect();
    let (same_id, others): (Vec<_>, Vec<_>) = imported
        .into_iter()
        .filter(|playlist| !playlist.is_deleted)
        .map(|mut playlist| {
            if let Ok(id) = playlist.id.parse::<i64>() {
                playlist.id = neri_library::sync::manager::sync_playlist_id(id, &playlist.name);
            }
            playlist
        })
        .partition(|playlist| known_ids.contains(&playlist.id));
    let is_system = |playlist: &neri_model::sync::models::SyncPlaylist| {
        let id = playlist.id.parse::<i64>();
        id.is_ok_and(|id| neri_library::sync::manager::is_system_playlist(id, &playlist.name))
    };
    let mut claimed = std::collections::HashSet::new();
    for mut playlist in same_id.into_iter().chain(others) {
        let position = |matches: &dyn Fn(usize) -> bool| {
            (0..playlists.len()).find(|&index| !playlists[index].is_deleted && matches(index))
        };
        let index = position(&|index| playlists[index].id == playlist.id).or_else(|| {
            position(&|index| {
                let local = &playlists[index];
                !claimed.contains(&index)
                    && local.name == playlist.name
                    && !is_system(local)
                    && !is_system(&playlist)
            })
        });
        // 备份比较旧时也不能比本机见过的版本或删除记录旧，否则下次同步又会退回去
        let seen = playlists
            .iter()
            .enumerate()
            .filter(|(at, seen)| Some(*at) == index || seen.id == playlist.id)
            .map(|(_, seen)| seen.modified_at.saturating_add(1))
            .max();
        playlist.modified_at = playlist.modified_at.max(now).max(seen.unwrap_or_default());
        match index {
            Some(index) => {
                claimed.insert(index);
                if playlists[index].id == playlist.id {
                    inherit_memberships(&mut playlist, &playlists[index]);
                } else {
                    replaced.insert(playlist.id.clone(), playlists[index].id.clone());
                }
                playlists[index] = playlist;
            }
            None => {
                claimed.insert(playlists.len());
                playlists.push(playlist);
            }
        }
    }
    replaced
}

/// 旧备份没有成员令牌，或者只有备份那时的。同一个歌单里还是那首歌就并上现在的，
/// 否则导入后删掉它，删除记录对不上云端那次加入，下次同步又会回来
fn inherit_memberships(
    imported: &mut neri_model::sync::models::SyncPlaylist,
    known: &neri_model::sync::models::SyncPlaylist,
) {
    let mut tokens = std::collections::HashMap::<String, Vec<_>>::new();
    for song in &known.songs {
        tokens
            .entry(song.identity().stable_key())
            .or_default()
            .extend_from_slice(&song.sync_membership_tokens);
    }
    for song in &mut imported.songs {
        if let Some(known) = tokens.get(&song.identity().stable_key()) {
            song.sync_membership_tokens.extend_from_slice(known);
            song.sync_membership_tokens = neri_model::sync::models::normalize_sync_causal_tokens(
                &song.sync_membership_tokens,
            );
        }
    }
}

/// 合并桌面格式导出的歌单：同名歌单保留本地版本，新歌单 ID 与本地冲突时换发新 ID
pub(super) fn merge_desktop_playlists(
    store: &mut neri_library::library::playlist::PlaylistStore,
    imported: Vec<neri_library::library::playlist::Playlist>,
    now: u64,
) -> bool {
    let mut changed = false;
    for mut playlist in imported {
        if store
            .playlists
            .iter()
            .any(|existing| existing.name == playlist.name)
        {
            continue;
        }
        if store
            .playlists
            .iter()
            .any(|existing| existing.id == playlist.id)
        {
            playlist.id = store.allocate_id();
        }
        playlist.modified_at = playlist.modified_at.max(now);
        store.restore(playlist);
        changed = true;
    }
    if changed {
        store.fix_next_id();
    }
    changed
}

/// 导入播放列表 JSON（兼容 Android BackupData 和 Desktop 两种格式）
#[tauri::command]
pub async fn import_playlists(app: AppHandle) -> AppResult<Value> {
    use neri_library::library::playlist::{Playlist, PlaylistStore};
    use neri_model::sync::models::SyncPlaylist;
    let Some(path) = pick_file_path(&app, None).await? else {
        return Ok(dialog_cancelled());
    };
    {
        let data = std::fs::read_to_string(&path)
            .map_err(|e| AppError::Other(format!("Read failed: {}", e)))?;

        let parsed: serde_json::Value = serde_json::from_str(&data)
            .map_err(|e| AppError::Other(format!("Parse failed: {}", e)))?;

        // 检测格式：Android BackupData 有 "playlists" 顶层数组（每项有 "songs"）
        //           Desktop 格式是直接的 Playlist 数组（每项有 "tracks"）
        let count;

        if parsed.is_object() && parsed.get("playlists").is_some() {
            // Android BackupData 格式：{ version, playlists: [SyncPlaylist] }
            let sync_playlists: Vec<SyncPlaylist> =
                serde_json::from_value(parsed["playlists"].clone())
                    .map_err(|e| AppError::Other(format!("Parse sync playlists: {}", e)))?;
            count = sync_playlists.len();

            // 并入本地快照后回写：保留本地独有歌单 / 收藏 / 删除墓碑（修复 SY-1）
            import_sync_playlists(&app, sync_playlists)?;
        } else if parsed.is_array() {
            // 尝试 Desktop 格式
            if let Ok(imported) = serde_json::from_value::<Vec<Playlist>>(parsed.clone()) {
                count = imported.len();
                PlaylistStore::update(|store| {
                    let changed = merge_desktop_playlists(
                        store,
                        imported,
                        chrono::Utc::now().timestamp_millis().unsigned_abs(),
                    );
                    Ok(((), changed))
                })?;
                // 恢复的歌单以前可能删过几首
                import_sync_playlists(&app, Vec::new())?;
            } else {
                // 可能是 SyncPlaylist 数组（无外层包装）
                let sync_playlists: Vec<SyncPlaylist> = serde_json::from_value(parsed)
                    .map_err(|e| AppError::Other(format!("Parse playlists array: {}", e)))?;
                count = sync_playlists.len();
                // 并入本地快照后回写（修复 SY-1）
                import_sync_playlists(&app, sync_playlists)?;
            }
        } else {
            return Err(AppError::Other("Unrecognized playlist format".into()));
        }

        let _ = app.emit("playlists-changed", ());
        Ok(serde_json::json!({ "success": true, "imported": count }))
    }
}
