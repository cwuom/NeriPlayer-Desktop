use std::{collections::HashMap, fmt};

use base64::{
    alphabet,
    engine::{general_purpose, DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
    Engine,
};
use uuid::Uuid;

use crate::{
    codec,
    model::{base36, LanMessage, LanQueueAck, LanQueueChunk, LanQueueState},
};

pub const MAX_BYTES: usize = 2 * 1024 * 1024;
pub const CHUNK_BYTES: usize = 32 * 1024;
pub const MAX_CHUNKS: usize = 64;
pub const MAX_ENTRIES: usize = 2_000;
const IDLE_TIMEOUT_MS: f64 = 15_000.0;

#[derive(Debug)]
pub enum TransferError {
    InvalidType,
    QueueLimit,
    Encode(serde_json::Error),
}

impl fmt::Display for TransferError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidType => formatter.write_str("INVALID"),
            Self::QueueLimit => formatter.write_str("QUEUE_LIMIT"),
            Self::Encode(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for TransferError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Encode(error) => Some(error),
            _ => None,
        }
    }
}

pub fn frames(message: &LanMessage) -> Result<Vec<LanMessage>, TransferError> {
    let kind = match message.r#type.as_str() {
        "LAN_QUEUE_EDIT" => "EDIT",
        "LAN_QUEUE_STATE" => "STATE",
        _ => return Err(TransferError::InvalidType),
    };
    let payload = checked_payload(message)?;
    if payload.len() <= codec::MAX_BYTES {
        return Ok(vec![message.clone()]);
    }
    let transfer_id = Uuid::new_v4().to_string();
    let byte_length = payload.len() as i32;
    let count = payload.len().div_ceil(CHUNK_BYTES) as i32;
    Ok(payload
        .as_bytes()
        .chunks(CHUNK_BYTES)
        .enumerate()
        .map(|(index, part)| LanMessage {
            queue_chunk: Some(LanQueueChunk {
                transfer_id: transfer_id.clone(),
                kind: kind.into(),
                index: index as i32,
                count,
                byte_length,
                data: general_purpose::STANDARD.encode(part),
            }),
            ..LanMessage::new("LAN_QUEUE_CHUNK")
        })
        .collect())
}

pub fn validate_initial(queue: &LanQueueState) -> Result<(), TransferError> {
    if queue.entries.len() > MAX_ENTRIES {
        return Err(TransferError::QueueLimit);
    }
    let index = queue
        .entries
        .iter()
        .position(|entry| Some(&entry.id) == queue.current_id.as_ref());
    let mut state = queue.clone();
    state.revision = 1;
    for (offset, entry) in state.entries.iter_mut().enumerate() {
        entry.id = base36((offset + 1) as u64);
    }
    state.current_id = index.map(|index| state.entries[index].id.clone());
    checked_payload(&LanMessage {
        queue_state: Some(state),
        ..LanMessage::new("LAN_QUEUE_STATE")
    })?;
    Ok(())
}

fn checked_payload(message: &LanMessage) -> Result<String, TransferError> {
    if message
        .queue_state
        .as_ref()
        .is_some_and(|state| state.entries.len() > MAX_ENTRIES)
        || message
            .queue_edit
            .as_ref()
            .is_some_and(|edit| edit.tracks.len() > MAX_ENTRIES || edit.ids.len() > MAX_ENTRIES)
    {
        return Err(TransferError::QueueLimit);
    }
    let text = codec::encode(message).map_err(TransferError::Encode)?;
    if text.len() > MAX_BYTES {
        return Err(TransferError::QueueLimit);
    }
    Ok(text)
}

fn valid_transfer_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn decode_chunk(chunk: &LanQueueChunk) -> Option<Vec<u8>> {
    if !valid_transfer_id(&chunk.transfer_id)
        || !matches!(chunk.kind.as_str(), "EDIT" | "STATE")
        || !(1..=MAX_BYTES as i32).contains(&chunk.byte_length)
        || !(1..=MAX_CHUNKS as i32).contains(&chunk.count)
        || !(0..chunk.count).contains(&chunk.index)
        || chunk.count as usize != (chunk.byte_length as usize).div_ceil(CHUNK_BYTES)
        || chunk.data.len() > 4 * CHUNK_BYTES.div_ceil(3)
    {
        return None;
    }
    // Java 接受省略的填充位，但要求已写出的填充完整
    const DECODER: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    if !chunk.data.len().is_multiple_of(4) && chunk.data.contains('=') {
        return None;
    }
    let bytes = DECODER.decode(&chunk.data).ok()?;
    let expected = CHUNK_BYTES.min(chunk.byte_length as usize - chunk.index as usize * CHUNK_BYTES);
    (bytes.len() == expected).then_some(bytes)
}

pub fn valid_chunk(chunk: &LanQueueChunk) -> bool {
    decode_chunk(chunk).is_some()
}

