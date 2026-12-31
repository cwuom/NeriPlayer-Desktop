use neri_lanltw::client::{
    can_retry_playback, finished_last_in_playlist, play_pause_intent, resumes_only_this_device,
    track_finished, LanInitialQueueHandoff, LanQueueControlAdmission, LanQueueControlDecision,
    LanQueueIngress, LanQueueIngressAction, LanSessionState,
};
use neri_lanltw::engine::LanRoomEngine;
use neri_lanltw::model::{
    LanMessage, LanPermissions, LanPlayback, LanQueueChunk, LanQueueEdit, LanQueueEditResult,
    LanQueueEntry, LanQueueState, LanRoom, LanRoomEvent, LanStreamResource, LanTrack,
};
use neri_lanltw::queue_transfer::{frames, LanQueueAssembler};
use serde_json::json;

fn queue(revision: i64, current_id: &str) -> LanQueueState {
    LanQueueState {
        revision,
        entries: vec![LanQueueEntry {
            id: current_id.into(),
            track: track(1),
        }],
        current_id: Some(current_id.into()),
        ..LanQueueState::default()
    }
}

fn track(id: i32) -> LanTrack {
    LanTrack {
        stable_key: format!("netease:{id}"),
        channel_id: "netease".into(),
        audio_id: id.to_string(),
        name: format!("{}{id}", "歌曲".repeat(16)),
        artist: "Artist".into(),
        duration_ms: 120_000,
        ..LanTrack::default()
    }
}

fn initial_edit() -> LanQueueEdit {
    let mut edit = LanQueueEdit::new("INITIAL");
    edit.request_id = Some("initial".into());
    edit.tracks.push(track(1));
    edit
}

fn replacement(id: i32, base_revision: i64) -> LanQueueEdit {
    let mut edit = LanQueueEdit::new("REPLACE");
    edit.tracks.push(track(id));
    edit.current_index = Some(0);
    edit.base_revision = base_revision;
    edit
}

fn reply(revision: i64, code: Option<&str>) -> LanQueueEditResult {
    LanQueueEditResult {
        request_id: "initial".into(),
        revision,
        code: code.map(str::to_owned),
    }
}

fn edit_message(edit: LanQueueEdit) -> LanMessage {
    LanMessage {
        queue_edit: Some(edit),
        ..LanMessage::new("LAN_QUEUE_EDIT")
    }
}

