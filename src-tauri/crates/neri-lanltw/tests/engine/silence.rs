use std::collections::VecDeque;

use neri_lanltw::model::{
    LanMessage, LanPermissions, LanPlayback, LanRoomEvent, LanStreamResource, LanTrack,
};
use neri_lanltw::policy::{LAN_AUDIO_NOT_SEEKABLE, LAN_SYNC_CLOCK};

use super::{play_message, track, Fixture, MEDIA_ID};

/// 按正式客户端的规矩回话：装载总会应答，静音时拒绝预热和起播
#[derive(Default)]
struct Phone {
    id: &'static str,
    silent: bool,
    load_failure: Option<&'static str>,
    playing: Option<i64>,
    shown: Option<LanMessage>,
    errors: Vec<Option<String>>,
}

impl Phone {
    fn answer(&mut self, message: &LanMessage) -> Option<LanMessage> {
        let load = message
            .event
            .as_ref()
            .filter(|event| event.r#type == "LOAD_AUDIO_SOURCE");
        if let Some(load) = load {
            return Some(self.answer_load(load));
        }
        if message.r#type != "LAN_ARM_PLAYBACK" {
            self.follow(message);
            return None;
        }
        let stream = message.stream_resource.as_ref();
        Some(if self.silent {
            LanMessage {
                code: Some("AUDIO_SUSPENDED".into()),
                ..report("LAN_LOAD_FAILED", message.revision, stream)
            }
        } else {
            report("LAN_OUTPUT_READY", message.revision, stream)
        })
    }

    fn answer_load(&self, load: &LanRoomEvent) -> LanMessage {
        let stream = load.stream_resource.as_ref();
        match self.load_failure {
            Some(code) => LanMessage {
                code: Some(code.into()),
                revision: None,
                ..report("LAN_LOAD_FAILED", load.revision, stream)
            },
            None => report("AUDIO_SOURCE_READY", load.revision, stream),
        }
    }

    fn follow(&mut self, message: &LanMessage) {
        match message.r#type.as_str() {
            "LAN_HOLD" => self.playing = None,
            "SCHEDULED_ACTION" => {
                assert!(!self.silent, "{} is silent but was asked to play", self.id);
                let play = message.scheduled_action.as_ref().unwrap().r#type == "PLAY";
                self.playing = message.revision.filter(|_| play);
            }
            "LAN_PAUSED_STATE" => {
                self.playing = None;
                self.shown = Some(message.clone());
            }
            "LAN_ERROR" => self.errors.push(message.code.clone()),
            _ => {}
        }
    }
}

fn report(kind: &str, revision: Option<i64>, stream: Option<&LanStreamResource>) -> LanMessage {
    LanMessage {
        revision,
        load_generation: revision,
        media_id: stream.map(|stream| stream.media_id.clone()),
        ..LanMessage::new(kind)
    }
}

fn song(number: i32) -> LanTrack {
    track("netease", &number.to_string())
}

/// 房间里的手机会自己回话，`f.sent` 保存引擎发出的全部消息
struct Room {
    f: Fixture,
    answered: usize,
    unanswered: VecDeque<(String, LanMessage)>,
    phones: Vec<Phone>,
}

