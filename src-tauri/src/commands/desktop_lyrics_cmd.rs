use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

use crate::webview_args::MainBrowserArgs;
use neri_common::error::{AppError, AppResult};

pub const WINDOW_LABEL: &str = "desktop-lyrics";
const FRAME_EVENT: &str = "desktop-lyrics:frame";
const CLOSED_EVENT: &str = "desktop-lyrics:closed";
const ACTION_EVENT: &str = "desktop-lyrics:action";
const BOUNDS_EVENT: &str = "desktop-lyrics:bounds";
const HOVER_EVENT: &str = "desktop-lyrics:hover";
const LOCK_EVENT: &str = "desktop-lyrics:lock";

const MAX_FRAME_LINES: usize = 6;
/// 5 行 × 128 字时帧仍远小于 MAX_FRAME_BYTES；逐字歌词一行通常几十个字
const MAX_LINE_WORDS: usize = 128;
const MAX_TEXT_BYTES: usize = 1024;
const MAX_WORD_BYTES: usize = 64;
const MAX_STYLE_BYTES: usize = 8 * 1024;
const MAX_FRAME_BYTES: usize = 128 * 1024;
/// 逻辑像素，与前端 DESKTOP_LYRICS_WINDOW 一致
const MIN_WIDTH: f64 = 360.0;
const MIN_HEIGHT: f64 = 110.0;
const MAX_WIDTH: f64 = 4096.0;
const MAX_HEIGHT: f64 = 1200.0;
const DEFAULT_WIDTH: f64 = 860.0;
const DEFAULT_HEIGHT: f64 = 180.0;
/// 默认位置离屏幕工作区底边的距离
const DEFAULT_BOTTOM_MARGIN: f64 = 72.0;
/// 锁定时检测光标的间隔
const LOCK_POLL: Duration = Duration::from_millis(80);
/// 光标离歌词窗口很远时最多隔这么久检测一次
const LOCK_POLL_FAR: Duration = Duration::from_millis(480);
/// 光标按每毫秒移动这么多物理像素估计，离得多远就睡多久，移到窗口上时仍赶得上原来的节奏
const CURSOR_PIXELS_PER_MS: f64 = 4.0;
/// 窗口位置在移动、缩放时重读；没有收到事件也隔这么久核对一次
const GEOMETRY_REFRESH: Duration = Duration::from_secs(5);
/// 读不到光标位置的桌面上，锁定后解锁按钮先显示这么久
const UNLOCK_HINT: Duration = Duration::from_secs(4);
/// 拖动、缩放停下这么久后才把位置告诉主窗口保存
const BOUNDS_SETTLE: Duration = Duration::from_millis(400);

/// 歌词窗口工具栏能发给主窗口的操作
const ACTIONS: &[&str] = &[
    "toggle-play",
    "previous",
    "next",
    "font-smaller",
    "font-larger",
    "cycle-layout",
    "lock",
    "unlock",
    "open-settings",
];

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopLyricsWord {
    start_ms: f64,
    duration_ms: f64,
    text: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopLyricsLine {
    start_ms: f64,
    duration_ms: f64,
    text: String,
    translation: String,
    roman: String,
    words: Vec<DesktopLyricsWord>,
}

/// 当前行附近的几行 + 播放时钟锚点 + 外观；歌词窗口按锚点本地插值
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopLyricsFrame {
    track_id: String,
    title: String,
    artist: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    locale: Option<String>,
    is_playing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    clock_running: Option<bool>,
    position_ms: f64,
    anchor_at: f64,
    rate: f64,
    offset_ms: f64,
    first_index: u32,
    lines: Vec<DesktopLyricsLine>,
    accent: String,
    /// 外观由前端规整，这里只限制大小和类型；歌词窗口收到后会再规整一遍
    style: serde_json::Value,
}

fn invalid(message: &str) -> AppError {
    AppError::Other(format!("Desktop lyrics frame {message}"))
}

impl DesktopLyricsFrame {
    fn validate(&self) -> AppResult<()> {
        if self
            .locale
            .as_deref()
            .is_some_and(|locale| !["zh-CN", "zh-TW", "en", "ja"].contains(&locale))
        {
            return Err(invalid("has an invalid locale"));
        }
        for (value, maximum) in [
            (&self.track_id, 512),
            (&self.title, MAX_TEXT_BYTES),
            (&self.artist, MAX_TEXT_BYTES),
        ] {
            if value.len() > maximum {
                return Err(invalid("exceeds text limit"));
            }
        }
        if !(self.accent.is_empty()
            || (self.accent.len() == 7
                && self.accent.starts_with('#')
                && self.accent[1..]
                    .chars()
                    .all(|character| character.is_ascii_hexdigit())))
        {
            return Err(invalid("has an invalid accent color"));
        }
        if !(self.rate > 0.0 && self.rate <= 8.0) {
            return Err(invalid("has an invalid playback rate"));
        }
        if self.lines.len() > MAX_FRAME_LINES {
            return Err(invalid("has too many lines"));
        }
        for line in &self.lines {
            if [&line.text, &line.translation, &line.roman]
                .iter()
                .any(|text| text.len() > MAX_TEXT_BYTES)
                || line.words.len() > MAX_LINE_WORDS
                || line
                    .words
                    .iter()
                    .any(|word| word.text.len() > MAX_WORD_BYTES)
            {
                return Err(invalid("exceeds text limit"));
            }
            let times = std::iter::once((line.start_ms, line.duration_ms)).chain(
                line.words
                    .iter()
                    .map(|word| (word.start_ms, word.duration_ms)),
            );
            if times.into_iter().any(|(start, duration)| {
                !(0.0..=1e9).contains(&start) || !(0.0..=1e9).contains(&duration)
            }) {
                return Err(invalid("has an invalid time"));
            }
        }
        if !(self.style.is_object() || self.style.is_null())
            || serde_json::to_vec(&self.style)?.len() > MAX_STYLE_BYTES
        {
            return Err(invalid("has an invalid style"));
        }
        if serde_json::to_vec(self)?.len() > MAX_FRAME_BYTES {
            return Err(invalid("exceeds size limit"));
        }
        Ok(())
    }
}

/// 窗口位置和大小，逻辑像素
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogicalBounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// 显示器工作区（去掉任务栏），逻辑像素
#[derive(Clone, Copy, Debug, PartialEq)]
struct WorkArea {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// 锁定时只有这块区域（解锁按钮）可点，CSS 像素，相对窗口左上角
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HitRegion {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl HitRegion {
    fn valid(&self) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|value| value.is_finite() && value.abs() <= 10_000.0)
            && self.width >= 0.0
            && self.height >= 0.0
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x <= self.x + self.width && y <= self.y + self.height
    }
}

#[derive(Default)]
struct LockState {
    locked: bool,
    /// 每次加锁加一，旧的轮询任务据此退出
    generation: u64,
    hit_region: Option<HitRegion>,
    /// 歌词页刚（重新）订阅：轮询任务下一轮把光标是否在窗口内再发一次。
    /// 渲染进程崩溃后页面会重新加载，轮询任务还在、只在状态变化时发事件，
    /// 新页面不知道光标已经在窗口里，解锁按钮会一直藏着
    hover_resync: bool,
}

impl LockState {
    /// 轮询任务每轮取一次；取走后清零
    fn take_hover_resync(&mut self) -> bool {
        std::mem::take(&mut self.hover_resync)
    }
}

#[derive(Default)]
struct DesktopLyricsState {
    session_id: String,
    window_instance: String,
    frame: DesktopLyricsFrame,
    lock: LockState,
}

impl DesktopLyricsState {
    /// 歌词页挂载时先订阅事件、再取快照：这时让轮询任务补发一次悬停状态
    fn page_snapshot(&mut self) -> DesktopLyricsFrame {
        self.lock.hover_resync = true;
        self.frame.clone()
    }

    fn adopt(&mut self, session_id: String) {
        if self.session_id != session_id {
            self.frame = DesktopLyricsFrame::default();
            self.session_id = session_id;
        }
    }

    fn owns(&self, session_id: &str) -> bool {
        !self.window_instance.is_empty() && self.session_id == session_id
    }

    fn retire(&mut self, instance: &str) -> Option<String> {
        if self.window_instance != instance {
            return None;
        }
        let session = self.session_id.clone();
        let generation = self.lock.generation + 1;
        *self = Self::default();
        self.lock.generation = generation;
        Some(session)
    }
}

fn snapshot() -> &'static Mutex<DesktopLyricsState> {
    static SNAPSHOT: OnceLock<Mutex<DesktopLyricsState>> = OnceLock::new();
    SNAPSHOT.get_or_init(|| Mutex::new(DesktopLyricsState::default()))
}

