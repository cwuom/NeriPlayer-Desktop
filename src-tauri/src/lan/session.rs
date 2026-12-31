//! 会话任务（对齐 Android LanSessionManager）：连接与重连、握手、校时、共享队列、初始交接和
//! 播放请求。所有输入在这一个任务里串行处理，异步工作的结果也作为输入回到这里再按代际校验

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use neri_lanltw::client::{
    can_retry_playback, finished_last_in_playlist, play_pause_intent, resumes_only_this_device,
    track_finished, LanInitialQueueHandoff, LanQueueControlAdmission, LanQueueControlDecision,
    LanSessionState,
};
use neri_lanltw::codec;
use neri_lanltw::model::{
    LanFileResource, LanMessage, LanPermissions, LanQueueEdit, LanQueueEditResult, LanQueueState,
    LanRoom, LanTrack, LAN_PROTOCOL_VERSION,
};
use neri_lanltw::net::clock::now_ms;
use neri_lanltw::net::ws_client::{ClientEvent, LanWsClient};
use neri_lanltw::net::ws_server::ServerEvent;
use neri_lanltw::ntp::LanNtpEstimator;
use neri_lanltw::policy::LAN_SYNC_CLOCK;
use neri_lanltw::queue_transfer::{LanQueueAssembler, MAX_ENTRIES};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::host::{HostRoom, HostSignal};
use super::output::Output;
use super::queue_sender::QueueSender;
use super::source::{self, MediaEndpoint, Publication};
use super::{LanService, LanUiState, Start, UiCommand, EVENT_HOST_SOURCE, NUDGE_LIMIT_MS};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
const LIVENESS_MS: f64 = 15_000.0;
const PROBE_GAP: Duration = Duration::from_millis(25);
const SYNCED_PROBE_INTERVAL: Duration = Duration::from_millis(2_475);
const HOUSEKEEPING: Duration = Duration::from_millis(500);
const HOST_TICK_EVERY: u32 = 5;
const MAX_DEFERRED_CONTROLS: usize = 16;
/// 房间封面在缓存目录里的位置与离开房间后保留的上限
pub(super) const COVERS_DIR: &str = "covers";
const COVERS_LIMIT_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) enum Input {
    Ui(UiCommand),
    Client(u64, ClientEvent),
    Server(ServerEvent),
    QueueSendFailed(u64, &'static str),
    Output(u64, super::output::OutputEvent),
    SourcePublished {
        attempt: u64,
        generation: i64,
        result: Result<Publication, String>,
    },
    PresentationPublished {
        media_id: String,
        resource: LanFileResource,
        extras: Vec<String>,
    },
    TrackEnded(u64),
    /// 播放中途断流（输出重建失败、解码饿死），本机不自行重试，交给房间重新准备
    Stalled(u64),
    Stop(oneshot::Sender<()>),
}

static SOURCE_REQUESTS: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
struct InitialPlayback {
    track: LanTrack,
    position: f64,
    playing: bool,
}

pub(super) struct Session {
    pub(super) app: AppHandle,
    pub(super) tx: mpsc::UnboundedSender<Input>,
    /// 局域网内直连，不走系统代理
    pub(super) lan_http: reqwest::Client,
    pub(super) ui: LanUiState,
    pub(super) output: Output,
    pub(super) media: Option<MediaEndpoint>,
    pub(super) offset: f64,
    pub(super) connected: bool,
    pub(super) cache_dir: PathBuf,
    target_url: String,
    target_host: String,
    hello: LanMessage,
    client: Option<LanWsClient>,
    ticket: u64,
    queue_sender: Option<QueueSender>,
    assembler: LanQueueAssembler,
    deferred: VecDeque<LanMessage>,
    handoff: LanInitialQueueHandoff<InitialPlayback>,
    estimator: LanNtpEstimator,
    probe_counter: i32,
    pending_probes: HashMap<(i32, i32), f64>,
    next_probe: Option<(Instant, i32, i32)>,
    response_at: f64,
    connect_deadline: Option<Instant>,
    reconnect_at: Option<Instant>,
    attempts: i32,
    pending_playback_revision: i64,
    host: Option<HostRoom>,
    source_generation: Option<i64>,
    /// 交给前端解析音源的请求号，跨会话唯一：旧房间迟到的结果不会落到新房间的同号代际上
    source_request: Option<u64>,
    source_track: Option<LanTrack>,
    source_task: Option<tokio::task::JoinHandle<()>>,
    /// 每次发布一个编号，同一代际重复发布时只认最后一次
    source_attempt: u64,
    local_speed: f32,
    host_ticks: u32,
    finished: bool,
}

pub(crate) async fn run(
    app: AppHandle,
    start: Start,
    nudge_ms: i32,
    tx: mpsc::UnboundedSender<Input>,
    mut rx: mpsc::UnboundedReceiver<Input>,
) {
    let mut session = Session::new(app, nudge_ms, tx);
    session.begin(start).await;
    session.emit();
    let mut housekeeping = tokio::time::interval(HOUSEKEEPING);
    while !session.finished {
        let probe = session.next_probe.map(|(at, _, _)| at);
        let reconnect = session.reconnect_at;
        tokio::select! {
            input = rx.recv() => match input {
                Some(Input::Stop(done)) => {
                    session.shutdown(None).await;
                    let _ = done.send(());
                    return;
                }
                Some(input) => session.handle(input).await,
                None => break,
            },
            () = sleep_until(probe) => session.probe_due(),
            () = sleep_until(reconnect) => {
                session.reconnect_at = None;
                session.connect();
            }
            _ = housekeeping.tick() => session.housekeeping(),
        }
        session.emit();
    }
    if !session.finished {
        session.shutdown(None).await;
    }
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

fn clean_track(track: &LanTrack) -> LanTrack {
    LanTrack {
        stream_url: None,
        stream_urls: Vec::new(),
        media_uri: None,
        cover_url: None,
        ..track.clone()
    }
}

/// 接受 `host:port`、`ws://host:port`、`http://host:port`，返回 WebSocket 地址、主机名和端口
pub(super) fn parse_address(address: &str) -> Option<(String, String, u16)> {
    let trimmed = address.trim();
    let rest = trimmed
        .strip_prefix("ws://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    if rest.contains("://") {
        return None;
    }
    let url = reqwest::Url::parse(&format!("http://{rest}")).ok()?;
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let host = url.host_str()?.to_string();
    let port = url.port_or_known_default()?;
    let authority = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    Some((
        format!("ws://{authority}/ws"),
        host.trim_matches(['[', ']']).to_string(),
        port,
    ))
}

pub(super) fn authority(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// 初始队列超过协议上限时保留当前曲目附近的一段
fn initial_window(tracks: Vec<LanTrack>, current: usize) -> (Vec<LanTrack>, usize) {
    let current = current.min(tracks.len().saturating_sub(1));
    if tracks.len() <= MAX_ENTRIES {
        return (tracks, current);
    }
    let start = current
        .saturating_sub(MAX_ENTRIES / 2)
        .min(tracks.len() - MAX_ENTRIES);
    let window = tracks.into_iter().skip(start).take(MAX_ENTRIES).collect();
    (window, current - start)
}

impl Session {
    fn new(app: AppHandle, nudge_ms: i32, tx: mpsc::UnboundedSender<Input>) -> Self {
        let lan_http = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_default();
        let cache_dir = app
            .path()
            .app_cache_dir()
            .unwrap_or_else(|_| std::env::temp_dir())
            .join("lan-listen-together");
        let mut ui = LanUiState::idle(nudge_ms, None);
        ui.phase = "CONNECTING";
        Self {
            app,
            tx,
            lan_http,
            ui,
            output: Output::default(),
            media: None,
            offset: 0.0,
            connected: false,
            cache_dir,
            target_url: String::new(),
            target_host: String::new(),
            hello: LanMessage::new("HELLO"),
            client: None,
            ticket: 0,
            queue_sender: None,
            assembler: LanQueueAssembler::default(),
            deferred: VecDeque::new(),
            handoff: LanInitialQueueHandoff::default(),
            estimator: LanNtpEstimator::default(),
            probe_counter: 0,
            pending_probes: HashMap::new(),
            next_probe: None,
            response_at: 0.0,
            connect_deadline: None,
            reconnect_at: None,
            attempts: 0,
            pending_playback_revision: -1,
            host: None,
            source_generation: None,
            source_request: None,
            source_track: None,
            source_task: None,
            source_attempt: 0,
            local_speed: 1.0,
            host_ticks: 0,
            finished: false,
        }
    }

    fn service(&self) -> tauri::State<'_, LanService> {
        self.app.state::<LanService>()
    }

    async fn begin(&mut self, start: Start) {
        // 入房后本机输出由房间计划接管，原来的播放先静音
        self.output.silence_local(&self.app);
        // 房间按计划时刻对齐，变速会让成员越走越远；离房时恢复本机倍速
        {
            let state = self.app.state::<crate::state::AppState>();
            let mut player = state.player.lock();
            self.local_speed = player.speed;
            player.set_speed(1.0);
        }
        match start {
            Start::Host(request) => {
                let (room, events) = match HostRoom::start(&request.name, host_permissions()).await
                {
                    Ok(started) => started,
                    Err(_) => {
                        self.shutdown(Some("NETWORK")).await;
                        return;
                    }
                };
                let tx = self.tx.clone();
                let mut events = events;
                tokio::spawn(async move {
                    while let Some(event) = events.recv().await {
                        if tx.send(Input::Server(event)).is_err() {
                            break;
                        }
                    }
                });
                let name = request.name.trim().to_string();
                let port = room.port();
                if let Some(discovery) = self.service().discovery() {
                    if discovery
                        .advertise(&room.room_id, &name, port, LAN_PROTOCOL_VERSION as u32)
                        .is_err()
                    {
                        self.ui.error = Some("DISCOVERY".into());
                    }
                }
                self.ui.hosting = true;
                self.ui.address = neri_lanltw::net::host_address().unwrap_or_default();
                self.ui.port = port;
                self.target_url = format!("ws://127.0.0.1:{port}/ws");
                self.target_host = "127.0.0.1".into();
                self.hello = LanMessage {
                    protocol_version: LAN_PROTOCOL_VERSION,
                    room_id: Some(room.room_id.clone()),
                    name: Some(name),
                    host_token: Some(room.token.clone()),
                    ..LanMessage::new("HELLO")
                };
                let (tracks, current) = initial_window(request.tracks, request.current_index);
                let initial = InitialPlayback {
                    track: tracks[current].clone(),
                    position: request.position_seconds.max(0.0),
                    playing: request.playing,
                };
                self.ui.preparing = initial.playing;
                let edit = LanQueueEdit {
                    tracks,
                    current_index: i32::try_from(current).ok(),
                    repeat_mode: Some(request.repeat_mode.clamp(0, 2)),
                    shuffle_enabled: Some(request.shuffle_enabled),
                    request_id: Some(uuid::Uuid::new_v4().to_string()),
                    ..LanQueueEdit::new("INITIAL")
                };
                self.handoff.begin(initial, Some(edit));
                self.host = Some(room);
            }
            Start::Join {
                address,
                room_id,
                name,
            } => {
                let Some((url, host, port)) = parse_address(&address) else {
                    self.shutdown(Some("ADDRESS")).await;
                    return;
                };
                self.target_url = url;
                self.target_host = host.clone();
                self.ui.address = host;
                self.ui.port = port;
                self.hello = LanMessage {
                    protocol_version: LAN_PROTOCOL_VERSION,
                    room_id: room_id.filter(|id| !id.trim().is_empty()),
                    name: Some(name.trim().to_string()),
                    ..LanMessage::new("HELLO")
                };
            }
        }
        self.connect();
    }

    pub(super) fn emit(&mut self) {
        let mut state = self.ui.clone();
        state.engine_generation = self.output.engine_generation();
        state.output_playing = self.output.committed;
        if self.service().state.lock().as_ref() != Some(&state) {
            self.service().publish_state(&self.app, state);
        }
    }

    async fn handle(&mut self, input: Input) {
        match input {
            Input::Ui(command) => self.ui_command(command),
            Input::Client(ticket, event) if ticket == self.ticket => self.client_event(event).await,
            Input::Client(..) => {}
            Input::Server(event) => {
                let signal = self.host.as_mut().map(|host| host.on_event(event));
                if matches!(signal, Some(HostSignal::HostLeft)) && self.connected {
                    self.lost();
                }
            }
            Input::QueueSendFailed(ticket, code) if ticket == self.ticket => {
                if code == "NETWORK" {
                    self.lost();
                } else {
                    self.queue_send_failed(code);
                }
            }
            Input::QueueSendFailed(..) => {}
            Input::Output(epoch, event) => {
                if self.output.current_epoch(epoch) {
                    self.output_event(event);
                }
            }
            Input::SourcePublished {
                attempt,
                generation,
                result,
            } => {
                if attempt == self.source_attempt {
                    self.source_published(generation, result);
                }
            }
            Input::PresentationPublished {
                media_id,
                resource,
                extras,
            } => {
                let current = self
                    .host
                    .as_mut()
                    .is_some_and(|host| host.attach_extras(&media_id, extras));
                if current && self.ui.hosting && self.connected {
                    self.send(LanMessage {
                        media_id: Some(media_id),
                        presentation_resource: Some(resource),
                        ..LanMessage::new("LAN_PRESENTATION_PUBLISHED")
                    });
                }
            }
            Input::TrackEnded(generation) => self.track_ended(generation),
            Input::Stalled(generation) => self.stalled(generation),
            Input::Stop(_) => {}
        }
    }

    fn housekeeping(&mut self) {
        let now = now_ms();
        if let Some(deadline) = self.connect_deadline {
            if !self.connected && Instant::now() >= deadline {
                self.connect_deadline = None;
                self.lost();
            }
        }
        if self.connected && now - self.response_at > LIVENESS_MS {
            self.lost();
        }
        self.check_underrun();
        self.host_ticks += 1;
        if self.host_ticks >= HOST_TICK_EVERY {
            self.host_ticks = 0;
            if let Some(host) = self.host.as_mut() {
                host.tick();
                // 换 Wi-Fi 或插拔网线后地址会变，界面要给出现在能连上的；断网期间保留原地址
                if let Some(address) = neri_lanltw::net::host_address() {
                    self.ui.address = address;
                }
            }
        }
    }

    // ---- 连接 ----

    fn connect(&mut self) {
        self.ticket += 1;
        let ticket = self.ticket;
        self.queue_sender = None;
        self.assembler.clear();
        self.deferred.clear();
        let (events_tx, mut events_rx) = mpsc::unbounded_channel();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            while let Some(event) = events_rx.recv().await {
                if tx.send(Input::Client(ticket, event)).is_err() {
                    break;
                }
            }
        });
        let hello = LanMessage {
            volume: self.self_volume(),
            ..self.hello.clone()
        };
        let Ok(hello) = codec::encode(&hello) else {
            return;
        };
        let client = LanWsClient::connect(self.target_url.clone(), hello, events_tx);
        let outbox = client.sender();
        let failed = self.tx.clone();
        self.queue_sender = Some(QueueSender::spawn(
            move |frame| codec::encode(&frame).is_ok_and(|text| outbox.try_send(text).is_ok()),
            move |code| {
                let _ = failed.send(Input::QueueSendFailed(ticket, code));
            },
        ));
        self.client = Some(client);
        self.connect_deadline = Some(Instant::now() + CONNECT_TIMEOUT);
    }

    /// 重连沿用房间里的个人音量；首次连接用本机当前音量，入房不会突然变响
    fn self_volume(&self) -> Option<f32> {
        let member = self.ui.room.as_ref().and_then(|room| {
            let id = self.ui.self_id.as_deref()?;
            room.members
                .iter()
                .find(|member| member.id == id)
                .map(|member| member.volume)
        });
        Some(member.unwrap_or_else(|| {
            self.app
                .state::<crate::state::AppState>()
                .player
                .lock()
                .volume
                .clamp(0.0, 1.0)
        }))
    }

    pub(super) fn send(&mut self, message: LanMessage) {
        let sent = match (&self.client, codec::encode(&message)) {
            (Some(client), Ok(text)) => client.send(text),
            _ => false,
        };
        if !sent && self.ui.active() && self.connected {
            self.lost();
        }
    }

    fn lost(&mut self) {
        if self.reconnect_at.is_some() || self.finished {
            return;
        }
        self.ticket += 1;
        self.connected = false;
        self.client = None;
        self.queue_sender = None;
        self.connect_deadline = None;
        self.next_probe = None;
        self.pending_probes.clear();
        self.assembler.clear();
        self.deferred.clear();
        self.output.close(&self.app);
        self.cancel_source();
        self.handoff.connection_lost();
        self.pending_playback_revision = -1;
        self.output.clear_transfer();
        self.ui.phase = "RECONNECTING";
        self.ui.synced = false;
        self.ui.error = Some("NETWORK".into());
        self.ui.pending_playback = None;
        self.attempts = (self.attempts + 1).min(32);
        self.estimator.reset();
        self.offset = 0.0;
        let base = (1_000.0 * 1.1f64.powi(self.attempts - 1)).min(10_000.0);
        let jitter = 1.0 + (uuid::Uuid::new_v4().as_u128() % 1_000) as f64 / 1_000.0 * 0.15;
        self.reconnect_at = Some(Instant::now() + Duration::from_millis((base * jitter) as u64));
    }

    pub(super) fn cancel_source(&mut self) {
        if let Some(task) = self.source_task.take() {
            task.abort();
        }
        self.source_attempt += 1;
        self.source_generation = None;
        self.source_request = None;
    }

    pub(super) async fn leave(&mut self, error: Option<&str>) {
        self.shutdown(error).await;
    }

    async fn shutdown(&mut self, error: Option<&str>) {
        self.finished = true;
        self.ticket += 1;
        self.cancel_source();
        self.queue_sender = None;
        self.client = None;
        self.output.end(&self.app);
        if let Some(host) = self.host.take() {
            if let Some(discovery) = self.service().discovery() {
                discovery.unregister();
            }
            host.stop().await;
        }
        let _ = tokio::fs::remove_dir_all(self.cache_dir.join("relay")).await;
        let _ = self
            .app
            .emit(super::EVENT_PRESENTATION, serde_json::Value::Null);
        let state = self.app.state::<crate::state::AppState>();
        state.player.lock().set_speed(self.local_speed);
        let mut idle = LanUiState::idle(self.ui.nudge_ms, error.map(str::to_string));
        // 会话里推进过的播放代际交还前端，离房后的本机播放请求才不会被当成过期
        idle.engine_generation = Some(state.playback_generation.load(Ordering::Acquire));
        self.service().publish_state(&self.app, idle.clone());
        self.ui = idle;
        // 放在交还播放代际之后，磁盘慢也不耽误离房；仍要等它删完，下一个房间会用同一个目录
        let covers = self.cache_dir.join(COVERS_DIR);
        let _ =
            tokio::task::spawn_blocking(move || source::trim_covers(&covers, COVERS_LIMIT_BYTES))
                .await;
    }

    async fn client_event(&mut self, event: ClientEvent) {
        match event {
            ClientEvent::Text { text, received_at } => {
                self.response_at = received_at;
                match codec::decode(&text) {
                    Some(message) => self.receive(message, received_at).await,
                    None => self.lost(),
                }
            }
            ClientEvent::Failed => self.lost(),
            ClientEvent::RoomClosed => self.leave(Some("ROOM_CLOSED")).await,
        }
    }

    // ---- 收消息 ----

    async fn receive(&mut self, message: LanMessage, received_at: f64) {
        if self.defer_queue_control(&message) {
            return;
        }
        match message.r#type.as_str() {
            "WELCOME" => self.welcome(message).await,
            "ROOM_EVENT" => self.room_event(message),
            "NTP_RESPONSE" => self.ntp(&message, received_at),
            "LAN_HOLD" => {
                self.output.clear_transfer();
                self.hold(message);
            }
            "LAN_ARM_PLAYBACK" => {
                self.output.clear_transfer();
                self.arm(message);
            }
            "SCHEDULED_ACTION" => {
                self.output.clear_transfer();
                self.schedule(message);
            }
            "LAN_PAUSED_STATE" => {
                self.output.clear_transfer();
                self.paused(message);
            }
            "LAN_ERROR" => {
                let code = message.code.unwrap_or_else(|| "NETWORK".into());
                if message.intent.as_deref() == Some("QUEUE_EDIT") {
                    self.queue_error(&code);
                } else {
                    self.room_error(&code).await;
                }
            }
            "LIVENESS_PING" => self.send(LanMessage::new("LIVENESS_PONG")),
            "LAN_HOST_PLAY" => {
                let current = self
                    .ui
                    .room
                    .as_ref()
                    .map_or(0, |room| room.playback.revision);
                if self.ui.hosting
                    && (message.queue_revision.is_none()
                        || message.load_generation.unwrap_or(-1) >= current)
                {
                    self.publish_stream(message);
                }
            }
            "LAN_HOST_STEP" if self.ui.hosting => {
                let placement = if message.track_time_seconds == Some(-1.0) {
                    "previous"
                } else {
                    "next_force"
                };
                self.request_queue_edit(LanQueueEdit {
                    placement: Some(placement.into()),
                    ..LanQueueEdit::new("STEP")
                });
            }
            "LAN_PRESENTATION" => self.presentation(&message),
            "LAN_QUEUE_STATE" => self.receive_queue_state(message).await,
            "LAN_QUEUE_CHUNK" => self.receive_queue_chunk(&message, received_at).await,
            "LAN_QUEUE_ACK" => {
                if let (Some(sender), Some(ack)) = (&self.queue_sender, message.queue_ack) {
                    sender.acknowledge(ack);
                }
            }
            "LAN_QUEUE_EDIT_RESULT" => {
                if let Some(result) = message.queue_edit_result {
                    self.queue_edit_result(&result);
                }
            }
            "LAN_TRACK_BOUNDARY" => {
                if let Some(last) = finished_last_in_playlist(self.ui.room.as_ref(), &message) {
                    let _ = self.app.emit(super::EVENT_TRACK_END, last);
                }
            }
            _ => {}
        }
    }

    async fn welcome(&mut self, message: LanMessage) {
        let (Some(room), Some(client_id)) = (message.room.clone(), message.client_id.clone())
        else {
            self.leave(Some("VERSION")).await;
            return;
        };
        if message.protocol_version != LAN_PROTOCOL_VERSION {
            self.leave(Some("VERSION")).await;
            return;
        }
        self.hello.room_id = Some(room.id.clone());
        if let (Some(port), Some(token)) = (message.media_port, message.media_token.clone()) {
            if let Ok(port) = u16::try_from(port) {
                self.media = Some(MediaEndpoint {
                    authority: authority(&self.target_host, port),
                    token,
                });
            }
        }
        self.connected = true;
        self.attempts = 0;
        self.reconnect_at = None;
        self.connect_deadline = None;
        self.response_at = now_ms();
        self.pending_playback_revision = -1;
        self.ui.phase = "SYNCING";
        self.ui.self_id = Some(client_id);
        self.ui.error = None;
        self.ui.preparing = room.playback.preparing;
        self.ui.pending_playback = None;
        if self
            .ui
            .room
            .as_ref()
            .is_some_and(|known| known.id != room.id)
        {
            self.ui.room = None;
        }
        self.update_room(room);
        self.next_probe = Some((Instant::now(), self.probe_counter, 0));
        self.resume_initial_queue();
    }

    fn room_event(&mut self, message: LanMessage) {
        let Some(event) = message.event else { return };
        if let Some(room) = event.room {
            self.update_room(room);
        }
        if event.r#type == "LOAD_AUDIO_SOURCE" {
            self.ui.preparing = true;
            self.ui.received_bytes = 0;
            self.ui.total_bytes = 0;
            match &event.stream_resource {
                Some(resource) if resource.complete_file().is_some() => {
                    self.output
                        .begin_transfer(event.load_generation, Some(resource.media_id.clone()));
                }
                _ => self.output.clear_transfer(),
            }
            self.load(LanMessage {
                track: event.track,
                track_time_seconds: event.track_time_seconds,
                load_generation: event.load_generation,
                revision: event.revision,
                stream_resource: event.stream_resource,
                presentation_resource: message.presentation_resource,
                ..LanMessage::new("LOAD")
            });
        }
    }

    fn update_room(&mut self, mut room: LanRoom) {
        if self
            .ui
            .room
            .as_ref()
            .is_some_and(|known| known.id != room.id)
        {
            return;
        }
        if room.playback.track.is_some() {
            self.handoff.playback_observed();
        }
        let previous_revision = self.ui.room.as_ref().map(|known| known.playback.revision);
        room.queue = self.ui.room.as_ref().and_then(|known| known.queue.clone());
        let playback = room.playback.clone();
        let new_preparation = playback.preparing && Some(playback.revision) != previous_revision;
        let requested = self.ui.pending_playback;
        let confirmed = requested.is_some_and(|play| {
            playback.revision > self.pending_playback_revision
                && if play {
                    playback.playing || playback.play_after_preparation
                } else {
                    !playback.playing && !playback.preparing
                }
        });
        self.ui.preparing =
            new_preparation || playback.preparing || (self.ui.preparing && playback.playing);
        self.ui.pending_playback = if confirmed { None } else { requested };
        if self.ui.pending_playback.is_none() {
            self.pending_playback_revision = -1;
        }
        self.ui.room = Some(room);
    }

    // ---- 校时 ----

    fn probe_due(&mut self) {
        let Some((_, group, index)) = self.next_probe.take() else {
            return;
        };
        if !self.connected {
            return;
        }
        let now = now_ms();
        self.pending_probes.insert((group, index), now);
        if self.pending_probes.len() > 128 {
            let oldest = self
                .pending_probes
                .iter()
                .min_by(|a, b| a.1.total_cmp(b.1))
                .map(|(key, _)| *key);
            if let Some(key) = oldest {
                self.pending_probes.remove(&key);
            }
        }
        let compensation = (neri_playback::player::start_gate::output_latency_ms()
            + f64::from(self.ui.nudge_ms))
        .max(0.0);
        self.send(LanMessage {
            t0: Some(now),
            probe_group_id: Some(group),
            probe_group_index: Some(index),
            client_rtt: Some(self.ui.rtt_ms),
            client_compensation_ms: Some(compensation),
            client_nudge_ms: Some(f64::from(self.ui.nudge_ms)),
            ..LanMessage::new("NTP_REQUEST")
        });
        self.next_probe = Some(if index == 0 {
            (Instant::now() + PROBE_GAP, group, 1)
        } else {
            self.probe_counter = self.probe_counter.wrapping_add(1);
            let wait = if self.ui.synced {
                SYNCED_PROBE_INTERVAL
            } else {
                PROBE_GAP
            };
            (Instant::now() + wait, self.probe_counter, 0)
        });
    }

    fn ntp(&mut self, message: &LanMessage, received_at: f64) {
        let (Some(group), Some(index)) = (message.probe_group_id, message.probe_group_index) else {
            return;
        };
        let Some(sent) = self.pending_probes.remove(&(group, index)) else {
            return;
        };
        let (Some(t1), Some(t2)) = (message.t1, message.t2) else {
            return;
        };
        if message.t0 != Some(sent) || t2 < t1 {
            return;
        }
        let Some(estimate) = self.estimator.response(message, received_at) else {
            return;
        };
        let first_sync = estimate.synced && !self.ui.synced;
        self.offset = estimate.offset;
        self.ui.synced = estimate.synced;
        self.ui.rtt_ms = estimate.rtt;
        self.ui.phase = if estimate.synced {
            "CONNECTED"
        } else {
            "SYNCING"
        };
        if first_sync {
            self.send(LanMessage {
                intent: Some(LAN_SYNC_CLOCK.into()),
                ..LanMessage::new("SYNC")
            });
            self.flush_ready();
        }
    }

    // ---- 共享队列 ----

    fn defer_queue_control(&mut self, message: &LanMessage) -> bool {
        let queue = self.ui.room.as_ref().and_then(|room| room.queue.as_ref());
        match LanQueueControlAdmission::decide(message, queue) {
            LanQueueControlDecision::Apply => false,
            LanQueueControlDecision::Stale => true,
            LanQueueControlDecision::Wait => {
                if self.deferred.len() >= MAX_DEFERRED_CONTROLS {
                    self.report_error("NETWORK");
                } else {
                    self.deferred.push_back(message.clone());
                }
                true
            }
        }
    }

    async fn receive_queue_chunk(&mut self, message: &LanMessage, received_at: f64) {
        let Some(chunk) = &message.queue_chunk else {
            return;
        };
        if chunk.kind != "STATE" {
            self.report_error("INVALID");
            return;
        }
        let receipt = self.assembler.accept("server", chunk, received_at);
        if let Some(error) = receipt.error {
            self.report_error(error);
            return;
        }
        if let Some(ack) = receipt.ack {
            self.send(LanMessage {
                queue_ack: Some(ack),
                ..LanMessage::new("LAN_QUEUE_ACK")
            });
        }
        if let Some(state) = receipt.message {
            Box::pin(self.receive_queue_state(state)).await;
        }
    }

    async fn receive_queue_state(&mut self, message: LanMessage) {
        let Some(queue) = message.queue_state else {
            return;
        };
        let Some(room) = self.ui.room.as_mut() else {
            return;
        };
        if queue.revision < room.queue.as_ref().map_or(-1, |known| known.revision) {
            return;
        }
        room.queue = Some(queue);
        self.settle_initial_queue();
        let pending: Vec<_> = self.deferred.drain(..).collect();
        for control in pending {
            Box::pin(self.receive(control, now_ms())).await;
        }
    }

    fn queue(&self) -> Option<&LanQueueState> {
        self.ui.room.as_ref().and_then(|room| room.queue.as_ref())
    }

    fn request_queue_edit(&mut self, mut edit: LanQueueEdit) {
        if !self.connected {
            self.report_error("NETWORK");
            return;
        }
        if edit.base_revision == 0 {
            edit.base_revision = self.queue().map_or(0, |queue| queue.revision);
        }
        if edit.request_id.is_none() {
            edit.request_id = Some(uuid::Uuid::new_v4().simple().to_string());
        }
        let offered = self.queue_sender.as_ref().is_some_and(|sender| {
            sender.offer(LanMessage {
                queue_edit: Some(edit),
                ..LanMessage::new("LAN_QUEUE_EDIT")
            })
        });
        if !offered {
            self.report_error("NETWORK");
        }
    }

    fn queue_edit_result(&mut self, result: &LanQueueEditResult) {
        if self.handoff.acknowledge(result) {
            self.settle_initial_queue();
        }
    }

    fn queue_send_failed(&mut self, code: &str) {
        self.report_error(code);
        let Some(request_id) = self
            .handoff
            .unconfirmed_upload()
            .and_then(|edit| edit.request_id.clone())
        else {
            return;
        };
        let revision = self.host.as_ref().map_or(0, HostRoom::queue_revision);
        self.queue_edit_result(&LanQueueEditResult {
            request_id,
            revision,
            code: Some(code.to_string()),
        });
    }

    fn resume_initial_queue(&mut self) {
        if let Some(upload) = self.handoff.unconfirmed_upload().cloned() {
            let confirmed = upload.request_id.as_deref().and_then(|id| {
                self.host
                    .as_ref()
                    .and_then(|host| host.initial_queue_result(id))
            });
            match confirmed {
                Some(result) => {
                    self.handoff.acknowledge(&result);
                }
                None => self.request_queue_edit(upload),
            }
        }
        self.settle_initial_queue();
    }

    fn settle_initial_queue(&mut self) {
        if !self.connected {
            return;
        }
        let revision = self.queue().map_or(0, |queue| queue.revision);
        let ready = self.handoff.take_ready(revision);
        if let Some(edit) = ready.edit {
            self.request_queue_edit(edit);
        }
        if let Some(initial) = ready.initial {
            self.start_initial_playback(initial);
        }
    }

    fn start_initial_playback(&mut self, initial: InitialPlayback) {
        let Some(host) = self.host.as_ref() else {
            return;
        };
        let queue = host.queue();
        let expected = host.initial_commit_current_id();
        let mismatch = queue
            .as_ref()
            .is_some_and(|queue| expected.is_none() || queue.current_id != expected);
        if host.has_playback() || mismatch {
            self.handoff.playback_observed();
            return;
        }
        let track = clean_track(&initial.track);
        self.send(LanMessage {
            intent: Some(
                if initial.playing {
                    "START"
                } else {
                    "START_PAUSED"
                }
                .into(),
            ),
            audio_source: Some(track.stable_key.clone()),
            track: Some(track),
            track_time_seconds: Some(initial.position),
            queue_revision: Some(queue.map_or(0, |queue| queue.revision)),
            queue_current_id: expected,
            ..LanMessage::new("PLAY")
        });
    }

    // ---- 错误与界面命令 ----

    pub(super) fn report_error(&mut self, code: &str) {
        if code != "LOADING" {
            self.pending_playback_revision = -1;
        }
        if code == "LOADING" {
            self.ui.error = self
                .ui
                .audio_suspended
                .then(|| "AUDIO_SUSPENDED".to_string());
            self.ui.preparing = true;
        } else {
            self.ui.error = Some(code.to_string());
            self.ui.preparing = false;
            self.ui.pending_playback = None;
        }
    }

    pub(super) fn clear_error(&mut self) {
        // 挂起只由用户恢复解除；期间照常准备的新曲目不能把提示清掉
        self.ui.error = self
            .ui
            .audio_suspended
            .then(|| "AUDIO_SUSPENDED".to_string());
        self.ui.preparing = false;
        self.ui.received_bytes = 0;
        self.ui.total_bytes = 0;
    }

    fn queue_error(&mut self, code: &str) {
        self.ui.error = Some(if code == "SOURCE" {
            "QUEUE_SOURCE".into()
        } else {
            code.to_string()
        });
        self.ui.preparing = self.ui.preparing
            && self
                .ui
                .room
                .as_ref()
                .is_some_and(|room| room.playback.track.is_some());
    }

    async fn room_error(&mut self, code: &str) {
        if code == "VERSION" {
            self.leave(Some(code)).await;
            return;
        }
        if can_retry_playback(Some(code)) {
            self.output.clear_transfer();
            self.cancel_source();
            self.output.close(&self.app);
        }
        self.report_error(code);
    }

    fn client_state(&self) -> LanSessionState {
        LanSessionState {
            room: self.ui.room.clone(),
            error: self.ui.error.clone(),
            audio_suspended: self.ui.audio_suspended,
            pending_playback: self.ui.pending_playback,
            ..LanSessionState::default()
        }
    }

    fn ui_command(&mut self, command: UiCommand) {
        match command {
            UiCommand::Request {
                intent,
                track,
                position,
            } => {
                if !self.connected {
                    self.report_error("NETWORK");
                    return;
                }
                if self.ui.audio_suspended && matches!(intent.as_str(), "TOGGLE" | "PLAY_PAUSE") {
                    // 房间还在放时只恢复本机：重新对齐房间，而不是去暂停或重试整个房间
                    if resumes_only_this_device(&self.client_state()) {
                        self.resync();
                        return;
                    }
                    self.end_suspension();
                }
                let intent = if intent == "TOGGLE" {
                    play_pause_intent(&self.client_state(), self.output.play_scheduled())
                        .to_string()
                } else {
                    intent
                };
                self.send_playback_request(&intent, track, position);
            }
            UiCommand::QueueEdit(edit) => {
                // 初始队列还没确认时先暂存，确认后按最新版本发出
                if let Some(edit) = self.handoff.offer(edit) {
                    self.request_queue_edit(edit);
                }
            }
            UiCommand::Permissions(permissions) => {
                if self.connected && self.ui.hosting {
                    self.send(LanMessage {
                        permissions: Some(permissions),
                        ..LanMessage::new("LAN_PERMISSIONS")
                    });
                }
            }
            UiCommand::Volume { value, member } => {
                let kind = if member.is_some() {
                    "LAN_MEMBER_VOLUME"
                } else {
                    "SET_GLOBAL_VOLUME"
                };
                self.send(LanMessage {
                    client_id: member,
                    volume: Some(value.clamp(0.0, 1.0)),
                    ..LanMessage::new(kind)
                });
            }
            UiCommand::Nudge(delta) => {
                let previous = self.ui.nudge_ms;
                let next = (previous + delta).clamp(-NUDGE_LIMIT_MS, NUDGE_LIMIT_MS);
                if next != previous {
                    self.ui.nudge_ms = next;
                    self.nudge_changed(next - previous);
                }
            }
            UiCommand::Sync => self.resync(),
            UiCommand::Suspend => self.suspend(),
            UiCommand::PublishSource {
                request,
                source,
                cover_url,
            } => {
                self.publish_source(request, source, cover_url);
            }
            UiCommand::SourceFailed { request, code } => {
                if let Some(generation) = self.source_generation_for(request) {
                    self.source_generation = None;
                    self.send(LanMessage {
                        load_generation: Some(generation),
                        code: Some(code),
                        ..LanMessage::new("LAN_STREAM_FAILED")
                    });
                }
            }
        }
    }

    fn mark_pending_playback(&mut self, playing: bool) {
        self.pending_playback_revision = self
            .ui
            .room
            .as_ref()
            .map_or(-1, |room| room.playback.revision);
        self.ui.pending_playback = Some(playing);
        self.ui.error = None;
    }

    fn current_key(&self) -> Option<String> {
        self.ui
            .room
            .as_ref()?
            .playback
            .track
            .as_ref()
            .map(|track| track.stable_key.clone())
    }

    fn send_playback_request(&mut self, intent: &str, track: Option<LanTrack>, position: f64) {
        match intent {
            "STEP" => {
                let audio_source = self.current_key();
                self.send(LanMessage {
                    audio_source,
                    track_time_seconds: Some(if position < 0.0 { -1.0 } else { 1.0 }),
                    ..LanMessage::new("LAN_REQUEST_STEP")
                });
            }
            "NEXT" if track.is_none() => self.report_error("SOURCE"),
            "PAUSE" => {
                self.mark_pending_playback(false);
                let audio_source = self.current_key();
                self.send(LanMessage {
                    audio_source,
                    track_time_seconds: Some(position.max(0.0)),
                    ..LanMessage::new("PAUSE")
                });
            }
            _ => {
                let target = if intent == "NEXT" {
                    track
                } else {
                    self.ui
                        .room
                        .as_ref()
                        .and_then(|room| room.playback.track.clone())
                        .or(track)
                };
                let clean = target.as_ref().map(clean_track);
                let command =
                    if intent == "PLAY_PAUSE" && can_retry_playback(self.ui.error.as_deref()) {
                        "RETRY"
                    } else {
                        intent
                    };
                if intent == "PLAY_PAUSE" {
                    self.mark_pending_playback(true);
                }
                self.send(LanMessage {
                    audio_source: clean.as_ref().map(|track| track.stable_key.clone()),
                    intent: Some(command.into()),
                    track: clean,
                    track_time_seconds: Some(position.max(0.0)),
                    ..LanMessage::new("PLAY")
                });
            }
        }
    }

    // ---- 主控音源 ----

    fn publish_stream(&mut self, message: LanMessage) {
        let (Some(track), Some(generation)) = (message.track, message.load_generation) else {
            return;
        };
        self.cancel_source();
        let request = SOURCE_REQUESTS.fetch_add(1, Ordering::Relaxed) + 1;
        self.source_generation = Some(generation);
        self.source_request = Some(request);
        self.source_track = Some(track.clone());
        self.ui.preparing = true;
        self.ui.received_bytes = 0;
        self.ui.total_bytes = 0;
        self.ui.error = None;
        let _ = self.app.emit(
            EVENT_HOST_SOURCE,
            serde_json::json!({ "request": request, "generation": generation, "track": track }),
        );
    }

    /// 只认当前这次音源请求的回复
    fn source_generation_for(&self, request: u64) -> Option<i64> {
        self.source_generation
            .filter(|_| self.ui.hosting && self.source_request == Some(request))
    }

    fn publish_source(
        &mut self,
        request: u64,
        source: super::PublishedSource,
        cover_url: Option<String>,
    ) {
        let Some(generation) = self.source_generation_for(request) else {
            return;
        };
        let Some(host) = self.host.as_ref() else {
            return;
        };
        let media = std::sync::Arc::clone(&host.media);
        if let Some(previous) = self.source_task.take() {
            previous.abort();
        }
        self.source_attempt += 1;
        let attempt = self.source_attempt;
        let state = self.app.state::<crate::state::AppState>();
        let upstream = match &source {
            super::PublishedSource::Url { url, .. } => {
                crate::commands::player_cmd::media_client(&state, url)
            }
            super::PublishedSource::File { .. } => state.http(),
        };
        // 自建服务器的封面要用它自己的客户端取，其余沿用音源的
        let cover_client = cover_url
            .as_deref()
            .filter(|url| neri_platform::api::subsonic::resource::is_server_resource(url))
            .map_or_else(
                || upstream.clone(),
                |url| crate::commands::player_cmd::media_client(&state, url),
            );
        let spool_dir = self.cache_dir.join("relay");
        let tx = self.tx.clone();
        let track = self.source_track.clone();
        self.source_task = Some(tokio::spawn(async move {
            let result = source::publish(&media, upstream, source, &spool_dir).await;
            let media_id = result
                .as_ref()
                .ok()
                .map(|publication| publication.resource.media_id.clone());
            let _ = tx.send(Input::SourcePublished {
                attempt,
                generation,
                result,
            });
            let (Some(media_id), Some(track)) = (media_id, track) else {
                return;
            };
            if let Some((resource, extras)) =
                source::publish_presentation(&media, cover_client, &track, cover_url).await
            {
                let _ = tx.send(Input::PresentationPublished {
                    media_id,
                    resource,
                    extras,
                });
            }
        }));
    }

    fn source_published(&mut self, generation: i64, result: Result<Publication, String>) {
        if self.source_generation != Some(generation) || !self.connected {
            return;
        }
        match result {
            Ok(publication) => {
                let resource = publication.resource.clone();
                if let Some(host) = self.host.as_mut() {
                    host.keep(publication);
                }
                self.send(LanMessage {
                    load_generation: Some(generation),
                    stream_resource: Some(resource),
                    ..LanMessage::new("LAN_STREAM_PUBLISHED")
                });
            }
            Err(code) => {
                self.source_generation = None;
                let code = if can_retry_playback(Some(&code)) {
                    code
                } else {
                    "SOURCE".into()
                };
                self.send(LanMessage {
                    load_generation: Some(generation),
                    code: Some(code),
                    ..LanMessage::new("LAN_STREAM_FAILED")
                });
            }
        }
    }

    /// 本机安全暂停（睡眠定时、输出设备拔出）：只静音这台设备，房间和其他成员照常播放。
    /// 主控的本机输出决定房间何时播完，主控的安全暂停由前端转成房间暂停
    fn suspend(&mut self) {
        self.ui.audio_suspended = true;
        self.output.silence_local(&self.app);
        self.report_error("AUDIO_SUSPENDED");
    }

    fn end_suspension(&mut self) {
        self.ui.audio_suspended = false;
        self.ui.error = None;
    }

    /// 重新对齐房间；本机挂起也由此解除
    fn resync(&mut self) {
        if self.ui.audio_suspended {
            self.end_suspension();
        }
        self.output.reset_recovery();
        self.send(LanMessage::new("SYNC"));
    }

    fn stalled(&mut self, generation: u64) {
        if self.output.finished(generation) && self.connected {
            self.fail_output("SOURCE");
        }
    }

    /// 本机输出无法继续：静音并向主控报告当前音源装载失败
    fn fail_output(&mut self, code: &str) {
        self.output.silence_local(&self.app);
        self.report_error(code);
        let Some(media_id) = self.output.media_id.clone().filter(|_| self.connected) else {
            return;
        };
        let revision = self.output.revision;
        self.send(LanMessage {
            revision: Some(revision),
            load_generation: Some(revision),
            media_id: Some(media_id),
            code: Some(code.into()),
            ..LanMessage::new("LAN_LOAD_FAILED")
        });
    }

    fn track_ended(&mut self, generation: u64) {
        if !self.output.finished(generation) {
            return;
        }
        if !self.ui.hosting || !self.connected {
            return;
        }
        let (Some(media_id), Some(audio_source)) =
            (self.output.media_id.clone(), self.current_key())
        else {
            return;
        };
        let revision = self.output.revision;
        let message = track_finished(audio_source, media_id, revision, self.queue());
        self.send(message);
    }
}

