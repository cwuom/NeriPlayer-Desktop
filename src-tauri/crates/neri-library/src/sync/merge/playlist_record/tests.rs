use super::super::tests::Sequence;
use super::*;

mod song_details;

fn song(id: &str, added_at: i64) -> SyncSong {
    SyncSong {
        id: id.into(),
        name: format!("song {id}"),
        album: "netease".into(),
        added_at,
        sync_metadata_version: CURRENT_SYNC_METADATA_VERSION,
        ..Default::default()
    }
}

/// 应用自己加的歌都带成员令牌，只有旧备份里的没有
fn added(id: &str, added_at: i64) -> SyncSong {
    let token = SyncCausalToken {
        device_id: "device".into(),
        counter: added_at,
    };
    SyncSong {
        sync_membership_tokens: vec![token],
        ..song(id, added_at)
    }
}

fn deletion(song_id: &str, deleted_at: i64) -> SyncPlaylistSongDeletion {
    SyncPlaylistSongDeletion {
        playlist_id: "7".into(),
        song_id: song_id.into(),
        album: "netease".into(),
        deleted_at,
        device_id: "device".into(),
        ..Default::default()
    }
}

fn playlist(id: &str, songs: Vec<SyncSong>) -> SyncPlaylist {
    SyncPlaylist {
        id: id.into(),
        name: "old".into(),
        songs,
        created_at: 1,
        modified_at: 20,
        is_deleted: false,
        song_order_version: DISPLAY_ORDER_SONG_ORDER_VERSION,
    }
}

/// GitHub 仓库或 WebDAV 目录
struct Cloud {
    data: SyncData,
    uploads: usize,
}

#[derive(Clone)]
struct Device {
    data: SyncData,
    /// 正在改动的歌单
    current: &'static str,
    targets: Vec<(SyncBase, i64)>,
    /// 还没有这份记录的旧版桌面端
    outdated: bool,
}

impl Device {
    fn sync(&mut self, cloud: &mut Cloud, now: i64) {
        self.sync_target(0, cloud, now);
    }

    /// 与正式同步一样：合并、有变化才上传、写回本机，再记下这个目标的样子
    fn sync_target(&mut self, target: usize, cloud: &mut Cloud, now: i64) {
        let (base, last_sync_time) = &mut self.targets[target];
        let mut merged = three_way_merge(&self.data, &cloud.data, *last_sync_time, base);
        let mut pending = pending_renames(&self.data, &cloud.data, *last_sync_time, base);
        if self.outdated {
            pending.clear();
            for playlist in &mut merged.playlists {
                playlist.name =
                    outdated_name(&self.data, &cloud.data, &playlist.id, *last_sync_time);
            }
        }
        let mut published = merged.clone();
        for playlist in &mut published.playlists {
            if let Some(name) = pending.get(&playlist.id) {
                playlist.name.clone_from(name);
            }
        }
        if has_data_changed(&cloud.data, &published) {
            cloud.data = published;
            cloud.uploads += 1;
        }
        // 与正式存储一样，没有歌的歌单不会留下记录
        base.songs = merged
            .playlists
            .iter()
            .filter(|playlist| !playlist.songs.is_empty())
            .map(|playlist| {
                let keys = playlist
                    .songs
                    .iter()
                    .map(|song| song.identity().stable_key());
                (playlist.id.clone(), keys.collect())
            })
            .collect();
        let order = merged.playlists.iter().map(|item| item.id.clone());
        base.playlist_order = Some(order.collect());
        if !self.outdated {
            let previous = std::mem::take(&mut base.records);
            base.records = record_playlists(&merged.playlists, &pending, previous);
        }
        *last_sync_time = now;
        self.data = merged;
    }

    fn playlist(&self) -> &SyncPlaylist {
        let mut playlists = self.data.playlists.iter();
        playlists.find(|item| item.id == self.current).unwrap()
    }

    /// 自动同步总是按同一个顺序同步完全部目标
    fn sync_all(&mut self, clouds: &mut [Cloud], now: &mut i64) {
        for (target, cloud) in clouds.iter_mut().enumerate() {
            *now += 10;
            self.sync_target(target, cloud, *now);
        }
    }

    fn edit(&mut self) -> &mut SyncPlaylist {
        let mut playlists = self.data.playlists.iter_mut();
        playlists.find(|item| item.id == self.current).unwrap()
    }

