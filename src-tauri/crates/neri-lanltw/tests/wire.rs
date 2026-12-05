use neri_lanltw::{codec, model::*};
use serde_json::json;

#[test]
fn kotlin_hello_defaults_to_v2_and_v9_is_explicit() {
    let hello = codec::decode(r#"{"type":"HELLO","protocolVersion":9,"name":"A"}"#).unwrap();
    assert_eq!(hello.protocol_version, LAN_PROTOCOL_VERSION);
    assert_eq!(hello.name.as_deref(), Some("A"));
    assert_eq!(
        codec::encode(&hello).unwrap(),
        r#"{"type":"HELLO","protocolVersion":9,"name":"A"}"#
    );

    let old = codec::decode(r#"{"type":"HELLO","name":"A","future":true}"#).unwrap();
    assert_eq!(old.protocol_version, 2);
    assert_eq!(
        codec::encode(&old).unwrap(),
        r#"{"type":"HELLO","name":"A"}"#
    );
    assert!(codec::decode(r#"{"protocolVersion":9}"#).is_none());
}

#[test]
fn legacy_permission_grants_intersect_and_current_grants_round_trip() {
    for next in [None, Some(false), Some(true)] {
        for seek in [None, Some(false), Some(true)] {
            let mut flags = json!({});
            if let Some(next) = next {
                flags["next"] = json!(next);
            }
            if let Some(seek) = seek {
                flags["seek"] = json!(seek);
            }
            let raw = json!({"type":"WELCOME","room":{"id":"r","name":"Room","permissions":flags}});
            let room = codec::decode(&raw.to_string()).unwrap().room.unwrap();
            assert_eq!(
                room.permissions.seek,
                next != Some(false) && seek != Some(false)
            );
            assert!(!room.permissions.volume);
        }
    }
    let denied =
        codec::decode(r#"{"type":"LAN_PERMISSIONS","permissions":{"next":false,"seek":true}}"#)
            .unwrap();
    assert!(!denied.permissions.unwrap().seek);
    assert_eq!(
        codec::encode(&denied).unwrap(),
        r#"{"type":"LAN_PERMISSIONS","permissions":{"next":false,"seek":false}}"#
    );
    let old = codec::decode(r#"{"type":"LAN_PERMISSIONS","permissions":{"seek":false}}"#).unwrap();
    assert_eq!(old, denied);
    let granted =
        codec::decode(r#"{"type":"LAN_PERMISSIONS","permissions":{"volume":true}}"#).unwrap();
    assert!(granted.permissions.unwrap().volume);
    assert_eq!(
        codec::decode(&codec::encode(&granted).unwrap()),
        Some(granted)
    );
    for seek in [false, true] {
        let message = LanMessage {
            event: Some(LanRoomEvent {
                r#type: "CLIENT_CHANGE".into(),
                room: Some(LanRoom {
                    permissions: LanPermissions {
                        play_pause: false,
                        seek,
                        volume: true,
                    },
                    ..LanRoom::default()
                }),
                ..LanRoomEvent::default()
            }),
            ..LanMessage::new("ROOM_EVENT")
        };
        let encoded = serde_json::to_value(&message).unwrap();
        let wire = &encoded["event"]["room"]["permissions"];
        assert_eq!(wire["next"].as_bool().unwrap_or(true), seek);
        assert_eq!(wire["seek"].as_bool().unwrap_or(true), seek);
        assert_eq!(codec::decode(&encoded.to_string()), Some(message));
    }
}

#[test]
fn kotlin_welcome_aliases_and_nested_defaults() {
    let raw = r#"{"type":"WELCOME","protocolVersion":9,"clientId":"host","room":{"id":"r","name":"Room","members":[{"clientId":"host","username":"A","isAdmin":true,"rtt":0.0,"volume":1.0,"ready":false,"outputReady":false,"receivedBytes":0,"totalBytes":0}],"permissions":{},"volume":1.0,"playback":{"track":{"stableKey":"netease:1","channelId":"netease","audioId":"1","name":"Song","artist":"Artist","streamUrls":[],"durationMs":0,"coverUrl":null},"positionSeconds":0.0,"playing":true,"executeAtMs":1500.0,"revision":3}}}"#;
    let message = codec::decode(raw).unwrap();
    let room = message.room.as_ref().unwrap();
    assert_eq!(room.members[0].id, "host");
    assert_eq!(room.members[0].name, "A");
    assert!(room.members[0].host);
    assert_eq!(room.members[0].volume, 1.0);
    assert_eq!(room.permissions, LanPermissions::default());
    assert!(room.playback.playing);
    let encoded = serde_json::to_value(&message).unwrap();
    assert_eq!(
        encoded,
        json!({"type":"WELCOME","protocolVersion":9,"clientId":"host","room":{
            "id":"r","name":"Room","members":[{"clientId":"host","username":"A","isAdmin":true}],
            "playback":{"track":{"stableKey":"netease:1","channelId":"netease","audioId":"1","name":"Song","artist":"Artist"},
            "playing":true,"executeAtMs":1500.0,"revision":3}
        }})
    );
    assert_eq!(
        serde_json::to_value(LanRoom::default()).unwrap(),
        json!({"id":"","name":""})
    );
    assert!(codec::decode(r#"{"type":"WELCOME","room":{"id":"r"}}"#).is_none());
    assert!(codec::decode(
        r#"{"type":"WELCOME","room":{"id":"r","name":"R","members":[{"clientId":"a"}]}}"#
    )
    .is_none());
    assert_eq!(
        codec::encode(&LanMessage {
            volume: Some(0.0),
            complete_audio: Some(false),
            ..LanMessage::new("TEST")
        })
        .unwrap(),
        r#"{"type":"TEST","volume":0.0,"completeAudio":false}"#
    );
}

#[test]
fn kotlin_distinguishes_signed_zero_from_default_playback_and_rtt() {
    let raw = r#"{"type":"WELCOME","room":{"id":"a","name":"r","members":[{"clientId":"a","username":"A","rtt":-0.0}],"playback":{"positionSeconds":-0.0}}}"#;
    let message = codec::decode(raw).unwrap();
    assert!(message
        .room
        .as_ref()
        .unwrap()
        .playback
        .position_seconds
        .is_sign_negative());
    assert_eq!(codec::encode(&message).unwrap(), raw);
}

#[test]
fn bounded_codec_round_trip_and_probe_validation() {
    let mut probe = LanMessage {
        t0: Some(1.25),
        probe_group_id: Some(3),
        probe_group_index: Some(1),
        ..LanMessage::new("NTP_REQUEST")
    };
    assert!(codec::valid_probe(&probe));
    assert_eq!(
        codec::decode(&codec::encode(&probe).unwrap()),
        Some(probe.clone())
    );
    probe.probe_group_index = Some(2);
    assert!(!codec::valid_probe(&probe));
    for raw in [
        "{".into(),
        "x".repeat(codec::MAX_BYTES + 1),
        format!(r#"{{"type":"HELLO","name":"{}"}}"#, "中".repeat(30_000)),
        r#"{"type":"PLAY","trackTimeSeconds":1e999}"#.into(),
        r#"{"type":"PLAY","volume":1e50}"#.into(),
    ] {
        assert!(codec::decode(&raw).is_none());
    }
    assert_eq!(
        codec::decode(r#"{"type":"NEW","future":3}"#)
            .unwrap()
            .r#type,
        "NEW"
    );
}

#[test]
fn queue_commands_and_results_round_trip_and_malformed_results_are_rejected() {
    for raw in [
        r#"{"type":"LAN_QUEUE_EDIT","queueEdit":{"type":"REMOVE","baseRevision":7,"ids":["1","2"]}}"#,
        r#"{"type":"LAN_QUEUE_EDIT","queueEdit":{"type":"MOVE","targetId":"1","placement":"prepend","requestId":"request_1"}}"#,
        r#"{"type":"LAN_QUEUE_EDIT_RESULT","queueEditResult":{"requestId":"request_1","revision":9}}"#,
        r#"{"type":"LAN_QUEUE_EDIT_RESULT","queueEditResult":{"requestId":"request_2","revision":9,"code":"STALE"}}"#,
    ] {
        let decoded = codec::decode(raw).unwrap();
        assert_eq!(
            serde_json::to_value(decoded).unwrap(),
            serde_json::from_str::<serde_json::Value>(raw).unwrap()
        );
    }
    for id in ["", &"x".repeat(65), "request/id", "私密请求"] {
        assert!(!codec::valid_queue_request_id(id));
        for raw in [
            json!({"type":"LAN_QUEUE_EDIT","queueEdit":{"type":"MOVE","targetId":"1","placement":"prepend","requestId":id}}),
            json!({"type":"LAN_QUEUE_EDIT_RESULT","queueEditResult":{"requestId":id,"revision":1}}),
        ] {
            assert!(codec::decode(&raw.to_string()).is_none());
        }
    }
    for raw in [
        r#"{"type":"LAN_QUEUE_EDIT_RESULT","queueEditResult":{"requestId":"request_1","revision":-1}}"#.into(),
        r#"{"type":"LAN_QUEUE_EDIT_RESULT","queueEditResult":{"requestId":"request_1","revision":1,"code":""}}"#.into(),
        json!({"type":"LAN_QUEUE_EDIT_RESULT","queueEditResult":{"requestId":"request_1","revision":1,"code":"X".repeat(65)}}).to_string(),
        r#"{"type":"LAN_QUEUE_EDIT_RESULT"}"#.into(),
    ] {
        assert!(codec::decode(&raw).is_none());
    }
}

#[test]
fn malformed_queue_transactions_cannot_enter_the_assembler() {
    for chunk in [
        r#"{"transferId":"transaction","kind":"EDIT","index":0,"count":65,"byteLength":1,"data":"eA=="}"#,
        r#"{"transferId":"transaction","kind":"EDIT","index":0,"count":1,"byteLength":2097153,"data":"eA=="}"#,
        r#"{"transferId":"transaction","kind":"EDIT","index":-1,"count":1,"byteLength":1,"data":"eA=="}"#,
        r#"{"transferId":"transaction","kind":"EDIT","index":0,"count":1,"byteLength":1,"data":"%%%"}"#,
    ] {
        assert!(codec::decode(&format!(
            r#"{{"type":"LAN_QUEUE_CHUNK","queueChunk":{chunk}}}"#
        ))
        .is_none());
    }
}

#[test]
fn queue_snapshots_require_unique_ids_and_a_valid_selection() {
    let entry = json!({"id":"a","track":{"stableKey":"netease:1","channelId":"netease","audioId":"1","name":"Song","artist":"A"}});
    let states = [
        (json!({}), true),
        (
            json!({"entries":[entry],"currentId":"a","revision":1,"repeatMode":2}),
            true,
        ),
        (json!({"entries":[entry]}), false),
        (json!({"currentId":"a"}), false),
        (json!({"entries":[entry,entry],"currentId":"a"}), false),
        (json!({"entries":[entry],"currentId":"b"}), false),
        (json!({"repeatMode":3}), false),
        (json!({"revision":-1}), false),
    ];
    for (state, valid) in states {
        let message = json!({"type":"LAN_QUEUE_STATE","queueState":state});
        assert_eq!(
            codec::decode_queue_payload(&message.to_string()).is_some(),
            valid,
            "{message}"
        );
    }
    assert!(codec::decode_queue_payload(r#"{"type":"HELLO"}"#).is_none());
}

#[test]
fn media_identity_exposes_only_complete_valid_files() {
    let id = "12345678-1234-1234-1234-123456789abc";
    let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let raw = format!(
        r#"{{"type":"LAN_PAUSED_STATE","streamResource":{{"mediaId":"{id}","mimeType":"audio/mpeg","byteLength":3}}}}"#
    );
    let old = codec::decode(&raw).unwrap().stream_resource.unwrap();
    assert!(old.valid());
    assert_eq!(old.complete_file(), None);
    let complete = LanStreamResource {
        sha256: Some(hash.into()),
        ..old
    };
    let expected = LanFileResource {
        media_id: id.into(),
        sha256: hash.into(),
        byte_length: 3,
        mime_type: "audio/mpeg".into(),
    };
    assert_eq!(complete.complete_file(), Some(expected.clone()));
    assert!(expected.valid(3));
    assert!(!expected.valid(2));
    for invalid in [
        LanStreamResource {
            sha256: None,
            ..complete.clone()
        },
        LanStreamResource {
            sha256: Some("invalid".into()),
            ..complete.clone()
        },
        LanStreamResource {
            sha256: Some(hash.to_uppercase()),
            ..complete.clone()
        },
        LanStreamResource {
            byte_length: None,
            ..complete.clone()
        },
        LanStreamResource {
            byte_length: Some(0),
            ..complete.clone()
        },
        LanStreamResource {
            byte_length: Some(1024 * 1024 * 1024 + 1),
            ..complete.clone()
        },
        LanStreamResource {
            media_id: "invalid".into(),
            ..complete.clone()
        },
        LanStreamResource {
            mime_type: "text/html".into(),
            ..complete.clone()
        },
    ] {
        assert_eq!(invalid.complete_file(), None);
    }
    let decoded: LanStreamResource =
        serde_json::from_str(&serde_json::to_string(&complete).unwrap()).unwrap();
    assert_eq!(decoded.complete_file(), Some(expected));
}

#[test]
fn presentation_field_names_and_track_keys_match_kotlin() {
    let raw = r#"{"name":"Song","artist":"Artist","album":"","lyrics":[{"text":"字","startTimeMs":0,"endTimeMs":123,"words":[{"startTimeMs":0,"endTimeMs":123,"charCount":1}]}]}"#;
    let presentation: LanSharedPresentation = serde_json::from_str(raw).unwrap();
    assert_eq!(serde_json::to_string(&presentation).unwrap(), raw);
    assert_eq!(track_key("netease", "1", Some("2"), Some("3")), "netease:1");
    assert_eq!(
        track_key("bilibili", "B", Some("P"), Some("unused")),
        "bilibili:B:P"
    );
    assert_eq!(
        track_key("youtubeMusic", "Y", Some("unused"), Some("playlist")),
        "youtubeMusic:Y:playlist"
    );
    assert_eq!(track_key("bilibili", " ", Some("P"), None), "bilibili:P");
}
