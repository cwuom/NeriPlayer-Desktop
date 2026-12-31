use super::super::playlist::{summarize_tracks, PlaylistStore};
use super::*;
use crate::sync::manager::{
    attach_sync_membership_token_pub, edited_sync_payload, track_to_playlist_song_deletion_pub,
    SYSTEM_FAVORITES_ID,
};
use crate::sync::models::SyncCausalToken;
use neri_model::TrackSource;

const FAVORITES: i64 = SYSTEM_FAVORITES_ID;

fn track(id: &str, cover: &str) -> TrackInfo {
    TrackInfo {
        id: id.into(),
        title: format!("Title {id}"),
        artist: "Artist".into(),
        album: "Album".into(),
        duration_ms: 1_000,
        source: TrackSource::Netease,
        url: String::new(),
        cover_url: (!cover.is_empty()).then(|| cover.to_string()),
        added_at: 5,
        sync_payload: None,
        playlist_key: None,
    }
}

fn token(counter: i64) -> SyncCausalToken {
    SyncCausalToken {
        device_id: "desktop".into(),
        counter,
    }
}

fn stamp(mut track: TrackInfo, added_at: i64) -> AppResult<TrackInfo> {
    track.added_at = added_at;
    attach_sync_membership_token_pub(&mut track, token(added_at));
    Ok(track)
}

fn deletion(track: &TrackInfo) -> SyncPlaylistSongDeletion {
    track_to_playlist_song_deletion_pub(FAVORITES, track, "desktop".into())
}

/// 收藏里两首，另一个歌单里也放着其中一首
fn library() -> UserDatabase {
    let database = UserDatabase::open_in_memory().unwrap();
    let mut store = PlaylistStore::default();
    store.ensure_system_playlist(FAVORITES, "我喜欢的音乐");
    store.create("Road trip".into());
    store.playlists[0].tracks = vec![track("netease:1", " "), track("netease:2", "https://two")];
    store.playlists[1].tracks = vec![track("netease:2", "https://two")];
    save(&database, &store);
    database
}

fn save(database: &UserDatabase, store: &PlaylistStore) {
    database
        .write(|transaction| store.save_into(transaction))
        .unwrap();
}

fn load(database: &UserDatabase) -> PlaylistStore {
    database.read(PlaylistStore::load_from).unwrap()
}

fn ids(store: &PlaylistStore, playlist: usize) -> Vec<&str> {
    store.playlists[playlist]
        .tracks
        .iter()
        .map(|track| track.id.as_str())
        .collect()
}

