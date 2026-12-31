// 逐曲歌词偏移（用户 delta）：SQLite 持久化
//
// 只保存在本机调整过或恢复过默认的曲目；有效偏移 = 来源默认偏移 + delta。
// 恢复默认后记成 0：播放队列和播放历史里还有带着旧偏移的副本，要靠这条记录压过它们
use std::collections::{BTreeMap, HashMap};

use rusqlite::{params, Connection, Transaction};
use serde::Deserialize;

use crate::sync::manager::video_part;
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
    record(transaction, track_key, offset_ms)?;
    drop_video_record(transaction, track_key)
}

/// 偏移记在哪个键下，必须与前端 `lyricUserOffsetStorageKey` 一致。
/// 同步回来的 B 站分 P 共用整个视频的 id，知道是哪一集时补上 cid
pub fn track_key(track: &TrackInfo) -> String {
    let video = track.id.strip_prefix("bilibili:");
    match (video, video_part(track)) {
        (Some(video), Some(cid)) => {
            let video = video.split(':').next().unwrap_or(video);
            format!("bilibili:{video}:{cid}")
        }
        _ => track.id.clone(),
    }
}

/// 分 P 的键对应的整个视频的键；旧版几个分 P 共用它
fn whole_video_key(track_key: &str) -> Option<&str> {
    let (video, _) = track_key.strip_prefix("bilibili:")?.split_once(':')?;
    Some(&track_key[.."bilibili:".len() + video.len()])
}

/// 这首歌的偏移。旧版记在整个视频名下的，没有别的分 P 的记录时才算这一集的
pub(super) fn recorded(offsets: &BTreeMap<String, i64>, track_key: &str) -> Option<i64> {
    if let Some(offset) = offsets.get(track_key) {
        return Some(*offset);
    }
    let video = whole_video_key(track_key)?;
    let parts = format!("{video}:");
    let has_other_parts = offsets.keys().any(|key| key.starts_with(&parts));
    offsets.get(video).filter(|_| !has_other_parts).copied()
}

/// 分 P 有了自己的记录，整个视频名下的那一条由它接手；还有别的分 P 时说不准是谁的，留着
fn drop_video_record(transaction: &Transaction<'_>, track_key: &str) -> AppResult<()> {
    if let Some(video) = whole_video_key(track_key) {
        transaction.execute(
            "DELETE FROM lyric_offset WHERE track_key = ?1 AND NOT EXISTS (
                 SELECT 1 FROM lyric_offset
                 WHERE track_key <> ?2 AND substr(track_key, 1, length(?1) + 1) = ?1 || ':')",
            [video, track_key],
        )?;
    }
    Ok(())
}

fn record(transaction: &Transaction<'_>, track_key: &str, offset_ms: i64) -> AppResult<()> {
    transaction.execute(
        "INSERT INTO lyric_offset (track_key, offset_ms, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(track_key) DO UPDATE SET offset_ms = excluded.offset_ms, updated_at = excluded.updated_at",
        params![track_key, offset_ms, chrono::Utc::now().timestamp_millis()],
    )?;
    Ok(())
}

/// 默认偏移变化后一首歌的换算，`to` 是按 `from` 算出来的。
/// 用户手动调的值上次没存上时没有 `from`，不管现有的记录是多少都要写
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct OffsetChange {
    pub from: Option<i64>,
    pub to: i64,
}

/// 写入换算过的几首。记录已经不是 `from` 的，是同步刚换过而界面还不知道，不能盖掉
pub(super) fn rebase(
    transaction: &Transaction<'_>,
    stored: &BTreeMap<String, i64>,
    changes: &BTreeMap<String, OffsetChange>,
) -> AppResult<()> {
    for (key, change) in changes {
        if change.from.is_none() || stored.get(key).copied() == change.from {
            record(transaction, key, change.to)?;
        }
    }
    Ok(())
}

