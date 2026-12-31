//! 系统托盘
//!
//! Windows：左键恢复主窗口，右键弹出自绘面板（tray-popup 窗口，跟随应用主题色与深浅色）。
//! macOS / Linux：原生菜单（Linux AppIndicator 收不到图标点击事件，只能挂菜单）。
//! 曲目、文案、主题由主窗口发布（publish_tray_snapshot）；播放/暂停由后台 ticker 同步，
//! 主窗口隐藏到托盘、页面停止渲染时也准确。
//!
//! 托盘与菜单句柄的方法会派发到主线程并等待执行完，调用时一律不持有 TRAY 锁，
//! 否则主线程同时处理托盘事件时会互相等待

#[cfg(target_os = "linux")]
mod host;
pub mod lightweight;
pub mod page_visibility;
pub mod quit;

use std::collections::HashMap;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, WindowEvent, Wry,
};

pub use self::quit::request_quit;
use crate::taskbar_thumbbar::{self, ThumbbarState};
use crate::webview_args::MainBrowserArgs;
use neri_common::error::{AppError, AppResult};

pub const POPUP_LABEL: &str = "tray-popup";
/// 必须是本应用独有的：Linux 上图标文件写在各应用共用的 `$XDG_RUNTIME_DIR/tray-icon`，
/// 文件名只由这个 id 决定，用 `main-tray` 这类通用名字会和别的 Tauri 应用互相覆盖图标（#205）
const TRAY_ID: &str = "neri-player-tray";
/// 自绘面板只在 Windows 上用；其余平台走原生菜单
const USE_POPUP: bool = cfg!(target_os = "windows");
/// 面板窗口的 CSS 尺寸，四周含 10px 透明边留给阴影，与 TrayPopupView 的布局对应；
/// 高度以页面实测的内容高度为准，这里只是页面就绪前的初始值
const POPUP_WIDTH: f64 = 300.0;
const POPUP_HEIGHT: f64 = 316.0;
/// WebView2 会再乘上 Windows「文本大小」，页面实测的缩放只在这个范围内采信
const POPUP_TEXT_SCALE_RANGE: (f64, f64) = (1.0, 3.0);
const POPUP_CONTENT_HEIGHT_RANGE: (f64, f64) = (120.0, 640.0);
/// 面板开着时再点托盘图标：失焦隐藏先于点击事件到达，这段时间内的点击不再重新打开
const REOPEN_GUARD: Duration = Duration::from_millis(300);
/// 面板自己是一个网页进程，占几十 MB。这么久没用就释放，光标移到托盘图标上时再建
const POPUP_IDLE: Duration = Duration::from_secs(60);
const TOOLTIP_MAX_CHARS: usize = 100;
const MENU_TRACK_MAX_CHARS: usize = 40;
const MENU_BAR_LYRIC_MAX_CHARS: usize = 25;
const MAX_COVER_URL_BYTES: usize = 1_000_000;

const STATE_EVENT: &str = "tray-popup:state";
const SHOWN_EVENT: &str = "tray-popup:shown";
const VOLUME_EVENT: &str = "media:volume-changed";
const OPEN_NOW_PLAYING_EVENT: &str = "tray:open-now-playing";
const TOGGLE_DESKTOP_LYRICS_EVENT: &str = "tray:toggle-desktop-lyrics";
#[cfg(target_os = "macos")]
const TOGGLE_MENU_BAR_LYRICS_EVENT: &str = "tray:toggle-menu-bar-lyrics";

