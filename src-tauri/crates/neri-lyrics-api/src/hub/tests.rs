use std::time::Duration;

use serde_json::{json, Value};

use super::*;

struct Clock {
    hub: Hub,
    start: Instant,
}

impl Clock {
    fn new() -> Self {
        Self {
            hub: Hub::default(),
            start: Instant::now(),
        }
    }

    fn observe(&self, id: &str, at_ms: u64, sample: PlaybackSample) {
        self.hub.observe_at(
            Some((track(id), sample)),
            self.start + Duration::from_millis(at_ms),
            1_000_000 + at_ms,
        );
    }

    fn stop(&self) {
        self.hub.observe_at(None, self.start, 0);
    }

    fn version(&self) -> Version {
        self.hub.version()
    }

    fn snapshot(&self) -> Value {
        let (version, json) = self.hub.snapshot().unwrap();
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["revision"], version.revision);
        value
    }

    fn playback(&self) -> Value {
        let (_, json) = self.hub.playback_event().unwrap().unwrap();
        serde_json::from_str(&json).unwrap()
    }
}

fn track(id: &str) -> Track {
    Track {
        id: id.into(),
        title: format!("歌曲 {id}"),
        artist: "歌手A / 歌手B".into(),
        album: "专辑".into(),
        duration_ms: 200_000,
    }
}

fn playing(position_ms: u64) -> PlaybackSample {
    PlaybackSample {
        playing: true,
        position_ms,
        rate: 1.0,
    }
}

fn paused(position_ms: u64) -> PlaybackSample {
    PlaybackSample {
        playing: false,
        ..playing(position_ms)
    }
}

fn lyrics(id: &str, state: LyricsState, spl: &str) -> LyricsUpdate {
    LyricsUpdate {
        track_id: id.into(),
        state,
        source: "netease".into(),
        source_name: "网易云音乐".into(),
        spl: spl.into(),
        track_offset_ms: -200,
        source_offset_ms: -1000,
    }
}

#[test]
fn an_idle_player_has_no_track() {
    let clock = Clock::new();
    let snapshot = clock.snapshot();
    assert_eq!(snapshot["protocolVersion"], 1);
    assert_eq!(snapshot["active"], false);
    assert_eq!(snapshot["track"], Value::Null);
    assert_eq!(snapshot["playback"]["state"], "stopped");
    assert_eq!(snapshot["lyrics"]["status"], "unavailable");
    assert!(clock.hub.playback_event().unwrap().is_none());
}

#[test]
fn describes_the_current_track_without_exposing_its_id() {
    let clock = Clock::new();
    let id = "/Users/me/Music/song.flac";
    let local = Track {
        title: "歌曲".into(),
        ..track(id)
    };
    clock
        .hub
        .observe_at(Some((local, playing(5_000))), clock.start, 1_000_000);
    clock
        .hub
        .set_lyrics(lyrics(id, LyricsState::Ready, "[00:01.000]一"));

    assert!(!clock.hub.snapshot().unwrap().1.contains("song.flac"));
    assert!(!clock
        .hub
        .playback_event()
        .unwrap()
        .unwrap()
        .1
        .contains("song.flac"));
    let snapshot = clock.snapshot();
    assert_eq!(snapshot["active"], true);
    assert_eq!(snapshot["identity"]["trackKey"].as_str().unwrap().len(), 64);
    assert_eq!(snapshot["track"]["artist"], "歌手A / 歌手B");
    assert_eq!(snapshot["track"]["artists"], json!(["歌手A", "歌手B"]));
    assert_eq!(
        snapshot["playback"],
        json!({
            "state": "playing", "playing": true, "positionMs": 5_000,
            "playbackRate": 1.0, "sampledAtMs": 1_000_000,
        })
    );
    assert_eq!(
        snapshot["lyrics"],
        json!({
            "available": true, "status": "ready", "updating": false, "origin": "host",
            "source": "netease", "sourceName": "网易云音乐", "format": "lrc", "ttml": "",
            "spl": "[00:01.000]一", "offsetMs": -1200, "trackOffsetMs": -200, "sourceOffsetMs": -1000,
        })
    );
}

#[test]
fn steady_playback_stays_silent_and_keeps_the_position_fresh() {
    let clock = Clock::new();
    clock.observe("a", 0, playing(0));
    let before = clock.version();
    for tick in 1..=50 {
        clock.observe("a", tick * 200, playing(tick * 200 + 40));
    }
    assert_eq!(clock.version(), before);
    let current: Value = serde_json::from_str(&clock.hub.current().unwrap()).unwrap();
    assert_eq!(current["playback"]["positionMs"], 10_040);
}

