use super::*;

#[test]
fn buffered_sources_arm_every_output_before_any_music_commit() {
    let mut f = Fixture::new();
    let generation = f.start();
    f.sources_ready(generation);

    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert_eq!(f.recipients("LAN_ARM_PLAYBACK"), ["host", "member"]);
    assert!(f.messages("LAN_ARM_PLAYBACK").iter().all(|(_, message)| {
        message.revision == Some(generation)
            && message.load_generation == Some(generation)
            && message.media_id.as_deref() == Some(MEDIA_ID)
            && message.scheduled_action.as_ref().unwrap().r#type == "PLAY"
    }));
    let state = f.room.snapshot();
    assert!(state.playback.preparing);
    assert!(state
        .members
        .iter()
        .all(|peer| peer.ready && !peer.output_ready));
}

#[test]
fn output_acknowledgments_require_every_current_identity_field_and_member() {
    let mut f = Fixture::new();
    let generation = f.start();
    f.output_ready("host", generation);
    f.sources_ready(generation);
    let ready = output_message(generation);
    for invalid in [
        LanMessage {
            revision: None,
            ..ready.clone()
        },
        LanMessage {
            revision: Some(generation - 1),
            ..ready.clone()
        },
        LanMessage {
            load_generation: None,
            ..ready.clone()
        },
        LanMessage {
            load_generation: Some(generation - 1),
            ..ready.clone()
        },
        LanMessage {
            media_id: Some("old".to_owned()),
            ..ready.clone()
        },
    ] {
        f.request("host", invalid);
    }
    f.output_ready("member", generation);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert!(!f.room.snapshot().members[0].output_ready);
    f.output_ready("host", generation);
    let commits = f.messages("SCHEDULED_ACTION");
    assert_eq!(f.recipients("SCHEDULED_ACTION"), ["host", "member"]);
    assert!(commits
        .iter()
        .all(|(_, message)| message.revision == Some(generation)
            && message.load_generation == Some(generation)));
    assert_eq!(commits[0].1.server_time_to_execute, Some(2_000.0));
    assert!(f
        .room
        .snapshot()
        .members
        .iter()
        .all(|peer| peer.ready && peer.output_ready));
}

#[test]
fn output_acknowledgment_compensation_protects_the_common_commit_deadline() {
    let mut f = Fixture::new();
    let generation = f.start();
    f.sources_ready(generation);
    f.request(
        "member",
        LanMessage {
            client_compensation_ms: Some(2500.0),
            client_nudge_ms: Some(2000.0),
            ..output_message(generation)
        },
    );
    f.output_ready("host", generation);
    assert_eq!(f.room.snapshot().playback.execute_at_ms, 4100.0);
}

#[test]
fn a_fast_room_commits_one_second_after_the_last_output_becomes_ready() {
    let mut f = Fixture::new();
    let generation = f.start();
    f.sources_ready(generation);
    f.output_ready("host", generation);
    f.set_time(1250.0);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    f.output_ready("member", generation);
    assert_eq!(f.room.snapshot().playback.execute_at_ms, 2250.0);
    assert!(f
        .messages("SCHEDULED_ACTION")
        .iter()
        .all(|(_, message)| { message.server_time_to_execute == Some(2250.0) }));
}

#[test]
fn the_safe_room_deadline_keeps_the_rtt_and_manual_compensation_margins() {
    for (rtt, nudge, expected) in [
        (0.0, 20.0, 2000.0),
        (1000.0, 0.0, 2700.0),
        (0.0, 2000.0, 3600.0),
    ] {
        let mut f = Fixture::new();
        let generation = f.start();
        f.sources_ready(generation);
        f.room.observe("member", Some(rtt), Some(nudge));
        f.output_ready("host", generation);
        assert!(f.messages("SCHEDULED_ACTION").is_empty());
        f.output_ready("member", generation);
        assert_eq!(f.room.snapshot().playback.execute_at_ms, expected);
    }
}

#[test]
fn a_failed_guest_holds_the_entire_room_and_old_ready_cannot_restart_it() {
    let mut f = Fixture::new();
    let generation = f.start();
    f.ready("host", generation);
    f.sent.clear();
    f.request("member", failure(generation, "AUDIO_FORMAT"));
    f.ready("member", generation);
    f.output_ready("host", generation);
    f.output_ready("member", generation);

    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert_eq!(f.recipients("LAN_ERROR"), ["host", "member"]);
    assert_eq!(f.recipients("LAN_HOLD"), ["host", "member"]);
    assert!(f
        .messages("LAN_HOLD")
        .iter()
        .all(|(_, message)| message.revision.unwrap() > generation));
    assert!(!f.room.snapshot().playback.playing);
    assert!(!f.room.snapshot().playback.preparing);
}

