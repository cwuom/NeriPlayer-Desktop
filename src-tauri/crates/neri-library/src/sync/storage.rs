// 同步本地状态：归档扩展与统计来源、云端最近播放快照、三方合并基线、WebDAV
// 租约能力，统一落在用户数据库（取代 sync-android-metadata.json 等侧车文件）
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};

use super::merge::{self, PendingRenames, PlaylistRecord, SyncBase};
use super::models::{
    SyncData, SyncPlaybackStatBucket, SyncRecentPlay, SyncRecentPlayDeletion, SyncTrackStat,
};
use crate::db;
use neri_common::error::AppResult;

pub(crate) const LEGACY_IMPORT_KEY: &str = "legacy_import.sync_metadata";
const ARCHIVE_METADATA_KEY: &str = "sync.archive_metadata";
/// 归档文档里存着全部歌词改动，常有十几 MB；打开歌单、算一次播放只动几 KB 的计数，
/// 为此整份重写会占住数据库很久。计数先单独放这里，下次整份重写时并回归档文档
const ARCHIVE_USAGE_KEY: &str = "sync.archive_usage";
/// 记录打开和播放次数时读写的扩展段
const USAGE_EXTENSIONS: [&str; 4] = [
    "playlistUsageStats",
    "playlistUsageDeletions",
    "localPlaylistPlaybackStats",
    "localPlaylistPlaybackBuckets",
];
const RECENT_PLAY_HISTORY_KEY: &str = "sync.recent_play_history";
const WEBDAV_LEASE_TARGETS_KEY: &str = "sync.webdav_finite_lease_targets";
/// 每个同步目标各记一份歌单先后，键后面接目标编号
const PLAYLIST_ORDER_PREFIX: &str = "sync.playlist_order.";
/// 每个同步目标各记一份歌单的名字和歌曲指纹，键后面接目标编号
const PLAYLIST_RECORDS_PREFIX: &str = "sync.playlist_records.";
/// 放在同步基线里的标记（歌单编号留空）。旧版每次同步都会重写这个目标的全部行，标记没了就说明
/// 旧版同步过，它不认识的名字和歌曲指纹已经过时。旧版只按歌单编号查这些行，不会用到它
const PLAYLIST_RECORDS_MARKER: &str = "playlist_records";
const LEGACY_METADATA_FILE: &str = "sync-android-metadata.json";
const LEGACY_HISTORY_FILE: &str = "recent-play-history.json";
const LEGACY_LEASES_FILE: &str = "sync-webdav-finite-leases.json";
const LEGACY_BASE_PREFIX: &str = "sync-base-snapshot-";

/// Android 归档中桌面端不直接建模的扩展段与统计来源，回传时原样保留
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveMetadata {
    #[serde(default)]
    pub extensions: serde_json::Map<String, serde_json::Value>,
    #[serde(default)]
    pub playback_stats: Vec<SyncTrackStat>,
    #[serde(default)]
    pub playback_stat_buckets: Vec<SyncPlaybackStatBucket>,
    #[serde(default)]
    pub playback_stats_cleared_at: i64,
}

/// 上一轮同步合并后的最近播放（含其它设备的续播进度）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecentPlayHistory {
    #[serde(default)]
    pub recent_plays: Vec<SyncRecentPlay>,
    #[serde(default)]
    pub recent_play_deletions: Vec<SyncRecentPlayDeletion>,
}

type Extensions = serde_json::Map<String, serde_json::Value>;

pub fn load_archive_metadata(connection: &Connection) -> AppResult<ArchiveMetadata> {
    let mut metadata: ArchiveMetadata =
        db::meta::get_document(connection, ARCHIVE_METADATA_KEY)?.unwrap_or_default();
    if let Some(usage) = db::meta::get_document::<Extensions>(connection, ARCHIVE_USAGE_KEY)? {
        metadata.extensions.extend(usage);
    }
    Ok(metadata)
}

