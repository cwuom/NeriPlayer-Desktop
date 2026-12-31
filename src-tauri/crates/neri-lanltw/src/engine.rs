use std::collections::HashSet;
use std::mem;

use crate::codec::valid_queue_request_id;
use crate::model::{
    kotlin_len, kotlin_whitespace, LanAction, LanFileResource, LanMember, LanMessage,
    LanPermissions, LanPlayback, LanQueueEdit, LanQueueEditResult, LanQueueState, LanRoom,
    LanRoomEvent, LanStreamResource, LanTrack, LAN_PROTOCOL_VERSION,
};
use crate::policy::{LanRoomPolicy, LAN_AUDIO_NOT_SEEKABLE, LAN_SYNC_CLOCK};
use crate::room_queue::{LanQueueChange, LanRoomQueue};
use crate::schedule::LanSchedule;
use crate::timing::{LanAudioTransferBudget, LanPeerLiveness, LanPeerStatus, LanPeerTiming};

const SOURCE_TIMEOUT_MS: f64 = 45_000.0;
const PREPARATION_TIMEOUT_MS: f64 = 30_000.0;
const PEER_SILENCE_MS: f64 = 60_000.0;
const RELAY_RENEWAL_COOLDOWN_MS: f64 = 60_000.0;
const TRANSFER_BROADCAST_INTERVAL_MS: f64 = 250.0;
const PRESENTATION_MAX_BYTES: i64 = 8 * 1024 * 1024;

pub trait LanClock {
    fn now_ms(&self) -> f64;
}

impl<F: Fn() -> f64> LanClock for F {
    fn now_ms(&self) -> f64 {
        self()
    }
}

/// 没有声音的成员不参与起播：只跳过这一次，或者一直跳过，直到它自己恢复
#[derive(Clone, Copy, PartialEq)]
enum Silence {
    None,
    ThisStart,
    UntilResumed,
}

struct Peer {
    member: LanMember,
    timing: LanPeerTiming,
    seen: f64,
    liveness: LanPeerLiveness,
    silence: Silence,
}

impl Peer {
    fn silent(&self) -> bool {
        self.silence != Silence::None
    }

    /// 起播不等静音的成员，界面上也不该写着“正在等待”它
    fn displayed_member(&self) -> LanMember {
        let silent = self.silent();
        LanMember {
            ready: silent || self.member.ready,
            output_ready: silent || self.member.output_ready,
            ..self.member.clone()
        }
    }
}

struct Preparation {
    track: LanTrack,
    position: f64,
    playing: bool,
    generation: i64,
    deadline: f64,
    ready_members: HashSet<String>,
    output_ready_members: HashSet<String>,
    armed: bool,
    created_at: f64,
    transfer_budget: Option<LanAudioTransferBudget>,
}

impl Preparation {
    fn new(
        track: LanTrack,
        position: f64,
        playing: bool,
        generation: i64,
        deadline: f64,
        created_at: f64,
    ) -> Self {
        Self {
            track,
            position,
            playing,
            generation,
            deadline,
            ready_members: HashSet::new(),
            output_ready_members: HashSet::new(),
            armed: false,
            created_at,
            transfer_budget: None,
        }
    }

    fn expired(&self, now: f64) -> bool {
        now >= self
            .transfer_budget
            .as_ref()
            .map_or(self.deadline, LanAudioTransferBudget::deadline)
    }

    fn complete_transfer_expired(&self, clock: &impl LanClock) -> bool {
        self.transfer_budget.is_some() && self.expired(clock.now_ms())
    }
}

struct InitialQueueCommit {
    result: LanQueueEditResult,
    current_id: Option<String>,
}

pub struct LanRoomEngine<C: LanClock> {
    room_id: String,
    room_name: String,
    clock: C,
    // 成员的加入顺序决定广播和超时离房的顺序
    peers: Vec<Peer>,
    permissions: LanPermissions,
    global_volume: f32,
    host_established: bool,
    playback: LanPlayback,
    awaiting_source: Option<Preparation>,
    loading: Option<Preparation>,
    revision: i64,
    current_stream: Option<LanStreamResource>,
    current_presentation: Option<LanFileResource>,
    source_failure: Option<String>,
    last_relay_renewal: Option<(String, f64)>,
    queue: LanRoomQueue,
    initial_queue_commit: Option<InitialQueueCommit>,
    last_transfer_broadcast_at: f64,
    outbox: Vec<(String, LanMessage)>,
}

impl<C: LanClock> LanRoomEngine<C> {
    pub fn new(
        room_id: impl Into<String>,
        room_name: impl Into<String>,
        clock: C,
        initial_permissions: LanPermissions,
    ) -> Self {
        Self {
            room_id: room_id.into(),
            room_name: room_name.into(),
            clock,
            peers: Vec::new(),
            permissions: initial_permissions,
            global_volume: 1.0,
            host_established: false,
            playback: LanPlayback::default(),
            awaiting_source: None,
            loading: None,
            revision: 0,
            current_stream: None,
            current_presentation: None,
            source_failure: None,
            last_relay_renewal: None,
            queue: LanRoomQueue::default(),
            initial_queue_commit: None,
            last_transfer_broadcast_at: f64::NEG_INFINITY,
            outbox: Vec::new(),
        }
    }

    pub fn snapshot(&self) -> LanRoom {
        LanRoom {
            id: self.room_id.clone(),
            name: self.room_name.clone(),
            members: self.peers.iter().map(Peer::displayed_member).collect(),
            permissions: self.permissions,
            volume: self.global_volume,
            playback: self.displayed_playback(),
            queue: self.queue.state().cloned(),
        }
    }

    pub fn room_id(&self) -> &str {
        &self.room_id
    }

    pub fn initial_queue_result(&self, request_id: &str) -> Option<LanQueueEditResult> {
        if let Some(commit) = &self.initial_queue_commit {
            if commit.result.request_id == request_id {
                return Some(commit.result.clone());
            }
        }
        self.queue.state().map(|state| LanQueueEditResult {
            request_id: request_id.to_owned(),
            revision: state.revision,
            code: Some("STALE".to_owned()),
        })
    }