/// 导入旧版的记录；0 是恢复过默认，也要留着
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
        let settled = recorded(&own, key).map_or(adopted != 0, |offset| values.contains(&offset));
        if !settled {
            set(transaction, key, adopted)?;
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
    let offsets = load_from(connection)?;
    for track in tracks {
        let key = track_key(track);
        if let Some(song) = track.sync_payload.as_mut() {
            if recorded(&offsets, &key) == Some(0) {
                song.user_lyric_offset_ms = 0;
            }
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

    /// 手动调的值上次没存上，界面不知道数据库里是多少，补写时不能因为对不上又跳过
    #[test]
    fn an_offset_that_failed_to_save_is_written_whatever_is_on_record() {
        let database = UserDatabase::open_in_memory().unwrap();
        let changes: BTreeMap<String, OffsetChange> = serde_json::from_value(serde_json::json!({
            "netease:1": {"from": null, "to": 70},
            "netease:2": {"from": null, "to": 80},
            "netease:3": {"from": 10, "to": 90},
        }))
        .unwrap();
        let written = database
            .write(|transaction| {
                set(transaction, "netease:1", 5)?;
                set(transaction, "netease:3", 20)?;
                rebase(transaction, &load_from(transaction)?, &changes)?;
                load_from(transaction)
            })
            .unwrap();
        let expected = [("netease:1", 70), ("netease:2", 80), ("netease:3", 20)];
        assert_eq!(
            written,
            BTreeMap::from(expected.map(|(key, offset)| (key.to_string(), offset)))
        );
    }

    #[test]
    fn a_reset_stays_on_record_even_when_the_offset_came_from_another_device() {
        let database = UserDatabase::open_in_memory().unwrap();
        database
            .write(|transaction| {
                set(transaction, "netease:1", 300)?;
                set(transaction, "netease:2", -50)?;
                set(transaction, "netease:2", 0)?;
                // 偏移是同步来的，本机没有记录
                set(transaction, "netease:3", 0)?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            database.read(load_from).unwrap(),
            BTreeMap::from([
                ("netease:1".to_string(), 300),
                ("netease:2".to_string(), 0),
                ("netease:3".to_string(), 0),
            ])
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

        let stale = [("netease:1", ""), ("netease:3", "")];
        assert_eq!(offsets_after_adding(&database, stale), [0, 500]);

        let adjusted = reconcile(&[("netease:1", -200), ("netease:2", 0)]).unwrap();
        assert_eq!(adjusted["netease:1"], -200);
    }

    /// 带着旧偏移 500 的副本加进歌单时的偏移
    fn offsets_after_adding<const N: usize>(
        database: &UserDatabase,
        songs: [(&str, &str); N],
    ) -> [i64; N] {
        let mut stale = songs.map(|(id, album)| TrackInfo {
            id: id.into(),
            title: String::new(),
            artist: String::new(),
            album: album.into(),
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
        stale.map(|track| track.sync_payload.unwrap().user_lyric_offset_ms)
    }

    const PART: &str = "bilibili:170001:11";
    const OTHER_PART: &str = "bilibili:170001:22";
    const VIDEO: &str = "bilibili:170001";

    #[test]
    fn a_reset_of_one_video_part_leaves_the_others_alone() {
        let database = UserDatabase::open_in_memory().unwrap();
        database
            .write(|transaction| set(transaction, PART, 0))
            .unwrap();
        let copies = [
            (VIDEO, "Bilibili|11|BV1"),
            (PART, "Bilibili|11|BV1"),
            (VIDEO, "Bilibili|22|BV1"),
            (VIDEO, "Bilibili"),
        ];
        assert_eq!(offsets_after_adding(&database, copies), [0, 0, 500, 500]);

        // 旧版把别的设备恢复默认记在整个视频名下，这一集后来又调过
        let records = BTreeMap::from([(VIDEO.to_string(), 0), (PART.to_string(), 300)]);
        database
            .write(|transaction| replace(transaction, &records))
            .unwrap();
        assert_eq!(offsets_after_adding(&database, copies), [500, 500, 500, 0]);
    }

    #[test]
    fn an_offset_kept_under_the_video_belongs_to_its_only_known_part() {
        let database = UserDatabase::open_in_memory().unwrap();
        let old = |offset| {
            let records = BTreeMap::from([(VIDEO.to_string(), offset)]);
            database
                .write(|transaction| replace(transaction, &records))
                .unwrap();
        };
        let reconcile = |key: &str, offset| {
            let synced = HashMap::from([(key.to_string(), vec![offset])]);
            database
                .write(|transaction| reconcile_with_synced(transaction, &synced))
                .unwrap()
        };
        let part = [(VIDEO, "Bilibili|11|BV1")];

        old(0);
        assert_eq!(offsets_after_adding(&database, part), [0]);
        old(300);
        assert_eq!(reconcile(PART, 300), None);
        let moved = BTreeMap::from([(PART.to_string(), -200)]);
        assert_eq!(reconcile(PART, -200), Some(moved.clone()));

        // 重新调过以后，整个视频名下的那一条不再有用；另一集不受影响
        old(300);
        database
            .write(|transaction| set(transaction, PART, -200))
            .unwrap();
        assert_eq!(database.read(load_from).unwrap(), moved);
        assert_eq!(reconcile(OTHER_PART, 700), None);
        let both = BTreeMap::from([(VIDEO.to_string(), 0), (OTHER_PART.to_string(), 100)]);
        database
            .write(|transaction| replace(transaction, &both))
            .unwrap();
        assert_eq!(offsets_after_adding(&database, part), [500]);
        database
            .write(|transaction| set(transaction, PART, 0))
            .unwrap();
        assert_eq!(database.read(load_from).unwrap().len(), 3);
    }
}