/// 桌面主控新建房间时默认允许成员调统一音量；协议默认值（缺省即不允许）不变，
/// 所以不能改 LanPermissions::default，否则会把 Android 省略的字段读成允许
fn host_permissions() -> LanPermissions {
    LanPermissions {
        volume: true,
        ..LanPermissions::default()
    }
}

#[cfg(test)]
mod tests {
    use super::{host_permissions, initial_window, parse_address};
    use neri_lanltw::model::LanTrack;
    use neri_lanltw::queue_transfer::MAX_ENTRIES;

    #[test]
    fn new_rooms_let_members_change_the_shared_volume() {
        let permissions = host_permissions();
        assert!(permissions.play_pause && permissions.seek && permissions.volume);
        // 协议里缺省表示不允许，开着时必须显式发给 Android 成员
        let wire = serde_json::to_value(permissions).unwrap();
        assert_eq!(wire["volume"], serde_json::json!(true));
        assert!(!neri_lanltw::model::LanPermissions::default().volume);
    }

    #[test]
    fn manual_addresses_accept_android_forms() {
        assert_eq!(
            parse_address("192.168.1.8:41234"),
            Some((
                "ws://192.168.1.8:41234/ws".into(),
                "192.168.1.8".into(),
                41234
            ))
        );
        assert_eq!(
            parse_address("ws://10.0.0.2:9000/ws").map(|a| a.2),
            Some(9000)
        );
        assert_eq!(
            parse_address("http://[fe80::1]:9000").map(|a| a.1),
            Some("fe80::1".into())
        );
        assert!(parse_address("https://a:1").is_none());
        assert!(parse_address("user:pw@host:1").is_none());
    }

    #[test]
    fn oversized_initial_queue_keeps_current_track() {
        let tracks: Vec<LanTrack> = (0..MAX_ENTRIES + 500)
            .map(|index| LanTrack {
                stable_key: index.to_string(),
                ..LanTrack::default()
            })
            .collect();
        let (window, current) = initial_window(tracks.clone(), 2_300);
        assert_eq!(window.len(), MAX_ENTRIES);
        assert_eq!(window[current].stable_key, "2300");
        // 越界索引退到最后一首，而不是让建房任务越界
        let (window, current) = initial_window(tracks, usize::MAX);
        assert_eq!(window[current].stable_key, (MAX_ENTRIES + 499).to_string());
    }
}
