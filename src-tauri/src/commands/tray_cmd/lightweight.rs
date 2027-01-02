//! 主窗口释放后，托盘、播放引擎和单实例服务仍由原生进程持有。
//! destroy 只投递销毁请求，收到 Destroyed 后才能再次使用同一个窗口标签。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};
use tauri_plugin_global_shortcut::Shortcut;

use super::{is_available, quit};
use crate::commands::{desktop_lyrics_cmd, neural_cmd, stats_cmd, user_data_cmd};
use crate::startup::{main_window, MAIN_WINDOW_REVEAL_TIMEOUT};
use crate::state::AppState;
use neri_common::error::{AppError, AppResult};
use neri_library::library::playback_queue::PlaybackStateInput;

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
/// 每次重建加一。页面一直没报就绪时，超时兜底只处理自己那一次重建。
static RESTORE_EPOCH: AtomicU64 = AtomicU64::new(0);

/// 结算要读引擎、写数据库，同一时间只做一份；重建页面和退出都等在途的写完，
/// 较旧的进度才不会盖住之后写的
static SETTLING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// 标题栏中点向下取样的距离：落在某个显示器的工作区内，用户才拖得动窗口。
const TITLE_BAR_PROBE_PX: i64 = 16;
/// 与前端 longFormProgress 一致：15 分钟以上的内容记住进度，接近片尾记 0，太靠前不记。
const LONG_FORM_MIN_DURATION_MS: u64 = 15 * 60 * 1000;
const LONG_FORM_MIN_RESUME_MS: u64 = 5_000;
const LONG_FORM_COMPLETION_TOLERANCE_MS: u64 = 30_000;

#[derive(Debug, PartialEq, Eq)]
enum Phase {
    Releasing,
    Dormant,
    Restoring,
    /// 重建的页面迟迟没有报就绪：窗口交还普通的显示流程，恢复数据留到页面就绪时再释放
    Revealed,
}

pub(super) enum Request<'a> {
    Show,
    Event(&'static str, &'a Value),
    /// 桌面环境改了音量，引擎已经生效：只等页面重建时补给它，不为此唤醒页面
    Volume(f64),
    /// 这首快放完了：先把隐藏的页面建好，由它无缝接下一首
    NextTrack,
}

#[derive(Default)]
struct PendingActions {
    show_window: bool,
    next_track: bool,
    events: Vec<(&'static str, Value)>,
    volume: Option<f64>,
}

impl PendingActions {
    fn push(&mut self, request: Request<'_>) {
        match request {
            Request::Show => self.show_window = true,
            Request::Event(name, payload) => self.events.push((name, payload.clone())),
            Request::Volume(volume) => self.volume = Some(volume),
            Request::NextTrack => self.next_track = true,
        }
    }

    /// 取走要补发给页面的事件。音量排在最前：它已经生效，后面的操作都在它之后
    fn take_events(&mut self) -> Vec<(&'static str, Value)> {
        let volume = self.volume.take().map(super::volume_event);
        volume.into_iter().chain(self.events.drain(..)).collect()
    }

    /// 页面超时显示后：打开请求走普通的显示流程（只记下来），事件仍排队。返回是否由会话接手
    fn push_revealed(&mut self, request: Request<'_>) -> bool {
        let queued = !matches!(request, Request::Show);
        self.push(request);
        queued
    }

    fn needs_window(&self) -> bool {
        self.show_window || self.next_track || !self.events.is_empty()
    }
}

impl Phase {
    /// 恢复超时：Restoring → Revealed。会话和待补发的事件都留到页面就绪，那时它的监听器才注册好。
    fn reveal(&mut self) -> bool {
        if *self != Self::Restoring {
            return false;
        }
        *self = Self::Revealed;
        true
    }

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
    /// 最小化时系统把窗口移到屏幕外，最大化时读到的是铺满屏幕的尺寸，两者都不是还原尺寸。
    /// 最大化仍记下位置，新窗口先回到原来的显示器再最大化。
    fn capture(window: &WebviewWindow) -> Self {
        let minimized = window.is_minimized().unwrap_or(false);
        let maximized = window.is_maximized().unwrap_or(false);
        Self {
            position: window.outer_position().ok().filter(|_| !minimized),
            size: window
                .inner_size()
                .ok()
                .filter(|_| !minimized && !maximized),
            maximized,
        }
    }