fn write_archive_metadata(connection: &Connection, metadata: &ArchiveMetadata) -> AppResult<()> {
    db::meta::set_document(connection, ARCHIVE_METADATA_KEY, metadata)?;
    db::meta::remove_document(connection, ARCHIVE_USAGE_KEY)
}

/// 只读打开和播放次数，不解析整份归档文档
pub fn load_usage_extensions(connection: &Connection) -> AppResult<Extensions> {
    if let Some(usage) = db::meta::get_document(connection, ARCHIVE_USAGE_KEY)? {
        return Ok(usage);
    }
    let columns = USAGE_EXTENSIONS.map(|name| format!("value_json -> '$.extensions.{name}'"));
    let sections = connection
        .query_row(
            &format!(
                "SELECT {} FROM sync_metadata WHERE key = ?1",
                columns.join(", ")
            ),
            [ARCHIVE_METADATA_KEY],
            |row| {
                (0..USAGE_EXTENSIONS.len())
                    .map(|index| row.get::<_, Option<String>>(index))
                    .collect::<Result<Vec<_>, _>>()
            },
        )
        .optional()?
        .unwrap_or_default();
    let mut usage = Extensions::new();
    for (name, section) in USAGE_EXTENSIONS.into_iter().zip(sections) {
        if let Some(section) = section {
            usage.insert(name.into(), serde_json::from_str(&section)?);
        }
    }
    Ok(usage)
}

/// 只改打开和播放次数，归档文档本身不动
pub fn update_usage_extensions(
    connection: &Connection,
    update: impl FnOnce(&mut Extensions),
) -> AppResult<()> {
    let mut usage = load_usage_extensions(connection)?;
    update(&mut usage);
    db::meta::set_document(connection, ARCHIVE_USAGE_KEY, &usage)
}

pub(crate) fn save_archive_metadata(connection: &Connection, data: &SyncData) -> AppResult<()> {
    write_archive_metadata(
        connection,
        &ArchiveMetadata {
            extensions: data.extensions.clone(),
            playback_stats: data.playback_stats.clone(),
            playback_stat_buckets: data.playback_stat_buckets.clone(),
            playback_stats_cleared_at: data.playback_stats_cleared_at,
        },
    )
}

/// 只改扩展段，统计与清空时间原样保留
pub fn update_archive_extensions(
    connection: &Connection,
    update: impl FnOnce(&mut Extensions) -> AppResult<()>,
) -> AppResult<()> {
    let mut metadata = load_archive_metadata(connection)?;
    update(&mut metadata.extensions)?;
    write_archive_metadata(connection, &metadata)
}

pub(crate) fn load_recent_play_history(connection: &Connection) -> AppResult<RecentPlayHistory> {
    Ok(db::meta::get_document(connection, RECENT_PLAY_HISTORY_KEY)?.unwrap_or_default())
}

pub(crate) fn save_recent_play_history(connection: &Connection, data: &SyncData) -> AppResult<()> {
    db::meta::set_document(
        connection,
        RECENT_PLAY_HISTORY_KEY,
        &RecentPlayHistory {
            recent_plays: data.recent_plays.clone(),
            recent_play_deletions: data.recent_play_deletions.clone(),
        },
    )
}

fn playlist_order_key(scope: &str) -> String {
    format!("{PLAYLIST_ORDER_PREFIX}{scope}")
}

fn playlist_records_key(scope: &str) -> String {
    format!("{PLAYLIST_RECORDS_PREFIX}{scope}")
}

fn load_playlist_records(
    connection: &Connection,
    scope: &str,
) -> AppResult<BTreeMap<String, PlaylistRecord>> {
    let current: bool = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM sync_base_snapshot
         WHERE scope = ?1 AND playlist_id = '' AND song_key = ?2)",
        [scope, PLAYLIST_RECORDS_MARKER],
        |row| row.get(0),
    )?;
    if !current {
        return Ok(BTreeMap::new());
    }
    let records = db::meta::get_document(connection, &playlist_records_key(scope))?;
    Ok(records.unwrap_or_default())
}