fn window_operation() -> &'static Mutex<()> {
    static OPERATION: OnceLock<Mutex<()>> = OnceLock::new();
    OPERATION.get_or_init(|| Mutex::new(()))
}

fn bounds_generation() -> &'static AtomicU64 {
    static GENERATION: AtomicU64 = AtomicU64::new(0);
    &GENERATION
}

fn validate_session(session_id: &str) -> AppResult<()> {
    uuid::Uuid::parse_str(session_id)
        .map(|_| ())
        .map_err(|_| AppError::Other("Invalid desktop lyrics window session".into()))
}

fn require_main(label: &str) -> AppResult<()> {
    if label != "main" {
        return Err(AppError::Other(
            "Desktop lyrics can only be controlled by the main window".into(),
        ));
    }
    Ok(())
}

fn require_lyrics(label: &str) -> AppResult<()> {
    if label != WINDOW_LABEL {
        return Err(AppError::Other(
            "Only the desktop lyrics window can send this".into(),
        ));
    }
    Ok(())
}

fn require_reader(label: &str) -> AppResult<()> {
    if label != "main" && label != WINDOW_LABEL {
        return Err(AppError::Other(
            "Desktop lyrics snapshot is not available to this window".into(),
        ));
    }
    Ok(())
}

fn clamp_size(bounds: LogicalBounds) -> LogicalBounds {
    LogicalBounds {
        width: bounds.width.clamp(MIN_WIDTH, MAX_WIDTH),
        height: bounds.height.clamp(MIN_HEIGHT, MAX_HEIGHT),
        ..bounds
    }
}

fn overlap(bounds: LogicalBounds, area: WorkArea) -> f64 {
    let width = (bounds.x + bounds.width).min(area.x + area.width) - bounds.x.max(area.x);
    let height = (bounds.y + bounds.height).min(area.y + area.height) - bounds.y.max(area.y);
    width.max(0.0) * height.max(0.0)
}

/// 打开时放在哪：上次的位置还有三分之一以上落在某块屏幕的工作区内就沿用（拔掉显示器后
/// 不会跑到屏幕外），否则放在主屏幕底部居中
fn placement(
    saved: Option<LogicalBounds>,
    areas: &[WorkArea],
    primary: Option<WorkArea>,
) -> LogicalBounds {
    if let Some(saved) = saved.filter(|bounds| {
        [bounds.x, bounds.y, bounds.width, bounds.height]
            .iter()
            .all(|value| value.is_finite())
    }) {
        let saved = clamp_size(saved);
        let visible = areas
            .iter()
            .map(|area| overlap(saved, *area))
            .fold(0.0, f64::max);
        if visible >= saved.width * saved.height / 3.0 {
            return saved;
        }
    }
    let area = primary
        .or_else(|| areas.first().copied())
        .unwrap_or(WorkArea {
            x: 0.0,
            y: 0.0,
            width: 1280.0,
            height: 720.0,
        });
    let width = DEFAULT_WIDTH.min(area.width * 0.8).max(MIN_WIDTH);
    let height = DEFAULT_HEIGHT;
    LogicalBounds {
        x: (area.x + (area.width - width) / 2.0).round(),
        y: (area.y + area.height - height - DEFAULT_BOTTOM_MARGIN)
            .max(area.y)
            .round(),
        width,
        height,
    }
}