    fn rename(&mut self, name: &str, now: i64) {
        let playlist = self.edit();
        playlist.name = name.into();
        playlist.modified_at = now;
    }

    /// 应用按新的先后重写加入时间
    fn reorder_songs(&mut self, ids: &[&str], now: i64) {
        let playlist = self.edit();
        let songs = std::mem::take(&mut playlist.songs);
        playlist.songs = ids
            .iter()
            .zip(0..)
            .map(|(id, position)| SyncSong {
                added_at: now - position,
                ..songs.iter().find(|song| song.id == *id).unwrap().clone()
            })
            .collect();
        playlist.modified_at = now;
    }

    /// 拖动任何一个歌单都会刷新全部歌单的修改时间
    fn drag_playlists(&mut self, now: i64) {
        self.data.playlists.reverse();
        for playlist in &mut self.data.playlists {
            playlist.modified_at = now;
        }
    }

    fn song_ids(&self) -> Vec<&str> {
        song_order(self.playlist())
    }

    fn name(&self) -> &str {
        &self.playlist().name
    }
}

fn song_order(playlist: &SyncPlaylist) -> Vec<&str> {
    playlist.songs.iter().map(|song| song.id.as_str()).collect()
}

/// 旧版的规则：两边都改过、或看时间都没改过，都用本机的名字
fn outdated_name(local: &SyncData, remote: &SyncData, id: &str, last_sync_time: i64) -> String {
    let find = |data: &SyncData| data.playlists.iter().find(|item| item.id == id).cloned();
    match (find(local), find(remote)) {
        (Some(local), Some(remote))
            if local.modified_at > last_sync_time || remote.modified_at <= last_sync_time =>
        {
            local.name
        }
        (_, Some(remote)) => remote.name,
        (local, None) => local.unwrap().name,
    }
}

fn merge_one(
    local: &SyncPlaylist,
    remote: &SyncPlaylist,
    last_sync_time: i64,
    base: &SyncBase,
) -> SyncPlaylist {
    let [local, remote] = [local, remote].map(|playlist| SyncData {
        playlists: vec![playlist.clone()],
        ..Default::default()
    });
    three_way_merge(&local, &remote, last_sync_time, base)
        .playlists
        .remove(0)
}

/// 两台设备和云端在 100 时完全一致
fn synced_pair(songs: Vec<SyncSong>) -> (Device, Device, Cloud) {
    let data = SyncData {
        playlists: vec![playlist("7", songs), playlist("8", vec![added("0", 1)])],
        ..Default::default()
    };
    let mut cloud = Cloud {
        data: data.clone(),
        uploads: 0,
    };
    let mut device = Device {
        data,
        current: "7",
        targets: vec![(SyncBase::default(), 0)],
        outdated: false,
    };
    device.sync(&mut cloud, 100);
    assert_eq!(cloud.uploads, 0);
    (device.clone(), device, cloud)
}

/// 没有人再改动时，两台设备轮流同步几次就该一致，并且不再上传
fn settle(first: &mut Device, second: &mut Device, cloud: &mut Cloud) {
    stop_uploading(first, second, cloud);
    assert!(!has_data_changed(&first.data, &second.data));
    assert!(!has_data_changed(&first.data, &cloud.data));
}

fn stop_uploading(first: &mut Device, second: &mut Device, cloud: &mut Cloud) {
    let mut now = 1_000;
    let mut uploads = 0;
    for round in 0..6 {
        for device in [&mut *first, &mut *second] {
            now += 10;
            device.sync(cloud, now);
        }
        if round == 1 {
            uploads = cloud.uploads;
        }
    }
    assert_eq!(cloud.uploads, uploads, "uploads never stop");
}

/// 刚从已发布的旧版升级上来：只知道上次同步过哪些歌
fn forget_records(device: &mut Device) {
    let base = &mut device.targets[0].0;
    base.records.clear();
    base.playlist_order = None;
}