fn save_playlist_records(
    connection: &Connection,
    scope: &str,
    records: &BTreeMap<String, PlaylistRecord>,
) -> AppResult<()> {
    db::meta::set_document(connection, &playlist_records_key(scope), records)?;
    connection.execute(
        "INSERT OR IGNORE INTO sync_base_snapshot (scope, playlist_id, song_key) VALUES (?1, '', ?2)",
        [scope, PLAYLIST_RECORDS_MARKER],
    )?;
    Ok(())
}

/// 这个同步目标上次同步后的样子，供三方合并判断哪边改过歌单、删了歌，歌单先后有没有被另一个目标改过
pub(crate) fn load_base_snapshot(connection: &Connection, scope: &str) -> AppResult<SyncBase> {
    let mut songs: HashMap<String, HashSet<String>> = HashMap::new();
    let mut statement = connection.prepare(
        "SELECT playlist_id, song_key FROM sync_base_snapshot
         WHERE scope = ?1 AND playlist_id != ''",
    )?;
    let mut rows = statement.query([scope])?;
    while let Some(row) = rows.next()? {
        songs.entry(row.get(0)?).or_default().insert(row.get(1)?);
    }
    Ok(SyncBase {
        songs,
        playlist_order: db::meta::get_document(connection, &playlist_order_key(scope))?,
        records: load_playlist_records(connection, scope)?,
    })
}

pub(crate) fn save_base_snapshot(
    connection: &Connection,
    data: &SyncData,
    pending: &PendingRenames,
    scope: &str,
) -> AppResult<()> {
    let snapshot: HashMap<String, Vec<String>> = data
        .playlists
        .iter()
        .filter(|playlist| !playlist.is_deleted)
        .map(|playlist| {
            (
                playlist.id.clone(),
                playlist
                    .songs
                    .iter()
                    .map(|song| song.identity().stable_key())
                    .collect(),
            )
        })
        .collect();
    let order: Vec<&str> = data
        .playlists
        .iter()
        .filter(|playlist| !playlist.is_deleted)
        .map(|playlist| playlist.id.as_str())
        .collect();
    db::meta::set_document(connection, &playlist_order_key(scope), &order)?;
    let previous = load_playlist_records(connection, scope)?;
    let records = merge::record_playlists(&data.playlists, pending, previous);
    replace_base_snapshot(connection, scope, &snapshot)?;
    save_playlist_records(connection, scope, &records)
}

/// 上传前先记下要发布的歌单名和歌曲信息：远端可能已经收到，本机却没等到结果
pub(crate) fn note_publishing(
    connection: &Connection,
    local: &SyncData,
    published: &SyncData,
    pending: &PendingRenames,
    scope: &str,
) -> AppResult<()> {
    let mut records = load_playlist_records(connection, scope)?;
    if merge::note_publishing(
        &mut records,
        &local.playlists,
        &published.playlists,
        pending,
    ) {
        save_playlist_records(connection, scope, &records)?;
    }
    Ok(())
}

/// 上传成功后先记下两边已经一致的歌单名和歌曲信息，后面的步骤可能失败
pub(crate) fn confirm_published(
    connection: &Connection,
    local: &SyncData,
    published: &SyncData,
    pending: &PendingRenames,
    scope: &str,
) -> AppResult<()> {
    let mut records = load_playlist_records(connection, scope)?;
    merge::confirm_published(
        &mut records,
        &local.playlists,
        &published.playlists,
        pending,
    );
    save_playlist_records(connection, scope, &records)
}

