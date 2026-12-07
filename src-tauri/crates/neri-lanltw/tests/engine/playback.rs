use neri_lanltw::model::LanAction;
use neri_lanltw::policy::LanRoomPolicy;

use super::*;

fn last_action(f: &Fixture) -> &LanAction {
    f.messages("SCHEDULED_ACTION")
        .last()
        .unwrap()
        .1
        .scheduled_action
        .as_ref()
        .unwrap()
}

fn resume(f: &mut Fixture) {
    f.request("host", play_message("PLAY_PAUSE", &f.song, None));
}

fn pause(f: &mut Fixture) {
    f.request("host", LanMessage::new("PAUSE"));
}

fn start_at(f: &mut Fixture, intent: &str, position: Option<f64>) -> i64 {
    f.request("host", play_message(intent, &f.song, position));
    f.last().load_generation.unwrap()
}

fn seek(f: &mut Fixture, peer: &str, position: f64) -> i64 {
    f.request(peer, play_message("SEEK", &f.song, Some(position)));
    f.room.snapshot().playback.revision
}

fn load_failure(generation: i64, code: &str) -> LanMessage {
    LanMessage {
        code: Some(code.to_owned()),
        ..media_message("LAN_LOAD_FAILED", generation)
    }
}

#[test]
fn waits_for_actual_initiator_and_correct_load_generation() {
    let mut f = Fixture::new();
    let generation = f.start();
    f.request(
        "host",
        LanMessage {
            load_generation: Some(generation),
            ..LanMessage::new("AUDIO_SOURCE_READY")
        },
    );
    f.ready("member", generation);
    f.ready("host", 0);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    f.request(
        "host",
        LanMessage {
            media_id: Some("wrong".to_owned()),
            ..media_message("AUDIO_SOURCE_READY", generation)
        },
    );
    assert!(f.messages("LAN_ARM_PLAYBACK").is_empty());
    f.ready("host", generation);
    f.output_ready("host", generation);
    f.output_ready("member", generation);
    let actions = f.messages("SCHEDULED_ACTION");
    assert_eq!(actions.len(), 2);
    assert_eq!(actions[0].1.server_time_to_execute, Some(2000.0));
    assert!(f.room.snapshot().playback.playing);
    f.ready("host", generation);
    assert_eq!(f.messages("SCHEDULED_ACTION").len(), 2);
}

#[test]
fn same_track_reload_rejects_previous_generation() {
    let mut f = Fixture::new();
    let first = f.start();
    let second = f.start();
    f.finish(first);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    f.finish(second);
    assert_eq!(f.room.snapshot().playback.revision, 2);
    assert_eq!(f.messages("SCHEDULED_ACTION").len(), 2);
}

#[test]
fn timeout_never_starts_partially_prepared_room() {
    let mut f = Fixture::new();
    f.start();
    f.tick(3999.0);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    f.tick(31_000.0);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert!(f.error("LOAD_TIMEOUT"));

    let mut empty = Fixture::new();
    empty.start();
    empty.leave("host");
    empty.leave("member");
    empty.tick(5000.0);
    assert!(empty.messages("SCHEDULED_ACTION").is_empty());
}

#[test]
fn departing_member_cancels_barrier_until_an_explicit_play() {
    let mut f = Fixture::new();
    let generation = f.start();
    f.ready("host", generation);
    f.leave("member");
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert!(!f.room.snapshot().playback.preparing);
    resume(&mut f);
    let generation = f.room.snapshot().playback.revision;
    f.ready("host", generation);
    f.output_ready("host", generation);
    assert_eq!(f.recipients("SCHEDULED_ACTION"), ["host"]);
}

