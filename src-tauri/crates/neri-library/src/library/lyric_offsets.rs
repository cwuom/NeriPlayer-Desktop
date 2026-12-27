// 逐曲歌词偏移（用户 delta）：SQLite 持久化
//
// 只保存手动调整过的曲目；有效偏移 = 来源默认偏移 + delta。
// 恢复默认后记成 0：播放队列和播放历史里还有带着旧偏移的副本，要靠这条记录压过它们
use std::collections::{BTreeMap, HashMap};

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use neri_common::error::AppResult;
use neri_model::TrackInfo;

pub const LEGACY_IMPORT_KEY: &str = "legacy_import.lyric_offsets";

pub fn load_from(connection: &Connection) -> AppResult<BTreeMap<String, i64>> {
    Ok(connection
        .prepare("SELECT track_key, offset_ms FROM lyric_offset")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?)
}

pub fn set(transaction: &Transaction<'_>, track_key: &str, offset_ms: i64) -> AppResult<()> {
    if track_key.is_empty() {
        return Ok(());
    }
    if offset_ms == 0 {
        // 没调过的歌不用记
        transaction.execute(
            "UPDATE lyric_offset SET offset_ms = 0, updated_at = ?2 WHERE track_key = ?1",
            params![track_key, chrono::Utc::now().timestamp_millis()],
        )?;
        return Ok(());
    }
    record(transaction, track_key, offset_ms)
}

fn record(transaction: &Transaction<'_>, track_key: &str, offset_ms: i64) -> AppResult<()> {
    transaction.execute(
        "INSERT INTO lyric_offset (track_key, offset_ms, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(track_key) DO UPDATE SET offset_ms = excluded.offset_ms, updated_at = excluded.updated_at",
        params![track_key, offset_ms, chrono::Utc::now().timestamp_millis()],
    )?;
    Ok(())
}

/// 默认偏移变化后整体 rebase 时使用；0 是恢复过默认，也要留着
pub fn replace(transaction: &Transaction<'_>, offsets: &BTreeMap<String, i64>) -> AppResult<()> {
    transaction.execute("DELETE FROM lyric_offset", [])?;
    for (key, offset) in offsets.iter().filter(|(key, _)| !key.is_empty()) {
        record(transaction, key, *offset)?;
    }
    Ok(())
}

/// 同步写回时用合并后歌单里的逐曲偏移校正本地记录，有改动时返回新的完整映射
///
/// `synced` 是每首曲目在各歌单副本里的偏移，见 `manager::synced_lyric_offsets`；
/// 还有副本保留本地值说明本机的修改在那里胜出，保持不动
pub fn reconcile_with_synced(
    transaction: &Transaction<'_>,
    synced: &HashMap<String, Vec<i64>>,
) -> AppResult<Option<BTreeMap<String, i64>>> {
    let mut changed = false;
    let own = load_from(transaction)?;
    for (key, values) in synced {
        let Some(&adopted) = values.first() else {
            continue;
        };
        // 没有本地记录时用的就是歌单里的值，只有恢复默认要记下来
        let settled = own
            .get(key)
            .map_or(adopted != 0, |offset| values.contains(offset));
        if !settled {
            record(transaction, key, adopted)?;
            changed = true;
        }
    }
    if changed {
        Ok(Some(load_from(transaction)?))
    } else {
        Ok(None)
    }
}

/// 界面送来的歌可能是恢复默认之前留下的副本，加进歌单或编辑时不能把旧偏移带回去。
/// 要在持有歌单锁时调用，否则同步可能刚好在检查之后写回
pub fn forget_reset(tracks: &mut [TrackInfo]) -> AppResult<()> {
    crate::db::user_db()?.read(|connection| forget_reset_in(connection, tracks))
}

