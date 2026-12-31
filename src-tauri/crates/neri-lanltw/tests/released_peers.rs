//! 房间里有已发布的旧版（协议 v9，队列状态没有 acceptsBatch，校时后的 SYNC 没有 intent）时照常工作。
//! 消息都按线上的 JSON 写，同一份测试也能放到旧版源码上跑

use std::cell::Cell;
use std::rc::Rc;

use neri_lanltw::codec;
use neri_lanltw::engine::{LanClock, LanRoomEngine};
use neri_lanltw::model::LanPermissions;
use serde_json::{json, Value};

const MEDIA_ID: &str = "12345678-1234-1234-1234-123456789abc";

#[derive(Clone, Default)]
struct TestClock(Rc<Cell<f64>>);

impl LanClock for TestClock {
    fn now_ms(&self) -> f64 {
        self.0.get()
    }
}

struct Room(LanRoomEngine<TestClock>);

impl Room {
    fn new(members: &[&str]) -> Self {
        let clock = TestClock::default();
        clock.0.set(1_000.0);
        let mut engine = LanRoomEngine::new("r", "Room", clock, LanPermissions::default());
        assert!(engine.join("host", "Host", true, 1.0));
        for member in members {
            assert!(engine.join(member, member, false, 1.0));
        }
        engine.take_outbox();
        Self(engine)
    }

    fn send(&mut self, id: &str, message: Value) -> Vec<(String, Value)> {
        let message = codec::decode(&message.to_string()).expect("a valid message");
        self.0.request(id, message);
        let sent = self.0.take_outbox().into_iter();
        sent.map(|(id, message)| {
            let text = codec::encode(&message).unwrap();
            (id, serde_json::from_str(&text).unwrap())
        })
        .collect()
    }

    fn play(&mut self, everyone: &[&str]) -> i64 {
        self.send(
            "host",
            json!({"type":"PLAY","intent":"NEXT","track":track(1)}),
        );
        let generation = self.generation();
        self.send(
            "host",
            json!({"type":"LAN_STREAM_PUBLISHED","loadGeneration":generation,
                "streamResource":{"mediaId":MEDIA_ID,"mimeType":"audio/mpeg"}}),
        );
        self.start(everyone);
        generation
    }

    fn generation(&self) -> i64 {
        self.0.snapshot().playback.revision
    }

    fn start(&mut self, everyone: &[&str]) {
        let generation = self.generation();
        for kind in ["AUDIO_SOURCE_READY", "LAN_OUTPUT_READY"] {
            for id in everyone {
                self.send(
                    id,
                    json!({"type":kind,"mediaId":MEDIA_ID,"loadGeneration":generation,
                        "revision":generation}),
                );
            }
        }
        assert!(self.0.snapshot().playback.playing);
    }
}

fn track(id: i32) -> Value {
    json!({"stableKey":format!("netease:{id}"),"channelId":"netease","audioId":id.to_string(),
        "name":"Song","artist":"Artist","durationMs":120_000})
}

fn receivers<'a>(sent: &'a [(String, Value)], matches: impl Fn(&Value) -> bool) -> Vec<&'a str> {
    let sent = sent.iter().filter(|(_, message)| matches(message));
    sent.map(|(id, _)| id.as_str()).collect()
}

#[test]
fn a_clock_sync_aligns_everyone_again_with_or_without_its_intent() {
    let everyone = ["host", "released", "current"];
    let mut room = Room::new(&everyone[1..]);
    let mut generation = room.play(&everyone);
    for (id, sync) in [
        ("released", json!({"type":"SYNC"})),
        ("current", json!({"type":"SYNC","intent":"CLOCK"})),
    ] {
        let sent = room.send(id, sync);
        let loads = receivers(&sent, |message| {
            message["event"]["type"] == "LOAD_AUDIO_SOURCE"
        });
        assert_eq!(loads.len(), everyone.len(), "{id}");
        assert!(room.generation() > generation, "{id}");
        generation = room.generation();
        room.start(&everyone);
    }
}