    fn apply(self, window: &WebviewWindow) {
        if let Some(size) = self.size {
            let _ = window.set_size(size);
        }
        if let Some(position) = self.position {
            // 释放期间显示器可能被拔掉或改了排布，原位置够不着就放到当前显示器中间。
            let width = window.outer_size().map_or(0, |size| size.width);
            let areas: Vec<_> = window
                .available_monitors()
                .unwrap_or_default()
                .iter()
                .map(|monitor| {
                    let area = monitor.work_area();
                    (area.position, area.size)
                })
                .collect();
            if title_bar_reachable(position, width, &areas) {
                let _ = window.set_position(position);
            } else {
                let _ = window.center();
            }
        }
        if self.maximized {
            let _ = window.maximize();
        }
    }
}

fn title_bar_reachable(
    position: PhysicalPosition<i32>,
    width: u32,
    areas: &[(PhysicalPosition<i32>, PhysicalSize<u32>)],
) -> bool {
    let x = i64::from(position.x) + i64::from(width / 2);
    let y = i64::from(position.y) + TITLE_BAR_PROBE_PX;
    areas.iter().any(|(origin, size)| {
        let left = i64::from(origin.x);
        let top = i64::from(origin.y);
        (left..left + i64::from(size.width)).contains(&x)
            && (top..top + i64::from(size.height)).contains(&y)
    })
}

fn long_form_bookmark(duration_ms: u64, position_ms: u64) -> Option<u64> {
    if duration_ms < LONG_FORM_MIN_DURATION_MS {
        return None;
    }
    if position_ms >= duration_ms.saturating_sub(LONG_FORM_COMPLETION_TOLERANCE_MS) {
        return Some(0);
    }
    (position_ms >= LONG_FORM_MIN_RESUME_MS).then_some(position_ms)
}

/// 临时状态只保存在本进程内。队列由用户数据库恢复，取流和随机播放细节由前端原样接回。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowSnapshot {
    route: String,
    now_playing: bool,
    playback: PlaybackSnapshot,
    ms_until_play_count: Option<i64>,
    /// 释放时平台听歌记录已累计的收听时长，重建后交还上报器
    #[serde(default)]
    play_history_listened_ms: Option<f64>,
    /// 这次收听开始的时刻（Unix 毫秒），原样交还；暂停的时间不在上面的时长里，不能由它倒推
    #[serde(default)]
    play_history_started_at_ms: Option<f64>,
    /// 开启“记住长音频进度”时的当前曲目，直接从托盘退出时在这里更新续播位置
    #[serde(default)]
    long_form_track: Option<Value>,
    /// 前端自动同步没到期的延时任务，原样交给重建的页面接着计时
    #[serde(default)]
    sync_deadlines: serde_json::Map<String, Value>,
    /// 前端结算统计的时刻（Unix 毫秒）。释放后的收听从这一刻、从 playback.position_ms 起算
    #[serde(default)]
    stats_settled_at_ms: Option<i64>,
    /// 已下载好、还没安装的更新，重建的页面据此直接显示安装
    #[serde(default)]
    staged_update: Option<Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlaybackSnapshot {
    generation: Option<u64>,
    #[serde(default)]
    position_ms: f64,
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
    /// 释放后的收听里已经定期入账的部分
    settled_ms: u64,
    pending: PendingActions,
}

/// 一次结算要写下的内容
struct Settlement {
    playback_state: Option<PlaybackStateInput>,
    long_form_track: Option<Value>,
    stats: Option<stats_cmd::PlaybackSessionInput>,
}

impl Session {
    /// 只计释放后引擎实际在播的时长：暂停、拔出耳机停下的时间不算。
    /// 页面释放后没有界面能改倍速，进度按当前倍速换算回墙钟时长，再以墙钟时长为上限。
    fn listened_ms(&self, engine: &EngineState) -> u64 {
        if self.stats.is_none() {
            return 0;
        }
        played_ms(
            self.snapshot.playback.position_ms,
            engine.position_ms,
            engine.speed,
            self.listening_elapsed(),
        )
    }