fn work_area(monitor: &tauri::Monitor) -> WorkArea {
    let scale = monitor.scale_factor().max(0.1);
    let area = monitor.work_area();
    WorkArea {
        x: f64::from(area.position.x) / scale,
        y: f64::from(area.position.y) / scale,
        width: f64::from(area.size.width) / scale,
        height: f64::from(area.size.height) / scale,
    }
}

fn window_bounds(window: &WebviewWindow) -> Option<LogicalBounds> {
    let scale = window.scale_factor().ok()?;
    let position = window.outer_position().ok()?.to_logical::<f64>(scale);
    let size = window.outer_size().ok()?.to_logical::<f64>(scale);
    Some(LogicalBounds {
        x: position.x.round(),
        y: position.y.round(),
        width: size.width.round(),
        height: size.height.round(),
    })
}

/// 移动、缩放停下后把位置发给主窗口保存
fn report_bounds_when_settled(app: &AppHandle) {
    let generation = bounds_generation().fetch_add(1, Ordering::AcqRel) + 1;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(BOUNDS_SETTLE).await;
        if bounds_generation().load(Ordering::Acquire) != generation {
            return;
        }
        let Some(window) = app.get_webview_window(WINDOW_LABEL) else {
            return;
        };
        if window.is_minimized().unwrap_or(false) {
            return;
        }
        if let Some(bounds) = window_bounds(&window) {
            let _ = app.emit_to("main", BOUNDS_EVENT, bounds);
        }
    });
}

fn create_lyrics_window_with_recovery<T>(
    mut create: impl FnMut(bool) -> AppResult<T>,
    recover_disconnect: bool,
) -> AppResult<T> {
    match create(false) {
        Err(error)
            if recover_disconnect
                && error
                    .to_string()
                    .to_ascii_lowercase()
                    .contains("0x80010108") =>
        {
            // 同目录的新环境仍会连接原浏览器进程，断连时改用固定的专用目录恢复一次
            log::warn!(target: "desktop-lyrics", "WebView2 disconnected; retrying with isolated browser data: {error}");
            let window = create(true)?;
            log::info!(target: "desktop-lyrics", "window creation recovered with isolated browser data");
            Ok(window)
        }
        result => result,
    }
}

fn build_lyrics_window(app: &AppHandle, place: LogicalBounds) -> AppResult<WebviewWindow> {
    create_lyrics_window_with_recovery(
        |isolated| {
            let builder = WebviewWindowBuilder::new(
                app,
                WINDOW_LABEL,
                WebviewUrl::App("index.html?window=desktop-lyrics".into()),
            )
            .title("NeriPlayer")
            .inner_size(place.width, place.height)
            .position(place.x, place.y)
            .min_inner_size(MIN_WIDTH, MIN_HEIGHT)
            .max_inner_size(MAX_WIDTH, MAX_HEIGHT)
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .focused(false)
            .visible(false);
            let builder = if isolated {
                let directory = app
                    .path()
                    .app_local_data_dir()
                    .map_err(|error| AppError::Other(error.to_string()))?;
                builder.data_directory(directory.join("desktop-lyrics-webview2"))
            } else {
                builder
            };
            builder
                .main_browser_args(app)
                .build()
                .map_err(|error| AppError::Other(error.to_string()))
        },
        cfg!(windows),
    )
}

#[tauri::command]
pub async fn open_desktop_lyrics(
    app: AppHandle,
    window: WebviewWindow,
    session_id: String,
    bounds: Option<LogicalBounds>,
) -> AppResult<()> {
    require_main(window.label())?;
    validate_session(&session_id)?;
    let _operation = window_operation().lock();
    if app.get_webview_window("main").is_none() {
        return Err(AppError::Other("Main window is no longer available".into()));
    }
    if let Some(existing) = app.get_webview_window(WINDOW_LABEL) {
        snapshot().lock().adopt(session_id);
        crate::startup::webview_failure::revive_if_dead(&existing);
        return existing
            .show()
            .map_err(|error| AppError::Other(error.to_string()));
    }
    let areas = app
        .available_monitors()
        .map(|monitors| monitors.iter().map(work_area).collect::<Vec<_>>())
        .unwrap_or_default();
    let primary = app
        .primary_monitor()
        .ok()
        .flatten()
        .map(|monitor| work_area(&monitor));
    let place = placement(bounds, &areas, primary);
    let instance = uuid::Uuid::new_v4().to_string();
    {
        let mut state = snapshot().lock();
        state.adopt(session_id);
        state.window_instance = instance.clone();
    }
    let lyrics_window = build_lyrics_window(&app, place).map_err(|error| {
        snapshot().lock().retire(&instance);
        log::error!(target: "desktop-lyrics", "window creation failed: {error}");
        error
    })?;
    // 渲染进程崩溃时就地重新加载，不留一块透明的空白窗口
    #[cfg(windows)]
    crate::startup::webview_watch::install(&app, &lyrics_window);
    #[cfg(target_os = "linux")]
    crate::startup::webkit_watch::install(&app, &lyrics_window);
    let event_app = app.clone();
    lyrics_window.on_window_event(move |event| match event {
        WindowEvent::Destroyed => {
            let session = snapshot().lock().retire(&instance);
            if let Some(session_id) = session {
                let _ = event_app.emit_to(
                    "main",
                    CLOSED_EVENT,
                    serde_json::json!({"sessionId":session_id}),
                );
            }
        }
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => report_bounds_when_settled(&event_app),
        _ => {}
    });
    if app.get_webview_window("main").is_none() {
        let _ = lyrics_window.close();
        return Err(AppError::Other(
            "Main window closed while opening desktop lyrics".into(),
        ));
    }
    log::info!(
        target: "desktop-lyrics",
        "opened at x={} y={} {}x{} saved={}",
        place.x,
        place.y,
        place.width,
        place.height,
        bounds.is_some(),
    );
    Ok(())
}