#[test]
fn a_late_subscriber_shares_the_baseline_drift_is_measured_from() {
    let clock = Clock::new();
    clock.observe("a", 0, playing(0));
    clock.observe("a", 200, playing(440));
    let joined = clock.snapshot()["playback"].clone();
    assert_eq!(joined["sampledAtMs"], 1_000_200);
    assert_eq!(joined["positionMs"], 200);

    // 进度往回偏也没到要校准的程度，客户端推算出的 400 与实际相差 240
    let before = clock.version();
    clock.observe("a", 400, playing(160));
    assert_eq!(clock.version(), before);

    // 新快照会发给所有订阅者，都换成准确的进度
    clock
        .hub
        .set_lyrics(lyrics("a", LyricsState::Ready, "[00:01.000]A"));
    assert_eq!(clock.snapshot()["playback"]["positionMs"], 160);
    clock.observe("a", 600, playing(360));
    assert_eq!(clock.snapshot()["playback"]["positionMs"], 360);
}

#[test]
fn slow_drift_is_measured_from_what_clients_were_told() {
    let clock = Clock::new();
    clock.observe("a", 0, playing(0));
    let before = clock.version();
    // 每次只差 50 ms，但客户端的误差在累积
    for tick in 1..=5 {
        clock.observe("a", tick * 200, playing(tick * 150));
    }
    assert_eq!(
        clock.version().playback_revision,
        before.playback_revision + 1
    );
    assert_eq!(clock.playback()["reason"], "sync");
}

#[test]
fn playback_changes_send_light_events() {
    let clock = Clock::new();
    clock.observe("a", 0, playing(0));
    let before = clock.version();

    clock.observe("a", 200, paused(200));
    assert_eq!(clock.playback()["reason"], "pause");
    // 暂停期间位置不动，不算漂移
    clock.observe("a", 60_000, paused(200));
    clock.observe("a", 60_200, playing(200));
    assert_eq!(clock.playback()["reason"], "play");
    clock.observe("a", 60_400, playing(90_000));
    assert_eq!(clock.playback()["reason"], "seek");
    clock.observe(
        "a",
        60_600,
        PlaybackSample {
            rate: f64::from(1.1_f32),
            ..playing(90_200)
        },
    );
    let event = clock.playback();
    assert_eq!(event["reason"], "rate");
    assert_eq!(event["playbackRate"], 1.1);
    assert_eq!(event["durationMs"], 200_000);

    let after = clock.version();
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.playback_revision, before.playback_revision + 4);
    assert_eq!(event["playbackRevision"], after.playback_revision);
}

#[test]
fn every_switch_counts_even_back_to_the_same_track() {
    let clock = Clock::new();
    let revision = || clock.snapshot()["trackRevision"].as_u64().unwrap();
    clock.observe("a", 0, playing(0));
    assert_eq!(revision(), 1);
    clock.observe("b", 200, playing(0));
    clock.observe("a", 400, playing(0));
    assert_eq!(revision(), 3);
    clock.stop();
    assert_eq!(revision(), 4);
    let stopped = clock.version();
    clock.stop();
    assert_eq!(clock.version(), stopped);
}

#[test]
fn metadata_edits_are_not_a_switch() {
    let clock = Clock::new();
    clock.observe("a", 0, playing(0));
    let before = clock.version();
    let renamed = Track {
        title: "新歌名".into(),
        ..track("a")
    };
    clock
        .hub
        .observe_at(Some((renamed, playing(200))), clock.start, 0);
    let snapshot = clock.snapshot();
    assert_eq!(snapshot["track"]["title"], "新歌名");
    assert_eq!(snapshot["trackRevision"], 1);
    assert_eq!(clock.version().revision, before.revision + 1);
}

#[test]
fn never_shows_lyrics_of_another_track() {
    let clock = Clock::new();
    clock.observe("a", 0, playing(0));
    clock
        .hub
        .set_lyrics(lyrics("a", LyricsState::Ready, "[00:01.000]A"));
    clock.observe("b", 200, playing(0));
    let lyrics_now = clock.snapshot()["lyrics"].clone();
    assert_eq!(lyrics_now["status"], "loading");
    assert_eq!(lyrics_now["spl"], "");
    assert_eq!(lyrics_now["offsetMs"], 0);

    // 界面先换歌时，原生端换过来之前也不提前显示
    let before = clock.version();
    clock
        .hub
        .set_lyrics(lyrics("c", LyricsState::Ready, "[00:01.000]C"));
    assert_eq!(clock.version(), before);
    clock.observe("c", 400, playing(0));
    assert_eq!(clock.snapshot()["lyrics"]["spl"], "[00:01.000]C");
}

#[test]
fn the_audible_track_keeps_its_lyrics_while_the_next_one_loads() {
    let clock = Clock::new();
    clock.observe("a", 0, playing(0));
    clock
        .hub
        .set_lyrics(lyrics("a", LyricsState::Ready, "[00:01.000]A"));
    let before = clock.version();
    clock.hub.set_lyrics(lyrics("b", LyricsState::Loading, ""));
    clock
        .hub
        .set_lyrics(lyrics("b", LyricsState::Ready, "[00:01.000]B"));
    clock.observe("a", 200, playing(200));
    assert_eq!(clock.version(), before);
    assert_eq!(clock.snapshot()["lyrics"]["spl"], "[00:01.000]A");

    clock.observe("b", 400, playing(0));
    let switched = clock.snapshot()["lyrics"].clone();
    assert_eq!(switched["spl"], "[00:01.000]B");
    assert_eq!(switched["updating"], false);
}