#[test]
fn both_source_and_output_preparation_timeouts_fail_closed() {
    for arm in [false, true] {
        let mut f = Fixture::new();
        let generation = f.start();
        f.ready("host", generation);
        if arm {
            f.ready("member", generation);
            f.output_ready("host", generation);
        }
        f.tick(30_999.0);
        assert!(f.room.snapshot().playback.preparing);
        f.tick(31_000.0);
        assert!(!f.room.snapshot().playback.preparing);
        assert!(!f.room.snapshot().playback.playing);
        assert!(f.messages("SCHEDULED_ACTION").is_empty());
        assert_eq!(f.recipients("LAN_ERROR"), ["host", "member"]);
    }
}

#[test]
fn pause_cancels_armed_outputs_before_an_old_acknowledgment_can_commit() {
    let mut f = Fixture::new();
    let generation = f.start();
    f.sources_ready(generation);
    f.sent.clear();
    f.request("host", LanMessage::new("PAUSE"));
    f.output_ready("host", generation);
    f.output_ready("member", generation);

    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert_eq!(f.recipients("LAN_HOLD"), ["host", "member"]);
    let state = f.room.snapshot();
    assert!(state.playback.revision > generation);
    assert!(!state.playback.preparing);
    assert!(state.members.iter().all(|peer| !peer.output_ready));
}

#[test]
fn output_ready_at_the_deadline_cannot_commit_even_before_the_next_tick() {
    let mut f = Fixture::new();
    let generation = f.start();
    f.sources_ready(generation);
    f.output_ready("host", generation);
    f.set_time(31_000.0);
    f.output_ready("member", generation);

    assert!(!f.room.snapshot().playback.preparing);
    assert!(!f.room.snapshot().playback.playing);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert_eq!(
        f.messages("LAN_ERROR")
            .iter()
            .map(|(_, message)| message.code.as_deref())
            .collect::<Vec<_>>(),
        [Some("LOAD_TIMEOUT"), Some("LOAD_TIMEOUT")]
    );
}

#[test]
fn departing_member_cancels_the_barrier_instead_of_unlocking_the_ready_host() {
    let mut f = Fixture::new();
    let generation = f.start();
    f.ready("host", generation);
    f.sent.clear();
    f.leave("member");
    f.output_ready("host", generation);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert_eq!(f.recipients("LAN_HOLD"), ["host"]);
    assert!(!f.room.snapshot().playback.preparing);
    f.request(
        "host",
        LanMessage {
            track: Some(f.song.clone()),
            ..LanMessage::new("PLAY")
        },
    );
    assert!(f.room.snapshot().playback.preparing);
    assert_eq!(
        f.loads().iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        ["host"]
    );
    assert!(f.messages("LAN_HOST_PLAY").is_empty());
}

#[test]
fn a_late_join_holds_all_members_and_prepares_one_fixed_position() {
    let mut f = Fixture::new();
    let generation = f.playing();
    f.set_time(5000.0);
    f.sent.clear();
    f.join("late", "Late", false, 1.0);
    let playback = f.room.snapshot().playback;
    assert!(!playback.playing);
    assert!(playback.preparing);
    assert_eq!(playback.position_seconds, 3.0);
    assert_eq!(f.recipients("LAN_HOLD"), ["host", "member", "late"]);
    assert_eq!(
        f.loads().iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        ["host", "member", "late"]
    );
    assert!(f.loads().iter().all(|(_, message)| {
        let event = message.event.as_ref().unwrap();
        event.load_generation.unwrap() > generation && event.track_time_seconds == Some(3.0)
    }));
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
}

