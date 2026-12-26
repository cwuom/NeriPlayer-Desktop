//! 前半部分与 Android SyncDataMergerTest 的歌单先后用例一一对应

use super::*;

fn playlist(id: i64, modified_at: i64) -> SyncPlaylist {
    SyncPlaylist {
        id: id.to_string(),
        name: format!("playlist {id}"),
        songs: Vec::new(),
        created_at: 10,
        modified_at,
        is_deleted: false,
        song_order_version: DISPLAY_ORDER_SONG_ORDER_VERSION,
    }
}

fn deleted(id: i64, modified_at: i64) -> SyncPlaylist {
    SyncPlaylist {
        is_deleted: true,
        ..playlist(id, modified_at)
    }
}

fn data(playlists: &[SyncPlaylist]) -> SyncData {
    SyncData {
        playlists: playlists.to_vec(),
        ..Default::default()
    }
}

/// 这个同步目标上次同步后留下的样子
fn synced_with(playlists: &[SyncPlaylist]) -> SyncBase {
    let active = playlists.iter().filter(|playlist| !playlist.is_deleted);
    SyncBase {
        playlist_order: Some(active.map(|playlist| playlist.id.clone()).collect()),
        ..Default::default()
    }
}

fn merge(local: &[SyncPlaylist], remote: &[SyncPlaylist], base: &SyncBase) -> SyncData {
    three_way_merge(&data(local), &data(remote), 100, base)
}

fn merged_order(local: &[SyncPlaylist], remote: &[SyncPlaylist]) -> Vec<i64> {
    all_ids(&merge(local, remote, &SyncBase::default()))
}

fn all_ids(data: &SyncData) -> Vec<i64> {
    let ids = data.playlists.iter().map(|playlist| playlist.id.parse());
    ids.map(Result::unwrap).collect()
}

#[test]
fn the_side_that_was_dragged_last_decides_the_order() {
    let local = [playlist(1, 50), playlist(2, 50)];
    let remote = [playlist(2, 200), playlist(1, 200)];
    assert_eq!(merged_order(&local, &remote), [2, 1]);
    let dragged = [playlist(1, 300), playlist(2, 300)];
    assert_eq!(merged_order(&dragged, &remote), [1, 2]);
}

#[test]
fn a_device_that_dragged_nothing_follows_the_shared_order_and_uploads_nothing() {
    let local = [playlist(1, 200), playlist(2, 200)];
    let remote = [playlist(2, 200), playlist(1, 200)];
    for base in [SyncBase::default(), synced_with(&local)] {
        let merged = merge(&local, &remote, &base);
        assert_eq!(all_ids(&merged), [2, 1]);
        assert!(!has_data_changed(&data(&remote), &merged));
    }
}

#[test]
fn an_order_taken_over_from_another_sync_target_is_settled_by_the_same_choice() {
    let one = [playlist(1, 200), playlist(2, 200)];
    let other = [playlist(2, 200), playlist(1, 200)];
    assert_eq!(all_ids(&merge(&one, &other, &synced_with(&other))), [1, 2]);
    assert_eq!(all_ids(&merge(&other, &one, &synced_with(&one))), [1, 2]);
}

#[test]
fn playlists_created_on_both_sides_keep_the_order_of_the_later_drag() {
    let added = [playlist(1, 200), playlist(2, 200), playlist(4, 250)];
    let dragged = [playlist(3, 300), playlist(1, 300), playlist(2, 300)];
    assert_eq!(merged_order(&added, &dragged), [3, 1, 2, 4]);
    assert_eq!(merged_order(&dragged, &added), [3, 1, 2, 4]);
}

#[test]
fn a_playlist_restored_after_its_deletion_returns_to_its_place() {
    let restored = [playlist(2, 300), playlist(1, 50)];
    let gone = [playlist(1, 50), deleted(2, 200)];
    assert_eq!(merged_order(&restored, &gone), [2, 1]);
    assert_eq!(merged_order(&gone, &restored), [2, 1]);
}

#[test]
fn editing_one_playlist_does_not_undo_a_drag_made_on_another_device() {
    let edited = [playlist(1, 300), playlist(2, 50)];
    let dragged = [playlist(2, 200), playlist(1, 200)];
    assert_eq!(merged_order(&edited, &dragged), [2, 1]);
    assert_eq!(merged_order(&dragged, &edited), [2, 1]);
}

#[test]
fn a_new_playlist_keeps_its_place_and_a_deleted_one_needs_no_second_upload() {
    let synced = [playlist(1, 200), playlist(2, 200)];
    let local = [playlist(3, 300), playlist(2, 200), deleted(1, 300)];
    let merged = merge(&local, &synced, &SyncBase::default());
    assert_eq!(all_ids(&merged), [3, 2, 1]);
    for device in [&local[..], &synced[..]] {
        let again = merge(device, &merged.playlists, &SyncBase::default());
        assert!(!has_data_changed(&merged, &again));
    }
}

#[test]
fn deleted_playlists_get_the_same_order_on_every_device() {
    let gone = [deleted(9, 50), deleted(10, 50), deleted(2, 50)];
    let reversed = [deleted(2, 50), deleted(10, 50), deleted(9, 50)];
    assert_eq!(merged_order(&gone, &[]), [10, 2, 9]);
    assert_eq!(merged_order(&[], &reversed), [10, 2, 9]);
}