#[test]
fn a_track_replaced_between_heartbeats_keeps_the_lyrics_already_received() {
    let clock = Clock::new();
    clock.observe("a", 0, playing(0));
    clock
        .hub
        .set_lyrics(lyrics("b", LyricsState::Ready, "[00:01.000]B"));
    // b 已经装好，心跳还没看到，用户又选了 c
    clock.hub.set_lyrics(lyrics("c", LyricsState::Loading, ""));
    clock.observe("b", 200, playing(0));
    assert_eq!(clock.snapshot()["lyrics"]["spl"], "[00:01.000]B");

    clock.observe("c", 400, playing(0));
    assert_eq!(clock.snapshot()["lyrics"]["status"], "loading");
}

#[test]
fn going_straight_back_to_a_track_keeps_its_lyrics() {
    let clock = Clock::new();
    clock.observe("a", 0, playing(0));
    clock
        .hub
        .set_lyrics(lyrics("b", LyricsState::Ready, "[00:01.000]B"));
    // 心跳还停在 a 时用户已经选回 a，界面不会再推第二次
    clock
        .hub
        .set_lyrics(lyrics("a", LyricsState::Ready, "[00:01.000]A"));
    clock.observe("b", 200, playing(0));
    assert_eq!(clock.snapshot()["lyrics"]["spl"], "[00:01.000]B");
    clock.observe("a", 400, playing(0));
    assert_eq!(clock.snapshot()["lyrics"]["spl"], "[00:01.000]A");
}

#[test]
fn skipping_many_tracks_stays_bounded_and_keeps_the_audible_lyrics() {
    let clock = Clock::new();
    clock.observe("a", 0, playing(0));
    clock
        .hub
        .set_lyrics(lyrics("a", LyricsState::Ready, "[00:01.000]A"));
    for skipped in 0..50 {
        let id = format!("skipped {skipped}");
        clock
            .hub
            .set_lyrics(lyrics(&id, LyricsState::Ready, "[00:01.000]S"));
    }
    assert_eq!(clock.hub.state.lock().lyrics.len(), MAX_KNOWN_LYRICS);
    assert_eq!(clock.snapshot()["lyrics"]["spl"], "[00:01.000]A");
    clock.observe("skipped 49", 200, playing(0));
    assert_eq!(clock.snapshot()["lyrics"]["spl"], "[00:01.000]S");
}

#[test]
fn lyrics_pushed_while_stopped_replace_the_ones_kept_for_the_next_track() {
    let clock = Clock::new();
    clock.observe("a", 0, playing(0));
    clock
        .hub
        .set_lyrics(lyrics("b", LyricsState::Ready, "[00:01.000]old"));
    clock.stop();
    clock
        .hub
        .set_lyrics(lyrics("b", LyricsState::Ready, "[00:01.000]new"));
    clock.observe("b", 400, playing(0));
    assert_eq!(clock.snapshot()["lyrics"]["spl"], "[00:01.000]new");
}

#[test]
fn reloading_keeps_the_known_text() {
    let clock = Clock::new();
    clock.observe("a", 0, playing(0));
    clock
        .hub
        .set_lyrics(lyrics("a", LyricsState::Ready, "[00:01.000]A"));
    clock.hub.set_lyrics(lyrics("a", LyricsState::Loading, ""));
    let reloading = clock.snapshot()["lyrics"].clone();
    assert_eq!(reloading["status"], "ready");
    assert_eq!(reloading["updating"], true);
    assert_eq!(reloading["spl"], "[00:01.000]A");

    clock
        .hub
        .set_lyrics(lyrics("a", LyricsState::Ready, "[00:01.000]A"));
    assert_eq!(clock.snapshot()["lyrics"]["updating"], false);
    let before = clock.version();
    clock
        .hub
        .set_lyrics(lyrics("a", LyricsState::Ready, "[00:01.000]A"));
    assert_eq!(clock.version(), before, "内容没变不该通知");

    clock
        .hub
        .set_lyrics(lyrics("a", LyricsState::Unavailable, ""));
    assert_eq!(clock.snapshot()["lyrics"]["status"], "unavailable");
}

#[test]
fn offsets_stay_within_the_protocol_range() {
    let clock = Clock::new();
    clock.observe("a", 0, playing(0));
    clock.hub.set_lyrics(LyricsUpdate {
        track_offset_ms: i64::MIN,
        source_offset_ms: -1,
        ..lyrics("a", LyricsState::Ready, "[00:01.000]A")
    });
    assert_eq!(clock.snapshot()["lyrics"]["offsetMs"], -600_000);
}
