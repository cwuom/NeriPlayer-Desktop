use super::super::{envelope, load, prepare, publishable, v4, MANIFEST_FILE, MAX_METADATA_BYTES};
use super::*;
use crate::sync::models::{SyncPlaylist, SyncRecentPlay, SyncSong, SyncTrackMood, SyncTrackStat};
use serde_json::json;

const HOUR_MS: i64 = 3_600_000;

fn expanded(data: &SyncData, remote: Option<&RemoteArchive>) -> PreparedArchive {
    prepare(data, remote, Some("fixture".into())).unwrap()
}

async fn reload(prepared: &PreparedArchive) -> AppResult<LoadedArchive> {
    load(&prepared.content, |path| {
        std::future::ready(
            prepared
                .objects
                .get(&path)
                .cloned()
                .ok_or_else(|| invalid("missing test object")),
        )
    })
    .await
}

fn manifest(prepared: &PreparedArchive) -> Manifest {
    let (protocol, raw) = envelope(&prepared.content).unwrap();
    assert_eq!(protocol, 5);
    read_manifest(&raw).unwrap()
}

fn playlist(songs: Vec<SyncSong>) -> SyncPlaylist {
    SyncPlaylist {
        id: "7".into(),
        name: "歌单".into(),
        songs,
        created_at: 1,
        modified_at: 2,
        is_deleted: false,
        song_order_version: 0,
    }
}

fn candidates(data: &SyncData) -> Vec<SyncSong> {
    data.extensions
        .get(LEGACY_CANDIDATES)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|value| serde_json::from_value(value.clone()).unwrap())
        .collect()
}

fn interop_song(index: i64) -> SyncSong {
    let lyric = (1..=8)
        .map(|line| format!("[00:0{line}.{}]第 {index} 首第 {line} 句 😀", index + 10))
        .collect::<Vec<_>>()
        .join("\n");
    SyncSong {
        id: index.to_string(),
        name: format!("歌曲{index}"),
        artist: "歌手".into(),
        album: "netease".into(),
        matched_lyric: Some(lyric.clone()),
        matched_translated_lyric: Some(if index % 3 == 0 {
            String::new()
        } else {
            format!("translation {index}")
        }),
        original_lyric: Some(lyric),
        matched_lyric_source: Some("CLOUD_MUSIC".into()),
        matched_song_id: Some(index.to_string()),
        lyric_sync_revision: 100 + index,
        lyric_sync_edited: Some(true),
        ..Default::default()
    }
}

/// 与 Android SyncArchiveV5InteropTest 相同的一份数据，两端各写一份归档互相读取
fn interop_library() -> SyncData {
    let songs: Vec<_> = (1..=30).map(interop_song).collect();
    let legacy = [
        SyncSong {
            id: "1".into(),
            album: "netease".into(),
            matched_lyric: songs[0].matched_lyric.clone(),
            original_lyric: Some("另一份旧原词".into()),
            ..Default::default()
        },
        SyncSong {
            id: "77".into(),
            album: "bilibili|1".into(),
            channel_id: Some("bilibili".into()),
            audio_id: Some("BV1".into()),
            sub_audio_id: Some("2".into()),
            original_lyric: Some("只有原词".into()),
            original_romanized_lyric: Some(String::new()),
            ..Default::default()
        },
    ];
    SyncData {
        version: "2.0".into(),
        device_id: "fixture".into(),
        device_name: "fixture".into(),
        last_modified: 1_700_000_000_000,
        recent_plays: vec![SyncRecentPlay {
            song_id: "1".into(),
            song: songs[0].clone(),
            played_at: 9,
            device_id: "fixture".into(),
            resume_position_ms: 0,
        }],
        playback_stats: vec![SyncTrackStat {
            identity_key: "track-1".into(),
            id: "1".into(),
            play_count: 3,
            total_listen_ms: 90_000,
            ..Default::default()
        }],
        playlists: vec![playlist(songs)],
        extensions: serde_json::Map::from_iter([(LEGACY_CANDIDATES.into(), json!(legacy))]),
        ..Default::default()
    }
}

