//! 自定义歌名、歌手、封面和歌词偏移：谁真的改过就听谁的，不看歌单时间

use super::*;

type Edit = fn(&mut SyncSong);

const EDITS: [Edit; 4] = [
    |song| song.custom_name = Some("title".into()),
    |song| song.custom_artist = Some("singer".into()),
    |song| song.custom_cover_url = Some("https://example.com/cover.jpg".into()),
    |song| song.user_lyric_offset_ms = 500,
];

impl Device {
    fn edit_song(&mut self, id: &str, now: i64, edit: impl Fn(&mut SyncSong)) {
        let playlist = self.edit();
        let mut songs = playlist.songs.iter_mut();
        edit(songs.find(|song| song.id == id).unwrap());
        playlist.modified_at = now;
    }

    fn retitle(&mut self, id: &str, title: &str, now: i64) {
        self.edit_song(id, now, |song| song.custom_name = Some(title.into()));
    }

    fn song(&self, id: &str) -> &SyncSong {
        let mut songs = self.playlist().songs.iter();
        songs.find(|song| song.id == id).unwrap()
    }

    fn title(&self, id: &str) -> Option<&str> {
        self.song(id).custom_name.as_deref()
    }
}

/// 甲在 200 改了歌曲信息，还没同步；乙在 300 动了别的，先同步
#[test]
fn a_song_edit_survives_a_later_edit_of_the_playlist_elsewhere() {
    let later: [fn(&mut Device); 4] = [
        |device| device.drag_playlists(300),
        |device| device.reorder_songs(&["2", "1"], 300),
        |device| {
            let playlist = device.edit();
            playlist.songs.insert(0, added("9", 300));
            playlist.modified_at = 300;
        },
        |device| device.retitle("2", "other song", 300),
    ];
    for change in later {
        for edit in EDITS {
            let (mut first, mut second, mut cloud) =
                synced_pair(vec![added("1", 30), added("2", 20)]);
            first.edit_song("1", 200, edit);
            let edited = first.song("1").clone();
            change(&mut second);
            let (songs, other) = (second.song_ids().join(","), second.song("2").clone());
            second.sync(&mut cloud, 310);
            settle(&mut first, &mut second, &mut cloud);

            let kept = second.song("1");
            assert_eq!(kept.custom_name, edited.custom_name);
            assert_eq!(kept.custom_artist, edited.custom_artist);
            assert_eq!(kept.custom_cover_url, edited.custom_cover_url);
            assert_eq!(kept.user_lyric_offset_ms, edited.user_lyric_offset_ms);
            assert_eq!(second.song_ids().join(","), songs);
            assert_eq!(second.song("2").custom_name, other.custom_name);
        }
    }
}

#[test]
fn a_restored_title_is_not_undone_by_a_later_drag() {
    let (mut first, mut second, mut cloud) = synced_pair(vec![added("1", 10)]);
    first.retitle("1", "title", 110);
    first.sync(&mut cloud, 120);
    second.sync(&mut cloud, 130);
    assert_eq!(second.title("1"), Some("title"));

    first.edit_song("1", 200, |song| song.custom_name = None);
    second.drag_playlists(300);
    second.sync(&mut cloud, 310);
    settle(&mut first, &mut second, &mut cloud);
    assert_eq!(second.title("1"), None);
}

/// 两台都改了同一首歌：留歌单时间较晚的那份，谁先同步结果都一样
#[test]
fn two_edits_of_one_song_settle_on_the_later_one() {
    for first_syncs_first in [true, false] {
        for recorded in [true, false] {
            let (mut first, mut second, mut cloud) = synced_pair(vec![added("1", 10)]);
            first.retitle("1", "first", 200);
            second.retitle("1", "second", 300);
            if !recorded {
                forget_records(&mut first);
                forget_records(&mut second);
            }
            if first_syncs_first {
                first.sync(&mut cloud, 310);
            } else {
                second.sync(&mut cloud, 310);
            }
            settle(&mut first, &mut second, &mut cloud);
            assert_eq!(first.title("1"), Some("second"), "recorded: {recorded}");
        }
    }
}

