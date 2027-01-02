//! 播放心跳：每 200ms 把播放位置、电平和输出变化推给前端，同步系统媒体会话（SMTC / MPRIS）
//! 与托盘，并在锁外检测曲终和曲中断流。main 只负责组装，心跳的每一步在这里各自成段、可单测

mod media;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use neri_lyrics_api::PlaybackSample;
use neri_playback::analyzer::SharedAudioLevel;
use neri_playback::media_session::{MediaAction, MediaSessionController, PlaybackProgress};
use neri_playback::player::OutputFormatInfo;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

use self::media::{AudibleProgress, MediaSync};
use crate::commands::{auth_cmd, tray_cmd};
use crate::lan::LanService;
use crate::state::AppState;

const TICK: Duration = Duration::from_millis(200);
/// 约 60s 回收一次服务端轮换的 Cookie
const COOKIE_SYNC_TICKS: u32 = 300;
/// 约 15s 结算一次托盘里的收听，与页面在时的落盘间隔一致
const TRAY_CHECKPOINT_TICKS: u32 = 75;
/// 暂停时位置不再变，隔约 1s 才重发一次：每次都发会一直唤醒页面，完全不发则刚重建的页面收不到位置
const UNCHANGED_POSITION_TICKS: u32 = 5;
/// 收在托盘里时，提前这么久重建页面：留出加载页面和给下一首取流的时间。
/// 前端在比这更早的时刻就不再释放页面（trayHandoff.ts），两边不会来回拉扯
const NEXT_TRACK_LEAD_MS: f64 = 15_000.0;
/// 在锁外等音频线程回答"是否已经播完"的上限
const FINISHED_QUERY_TIMEOUT: Duration = Duration::from_millis(100);

/// 页面是否正画着随音乐律动的背景；没有画面在用时不发电平，免得一直唤醒页面
static AUDIO_LEVEL_WANTED: AtomicBool = AtomicBool::new(false);

pub(crate) fn want_audio_level(wanted: bool) {
    AUDIO_LEVEL_WANTED.store(wanted, Ordering::Relaxed);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlaybackFinishState {
    None,
    Ended,
    Stalled,
}

pub(crate) fn classify_playback_finish(
    finished_flag: bool,
    output_lost: bool,
    was_playing: bool,
    position_ms: u64,
    duration_ms: u64,
    queried_generation: Option<u64>,
    loaded_generation: Option<u64>,
) -> PlaybackFinishState {
    if queried_generation.is_none()
        || queried_generation != loaded_generation
        || !finished_flag
        || !was_playing
    {
        return PlaybackFinishState::None;
    }

    // 设备打不开而丢了会话：时长未知或接近曲尾时也不是播完，不能跳到下一首
    if output_lost {
        return PlaybackFinishState::Stalled;
    }

    // 流式内容可能没有 Content-Length，duration 为 0 时 EOF 就是正常结束。
    // 只有已知时长且明显不在结尾才作为中段断流恢复
    if duration_ms == 0
        || position_ms.saturating_add(5_000) >= duration_ms
        || position_ms.saturating_mul(100) / duration_ms >= 98
    {
        PlaybackFinishState::Ended
    } else {
        PlaybackFinishState::Stalled
    }
}

/// 建系统媒体会话并起心跳线程
///
/// 心跳线程起不来时返回错误、让启动失败：没有它前端收不到进度校准和曲终通知，
/// 播放看起来正常却到曲尾就停住，比直接报启动失败更难排查
pub fn start(app: &tauri::App) -> std::io::Result<()> {
    let (action_tx, action_rx) = mpsc::channel::<MediaAction>();
    let media_session = MediaSessionController::new(media_session_hwnd(app), action_tx);
    if media_session.is_none() {
        log::warn!(target: "media_session", "系统媒体会话不可用（非致命）");
    }
    let ticker = Ticker::new(app.handle().clone(), media_session);
    std::thread::Builder::new()
        .name("playback-ticker".into())
        .spawn(move || ticker.run(&action_rx))
        .map(drop)
        .inspect_err(|error| {
            log::error!(target: "player", "playback ticker could not start: {error}");
        })
}

/// 等到下一次心跳为止收一批系统媒体操作；没有操作时返回空。
///
/// 会话没建起来时发送端已断开，照样要等满，否则心跳会变成空转
fn wait_for_actions(actions: &Receiver<MediaAction>, until: Instant) -> Vec<MediaAction> {
    let timeout = until.saturating_duration_since(Instant::now());
    match actions.recv_timeout(timeout) {
        Ok(first) => std::iter::once(first).chain(actions.try_iter()).collect(),
        Err(RecvTimeoutError::Timeout) => Vec::new(),
        Err(RecvTimeoutError::Disconnected) => {
            std::thread::sleep(timeout);
            Vec::new()
        }
    }
}

/// SMTC 会话绑定到 HWND。用与进程同寿命的原生窗口，轻量模式释放主窗口后媒体键仍可用；
/// 建不出来时退回主窗口，所以主窗口要先建好
#[cfg(target_os = "windows")]
fn media_session_hwnd(app: &tauri::App) -> Option<*mut std::ffi::c_void> {
    hidden_window().or_else(|| main_window_hwnd(app))
}

#[cfg(not(target_os = "windows"))]
fn media_session_hwnd(_app: &tauri::App) -> Option<*mut std::ffi::c_void> {
    None
}

#[cfg(target_os = "windows")]
fn hidden_window() -> Option<*mut std::ffi::c_void> {
    use std::ptr::{null, null_mut};
    use windows_sys::core::w;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, WS_EX_TOOLWINDOW, WS_POPUP,
    };

    // SAFETY: 在主线程使用系统预定义窗口类，两个字符串均以 NUL 结尾。
    // 隐藏窗口随 UI 线程退出由系统销毁，不持有任何 WebView。
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("NeriPlayer"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    };
    (!hwnd.is_null()).then_some(hwnd)
}

