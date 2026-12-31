use super::lyrics::{normalize_lyric_state, require_lyric_capacity, select_lyric_override};
use super::*;

fn usage_open(track_count: i64) -> crate::library::playlist_usage::PlaylistUsageOpen {
    crate::library::playlist_usage::PlaylistUsageOpen {
        key: "netease:7".into(),
        source: "netease".into(),
        id: 7,
        subtype: None,
        name: "Mix".into(),
        cover_url: Some("https://example.test/cover.jpg".into()),
        track_count,
        fid: 0,
        mid: 0,
        browse_id: None,
        playlist_id: None,
        subtitle: None,
    }
}

#[test]
fn playlist_opens_count_this_device_and_add_up_with_other_devices() {
    let mut extensions = serde_json::Map::new();
    assert!(record_playlist_open(
        &mut extensions,
        &usage_open(10),
        "desktop",
        100
    ));
    assert!(record_playlist_open(
        &mut extensions,
        &usage_open(11),
        "desktop",
        200
    ));
    let entry = extensions["playlistUsageStats"][0].clone();
    assert_eq!(
        [
            json_i64(&entry, "openCount"),
            json_i64(&entry, "firstOpenedAt"),
            json_i64(&entry, "lastOpenedAt"),
            json_i64(&entry, "trackCount")
        ],
        [2, 100, 200, 11]
    );
    assert_eq!(entry["counterShards"][0]["deviceId"], "desktop");
    assert_eq!(entry["counterShards"][0]["playCount"], 2);
    crate::sync::archive::prepare(
        &SyncData {
            extensions: extensions.clone(),
            ..Default::default()
        },
        None,
        None,
    )
    .expect("the record must satisfy the strict archive schema");

    let mut android = entry.clone();
    android["counterShards"] = serde_json::json!([{"deviceId": "android", "epochStartedAt": 0, "totalListenMs": 0, "playCount": 3, "firstPlayedAt": 50, "lastPlayedAt": 60}]);
    android["openCount"] = 3.into();
    android["lastOpenedAt"] = 60.into();
    let remote = serde_json::Map::from_iter([(
        "playlistUsageStats".to_string(),
        serde_json::json!([android]),
    )]);
    let merged = merge_extensions(&extensions, &remote);
    assert_eq!(
        json_i64(&merged["playlistUsageStats"][0], "openCount"),
        5,
        "opens on both devices add up"
    );

    assert!(
        record_playlist_open(&mut extensions, &usage_open(0), "desktop", 300),
        "an emptied playlist is removed"
    );
    assert!(extensions["playlistUsageStats"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(!record_playlist_open(
        &mut extensions,
        &usage_open(0),
        "desktop",
        400
    ));
}

#[test]
fn local_playlist_plays_count_the_total_and_the_day_on_this_device() {
    let day = 86_400_000;
    let mut extensions = serde_json::Map::new();
    assert!(record_local_playlist_play(
        &mut extensions,
        7,
        day,
        "desktop",
        day + 100
    ));
    assert!(record_local_playlist_play(
        &mut extensions,
        7,
        day,
        "desktop",
        day + 200
    ));
    assert!(record_local_playlist_play(
        &mut extensions,
        7,
        2 * day,
        "desktop",
        2 * day + 100
    ));
    assert!(!record_local_playlist_play(
        &mut extensions,
        0,
        day,
        "desktop",
        day
    ));
    let stat = extensions["localPlaylistPlaybackStats"][0].clone();
    assert_eq!(
        [
            json_i64(&stat, "totalPlayCount"),
            json_i64(&stat, "firstPlayedAt"),
            json_i64(&stat, "lastPlayedAt")
        ],
        [3, day + 100, 2 * day + 100]
    );
    let buckets: Vec<(i64, i64)> = extensions["localPlaylistPlaybackBuckets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|bucket| {
            (
                json_i64(bucket, "dayStartAt"),
                json_i64(bucket, "playCount"),
            )
        })
        .collect();
    assert_eq!(buckets, [(day, 2), (2 * day, 1)]);
    crate::sync::archive::prepare(
        &SyncData {
            extensions: extensions.clone(),
            ..Default::default()
        },
        None,
        None,
    )
    .expect("the records must satisfy the strict archive schema");

    let mut android = stat.clone();
    android["counterShards"] = serde_json::json!([{"deviceId": "android", "epochStartedAt": 0, "totalListenMs": 0, "playCount": 4, "firstPlayedAt": 10, "lastPlayedAt": 20}]);
    android["totalPlayCount"] = 4.into();
    let remote = serde_json::Map::from_iter([(
        "localPlaylistPlaybackStats".to_string(),
        serde_json::json!([android]),
    )]);
    let merged = merge_extensions(&extensions, &remote);
    assert_eq!(
        json_i64(&merged["localPlaylistPlaybackStats"][0], "totalPlayCount"),
        7,
        "plays on both devices add up"
    );
}

#[test]
fn reopening_a_playlist_removed_elsewhere_starts_a_record_that_survives_the_merge() {
    let mut extensions = serde_json::Map::from_iter([
        (
            "playlistUsageDeletions".to_string(),
            serde_json::json!([{"playlistKey": "netease:7", "deletionTokens": [{"deviceId": "android", "counter": 4}], "deletedAt": 90}]),
        ),
        (
            "playlistUsageStats".to_string(),
            serde_json::json!([{"playlistKey": "netease:7", "source": "netease", "id": 7, "name": "Old", "trackCount": 5, "firstOpenedAt": 10, "lastOpenedAt": 20, "openCount": 9, "counterBaseOpenCount": 9, "counterShards": [], "fid": 0, "mid": 0, "observedDeletionTokens": []}]),
        ),
    ]);
    assert!(record_playlist_open(
        &mut extensions,
        &usage_open(10),
        "desktop",
        100
    ));
    let entry = &extensions["playlistUsageStats"][0];
    assert_eq!(
        json_i64(entry, "openCount"),
        1,
        "counts from before the removal are dropped"
    );
    assert_eq!(
        entry["observedDeletionTokens"],
        serde_json::json!([{"deviceId": "android", "counter": 4}])
    );
    let merged = merge_extensions(&extensions, &serde_json::Map::new());
    assert_eq!(merged["playlistUsageStats"].as_array().unwrap().len(), 1);
}

#[test]
fn lyric_versions_reset_and_utf16_ties_match_android_independent_of_input_order() {
    let unknown = SyncSong {
        id: "1".into(),
        lyric_sync_revision: 5,
        ..Default::default()
    };
    assert_eq!(normalize_lyric_state(&unknown).lyric_sync_revision, 0);
    let edit = SyncSong {
        id: "1".into(),
        lyric_sync_edited: Some(true),
        lyric_sync_revision: 7,
        matched_lyric: Some("edit".into()),
        ..Default::default()
    };
    let reset = SyncSong {
        id: "1".into(),
        lyric_sync_edited: Some(false),
        lyric_sync_revision: 7,
        ..Default::default()
    };
    let supplementary = SyncSong {
        matched_lyric: Some("\u{10000}".into()),
        ..edit.clone()
    };
    let bmp = SyncSong {
        matched_lyric: Some("\u{e000}\u{e000}".into()),
        ..edit.clone()
    };
    for (first, second) in [
        (supplementary.clone(), bmp.clone()),
        (bmp.clone(), supplementary.clone()),
    ] {
        let mut registry = HashMap::new();
        select_lyric_override(&mut registry, first);
        select_lyric_override(&mut registry, second);
        assert_eq!(
            registry.values().next().unwrap().matched_lyric,
            bmp.matched_lyric
        );
    }
    for songs in [vec![edit.clone(), reset.clone()], vec![reset, edit]] {
        let mut registry = HashMap::new();
        for song in songs {
            select_lyric_override(&mut registry, normalize_lyric_state(&song));
        }
        assert_eq!(
            registry.values().next().unwrap().lyric_sync_edited,
            Some(false)
        );
        assert!(registry.values().next().unwrap().matched_lyric.is_none());
    }
}

/// 两端对同一组冲突必须选出同一首，否则会轮流用自己的结果覆盖对方
#[test]
fn song_conflicts_resolve_in_the_same_order_as_android() {
    let song = SyncSong {
        id: "1".into(),
        album: "netease".into(),
        sync_metadata_version: CURRENT_SYNC_METADATA_VERSION,
        ..Default::default()
    };
    let named = |name: &str| SyncSong {
        name: name.into(),
        ..song.clone()
    };
    let romanized = |text: &str| SyncSong {
        matched_romanized_lyric: Some(text.into()),
        ..song.clone()
    };
    for (loser, winner) in [
        (named("\u{10000}"), named("\u{e000}\u{e000}")),
        (romanized("a"), romanized("b")),
        (song.clone(), romanized("")),
    ] {
        let expected = canonical_payload_key(&winner);
        assert!(expected >= canonical_payload_key(&loser));
        for songs in [[&loser, &winner], [&winner, &loser]] {
            let merged = merge_songs_with_deterministic_payload(
                std::slice::from_ref(songs[0]),
                std::slice::from_ref(songs[1]),
            );
            assert_eq!(merged.len(), 1);
            assert_eq!(canonical_payload_key(&merged[0]), expected);
        }
    }
}

#[test]
fn latest_lyric_survives_older_selected_display_metadata_and_registry_stays_minimal() {
    let mut local = sync_data(vec![playlist(vec![SyncSong {
        id: "1".into(),
        name: "desktop title".into(),
        added_at: 20,
        sync_metadata_version: 1,
        lyric_sync_edited: Some(true),
        lyric_sync_revision: 2,
        matched_lyric: Some("old".into()),
        ..Default::default()
    }])]);
    let mut remote = local.clone();
    local.playlists[0].modified_at = 30;
    remote.playlists[0].modified_at = 10;
    remote.playlists[0].songs[0].lyric_sync_revision = 3;
    remote.playlists[0].songs[0].matched_lyric = Some("new\n".into());
    let merged = three_way_merge(&local, &remote, 0, &SyncBase::default());
    assert_eq!(
        merged.playlists[0].songs[0].matched_lyric.as_deref(),
        Some("new\n")
    );
    assert_eq!(merged.extensions["lyricOverrides"][0]["name"], "");
    assert_eq!(merged.extensions["lyricOverrides"][0]["addedAt"], 0);
}

const CANDIDATES: &str = "_legacyLyricCandidates";

fn candidates(data: &SyncData) -> Vec<SyncSong> {
    data.extensions
        .get(CANDIDATES)
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .map(|value| serde_json::from_value(value.clone()).unwrap())
        .collect()
}

fn with_override(song: &SyncSong) -> SyncData {
    let mut data = sync_data(Vec::new());
    data.extensions
        .insert("lyricOverrides".into(), serde_json::json!([song]));
    data
}

/// 由旧歌词归一化来的登记条目是那份全文唯一的保存处，落选后要回到候选名单
#[test]
fn registry_text_of_unknown_origin_survives_being_replaced() {
    let mut legacy = edited_lyrics(1, "旧歌词");
    legacy.matched_lyric_source = Some("CLOUD_MUSIC".into());
    let edited = edited_lyrics(50, "新歌词");
    for (local, remote) in [(&legacy, &edited), (&edited, &legacy)] {
        let merged = three_way_merge(
            &with_override(local),
            &with_override(remote),
            0,
            &SyncBase::default(),
        );
        assert_eq!(
            merged.extensions["lyricOverrides"][0]["matchedLyric"],
            "新歌词"
        );
        let kept = candidates(&merged);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].matched_lyric, legacy.matched_lyric);
        assert_eq!(kept[0].matched_lyric_source, legacy.matched_lyric_source);
        assert_eq!(
            (kept[0].lyric_sync_edited, kept[0].lyric_sync_revision),
            (None, 0)
        );
        let again = three_way_merge(&merged, &merged, 0, &SyncBase::default());
        assert!(!has_data_changed(&merged, &again));
    }

    // 登记表里仍有同样内容时不必再存一份；确认过的新版本被替换也不属于旧歌词
    let unchanged = three_way_merge(
        &with_override(&legacy),
        &with_override(&legacy),
        0,
        &SyncBase::default(),
    );
    assert!(candidates(&unchanged).is_empty());
    let replaced = three_way_merge(
        &with_override(&edited),
        &with_override(&edited_lyrics(60, "更新的歌词")),
        0,
        &SyncBase::default(),
    );
    assert!(candidates(&replaced).is_empty());

    let mut extensions = with_override(&legacy).extensions;
    record_lyric_override(&mut extensions, &edited, &UntouchedLyrics::default()).unwrap();
    assert_eq!(extensions[CANDIDATES].as_array().unwrap().len(), 1);
}

/// 登记表里空缺的匹配歌词可能是用户清掉的，和补全后的内容不是同一种状态
#[test]
fn a_confirmed_empty_field_is_not_treated_as_a_missing_one() {
    let mut cleared = edited_lyrics(1, "");
    cleared.matched_lyric = None;
    cleared.original_lyric = Some("原词".into());
    let mut filled = cleared.clone();
    filled.matched_lyric = cleared.original_lyric.clone();
    let mut registry = with_override(&cleared);
    registry.extensions["lyricOverrides"] = serde_json::json!([cleared, filled]);

    converge_lyrics(&mut registry, false).unwrap();

    let chosen: SyncSong =
        serde_json::from_value(registry.extensions["lyricOverrides"][0].clone()).unwrap();
    assert_eq!(chosen.matched_lyric, filled.matched_lyric);
    let kept = candidates(&registry);
    assert_eq!(kept.len(), 1, "the losing state must stay recoverable");
    assert!(kept[0].matched_lyric.is_none());
}

