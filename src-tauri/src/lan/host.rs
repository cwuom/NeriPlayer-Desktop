//! 主控侧：WebSocket 服务、房间引擎和媒体服务。握手、校时观测、队列分片入口都在这里，
//! 引擎产出的消息按 Android 规则剥掉队列再发送，队列快照单独走分片通道

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use neri_lanltw::client::{LanQueueControlAdmission, LanQueueIngress, LanQueueIngressAction};
use neri_lanltw::codec;
use neri_lanltw::engine::LanRoomEngine;
use neri_lanltw::model::{LanMessage, LanPermissions, LAN_PROTOCOL_VERSION};
use neri_lanltw::net::clock::now_ms;
use neri_lanltw::net::media_server::LanMediaServer;
use neri_lanltw::net::ws_server::{FastReply, LanWsServer, ServerEvent};
use tokio::sync::mpsc;

use super::queue_sender::QueueSender;
use super::source::Publication;

const KEPT_PUBLICATIONS: usize = 2;

type Clock = fn() -> f64;

pub(crate) struct HostRoom {
    pub(crate) room_id: String,
    pub(crate) token: String,
    server: Arc<LanWsServer>,
    pub(crate) media: Arc<LanMediaServer>,
    engine: LanRoomEngine<Clock>,
    senders: HashMap<String, QueueSender>,
    ingress: LanQueueIngress,
    joined: HashSet<String>,
    publications: VecDeque<Publication>,
}

pub(crate) enum HostSignal {
    None,
    /// 主控自己的回环连接断了，按断线重连处理
    HostLeft,
}