#[test]
fn control_commits_can_apply_while_an_unrelated_queue_snapshot_is_still_arriving() {
    let mut room = LanRoomEngine::new("room", "Room", || 1000.0, LanPermissions::default());
    assert!(room.join("host", "Host", true, 1.0));
    assert!(room.join("member", "Member", false, 1.0));
    let mut initial = initial_edit();
    initial.tracks = (1..=2000).map(track).collect();
    initial.current_index = Some(0);
    room.request("host", edit_message(initial));
    let queue = room.snapshot().queue.unwrap();
    let select = LanQueueEdit {
        base_revision: queue.revision,
        target_id: queue.current_id,
        ..LanQueueEdit::new("SELECT")
    };
    room.request("host", edit_message(select));
    let old_queue = room.snapshot().queue.unwrap();
    let generation = room.snapshot().playback.revision;
    let stream = LanStreamResource {
        media_id: "12345678-1234-1234-1234-123456789abc".into(),
        mime_type: "audio/mpeg".into(),
        ..LanStreamResource::default()
    };
    room.request(
        "host",
        LanMessage {
            load_generation: Some(generation),
            stream_resource: Some(stream.clone()),
            ..LanMessage::new("LAN_STREAM_PUBLISHED")
        },
    );
    let ready = LanMessage {
        load_generation: Some(generation),
        media_id: Some(stream.media_id.clone()),
        ..LanMessage::new("AUDIO_SOURCE_READY")
    };
    for peer in ["host", "member"] {
        room.request(peer, ready.clone());
    }
    let arm = room
        .take_outbox()
        .into_iter()
        .map(|(_, message)| message)
        .rfind(|message| message.r#type == "LAN_ARM_PLAYBACK")
        .unwrap();
    let arm = LanQueueControlAdmission::reference(arm, Some(&old_queue));
    assert_eq!(
        LanQueueControlAdmission::decide(&arm, Some(&old_queue)),
        LanQueueControlDecision::Apply,
    );

    let output_ready = LanMessage {
        revision: Some(generation),
        load_generation: Some(generation),
        media_id: Some(stream.media_id),
        ..LanMessage::new("LAN_OUTPUT_READY")
    };
    room.request("host", output_ready.clone());
    room.request(
        "member",
        edit_message(LanQueueEdit {
            base_revision: old_queue.revision,
            target_id: Some(old_queue.entries.last().unwrap().id.clone()),
            anchor_id: Some(old_queue.entries[0].id.clone()),
            placement: Some("before".into()),
            ..LanQueueEdit::new("MOVE")
        }),
    );
    let updated = room.snapshot().queue.unwrap();
    assert!(updated.revision > old_queue.revision);
    let snapshot = LanMessage {
        queue_state: Some(updated.clone()),
        ..LanMessage::new("LAN_QUEUE_STATE")
    };
    let frames = frames(&snapshot).unwrap();
    assert!(frames.len() > 1);
    let mut assembler = LanQueueAssembler::default();
    for frame in &frames[..frames.len() - 1] {
        let chunk = frame.queue_chunk.as_ref().unwrap();
        let receipt = assembler.accept("server", chunk, 1000.0);
        assert!(receipt.ack.is_some());
        assert!(receipt.message.is_none());
    }

    room.request("member", output_ready);
    let commit = room
        .take_outbox()
        .into_iter()
        .map(|(_, message)| message)
        .rfind(|message| {
            message.r#type == "SCHEDULED_ACTION"
                && message
                    .scheduled_action
                    .as_ref()
                    .is_some_and(|action| action.r#type == "PLAY")
        })
        .unwrap();
    let commit = LanQueueControlAdmission::reference(commit, Some(&updated));
    assert_eq!(commit.queue_revision, Some(updated.revision));
    assert_eq!(commit.queue_current_id, old_queue.current_id);
    assert_eq!(commit.revision, Some(generation));
    assert_eq!(commit.server_time_to_execute, Some(2000.0));
    assert_eq!(
        LanQueueControlAdmission::decide(&commit, Some(&old_queue)),
        LanQueueControlDecision::Apply,
    );
    assert!(room.snapshot().playback.playing);
}

#[test]
fn an_unseen_queue_occurrence_waits_and_a_superseded_occurrence_is_stale() {
    let selection =
        LanQueueControlAdmission::reference(LanMessage::new("LAN_HOST_PLAY"), Some(&queue(2, "2")));
    for (state, decision) in [
        (None, LanQueueControlDecision::Wait),
        (Some(queue(1, "1")), LanQueueControlDecision::Wait),
        (Some(queue(2, "2")), LanQueueControlDecision::Apply),
        (Some(queue(3, "3")), LanQueueControlDecision::Stale),
    ] {
        assert_eq!(
            LanQueueControlAdmission::decide(&selection, state.as_ref()),
            decision
        );
    }
    let mut missing = queue(2, "2");
    missing.entries.clear();
    assert_eq!(
        LanQueueControlAdmission::decide(&selection, Some(&missing)),
        LanQueueControlDecision::Stale,
    );
}

#[test]
fn queue_references_are_limited_to_playback_controls_and_load_events() {
    let state = queue(4, "4");
    for (kind, event, references) in [
        ("LAN_HOST_PLAY", None, true),
        ("LAN_ARM_PLAYBACK", None, true),
        ("SCHEDULED_ACTION", None, true),
        ("LAN_PAUSED_STATE", None, true),
        ("ROOM_EVENT", Some("LOAD_AUDIO_SOURCE"), true),
        ("ROOM_EVENT", Some("MEMBER_JOINED"), false),
        ("ROOM_EVENT", None, false),
        ("LAN_QUEUE_EDIT", None, false),
    ] {
        let message = LanMessage {
            event: event.map(|kind| LanRoomEvent {
                r#type: kind.into(),
                ..LanRoomEvent::default()
            }),
            ..LanMessage::new(kind)
        };
        assert_eq!(
            LanQueueControlAdmission::decide(&message, None),
            LanQueueControlDecision::Apply,
        );
        let mut message = LanQueueControlAdmission::reference(message, Some(&state));
        assert_eq!(message.queue_revision, references.then_some(4));
        assert_eq!(
            message.queue_current_id.as_deref(),
            references.then_some("4")
        );
        message.queue_revision = Some(4);
        let decision = if references {
            LanQueueControlDecision::Wait
        } else {
            LanQueueControlDecision::Apply
        };
        assert_eq!(LanQueueControlAdmission::decide(&message, None), decision);
    }
}

#[test]
fn only_the_latest_playlist_is_rebased_after_the_initial_snapshot() {
    let mut handoff = LanInitialQueueHandoff::default();
    handoff.begin("old initial playback", Some(initial_edit()));

    assert!(handoff.offer(replacement(2, 0)).is_none());
    assert!(handoff.acknowledge(&reply(7, None)));
    assert!(handoff.take_ready(6).edit.is_none());
    assert!(handoff.offer(replacement(3, 0)).is_none());

    let ready = handoff.take_ready(7);
    assert!(ready.initial.is_none());
    assert_eq!(ready.edit, Some(replacement(3, 7)));
    assert!(handoff.take_ready(8).edit.is_none());
    assert!(handoff.take_ready(8).initial.is_none());
}

#[test]
fn a_playlist_selected_before_initial_confirmation_replaces_the_room_queue() {
    let mut room = LanRoomEngine::new("room", "Room", || 0.0, LanPermissions::default());
    assert!(room.join("host", "Host", true, 1.0));
    let mut handoff = LanInitialQueueHandoff::default();
    let upload = initial_edit();
    handoff.begin("old initial playback", Some(upload.clone()));
    room.request("host", edit_message(upload));
    let before = room.snapshot().queue.unwrap();
    assert_eq!(before.entries[0].track.stable_key, "netease:1");
    assert!(handoff.offer(replacement(2, 0)).is_none());

    let result = room
        .take_outbox()
        .into_iter()
        .find_map(|(_, message)| message.queue_edit_result)
        .unwrap();
    assert!(handoff.acknowledge(&result));
    let ready = handoff.take_ready(before.revision);
    assert!(ready.initial.is_none());
    assert_eq!(ready.edit, Some(replacement(2, 1)));
    room.request("host", edit_message(ready.edit.unwrap()));

    assert_eq!(
        room.snapshot().playback.track.unwrap().stable_key,
        "netease:2"
    );
    let sent = room.take_outbox();
    assert!(sent
        .iter()
        .all(|(_, message)| message.r#type != "LAN_ERROR"));
    assert!(sent
        .iter()
        .any(|(_, message)| message.r#type == "LAN_HOST_PLAY"
            && message
                .track
                .as_ref()
                .is_some_and(|track| track.stable_key == "netease:2")));
}

#[test]
fn only_the_first_matching_initial_acknowledgement_can_release_original_playback() {
    let mut handoff = LanInitialQueueHandoff::default();
    let upload = initial_edit();
    handoff.begin("initial playback", Some(upload.clone()));

    assert!(handoff.take_ready(7).initial.is_none());
    assert!(!handoff.acknowledge(&LanQueueEditResult {
        request_id: "another_edit".into(),
        ..reply(7, None)
    }));
    assert_eq!(handoff.unconfirmed_upload(), Some(&upload));
    assert!(handoff.take_ready(7).initial.is_none());
    assert!(handoff.acknowledge(&reply(1, None)));
    assert!(handoff.acknowledge(&reply(0, Some("STALE"))));
    assert!(handoff.unconfirmed_upload().is_none());
    assert!(handoff.take_ready(0).initial.is_none());

    let ready = handoff.take_ready(1);
    assert_eq!(ready.initial, Some("initial playback"));
    assert!(ready.edit.is_none());
    assert!(handoff.take_ready(1).initial.is_none());
    assert!(!handoff.acknowledge(&reply(1, None)));
}

#[test]
fn rejected_initial_upload_releases_deferred_replacement_at_observed_revision() {
    for (code, confirmed, observed) in [("SOURCE", 0, 0), ("SOURCE", 7, 8), ("STALE", 1, 1)] {
        let mut handoff = LanInitialQueueHandoff::default();
        handoff.begin("old initial playback", Some(initial_edit()));
        assert!(handoff.offer(replacement(2, 15)).is_none());
        assert!(handoff.acknowledge(&reply(confirmed, Some(code))));
        assert!(handoff.take_ready(confirmed - 1).edit.is_none());
        assert!(handoff.offer(replacement(4, 15)).is_none());

        let ready = handoff.take_ready(observed);
        assert_eq!(ready.edit, Some(replacement(4, observed)));
        assert!(ready.initial.is_none());
        assert!(handoff.take_ready(observed + 1).initial.is_none());
        assert!(!handoff.acknowledge(&reply(confirmed, Some(code))));
        assert_eq!(handoff.offer(replacement(2, 15)), Some(replacement(2, 15)));
    }
}

#[test]
fn a_members_earlier_playlist_does_not_erase_the_hosts_latest_selection() {
    let mut room = LanRoomEngine::new("room", "Room", || 0.0, LanPermissions::default());
    assert!(room.join("host", "Host", true, 1.0));
    assert!(room.join("member", "Member", false, 1.0));
    let mut handoff = LanInitialQueueHandoff::default();
    let upload = initial_edit();
    handoff.begin("old initial playback", Some(upload.clone()));
    assert!(handoff.offer(replacement(3, 0)).is_none());
    room.request("member", edit_message(replacement(2, 0)));
    assert_eq!(room.snapshot().queue.unwrap().revision, 1);
    room.request("host", edit_message(upload));
    let result = room
        .take_outbox()
        .into_iter()
        .filter(|(peer, _)| peer == "host")
        .find_map(|(_, message)| message.queue_edit_result)
        .unwrap();
    assert_eq!(result.code.as_deref(), Some("STALE"));
    assert!(handoff.acknowledge(&result));
    assert!(handoff.take_ready(0).edit.is_none());

    assert!(handoff.offer(replacement(4, 0)).is_none());
    let ready = handoff.take_ready(room.snapshot().queue.unwrap().revision);
    assert!(ready.initial.is_none());
    assert_eq!(ready.edit, Some(replacement(4, 1)));
    room.request("host", edit_message(ready.edit.unwrap()));

    let snapshot = room.snapshot();
    assert_eq!(snapshot.playback.track.unwrap().stable_key, "netease:4");
    assert_eq!(snapshot.queue.unwrap().revision, 2);
    assert!(room
        .take_outbox()
        .iter()
        .all(|(_, message)| message.r#type != "LAN_ERROR"));
}

#[test]
fn stale_initial_upload_cannot_restart_the_old_song_without_a_replacement() {
    let mut handoff = LanInitialQueueHandoff::default();
    handoff.begin("old initial playback", Some(initial_edit()));

    assert!(handoff.acknowledge(&reply(1, Some("STALE"))));
    let ready = handoff.take_ready(1);
    assert!(ready.initial.is_none());
    assert!(ready.edit.is_none());
}

#[test]
fn clearing_handoff_discards_initial_playback_and_deferred_replacement() {
    let mut handoff = LanInitialQueueHandoff::default();
    handoff.begin("old initial playback", Some(initial_edit()));
    assert!(handoff.offer(replacement(2, 0)).is_none());
    handoff.clear();

    let ready = handoff.take_ready(1);
    assert!(ready.initial.is_none());
    assert!(ready.edit.is_none());
    assert!(!handoff.acknowledge(&reply(1, Some("STALE"))));
    assert_eq!(handoff.offer(replacement(2, 0)), Some(replacement(2, 0)));
}

#[test]
fn a_stale_ordinary_edit_does_not_open_an_initial_handoff() {
    let mut handoff = LanInitialQueueHandoff::<String>::default();
    assert!(!handoff.acknowledge(&reply(7, Some("STALE"))));
    assert_eq!(handoff.offer(replacement(2, 7)), Some(replacement(2, 7)));
}

#[test]
fn reconnect_reuses_the_original_upload_and_repeats_only_unobserved_playback() {
    let mut room = LanRoomEngine::new("room", "Room", || 0.0, LanPermissions::default());
    let mut handoff = LanInitialQueueHandoff::default();
    let upload = initial_edit();
    handoff.begin("old initial playback", Some(upload.clone()));
    assert!(room.join("host", "Host", true, 1.0));
    assert!(room.initial_queue_result("initial").is_none());
    room.request("host", edit_message(upload.clone()));
    room.leave("host");

    handoff.connection_lost();
    assert_eq!(handoff.unconfirmed_upload(), Some(&upload));
    assert!(room.join("reconnected-host", "Host", true, 1.0));
    let confirmed = room.initial_queue_result("initial").unwrap();
    assert_eq!(confirmed, reply(1, None));
    assert!(handoff.acknowledge(&confirmed));
    assert!(handoff.take_ready(0).initial.is_none());
    assert_eq!(handoff.take_ready(1).initial, Some("old initial playback"));

    handoff.connection_lost();
    assert_eq!(handoff.take_ready(1).initial, Some("old initial playback"));
    handoff.playback_observed();
    handoff.connection_lost();
    assert!(handoff.take_ready(1).initial.is_none());
}

#[test]
fn initial_playback_without_upload_can_start_and_reconnect_immediately() {
    let mut handoff = LanInitialQueueHandoff::default();
    handoff.begin("initial playback", None);
    assert!(handoff.unconfirmed_upload().is_none());
    assert_eq!(handoff.take_ready(0).initial, Some("initial playback"));
    assert!(handoff.take_ready(0).initial.is_none());
    handoff.connection_lost();
    assert_eq!(handoff.take_ready(0).initial, Some("initial playback"));
}

fn replacement_transfer() -> (LanMessage, Vec<LanMessage>) {
    let mut edit = replacement(1, 1);
    edit.tracks = (1..=2000).map(track).collect();
    let message = edit_message(edit);
    let frames = frames(&message).unwrap();
    assert!(frames.len() > 1);
    (message, frames)
}

fn assert_ack(actions: &[LanQueueIngressAction], frame: &LanMessage) {
    let [LanQueueIngressAction::Send(message)] = actions else {
        panic!("expected exactly one acknowledgement");
    };
    let chunk = frame.queue_chunk.as_ref().unwrap();
    let ack = message.queue_ack.as_ref().unwrap();
    assert_eq!(message.r#type, "LAN_QUEUE_ACK");
    assert_eq!(ack.transfer_id, chunk.transfer_id);
    assert_eq!(ack.index, chunk.index);
}

fn assert_error(actions: &[LanQueueIngressAction], code: &str) {
    let [LanQueueIngressAction::Send(message)] = actions else {
        panic!("expected exactly one error");
    };
    assert_eq!(message.r#type, "LAN_ERROR");
    assert_eq!(message.code.as_deref(), Some(code));
    assert!(message.queue_ack.is_none());
}

#[test]
fn malformed_chunks_and_state_uploads_are_rejected_without_acknowledgement() {
    let mut ingress = LanQueueIngress::default();
    for (chunk, error) in [
        (None, "INVALID"),
        (Some(("STATE", 1)), "DENIED"),
        (Some(("EDIT", 65)), "INVALID"),
        (Some(("EDIT", 1)), "INVALID"),
    ] {
        let message = LanMessage {
            queue_chunk: chunk.map(|(kind, count)| LanQueueChunk {
                transfer_id: "x".into(),
                kind: kind.into(),
                index: 0,
                count,
                byte_length: 1,
                data: "eA==".into(),
            }),
            ..LanMessage::new("LAN_QUEUE_CHUNK")
        };
        assert_error(
            &ingress.receive("member", &message, 0.0, true).unwrap(),
            error,
        );
    }
}

#[test]
fn ingress_acks_before_dispatching_a_complete_edit_and_suppresses_duplicates() {
    let mut room = LanRoomEngine::new("room", "Room", || 0.0, LanPermissions::default());
    assert!(room.join("host", "Host", true, 1.0));
    assert!(room.join("member", "Member", false, 1.0));
    assert!(room.join("other", "Other", false, 1.0));
    room.request("host", edit_message(initial_edit()));
    let before = room.snapshot().queue.unwrap();
    let (expected, frames) = replacement_transfer();
    let (last, head) = frames.split_last().unwrap();
    let mut ingress = LanQueueIngress::default();

    for frame in head {
        assert_ack(&ingress.receive("member", frame, 0.0, true).unwrap(), frame);
    }
    assert_ack(&ingress.receive("other", last, 0.0, true).unwrap(), last);
    assert_ack(
        &ingress.receive("member", &head[0], 0.0, true).unwrap(),
        &head[0],
    );
    assert_eq!(room.snapshot().queue.as_ref(), Some(&before));
    let actions = ingress.receive("member", last, 0.0, true).unwrap();
    let ([ack], [LanQueueIngressAction::Dispatch(edit)]) = actions.split_at(1) else {
        panic!("expected acknowledgement followed by a single dispatch");
    };
    assert_ack(std::slice::from_ref(ack), last);
    assert_eq!(edit, &expected);
    assert!(edit.queue_chunk.is_none());
    assert!(edit.queue_ack.is_none());
    room.request("member", edit.clone());
    let after = room.snapshot().queue.unwrap();
    assert_eq!(after.entries.len(), 2000);
    assert_eq!(after.revision, before.revision + 1);
    assert_ack(&ingress.receive("member", last, 0.0, true).unwrap(), last);
}

#[test]
fn room_permissions_are_checked_again_when_the_last_chunk_completes_an_edit() {
    let mut room = LanRoomEngine::new("room", "Room", || 0.0, LanPermissions::default());
    assert!(room.join("host", "Host", true, 1.0));
    assert!(room.join("member", "Member", false, 1.0));
    room.request("host", edit_message(initial_edit()));
    let before = room.snapshot().queue;
    let (_, frames) = replacement_transfer();
    let (last, head) = frames.split_last().unwrap();
    let mut ingress = LanQueueIngress::default();

    for frame in head {
        assert_ack(&ingress.receive("member", frame, 0.0, true).unwrap(), frame);
    }
    assert_eq!(room.snapshot().queue, before);
    room.request(
        "host",
        LanMessage {
            permissions: Some(LanPermissions {
                seek: false,
                ..LanPermissions::default()
            }),
            ..LanMessage::new("LAN_PERMISSIONS")
        },
    );
    let actions = ingress.receive("member", last, 0.0, true).unwrap();
    let ([ack], [LanQueueIngressAction::Dispatch(edit)]) = actions.split_at(1) else {
        panic!("expected acknowledgement followed by a single dispatch");
    };
    assert_ack(std::slice::from_ref(ack), last);
    assert_eq!(edit.r#type, "LAN_QUEUE_EDIT");
    room.request("member", edit.clone());
    assert_eq!(room.snapshot().queue, before);
    assert!(room
        .take_outbox()
        .iter()
        .any(|(peer, message)| peer == "member"
            && message.r#type == "LAN_ERROR"
            && message.code.as_deref() == Some("DENIED")));
}

#[test]
fn only_current_members_can_contribute_chunks() {
    let (_, frames) = replacement_transfer();
    let (first, tail) = frames.split_first().unwrap();
    let mut ingress = LanQueueIngress::default();
    assert!(ingress
        .receive("unknown", first, 0.0, false)
        .unwrap()
        .is_empty());
    assert!(ingress
        .receive("member", first, 0.0, false)
        .unwrap()
        .is_empty());

    for frame in tail {
        assert_ack(&ingress.receive("member", frame, 0.0, true).unwrap(), frame);
    }
    let actions = ingress.receive("member", first, 0.0, true).unwrap();
    assert!(matches!(
        actions.as_slice(),
        [
            LanQueueIngressAction::Send(_),
            LanQueueIngressAction::Dispatch(_),
        ]
    ));
}

#[test]
fn removing_peer_and_clearing_session_discard_incomplete_transactions() {
    let (_, frames) = replacement_transfer();
    let (first, tail) = frames.split_first().unwrap();
    let mut ingress = LanQueueIngress::default();
    assert_ack(&ingress.receive("member", first, 0.0, true).unwrap(), first);
    ingress.remove("member");
    for frame in tail {
        assert_ack(&ingress.receive("member", frame, 0.0, true).unwrap(), frame);
    }

    ingress.clear();
    assert_ack(&ingress.receive("member", first, 0.0, true).unwrap(), first);
}

#[test]
fn tick_expiry_reports_timeout_without_acknowledging_a_late_chunk() {
    let (_, frames) = replacement_transfer();
    let mut ingress = LanQueueIngress::default();
    assert_ack(
        &ingress.receive("member", &frames[0], 0.0, true).unwrap(),
        &frames[0],
    );
    ingress.expire(15_001.0);
    let late = ingress
        .receive("member", frames.last().unwrap(), 15_001.0, true)
        .unwrap();
    assert_error(&late, "QUEUE_TIMEOUT");
}

#[test]
fn ordinary_queue_edits_are_left_for_the_room_engine() {
    let mut ingress = LanQueueIngress::default();
    let message = LanMessage {
        queue_edit: Some(LanQueueEdit {
            repeat_mode: Some(2),
            ..LanQueueEdit::new("MODE")
        }),
        ..LanMessage::new("LAN_QUEUE_EDIT")
    };
    assert!(ingress.receive("member", &message, 0.0, true).is_none());
}

#[test]
fn pending_local_requests_override_a_previous_room_state_or_scheduled_playback() {
    let mut state = LanSessionState {
        room: Some(LanRoom::default()),
        pending_playback: Some(true),
        ..LanSessionState::default()
    };
    assert_eq!(play_pause_intent(&state, false), "PAUSE");
    state.room.as_mut().unwrap().playback.playing = true;
    state.pending_playback = Some(false);
    assert_eq!(play_pause_intent(&state, false), "PLAY_PAUSE");
    assert_eq!(play_pause_intent(&state, true), "PLAY_PAUSE");
}

#[test]
fn scheduled_or_prepared_playback_can_be_paused_unless_resume_or_retry_is_needed() {
    let mut state = LanSessionState {
        room: Some(LanRoom {
            playback: LanPlayback {
                play_after_preparation: true,
                ..LanPlayback::default()
            },
            ..LanRoom::default()
        }),
        ..LanSessionState::default()
    };
    assert_eq!(play_pause_intent(&state, false), "PAUSE");
    state.room = None;
    assert_eq!(play_pause_intent(&state, true), "PAUSE");
    state.audio_suspended = true;
    assert_eq!(play_pause_intent(&state, true), "PLAY_PAUSE");
    state.audio_suspended = false;
    state.error = Some("AUDIO_NOT_SEEKABLE".into());
    assert_eq!(play_pause_intent(&state, true), "PLAY_PAUSE");
    state.error = Some("NETWORK".into());
    assert_eq!(play_pause_intent(&state, true), "PAUSE");
}

#[test]
fn a_silent_device_resumes_alone_only_while_the_room_plays() {
    let mut state = LanSessionState {
        room: Some(LanRoom::default()),
        audio_suspended: true,
        ..LanSessionState::default()
    };
    assert!(!resumes_only_this_device(&state));
    state.room.as_mut().unwrap().playback.play_after_preparation = true;
    assert!(resumes_only_this_device(&state));
    state.room.as_mut().unwrap().playback = LanPlayback {
        playing: true,
        ..LanPlayback::default()
    };
    assert!(resumes_only_this_device(&state));
    state.audio_suspended = false;
    assert!(!resumes_only_this_device(&state));
}

#[test]
fn playback_retry_errors_match_android() {
    for error in [
        "SOURCE",
        "AUDIO_SUSPENDED",
        "AUDIO_DURATION",
        "AUDIO_CONTENT",
        "LOAD_TIMEOUT",
        "MEMORY_LIMIT",
        "FULL_AUDIO_REQUIRED",
        "AUDIO_FORMAT",
        "SOURCE_CHANGED",
        "LOCAL_READ",
        "LOCAL_STORAGE",
        "LOCAL_TRANSFER",
        "AUDIO_NOT_SEEKABLE",
    ] {
        assert!(can_retry_playback(Some(error)), "{error}");
    }
    for error in [
        None,
        Some("NETWORK"),
        Some("OUTPUT"),
        Some("source"),
        Some(""),
    ] {
        assert!(!can_retry_playback(error), "{error:?}");
    }
}

#[test]
fn session_state_uses_android_defaults_and_camel_case_json() {
    let idle = serde_json::from_value::<LanSessionState>(json!({})).unwrap();
    assert_eq!(idle, LanSessionState::default());
    assert_eq!(idle.phase, "IDLE");
    assert!(!idle.active());
    assert_eq!(play_pause_intent(&idle, false), "PLAY_PAUSE");

    let active = LanSessionState {
        phase: "CONNECTED".into(),
        self_id: Some("member".into()),
        rtt_ms: 42.5,
        nudge_ms: -10,
        received_bytes: 3,
        total_bytes: 9,
        pending_playback: Some(false),
        ..idle
    };
    assert!(active.active());
    let serialized = serde_json::to_value(&active).unwrap();
    assert_eq!(serialized["selfId"], "member");
    assert_eq!(serialized["rttMs"], 42.5);
    assert_eq!(serialized["nudgeMs"], -10);
    assert_eq!(serialized["receivedBytes"], 3);
    assert_eq!(serialized["totalBytes"], 9);
    assert_eq!(serialized["pendingPlayback"], false);
    assert!(serialized.get("active").is_none());
    assert_eq!(
        serde_json::from_value::<LanSessionState>(serialized).unwrap(),
        active
    );
}

#[test]
fn the_host_says_whether_the_finished_song_was_the_last_of_the_queue() {
    let mut playing = queue(1, "a");
    playing.entries.push(LanQueueEntry {
        id: "b".into(),
        track: track(1),
    });
    let finish = |queue: Option<&LanQueueState>| {
        serde_json::to_value(track_finished("netease:1".into(), "m".into(), 4, queue)).unwrap()
    };
    let mut expected = json!({"type":"LAN_TRACK_FINISHED","audioSource":"netease:1",
        "mediaId":"m","revision":4});
    assert_eq!(finish(None), expected);
    // 与手机一致：只看位置，循环方式不影响
    for repeat_mode in 0..=2 {
        playing.repeat_mode = repeat_mode;
        for (current, last) in [("a", false), ("b", true)] {
            playing.current_id = Some(current.into());
            expected["lastInPlaylist"] = json!(last);
            assert_eq!(finish(Some(&playing)), expected);
        }
    }
}

#[test]
fn an_end_notice_counts_only_for_the_song_the_room_plays() {
    let room = LanRoom {
        playback: LanPlayback {
            track: Some(track(1)),
            revision: 4,
            ..LanPlayback::default()
        },
        ..LanRoom::default()
    };
    let read = |notice: serde_json::Value| {
        let notice = serde_json::from_value(notice).unwrap();
        finished_last_in_playlist(Some(&room), &notice)
    };
    let notice = json!({"type":"LAN_TRACK_BOUNDARY","audioSource":"netease:1","mediaId":"m",
        "revision":4,"lastInPlaylist":true});
    assert_eq!(read(notice.clone()), Some(true));
    for (field, value, expected) in [
        ("lastInPlaylist", json!(false), Some(false)),
        ("lastInPlaylist", json!(null), None),
        ("revision", json!(3), None),
        ("revision", json!(null), None),
        ("audioSource", json!("netease:2"), None),
        ("audioSource", json!(null), None),
    ] {
        let mut changed = notice.clone();
        changed[field] = value;
        assert_eq!(read(changed), expected, "{field}");
    }
    let notice = serde_json::from_value(notice).unwrap();
    assert_eq!(finished_last_in_playlist(None, &notice), None);
}