/// 升级后第一次同步，或另一台还是旧版：结果可以按时间来，但不能来回上传
#[test]
fn song_edits_without_a_record_do_not_start_an_upload_loop() {
    for outdated in [None, Some(true), Some(false)] {
        for edits_first in [true, false] {
            let (mut first, mut second, mut cloud) =
                synced_pair(vec![added("1", 30), added("2", 20)]);
            for device in [&mut first, &mut second] {
                forget_records(device);
            }
            first.outdated = outdated == Some(true);
            second.outdated = outdated == Some(false);
            let (editor, other) = if edits_first {
                (&mut first, &mut second)
            } else {
                (&mut second, &mut first)
            };
            editor.retitle("1", "title", 200);
            other.drag_playlists(300);
            second.sync(&mut cloud, 310);
            settle(&mut first, &mut second, &mut cloud);
        }
    }
}

/// 上传成功，本机却没有写回：已经传上去的歌名要记下，否则随后再改会被当成两边都改过
#[test]
fn a_title_edited_again_after_an_interrupted_sync_survives_a_later_drag() {
    let (first, mut second, mut cloud) = synced_pair(vec![added("1", 10)]);
    let mut interrupted = first.clone();
    interrupted.retitle("1", "draft", 200);
    let mut uploaded = interrupted.clone();
    uploaded.sync(&mut cloud, 210);
    let records = &mut interrupted.targets[0].0.records;
    confirm_published(records, &interrupted.data.playlists, &cloud.data.playlists);
    interrupted.retitle("1", "final", 220);

    second.drag_playlists(300);
    second.sync(&mut cloud, 310);
    settle(&mut interrupted, &mut second, &mut cloud);
    assert_eq!(second.title("1"), Some("final"));
}

/// 只在本机有效的封面不会上传，合并后云端没有它，不能当成对方去掉了封面
#[test]
fn a_local_only_cover_does_not_count_as_an_edit() {
    let cover = Some("D:\\custom.png".to_string());
    let (mut first, mut second, mut cloud) = synced_pair(vec![added("1", 10)]);
    first.edit_song("1", 200, |song| song.custom_cover_url.clone_from(&cover));
    second.retitle("1", "title", 150);
    second.sync(&mut cloud, 210);

    let merged = three_way_merge(&first.data, &cloud.data, 100, &first.targets[0].0);
    let song = &merged.playlists[0].songs[0];
    assert_eq!(song.custom_name.as_deref(), Some("title"));
}

/// 旧版写出的歌曲不带这些字段，空着不等于被清掉
#[test]
fn a_song_written_by_an_old_version_does_not_clear_a_title() {
    let (mut first, mut second, mut cloud) = synced_pair(vec![added("1", 10)]);
    first.retitle("1", "title", 110);
    first.sync(&mut cloud, 120);
    second.sync(&mut cloud, 130);
    let song = &mut cloud.data.playlists[0].songs[0];
    song.custom_name = None;
    song.sync_metadata_version = 0;
    cloud.data.playlists[0].modified_at = 300;
    settle(&mut first, &mut second, &mut cloud);
    assert_eq!(second.title("1"), Some("title"));
}

#[test]
fn song_edits_do_not_chase_each_other_through_two_targets() {
    let edited = settle_after_a_missed_target(|device, index, now| {
        device.retitle("1", ["first", "second"][index], now);
    });
    assert!(["first", "second"].contains(&edited.title("1").unwrap()));
}

#[test]
fn devices_editing_songs_settle_and_stop_uploading() {
    devices_settle_after_random_edits(1, false, SONG_EDITS_TOO);
}

#[test]
fn devices_editing_songs_with_two_targets_settle_and_stop_uploading() {
    devices_settle_after_random_edits(2, false, SONG_EDITS_TOO);
}

#[test]
fn a_device_without_the_update_settles_with_others_that_edit_songs() {
    devices_settle_after_random_edits(1, true, SONG_EDITS_TOO);
}