#[test]
fn a_rename_survives_a_later_edit_of_the_same_playlist() {
    let edits: [fn(&mut Device); 2] = [
        |device| device.drag_playlists(300),
        |device| {
            let playlist = device.edit();
            playlist.songs.insert(0, added("9", 300));
            playlist.modified_at = 300;
        },
    ];
    for edit in edits {
        let (mut first, mut second, mut cloud) = synced_pair(vec![added("1", 10)]);
        first.rename("new", 200);
        edit(&mut second);
        let edited = second.song_ids().join(",");
        second.sync(&mut cloud, 310);
        settle(&mut first, &mut second, &mut cloud);
        assert_eq!(second.name(), "new");
        assert_eq!(second.song_ids().join(","), edited);
    }
}

#[test]
fn a_song_order_survives_a_later_drag_of_the_playlists() {
    let songs = vec![added("1", 30), added("2", 20), added("3", 10)];
    let (mut first, mut second, mut cloud) = synced_pair(songs);
    first.reorder_songs(&["3", "1", "2"], 200);
    second.drag_playlists(300);
    second.sync(&mut cloud, 310);
    settle(&mut first, &mut second, &mut cloud);
    assert_eq!(second.song_ids(), ["3", "1", "2"]);
}

/// 旧备份里的歌没有成员令牌，歌单时间也还是备份时的
#[test]
fn songs_restored_from_an_old_backup_survive_a_later_drag() {
    for had_songs in [true, false] {
        for recorded in [true, false] {
            let songs = if had_songs {
                vec![song("1", 10)]
            } else {
                vec![]
            };
            let (mut first, mut second, mut cloud) = synced_pair(songs);
            first.edit().songs.insert(0, song("5", 15));
            first.edit().modified_at = 40;
            second.drag_playlists(300);
            second.sync(&mut cloud, 310);
            if !recorded {
                forget_records(&mut first);
            }
            settle(&mut first, &mut second, &mut cloud);
            assert!(second.song_ids().contains(&"5"), "recorded: {recorded}");
        }
    }
}

/// 没有成员令牌的歌被删掉时，另一边那份原样的副本不能把它带回来
#[test]
fn a_removed_song_without_tokens_stays_removed_after_a_later_drag() {
    for recorded in [true, false] {
        let songs = vec![song("1", 30), song("2", 20)];
        let (mut first, mut second, mut cloud) = synced_pair(songs);
        first.edit().songs.remove(0);
        first.edit().modified_at = 200;
        second.drag_playlists(300);
        second.sync(&mut cloud, 310);
        if !recorded {
            forget_records(&mut first);
        }
        settle(&mut first, &mut second, &mut cloud);
        assert_eq!(second.song_ids(), ["2"]);
    }
}

/// 两台设备各自加过同一首歌：一台删掉自己加的那份，删不掉另一台加的
#[test]
fn a_song_added_twice_survives_the_removal_of_one_copy() {
    let (mut first, mut second, mut cloud) = synced_pair(vec![added("1", 30), added("2", 20)]);
    let copy = SyncCausalToken {
        device_id: "other".into(),
        counter: 1,
    };
    let removed = first.edit().songs.remove(0);
    first.edit().modified_at = 300;
    first.data.playlist_song_deletions = vec![SyncPlaylistSongDeletion {
        removed_membership_tokens: removed.sync_membership_tokens,
        ..deletion("1", 300)
    }];
    second.edit().songs[0]
        .sync_membership_tokens
        .push(copy.clone());
    second.edit().modified_at = 200;
    second.sync(&mut cloud, 310);
    settle(&mut first, &mut second, &mut cloud);
    assert_eq!(first.song_ids(), ["1", "2"]);
    assert_eq!(first.playlist().songs[0].sync_membership_tokens, [copy]);
}

/// 还没收到新歌的旧版把歌单清空：它删掉的歌有删除记录，没见过的那首不能跟着消失
/// 没有令牌的删除记录分不清删的是哪一次加入，带令牌的歌只听令牌的，和 Android 一样留下
#[test]
fn a_song_added_again_survives_a_deletion_without_tokens() {
    for removal_uploaded_first in [true, false] {
        let songs = vec![added("2", 200), added("1", 10)];
        let (mut first, mut second, mut cloud) = synced_pair(songs);
        second.edit().songs.retain(|song| song.id == "1");
        second.edit().modified_at = 300;
        second.data.playlist_song_deletions = vec![deletion("2", 300)];
        first.drag_playlists(400);
        if removal_uploaded_first {
            second.sync(&mut cloud, 410);
        } else {
            first.sync(&mut cloud, 410);
        }
        settle(&mut first, &mut second, &mut cloud);
        assert_eq!(first.song_ids(), ["2", "1"]);
    }
}