fn assert_library(loaded: &LoadedArchive, expected: &SyncData) {
    assert_eq!(loaded.protocol, 5);
    let untyped = |value: &dyn Fn(&SyncData) -> Value| (value(&loaded.data), value(expected));
    for (restored, expected) in [
        untyped(&|data| json!(data.playlists)),
        untyped(&|data| json!(data.recent_plays)),
        untyped(&|data| json!(data.playback_stats)),
    ] {
        assert_eq!(restored, expected);
    }
    let overrides = loaded.data.extensions["lyricOverrides"].as_array().unwrap();
    assert_eq!(overrides.len(), 30);
    for song in &expected.playlists[0].songs {
        let stored = overrides
            .iter()
            .find(|item| item["id"].as_i64() == song.id.parse().ok())
            .unwrap();
        assert_eq!(stored["matchedLyric"], json!(song.matched_lyric));
        assert_eq!(
            stored["matchedTranslatedLyric"],
            json!(song.matched_translated_lyric)
        );
        assert_eq!(stored["originalLyric"], json!(song.original_lyric));
        assert_eq!(stored["lyricSyncRevision"], song.lyric_sync_revision);
    }
    let mut restored = candidates(&loaded.data);
    restored.sort_by_key(|song| song.id.parse::<i64>().unwrap());
    assert_eq!(json!(restored), expected.extensions[LEGACY_CANDIDATES]);
}

/// 同一份数据在上一份归档之上改过：删两首、加一首、改名、多听一次
fn edited_library() -> SyncData {
    let mut data = interop_library();
    let playlist = &mut data.playlists[0];
    playlist.name = "歌单改名".into();
    playlist.modified_at = 3;
    playlist.songs.drain(..2);
    playlist.songs.push(interop_song(31));
    data.playback_stats[0].play_count = 4;
    data
}

async fn fixture(name: &str) -> (Vec<u8>, LoadedArchive) {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/sync/archive/fixtures")
        .join(name);
    let content = std::fs::read(directory.join(MANIFEST_FILE)).unwrap();
    let remote = load(&content, |path| {
        std::future::ready(
            std::fs::read(directory.join(path)).map_err(|error| invalid(&error.to_string())),
        )
    })
    .await
    .unwrap();
    (content, remote)
}

/// 这次发布里远端还没有的对象
fn uploads(prepared: &PreparedArchive, remote: &LoadedArchive) -> Vec<usize> {
    prepared
        .objects
        .iter()
        .filter(|(path, _)| !remote.paths.contains(*path))
        .map(|(_, content)| content.len())
        .collect()
}

/// 记录顺序、字段顺序、默认值省略，任何一处与 Android 不同都会让没有改动的数据重新上传
#[tokio::test]
async fn republishing_an_unchanged_android_archive_uploads_nothing() {
    for (name, expected) in [
        ("v5-android", interop_library()),
        ("v5-android-patched", edited_library()),
    ] {
        let (content, remote) = fixture(name).await;
        assert_library(&remote, &expected);
        let republished = expanded(&remote.data, remote.remote.as_ref());
        assert!(uploads(&republished, &remote).is_empty(), "{name}");
        let paths: HashSet<_> = republished.objects.keys().cloned().collect();
        assert_eq!(paths, remote.paths, "{name}");
        let android = read_manifest(&envelope(&content).unwrap().1).unwrap();
        let mut desktop = manifest(&republished);
        desktop.publication_id = android.publication_id.clone();
        // 清单本身每次发布都会重写；桌面端会写出等于默认值的版本号，Android 省略它
        desktop.header = android.header.clone();
        assert_eq!(desktop, android, "{name}");
        assert_library(&reload(&republished).await.unwrap(), &expected);
    }
}

#[tokio::test]
async fn a_new_song_on_an_android_archive_uploads_a_patch_and_one_lyric_group() {
    let (_, remote) = fixture("v5-android").await;
    let mut data = remote.data.clone();
    data.playlists[0].songs.push(interop_song(31));
    let edited = expanded(&data, remote.remote.as_ref());
    assert!(uploads(&edited, &remote).len() <= 3);
    let android = &remote.remote.as_ref().unwrap().manifest;
    let desktop = manifest(&edited);
    assert_eq!(desktop.main.base, android.main.base);
    assert_eq!(desktop.legacy, android.legacy);
    assert_eq!(desktop.main.patch.chunks, 1);
    assert_eq!(desktop.pool.stream.chunks, 2);
    let restored = reload(&edited).await.unwrap();
    assert_eq!(json!(restored.data.playlists), json!(data.playlists));
}