    /// 还没入账的收听时长
    fn unsettled_ms(&self, engine: &EngineState) -> u64 {
        self.listened_ms(engine).saturating_sub(self.settled_ms)
    }

    /// 结算到此刻。先在内存里记账再写库，之后交给重建页面的只剩没入账的部分，不会算两次；
    /// 引擎已换成别的播放请求时没有可结算的
    fn settle(&mut self, engine: &EngineState) -> Option<Settlement> {
        let generation = self.snapshot.playback.generation?;
        if engine.generation != Some(generation) {
            return None;
        }
        let listened = self.unsettled_ms(engine);
        self.settled_ms += listened;
        if let Some(history_ms) = self.snapshot.play_history_listened_ms.as_mut() {
            *history_ms += listened as f64;
        }
        let listened_ms = i64::try_from(listened).unwrap_or(i64::MAX);
        let remaining = self
            .snapshot
            .ms_until_play_count
            .map(|remaining| remaining.saturating_sub(listened_ms));
        let count_play = remaining.is_some_and(|remaining| engine.ended || remaining <= 0);
        self.snapshot.ms_until_play_count = remaining.filter(|_| !count_play);
        Some(Settlement {
            playback_state: self
                .playback_state
                .position_ms
                .is_some()
                .then(|| PlaybackStateInput {
                    position_ms: Some(engine.position_ms as f64),
                    ..self.playback_state.clone()
                }),
            long_form_track: self.snapshot.long_form_track.clone(),
            stats: self
                .stats
                .clone()
                .filter(|_| listened > 0 || count_play)
                .map(|stats| stats_cmd::PlaybackSessionInput {
                    listened_ms,
                    play_count_increment: i32::from(count_play),
                    ..stats
                }),
        })
    }

    fn listening_elapsed(&self) -> Duration {
        self.snapshot
            .stats_settled_at_ms
            .and_then(|settled_at| {
                u64::try_from(chrono::Utc::now().timestamp_millis() - settled_at).ok()
            })
            .map_or_else(|| self.started.elapsed(), Duration::from_millis)
    }
}

fn played_ms(released_at_ms: f64, position_ms: u64, speed: f32, elapsed: Duration) -> u64 {
    let released_at = released_at_ms.max(0.0) as u64;
    let elapsed = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    let advanced = position_ms.saturating_sub(released_at) as f64;
    let played = (advanced / f64::from(speed.max(0.1))).round() as u64;
    played.min(elapsed)
}

/// 释放前那一次播放请求在引擎里的状态；引擎已换成别的请求时 generation 为 None。
struct EngineState {
    generation: Option<u64>,
    position_ms: u64,
    duration_ms: u64,
    is_playing: bool,
    ended: bool,
    speed: f32,
}

/// 播放引擎的锁可能被解码线程持有一阵，异步上下文里不直接加锁。
async fn engine_state(state: &AppState) -> Option<EngineState> {
    let player = state.player.clone();
    let current = state.playback_generation.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let player = player.lock();
        EngineState {
            generation: player
                .loaded_generation()
                .filter(|generation| *generation == current.load(Ordering::Acquire)),
            position_ms: player.position_ms(),
            duration_ms: player.duration_ms,
            is_playing: player.is_playing,
            ended: player.ended_transition().is_some(),
            speed: player.speed,
        }
    })
    .await
    .ok()
}

pub fn active() -> bool {
    SESSION.lock().is_some() && !quit::in_progress()
}

