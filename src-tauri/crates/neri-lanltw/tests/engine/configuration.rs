use neri_lanltw::model::{LanQueueEdit, LAN_PROTOCOL_VERSION};

use super::*;

fn group_volume(volume: f32) -> LanMessage {
    LanMessage {
        volume: Some(volume),
        ..LanMessage::new("SET_GLOBAL_VOLUME")
    }
}

fn member_volume(id: &str, volume: f32) -> LanMessage {
    LanMessage {
        client_id: Some(id.to_owned()),
        volume: Some(volume),
        ..LanMessage::new("LAN_MEMBER_VOLUME")
    }
}

fn permissions(value: LanPermissions) -> LanMessage {
    LanMessage {
        permissions: Some(value),
        ..LanMessage::new("LAN_PERMISSIONS")
    }
}

fn restricted() -> Fixture {
    Fixture::with_permissions(LanPermissions {
        play_pause: false,
        seek: false,
        volume: false,
    })
}

fn volume(f: &Fixture, id: &str) -> f32 {
    f.room
        .snapshot()
        .members
        .into_iter()
        .find(|peer| peer.id == id)
        .unwrap()
        .volume
}

#[test]
fn room_volume_starts_at_host_media_volume_and_only_changes_with_group_commands() {
    let mut f = Fixture::empty(LanPermissions::default());
    f.join("host", "Host", true, 0.4);
    let welcome = f.messages("WELCOME")[0].1;
    assert_eq!(welcome.room.as_ref().unwrap().volume, 0.4);
    assert_eq!(welcome.protocol_version, LAN_PROTOCOL_VERSION);
    f.join("member", "Member", false, 0.2);
    assert_eq!(f.room.snapshot().volume, 0.4);
    assert_eq!(volume(&f, "member"), 0.2);
    f.request("host", member_volume("host", 0.6));
    assert_eq!(f.room.snapshot().volume, 0.4);
    assert_eq!(volume(&f, "host"), 0.6);
    assert_eq!(volume(&f, "member"), 0.2);
    f.request("member", member_volume("member", 0.3));
    assert_eq!(f.room.snapshot().volume, 0.4);
    f.request("host", group_volume(0.5));
    assert_eq!(f.room.snapshot().volume, 0.5);
    assert!(f
        .room
        .snapshot()
        .members
        .iter()
        .all(|peer| peer.volume == 0.5));
    f.request("host", member_volume("host", 8.0 / 15.0));
    assert_eq!(f.room.snapshot().volume, 0.5);
    assert_eq!(volume(&f, "host"), 8.0 / 15.0);
    assert_eq!(volume(&f, "member"), 0.5);
}

#[test]
fn invalid_initial_volumes_stay_silent_without_changing_an_established_room_volume() {
    for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.1, 1.1] {
        let mut f = Fixture::empty(LanPermissions::default());
        assert!(f.join("host", "Host", true, invalid));
        assert_eq!(f.room.snapshot().volume, 0.0);
        assert_eq!(volume(&f, "host"), 0.0);
        assert_eq!(
            f.messages("WELCOME")[0].1.room.as_ref().unwrap().volume,
            0.0
        );
        f.request("host", group_volume(0.65));
        f.sent.clear();
        assert!(f.join("member", "Member", false, invalid));
        assert_eq!(f.room.snapshot().volume, 0.65);
        assert_eq!(volume(&f, "host"), 0.65);
        assert_eq!(volume(&f, "member"), 0.0);
        let welcome = f.messages("WELCOME")[0].1.room.as_ref().unwrap();
        assert_eq!(welcome, &f.room.snapshot());
        assert!(welcome
            .members
            .iter()
            .all(|peer| (0.0..=1.0).contains(&peer.volume)));
    }
}