#[test]
fn candidates_are_deduplicated_by_the_state_they_would_merge_into() {
    let missing = SyncSong {
        id: "1".into(),
        album: "netease".into(),
        original_lyric: Some("原词".into()),
        ..Default::default()
    };
    let filled = SyncSong {
        name: "展示字段不影响歌词".into(),
        added_at: 9,
        matched_lyric: missing.original_lyric.clone(),
        ..missing.clone()
    };
    let empty = SyncSong {
        matched_lyric: Some(String::new()),
        ..missing.clone()
    };
    let sourced = SyncSong {
        matched_lyric_source: Some("QQ_MUSIC".into()),
        ..missing.clone()
    };
    let other = SyncSong {
        id: "2".into(),
        ..missing.clone()
    };
    let retained = |songs: &[&SyncSong]| {
        let mut extensions = serde_json::Map::new();
        crate::sync::archive::retain_legacy_lyrics(&mut extensions, songs.iter().copied()).unwrap();
        extensions[CANDIDATES].clone()
    };

    let kept = retained(&[&missing, &filled, &empty, &sourced, &other]);
    assert_eq!(kept.as_array().unwrap().len(), 4);
    assert_eq!(
        kept,
        retained(&[&other, &sourced, &empty, &filled, &missing]),
        "the kept copy must not depend on the input order"
    );
}

#[test]
fn legacy_bilibili_lyric_reference_restores_the_committed_override() {
    let committed = SyncSong {
        id: "1".into(),
        album: "Bilibili|123|BVtest".into(),
        channel_id: Some("bilibili".into()),
        audio_id: Some("BVtest".into()),
        lyric_sync_edited: Some(true),
        lyric_sync_revision: 10,
        matched_lyric: Some("committed\n".into()),
        original_lyric: Some("original\n".into()),
        ..Default::default()
    };
    let reference = SyncSong {
        sub_audio_id: Some("123".into()),
        matched_lyric: None,
        original_lyric: None,
        lyric_sync_revision: 9,
        ..committed.clone()
    };
    let mut data = sync_data(vec![playlist(vec![reference.clone()])]);
    data.extensions
        .insert("lyricOverrides".into(), serde_json::json!([committed]));
    converge_lyrics(&mut data, true).unwrap();
    let restored = &data.playlists[0].songs[0];
    assert_eq!(restored.matched_lyric.as_deref(), Some("committed\n"));
    assert_eq!(restored.original_lyric.as_deref(), Some("original\n"));
    assert_eq!(restored.lyric_sync_revision, 10);
    assert_eq!(
        data.extensions["lyricOverrides"].as_array().unwrap().len(),
        1
    );

    for invalid in [
        Vec::new(),
        vec![SyncSong {
            sub_audio_id: Some("124".into()),
            ..committed.clone()
        }],
        vec![SyncSong {
            lyric_sync_revision: 8,
            ..committed.clone()
        }],
    ] {
        let mut data = sync_data(vec![playlist(vec![reference.clone()])]);
        data.extensions
            .insert("lyricOverrides".into(), serde_json::json!(invalid));
        let error = converge_lyrics(&mut data, true).unwrap_err();
        assert!(error
            .to_string()
            .contains("Sync lyric reference has no committed override"));
    }
}

/// 一份归档只存一段长歌词，几千条播放记录却会让它在内存里各复制一份，要在复制之前拒绝
#[test]
fn lyrics_copied_to_every_entry_are_counted_before_copying() {
    let committed = SyncSong {
        id: "1".into(),
        album: "netease".into(),
        matched_lyric: Some("词".repeat(512 * 1024 / 3)),
        original_lyric: Some(String::new()),
        lyric_sync_revision: 3,
        lyric_sync_edited: Some(true),
        ..Default::default()
    };
    let reference = SyncSong {
        matched_lyric: None,
        original_lyric: None,
        ..committed.clone()
    };
    let with_entries = |plays: usize| {
        let mut data = sync_data(vec![playlist(vec![reference.clone()])]);
        data.recent_plays = (0..plays)
            .map(|at| SyncRecentPlay {
                song_id: "1".into(),
                song: reference.clone(),
                played_at: at as i64,
                device_id: "desktop".into(),
                resume_position_ms: 0,
            })
            .collect();
        data.extensions
            .insert("lyricOverrides".into(), serde_json::json!([committed]));
        data
    };
    let error = converge_lyrics(&mut with_entries(2_048), true).unwrap_err();
    assert!(error.to_string().contains("sync capacity"), "{error}");

    let mut data = with_entries(3);
    let overrides = HashMap::from([(committed.identity().stable_key(), committed.clone())]);
    let total = 4 * committed.matched_lyric.as_ref().unwrap().len();
    assert!(require_lyric_capacity(&data, &overrides, total).is_ok());
    assert!(require_lyric_capacity(&data, &overrides, total - 1).is_err());
    converge_lyrics(&mut data, true).unwrap();
    assert!(data
        .recent_plays
        .iter()
        .all(|play| play.song.matched_lyric == committed.matched_lyric));
}

#[test]
fn bili_skip_merge_applies_android_interval_limit_before_merging() {
    let intervals: Vec<_> = (0..102)
        .map(|start| serde_json::json!({"startMs": start, "endMs": start + 1}))
        .collect();
    let local = serde_json::Map::from_iter([(
        "biliVideoSkipRules".into(),
        serde_json::json!([{
            "bvid": "BVtest", "cid": 9, "intervals": intervals, "modifiedAt": 10, "isDeleted": false
        }]),
    )]);
    let merged = merge_extensions(&local, &serde_json::Map::new());
    assert_eq!(
        merged["biliVideoSkipRules"][0]["intervals"],
        serde_json::json!([{"startMs": 0, "endMs": 100}])
    );
}

#[test]
fn bili_skip_rules_converge_in_both_directions_and_tombstones_survive() {
    let active = serde_json::json!({"bvid":"BVtest","cid":9,"intervals":[{"startMs":10,"endMs":20}],"modifiedAt":10,"isDeleted":false});
    let mut adjacent = active.clone();
    adjacent["intervals"] = serde_json::json!([{"startMs":20,"endMs":30}]);
    let deleted = serde_json::json!({"bvid":"BVtest","cid":10,"intervals":[],"modifiedAt":11,"isDeleted":true});
    let local = serde_json::Map::from_iter([(
        "biliVideoSkipRules".into(),
        serde_json::json!([active, deleted.clone()]),
    )]);
    let remote = serde_json::Map::from_iter([(
        "biliVideoSkipRules".into(),
        serde_json::json!([adjacent, {"bvid":"BVtest","cid":10,"intervals":[{"startMs":0,"endMs":1}],"modifiedAt":10,"isDeleted":false}]),
    )]);
    let merged = merge_extensions(&local, &remote);
    assert_eq!(merged, merge_extensions(&remote, &local));
    assert_eq!(
        merged["biliVideoSkipRules"][0]["intervals"],
        serde_json::json!([{"startMs":10,"endMs":30}])
    );
    assert_eq!(merged["biliVideoSkipRules"][1], deleted);
    assert_eq!(merge_extensions(&merged, &merged), merged);
}

#[test]
fn usage_deletion_proofs_are_checked_per_candidate_before_union() {
    let deletion = serde_json::json!({"playlistKey":"key","deletionTokens":[{"deviceId":"a","counter":1},{"deviceId":"b","counter":1}],"deletedAt":10});
    let left = serde_json::json!({"playlistKey":"key","openCount":1,"observedDeletionTokens":[{"deviceId":"a","counter":1}]});
    let right = serde_json::json!({"playlistKey":"key","openCount":2,"observedDeletionTokens":[{"deviceId":"b","counter":1}]});
    let local = serde_json::Map::from_iter([
        ("playlistUsageStats".into(), serde_json::json!([left])),
        (
            "playlistUsageDeletions".into(),
            serde_json::json!([deletion]),
        ),
    ]);
    let remote =
        serde_json::Map::from_iter([("playlistUsageStats".into(), serde_json::json!([right]))]);
    assert!(merge_extensions(&local, &remote)["playlistUsageStats"]
        .as_array()
        .unwrap()
        .is_empty());
}

#[test]
fn local_playlist_aggregate_is_lifted_to_all_day_buckets_without_losing_shards() {
    let local = serde_json::Map::from_iter([(
        "localPlaylistPlaybackStats".into(),
        serde_json::json!([{"playlistId":1,"totalPlayCount":1,"firstPlayedAt":30,"lastPlayedAt":40,"counterShards":[{"deviceId":"phone","epochStartedAt":1,"playCount":1,"firstPlayedAt":30,"lastPlayedAt":40}]}]),
    )]);
    let remote = serde_json::Map::from_iter([(
        "localPlaylistPlaybackBuckets".into(),
        serde_json::json!([{"playlistId":1,"dayStartAt":1,"playCount":3,"firstPlayedAt":10,"lastPlayedAt":20},{"playlistId":1,"dayStartAt":2,"playCount":4,"firstPlayedAt":50,"lastPlayedAt":60},{"playlistId":2,"dayStartAt":1,"playCount":5,"firstPlayedAt":2,"lastPlayedAt":4}]),
    )]);
    for merged in [
        merge_extensions(&local, &remote),
        merge_extensions(&remote, &local),
    ] {
        assert_eq!(merged["localPlaylistPlaybackStats"][0]["totalPlayCount"], 7);
        assert_eq!(merged["localPlaylistPlaybackStats"][0]["firstPlayedAt"], 10);
        assert_eq!(merged["localPlaylistPlaybackStats"][0]["lastPlayedAt"], 60);
        assert_eq!(
            merged["localPlaylistPlaybackStats"][0]["counterShards"][0]["deviceId"],
            "phone"
        );
        assert_eq!(merged["localPlaylistPlaybackStats"][1]["playlistId"], 2);
        assert_eq!(merged["localPlaylistPlaybackStats"][1]["totalPlayCount"], 5);
    }
}

#[test]
fn remote_phone_reorder_keeps_remote_added_at_values_and_order() {
    let mut local = playlist(vec![song("1", 300), song("2", 200), song("3", 100)]);
    local.modified_at = 100;
    let mut remote = playlist(vec![song("3", 900), song("1", 899), song("2", 898)]);
    remote.modified_at = 300;

    let merged = three_way_merge(
        &sync_data(vec![local]),
        &sync_data(vec![remote]),
        200,
        &SyncBase::default(),
    );

    assert_eq!(
        merged.playlists[0]
            .songs
            .iter()
            .map(|song| song.id.as_str())
            .collect::<Vec<_>>(),
        vec!["3", "1", "2"]
    );
    assert_eq!(
        merged.playlists[0]
            .songs
            .iter()
            .map(|song| song.added_at)
            .collect::<Vec<_>>(),
        vec![900, 899, 898]
    );
}

#[test]
fn local_desktop_reorder_keeps_local_added_at_values_and_order() {
    let mut local = playlist(vec![song("2", 900), song("3", 899), song("1", 898)]);
    local.modified_at = 300;
    let mut remote = playlist(vec![song("1", 300), song("2", 200), song("3", 100)]);
    remote.modified_at = 100;

    let merged = three_way_merge(
        &sync_data(vec![local]),
        &sync_data(vec![remote]),
        200,
        &SyncBase::default(),
    );

    assert_eq!(
        merged.playlists[0]
            .songs
            .iter()
            .map(|song| song.id.as_str())
            .collect::<Vec<_>>(),
        vec!["2", "3", "1"]
    );
    assert_eq!(
        merged.playlists[0]
            .songs
            .iter()
            .map(|song| song.added_at)
            .collect::<Vec<_>>(),
        vec![900, 899, 898]
    );
}

#[test]
fn missing_created_at_does_not_replace_valid_timestamp() {
    let mut local = playlist(Vec::new());
    local.created_at = 100;
    let mut remote = local.clone();
    remote.created_at = 0;

    let merged = three_way_merge(
        &sync_data(vec![local]),
        &sync_data(vec![remote]),
        0,
        &SyncBase::default(),
    );

    assert_eq!(merged.playlists[0].created_at, 100);
}

#[test]
fn merge_preserves_remote_added_at_when_desktop_local_lacks_it() {
    let local_song = song("42", 0);
    let remote_song = song("42", 500);
    let base_key = remote_song.identity().stable_key();
    let base = songs_synced_before(&[base_key]);
    let merged = three_way_merge(
        &sync_data(vec![playlist(vec![local_song])]),
        &sync_data(vec![playlist(vec![remote_song])]),
        100,
        &base,
    );
    assert_eq!(merged.playlists[0].songs[0].added_at, 500);
}

#[test]
fn local_deleted_song_is_not_resurrected_from_remote() {
    let deleted_song = song("42", 500);
    let base = songs_synced_before(&[deleted_song.identity().stable_key()]);
    let merged = three_way_merge(
        &sync_data(vec![playlist(Vec::new())]),
        &sync_data(vec![playlist(vec![deleted_song])]),
        100,
        &base,
    );
    assert!(merged.playlists[0].songs.is_empty());
}