#[test]
fn clearing_a_playlist_elsewhere_keeps_a_song_it_never_had() {
    for recorded in [true, false] {
        let (mut first, _, mut cloud) = synced_pair(vec![song("1", 30)]);
        first.edit().songs.insert(0, song("5", 40));
        first.sync(&mut cloud, 210);
        if !recorded {
            forget_records(&mut first);
        }
        let cleared = &mut cloud.data;
        cleared.playlists[0].songs.clear();
        cleared.playlists[0].modified_at = 300;
        cleared.playlist_song_deletions = vec![deletion("1", 300)];
        first.sync(&mut cloud, 310);
        assert_eq!(first.song_ids(), ["5"], "recorded: {recorded}");
    }
}

/// 重排会改写加入时间，清空前就有的歌不能因此看着像后来才加的；清空的人没见过的歌要留下，
/// 哪怕它很早以前被删过一次
#[test]
fn reordering_a_playlist_that_was_cleared_elsewhere_does_not_bring_songs_back() {
    let (first, _, mut cloud) = synced_pair(vec![song("1", 30), song("2", 20)]);
    let recorded = first.targets[0].0.records.clone();
    // 这几首歌也可能是从另一个同步目标来的，这个目标只记得歌单是空的
    let on_another_target = record_playlists(
        &[playlist("7", Vec::new())],
        &Default::default(),
        Default::default(),
    );
    cloud.data.playlists[0].songs.clear();
    cloud.data.playlists[0].modified_at = 210;
    cloud.data.playlist_song_deletions =
        vec![deletion("1", 200), deletion("2", 200), deletion("5", 5)];

    for records in [recorded, Default::default(), on_another_target] {
        let mut device = first.clone();
        device.targets[0].0.records = records;
        device.edit().songs.push(song("5", 15));
        device.reorder_songs(&["2", "1", "5"], 300);
        let mut cloud = Cloud {
            data: cloud.data.clone(),
            uploads: 0,
        };
        device.sync(&mut cloud, 310);
        assert_eq!(device.song_ids(), ["5"]);
    }
}

#[test]
fn a_song_restored_into_a_library_of_empty_playlists_is_kept() {
    let mut local = playlist("7", vec![song("5", 15)]);
    local.modified_at = 40;
    let mut remote = playlist("7", Vec::new());
    remote.modified_at = 300;
    let base = SyncBase {
        playlist_order: Some(vec!["7".into()]),
        ..Default::default()
    };
    assert_eq!(merge_one(&local, &remote, 100, &base).songs.len(), 1);
}

#[test]
fn a_newer_song_title_and_an_older_song_order_are_both_kept() {
    for order_uploaded_first in [true, false] {
        let songs = vec![added("1", 30), added("2", 20)];
        let (mut first, mut second, mut cloud) = synced_pair(songs);
        first.reorder_songs(&["2", "1"], 200);
        second.edit().songs[0].custom_name = Some("edited".into());
        second.edit().modified_at = 300;
        if order_uploaded_first {
            first.sync(&mut cloud, 310);
        } else {
            second.sync(&mut cloud, 310);
        }
        settle(&mut first, &mut second, &mut cloud);
        assert_eq!(first.song_ids(), ["2", "1"]);
        let title = first.playlist().songs[1].custom_name.clone();
        assert_eq!(title.as_deref(), Some("edited"));
    }
}

/// 各改了一个名字时谁的都不丢：云端留着先到的，两台设备各留各的，直到有一边再改名
#[test]
fn two_new_names_stay_apart_until_one_side_is_renamed() {
    for recorded in [true, false] {
        for renamed_again in ["first", "third"] {
            let (mut first, mut second, mut cloud) = synced_pair(Vec::new());
            first.rename("first", 200);
            second.rename("second", 300);
            if !recorded {
                forget_records(&mut first);
                forget_records(&mut second);
            }
            second.sync(&mut cloud, 310);
            stop_uploading(&mut first, &mut second, &mut cloud);
            assert_eq!([first.name(), second.name()], ["first", "second"]);
            assert_eq!(cloud.data.playlists[0].name, "second");

            let device = if renamed_again == "third" {
                &mut first
            } else {
                &mut second
            };
            device.rename(renamed_again, 2_000);
            settle(&mut first, &mut second, &mut cloud);
            assert_eq!(first.name(), renamed_again);
        }
    }
}

