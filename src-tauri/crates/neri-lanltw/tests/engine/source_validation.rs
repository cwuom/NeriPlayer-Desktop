use neri_lanltw::model::LanQueueEdit;

use super::*;

fn queue_edit(
    kind: &str,
    tracks: Vec<LanTrack>,
    base_revision: i64,
    current_index: Option<i32>,
) -> LanMessage {
    LanMessage {
        queue_edit: Some(LanQueueEdit {
            r#type: kind.to_owned(),
            base_revision,
            tracks,
            current_index,
            ..Default::default()
        }),
        ..LanMessage::new("LAN_QUEUE_EDIT")
    }
}

#[test]
fn a_rejected_queue_source_carries_its_intent_without_changing_the_current_playback() {
    let mut f = Fixture::new();
    f.request("host", queue_edit("INITIAL", vec![f.song.clone()], 0, None));
    let before = f.room.snapshot();
    let revision = before.queue.as_ref().unwrap().revision;
    let private = track("local", "private");
    f.sent.clear();
    f.request(
        "member",
        queue_edit("INSERT", vec![private.clone()], revision, None),
    );
    let queue_error = f.messages("LAN_ERROR");
    assert_eq!(queue_error.len(), 1);
    assert_eq!(queue_error[0].0, "member");
    assert_eq!(queue_error[0].1.code.as_deref(), Some("SOURCE"));
    assert_eq!(queue_error[0].1.intent.as_deref(), Some("QUEUE_EDIT"));
    assert_eq!(f.room.snapshot(), before);

    f.sent.clear();
    f.request("member", play_message("NEXT", &private, None));
    let errors = f.messages("LAN_ERROR");
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].1.code.as_deref(), Some("SOURCE"));
    assert!(errors[0].1.intent.is_none());
}

#[test]
fn metadata_and_selection_failures_return_source_errors() {
    let mut f = Fixture::new();
    let bad_track = LanTrack {
        name: "Private song name".repeat(50),
        ..f.song.clone()
    };
    f.request("host", queue_edit("INITIAL", vec![bad_track], 0, None));
    assert!(f.room.snapshot().queue.is_none());
    assert_eq!(f.messages("LAN_ERROR")[0].1.code.as_deref(), Some("SOURCE"));
    f.request("host", queue_edit("INITIAL", vec![f.song.clone()], 0, None));
    f.request(
        "member",
        play_message("NEXT", &track("netease", "456"), None),
    );
    assert_eq!(f.last().code.as_deref(), Some("SOURCE"));
    assert!(f.last().intent.is_none());
}

#[test]
fn an_invalid_non_current_entry_prevents_the_initial_queue_commit() {
    let mut f = Fixture::new();
    for bad in [
        LanTrack {
            artist: "Private artist".repeat(60),
            ..f.song.clone()
        },
        LanTrack {
            album: Some("Private album".repeat(60)),
            ..f.song.clone()
        },
        LanTrack {
            stable_key: "netease:2".to_owned(),
            ..f.song.clone()
        },
    ] {
        f.sent.clear();
        f.request(
            "host",
            queue_edit("INITIAL", vec![f.song.clone(), bad], 0, Some(0)),
        );
        assert!(f.room.snapshot().queue.is_none());
        let errors = f.messages("LAN_ERROR");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].1.code.as_deref(), Some("SOURCE"));
        assert_eq!(errors[0].1.intent.as_deref(), Some("QUEUE_EDIT"));
    }
}