#[tokio::test]
async fn the_desktop_archive_follows_the_same_contract() {
    let first = expanded(&interop_library(), None);
    let remote = reload(&first).await.unwrap();
    assert_library(&remote, &interop_library());
    let patched = expanded(&edited_library(), remote.remote.as_ref());
    assert!(uploads(&patched, &remote).len() <= 3);
    assert!(manifest(&patched).main.patch.root.is_some());
    assert_library(&reload(&patched).await.unwrap(), &edited_library());
    let Some(destination) = std::env::var_os("NERI_CODEC_FIXTURE_DIR") else {
        return;
    };
    for (name, prepared) in [("v5-desktop", first), ("v5-desktop-patched", patched)] {
        let directory = Path::new(&destination).join(name);
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join(MANIFEST_FILE), &prepared.content).unwrap();
        for (name, content) in &prepared.objects {
            std::fs::write(directory.join(name), content).unwrap();
        }
    }
}

#[tokio::test]
async fn an_empty_library_round_trips() {
    let prepared = expanded(&SyncData::default(), None);
    assert!(prepared.objects.is_empty());
    let loaded = reload(&prepared).await.unwrap();
    assert!(loaded.data.playlists.is_empty());
    assert!(candidates(&loaded.data).is_empty());

    // 从空库开始第一次加歌：没有可用的基线，直接写一份新的
    let filled = expanded(&interop_library(), loaded.remote.as_ref());
    let restored = reload(&filled).await.unwrap();
    assert_eq!(
        json!(restored.data.playlists),
        json!(interop_library().playlists)
    );
    // 再清空：记录一条不剩，旧的正文也不再占位
    let emptied = expanded(&SyncData::default(), restored.remote.as_ref());
    let loaded = reload(&emptied).await.unwrap();
    assert!(loaded.data.playlists.is_empty());
}

/// 基线、补丁、两组正文和旧来源都不为空的一份归档
async fn patched_archive() -> PreparedArchive {
    let first = reload(&expanded(&interop_library(), None)).await.unwrap();
    let patched = expanded(&edited_library(), first.remote.as_ref());
    let manifest = manifest(&patched);
    assert!(manifest.main.patch.root.is_some());
    assert_eq!(manifest.pool.stream.chunks, 2);
    patched
}

#[tokio::test]
async fn every_damaged_or_missing_object_is_rejected() {
    let prepared = patched_archive().await;
    for damaged in prepared.objects.keys() {
        for missing in [false, true] {
            let result = load(&prepared.content, |path| {
                let mut content = prepared.objects[&path].clone();
                if &path == damaged {
                    if missing {
                        return std::future::ready(Err(invalid("missing test object")));
                    }
                    let middle = content.len() / 2;
                    content[middle] ^= 1;
                }
                std::future::ready(Ok(content))
            })
            .await;
            assert!(result.is_err(), "{damaged} missing={missing}");
        }
    }
}

type Forge = fn(&mut Manifest);

/// 清单自身的校验和有效、内容却对不上：总数、哈希和版本都要逐项核对
#[tokio::test]
async fn forged_manifest_totals_never_restore_partial_data() {
    let prepared = patched_archive().await;
    let original = manifest(&prepared);
    let forgeries: Vec<(&str, Forge)> = vec![
        ("protocol", |value| value.protocol = 4),
        ("future protocol", |value| value.protocol = 6),
        ("schema", |value| value.schema = 2),
        ("main hash", |value| value.main.raw_hash = "0".repeat(64)),
        ("main hash text", |value| value.main.raw_hash = "x".into()),
        ("main records", |value| value.main.records -= 1),
        ("main bytes", |value| value.main.raw_bytes -= 1),
        ("negative records", |value| value.main.records = -1),
        ("base hash", |value| {
            value.main.base.raw_hash = value.main.raw_hash.clone()
        }),
        ("base records", |value| value.main.base.records -= 1),
        ("base bytes", |value| value.main.base.raw_bytes -= 1),
        ("missing patch", |value| {
            value.main.patch = Stream::default()
        }),
        ("patch as base", |value| {
            value.main.base.stream = value.main.patch.clone()
        }),
        ("base as patch", |value| {
            value.main.patch = value.main.base.stream.clone()
        }),
        ("result is the base", |value| {
            value.main.records = value.main.base.records;
            value.main.raw_bytes = value.main.base.raw_bytes;
            value.main.raw_hash = value.main.base.raw_hash.clone();
        }),
        ("legacy hash", |value| {
            value.legacy.raw_hash = value.main.raw_hash.clone()
        }),
        ("legacy records", |value| value.legacy.records = 1),
        ("bodies", |value| value.pool.bodies += 1),
        ("body bytes", |value| value.pool.body_bytes += 1),
        ("stream bytes", |value| value.pool.stream.raw_bytes += 1),
        ("swapped streams", |value| {
            std::mem::swap(&mut value.main.base.stream, &mut value.pool.stream)
        }),
        ("missing pool", |value| {
            value.pool.stream = Stream::default()
        }),
    ];
    for (name, forge) in forgeries {
        let mut forged = original.clone();
        forge(&mut forged);
        let content = write_envelope(V5_MAGIC, &forged.encode_to_vec()).unwrap();
        let result = reload(&PreparedArchive {
            content,
            objects: prepared.objects.clone(),
        })
        .await;
        assert!(result.is_err(), "{name}");
    }
}