fn row(database: &UserDatabase, playlist_id: i64) -> (i64, Option<String>, i64) {
    database
        .read(|connection| {
            Ok(connection.query_row(
                "SELECT track_count, cover_url, modified_at FROM local_playlist WHERE playlist_id = ?1",
                [playlist_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?)
        })
        .unwrap()
}

/// 列表页读的那一行必须和整份保存算出来的一样
fn assert_summary_is_current(database: &UserDatabase) {
    for playlist in load(database).playlists {
        let (count, cover, _) = row(database, playlist.id);
        assert_eq!(
            (count as usize, cover),
            summarize_tracks(&playlist.tracks),
            "{}",
            playlist.name
        );
    }
}

#[test]
fn a_new_track_goes_first_and_is_newer_than_every_other_one() {
    let database = library();
    let future = chrono::Utc::now().timestamp_millis() + 60_000;
    let mut store = load(&database);
    store.playlists[0].tracks[1].added_at = future;
    save(&database, &store);

    assert!(add_member_in(
        &database,
        FAVORITES,
        track("netease:3", "https://three"),
        stamp
    )
    .unwrap());
    assert!(add_member_in(&database, FAVORITES, track("netease:4", ""), stamp).unwrap());

    let store = load(&database);
    assert_eq!(
        ids(&store, 0),
        ["netease:4", "netease:3", "netease:1", "netease:2"]
    );
    assert_eq!(ids(&store, 1), ["netease:2"]);
    assert_eq!(store.playlists[0].tracks[1].added_at, future + 1);
    assert_eq!(store.playlists[0].modified_at, (future + 2) as u64);
    assert_eq!(
        row(&database, FAVORITES).1.as_deref(),
        Some("https://three")
    );
    assert_summary_is_current(&database);
}

#[test]
fn an_empty_playlist_accepts_its_first_track() {
    let database = library();
    let mut store = load(&database);
    let id = store.create("Empty".into()).id;
    save(&database, &store);

    assert!(add_member_in(&database, id, track("netease:9", ""), stamp).unwrap());
    assert_eq!(ids(&load(&database), 2), ["netease:9"]);
    assert_summary_is_current(&database);
}

#[test]
fn a_track_already_in_the_playlist_is_left_alone() {
    let database = library();
    let before = row(&database, FAVORITES);

    let added = add_member_in(&database, FAVORITES, track("netease:2", ""), |_, _| {
        panic!("no sync token is used up for a duplicate")
    })
    .unwrap();

    assert!(!added);
    assert_eq!(row(&database, FAVORITES), before);
}

#[test]
fn an_unknown_playlist_is_reported() {
    let database = library();
    assert!(matches!(
        add_member_in(&database, 404, track("netease:3", ""), stamp),
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        remove_member_in(&database, 404, "netease:1", deletion),
        Err(AppError::NotFound(_))
    ));
}

#[test]
fn removing_by_key_records_the_membership_that_was_removed() {
    let database = library();
    add_member_in(&database, FAVORITES, track("netease:3", ""), stamp).unwrap();
    let added = load(&database).playlists[0].tracks[0].clone();
    let key = playlist_track_identity_key_pub(&added);

    assert!(remove_member_in(&database, FAVORITES, &key, deletion).unwrap());

    let store = load(&database);
    assert_eq!(ids(&store, 0), ["netease:1", "netease:2"]);
    assert_eq!(store.playlist_song_deletions.len(), 1);
    assert_eq!(
        store.playlist_song_deletions[0].removed_membership_tokens,
        [token(added.added_at)]
    );
    assert_summary_is_current(&database);
    assert!(!remove_member_in(&database, FAVORITES, &key, deletion).unwrap());
}

#[test]
fn removing_by_track_id_takes_every_copy() {
    let database = library();
    let mut store = load(&database);
    store.playlists[0].tracks.push(track("netease:2", ""));
    save(&database, &store);

    assert!(remove_member_in(&database, FAVORITES, "netease:2", deletion).unwrap());

    let store = load(&database);
    assert_eq!(ids(&store, 0), ["netease:1"]);
    assert_eq!(ids(&store, 1), ["netease:2"], "other playlists keep it");
    assert_summary_is_current(&database);
}

#[test]
fn a_key_stored_by_an_older_version_still_finds_the_track() {
    let database = library();
    let key = playlist_track_identity_key_pub(&load(&database).playlists[0].tracks[0]);
    database
        .write(|transaction| {
            transaction.execute("UPDATE playlist_member SET identity_key = 'old'", [])?;
            Ok(())
        })
        .unwrap();

    assert!(remove_member_in(&database, FAVORITES, &key, deletion).unwrap());
    assert_eq!(ids(&load(&database), 0), ["netease:2"]);
}

/// 旧版本把同一首歌存成了两行，其中一行的键是坏的；界面只显示一首，移出也要一次移干净
#[test]
fn removing_a_song_takes_the_copy_stored_under_an_old_key_too() {
    let database = library();
    let mut store = load(&database);
    let copies = [1, 2].map(|counter| {
        let mut copy = track("netease:1", "");
        attach_sync_membership_token_pub(&mut copy, token(counter));
        copy
    });
    store.playlists[0].tracks = vec![copies[0].clone(), track("netease:2", ""), copies[1].clone()];
    save(&database, &store);
    database
        .write(|transaction| {
            transaction.execute(
                "UPDATE playlist_member SET identity_key = '0||' WHERE display_position = 2",
                [],
            )?;
            Ok(())
        })
        .unwrap();
    let key = playlist_track_identity_key_pub(&load(&database).playlists[0].tracks[0]);

    assert!(remove_member_in(&database, FAVORITES, &key, deletion).unwrap());
    let store = load(&database);
    assert_eq!(ids(&store, 0), ["netease:2"]);
    assert_eq!(
        store.playlist_song_deletions[0].removed_membership_tokens,
        [token(1), token(2)]
    );
}

/// 同步回来的分 P 曲目 id 相同，只有专辑里的 cid 不同
#[test]
fn updating_one_video_part_leaves_the_other_alone() {
    let database = library();
    let part = |cid: &str, title: &str| TrackInfo {
        title: title.into(),
        album: format!("Bilibili|{cid}|BV1"),
        source: TrackSource::Bilibili,
        ..track("bilibili:170001", "")
    };
    let mut store = load(&database);
    store.playlists[0].tracks = vec![part("1", "One"), part("2", "Two")];
    save(&database, &store);

    let edited = part("1", "Edited");
    let updated = update_members_in(&database, None, &edited, 9, |_| Ok(edited.clone())).unwrap();

    assert_eq!(updated, 1);
    let titles: Vec<_> = load(&database).playlists[0]
        .tracks
        .iter()
        .map(|track| track.title.clone())
        .collect();
    assert_eq!(titles, ["Edited", "Two"]);
}

/// 还不知道放的是哪一个分 P 时，不能把几个分 P 改成一样的
#[test]
fn updating_an_unknown_video_part_leaves_the_known_ones_alone() {
    let database = library();
    let part = |album: &str, title: &str| TrackInfo {
        title: title.into(),
        album: album.into(),
        source: TrackSource::Bilibili,
        ..track("bilibili:170001", "")
    };
    let known = [part("Bilibili|1|BV1", "One"), part("Bilibili|2|BV1", "Two")];
    let edited = part("", "Edited");
    let update = |tracks: Vec<TrackInfo>| {
        let mut store = load(&database);
        store.playlists[0].tracks = tracks;
        save(&database, &store);
        let rename = |existing: &TrackInfo| {
            Ok(TrackInfo {
                title: "Edited".into(),
                ..existing.clone()
            })
        };
        update_members_in(&database, None, &edited, 9, rename).unwrap();
        let tracks = load(&database).playlists[0].tracks.clone();
        tracks.into_iter().map(|it| it.title).collect::<Vec<_>>()
    };

    assert_eq!(update(known.to_vec()), ["One", "Two"]);
    let whole = part("", "Whole");
    assert_eq!(
        update([&known[..], &[whole]].concat()),
        ["One", "Two", "Edited"]
    );
    assert_eq!(update(known[..1].to_vec()), ["Edited"]);
}

/// 知道放的是哪一集、歌单里也有这一集时，说不准是哪一集的整个视频不能跟着改
#[test]
fn updating_a_known_video_part_leaves_the_whole_video_alone_unless_it_is_playing() {
    let database = library();
    let part = |album: &str, title: &str| TrackInfo {
        title: title.into(),
        album: album.into(),
        source: TrackSource::Bilibili,
        ..track("bilibili:170001", "")
    };
    let whole = part("", "Whole");
    let mut playing = part("Bilibili|1|BV1", "Edited");
    let update = |tracks: &[TrackInfo], playing: &TrackInfo| {
        let mut store = load(&database);
        store.playlists[0].tracks = tracks.to_vec();
        save(&database, &store);
        let rename = |existing: &TrackInfo| {
            Ok(TrackInfo {
                title: "Edited".into(),
                ..existing.clone()
            })
        };
        update_members_in(&database, None, playing, 9, rename).unwrap();
        let tracks = load(&database).playlists[0].tracks.clone();
        tracks.into_iter().map(|it| it.title).collect::<Vec<_>>()
    };
    let rows = [
        whole.clone(),
        part("Bilibili|1|BV1", "One"),
        part("Bilibili|2|BV1", "Two"),
    ];

    assert_eq!(update(&rows, &playing), ["Whole", "Edited", "Two"]);
    assert_eq!(update(&rows[..1], &playing), ["Edited"]);

    // 从整个视频那一行放起来，播放时才查出是第一集
    playing.playlist_key = Some(playlist_track_identity_key_pub(&whole));
    assert_eq!(update(&rows, &playing), ["Edited", "Edited", "Two"]);
}

#[test]
fn adding_again_withdraws_only_deletions_without_tokens() {
    let database = library();
    let mut legacy = deletion(&track("netease:3", ""));
    legacy.removed_membership_tokens.clear();
    let mut causal = legacy.clone();
    causal.removed_membership_tokens = vec![token(1)];
    let mut store = load(&database);
    store.record_playlist_song_deletions([legacy, causal]);
    save(&database, &store);

    add_member_in(&database, FAVORITES, track("netease:3", ""), stamp).unwrap();

    let deletions = load(&database).playlist_song_deletions;
    assert_eq!(deletions.len(), 1);
    assert_eq!(deletions[0].removed_membership_tokens, [token(1)]);
}

#[test]
fn updating_reaches_the_same_track_in_every_playlist() {
    let database = library();
    let edited = track("netease:2", "https://new");
    let rename = |existing: &TrackInfo| {
        Ok(TrackInfo {
            added_at: existing.added_at,
            title: "Edited".into(),
            ..edited.clone()
        })
    };

    let edited_at = row(&database, FAVORITES).2 + 60_000;
    assert_eq!(
        update_members_in(&database, None, &edited, edited_at as u64, rename).unwrap(),
        2
    );
    let store = load(&database);
    assert_eq!(ids(&store, 0), ["netease:1", "netease:2"]);
    assert_eq!(store.playlists[0].tracks[1].title, "Edited");
    assert_eq!(store.playlists[1].tracks[0].title, "Edited");
    assert_eq!(store.playlists[0].modified_at, edited_at as u64);
    assert_summary_is_current(&database);

    assert_eq!(
        update_members_in(&database, Some(FAVORITES), &edited, 99, rename).unwrap(),
        1
    );
    assert_eq!(load(&database).playlists[1].modified_at, edited_at as u64);
    let absent = track("netease:404", "");
    assert_eq!(
        update_members_in(&database, None, &absent, 99, rename).unwrap(),
        0
    );
}

/// 回归：手机时钟更快时，在本机改一首歌会把歌单版本改小，之后删掉歌单会被同步撤销
#[test]
fn edits_on_a_slow_clock_stay_newer_than_the_synced_version() {
    let database = library();
    let phone = chrono::Utc::now().timestamp_millis() + 600_000;
    let mut store = load(&database);
    store.playlists[0].modified_at = phone as u64;
    save(&database, &store);

    let song = track("netease:3", "");
    assert!(add_member_in(&database, FAVORITES, song.clone(), stamp).unwrap());
    let added = row(&database, FAVORITES).2;
    let keep = |existing: &TrackInfo| Ok(existing.clone());
    assert_eq!(
        update_members_in(&database, None, &song, 5, keep).unwrap(),
        1
    );
    let edited = row(&database, FAVORITES).2;
    assert!(remove_member_in(&database, FAVORITES, "netease:3", deletion).unwrap());
    let removed = row(&database, FAVORITES).2;

    assert_eq!(
        [added, edited, removed],
        [phone + 1, phone + 2, phone + 3],
        "every edit is a newer version than the one before"
    );
}

/// 单行改动后内容摘要作废：改回原样再整份保存时，也必须真的写回去
#[test]
fn a_full_save_after_a_single_edit_restores_the_old_members() {
    let database = library();
    let before = load(&database);
    remove_member_in(&database, FAVORITES, "netease:1", deletion).unwrap();

    save(&database, &before);

    assert_eq!(ids(&load(&database), 0), ["netease:1", "netease:2"]);
    assert_summary_is_current(&database);
}

/// 从搜索结果播放时只调了歌词偏移：载荷里只有这一项，两首歌不能因此变成同一首
#[test]
fn editing_songs_without_their_own_payload_keeps_them_apart() {
    let database = library();
    let ids = ["netease:11", "netease:12"];
    for id in ids {
        add_member_in(&database, FAVORITES, track(id, ""), stamp).unwrap();
    }
    let before = load(&database).playlists[0].tracks.clone();
    let offset = serde_json::json!({ "userLyricOffsetMs": 500 });
    for id in ids {
        update_members_in(&database, None, &track(id, ""), 9, |existing| {
            Ok(TrackInfo {
                sync_payload: Some(edited_sync_payload(existing, offset.as_object().unwrap())?),
                ..existing.clone()
            })
        })
        .unwrap();
    }

    let after = load(&database).playlists[0].tracks.clone();
    let songs = |tracks: &[TrackInfo]| {
        tracks_to_sync_songs_pub(tracks)
            .iter()
            .map(|song| (song.identity(), song.sync_membership_tokens.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(songs(&after), songs(&before));
    assert_eq!(
        tracks_to_sync_songs_pub(&after)[0].user_lyric_offset_ms,
        500
    );
    assert_eq!(row(&database, FAVORITES).0, 4);
    assert_summary_is_current(&database);
}

const MOD_SONG: &str = "mod:v1:com.example.radio:U29uZw";
const OTHER_MOD_SONG: &str = "mod:v1:com.example.radio:T3RoZXI";
const SERVER_SONG: &str = "subsonic:v1:0f5a9f0e-3c52-4f0b-9a36-0b6c1b6f0c11:QWJDZA";

fn synced(id: &str, membership: i64) -> TrackInfo {
    let mut song = track(id, "");
    song.source = if id.starts_with("mod:") {
        TrackSource::Mod
    } else {
        TrackSource::Subsonic
    };
    attach_sync_membership_token_pub(&mut song, token(membership));
    song
}

/// 不认识这类来源的旧版存下的样子：来源是本地，编号是纯数字，键和现在算的不同
fn stored_by_an_older_release(id: &str, membership: i64) -> TrackInfo {
    let song = synced(id, membership);
    TrackInfo {
        id: song.sync_payload.as_ref().unwrap().id.clone(),
        source: TrackSource::Local,
        playlist_key: Some(format!("{membership}|old|")),
        ..song
    }
}

fn library_of(tracks: Vec<TrackInfo>) -> UserDatabase {
    let database = library();
    let mut store = load(&database);
    store.playlists[0].tracks = tracks;
    store.playlists[0].modified_at = 42;
    save(&database, &store);
    database
}

/// 返回以后还要不要再认一遍
fn recognize_once(database: &UserDatabase) -> bool {
    recognize_synced_tracks_once(database).unwrap();
    !database
        .read(|connection| db::meta::is_flag_set(connection, SYNCED_SOURCES_KEY))
        .unwrap()
}

/// 回归：旧版把同步来的模组歌曲存成本地歌曲，更新后同一首歌有两行，删掉一行另一行也没了
#[test]
fn synced_songs_stored_as_local_files_get_their_source_back_once() {
    let local_file = TrackInfo {
        source: TrackSource::Local,
        ..track("local:song", "")
    };
    let renamed = TrackInfo {
        title: "Renamed".into(),
        ..stored_by_an_older_release(OTHER_MOD_SONG, 2)
    };
    let database = library_of(vec![
        stored_by_an_older_release(MOD_SONG, 1),
        synced(MOD_SONG, 1),
        local_file,
        renamed,
        stored_by_an_older_release(SERVER_SONG, 3),
    ]);
    let untouched = row(&database, load(&database).playlists[1].id);

    assert!(!recognize_once(&database));

    let store = load(&database);
    assert_eq!(
        ids(&store, 0),
        [MOD_SONG, "local:song", OTHER_MOD_SONG, SERVER_SONG]
    );
    let tracks = &store.playlists[0].tracks;
    assert_eq!(tracks[2].source, TrackSource::Mod);
    assert_eq!(tracks[2].title, "Renamed");
    assert_eq!(tracks[3].source, TrackSource::Subsonic);
    // 整理不算用户改过歌单，否则同步会拿它盖掉别的设备刚改的
    assert_eq!(row(&database, FAVORITES).2, 42);
    assert_eq!(row(&database, store.playlists[1].id), untouched);
    assert_summary_is_current(&database);

    assert!(remove_member_in(&database, FAVORITES, OTHER_MOD_SONG, deletion).unwrap());
    assert_eq!(
        ids(&load(&database), 0),
        [MOD_SONG, "local:song", SERVER_SONG]
    );
}

/// 旧的那份记着手机上的收藏，新的那份是在这台电脑上重新收藏的：删掉以后哪一次都不能留在云端
#[test]
fn copies_of_one_song_keep_every_time_it_was_added() {
    let database = library_of(vec![
        stored_by_an_older_release(MOD_SONG, 1),
        synced(MOD_SONG, 2),
        stored_by_an_older_release(OTHER_MOD_SONG, 3),
        stored_by_an_older_release(OTHER_MOD_SONG, 4),
    ]);

    assert!(!recognize_once(&database));

    assert_eq!(ids(&load(&database), 0), [MOD_SONG, OTHER_MOD_SONG]);
    assert_summary_is_current(&database);
    for (id, tokens) in [
        (MOD_SONG, [token(1), token(2)]),
        (OTHER_MOD_SONG, [token(3), token(4)]),
    ] {
        remove_member_in(&database, FAVORITES, id, deletion).unwrap();
        let deletions = load(&database).playlist_song_deletions;
        let written = deletions.last().unwrap();
        assert_eq!(written.removed_membership_tokens, tokens, "{id}");
    }
}

/// 一首歌读不出来时，资料库照样打开，其余的歌照样认回来；那一行原样留着，读得出来以后再认
#[test]
fn a_song_that_cannot_be_read_is_left_as_it_is_and_tried_again() {
    let skipped = stored_by_an_older_release(MOD_SONG, 1);
    let database = library_of(vec![
        skipped.clone(),
        stored_by_an_older_release(OTHER_MOD_SONG, 2),
    ]);
    let unreadable = r#"{"source":"later"}"#;
    let payloads = |database: &UserDatabase| -> Vec<(String, String)> {
        database
            .read(|connection| {
                Ok(connection
                    .prepare(
                        "SELECT track_id, member_payload_json FROM playlist_member
                         WHERE playlist_id = ?1 ORDER BY display_position",
                    )?
                    .query_map([FAVORITES], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect::<Result<_, _>>()?)
            })
            .unwrap()
    };
    let store_payload = |payload: &str| {
        database
            .write(|transaction| {
                Ok(transaction.execute(
                    "UPDATE playlist_member SET member_payload_json = ?1 WHERE track_id = ?2",
                    [payload, &skipped.id],
                )?)
            })
            .unwrap()
    };
    assert_eq!(store_payload(unreadable), 1);

    assert!(recognize_once(&database));

    let stored = payloads(&database);
    assert_eq!(stored[0], (skipped.id.clone(), unreadable.to_string()));
    assert_eq!(stored[1].0, OTHER_MOD_SONG);
    assert!(parse_member(&stored[1].1).is_ok());

    store_payload(&serde_json::to_string(&skipped).unwrap());
    assert!(!recognize_once(&database));
    assert_eq!(ids(&load(&database), 0), [MOD_SONG, OTHER_MOD_SONG]);
}

/// 改了来源的默认偏移以后，歌单里还是旧偏移的话，下次同步会拿它盖掉本机换算好的
#[test]
fn a_new_default_offset_reaches_the_playlists_so_a_sync_keeps_it() {
    const VIDEO: &str = "bilibili:170001";
    let song = |id: &str, offset| {
        let mut track = track(id, "");
        let mut song = track_to_sync_song(&track);
        song.user_lyric_offset_ms = offset;
        track.sync_payload = Some(song);
        track
    };
    let part = |cid: &str, offset| {
        let mut part = song(VIDEO, offset);
        part.sync_payload.as_mut().unwrap().sub_audio_id = Some(cid.into());
        part
    };
    let database = UserDatabase::open_in_memory().unwrap();
    let mut store = PlaylistStore::default();
    for name in ["Mixed", "Untouched"] {
        store.create(name.into());
    }
    // netease:3 的偏移和本机记录的不一样，netease:4 本机没有记录
    store.playlists[0].tracks = vec![
        song("netease:1", 500),
        song("netease:2", 200),
        song("netease:3", 70),
        song("netease:4", 500),
        part("11", 500),
        part("22", -40),
    ];
    store.playlists[1].tracks = vec![song("qq:1", 500)];
    for playlist in &mut store.playlists {
        playlist.modified_at = 1;
    }
    save(&database, &store);

    let records = |entries: &[(&str, i64)]| -> BTreeMap<String, i64> {
        entries
            .iter()
            .map(|(key, offset)| (key.to_string(), *offset))
            .collect()
    };
    let (first, second) = (format!("{VIDEO}:11"), format!("{VIDEO}:22"));
    let before = [
        ("netease:1", 500),
        ("netease:2", 200),
        ("netease:3", 90),
        ("qq:1", 500),
        (first.as_str(), 500),
        (second.as_str(), -40),
    ];
    database
        .write(|transaction| lyric_offsets::replace(transaction, &records(&before)))
        .unwrap();
    // 网易云默认多了 200。界面还不知道 netease:3 已经被同步从 40 改成了 90
    let changes: BTreeMap<String, OffsetChange> = [
        ("netease:1", 500),
        ("netease:2", 200),
        ("netease:3", 40),
        (first.as_str(), 500),
    ]
    .into_iter()
    .map(|(key, from)| {
        let to = from - 200;
        (
            key.to_string(),
            OffsetChange {
                from: Some(from),
                to,
            },
        )
    })
    .collect();
    let rebase = || {
        database
            .write(|transaction| rebase_lyric_offsets(transaction, &changes))
            .unwrap()
    };
    let playlists_changed = rebase();
    // 换算成 0 的也留着记录
    let after = [
        ("netease:1", 300),
        ("netease:2", 0),
        ("netease:3", 90),
        ("qq:1", 500),
        (first.as_str(), 300),
        (second.as_str(), -40),
    ];
    let recorded = || database.read(lyric_offsets::load_from).unwrap();
    assert_eq!(recorded(), records(&after));

    let stored = load(&database);
    let offsets = |playlist: usize| -> Vec<(String, i64)> {
        let tracks = stored.playlists[playlist].tracks.iter();
        tracks
            .map(|track| {
                let offset = track.sync_payload.as_ref().unwrap().user_lyric_offset_ms;
                (lyric_offsets::track_key(track), offset)
            })
            .collect()
    };
    // 同步汇总的就是歌单里的这些；说法不一的那一首仍听歌单的
    let mixed = offsets(0);
    let synced = mixed
        .iter()
        .filter(|(key, offset)| *offset != 0 && key != "netease:3")
        .map(|(key, offset)| (key.clone(), vec![*offset]))
        .collect();
    let adopted = database
        .write(|transaction| lyric_offsets::reconcile_with_synced(transaction, &synced))
        .unwrap();
    assert_eq!(adopted, None);

    assert_eq!(
        mixed.iter().map(|(_, offset)| *offset).collect::<Vec<_>>(),
        [300, 0, 70, 500, 300, -40]
    );
    // 比上次的改动晚，又不抢在别的设备刚改的歌名前面
    assert_eq!(stored.playlists[0].modified_at, 2);
    assert_eq!(
        (offsets(1), stored.playlists[1].modified_at),
        (vec![("qq:1".to_string(), 500)], 1)
    );
    assert!(playlists_changed);
    // 同一次改动送来两遍也不会换算两次
    assert!(!rebase());
    assert_eq!(recorded(), records(&after));

    // 手动调的那次记录没写成，歌单里已经是 70。不管两边现在是多少都换成最后的
    let forced = BTreeMap::from([(
        "netease:3".to_string(),
        OffsetChange {
            from: None,
            to: -130,
        },
    )]);
    let force = || {
        database
            .write(|transaction| rebase_lyric_offsets(transaction, &forced))
            .unwrap()
    };
    assert!(force());
    assert_eq!(recorded()["netease:3"], -130);
    let tracks = load(&database).playlists.remove(0).tracks;
    let payload = tracks[2].sync_payload.as_ref().unwrap();
    assert_eq!(payload.user_lyric_offset_ms, -130);
    assert!(!force());

    // 第一次调就没写进歌单的，歌单里还是没调过的 0
    let key = lyric_offsets::track_key(&tracks[1]);
    let forced = BTreeMap::from([(key, OffsetChange { from: None, to: 60 })]);
    database
        .write(|transaction| rebase_lyric_offsets(transaction, &forced))
        .unwrap();
    let tracks = load(&database).playlists.remove(0).tracks;
    let payload = tracks[1].sync_payload.as_ref().unwrap();
    assert_eq!(payload.user_lyric_offset_ms, 60);
}
