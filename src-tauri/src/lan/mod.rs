//! 局域网一起听（与 Android 协议 v9 互通）。一个会话就是一个串行处理所有输入的任务，
//! 主控在同一个任务里同时运行房间引擎，自己再经回环连接以成员身份加入，播放路径与成员一致

mod host;
mod output;
mod queue_sender;
mod session;
mod source;

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;

use neri_lanltw::model::{LanPermissions, LanQueueEdit, LanRoom, LanTrack};
use neri_lanltw::net::discovery::{DiscoveredRoom, LanDiscovery};
use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc;

pub use source::PublishedSource;

use crate::state::AppState;

pub(crate) const EVENT_STATE: &str = "lan:state";
const EVENT_NEARBY: &str = "lan:nearby";
pub(crate) const EVENT_PRESENTATION: &str = "lan:presentation";
pub(crate) const EVENT_HOST_SOURCE: &str = "lan:host_source";
pub(crate) const EVENT_TRACK_END: &str = "lan:track_end";
const NUDGE_LIMIT_MS: i32 = 2_000;

/// 前端看到的会话状态；房间字段直接沿用协议线格式
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanUiState {
    pub phase: &'static str,
    pub room: Option<LanRoom>,
    pub self_id: Option<String>,
    pub hosting: bool,
    pub address: String,
    pub port: u16,
    pub synced: bool,
    pub rtt_ms: f64,
    pub nudge_ms: i32,
    pub error: Option<String>,
    pub preparing: bool,
    pub received_bytes: i64,
    pub total_bytes: i64,
    pub audio_suspended: bool,
    pub pending_playback: Option<bool>,
    pub engine_generation: Option<u64>,
    pub output_playing: bool,
}

impl LanUiState {
    fn idle(nudge_ms: i32, error: Option<String>) -> Self {
        Self {
            phase: "IDLE",
            room: None,
            self_id: None,
            hosting: false,
            address: String::new(),
            port: 0,
            synced: false,
            rtt_ms: 0.0,
            nudge_ms,
            error,
            preparing: false,
            received_bytes: 0,
            total_bytes: 0,
            audio_suspended: false,
            pending_playback: None,
            engine_generation: None,
            output_playing: false,
        }
    }

    pub(crate) fn active(&self) -> bool {
        self.phase != "IDLE"
    }
}

/// 建房时带上本机当前播放，房间按它开始
#[derive(Clone, Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanHostRequest {
    pub name: String,
    #[serde(default)]
    pub tracks: Vec<LanTrack>,
    #[serde(default)]
    pub current_index: usize,
    #[serde(default)]
    pub position_seconds: f64,
    #[serde(default)]
    pub playing: bool,
    #[serde(default)]
    pub repeat_mode: i32,
    #[serde(default)]
    pub shuffle_enabled: bool,
}

pub(crate) enum UiCommand {
    Request {
        intent: String,
        track: Option<LanTrack>,
        position: f64,
    },
    QueueEdit(LanQueueEdit),
    Permissions(LanPermissions),
    Volume {
        value: f32,
        member: Option<String>,
    },
    Nudge(i32),
    Sync,
    /// 本机安全暂停（睡眠定时、输出设备拔出）：不受房间权限限制
    Suspend,
    PublishSource {
        request: u64,
        source: PublishedSource,
        cover_url: Option<String>,
    },
    SourceFailed {
        request: u64,
        code: String,
    },
}

pub enum Start {
    Host(LanHostRequest),
    Join {
        address: String,
        room_id: Option<String>,
        name: String,
    },
}

struct Running {
    tx: mpsc::UnboundedSender<session::Input>,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
pub struct LanService {
    running: tokio::sync::Mutex<Option<Running>>,
    /// 播放器线程的通知走这里：命令占着 running 锁时也不能丢掉播完或断流
    player_events: Mutex<Option<mpsc::UnboundedSender<session::Input>>>,
    state: Mutex<Option<LanUiState>>,
    nudge_ms: AtomicI32,
    discovery: Mutex<Option<Arc<LanDiscovery>>>,
    browsing: Mutex<bool>,
}

fn valid_name(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty() && trimmed.encode_utf16().count() <= 24
}

impl LanService {
    pub fn state(&self) -> LanUiState {
        self.state
            .lock()
            .clone()
            .unwrap_or_else(|| LanUiState::idle(self.nudge_ms.load(Ordering::Acquire), None))
    }