pub fn valid_ack(ack: &LanQueueAck) -> bool {
    valid_transfer_id(&ack.transfer_id) && (0..MAX_CHUNKS as i32).contains(&ack.index)
}

#[derive(Debug, Default, PartialEq)]
pub struct LanQueueReceipt {
    pub ack: Option<LanQueueAck>,
    pub message: Option<LanMessage>,
    pub error: Option<&'static str>,
}

impl LanQueueReceipt {
    fn failure(error: &'static str) -> Self {
        Self {
            error: Some(error),
            ..Self::default()
        }
    }
}

struct Pending {
    header: LanQueueChunk,
    parts: Vec<Option<Vec<u8>>>,
    received: usize,
    last_new_chunk_at: f64,
}

impl Pending {
    fn same_transfer(&self, chunk: &LanQueueChunk) -> bool {
        self.header.transfer_id == chunk.transfer_id
            && self.header.kind == chunk.kind
            && self.header.count == chunk.count
            && self.header.byte_length == chunk.byte_length
    }
}

struct Completed {
    id: String,
    at: f64,
}

impl Completed {
    fn timed_out(&self, now: f64) -> bool {
        now - self.at >= IDLE_TIMEOUT_MS
    }
}

#[derive(Default)]
pub struct LanQueueAssembler {
    pending: HashMap<String, Pending>,
    completed: HashMap<String, Completed>,
    expired: HashMap<String, Completed>,
}

impl LanQueueAssembler {
    pub fn accept(&mut self, peer: &str, chunk: &LanQueueChunk, now: f64) -> LanQueueReceipt {
        self.expire(now);
        let Some(bytes) = decode_chunk(chunk) else {
            return LanQueueReceipt::failure("INVALID");
        };
        if self
            .expired
            .get(peer)
            .is_some_and(|entry| entry.id == chunk.transfer_id)
        {
            return LanQueueReceipt::failure("QUEUE_TIMEOUT");
        }
        let ack = Some(LanQueueAck {
            transfer_id: chunk.transfer_id.clone(),
            index: chunk.index,
        });
        if self
            .completed
            .get(peer)
            .is_some_and(|entry| entry.id == chunk.transfer_id)
        {
            return LanQueueReceipt {
                ack,
                ..LanQueueReceipt::default()
            };
        }
        let transaction = self.pending.entry(peer.into()).or_insert_with(|| Pending {
            header: LanQueueChunk {
                data: String::new(),
                ..chunk.clone()
            },
            parts: vec![None; chunk.count as usize],
            received: 0,
            last_new_chunk_at: now,
        });
        let index = chunk.index as usize;
        if !transaction.same_transfer(chunk)
            || transaction.parts[index]
                .as_ref()
                .is_some_and(|existing| existing != &bytes)
        {
            self.pending.remove(peer);
            return LanQueueReceipt::failure("INVALID");
        }
        if transaction.parts[index].is_none() {
            transaction.parts[index] = Some(bytes);
            transaction.received += 1;
            transaction.last_new_chunk_at = now;
        }
        if transaction.received != chunk.count as usize {
            return LanQueueReceipt {
                ack,
                ..LanQueueReceipt::default()
            };
        }
        let transaction = self.pending.remove(peer).expect("pending transfer");
        let mut payload = Vec::with_capacity(chunk.byte_length as usize);
        for part in transaction.parts {
            payload.extend(part.expect("all chunks received"));
        }
        let expected = if chunk.kind == "EDIT" {
            "LAN_QUEUE_EDIT"
        } else {
            "LAN_QUEUE_STATE"
        };
        let message =
            codec::decode_queue_payload(&String::from_utf8_lossy(&payload)).filter(|message| {
                message.r#type == expected
                    && message.queue_chunk.is_none()
                    && message.queue_ack.is_none()
            });
        if message.is_none() {
            return LanQueueReceipt::failure("INVALID");
        }
        self.completed.insert(
            peer.into(),
            Completed {
                id: chunk.transfer_id.clone(),
                at: now,
            },
        );
        LanQueueReceipt {
            ack,
            message,
            error: None,
        }
    }

    pub fn expire(&mut self, now: f64) {
        self.pending.retain(|peer, transaction| {
            if now - transaction.last_new_chunk_at >= IDLE_TIMEOUT_MS {
                self.expired.insert(
                    peer.clone(),
                    Completed {
                        id: transaction.header.transfer_id.clone(),
                        at: now,
                    },
                );
                return false;
            }
            true
        });
        self.completed.retain(|_, entry| !entry.timed_out(now));
        self.expired.retain(|_, entry| !entry.timed_out(now));
    }

    pub fn remove(&mut self, peer: &str) {
        self.pending.remove(peer);
        self.completed.remove(peer);
        self.expired.remove(peer);
    }

    pub fn clear(&mut self) {
        self.pending.clear();
        self.completed.clear();
        self.expired.clear();
    }
}