static TRAY: Mutex<Option<TrayRuntime>> = Mutex::new(None);

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayTrack {
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub cover_url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TitleTrack {
    pub title: String,
    #[serde(default)]
    pub artist: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayTheme {
    pub dark: bool,
    /// 主窗口当前生效的 --md-* 颜色（含动态取色结果）
    #[serde(default)]
    pub vars: HashMap<String, String>,
}

/// 主窗口发布的托盘内容
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraySnapshot {
    #[serde(default)]
    pub locale: String,
    /// 原生菜单与提示文字（已按当前语言翻译）
    #[serde(default)]
    pub texts: HashMap<String, String>,
    #[serde(default)]
    pub track: Option<TrayTrack>,
    /// 当前曲目，不看有没有播放会话，只用于主窗口标题：网络曲目加载途中暂停会清掉播放会话、
    /// 托盘随之不显示曲目，但窗口标题应保留歌名
    #[serde(default)]
    pub current_track: Option<TitleTrack>,
    #[serde(default)]
    pub theme: TrayTheme,
    #[serde(default)]
    pub desktop_lyrics_open: bool,
    #[serde(default)]
    pub show_menu_bar_lyrics: bool,
    #[serde(default)]
    pub menu_bar_lyric: String,
}

/// 发给面板窗口的完整状态
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayPopupState {
    locale: String,
    track: Option<TrayTrack>,
    theme: TrayTheme,
    is_playing: bool,
    desktop_lyrics_open: bool,
}

#[derive(Clone)]
struct NativeMenu {
    track: MenuItem<Wry>,
    previous: MenuItem<Wry>,
    toggle: MenuItem<Wry>,
    next: MenuItem<Wry>,
    show_main: MenuItem<Wry>,
    desktop_lyrics: CheckMenuItem<Wry>,
    #[cfg(target_os = "macos")]
    menu_bar_lyrics: CheckMenuItem<Wry>,
    quit: MenuItem<Wry>,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct MenuLabels {
    track: String,
    has_track: bool,
    previous: String,
    toggle: String,
    next: String,
    show_main: String,
    desktop_lyrics: String,
    desktop_lyrics_open: bool,
    #[cfg(any(target_os = "macos", test))]
    menu_bar_lyrics: String,
    #[cfg(any(target_os = "macos", test))]
    show_menu_bar_lyrics: bool,
    quit: String,
}

/// 面板页面就绪时实测的排版：视口 CSS 宽度与内容（含阴影边）的 CSS 高度
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayPopupLayout {
    css_width: f64,
    content_height: f64,
}

/// 面板窗口该用的 CSS 尺寸与文本缩放（WebView2 的 CSS 像素 = 显示器缩放 × 文本缩放 个物理像素）
#[derive(Debug, Clone, Copy, PartialEq)]
struct PopupMetrics {
    text_scale: f64,
    content_height: f64,
}

impl Default for PopupMetrics {
    fn default() -> Self {
        Self {
            text_scale: 1.0,
            content_height: POPUP_HEIGHT,
        }
    }
}

impl PopupMetrics {
    /// physical_width、monitor_scale 取测量时面板窗口自身的值
    fn measured(layout: TrayPopupLayout, physical_width: f64, monitor_scale: f64) -> Self {
        let fallback = Self::default();
        let text_scale =
            if layout.css_width.is_finite() && layout.css_width > 0.0 && monitor_scale > 0.0 {
                physical_width / layout.css_width / monitor_scale
            } else {
                fallback.text_scale
            };
        let text_scale = if text_scale.is_finite() {
            text_scale.clamp(POPUP_TEXT_SCALE_RANGE.0, POPUP_TEXT_SCALE_RANGE.1)
        } else {
            fallback.text_scale
        };
        let content_height = if layout.content_height.is_finite() {
            layout
                .content_height
                .clamp(POPUP_CONTENT_HEIGHT_RANGE.0, POPUP_CONTENT_HEIGHT_RANGE.1)
        } else {
            fallback.content_height
        };
        Self {
            text_scale,
            content_height,
        }
    }

    fn physical_size(self, monitor_scale: f64) -> (i32, i32) {
        let zoom = monitor_scale.max(0.1) * self.text_scale;
        (
            (POPUP_WIDTH * zoom).round() as i32,
            (self.content_height * zoom).round() as i32,
        )
    }
}

#[derive(Default)]
struct TrayRuntime {
    snapshot: TraySnapshot,
    is_playing: bool,
    menu: Option<NativeMenu>,
    /// 面板窗口正在创建（悬停托盘图标时预建，或首次右键）
    popup_creating: bool,
    /// 面板页面已就绪，可以直接弹出
    popup_ready: bool,
    /// 页面还没就绪时右键记下的锚点，就绪后在这里弹出
    popup_anchor: Option<PhysicalPosition<f64>>,
    popup_metrics: PopupMetrics,
    popup_hidden_at: Option<Instant>,
    /// 最近一次建好、收起或光标移到托盘图标上，从这时起算闲置
    popup_used_at: Option<Instant>,
    sent_state: Option<TrayPopupState>,
    sent_labels: Option<MenuLabels>,
    sent_tooltip: Option<String>,
    sent_thumbbar: Option<ThumbbarState>,
    #[cfg(any(target_os = "macos", test))]
    sent_menu_bar_title: Option<String>,
}

impl TrayRuntime {
    fn text(&self, key: &str, fallback: &str) -> String {
        self.snapshot
            .texts
            .get(key)
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .unwrap_or(fallback)
            .to_string()
    }

    fn popup_state(&self) -> TrayPopupState {
        TrayPopupState {
            locale: self.snapshot.locale.clone(),
            track: self.snapshot.track.clone(),
            theme: self.snapshot.theme.clone(),
            is_playing: self.is_playing,
            desktop_lyrics_open: self.snapshot.desktop_lyrics_open,
        }
    }

    fn menu_labels(&self) -> MenuLabels {
        let track = self.snapshot.track.as_ref();
        MenuLabels {
            track: track
                .map(|track| truncate_chars(&track_line(track), MENU_TRACK_MAX_CHARS))
                .unwrap_or_else(|| self.text("idle", "未在播放")),
            has_track: track.is_some(),
            previous: self.text("previous", "上一首"),
            toggle: if self.is_playing {
                self.text("pause", "暂停")
            } else {
                self.text("play", "播放")
            },
            next: self.text("next", "下一首"),
            show_main: self.text("show_main", "显示主界面"),
            desktop_lyrics: self.text("desktop_lyrics", "桌面歌词"),
            desktop_lyrics_open: self.snapshot.desktop_lyrics_open,
            #[cfg(any(target_os = "macos", test))]
            menu_bar_lyrics: self.text("menu_bar_lyrics", "菜单栏歌词"),
            #[cfg(any(target_os = "macos", test))]
            show_menu_bar_lyrics: self.snapshot.show_menu_bar_lyrics,
            quit: self.text("quit", "退出 NeriPlayer"),
        }
    }

    /// 任务栏缩略图按钮：与托盘菜单同一套文案和播放状态
    fn thumbbar_state(&self) -> ThumbbarState {
        let labels = self.menu_labels();
        ThumbbarState {
            has_track: labels.has_track,
            is_playing: self.is_playing,
            previous: labels.previous,
            toggle: labels.toggle,
            next: labels.next,
        }
    }

    fn take_thumbbar_update(&mut self) -> Option<ThumbbarState> {
        let state = self.thumbbar_state();
        if self.sent_thumbbar.as_ref() == Some(&state) {
            return None;
        }
        self.sent_thumbbar = Some(state.clone());
        Some(state)
    }

    fn tooltip(&self) -> String {
        match self.snapshot.track.as_ref() {
            Some(track) => truncate_chars(&track_line(track), TOOLTIP_MAX_CHARS),
            None => "NeriPlayer".into(),
        }
    }

    #[cfg(any(target_os = "macos", test))]
    fn menu_bar_title(&self) -> String {
        if self.snapshot.show_menu_bar_lyrics && self.snapshot.track.is_some() {
            self.snapshot.menu_bar_lyric.clone()
        } else {
            String::new()
        }
    }

    #[cfg(any(target_os = "macos", test))]
    fn take_menu_bar_title_update(&mut self) -> Option<String> {
        let title = self.menu_bar_title();
        if self.sent_menu_bar_title.as_ref() == Some(&title) {
            return None;
        }
        self.sent_menu_bar_title = Some(title.clone());
        Some(title)
    }
}

fn track_line(track: &TrayTrack) -> String {
    let title = track.title.trim();
    let artist = track.artist.trim();
    if artist.is_empty() {
        title.to_string()
    } else {
        format!("{title} - {artist}")
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut truncated: String = text.chars().take(max.saturating_sub(1)).collect();
    truncated.push('…');
    truncated
}

fn sanitize(snapshot: &mut TraySnapshot) {
    snapshot.locale = truncate_chars(snapshot.locale.trim(), 16);
    snapshot
        .texts
        .retain(|key, value| key.len() <= 32 && value.chars().count() <= 80);
    snapshot.theme.vars.retain(|key, value| {
        key.starts_with("--md-") && key.len() <= 48 && value.len() <= 64 && !value.contains(';')
    });
    if let Some(track) = snapshot.track.as_mut() {
        track.title = truncate_chars(track.title.trim(), 200);
        track.artist = truncate_chars(track.artist.trim(), 200);
        if track.cover_url.len() > MAX_COVER_URL_BYTES {
            track.cover_url.clear();
        }
    }
    if let Some(track) = snapshot.current_track.as_mut() {
        track.title = truncate_chars(track.title.trim(), 200);
        track.artist = truncate_chars(track.artist.trim(), 200);
    }
    if snapshot.show_menu_bar_lyrics && snapshot.track.is_some() {
        let text: String = snapshot
            .menu_bar_lyric
            .chars()
            .filter(|character| !character.is_control() || character.is_whitespace())
            .collect();
        snapshot.menu_bar_lyric = truncate_chars(
            &text.split_whitespace().collect::<Vec<_>>().join(" "),
            MENU_BAR_LYRIC_MAX_CHARS,
        );
    } else {
        snapshot.menu_bar_lyric.clear();
    }
}

#[cfg(any(target_os = "macos", test))]
fn menu_bar_icon() -> tauri::image::Image<'static> {
    tauri::include_image!("icons/tray-template.png")
}

/// 面板左上角：默认贴在光标左上方（任务栏在底部、右侧时），放不下就翻到另一侧，最后限制在工作区内
fn popup_origin(anchor: (i32, i32), size: (i32, i32), area: (i32, i32, i32, i32)) -> (i32, i32) {
    let (left, top, right, bottom) = area;
    let (width, height) = size;
    let mut x = anchor.0 - width;
    if x < left {
        x = anchor.0;
    }
    let mut y = anchor.1 - height;
    if y < top {
        y = anchor.1;
    }
    (
        x.clamp(left, (right - width).max(left)),
        y.clamp(top, (bottom - height).max(top)),
    )
}

pub fn show_main_window(app: &AppHandle) {
    if lightweight::request(app, lightweight::Request::Show) {
        return;
    }
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    page_visibility::reveal(&window);
    // 渲染进程崩溃且自动重新加载用完时页面是空白的：用户从托盘、启动器再打开时重新加载
    crate::startup::webview_failure::revive_if_dead(&window);
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
    notify_shown(app);
}

/// 告诉页面窗口已显示，轻量模式据此取消释放
fn notify_shown(app: &AppHandle) {
    let _ = app.emit_to("main", "tray:shown", ());
}

/// 关闭主窗口 = 收进托盘，播放继续
pub fn hide_main_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if !window.is_visible().unwrap_or(false) {
        return;
    }
    let _ = window.hide();
    page_visibility::enter_tray(&window);
}

/// 开机自启留在托盘：主窗口从没显示过，直接按收进托盘处理，看不见的页面不再按满帧率渲染
pub fn keep_main_window_in_tray(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        page_visibility::enter_tray(&window);
    }
}

/// 主窗口被其他途径（前端 show、系统切换）重新显示并获得焦点时，补上恢复页面渲染
pub fn main_window_focused(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if page_visibility::in_tray() && window.is_visible().unwrap_or(false) {
        page_visibility::reveal(&window);
        notify_shown(app);
    }
}

fn build_native_menu(app: &AppHandle) -> tauri::Result<(Menu<Wry>, NativeMenu)> {
    let items = NativeMenu {
        track: MenuItem::with_id(app, "now-playing", "未在播放", false, None::<&str>)?,
        previous: MenuItem::with_id(app, "previous", "上一首", true, None::<&str>)?,
        toggle: MenuItem::with_id(app, "toggle", "播放", true, None::<&str>)?,
        next: MenuItem::with_id(app, "next", "下一首", true, None::<&str>)?,
        show_main: MenuItem::with_id(app, "show-main", "显示主界面", true, None::<&str>)?,
        desktop_lyrics: CheckMenuItem::with_id(
            app,
            "desktop-lyrics",
            "桌面歌词",
            true,
            false,
            None::<&str>,
        )?,
        #[cfg(target_os = "macos")]
        menu_bar_lyrics: CheckMenuItem::with_id(
            app,
            "menu-bar-lyrics",
            "菜单栏歌词",
            true,
            false,
            None::<&str>,
        )?,
        quit: MenuItem::with_id(app, "quit", "退出 NeriPlayer", true, None::<&str>)?,
    };
    let menu = Menu::with_items(
        app,
        &[
            &items.track,
            &PredefinedMenuItem::separator(app)?,
            &items.previous,
            &items.toggle,
            &items.next,
            &PredefinedMenuItem::separator(app)?,
            &items.show_main,
            &items.desktop_lyrics,
        ],
    )?;
    #[cfg(target_os = "macos")]
    menu.append(&items.menu_bar_lyrics)?;
    menu.append_items(&[&PredefinedMenuItem::separator(app)?, &items.quit])?;
    Ok((menu, items))
}

/// 托盘对象是否建好。登录时桌面面板可能还没起来，开机自启只看这一项
pub fn is_created() -> bool {
    TRAY.lock().is_some()
}

/// 托盘图标此刻有没有地方显示；没有时关闭主窗口要直接退出，否则窗口收起后再也找不回来
pub fn is_available() -> bool {
    is_created() && host_present()
}

#[cfg(target_os = "linux")]
fn host_present() -> bool {
    host::present()
}

/// Windows 与 macOS 的托盘由系统提供，一直都在
#[cfg(not(target_os = "linux"))]
fn host_present() -> bool {
    true
}

/// libappindicator-sys 依次尝试打开的库，顺序与它一致；后两个无版本号的名字来自它的 backcompat 特性（tray-icon 开启）
#[cfg(any(target_os = "linux", test))]
const APPINDICATOR_LIBRARIES: [&str; 4] = [
    "libayatana-appindicator3.so.1",
    "libappindicator3.so.1",
    "libayatana-appindicator3.so",
    "libappindicator3.so",
];

/// 按 libappindicator-sys 的顺序逐个尝试，返回第一个打开成功的库名；全部失败时列出每个库的原因
#[cfg(any(target_os = "linux", test))]
fn find_appindicator(
    mut open: impl FnMut(&str) -> Result<(), String>,
) -> Result<&'static str, String> {
    let mut failures = Vec::with_capacity(APPINDICATOR_LIBRARIES.len());
    for name in APPINDICATOR_LIBRARIES {
        match open(name) {
            Ok(()) => return Ok(name),
            Err(reason) => failures.push(format!("{name}: {reason}")),
        }
    }
    Err(format!(
        "no AppIndicator library could be loaded ({})",
        failures.join("; ")
    ))
}

