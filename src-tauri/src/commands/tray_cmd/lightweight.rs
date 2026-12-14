//! 主窗口释放后，托盘、播放引擎和单实例服务仍由原生进程持有。
//! destroy 只投递销毁请求，收到 Destroyed 后才能再次使用同一个窗口标签。

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::time::Instant;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};
use tauri_plugin_global_shortcut::Shortcut;

use super::{is_available, QUITTING};
use crate::commands::{desktop_lyrics_cmd, stats_cmd, user_data_cmd};
use crate::startup::main_window;
use crate::state::AppState;
use neri_common::error::{AppError, AppResult};
use neri_library::library::playback_queue::PlaybackStateInput;

static SESSION: Mutex<Option<Session>> = Mutex::new(None);

#[derive(Debug, PartialEq, Eq)]
enum Phase {
    Releasing,
    Dormant,
    Restoring,
}

pub(super) enum Request<'a> {
    Show,
    Event(&'static str, &'a Value),
}

#[derive(Default)]
struct PendingActions {
    show_window: bool,
    events: Vec<(&'static str, Value)>,
}

impl PendingActions {
    fn push(&mut self, request: Request<'_>) {
        match request {
            Request::Show => self.show_window = true,
            Request::Event(name, payload) => self.events.push((name, payload.clone())),
        }
    }

    fn needs_window(&self) -> bool {
        self.show_window || !self.events.is_empty()
    }
}

impl Phase {
    /// 仅允许一次 Dormant → Restoring。销毁中的请求留给 Destroyed 回调处理。
    fn begin_restore(&mut self, pending: &PendingActions) -> bool {
        if *self != Self::Dormant || !pending.needs_window() {
            return false;
        }
        *self = Self::Restoring;
        true
    }
}

#[derive(Clone, Copy)]
struct Bounds {
    position: Option<PhysicalPosition<i32>>,
    size: Option<PhysicalSize<u32>>,
    maximized: bool,
}

impl Bounds {
    fn capture(window: &WebviewWindow) -> Self {
        Self {
            position: window.outer_position().ok(),
            size: window.inner_size().ok(),
            maximized: window.is_maximized().unwrap_or(false),
        }
    }