#[test]
fn playlists_that_met_for_the_first_time_start_with_the_local_ones() {
    let local = [playlist(-1001, 0), playlist(1, 10)];
    let remote = [playlist(-1001, 900), playlist(2, 900)];
    assert_eq!(merged_order(&local, &remote), [-1001, 1, 2]);
}

#[test]
fn an_edit_of_a_system_playlist_does_not_decide_the_order() {
    let local = [playlist(-1001, 1), playlist(1, 300), playlist(2, 300)];
    let remote = [playlist(-1001, 900), playlist(2, 200), playlist(1, 200)];
    assert_eq!(merged_order(&local, &remote), [-1001, 1, 2]);
}

/// 固定种子，每次跑的都是同一批场景
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % limit
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for last in (1..items.len()).rev() {
            items.swap(last, self.below(last + 1));
        }
    }
}

/// GitHub 仓库或 WebDAV 目录
#[derive(Default)]
struct Remote {
    data: Option<SyncData>,
    uploads: usize,
}

struct Device {
    playlists: Vec<SyncPlaylist>,
    bases: Vec<SyncBase>,
}

impl Device {
    fn new(targets: usize) -> Self {
        Self {
            playlists: vec![playlist(-1001, 1), playlist(-1002, 1)],
            bases: vec![SyncBase::default(); targets],
        }
    }

    /// 与正式同步一样：合并、有变化才上传、写回本地，再记下这个目标的先后
    fn sync(&mut self, target: usize, remote: &mut Remote) {
        let local = data(&self.playlists);
        let merged = match &remote.data {
            Some(shared) => three_way_merge(&local, shared, 0, &self.bases[target]),
            None => local,
        };
        if remote
            .data
            .as_ref()
            .is_none_or(|shared| has_data_changed(shared, &merged))
        {
            remote.data = Some(merged.clone());
            remote.uploads += 1;
        }
        self.bases[target] = synced_with(&merged.playlists);
        self.playlists = merged.playlists;
        self.playlists.sort_by_key(|playlist| match playlist {
            playlist if playlist.is_deleted => 3,
            playlist if playlist.id == "-1001" => 0,
            playlist if playlist.id == "-1002" => 2,
            _ => 1,
        });
    }

    /// 拖动、改一个歌单、新建、删除
    fn edit(&mut self, random: &mut Random, now: i64) {
        let end = self
            .playlists
            .iter()
            .position(|playlist| playlist.id == "-1002")
            .unwrap();
        let own = &mut self.playlists[1..end];
        match random.below(5) {
            0 | 1 => {
                random.shuffle(own);
                own.iter_mut()
                    .for_each(|playlist| playlist.modified_at = now);
            }
            2 if !own.is_empty() => own[random.below(own.len())].modified_at = now,
            3 if !own.is_empty() => {
                let gone = self.playlists.remove(1 + random.below(end - 1));
                self.playlists.push(deleted(gone.id.parse().unwrap(), now));
            }
            _ => self.playlists.insert(end, playlist(now, now)),
        }
    }
}

/// 每台设备都和每个目标同步，先后随机
fn sync_everywhere(devices: &mut [Device], remotes: &mut [Remote], random: &mut Random) {
    let mut visits: Vec<(usize, usize)> = (0..devices.len())
        .flat_map(|device| (0..remotes.len()).map(move |target| (device, target)))
        .collect();
    random.shuffle(&mut visits);
    for (device, target) in visits {
        devices[device].sync(target, &mut remotes[target]);
    }
}

fn devices_settle_after_random_edits(targets: usize) {
    for seed in 1..=400 {
        let mut random = Random(seed);
        let mut devices: Vec<Device> = (0..2 + random.below(3))
            .map(|_| Device::new(targets))
            .collect();
        let mut remotes: Vec<Remote> = (0..targets).map(|_| Remote::default()).collect();
        for step in 1..=60 {
            let device = random.below(devices.len());
            if random.below(3) == 0 {
                let target = random.below(targets);
                devices[device].sync(target, &mut remotes[target]);
            } else {
                devices[device].edit(&mut random, step * 10);
            }
        }
        for _ in 0..4 {
            sync_everywhere(&mut devices, &mut remotes, &mut random);
        }
        let shown: HashSet<Vec<&str>> = devices
            .iter()
            .map(|device| visible_order(&device.playlists))
            .collect();
        assert_eq!(shown.len(), 1, "seed {seed}: devices disagree: {shown:?}");
        let uploads: Vec<usize> = remotes.iter().map(|remote| remote.uploads).collect();
        for _ in 0..4 {
            sync_everywhere(&mut devices, &mut remotes, &mut random);
        }
        assert!(
            remotes.iter().map(|remote| remote.uploads).eq(uploads),
            "seed {seed}: uploads never stop although nobody edits"
        );
    }
}

#[test]
fn devices_sharing_one_target_settle_on_one_order_and_stop_uploading() {
    devices_settle_after_random_edits(1);
}

#[test]
fn devices_with_two_targets_settle_on_one_order_and_stop_uploading() {
    devices_settle_after_random_edits(2);
}