    pub fn initial_queue_commit_current_id(&self) -> Option<&str> {
        self.initial_queue_commit.as_ref()?.current_id.as_deref()
    }

    pub fn take_outbox(&mut self) -> Vec<(String, LanMessage)> {
        mem::take(&mut self.outbox)
    }

    pub fn join(&mut self, id: &str, name: &str, host: bool, initial_volume: f32) -> bool {
        if self.peers.len() >= 16 || kotlin_len(name) > 24 || name.chars().all(kotlin_whitespace) {
            return false;
        }
        if host && self.host_id().is_some() {
            return false;
        }
        let volume = LanRoomPolicy::volume(Some(initial_volume)).unwrap_or(0.0);
        let peer = Peer {
            member: LanMember {
                id: id.to_owned(),
                name: name.to_owned(),
                host,
                volume,
                ..LanMember::default()
            },
            seen: self.clock.now_ms(),
            timing: LanPeerTiming::default(),
            liveness: LanPeerLiveness::new(PEER_SILENCE_MS),
            silence: Silence::None,
        };
        if let Some(index) = self.peer_index(id) {
            self.peers[index] = peer;
        } else {
            self.peers.push(peer);
        }
        if host && !self.host_established {
            self.global_volume = volume;
            self.host_established = true;
        }
        self.send(
            id,
            LanMessage {
                protocol_version: LAN_PROTOCOL_VERSION,
                client_id: Some(id.to_owned()),
                room: Some(self.snapshot()),
                ..LanMessage::new("WELCOME")
            },
        );
        self.send_queue(id);
        self.prepare_joined_playback();
        true
    }

    pub fn leave(&mut self, id: &str) {
        let Some(index) = self.peer_index(id) else {
            return;
        };
        self.peers.remove(index);
        let current = self.displayed_playback();
        if let Some(track) = current.track.clone() {
            let position = self.control_position(&current);
            self.revision = self.revision.wrapping_add(1);
            self.hold(track, position, self.revision);
        } else {
            self.loading = None;
            self.awaiting_source = None;
        }
        self.broadcast_state();
    }

    pub fn observe(&mut self, id: &str, rtt: Option<f64>, compensation: Option<f64>) {
        let Some(index) = self.peer_index(id) else {
            return;
        };
        let peer = &mut self.peers[index];
        peer.seen = self.clock.now_ms();
        peer.timing.report_rtt(rtt);
        peer.timing.report_compensation(compensation);
        peer.member.rtt_ms = peer.timing.rtt();
    }

