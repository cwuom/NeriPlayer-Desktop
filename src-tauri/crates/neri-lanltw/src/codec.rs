use std::collections::HashSet;

use crate::{
    model::{kotlin_len, LanMember, LanMessage, LanRoom},
    queue_transfer,
};

pub const MAX_BYTES: usize = 64 * 1024;

pub fn encode(message: &LanMessage) -> serde_json::Result<String> {
    if !finite(message) {
        return Err(serde::ser::Error::custom("non-finite LAN message number"));
    }
    serde_json::to_string(message)
}

pub fn decode(text: &str) -> Option<LanMessage> {
    if text.len() > MAX_BYTES {
        return None;
    }
    decoded(text)
}

pub fn decode_queue_payload(text: &str) -> Option<LanMessage> {
    if text.len() > queue_transfer::MAX_BYTES {
        return None;
    }
    decoded(text).filter(|message| {
        matches!(
            message.r#type.as_str(),
            "LAN_QUEUE_EDIT" | "LAN_QUEUE_STATE"
        )
    })
}

fn decoded(text: &str) -> Option<LanMessage> {
    let message = serde_json::from_str(text).ok()?;
    (finite(&message) && valid_queue(&message)).then_some(message)
}

pub fn valid_queue_request_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

pub(crate) fn valid_entry_id(id: &str) -> bool {
    (1..=13).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase())
}

fn valid_queue_result(message: &LanMessage) -> bool {
    match &message.queue_edit_result {
        Some(result) => {
            valid_queue_request_id(&result.request_id)
                && result.revision >= 0
                && result
                    .code
                    .as_ref()
                    .is_none_or(|code| (1..=64).contains(&kotlin_len(code)))
        }
        None => message.r#type != "LAN_QUEUE_EDIT_RESULT",
    }
}

fn valid_queue(message: &LanMessage) -> bool {
    if !valid_queue_result(message)
        || !message
            .queue_chunk
            .as_ref()
            .is_none_or(queue_transfer::valid_chunk)
        || !message
            .queue_ack
            .as_ref()
            .is_none_or(queue_transfer::valid_ack)
    {
        return false;
    }
    if let Some(state) = &message.queue_state {
        let mut ids = HashSet::with_capacity(state.entries.len().min(queue_transfer::MAX_ENTRIES));
        if state.revision < 0
            || state.entries.len() > queue_transfer::MAX_ENTRIES
            || !(0..=2).contains(&state.repeat_mode)
            || !state
                .entries
                .iter()
                .all(|entry| valid_entry_id(&entry.id) && ids.insert(entry.id.as_str()))
        {
            return false;
        }
        match &state.current_id {
            Some(id) if !ids.contains(id.as_str()) => return false,
            None if !ids.is_empty() => return false,
            _ => {}
        }
    }
    message.queue_edit.as_ref().is_none_or(|edit| {
        (1..=32).contains(&kotlin_len(&edit.r#type))
            && edit.base_revision >= 0
            && edit.tracks.len() <= queue_transfer::MAX_ENTRIES
            && edit.ids.len() <= queue_transfer::MAX_ENTRIES
            && edit.ids.iter().all(|id| valid_entry_id(id))
            && edit.target_id.as_deref().is_none_or(valid_entry_id)
            && edit.anchor_id.as_deref().is_none_or(valid_entry_id)
            && edit
                .request_id
                .as_deref()
                .is_none_or(valid_queue_request_id)
    })
}

fn finite(message: &LanMessage) -> bool {
    [
        message.t0,
        message.t1,
        message.t2,
        message.client_rtt,
        message.client_compensation_ms,
        message.client_nudge_ms,
        message.track_time_seconds,
        message.server_time_to_execute,
        message.buffered_until_seconds,
    ]
    .into_iter()
    .flatten()
    .all(f64::is_finite)
        && message.volume.is_none_or(f32::is_finite)
        && message.room.as_ref().is_none_or(finite_room)
        && message.event.as_ref().is_none_or(|event| {
            event.track_time_seconds.is_none_or(f64::is_finite)
                && event.room.as_ref().is_none_or(finite_room)
                && event.clients.iter().all(finite_member)
        })
        && message
            .scheduled_action
            .as_ref()
            .is_none_or(|action| action.track_time_seconds.is_finite())
}

fn finite_room(room: &LanRoom) -> bool {
    room.volume.is_finite()
        && room.playback.position_seconds.is_finite()
        && room.playback.execute_at_ms.is_finite()
        && room.members.iter().all(finite_member)
}

fn finite_member(member: &LanMember) -> bool {
    member.volume.is_finite() && member.rtt_ms.is_finite()
}

pub fn valid_probe(message: &LanMessage) -> bool {
    message.t0.is_some()
        && message.probe_group_id.is_some()
        && matches!(message.probe_group_index, Some(0 | 1))
}