/// 旧版只开了一个目标，其余两台两个都开：时间相同时要和旧版选出同一个，否则会一直来回上传
#[test]
fn a_device_without_the_update_on_one_target_settles_with_others_on_two() {
    for seed in 1..=200 {
        let mut sequence = Sequence(seed);
        let (device, _, mut clouds) = synced_pair_with_two_targets();
        let mut devices = vec![device; 3];
        devices[0].targets.truncate(1);
        devices[0].outdated = true;
        forget_records(&mut devices[0]);
        let mut now = 100;
        for _ in 0..30 {
            now += 10;
            let device = &mut devices[sequence.below(3) as usize];
            match sequence.below(4) {
                0 => device.drag_playlists(now),
                1 | 2 => device.retitle("1", &format!("title {now}"), now),
                _ => {
                    let target = sequence.below(device.targets.len() as u64) as usize;
                    device.sync_target(target, &mut clouds[target], now);
                }
            }
        }
        let mut uploads = 0;
        for round in 0..12 {
            for device in &mut devices {
                for (target, cloud) in clouds.iter_mut().enumerate().take(device.targets.len()) {
                    now += 10;
                    device.sync_target(target, cloud, now);
                }
            }
            if round == 7 {
                uploads = clouds[0].uploads + clouds[1].uploads;
            }
        }
        let total = clouds[0].uploads + clouds[1].uploads;
        assert_eq!(total, uploads, "seed {seed}: uploads never stop");
        for device in &devices[1..] {
            assert_eq!(device.title("1"), devices[0].title("1"), "seed {seed}");
        }
    }
}

/// 只要有一台设备看着旧歌名改成了新的，旧歌名就不能再回来
#[test]
fn a_replaced_title_never_comes_back() {
    for seed in 1..=200 {
        let mut sequence = Sequence(seed);
        let (device, _, mut cloud) = synced_pair(vec![added("1", 10), added("2", 5)]);
        let mut devices = vec![device; 2 + sequence.below(2) as usize];
        let mut replaced = HashSet::new();
        let mut now = 100;
        for _ in 0..40 {
            now += 10;
            let index = sequence.below(devices.len() as u64) as usize;
            let device = &mut devices[index];
            match sequence.below(4) {
                0 => device.sync(&mut cloud, now),
                1 => device.drag_playlists(now),
                2 => {
                    replaced.insert(device.title("1").map(str::to_string));
                    device.retitle("1", &format!("title {now}"), now);
                }
                _ => device.reorder_songs(&["2", "1"], now),
            }
        }
        for _ in 0..4 {
            for device in &mut devices {
                now += 10;
                device.sync(&mut cloud, now);
            }
        }
        for device in &devices {
            let title = device.title("1").map(str::to_string);
            assert!(!replaced.contains(&title), "seed {seed}: {title:?}");
            assert_eq!(title.as_deref(), devices[0].title("1"), "seed {seed}");
        }
    }
}

/// 第一次上传就没能写回本机：传上去的那份已经是云端的样子，随后再改仍听本机的
#[test]
fn a_title_edited_after_an_interrupted_first_sync_survives_a_later_drag() {
    let (first, mut second, mut cloud) = synced_pair(vec![added("1", 10), added("2", 5)]);
    let mut interrupted = first.clone();
    interrupted.retitle("1", "draft", 200);
    interrupted.retitle("2", "old", 200);
    let mut uploaded = interrupted.clone();
    uploaded.sync(&mut cloud, 210);
    // 云端的第二首歌同时被别的设备改过，本机还没收到
    second.sync(&mut cloud, 220);
    second.retitle("2", "new", 230);
    second.sync(&mut cloud, 240);
    let records = &mut interrupted.targets[0].0.records;
    records.clear();
    confirm_published(records, &interrupted.data.playlists, &cloud.data.playlists);
    interrupted.retitle("1", "final", 250);

    second.drag_playlists(300);
    second.sync(&mut cloud, 310);
    settle(&mut interrupted, &mut second, &mut cloud);
    assert_eq!(second.title("1"), Some("final"));
    assert_eq!(second.title("2"), Some("new"));
}
