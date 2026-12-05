use base64::{engine::general_purpose::STANDARD, Engine};
use neri_lanltw::{
    codec,
    model::{
        LanMessage, LanQueueAck, LanQueueChunk, LanQueueEdit, LanQueueEntry, LanQueueState,
        LanTrack,
    },
    queue_transfer::{
        self, frames, validate_initial, LanQueueAssembler, TransferError, MAX_BYTES, MAX_CHUNKS,
        MAX_ENTRIES,
    },
};

fn track(id: usize, name: String) -> LanTrack {
    LanTrack {
        stable_key: format!("netease:{id}"),
        channel_id: "netease".into(),
        audio_id: id.to_string(),
        name,
        artist: "Artist".into(),
        duration_ms: 120_000,
        ..LanTrack::default()
    }
}

fn large_state() -> LanMessage {
    let entries: Vec<_> = (1..=MAX_ENTRIES)
        .map(|id| LanQueueEntry {
            id: id.to_string(),
            track: track(id, format!("{}{id}", "歌曲".repeat(32))),
        })
        .collect();
    LanMessage {
        queue_state: Some(LanQueueState {
            revision: 3,
            current_id: Some(entries[1000].id.clone()),
            entries,
            ..LanQueueState::default()
        }),
        ..LanMessage::new("LAN_QUEUE_STATE")
    }
}

fn chunks(message: &LanMessage) -> Vec<LanQueueChunk> {
    frames(message)
        .unwrap()
        .into_iter()
        .map(|frame| {
            let text = codec::encode(&frame).unwrap();
            assert!(text.len() <= codec::MAX_BYTES);
            codec::decode(&text).unwrap().queue_chunk.unwrap()
        })
        .collect()
}

#[test]
fn two_thousand_tracks_fit_frames_and_commit_only_when_complete() {
    let message = large_state();
    let chunks = chunks(&message);
    assert!((2..=MAX_CHUNKS).contains(&chunks.len()));
    let mut receiver = LanQueueAssembler::default();
    let (last, first) = chunks.split_last().unwrap();
    for chunk in first {
        let receipt = receiver.accept("server", chunk, 0.0);
        assert!(receipt.ack.is_some());
        assert!(receipt.error.is_none());
        assert!(receipt.message.is_none());
    }
    assert_eq!(receiver.accept("server", last, 1.0).message, Some(message));
    let duplicate = receiver.accept("server", last, 2.0);
    assert!(duplicate.ack.is_some());
    assert!(duplicate.message.is_none());
}

#[test]
fn out_of_order_chunks_and_identical_duplicates_are_safe() {
    let message = large_state();
    let chunks = chunks(&message);
    let mut receiver = LanQueueAssembler::default();
    let (first, remaining) = chunks.split_last().unwrap();
    assert!(receiver.accept("peer", first, 0.0).message.is_none());
    assert!(receiver.accept("peer", first, 1.0).message.is_none());
    let received = remaining
        .iter()
        .rev()
        .find_map(|chunk| receiver.accept("peer", chunk, 2.0).message);
    assert_eq!(received, Some(message));
}

#[test]
fn peers_cannot_share_partial_transactions_and_conflicting_duplicates_abort() {
    let chunks = chunks(&large_state());
    let (first, rest) = chunks.split_first().unwrap();
    let mut receiver = LanQueueAssembler::default();
    assert!(receiver.accept("a", first, 0.0).message.is_none());
    for chunk in rest {
        assert!(receiver.accept("b", chunk, 1.0).message.is_none());
    }
    let mut bytes = STANDARD.decode(&first.data).unwrap();
    bytes[0] ^= 1;
    let conflicting = LanQueueChunk {
        data: STANDARD.encode(bytes),
        ..first.clone()
    };
    assert_eq!(
        receiver.accept("a", &conflicting, 2.0).error,
        Some("INVALID")
    );
    for chunk in rest {
        assert!(receiver.accept("a", chunk, 3.0).message.is_none());
    }
}