#[test]
fn remote_deleted_song_is_not_resurrected_from_local() {
    let deleted_song = song("42", 500);
    let base = songs_synced_before(&[deleted_song.identity().stable_key()]);
    let merged = three_way_merge(
        &sync_data(vec![playlist(vec![deleted_song])]),
        &sync_data(vec![playlist(Vec::new())]),
        100,
        &base,
    );
    assert!(merged.playlists[0].songs.is_empty());
}

#[test]
fn playlist_deletion_tombstone_is_preserved() {
    let active = playlist(Vec::new());
    let mut deleted = active.clone();
    deleted.is_deleted = true;
    deleted.modified_at = 200;
    let merged = three_way_merge(
        &sync_data(vec![active]),
        &sync_data(vec![deleted]),
        100,
        &SyncBase::default(),
    );
    assert!(merged.playlists[0].is_deleted);
    assert!(merged.playlists[0].songs.is_empty());
}

fn edited_lyrics(revision: i64, text: &str) -> SyncSong {
    SyncSong {
        lyric_sync_edited: Some(true),
        lyric_sync_revision: revision,
        matched_lyric: Some(text.into()),
        ..song("1", 10)
    }
}

/// 回归：同步前就在播放的那份歌词修订号较旧，手机的时钟又快，电脑上刚改的歌词下次同步就被手机的盖掉
#[test]
fn a_recorded_lyric_edit_is_newer_than_every_edit_known_here() {
    let mut extensions = serde_json::Map::new();
    let mut record = |revision, text| {
        record_lyric_override(
            &mut extensions,
            &edited_lyrics(revision, text),
            &UntouchedLyrics::default(),
        )
        .unwrap();
        let stored = extensions["lyricOverrides"].as_array().unwrap();
        assert_eq!(stored.len(), 1);
        let revision = stored[0]["lyricSyncRevision"].as_i64().unwrap();
        (
            stored[0]["matchedLyric"].as_str().unwrap().to_string(),
            revision,
        )
    };
    assert_eq!(record(1_600, "phone"), ("phone".into(), 1_600));
    assert_eq!(record(1_000, "desk"), ("desk".into(), 1_601));
    assert_eq!(record(1_000, "desk"), ("desk".into(), 1_601), "not an edit");
    assert_eq!(record(2_000, "later"), ("later".into(), 2_000));

    record_lyric_override(
        &mut extensions,
        &edited_lyrics(1_000, "desk"),
        &UntouchedLyrics::default(),
    )
    .unwrap();
    let local = SyncData {
        extensions,
        ..sync_data(vec![playlist(vec![edited_lyrics(1_000, "desk")])])
    };
    let remote = sync_data(vec![playlist(vec![edited_lyrics(2_000, "later")])]);
    for (first, second) in [(&local, &remote), (&remote, &local)] {
        let merged = three_way_merge(first, second, 0, &SyncBase::default());
        let lyric = &merged.playlists[0].songs[0].matched_lyric;
        assert_eq!(lyric.as_deref(), Some("desk"));
    }
}

/// 回归：播放中的那份还没收到手机刚加的音译，在电脑上只改原文，两边的音译都没了
#[test]
fn editing_only_the_words_keeps_the_romanized_lyric_from_another_device() {
    let with_romanized = |romanized: &str| SyncSong {
        matched_romanized_lyric: Some(romanized.into()),
        ..edited_lyrics(1_600, "phone")
    };
    let mut extensions = serde_json::Map::new();
    record_lyric_override(
        &mut extensions,
        &with_romanized("romaji"),
        &UntouchedLyrics::default(),
    )
    .unwrap();
    record_lyric_override(
        &mut extensions,
        &edited_lyrics(1_000, "desk"),
        &UntouchedLyrics {
            keeps: vec![LyricPart::Romanized],
            shown: Vec::new(),
        },
    )
    .unwrap();
    let stored = extensions["lyricOverrides"][0].clone();
    assert_eq!(stored["matchedLyric"], "desk");
    assert_eq!(stored["matchedRomanizedLyric"], "romaji");
    assert_eq!(stored["lyricSyncRevision"], 1_601);

    // 有意清空音译照样清空
    record_lyric_override(
        &mut extensions,
        &edited_lyrics(1_000, "desk"),
        &UntouchedLyrics::default(),
    )
    .unwrap();
    assert!(extensions["lyricOverrides"][0]["matchedRomanizedLyric"].is_null());
}

/// 回归：桌面放着旧歌词时手机改了原文或翻译，在桌面只改另一项，会把手机改的盖回旧的
#[test]
fn an_edit_leaves_the_parts_it_did_not_touch_to_the_newest_version() {
    let lyrics = |revision, words: Option<&str>, translated: Option<&str>| SyncSong {
        matched_translated_lyric: translated.map(Into::into),
        matched_lyric: words.map(Into::into),
        ..edited_lyrics(revision, "")
    };
    let keeps = |part| UntouchedLyrics {
        keeps: vec![part],
        shown: Vec::new(),
    };
    let shown = |part| UntouchedLyrics {
        keeps: Vec::new(),
        shown: vec![part],
    };
    let phone = lyrics(1_600, Some("phone words"), Some("phone translation"));
    let phone_words = lyrics(1_600, Some("phone words"), None);
    let old_words = lyrics(1_000, Some("old words"), Some("desk translation"));
    let desk = lyrics(1_000, Some("desk"), Some("old translation"));
    for (stored, edit, untouched, expected) in [
        (
            &phone,
            &desk,
            keeps(LyricPart::Translated),
            [Some("desk"), Some("phone translation")],
        ),
        (
            &phone,
            &old_words,
            keeps(LyricPart::Original),
            [Some("phone words"), Some("desk translation")],
        ),
        // 手机上清空了的不会从播放中的旧副本里回来，只是显示出来的则一起存
        (
            &phone_words,
            &desk,
            keeps(LyricPart::Translated),
            [Some("desk"), None],
        ),
        (
            &phone_words,
            &desk,
            shown(LyricPart::Translated),
            [Some("desk"), Some("old translation")],
        ),
        (
            &phone,
            &desk,
            shown(LyricPart::Translated),
            [Some("desk"), Some("phone translation")],
        ),
    ] {
        let mut extensions = serde_json::Map::new();
        record_lyric_override(&mut extensions, stored, &UntouchedLyrics::default()).unwrap();
        let saved = record_lyric_override(&mut extensions, edit, &untouched).unwrap();
        let stored = &extensions["lyricOverrides"][0];
        assert_eq!(
            [
                stored["matchedLyric"].as_str(),
                stored["matchedTranslatedLyric"].as_str()
            ],
            expected
        );
        assert_eq!(
            [
                saved.matched_lyric.as_deref(),
                saved.matched_translated_lyric.as_deref()
            ],
            expected
        );
        assert_eq!(stored["lyricSyncRevision"], 1_601);
    }
}

#[test]
fn a_desktop_lyric_edit_after_the_phone_edit_wins_the_merge() {
    let phone = edited_lyrics(5, "phone");
    let desk = edited_lyrics(1_800_000_000_000, "desk");
    for (local, remote) in [(&desk, &phone), (&phone, &desk)] {
        let merged = three_way_merge(
            &sync_data(vec![playlist(vec![local.clone()])]),
            &sync_data(vec![playlist(vec![remote.clone()])]),
            0,
            &SyncBase::default(),
        );
        assert_eq!(
            merged.playlists[0].songs[0].matched_lyric.as_deref(),
            Some("desk")
        );
    }
}

#[test]
fn a_playlist_edited_after_its_deletion_survives_the_merge() {
    let mut tombstone = playlist(Vec::new());
    tombstone.is_deleted = true;
    tombstone.modified_at = 100;
    let mut edited = playlist(vec![song("42", 150)]);
    edited.modified_at = 200;
    for (local, remote) in [(&tombstone, &edited), (&edited, &tombstone)] {
        let merged = three_way_merge(
            &sync_data(vec![local.clone()]),
            &sync_data(vec![remote.clone()]),
            50,
            &SyncBase::default(),
        );
        assert!(
            !merged.playlists[0].is_deleted,
            "the newer live copy wins on either side"
        );
        assert_eq!(merged.playlists[0].songs.len(), 1);
    }
    edited.modified_at = 100;
    let merged = three_way_merge(
        &sync_data(vec![tombstone]),
        &sync_data(vec![edited]),
        50,
        &SyncBase::default(),
    );
    assert!(
        merged.playlists[0].is_deleted,
        "a deletion at the same time as the last edit is kept"
    );
}

#[test]
fn playlist_song_deletion_is_applied() {
    let target = song("42", 100);
    let deletion = SyncPlaylistSongDeletion {
        playlist_id: "1".into(),
        song_id: target.id.clone(),
        album: target.album.clone(),
        deleted_at: 200,
        device_id: "desktop".into(),
        ..Default::default()
    };
    let mut local = sync_data(vec![playlist(vec![target])]);
    local.playlist_song_deletions = vec![deletion];
    let merged = three_way_merge(&local, &SyncData::default(), 0, &SyncBase::default());
    assert!(merged.playlists[0].songs.is_empty());
}

#[test]
fn legacy_added_at_prevents_display_order_migration_from_reviving_deleted_song() {
    let mut target = song("42", 900);
    target.legacy_added_at = Some(100);
    let deletion = SyncPlaylistSongDeletion {
        playlist_id: "1".into(),
        song_id: target.id.clone(),
        album: target.album.clone(),
        deleted_at: 200,
        device_id: "android".into(),
        ..Default::default()
    };

    let remaining = apply_playlist_song_deletions("1", &[target], &[deletion]);

    assert!(remaining.is_empty());
}

#[test]
fn local_primary_does_not_clear_remote_lyrics() {
    let mut local = song("42", 500);
    local.matched_lyric = Some(String::new());
    local.sync_metadata_version = LEGACY_SYNC_METADATA_VERSION;
    let mut remote = song("42", 500);
    remote.matched_lyric = Some("[00:01.00]cloud lyric".into());
    remote.matched_translated_lyric = Some("[00:01.00]translation".into());
    remote.original_lyric = Some("original cloud lyric".into());
    remote.sync_metadata_version = LEGACY_SYNC_METADATA_VERSION;

    let merged = merge_songs(
        &[local],
        &[remote],
        300,
        200,
        true,
        true,
        100,
        false,
        true,
        &HashSet::new(),
        "1",
        &[],
    );

    assert_eq!(
        merged[0].matched_lyric.as_deref(),
        Some("[00:01.00]cloud lyric")
    );
    assert_eq!(
        merged[0].matched_translated_lyric.as_deref(),
        Some("[00:01.00]translation")
    );
    assert_eq!(
        merged[0].original_lyric.as_deref(),
        Some("original cloud lyric")
    );
    assert_eq!(
        merged[0].sync_metadata_version,
        CURRENT_SYNC_METADATA_VERSION
    );
}

#[test]
fn legacy_primary_order_keeps_current_rich_metadata() {
    let mut current = song("42", 100);
    current.matched_lyric = Some("[00:01.00]lyric".into());
    current.custom_name = Some("Custom title".into());
    current.original_name = Some("Original".into());
    let mut legacy_primary = current.clone();
    legacy_primary.name = "Custom title".into();
    legacy_primary.added_at = 900;
    legacy_primary.matched_lyric = None;
    legacy_primary.custom_name = None;
    legacy_primary.original_name = None;
    legacy_primary.sync_metadata_version = LEGACY_SYNC_METADATA_VERSION;

    let merged = merge_songs(
        &[current],
        &[legacy_primary],
        100,
        300,
        false,
        true,
        200,
        false,
        true,
        &HashSet::new(),
        "1",
        &[],
    );

    assert_eq!(merged[0].added_at, 900);
    assert_eq!(merged[0].name, "Song");
    assert_eq!(merged[0].matched_lyric.as_deref(), Some("[00:01.00]lyric"));
    assert_eq!(merged[0].custom_name.as_deref(), Some("Custom title"));
    assert_eq!(
        merged[0].sync_metadata_version,
        CURRENT_SYNC_METADATA_VERSION
    );
}

#[test]
fn current_primary_can_intentionally_clear_metadata() {
    let mut local = song("42", 100);
    local.matched_lyric = Some("[00:01.00]old lyric".into());
    local.custom_name = Some("Old custom title".into());
    let mut remote = local.clone();
    remote.added_at = 200;
    remote.matched_lyric = None;
    remote.custom_name = None;

    let merged = merge_songs(
        &[local],
        &[remote],
        100,
        300,
        false,
        true,
        200,
        false,
        true,
        &HashSet::new(),
        "1",
        &[],
    );

    assert_eq!(merged[0].added_at, 200);
    assert!(merged[0].matched_lyric.is_none());
    assert!(merged[0].custom_name.is_none());
}

#[test]
fn remote_only_change_uses_remote_membership_and_payload() {
    let local_token = SyncCausalToken {
        device_id: "desktop".into(),
        counter: 1,
    };
    let remote_token = SyncCausalToken {
        device_id: "android".into(),
        counter: 1,
    };
    let mut local_match = song("42", 100);
    local_match.name = "Local metadata".into();
    local_match.sync_membership_tokens = vec![local_token.clone()];
    let mut remote_match = local_match.clone();
    remote_match.name = "Remote metadata".into();
    remote_match.sync_membership_tokens = vec![remote_token.clone()];
    let local_only = song("99", 100);

    let merged = merge_songs(
        &[local_match, local_only],
        &[remote_match],
        100,
        200,
        false,
        true,
        150,
        false,
        false,
        &HashSet::new(),
        "1",
        &[],
    );

    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].name, "Remote metadata");
    assert_eq!(
        merged[0].sync_membership_tokens,
        vec![remote_token, local_token]
    );
}