/// Linux 托盘图标靠 libappindicator-sys 在运行时 dlopen AppIndicator 库，它打不开时直接 panic，
/// 上层拿不到错误，应用启动即退出（#129：系统里没装这个库，或 AppImage 内置的旧 GLib
/// 满足不了系统库的符号）。建托盘前先按同样的方式打开一遍，打不开就当作没有托盘
#[cfg(target_os = "linux")]
fn ensure_appindicator_loadable() -> Result<(), String> {
    let name = find_appindicator(|name| {
        // 与 libappindicator-sys 用同一版 libloading（RTLD_LAZY | RTLD_LOCAL），探测结果才与它随后的加载一致
        let library =
            unsafe { libloading::Library::new(name) }.map_err(|error| error.to_string())?;
        // 不卸载：libappindicator-sys 随后打开同名库时直接复用这次加载的结果
        std::mem::forget(library);
        Ok(())
    })?;
    log::info!(target: "tray", "AppIndicator library loaded: {name}");
    Ok(())
}

pub fn setup(app: &tauri::App) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    ensure_appindicator_loadable()?;
    build(app).map_err(|error| error.to_string())
}

fn build(app: &tauri::App) -> tauri::Result<()> {
    let native = if USE_POPUP {
        None
    } else {
        Some(build_native_menu(app.handle())?)
    };

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("NeriPlayer")
        // macOS 菜单栏图标惯例是单击出菜单；Windows 左键恢复主窗口
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_tray_icon_event(|tray, event| handle_icon_event(tray.app_handle(), event))
        .on_menu_event(|app, event| handle_action(app, event.id().as_ref()));
    if let Some((menu, _)) = native.as_ref() {
        builder = builder.menu(menu);
    }
    #[cfg(target_os = "macos")]
    {
        builder = builder.icon(menu_bar_icon()).icon_as_template(true);
    }
    #[cfg(not(target_os = "macos"))]
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;

    *TRAY.lock() = Some(TrayRuntime {
        menu: native.map(|(_, items)| items),
        ..Default::default()
    });
    Ok(())
}