#[test]
fn ordinary_sync_replays_pending_load_but_reprepare_invalidates_every_old_ack() {
    let mut f = Fixture::new();
    let generation = f.start();
    f.sources_ready(generation);
    f.output_ready("host", generation);
    f.sent.clear();
    f.request("member", LanMessage::new("SYNC"));
    let load = f.loads();
    assert_eq!(load.len(), 1);
    assert_eq!(load[0].0, "member");
    assert_eq!(
        load[0].1.event.as_ref().unwrap().load_generation,
        Some(generation)
    );
    assert!(f.messages("LAN_HOLD").is_empty());

    f.sent.clear();
    f.request(
        "member",
        LanMessage {
            intent: Some("REPREPARE".to_owned()),
            revision: Some(generation),
            media_id: Some(MEDIA_ID.to_owned()),
            ..LanMessage::new("SYNC")
        },
    );
    assert_eq!(
        f.loads().iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        ["host", "member"]
    );
    assert!(f.loads().iter().all(|(_, message)| {
        message.event.as_ref().unwrap().load_generation.unwrap() > generation
    }));
    f.output_ready("member", generation);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert!(f
        .room
        .snapshot()
        .members
        .iter()
        .all(|member| !member.ready && !member.output_ready));
}

#[test]
fn active_refill_sync_restarts_the_whole_room_instead_of_one_peer() {
    let mut f = Fixture::new();
    let generation = f.playing();
    f.set_time(5000.0);
    f.sent.clear();
    f.request(
        "member",
        LanMessage {
            revision: Some(generation),
            media_id: Some(MEDIA_ID.to_owned()),
            track_time_seconds: Some(2.0),
            buffered_until_seconds: Some(12.0),
            ..LanMessage::new("SYNC")
        },
    );
    assert_eq!(
        f.loads().iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        ["host", "member"]
    );
    assert_eq!(f.room.snapshot().playback.position_seconds, 3.0);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert!(!f.room.snapshot().playback.playing);
}

#[test]
fn sync_during_arming_revokes_that_peers_output_and_requires_fresh_preparation() {
    let mut f = Fixture::new();
    let generation = f.start();
    f.sources_ready(generation);
    f.output_ready("member", generation);
    f.sent.clear();
    f.request("member", LanMessage::new("SYNC"));
    f.output_ready("host", generation);
    f.output_ready("member", generation);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert!(!f.room.snapshot().members[1].output_ready);
    f.ready("member", generation);
    assert_eq!(f.recipients("LAN_ARM_PLAYBACK"), ["member"]);
    f.output_ready("member", generation);
    assert_eq!(f.recipients("SCHEDULED_ACTION"), ["host", "member"]);
}

#[test]
fn a_rejected_commit_holds_already_committed_peers_and_rejects_old_failure_reports() {
    let mut f = Fixture::new();
    let generation = f.playing();
    f.sent.clear();
    let report = failure(generation, "LOAD_TIMEOUT");
    f.request(
        "member",
        LanMessage {
            revision: Some(generation - 1),
            ..report.clone()
        },
    );
    f.request(
        "member",
        LanMessage {
            load_generation: Some(generation - 1),
            ..report.clone()
        },
    );
    assert!(f.room.snapshot().playback.playing);
    f.request("member", report);
    assert!(!f.room.snapshot().playback.playing);
    assert_eq!(f.recipients("LAN_HOLD"), ["host", "member"]);
    assert!(f.room.snapshot().playback.revision > generation);
}

#[test]
fn failure_reports_cannot_create_an_idle_plan_or_abort_paused_and_different_media_plans() {
    let mut idle = Fixture::new();
    let empty = idle.room.snapshot();
    idle.request("member", failure(1, "SOURCE"));
    assert_eq!(idle.room.snapshot(), empty);
    assert!(idle.sent.is_empty());

    let mut f = Fixture::new();
    let generation = f.playing();
    f.sent.clear();
    let playing = f.room.snapshot();
    f.request(
        "member",
        LanMessage {
            media_id: Some("previous-media".to_owned()),
            ..failure(generation, "SOURCE")
        },
    );
    assert_eq!(f.room.snapshot(), playing);
    assert!(f.sent.is_empty());
    f.request("host", LanMessage::new("PAUSE"));
    let paused = f.room.snapshot();
    f.sent.clear();
    f.request("member", failure(paused.playback.revision, "SOURCE"));
    assert_eq!(f.room.snapshot(), paused);
    assert!(f.sent.is_empty());
}

#[test]
fn a_preparation_failure_with_an_old_revision_cannot_cancel_the_current_generation() {
    let mut f = Fixture::new();
    let generation = f.start();
    f.sent.clear();
    f.request(
        "member",
        LanMessage {
            revision: Some(generation - 1),
            ..failure(generation, "SOURCE")
        },
    );
    assert!(f.room.snapshot().playback.preparing);
    assert!(f.sent.is_empty());
    f.sources_ready(generation);
    f.output_ready("host", generation);
    f.output_ready("member", generation);
    assert!(f.room.snapshot().playback.playing);
    assert_eq!(f.room.snapshot().playback.revision, generation);
    assert!(f.messages("LAN_ERROR").is_empty());
}