struct SimulatedDevice {
    data: SyncData,
    base: SyncBase,
    last_sync_time: i64,
}

impl SimulatedDevice {
    fn new(songs: Vec<SyncSong>) -> Self {
        Self {
            data: sync_data(vec![playlist(songs)]),
            base: SyncBase::default(),
            last_sync_time: 0,
        }
    }

    /// 与正式同步一样：合并云端、上传、写回本地，再记下基线和本机的完成时间
    fn sync(&mut self, cloud: &mut SyncData, now: i64) {
        self.data = three_way_merge(&self.data, cloud, self.last_sync_time, &self.base);
        *cloud = self.data.clone();
        self.base.songs = self
            .data
            .playlists
            .iter()
            .map(|playlist| {
                let keys = playlist.songs.iter().flat_map(SyncSong::identity_keys);
                (playlist.id.clone(), keys.collect())
            })
            .collect();
        let previous = std::mem::take(&mut self.base.records);
        self.base.records = record_playlists(&self.data.playlists, &Default::default(), previous);
        self.last_sync_time = now;
    }

    fn add(&mut self, added: SyncSong) {
        let playlist = &mut self.data.playlists[0];
        playlist.modified_at = added.added_at;
        playlist.songs.insert(0, added);
    }

    fn delete(&mut self, id: &str, deleted_at: i64, record_tokens: bool) {
        let playlist = &mut self.data.playlists[0];
        let position = playlist.songs.iter().position(|song| song.id == id);
        let removed = playlist.songs.remove(position.unwrap());
        playlist.modified_at = deleted_at;
        let removed_membership_tokens = if record_tokens {
            removed.sync_membership_tokens
        } else {
            Vec::new()
        };
        self.data
            .playlist_song_deletions
            .push(SyncPlaylistSongDeletion {
                playlist_id: "1".into(),
                song_id: removed.id,
                album: removed.album,
                deleted_at,
                device_id: "deleter".into(),
                removed_membership_tokens,
                ..Default::default()
            });
    }

    fn song_ids(&self) -> Vec<&str> {
        let songs = self.data.playlists[0].songs.iter();
        songs.map(|song| song.id.as_str()).collect()
    }
}

fn song_with_token(id: &str, added_at: i64, device_id: &str, counter: i64) -> SyncSong {
    let mut song = song(id, added_at);
    song.sync_membership_tokens = vec![SyncCausalToken {
        device_id: device_id.into(),
        counter,
    }];
    song
}

/// 离线加的歌在另一台设备同步之后才上传：修改时间早于那台设备的上次同步，也不能被当成没有这首歌
#[test]
fn a_song_uploaded_late_survives_the_next_edit_on_another_device() {
    let mut cloud = SyncData::default();
    let mut desktop = SimulatedDevice::new(vec![song_with_token("1", 10, "desktop", 1)]);
    let mut phone = SimulatedDevice::new(Vec::new());
    desktop.sync(&mut cloud, 100);
    phone.sync(&mut cloud, 110);

    phone.add(song_with_token("2", 200, "phone", 1));
    desktop.sync(&mut cloud, 300);
    phone.sync(&mut cloud, 400);
    desktop.add(song_with_token("3", 500, "desktop", 2));
    desktop.sync(&mut cloud, 600);
    assert!(
        desktop.song_ids().contains(&"2"),
        "{:?}",
        desktop.song_ids()
    );

    phone.sync(&mut cloud, 700);
    let published = cloud.clone();
    desktop.sync(&mut cloud, 800);
    assert_eq!(desktop.song_ids().len(), 3);
    assert_eq!(desktop.song_ids(), phone.song_ids());
    assert!(!has_data_changed(&published, &cloud), "both devices settle");
}

/// 没记令牌的删除管不到带令牌的歌，和 Android 一样留下，下次再删就带上令牌了
#[test]
fn a_deleted_song_is_not_revived_from_the_side_that_looks_unchanged() {
    for (record_tokens, expected) in [(true, vec!["1"]), (false, vec!["2", "1"])] {
        let mut cloud = SyncData::default();
        let mut desktop = SimulatedDevice::new(vec![
            song_with_token("1", 10, "desktop", 1),
            song_with_token("2", 20, "desktop", 2),
        ]);
        let mut phone = SimulatedDevice::new(Vec::new());
        desktop.sync(&mut cloud, 100);
        phone.sync(&mut cloud, 110);

        // 删除方上传时云端看着没改过，另一台设备合并时则是本机看着没改过
        desktop.delete("2", 200, record_tokens);
        desktop.sync(&mut cloud, 300);
        assert_eq!(desktop.song_ids(), expected);
        phone.sync(&mut cloud, 400);
        assert_eq!(phone.song_ids(), expected);
    }
}

/// 离线删除、晚上传：另一台设备先改了歌单，记下的令牌仍然能删掉那首歌
#[test]
fn a_deletion_uploaded_late_still_removes_the_song_everywhere() {
    let mut cloud = SyncData::default();
    let mut desktop = SimulatedDevice::new(vec![
        song_with_token("1", 10, "desktop", 1),
        song_with_token("2", 20, "desktop", 2),
    ]);
    let mut phone = SimulatedDevice::new(Vec::new());
    desktop.sync(&mut cloud, 100);
    phone.sync(&mut cloud, 110);

    phone.delete("1", 200, true);
    desktop.sync(&mut cloud, 300);
    phone.sync(&mut cloud, 400);
    desktop.add(song_with_token("3", 500, "desktop", 3));
    desktop.sync(&mut cloud, 600);
    phone.sync(&mut cloud, 700);
    assert_eq!(desktop.song_ids(), ["3", "2"]);
    assert_eq!(desktop.song_ids(), phone.song_ids());
}

/// 固定种子的线性同余序列，只为造出覆盖各种身份、令牌和时间组合的数据
pub(super) struct Sequence(pub(super) u64);

impl Sequence {
    pub(super) fn below(&mut self, limit: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.0 >> 33) % limit
    }

    fn song(&mut self) -> SyncSong {
        let id = self.below(6).to_string();
        let added_at = self.below(12) as i64 * 10;
        let mut song = song(&id, added_at);
        match self.below(5) {
            0 => song.channel_id = Some("bilibili".into()),
            1 => {
                song.channel_id = None;
                song.audio_id = None;
            }
            2 => {
                song.channel_id = None;
                song.audio_id = None;
                song.media_uri = format!("ytmusic://video/{id}");
            }
            3 => song.audio_id = Some(self.below(6).to_string()),
            _ => {}
        }
        song.album = ["netease", "", "Bilibili|7"][self.below(3) as usize].into();
        song.name = ["Song", " song ", "Other"][self.below(3) as usize].into();
        song.sync_membership_tokens = self.tokens();
        song
    }

    fn tokens(&mut self) -> Vec<SyncCausalToken> {
        (0..self.below(3))
            .map(|_| SyncCausalToken {
                device_id: ["a", "b", ""][self.below(3) as usize].into(),
                counter: self.below(4) as i64,
            })
            .collect()
    }

    /// 一半的墓碑对应现有歌曲的某个身份，其余多半谁也不匹配
    fn identity(&mut self, songs: &[SyncSong]) -> SongIdentity {
        let song = songs[self.below(songs.len() as u64) as usize].clone();
        match self.below(4) {
            0 => song.identity(),
            1 | 2 => song.raw_identity(),
            _ => self.song().identity(),
        }
    }
}

fn payloads<T: serde::Serialize>(values: &[T]) -> serde_json::Value {
    serde_json::to_value(values).unwrap()
}

/// 索引只是加速：结果必须与逐条比较完全一致
#[test]
fn indexed_lookups_match_a_full_comparison() {
    let mut sequence = Sequence(7);
    for _ in 0..200 {
        let songs: Vec<SyncSong> = (0..12).map(|_| sequence.song()).collect();
        let others: Vec<SyncSong> = (0..12).map(|_| sequence.song()).collect();
        let lookup = SongLookup::new(&others);
        for song in &songs {
            assert_eq!(
                lookup.contains(song),
                others.iter().any(|other| songs_match(other, song))
            );
        }

        let deletions: Vec<SyncPlaylistSongDeletion> = (0..10)
            .map(|_| {
                let identity = sequence.identity(&songs);
                SyncPlaylistSongDeletion {
                    playlist_id: (1 + sequence.below(2)).to_string(),
                    song_id: identity.id,
                    album: identity.album,
                    media_uri: Some(identity.media_uri),
                    deleted_at: sequence.below(12) as i64 * 10,
                    device_id: "a".into(),
                    removed_membership_tokens: sequence.tokens(),
                }
            })
            .collect();
        let removed: HashSet<SyncCausalToken> = deletions
            .iter()
            .filter(|deletion| deletion.playlist_id == "1")
            .flat_map(|deletion| deletion.removed_membership_tokens.clone())
            .collect();
        let expected: Vec<SyncSong> = songs
            .iter()
            .filter_map(|song| {
                let mut tokens = normalize_sync_causal_tokens(&song.sync_membership_tokens);
                if tokens.is_empty() {
                    let deleted = deletions.iter().any(|deletion| {
                        deletion.matches_song("1", song) && added_at(song) <= deletion.deleted_at
                    });
                    return (!deleted).then(|| song.clone());
                }
                tokens.retain(|token| !removed.contains(token));
                (!tokens.is_empty()).then(|| SyncSong {
                    sync_membership_tokens: tokens,
                    ..song.clone()
                })
            })
            .collect();
        assert_eq!(
            payloads(&apply_playlist_song_deletions("1", &songs, &deletions)),
            payloads(&expected)
        );

        let mut playlists = vec![playlist(songs.clone()), playlist(others.clone())];
        playlists[1].id = "2".into();
        playlists[1].is_deleted = sequence.below(4) == 0;
        let kept = deletions.iter().filter(|deletion| {
            !deletion.removed_membership_tokens.is_empty()
                || !playlists.iter().any(|playlist| {
                    !playlist.is_deleted
                        && playlist.songs.iter().any(|song| {
                            deletion.matches_song(&playlist.id, song)
                                && !normalize_sync_causal_tokens(&song.sync_membership_tokens)
                                    .is_empty()
                                && added_at(song) > deletion.deleted_at
                        })
                })
        });
        let mut kept: Vec<_> = kept
            .map(|deletion| payloads(&[deletion]).to_string())
            .collect();
        let mut pruned: Vec<_> = prune_playlist_song_deletions(&deletions, &playlists)
            .iter()
            .map(|deletion| payloads(&[deletion]).to_string())
            .collect();
        kept.sort();
        pruned.sort();
        assert_eq!(pruned, kept);
    }
}

fn added_at(song: &SyncSong) -> i64 {
    if song.added_at > 0 {
        song.added_at
    } else {
        i64::MIN
    }
}

#[test]
fn indexed_recent_play_deletions_match_a_full_comparison() {
    let mut sequence = Sequence(11);
    for _ in 0..200 {
        let recent: Vec<SyncRecentPlay> = (0..12)
            .map(|_| {
                let song = sequence.song();
                SyncRecentPlay {
                    song_id: song.id.clone(),
                    song,
                    played_at: sequence.below(12) as i64 * 10,
                    device_id: "a".into(),
                    resume_position_ms: 0,
                }
            })
            .collect();
        let songs: Vec<SyncSong> = recent.iter().map(|play| play.song.clone()).collect();
        let deletions: Vec<SyncRecentPlayDeletion> = (0..6)
            .map(|_| {
                let identity = sequence.identity(&songs);
                SyncRecentPlayDeletion {
                    song_id: identity.id,
                    album: identity.album,
                    media_uri: identity.media_uri,
                    deleted_at: sequence.below(12) as i64 * 10,
                    device_id: "a".into(),
                }
            })
            .collect();
        let matches = |deletion: &SyncRecentPlayDeletion, play: &SyncRecentPlay| {
            let key = deletion.identity().stable_key();
            play.song.identity_keys().contains(&key)
        };

        // 每首歌只看最近一次播放，它之后又被删过才消失
        let expected: Vec<_> = merge_recent_plays(&recent, &[], &[])
            .into_iter()
            .filter(|play| {
                !deletions.iter().any(|deletion| {
                    matches(deletion, play) && deletion.deleted_at >= play.played_at
                })
            })
            .collect();
        assert_eq!(
            payloads(&merge_recent_plays(&recent, &[], &deletions)),
            payloads(&expected)
        );

        let kept = deletions.iter().filter(|deletion| {
            recent
                .iter()
                .all(|play| !matches(deletion, play) || play.played_at <= deletion.deleted_at)
        });
        let mut kept: Vec<_> = kept
            .map(|deletion| payloads(&[deletion]).to_string())
            .collect();
        let mut pruned: Vec<_> = prune_recent_play_deletions(&deletions, &recent)
            .iter()
            .map(|deletion| payloads(&[deletion]).to_string())
            .collect();
        kept.sort();
        pruned.sort();
        assert_eq!(pruned, kept);
    }
}

