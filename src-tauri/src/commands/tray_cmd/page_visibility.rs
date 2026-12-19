//! 主窗口页面的 WebView2 可见性。
//!
//! 收进托盘和最小化都要让看不见的页面停止渲染，WebView2 却只有一个开关。两种原因记在同一处，
//! 写入时在 UI 线程上现读，先后到达的事件不会互相盖掉。其他平台由系统处理，只记状态不写入

use parking_lot::Mutex;
use tauri::{Manager, WebviewWindow};

use crate::startup::main_window;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Hidden {
    in_tray: bool,
    minimized: bool,
}

impl Hidden {
    const NONE: Self = Self {
        in_tray: false,
        minimized: false,
    };

    #[cfg(any(windows, test))]
    fn page_visible(self) -> bool {
        !self.in_tray && !self.minimized
    }

    /// 窗口要显示了：两种原因都不再成立。返回之前是否在托盘里
    fn clear(&mut self) -> bool {
        std::mem::take(self).in_tray
    }

    /// 返回页面可见性是否因此改变；改尺寸时事件很密，没变化就不必再写
    #[cfg(any(windows, test))]
    fn set_minimized(&mut self, minimized: bool) -> bool {
        let before = self.page_visible();
        self.minimized = minimized;
        before != self.page_visible()
    }
}

static HIDDEN: Mutex<Hidden> = Mutex::new(Hidden::NONE);

/// 新建的页面默认可见。上一个窗口留下的状态不能带过来，否则之后的显示或隐藏会被当成没有变化
pub fn reset() {
    HIDDEN.lock().clear();
}

pub(super) fn enter_tray(window: &WebviewWindow) {
    HIDDEN.lock().in_tray = true;
    apply(window);
}

/// 不看记录是否有变化，每次显示窗口都重新写入：漏掉一次的后果是窗口显示着、
/// 页面却不渲染，点什么都没有反应
pub(super) fn reveal(window: &WebviewWindow) {
    HIDDEN.lock().clear();
    apply(window);
}

pub(super) fn in_tray() -> bool {
    HIDDEN.lock().in_tray
}

/// WebView2 不会自己察觉窗口最小化：页面仍报告可见，并按没有 vsync 的 300 多帧每秒驱动 rAF、
/// 动画与合成，只放着听歌也要吃掉半个核。设为不可见后 Chromium 暂停这些渲染；计时器节流已在
/// 启动参数里关掉，播放、桌面歌词等后台逻辑照常运行
#[cfg(windows)]
pub fn pause_while_minimized(window: &WebviewWindow) {
    let handle = window.clone();
    window.on_window_event(move |event| {
        if !matches!(event, tauri::WindowEvent::Resized(_)) {
            return;
        }
        let minimized = handle.is_minimized().unwrap_or(false);
        if HIDDEN.lock().set_minimized(minimized) {
            apply(&handle);
            log::info!(
                target: "window",
                "webview rendering {}",
                if minimized { "paused while minimized" } else { "resumed" },
            );
        }
    });
}

#[cfg(windows)]
fn apply(window: &WebviewWindow) {
    with_controller(window, |controller| {
        let visible = HIDDEN.lock().page_visible();
        set_visible(controller, visible);
    });
}

#[cfg(not(windows))]
fn apply(_window: &WebviewWindow) {}

#[cfg(windows)]
type Controller = webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller;

#[cfg(windows)]
fn with_controller(window: &WebviewWindow, action: impl FnOnce(&Controller) + Send + 'static) {
    if let Err(error) = window.with_webview(move |webview| action(&webview.controller())) {
        log::warn!(target: "window", "could not reach the webview to set visibility: {error}");
    }
}

#[cfg(windows)]
fn set_visible(controller: &Controller, visible: bool) {
    // SAFETY: 只从 with_webview 的回调调用，在 UI 线程上执行，控制器在窗口存活期间有效
    if let Err(error) = unsafe { controller.SetIsVisible(visible) } {
        log::warn!(target: "window", "WebView2 visibility not set to {visible}: {error}");
    }
}

/// 快捷键、桌面歌词等处要把主窗口拉到前面时都走托盘的显示流程，页面才会一并恢复渲染
#[tauri::command]
pub fn reveal_main_window(window: WebviewWindow) {
    super::show_main_window(window.app_handle());
}

/// 页面收到了点击却迟迟没有新的一帧：能点到说明窗口显示着，让 WebView2 重新进入可见状态。
/// 值没变的写入可能被忽略，所以先隐藏再显示。记录里仍在托盘时一并告诉页面已经显示，
/// 否则轻量模式会把用户正在用的窗口当成收起的来释放。点击之后才最小化或收起的窗口是有意暂停的，不恢复
#[tauri::command]
pub fn recover_page_rendering(window: WebviewWindow) {
    // 最小化的窗口在 Windows 上仍算可见，要单独排除
    if window.label() != main_window::LABEL
        || !window.is_visible().unwrap_or(false)
        || window.is_minimized().unwrap_or(false)
    {
        return;
    }
    let recorded = *HIDDEN.lock();
    log::warn!(target: "window", "page receives input but renders no frames, recorded as {recorded:?}");
    if HIDDEN.lock().clear() {
        super::notify_shown(window.app_handle());
    }
    #[cfg(windows)]
    with_controller(&window, |controller| {
        let mut visible = windows_core::BOOL::default();
        // SAFETY: 同 set_visible，输出指针指向本函数的局部变量
        let read = unsafe { controller.IsVisible(&mut visible) };
        log::warn!(target: "window", "WebView2 reported visible = {} ({read:?})", visible.as_bool());
        set_visible(controller, false);
        set_visible(controller, true);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_renders_only_when_no_reason_to_hide_is_left() {
        let mut hidden = Hidden::default();
        assert!(hidden.page_visible());
        hidden.in_tray = true;
        assert!(!hidden.page_visible());
        hidden.minimized = true;
        hidden.in_tray = false;
        assert!(!hidden.page_visible());
        hidden.minimized = false;
        assert!(hidden.page_visible());
    }

    /// 从任务栏关闭已最小化的窗口：两种原因同时成立，还原事件不能把托盘里的页面叫醒
    #[test]
    fn restoring_a_window_that_is_still_in_the_tray_keeps_the_page_asleep() {
        let mut hidden = Hidden::default();
        assert!(hidden.set_minimized(true));
        hidden.in_tray = true;
        assert!(!hidden.set_minimized(false));
        assert!(!hidden.page_visible());
    }

    #[test]
    fn revealing_drops_every_reason_to_stay_hidden() {
        let mut hidden = Hidden {
            in_tray: true,
            minimized: true,
        };
        assert!(hidden.clear());
        assert!(hidden.page_visible());
        // 随后的还原事件没有带来变化
        assert!(!hidden.set_minimized(false));
        assert!(!hidden.clear());
    }

    #[test]
    fn repeated_resizes_do_not_touch_the_webview() {
        let mut hidden = Hidden::default();
        assert!(!hidden.set_minimized(false));
        assert!(hidden.set_minimized(true));
        assert!(!hidden.set_minimized(true));
    }
}