/// 换成所选的应用图标；macOS 菜单栏用的是单色模板图，不跟着换
#[cfg(not(target_os = "macos"))]
pub fn set_icon(app: &AppHandle, icon: Option<tauri::image::Image<'_>>) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    if let Err(error) = tray.set_icon(icon) {
        log::warn!(target: "tray", "tray icon not changed: {error}");
    }
}

fn handle_icon_event(app: &AppHandle, event: TrayIconEvent) {
    // 光标移到图标上就预建面板：WebView 创建、页面加载要几百毫秒，等到右键再建会明显迟滞
    if USE_POPUP
        && !lightweight::active()
        && matches!(
            event,
            TrayIconEvent::Enter { .. } | TrayIconEvent::Move { .. }
        )
    {
        mark_popup_used();
        ensure_popup(app);
        return;
    }
    let TrayIconEvent::Click {
        button,
        button_state: MouseButtonState::Up,
        position,
        ..
    } = event
    else {
        return;
    };
    match button {
        MouseButton::Left if !cfg!(target_os = "macos") => {
            hide_popup(app);
            show_main_window(app);
        }
        MouseButton::Right if USE_POPUP => toggle_popup(app, position),
        _ => {}
    }
}

pub fn send_main_event(app: &AppHandle, name: &'static str, payload: serde_json::Value) {
    if lightweight::request(app, lightweight::Request::Event(name, &payload)) {
        return;
    }
    emit_to_main(app, name, payload);
}

/// 桌面环境改了音量：引擎已经生效，这里让页面的滑块和设置跟上
pub fn volume_changed(app: &AppHandle, volume: f64) {
    if lightweight::request(app, lightweight::Request::Volume(volume)) {
        return;
    }
    let (name, payload) = volume_event(volume);
    emit_to_main(app, name, payload);
}

fn volume_event(volume: f64) -> (&'static str, serde_json::Value) {
    (VOLUME_EVENT, serde_json::json!({ "volume": volume }))
}

fn emit_to_main(app: &AppHandle, name: &'static str, payload: serde_json::Value) {
    if let Err(error) = app.emit_to("main", name, payload) {
        log::warn!(target: "tray", "could not deliver {name}: {error}");
    }
}

/// 托盘菜单、面板共用的动作分发
fn handle_action(app: &AppHandle, action: &str) {
    use serde_json::Value::Null;
    match action {
        "previous" => send_main_event(app, "media:previous", Null),
        "toggle" => send_main_event(app, "media:toggle", Null),
        "next" => send_main_event(app, "media:next", Null),
        "now-playing" => {
            show_main_window(app);
            send_main_event(app, OPEN_NOW_PLAYING_EVENT, Null);
        }
        "show-main" => show_main_window(app),
        "desktop-lyrics" => send_main_event(app, TOGGLE_DESKTOP_LYRICS_EVENT, Null),
        #[cfg(target_os = "macos")]
        "menu-bar-lyrics" => send_main_event(app, TOGGLE_MENU_BAR_LYRICS_EVENT, Null),
        "quit" => request_quit(app),
        _ => log::warn!(target: "tray", "unknown tray action: {action}"),
    }
}

fn hide_popup(app: &AppHandle) {
    if let Some(runtime) = TRAY.lock().as_mut() {
        // 页面未就绪时也取消待弹出的请求，避免恢复主窗口后面板才弹出
        runtime.popup_anchor = None;
    }
    let Some(window) = app.get_webview_window(POPUP_LABEL) else {
        return;
    };
    if window.is_visible().unwrap_or(false) {
        let _ = window.hide();
        if let Some(runtime) = TRAY.lock().as_mut() {
            runtime.popup_hidden_at = Some(Instant::now());
        }
        mark_popup_used();
    }
    release_hidden_popup(app);
}

fn mark_popup_used() {
    if let Some(runtime) = TRAY.lock().as_mut() {
        runtime.popup_used_at = Some(Instant::now());
    }
}

/// 还要等多久才能释放面板；正显示着或等着弹出时从头等起
fn popup_idle_left(in_use: bool, idle: Duration) -> Duration {
    if in_use {
        POPUP_IDLE
    } else {
        POPUP_IDLE.saturating_sub(idle)
    }
}

/// 面板建好以后守着它，闲置够久就释放。窗口已经由别处关掉时结束
async fn release_idle_popup(app: AppHandle) {
    let mut left = POPUP_IDLE;
    loop {
        tokio::time::sleep(left).await;
        let Some(window) = app.get_webview_window(POPUP_LABEL) else {
            return;
        };
        let (pending, idle) = {
            let guard = TRAY.lock();
            let Some(runtime) = guard.as_ref() else {
                return;
            };
            let idle = runtime.popup_used_at.map_or(POPUP_IDLE, |at| at.elapsed());
            (runtime.popup_anchor.is_some(), idle)
        };
        left = popup_idle_left(pending || window.is_visible().unwrap_or(true), idle);
        if left.is_zero() {
            log::debug!(target: "tray", "tray popup released after being idle");
            let _ = window.destroy();
            return;
        }
    }
}