/// 从加载入口读一份无效的清单：必须在请求任何对象之前就失败
async fn rejected_before_any_download(content: &[u8]) {
    let downloads = std::sync::atomic::AtomicUsize::new(0);
    let result = load(content, |_| {
        downloads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::future::ready(Err(invalid("must not fetch")))
    })
    .await;
    assert!(result.is_err());
    assert_eq!(downloads.into_inner(), 0);
}

#[tokio::test]
async fn unknown_duplicate_or_missing_fields_fail_before_any_download() {
    let prepared = patched_archive().await;
    let (_, raw) = envelope(&prepared.content).unwrap();
    let append = |tag: u64, value: u64| {
        let mut changed = raw.clone();
        wire::number(&mut changed, tag << 3);
        wire::number(&mut changed, value);
        changed
    };
    let mut without_hash = manifest(&prepared);
    without_hash.main.raw_hash.clear();
    for changed in [append(8, 1), append(1, 5), without_hash.encode_to_vec()] {
        let content = write_envelope(V5_MAGIC, &changed).unwrap();
        rejected_before_any_download(&content).await;
        assert!(super::super::renew_publication_id(&content).is_err());
        assert!(super::super::same_closure(&content, &prepared.content).is_err());
    }
}

fn packed_limit(value: &RecordStream) -> i64 {
    8 * value.raw_bytes + RECORD_SLACK_BYTES
}

