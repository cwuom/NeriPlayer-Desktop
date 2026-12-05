use std::collections::HashSet;

use neri_lanltw::codec::{decode, encode};
use neri_lanltw::engine::LanRoomEngine;
use neri_lanltw::model::{LanMessage, LanPermissions, LanPlayback, LanRoom, LanStreamResource};
use serde_json::Value;

use super::{
    entry_ids, insert, move_entry, replace, track, tracks, LanQueueEdit, LanQueueState, LanTrack,
};

const HOST: &str = "host";
const MEMBER: &str = "member";

struct Fixture {
    room: LanRoomEngine<fn() -> f64>,
    sent: Vec<(String, LanMessage)>,
}

impl Fixture {
    fn new() -> Self {
        Self::with_members(|| 1000.0, true)
    }

    fn with_members(clock: fn() -> f64, member: bool) -> Self {
        let mut room = LanRoomEngine::new("room", "Room", clock, LanPermissions::default());
        assert!(room.join(HOST, "Host", true, 1.0));
        if member {
            assert!(room.join(MEMBER, "Member", false, 1.0));
        }
        room.take_outbox();
        Self {
            room,
            sent: Vec::new(),
        }
    }

    fn request(&mut self, peer: &str, message: LanMessage) {
        self.room.request(peer, message);
        self.sent.extend(self.room.take_outbox());
    }

    fn raw(&mut self, peer: &str, edit: &str) {
        let message = decode(&format!(
            r#"{{"type":"LAN_QUEUE_EDIT","queueEdit":{edit}}}"#
        ))
        .unwrap();
        self.request(peer, message);
    }

    fn edit(&mut self, peer: &str, version: i64, mut edit: LanQueueEdit) {
        edit.base_revision = version;
        self.request(peer, decode(&encode(&edit_message(edit)).unwrap()).unwrap());
    }

    fn edit_latest(&mut self, peer: &str, edit: LanQueueEdit) {
        self.edit(peer, self.version(), edit);
    }

    fn initial(&mut self, ids: &[i32], index: i32) {
        self.edit(
            HOST,
            0,
            LanQueueEdit {
                tracks: tracks(ids),
                current_index: Some(index),
                ..LanQueueEdit::new("INITIAL")
            },
        );
        assert!(!self.has_message("LAN_ERROR"));
    }

    fn snapshot(&self) -> LanRoom {
        self.room.snapshot()
    }

    fn queue(&self) -> LanQueueState {
        self.snapshot().queue.unwrap()
    }

    fn wire_queue(&self) -> Value {
        let wrapper = LanMessage {
            room: Some(self.snapshot()),
            ..LanMessage::new("STATE")
        };
        let encoded: Value = serde_json::from_str(&encode(&wrapper).unwrap()).unwrap();
        let queue = &encoded["room"]["queue"];
        assert!(queue.is_object());
        queue.clone()
    }

    fn playback(&self) -> LanPlayback {
        self.snapshot().playback
    }

    fn ids(&self) -> Vec<String> {
        entry_ids(&self.queue().entries)
    }

    fn keys(&self) -> Vec<String> {
        self.queue()
            .entries
            .into_iter()
            .map(|entry| entry.track.stable_key)
            .collect()
    }

    fn version(&self) -> i64 {
        self.queue().revision
    }

    fn current_id(&self) -> String {
        self.queue().current_id.unwrap()
    }