/// 没有窗口时 Tauri 会自动退出。退出的落盘流程完成后会显式结束进程。
pub fn prevent_implicit_exit() -> bool {
    SESSION.lock().is_some() || quit::in_progress()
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
        && !quit::in_progress()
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
) -> AppResult<bool> {
    super::require_window(&window, main_window::LABEL)?;
    if !can_release(&app, &window) {
        return Ok(false);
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
            return Ok(false);
        }
        *slot = Some(Session {
            phase: Phase::Releasing,
            bounds,
            snapshot,
            playback_state,
            stats,
            shortcuts,
            started: Instant::now(),
            settled_ms: 0,
            pending: PendingActions::default(),
        });
    }
    if let Err(error) = window.destroy() {
        SESSION.lock().take();
        return Err(AppError::Other(error.to_string()));
    }
    neural_cmd::stop_alignment(&app);
    super::release_hidden_popup(&app);
    log::info!(target: "tray", "released the main window");
    Ok(true)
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
        if session.phase == Phase::Revealed {
            return session.pending.push_revealed(request);
        }
        session.pending.push(request);
        session.phase.begin_restore(&session.pending)
    };
    if restore {
        rebuild(app);
    }
    true
}

/// 页面要在曲终前就绪并备好下一首，不然两首歌之间会多出重建页面的停顿
pub fn prepare_next_track(app: &AppHandle) {
    request(app, Request::NextTrack);
}

/// 快捷键仍由插件注册，原 WebView 的 JS 回调已随页面释放。
/// 新页面注册自己的回调后同一次按键两边都会收到，前端按按下时间去掉重复的那份。
pub fn shortcut_pressed(app: &AppHandle, shortcut: &Shortcut) {
    let action = SESSION
        .lock()
        .as_ref()
        .and_then(|session| session.shortcuts.get(&shortcut.id()).cloned());
    if let Some(action) = action {
        if action == "show_window" {
            super::show_main_window(app);
        } else {
            let payload = serde_json::json!({
                "action": action,
                "pressedAt": chrono::Utc::now().timestamp_millis(),
            });
            super::send_main_event(app, "tray:shortcut", payload);
        }
    }
}

fn rebuild(app: &AppHandle) {
    let app = app.clone();
    let epoch = RESTORE_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    // WebView2 不能在托盘事件回调中同步创建。
    tauri::async_runtime::spawn_blocking(move || {
        if quit::in_progress() {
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
        finish_when_stuck(app, epoch);
    });
}

/// 页面一直没有报就绪时，会话会一直停在 Restoring，之后的打开请求都被吞掉。
/// 超时后按就绪处理：显示窗口（如果用户要求过），把托盘交还给普通的显示与隐藏流程。
fn finish_when_stuck(app: AppHandle, epoch: u64) {
    let spawned = std::thread::Builder::new()
        .name("tray-restore-reveal".into())
        .spawn(move || {
            std::thread::sleep(MAIN_WINDOW_REVEAL_TIMEOUT);
            if RESTORE_EPOCH.load(Ordering::Acquire) != epoch {
                return;
            }
            let show_window = {
                let mut guard = SESSION.lock();
                let Some(session) = guard.as_mut() else {
                    return;
                };
                if !session.phase.reveal() {
                    return;
                }
                session.pending.show_window
            };
            log::warn!(
                target: "tray",
                "restored page not ready after {}s, handing the window back",
                MAIN_WINDOW_REVEAL_TIMEOUT.as_secs(),
            );
            if show_window {
                super::show_main_window(&app);
            }
        });
    if let Err(error) = spawned {
        log::warn!(target: "tray", "could not start the restore reveal timer: {error}");
    }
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

pub async fn restore_state(state: &AppState) -> Option<TrayRestore> {
    SESSION.lock().as_ref()?;
    let _settling = SETTLING.lock().await;
    let engine = engine_state(state).await?;
    let guard = SESSION.lock();
    let session = guard.as_ref()?;
    let same_request =
        engine.generation.is_some() && engine.generation == session.snapshot.playback.generation;
    let elapsed_ms = if same_request {
        session.unsettled_ms(&engine)
    } else {
        0
    };
    Some(TrayRestore {
        snapshot: session.snapshot.clone(),
        loaded_generation: engine.generation,
        position_ms: engine.position_ms,
        duration_ms: engine.duration_ms,
        is_playing: engine.is_playing,
        ended: engine.ended,
        elapsed_ms,
        hidden: !session.pending.show_window,
    })
}

/// 页面在时每 15 秒落盘一次统计和续播位置；释放后由播放心跳按同样的间隔调用，
/// 崩溃或被强制结束时最多丢一个间隔，不会丢掉整首长音频
pub fn checkpoint(app: &AppHandle) {
    if !SESSION.lock().as_ref().is_some_and(can_checkpoint) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _settling = SETTLING.lock().await;
        let Some(engine) = engine_state(&app.state::<AppState>()).await else {
            return;
        };
        // 等待期间页面可能已经开始重建，之后的收听由它结算
        let settlement = SESSION
            .lock()
            .as_mut()
            .filter(|session| can_checkpoint(session) && session.unsettled_ms(&engine) > 0)
            .and_then(|session| session.settle(&engine));
        if let Some(settlement) = settlement {
            settlement.write(&app, &engine).await;
        }
    });
}

