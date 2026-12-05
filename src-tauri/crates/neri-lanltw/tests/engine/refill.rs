use neri_lanltw::codec::decode;
use neri_lanltw::model::LanRoomEvent;

use super::*;

fn report(f: &mut Fixture, start: f64, end: f64, media_id: &str, revision: i64) {
    let packet = format!(
        r#"{{"type":"SYNC","mediaId":"{media_id}","revision":{revision},"trackTimeSeconds":{start},"bufferedUntilSeconds":{end}}}"#
    );
    f.request("member", decode(&packet).unwrap());
}

fn future_start(f: &mut Fixture, position: f64, compensation: f64) -> i64 {
    f.room.observe("host", Some(0.0), Some(compensation));
    f.request("host", play_message("START", &f.song, Some(position)));
    let generation = f.last().load_generation.unwrap();
    f.publish(generation, Some(f.stream.clone()));
    f.finish(generation);
    f.set_time(1100.0);
    f.sent.clear();
    generation
}

fn load_event(message: &LanMessage) -> &LanRoomEvent {
    message.event.as_ref().unwrap()
}

fn assert_shared_loads(f: &Fixture) {
    assert_eq!(
        f.loads().iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        ["host", "member"]
    );
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
}

#[test]
fn active_sync_prepares_every_member_at_the_same_frozen_position() {
    let mut f = Fixture::new();
    f.playing();
    f.set_time(5000.0);
    f.sent.clear();
    f.request("member", LanMessage::new("SYNC"));
    assert_shared_loads(&f);
    assert!(f
        .loads()
        .iter()
        .all(|(_, message)| load_event(message).track_time_seconds == Some(3.0)));
    f.finish(f.room.snapshot().playback.revision);
    let actions = f.messages("SCHEDULED_ACTION");
    let action = actions.last().unwrap().1;
    assert_eq!(action.server_time_to_execute, Some(6000.0));
    assert_eq!(
        action.scheduled_action.as_ref().unwrap().track_time_seconds,
        3.0
    );
}

#[test]
fn refill_before_room_start_reprepares_the_unplayed_anchor_for_everyone() {
    let mut f = Fixture::new();
    let generation = future_start(&mut f, 0.0, 1200.0);
    assert_eq!(f.room.snapshot().playback.execute_at_ms, 2800.0);
    report(&mut f, 0.0, 2.0, MEDIA_ID, generation);
    assert_shared_loads(&f);
    assert!(f
        .loads()
        .iter()
        .all(|(_, message)| load_event(message).track_time_seconds == Some(0.0)));
}

#[test]
fn repeated_refill_while_preparing_does_not_move_the_anchored_media_position() {
    let mut f = Fixture::new();
    let old = future_start(&mut f, 31.0, 1200.0);
    report(&mut f, 31.0, 32.0, MEDIA_ID, old);
    let playback = f.room.snapshot().playback;
    assert_eq!(playback.position_seconds, 31.0);
    f.sent.clear();
    report(&mut f, 30.0, 30.75, MEDIA_ID, old);
    assert!(f.sent.is_empty());
    f.request("member", LanMessage::new("SYNC"));
    let loads = f.loads();
    assert_eq!(loads.len(), 1);
    let event = load_event(loads[0].1);
    assert_eq!(event.load_generation, Some(playback.revision));
    assert_eq!(event.track_time_seconds, Some(31.0));
}

#[test]
fn ordinary_sync_during_refill_does_not_release_or_restart_the_room_barrier() {
    let mut f = Fixture::new();
    let old = future_start(&mut f, 31.0, 4000.0);
    assert_eq!(f.room.snapshot().playback.execute_at_ms, 5600.0);
    report(&mut f, 0.0, 2.0, MEDIA_ID, old);
    let generation = f.room.snapshot().playback.revision;
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    f.sent.clear();
    f.request("member", LanMessage::new("SYNC"));
    let loads = f.loads();
    assert_eq!(loads.len(), 1);
    let event = load_event(loads[0].1);
    assert_eq!(event.load_generation, Some(generation));
    assert_eq!(event.track_time_seconds, Some(31.0));
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
}

#[test]
fn refill_waits_for_every_peer_and_keeps_the_slowest_output_timing_margin() {
    let mut f = Fixture::new();
    let old = f.playing();
    f.room.observe("member", Some(500.0), Some(0.0));
    f.room.observe("host", Some(3000.0), Some(5000.0));
    f.set_time(5000.0);
    f.sent.clear();
    report(&mut f, 3.0, 5.2, MEDIA_ID, old);
    assert_shared_loads(&f);
    let generation = f.room.snapshot().playback.revision;
    f.ready("member", generation);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    f.ready("host", generation);
    f.output_ready("member", generation);
    f.output_ready("host", generation);
    let actions = f.messages("SCHEDULED_ACTION");
    let action = actions.last().unwrap().1;
    assert_eq!(action.server_time_to_execute, Some(10_600.0));
    assert_eq!(
        action.scheduled_action.as_ref().unwrap().track_time_seconds,
        3.0
    );
}

#[test]
fn buffered_window_reports_cannot_bypass_the_shared_refill_barrier() {
    for (start, end) in [(1.0, 4.59), (4.1, 12.0), (3.5, 2.5)] {
        let mut f = Fixture::new();
        let generation = f.playing();
        f.set_time(5000.0);
        f.sent.clear();
        report(&mut f, start, end, MEDIA_ID, generation);
        assert_shared_loads(&f);
    }
    let minimal = LanMessage {
        media_id: Some(MEDIA_ID.to_owned()),
        revision: Some(1),
        ..LanMessage::new("SYNC")
    };
    let buffered = LanMessage {
        track_time_seconds: Some(2.0),
        buffered_until_seconds: Some(8.0),
        ..minimal.clone()
    };
    for incomplete in [
        minimal,
        LanMessage {
            media_id: None,
            ..buffered.clone()
        },
        LanMessage {
            revision: None,
            ..buffered
        },
    ] {
        let mut f = Fixture::new();
        f.playing();
        f.sent.clear();
        f.request("member", incomplete);
        assert_shared_loads(&f);
    }
}

#[test]
fn stale_refill_cannot_replace_a_newer_plan_for_the_same_peer() {
    let mut f = Fixture::new();
    let generation = f.playing();
    f.set_time(5000.0);
    f.sent.clear();
    report(&mut f, 0.0, 12.0, MEDIA_ID, generation - 1);
    report(&mut f, 0.0, 12.0, "old-stream", generation);
    assert!(f.sent.is_empty());
    f.request("member", LanMessage::new("SYNC"));
    assert_shared_loads(&f);
}