#[test]
fn bridge_aliases_collapse_the_full_membership_component() {
    let token_a = SyncCausalToken {
        device_id: "a".into(),
        counter: 1,
    };
    let token_b = SyncCausalToken {
        device_id: "b".into(),
        counter: 1,
    };
    let mut first = song("1", 100);
    first.sync_membership_tokens = vec![token_a.clone()];
    let mut second = song("2", 100);
    second.sync_membership_tokens = vec![token_b.clone()];
    let mut bridge = first.clone();
    bridge.sync_membership_tokens = vec![token_b.clone()];

    let merged = deduplicate_songs(&[first, second, bridge]);

    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].sync_membership_tokens, vec![token_a, token_b]);
}

#[test]
fn counter_shards_keep_multiple_epochs_in_stable_order() {
    let left = SyncPlaybackCounterShard {
        device_id: "d".into(),
        epoch_started_at: 1,
        play_count: 1,
        ..Default::default()
    };
    let right = SyncPlaybackCounterShard {
        device_id: "d".into(),
        epoch_started_at: 2,
        play_count: 2,
        ..Default::default()
    };
    let merged = merge_counter_shards(&[left], &[right]);
    assert_eq!(
        merged
            .iter()
            .map(|shard| shard.epoch_started_at)
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
}

#[test]
fn data_change_detection_includes_song_metadata_and_deletions() {
    let remote = sync_data(vec![playlist(vec![song("42", 10_000)])]);
    let mut merged = remote.clone();
    merged.playlists[0].songs[0].name = "Changed".into();
    assert!(has_data_changed(&remote, &merged));
}

#[test]
fn playlist_timestamp_only_change_is_not_data_change() {
    let remote = sync_data(vec![playlist(vec![song("42", 10_000)])]);
    let mut merged = remote.clone();
    merged.playlists[0].created_at = 999;
    merged.playlists[0].modified_at = 1_000_000;
    assert!(!has_data_changed(&remote, &merged));
}

#[test]
fn favorite_display_only_fields_are_not_data_change() {
    let remote = SyncData {
        favorite_playlists: vec![SyncFavoritePlaylist {
            id: "7".into(),
            name: "Fav".into(),
            cover_url: "https://a".into(),
            track_count: 1,
            source: "netease".into(),
            songs: vec![song("42", 10)],
            added_time: 1,
            modified_at: 2,
            is_deleted: false,
            sort_order: 3,
            browse_id: Some("B".into()),
            playlist_id: Some("P".into()),
            subtitle: Some("old".into()),
        }],
        ..Default::default()
    };
    let mut merged = remote.clone();
    // 仅展示字段变化不应触发回声上传
    merged.favorite_playlists[0].name = "Fav Renamed".into();
    merged.favorite_playlists[0].cover_url = "https://b".into();
    merged.favorite_playlists[0].added_time = 99;
    merged.favorite_playlists[0].browse_id = Some("B2".into());
    merged.favorite_playlists[0].subtitle = Some("new".into());
    assert!(!has_data_changed(&remote, &merged));

    // 内容字段变化仍应检测
    merged.favorite_playlists[0].sort_order = 4;
    assert!(has_data_changed(&remote, &merged));
}

#[test]
fn favorite_deletion_ties_win_in_both_merge_directions() {
    let deleted = SyncFavoritePlaylist {
        id: "7".into(),
        name: "Deleted favorite".into(),
        cover_url: String::new(),
        source: "netease".into(),
        songs: vec![song("1", 10)],
        track_count: 1,
        added_time: 40,
        modified_at: 100,
        is_deleted: true,
        sort_order: 9,
        browse_id: None,
        playlist_id: None,
        subtitle: None,
    };
    let active = SyncFavoritePlaylist {
        name: "Active favorite".into(),
        songs: vec![song("2", 10)],
        added_time: 80,
        is_deleted: false,
        sort_order: 4,
        ..deleted.clone()
    };

    for (left, right) in [(&active, &deleted), (&deleted, &active)] {
        let merged =
            merge_favorite_playlists(std::slice::from_ref(left), std::slice::from_ref(right));
        assert_eq!(merged.len(), 1);
        let favorite = &merged[0];
        assert!(favorite.is_deleted);
        assert_eq!(favorite.name, "Deleted favorite");
        assert!(favorite.songs.is_empty());
        assert_eq!(favorite.track_count, 0);
        assert_eq!(favorite.modified_at, 100);
        assert_eq!(favorite.added_time, 80);
        assert_eq!(favorite.sort_order, 9);
    }
}

fn favorite_with_songs(modified_at: i64, songs: &[&str]) -> SyncFavoritePlaylist {
    SyncFavoritePlaylist {
        id: "7".into(),
        name: "Saved".into(),
        cover_url: String::new(),
        source: "netease".into(),
        songs: songs.iter().map(|id| song(id, 10)).collect(),
        track_count: songs.len() as i32,
        added_time: 40,
        modified_at,
        is_deleted: false,
        sort_order: 4,
        browse_id: None,
        playlist_id: None,
        subtitle: None,
    }
}

fn favorite_song_ids(favorite: &SyncFavoritePlaylist) -> Vec<&str> {
    favorite.songs.iter().map(|song| song.id.as_str()).collect()
}

#[test]
fn favorite_songs_follow_the_side_that_changed_last() {
    let local = favorite_with_songs(100, &["1", "2", "3"]);
    let remote = favorite_with_songs(200, &["3", "4", "1"]);

    for (left, right, order) in [
        (&local, &remote, ["3", "4", "1", "2"]),
        (&remote, &local, ["3", "4", "1", "2"]),
    ] {
        let merged =
            merge_favorite_playlists(std::slice::from_ref(left), std::slice::from_ref(right));
        assert_eq!(favorite_song_ids(&merged[0]), order);
        assert_eq!(merged[0].modified_at, 200);
    }
}

#[test]
fn favorite_songs_changed_at_the_same_time_settle_on_the_remote_order() {
    let local = favorite_with_songs(100, &["1", "2"]);
    let remote = favorite_with_songs(100, &["2", "1"]);

    let merged =
        merge_favorite_playlists(std::slice::from_ref(&local), std::slice::from_ref(&remote));
    assert_eq!(favorite_song_ids(&merged[0]), ["2", "1"]);
    assert_eq!(merged[0].modified_at, 101);

    // 另一个同步目标还留着旧顺序时听推进过的版本，不再换回去
    let settled = merge_favorite_playlists(&merged, std::slice::from_ref(&local));
    assert_eq!(favorite_song_ids(&settled[0]), ["2", "1"]);
    assert_eq!(settled[0].modified_at, 101);
}

/// 刷新平台歌单得到的歌没有同步过的载荷，仍要整首换掉云端的旧信息（对齐 Android 按身份留第一份）
#[test]
fn a_refreshed_favorite_song_replaces_the_synced_copy() {
    let mut synced = favorite_with_songs(100, &["1"]);
    synced.songs[0].name = "old title".into();
    synced.songs[0].sync_metadata_version = CURRENT_SYNC_METADATA_VERSION;
    let mut refreshed = favorite_with_songs(200, &["1"]);
    refreshed.songs[0].name = "new title".into();
    refreshed.songs[0].sync_metadata_version = LEGACY_SYNC_METADATA_VERSION;

    for (left, right) in [(&synced, &refreshed), (&refreshed, &synced)] {
        let merged =
            merge_favorite_playlists(std::slice::from_ref(left), std::slice::from_ref(right));
        assert_eq!(payloads(&merged[0].songs), payloads(&refreshed.songs));
        let again = merge_favorite_playlists(&merged, &merged);
        assert_eq!(payloads(&again), payloads(&merged));
    }
}

#[test]
fn favorite_songs_in_one_order_keep_their_version() {
    let local = favorite_with_songs(100, &["1", "2"]);
    for remote in [
        favorite_with_songs(100, &["1", "2"]),
        favorite_with_songs(100, &["1", "2", "3"]),
        favorite_with_songs(100, &[]),
    ] {
        let merged =
            merge_favorite_playlists(std::slice::from_ref(&local), std::slice::from_ref(&remote));
        assert_eq!(merged[0].modified_at, 100);
    }
}

#[test]
fn favorite_restore_after_deletion_is_retained() {
    let deleted = SyncFavoritePlaylist {
        id: "7".into(),
        name: String::new(),
        cover_url: String::new(),
        source: "netease".into(),
        songs: Vec::new(),
        track_count: 0,
        added_time: 0,
        modified_at: 100,
        is_deleted: true,
        sort_order: 9,
        browse_id: None,
        playlist_id: None,
        subtitle: None,
    };
    let restored = SyncFavoritePlaylist {
        modified_at: 110,
        is_deleted: false,
        songs: vec![song("2", 110)],
        sort_order: 4,
        ..deleted.clone()
    };
    for (left, right) in [(&restored, &deleted), (&deleted, &restored)] {
        let merged =
            merge_favorite_playlists(std::slice::from_ref(left), std::slice::from_ref(right));
        assert_eq!(merged.len(), 1);
        assert!(!merged[0].is_deleted);
        assert_eq!(merged[0].songs.len(), 1);
        assert_eq!(merged[0].songs[0].id, "2");
        assert_eq!(merged[0].track_count, 1);
        assert_eq!(merged[0].sort_order, 4);
    }
}

#[test]
fn playback_clear_rejects_old_epoch_despite_a_new_last_play() {
    let shard = SyncPlaybackCounterShard {
        device_id: "android".into(),
        epoch_started_at: 0,
        first_played_at: 50,
        last_played_at: 110,
        total_listen_ms: 1_000,
        play_count: 10,
        ..Default::default()
    };
    let stat = SyncTrackStat {
        identity_key: "k".into(),
        first_played_at: 50,
        last_played_at: 110,
        total_listen_ms: 1_000,
        play_count: 10,
        counter_shards: vec![shard],
        ..Default::default()
    };
    let bucket = bucket_from_clear_stat(&stat);

    assert!(merge_playback_stats(std::slice::from_ref(&stat), &[], 100).is_empty());
    assert!(merge_playback_stats(&[], std::slice::from_ref(&stat), 100).is_empty());
    assert!(merge_stat_buckets(std::slice::from_ref(&bucket), &[], 100).is_empty());
    assert!(merge_stat_buckets(&[], std::slice::from_ref(&bucket), 100).is_empty());
}

#[test]
fn playback_clear_recomputes_totals_from_only_current_epoch_shards() {
    let shards = vec![
        SyncPlaybackCounterShard {
            device_id: "old".into(),
            epoch_started_at: 0,
            first_played_at: 50,
            last_played_at: 150,
            total_listen_ms: 1_000,
            play_count: 10,
            ..Default::default()
        },
        SyncPlaybackCounterShard {
            device_id: "cross-clear".into(),
            epoch_started_at: 100,
            first_played_at: 90,
            last_played_at: 145,
            total_listen_ms: 20,
            play_count: 2,
            ..Default::default()
        },
        SyncPlaybackCounterShard {
            device_id: "current-a".into(),
            epoch_started_at: 100,
            first_played_at: 100,
            last_played_at: 130,
            total_listen_ms: 300,
            play_count: 3,
            ..Default::default()
        },
        SyncPlaybackCounterShard {
            device_id: "current-b".into(),
            epoch_started_at: 110,
            first_played_at: 115,
            last_played_at: 140,
            total_listen_ms: 400,
            play_count: 4,
            ..Default::default()
        },
    ];
    let stat = SyncTrackStat {
        identity_key: "k".into(),
        first_played_at: 50,
        last_played_at: 150,
        total_listen_ms: 2_620,
        play_count: 28,
        counter_base_listen_ms: 900,
        counter_base_play_count: 9,
        counter_shards: shards,
        ..Default::default()
    };
    let bucket = bucket_from_clear_stat(&stat);
    let merged = merge_playback_stats(
        std::slice::from_ref(&stat),
        std::slice::from_ref(&stat),
        100,
    );
    let buckets = merge_stat_buckets(
        std::slice::from_ref(&bucket),
        std::slice::from_ref(&bucket),
        100,
    );
    assert_eq!(merged.len(), 1);
    assert_eq!(buckets.len(), 1);
    for (total, count, first, last, base_total, base_count, retained) in [
        (
            merged[0].total_listen_ms,
            merged[0].play_count,
            merged[0].first_played_at,
            merged[0].last_played_at,
            merged[0].counter_base_listen_ms,
            merged[0].counter_base_play_count,
            &merged[0].counter_shards,
        ),
        (
            buckets[0].total_listen_ms,
            buckets[0].play_count,
            buckets[0].first_played_at,
            buckets[0].last_played_at,
            buckets[0].counter_base_listen_ms,
            buckets[0].counter_base_play_count,
            &buckets[0].counter_shards,
        ),
    ] {
        assert_eq!((total, count, first, last), (700, 7, 100, 140));
        assert_eq!((base_total, base_count), (0, 0));
        assert_eq!(retained.len(), 2);
        assert_eq!(retained[0].device_id, "current-a");
        assert_eq!(retained[1].device_id, "current-b");
    }
    let again = merge_playback_stats(&merged, &merged, 100);
    let buckets_again = merge_stat_buckets(&buckets, &buckets, 100);
    assert_eq!((again[0].total_listen_ms, again[0].play_count), (700, 7));
    assert_eq!(again[0].counter_shards.len(), 2);
    assert_eq!(
        (
            buckets_again[0].total_listen_ms,
            buckets_again[0].play_count
        ),
        (700, 7)
    );
    assert_eq!(buckets_again[0].counter_shards.len(), 2);
}

#[test]
fn playback_clear_accepts_legacy_counters_only_when_all_plays_follow_clear() {
    for (first, last, retained) in [
        (50, 110, false),
        (100, 110, true),
        (110, 110, true),
        (100, 99, false),
    ] {
        let stat = SyncTrackStat {
            identity_key: "legacy".into(),
            first_played_at: first,
            last_played_at: last,
            total_listen_ms: 600,
            play_count: 6,
            ..Default::default()
        };
        let bucket = bucket_from_clear_stat(&stat);
        let merged = merge_playback_stats(std::slice::from_ref(&stat), &[], 100);
        let buckets = merge_stat_buckets(std::slice::from_ref(&bucket), &[], 100);
        assert_eq!(!merged.is_empty(), retained, "first={first}, last={last}");
        assert_eq!(!buckets.is_empty(), retained, "first={first}, last={last}");
        if retained {
            assert_eq!((merged[0].total_listen_ms, merged[0].play_count), (600, 6));
            assert_eq!(
                (buckets[0].total_listen_ms, buckets[0].play_count),
                (600, 6)
            );
        }
    }
}

fn bucket_from_clear_stat(stat: &SyncTrackStat) -> SyncPlaybackStatBucket {
    SyncPlaybackStatBucket {
        day_start_at: 0,
        identity_key: stat.identity_key.clone(),
        total_listen_ms: stat.total_listen_ms,
        play_count: stat.play_count,
        first_played_at: stat.first_played_at,
        last_played_at: stat.last_played_at,
        counter_base_listen_ms: stat.counter_base_listen_ms,
        counter_base_play_count: stat.counter_base_play_count,
        counter_shards: stat.counter_shards.clone(),
        ..Default::default()
    }
}

/// 换过顺序必须上传，否则拖动传不到其他设备；系统歌单各端自己固定位置，已删歌单没有位置
#[test]
fn only_an_order_the_user_can_see_is_a_data_change() {
    let named = |id: &str, is_deleted: bool| SyncPlaylist {
        id: id.into(),
        is_deleted,
        ..playlist(Vec::new())
    };
    let remote = sync_data(vec![
        named("-1001", false),
        named("1", false),
        named("2", false),
        named("3", true),
        named("4", true),
    ]);
    let with_order =
        |order: [usize; 5]| sync_data(order.map(|index| remote.playlists[index].clone()).to_vec());

    assert!(has_data_changed(&remote, &with_order([0, 2, 1, 3, 4])));
    assert!(!has_data_changed(&remote, &with_order([4, 1, 3, 2, 0])));
}

/// 远端留着较早的删除时间，两次删除之间的编辑就会让歌单重新出现
#[test]
fn a_later_deletion_time_is_uploaded() {
    let mut deleted = playlist(Vec::new());
    deleted.is_deleted = true;
    let remote = sync_data(vec![deleted.clone()]);
    deleted.modified_at += 100;
    let local = sync_data(vec![deleted]);

    let merged = three_way_merge(&local, &remote, 0, &SyncBase::default());
    assert!(has_data_changed(&remote, &merged));
    let again = three_way_merge(&remote, &merged, 0, &SyncBase::default());
    assert!(!has_data_changed(&merged, &again));
}

#[test]
fn aggregate_stats_never_fall_below_daily_bucket_totals() {
    let stat = SyncTrackStat {
        identity_key: "k".into(),
        total_listen_ms: 900,
        play_count: 876,
        last_played_at: 100,
        ..Default::default()
    };
    let buckets = vec![
        SyncPlaybackStatBucket {
            day_start_at: 0,
            identity_key: "k".into(),
            total_listen_ms: 600,
            play_count: 500,
            last_played_at: 50,
            ..Default::default()
        },
        SyncPlaybackStatBucket {
            day_start_at: MILLIS_PER_DAY,
            identity_key: "k".into(),
            total_listen_ms: 700,
            play_count: 381,
            last_played_at: 100,
            ..Default::default()
        },
    ];

    let lifted = lift_stats_to_bucket_totals(&[stat], &buckets);

    assert_eq!(lifted[0].play_count, 881);
    assert_eq!(lifted[0].total_listen_ms, 1_300);
    // 单调抬升必须幂等, 否则与对端的 max 合并会来回震荡
    let again = lift_stats_to_bucket_totals(&lifted, &buckets);
    assert_eq!(again[0].play_count, 881);
    assert_eq!(again[0].total_listen_ms, 1_300);
}

#[test]
fn archive_merge_preserves_old_buckets_and_all_stats() {
    let mut local = sync_data(vec![]);
    local.playback_stats = (0..2010)
        .map(|index| SyncTrackStat {
            identity_key: format!("key{index}"),
            last_played_at: index,
            ..Default::default()
        })
        .collect();
    local.playback_stat_buckets = vec![
        stat_bucket(MILLIS_PER_DAY, "old"),
        stat_bucket(1000 * MILLIS_PER_DAY, "new"),
    ];
    let merged = three_way_merge(&local, &SyncData::default(), 0, &SyncBase::default());
    assert_eq!(merged.playback_stats.len(), 2010);
    assert_eq!(merged.playback_stat_buckets.len(), 2);
    let again = three_way_merge(&merged, &merged, 0, &SyncBase::default());
    assert_eq!(again.playback_stats.len(), 2010);
    assert_eq!(again.playback_stat_buckets.len(), 2);
}

/// Y2 回归：legacy 迁移合成的 addedAt（无 membership token）不得据此裁墓碑，
/// 否则已删歌会在所有端复活（对齐 Android SyncPlaylistDeletionPolicy P1-1）
#[test]
fn legacy_tombstone_survives_active_song_without_membership_tokens() {
    let active = song("42", 300);
    assert!(active.sync_membership_tokens.is_empty());
    let deletion = SyncPlaylistSongDeletion {
        playlist_id: "1".into(),
        song_id: "42".into(),
        album: "netease".into(),
        deleted_at: 200,
        device_id: "phone".into(),
        ..Default::default()
    };

    let pruned = prune_playlist_song_deletions(&[deletion], &[playlist(vec![active])]);

    assert_eq!(pruned.len(), 1, "无 token 的活跃歌不构成\"重新添加\"证据");
}

#[test]
fn legacy_tombstone_is_pruned_when_readded_song_carries_membership_token() {
    let mut readded = song("42", 300);
    readded.sync_membership_tokens = vec![SyncCausalToken {
        device_id: "desktop".into(),
        counter: 7,
    }];
    let deletion = SyncPlaylistSongDeletion {
        playlist_id: "1".into(),
        song_id: "42".into(),
        album: "netease".into(),
        deleted_at: 200,
        device_id: "phone".into(),
        ..Default::default()
    };

    let pruned = prune_playlist_song_deletions(&[deletion], &[playlist(vec![readded])]);

    assert!(
        pruned.is_empty(),
        "带 token 且 added_at 更晚才算真正重新添加"
    );
}

#[test]
fn counter_shard_totals_saturate_before_overflow() {
    for (listen, count) in [(i64::MAX, 1), (1, i32::MAX)] {
        let local = SyncTrackStat {
            identity_key: "k".into(),
            total_listen_ms: listen,
            play_count: count,
            first_played_at: 100,
            last_played_at: 100,
            counter_shards: vec![SyncPlaybackCounterShard {
                device_id: "desktop".into(),
                total_listen_ms: listen,
                play_count: count,
                first_played_at: 100,
                last_played_at: 100,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut remote = local.clone();
        remote.counter_shards[0].device_id = "android".into();
        let stats = merge_playback_stats(
            std::slice::from_ref(&local),
            std::slice::from_ref(&remote),
            0,
        );
        let buckets = merge_stat_buckets(
            &[bucket_from_clear_stat(&local)],
            &[bucket_from_clear_stat(&remote)],
            0,
        );
        let expected_listen = listen.saturating_add(listen);
        let expected_count = count.saturating_add(count);
        assert_eq!(stats[0].total_listen_ms, expected_listen);
        assert_eq!(stats[0].play_count, expected_count);
        assert_eq!(buckets[0].total_listen_ms, expected_listen);
        assert_eq!(buckets[0].play_count, expected_count);
        assert_eq!(stats[0].counter_shards.len(), 2);
        let again = merge_playback_stats(&stats, &stats, 0);
        assert_eq!(again[0].total_listen_ms, expected_listen);
        assert_eq!(again[0].play_count, expected_count);
    }
}

/// Y3 回归：合并后分片为空时 counter_base 必须归零（对齐 Android），
/// 否则 base=total 与对端的 0 每轮互相"纠正"，回声上传永不收敛
#[test]
fn counter_base_is_zeroed_when_merged_shards_are_empty() {
    let local = SyncTrackStat {
        identity_key: "k".into(),
        total_listen_ms: 900,
        play_count: 9,
        last_played_at: 100,
        ..Default::default()
    };
    let mut remote = local.clone();
    remote.total_listen_ms = 700;
    remote.play_count = 7;
    remote.last_played_at = 90;

    let merged = merge_playback_stats(&[local], &[remote], 0);

    assert_eq!(merged.len(), 1);
    assert_eq!(merged[0].total_listen_ms, 900);
    assert_eq!(merged[0].play_count, 9);
    assert_eq!(merged[0].counter_base_listen_ms, 0);
    assert_eq!(merged[0].counter_base_play_count, 0);
}

/// Y6 回归：双方都改名固定 local-wins（对齐 Android），不再按 modified_at 裁决
#[test]
fn playlist_rename_conflict_prefers_local_when_both_sides_changed() {
    let mut local = playlist(Vec::new());
    local.name = "Local name".into();
    local.modified_at = 300;
    let mut remote = playlist(Vec::new());
    remote.name = "Remote name".into();
    // 远端时间戳更晚（快钟设备）也不能赢
    remote.modified_at = 400;

    let merged = three_way_merge(
        &sync_data(vec![local]),
        &sync_data(vec![remote]),
        200,
        &SyncBase::default(),
    );

    assert_eq!(merged.playlists[0].name, "Local name");
}

/// Y7 回归：已删歌单不参与来源顺序，墓碑统一补在末尾（对齐 Android filterNot）
#[test]
fn deleted_playlists_are_appended_after_active_ones_in_merge_order() {
    let mut tombstone = playlist(Vec::new());
    tombstone.id = "2".into();
    tombstone.is_deleted = true;
    tombstone.modified_at = 300;
    let active = playlist(Vec::new());
    let local = sync_data(vec![tombstone.clone(), active.clone()]);
    let remote = sync_data(vec![tombstone, active]);

    let merged = three_way_merge(&local, &remote, 200, &SyncBase::default());

    assert_eq!(
        merged
            .playlists
            .iter()
            .map(|playlist| (playlist.id.as_str(), playlist.is_deleted))
            .collect::<Vec<_>>(),
        vec![("1", false), ("2", true)],
    );
}

fn stat_bucket(day_start_at: i64, identity_key: &str) -> SyncPlaybackStatBucket {
    SyncPlaybackStatBucket {
        day_start_at,
        identity_key: identity_key.into(),
        play_count: 1,
        last_played_at: day_start_at,
        ..Default::default()
    }
}

/// 上次同步后歌单 "1" 里有这些歌
fn songs_synced_before(keys: &[String]) -> SyncBase {
    SyncBase {
        songs: HashMap::from([("1".to_string(), keys.iter().cloned().collect())]),
        ..Default::default()
    }
}

fn sync_data(playlists: Vec<SyncPlaylist>) -> SyncData {
    SyncData {
        playlists,
        ..Default::default()
    }
}

fn playlist(songs: Vec<SyncSong>) -> SyncPlaylist {
    SyncPlaylist {
        id: "1".into(),
        name: "Playlist".into(),
        songs,
        created_at: 1,
        modified_at: 20,
        is_deleted: false,
        song_order_version: DISPLAY_ORDER_SONG_ORDER_VERSION,
    }
}

fn song(id: &str, added_at: i64) -> SyncSong {
    SyncSong {
        id: id.into(),
        name: "Song".into(),
        album: "netease".into(),
        channel_id: Some("netease".into()),
        audio_id: Some(id.into()),
        added_at,
        sync_metadata_version: CURRENT_SYNC_METADATA_VERSION,
        ..Default::default()
    }
}

fn hour_total(device: &str, epoch: i64, local_hour: i32, total: i64) -> SyncPlaybackHourTotal {
    SyncPlaybackHourTotal {
        device_id: device.into(),
        epoch_started_at: epoch,
        hour_start_at: 0,
        local_hour,
        total_listen_ms: total,
    }
}

// 对齐 Android SyncPlaybackStatsMergePolicyTest「hourly amounts converge …」
#[test]
fn hourly_amounts_converge_across_devices_retries_old_peers_and_clear_epochs() {
    let first = hour_total("phone", 0, 8, 14);
    let later = hour_total("phone", 0, 8, 26);
    let tablet = hour_total("tablet", 0, 8, 26);
    let next_epoch = hour_total("phone", 100, 8, 9);
    let shard = |epoch: i64, listen: i64, first: i64, last: i64| SyncPlaybackCounterShard {
        device_id: "phone".into(),
        epoch_started_at: epoch,
        total_listen_ms: listen,
        play_count: 1,
        first_played_at: first,
        last_played_at: last,
        ..Default::default()
    };
    let local = SyncPlaybackStatBucket {
        identity_key: "song".into(),
        first_played_at: 20,
        last_played_at: 114,
        counter_shards: vec![shard(0, 26, 20, 46), shard(100, 9, 105, 114)],
        hourly_totals: vec![next_epoch.clone(), first],
        ..Default::default()
    };
    let remote = SyncPlaybackStatBucket {
        hourly_totals: vec![tablet.clone(), later.clone()],
        ..local.clone()
    };
    let merge = |a: &SyncPlaybackStatBucket, b: &SyncPlaybackStatBucket, cleared_at: i64| {
        let mut merged =
            merge_stat_buckets(std::slice::from_ref(a), std::slice::from_ref(b), cleared_at);
        assert_eq!(merged.len(), 1);
        merged.remove(0)
    };

    let merged = merge(&local, &remote, 0);
    assert_eq!(
        merged.hourly_totals,
        vec![later, next_epoch.clone(), tablet]
    );
    assert_eq!(
        merge(&remote, &local, 0).hourly_totals,
        merged.hourly_totals
    );
    assert_eq!(
        merge(&merged, &remote, 0).hourly_totals,
        merged.hourly_totals
    );
    let without_hours = SyncPlaybackStatBucket {
        hourly_totals: Vec::new(),
        ..merged.clone()
    };
    assert_eq!(
        merge(&merged, &without_hours, 0).hourly_totals,
        merged.hourly_totals
    );

    let after_clear = merge(&merged, &remote, 100);
    assert_eq!(after_clear.hourly_totals, vec![next_epoch]);
    assert_eq!(after_clear.total_listen_ms, 9);
}

#[test]
fn recorded_bucket_and_shard_dates_merge_to_the_earlier_valid_day() {
    let bucket = |date: Option<&str>, shard_date: Option<&str>| SyncPlaybackStatBucket {
        identity_key: "song".into(),
        play_count: 1,
        last_played_at: 10,
        recorded_local_date: date.map(Into::into),
        counter_shards: vec![SyncPlaybackCounterShard {
            device_id: "phone".into(),
            play_count: 1,
            first_played_at: 10,
            last_played_at: 10,
            recorded_local_date: shard_date.map(Into::into),
            ..Default::default()
        }],
        ..Default::default()
    };
    let merged = merge_stat_buckets(
        &[bucket(Some("2026-11-25"), Some("2026-11-25"))],
        &[bucket(Some("2026-11-24"), None)],
        0,
    );
    assert_eq!(merged[0].recorded_local_date.as_deref(), Some("2026-11-24"));
    assert_eq!(
        merged[0].counter_shards[0].recorded_local_date.as_deref(),
        Some("2026-11-25")
    );
    let invalid = merge_stat_buckets(&[bucket(Some("2026-02-30"), Some("bad"))], &[], 0);
    assert!(invalid[0].recorded_local_date.is_none());
    assert!(invalid[0].counter_shards[0].recorded_local_date.is_none());
}

#[test]
fn hourly_only_changes_trigger_an_upload_and_dirty_rows_do_not() {
    let base = SyncPlaybackStatBucket {
        identity_key: "song".into(),
        play_count: 1,
        last_played_at: 10,
        hourly_totals: vec![hour_total("phone", 0, 8, 14), hour_total("phone", 0, 9, 3)],
        ..Default::default()
    };
    let data = |bucket: SyncPlaybackStatBucket| SyncData {
        playback_stat_buckets: vec![bucket],
        ..Default::default()
    };
    let remote = data(base.clone());
    let mut dirty = base.clone();
    dirty.hourly_totals.reverse();
    dirty.hourly_totals.push(hour_total(" ", 0, 8, 99));
    assert!(!has_data_changed(&remote, &data(dirty)));
    let mut grown = base.clone();
    grown.hourly_totals[0].total_listen_ms = 15;
    assert!(has_data_changed(&remote, &data(grown)));
    assert!(has_data_changed(
        &remote,
        &data(SyncPlaybackStatBucket {
            hourly_totals: Vec::new(),
            ..base
        })
    ));
}

fn dislike_extensions(
    entries: serde_json::Value,
    deletions: serde_json::Value,
) -> serde_json::Map<String, serde_json::Value> {
    serde_json::Map::from_iter([
        ("dislikeEntries".into(), entries),
        ("dislikeDeletions".into(), deletions),
    ])
}

fn dislike_keys(extensions: &serde_json::Map<String, serde_json::Value>) -> Vec<&str> {
    extensions["dislikeEntries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["key"].as_str().unwrap())
        .collect()
}

#[test]
fn dislike_lists_converge_in_both_directions_like_android() {
    let local = dislike_extensions(
        serde_json::json!([
            {"key":"1","kind":"SONG","suppressCount":4,"suppressUsed":3,"createdAtMs":1,"updatedAtMs":10,"title":"a"},
            {"key":"2","kind":"SONG","createdAtMs":5,"updatedAtMs":5},
            {"key":"3","kind":"SONG","createdAtMs":6,"updatedAtMs":30},
            {"key":" ","kind":"SONG","createdAtMs":7},
            {"key":"4","kind":"ALBUM","createdAtMs":7},
        ]),
        serde_json::json!([{"key":"9","kind":"ARTIST","deletedAt":1}]),
    );
    let remote = dislike_extensions(
        serde_json::json!([
            {"key":"1","kind":"SONG","suppressCount":4,"suppressUsed":1,"createdAtMs":1,"updatedAtMs":10,"title":"b"},
            {"key":"1","kind":"ARTIST","permanent":true,"createdAtMs":9},
        ]),
        serde_json::json!([
            {"key":"2","kind":"SONG","deletedAt":6},
            {"key":"3","kind":"SONG","deletedAt":29},
            {"key":"9","kind":"ARTIST","deletedAt":8},
        ]),
    );
    let merged = merge_extensions(&local, &remote);
    assert_eq!(merged, merge_extensions(&remote, &local));
    assert_eq!(merged, merge_extensions(&merged, &merged));
    assert_eq!(
        merged["dislikeEntries"],
        serde_json::json!([
            {"key":"1","kind":"ARTIST","suppressCount":null,"suppressUsed":0,"blockUntilMs":null,"permanent":true,"createdAtMs":9,"updatedAtMs":0,"title":null,"subtitle":null},
            {"key":"1","kind":"SONG","suppressCount":4,"suppressUsed":3,"blockUntilMs":null,"permanent":false,"createdAtMs":1,"updatedAtMs":10,"title":"b","subtitle":null},
            {"key":"3","kind":"SONG","suppressCount":null,"suppressUsed":0,"blockUntilMs":null,"permanent":false,"createdAtMs":6,"updatedAtMs":30,"title":null,"subtitle":null},
        ])
    );
    // 比墓碑更新的条目会重新生效，对应的旧墓碑随之清除
    assert_eq!(
        merged["dislikeDeletions"],
        serde_json::json!([
            {"key":"9","kind":"ARTIST","deletedAt":8},
            {"key":"2","kind":"SONG","deletedAt":6},
        ])
    );
}

#[test]
fn dislike_revisions_prefer_the_newer_policy_over_a_larger_counter() {
    let older = dislike_extensions(
        serde_json::json!([{"key":"1","kind":"SONG","suppressCount":9,"suppressUsed":8,"createdAtMs":1,"updatedAtMs":10,"title":"old"}]),
        serde_json::json!([]),
    );
    let newer = dislike_extensions(
        serde_json::json!([{"key":"1","kind":"SONG","suppressCount":2,"suppressUsed":0,"createdAtMs":1,"updatedAtMs":11}]),
        serde_json::json!([]),
    );
    let merged = merge_extensions(&older, &newer);
    let entry = &merged["dislikeEntries"][0];
    assert_eq!(entry["suppressCount"], 2);
    assert_eq!(entry["suppressUsed"], 0);
    assert!(entry["title"].is_null());
}

#[test]
fn dislike_list_over_capacity_evicts_the_oldest_entries_with_tombstones() {
    let entries: Vec<_> = (1..=1_002)
        .map(|index| serde_json::json!({"key": format!("{index}"), "kind": "SONG", "createdAtMs": index}))
        .collect();
    let merged = merge_extensions(
        &dislike_extensions(serde_json::json!(entries), serde_json::json!([])),
        &serde_json::Map::new(),
    );
    let keys = dislike_keys(&merged);
    assert_eq!(keys.len(), 1_000);
    assert_eq!(keys.first(), Some(&"3"));
    assert_eq!(
        merged["dislikeDeletions"],
        serde_json::json!([
            {"key":"1","kind":"SONG","deletedAt":2},
            {"key":"2","kind":"SONG","deletedAt":3},
        ])
    );
}

#[test]
fn dislike_tombstones_over_capacity_keep_those_the_merge_still_needs() {
    let deletions: Vec<_> = (1..=2_100)
        .map(|index| serde_json::json!({"key": format!("{index}"), "kind": "SONG", "deletedAt": 1_000 + index}))
        .collect();
    let merged = merge_extensions(
        &dislike_extensions(
            serde_json::json!([{"key":"1","kind":"SONG","createdAtMs":1}]),
            serde_json::json!([]),
        ),
        &dislike_extensions(serde_json::json!([]), serde_json::json!(deletions)),
    );
    assert!(dislike_keys(&merged).is_empty());
    let kept = merged["dislikeDeletions"].as_array().unwrap();
    assert_eq!(kept.len(), 2_000);
    let has = |key: &str| kept.iter().any(|deletion| deletion["key"] == key);
    // "1" 是最旧的墓碑，但本机还留着这条，不能先被裁掉
    assert!(has("1") && has("102"));
    assert!(!has("2") && !has("101"));
}

#[test]
fn dislike_order_follows_android_utf16_comparison() {
    // U+FF01 的码点小于 emoji，但 emoji 的首个代理项 U+D83D 更小
    let merged = merge_extensions(
        &dislike_extensions(
            serde_json::json!([{"key":"！","kind":"SONG"}, {"key":"😀","kind":"SONG"}]),
            serde_json::json!([]),
        ),
        &serde_json::Map::new(),
    );
    assert_eq!(dislike_keys(&merged), ["😀", "！"]);
}

/// 手机上已有歌曲、歌手条目和墓碑的名单
fn phone_dislikes() -> serde_json::Map<String, serde_json::Value> {
    dislike_extensions(
        serde_json::json!([
            {"key":"artist:逃跑计划","kind":"ARTIST","suppressCount":2,"suppressUsed":0,"blockUntilMs":null,"permanent":false,"createdAtMs":1,"updatedAtMs":10,"title":"逃跑计划","subtitle":null},
            {"key":"netease:2","kind":"SONG","suppressCount":4,"suppressUsed":2,"blockUntilMs":900,"permanent":false,"createdAtMs":2,"updatedAtMs":3,"title":"夜空中最亮的星","subtitle":null},
        ]),
        serde_json::json!([
            {"key":"netease-artist:7","kind":"ARTIST","deletedAt":500},
            {"key":"netease:3","kind":"SONG","deletedAt":5},
        ]),
    )
}

#[test]
fn marking_an_artist_on_desktop_keeps_phone_entries_and_beats_newer_tombstones() {
    let phone = phone_dislikes();
    let mut desktop = phone.clone();
    // 手机时钟更快，墓碑时刻比本机现在还晚
    assert!(mark_disliked_artist(&mut desktop, " netease-artist:7 ", " Beta ", 100).unwrap());
    assert!(!mark_disliked_artist(&mut desktop, "netease-artist:7", "Beta", 101).unwrap());
    assert_eq!(
        desktop["dislikeEntries"],
        serde_json::json!([
            phone["dislikeEntries"][0],
            {"key":"netease-artist:7","kind":"ARTIST","suppressCount":null,"suppressUsed":0,"blockUntilMs":null,"permanent":true,"createdAtMs":100,"updatedAtMs":501,"title":"Beta","subtitle":null},
            phone["dislikeEntries"][1],
        ])
    );
    assert_eq!(
        desktop["dislikeDeletions"],
        serde_json::json!([phone["dislikeDeletions"][1]])
    );
    // 与没变过的手机名单合并后，标记仍在，两个方向结果相同
    let merged = merge_extensions(&desktop, &phone);
    assert_eq!(merged, merge_extensions(&phone, &desktop));
    assert_eq!(merged["dislikeEntries"], desktop["dislikeEntries"]);
    assert_eq!(
        dislikes(&merged)
            .iter()
            .map(|entry| serde_json::to_value(entry).unwrap()["key"].clone())
            .collect::<Vec<_>>(),
        ["artist:逃跑计划", "netease-artist:7", "netease:2"]
    );
    assert!(mark_disliked_artist(&mut desktop, " ", "Beta", 1).is_err());
}

#[tokio::test]
async fn a_desktop_artist_mark_survives_the_archive_unchanged() {
    let mut extensions = phone_dislikes();
    mark_disliked_artist(&mut extensions, "netease-artist:7", "Beta", 100).unwrap();
    unmark_disliked_artists(&mut extensions, &["artist:逃跑计划".into()], 100).unwrap();
    let data = SyncData {
        extensions,
        ..Default::default()
    };
    let restored = archive_round_trip(&data).await;
    assert_eq!(
        dislike_keys(&restored.extensions),
        ["netease-artist:7", "netease:2"]
    );
    for section in ["dislikeEntries", "dislikeDeletions"] {
        assert_eq!(restored.extensions[section], data.extensions[section]);
    }
}

#[test]
fn unmarking_an_artist_does_not_come_back_from_the_phone() {
    let phone = phone_dislikes();
    let mut desktop = phone.clone();
    let keys = ["artist:逃跑计划".to_string(), "netease:2".to_string()];
    // 本机时钟落后时，墓碑也要比条目的修改时间新
    assert!(unmark_disliked_artists(&mut desktop, &keys, 4).unwrap());
    assert!(!unmark_disliked_artists(&mut desktop, &keys, 5).unwrap());
    let merged = merge_extensions(&desktop, &phone);
    // 同名的歌曲键不受影响
    assert_eq!(dislike_keys(&merged), ["netease:2"]);
    assert!(merged["dislikeDeletions"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!({"key":"artist:逃跑计划","kind":"ARTIST","deletedAt":11})));
}

#[test]
fn skips_are_counted_per_batch_until_the_artist_is_released_once() {
    let mut extensions = phone_dislikes();
    let current =
        |extensions: &serde_json::Map<String, serde_json::Value>| dislikes(extensions).remove(0);
    let used = |extensions: &serde_json::Map<String, serde_json::Value>| {
        extensions["dislikeEntries"][0]["suppressUsed"].clone()
    };
    for expected in [1, 2] {
        let entry = current(&extensions);
        let (changed, announced) =
            record_dislike_outcome(&mut extensions, &[entry.clone(), entry.clone()], &[], 20)
                .unwrap();
        assert!(changed && announced.is_empty());
        assert_eq!(used(&extensions), expected);
    }
    // 次数用完后不再计次，第一次放行提示一次
    let entry = current(&extensions);
    let rejected = std::slice::from_ref(&entry);
    assert!(
        !record_dislike_outcome(&mut extensions, rejected, &[], 20)
            .unwrap()
            .0
    );
    let (_, announced) = record_dislike_outcome(&mut extensions, &[], rejected, 20).unwrap();
    assert_eq!(announced.len(), 1);
    assert_eq!(used(&extensions), 3);
    assert_eq!(extensions["dislikeEntries"][0]["updatedAtMs"], 10);
    let (changed, announced) = record_dislike_outcome(&mut extensions, &[], rejected, 20).unwrap();
    assert!(!changed && announced.is_empty());

    // 判定之后手机改了处理方式，旧结果不能算到新规则头上
    let mut edited = phone_dislikes();
    let stale = current(&edited);
    edited["dislikeEntries"][0]["updatedAtMs"] = 11.into();
    assert!(
        !record_dislike_outcome(&mut edited, &[stale], &[], 20)
            .unwrap()
            .0
    );
}

#[test]
fn songs_marked_on_desktop_follow_the_same_rules_as_on_the_phone() {
    let mut phone = phone_dislikes();
    // 手机时钟更快，墓碑时刻比本机现在还晚
    phone["dislikeDeletions"][1]["deletedAt"] = 500.into();
    let mut desktop = phone.clone();
    assert!(mark_disliked_song(&mut desktop, "netease:3", " Song ", " A / B ", 100).unwrap());
    // 手机上设了次数和天数的条目保持原样
    assert!(!mark_disliked_song(&mut desktop, "netease:2", "x", "y", 100).unwrap());
    assert_eq!(
        desktop["dislikeEntries"][2],
        serde_json::json!({"key":"netease:3","kind":"SONG","suppressCount":null,"suppressUsed":0,"blockUntilMs":null,"permanent":true,"createdAtMs":100,"updatedAtMs":501,"title":"Song","subtitle":"A / B"})
    );
    assert_eq!(desktop["dislikeEntries"][1], phone["dislikeEntries"][1]);
    let merged = merge_extensions(&phone, &desktop);
    assert_eq!(merged["dislikeEntries"], desktop["dislikeEntries"]);

    // 取消以后不会从手机上回来，同名的歌手键不受影响
    let keys = ["netease:3".to_string(), "artist:逃跑计划".to_string()];
    assert!(unmark_disliked_songs(&mut desktop, &keys, 4).unwrap());
    let merged = merge_extensions(&desktop, &merged);
    assert_eq!(dislike_keys(&merged), ["artist:逃跑计划", "netease:2"]);
    assert!(merged["dislikeDeletions"]
        .as_array()
        .unwrap()
        .contains(&serde_json::json!({"key":"netease:3","kind":"SONG","deletedAt":502})));
}

#[test]
fn songs_from_the_old_desktop_list_join_the_synced_one() {
    let mut extensions = phone_dislikes();
    let phone_song = extensions["dislikeEntries"][1].clone();
    // 旧名单按标记先后排列；3 在手机上取消过，但本机这个标记一直都在
    let keys: Vec<String> = ["netease:9", "netease:2", " ", "netease:3", "netease:4"]
        .map(String::from)
        .into();
    assert!(import_disliked_songs(&mut extensions, &keys, 100).unwrap());
    let songs = &extensions["dislikeEntries"].as_array().unwrap()[1..];
    let seen: Vec<_> = songs
        .iter()
        .map(|entry| (entry["key"].as_str().unwrap(), entry["permanent"].as_bool()))
        .collect();
    assert_eq!(
        seen,
        [
            ("netease:2", Some(false)),
            ("netease:9", Some(true)),
            ("netease:3", Some(true)),
            ("netease:4", Some(true)),
        ]
    );
    assert_eq!(songs[0], phone_song);
    assert_eq!(songs[3]["title"], serde_json::Value::Null);
}

#[test]
fn unreadable_dislike_lists_are_never_overwritten_by_local_edits() {
    let broken = serde_json::json!([
        {"key":"netease-artist:7","kind":"ARTIST","permanent":true},
        {"key":"netease-artist:8","kind":"ARTIST","suppressCount":"many"},
    ]);
    let mut extensions = dislike_extensions(broken.clone(), serde_json::json!([]));
    assert_eq!(dislikes(&extensions).len(), 1);
    assert!(mark_disliked_artist(&mut extensions, "artist:a", "A", 1).is_err());
    assert_eq!(extensions["dislikeEntries"], broken);
}

#[test]
fn unreadable_dislike_lists_are_left_for_the_archive_to_reject() {
    let broken = serde_json::json!([{"key":"1","kind":"SONG","suppressUsed":"x"}]);
    let merged = merge_extensions(
        &dislike_extensions(broken.clone(), serde_json::json!([])),
        &serde_json::Map::new(),
    );
    assert_eq!(merged["dislikeEntries"], broken);
}

/// 写进归档再读出来，得到另一台设备看到的远端数据
async fn archive_round_trip(data: &SyncData) -> SyncData {
    let prepared = crate::sync::archive::prepare(data, None, None).unwrap();
    crate::sync::archive::load(&prepared.content, |path| {
        std::future::ready(
            prepared
                .objects
                .get(&path)
                .cloned()
                .ok_or_else(|| neri_common::error::AppError::Other("missing test object".into())),
        )
    })
    .await
    .unwrap()
    .data
}

fn counted_shard(device: &str, count: i32, first: i64, last: i64) -> serde_json::Value {
    serde_json::json!({"deviceId":device,"epochStartedAt":0,"totalListenMs":0,"playCount":count,"firstPlayedAt":first,"lastPlayedAt":last})
}

/// 三个带计数分片的扩展段；日期和歌单 id 的数值顺序与字符串顺序不同
fn counted_extensions(device: &str) -> SyncData {
    let day = 86_400_000_i64;
    let bucket = |playlist: i64, start: i64, count: i32| serde_json::json!({"dayStartAt":start,"playlistId":playlist,"playCount":count,"lastPlayedAt":start + 20,"firstPlayedAt":start + 10,"counterBasePlayCount":0,"counterShards":[counted_shard(device, count, start + 10, start + 20)]});
    let stat = |playlist: i64, first: i64, last: i64, count: i32| serde_json::json!({"playlistId":playlist,"totalPlayCount":count,"lastPlayedAt":last,"firstPlayedAt":first,"counterBasePlayCount":0,"counterShards":[counted_shard(device, count, first, last)]});
    let usage = |key: &str, platform_id: Option<&str>, count: i32| serde_json::json!({"playlistKey":key,"source":"netease","id":7,"name":"Mix","trackCount":3,"lastOpenedAt":200,"firstOpenedAt":100,"openCount":count,"counterBaseOpenCount":0,"counterShards":[counted_shard(device, count, 100, 200)],"playlistId":platform_id,"observedDeletionTokens":[]});
    SyncData {
        device_id: device.into(),
        extensions: serde_json::Map::from_iter([
            (
                "localPlaylistPlaybackBuckets".to_string(),
                serde_json::json!([
                    bucket(10, 9 * day, 1),
                    bucket(9, 200 * day, 3),
                    bucket(9, 9 * day, 2),
                ]),
            ),
            (
                "localPlaylistPlaybackStats".to_string(),
                serde_json::json!([
                    stat(10, 9 * day + 10, 9 * day + 20, 1),
                    stat(9, 9 * day + 10, 200 * day + 20, 5),
                ]),
            ),
            (
                "playlistUsageStats".to_string(),
                serde_json::json!([
                    usage("netease:8", Some("12"), 1),
                    usage("netease:7", None, 2)
                ]),
            ),
        ]),
        ..Default::default()
    }
}

#[tokio::test]
async fn merging_an_archive_with_itself_is_not_a_data_change() {
    let remote = archive_round_trip(&counted_extensions("desktop")).await;
    let merged = three_way_merge(&remote, &remote, 0, &SyncBase::default());
    assert!(!has_data_changed(&remote, &merged));

    // 归档按数值排列，与 Android 的输出一致
    let buckets: Vec<_> = merged.extensions["localPlaylistPlaybackBuckets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|bucket| {
            (
                json_i64(bucket, "playlistId"),
                json_i64(bucket, "dayStartAt") / MILLIS_PER_DAY,
            )
        })
        .collect();
    assert_eq!(buckets, [(9, 9), (9, 200), (10, 9)]);

    // 归档里只写出非默认字段，旧备份缺这些键时内容仍然相同
    let mut sparse = remote.clone();
    for record in sparse.extensions["playlistUsageStats"]
        .as_array_mut()
        .unwrap()
    {
        let record = record.as_object_mut().unwrap();
        record.retain(|_, value| !value.is_null() && *value != serde_json::json!(0));
    }
    assert!(!has_data_changed(&remote, &sparse));
}

#[tokio::test]
async fn real_counter_changes_in_extensions_are_data_changes() {
    let remote = archive_round_trip(&counted_extensions("desktop")).await;
    for (section, count_key) in [
        ("localPlaylistPlaybackBuckets", "playCount"),
        ("localPlaylistPlaybackStats", "totalPlayCount"),
        ("playlistUsageStats", "openCount"),
    ] {
        let mut changed = remote.clone();
        let record = &mut changed.extensions[section][0];
        record[count_key] = (json_i64(record, count_key) + 1).into();
        assert!(has_data_changed(&remote, &changed), "{section} total");

        let mut changed = remote.clone();
        let shard = &mut changed.extensions[section][0]["counterShards"][0];
        shard["playCount"] = (json_i64(shard, "playCount") + 1).into();
        assert!(has_data_changed(&remote, &changed), "{section} shard");

        let mut changed = remote.clone();
        changed.extensions[section].as_array_mut().unwrap().pop();
        assert!(has_data_changed(&remote, &changed), "{section} removal");
    }

    let mut local = three_way_merge(&remote, &remote, 0, &SyncBase::default());
    assert!(record_local_playlist_play(
        &mut local.extensions,
        9,
        9 * MILLIS_PER_DAY,
        "desktop",
        9 * MILLIS_PER_DAY + 30
    ));
    let merged = three_way_merge(&local, &remote, 0, &SyncBase::default());
    assert!(has_data_changed(&remote, &merged));
}

#[tokio::test]
async fn two_devices_syncing_in_turn_stop_uploading() {
    let mut first = counted_extensions("desktop-a");
    let mut second = counted_extensions("desktop-b");
    // 打开时间相同但展示信息不同，两台设备必须选中同一份
    second.extensions["playlistUsageStats"][0]["name"] = "Renamed".into();
    second.extensions["playlistUsageStats"][0]["coverUrl"] = "https://example.test/b.jpg".into();

    let mut remote = archive_round_trip(&first).await;
    let mut uploads = Vec::new();
    for _ in 0..3 {
        for local in [&mut second, &mut first] {
            *local = three_way_merge(local, &remote, 0, &SyncBase::default());
            let changed = has_data_changed(&remote, local);
            if changed {
                remote = archive_round_trip(local).await;
            }
            uploads.push(changed);
        }
    }
    assert_eq!(uploads, [true, false, false, false, false, false]);
    assert!(!has_data_changed(&first, &second));
    let usage = &first.extensions["playlistUsageStats"];
    assert_eq!(json_i64(&usage[0], "openCount"), 4);
    assert_eq!(json_i64(&usage[1], "openCount"), 2);
    let stats = &first.extensions["localPlaylistPlaybackStats"];
    assert_eq!(json_i64(&stats[0], "totalPlayCount"), 10);
}