#[test]
fn expired_transfer_cannot_commit_from_its_remaining_chunks() {
    let chunks = chunks(&large_state());
    let (first, rest) = chunks.split_first().unwrap();
    let mut receiver = LanQueueAssembler::default();
    receiver.accept("peer", first, 0.0);
    receiver.expire(15_001.0);
    for chunk in rest {
        let receipt = receiver.accept("peer", chunk, 15_002.0);
        assert!(receipt.message.is_none());
        assert_eq!(receipt.error, Some("QUEUE_TIMEOUT"));
        assert!(receipt.ack.is_none());
    }
}

#[test]
fn progressing_transfer_can_take_longer_than_idle_timeout() {
    let message = large_state();
    let chunks = chunks(&message);
    assert!(chunks.len() > 16);
    let mut receiver = LanQueueAssembler::default();
    let mut received = None;
    for (index, chunk) in chunks.iter().enumerate() {
        let receipt = receiver.accept("peer", chunk, index as f64 * 1000.0);
        assert!(receipt.error.is_none());
        assert!(received.is_none());
        received = receipt.message;
    }
    assert_eq!(received, Some(message));
}

#[test]
fn duplicate_chunks_do_not_keep_an_incomplete_transfer_alive() {
    let chunks = chunks(&large_state());
    let first = &chunks[0];
    let mut receiver = LanQueueAssembler::default();
    receiver.accept("peer", first, 0.0);
    assert!(receiver.accept("peer", first, 14_000.0).ack.is_some());
    let expired = receiver.accept("peer", first, 15_001.0);
    assert_eq!(expired.error, Some("QUEUE_TIMEOUT"));
    assert!(expired.ack.is_none());
}

#[test]
fn transaction_byte_and_track_limits_are_checked_before_splitting() {
    let long = track(1, "中".repeat(MAX_BYTES));
    let normal = track(1, "Song".into());
    for tracks in [vec![long], vec![normal.clone(); MAX_ENTRIES + 1]] {
        let command = LanMessage {
            queue_edit: Some(LanQueueEdit {
                tracks,
                ..LanQueueEdit::new("REPLACE")
            }),
            ..LanMessage::new("LAN_QUEUE_EDIT")
        };
        assert!(matches!(frames(&command), Err(TransferError::QueueLimit)));
    }
    let entries: Vec<_> = (1..=MAX_ENTRIES + 1)
        .map(|id| LanQueueEntry {
            id: id.to_string(),
            track: normal.clone(),
        })
        .collect();
    let queue = LanQueueState {
        current_id: Some(entries[0].id.clone()),
        entries,
        ..LanQueueState::default()
    };
    assert!(matches!(
        validate_initial(&queue),
        Err(TransferError::QueueLimit)
    ));
}

#[test]
fn inline_limit_and_java_base64_acceptance() {
    let mut message = LanMessage {
        name: Some(String::new()),
        ..LanMessage::new("LAN_QUEUE_EDIT")
    };
    let overhead = codec::encode(&message).unwrap().len();
    message.name = Some("a".repeat(codec::MAX_BYTES - overhead));
    assert_eq!(frames(&message).unwrap(), [message.clone()]);
    message.name.as_mut().unwrap().push('a');
    assert!(frames(&message)
        .unwrap()
        .iter()
        .all(|frame| frame.queue_chunk.is_some()));
    for (data, valid) in [
        ("eA==", true),
        ("eA", true),
        ("eB==", true),
        ("eA=", false),
        ("eA===", false),
    ] {
        let chunk = LanQueueChunk {
            transfer_id: "sample".into(),
            kind: "EDIT".into(),
            index: 0,
            count: 1,
            byte_length: 1,
            data: data.into(),
        };
        assert_eq!(queue_transfer::valid_chunk(&chunk), valid, "{data}");
    }
    assert!(queue_transfer::valid_ack(&LanQueueAck {
        transfer_id: "good-id".into(),
        index: 63
    }));
    assert!(!queue_transfer::valid_ack(&LanQueueAck {
        transfer_id: "bad_id".into(),
        index: 0
    }));
}