#[cfg(target_os = "windows")]
fn main_window_hwnd(app: &tauri::App) -> Option<*mut std::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let window = app.get_webview_window("main")?;
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}

/// 一次快照里前端和媒体会话要用的播放状态（持锁 <1μs 取出，之后都在锁外处理）
struct PlaybackSnapshot {
    playing: bool,
    position_ms: u64,
    duration_ms: u64,
    speed: f32,
    generation: u64,
    ended_transition: Option<u64>,
    shared_level: std::sync::Arc<std::sync::Mutex<SharedAudioLevel>>,
}

/// 发给页面的播放位置
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PositionReport {
    playing: bool,
    position_ms: u64,
    duration_ms: u64,
    generation: u64,
    ended_transition: Option<u64>,
}

/// 有变化时立即报告，没有变化时放慢
#[derive(Default)]
struct PositionReports {
    last: Option<PositionReport>,
    unchanged_ticks: u32,
}

impl PositionReports {
    fn due(&mut self, report: PositionReport) -> bool {
        if self.last != Some(report) {
            self.last = Some(report);
            self.unchanged_ticks = 0;
            return true;
        }
        self.unchanged_ticks += 1;
        if self.unchanged_ticks < UNCHANGED_POSITION_TICKS {
            return false;
        }
        self.unchanged_ticks = 0;
        true
    }
}

/// 按倍速折算成还要放多久。时长未知时（例如直播）不算临近曲终
fn is_near_end(position_ms: u64, duration_ms: u64, speed: f32) -> bool {
    duration_ms > 0
        && duration_ms.saturating_sub(position_ms) as f64
            <= NEXT_TRACK_LEAD_MS * f64::from(speed.max(0.0))
}

struct Ticker {
    app: AppHandle,
    media: MediaSync,
    /// 歌词接口报告的进度，与实际在放的声音一致
    audible: AudibleProgress,
    ticks: u32,
    last_output_format: Option<OutputFormatInfo>,
    /// 上次报告的断流（加载代次、过渡代次），同一次断流只通知一次
    last_stalled: Option<(Option<u64>, u64)>,
    position_reports: PositionReports,
    near_end: bool,
}

