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

    assert_eq!(
        update_members_in(&database, None, &edited, 77, rename).unwrap(),
        2
    );
    let store = load(&database);
    assert_eq!(ids(&store, 0), ["netease:1", "netease:2"]);
    assert_eq!(store.playlists[0].tracks[1].title, "Edited");
    assert_eq!(store.playlists[1].tracks[0].title, "Edited");
    assert_eq!(store.playlists[0].modified_at, 77);
    assert_summary_is_current(&database);

    assert_eq!(
        update_members_in(&database, Some(FAVORITES), &edited, 99, rename).unwrap(),
        1
    );
    assert_eq!(load(&database).playlists[1].modified_at, 77);
    let absent = track("netease:404", "");
    assert_eq!(
        update_members_in(&database, None, &absent, 99, rename).unwrap(),
        0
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