#[tauri::command]
pub async fn close_desktop_lyrics(
    app: AppHandle,
    window: WebviewWindow,
    session_id: String,
) -> AppResult<()> {
    require_main(window.label())?;
    validate_session(&session_id)?;
    let _operation = window_operation().lock();
    if !snapshot().lock().owns(&session_id) {
        return Ok(());
    }
    if let Some(existing) = app.get_webview_window(WINDOW_LABEL) {
        existing
            .close()
            .map_err(|error| AppError::Other(error.to_string()))?;
    }
    Ok(())
}

#[tauri::command]
pub async fn publish_desktop_lyrics(
    app: AppHandle,
    window: WebviewWindow,
    frame: DesktopLyricsFrame,
    session_id: String,
) -> AppResult<()> {
    require_main(window.label())?;
    validate_session(&session_id)?;
    frame.validate()?;
    let _operation = window_operation().lock();
    {
        let mut state = snapshot().lock();
        if !state.owns(&session_id) {
            return Err(AppError::Other(
                "Desktop lyrics window session changed".into(),
            ));
        }
        state.frame = frame.clone();
    }
    if app.get_webview_window(WINDOW_LABEL).is_some() {
        app.emit_to(WINDOW_LABEL, FRAME_EVENT, frame)
            .map_err(|error| AppError::Other(error.to_string()))?;
    }
    Ok(())
}

#[tauri::command]
pub fn get_desktop_lyrics_snapshot(window: WebviewWindow) -> AppResult<DesktopLyricsFrame> {
    require_reader(window.label())?;
    Ok(snapshot().lock().page_snapshot())
}

/// 锁定：窗口点击穿透；光标移进窗口时通知歌词窗口显示解锁按钮，落在按钮上时才接收点击
#[tauri::command]
pub async fn set_desktop_lyrics_lock(
    app: AppHandle,
    window: WebviewWindow,
    session_id: String,
    locked: bool,
) -> AppResult<()> {
    require_main(window.label())?;
    validate_session(&session_id)?;
    let generation = {
        let mut state = snapshot().lock();
        if !state.owns(&session_id) {
            return Ok(());
        }
        if state.lock.locked == locked {
            return Ok(());
        }
        state.lock.locked = locked;
        state.lock.generation += 1;
        state.lock.generation
    };
    let Some(lyrics) = app.get_webview_window(WINDOW_LABEL) else {
        return Ok(());
    };
    apply_click_through(&lyrics, locked)?;
    let _ = app.emit_to(
        WINDOW_LABEL,
        LOCK_EVENT,
        serde_json::json!({"locked":locked}),
    );
    log::info!(target: "desktop-lyrics", "lock={locked}");
    if locked {
        tauri::async_runtime::spawn(poll_locked_cursor(app, generation));
    }
    Ok(())
}

/// 锁定时让点击落到后面的窗口。Windows 和 macOS 只能整窗穿透，光标到了解锁按钮上再由轮询临时取消
#[cfg(not(target_os = "linux"))]
fn apply_click_through(window: &WebviewWindow, locked: bool) -> AppResult<()> {
    window
        .set_ignore_cursor_events(locked)
        .map_err(|error| AppError::Other(error.to_string()))
}

/// Linux 上直接把可点区域设成解锁按钮那一块，不用知道光标在哪：Wayland 不告诉应用光标的全局位置，
/// 经 XWayland 运行时光标停在别的窗口上也读不到。不走 `set_ignore_cursor_events`：窗口还没显示过时
/// tao 会因为没有 GDK 窗口而 panic，带着锁定状态重新打开歌词就会让整个应用退出（tao#1409）
#[cfg(target_os = "linux")]
fn apply_click_through(window: &WebviewWindow, _locked: bool) -> AppResult<()> {
    let target = window.clone();
    window
        .run_on_main_thread(move || {
            // 到了主线程再读一次：加解锁和按钮移动几乎同时发生时，以最后的状态为准
            let (locked, button) = {
                let state = snapshot().lock();
                (state.lock.locked, state.lock.hit_region)
            };
            linux_input_region::apply(&target, locked, button);
        })
        .map_err(|error| AppError::Other(error.to_string()))
}

#[cfg(target_os = "linux")]
mod linux_input_region {
    use gtk::cairo::{RectangleInt, Region};
    use gtk::prelude::*;
    use tauri::WebviewWindow;

    use super::HitRegion;

    /// 只在 GTK 主线程上调用。设在 GTK 控件上，窗口还没显示时由 GTK 记住，显示时生效
    pub(super) fn apply(window: &WebviewWindow, locked: bool, button: Option<HitRegion>) {
        let Ok(gtk_window) = window.gtk_window() else {
            return;
        };
        if !locked {
            gtk_window.input_shape_combine_region(None);
            return;
        }
        // 页面坐标从 WebView 左上角算起，可点区域从窗口左上角算起，Wayland 的客户端边框会让两者错开
        let origin = window
            .default_vbox()
            .map(|content| content.allocation())
            .map_or((0, 0), |area| (area.x().max(0), area.y().max(0)));
        let region = Region::create_rectangle(&clickable(button, origin));
        gtk_window.input_shape_combine_region(Some(&region));
    }

