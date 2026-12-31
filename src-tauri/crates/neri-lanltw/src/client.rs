use serde::{Deserialize, Serialize};

use crate::model::{LanMessage, LanQueueEdit, LanQueueEditResult, LanQueueState, LanRoom};
use crate::policy::LAN_AUDIO_NOT_SEEKABLE;
use crate::queue_transfer::LanQueueAssembler;

pub struct LanQueueControlAdmission;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanQueueControlDecision {
    Apply,
    Wait,
    Stale,
}

impl LanQueueControlAdmission {
    pub fn reference(mut message: LanMessage, queue: Option<&LanQueueState>) -> LanMessage {
        if let Some(queue) = queue.filter(|_| Self::requires_queue(&message)) {
            message.queue_revision = Some(queue.revision);
            message.queue_current_id.clone_from(&queue.current_id);
        }
        message
    }

    pub fn decide(message: &LanMessage, queue: Option<&LanQueueState>) -> LanQueueControlDecision {
        use LanQueueControlDecision::{Apply, Stale, Wait};

        let Some(revision) = message.queue_revision else {
            return Apply;
        };
        if !Self::requires_queue(message) {
            return Apply;
        }
        let Some(queue) = queue else {
            return Wait;
        };
        // 队列其它位置的修改不应拖延当前曲目的同步播放
        if queue.current_id == message.queue_current_id
            && queue
                .entries
                .iter()
                .any(|entry| Some(entry.id.as_str()) == queue.current_id.as_deref())
        {
            return Apply;
        }
        if queue.revision < revision {
            return Wait;
        }
        Stale
    }

    fn requires_queue(message: &LanMessage) -> bool {
        match message.r#type.as_str() {
            "LAN_HOST_PLAY" | "LAN_ARM_PLAYBACK" | "SCHEDULED_ACTION" | "LAN_PAUSED_STATE" => true,
            "ROOM_EVENT" => message
                .event
                .as_ref()
                .is_some_and(|event| event.r#type == "LOAD_AUDIO_SOURCE"),
            _ => false,
        }
    }
}

#[derive(Debug)]
pub struct LanQueueAcknowledged<T> {
    pub initial: Option<T>,
    pub edit: Option<LanQueueEdit>,
}

impl<T> Default for LanQueueAcknowledged<T> {
    fn default() -> Self {
        Self {
            initial: None,
            edit: None,
        }
    }
}

#[derive(Debug)]
pub struct LanInitialQueueHandoff<T> {
    initial: Option<T>,
    upload: Option<LanQueueEdit>,
    confirmed_revision: Option<i64>,
    pending: Option<LanQueueEdit>,
    start_sent: bool,
}

impl<T> Default for LanInitialQueueHandoff<T> {
    fn default() -> Self {
        Self {
            initial: None,
            upload: None,
            confirmed_revision: None,
            pending: None,
            start_sent: false,
        }
    }
}

impl<T> LanInitialQueueHandoff<T> {
    pub fn begin(&mut self, playback: T, edit: Option<LanQueueEdit>) {
        self.clear();
        self.initial = Some(playback);
        self.upload = edit;
    }

    pub fn unconfirmed_upload(&self) -> Option<&LanQueueEdit> {
        self.upload
            .as_ref()
            .filter(|_| self.confirmed_revision.is_none())
    }

    pub fn offer(&mut self, edit: LanQueueEdit) -> Option<LanQueueEdit> {
        if self.upload.is_none() {
            return Some(edit);
        }
        self.pending = Some(edit);
        None
    }

    pub fn acknowledge(&mut self, reply: &LanQueueEditResult) -> bool {
        let request_id = self
            .upload
            .as_ref()
            .and_then(|edit| edit.request_id.as_deref());
        if request_id != Some(reply.request_id.as_str()) {
            return false;
        }
        if self.confirmed_revision.is_none() {
            self.confirmed_revision = Some(reply.revision);
            if reply.code.is_some() {
                self.initial = None;
            }
        }
        true
    }

    pub fn take_ready(&mut self, revision: i64) -> LanQueueAcknowledged<T>
    where
        T: Clone,
    {
        if self.upload.is_some() {
            let Some(confirmed) = self.confirmed_revision else {
                return LanQueueAcknowledged::default();
            };
            // 确认和快照分别到达，以实际应用的快照版本为准
            if revision < confirmed {
                return LanQueueAcknowledged::default();
            }
            self.upload = None;
            self.confirmed_revision = None;
        }
        if let Some(mut edit) = self.pending.take() {
            self.clear();
            edit.base_revision = revision;
            return LanQueueAcknowledged {
                edit: Some(edit),
                ..LanQueueAcknowledged::default()
            };
        }
        if self.start_sent {
            return LanQueueAcknowledged::default();
        }
        let Some(playback) = self.initial.as_ref() else {
            return LanQueueAcknowledged::default();
        };
        self.start_sent = true;
        LanQueueAcknowledged {
            initial: Some(playback.clone()),
            ..LanQueueAcknowledged::default()
        }
    }

    pub fn playback_observed(&mut self) {
        self.initial = None;
    }

    pub fn connection_lost(&mut self) {
        self.start_sent = false;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, PartialEq)]
pub enum LanQueueIngressAction {
    Send(LanMessage),
    Dispatch(LanMessage),
}

#[derive(Default)]
pub struct LanQueueIngress {
    transfers: LanQueueAssembler,
}