/// 升级后第一次同步还没有记录：本机时间看不出改动，不一样的名字只能是对方晚上传的
#[test]
fn a_rename_uploaded_late_is_taken_over_without_a_record() {
    let (mut first, mut second, mut cloud) = synced_pair(Vec::new());
    first.rename("new", 200);
    second.drag_playlists(300);
    second.sync(&mut cloud, 310);
    first.sync(&mut cloud, 320);
    forget_records(&mut second);
    let uploads = cloud.uploads;
    settle(&mut first, &mut second, &mut cloud);
    assert_eq!(second.name(), "new");
    assert_eq!(cloud.uploads, uploads);
}

#[test]
fn a_name_from_another_sync_target_is_passed_on_without_a_record() {
    let local = playlist("7", Vec::new());
    let mut newer = local.clone();
    newer.name = "from the other target".into();
    newer.modified_at = 60;
    let merged = merge_one(&newer, &local, 100, &SyncBase::default());
    assert_eq!(merged.name, "from the other target");
}

#[test]
fn a_device_that_is_not_updated_yet_does_not_start_an_upload_loop() {
    for outdated_first in [true, false] {
        for outdated_renames in [true, false] {
            let songs = vec![added("1", 30), added("2", 20)];
            let (mut first, mut second, mut cloud) = synced_pair(songs);
            let outdated = if outdated_first {
                &mut first
            } else {
                &mut second
            };
            outdated.outdated = true;
            forget_records(outdated);
            if outdated_renames == outdated_first {
                first.rename("new", 200);
                second.reorder_songs(&["2", "1"], 300);
            } else {
                second.rename("new", 200);
                first.reorder_songs(&["2", "1"], 300);
            }
            second.sync(&mut cloud, 310);
            settle(&mut first, &mut second, &mut cloud);
            assert_eq!(first.song_ids(), ["2", "1"]);
        }
    }
}

/// 断开后重新连上原来的目标，本机空的收藏歌单不能清掉云端的
#[test]
fn reconnecting_with_empty_favorites_takes_them_from_the_cloud() {
    let favorites = playlist("-1001", vec![song("1", 10)]);
    let key = favorites.songs[0].identity().stable_key();
    let base = SyncBase {
        songs: HashMap::from([(favorites.id.clone(), HashSet::from([key]))]),
        records: record_playlists(
            std::slice::from_ref(&favorites),
            &Default::default(),
            Default::default(),
        ),
        ..Default::default()
    };
    let empty = playlist("-1001", Vec::new());
    let songs_after = |last_sync_time| {
        merge_one(&empty, &favorites, last_sync_time, &base)
            .songs
            .len()
    };
    assert_eq!(songs_after(0), 1);
    assert_eq!(songs_after(100), 0, "clearing them on purpose still counts");
}

#[test]
fn a_confirmed_name_lets_the_next_rename_from_elsewhere_win() {
    let (first, mut second, mut cloud) = synced_pair(vec![added("1", 10)]);
    let mut renamed = first.clone();
    renamed.rename("new", 200);
    // 上传成功，本机却没有写回，记录还停在上一次
    let mut uploaded = renamed.clone();
    uploaded.sync(&mut cloud, 210);
    let records = &mut renamed.targets[0].0.records;
    confirm_published(
        records,
        &renamed.data.playlists,
        &cloud.data.playlists,
        &Default::default(),
    );

    second.sync(&mut cloud, 220);
    second.rename("newest", 230);
    second.sync(&mut cloud, 240);
    settle(&mut renamed, &mut second, &mut cloud);
    assert_eq!(renamed.name(), "newest");
}

/// 上传没有成功，本机改回了旧名，别的设备又自己改成同一个名字：以后改的为准
#[test]
fn a_name_that_never_reached_the_remote_does_not_hide_the_same_rename_from_elsewhere() {
    let (mut first, _, _) = synced_pair(vec![added("1", 10)]);
    first.rename("new", 200);
    let mut base = first.targets[0].0.clone();
    let published = first.data.playlists.clone();
    assert!(note_publishing(
        &mut base.records,
        &published,
        &published,
        &Default::default()
    ));

    first.rename("old", 300);
    let local = &first.data.playlists[0];
    for (renamed_elsewhere, expected) in [(400, "new"), (250, "old")] {
        let mut remote = published[0].clone();
        remote.modified_at = renamed_elsewhere;
        assert_eq!(merge_one(local, &remote, 100, &base).name, expected);
    }
}