fn forget_reset_in(connection: &Connection, tracks: &mut [TrackInfo]) -> AppResult<()> {
    let mut statement =
        connection.prepare("SELECT offset_ms FROM lyric_offset WHERE track_key = ?1")?;
    for track in tracks {
        let Some(song) = track.sync_payload.as_mut() else {
            continue;
        };
        let recorded: Option<i64> = statement
            .query_row([&track.id], |row| row.get(0))
            .optional()?;
        if recorded == Some(0) {
            song.user_lyric_offset_ms = 0;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::UserDatabase;
    use neri_model::sync::models::SyncSong;
    use neri_model::TrackSource;

    #[test]
    fn only_adjusted_songs_are_recorded_and_a_reset_stays_on_record() {
        let database = UserDatabase::open_in_memory().unwrap();
        database
            .write(|transaction| {
                set(transaction, "netease:1", 300)?;
                set(transaction, "netease:2", -50)?;
                set(transaction, "netease:2", 0)?;
                set(transaction, "netease:3", 0)?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            database.read(load_from).unwrap(),
            BTreeMap::from([("netease:1".to_string(), 300), ("netease:2".to_string(), 0)])
        );
        database
            .write(|transaction| {
                replace(
                    transaction,
                    &BTreeMap::from([("qq:1".into(), 10), ("qq:2".into(), 0)]),
                )
            })
            .unwrap();
        assert_eq!(
            database.read(load_from).unwrap(),
            BTreeMap::from([("qq:1".to_string(), 10), ("qq:2".to_string(), 0)])
        );
    }

    #[test]
    fn synced_offsets_replace_stale_local_values_only_when_another_device_won() {
        let database = UserDatabase::open_in_memory().unwrap();
        database
            .write(|transaction| {
                set(transaction, "netease:changed", 300)?;
                set(transaction, "netease:kept", 300)?;
                set(transaction, "netease:not-synced", 300)?;
                Ok(())
            })
            .unwrap();
        let synced = HashMap::from([
            ("netease:changed".to_string(), vec![-200]),
            ("netease:kept".to_string(), vec![-200, 300]),
            ("netease:only-remote".to_string(), vec![500]),
        ]);
        let reconciled = database
            .write(|transaction| reconcile_with_synced(transaction, &synced))
            .unwrap();
        let expected = BTreeMap::from([
            ("netease:changed".to_string(), -200),
            ("netease:kept".to_string(), 300),
            ("netease:not-synced".to_string(), 300),
        ]);
        assert_eq!(reconciled, Some(expected.clone()));
        assert_eq!(database.read(load_from).unwrap(), expected);
        assert_eq!(
            database
                .write(|transaction| reconcile_with_synced(transaction, &synced))
                .unwrap(),
            None
        );
    }

    #[test]
    fn a_reset_elsewhere_is_recorded_until_a_new_offset_arrives() {
        let database = UserDatabase::open_in_memory().unwrap();
        let reconcile = |values: &[(&str, i64)]| {
            let synced = values
                .iter()
                .map(|(key, offset)| (key.to_string(), vec![*offset]))
                .collect();
            database
                .write(|transaction| reconcile_with_synced(transaction, &synced))
                .unwrap()
        };
        database
            .write(|transaction| set(transaction, "netease:1", 500))
            .unwrap();
        // 第二首在本机没有单独的记录，播放队列里的副本也还是旧的
        let reset = BTreeMap::from([("netease:1".to_string(), 0), ("netease:2".to_string(), 0)]);
        assert_eq!(
            reconcile(&[("netease:1", 0), ("netease:2", 0)]),
            Some(reset)
        );
        assert_eq!(reconcile(&[("netease:1", 0)]), None);

        let mut stale = ["netease:1", "netease:3"].map(|id| TrackInfo {
            id: id.into(),
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            duration_ms: 0,
            source: TrackSource::Netease,
            url: String::new(),
            cover_url: None,
            added_at: 0,
            sync_payload: Some(SyncSong {
                user_lyric_offset_ms: 500,
                ..Default::default()
            }),
            playlist_key: None,
        });
        database
            .read(|connection| forget_reset_in(connection, &mut stale))
            .unwrap();
        let kept = stale.map(|track| track.sync_payload.unwrap().user_lyric_offset_ms);
        assert_eq!(kept, [0, 500]);

        let adjusted = reconcile(&[("netease:1", -200), ("netease:2", 0)]).unwrap();
        assert_eq!(adjusted["netease:1"], -200);
    }
}