    /// 页面还没报告按钮位置时也不能留空：空区域在一些合成器上等于没有设置，整个窗口都会挡住点击
    fn clickable(button: Option<HitRegion>, origin: (i32, i32)) -> RectangleInt {
        button.map_or_else(
            || RectangleInt::new(0, 0, 1, 1),
            |button| {
                RectangleInt::new(
                    origin.0 + button.x.floor() as i32,
                    origin.1 + button.y.floor() as i32,
                    button.width.ceil().max(1.0) as i32,
                    button.height.ceil().max(1.0) as i32,
                )
            },
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_the_unlock_button_stays_clickable() {
            let button = HitRegion {
                x: 300.4,
                y: 0.0,
                width: 44.0,
                height: 43.2,
            };
            let area = clickable(Some(button), (10, 6));
            assert_eq!(
                (area.x(), area.y(), area.width(), area.height()),
                (310, 6, 44, 44)
            );
            let unknown = clickable(None, (10, 6));
            assert_eq!((unknown.width(), unknown.height()), (1, 1));
        }
    }
}

/// 光标的全局位置读得到才能据此显示解锁按钮。Wayland 上读不到，经 XWayland 运行时
/// 光标离开本应用的窗口后读到的是旧位置
fn cursor_position_known() -> bool {
    !cfg!(target_os = "linux") || std::env::var_os("WAYLAND_DISPLAY").is_none()
}

/// 读不到光标时没法在光标移进歌词时才显示解锁按钮：刚锁定时先亮出来，让人知道它在哪，
/// 之后光标移到按钮上才显示（见歌词页的样式）
async fn reveal_unlock_button(app: AppHandle, generation: u64) {
    for inside in [true, false] {
        let _ = app.emit_to(
            WINDOW_LABEL,
            HOVER_EVENT,
            serde_json::json!({ "inside": inside }),
        );
        if inside {
            tokio::time::sleep(UNLOCK_HINT).await;
        }
        let state = snapshot().lock();
        if !state.lock.locked || state.lock.generation != generation {
            break;
        }
    }
}

/// 歌词窗口内容区的位置，物理像素
#[derive(Clone, Copy, Debug)]
struct LyricsArea {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    scale: f64,
}

impl LyricsArea {
    /// WebView 从客户区原点开始布局，命中计算必须用 inner 坐标
    fn read(window: &WebviewWindow) -> Option<Self> {
        let origin = window.inner_position().ok()?;
        let size = window.inner_size().ok()?;
        Some(Self {
            x: f64::from(origin.x),
            y: f64::from(origin.y),
            width: f64::from(size.width),
            height: f64::from(size.height),
            scale: window.scale_factor().ok()?.max(0.1),
        })
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        x >= 0.0 && y >= 0.0 && x < self.width && y < self.height
    }

    /// 坐标相对内容区左上角；离得越远睡得越久
    fn poll_delay(&self, x: f64, y: f64) -> Duration {
        let horizontal = (-x).max(x - self.width).max(0.0);
        let vertical = (-y).max(y - self.height).max(0.0);
        let millis = horizontal.hypot(vertical) / CURSOR_PIXELS_PER_MS;
        if millis.is_nan() {
            return LOCK_POLL;
        }
        Duration::from_millis(millis as u64).clamp(LOCK_POLL, LOCK_POLL_FAR)
    }
}

/// 记住窗口位置：读一次要去主线程问好几趟，锁定后窗口基本不动
#[derive(Default)]
struct LyricsAreaCache {
    known: Option<(LyricsArea, u64, Instant)>,
}

impl LyricsAreaCache {
    fn get(
        &mut self,
        generation: u64,
        now: Instant,
        read: impl FnOnce() -> Option<LyricsArea>,
    ) -> Option<LyricsArea> {
        if let Some((area, seen, read_at)) = self.known {
            if seen == generation && now.duration_since(read_at) < GEOMETRY_REFRESH {
                return Some(area);
            }
        }
        let area = read();
        self.known = area.map(|area| (area, generation, now));
        area
    }
}

async fn poll_locked_cursor(app: AppHandle, generation: u64) {
    if !cursor_position_known() {
        return reveal_unlock_button(app, generation).await;
    }
    let mut inside = false;
    let mut passthrough = true;
    let mut was_pressed = primary_button_pressed();
    let mut area_cache = LyricsAreaCache::default();
    let mut delay = LOCK_POLL;
    loop {
        tokio::time::sleep(delay).await;
        let (region, resync) = {
            let mut state = snapshot().lock();
            if !state.lock.locked || state.lock.generation != generation {
                break;
            }
            (state.lock.hit_region, state.lock.take_hover_resync())
        };
        let Some(window) = app.get_webview_window(WINDOW_LABEL) else {
            break;
        };
        delay = LOCK_POLL;
        let area = area_cache.get(
            bounds_generation().load(Ordering::Acquire),
            Instant::now(),
            || LyricsArea::read(&window),
        );
        let (Ok(cursor), Some(area)) = (app.cursor_position(), area) else {
            continue;
        };
        let x = cursor.x - area.x;
        let y = cursor.y - area.y;
        delay = area.poll_delay(x, y);
        let now_inside = area.contains(x, y);
        if now_inside != inside || resync {
            inside = now_inside;
            let _ = app.emit_to(
                WINDOW_LABEL,
                HOVER_EVENT,
                serde_json::json!({"inside":inside}),
            );
        }
        let on_button = now_inside
            && region.is_some_and(|region| region.contains(x / area.scale, y / area.scale));
        // Linux 上可点区域已经只剩按钮，不用跟着光标切换
        if on_button == passthrough && !cfg!(target_os = "linux") {
            passthrough = !on_button;
            let _ = window.set_ignore_cursor_events(passthrough);
        }
        // 部分设备上透明置顶窗口取消穿透后 WebView 仍收不到点击，按钮上按下左键时直接解锁
        let pressed = primary_button_pressed();
        if on_button && pressed && !was_pressed {
            log::info!(target: "desktop-lyrics", "unlock via native click");
            let _ = app.emit_to("main", ACTION_EVENT, serde_json::json!({"action":"unlock"}));
        }
        was_pressed = pressed;
    }
}

#[cfg(windows)]
fn primary_button_pressed() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};
    // GetAsyncKeyState 读的是物理按键：左右键互换时主键是物理右键
    let key = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
        VK_RBUTTON
    } else {
        VK_LBUTTON
    };
    let state = unsafe { GetAsyncKeyState(i32::from(key)) };
    state < 0
}

