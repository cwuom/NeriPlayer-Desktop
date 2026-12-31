use std::cell::Cell;
use std::rc::Rc;

use neri_lanltw::engine::{LanClock, LanRoomEngine};
use neri_lanltw::model::{LanMessage, LanPermissions, LanStreamResource, LanTrack};

#[path = "engine/barrier.rs"]
mod barrier;
#[path = "engine/configuration.rs"]
mod configuration;
#[path = "engine/full_audio.rs"]
mod full_audio;
#[path = "engine/local_room.rs"]
mod local_room;
#[path = "engine/playback.rs"]
mod playback;
#[path = "engine/refill.rs"]
mod refill;
#[path = "engine/relay.rs"]
mod relay;
#[path = "engine/silence.rs"]
mod silence;
#[path = "engine/source_validation.rs"]
mod source_validation;

const MEDIA_ID: &str = "12345678-1234-1234-1234-123456789abc";

#[derive(Clone, Default)]
struct TestClock(Rc<Cell<f64>>);

impl LanClock for TestClock {
    fn now_ms(&self) -> f64 {
        self.0.get()
    }
}

struct Fixture {
    clock: TestClock,
    room: LanRoomEngine<TestClock>,
    sent: Vec<(String, LanMessage)>,
    song: LanTrack,
    stream: LanStreamResource,
}

impl Fixture {
    fn new() -> Self {
        Self::with_permissions(LanPermissions::default())
    }

    fn with_permissions(permissions: LanPermissions) -> Self {
        let mut fixture = Self::empty(permissions);
        fixture.join("host", "Host", true, 1.0);
        fixture.join("member", "Member", false, 1.0);
        fixture.sent.clear();
        fixture
    }

    fn empty(permissions: LanPermissions) -> Self {
        let clock = TestClock::default();
        clock.0.set(1_000.0);
        Self {
            room: LanRoomEngine::new("r", "Room", clock.clone(), permissions),
            clock,
            sent: Vec::new(),
            song: track("netease", "1"),
            stream: LanStreamResource {
                media_id: MEDIA_ID.to_owned(),
                mime_type: "audio/mpeg".to_owned(),
                ..Default::default()
            },
        }
    }

    fn set_time(&self, now: f64) {
        self.clock.0.set(now);
    }

    fn flush(&mut self) {
        self.sent.extend(self.room.take_outbox());
    }

    fn join(&mut self, id: &str, name: &str, host: bool, volume: f32) -> bool {
        let joined = self.room.join(id, name, host, volume);
        self.flush();
        joined
    }

    fn leave(&mut self, id: &str) {
        self.room.leave(id);
        self.flush();
    }

    fn request(&mut self, id: &str, message: LanMessage) {
        self.room.request(id, message);
        self.flush();
    }

    fn tick(&mut self, now: f64) -> Vec<String> {
        self.set_time(now);
        let expired = self.room.tick();
        self.flush();
        expired
    }

    fn start_source(&mut self, song: LanTrack) -> i64 {
        self.request(
            "host",
            LanMessage {
                intent: Some("NEXT".to_owned()),
                track: Some(song),
                ..LanMessage::new("PLAY")
            },
        );
        self.room.snapshot().playback.revision
    }

    fn publish(&mut self, generation: i64, stream: Option<LanStreamResource>) {
        self.request(
            "host",
            LanMessage {
                load_generation: Some(generation),
                stream_resource: stream,
                ..LanMessage::new("LAN_STREAM_PUBLISHED")
            },
        );
    }

    fn start(&mut self) -> i64 {
        let generation = self.start_source(self.song.clone());
        self.publish(generation, Some(self.stream.clone()));
        generation
    }

    fn ready(&mut self, peer: &str, generation: i64) {
        self.request(
            peer,
            LanMessage {
                revision: Some(generation),
                ..media_message("AUDIO_SOURCE_READY", generation)
            },
        );
    }

    fn output_ready(&mut self, peer: &str, generation: i64) {
        self.request(peer, output_message(generation));
    }

    fn sources_ready(&mut self, generation: i64) {
        self.ready("host", generation);
        self.ready("member", generation);
    }

    fn playing(&mut self) -> i64 {
        let generation = self.start();
        self.finish(generation);
        generation
    }

    fn finish(&mut self, generation: i64) {
        self.sources_ready(generation);
        self.output_ready("host", generation);
        self.output_ready("member", generation);
    }

    fn messages(&self, kind: &str) -> Vec<(&str, &LanMessage)> {
        self.sent
            .iter()
            .filter(|(_, message)| message.r#type == kind)
            .map(|(peer, message)| (peer.as_str(), message))
            .collect()
    }

    fn recipients(&self, kind: &str) -> Vec<&str> {
        self.messages(kind).into_iter().map(|(id, _)| id).collect()
    }

    fn loads(&self) -> Vec<(&str, &LanMessage)> {
        self.sent
            .iter()
            .filter(|(_, message)| {
                message
                    .event
                    .as_ref()
                    .is_some_and(|event| event.r#type == "LOAD_AUDIO_SOURCE")
            })
            .map(|(peer, message)| (peer.as_str(), message))
            .collect()
    }

    fn error(&self, code: &str) -> bool {
        self.sent.iter().any(|(_, message)| {
            message.r#type == "LAN_ERROR" && message.code.as_deref() == Some(code)
        })
    }

    fn last(&self) -> &LanMessage {
        &self.sent.last().unwrap().1
    }
}

fn play_message(intent: &str, song: &LanTrack, position: Option<f64>) -> LanMessage {
    LanMessage {
        intent: Some(intent.to_owned()),
        track: Some(song.clone()),
        track_time_seconds: position,
        ..LanMessage::new("PLAY")
    }
}

fn track(channel: &str, id: &str) -> LanTrack {
    LanTrack {
        stable_key: format!("{channel}:{id}"),
        channel_id: channel.to_owned(),
        audio_id: id.to_owned(),
        name: "Song".to_owned(),
        artist: "Artist".to_owned(),
        duration_ms: 120_000,
        ..Default::default()
    }
}

fn media_message(kind: &str, generation: i64) -> LanMessage {
    LanMessage {
        media_id: Some(MEDIA_ID.to_owned()),
        load_generation: Some(generation),
        ..LanMessage::new(kind)
    }
}

fn output_message(generation: i64) -> LanMessage {
    LanMessage {
        revision: Some(generation),
        ..media_message("LAN_OUTPUT_READY", generation)
    }
}

#[test]
fn resolving_the_next_source_holds_old_outputs_before_calling_the_publisher() {
    let mut f = Fixture::new();
    let previous = f.playing();
    f.sent.clear();
    let current = f.start_source(track("netease", "2"));
    assert!(current > previous);
    assert_eq!(
        f.sent
            .iter()
            .map(|(id, message)| (id.as_str(), message.r#type.as_str()))
            .collect::<Vec<_>>(),
        [
            ("host", "LAN_HOLD"),
            ("member", "LAN_HOLD"),
            ("host", "ROOM_EVENT"),
            ("member", "ROOM_EVENT"),
            ("host", "LAN_HOST_PLAY"),
        ]
    );
    assert_eq!(f.sent[0].1.media_id.as_deref(), Some(MEDIA_ID));
    assert!(f.room.snapshot().playback.preparing);
}