#[test]
fn a_released_member_adds_songs_one_by_one_and_reads_the_queue() {
    let mut room = Room::new(&["released"]);
    room.send(
        "host",
        json!({"type":"LAN_QUEUE_EDIT","queueEdit":{"type":"INITIAL","currentIndex":0,
            "tracks":[track(1), track(2)],"requestId":"start"}}),
    );
    let mut sent = Vec::new();
    for (revision, (id, placement)) in [(3, "next"), (4, "end"), (2, "next")].iter().enumerate() {
        sent = room.send(
            "released",
            json!({"type":"LAN_QUEUE_EDIT","queueEdit":{"type":"INSERT","baseRevision":revision + 1,
                "tracks":[track(*id)],"placement":placement,"requestId":format!("edit{id}")}}),
        );
        assert!(receivers(&sent, |message| message["type"] == "LAN_ERROR").is_empty());
    }
    let state = sent
        .iter()
        .find(|(id, message)| id == "released" && message["type"] == "LAN_QUEUE_STATE")
        .map(|(_, message)| message["queueState"].clone());
    let mut state = state.unwrap();
    // 旧版不认识这一项，会忽略它
    state.as_object_mut().unwrap().remove("acceptsBatch");
    assert_eq!(
        state,
        json!({"revision":4,"currentId":"1","entries":[
            {"id":"1","track":track(1)},
            {"id":"2","track":track(2)},
            {"id":"3","track":track(3)},
            {"id":"4","track":track(4)},
        ]})
    );
}

#[test]
fn queue_states_are_read_with_missing_and_unknown_fields() {
    let released = json!({"type":"LAN_QUEUE_STATE","queueState":{"revision":7,"currentId":"a",
        "repeatMode":2,"shuffleEnabled":true,"entries":[{"id":"a","track":track(1)}]}});
    let read = codec::decode(&released.to_string()).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&codec::encode(&read).unwrap()).unwrap(),
        released
    );
    let mut later = released.clone();
    later["queueState"]["acceptsBatch"] = json!(true);
    later["queueState"]["future"] = json!({"nested":[1]});
    later["future"] = json!("x");
    let later = codec::decode(&later.to_string()).unwrap().queue_state;
    assert_eq!(later.unwrap().entries, read.queue_state.unwrap().entries);
}

#[test]
fn every_end_is_announced_once_and_only_by_a_host_that_reports_the_queue_position() {
    let everyone = ["host", "released"];
    for (repeat_mode, last) in [
        (0, None),
        (0, Some(true)),
        (1, Some(true)),
        (2, Some(false)),
    ] {
        let mut room = Room::new(&everyone[1..]);
        let generation = room.play(&everyone);
        room.send(
            "host",
            json!({"type":"LAN_QUEUE_EDIT","queueEdit":{"type":"INITIAL","currentIndex":0,
                "tracks":[track(1)],"repeatMode":repeat_mode,"requestId":"start"}}),
        );
        let mut finished = json!({"type":"LAN_TRACK_FINISHED","audioSource":"netease:1",
            "mediaId":MEDIA_ID,"revision":generation});
        if let Some(last) = last {
            finished["lastInPlaylist"] = json!(last);
        }
        let mut sent = room.send("host", finished.clone());
        sent.extend(room.send("host", finished));
        sent.retain(|(_, message)| message["type"] == "LAN_TRACK_BOUNDARY");
        let expected = last.map(|last| {
            json!({"type":"LAN_TRACK_BOUNDARY","audioSource":"netease:1","mediaId":MEDIA_ID,
                "revision":generation,"lastInPlaylist":last})
        });
        let expected: Vec<_> = everyone
            .iter()
            .flat_map(|id| expected.clone().map(|message| (id.to_string(), message)))
            .collect();
        assert_eq!(sent, expected);
        assert!(!room.0.snapshot().playback.playing);
    }
}