    fn apply(self, window: &WebviewWindow) {
        if let Some(position) = self.position {
            let _ = window.set_position(position);
        }
        if let Some(size) = self.size {
            let _ = window.set_size(size);
        }
        if self.maximized {
            let _ = window.maximize();
        }
    }
}

/// 临时状态只保存在本进程内。队列由用户数据库恢复，取流和随机播放细节由前端原样接回。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowSnapshot {
    route: String,
    now_playing: bool,
    playback: PlaybackSnapshot,
    ms_until_play_count: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct PlaybackSnapshot {
    generation: Option<u64>,
    #[serde(flatten)]
    frontend: serde_json::Map<String, Value>,
}

struct Session {
    phase: Phase,
    bounds: Bounds,
    snapshot: WindowSnapshot,
    playback_state: PlaybackStateInput,
    stats: Option<stats_cmd::PlaybackSessionInput>,
    shortcuts: HashMap<u32, String>,
    started: Instant,
    pending: PendingActions,
}

impl Session {
    fn listened_ms(&self) -> u64 {
        if self.stats.is_some() {
            self.started.elapsed().as_millis() as u64
        } else {
            0
        }
    }
}

pub fn active() -> bool {
    SESSION.lock().is_some() && !QUITTING.load(Ordering::Acquire)
}

/// 没有窗口时 Tauri 会自动退出。托盘退出的落盘流程完成后会显式调用 app.exit(0)。
pub fn prevent_implicit_exit() -> bool {
    SESSION.lock().is_some() || QUITTING.load(Ordering::Acquire)
}

/// 恢复期间显式打开窗口优先于开机自启时的静默设置。
pub fn stays_in_tray() -> Option<bool> {
    SESSION
        .lock()
        .as_ref()
        .map(|session| !session.pending.show_window)
}

fn can_release(app: &AppHandle, window: &WebviewWindow) -> bool {
    // 落盘期间用户可能已经点过托盘，普通最小化、托盘不可用和正在退出也不释放。
    is_available()
        && !QUITTING.load(Ordering::Acquire)
        && !window.is_visible().unwrap_or(true)
        && app
            .get_webview_window(desktop_lyrics_cmd::WINDOW_LABEL)
            .is_none()
}

#[tauri::command]
pub fn release_main_window(
    app: AppHandle,
    window: WebviewWindow,
    snapshot: WindowSnapshot,
    playback_state: PlaybackStateInput,
    stats: Option<stats_cmd::PlaybackSessionInput>,
    shortcuts: HashMap<String, String>,
) -> AppResult<()> {
    super::require_window(&window, main_window::LABEL)?;
    if !can_release(&app, &window) {
        return Ok(());
    }
    let bounds = Bounds::capture(&window);
    let shortcuts = shortcuts
        .into_iter()
        .filter_map(|(accelerator, action)| {
            let shortcut = accelerator.parse::<Shortcut>().ok()?;
            Some((shortcut.id(), action))
        })
        .collect();
    {
        let mut slot = SESSION.lock();
        if slot.is_some() {
            return Ok(());
        }
        *slot = Some(Session {
            phase: Phase::Releasing,
            bounds,
            snapshot,
            playback_state,
            stats,
            shortcuts,
            started: Instant::now(),
            pending: PendingActions::default(),
        });
    }
    if let Err(error) = window.destroy() {
        SESSION.lock().take();
        return Err(AppError::Other(error.to_string()));
    }
    super::release_hidden_popup(&app);
    log::info!(target: "tray", "released the main window");
    Ok(())
}

/// 最后一个窗口销毁引起的自动退出由事件循环拦截。销毁途中到达的打开请求在这里补办。
pub fn destroyed(app: &AppHandle) -> bool {
    let restore = {
        let mut guard = SESSION.lock();
        let Some(session) = guard.as_mut() else {
            return false;
        };
        if session.phase != Phase::Releasing {
            return false;
        }
        session.phase = Phase::Dormant;
        session.phase.begin_restore(&session.pending)
    };
    if restore {
        rebuild(app);
    }
    true
}

/// 有些托盘操作、媒体键与自动切歌需要前端的队列和取流逻辑。
/// 后台唤醒仍隐藏窗口，等新页面注册监听器后按顺序交付事件。
pub(super) fn request(app: &AppHandle, request: Request<'_>) -> bool {
    let restore = {
        let mut guard = SESSION.lock();
        let Some(session) = guard.as_mut() else {
            return false;
        };
        session.pending.push(request);
        session.phase.begin_restore(&session.pending)
    };
    if restore {
        rebuild(app);
    }
    true
}

/// 快捷键仍由插件注册，原 WebView 的 JS 回调已随页面释放。
pub fn shortcut_pressed(app: &AppHandle, shortcut: &Shortcut) {
    let action = SESSION
        .lock()
        .as_ref()
        .and_then(|session| session.shortcuts.get(&shortcut.id()).cloned());
    if let Some(action) = action {
        if action == "show_window" {
            super::show_main_window(app);
        } else {
            super::send_main_event(app, "tray:shortcut", action.into());
        }
    }
}

fn rebuild(app: &AppHandle) {
    let app = app.clone();
    // WebView2 不能在托盘事件回调中同步创建。
    tauri::async_runtime::spawn_blocking(move || {
        if QUITTING.load(Ordering::Acquire) {
            return;
        }
        let window = match main_window::build(&app) {
            Ok(window) => window,
            Err(error) => {
                log::error!(target: "tray", "main window restore failed: {error}");
                if let Some(session) = SESSION.lock().as_mut() {
                    session.phase = Phase::Dormant;
                }
                return;
            }
        };
        let bounds = SESSION.lock().as_ref().map(|session| session.bounds);
        if let Some(bounds) = bounds {
            bounds.apply(&window);
        }
        // 缩略图按钮附着于原生窗口。即使曲目和播放状态相同，新窗口也要重新收到一次。
        if let Some(runtime) = super::TRAY.lock().as_mut() {
            runtime.sent_thumbbar = None;
        }
        super::refresh(&app);
    });
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayRestore {
    snapshot: WindowSnapshot,
    loaded_generation: Option<u64>,
    position_ms: u64,
    duration_ms: u64,
    is_playing: bool,
    ended: bool,
    elapsed_ms: u64,
    hidden: bool,
}

pub fn restore_state(state: &AppState) -> Option<TrayRestore> {
    let (snapshot, elapsed_ms, hidden) = {
        let guard = SESSION.lock();
        let session = guard.as_ref()?;
        (
            session.snapshot.clone(),
            session.listened_ms(),
            !session.pending.show_window,
        )
    };
    let player = state.player.lock();
    let loaded_generation = player
        .loaded_generation()
        .filter(|generation| *generation == state.playback_generation.load(Ordering::Acquire));
    Some(TrayRestore {
        snapshot,
        loaded_generation,
        position_ms: player.position_ms(),
        duration_ms: player.duration_ms,
        is_playing: player.is_playing,
        ended: player.ended_transition().is_some(),
        elapsed_ms,
        hidden,
    })
}

/// 直接从托盘退出时没有主页面来结算，沿用已落库的队列，只更新同一播放请求的进度和统计。
pub fn quit_if_unloaded(app: &AppHandle) -> bool {
    let Some(session) = SESSION.lock().take() else {
        return false;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        session.flush_before_exit(&app).await;
        app.exit(0);
    });
    true
}

impl Session {
    async fn flush_before_exit(mut self, app: &AppHandle) {
        let Some(generation) = self.snapshot.playback.generation else {
            return;
        };
        let state = app.state::<AppState>();
        let (position, ended) = {
            let player = state.player.lock();
            if player.loaded_generation() != Some(generation)
                || state.playback_generation.load(Ordering::Acquire) != generation
            {
                return;
            }
            (player.position_ms(), player.ended_transition().is_some())
        };
        let listened_ms = self.listened_ms() as i64;
        if self.playback_state.position_ms.is_some() {
            self.playback_state.position_ms = Some(position as f64);
            if let Err(error) = user_data_cmd::save_playback_state(self.playback_state).await {
                log::warn!(target: "tray", "could not save playback progress: {error}");
            }
        }
        if let Some(mut stats) = self.stats {
            stats.listened_ms = listened_ms;
            let count_play = self
                .snapshot
                .ms_until_play_count
                .is_some_and(|remaining| ended || listened_ms >= remaining);
            stats.play_count_increment = i32::from(count_play);
            if let Err(error) = stats_cmd::record_playback_session(stats, app.clone(), state).await
            {
                log::warn!(target: "tray", "could not save playback stats: {error}");
            }
        }
    }
}

pub fn ready(app: &AppHandle) {
    let session = SESSION
        .lock()
        .take_if(|session| session.phase == Phase::Restoring);
    let Some(session) = session else { return };
    if session.pending.show_window {
        super::show_main_window(app);
    }
    for (name, payload) in session.pending.events {
        if let Err(error) = app.emit_to(main_window::LABEL, name, payload) {
            log::warn!(target: "tray", "could not replay {name}: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopen_during_release_waits_for_destruction_and_builds_only_once() {
        let mut phase = Phase::Releasing;
        let mut pending = PendingActions::default();
        pending.push(Request::Show);
        assert!(!phase.begin_restore(&pending));
        phase = Phase::Dormant;
        assert!(phase.begin_restore(&pending));
        pending.push(Request::Show);
        assert!(!phase.begin_restore(&pending));
        assert_eq!(phase, Phase::Restoring);
    }

    #[test]
    fn background_actions_wait_in_order_and_only_explicit_open_reveals_the_window() {
        let mut phase = Phase::Dormant;
        let mut pending = PendingActions::default();
        assert!(!phase.begin_restore(&pending));
        pending.push(Request::Event("media:next", &Value::Null));
        assert!(phase.begin_restore(&pending));
        pending.push(Request::Event("media:pause", &Value::Null));
        assert!(!pending.show_window);
        pending.push(Request::Show);
        assert!(pending.show_window);
        assert!(!phase.begin_restore(&pending));
        assert_eq!(
            pending.events,
            [("media:next", Value::Null), ("media:pause", Value::Null)]
        );
    }
}