impl LanQueueIngress {
    /// 让调用方按返回顺序向同一对端发送回执并提交编辑
    pub fn receive(
        &mut self,
        peer: &str,
        message: &LanMessage,
        now: f64,
        is_member: bool,
    ) -> Option<Vec<LanQueueIngressAction>> {
        if message.r#type != "LAN_QUEUE_CHUNK" {
            return None;
        }
        if !is_member {
            return Some(Vec::new());
        }
        let Some(chunk) = &message.queue_chunk else {
            return Some(vec![Self::reject("INVALID")]);
        };
        if chunk.kind != "EDIT" {
            return Some(vec![Self::reject("DENIED")]);
        }
        let receipt = self.transfers.accept(peer, chunk, now);
        if let Some(code) = receipt.error {
            return Some(vec![Self::reject(code)]);
        }
        let mut actions = Vec::with_capacity(2);
        if let Some(ack) = receipt.ack {
            actions.push(LanQueueIngressAction::Send(LanMessage {
                queue_ack: Some(ack),
                ..LanMessage::new("LAN_QUEUE_ACK")
            }));
        }
        if let Some(edit) = receipt.message {
            actions.push(LanQueueIngressAction::Dispatch(edit));
        }
        Some(actions)
    }

    fn reject(code: &str) -> LanQueueIngressAction {
        LanQueueIngressAction::Send(LanMessage {
            code: Some(code.into()),
            ..LanMessage::new("LAN_ERROR")
        })
    }

    pub fn expire(&mut self, now: f64) {
        self.transfers.expire(now);
    }

    pub fn remove(&mut self, peer: &str) {
        self.transfers.remove(peer);
    }

    pub fn clear(&mut self) {
        self.transfers.clear();
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LanSessionState {
    pub phase: String,
    pub room: Option<LanRoom>,
    pub self_id: Option<String>,
    pub hosting: bool,
    pub address: String,
    pub port: i32,
    pub synced: bool,
    pub rtt_ms: f64,
    pub nudge_ms: i32,
    pub error: Option<String>,
    pub preparing: bool,
    pub received_bytes: i64,
    pub total_bytes: i64,
    pub audio_suspended: bool,
    pub pending_playback: Option<bool>,
}

impl Default for LanSessionState {
    fn default() -> Self {
        Self {
            phase: "IDLE".into(),
            room: None,
            self_id: None,
            hosting: false,
            address: String::new(),
            port: 0,
            synced: false,
            rtt_ms: 0.0,
            nudge_ms: 0,
            error: None,
            preparing: false,
            received_bytes: 0,
            total_bytes: 0,
            audio_suspended: false,
            pending_playback: None,
        }
    }
}

impl LanSessionState {
    pub fn active(&self) -> bool {
        self.phase != "IDLE"
    }
}

pub fn can_retry_playback(error: Option<&str>) -> bool {
    matches!(
        error,
        Some(
            "SOURCE"
                | "AUDIO_SUSPENDED"
                | "AUDIO_DURATION"
                | "AUDIO_CONTENT"
                | "LOAD_TIMEOUT"
                | "MEMORY_LIMIT"
                | "FULL_AUDIO_REQUIRED"
                | "AUDIO_FORMAT"
                | "SOURCE_CHANGED"
                | "LOCAL_READ"
                | "LOCAL_STORAGE"
                | "LOCAL_TRANSFER"
                | LAN_AUDIO_NOT_SEEKABLE
        )
    )
}

/// 本机静音时按播放键：房间还在放就只恢复这台设备，房间停着就要让它播起来
pub fn resumes_only_this_device(state: &LanSessionState) -> bool {
    state.audio_suspended && state.room.as_ref().is_some_and(room_plays)
}

fn room_plays(room: &LanRoom) -> bool {
    room.playback.playing || room.playback.play_after_preparation
}

/// 主控报告自然播完；成员的睡眠定时要知道这首是不是队列里的最后一首，还没有队列时不说
pub fn track_finished(
    audio_source: String,
    media_id: String,
    revision: i64,
    queue: Option<&LanQueueState>,
) -> LanMessage {
    LanMessage {
        audio_source: Some(audio_source),
        media_id: Some(media_id),
        revision: Some(revision),
        last_in_playlist: queue.map(at_queue_end),
        ..LanMessage::new("LAN_TRACK_FINISHED")
    }
}

/// 与手机一致：只看位置，列表循环和单曲循环时放完最后一首也算
fn at_queue_end(queue: &LanQueueState) -> bool {
    let last = queue.entries.last();
    last.is_none_or(|last| queue.current_id.as_ref() == Some(&last.id))
}

/// 主控宣布播完的正是房间在放的这首时，返回它是不是队列里的最后一首
pub fn finished_last_in_playlist(room: Option<&LanRoom>, message: &LanMessage) -> Option<bool> {
    let playback = &room?.playback;
    let ended = playback.track.as_ref()?.stable_key.as_str();
    (message.revision == Some(playback.revision) && message.audio_source.as_deref() == Some(ended))
        .then_some(message.last_in_playlist)
        .flatten()
}

pub fn play_pause_intent(state: &LanSessionState, scheduled: bool) -> &'static str {
    let play_requested = state
        .pending_playback
        .unwrap_or_else(|| scheduled || state.room.as_ref().is_some_and(room_plays));
    if play_requested && !state.audio_suspended && !can_retry_playback(state.error.as_deref()) {
        "PAUSE"
    } else {
        "PLAY_PAUSE"
    }
}