impl Room {
    fn new(members: &[&'static str]) -> Self {
        Self::with_permissions(members, LanPermissions::default())
    }

    fn with_permissions(members: &[&'static str], permissions: LanPermissions) -> Self {
        let mut room = Self {
            f: Fixture::empty(permissions),
            answered: 0,
            unanswered: VecDeque::new(),
            phones: Vec::new(),
        };
        for id in std::iter::once("host").chain(members.iter().copied()) {
            room.f.join(id, id, id == "host", 1.0);
            room.phones.push(Phone {
                id,
                ..Phone::default()
            });
        }
        room.play("host", "NEXT", 1, None);
        room.assert_playing(&room.ids());
        room
    }

    fn ids(&self) -> Vec<&'static str> {
        self.phones.iter().map(|phone| phone.id).collect()
    }

    fn playback(&self) -> LanPlayback {
        self.f.room.snapshot().playback
    }

    fn phone(&mut self, id: &str) -> &mut Phone {
        self.phones.iter_mut().find(|phone| phone.id == id).unwrap()
    }

    fn play(&mut self, id: &str, intent: &str, number: i32, seconds: Option<f64>) {
        self.send(id, play_message(intent, &song(number), seconds));
    }

    fn send(&mut self, id: &str, message: LanMessage) {
        self.f.request(id, message);
        self.settle();
    }

    /// 来电时正在放歌的成员只停自己，不会告诉房间
    fn silence(&mut self, ids: &[&str]) {
        for id in ids {
            let phone = self.phone(id);
            phone.silent = true;
            phone.playing = None;
        }
    }

    fn suspended(&mut self, id: &str, revision: i64) -> LanMessage {
        self.phone(id).silent = true;
        LanMessage {
            code: Some("AUDIO_SUSPENDED".into()),
            media_id: Some(MEDIA_ID.into()),
            revision: Some(revision),
            load_generation: Some(revision),
            ..LanMessage::new("LAN_LOAD_FAILED")
        }
    }

    fn collect(&mut self) {
        let fresh = self.f.sent[self.answered..].iter().cloned();
        self.unanswered.extend(fresh);
        self.answered = self.f.sent.len();
    }

    fn forget(&mut self) {
        self.collect();
        self.f.sent.clear();
        self.answered = 0;
    }

    fn settle(&mut self) {
        self.collect();
        while let Some((id, message)) = self.unanswered.pop_front() {
            self.answer(&id, &message);
        }
    }

    fn settle_until(&mut self, kind: &str, id: &str) {
        self.collect();
        while let Some((peer, message)) = self.unanswered.pop_front() {
            if peer == id && message.r#type == kind {
                self.unanswered.push_front((peer, message));
                return;
            }
            self.answer(&peer, &message);
        }
        panic!("{kind} was never sent to {id}");
    }

    fn answer(&mut self, id: &str, message: &LanMessage) {
        let reply = if message.r#type == "LAN_HOST_PLAY" {
            Some(LanMessage {
                load_generation: message.load_generation,
                stream_resource: Some(self.f.stream.clone()),
                ..LanMessage::new("LAN_STREAM_PUBLISHED")
            })
        } else {
            self.phone(id).answer(message)
        };
        if let Some(reply) = reply {
            self.f.request(id, reply);
            self.collect();
        }
    }

    fn loads(&self) -> Vec<&str> {
        self.f.loads().into_iter().map(|(id, _)| id).collect()
    }

    #[track_caller]
    fn assert_playing(&self, ids: &[&str]) {
        let playback = self.playback();
        assert!(playback.playing, "{playback:?}");
        for phone in &self.phones {
            let expected = ids.contains(&phone.id).then_some(playback.revision);
            assert_eq!(phone.playing, expected, "{}", phone.id);
            assert_eq!(phone.errors, [], "{}", phone.id);
        }
    }
}

fn sync(intent: Option<&str>) -> LanMessage {
    LanMessage {
        intent: intent.map(str::to_owned),
        ..LanMessage::new("SYNC")
    }
}

#[test]
fn the_next_song_and_a_jump_go_on_without_a_member_in_a_call() {
    let mut room = Room::new(&["member", "friend"]);
    room.silence(&["member"]);
    room.play("host", "NEXT", 2, None);
    room.assert_playing(&["host", "friend"]);
    let revision = room.playback().revision;
    let shown = room.phone("member").shown.take().unwrap();
    assert_eq!(shown.track.unwrap().stable_key, "netease:2");
    assert_eq!(shown.revision, Some(revision));
    assert_eq!(shown.stream_resource.unwrap().media_id, MEDIA_ID);

    room.forget();
    room.play("host", "SEEK", 2, Some(42.0));
    room.assert_playing(&["host", "friend"]);
    assert_eq!(room.playback().position_seconds, 42.0);
    let shown = room.phone("member").shown.take().unwrap();
    assert_eq!(shown.track_time_seconds, Some(42.0));
    assert_eq!(room.f.recipients("SCHEDULED_ACTION"), ["host", "friend"]);
}