fn ntp_reply() -> FastReply {
    Arc::new(|text: &str, received_at: f64| {
        let request =
            codec::decode(text).filter(|m| m.r#type == "NTP_REQUEST" && codec::valid_probe(m))?;
        codec::encode(&LanMessage {
            t0: request.t0,
            t1: Some(received_at),
            t2: Some(now_ms()),
            probe_group_id: request.probe_group_id,
            probe_group_index: request.probe_group_index,
            ..LanMessage::new("NTP_RESPONSE")
        })
        .ok()
    })
}

fn kotlin_blank(value: &str) -> bool {
    value.chars().all(char::is_whitespace)
}

impl HostRoom {
    pub(crate) async fn start(
        name: &str,
        permissions: LanPermissions,
    ) -> std::io::Result<(Self, mpsc::UnboundedReceiver<ServerEvent>)> {
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let media = Arc::new(LanMediaServer::start().await?);
        let server = Arc::new(LanWsServer::start(events_tx, ntp_reply()).await?);
        let room_id = uuid::Uuid::new_v4().to_string();
        let engine = LanRoomEngine::new(room_id.clone(), name.trim(), now_ms as Clock, permissions);
        Ok((
            Self {
                room_id,
                token: uuid::Uuid::new_v4().to_string(),
                server,
                media,
                engine,
                senders: HashMap::new(),
                ingress: LanQueueIngress::default(),
                joined: HashSet::new(),
                publications: VecDeque::new(),
            },
            events_rx,
        ))
    }

    pub(crate) fn port(&self) -> u16 {
        self.server.port()
    }

    pub(crate) fn queue(&self) -> Option<neri_lanltw::model::LanQueueState> {
        self.engine.snapshot().queue
    }

    pub(crate) fn queue_revision(&self) -> i64 {
        self.engine
            .snapshot()
            .queue
            .map_or(0, |queue| queue.revision)
    }

    pub(crate) fn initial_queue_result(
        &self,
        request_id: &str,
    ) -> Option<neri_lanltw::model::LanQueueEditResult> {
        self.engine.initial_queue_result(request_id)
    }

    pub(crate) fn initial_commit_current_id(&self) -> Option<String> {
        self.engine
            .initial_queue_commit_current_id()
            .map(str::to_owned)
    }

    pub(crate) fn has_playback(&self) -> bool {
        self.engine.snapshot().playback.track.is_some()
    }

    pub(crate) fn keep(&mut self, publication: Publication) {
        self.publications.push_back(publication);
        while self.publications.len() > KEPT_PUBLICATIONS {
            if let Some(old) = self.publications.pop_front() {
                self.media.retire(&old.resource.media_id);
                for id in &old.extras {
                    self.media.retire(id);
                }
            }
        }
    }

    /// 展示资源晚于音源发布；音源已被淘汰时立即下线
    pub(crate) fn attach_extras(&mut self, media_id: &str, extras: Vec<String>) -> bool {
        match self
            .publications
            .iter_mut()
            .find(|publication| publication.resource.media_id == media_id)
        {
            Some(publication) => {
                publication.extras.extend(extras);
                true
            }
            None => {
                for id in &extras {
                    self.media.retire(id);
                }
                false
            }
        }
    }

    pub(crate) fn on_event(&mut self, event: ServerEvent) -> HostSignal {
        match event {
            ServerEvent::Text { peer, text, .. } => {
                let Some(message) = codec::decode(&text) else {
                    self.server.disconnect(&peer);
                    return HostSignal::None;
                };
                if self.joined.contains(&peer) {
                    self.member_message(&peer, message);
                } else {
                    self.hello(&peer, &message);
                }
                self.flush();
                HostSignal::None
            }
            ServerEvent::Closed { peer } => {
                let was_host = self
                    .engine
                    .snapshot()
                    .members
                    .iter()
                    .any(|member| member.id == peer && member.host);
                self.senders.remove(&peer);
                self.ingress.remove(&peer);
                self.media.revoke(&peer);
                self.joined.remove(&peer);
                self.engine.leave(&peer);
                self.flush();
                if was_host {
                    HostSignal::HostLeft
                } else {
                    HostSignal::None
                }
            }
        }
    }

    fn member_message(&mut self, peer: &str, message: LanMessage) {
        match message.r#type.as_str() {
            "LAN_QUEUE_ACK" => {
                if let (Some(sender), Some(ack)) = (self.senders.get(peer), message.queue_ack) {
                    sender.acknowledge(ack);
                }
            }
            "NTP_REQUEST" => {
                if codec::valid_probe(&message) {
                    self.engine
                        .observe(peer, message.client_rtt, message.client_compensation_ms);
                } else {
                    self.server.disconnect(peer);
                }
            }
            _ => match self.ingress.receive(peer, &message, now_ms(), true) {
                Some(actions) => {
                    for action in actions {
                        match action {
                            LanQueueIngressAction::Send(reply) => self.transport(peer, &reply),
                            LanQueueIngressAction::Dispatch(edit) => {
                                self.engine.request(peer, edit)
                            }
                        }
                    }
                }
                None => self.engine.request(peer, message),
            },
        }
    }

    fn hello(&mut self, peer: &str, message: &LanMessage) {
        if message.r#type == "HELLO" && message.protocol_version != LAN_PROTOCOL_VERSION {
            self.transport(
                peer,
                &LanMessage {
                    code: Some("VERSION".into()),
                    ..LanMessage::new("LAN_ERROR")
                },
            );
            self.server.disconnect(peer);
            return;
        }
        if message.r#type == "HELLO"
            && message
                .room_id
                .as_deref()
                .is_some_and(|id| id != self.room_id)
        {
            self.server.reject_room(peer);
            return;
        }
        let Some(name) = message.name.as_deref().filter(|name| {
            message.r#type == "HELLO" && !kotlin_blank(name) && name.encode_utf16().count() <= 24
        }) else {
            self.server.disconnect(peer);
            return;
        };
        self.server.mark_joined(peer);
        self.joined.insert(peer.to_owned());
        let host = message.host_token.as_deref() == Some(self.token.as_str());
        let server = Arc::clone(&self.server);
        let failed = Arc::clone(&self.server);
        let target = peer.to_owned();
        let failed_target = peer.to_owned();
        self.senders.insert(
            peer.to_owned(),
            QueueSender::spawn(
                move |frame| match codec::encode(&frame) {
                    Ok(text) => {
                        server.send_to(&target, text);
                        true
                    }
                    Err(_) => false,
                },
                move |_| failed.disconnect(&failed_target),
            ),
        );
        let no_host = !self
            .engine
            .snapshot()
            .members
            .iter()
            .any(|member| member.host);
        let volume = message
            .volume
            .filter(|v| v.is_finite())
            .map_or(1.0, |v| v.clamp(0.0, 1.0));
        if (!host && no_host) || !self.engine.join(peer, name, host, volume) {
            self.server.disconnect(peer);
        }
    }

    pub(crate) fn tick(&mut self) {
        self.server.expire_handshakes();
        self.ingress.expire(now_ms());
        for peer in self.engine.tick() {
            self.ingress.remove(&peer);
            self.server.disconnect(&peer);
        }
        self.flush();
    }

    fn transport(&self, peer: &str, message: &LanMessage) {
        if let Ok(text) = codec::encode(message) {
            self.server.send_to(peer, text);
        }
    }

    fn flush(&mut self) {
        let outbox = self.engine.take_outbox();
        if outbox.is_empty() {
            return;
        }
        let queue = self.engine.snapshot().queue;
        for (peer, mut message) in outbox {
            if message.r#type == "WELCOME" {
                message.media_port = Some(i32::from(self.media.port()));
                message.media_token = Some(self.media.grant(&peer));
            }
            if message.r#type == "LAN_QUEUE_STATE" {
                if !self
                    .senders
                    .get(&peer)
                    .is_some_and(|sender| sender.offer(message))
                {
                    self.server.disconnect(&peer);
                }
                continue;
            }
            if let Some(room) = message.room.as_mut() {
                room.queue = None;
            }
            if let Some(room) = message.event.as_mut().and_then(|event| event.room.as_mut()) {
                room.queue = None;
            }
            let outgoing = LanQueueControlAdmission::reference(message, queue.as_ref());
            self.transport(&peer, &outgoing);
        }
    }

    pub(crate) async fn stop(self) {
        self.server.destroy_room();
        self.server.stop(Duration::from_millis(600)).await;
        self.media.stop();
        drop(self.publications);
    }
}