#[tokio::test]
async fn declared_sizes_are_checked_before_any_download() {
    let valid = manifest(&patched_archive().await);
    validate(&valid).unwrap();
    let oversized: Vec<Forge> = vec![
        |value| value.main.base.raw_bytes = MAX_MAIN_BYTES + 1,
        |value| {
            value.main.base.raw_bytes = MAX_MAIN_BYTES;
            value.main.base.records = MAX_RECORDS + 1;
        },
        |value| value.main.records = value.main.raw_bytes / 5 + 1,
        // 零条记录只能配空内容，反过来也一样
        |value| value.legacy.records = 0,
        |value| {
            value.legacy.records = 0;
            value.legacy.raw_bytes = 0;
        },
        |value| value.legacy.raw_bytes = 0,
        |value| value.legacy.raw_bytes = MAX_LEGACY_BYTES + 1,
        |value| value.pool.body_bytes = MAX_POOL_BYTES + 1,
        |value| {
            value.pool.body_bytes = MAX_POOL_BYTES;
            value.pool.bodies = MAX_BODIES + 1;
        },
        |value| value.pool.bodies = value.pool.body_bytes + 1,
        // 每组至少一段正文
        |value| value.pool.bodies = value.pool.stream.chunks - 1,
        // 每条流按自己的内容算上限，不能借用另一条的余量
        |value| value.main.base.stream.raw_bytes = packed_limit(&value.main.base) + 1,
        |value| value.legacy.stream.raw_bytes = packed_limit(&value.legacy) + 1,
        |value| {
            value.pool.stream.raw_bytes = value.pool.body_bytes * 8 + POOL_SLACK_BYTES + 1;
        },
        |value| {
            value.main.base.raw_bytes = MAX_MAIN_BYTES;
            value.main.base.stream.raw_bytes = MAX_PACKED_BYTES + 1;
        },
        // 补丁只含操作和插入的记录，结果只能来自基线和补丁
        |value| {
            value.main.patch.raw_bytes = OPERATION_BYTES
                * (value.main.base.records + value.main.records + 1)
                + value.main.raw_bytes
                + 1;
        },
        |value| {
            value.main.raw_bytes = value.main.base.raw_bytes + value.main.patch.raw_bytes + 1;
        },
    ];
    for (index, enlarge) in oversized.into_iter().enumerate() {
        let mut value = valid.clone();
        enlarge(&mut value);
        assert!(validate(&value).is_err(), "case {index}");
        let content = write_envelope(V5_MAGIC, &value.encode_to_vec()).unwrap();
        rejected_before_any_download(&content).await;
    }
    let mut value = valid.clone();
    value.main.base.stream.raw_bytes = packed_limit(&value.main.base);
    value.legacy.stream.raw_bytes = packed_limit(&value.legacy);
    validate(&value).unwrap();
    // 上限本身要能用，否则 Android 写得出的归档桌面端读不了
    let mut value = valid;
    value.main.base.raw_bytes = MAX_MAIN_BYTES;
    value.main.base.records = MAX_RECORDS;
    value.main.raw_bytes = MAX_MAIN_BYTES;
    value.main.records = MAX_RECORDS;
    value.legacy.raw_bytes = MAX_LEGACY_BYTES;
    value.pool.body_bytes = MAX_POOL_BYTES;
    value.pool.bodies = MAX_BODIES;
    validate(&value).unwrap();
}

/// 歌单里的歌曲带着正文、登记表直接写全文，都说明写入方没有遵守 V5
#[tokio::test]
async fn records_that_bypass_the_lyric_pool_are_rejected() {
    let data = publishable(&interop_library()).unwrap();
    for (name, container) in [("registry text", false), ("container text", true)] {
        let mut data = data.clone();
        if container {
            data.playlists[0].songs[0].matched_lyric = Some(format!("#{}", "0".repeat(64)));
        }
        let mut budget = WriteBudget {
            bytes: MAX_MAIN_BYTES as usize,
            records: MAX_RECORDS as u64,
            objects: MAX_OBJECTS,
        };
        let mut pool = PoolWriter::new(&EMPTY_POOL);
        let Ok(main) = write_records(&data, &mut budget, &mut |song| {
            if container {
                pool.share(song)
            } else {
                Ok(())
            }
        }) else {
            panic!("the records must fit");
        };
        let Ok(header) = encode_header(&data, &mut budget) else {
            panic!("the header must fit");
        };
        let draft = Draft {
            remote: None,
            header,
            main,
            legacy: Records::default(),
            pool,
        };
        let prepared = draft.publish(None).unwrap();
        let error = reload(&prepared).await.err().unwrap().to_string();
        assert!(
            error.contains(if container {
                "song container embeds lyrics"
            } else {
                "invalid lyric reference"
            }),
            "{name}: {error}"
        );
    }
}

#[tokio::test]
async fn a_remote_legacy_source_is_never_rewritten() {
    let first = expanded(&interop_library(), None);
    let remote = reload(&first).await.unwrap();
    let mut data = remote.data.clone();
    // 本机又攒下一份候选，也改了歌词；来源仍要逐字节沿用
    let mut stored = candidates(&data);
    stored.push(SyncSong {
        id: "88".into(),
        album: "netease".into(),
        matched_lyric: Some("只有本机有的旧歌词".into()),
        ..Default::default()
    });
    data.extensions
        .insert(LEGACY_CANDIDATES.into(), json!(stored));
    data.playlists[0].songs[0].matched_lyric = Some("新歌词".into());
    data.playlists[0].songs[0].lyric_sync_revision = 9_000;

    let second = expanded(&data, remote.remote.as_ref());
    assert_eq!(manifest(&second).legacy, manifest(&first).legacy);
    let restored = reload(&second).await.unwrap();
    assert_eq!(
        restored.data.extensions[LEGACY_CANDIDATES],
        remote.data.extensions[LEGACY_CANDIDATES]
    );
    assert_eq!(
        restored.data.playlists[0].songs[0].matched_lyric.as_deref(),
        Some("新歌词")
    );
}