fn replace_base_snapshot(
    connection: &Connection,
    scope: &str,
    snapshot: &HashMap<String, Vec<String>>,
) -> AppResult<()> {
    connection.execute("DELETE FROM sync_base_snapshot WHERE scope = ?1", [scope])?;
    let mut insert = connection.prepare_cached(
        "INSERT OR IGNORE INTO sync_base_snapshot (scope, playlist_id, song_key) VALUES (?1, ?2, ?3)",
    )?;
    for (playlist_id, keys) in snapshot {
        for key in keys {
            insert.execute(params![scope, playlist_id, key])?;
        }
    }
    Ok(())
}

pub(crate) fn load_lease_targets(connection: &Connection) -> AppResult<HashSet<String>> {
    Ok(db::meta::get_document(connection, WEBDAV_LEASE_TARGETS_KEY)?.unwrap_or_default())
}

pub(crate) fn save_lease_targets(
    connection: &Connection,
    targets: &HashSet<String>,
) -> AppResult<()> {
    let mut sorted: Vec<&String> = targets.iter().collect();
    sorted.sort();
    db::meta::set_document(connection, WEBDAV_LEASE_TARGETS_KEY, &sorted)
}

/// 旧版同步侧车文件一次性导入
pub(crate) fn import_legacy_json(
    transaction: &Transaction<'_>,
    directory: &Path,
) -> AppResult<Vec<PathBuf>> {
    let mut consumed = Vec::new();

    let metadata_path = directory.join(LEGACY_METADATA_FILE);
    if let Some(metadata) = db::legacy::read_json::<ArchiveMetadata>(&metadata_path)? {
        db::meta::set_document(transaction, ARCHIVE_METADATA_KEY, &metadata)?;
        consumed.push(metadata_path);
    }

    let history_path = directory.join(LEGACY_HISTORY_FILE);
    if let Some(history) = db::legacy::read_json::<RecentPlayHistory>(&history_path)? {
        db::meta::set_document(transaction, RECENT_PLAY_HISTORY_KEY, &history)?;
        consumed.push(history_path);
    }

    let leases_path = directory.join(LEGACY_LEASES_FILE);
    if let Some(targets) = db::legacy::read_json::<HashSet<String>>(&leases_path)? {
        save_lease_targets(transaction, &targets)?;
        consumed.push(leases_path);
    }

    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(consumed),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let path = entry?.path();
        let Some(scope) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(LEGACY_BASE_PREFIX))
            .and_then(|name| name.strip_suffix(".json"))
            .map(str::to_string)
        else {
            continue;
        };
        if let Some(snapshot) = db::legacy::read_json::<HashMap<String, Vec<String>>>(&path)? {
            replace_base_snapshot(transaction, &scope, &snapshot)?;
            consumed.push(path);
        }
    }
    log::info!(target: "sync", "旧版同步侧车已导入数据库: files={}", consumed.len());
    Ok(consumed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::UserDatabase;
    use crate::sync::models::{SyncPlaylist, SyncSong};

    #[test]
    fn documents_and_base_snapshots_round_trip_per_scope() {
        let database = UserDatabase::open_in_memory().unwrap();
        let mut data = SyncData::default();
        data.extensions
            .insert("playlistUsageStats".into(), serde_json::json!([{"id": 1}]));
        data.playback_stats_cleared_at = 42;
        let playlist = |id: &str, is_deleted: bool, songs: Vec<SyncSong>| SyncPlaylist {
            id: id.into(),
            name: String::new(),
            songs,
            created_at: 0,
            modified_at: 0,
            is_deleted,
            song_order_version: 0,
        };
        data.playlists = vec![
            playlist("3", false, Vec::new()),
            playlist(
                "1",
                false,
                vec![SyncSong {
                    id: "9".into(),
                    album: "netease".into(),
                    ..Default::default()
                }],
            ),
            playlist("2", true, Vec::new()),
        ];
        database
            .write(|transaction| {
                save_archive_metadata(transaction, &data)?;
                save_recent_play_history(transaction, &data)?;
                save_base_snapshot(transaction, &data, &Default::default(), "github-a")?;
                save_base_snapshot(
                    transaction,
                    &SyncData::default(),
                    &Default::default(),
                    "webdav-b",
                )
            })
            .unwrap();

        database
            .read(|connection| {
                let metadata = load_archive_metadata(connection)?;
                assert_eq!(
                    metadata.extensions["playlistUsageStats"],
                    serde_json::json!([{"id": 1}])
                );
                assert_eq!(metadata.playback_stats_cleared_at, 42);
                let base = load_base_snapshot(connection, "github-a")?;
                assert_eq!(base.songs.len(), 1);
                assert_eq!(
                    base.playlist_order.as_deref(),
                    Some(&["3", "1"].map(String::from)[..])
                );
                assert!(
                    base.songs["1"].contains(&data.playlists[1].songs[0].identity().stable_key())
                );
                let records = merge::record_playlists(
                    &data.playlists,
                    &Default::default(),
                    Default::default(),
                );
                assert_eq!(base.records, records);
                let other = load_base_snapshot(connection, "webdav-b")?;
                assert!(other.songs.is_empty() && other.records.is_empty());
                assert_eq!(other.playlist_order.as_deref(), Some(&[][..]));
                assert!(load_base_snapshot(connection, "webdav-c")?
                    .playlist_order
                    .is_none());
                Ok(())
            })
            .unwrap();
    }

    fn named(name: &str) -> SyncData {
        SyncData {
            playlists: vec![SyncPlaylist {
                id: "7".into(),
                name: name.into(),
                songs: Vec::new(),
                created_at: 7,
                modified_at: 7,
                is_deleted: false,
                song_order_version: 1,
            }],
            ..Default::default()
        }
    }

    /// 装回旧版同步过，再升级上来
    #[test]
    fn records_are_dropped_once_an_older_version_has_synced_the_same_target() {
        let database = UserDatabase::open_in_memory().unwrap();
        database
            .write(|transaction| {
                for scope in ["github-a", "webdav-b"] {
                    save_base_snapshot(transaction, &named("old"), &Default::default(), scope)?;
                }
                let rows = HashMap::from([("7".to_string(), vec!["song".to_string()])]);
                replace_base_snapshot(transaction, "github-a", &rows)?;
                let base = load_base_snapshot(transaction, "github-a")?;
                assert!(base.records.is_empty());
                assert_eq!(base.songs.len(), 1);
                assert_eq!(load_playlist_records(transaction, "webdav-b")?.len(), 1);

                save_base_snapshot(transaction, &named("new"), &Default::default(), "github-a")?;
                let records = load_playlist_records(transaction, "github-a")?;
                let expected = merge::record_playlists(
                    &named("new").playlists,
                    &Default::default(),
                    Default::default(),
                );
                assert_eq!(records, expected);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn a_name_published_without_the_local_write_back_is_confirmed_for_its_target() {
        let database = UserDatabase::open_in_memory().unwrap();
        database
            .write(|transaction| {
                save_base_snapshot(transaction, &named("old"), &Default::default(), "github-a")?;
                let old = load_playlist_records(transaction, "github-a")?;
                confirm_published(
                    transaction,
                    &named("new"),
                    &named("new"),
                    &Default::default(),
                    "github-a",
                )?;
                let confirmed = load_playlist_records(transaction, "github-a")?;
                let expected =
                    merge::record_playlists(&named("new").playlists, &Default::default(), old);
                assert_eq!(confirmed, expected);

                // 名字来自远端时本机还没写回，不能当成已经同步
                confirm_published(
                    transaction,
                    &named("new"),
                    &named("theirs"),
                    &Default::default(),
                    "github-a",
                )?;
                assert_eq!(load_playlist_records(transaction, "github-a")?, confirmed);
                assert!(load_playlist_records(transaction, "webdav-b")?.is_empty());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn usage_counts_are_kept_beside_the_archive_until_it_is_rewritten() {
        fn stored(connection: &Connection, key: &str) -> Option<serde_json::Value> {
            db::meta::get_document(connection, key).unwrap()
        }
        let database = UserDatabase::open_in_memory().unwrap();
        database
            .write(|transaction| {
                assert!(load_usage_extensions(transaction)?.is_empty());
                update_archive_extensions(transaction, |extensions| {
                    extensions.insert("lyricOverrides".into(), serde_json::json!(["词"]));
                    extensions.insert(
                        "playlistUsageStats".into(),
                        serde_json::json!([{"id": i64::MAX, "openCount": 1}]),
                    );
                    Ok(())
                })
            })
            .unwrap();
        database
            .write(|transaction| {
                // 第一次从归档文档里取出来，大整数不能走样
                let usage = load_usage_extensions(transaction)?;
                assert_eq!(usage.len(), 1);
                assert_eq!(usage["playlistUsageStats"][0]["id"], i64::MAX);

                update_usage_extensions(transaction, |usage| {
                    usage["playlistUsageStats"][0]["openCount"] = 2.into();
                })?;
                let archive = stored(transaction, ARCHIVE_METADATA_KEY).unwrap();
                assert_eq!(
                    archive["extensions"]["playlistUsageStats"][0]["openCount"],
                    1
                );

                let merged = load_archive_metadata(transaction)?.extensions;
                assert_eq!(merged["playlistUsageStats"][0]["openCount"], 2);
                assert_eq!(merged["lyricOverrides"][0], "词");
                Ok(())
            })
            .unwrap();
        database
            .write(|transaction| {
                // 整份重写时并回去，旁边那份不再需要
                update_archive_extensions(transaction, |_| Ok(()))?;
                assert!(stored(transaction, ARCHIVE_USAGE_KEY).is_none());
                let archive = stored(transaction, ARCHIVE_METADATA_KEY).unwrap();
                assert_eq!(
                    archive["extensions"]["playlistUsageStats"][0]["openCount"],
                    2
                );
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn legacy_sidecars_are_imported_and_moved() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join(LEGACY_METADATA_FILE),
            br#"{"extensions":{"lyricOverrides":[]},"playbackStatsClearedAt":7}"#,
        )
        .unwrap();
        std::fs::write(
            directory.path().join(LEGACY_HISTORY_FILE),
            br#"{"recentPlays":[{"songId":1,"song":{"id":1},"playedAt":5,"deviceId":"android","resumePositionMs":99}]}"#,
        )
        .unwrap();
        std::fs::write(
            directory.path().join(LEGACY_LEASES_FILE),
            br#"["https://dav/a"]"#,
        )
        .unwrap();
        std::fs::write(
            directory
                .path()
                .join("sync-base-snapshot-github-owner-repo.json"),
            br#"{"1":["9|netease|"]}"#,
        )
        .unwrap();
        let database = UserDatabase::open_in_memory().unwrap();

        db::legacy::run_once(
            &database,
            directory.path(),
            LEGACY_IMPORT_KEY,
            import_legacy_json,
        )
        .unwrap();
        database
            .read(|connection| {
                assert_eq!(
                    load_archive_metadata(connection)?.playback_stats_cleared_at,
                    7
                );
                let history = load_recent_play_history(connection)?;
                assert_eq!(history.recent_plays[0].resume_position_ms, 99);
                assert!(load_lease_targets(connection)?.contains("https://dav/a"));
                let base = load_base_snapshot(connection, "github-owner-repo")?;
                assert!(base.songs["1"].contains("9|netease|"));
                assert!(base.playlist_order.is_none());
                Ok(())
            })
            .unwrap();
        let remaining: Vec<String> = std::fs::read_dir(directory.path())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".json"))
            .collect();
        assert!(
            remaining.is_empty(),
            "imported sidecars must be moved to the backup folder: {remaining:?}"
        );
    }
}
