//! 一次加进多首歌，之后还能撤销。每次加歌都会给歌曲写上新的成员标识，撤销时只认那一次的标识，
//! 后来又加进去的歌、别的设备加的歌都留着（对齐 Android LocalPlaylistAddUndo）

use std::collections::HashSet;

use neri_common::error::AppResult;
use neri_library::library::lyric_offsets;
use neri_library::library::playlist::PlaylistStore;
use neri_library::sync::manager;
use neri_library::sync::merge::known_without_token;
use neri_model::sync::models::{SyncCausalToken, SyncPlaylistSongDeletion};
use tauri::{AppHandle, Emitter};

use super::library_cmd::{insert_tracks, sync_tokens, Placement};
use crate::state::TrackInfo;

/// 返回真正加进去的每一首歌的标识，全都在歌单里时为空
#[tauri::command]
pub async fn add_tracks_with_marks(
    app: AppHandle,
    playlist_id: i64,
    mut tracks: Vec<TrackInfo>,
    keep_added_at: Option<bool>,
) -> AppResult<Vec<SyncCausalToken>> {
    let placement = Placement::keeping_added_at(keep_added_at);
    let marks = PlaylistStore::update(|store| {
        lyric_offsets::forget_reset(&mut tracks)?;
        let mut marks = Vec::new();
        insert_tracks(store, playlist_id, tracks, placement, |count| {
            marks = sync_tokens(&app, count)?;
            Ok(marks.clone())
        })?;
        let changed = !marks.is_empty();
        Ok((marks, changed))
    })?;
    if !marks.is_empty() {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(marks)
}

/// 返回歌单里少了几首歌；别处也加过的歌只去掉这一次的标识，歌还在
#[tauri::command]
pub async fn take_back_marked_tracks(
    app: AppHandle,
    playlist_id: i64,
    marks: Vec<SyncCausalToken>,
) -> AppResult<usize> {
    let marks: HashSet<_> = marks.into_iter().collect();
    let device_id = manager::get_or_create_device_id_pub(&crate::sync_state::TauriSyncState(&app));
    let (removed, changed) = PlaylistStore::update(|store| {
        let result = take_back(store, playlist_id, &marks, &device_id);
        Ok((result, result.1))
    })?;
    if changed {
        let _ = app.emit("playlists-changed", ());
    }
    Ok(removed)
}

/// 返回 (少了几首歌, 歌单有没有变)
fn take_back(
    store: &mut PlaylistStore,
    playlist_id: i64,
    marks: &HashSet<SyncCausalToken>,
    device_id: &str,
) -> (usize, bool) {
    let Some(playlist) = store.playlists.iter_mut().find(|p| p.id == playlist_id) else {
        return (0, false);
    };
    let before = playlist.tracks.len();
    let mut taken = Vec::new();
    playlist.tracks.retain_mut(|track| {
        let Some(song) = track.sync_payload.as_mut() else {
            return true;
        };
        let (mine, others): (Vec<_>, Vec<_>) = song
            .sync_membership_tokens
            .iter()
            .cloned()
            .partition(|token| marks.contains(token));
        if mine.is_empty() {
            return true;
        }
        // 云端早就有这首歌，只是旧版没给它写标识。刚同步过，现在它认的就是这一次的标识，不能收回
        if mine.iter().any(known_without_token) {
            return true;
        }
        let added_elsewhere = !others.is_empty();
        song.sync_membership_tokens = others;
        taken.extend(mine);
        added_elsewhere
    });
    if taken.is_empty() {
        return (0, false);
    }
    playlist.touch(chrono::Utc::now().timestamp_millis());
    let removed = before - playlist.tracks.len();
    store.record_playlist_song_deletion(SyncPlaylistSongDeletion::undone_additions(
        playlist_id.to_string(),
        taken,
        chrono::Utc::now().timestamp_millis(),
        device_id.to_owned(),
    ));
    (removed, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use neri_library::library::playlist::Playlist;
    use neri_library::sync::merge::{remember_untokened, three_way_merge, SyncBase};
    use neri_model::sync::models::{SyncData, SyncPlaylist, SyncSong};

    fn token(device: &str, counter: i64) -> SyncCausalToken {
        SyncCausalToken {
            device_id: device.into(),
            counter,
        }
    }

    fn song(id: &str) -> TrackInfo {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "artist": "A", "album": "", "duration_ms": 1000,
            "cover_url": null, "url": "", "source": "netease",
        }))
        .unwrap()
    }

    fn ids(store: &PlaylistStore) -> Vec<&str> {
        let tracks = &store.playlists[0].tracks;
        tracks.iter().map(|track| track.id.as_str()).collect()
    }

    #[test]
    fn undo_takes_out_only_what_that_addition_put_in() {
        let mut store = PlaylistStore::default();
        store.playlists = vec![Playlist {
            id: 1,
            name: "Favorites".into(),
            tracks: Vec::new(),
            modified_at: 1,
        }];
        let add = |store: &mut PlaylistStore, songs: &[&str], first: i64| {
            let mut marks = Vec::new();
            let songs = songs.iter().map(|id| song(id)).collect();
            insert_tracks(store, 1, songs, Placement::Top, |count| {
                marks = (0..count as i64)
                    .map(|n| token("desktop", first + n))
                    .collect();
                Ok(marks.clone())
            })
            .unwrap();
            marks.into_iter().collect::<HashSet<_>>()
        };
        add(&mut store, &["netease:1"], 1);
        let marks = add(
            &mut store,
            &["netease:1", "netease:2", "netease:3", "netease:4"],
            10,
        );
        assert_eq!(
            marks.len(),
            3,
            "a song that was there already is not added again"
        );

        // 手机也收藏过 3；4 取消后又收藏了一次
        let playlist = &mut store.playlists[0];
        let shared = playlist
            .tracks
            .iter_mut()
            .find(|t| t.id == "netease:3")
            .unwrap();
        let tokens = &mut shared.sync_payload.as_mut().unwrap().sync_membership_tokens;
        tokens.push(token("phone", 7));
        playlist.tracks.retain(|track| track.id != "netease:4");
        add(&mut store, &["netease:4"], 20);

        // 手机的时钟更快，同步来的版本在未来，撤销也要比它新
        let phone = chrono::Utc::now().timestamp_millis() as u64 + 600_000;
        store.playlists[0].modified_at = phone;

        assert_eq!(take_back(&mut store, 1, &marks, "desktop"), (1, true));
        assert_eq!(store.playlists[0].modified_at, phone + 1);
        assert_eq!(ids(&store), ["netease:4", "netease:3", "netease:1"]);
        let kept = store.playlists[0].tracks[1].sync_payload.as_ref().unwrap();
        assert_eq!(kept.sync_membership_tokens, [token("phone", 7)]);
        let mut deleted: Vec<_> = store
            .playlist_song_deletions
            .iter()
            .flat_map(|deletion| deletion.removed_membership_tokens.clone())
            .collect();
        deleted.sort_by_key(|token| token.counter);
        assert_eq!(deleted, [token("desktop", 10), token("desktop", 11)]);

        assert_eq!(take_back(&mut store, 1, &marks, "desktop"), (0, false));
    }

    /// 回归：撤销的记录带着删除时间，第一次同步时把云端早就收藏的同一首歌（旧版写的，没有令牌）一起删了
    #[test]
    fn an_undo_leaves_an_older_copy_in_the_cloud_alone() {
        let playlist_id = -1001;
        for added_at in [5, 0] {
            let playlist = |tracks| Playlist {
                id: playlist_id,
                name: "Mix".into(),
                tracks,
                modified_at: 1,
            };
            let mut store = PlaylistStore::default();
            store.playlists = vec![playlist(Vec::new())];
            let marks = vec![token("desktop", 1)];
            insert_tracks(
                &mut store,
                playlist_id,
                vec![song("netease:1")],
                Placement::Top,
                |_| Ok(marks.clone()),
            )
            .unwrap();
            let added = store.playlists[0].tracks[0].sync_payload.clone().unwrap();
            let marks = marks.into_iter().collect();
            assert_eq!(take_back(&mut store, playlist_id, &marks, "desktop").0, 1);

            let data = |songs, modified_at| SyncData {
                playlists: vec![SyncPlaylist {
                    id: playlist_id.to_string(),
                    name: "Mix".into(),
                    songs,
                    created_at: 1,
                    modified_at,
                    is_deleted: false,
                    song_order_version: 1,
                }],
                ..Default::default()
            };
            let mut local = data(Vec::new(), store.playlists[0].modified_at as i64);
            local.playlist_song_deletions = store.playlist_song_deletions.clone();
            let mut old = added.clone();
            old.sync_membership_tokens.clear();
            old.added_at = added_at;
            let merged = three_way_merge(&local, &data(vec![old], 5), 0, &SyncBase::default());
            assert_eq!(merged.playlists[0].songs.len(), 1, "added at {added_at}");

            // 撤销之前已经传上去的那一次加入照样收回
            let merged = three_way_merge(&local, &data(vec![added], 5), 0, &SyncBase::default());
            assert!(merged.playlists[0].songs.is_empty());
        }
    }

    fn favorites(songs: Vec<SyncSong>, modified_at: i64) -> SyncData {
        SyncData {
            playlists: vec![SyncPlaylist {
                id: "-1001".into(),
                name: "Mix".into(),
                songs,
                created_at: 1,
                modified_at,
                is_deleted: false,
                song_order_version: 1,
            }],
            ..Default::default()
        }
    }

    fn untokened(id: &str) -> SyncSong {
        SyncSong {
            added_at: 5,
            ..manager::track_to_sync_song(&song(id))
        }
    }

    /// 回归：加歌后撤销，空收藏传上去，另一台设备第一次同步时把自己的旧收藏清空了
    #[test]
    fn an_undone_addition_does_not_empty_the_favorites_of_another_device() {
        let mut store = PlaylistStore::default();
        store.playlists = vec![Playlist {
            id: -1001,
            name: "Mix".into(),
            tracks: Vec::new(),
            modified_at: 1,
        }];
        let marks = vec![token("undo-first", 1)];
        insert_tracks(
            &mut store,
            -1001,
            vec![song("netease:1")],
            Placement::Top,
            |_| Ok(marks.clone()),
        )
        .unwrap();
        take_back(
            &mut store,
            -1001,
            &marks.into_iter().collect(),
            "undo-first",
        );
        let mut cloud = favorites(Vec::new(), store.playlists[0].modified_at as i64);
        cloud.playlist_song_deletions = store.playlist_song_deletions;
        let other = favorites(vec![untokened("netease:1"), untokened("netease:2")], 5);
        for (local, remote) in [(&other, &cloud), (&cloud, &other)] {
            let merged = three_way_merge(local, remote, 0, &SyncBase::default());
            assert_eq!(merged.playlists[0].songs.len(), 2);
        }
    }

    /// 回归：云端早就收藏过的歌又加了一次，第一次同步完再撤销，云端那一份也没了
    #[test]
    fn an_undo_after_the_first_sync_keeps_what_the_cloud_already_had() {
        let marks = vec![token("undo-later", 1), token("undo-later", 2)];
        let mut store = PlaylistStore::default();
        store.playlists = vec![Playlist {
            id: -1001,
            name: "Mix".into(),
            tracks: Vec::new(),
            modified_at: 1,
        }];
        insert_tracks(
            &mut store,
            -1001,
            vec![song("netease:1"), song("netease:2")],
            Placement::Top,
            |_| Ok(marks.clone()),
        )
        .unwrap();
        let songs = store.playlists[0].tracks.iter();
        let local = favorites(
            songs
                .map(|track| track.sync_payload.clone().unwrap())
                .collect(),
            9,
        );
        remember_untokened(&local, &favorites(vec![untokened("netease:1")], 5));
        let marks = marks.into_iter().collect();
        assert_eq!(take_back(&mut store, -1001, &marks, "undo-later").0, 1);
        assert_eq!(ids(&store), ["netease:1"]);
    }
}