/// 旧来源不重新编码，但读取端解码它时与主记录共用对象上限，写入时也要算进去
#[tokio::test]
async fn a_reused_legacy_source_counts_against_the_object_limit() {
    let data = publishable(&interop_library()).unwrap();
    let mut remote = reload(&expanded(&interop_library(), None))
        .await
        .unwrap()
        .remote
        .unwrap();
    let mut budget = WriteBudget {
        bytes: MAX_LEGACY_BYTES as usize,
        records: MAX_RECORDS as u64,
        objects: MAX_OBJECTS,
    };
    assert!(write_legacy_records(&data, &mut budget, &mut |_| Ok(())).is_ok());
    assert_eq!(remote.legacy_objects, MAX_OBJECTS - budget.objects);
    assert!(remote.legacy_objects > 0);

    assert!(encode(&data, Some(&remote)).is_ok());
    remote.legacy_objects = MAX_OBJECTS;
    assert!(matches!(
        encode(&data, Some(&remote)),
        Err(super::super::WriteError::Capacity)
    ));
}

#[test]
fn maintenance_keeps_the_content_and_only_changes_the_publication() {
    let prepared = expanded(&interop_library(), None);
    let renewed = super::super::renew_publication_id(&prepared.content).unwrap();
    assert_ne!(renewed, prepared.content);
    assert!(super::super::same_closure(&renewed, &prepared.content).unwrap());
    let mut data = interop_library();
    data.playlists[0].name = "另一个歌单".into();
    let other = expanded(&data, None);
    assert!(!super::super::same_closure(&other.content, &prepared.content).unwrap());
    let v4 = v4::prepare(&interop_library(), None).unwrap();
    assert!(!super::super::same_closure(&v4.content, &prepared.content).unwrap());
}