    pub fn request(&mut self, id: &str, message: LanMessage) {
        let Some(index) = self.peer_index(id) else {
            return;
        };
        self.peers[index].seen = self.clock.now_ms();
        let host = self.peers[index].member.host;
        match message.r#type.as_str() {
            "LAN_STREAM_PUBLISHED"
            | "LAN_STREAM_FAILED"
            | "LAN_RENEW_STREAM"
            | "LAN_TRACK_FINISHED"
            | "LAN_SOURCE_PREPARING"
            | "LAN_PRESENTATION_PUBLISHED"
                if !host =>
            {
                self.reject(id, "DENIED");
            }
            "LAN_STREAM_PUBLISHED" => self.stream_published(message),
            "LAN_STREAM_FAILED" => self.stream_failed(&message),
            "LAN_RENEW_STREAM" => self.renew_stream(&message),
            "LAN_TRACK_FINISHED" => self.stream_finished(message),
            "LAN_SOURCE_PREPARING" => self.source_preparing(&message),
            "LAN_PRESENTATION_PUBLISHED" => self.presentation_published(message),
            "LAN_QUEUE_EDIT" => self.request_queue_edit(id, host, message),
            "LAN_TRANSFER_PROGRESS" => self.transfer_progress(index, &message),
            "PLAY" => self.request_play(index, host, message),
            "PAUSE" => self.request_pause(id, host),
            "SYNC" => self.sync(index, &message),
            "AUDIO_SOURCE_READY" => self.ready(index, &message),
            "LAN_OUTPUT_READY" => self.output_ready(index, &message),
            "LAN_LOAD_FAILED" => self.load_failed(index, &message),
            "LAN_REQUEST_STEP" => self.request_step(id, host, &message),
            _ => self.configure(id, host, message),
        }
    }

    pub fn tick(&mut self) -> Vec<String> {
        let now = self.clock.now_ms();
        let mut expired = Vec::new();
        for peer in &mut self.peers {
            match peer.liveness.check(now, peer.seen) {
                LanPeerStatus::Probe => self
                    .outbox
                    .push((peer.member.id.clone(), LanMessage::new("LIVENESS_PING"))),
                LanPeerStatus::Expired => expired.push(peer.member.id.clone()),
                LanPeerStatus::Healthy => {}
            }
        }
        for id in &expired {
            self.leave(id);
        }
        if let Some(pending) = self.pending_preparation() {
            if pending.expired(self.clock.now_ms()) {
                self.fail(pending.track.clone(), pending.position, "LOAD_TIMEOUT");
            }
        }
        self.broadcast_state();
        expired
    }

    fn peer_index(&self, id: &str) -> Option<usize> {
        self.peers.iter().position(|peer| peer.member.id == id)
    }

    fn host_id(&self) -> Option<&str> {
        self.peers
            .iter()
            .find(|peer| peer.member.host)
            .map(|peer| peer.member.id.as_str())
    }

    fn participants(&self) -> impl Iterator<Item = &Peer> {
        self.peers.iter().filter(|peer| !peer.silent())
    }

    fn pending_preparation(&self) -> Option<&Preparation> {
        self.awaiting_source.as_ref().or(self.loading.as_ref())
    }

    fn pending_preparation_mut(&mut self) -> Option<&mut Preparation> {
        self.awaiting_source.as_mut().or(self.loading.as_mut())
    }

    fn displayed_playback(&self) -> LanPlayback {
        self.pending_preparation().map_or_else(
            || self.playback.clone(),
            |pending| LanPlayback {
                track: Some(pending.track.clone()),
                position_seconds: pending.position,
                revision: pending.generation,
                preparing: true,
                play_after_preparation: pending.playing,
                ..LanPlayback::default()
            },
        )
    }

    fn prepare_joined_playback(&mut self) {
        if let Some(pending) = &self.loading {
            self.restart_loading(pending.track.clone(), pending.position, pending.playing);
        } else if self.playback.playing {
            let track = self.playback.track.clone().expect("playing track");
            self.restart_loading(track, self.control_position(&self.playback), true);
        } else {
            self.broadcast_state();
        }
    }

    fn request_play(&mut self, index: usize, host: bool, mut message: LanMessage) {
        let id = &self.peers[index].member.id.clone();
        let current = self.displayed_playback();
        let intent = message
            .intent
            .clone()
            .unwrap_or_else(|| "PLAY_PAUSE".to_owned());
        if matches!(intent.as_str(), "START" | "START_PAUSED") {
            self.request_initial_playback(id, host, &current, message);
            return;
        }
        if self.rejoins_playing_room(index, &intent, &current) {
            return;
        }
        if intent == "RETRY" {
            message.intent = Some("PLAY_PAUSE".to_owned());
        }
        let decision = LanRoomPolicy::play(
            host,
            self.permissions,
            &current,
            self.control_position(&current),
            &message,
        );
        if let Some(error) = decision.error {
            self.reject(id, error);
            return;
        }
        let track = decision.track.expect("accepted track");
        if intent == "NEXT" && !self.select_queue_track(&track, host) {
            self.reject(id, "SOURCE");
            return;
        }
        self.apply_play_intent(id, &intent, track, decision.position);
    }

    /// 静音的成员按播放就是恢复了声音；房间还在放时带上它重新对齐，和“重新同步”一样不需要播放权限
    fn rejoins_playing_room(&mut self, index: usize, intent: &str, current: &LanPlayback) -> bool {
        if !matches!(intent, "PLAY_PAUSE" | "RETRY") || !self.returns_from_silence(index) {
            return false;
        }
        self.prepare_joined_playback();
        current.playing || current.play_after_preparation
    }

    fn returns_from_silence(&mut self, index: usize) -> bool {
        mem::replace(&mut self.peers[index].silence, Silence::None) != Silence::None
    }

    fn request_initial_playback(
        &mut self,
        id: &str,
        host: bool,
        current: &LanPlayback,
        mut message: LanMessage,
    ) {
        if !host || current.track.is_some() {
            self.reject(id, "DENIED");
            return;
        }
        if !self.matches_initial_selection(&message) {
            self.reject(id, "STALE");
            return;
        }
        let playing = message.intent.as_deref() == Some("START");
        message.intent = Some("NEXT".to_owned());
        let decision = LanRoomPolicy::play(true, self.permissions, current, 0.0, &message);
        let Some(track) = decision.track else {
            self.reject(id, decision.error.unwrap_or("SOURCE"));
            return;
        };
        let position = LanRoomPolicy::initial_position(&track, message.track_time_seconds);
        self.request_host_stream(id, track, position, playing);
    }

    fn matches_initial_selection(&self, message: &LanMessage) -> bool {
        let Some(expected_revision) = message.queue_revision else {
            return true;
        };
        let Some(queue) = self.queue.state() else {
            return expected_revision == 0 && message.queue_current_id.is_none();
        };
        queue.revision >= expected_revision
            && self.queue.current_entry().is_some_and(|selected| {
                Some(selected.id.as_str()) == message.queue_current_id.as_deref()
                    && Some(selected.track.stable_key.as_str())
                        == message
                            .track
                            .as_ref()
                            .map(|track| track.stable_key.as_str())
            })
    }

    fn apply_play_intent(&mut self, id: &str, intent: &str, track: LanTrack, position: f64) {
        if matches!(intent, "PLAY_PAUSE" | "RETRY") {
            if let Some(pending) = self.pending_preparation_mut() {
                if !pending.playing {
                    pending.playing = true;
                    self.broadcast_state();
                }
                return;
            }
        }
        let playing = intent != "SEEK"
            || self
                .pending_preparation()
                .map_or(self.playback.playing, |pending| pending.playing);
        if matches!(intent, "PLAY_PAUSE" | "SEEK")
            && self.awaiting_source.is_none()
            && self.current_stream.is_some()
        {
            if intent == "SEEK" || !self.playback.playing {
                self.restart_loading(track, position, playing);
            }
            return;
        }
        self.request_host_stream(id, track, position, playing);
    }

    fn request_host_stream(&mut self, id: &str, track: LanTrack, position: f64, playing: bool) {
        let Some(owner) = self.host_id().map(str::to_owned) else {
            self.reject(id, "STALE");
            return;
        };
        self.revision = self.revision.wrapping_add(1);
        let pending = Preparation::new(
            track.clone(),
            position,
            playing,
            self.revision,
            self.clock.now_ms() + SOURCE_TIMEOUT_MS,
            self.clock.now_ms(),
        );
        self.hold(track.clone(), position, pending.generation);
        self.current_stream = None;
        self.current_presentation = None;
        self.awaiting_source = Some(pending);
        self.source_failure = None;
        self.broadcast_state();
        self.send(
            &owner,
            LanMessage {
                track: Some(track),
                load_generation: Some(self.revision),
                ..LanMessage::new("LAN_HOST_PLAY")
            },
        );
    }

    fn awaited_publication(&self, message: &LanMessage) -> Option<&Preparation> {
        self.awaiting_source
            .as_ref()
            .filter(|pending| Some(pending.generation) == message.load_generation)
    }

    fn stream_published(&mut self, message: LanMessage) {
        let Some(pending) = self.awaited_publication(&message) else {
            return;
        };
        if pending.complete_transfer_expired(&self.clock) {
            self.fail(pending.track.clone(), pending.position, "LOAD_TIMEOUT");
            return;
        }
        let stream = message.stream_resource.filter(|stream| {
            stream.valid() && (stream.sha256.is_none() || stream.complete_file().is_some())
        });
        let Some(mut stream) = stream else {
            self.fail(
                pending.track.clone(),
                pending.position,
                "FULL_AUDIO_REQUIRED",
            );
            return;
        };
        self.current_presentation = stream.presentation.take().filter(valid_presentation);
        self.current_stream = Some(stream);
        let mut pending = self.awaiting_source.take().expect("awaited publication");
        pending.deadline = self.buffering_deadline();
        self.start_loading(pending);
    }

    fn start_loading(&mut self, mut pending: Preparation) {
        self.awaiting_source = None;
        pending.transfer_budget = self
            .current_stream
            .as_ref()
            .and_then(LanStreamResource::complete_file)
            .map(|complete| {
                for peer in &mut self.peers {
                    peer.member.received_bytes = 0;
                    peer.member.total_bytes = complete.byte_length;
                }
                LanAudioTransferBudget::new(
                    self.clock.now_ms(),
                    self.participants().map(|peer| peer.member.id.clone()),
                )
            });
        let load = self.load_message(&pending);
        self.loading = Some(pending);
        self.send_to_participants(load);
        self.broadcast_state();
    }

    fn restart_loading(&mut self, track: LanTrack, position: f64, playing: bool) {
        self.revision = self.revision.wrapping_add(1);
        let pending = Preparation::new(
            track.clone(),
            position,
            playing,
            self.revision,
            self.buffering_deadline(),
            self.clock.now_ms(),
        );
        self.hold(track, position, pending.generation);
        self.source_failure = None;
        self.start_loading(pending);
    }

    fn buffering_deadline(&self) -> f64 {
        self.clock.now_ms() + PREPARATION_TIMEOUT_MS
    }

    fn source_preparing(&mut self, message: &LanMessage) {
        let Some(pending) = self.awaited_publication(message) else {
            return;
        };
        if message.complete_audio != Some(true) || pending.transfer_budget.is_some() {
            return;
        }
        let budget =
            LanAudioTransferBudget::new(pending.created_at, self.host_id().map(str::to_owned));
        if let Some(pending) = &mut self.awaiting_source {
            pending.transfer_budget = Some(budget);
        }
    }

    fn transfer_progress(&mut self, peer_index: usize, message: &LanMessage) {
        let peer = &self.peers[peer_index].member;
        let source = self.awaiting_source.is_some();
        let matches_transfer = if source {
            peer.host && message.media_id.is_none()
        } else {
            self.current_stream
                .as_ref()
                .is_some_and(|stream| stream.sha256.is_some())
                && self.matches_current_stream(message)
        };
        if !matches_transfer {
            return;
        }
        let (Some(bytes), Some(total)) = (message.received_bytes, message.total_bytes) else {
            return;
        };
        let Some(pending) = self.awaiting_source.as_mut().or(self.loading.as_mut()) else {
            return;
        };
        if pending.armed || message.load_generation != Some(pending.generation) {
            return;
        }
        let Some(budget) = &mut pending.transfer_budget else {
            return;
        };
        if !budget.report(&peer.id, bytes, total, self.clock.now_ms()) {
            return;
        }
        let peer = &mut self.peers[peer_index].member;
        peer.received_bytes = bytes;
        peer.total_bytes = total;
        let now = self.clock.now_ms();
        if now - self.last_transfer_broadcast_at < TRANSFER_BROADCAST_INTERVAL_MS {
            return;
        }
        self.last_transfer_broadcast_at = now;
        self.broadcast_state();
    }

    fn stream_failed(&mut self, message: &LanMessage) {
        if let Some(pending) = self.awaited_publication(message) {
            self.fail(
                pending.track.clone(),
                pending.position,
                stream_error(message.code.as_deref()),
            );
            return;
        }
        let Some(plan) = self.published_playback(message) else {
            return;
        };
        let position = self.control_position(&plan);
        if let Some(track) = plan.track {
            self.fail(track, position, stream_error(message.code.as_deref()));
        }
    }

    fn renew_stream(&mut self, message: &LanMessage) {
        let Some(plan) = self.published_playback(message) else {
            return;
        };
        let position = self.control_position(&plan);
        let Some(track) = plan.track else {
            return;
        };
        let now = self.clock.now_ms();
        if self.last_relay_renewal.as_ref().is_some_and(|(key, at)| {
            key == &track.stable_key && now - at < RELAY_RENEWAL_COOLDOWN_MS
        }) {
            self.fail(track, position, "SOURCE_CHANGED");
            return;
        }
        self.last_relay_renewal = Some((track.stable_key.clone(), now));
        let owner = self.host_id().expect("host publication").to_owned();
        let playing = self
            .loading
            .as_ref()
            .map_or(plan.playing, |pending| pending.playing);
        self.request_host_stream(&owner, track, position, playing);
    }

    fn presentation_published(&mut self, message: LanMessage) {
        let Some(plan) = self.published_playback(&message) else {
            return;
        };
        let Some(resource) = message.presentation_resource.filter(valid_presentation) else {
            return;
        };
        self.current_presentation = Some(resource.clone());
        self.broadcast(LanMessage {
            track: plan.track,
            media_id: message.media_id,
            presentation_resource: Some(resource),
            ..LanMessage::new("LAN_PRESENTATION")
        });
    }

    fn published_playback(&self, message: &LanMessage) -> Option<LanPlayback> {
        (self.awaiting_source.is_none() && self.matches_current_stream(message))
            .then(|| self.displayed_playback())
    }

    fn stream_finished(&mut self, message: LanMessage) {
        let Some(plan) = self.published_playback(&message) else {
            return;
        };
        if !plan.playing || message.revision != Some(plan.revision) {
            return;
        }
        let Some(track) = &plan.track else {
            return;
        };
        if message.audio_source.as_deref() != Some(track.stable_key.as_str()) {
            return;
        }
        if let Some(last) = message.last_in_playlist {
            self.broadcast(LanMessage {
                audio_source: Some(track.stable_key.clone()),
                media_id: message.media_id,
                revision: Some(plan.revision),
                last_in_playlist: Some(last),
                ..LanMessage::new("LAN_TRACK_BOUNDARY")
            });
        }
        if !self.advance_after_end(message.track, &plan) {
            self.revision = self.revision.wrapping_add(1);
            self.publish_plan(track.clone(), 0.0, false, self.revision, false);
        }
    }

    fn advance_after_end(&mut self, next: Option<LanTrack>, plan: &LanPlayback) -> bool {
        let entry = self.queue.next_after_end();
        let target = if self.queue.state().is_some() {
            entry.map(|entry| entry.track.clone())
        } else {
            next
        };
        let Some(target) = target else {
            return false;
        };
        let Some(owner) = self.host_id().map(str::to_owned) else {
            return false;
        };
        let decision = LanRoomPolicy::play(
            true,
            self.permissions,
            plan,
            0.0,
            &LanMessage {
                intent: Some("NEXT".to_owned()),
                track: Some(target),
                ..LanMessage::new("PLAY")
            },
        );
        let Some(track) = decision.track else {
            return false;
        };
        if let (Some(entry), Some(state)) = (entry, self.queue.state()) {
            let edit = LanQueueEdit {
                r#type: "SELECT".to_owned(),
                base_revision: state.revision,
                target_id: Some(entry.id.clone()),
                ..LanQueueEdit::default()
            };
            // 选择没提交时房间仍停在旧条目，此时起播会让下一次播完又算出同一首
            if self.queue.edit(&edit, true, true).state.is_none() {
                return false;
            }
            self.broadcast_queue();
        }
        self.request_host_stream(&owner, track, 0.0, true);
        true
    }

    fn load_message(&self, pending: &Preparation) -> LanMessage {
        LanMessage {
            event: Some(LanRoomEvent {
                r#type: "LOAD_AUDIO_SOURCE".to_owned(),
                track: Some(pending.track.clone()),
                track_time_seconds: Some(pending.position),
                load_generation: Some(pending.generation),
                revision: Some(pending.generation),
                stream_resource: self.current_stream.clone(),
                ..LanRoomEvent::default()
            }),
            presentation_resource: self.current_presentation.clone(),
            ..LanMessage::new("ROOM_EVENT")
        }
    }

    fn request_step(&mut self, id: &str, host: bool, message: &LanMessage) {
        if !host && !self.permissions.seek {
            self.reject(id, "DENIED");
            return;
        }
        let current = self.displayed_playback();
        if message.audio_source.as_deref()
            != current
                .track
                .as_ref()
                .map(|track| track.stable_key.as_str())
        {
            self.reject(id, "STALE");
            return;
        }
        if !matches!(message.track_time_seconds, Some(-1.0 | 1.0)) {
            self.reject(id, "INVALID");
            return;
        }
        let Some(owner) = self.host_id().map(str::to_owned) else {
            self.reject(id, "STALE");
            return;
        };
        self.send(
            &owner,
            LanMessage {
                track_time_seconds: message.track_time_seconds,
                ..LanMessage::new("LAN_HOST_STEP")
            },
        );
    }

    fn request_pause(&mut self, id: &str, host: bool) {
        if !host && !self.permissions.play_pause {
            self.reject(id, "DENIED");
            return;
        }
        let current = self.displayed_playback();
        let Some(track) = &current.track else {
            return;
        };
        let position = self.control_position(&current);
        self.revision = self.revision.wrapping_add(1);
        self.hold(track.clone(), position, self.revision);
        self.broadcast_state();
    }

    fn request_queue_edit(&mut self, id: &str, host: bool, message: LanMessage) {
        let Some(edit) = message.queue_edit else {
            self.reject(id, "INVALID");
            return;
        };
        let previous = self.displayed_playback();
        let result = self.queue.edit(&edit, host, self.permissions.seek);
        if let Some(error) = result.error {
            self.acknowledge_queue_edit(
                id,
                &edit,
                self.queue.state().map_or(0, |state| state.revision),
                Some(error),
            );
            self.send(
                id,
                LanMessage {
                    code: Some(error.to_owned()),
                    intent: Some("QUEUE_EDIT".to_owned()),
                    ..LanMessage::new("LAN_ERROR")
                },
            );
            self.send_queue(id);
            return;
        }
        if let Some(state) = &result.state {
            self.apply_queue_change(id, &edit, &result, state, &previous);
            self.acknowledge_queue_edit(id, &edit, state.revision, None);
        }
    }

    fn acknowledge_queue_edit(
        &mut self,
        id: &str,
        edit: &LanQueueEdit,
        revision: i64,
        code: Option<&str>,
    ) {
        let Some(request_id) = edit
            .request_id
            .as_deref()
            .filter(|id| valid_queue_request_id(id))
        else {
            return;
        };
        let result = LanQueueEditResult {
            request_id: request_id.to_owned(),
            revision,
            code: code.map(str::to_owned),
        };
        if edit.r#type == "INITIAL" && code.is_none() {
            self.initial_queue_commit = Some(InitialQueueCommit {
                result: result.clone(),
                current_id: self
                    .queue
                    .state()
                    .and_then(|state| state.current_id.clone()),
            });
        }
        self.send(
            id,
            LanMessage {
                queue_edit_result: Some(result),
                ..LanMessage::new("LAN_QUEUE_EDIT_RESULT")
            },
        );
    }

    fn apply_queue_change(
        &mut self,
        id: &str,
        edit: &LanQueueEdit,
        result: &LanQueueChange,
        state: &LanQueueState,
        previous: &LanPlayback,
    ) {
        self.broadcast_queue();
        if edit.r#type == "INITIAL" {
            self.broadcast_state();
        } else if state.entries.is_empty() {
            self.clear_queue_playback();
        } else if result.pause {
            self.request_pause(id, true);
        } else if !result.play && !result.current_changed {
            self.broadcast_state();
        } else if let Some(entry) = state
            .entries
            .iter()
            .find(|entry| Some(&entry.id) == state.current_id.as_ref())
        {
            let playing = result.play || previous.playing || previous.play_after_preparation;
            self.request_host_stream(id, entry.track.clone(), 0.0, playing);
        }
    }

    fn clear_queue_playback(&mut self) {
        self.loading = None;
        self.awaiting_source = None;
        self.source_failure = None;
        self.revision = self.revision.wrapping_add(1);
        self.playback = LanPlayback {
            revision: self.revision,
            ..LanPlayback::default()
        };
        for peer in &mut self.peers {
            peer.member.ready = false;
            peer.member.output_ready = false;
        }
        self.broadcast(LanMessage {
            revision: Some(self.revision),
            load_generation: Some(self.revision),
            media_id: self.current_media_id(),
            ..LanMessage::new("LAN_HOLD")
        });
        self.current_stream = None;
        self.current_presentation = None;
        self.broadcast_state();
    }

    fn select_queue_track(&mut self, track: &LanTrack, host: bool) -> bool {
        let Some(old_revision) = self.queue.state().map(|state| state.revision) else {
            return true;
        };
        if !self.queue.select_track(track, host) {
            return false;
        }
        if self.queue.state().map(|state| state.revision) != Some(old_revision) {
            self.broadcast_queue();
        }
        true
    }

    fn send_queue(&mut self, id: &str) {
        if let Some(state) = self.queue.state() {
            self.send(
                id,
                LanMessage {
                    queue_state: Some(state.clone()),
                    ..LanMessage::new("LAN_QUEUE_STATE")
                },
            );
        }
    }

    fn broadcast_queue(&mut self) {
        if let Some(state) = self.queue.state() {
            self.broadcast(LanMessage {
                queue_state: Some(state.clone()),
                ..LanMessage::new("LAN_QUEUE_STATE")
            });
        }
    }

    fn ready(&mut self, index: usize, message: &LanMessage) {
        let Some(pending) = &self.loading else {
            return;
        };
        // 静音的成员也可能把中断前的那次装载做完，起播已经不等它
        if !self.matches_load(pending, message) || self.peers[index].silent() {
            return;
        }
        if pending.complete_transfer_expired(&self.clock) {
            self.fail(pending.track.clone(), pending.position, "LOAD_TIMEOUT");
            return;
        }
        let id = self.peers[index].member.id.clone();
        let pending = self.loading.as_mut().expect("matched load");
        if let Some(budget) = &mut pending.transfer_budget {
            budget.ready(&id);
        }
        let changed = pending.ready_members.insert(id.clone());
        self.peers[index].member.ready = true;
        if pending.armed && changed {
            let arm = self.arm_message(self.loading.as_ref().expect("armed load"));
            self.send(&id, arm);
        } else {
            self.finish_loading_if_ready();
        }
        self.broadcast_state();
    }

    fn output_ready(&mut self, index: usize, message: &LanMessage) {
        let Some(pending) = &self.loading else {
            return;
        };
        let id = &self.peers[index].member.id;
        if !pending.armed
            || !pending.ready_members.contains(id)
            || message.revision != Some(pending.generation)
            || !self.matches_load(pending, message)
        {
            return;
        }
        if pending.expired(self.clock.now_ms()) {
            self.fail(pending.track.clone(), pending.position, "LOAD_TIMEOUT");
            return;
        }
        let compensation = [message.client_compensation_ms, message.client_nudge_ms]
            .into_iter()
            .flatten()
            .filter(|value| value.is_finite())
            .reduce(f64::max);
        let peer = &mut self.peers[index];
        peer.timing.report_compensation(compensation);
        peer.member.output_ready = true;
        let pending = self.loading.as_mut().expect("armed load");
        pending.output_ready_members.insert(peer.member.id.clone());
        self.start_if_outputs_ready();
    }

    fn start_if_outputs_ready(&mut self) {
        let ready = self.loading.as_ref().is_some_and(|pending| {
            pending.armed
                && self
                    .participants()
                    .all(|peer| pending.output_ready_members.contains(&peer.member.id))
        });
        if !ready {
            self.broadcast_state();
            return;
        }
        let pending = self.loading.take().expect("armed load");
        self.publish_plan(
            pending.track,
            pending.position,
            true,
            pending.generation,
            true,
        );
    }

    fn finish_loading_if_ready(&mut self) {
        let Some(pending) = &self.loading else {
            return;
        };
        let host_ready = self
            .host_id()
            .is_some_and(|host| pending.ready_members.contains(host));
        if !host_ready
            || !self
                .participants()
                .all(|peer| pending.ready_members.contains(&peer.member.id))
        {
            return;
        }
        if !pending.playing {
            let pending = self.loading.take().expect("matched load");
            self.publish_plan(
                pending.track,
                pending.position,
                false,
                pending.generation,
                false,
            );
            return;
        }
        if pending.armed {
            return;
        }
        let deadline = self.buffering_deadline();
        let pending = self.loading.as_mut().expect("matched load");
        pending.transfer_budget = None;
        pending.armed = true;
        pending.deadline = deadline;
        let arm = self.arm_message(self.loading.as_ref().expect("armed load"));
        self.send_to_participants(arm);
    }

    fn arm_message(&self, pending: &Preparation) -> LanMessage {
        LanMessage {
            scheduled_action: Some(action("PLAY", &pending.track, pending.position)),
            revision: Some(pending.generation),
            load_generation: Some(pending.generation),
            media_id: self.current_media_id(),
            stream_resource: self.current_stream.clone(),
            presentation_resource: self.current_presentation.clone(),
            ..LanMessage::new("LAN_ARM_PLAYBACK")
        }
    }

    fn matches_load(&self, pending: &Preparation, message: &LanMessage) -> bool {
        message.load_generation == Some(pending.generation) && self.matches_current_stream(message)
    }

    fn matches_current_stream(&self, message: &LanMessage) -> bool {
        message.media_id.as_deref().is_some_and(|media_id| {
            self.current_stream
                .as_ref()
                .is_some_and(|stream| stream.media_id == media_id)
        })
    }

    fn current_media_id(&self) -> Option<String> {
        self.current_stream
            .as_ref()
            .map(|stream| stream.media_id.clone())
    }

    fn load_failed(&mut self, index: usize, message: &LanMessage) {
        // 起播已经不等它，它再报失败也不影响别人；再回一次暂停状态，它又会报一次失败
        if self.peers[index].silent() {
            return;
        }
        let code = stream_error(message.code.as_deref());
        if let Some(pending) = &self.loading {
            if !self.matches_load(pending, message)
                || message
                    .revision
                    .is_some_and(|revision| revision != pending.generation)
            {
                return;
            }
            let (track, position) = (pending.track.clone(), pending.position);
            if self.falls_silent(index, message) {
                self.start_without(index);
            } else {
                self.fail(track, position, code);
            }
            return;
        }
        let Some(track) = self.playback.track.clone() else {
            return;
        };
        if !self.playback.playing
            || message.revision != Some(self.playback.revision)
            || message.load_generation != Some(self.playback.revision)
            || !self.matches_current_stream(message)
        {
            return;
        }
        if self.falls_silent(index, message) {
            let id = self.peers[index].member.id.clone();
            self.send(&id, self.paused_state());
        } else {
            self.fail(track, self.control_position(&self.playback), code);
        }
    }

    /// 来电或拔掉耳机的成员没有声音，不会和别人错开，房间不必陪它停下；房主没了声音仍要停。
    /// 带修订号的回报说明成员记着这次中断，恢复时会告诉房主；不带的是系统在装载时没让出声，
    /// 旧版应用自己没有记下，下次起播再问它
    fn falls_silent(&mut self, index: usize, message: &LanMessage) -> bool {
        let peer = &mut self.peers[index];
        if message.code.as_deref() != Some("AUDIO_SUSPENDED") || peer.member.host {
            return false;
        }
        peer.silence = if message.revision.is_none() {
            Silence::ThisStart
        } else {
            Silence::UntilResumed
        };
        true
    }

    fn start_without(&mut self, index: usize) {
        let now = self.clock.now_ms();
        let Some(pending) = self.loading.as_mut() else {
            return;
        };
        if pending.expired(now) {
            let (track, position) = (pending.track.clone(), pending.position);
            self.fail(track, position, "LOAD_TIMEOUT");
            return;
        }
        if let Some(budget) = &mut pending.transfer_budget {
            budget.ready(&self.peers[index].member.id);
        }
        if !pending.armed {
            self.finish_loading_if_ready();
        }
        self.start_if_outputs_ready();
    }

    fn fail(&mut self, track: LanTrack, position: f64, code: &str) {
        let retry_position = if code == LAN_AUDIO_NOT_SEEKABLE {
            0.0
        } else {
            position
        };
        self.revision = self.revision.wrapping_add(1);
        self.hold(track, retry_position, self.revision);
        self.source_failure = Some(code.to_owned());
        self.current_stream = None;
        self.current_presentation = None;
        self.broadcast(LanMessage {
            code: Some(code.to_owned()),
            ..LanMessage::new("LAN_ERROR")
        });
        self.broadcast_state();
    }

    fn hold(&mut self, track: LanTrack, position: f64, generation: i64) {
        self.loading = None;
        self.awaiting_source = None;
        self.playback = LanPlayback {
            track: Some(track.clone()),
            position_seconds: position,
            execute_at_ms: self.clock.now_ms(),
            revision: generation,
            ..LanPlayback::default()
        };
        for peer in &mut self.peers {
            peer.member.ready = false;
            peer.member.output_ready = false;
            peer.member.received_bytes = 0;
            peer.member.total_bytes = 0;
            if peer.silence == Silence::ThisStart {
                peer.silence = Silence::None;
            }
        }
        self.broadcast(LanMessage {
            revision: Some(generation),
            load_generation: Some(generation),
            media_id: self.current_media_id(),
            track: Some(track),
            track_time_seconds: Some(position),
            ..LanMessage::new("LAN_HOLD")
        });
    }

    fn publish_plan(
        &mut self,
        track: LanTrack,
        position: f64,
        playing: bool,
        generation: i64,
        committed: bool,
    ) {
        let at = self.execute_at(committed);
        if generation != self.playback.revision {
            for peer in &mut self.peers {
                peer.member.ready = false;
                peer.member.output_ready = false;
            }
        }
        let scheduled_action = action(if playing { "PLAY" } else { "PAUSE" }, &track, position);
        self.playback = LanPlayback {
            track: Some(track),
            position_seconds: position,
            playing,
            execute_at_ms: at,
            revision: generation,
            ..LanPlayback::default()
        };
        self.send_to_participants(LanMessage {
            scheduled_action: Some(scheduled_action),
            server_time_to_execute: Some(at),
            revision: Some(generation),
            load_generation: committed.then_some(generation),
            stream_resource: self.current_stream.clone(),
            presentation_resource: self.current_presentation.clone(),
            ..LanMessage::new("SCHEDULED_ACTION")
        });
        // 静音的成员停在起播位置，换歌后也能显示正确的歌曲，不会一直显示准备中
        let paused = self.paused_state();
        let silent = self.peers.iter().filter(|peer| peer.silent());
        self.outbox
            .extend(silent.map(|peer| (peer.member.id.clone(), paused.clone())));
        self.broadcast_state();
    }

    fn paused_state(&self) -> LanMessage {
        LanMessage {
            track: self.playback.track.clone(),
            track_time_seconds: Some(self.playback.position_seconds),
            revision: Some(self.playback.revision),
            stream_resource: self.current_stream.clone(),
            presentation_resource: self.current_presentation.clone(),
            ..LanMessage::new("LAN_PAUSED_STATE")
        }
    }

    fn sync(&mut self, index: usize, request: &LanMessage) {
        if request
            .revision
            .is_some_and(|revision| revision != self.revision)
            || (request.media_id.is_some() && !self.matches_current_stream(request))
        {
            return;
        }
        if request.intent.as_deref() == Some(LAN_SYNC_CLOCK) && self.peers[index].silent() {
            return;
        }
        let returns = self.returns_from_silence(index);
        let id = &self.peers[index].member.id.clone();
        if let Some(error) = self.source_failure.clone() {
            self.reject(id, &error);
            return;
        }
        if self.awaiting_source.is_some() {
            return;
        }
        if self.loading.is_some() {
            self.sync_preparing_member(index, request, returns);
            return;
        }
        let Some(track) = self.playback.track.clone() else {
            return;
        };
        if self.playback.playing {
            self.restart_loading(track, self.control_position(&self.playback), true);
            return;
        }
        // 主控重连时可能需要重新解析上一轮取消的音源
        if self.current_stream.is_none() {
            if self.host_id().is_some() {
                self.request_host_stream(id, track, self.playback.position_seconds, false);
            }
            return;
        }
        self.send(id, self.paused_state());
    }

    fn sync_preparing_member(&mut self, index: usize, request: &LanMessage, returns: bool) {
        let pending = self.loading.as_mut().expect("matched load");
        if returns || request.intent.as_deref() == Some("REPREPARE") {
            let (track, position, playing) =
                (pending.track.clone(), pending.position, pending.playing);
            self.restart_loading(track, position, playing);
            return;
        }
        let member = &mut self.peers[index].member;
        pending.ready_members.remove(&member.id);
        pending.output_ready_members.remove(&member.id);
        member.ready = false;
        member.output_ready = false;
        let id = member.id.clone();
        self.send(
            &id,
            self.load_message(self.loading.as_ref().expect("matched load")),
        );
        self.broadcast_state();
    }

    fn configure(&mut self, id: &str, host: bool, message: LanMessage) {
        if message.r#type == "LIVENESS_PONG" {
            return;
        }
        if !host && !self.member_may_configure(id, &message) {
            self.reject(id, "DENIED");
            return;
        }
        let result = match message.r#type.as_str() {
            "LAN_PERMISSIONS" => self.set_permissions(message.permissions),
            "SET_GLOBAL_VOLUME" => self.set_global_volume(message.volume),
            "LAN_MEMBER_VOLUME" => {
                self.set_member_volume(message.client_id.as_deref(), message.volume)
            }
            _ => Err("UNSUPPORTED"),
        };
        if let Err(error) = result {
            self.reject(id, error);
        } else {
            self.broadcast_state();
        }
    }

    fn member_may_configure(&self, id: &str, message: &LanMessage) -> bool {
        match message.r#type.as_str() {
            "SET_GLOBAL_VOLUME" => self.permissions.volume,
            "LAN_MEMBER_VOLUME" => message
                .client_id
                .as_deref()
                .and_then(|target| self.peer_index(target))
                .is_some_and(|index| {
                    self.permissions
                        .allows_member_device_volume(Some(id), &self.peers[index].member)
                }),
            _ => false,
        }
    }

    fn set_permissions(&mut self, value: Option<LanPermissions>) -> Result<(), &'static str> {
        self.permissions = value.ok_or("INVALID")?;
        Ok(())
    }

    fn set_global_volume(&mut self, value: Option<f32>) -> Result<(), &'static str> {
        let volume = LanRoomPolicy::volume(value).ok_or("INVALID")?;
        self.global_volume = volume;
        for peer in &mut self.peers {
            peer.member.volume = volume;
        }
        Ok(())
    }

    fn set_member_volume(
        &mut self,
        id: Option<&str>,
        value: Option<f32>,
    ) -> Result<(), &'static str> {
        let index = id.and_then(|id| self.peer_index(id)).ok_or("STALE")?;
        self.peers[index].member.volume = LanRoomPolicy::volume(value).ok_or("INVALID")?;
        Ok(())
    }

    fn control_position(&self, plan: &LanPlayback) -> f64 {
        if plan.playing {
            let now = self.clock.now_ms();
            let anchored_now = if now.is_nan() || plan.execute_at_ms.is_nan() {
                f64::NAN
            } else {
                now.max(plan.execute_at_ms)
            };
            LanSchedule::position(plan.position_seconds, plan.execute_at_ms, anchored_now)
        } else {
            plan.position_seconds
        }
    }

    fn execute_at(&self, committed: bool) -> f64 {
        let mut max_rtt: f64 = 0.0;
        let mut max_compensation: f64 = 0.0;
        for peer in &self.peers {
            max_rtt = max_rtt.max(peer.member.rtt_ms);
            max_compensation = max_compensation.max(peer.timing.compensation());
        }
        let delay = LanSchedule::execution_delay(max_rtt, max_compensation, 0.0);
        let safe_delay = if committed {
            delay.max(1000.0).max(max_compensation + 600.0)
        } else {
            delay
        };
        self.clock.now_ms() + safe_delay
    }

    fn reject(&mut self, id: &str, code: &str) {
        self.send(
            id,
            LanMessage {
                code: Some(code.to_owned()),
                ..LanMessage::new("LAN_ERROR")
            },
        );
    }

    fn send(&mut self, id: &str, message: LanMessage) {
        self.outbox.push((id.to_owned(), message));
    }

    fn send_to_participants(&mut self, message: LanMessage) {
        let ids: Vec<_> = self
            .participants()
            .map(|peer| peer.member.id.clone())
            .collect();
        self.outbox
            .extend(ids.into_iter().map(|id| (id, message.clone())));
    }

    fn broadcast(&mut self, message: LanMessage) {
        let mut peers = self.peers.iter();
        if let Some(last) = peers.next_back() {
            self.outbox
                .extend(peers.map(|peer| (peer.member.id.clone(), message.clone())));
            self.outbox.push((last.member.id.clone(), message));
        }
    }

    fn broadcast_state(&mut self) {
        let state = self.snapshot();
        self.broadcast(LanMessage {
            event: Some(LanRoomEvent {
                r#type: "CLIENT_CHANGE".to_owned(),
                clients: state.members.clone(),
                room: Some(state),
                ..LanRoomEvent::default()
            }),
            ..LanMessage::new("ROOM_EVENT")
        });
    }
}

fn valid_presentation(resource: &LanFileResource) -> bool {
    resource.mime_type == "application/json" && resource.valid(PRESENTATION_MAX_BYTES)
}

fn action(kind: &str, track: &LanTrack, position: f64) -> LanAction {
    LanAction {
        r#type: kind.to_owned(),
        audio_source: track.stable_key.clone(),
        track_time_seconds: position,
        track: Some(track.clone()),
    }
}

fn stream_error(code: Option<&str>) -> &str {
    match code {
        Some(
            code @ ("AUDIO_SUSPENDED"
            | "AUDIO_DURATION"
            | "AUDIO_CONTENT"
            | "AUDIO_FORMAT"
            | "MEMORY_LIMIT"
            | "FULL_AUDIO_REQUIRED"
            | "LOAD_TIMEOUT"
            | "SOURCE_CHANGED"
            | "LOCAL_READ"
            | "LOCAL_STORAGE"
            | "LOCAL_TRANSFER"
            | LAN_AUDIO_NOT_SEEKABLE),
        ) => code,
        _ => "SOURCE",
    }
}