#[test]
fn a_silent_member_is_asked_once_and_later_failures_stop_nobody() {
    let mut room = Room::new(&["member", "friend"]);
    room.silence(&["member"]);
    room.forget();
    room.play("host", "NEXT", 2, None);
    assert_eq!(room.loads(), ["host", "member", "friend"]);

    room.forget();
    room.phone("member").load_failure = Some("LOCAL_TRANSFER");
    room.play("host", "NEXT", 3, None);
    room.assert_playing(&["host", "friend"]);
    assert_eq!(room.loads(), ["host", "friend"]);
    assert_eq!(room.f.recipients("LAN_ARM_PLAYBACK"), ["host", "friend"]);
}

#[test]
fn everyone_may_be_silent_except_the_host() {
    let mut room = Room::new(&["member", "friend"]);
    room.silence(&["member", "friend"]);
    room.play("host", "NEXT", 2, None);
    room.assert_playing(&["host"]);
    room.phone("friend").silent = false;
    room.send("friend", sync(None));
    room.assert_playing(&["host", "friend"]);
}

#[test]
fn pausing_and_playing_again_works_while_a_member_is_silent() {
    let mut room = Room::new(&["member", "friend"]);
    room.silence(&["member"]);
    for _ in 0..2 {
        room.send("host", LanMessage::new("PAUSE"));
        assert!(!room.playback().playing);
        room.play("host", "PLAY_PAUSE", 1, None);
        room.assert_playing(&["host", "friend"]);
    }
}

#[test]
fn a_returning_member_joins_everyone_at_the_current_position() {
    let mut room = Room::new(&["member", "friend"]);
    room.silence(&["member"]);
    room.play("host", "SEEK", 1, Some(10.0));
    room.f.set_time(room.playback().execute_at_ms + 5_000.0);
    room.forget();
    room.phone("member").silent = false;
    room.send("member", sync(None));
    room.assert_playing(&["host", "member", "friend"]);
    assert_eq!(room.playback().position_seconds, 15.0);
    room.play("host", "NEXT", 2, None);
    room.assert_playing(&["host", "member", "friend"]);
}

#[test]
fn play_brings_a_member_back_without_permission_while_the_room_plays() {
    let permissions = LanPermissions {
        play_pause: false,
        ..LanPermissions::default()
    };
    let mut room = Room::with_permissions(&["member"], permissions);
    room.silence(&["member"]);
    room.play("host", "SEEK", 1, Some(10.0));
    room.phone("member").silent = false;
    room.play("member", "PLAY_PAUSE", 1, None);
    room.assert_playing(&["host", "member"]);

    room.silence(&["member"]);
    room.play("host", "NEXT", 2, None);
    room.send("host", LanMessage::new("PAUSE"));
    room.phone("member").silent = false;
    room.play("member", "PLAY_PAUSE", 2, None);
    assert_eq!(room.phone("member").errors, [Some("DENIED".to_owned())]);
    assert!(!room.playback().playing);
    room.phone("member").errors.clear();
    room.play("host", "PLAY_PAUSE", 2, None);
    room.assert_playing(&["host", "member"]);
}

#[test]
fn a_member_who_returns_during_the_preparation_is_waited_for() {
    for intent in ["SYNC", "RETRY"] {
        let mut room = Room::new(&["member", "friend"]);
        room.silence(&["member"]);
        room.play("host", "NEXT", 2, None);
        room.f
            .request("host", play_message("SEEK", &song(2), Some(20.0)));
        room.settle_until("LAN_ARM_PLAYBACK", "friend");
        room.phone("member").silent = false;
        let back = if intent == "SYNC" {
            sync(None)
        } else {
            play_message(intent, &song(2), None)
        };
        room.send("member", back);
        room.assert_playing(&["host", "member", "friend"]);
        assert_eq!(room.playback().position_seconds, 20.0);
    }
}