fn can_checkpoint(session: &Session) -> bool {
    session.phase == Phase::Dormant && session.stats.is_some()
}

/// 直接从托盘退出时没有主页面来结算，沿用已落库的队列，只更新同一播放请求的进度和统计。
pub fn quit_if_unloaded(app: &AppHandle) -> bool {
    let Some(session) = SESSION.lock().take() else {
        return false;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        session.flush_before_exit(&app).await;
        quit::finish(&app);
    });
    true
}

/// 原生端持有会话时当场写完再返回，最多等 `timeout`
pub fn flush_now(app: &AppHandle, timeout: Duration) {
    let Some(session) = SESSION.lock().take() else {
        return;
    };
    let finished = tauri::async_runtime::block_on(async {
        tokio::time::timeout(timeout, session.flush_before_exit(app)).await
    });
    if finished.is_err() {
        log::warn!(target: "tray", "playback state did not finish flushing in time");
    }
}

impl Session {
    async fn flush_before_exit(mut self, app: &AppHandle) {
        // 音量平时由页面写进设置，这次退出没有页面
        if let Some(volume) = self.pending.volume {
            if let Err(error) = crate::settings::store::save_volume(app, volume as f32) {
                log::warn!(target: "tray", "could not save the volume: {error}");
            }
        }
        let _settling = SETTLING.lock().await;
        let Some(engine) = engine_state(&app.state::<AppState>()).await else {
            return;
        };
        if let Some(settlement) = self.settle(&engine) {
            settlement.write(app, &engine).await;
        }
    }
}

impl Settlement {
    async fn write(self, app: &AppHandle, engine: &EngineState) {
        if let Some(playback_state) = self.playback_state {
            if let Err(error) = user_data_cmd::save_playback_state(playback_state).await {
                log::warn!(target: "tray", "could not save playback progress: {error}");
            }
        }
        if let Some(track) = self.long_form_track {
            save_long_form_bookmark(track, engine).await;
        }
        if let Some(stats) = self.stats {
            let state = app.state::<AppState>();
            if let Err(error) = stats_cmd::record_playback_session(stats, app.clone(), state).await
            {
                log::warn!(target: "tray", "could not save playback stats: {error}");
            }
        }
    }
}

/// 播放历史里的续播位置，随同步在其他设备接着播。
async fn save_long_form_bookmark(track: Value, engine: &EngineState) {
    let duration_ms = track
        .get("durationMs")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .max(engine.duration_ms);
    let position_ms = if engine.ended {
        duration_ms
    } else {
        engine.position_ms
    };
    let Some(bookmark) = long_form_bookmark(duration_ms, position_ms) else {
        return;
    };
    let played_at = chrono::Utc::now().timestamp_millis();
    let bookmark = i64::try_from(bookmark).unwrap_or(0);
    if let Err(error) = user_data_cmd::record_play_history(track, played_at, Some(bookmark)).await {
        log::warn!(target: "tray", "could not save the long-form bookmark: {error}");
    }
}