/// 首次上传时歌曲还没按加入时间排好，写回本机后才排好，不能因此当成本机改过先后
#[test]
fn a_record_does_not_depend_on_the_stored_position_of_songs() {
    let unsorted = playlist("7", vec![song("1", 10), song("2", 20)]);
    let sorted = unsorted.normalized_for_display_order();
    assert_eq!(sorted.songs[0].id, "2");
    let record = |playlist| record_playlists(&[playlist], &Default::default(), Default::default());
    assert_eq!(record(unsorted), record(sorted));
}

fn synced_pair_with_two_targets() -> (Device, Device, [Cloud; 2]) {
    let (mut first, mut second, cloud) = synced_pair(vec![added("1", 30), added("2", 20)]);
    for device in [&mut first, &mut second] {
        let known = device.targets[0].clone();
        device.targets.push(known);
    }
    let clouds = [cloud.data.clone(), cloud.data].map(|data| Cloud { data, uploads: 0 });
    (first, second, clouds)
}

/// 等用户处理的改名在各设备上本来就不同，比较时放到一边
fn without_pending_names(data: &SyncData, devices: &[Device]) -> SyncData {
    let mut data = data.clone();
    for playlist in &mut data.playlists {
        let mut records = devices
            .iter()
            .flat_map(|device| &device.targets)
            .filter_map(|(base, _)| base.records.get(&playlist.id));
        if records.any(|record| record.remote_name.is_some()) {
            playlist.name.clear();
        }
    }
    data
}

/// 甲乙各有一份改动，乙的先只到了第二个目标；之后每台都按固定顺序同步两个目标
fn settle_after_a_missed_target(change: fn(&mut Device, usize, i64)) -> [Device; 2] {
    let (mut first, mut second, mut clouds) = synced_pair_with_two_targets();
    change(&mut first, 0, 200);
    change(&mut second, 1, 300);
    second.sync_target(1, &mut clouds[1], 310);
    second.drag_playlists(400);

    let mut now = 1_000;
    let mut uploads = 0;
    for round in 0..8 {
        first.sync_all(&mut clouds, &mut now);
        second.sync_all(&mut clouds, &mut now);
        if round == 3 {
            uploads = clouds[0].uploads + clouds[1].uploads;
        }
    }
    assert_eq!(clouds[0].uploads + clouds[1].uploads, uploads);
    let devices = [first, second];
    let [first, others @ ..] = [
        &devices[0].data,
        &devices[1].data,
        &clouds[0].data,
        &clouds[1].data,
    ]
    .map(|data| without_pending_names(data, &devices));
    assert!(others.iter().all(|other| !has_data_changed(&first, other)));
    devices
}

#[test]
fn changes_do_not_chase_each_other_through_two_targets() {
    let renamed = settle_after_a_missed_target(|device, index, now| {
        device.rename(["first", "second"][index], now);
    });
    assert_eq!(
        renamed.each_ref().map(Device::name),
        ["first", "second"],
        "both names wait for the user"
    );

    let reordered = settle_after_a_missed_target(|device, index, now| {
        device.reorder_songs([&["2", "1"], &["1", "2"]][index], now);
    });
    assert_eq!(reordered[0].playlist().songs.len(), 2);
}

/// 第一个目标合并后，歌单时间会变得和第二个目标一样，改回旧名仍是真的改动
#[test]
fn renaming_back_reaches_both_targets_after_a_later_drag() {
    let (mut first, mut second, mut clouds) = synced_pair_with_two_targets();
    let mut now = 1_000;
    first.rename("zzz", 200);
    for _ in 0..2 {
        first.sync_all(&mut clouds, &mut now);
        second.sync_all(&mut clouds, &mut now);
    }
    first.rename("old", 2_000);
    second.drag_playlists(3_000);
    now = 4_000;
    for _ in 0..2 {
        second.sync_all(&mut clouds, &mut now);
        first.sync_all(&mut clouds, &mut now);
    }
    assert_eq!([first.name(), second.name()], ["old", "old"]);
}