    pub(crate) fn publish_state(&self, app: &AppHandle, state: LanUiState) {
        self.nudge_ms.store(state.nudge_ms, Ordering::Release);
        let _ = app.emit(EVENT_STATE, &state);
        *self.state.lock() = Some(state);
    }

    pub(crate) fn discovery(&self) -> Option<Arc<LanDiscovery>> {
        let mut slot = self.discovery.lock();
        if slot.is_none() {
            *slot = LanDiscovery::new().ok().map(Arc::new);
        }
        slot.clone()
    }

    pub async fn start(&self, app: &AppHandle, start: Start) -> Result<(), String> {
        let name = match &start {
            Start::Host(request) => request.name.clone(),
            Start::Join { name, .. } => name.clone(),
        };
        let error = if !valid_name(&name) {
            Some("NAME")
        } else if app.state::<AppState>().lt_session.lock().room_id.is_some() {
            Some("CLOUD_ACTIVE")
        } else if neri_playback::player::exclusive_output_requested() {
            // 独占输出拿不到可预测的出声时刻，无法按计划同步
            Some("OUTPUT")
        } else if matches!(&start, Start::Host(request) if request.tracks.is_empty()) {
            Some("SOURCE")
        } else {
            None
        };
        if let Some(code) = error {
            return Err(code.to_string());
        }
        let mut running = self.running.lock().await;
        if let Some(previous) = running.take() {
            stop_running(previous).await;
        }
        let nudge = self.nudge_ms.load(Ordering::Acquire);
        let (tx, rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(session::run(app.clone(), start, nudge, tx.clone(), rx));
        *self.player_events.lock() = Some(tx.clone());
        *running = Some(Running { tx, task });
        Ok(())
    }

    pub async fn leave(&self, app: &AppHandle) {
        *self.player_events.lock() = None;
        if let Some(previous) = self.running.lock().await.take() {
            stop_running(previous).await;
        }
        self.publish_state(
            app,
            LanUiState::idle(self.nudge_ms.load(Ordering::Acquire), None),
        );
    }

    pub(crate) async fn send(&self, command: UiCommand) -> Result<(), String> {
        match self.running.lock().await.as_ref() {
            Some(running) if !running.task.is_finished() => running
                .tx
                .send(session::Input::Ui(command))
                .map_err(|_| "NETWORK".to_string()),
            _ => Err("NETWORK".into()),
        }
    }

    /// 会话没在跑时 nudge 仍可预设，下次入房生效
    pub(crate) async fn nudge(&self, app: &AppHandle, delta: i32) {
        if self.send(UiCommand::Nudge(delta)).await.is_err() {
            let next = (self.nudge_ms.load(Ordering::Acquire) + delta)
                .clamp(-NUDGE_LIMIT_MS, NUDGE_LIMIT_MS);
            self.nudge_ms.store(next, Ordering::Release);
            let mut state = self.state();
            state.nudge_ms = next;
            self.publish_state(app, state);
        }
    }

    pub(crate) fn set_discovery(&self, app: &AppHandle, enabled: bool) -> Result<(), String> {
        let Some(discovery) = self.discovery() else {
            return Err("DISCOVERY".into());
        };
        let mut browsing = self.browsing.lock();
        if enabled && !*browsing {
            let handle = app.clone();
            discovery.browse(
                neri_lanltw::model::LAN_PROTOCOL_VERSION as u32,
                move |rooms: Vec<DiscoveredRoom>| {
                    let _ = handle.emit(EVENT_NEARBY, rooms);
                },
            )?;
            *browsing = true;
        } else if !enabled && *browsing {
            discovery.stop_browse();
            *browsing = false;
            let _ = app.emit(EVENT_NEARBY, Vec::<DiscoveredRoom>::new());
        }
        Ok(())
    }

    /// 播放器报告自然播完；只有本会话驱动的那一代才算房间曲目结束
    pub fn track_ended(&self, generation: u64) {
        self.notify(session::Input::TrackEnded(generation));
    }

    /// 播放器报告断流；会话按代际判断是不是自己驱动的输出
    pub fn playback_stalled(&self, generation: u64) {
        self.notify(session::Input::Stalled(generation));
    }

    fn notify(&self, input: session::Input) {
        if let Some(tx) = self.player_events.lock().as_ref() {
            let _ = tx.send(input);
        }
    }
}

async fn stop_running(running: Running) {
    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    if running.tx.send(session::Input::Stop(done_tx)).is_ok() {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(4), done_rx).await;
    }
    running.task.abort();
}