#[cfg(not(windows))]
fn primary_button_pressed() -> bool {
    false
}

/// 歌词窗口报告锁定时可点的解锁按钮位置
#[tauri::command]
pub fn desktop_lyrics_hit_region(
    window: WebviewWindow,
    region: Option<HitRegion>,
) -> AppResult<()> {
    require_lyrics(window.label())?;
    if region.is_some_and(|region| !region.valid()) {
        return Err(AppError::Other("Invalid desktop lyrics hit region".into()));
    }
    let locked = {
        let mut state = snapshot().lock();
        state.lock.hit_region = region;
        state.lock.locked
    };
    // 按钮随窗口大小移动，可点区域跟着更新
    if cfg!(target_os = "linux") && locked {
        apply_click_through(&window, locked)?;
    }
    Ok(())
}

/// 歌词窗口工具栏的操作转给主窗口执行；歌词窗口自己不碰播放状态
#[tauri::command]
pub fn desktop_lyrics_action(
    app: AppHandle,
    window: WebviewWindow,
    action: String,
) -> AppResult<()> {
    require_lyrics(window.label())?;
    if !ACTIONS.contains(&action.as_str()) {
        return Err(AppError::Other("Unknown desktop lyrics action".into()));
    }
    if action == "open-settings" {
        // 主窗口可能最小化或在托盘里，走托盘的显示流程才会一并恢复页面渲染
        super::tray_cmd::show_main_window(&app);
    }
    app.emit_to("main", ACTION_EVENT, serde_json::json!({"action":action}))
        .map_err(|error| AppError::Other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LYRICS_AREA: LyricsArea = LyricsArea {
        x: 500.0,
        y: 800.0,
        width: 860.0,
        height: 180.0,
        scale: 1.0,
    };

    #[test]
    fn the_locked_window_is_checked_less_often_while_the_cursor_is_far_away() {
        assert_eq!(LYRICS_AREA.poll_delay(400.0, 90.0), LOCK_POLL, "在窗口里");
        assert_eq!(LYRICS_AREA.poll_delay(-40.0, 90.0), LOCK_POLL, "就在旁边");
        assert_eq!(
            LYRICS_AREA.poll_delay(400.0, -800.0),
            Duration::from_millis(200)
        );
        assert_eq!(LYRICS_AREA.poll_delay(-9_000.0, 90.0), LOCK_POLL_FAR);
        assert_eq!(LYRICS_AREA.poll_delay(f64::NAN, 90.0), LOCK_POLL);
    }

    #[test]
    fn the_window_position_is_read_again_after_a_move_or_a_while() {
        let start = Instant::now();
        let mut cache = LyricsAreaCache::default();
        let mut reads = 0;
        for (generation, seconds) in [(0, 0), (0, 1), (1, 1), (1, 5), (1, 6)] {
            let area = cache.get(generation, start + Duration::from_secs(seconds), || {
                reads += 1;
                Some(LYRICS_AREA)
            });
            assert!(area.is_some());
        }
        assert_eq!(reads, 3, "开头、移动之后、隔了太久");
        assert!(cache.get(2, start, || None).is_none());
    }

    const DISCONNECTED_WEBVIEW: &str = "runtime error: failed to create webview: WebView2 error: WindowsError(Error { code: HRESULT(0x80010108), message: disconnected })";

    #[test]
    fn successful_window_creation_keeps_the_shared_browser_process() {
        let mut attempts = Vec::new();
        let result = create_lyrics_window_with_recovery(
            |isolated| {
                attempts.push(isolated);
                Ok("lyrics-window")
            },
            true,
        );
        assert_eq!(result.unwrap(), "lyrics-window");
        assert_eq!(attempts, [false]);
    }

    #[test]
    fn disconnected_webview_creation_retries_with_an_isolated_browser_process() {
        let mut attempts = Vec::new();
        let result = create_lyrics_window_with_recovery(
            |isolated| {
                attempts.push(isolated);
                if isolated {
                    Ok("recovered-lyrics-window")
                } else {
                    Err(AppError::Other(DISCONNECTED_WEBVIEW.into()))
                }
            },
            true,
        );
        assert_eq!(result.unwrap(), "recovered-lyrics-window");
        assert_eq!(attempts, [false, true]);
    }

    #[test]
    fn unrelated_window_errors_are_returned_without_recovery() {
        let mut attempts = Vec::new();
        let result = create_lyrics_window_with_recovery::<()>(
            |isolated| {
                attempts.push(isolated);
                Err(AppError::Other("HRESULT(0x80070005)".into()))
            },
            true,
        );
        assert_eq!(result.unwrap_err().to_string(), "HRESULT(0x80070005)");
        assert_eq!(attempts, [false]);
    }

    #[test]
    fn failed_webview_recovery_stops_after_one_retry_and_returns_the_last_error() {
        let mut attempts = Vec::new();
        let result = create_lyrics_window_with_recovery::<()>(
            |isolated| {
                attempts.push(isolated);
                Err(AppError::Other(if isolated {
                    "isolated browser creation failed".into()
                } else {
                    DISCONNECTED_WEBVIEW.into()
                }))
            },
            true,
        );
        assert_eq!(
            result.unwrap_err().to_string(),
            "isolated browser creation failed"
        );
        assert_eq!(attempts, [false, true]);
    }

    #[test]
    fn disconnected_webviews_are_not_retried_when_platform_recovery_is_disabled() {
        let mut attempts = Vec::new();
        let result = create_lyrics_window_with_recovery::<()>(
            |isolated| {
                attempts.push(isolated);
                Err(AppError::Other(DISCONNECTED_WEBVIEW.into()))
            },
            false,
        );
        assert_eq!(result.unwrap_err().to_string(), DISCONNECTED_WEBVIEW);
        assert_eq!(attempts, [false]);
    }

    #[test]
    fn old_sessions_and_old_native_destroy_events_cannot_retire_a_new_window() {
        let mut state = DesktopLyricsState {
            window_instance: "native-old".into(),
            ..Default::default()
        };
        state.adopt("session-old".into());
        assert!(state.owns("session-old"));
        state.adopt("session-new".into());
        assert!(!state.owns("session-old"));
        assert!(state.owns("session-new"));
        state.window_instance = "native-new".into();
        assert!(state.retire("native-old").is_none());
        assert!(state.owns("session-new"));
        assert_eq!(state.retire("native-new"), Some("session-new".into()));
        assert!(!state.owns("session-new"));
    }

    #[test]
    fn a_reloaded_page_gets_the_hover_state_again() {
        let mut state = DesktopLyricsState::default();
        state.lock.locked = true;
        assert!(
            !state.lock.take_hover_resync(),
            "没有页面重新订阅时只在变化时通知"
        );
        let _ = state.page_snapshot();
        assert!(state.lock.take_hover_resync(), "页面取快照后补发一次");
        assert!(!state.lock.take_hover_resync(), "只补发一次");
    }

    #[test]
    fn closing_the_window_stops_the_lock_poll() {
        let mut state = DesktopLyricsState {
            window_instance: "native".into(),
            ..Default::default()
        };
        state.lock.locked = true;
        state.lock.generation = 4;
        state.retire("native");
        assert!(!state.lock.locked);
        assert_eq!(state.lock.generation, 5, "旧的轮询任务看到代数变化后退出");
    }

    #[test]
    fn ipc_sessions_require_a_bounded_uuid() {
        assert!(validate_session(&uuid::Uuid::new_v4().to_string()).is_ok());
        assert!(validate_session("").is_err());
        assert!(validate_session(&"x".repeat(2048)).is_err());
    }

    fn frame_with_line(line: DesktopLyricsLine) -> DesktopLyricsFrame {
        DesktopLyricsFrame {
            rate: 1.0,
            lines: vec![line],
            ..Default::default()
        }
    }

    #[test]
    fn frame_is_bounded_by_utf8_bytes_counts_and_serialized_size() {
        let line = DesktopLyricsLine {
            text: "词".repeat(341),
            ..Default::default()
        };
        assert!(frame_with_line(line.clone()).validate().is_ok());
        assert!(frame_with_line(DesktopLyricsLine {
            text: "词".repeat(342),
            ..line.clone()
        })
        .validate()
        .is_err());
        let words = vec![
            DesktopLyricsWord {
                text: "字".into(),
                ..Default::default()
            };
            MAX_LINE_WORDS + 1
        ];
        assert!(frame_with_line(DesktopLyricsLine {
            words,
            ..Default::default()
        })
        .validate()
        .is_err());
        let long_word = vec![DesktopLyricsWord {
            text: "x".repeat(MAX_WORD_BYTES + 1),
            ..Default::default()
        }];
        assert!(frame_with_line(DesktopLyricsLine {
            words: long_word,
            ..Default::default()
        })
        .validate()
        .is_err());
        let mut too_many = frame_with_line(DesktopLyricsLine::default());
        too_many.lines = vec![DesktopLyricsLine::default(); MAX_FRAME_LINES + 1];
        assert!(too_many.validate().is_err());
    }

    #[test]
    fn frame_rejects_bad_times_rates_accents_and_styles() {
        let negative = DesktopLyricsLine {
            start_ms: -1.0,
            ..Default::default()
        };
        assert!(frame_with_line(negative).validate().is_err());
        let mut frame = frame_with_line(DesktopLyricsLine::default());
        frame.rate = 0.0;
        assert!(frame.validate().is_err());
        frame.rate = 1.25;
        frame.accent = "#d0bcff".into();
        assert!(frame.validate().is_ok());
        frame.accent = "red; x: y".into();
        assert!(frame.validate().is_err());
        frame.accent.clear();
        frame.style = serde_json::json!("not an object");
        assert!(frame.validate().is_err());
        frame.style = serde_json::json!({"fontFamily": "x".repeat(MAX_STYLE_BYTES)});
        assert!(frame.validate().is_err());
        frame.style = serde_json::json!({"layout": "double"});
        assert!(frame.validate().is_ok());
    }

    #[test]
    fn frame_rejects_unknown_fields_and_uses_the_frontend_names() {
        let value = serde_json::to_value(frame_with_line(DesktopLyricsLine {
            words: vec![DesktopLyricsWord::default()],
            ..Default::default()
        }))
        .unwrap();
        assert_eq!(value["trackId"], "");
        assert_eq!(value["isPlaying"], false);
        assert_eq!(value["anchorAt"], 0.0);
        assert_eq!(value["lines"][0]["words"][0]["startMs"], 0.0);
        let mut changed = value.clone();
        changed["audioUrl"] = serde_json::Value::String("unexpected".into());
        assert!(serde_json::from_value::<DesktopLyricsFrame>(changed).is_err());
        let mut nested = value;
        nested["lines"][0]["html"] = serde_json::Value::String("<b>".into());
        assert!(serde_json::from_value::<DesktopLyricsFrame>(nested).is_err());
    }

    #[test]
    fn frame_preserves_a_frozen_clock_without_pausing_playback() {
        let mut value =
            serde_json::to_value(frame_with_line(DesktopLyricsLine::default())).unwrap();
        value["isPlaying"] = serde_json::json!(true);
        value["clockRunning"] = serde_json::json!(false);
        let frame: DesktopLyricsFrame = serde_json::from_value(value.clone()).unwrap();
        assert!(frame.validate().is_ok());
        assert_eq!(serde_json::to_value(frame).unwrap(), value);

        value.as_object_mut().unwrap().remove("clockRunning");
        let legacy: DesktopLyricsFrame = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(legacy).unwrap(), value);

        value["clockRunning"] = serde_json::json!("false");
        assert!(serde_json::from_value::<DesktopLyricsFrame>(value).is_err());
    }

    #[test]
    fn frame_transfers_supported_locales_without_requiring_them_in_older_frames() {
        let original = serde_json::to_value(frame_with_line(DesktopLyricsLine::default())).unwrap();
        assert!(original.get("locale").is_none());
        for locale in ["zh-CN", "zh-TW", "en", "ja"] {
            let mut value = original.clone();
            value["locale"] = serde_json::json!(locale);
            let frame: DesktopLyricsFrame = serde_json::from_value(value.clone()).unwrap();
            assert!(frame.validate().is_ok());
            assert_eq!(serde_json::to_value(frame).unwrap(), value);
        }
        let mut invalid = original;
        invalid["locale"] = serde_json::json!("unsupported");
        let frame: DesktopLyricsFrame = serde_json::from_value(invalid).unwrap();
        assert!(frame.validate().is_err());
    }

    #[test]
    fn child_can_only_read_and_unrelated_windows_cannot_read() {
        assert!(require_main("main").is_ok());
        assert!(require_main(WINDOW_LABEL).is_err());
        assert!(require_main("youtube-login").is_err());
        assert!(require_reader(WINDOW_LABEL).is_ok());
        assert!(require_reader("main").is_ok());
        assert!(require_reader("youtube-login").is_err());
        assert!(require_lyrics(WINDOW_LABEL).is_ok());
        assert!(require_lyrics("main").is_err(), "工具栏操作只认歌词窗口");
    }

    #[test]
    fn toolbar_actions_are_a_closed_list() {
        for action in ["toggle-play", "next", "lock", "unlock", "open-settings"] {
            assert!(ACTIONS.contains(&action));
        }
        assert!(!ACTIONS.contains(&"set-volume"));
    }

    const SCREEN: WorkArea = WorkArea {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1032.0,
    };
    const RIGHT_SCREEN: WorkArea = WorkArea {
        x: 1920.0,
        y: 0.0,
        width: 1280.0,
        height: 984.0,
    };

    #[test]
    fn a_saved_position_on_a_connected_screen_is_kept() {
        let saved = LogicalBounds {
            x: 2100.0,
            y: 700.0,
            width: 900.0,
            height: 200.0,
        };
        assert_eq!(
            placement(Some(saved), &[SCREEN, RIGHT_SCREEN], Some(SCREEN)),
            saved
        );
        let tiny = LogicalBounds {
            x: 100.0,
            y: 100.0,
            width: 50.0,
            height: 20.0,
        };
        assert_eq!(
            placement(Some(tiny), &[SCREEN], Some(SCREEN)),
            LogicalBounds {
                x: 100.0,
                y: 100.0,
                width: MIN_WIDTH,
                height: MIN_HEIGHT
            },
            "过小的尺寸放大到下限",
        );
    }

    #[test]
    fn an_off_screen_position_falls_back_to_the_bottom_center_of_the_primary_screen() {
        let unplugged = LogicalBounds {
            x: 2100.0,
            y: 700.0,
            width: 900.0,
            height: 200.0,
        };
        let placed = placement(Some(unplugged), &[SCREEN], Some(SCREEN));
        assert_eq!(
            placed,
            LogicalBounds {
                x: 530.0,
                y: 780.0,
                width: DEFAULT_WIDTH,
                height: DEFAULT_HEIGHT
            }
        );
        let mostly_off = LogicalBounds {
            x: 1700.0,
            y: 900.0,
            width: 900.0,
            height: 200.0,
        };
        assert_eq!(
            placement(Some(mostly_off), &[SCREEN], Some(SCREEN)).x,
            530.0,
            "只露出一小角的也重新摆放"
        );
        assert_eq!(
            placement(None, &[SCREEN], Some(SCREEN)),
            placed,
            "第一次打开放在主屏幕底部居中"
        );
        let narrow = WorkArea {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        };
        assert_eq!(
            placement(None, &[narrow], None).width,
            640.0,
            "窄屏幕上按八成宽度"
        );
    }

    #[test]
    fn hit_regions_are_validated_and_hit_tested_in_css_pixels() {
        let region = HitRegion {
            x: 10.0,
            y: 8.0,
            width: 32.0,
            height: 32.0,
        };
        assert!(region.valid());
        assert!(region.contains(20.0, 20.0));
        assert!(!region.contains(50.0, 20.0));
        assert!(!HitRegion {
            x: f64::NAN,
            ..region
        }
        .valid());
        assert!(!HitRegion {
            width: -1.0,
            ..region
        }
        .valid());
    }
}