    fn has_message(&self, kind: &str) -> bool {
        self.sent.iter().any(|(_, message)| message.r#type == kind)
    }

    fn error(&self, peer: &str, code: &str) -> bool {
        self.sent
            .iter()
            .any(|(id, message)| id == peer && message.code.as_deref() == Some(code))
    }

    fn only_message(&self, kind: &str) -> (&str, &LanMessage) {
        let mut messages = self
            .sent
            .iter()
            .filter(|(_, message)| message.r#type == kind);
        let (peer, message) = messages.next().unwrap();
        assert!(messages.next().is_none());
        (peer, message)
    }
}

fn edit_message(edit: LanQueueEdit) -> LanMessage {
    LanMessage {
        queue_edit: Some(edit),
        ..LanMessage::new("LAN_QUEUE_EDIT")
    }
}

fn id_edit(kind: &str, ids: Vec<String>) -> LanQueueEdit {
    LanQueueEdit {
        ids,
        ..LanQueueEdit::new(kind)
    }
}

fn select(id: &str) -> LanQueueEdit {
    LanQueueEdit {
        target_id: Some(id.into()),
        ..LanQueueEdit::new("SELECT")
    }
}

fn shuffle(enabled: bool) -> LanQueueEdit {
    LanQueueEdit {
        shuffle_enabled: Some(enabled),
        ..LanQueueEdit::new("MODE")
    }
}

fn seek_denied() -> LanMessage {
    LanMessage {
        permissions: Some(LanPermissions {
            seek: false,
            ..LanPermissions::default()
        }),
        ..LanMessage::new("LAN_PERMISSIONS")
    }
}

fn request_id(id: &str, edit: LanQueueEdit) -> LanQueueEdit {
    LanQueueEdit {
        request_id: Some(id.into()),
        ..edit
    }
}

fn play(intent: &str, track: LanTrack) -> LanMessage {
    LanMessage {
        intent: Some(intent.into()),
        track: Some(track),
        ..LanMessage::new("PLAY")
    }
}

fn confirmed_play(intent: &str, id: i32, queue: &LanQueueState) -> LanMessage {
    LanMessage {
        queue_revision: Some(queue.revision),
        queue_current_id: queue.current_id.clone(),
        ..play(intent, track(id))
    }
}

fn ack(fixture: &Fixture) -> (&str, Value) {
    let (peer, message) = fixture.only_message("LAN_QUEUE_EDIT_RESULT");
    let encoded: Value = serde_json::from_str(&encode(message).unwrap()).unwrap();
    (peer, encoded["queueEditResult"].clone())
}

#[test]
fn initial_queue_is_shared_with_stable_distinct_ids_for_duplicate_songs() {
    let mut f = Fixture::new();
    f.initial(&[1, 1, 2], 1);
    let queue = f.wire_queue();
    let ids = f.ids();
    assert_eq!(f.keys(), ["netease:1", "netease:1", "netease:2"]);
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), 3);
    assert_eq!(queue["currentId"], ids[1]);
    assert!(ids.iter().all(|id| id.len() <= 13));
    assert!(f.has_message("LAN_QUEUE_STATE"));
}

#[test]
fn member_move_and_old_removal_keep_already_committed_concurrent_insert() {
    let mut f = Fixture::new();
    f.initial(&[1, 2, 3], 0);
    let original = f.ids();
    let version = f.version();
    f.edit(MEMBER, version, insert(&[4], "end"));
    f.edit(
        MEMBER,
        version,
        move_entry(&original[2], Some(&original[0]), "before"),
    );
    f.edit(
        MEMBER,
        version,
        id_edit("REMOVE", vec![original[1].clone()]),
    );
    assert_eq!(f.keys(), ["netease:3", "netease:1", "netease:4"]);
    assert_eq!(f.current_id(), original[0]);
}

#[test]
fn moving_duplicate_entry_does_not_select_the_other_occurrence() {
    let mut f = Fixture::new();
    f.initial(&[1, 1, 2], 1);
    let before = f.ids();
    f.edit_latest(MEMBER, move_entry(&before[1], None, "end"));
    assert_eq!(
        f.ids(),
        [before[0].clone(), before[2].clone(), before[1].clone()]
    );
    assert_eq!(f.current_id(), before[1]);
}

#[test]
fn explicit_boundary_moves_ignore_an_anchor_that_is_the_moving_entry_itself() {
    let mut f = Fixture::new();
    f.initial(&[1, 2, 3], 1);
    let original = f.ids();
    let selected = f.current_id();
    let audio = f.playback();
    f.edit_latest(
        MEMBER,
        move_entry(&original[2], Some(&original[2]), "prepend"),
    );
    assert_eq!(
        f.ids(),
        [
            original[2].clone(),
            original[0].clone(),
            original[1].clone()
        ]
    );
    f.edit_latest(HOST, move_entry(&original[2], Some(&original[2]), "end"));
    assert_eq!(f.ids(), original);
    assert_eq!(f.current_id(), selected);
    assert_eq!(f.playback(), audio);
}