fn release_hidden_popup(app: &AppHandle) {
    if !USE_POPUP || !lightweight::active() {
        return;
    }
    let Some(window) = app.get_webview_window(POPUP_LABEL) else {
        return;
    };
    let pending_open = TRAY
        .lock()
        .as_ref()
        .is_some_and(|runtime| runtime.popup_anchor.is_some());
    if !pending_open && !window.is_visible().unwrap_or(true) {
        let _ = window.destroy();
    }
}

/// 面板的 WebView 没了：关掉这个空壳，下次右键托盘时重建
#[cfg(windows)]
pub fn discard_popup(app: &AppHandle, label: &str) {
    if label != POPUP_LABEL {
        return;
    }
    let Some(window) = app.get_webview_window(POPUP_LABEL) else {
        return;
    };
    // 这里在 WebView 自己的事件回调里，等它返回再销毁
    tauri::async_runtime::spawn(async move {
        let _ = window.destroy();
    });
}

fn toggle_popup(app: &AppHandle, anchor: PhysicalPosition<f64>) {
    let window = app.get_webview_window(POPUP_LABEL);
    let (ready, just_hidden) = {
        let mut guard = TRAY.lock();
        let Some(runtime) = guard.as_mut() else {
            return;
        };
        let just_hidden = runtime
            .popup_hidden_at
            .is_some_and(|at| at.elapsed() < REOPEN_GUARD);
        // 轻量模式下失焦隐藏会顺带销毁面板；这次点击本意是关掉它，不再新建
        if window.is_none() && just_hidden {
            return;
        }
        if window.is_none() || !runtime.popup_ready {
            // 页面就绪后在最后一次右键的位置弹出
            runtime.popup_anchor = Some(anchor);
        }
        (runtime.popup_ready, just_hidden)
    };
    let Some(window) = window.filter(|_| ready) else {
        ensure_popup(app);
        return;
    };
    if window.is_visible().unwrap_or(false) {
        hide_popup(app);
    } else if !just_hidden {
        show_popup(app, &window, anchor);
    }
}

fn show_popup(app: &AppHandle, window: &WebviewWindow, anchor: PhysicalPosition<f64>) {
    let monitor = app
        .monitor_from_point(anchor.x, anchor.y)
        .ok()
        .flatten()
        .or_else(|| app.primary_monitor().ok().flatten());
    if let Some(monitor) = monitor {
        let metrics = TRAY
            .lock()
            .as_ref()
            .map(|runtime| runtime.popup_metrics)
            .unwrap_or_default();
        let area = monitor.work_area();
        let size = metrics.physical_size(monitor.scale_factor());
        let (x, y) = popup_origin(
            (anchor.x.round() as i32, anchor.y.round() as i32),
            size,
            (
                area.position.x,
                area.position.y,
                area.position.x + area.size.width as i32,
                area.position.y + area.size.height as i32,
            ),
        );
        // 先移到目标屏幕再定尺寸：跨 DPI 屏幕移动时系统会按新缩放重设一次尺寸
        let _ = window.set_position(PhysicalPosition::new(x, y));
        let _ = window.set_size(PhysicalSize::new(size.0 as u32, size.1 as u32));
    }
    push_state(app, true);
    let _ = app.emit_to(POPUP_LABEL, SHOWN_EVENT, ());
    let _ = window.show();
    let _ = window.set_focus();
}