#[test]
fn saved_permissions_are_present_in_first_welcome_and_only_host_can_change_them() {
    let saved = LanPermissions {
        play_pause: false,
        volume: true,
        ..LanPermissions::default()
    };
    let mut f = Fixture::empty(saved);
    f.join("host", "Host", true, 1.0);
    f.join("member", "Member", false, 1.0);
    assert!(f.messages("WELCOME").iter().all(|(_, message)| message
        .room
        .as_ref()
        .unwrap()
        .permissions
        == saved));
    let default = LanPermissions::default();
    f.request("member", permissions(default));
    assert_eq!(f.room.snapshot().permissions, saved);
    f.request("host", permissions(default));
    assert_eq!(f.room.snapshot().permissions, default);
    assert_eq!(
        f.last()
            .event
            .as_ref()
            .unwrap()
            .room
            .as_ref()
            .unwrap()
            .permissions,
        default
    );
}

#[test]
fn a_reconnected_host_keeps_the_room_volume_permissions_and_queue_but_reports_its_own_volume() {
    let mut f = Fixture::empty(LanPermissions::default());
    assert!(f.join("host", "Host", true, 0.4));
    assert_eq!(f.room.snapshot().volume, 0.4);
    assert!(f.join("member", "Member", false, 0.2));
    let granted = LanPermissions {
        play_pause: false,
        seek: true,
        volume: true,
    };
    f.request("host", permissions(granted));
    f.request("host", group_volume(0.55));
    f.request(
        "host",
        LanMessage {
            queue_edit: Some(LanQueueEdit {
                r#type: "INITIAL".to_owned(),
                tracks: vec![f.song.clone(), track("netease", "2")],
                current_index: Some(1),
                ..Default::default()
            }),
            ..LanMessage::new("LAN_QUEUE_EDIT")
        },
    );
    let confirmed = f.room.snapshot().queue.unwrap();
    assert!(!f.join("another-host", "Another", true, 0.9));
    assert_eq!(f.room.snapshot().volume, 0.55);
    f.leave("host");
    f.request("member", group_volume(0.65));
    f.sent.clear();
    assert!(f.join("reconnected-host", "Host", true, 0.3));
    assert_eq!(f.room.snapshot().volume, 0.65);
    assert_eq!(volume(&f, "reconnected-host"), 0.3);
    assert_eq!(volume(&f, "member"), 0.65);
    let state = f.room.snapshot();
    assert_eq!(state.permissions, granted);
    assert_eq!(state.queue.as_ref(), Some(&confirmed));
    assert_eq!(f.messages("WELCOME")[0].1.room.as_ref(), Some(&state));
}

#[test]
fn volume_grant_lets_members_adjust_the_group_and_host_but_not_other_members() {
    let mut f = restricted();
    f.join("other", "Other", false, 0.2);
    f.request("member", group_volume(0.5));
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    f.request("member", member_volume("host", 0.7));
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    assert_eq!(f.room.snapshot().volume, 1.0);
    assert_eq!(volume(&f, "host"), 1.0);
    f.request(
        "host",
        permissions(LanPermissions {
            play_pause: false,
            seek: false,
            volume: true,
        }),
    );
    f.request("member", group_volume(0.5));
    assert_eq!(f.room.snapshot().volume, 0.5);
    assert!(f
        .room
        .snapshot()
        .members
        .iter()
        .all(|peer| peer.volume == 0.5));
    f.request("member", member_volume("host", 0.7));
    assert_eq!(volume(&f, "host"), 0.7);
    f.request("member", member_volume("other", 0.7));
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    assert_eq!(volume(&f, "other"), 0.5);
    f.request("member", member_volume("member", 0.3));
    assert_eq!(volume(&f, "member"), 0.3);
    assert_eq!(f.room.snapshot().volume, 0.5);
    f.request(
        "host",
        permissions(LanPermissions {
            play_pause: false,
            seek: false,
            volume: false,
        }),
    );
    f.request("member", group_volume(0.8));
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    f.request("member", member_volume("host", 0.9));
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    assert_eq!(f.room.snapshot().volume, 0.5);
    assert_eq!(volume(&f, "host"), 0.7);
    f.request("member", member_volume("member", 0.4));
    assert_eq!(volume(&f, "member"), 0.4);
    assert_eq!(f.room.snapshot().volume, 0.5);
}