#[test]
fn a_reconnected_host_resolves_an_interrupted_source_again_without_resuming_playback() {
    let mut f = Fixture::new();
    let song = track("netease", "3");
    f.request(
        "host",
        LanMessage {
            intent: Some("START".to_owned()),
            track: Some(song.clone()),
            track_time_seconds: Some(37.25),
            ..LanMessage::new("PLAY")
        },
    );
    let interrupted = f.messages("LAN_HOST_PLAY")[0].1.load_generation.unwrap();
    assert!(f.room.snapshot().playback.preparing);
    f.leave("host");
    assert!(!f.room.snapshot().playback.playing);
    assert!(!f.room.snapshot().playback.preparing);
    assert!(f.join("reconnected-host", "Host", true, 1.0));
    f.sent.clear();
    f.request("reconnected-host", LanMessage::new("SYNC"));

    let resolution = f.messages("LAN_HOST_PLAY");
    assert_eq!(resolution.len(), 1);
    assert_eq!(resolution[0].0, "reconnected-host");
    assert_eq!(resolution[0].1.track.as_ref(), Some(&song));
    let generation = resolution[0].1.load_generation.unwrap();
    assert!(generation > interrupted);
    let playback = f.room.snapshot().playback;
    assert_eq!(playback.position_seconds, 37.25);
    assert!(playback.preparing);
    assert!(!playback.play_after_preparation);
    assert!(f.messages("LAN_PAUSED_STATE").is_empty());
    f.sent.clear();

    f.request(
        "reconnected-host",
        LanMessage {
            load_generation: Some(interrupted),
            stream_resource: Some(f.stream.clone()),
            ..LanMessage::new("LAN_STREAM_PUBLISHED")
        },
    );
    assert!(f.loads().is_empty());
    assert_eq!(f.room.snapshot().playback.revision, generation);

    let renewed_id = "22345678-1234-1234-1234-123456789abc";
    f.request(
        "reconnected-host",
        LanMessage {
            load_generation: Some(generation),
            stream_resource: Some(LanStreamResource {
                media_id: renewed_id.to_owned(),
                ..f.stream.clone()
            }),
            ..LanMessage::new("LAN_STREAM_PUBLISHED")
        },
    );
    assert_eq!(
        f.loads().iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        ["member", "reconnected-host"]
    );
    assert!(f.loads().iter().all(|(_, message)| message
        .event
        .as_ref()
        .unwrap()
        .track_time_seconds
        == Some(37.25)));
    let ready = LanMessage {
        media_id: Some(renewed_id.to_owned()),
        ..media_message("AUDIO_SOURCE_READY", generation)
    };
    f.request("member", ready.clone());
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    assert!(f.room.snapshot().playback.preparing);
    f.request("reconnected-host", ready);
    assert!(!f.room.snapshot().playback.playing);
    assert!(!f.room.snapshot().playback.preparing);
    assert!(f.messages("LAN_ARM_PLAYBACK").is_empty());
    let actions = f.messages("SCHEDULED_ACTION");
    assert_eq!(actions.len(), 2);
    assert!(actions
        .iter()
        .all(|(_, message)| message.scheduled_action.as_ref().unwrap().r#type == "PAUSE"));
    assert!(f.messages("LAN_ERROR").is_empty());
}

#[test]
fn syncing_while_the_host_is_disconnected_does_not_publish_a_paused_state_without_a_source() {
    let mut f = Fixture::new();
    f.start_source(f.song.clone());
    f.leave("host");
    f.sent.clear();
    f.request("member", LanMessage::new("SYNC"));
    assert!(f.messages("LAN_PAUSED_STATE").is_empty());
    assert!(f.messages("LAN_HOST_PLAY").is_empty());
    assert!(f.messages("LAN_ERROR").is_empty());
    assert!(!f.room.snapshot().playback.playing);
}

fn failure(generation: i64, code: &str) -> LanMessage {
    LanMessage {
        revision: Some(generation),
        code: Some(code.to_owned()),
        ..media_message("LAN_LOAD_FAILED", generation)
    }
}