impl Ticker {
    fn new(app: AppHandle, media_session: Option<MediaSessionController>) -> Self {
        Self {
            app,
            media: MediaSync::new(media_session),
            audible: AudibleProgress::default(),
            ticks: 0,
            last_output_format: None,
            last_stalled: None,
            position_reports: PositionReports::default(),
            near_end: false,
        }
    }

    /// 系统媒体操作一到就处理，其余工作仍按心跳的节奏
    fn run(mut self, actions: &Receiver<MediaAction>) {
        let mut next_tick = Instant::now() + TICK;
        loop {
            let batch = wait_for_actions(actions, next_tick);
            self.handle_media_actions(batch);
            // 操作连续不断时也要照常心跳
            if Instant::now() >= next_tick {
                self.tick();
                next_tick = Instant::now() + TICK;
            }
        }
    }

    fn tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks.is_multiple_of(COOKIE_SYNC_TICKS) {
            let state = self.app.state::<AppState>();
            auth_cmd::persist_rotated_cookies(&self.app, state.inner());
        }
        if self.ticks.is_multiple_of(TRAY_CHECKPOINT_TICKS) {
            tray_cmd::lightweight::checkpoint(&self.app);
        }
        let (snapshot, volume) = self.take_snapshot();
        self.media.volume(volume);
        self.emit_output_format();
        // 托盘更新会等主线程执行，必须在 player 锁外调用
        tray_cmd::sync_playing(&self.app, snapshot.as_ref().is_some_and(|s| s.playing));
        let Some(snapshot) = snapshot else {
            self.last_stalled = None;
            self.near_end = false;
            self.media.stop();
            self.audible = AudibleProgress::default();
            let state = self.app.state::<AppState>();
            state.lyrics_api.hub().observe(None);
            return;
        };
        self.emit_position(&snapshot);
        self.sync_media_session(&snapshot);
        // 每次临近曲终只提醒一次，重建失败时不反复重试，曲终通知会再叫醒页面
        let near_end = snapshot.playing
            && is_near_end(snapshot.position_ms, snapshot.duration_ms, snapshot.speed);
        if near_end && !self.near_end {
            tray_cmd::lightweight::prepare_next_track(&self.app);
        }
        self.near_end = near_end;
        self.check_finished();
    }

    /// 播放逻辑只在前端一处，系统媒体键交给它处理；主页面已释放时由托盘先重建页面再补发。
    /// 音量和窗口不需要页面，直接生效
    fn handle_media_actions(&mut self, mut actions: Vec<MediaAction>) {
        media::drop_superseded_volumes(&mut actions);
        for action in actions {
            let (name, payload) = match action {
                MediaAction::Play => ("media:play", Value::Null),
                MediaAction::Pause => ("media:pause", Value::Null),
                MediaAction::Toggle => ("media:toggle", Value::Null),
                MediaAction::Next => ("media:next", Value::Null),
                MediaAction::Previous => ("media:previous", Value::Null),
                MediaAction::SeekTo(ms) => ("media:seek-requested", json!({ "positionMs": ms })),
                MediaAction::SetVolume(volume) => {
                    self.set_volume(volume);
                    continue;
                }
                MediaAction::Raise => {
                    tray_cmd::show_main_window(&self.app);
                    continue;
                }
                MediaAction::Quit => {
                    tray_cmd::request_quit(&self.app);
                    continue;
                }
            };
            tray_cmd::send_main_event(&self.app, name, payload);
        }
    }

    fn set_volume(&mut self, volume: f64) {
        self.app
            .state::<AppState>()
            .player
            .lock()
            .set_volume(volume as f32);
        self.media.volume_changed_by_session();
        tray_cmd::volume_changed(&self.app, volume);
    }

    /// 取播放快照，顺带取走拔出耳机、输出会话丢失这类一次性事件并通知前端
    fn take_snapshot(&self) -> (Option<PlaybackSnapshot>, f32) {
        let state = self.app.state::<AppState>();
        let (snapshot, volume, output_removed_generation, lost_session_generation) = {
            let mut player = state.player.lock();
            // 先对齐拔出耳机导致的暂停，下面的快照才是暂停态
            let output_removed_generation = player
                .take_output_removed_pause()
                .then(|| player.loaded_generation().unwrap_or(0));
            let lost_session_generation = player.take_lost_output_session();
            let snapshot = player.current_path.is_some().then(|| PlaybackSnapshot {
                playing: player.is_playing,
                position_ms: player.position_ms(),
                duration_ms: player.duration_ms,
                speed: player.speed,
                generation: player.loaded_generation().unwrap_or(0),
                ended_transition: player.ended_transition(),
                shared_level: player.shared_audio_level.clone(),
            });
            (
                snapshot,
                player.volume,
                output_removed_generation,
                lost_session_generation,
            )
        };
        if let Some(request_generation) = output_removed_generation {
            tray_cmd::send_main_event(
                &self.app,
                "player:output-device-removed",
                json!({ "requestGeneration": request_generation }),
            );
        }
        // 暂停态下输出会话重建失败被丢弃：让前端下次继续时重新装载
        if let Some(request_generation) = lost_session_generation {
            tray_cmd::send_main_event(
                &self.app,
                "player:output-session-lost",
                json!({ "requestGeneration": request_generation }),
            );
        }
        (snapshot, volume)
    }

    /// 换歌、拔出设备、系统默认设备变化都会重建输出流，设置页据此刷新独占状态
    fn emit_output_format(&mut self) {
        let output_format = neri_playback::player::active_output_format();
        if output_format != self.last_output_format {
            let _ = self.app.emit("player:output-format", &output_format);
            self.last_output_format = output_format;
        }
    }

    fn emit_position(&mut self, snapshot: &PlaybackSnapshot) {
        // 重建的页面已在监听位置、但还没收到排队的托盘操作时，位置快照里的曲终会抢先切歌，
        // 之前按下的「下一首」就会多跳一首。曲终通知本身也在队列里，这里等交接完再发
        let held = snapshot.ended_transition.is_some() && tray_cmd::lightweight::active();
        let report = PositionReport {
            playing: snapshot.playing,
            position_ms: snapshot.position_ms,
            duration_ms: snapshot.duration_ms,
            generation: snapshot.generation,
            ended_transition: snapshot.ended_transition,
        };
        if !held
            && (snapshot.playing || snapshot.position_ms > 0)
            && self.position_reports.due(report)
        {
            let _ = self.app.emit(
                "player:position",
                json!({
                    "positionMs": snapshot.position_ms,
                    "durationMs": snapshot.duration_ms,
                    "isPlaying": snapshot.playing,
                    "requestGeneration": snapshot.generation,
                    // 曲终事件只发一次，位置快照可让主页面在漏收后补处理
                    "endedTransition": snapshot.ended_transition,
                }),
            );
        }
        if snapshot.playing && AUDIO_LEVEL_WANTED.load(Ordering::Relaxed) {
            if let Some((level, beat)) = SharedAudioLevel::try_snapshot(&snapshot.shared_level) {
                let _ = self.app.emit(
                    "player:audio-level",
                    json!({ "level": level, "beat": beat }),
                );
            }
        }
    }

    fn sync_media_session(&mut self, snapshot: &PlaybackSnapshot) {
        // 元数据来源是前端镜像：PlayQueue 从不被前端填充，读它 SMTC/MPRIS 永远拿不到曲目信息（PB-01）
        let state = self.app.state::<AppState>();
        // 歌词接口要让曲目和进度属于同一首歌，按引擎装着的那次请求取，与界面选到哪首无关
        let (metadata, audible) = {
            let mut tracks = state.media_metadata.lock();
            let audible = tracks
                .audible(snapshot.generation)
                .map(|track| media::lyrics_track(track, snapshot.duration_ms));
            (tracks.latest().cloned(), audible)
        };
        let loaded = state.playback_generation.load(Ordering::Acquire) == snapshot.generation;
        let sample = PlaybackSample {
            // 播完最后一首后引擎仍算在播放，位置却不再前进
            playing: snapshot.playing && snapshot.ended_transition.is_none(),
            position_ms: snapshot.position_ms,
            rate: f64::from(snapshot.speed),
        };
        let sample = self.audible.observe(loaded, sample);
        // 与媒体会话用同一份曲目信息：桌面歌词软件靠两边的歌名、歌手一致来配对
        state
            .lyrics_api
            .hub()
            .observe(audible.map(|track| (track, sample)));
        self.media.playback(
            metadata,
            PlaybackProgress {
                playing: snapshot.playing,
                position_ms: snapshot.position_ms,
                rate: f64::from(snapshot.speed),
            },
        );
    }

    /// 慢检测：短锁发起查询，锁外等待结果。旧实现在持锁状态下 recv_timeout(100ms)，
    /// 音频线程忙（crossfade/prepare/seek）时每 tick 持锁满 100ms，阻塞 pause/get_player_state 等命令。
    /// 中段解码饿死/虚拟 body 落点失败不能当「播完」，只在接近曲尾才 emit track-ended
    fn check_finished(&mut self) {
        let state = self.app.state::<AppState>();
        let (finished_rx, position_ms, duration_ms, queried_generation, queried_transition) = {
            let player = state.player.lock();
            (
                player.begin_finished_query(),
                player.position_ms(),
                player.duration_ms,
                player.loaded_generation(),
                player.transition_generation(),
            )
        };
        let finished_flag = finished_rx
            .map(|rx| rx.recv_timeout(FINISHED_QUERY_TIMEOUT).unwrap_or(false))
            .unwrap_or(false);
        let finish_state = {
            let mut player = state.player.lock();
            let finish_state = classify_playback_finish(
                finished_flag,
                player.lost_output_session(queried_generation),
                player.is_playing && player.transition_generation() == queried_transition,
                position_ms,
                duration_ms,
                queried_generation,
                player.loaded_generation(),
            );
            // 等待期间可能已经加载新歌，校验与结束标记必须共用这次锁
            if finish_state == PlaybackFinishState::Ended {
                player.mark_ended(queried_transition);
            }
            finish_state
        };
        // 曲中断流/解码饿死/DeviceLost 重建失败不能当播完静默卡死，发独立 stalled 事件让前端从当前位置重试
        let stalled = (finish_state == PlaybackFinishState::Stalled)
            .then_some((queried_generation, queried_transition));
        if stalled.is_some() && stalled != self.last_stalled {
            if let Some(generation) = queried_generation {
                self.app.state::<LanService>().playback_stalled(generation);
            }
            tray_cmd::send_main_event(
                &self.app,
                "player:playback-stalled",
                json!({
                    "positionMs": position_ms,
                    "requestGeneration": queried_generation.unwrap_or(0),
                    // 直链被远端拒绝时前端要把它交回解析端，而不只是原样重新解析
                    "forbidden": queried_generation.is_some_and(
                        neri_playback::remote::forbidden_in_generation,
                    ),
                }),
            );
        }
        self.last_stalled = stalled;
        if finish_state == PlaybackFinishState::Ended {
            if let Some(generation) = queried_generation {
                self.app.state::<LanService>().track_ended(generation);
            }
            tray_cmd::send_main_event(
                &self.app,
                "player:track-ended",
                json!({
                    "requestGeneration": queried_generation.unwrap_or(0),
                    "endedTransition": queried_transition,
                    "positionMs": position_ms,
                    "durationMs": duration_ms,
                }),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_actions_are_delivered_without_waiting_for_the_next_tick() {
        let (sender, actions) = mpsc::channel();
        sender.send(MediaAction::Next).unwrap();
        sender.send(MediaAction::SetVolume(0.5)).unwrap();
        let started = Instant::now();
        let batch = wait_for_actions(&actions, started + Duration::from_secs(60));
        assert_eq!(batch, [MediaAction::Next, MediaAction::SetVolume(0.5)]);
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn the_heartbeat_keeps_its_pace_without_a_media_session() {
        let (sender, actions) = mpsc::channel();
        drop(sender);
        let started = Instant::now();
        let pace = Duration::from_millis(50);
        assert!(wait_for_actions(&actions, started + pace).is_empty());
        assert!(started.elapsed() >= pace);
    }

    #[test]
    fn the_end_of_a_song_is_near_by_listening_time() {
        assert!(!is_near_end(100_000, 180_000, 1.0));
        assert!(is_near_end(165_000, 180_000, 1.0));
        assert!(is_near_end(150_000, 180_000, 2.0));
        assert!(!is_near_end(170_000, 180_000, 0.5));
        assert!(is_near_end(181_000, 180_000, 1.0));
        assert!(!is_near_end(5_000, 0, 1.0));
    }

    #[test]
    fn a_paused_position_is_repeated_slowly_and_changes_go_out_at_once() {
        let mut reports = PositionReports::default();
        let paused = PositionReport {
            playing: false,
            position_ms: 42_000,
            duration_ms: 180_000,
            generation: 7,
            ended_transition: None,
        };
        let sent = (0..=UNCHANGED_POSITION_TICKS * 2)
            .filter(|_| reports.due(paused))
            .count();
        assert_eq!(
            sent, 3,
            "开头一次，之后每 {UNCHANGED_POSITION_TICKS} 次一次"
        );

        let sought = PositionReport {
            position_ms: 90_000,
            ..paused
        };
        assert!(reports.due(sought), "暂停时拖动进度");
        assert!(!reports.due(sought));
        let ended = PositionReport {
            ended_transition: Some(3),
            ..sought
        };
        assert!(reports.due(ended), "曲终");
    }

    #[test]
    fn unknown_duration_eof_ends_track() {
        assert_eq!(
            classify_playback_finish(true, false, true, 10_000, 0, Some(8), Some(8)),
            PlaybackFinishState::Ended,
        );
    }

    #[test]
    fn known_duration_near_end_eof_ends_track() {
        assert_eq!(
            classify_playback_finish(true, false, true, 97_000, 100_000, Some(8), Some(8)),
            PlaybackFinishState::Ended,
        );
    }

    /// 回归：换设备失败后没有会话被当成播完，时长未知的节目直接跳到下一首
    #[test]
    fn losing_the_output_device_is_never_the_end_of_the_track() {
        for (position_ms, duration_ms) in [(10_000, 0), (99_000, 100_000)] {
            assert_eq!(
                classify_playback_finish(
                    true,
                    true,
                    true,
                    position_ms,
                    duration_ms,
                    Some(8),
                    Some(8)
                ),
                PlaybackFinishState::Stalled,
            );
        }
        assert_eq!(
            classify_playback_finish(true, true, false, 10_000, 0, Some(8), Some(8)),
            PlaybackFinishState::None,
        );
    }

    #[test]
    fn known_duration_middle_eof_is_stalled() {
        assert_eq!(
            classify_playback_finish(true, false, true, 30_000, 100_000, Some(8), Some(8)),
            PlaybackFinishState::Stalled,
        );
    }

    #[test]
    fn previous_track_eof_does_not_end_a_new_loaded_track() {
        assert_eq!(
            classify_playback_finish(true, false, true, 97_000, 100_000, Some(8), Some(9)),
            PlaybackFinishState::None,
        );
    }

    #[test]
    fn previous_track_middle_eof_does_not_stall_a_new_loaded_track() {
        assert_eq!(
            classify_playback_finish(true, false, true, 30_000, 100_000, Some(8), Some(9)),
            PlaybackFinishState::None,
        );
    }

    #[test]
    fn unloaded_track_does_not_accept_a_delayed_eof() {
        assert_eq!(
            classify_playback_finish(true, false, true, 97_000, 100_000, Some(8), None),
            PlaybackFinishState::None,
        );
    }

    #[test]
    fn finish_query_without_a_loaded_generation_cannot_end_playback() {
        for loaded_generation in [None, Some(8)] {
            assert_eq!(
                classify_playback_finish(
                    true,
                    false,
                    true,
                    97_000,
                    100_000,
                    None,
                    loaded_generation
                ),
                PlaybackFinishState::None,
            );
        }
    }
}