#[test]
fn a_call_during_the_countdown_releases_the_others() {
    let mut room = Room::new(&["member", "friend"]);
    room.f
        .request("host", play_message("SEEK", &song(1), Some(5.0)));
    room.settle_until("LAN_ARM_PLAYBACK", "member");
    let generation = room.playback().revision;
    room.f.output_ready("host", generation);
    room.f.output_ready("friend", generation);
    let late = room.suspended("member", generation);
    room.send("member", late);
    room.assert_playing(&["host", "friend"]);
    assert_eq!(room.playback().revision, generation);
}

#[test]
fn a_call_after_the_commit_keeps_the_agreed_start() {
    let mut room = Room::new(&["member", "friend"]);
    let plan = room.playback();
    room.forget();
    room.phone("member").playing = None;
    let report = room.suspended("member", plan.revision);
    room.send("member", report);
    assert_eq!(room.playback(), plan);
    room.assert_playing(&["host", "friend"]);
    let sent: Vec<_> = room
        .f
        .sent
        .iter()
        .map(|(id, message)| (id.as_str(), message.r#type.as_str()))
        .collect();
    assert_eq!(sent, [("member", "LAN_PAUSED_STATE")]);
}

#[test]
fn a_refusal_the_phone_does_not_remember_skips_only_that_start() {
    // 旧版手机在通话中装载就会失败，自己没有记下这次中断；一直跳过它，通话结束后它会没有声音
    let mut room = Room::new(&["member", "friend"]);
    room.phone("member").load_failure = Some("AUDIO_SUSPENDED");
    room.forget();
    for number in [2, 3] {
        room.play("host", "NEXT", number, None);
        room.phone("member").playing = None;
        room.assert_playing(&["host", "friend"]);
    }
    assert_eq!(
        room.loads().iter().filter(|id| **id == "member").count(),
        2,
        "it is asked again for every start"
    );
    room.phone("member").load_failure = None;
    room.play("host", "NEXT", 4, None);
    room.assert_playing(&["host", "member", "friend"]);
}

#[test]
fn the_clock_sync_after_connecting_does_not_end_the_silence() {
    for remembers in [false, true] {
        let mut room = Room::new(&["friend", "member"]);
        room.f.set_time(room.playback().execute_at_ms + 5_000.0);
        let phone = room.phone("member");
        phone.silent = remembers;
        phone.load_failure = (!remembers).then_some("AUDIO_SUSPENDED");
        room.f.leave("member");
        room.settle();
        room.play("host", "PLAY_PAUSE", 1, None);
        room.phone("member").playing = None;
        room.f.join("member", "member", false, 1.0);
        room.settle();
        room.assert_playing(&["host", "friend"]);
        let plan = room.playback();

        room.forget();
        room.send("member", sync(Some(LAN_SYNC_CLOCK)));
        assert!(room.f.sent.is_empty(), "{:?}", room.f.sent);
        assert_eq!(room.playback(), plan);

        let phone = room.phone("member");
        phone.silent = false;
        phone.load_failure = None;
        room.send("member", sync(None));
        room.assert_playing(&["host", "member", "friend"]);
    }
}

#[test]
fn a_member_with_sound_is_still_asked_again_when_its_clock_is_ready() {
    let mut room = Room::new(&["member", "friend"]);
    room.forget();
    room.f
        .request("host", play_message("SEEK", &song(1), Some(5.0)));
    room.send("member", sync(Some(LAN_SYNC_CLOCK)));
    assert_eq!(room.loads().iter().filter(|id| **id == "member").count(), 2);
    room.assert_playing(&["host", "member", "friend"]);
}

#[test]
fn late_and_outdated_answers_of_a_silent_member_change_nothing() {
    let mut room = Room::new(&["member", "friend"]);
    room.silence(&["member"]);
    room.play("host", "SEEK", 1, Some(5.0));
    let plan = room.playback();
    room.forget();
    let failure = LanMessage {
        code: Some(LAN_AUDIO_NOT_SEEKABLE.into()),
        ..room.suspended("member", plan.revision)
    };
    room.send("member", failure);
    assert!(room.f.sent.is_empty());
    assert_eq!(room.playback(), plan);

    room.f
        .request("host", play_message("SEEK", &song(1), Some(9.0)));
    room.send(
        "member",
        LanMessage {
            revision: Some(plan.revision),
            media_id: Some(MEDIA_ID.into()),
            ..sync(None)
        },
    );
    room.assert_playing(&["host", "friend"]);
}

#[test]
fn a_silent_member_is_not_shown_as_waited_for() {
    let mut room = Room::new(&["member", "friend"]);
    room.forget();
    room.f
        .request("host", play_message("SEEK", &song(1), Some(5.0)));
    let generation = room.playback().revision;
    let report = room.suspended("member", generation);
    room.f.request("member", report);
    for id in ["host", "friend", "member"] {
        room.f.ready(id, generation);
    }
    assert_eq!(room.f.recipients("LAN_ARM_PLAYBACK"), ["host", "friend"]);
    let members = room.f.room.snapshot().members;
    let waiting: Vec<_> = members
        .iter()
        .filter(|member| !member.output_ready)
        .map(|member| member.id.as_str())
        .collect();
    assert_eq!(waiting, ["host", "friend"]);
}

#[test]
fn a_host_without_sound_still_stops_the_room() {
    for committed in [false, true] {
        let mut room = Room::new(&["member", "friend"]);
        if !committed {
            room.f
                .request("host", play_message("SEEK", &song(1), Some(6.0)));
            room.settle_until("LAN_ARM_PLAYBACK", "host");
        }
        let revision = room.playback().revision;
        room.forget();
        let report = room.suspended("host", revision);
        room.send("host", report);
        assert!(!room.playback().playing && !room.playback().preparing);
        assert_eq!(room.f.recipients("LAN_HOLD"), ["host", "member", "friend"]);
        assert!(room.f.error("AUDIO_SUSPENDED"));
    }
}

#[test]
fn a_member_with_sound_that_fails_still_stops_the_room() {
    let mut room = Room::new(&["member", "friend"]);
    room.silence(&["member"]);
    room.play("host", "NEXT", 2, None);
    room.phone("friend").load_failure = Some("LOCAL_TRANSFER");
    room.play("host", "NEXT", 3, None);
    assert!(!room.playback().playing && !room.playback().preparing);
    assert_eq!(
        room.phone("friend").errors,
        [Some("LOCAL_TRANSFER".to_owned())]
    );
}

#[test]
fn an_answer_at_the_deadline_is_a_timeout() {
    let mut room = Room::new(&["member"]);
    room.f
        .request("host", play_message("SEEK", &song(1), Some(5.0)));
    room.settle_until("LAN_ARM_PLAYBACK", "member");
    let revision = room.playback().revision;
    room.f.set_time(31_000.0);
    let report = room.suspended("member", revision);
    room.send("member", report);
    assert!(!room.playback().playing && !room.playback().preparing);
    assert_eq!(room.phone("host").errors, [Some("LOAD_TIMEOUT".to_owned())]);
}

#[test]
fn a_silent_member_does_not_limit_the_download_time_of_the_others() {
    let mut room = Room::new(&["member"]);
    let complete = LanStreamResource {
        media_id: "22345678-1234-1234-1234-123456789abc".into(),
        mime_type: "audio/flac".into(),
        byte_length: Some(10_000),
        sha256: Some("a".repeat(64)),
        ..LanStreamResource::default()
    };
    let generation = room.f.start_source(song(2));
    room.f.publish(generation, Some(complete.clone()));
    let report = LanMessage {
        media_id: Some(complete.media_id.clone()),
        ..room.suspended("member", generation)
    };
    room.f.request("member", report);
    room.f.set_time(21_000.0);
    room.f.request(
        "host",
        LanMessage {
            load_generation: Some(generation),
            media_id: Some(complete.media_id),
            received_bytes: Some(5_000),
            total_bytes: Some(10_000),
            ..LanMessage::new("LAN_TRANSFER_PROGRESS")
        },
    );
    room.f.tick(41_000.0);
    assert!(room.playback().preparing, "only the host still downloads");
    room.f.tick(51_000.0);
    assert!(!room.playback().preparing);
}