#[test]
fn simultaneous_moves_to_the_front_apply_in_server_order_without_following_the_old_first_entry() {
    let mut f = Fixture::new();
    f.initial(&[1, 2, 3, 4], 1);
    let original = f.ids();
    let version = f.version();
    let selected = f.current_id();
    let audio = f.playback();
    f.edit(HOST, version, move_entry(&original[0], None, "end"));
    f.edit(
        MEMBER,
        version,
        move_entry(&original[3], Some(&original[0]), "prepend"),
    );
    assert_eq!(
        f.ids(),
        [
            original[3].clone(),
            original[1].clone(),
            original[2].clone(),
            original[0].clone()
        ]
    );
    f.edit(HOST, version, move_entry(&original[2], None, "prepend"));
    assert_eq!(
        f.ids(),
        [
            original[2].clone(),
            original[3].clone(),
            original[1].clone(),
            original[0].clone()
        ]
    );
    assert_eq!(f.current_id(), selected);
    assert_eq!(f.playback(), audio);
    assert!(!f.has_message("LAN_ERROR"));
}

#[test]
fn moving_to_the_front_survives_removal_of_the_old_first_entry() {
    let mut f = Fixture::new();
    f.initial(&[1, 2, 3], 1);
    let original = f.ids();
    let version = f.version();
    f.edit(HOST, version, id_edit("REMOVE", vec![original[0].clone()]));
    f.edit(
        MEMBER,
        version,
        move_entry(&original[2], Some(&original[0]), "prepend"),
    );
    assert_eq!(f.ids(), [original[2].clone(), original[1].clone()]);
    assert_eq!(f.current_id(), original[1]);
    assert!(!f.has_message("LAN_ERROR"));
}

#[test]
fn a_successful_move_acknowledges_only_its_requester_and_the_committed_queue_revision() {
    let mut f = Fixture::new();
    f.initial(&[1, 2, 3], 0);
    let version = f.version();
    let target = f.ids().pop().unwrap();
    f.sent.clear();
    f.edit(
        MEMBER,
        version,
        request_id("member_move_1", move_entry(&target, None, "prepend")),
    );
    let (peer, result) = ack(&f);
    assert_eq!(peer, MEMBER);
    assert_eq!(result["requestId"], "member_move_1");
    assert_eq!(result["revision"], version + 1);
    assert!(result.get("code").is_none());
    assert_eq!(f.ids()[0], target);
}