/// 关掉系统的窗口显隐过渡：透明窗口淡入时整张面板是半透明的，看着像透出了背后的窗口
fn disable_window_transitions(window: &WebviewWindow) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Graphics::Dwm::{
            DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED,
        };
        let Ok(hwnd) = window.hwnd() else { return };
        let disabled: i32 = 1;
        // SAFETY: hwnd 属于刚建好的窗口，属性值指向栈上的 BOOL，长度与之一致
        let result = unsafe {
            DwmSetWindowAttribute(
                hwnd.0 as _,
                DWMWA_TRANSITIONS_FORCEDISABLED as _,
                (&disabled as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            )
        };
        if result != 0 {
            log::warn!(target: "tray", "tray popup transitions not disabled: {result:#x}");
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}

/// 面板窗口不存在时在后台建好（隐藏），就绪后若有待弹出的锚点再弹出
fn ensure_popup(app: &AppHandle) {
    {
        let mut guard = TRAY.lock();
        let Some(runtime) = guard.as_mut() else {
            return;
        };
        if runtime.popup_creating || runtime.popup_ready {
            return;
        }
        runtime.popup_creating = true;
    }
    if app.get_webview_window(POPUP_LABEL).is_some() {
        // 窗口在、页面还没报就绪（例如开发时页面重载），等 tray_popup_ready
        return;
    }
    let app = app.clone();
    // WebView2 窗口在事件回调里同步创建会卡住主线程，放到异步运行时里建
    tauri::async_runtime::spawn(async move {
        let builder = WebviewWindowBuilder::new(
            &app,
            POPUP_LABEL,
            WebviewUrl::App("index.html?window=tray-popup".into()),
        );
        // macOS 透明 WebView 需要额外私有 API feature；面板目前只在 Windows 上使用
        #[cfg(not(target_os = "macos"))]
        let builder = builder.transparent(true);
        let built = builder
            .title("NeriPlayer")
            .inner_size(POPUP_WIDTH, POPUP_HEIGHT)
            .decorations(false)
            .shadow(false)
            .resizable(false)
            .maximizable(false)
            .minimizable(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .focused(false)
            .visible(false)
            .main_browser_args(&app)
            .build();
        let window = match built {
            Ok(window) => window,
            Err(error) => {
                log::warn!(target: "tray", "tray popup window not created: {error}");
                if let Some(runtime) = TRAY.lock().as_mut() {
                    runtime.popup_creating = false;
                    runtime.popup_anchor = None;
                }
                return;
            }
        };
        disable_window_transitions(&window);
        #[cfg(windows)]
        crate::startup::webview_watch::install(&app, &window);
        let event_app = app.clone();
        window.on_window_event(move |event| match event {
            WindowEvent::Focused(false) => hide_popup(&event_app),
            WindowEvent::Destroyed => {
                if let Some(runtime) = TRAY.lock().as_mut() {
                    runtime.popup_creating = false;
                    runtime.popup_ready = false;
                    runtime.popup_anchor = None;
                    runtime.sent_state = None;
                }
            }
            _ => {}
        });
        mark_popup_used();
        release_idle_popup(app).await;
    });
}

/// 把最新状态推给面板窗口；force 时不管有没有变化都推（面板弹出前）
fn push_state(app: &AppHandle, force: bool) {
    let state = {
        let mut guard = TRAY.lock();
        let Some(runtime) = guard.as_mut() else {
            return;
        };
        let state = runtime.popup_state();
        if !force && runtime.sent_state.as_ref() == Some(&state) {
            return;
        }
        runtime.sent_state = Some(state.clone());
        state
    };
    if app.get_webview_window(POPUP_LABEL).is_some() {
        let _ = app.emit_to(POPUP_LABEL, STATE_EVENT, state);
    }
}

/// 状态变化后同步面板、原生菜单与托盘提示
fn refresh(app: &AppHandle) {
    push_state(app, false);
    let (menu, labels, tooltip, thumbbar) = {
        let mut guard = TRAY.lock();
        let Some(runtime) = guard.as_mut() else {
            return;
        };
        let labels = runtime.menu.as_ref().map(|_| runtime.menu_labels());
        let labels = labels.filter(|labels| runtime.sent_labels.as_ref() != Some(labels));
        if let Some(labels) = labels.as_ref() {
            runtime.sent_labels = Some(labels.clone());
        }
        let tooltip = Some(runtime.tooltip())
            .filter(|tooltip| runtime.sent_tooltip.as_ref() != Some(tooltip));
        if let Some(tooltip) = tooltip.as_ref() {
            runtime.sent_tooltip = Some(tooltip.clone());
        }
        let thumbbar = runtime.take_thumbbar_update();
        (runtime.menu.clone(), labels, tooltip, thumbbar)
    };
    if let Some(state) = thumbbar {
        taskbar_thumbbar::update(app, state);
    }
    if let (Some(menu), Some(labels)) = (menu, labels) {
        let _ = menu.track.set_text(&labels.track);
        let _ = menu.track.set_enabled(labels.has_track);
        let _ = menu.previous.set_text(&labels.previous);
        let _ = menu.toggle.set_text(&labels.toggle);
        let _ = menu.next.set_text(&labels.next);
        let _ = menu.show_main.set_text(&labels.show_main);
        let _ = menu.desktop_lyrics.set_text(&labels.desktop_lyrics);
        let _ = menu.desktop_lyrics.set_checked(labels.desktop_lyrics_open);
        #[cfg(target_os = "macos")]
        {
            let _ = menu.menu_bar_lyrics.set_text(&labels.menu_bar_lyrics);
            let _ = menu
                .menu_bar_lyrics
                .set_checked(labels.show_menu_bar_lyrics);
        }
        let _ = menu.quit.set_text(&labels.quit);
    }
    if let Some(tooltip) = tooltip {
        if let Some(tray) = app.tray_by_id(TRAY_ID) {
            let _ = tray.set_tooltip(Some(tooltip));
        }
    }
    #[cfg(target_os = "macos")]
    {
        let title = TRAY
            .lock()
            .as_mut()
            .and_then(TrayRuntime::take_menu_bar_title_update);
        if let Some(title) = title {
            if let Some(tray) = app.tray_by_id(TRAY_ID) {
                let next = (!title.is_empty()).then_some(title.as_str());
                if let Err(error) = tray.set_title(next) {
                    log::warn!(target: "tray", "menu bar lyrics not updated: {error}");
                    if let Some(runtime) = TRAY.lock().as_mut() {
                        if runtime.sent_menu_bar_title.as_ref() == Some(&title) {
                            runtime.sent_menu_bar_title = None;
                        }
                    }
                }
            }
        }
    }
}

/// 后台 ticker 每 200ms 调用；只在播放状态变化时才真正刷新
pub fn sync_playing(app: &AppHandle, is_playing: bool) {
    {
        let mut guard = TRAY.lock();
        let Some(runtime) = guard.as_mut() else {
            return;
        };
        if runtime.is_playing == is_playing {
            return;
        }
        runtime.is_playing = is_playing;
    }
    refresh(app);
}

fn require_window(window: &WebviewWindow, label: &str) -> AppResult<()> {
    if window.label() != label {
        return Err(AppError::Other(format!(
            "Tray command is not available to window '{}'",
            window.label()
        )));
    }
    Ok(())
}

/// 主窗口发布托盘内容：曲目、文案、主题色、桌面歌词开关
#[tauri::command]
pub fn publish_tray_snapshot(
    app: AppHandle,
    window: WebviewWindow,
    mut snapshot: TraySnapshot,
) -> AppResult<()> {
    require_window(&window, "main")?;
    sanitize(&mut snapshot);
    crate::window_title::update(&app, window_title_track(&snapshot));
    {
        let mut guard = TRAY.lock();
        let Some(runtime) = guard.as_mut() else {
            return Ok(());
        };
        runtime.snapshot = snapshot;
    }
    refresh(&app);
    Ok(())
}

/// 窗口标题取当前曲目而不是托盘曲目：后者只在有播放会话时才有
fn window_title_track(snapshot: &TraySnapshot) -> Option<(&str, &str)> {
    snapshot
        .current_track
        .as_ref()
        .map(|track| (track.title.as_str(), track.artist.as_str()))
}

#[tauri::command]
pub fn get_tray_popup_state(window: WebviewWindow) -> AppResult<TrayPopupState> {
    require_window(&window, POPUP_LABEL)?;
    Ok(TRAY
        .lock()
        .as_ref()
        .map(TrayRuntime::popup_state)
        .unwrap_or_default())
}

/// 面板页面首次加载完成：按实测排版定尺寸，在记下的锚点处弹出
#[tauri::command]
pub fn tray_popup_ready(
    app: AppHandle,
    window: WebviewWindow,
    layout: Option<TrayPopupLayout>,
) -> AppResult<()> {
    require_window(&window, POPUP_LABEL)?;
    let metrics = layout.and_then(|layout| {
        let physical_width = window.inner_size().ok()?.width as f64;
        let monitor_scale = window.scale_factor().ok()?;
        Some(PopupMetrics::measured(
            layout,
            physical_width,
            monitor_scale,
        ))
    });
    let anchor = TRAY.lock().as_mut().and_then(|runtime| {
        if let Some(metrics) = metrics {
            runtime.popup_metrics = metrics;
        }
        runtime.popup_creating = false;
        runtime.popup_ready = true;
        runtime.popup_anchor.take()
    });
    if let Some(anchor) = anchor {
        show_popup(&app, &window, anchor);
    } else {
        release_hidden_popup(&app);
    }
    Ok(())
}

#[tauri::command]
pub fn tray_popup_action(app: AppHandle, window: WebviewWindow, action: String) -> AppResult<()> {
    require_window(&window, POPUP_LABEL)?;
    match action.as_str() {
        // request_quit 先标记正在退出，再隐藏面板，避免最后一个 WebView 销毁时抢在落盘前退出。
        "quit" => {
            request_quit(&app);
            return Ok(());
        }
        // 切歌、播放暂停后面板保持打开，方便连续操作
        "previous" | "toggle" | "next" => {}
        _ => hide_popup(&app),
    }
    if action != "dismiss" {
        handle_action(&app, &action);
    }
    Ok(())
}

/// 主窗口落盘完成后真正退出
#[tauri::command]
pub fn quit_app(app: AppHandle, window: WebviewWindow) -> AppResult<()> {
    require_window(&window, "main")?;
    quit::finish(&app);
    Ok(())
}

/// 前端的关闭处理拿到窗口关闭的决定权：托盘不可用时它要走退出流程，而不是只落盘等着收进托盘
#[tauri::command]
pub fn tray_available() -> bool {
    is_available()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_popup_is_released_only_after_a_minute_without_use() {
        assert_eq!(popup_idle_left(false, Duration::ZERO), POPUP_IDLE);
        assert_eq!(
            popup_idle_left(false, Duration::from_secs(45)),
            Duration::from_secs(15)
        );
        assert!(popup_idle_left(false, POPUP_IDLE + Duration::from_secs(1)).is_zero());
        // 开着不放的面板不管多久都不能收走
        assert_eq!(popup_idle_left(true, POPUP_IDLE * 10), POPUP_IDLE);
    }

    fn runtime_with(track: Option<TrayTrack>, is_playing: bool) -> TrayRuntime {
        TrayRuntime {
            snapshot: TraySnapshot {
                locale: "en".into(),
                texts: [
                    ("play".to_string(), "Play".to_string()),
                    ("pause".to_string(), "Pause".to_string()),
                    ("idle".to_string(), "Not playing".to_string()),
                ]
                .into_iter()
                .collect(),
                track,
                ..Default::default()
            },
            is_playing,
            ..Default::default()
        }
    }

    #[test]
    fn appindicator_probe_stops_at_first_loadable_library() {
        let mut attempts = Vec::new();
        let found = find_appindicator(|name| {
            attempts.push(name.to_string());
            if name == "libappindicator3.so.1" {
                Ok(())
            } else {
                Err("cannot open shared object file".into())
            }
        });
        assert_eq!(found, Ok("libappindicator3.so.1"));
        assert_eq!(
            attempts,
            ["libayatana-appindicator3.so.1", "libappindicator3.so.1"]
        );
    }

    #[test]
    fn appindicator_probe_reports_every_failure_instead_of_panicking() {
        let mut attempts = 0;
        let error = find_appindicator(|name| {
            attempts += 1;
            Err(if name.starts_with("libayatana") {
                "/usr/lib/libdbusmenu-glib.so.4: undefined symbol: g_once_init_leave_pointer".into()
            } else {
                format!("{name}: cannot open shared object file")
            })
        })
        .unwrap_err();
        assert_eq!(attempts, APPINDICATOR_LIBRARIES.len());
        for name in APPINDICATOR_LIBRARIES {
            assert!(error.contains(&format!("{name}: ")), "{error}");
        }
        assert!(error.contains("g_once_init_leave_pointer"), "{error}");
    }

    #[test]
    fn thumbbar_state_mirrors_tray_labels_and_playback() {
        let track = TrayTrack {
            title: "Song".into(),
            artist: "Artist".into(),
            cover_url: String::new(),
        };
        let idle = runtime_with(None, false).thumbbar_state();
        assert!(!idle.has_track);
        assert_eq!(idle.toggle, "Play");
        assert_eq!(idle.next, "下一首");

        let playing = runtime_with(Some(track), true).thumbbar_state();
        assert!(playing.has_track && playing.is_playing);
        assert_eq!(playing.toggle, "Pause");
    }

    #[test]
    fn thumbbar_update_is_sent_only_when_state_changes() {
        let mut runtime = runtime_with(None, false);
        assert!(runtime.take_thumbbar_update().is_some());
        assert!(runtime.take_thumbbar_update().is_none());
        runtime.is_playing = true;
        let changed = runtime.take_thumbbar_update().expect("play state changed");
        assert!(changed.is_playing);
        assert!(runtime.take_thumbbar_update().is_none());
    }

    #[test]
    fn menu_labels_follow_track_and_playback() {
        let idle = runtime_with(None, false).menu_labels();
        assert_eq!(idle.track, "Not playing");
        assert!(!idle.has_track);
        assert_eq!(idle.toggle, "Play");
        // 未下发的文案回退到内置中文
        assert_eq!(idle.next, "下一首");

        let playing = runtime_with(
            Some(TrayTrack {
                title: "Song".into(),
                artist: "Artist".into(),
                cover_url: String::new(),
            }),
            true,
        )
        .menu_labels();
        assert_eq!(playing.track, "Song - Artist");
        assert!(playing.has_track);
        assert_eq!(playing.toggle, "Pause");
    }

    #[test]
    fn tooltip_shows_track_or_app_name() {
        assert_eq!(runtime_with(None, false).tooltip(), "NeriPlayer");
        let runtime = runtime_with(
            Some(TrayTrack {
                title: "Song".into(),
                artist: String::new(),
                cover_url: String::new(),
            }),
            false,
        );
        assert_eq!(runtime.tooltip(), "Song");
    }

    #[test]
    fn menu_bar_lyrics_follow_the_switch_and_clear_without_a_track() {
        let mut runtime = runtime_with(
            Some(TrayTrack {
                title: "Song".into(),
                ..Default::default()
            }),
            true,
        );
        runtime.snapshot.menu_bar_lyric = "当前歌词".into();
        assert_eq!(runtime.menu_bar_title(), "");
        assert!(!runtime.menu_labels().show_menu_bar_lyrics);

        runtime.snapshot.show_menu_bar_lyrics = true;
        assert_eq!(runtime.menu_bar_title(), "当前歌词");
        assert!(runtime.menu_labels().show_menu_bar_lyrics);
        assert_eq!(runtime.menu_labels().menu_bar_lyrics, "菜单栏歌词");
        runtime
            .snapshot
            .texts
            .insert("menu_bar_lyrics".into(), "Menu bar lyrics".into());
        assert_eq!(runtime.menu_labels().menu_bar_lyrics, "Menu bar lyrics");

        runtime.snapshot.track = None;
        assert_eq!(runtime.menu_bar_title(), "");
    }

    #[test]
    fn menu_bar_title_updates_only_on_text_changes_and_clears_on_disable() {
        let mut runtime = runtime_with(
            Some(TrayTrack {
                title: "Song".into(),
                ..Default::default()
            }),
            true,
        );
        runtime.snapshot.show_menu_bar_lyrics = true;
        runtime.snapshot.menu_bar_lyric = "First line".into();
        assert_eq!(
            runtime.take_menu_bar_title_update(),
            Some("First line".into())
        );
        assert_eq!(runtime.take_menu_bar_title_update(), None);
        runtime.is_playing = false;
        assert_eq!(runtime.take_menu_bar_title_update(), None);
        runtime.snapshot.menu_bar_lyric = "Second line".into();
        assert_eq!(
            runtime.take_menu_bar_title_update(),
            Some("Second line".into())
        );
        runtime.snapshot.show_menu_bar_lyrics = false;
        assert_eq!(runtime.take_menu_bar_title_update(), Some(String::new()));
        assert_eq!(runtime.take_menu_bar_title_update(), None);
    }

    #[test]
    fn window_title_keeps_the_track_while_the_tray_has_no_session() {
        let mut snapshot = TraySnapshot {
            track: None,
            current_track: Some(TitleTrack {
                title: "  Song ".into(),
                artist: "Artist".into(),
            }),
            ..Default::default()
        };
        sanitize(&mut snapshot);
        assert_eq!(window_title_track(&snapshot), Some(("Song", "Artist")));
        snapshot.current_track = None;
        assert_eq!(
            window_title_track(&snapshot),
            None,
            "没有当前曲目时回退应用名"
        );
    }

    #[test]
    fn sanitize_bounds_menu_bar_text_without_splitting_unicode() {
        let mut snapshot = TraySnapshot {
            show_menu_bar_lyrics: true,
            track: Some(TrayTrack::default()),
            menu_bar_lyric: "  hello\n\tworld\0  ".into(),
            ..Default::default()
        };
        sanitize(&mut snapshot);
        assert_eq!(snapshot.menu_bar_lyric, "hello world");
        snapshot.menu_bar_lyric = "🎵".repeat(26);
        sanitize(&mut snapshot);
        assert_eq!(snapshot.menu_bar_lyric, format!("{}…", "🎵".repeat(24)));
        assert_eq!(snapshot.menu_bar_lyric.chars().count(), 25);
        snapshot.track = None;
        sanitize(&mut snapshot);
        assert_eq!(snapshot.menu_bar_lyric, "");
    }

    #[test]
    fn menu_bar_icon_is_a_monochrome_mask_with_a_transparent_background() {
        let icon = menu_bar_icon();
        assert_eq!((icon.width(), icon.height()), (36, 36));
        let pixels: Vec<_> = icon.rgba().chunks_exact(4).collect();
        assert!(pixels.iter().all(|pixel| pixel[..3] == [0, 0, 0]));
        assert!(pixels.iter().any(|pixel| pixel[3] == 255));
        assert!(pixels.iter().any(|pixel| pixel[3] == 0));
        assert!(pixels.iter().any(|pixel| pixel[3] > 0 && pixel[3] < 255));
        for x in 0..36 {
            assert_eq!(pixels[x][3], 0);
            assert_eq!(pixels[35 * 36 + x][3], 0);
        }
    }

    #[test]
    fn long_text_is_truncated_with_ellipsis() {
        let long = "很".repeat(50);
        let truncated = truncate_chars(&long, MENU_TRACK_MAX_CHARS);
        assert_eq!(truncated.chars().count(), MENU_TRACK_MAX_CHARS);
        assert!(truncated.ends_with('…'));
        assert_eq!(truncate_chars("short", 10), "short");
    }

    #[test]
    fn sanitize_drops_unexpected_theme_vars_and_huge_covers() {
        let mut snapshot = TraySnapshot {
            track: Some(TrayTrack {
                title: "t".into(),
                artist: "a".into(),
                cover_url: "x".repeat(MAX_COVER_URL_BYTES + 1),
            }),
            theme: TrayTheme {
                dark: true,
                vars: [
                    ("--md-primary".to_string(), "rgb(1, 2, 3)".to_string()),
                    ("color".to_string(), "red".to_string()),
                    (
                        "--md-on-primary".to_string(),
                        "red; background: url(x)".to_string(),
                    ),
                ]
                .into_iter()
                .collect(),
            },
            ..Default::default()
        };
        sanitize(&mut snapshot);
        assert_eq!(snapshot.theme.vars.len(), 1);
        assert!(snapshot.theme.vars.contains_key("--md-primary"));
        assert!(snapshot.track.unwrap().cover_url.is_empty());
    }

    #[test]
    fn popup_grows_with_windows_text_size_so_quit_stays_visible() {
        // 150% 显示器缩放 + 125% 文本大小：300 逻辑宽的窗口里页面只有 240 CSS 宽
        let layout = TrayPopupLayout {
            css_width: 240.0,
            content_height: 316.0,
        };
        let metrics = PopupMetrics::measured(layout, 450.0, 1.5);
        assert!((metrics.text_scale - 1.25).abs() < 1e-9);
        assert_eq!(metrics.physical_size(1.5), (563, 593));
        // 换到 100% 的屏上，文本缩放照旧
        assert_eq!(metrics.physical_size(1.0), (375, 395));
    }

    #[test]
    fn popup_layout_ignores_broken_measurements() {
        let broken = TrayPopupLayout {
            css_width: 0.0,
            content_height: f64::NAN,
        };
        assert_eq!(
            PopupMetrics::measured(broken, 300.0, 1.0),
            PopupMetrics::default()
        );
        let tiny = TrayPopupLayout {
            css_width: 600.0,
            content_height: 10_000.0,
        };
        let metrics = PopupMetrics::measured(tiny, 300.0, 1.0);
        assert_eq!(metrics.text_scale, POPUP_TEXT_SCALE_RANGE.0);
        assert_eq!(metrics.content_height, POPUP_CONTENT_HEIGHT_RANGE.1);
    }

    #[test]
    fn popup_opens_above_left_of_cursor_on_bottom_taskbar() {
        // 1920x1040 工作区，光标在右下角托盘区
        let origin = popup_origin((1800, 1060), (300, 316), (0, 0, 1920, 1040));
        assert_eq!(origin, (1500, 724));
    }

    #[test]
    fn popup_flips_when_taskbar_is_on_top_or_left() {
        // 任务栏在顶部：工作区从 y=40 开始，面板翻到光标下方
        assert_eq!(
            popup_origin((1800, 20), (300, 316), (0, 40, 1920, 1080)),
            (1500, 40)
        );
        // 任务栏在左侧：面板翻到光标右侧
        assert_eq!(
            popup_origin((20, 1000), (300, 316), (60, 0, 1920, 1080)),
            (60, 684)
        );
    }
}