#[test]
fn permission_failure_does_not_mutate_playback_or_cancel_pending_load() {
    let mut f = restricted();
    let generation = f.start();
    let previous = f.room.snapshot().playback;
    f.request("member", LanMessage::new("PAUSE"));
    assert_eq!(f.room.snapshot().playback, previous);
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    f.finish(generation);
    assert!(f.room.snapshot().playback.playing);
}

#[test]
fn unauthorized_configuration_and_unknown_commands_are_rejected() {
    let mut f = restricted();
    f.request("member", group_volume(0.5));
    assert_eq!(f.room.snapshot().volume, 1.0);
    f.request("host", LanMessage::new("UNSUPPORTED"));
    assert_eq!(f.last().code.as_deref(), Some("UNSUPPORTED"));
    f.request("host", group_volume(f32::NAN));
    assert_eq!(f.room.snapshot().volume, 1.0);
    f.request("host", member_volume("missing", 0.4));
    assert_eq!(f.last().code.as_deref(), Some("STALE"));
}

#[test]
fn volume_permissions_and_host_identity_are_server_owned() {
    let mut f = restricted();
    assert!(!f.join("other", "Other", true, 1.0));
    f.request("host", permissions(LanPermissions::default()));
    f.request("host", group_volume(0.5));
    f.request("host", member_volume("member", 0.4));
    assert_eq!(f.room.snapshot().volume, 0.5);
    assert_eq!(volume(&f, "member"), 0.4);
    f.request("member", play_message("NEXT", &f.song, None));
    assert_eq!(f.last().r#type, "LAN_HOST_PLAY");
}

#[test]
fn revoking_progress_blocks_both_queue_directions_track_selection_and_seek_but_allows_play_pause() {
    let mut f = restricted();
    f.playing();
    let changed = track("netease", "2");
    let seek = play_message("SEEK", &f.song, Some(30.0));
    let steps = [-1.0, 1.0].map(|direction| LanMessage {
        audio_source: Some(f.song.stable_key.clone()),
        track_time_seconds: Some(direction),
        ..LanMessage::new("LAN_REQUEST_STEP")
    });
    f.request(
        "host",
        permissions(LanPermissions {
            play_pause: false,
            ..LanPermissions::default()
        }),
    );
    for step in &steps {
        f.request("member", step.clone());
        assert_eq!(f.sent.last().unwrap().0, "host");
        assert_eq!(
            f.last(),
            &LanMessage {
                track_time_seconds: step.track_time_seconds,
                ..LanMessage::new("LAN_HOST_STEP")
            }
        );
    }
    f.request("member", LanMessage::new("PAUSE"));
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    f.request("member", seek.clone());
    f.finish(2);
    assert_eq!(f.room.snapshot().playback.position_seconds, 30.0);

    f.request(
        "host",
        permissions(LanPermissions {
            seek: false,
            ..LanPermissions::default()
        }),
    );
    for command in steps.into_iter().chain([
        seek,
        play_message("NEXT", &changed, None),
        play_message("PLAY_PAUSE", &changed, None),
    ]) {
        f.sent.clear();
        f.request("member", command);
        assert_eq!(f.sent.len(), 1);
        assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    }
    f.request("member", LanMessage::new("PAUSE"));
    assert!(!f.room.snapshot().playback.playing);
}

#[test]
fn pause_and_configuration_edge_cases_keep_room_consistent() {
    let mut f = restricted();
    f.request("host", LanMessage::new("PAUSE"));
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    for command in [
        LanMessage::new("LAN_PERMISSIONS"),
        LanMessage::new("SET_GLOBAL_VOLUME"),
        LanMessage {
            client_id: Some("member".to_owned()),
            ..LanMessage::new("LAN_MEMBER_VOLUME")
        },
    ] {
        f.request("host", command);
        assert_eq!(f.last().code.as_deref(), Some("INVALID"));
    }
    f.request("member", LanMessage::new("LIVENESS_PONG"));
    f.room.observe("missing", Some(30.0), Some(0.0));
    f.start();
    for _ in 0..2 {
        f.request("host", LanMessage::new("PAUSE"));
        assert!(!f.room.snapshot().playback.playing);
    }
}

#[test]
fn media_volume_starts_at_device_level_and_members_can_change_only_their_own_level() {
    let mut f = Fixture::empty(LanPermissions::default());
    assert!(f.join("host", "Host", true, 0.3));
    assert!(f.join("member", "Member", false, 0.6));
    assert_eq!(volume(&f, "host"), 0.3);
    f.request("host", group_volume(0.4));
    assert!(f
        .room
        .snapshot()
        .members
        .iter()
        .all(|peer| peer.volume == 0.4));
    f.request("member", member_volume("member", 0.2));
    assert_eq!(volume(&f, "member"), 0.2);
    f.request("member", member_volume("host", 1.0));
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    assert_eq!(volume(&f, "host"), 0.4);
}

#[test]
fn member_next_uses_host_queue_and_checks_permission_and_target() {
    let mut f = restricted();
    f.playing();
    let step = LanMessage {
        audio_source: Some(f.song.stable_key.clone()),
        track_time_seconds: Some(1.0),
        ..LanMessage::new("LAN_REQUEST_STEP")
    };
    f.request("member", step.clone());
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    f.request(
        "host",
        permissions(LanPermissions {
            play_pause: false,
            ..LanPermissions::default()
        }),
    );
    f.request(
        "member",
        LanMessage {
            audio_source: Some("stale".to_owned()),
            ..step.clone()
        },
    );
    assert_eq!(f.last().code.as_deref(), Some("STALE"));
    f.request(
        "member",
        LanMessage {
            track_time_seconds: Some(4.0),
            ..step.clone()
        },
    );
    assert_eq!(f.last().code.as_deref(), Some("INVALID"));
    f.request("member", step.clone());
    assert_eq!(f.sent.last().unwrap().0, "host");
    assert_eq!(f.last().r#type, "LAN_HOST_STEP");
    f.leave("host");
    f.request("member", step);
    assert_eq!(f.last().code.as_deref(), Some("STALE"));
}

#[test]
fn liveness_and_input_limits_are_bounded() {
    let mut f = Fixture::new();
    assert!(!f.join("x", " ", false, 1.0));
    assert!(!f.join("x", &"x".repeat(25), false, 1.0));
    assert!(!f.join("x", &"🎵".repeat(13), false, 1.0));
    assert!(!f.join("x", "\u{1c}", false, 1.0));
    for index in 0..14 {
        assert!(f.join(&format!("p{index}"), "Peer", false, 1.0));
    }
    assert!(!f.join("overflow", "Peer", false, 1.0));
    assert!(f.tick(61_001.0).is_empty());
    assert_eq!(f.messages("LIVENESS_PING").len(), 16);
    f.request("host", LanMessage::new("LIVENESS_PONG"));
    assert!(f.tick(63_501.0).is_empty());
    let expected = std::iter::once("member".to_owned())
        .chain((0..14).map(|i| format!("p{i}")))
        .collect::<Vec<_>>();
    assert_eq!(f.tick(66_001.0), expected);
    assert_eq!(
        f.room
            .snapshot()
            .members
            .iter()
            .map(|peer| peer.id.as_str())
            .collect::<Vec<_>>(),
        ["host"]
    );
}

#[test]
fn a_peer_can_disconnect_when_its_probe_is_dispatched_without_skipping_other_members() {
    let mut f = Fixture::new();
    assert!(f.join("other", "Other", false, 1.0));
    assert!(f.tick(90_000.0).is_empty());
    assert_eq!(f.recipients("LIVENESS_PING"), ["host", "member", "other"]);
    f.leave("member");
    assert_eq!(
        f.room
            .snapshot()
            .members
            .iter()
            .map(|peer| peer.id.as_str())
            .collect::<Vec<_>>(),
        ["host", "other"]
    );
}