/// 记录展开后超过 V4 的总量，V5 只按不重复的正文计算
#[tokio::test]
async fn a_library_beyond_v4_is_published_as_v5_and_restored_exactly() {
    let lyric = |index: usize| {
        (0..600)
            .map(|line| {
                format!(
                    "[{:02}:{:02}.00]第 {index} 首第 {line} 句",
                    line / 60,
                    line % 60
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let songs: Vec<_> = (1..=400)
        .map(|index| SyncSong {
            id: index.to_string(),
            name: format!("歌曲{index}"),
            album: "netease".into(),
            matched_lyric: Some(lyric(index)),
            matched_translated_lyric: Some(lyric(index)),
            matched_romanized_lyric: Some(lyric(index)),
            original_lyric: Some(lyric(index)),
            original_translated_lyric: Some(lyric(index + 10_000)),
            original_romanized_lyric: Some(lyric(index)),
            lyric_sync_revision: index as i64,
            lyric_sync_edited: Some(true),
            ..Default::default()
        })
        .collect();
    let data = SyncData {
        playlists: vec![playlist(songs)],
        ..Default::default()
    };

    assert!(v4::prepare(&data, None).is_err());
    let prepared = expanded(&data, None);
    assert!(manifest(&prepared).main.raw_bytes < MAX_METADATA_BYTES as i64 / 64);
    let restored = reload(&prepared).await.unwrap().data;
    assert_eq!(json!(restored.playlists), json!(data.playlists));
}

#[tokio::test]
async fn statistics_and_extensions_survive_the_expanded_format() {
    let data = SyncData {
        playback_stats: vec![SyncTrackStat {
            identity_key: "song".into(),
            play_count: 2,
            total_listen_ms: HOUR_MS,
            ..Default::default()
        }],
        extensions: serde_json::Map::from_iter([
            (
                "biliVideoSkipRules".into(),
                json!([{"bvid":"BV1","cid":9,"intervals":[{"startMs":1,"endMs":2}],"modifiedAt":3,"isDeleted":false}]),
            ),
            (
                "dislikeDeletions".into(),
                json!([{"key":"netease:3","kind":"SONG","deletedAt":5}]),
            ),
        ]),
        ..Default::default()
    };
    let restored = reload(&expanded(&data, None)).await.unwrap().data;
    assert_eq!(json!(restored.playback_stats), json!(data.playback_stats));
    for name in ["biliVideoSkipRules", "dislikeDeletions"] {
        assert_eq!(restored.extensions[name], data.extensions[name]);
    }
}

/// 播放、收藏、改歌词都只该上传改动本身。这里模拟一个中等大小的曲库连续同步很多次
#[tokio::test]
async fn everyday_changes_stay_small_and_old_content_is_collected() {
    const ROUNDS: usize = 40;
    fn body(index: usize, edition: usize) -> String {
        let mut seed = digest(format!("{index}/{edition}").as_bytes());
        let mut text = String::new();
        for line in 0..40 {
            seed = digest(seed.as_bytes());
            text.push_str(&format!("[00:{line:02}.00]{}\n", &seed[..40]));
        }
        text
    }
    fn library_song(index: usize) -> SyncSong {
        SyncSong {
            id: (index + 1).to_string(),
            name: format!("歌名 {}", &digest(&index.to_be_bytes())[..16]),
            artist: format!("歌手 {}", index % 97),
            album: "netease".into(),
            cover_url: format!("https://example.com/{}.jpg", digest(&index.to_le_bytes())),
            added_at: 1_700_000_000_000 + index as i64,
            matched_lyric: Some(body(index, 0)),
            lyric_sync_revision: 1,
            lyric_sync_edited: Some(true),
            ..Default::default()
        }
    }
    fn play(song: &SyncSong, at: i64) -> SyncRecentPlay {
        SyncRecentPlay {
            song_id: song.id.clone(),
            song: song.clone(),
            played_at: at,
            device_id: "desktop".into(),
            resume_position_ms: 0,
        }
    }
    let songs: Vec<_> = (0..600).map(library_song).collect();
    let mut data = SyncData {
        recent_plays: (0..100)
            .map(|at| play(&songs[at], 9_000 - at as i64))
            .collect(),
        playlists: vec![playlist(songs.clone())],
        ..Default::default()
    };
    let first = expanded(&data, None);
    let mut remote = reload(&first).await.unwrap();
    let base_bytes: usize = first.objects.values().map(Vec::len).sum();

    // 没有改动时一个对象也不上传，记录完全沿用
    let unchanged = expanded(&remote.data, remote.remote.as_ref());
    assert!(uploads(&unchanged, &remote).is_empty());
    assert_eq!(unchanged.content, first.content);

    // 听一首歌
    data.recent_plays.insert(0, play(&songs[300], 10_000));
    data.recent_plays.pop();
    let played = expanded(&data, remote.remote.as_ref());
    let sizes = uploads(&played, &remote);
    assert_eq!(sizes.len(), 1, "{sizes:?}");
    assert!(sizes[0] < 2_048, "{sizes:?}");

    // 收藏一首歌并带来新歌词：补丁、一组正文、正文池的索引
    let added = library_song(9_000);
    data.playlists[0].songs.insert(0, added);
    let liked = expanded(&data, remote.remote.as_ref());
    let sizes = uploads(&liked, &remote);
    assert!(sizes.len() <= 3, "{sizes:?}");
    assert!(sizes.iter().sum::<usize>() < 8_192, "{sizes:?}");
    remote = reload(&liked).await.unwrap();

    // 连续改很多次歌词：每次上传都远小于整份归档，组数不会一直增长，内容始终正确
    let mut uploaded = 0;
    let mut rebased = 0;
    for round in 1..=ROUNDS {
        let song = &mut data.playlists[0].songs[round * 7];
        song.matched_lyric = Some(body(round * 7, round));
        song.lyric_sync_revision += round as i64;
        data.recent_plays.insert(
            0,
            play(&songs[round * 11 % songs.len()], 10_000 + round as i64),
        );
        data.recent_plays.pop();
        let next = expanded(&data, remote.remote.as_ref());
        uploaded += uploads(&next, &remote).iter().sum::<usize>();
        let before = manifest_of(&remote).main.base.clone();
        remote = reload(&next).await.unwrap();
        rebased += usize::from(manifest_of(&remote).main.base != before);
    }
    assert_eq!(json!(remote.data.playlists), json!(data.playlists));
    assert!(
        uploaded < ROUNDS * base_bytes / 8,
        "{uploaded} of {base_bytes}"
    );
    assert!(rebased <= 4, "{rebased}");
    let pool = &manifest_of(&remote).pool;
    let live: usize = data.playlists[0]
        .songs
        .iter()
        .map(|song| song.matched_lyric.as_ref().unwrap().len())
        .sum();
    assert!(pool.stream.chunks < 24, "{}", pool.stream.chunks);
    assert!(pool.body_bytes < 2 * live as i64);

    // 删掉大部分歌曲之后，旧组随之整理，不再占用对方的读取容量
    data.playlists[0].songs.truncate(50);
    data.recent_plays.clear();
    let trimmed = expanded(&data, remote.remote.as_ref());
    let pool = manifest(&trimmed).pool;
    assert!(pool.body_bytes < live as i64 / 4, "{}", pool.body_bytes);
    let restored = reload(&trimmed).await.unwrap();
    assert_eq!(json!(restored.data.playlists), json!(data.playlists));
}

fn manifest_of(loaded: &LoadedArchive) -> &Manifest {
    &loaded.remote.as_ref().unwrap().manifest
}

/// 补丁超过阈值就重写基线，内容不变的块仍是原来的对象
#[tokio::test]
async fn a_large_change_writes_a_new_base() {
    let mut data = interop_library();
    let remote = reload(&expanded(&data, None)).await.unwrap();
    for (index, song) in data.playlists[0].songs.iter_mut().enumerate() {
        song.name = (0..40_u8)
            .map(|part| digest(&[index as u8, part]))
            .collect();
    }
    let rewritten = expanded(&data, remote.remote.as_ref());
    let value = manifest(&rewritten);
    assert!(value.main.patch.root.is_none());
    assert_ne!(value.main.base, manifest_of(&remote).main.base);
    assert_library(&reload(&rewritten).await.unwrap(), &data);
}

/// Android 写出的情绪原样读回，没有改动时一个字节也不重新上传
#[tokio::test]
async fn moods_written_by_android_are_read_and_republished_unchanged() {
    let (_, remote) = fixture("v5-android-moods").await;
    let local = SyncTrackMood {
        source: "local".into(),
        moods: "sad,700;calm,300".into(),
        bpm: Some(90),
        revision: 6,
        ..Default::default()
    };
    let netease = SyncTrackMood {
        source: "netease".into(),
        moods: "happy,1000".into(),
        tags: "流行\n电子".into(),
        bpm: Some(120),
        subject: Some("9".into()),
        revision: 2,
    };
    let stats = &remote.data.playback_stats;
    assert_eq!(stats.len(), 600);
    let found: Vec<_> = stats
        .iter()
        .filter(|stat| !stat.moods.is_empty())
        .map(|stat| (stat.identity_key.as_str(), stat.moods.clone()))
        .collect();
    assert_eq!(
        found,
        [
            ("track-100", vec![local, netease.clone()]),
            ("track-699", vec![netease]),
        ]
    );

    let republished = expanded(&remote.data, remote.remote.as_ref());
    assert!(uploads(&republished, &remote).is_empty());
    // 合并也不能改动它，否则两台设备会轮流上传
    let merged =
        crate::sync::merge::three_way_merge(&remote.data, &remote.data, 0, &Default::default());
    assert!(!crate::sync::merge::has_data_changed(&remote.data, &merged));

    // 只换一首歌的情绪，只上传一个很小的补丁
    let mut edited = remote.data.clone();
    edited.playback_stats[1].moods = edited.playback_stats[0].moods.clone();
    assert!(crate::sync::merge::has_data_changed(&remote.data, &edited));
    let edition = expanded(&edited, remote.remote.as_ref());
    let patch = uploads(&edition, &remote);
    assert!(!patch.is_empty());
    assert!(patch.iter().sum::<usize>() < 1024, "{patch:?}");
    let reread = reload(&edition).await.unwrap();
    assert_eq!(
        json!(reread.data.playback_stats),
        json!(edited.playback_stats)
    );

    // 只是来源的先后不同，不算有改动
    let mut reordered = remote.data.clone();
    reordered
        .playback_stats
        .iter_mut()
        .for_each(|stat| stat.moods.reverse());
    assert_ne!(
        json!(reordered.playback_stats),
        json!(remote.data.playback_stats)
    );
    assert!(!crate::sync::merge::has_data_changed(
        &remote.data,
        &reordered
    ));
}