/// 页面就绪后的一步交接
#[derive(Debug, PartialEq)]
enum HandBack {
    Replay(Vec<(&'static str, Value)>),
    Done { show_window: bool },
}

/// 排队的操作补发完才结束会话：会话还在时实时的曲终一直按住（见 playback_ticker），
/// 补发期间新到的操作也接着排在后面，先按下的「下一首」不会被随后的曲终抢先
fn hand_back(slot: &mut Option<Session>) -> Option<HandBack> {
    let session = slot
        .as_mut()
        .filter(|session| matches!(session.phase, Phase::Restoring | Phase::Revealed))?;
    let events = session.pending.take_events();
    if !events.is_empty() {
        return Some(HandBack::Replay(events));
    }
    // 超时交还时已经显示过窗口
    let show_window = session.phase == Phase::Restoring && session.pending.show_window;
    *slot = None;
    Some(HandBack::Done { show_window })
}

pub fn ready(app: &AppHandle) {
    loop {
        // 锁只在取下一步时持有：显示窗口会再次读取会话
        let step = hand_back(&mut SESSION.lock());
        match step {
            Some(HandBack::Replay(events)) => {
                for (name, payload) in events {
                    if let Err(error) = app.emit_to(main_window::LABEL, name, payload) {
                        log::warn!(target: "tray", "could not replay {name}: {error}");
                    }
                }
            }
            Some(HandBack::Done { show_window }) => {
                if show_window {
                    super::show_main_window(app);
                }
                return;
            }
            None => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: i32, y: i32, width: u32, height: u32) -> (PhysicalPosition<i32>, PhysicalSize<u32>) {
        (
            PhysicalPosition::new(x, y),
            PhysicalSize::new(width, height),
        )
    }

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

    #[test]
    fn the_end_of_a_song_brings_the_page_back_without_showing_it() {
        let mut phase = Phase::Dormant;
        let mut pending = PendingActions::default();
        pending.push(Request::NextTrack);
        assert!(phase.begin_restore(&pending));
        assert!(!pending.show_window);
        assert!(pending.take_events().is_empty());
    }

    #[test]
    fn a_restore_timeout_reveals_the_window_but_keeps_events_for_the_ready_page() {
        let mut phase = Phase::Restoring;
        let mut pending = PendingActions::default();
        pending.push(Request::Event("media:next", &Value::Null));
        assert!(phase.reveal());
        assert_eq!(phase, Phase::Revealed);
        assert!(!phase.reveal());
        let mut dormant = Phase::Dormant;
        assert!(!dormant.reveal());
        // 打开请求走普通的显示流程，只记下来；事件仍排队，等页面注册好监听器
        assert!(!pending.push_revealed(Request::Show));
        assert!(pending.push_revealed(Request::Event("media:pause", &Value::Null)));
        assert!(pending.show_window);
        assert_eq!(
            pending.events,
            [("media:next", Value::Null), ("media:pause", Value::Null)]
        );
        assert!(!phase.begin_restore(&pending));
    }

    #[test]
    fn a_volume_change_waits_for_the_page_without_waking_it() {
        let mut slot = Some(session(Phase::Dormant));
        let current = slot.as_mut().expect("session");
        current.pending.push(Request::Volume(0.8));
        current.pending.push(Request::Volume(0.25));
        assert!(!current.phase.begin_restore(&current.pending));

        current
            .pending
            .push(Request::Event("media:next", &Value::Null));
        assert!(current.phase.begin_restore(&current.pending));
        // 只补发最后的音量，且先于之后的操作
        assert_eq!(
            hand_back(&mut slot),
            Some(HandBack::Replay(vec![
                (
                    super::super::VOLUME_EVENT,
                    serde_json::json!({ "volume": 0.25 })
                ),
                ("media:next", Value::Null),
            ]))
        );
        assert_eq!(
            hand_back(&mut slot),
            Some(HandBack::Done { show_window: false })
        );
    }

    fn session(phase: Phase) -> Session {
        Session {
            phase,
            bounds: Bounds {
                position: None,
                size: None,
                maximized: false,
            },
            snapshot: serde_json::from_value(serde_json::json!({
                "route": "/",
                "nowPlaying": false,
                "playback": { "generation": 7 },
                "msUntilPlayCount": null,
            }))
            .expect("window snapshot"),
            playback_state: serde_json::from_value(serde_json::json!({})).expect("playback state"),
            stats: None,
            shortcuts: HashMap::new(),
            started: Instant::now(),
            settled_ms: 0,
            pending: PendingActions::default(),
        }
    }

    fn playing_session(ms_until_play_count: Option<i64>) -> Session {
        let mut session = session(Phase::Dormant);
        session.snapshot.ms_until_play_count = ms_until_play_count;
        session.snapshot.play_history_listened_ms = Some(1_000.0);
        // 墙钟上限放宽到一小时，只看引擎进度
        session.snapshot.stats_settled_at_ms =
            Some(chrono::Utc::now().timestamp_millis() - 60 * 60 * 1000);
        session.playback_state.position_ms = Some(0.0);
        session.stats = Some(
            serde_json::from_value(serde_json::json!({
                "track": {
                    "id": "netease:1", "title": "", "artist": "", "album": "",
                    "duration_ms": 3_600_000, "source": "netease", "url": "", "cover_url": null,
                },
            }))
            .expect("stats session"),
        );
        session
    }

    fn engine_at(position_ms: u64) -> EngineState {
        EngineState {
            generation: Some(7),
            position_ms,
            duration_ms: 3_600_000,
            is_playing: true,
            ended: false,
            speed: 1.0,
        }
    }

    fn counted(settlement: Option<Settlement>) -> Option<(i64, i32)> {
        settlement?
            .stats
            .map(|stats| (stats.listened_ms, stats.play_count_increment))
    }

    #[test]
    fn checkpoints_write_only_new_listening_and_count_the_play_once() {
        let mut session = playing_session(Some(20_000));
        let first = session.settle(&engine_at(15_000)).expect("settlement");
        assert_eq!(
            first
                .playback_state
                .as_ref()
                .and_then(|state| state.position_ms),
            Some(15_000.0)
        );
        assert_eq!(counted(Some(first)), Some((15_000, 0)));
        assert_eq!(session.snapshot.ms_until_play_count, Some(5_000));
        assert_eq!(
            counted(session.settle(&engine_at(30_000))),
            Some((15_000, 1))
        );
        assert_eq!(session.snapshot.ms_until_play_count, None);
        // 已计次：之后只有时长，播完也不再计；没有新收听就不写统计
        assert_eq!(
            counted(session.settle(&engine_at(45_000))),
            Some((15_000, 0))
        );
        let ended = EngineState {
            ended: true,
            ..engine_at(45_000)
        };
        assert_eq!(counted(session.settle(&ended)), None);
    }

    #[test]
    fn a_rebuilt_page_only_receives_what_the_checkpoints_left() {
        let mut session = playing_session(Some(20_000));
        session.settle(&engine_at(15_000));
        assert_eq!(session.unsettled_ms(&engine_at(18_000)), 3_000);
        // 平台听歌记录由页面上报，已结算的部分并进交还的累计值，加上剩余部分仍是总收听
        assert_eq!(session.snapshot.play_history_listened_ms, Some(16_000.0));
    }

    #[test]
    fn nothing_is_settled_for_another_playback_request() {
        let mut session = playing_session(Some(20_000));
        let other = EngineState {
            generation: Some(8),
            ..engine_at(15_000)
        };
        assert!(session.settle(&other).is_none());
        assert_eq!(session.settled_ms, 0);
        assert!(can_checkpoint(&session));
        session.phase = Phase::Restoring;
        assert!(!can_checkpoint(&session), "重建中的收听由页面结算");
    }

    #[test]
    fn the_session_outlives_the_replay_so_a_live_track_end_cannot_overtake_queued_controls() {
        let mut slot = Some(session(Phase::Restoring));
        let pending = &mut slot.as_mut().expect("session").pending;
        pending.push(Request::Event("media:next", &Value::Null));
        pending.push(Request::Show);
        assert_eq!(
            hand_back(&mut slot),
            Some(HandBack::Replay(vec![("media:next", Value::Null)]))
        );
        // 补发期间会话还在，实时曲终按住；这时到的通知排在后面
        let pending = &mut slot.as_mut().expect("session").pending;
        pending.push(Request::Event("player:track-ended", &Value::Null));
        assert_eq!(
            hand_back(&mut slot),
            Some(HandBack::Replay(vec![("player:track-ended", Value::Null)]))
        );
        assert_eq!(
            hand_back(&mut slot),
            Some(HandBack::Done { show_window: true })
        );
        assert!(slot.is_none());
        assert_eq!(hand_back(&mut slot), None);
    }

    #[test]
    fn a_window_already_revealed_by_the_timeout_is_not_shown_again() {
        let mut slot = Some(session(Phase::Revealed));
        slot.as_mut().expect("session").pending.show_window = true;
        assert_eq!(
            hand_back(&mut slot),
            Some(HandBack::Done { show_window: false })
        );
        // 没有页面在恢复时，多余的就绪通知不影响会话
        for phase in [Phase::Releasing, Phase::Dormant] {
            let mut slot = Some(session(phase));
            assert_eq!(hand_back(&mut slot), None);
            assert!(slot.is_some());
        }
    }

    #[test]
    fn a_window_left_on_a_removed_monitor_is_not_restored_there() {
        let screens = [area(0, 0, 1920, 1040), area(1920, 0, 1920, 1040)];
        let secondary = PhysicalPosition::new(2200, 100);
        assert!(title_bar_reachable(secondary, 1280, &screens));
        assert!(!title_bar_reachable(secondary, 1280, &screens[..1]));
    }

    #[test]
    fn a_maximized_window_still_counts_as_on_its_monitor() {
        let screens = [area(0, 0, 1920, 1040)];
        assert!(title_bar_reachable(
            PhysicalPosition::new(-8, -8),
            1936,
            &screens
        ));
        assert!(!title_bar_reachable(
            PhysicalPosition::new(-32000, -32000),
            160,
            &screens
        ));
        assert!(!title_bar_reachable(
            PhysicalPosition::new(100, 1035),
            1280,
            &screens
        ));
    }

    #[test]
    fn listening_counts_only_while_the_engine_plays() {
        let minute = Duration::from_secs(60);
        assert_eq!(played_ms(30_000.0, 90_000, 1.0, minute), 60_000);
        // 释放后不久拔出耳机暂停，之后的一分钟不计入
        assert_eq!(played_ms(30_000.0, 35_000, 1.0, minute * 2), 5_000);
        // 0.5 倍速播放一分钟只推进 30 秒，仍按一分钟计
        assert_eq!(played_ms(0.0, 30_000, 0.5, minute), 60_000);
        assert_eq!(played_ms(0.0, 120_000, 2.0, minute), 60_000);
        // 以墙钟时长封顶，seek 回退不计负数
        assert_eq!(played_ms(0.0, 120_000, 1.0, minute), 60_000);
        assert_eq!(played_ms(90_000.0, 10_000, 1.0, minute), 0);
    }

    #[test]
    fn long_form_bookmark_follows_the_frontend_policy() {
        let hour = 60 * 60 * 1000;
        assert_eq!(long_form_bookmark(10 * 60 * 1000, 120_000), None);
        assert_eq!(long_form_bookmark(hour, 4_000), None);
        assert_eq!(long_form_bookmark(hour, 600_000), Some(600_000));
        assert_eq!(long_form_bookmark(hour, hour - 10_000), Some(0));
    }
}