/// 两个名字都用过一轮之后再改回其中一个，不能把很早以前的交替当成两个目标在互相覆盖
#[test]
fn a_name_used_twice_before_reaches_both_targets_after_a_later_drag() {
    for renamed_uploaded_first in [true, false] {
        let (mut first, mut second, mut clouds) = synced_pair_with_two_targets();
        let mut now = 1_000;
        for name in ["another", "old"] {
            first.rename(name, now);
            for _ in 0..2 {
                first.sync_all(&mut clouds, &mut now);
                second.sync_all(&mut clouds, &mut now);
            }
        }
        first.rename("another", 2_000);
        second.drag_playlists(3_000);
        now = 4_000;
        if renamed_uploaded_first {
            first.sync_all(&mut clouds, &mut now);
        }
        for _ in 0..2 {
            second.sync_all(&mut clouds, &mut now);
            first.sync_all(&mut clouds, &mut now);
        }
        assert_eq!([first.name(), second.name()], ["another", "another"]);
    }
}

/// 手机端按同样的文本算指纹，长度数的是 UTF-16
#[test]
fn both_apps_order_alternating_songs_by_the_same_fingerprint() {
    let song = SyncSong {
        album: "专辑🎵".into(),
        channel_id: Some("netease".into()),
        media_uri: "uri".into(),
        ..song("5", 10)
    };
    let text = "5:10:4:专辑🎵7:netease0:3:uri";
    assert_eq!(
        shared_member_fingerprint(&[song]),
        hex::encode(Sha256::digest(text))
    );
}

/// 导入的歌加入时间可能都一样，先后只能看谁排在前面：两台设备拿着相反的两份，合并出来也要一样
#[test]
fn alternating_song_orders_settle_on_the_same_one_on_every_device() {
    let ordered = |ids: [&str; 3]| {
        let songs = ids.map(|id| SyncSong {
            added_at: 10,
            ..added(id, id.parse().unwrap())
        });
        playlist("7", songs.to_vec())
    };
    let (one, other) = (ordered(["1", "2", "3"]), ordered(["3", "1", "2"]));
    // 两种先后都已经在这个目标上轮到过一次
    let merged = [(&one, &other), (&other, &one)].map(|(local, remote)| {
        let records =
            [remote, local, remote]
                .into_iter()
                .fold(Default::default(), |records, playlist| {
                    record_playlists(std::slice::from_ref(playlist), &Default::default(), records)
                });
        let base = SyncBase {
            records,
            ..Default::default()
        };
        let merged = merge_one(local, remote, 100, &base);
        let again = merge_one(&merged, &merged, 100, &base);
        assert_eq!(song_order(&again), song_order(&merged));
        merged
    });
    assert_eq!(song_order(&merged[0]), song_order(&merged[1]));
}

/// 三个版本，而且两台设备的同步交错在一起
#[test]
fn three_versions_do_not_chase_each_other_through_two_targets() {
    let (mut first, mut second, mut clouds) = synced_pair_with_two_targets();
    first.rename("x", 200);
    first.sync_target(1, &mut clouds[1], 210);
    second.sync_target(1, &mut clouds[1], 220);
    first.rename("y", 300);
    first.sync_target(1, &mut clouds[1], 310);
    first.rename("z", 400);
    second.drag_playlists(500);
    let mut uploads = 0;
    for round in 0..16 {
        let now = 1_000 + round * 10;
        first.sync_target(0, &mut clouds[0], now);
        second.sync_target(0, &mut clouds[0], now + 1);
        second.sync_target(1, &mut clouds[1], now + 2);
        first.sync_target(1, &mut clouds[1], now + 3);
        if round == 11 {
            uploads = clouds[0].uploads + clouds[1].uploads;
        }
    }
    assert_eq!(clouds[0].uploads + clouds[1].uploads, uploads);
    assert!(!has_data_changed(&first.data, &second.data));
}

/// 随机改动的种类，[`SONG_EDITS_TOO`] 还会改歌曲信息
const PLAYLIST_EDITS: u64 = 6;
const SONG_EDITS_TOO: u64 = 8;