#[test]
fn pause_preserves_position_and_sync_returns_the_track() {
    let mut f = Fixture::new();
    f.playing();
    f.set_time(5000.0);
    pause(&mut f);
    let paused = f.room.snapshot().playback;
    assert!(!paused.playing);
    assert_eq!(paused.position_seconds, 3.0);
    f.request("member", LanMessage::new("SYNC"));
    assert_eq!(f.last().r#type, "LAN_PAUSED_STATE");
    assert_eq!(f.last().track.as_ref(), Some(&f.song));
    assert_eq!(f.last().track_time_seconds, Some(paused.position_seconds));
}

#[test]
fn pausing_an_accepted_start_keeps_the_unplayed_position() {
    let mut f = Fixture::new();
    let first = f.start_source(f.song.clone());
    assert!(f.room.snapshot().playback.play_after_preparation);
    pause(&mut f);
    assert!(!f.room.snapshot().playback.play_after_preparation);
    f.publish(first, Some(f.stream.clone()));
    f.finish(first);
    assert!(!f.room.snapshot().playback.playing);
    resume(&mut f);
    let retry = f.last().load_generation.unwrap();
    f.publish(retry, Some(f.stream.clone()));
    f.finish(retry);
    let playback = f.room.snapshot().playback;
    f.set_time(playback.execute_at_ms - 1.0);
    pause(&mut f);
    assert!(!f.room.snapshot().playback.playing);
    assert_eq!(
        f.room.snapshot().playback.position_seconds,
        playback.position_seconds
    );
}

#[test]
fn sync_during_source_resolution_keeps_the_original_request_and_waits_for_every_member() {
    let mut f = Fixture::new();
    let generation = f.start_source(f.song.clone());
    let resolving = f.room.snapshot();
    assert!(resolving.playback.preparing);
    f.sent.clear();
    for peer in ["host", "member"] {
        f.request(peer, LanMessage::new("SYNC"));
    }
    assert_eq!(f.room.snapshot(), resolving);
    assert!(f.sent.is_empty());
    f.publish(generation, Some(f.stream.clone()));
    assert_eq!(
        f.loads().iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        ["host", "member"]
    );
    assert!(f
        .loads()
        .iter()
        .all(|(_, message)| message.event.as_ref().unwrap().load_generation == Some(generation)));
    f.ready("host", generation);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    f.ready("member", generation);
    f.output_ready("host", generation);
    f.output_ready("member", generation);
    let actions = f.messages("SCHEDULED_ACTION");
    assert_eq!(actions.len(), 2);
    assert!(actions
        .iter()
        .all(|(_, message)| message.revision == Some(generation)
            && message.scheduled_action.as_ref().unwrap().r#type == "PLAY"));
}

#[test]
fn syncing_an_empty_room_does_not_publish_an_empty_source_or_start_preparation() {
    let mut f = Fixture::new();
    let empty = f.room.snapshot();
    for peer in ["host", "member"] {
        f.request(peer, LanMessage::new("SYNC"));
    }
    assert_eq!(f.room.snapshot(), empty);
    assert!(empty.playback.track.is_none());
    assert!(!empty.playback.playing);
    assert!(!empty.playback.preparing);
    assert!(f.sent.is_empty());
}

#[test]
fn compensation_can_return_to_zero_and_offline_peers_stop_inflating_delay() {
    let mut f = Fixture::new();
    f.room.observe("member", Some(500.0), Some(4000.0));
    f.playing();
    assert_eq!(f.room.snapshot().playback.execute_at_ms, 5600.0);
    f.room.observe("member", Some(500.0), Some(0.0));
    f.playing();
    assert_eq!(f.room.snapshot().playback.execute_at_ms, 2000.0);
    f.leave("member");
    let generation = f.start();
    f.ready("host", generation);
    f.output_ready("host", generation);
    assert_eq!(f.room.snapshot().playback.execute_at_ms, 2000.0);
}

#[test]
fn pause_during_replacement_load_keeps_the_new_track_and_does_not_start_it() {
    let mut f = Fixture::new();
    f.playing();
    let next = track("netease", "2");
    let generation = f.start_source(next.clone());
    f.publish(generation, Some(f.stream.clone()));
    pause(&mut f);
    let paused = f.room.snapshot().playback;
    assert!(!paused.playing);
    assert_eq!(paused.track.as_ref(), Some(&next));
    assert_eq!(paused.position_seconds, 0.0);
    f.ready("host", generation);
    assert_eq!(f.room.snapshot().playback, paused);
    f.ready("member", generation);
    assert!(!f.room.snapshot().playback.playing);
    assert_eq!(
        f.messages("LAN_HOLD").last().unwrap().1.revision,
        Some(paused.revision)
    );
}

#[test]
fn load_failure_is_scoped_to_current_media_and_generation() {
    let mut f = Fixture::new();
    let generation = f.start();
    let failure = load_failure(generation, "AUDIO_FORMAT");
    f.request(
        "host",
        LanMessage {
            load_generation: Some(0),
            ..failure.clone()
        },
    );
    f.request(
        "host",
        LanMessage {
            media_id: Some("wrong".to_owned()),
            ..failure.clone()
        },
    );
    assert!(f.room.snapshot().playback.preparing);
    f.request("host", failure);
    assert!(!f.room.snapshot().playback.preparing);
    f.request("member", LanMessage::new("SYNC"));
    assert_eq!(f.last().code.as_deref(), Some("AUDIO_FORMAT"));
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
}

#[test]
fn progress_only_member_can_move_paused_position_without_starting_playback() {
    let mut f = Fixture::new();
    f.playing();
    pause(&mut f);
    f.request(
        "host",
        LanMessage {
            permissions: Some(LanPermissions {
                play_pause: false,
                ..LanPermissions::default()
            }),
            ..LanMessage::new("LAN_PERMISSIONS")
        },
    );
    let generation = seek(&mut f, "member", 25.0);
    assert_eq!(f.messages("LAN_HOST_PLAY").len(), 1);
    assert_eq!(
        f.loads()
            .last()
            .unwrap()
            .1
            .event
            .as_ref()
            .unwrap()
            .stream_resource
            .as_ref(),
        Some(&f.stream)
    );
    f.sources_ready(generation);
    assert!(!f.room.snapshot().playback.playing);
    assert_eq!(f.room.snapshot().playback.position_seconds, 25.0);
    assert_eq!(last_action(&f).r#type, "PAUSE");
}

#[test]
fn seek_during_playback_buffers_the_new_position_using_the_existing_stream() {
    let mut f = Fixture::new();
    f.playing();
    let generation = seek(&mut f, "host", 40.0);
    f.finish(generation);
    assert!(f.room.snapshot().playback.playing);
    assert_eq!(f.room.snapshot().playback.position_seconds, 40.0);
    assert_eq!(
        f.messages("SCHEDULED_ACTION")
            .last()
            .unwrap()
            .1
            .stream_resource
            .as_ref(),
        Some(&f.stream)
    );
}

#[test]
fn repeated_play_while_preparing_is_idempotent_and_resume_reuses_the_stream() {
    let mut f = Fixture::new();
    let generation = f.start_source(f.song.clone());
    resume(&mut f);
    assert!(f.room.snapshot().playback.preparing);
    f.publish(generation, Some(f.stream.clone()));
    resume(&mut f);
    f.finish(generation);
    pause(&mut f);
    resume(&mut f);
    resume(&mut f);
    assert_eq!(f.messages("LAN_HOST_PLAY").len(), 1);
    assert_eq!(f.loads().len(), 4);
    assert!(f.room.snapshot().playback.preparing);
    f.finish(f.room.snapshot().playback.revision);
    assert!(f.room.snapshot().playback.playing);
}

#[test]
fn first_host_playback_keeps_its_position_and_rejects_other_start_commands() {
    let mut f = Fixture::new();
    let start = play_message("START", &f.song, Some(31.0));
    f.request("member", start.clone());
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    f.request("host", start.clone());
    let generation = f.last().load_generation.unwrap();
    f.publish(generation, Some(f.stream.clone()));
    f.finish(generation);
    assert!(f.room.snapshot().playback.playing);
    assert_eq!(last_action(&f).track_time_seconds, 31.0);
    f.request("host", start);
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
}

#[test]
fn paused_host_prepares_at_its_position_and_waits_for_explicit_play() {
    let mut f = Fixture::new();
    let start = play_message("START_PAUSED", &f.song, Some(31.0));
    f.request("member", start.clone());
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    f.request("host", start.clone());
    let generation = f.last().load_generation.unwrap();
    f.publish(generation, Some(f.stream.clone()));
    f.sources_ready(generation);
    let paused = f.room.snapshot().playback;
    assert!(!paused.playing);
    assert_eq!(paused.position_seconds, 31.0);
    let actions = f.messages("SCHEDULED_ACTION");
    assert_eq!(actions.len(), 2);
    assert!(actions
        .iter()
        .all(|(_, message)| message.scheduled_action.as_ref().unwrap().r#type == "PAUSE"));
    f.request("host", start);
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    resume(&mut f);
    assert!(f.room.snapshot().playback.preparing);
    f.finish(f.room.snapshot().playback.revision);
    assert!(f.room.snapshot().playback.playing);
    assert_eq!(last_action(&f).r#type, "PLAY");
}

#[test]
fn initial_playback_restarts_for_absent_or_invalid_previous_position() {
    let mut f = Fixture::new();
    for position in [
        None,
        Some(f64::NAN),
        Some(f64::INFINITY),
        Some(-1.0),
        Some(120.0),
    ] {
        assert_eq!(LanRoomPolicy::initial_position(&f.song, position), 0.0);
    }
    start_at(&mut f, "START", Some(120.0));
    assert_eq!(f.room.snapshot().playback.position_seconds, 0.0);
}

#[test]
fn pause_cancels_host_preparation_and_play_requests_a_new_publication() {
    let mut f = Fixture::new();
    let first = f.start_source(f.song.clone());
    pause(&mut f);
    resume(&mut f);
    let second = f.last().load_generation.unwrap();
    f.publish(first, Some(f.stream.clone()));
    assert!(f.loads().is_empty());
    f.publish(second, Some(f.stream.clone()));
    f.finish(second);
    assert!(f.room.snapshot().playback.playing);
    assert_eq!(f.messages("LAN_HOST_PLAY").len(), 2);
}

#[test]
fn timeout_keeps_the_ready_host_silent_until_a_new_shared_preparation() {
    let mut f = Fixture::new();
    let generation = f.start();
    f.ready("host", generation);
    f.room.observe("member", Some(4500.0), Some(5000.0));
    f.tick(31_000.0);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert!(!f.room.snapshot().playback.playing);
    assert!(f.error("LOAD_TIMEOUT"));
    f.request("member", LanMessage::new("SYNC"));
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert_eq!(f.last().code.as_deref(), Some("LOAD_TIMEOUT"));
}

#[test]
fn failed_guest_keeps_the_ready_host_silent() {
    let mut f = Fixture::new();
    let first = f.start();
    f.request("member", load_failure(first, "AUDIO_FORMAT"));
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert!(f.error("AUDIO_FORMAT"));
    f.ready("host", first);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert!(!f.room.snapshot().playback.playing);
}

#[test]
fn unseekable_host_can_restart_from_zero_after_rejecting_the_requested_position() {
    let mut f = Fixture::new();
    f.playing();
    let generation = seek(&mut f, "host", 31.0);
    assert_eq!(
        f.loads()
            .last()
            .unwrap()
            .1
            .event
            .as_ref()
            .unwrap()
            .track_time_seconds,
        Some(31.0)
    );
    f.request("host", load_failure(generation, "AUDIO_NOT_SEEKABLE"));
    let failed = f.room.snapshot().playback;
    assert!(!failed.playing);
    assert_eq!(failed.position_seconds, 0.0);
    assert!(f.error("AUDIO_NOT_SEEKABLE"));
    let retry = start_at(&mut f, "RETRY", None);
    f.publish(retry, Some(f.stream.clone()));
    f.finish(retry);
    assert!(f.room.snapshot().playback.playing);
    assert_eq!(last_action(&f).track_time_seconds, 0.0);
}

#[test]
fn unseekable_guest_holds_the_entire_seek() {
    let mut f = Fixture::new();
    f.playing();
    let generation = seek(&mut f, "host", 31.0);
    f.request("member", load_failure(generation, "AUDIO_NOT_SEEKABLE"));
    let previous = f.messages("SCHEDULED_ACTION").len();
    f.ready("host", generation);
    assert_eq!(f.messages("SCHEDULED_ACTION").len(), previous);
    assert!(!f.room.snapshot().playback.playing);
    assert_eq!(f.recipients("LAN_ERROR"), ["host", "member"]);
    assert!(f.error("AUDIO_NOT_SEEKABLE"));
}