#[test]
fn a_rejected_concurrent_replacement_acknowledges_the_latest_revision_and_keeps_the_queue() {
    let mut f = Fixture::new();
    f.initial(&[1, 2], 0);
    let outdated = f.version();
    f.edit(HOST, outdated, insert(&[3], "end"));
    let confirmed = f.wire_queue();
    f.sent.clear();
    f.edit(
        MEMBER,
        outdated,
        request_id("member_replace_2", replace(&[4], 0)),
    );
    let (peer, result) = ack(&f);
    assert_eq!(peer, MEMBER);
    assert_eq!(result["requestId"], "member_replace_2");
    assert_eq!(result["revision"], f.version());
    assert_eq!(result["code"], "STALE");
    assert_eq!(f.wire_queue(), confirmed);
    assert!(f.error(MEMBER, "STALE"));
    assert!(f
        .sent
        .iter()
        .any(|(peer, message)| peer == MEMBER && message.r#type == "LAN_QUEUE_STATE"));
}

#[test]
fn a_denied_move_acknowledges_failure_without_changing_the_queue_or_playback() {
    let mut f = Fixture::new();
    f.initial(&[1, 2], 0);
    f.request(HOST, seek_denied());
    let confirmed = f.wire_queue();
    let audio = f.playback();
    f.sent.clear();
    let target = f.ids().pop().unwrap();
    f.edit_latest(
        MEMBER,
        request_id("member_move_3", move_entry(&target, None, "prepend")),
    );
    let (_, result) = ack(&f);
    assert_eq!(result["requestId"], "member_move_3");
    assert_eq!(result["revision"], f.version());
    assert_eq!(result["code"], "DENIED");
    assert_eq!(f.wire_queue(), confirmed);
    assert_eq!(f.playback(), audio);
}

#[test]
fn stale_reorder_cannot_overwrite_an_acknowledged_insertion() {
    let mut f = Fixture::new();
    f.initial(&[1, 2], 0);
    let mut before = f.ids();
    let version = f.version();
    f.edit(MEMBER, version, insert(&[3], "end"));
    let committed = f.wire_queue();
    before.reverse();
    f.edit(MEMBER, version, id_edit("REORDER", before));
    assert_eq!(f.wire_queue(), committed);
    assert!(f.error(MEMBER, "STALE"));
}

#[test]
fn revoked_progress_blocks_every_queue_mutation_without_changing_audio() {
    let mut f = Fixture::new();
    f.initial(&[1, 2], 0);
    f.request(HOST, seek_denied());
    let before = f.wire_queue();
    let audio = f.playback();
    let ids = f.ids();
    for kind in [
        "SELECT",
        "INSERT",
        "REMOVE",
        "MOVE",
        "REORDER",
        "REPLACE",
        "REPLACE_CURRENT",
        "MODE",
    ] {
        f.sent.clear();
        f.edit_latest(
            MEMBER,
            LanQueueEdit {
                target_id: Some(ids[0].clone()),
                ids: ids.clone(),
                tracks: tracks(&[3]),
                placement: Some("end".into()),
                ..LanQueueEdit::new(kind)
            },
        );
        assert_eq!(f.wire_queue(), before, "{kind}");
        assert_eq!(f.playback(), audio, "{kind}");
        assert!(f.error(MEMBER, "DENIED"), "{kind}");
    }
}

#[test]
fn queue_only_mutations_and_modes_leave_the_playback_revision_untouched() {
    let mut f = Fixture::new();
    f.initial(&[1, 2, 3], 0);
    let audio = f.playback();
    f.sent.clear();
    let last = f.ids().pop().unwrap();
    f.edit_latest(MEMBER, move_entry(&last, None, "end"));
    f.edit_latest(MEMBER, insert(&[4], "end"));
    f.edit_latest(MEMBER, id_edit("REMOVE", vec![f.ids()[1].clone()]));
    f.edit_latest(
        MEMBER,
        LanQueueEdit {
            repeat_mode: Some(2),
            ..LanQueueEdit::new("MODE")
        },
    );
    assert_eq!(f.playback(), audio);
    assert_eq!(f.wire_queue()["repeatMode"], 2);
    for kind in ["LAN_HOLD", "LAN_HOST_PLAY", "SCHEDULED_ACTION"] {
        assert!(!f.has_message(kind));
    }
}

#[test]
fn member_cannot_introduce_private_local_or_server_sources_but_can_select_existing_ones() {
    let mut f = Fixture::new();
    f.initial(&[1, 2], 0);
    let before = f.wire_queue();
    let local = r#"{"stableKey":"local:private","channelId":"local","audioId":"private","name":"Local","artist":"Artist"}"#;
    f.raw(
        MEMBER,
        &format!(
            r#"{{"type":"INSERT","baseRevision":{},"tracks":[{local}],"placement":"end"}}"#,
            f.version()
        ),
    );
    assert_eq!(f.wire_queue(), before);
    assert!(f.error(MEMBER, "SOURCE"));
}

#[test]
fn clearing_the_queue_clears_the_shared_playback_and_cancels_pending_preparation() {
    let mut f = Fixture::new();
    f.initial(&[1, 2], 0);
    f.edit_latest(HOST, select(&f.ids()[0]));
    assert!(f.playback().preparing);
    f.edit_latest(MEMBER, id_edit("REMOVE", f.ids()));
    assert!(f.ids().is_empty());
    let playback = f.playback();
    assert!(playback.track.is_none());
    assert!(!playback.preparing);
    assert!(!playback.playing);
}

#[test]
fn initial_queue_does_not_restart_audio_and_paused_removal_keeps_the_room_paused() {
    let mut f = Fixture::new();
    f.initial(&[1, 2, 3], 1);
    assert!(!f.has_message("LAN_HOST_PLAY"));
    assert!(!f.has_message("LAN_HOLD"));
    f.request(
        HOST,
        LanMessage {
            track_time_seconds: Some(42.0),
            ..play("START_PAUSED", f.queue().entries[1].track.clone())
        },
    );
    assert_eq!(f.playback().position_seconds, 42.0);
    assert!(!f.playback().play_after_preparation);
    f.edit_latest(MEMBER, id_edit("REMOVE", vec![f.ids()[1].clone()]));
    assert_eq!(f.playback().track.unwrap().stable_key, "netease:3");
    assert!(!f.playback().play_after_preparation);
}

#[test]
fn rapid_steps_advance_from_the_latest_selection_while_source_is_still_preparing() {
    let mut f = Fixture::new();
    f.initial(&[1, 2, 3], 0);
    let version = f.version();
    let edit = LanQueueEdit {
        placement: Some("next".into()),
        ..LanQueueEdit::new("STEP")
    };
    f.edit(MEMBER, version, edit.clone());
    f.edit(MEMBER, version, edit.clone());
    assert_eq!(f.ids().pop().unwrap(), f.current_id());
    assert_eq!(f.playback().track.unwrap().stable_key, "netease:3");
    f.edit(MEMBER, version, edit);
    assert!(!f.playback().preparing);
    assert!(!f.playback().playing);
}

#[test]
fn automatic_advance_chooses_the_next_duplicate_entry_rather_than_the_first_stable_key() {
    let mut f = Fixture::new();
    f.initial(&[1, 1, 2], 0);
    f.edit_latest(HOST, select(&f.ids()[0]));
    let generation = f.playback().revision;
    let media_id = "12345678-1234-1234-1234-123456789abc";
    f.request(
        HOST,
        LanMessage {
            load_generation: Some(generation),
            stream_resource: Some(LanStreamResource {
                media_id: media_id.into(),
                mime_type: "audio/mpeg".into(),
                ..LanStreamResource::default()
            }),
            ..LanMessage::new("LAN_STREAM_PUBLISHED")
        },
    );
    for peer in [HOST, MEMBER] {
        f.request(
            peer,
            LanMessage {
                load_generation: Some(generation),
                media_id: Some(media_id.into()),
                ..LanMessage::new("AUDIO_SOURCE_READY")
            },
        );
    }
    for peer in [HOST, MEMBER] {
        f.request(
            peer,
            LanMessage {
                revision: Some(generation),
                load_generation: Some(generation),
                media_id: Some(media_id.into()),
                ..LanMessage::new("LAN_OUTPUT_READY")
            },
        );
    }
    assert!(f.playback().playing);
    f.request(
        HOST,
        LanMessage {
            revision: Some(generation),
            media_id: Some(media_id.into()),
            audio_source: Some("netease:1".into()),
            track: Some(f.queue().entries[0].track.clone()),
            ..LanMessage::new("LAN_TRACK_FINISHED")
        },
    );
    assert_eq!(f.ids()[1], f.current_id());
}

#[test]
fn shared_queue_retains_only_approved_public_artwork_and_removes_source_credentials() {
    let mut f = Fixture::new();
    let public_cover = "https://p1.music.126.net/cover/test.jpg?param=300y300";
    let track = LanTrack {
        name: "Song".into(),
        duration_ms: 0,
        cover_url: Some(public_cover.into()),
        stream_url: Some("https://private.example/audio?token=secret".into()),
        media_uri: Some("/private/music/song".into()),
        ..track(1)
    };
    f.request(
        HOST,
        edit_message(LanQueueEdit {
            tracks: vec![track.clone()],
            current_index: Some(0),
            ..LanQueueEdit::new("INITIAL")
        }),
    );
    let entry = f.queue().entries.pop().unwrap();
    assert_eq!(entry.track.cover_url.as_deref(), Some(public_cover));
    assert!(entry.track.media_uri.is_none());
    assert!(entry.track.stream_url.is_none());
    assert!(entry.track.stream_urls.is_empty());
    f.request(
        MEMBER,
        edit_message(LanQueueEdit {
            base_revision: f.version(),
            tracks: vec![LanTrack {
                cover_url: Some("file:///private/cover.jpg".into()),
                ..track
            }],
            placement: Some("end".into()),
            ..LanQueueEdit::new("INSERT")
        }),
    );
    let entries = f.queue().entries;
    assert_eq!(entries.len(), 1);
    assert!(entries[0].track.cover_url.is_none());
}

#[test]
fn oversized_replacement_leaves_the_previously_confirmed_queue_unchanged() {
    let mut f = Fixture::new();
    f.initial(&[1, 2], 0);
    let before = f.wire_queue();
    let large = (1..=2000)
        .map(|id| LanTrack {
            name: "中".repeat(512),
            artist: "文".repeat(512),
            duration_ms: 0,
            ..track(id)
        })
        .collect();
    f.request(
        HOST,
        edit_message(LanQueueEdit {
            base_revision: f.version(),
            tracks: large,
            current_index: Some(0),
            ..LanQueueEdit::new("REPLACE")
        }),
    );
    assert_eq!(f.wire_queue(), before);
    assert!(f.error(HOST, "QUEUE_LIMIT"));
}

#[test]
fn replacing_a_playlist_with_shuffle_enabled_starts_at_the_selection_and_can_restore_the_new_order()
{
    let mut f = Fixture::new();
    f.initial(&[1, 2, 3], 0);
    f.edit_latest(MEMBER, shuffle(true));
    f.edit_latest(MEMBER, replace(&[4, 5, 6], 2));
    let shuffled = f.queue();
    assert!(shuffled.shuffle_enabled);
    assert_eq!(shuffled.entries[0].track.stable_key, "netease:6");
    assert_eq!(shuffled.current_id.as_ref(), Some(&shuffled.entries[0].id));
    let mut keys = f.keys();
    keys.sort();
    assert_eq!(keys, ["netease:4", "netease:5", "netease:6"]);
    f.edit_latest(MEMBER, shuffle(false));
    assert_eq!(f.keys(), ["netease:4", "netease:5", "netease:6"]);
    assert_eq!(f.ids().pop().unwrap(), f.current_id());
}

#[test]
fn adding_the_current_song_to_play_next_keeps_its_slot_and_does_not_touch_audio() {
    let mut f = Fixture::new();
    f.initial(&[1, 2, 3], 0);
    let before = f.ids();
    let audio = f.playback();
    f.edit_latest(MEMBER, insert(&[1], "next"));
    assert_eq!(f.ids(), before);
    assert_eq!(f.current_id(), before[0]);
    assert_eq!(f.playback(), audio);
}

#[test]
fn adding_to_play_next_after_clearing_the_room_starts_a_new_queue() {
    let mut f = Fixture::new();
    f.initial(&[1], 0);
    f.edit_latest(MEMBER, id_edit("REMOVE", f.ids()));
    f.edit_latest(MEMBER, insert(&[2], "next"));
    assert_eq!(f.keys(), ["netease:2"]);
    let audio = f.playback();
    assert_eq!(audio.track.unwrap().stable_key, "netease:2");
    assert!(audio.preparing);
    assert!(audio.play_after_preparation);
}

#[test]
fn legacy_track_selection_keeps_the_current_occurrence_and_only_the_host_may_append_unknown_songs()
{
    let mut f = Fixture::with_members(|| 0.0, true);
    f.initial(&[1, 2, 2], 2);
    let duplicate = f.current_id();
    f.request(HOST, play("NEXT", track(2)));
    assert_eq!(f.current_id(), duplicate);
    f.request(HOST, play("NEXT", track(1)));
    assert_eq!(f.current_id(), f.ids()[0]);
    f.request(HOST, play("NEXT", track(4)));
    assert_eq!(f.playback().track.unwrap().stable_key, "netease:4");
    let before = f.queue();
    f.request(MEMBER, play("NEXT", track(5)));
    assert_eq!(f.queue(), before);
    assert_eq!(f.sent.last().unwrap().1.code.as_deref(), Some("SOURCE"));
    f.request(MEMBER, play("NEXT", track(1)));
    assert_eq!(f.current_id(), f.ids()[0]);
}

#[test]
fn missing_queue_edit_cannot_change_the_room() {
    let mut f = Fixture::with_members(|| 0.0, false);
    f.request(HOST, LanMessage::new("LAN_QUEUE_EDIT"));
    assert_eq!(f.sent.last().unwrap().1.code.as_deref(), Some("INVALID"));
    assert!(f.snapshot().queue.is_none());
}

#[test]
fn next_does_not_append_when_the_new_snapshot_would_exceed_the_byte_limit() {
    let mut f = Fixture::with_members(|| 0.0, false);
    let long = LanTrack {
        name: "中".repeat(512),
        artist: "文".repeat(512),
        ..track(1)
    };
    f.request(
        HOST,
        edit_message(LanQueueEdit {
            tracks: vec![long.clone(); 656],
            ..LanQueueEdit::new("INITIAL")
        }),
    );
    let before = f.snapshot();
    assert_eq!(before.queue.as_ref().unwrap().entries.len(), 656);
    f.sent.clear();
    let next = LanTrack {
        stable_key: "netease:2".into(),
        audio_id: "2".into(),
        ..long
    };
    f.request(HOST, play("NEXT", next));
    assert_eq!(f.snapshot(), before);
    let kinds: Vec<_> = f
        .sent
        .iter()
        .map(|(_, message)| message.r#type.as_str())
        .collect();
    assert_eq!(kinds, ["LAN_ERROR"]);
}

fn initial_upload(fixture: &mut Fixture, ids: &[i32]) -> LanQueueState {
    fixture.request(
        HOST,
        edit_message(LanQueueEdit {
            tracks: tracks(ids),
            request_id: Some("initial".into()),
            ..LanQueueEdit::new("INITIAL")
        }),
    );
    fixture.queue()
}

#[test]
fn delayed_initial_start_cannot_restore_an_occurrence_removed_after_upload() {
    let mut f = Fixture::with_members(|| 0.0, false);
    let committed = initial_upload(&mut f, &[1]);
    f.edit_latest(HOST, id_edit("REMOVE", f.ids()));
    let cleared = f.snapshot();
    assert!(cleared.queue.as_ref().unwrap().entries.is_empty());
    f.sent.clear();
    f.request(HOST, confirmed_play("START_PAUSED", 1, &committed));
    assert_eq!(f.snapshot(), cleared);
    assert_eq!(f.sent.len(), 1);
    assert_eq!(f.sent[0].1.code.as_deref(), Some("STALE"));
}

#[test]
fn delayed_initial_start_still_uses_a_same_occurrence_moved_after_upload() {
    let mut f = Fixture::with_members(|| 0.0, false);
    let committed = initial_upload(&mut f, &[1, 2]);
    let mut ids = f.ids();
    ids.reverse();
    f.edit_latest(HOST, id_edit("REORDER", ids));
    let reordered = f.queue();
    f.sent.clear();
    f.request(
        HOST,
        LanMessage {
            track_time_seconds: Some(25.0),
            ..confirmed_play("START_PAUSED", 1, &committed)
        },
    );
    assert_eq!(f.queue(), reordered);
    assert_eq!(
        f.only_message("LAN_HOST_PLAY")
            .1
            .track
            .as_ref()
            .unwrap()
            .stable_key,
        "netease:1"
    );
    let audio = f.playback();
    assert_eq!(audio.position_seconds, 25.0);
    assert!(audio.preparing);
    assert!(!audio.play_after_preparation);
}

#[test]
fn initial_start_rejects_future_queue_revisions_other_occurrences_and_other_songs() {
    let mut f = Fixture::with_members(|| 0.0, false);
    let queue = initial_upload(&mut f, &[1, 1, 2]);
    let before = f.snapshot();
    let start = confirmed_play("START", 1, &queue);
    for invalid in [
        LanMessage {
            queue_revision: Some(queue.revision + 1),
            ..start.clone()
        },
        LanMessage {
            queue_current_id: Some(queue.entries[1].id.clone()),
            ..start.clone()
        },
        LanMessage {
            track: Some(track(2)),
            ..start.clone()
        },
        LanMessage {
            track: None,
            ..start
        },
    ] {
        f.sent.clear();
        f.request(HOST, invalid);
        assert_eq!(f.snapshot(), before);
        assert_eq!(f.sent.len(), 1);
        assert_eq!(f.sent[0].1.code.as_deref(), Some("STALE"));
    }
}

#[test]
fn an_initial_start_without_a_queue_cannot_claim_a_confirmed_queue_revision_or_occurrence() {
    let mut f = Fixture::with_members(|| 0.0, false);
    let start = LanMessage {
        queue_revision: Some(0),
        ..play("START_PAUSED", track(1))
    };
    for invalid in [
        LanMessage {
            queue_revision: Some(1),
            ..start.clone()
        },
        LanMessage {
            queue_current_id: Some("1".into()),
            ..start.clone()
        },
    ] {
        f.sent.clear();
        f.request(HOST, invalid);
        assert!(f.playback().track.is_none());
        assert_eq!(f.sent.len(), 1);
        assert_eq!(f.sent[0].1.code.as_deref(), Some("STALE"));
    }
    f.sent.clear();
    f.request(HOST, start);
    assert!(f.snapshot().queue.is_none());
    assert_eq!(
        f.only_message("LAN_HOST_PLAY")
            .1
            .track
            .as_ref()
            .unwrap()
            .stable_key,
        "netease:1"
    );
}