fn random_edit(device: &mut Device, sequence: &mut Sequence, now: i64, kinds: u64) {
    device.current = ["7", "8"][sequence.below(2) as usize];
    match sequence.below(kinds) {
        0 => device.rename(&format!("name {now}"), now),
        1 => device.drag_playlists(now),
        2 | 3 => {
            let playlist = device.edit();
            playlist.songs.insert(0, added(&now.to_string(), now));
            playlist.modified_at = now;
        }
        4 => {
            let mut ids: Vec<String> = device.song_ids().into_iter().map(String::from).collect();
            ids.reverse();
            let count = ids.len().max(1) as u64;
            ids.rotate_left(sequence.below(count) as usize);
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            device.reorder_songs(&ids, now);
        }
        kind @ (6 | 7) => {
            let count = device.playlist().songs.len().max(1) as u64;
            let playlist = device.edit();
            if let Some(song) = playlist.songs.get_mut(sequence.below(count) as usize) {
                song.custom_name = (kind == 6).then(|| format!("title {now}"));
                playlist.modified_at = now;
            }
        }
        _ if !device.playlist().songs.is_empty() => {
            let playlist = device.edit();
            let count = playlist.songs.len() as u64;
            let removed = playlist.songs.remove(sequence.below(count) as usize);
            playlist.modified_at = now;
            let deletion = SyncPlaylistSongDeletion {
                playlist_id: playlist.id.clone(),
                removed_membership_tokens: removed.sync_membership_tokens,
                ..deletion(&removed.id, now)
            };
            device.data.playlist_song_deletions.push(deletion);
        }
        _ => {}
    }
}

/// 随机改动、随机先后同步之后，所有设备必须一致并停止上传；最多一台还是旧版。
/// 每台设备依次同步全部目标与自动同步一样；也试每轮换一个起点，以及每轮都按同一个打乱的次序
fn devices_settle_after_random_edits(target_count: usize, with_outdated: bool, kinds: u64) {
    for seed in 1..=100 {
        let mut sequence = Sequence(seed);
        let (device, _, cloud) = synced_pair(vec![added("1", 10), added("2", 5)]);
        let mut devices = vec![device; 2 + sequence.below(2) as usize];
        for device in &mut devices {
            let known = device.targets[0].clone();
            device.targets.resize(target_count, known);
        }
        if with_outdated {
            devices[0].outdated = true;
            forget_records(&mut devices[0]);
        }
        let mut clouds: Vec<Cloud> = (0..target_count)
            .map(|_| Cloud {
                data: cloud.data.clone(),
                uploads: 0,
            })
            .collect();
        let mut now = 100;
        for _ in 0..40 {
            now += 10;
            let device = sequence.below(devices.len() as u64) as usize;
            if sequence.below(3) == 0 {
                let target = sequence.below(target_count as u64) as usize;
                devices[device].sync_target(target, &mut clouds[target], now);
            } else {
                random_edit(&mut devices[device], &mut sequence, now, kinds);
            }
        }
        let mut steps: Vec<usize> = (0..devices.len() * target_count).collect();
        if seed % 3 == 1 {
            for index in 1..steps.len() {
                steps.swap(index, sequence.below(index as u64 + 1) as usize);
            }
        }
        let mut uploads = 0;
        for round in 0..20 {
            for step in &steps {
                now += 10;
                let (device, target) = (step / target_count, step % target_count);
                devices[device].sync_target(target, &mut clouds[target], now);
            }
            if seed % 3 == 2 {
                steps.rotate_left(1);
            }
            if round == 14 {
                uploads = clouds.iter().map(|cloud| cloud.uploads).sum();
            }
        }
        let total: usize = clouds.iter().map(|cloud| cloud.uploads).sum();
        assert_eq!(total, uploads, "seed {seed}: uploads never stop");
        for device in &devices[1..] {
            assert!(
                !has_data_changed(
                    &without_pending_names(&devices[0].data, &devices),
                    &without_pending_names(&device.data, &devices)
                ),
                "seed {seed}: devices disagree"
            );
        }
    }
}

#[test]
fn devices_sharing_one_target_settle_and_stop_uploading() {
    devices_settle_after_random_edits(1, false, PLAYLIST_EDITS);
}

#[test]
fn devices_with_two_targets_settle_and_stop_uploading() {
    devices_settle_after_random_edits(2, false, PLAYLIST_EDITS);
}

#[test]
fn one_device_without_the_update_still_settles_with_the_others() {
    devices_settle_after_random_edits(1, true, PLAYLIST_EDITS);
}
