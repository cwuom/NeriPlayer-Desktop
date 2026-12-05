//! 盯住主窗口 WebView2 的子进程。GPU 进程起不来时 Chromium 会让浏览器进程退出，窗口里什么都
//! 不会画出来；以前要等用户放弃，现在当场切到兼容渲染模式重启，或者说明原因后退出

use std::sync::Mutex;

use tauri::{AppHandle, Manager, WebviewWindow};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2ProcessFailedEventArgs, ICoreWebView2ProcessFailedEventArgs2,
    COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE,
    COREWEBVIEW2_PROCESS_FAILED_REASON,
};
use webview2_com::{CoTaskMemPWSTR, ProcessFailedEventHandler};
use windows_core::Interface;

use super::guard::{self, WebviewFailure, WebviewHealth, WebviewReaction};
use super::{failure_message, show_failure_dialog, FailureStage};

static HEALTH: Mutex<WebviewHealth> = Mutex::new(WebviewHealth::new());

pub fn install(app: &AppHandle, window: &WebviewWindow) {
    let handle = app.clone();
    let result = window.with_webview(move |webview| {
        // SAFETY: with_webview 的回调在 UI 线程上执行，控制器在窗口存活期间有效
        let registered =
            unsafe { webview.controller().CoreWebView2() }.and_then(|core| register(&core, handle));
        if let Err(error) = registered {
            log::warn!(target: "webview", "could not watch WebView2 process failures: {error}");
        }
    });
    if let Err(error) = result {
        log::warn!(target: "webview", "could not reach the main webview to watch it: {error}");
    }
}

/// 只在 UI 线程上调用（with_webview 的回调里）
fn register(core: &ICoreWebView2, app: AppHandle) -> windows_core::Result<()> {
    let mut browser_pid = 0u32;
    // SAFETY: 在 UI 线程上，core 有效
    unsafe {
        let _ = core.BrowserProcessId(&mut browser_pid);
    }
    log::info!(target: "webview", "WebView2 browser process {browser_pid}");
    let handler = ProcessFailedEventHandler::create(Box::new(move |sender, args| {
        if let Some(args) = args {
            on_process_failed(&app, sender, &args, browser_pid);
        }
        Ok(())
    }));
    let mut token = 0i64;
    // SAFETY: 同上；注册的处理器由 WebView2 持有引用，窗口存活期间一直有效
    unsafe { core.add_ProcessFailed(&handler, &mut token) }
}

fn classify(kind: COREWEBVIEW2_PROCESS_FAILED_KIND) -> WebviewFailure {
    match kind {
        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => WebviewFailure::BrowserExited,
        COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED => WebviewFailure::GpuExited,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
        | COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED => {
            WebviewFailure::RendererExited
        }
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => {
            WebviewFailure::RendererUnresponsive
        }
        _ => WebviewFailure::Other,
    }
}

/// 失败种类、原因、退出码与进程描述，写进日志、崩溃记录和最后的说明
fn describe(
    args: &ICoreWebView2ProcessFailedEventArgs,
) -> (COREWEBVIEW2_PROCESS_FAILED_KIND, String) {
    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(-1);
    // SAFETY: 事件参数在回调期间有效；取不到的字段保持默认值
    unsafe {
        let _ = args.ProcessFailedKind(&mut kind);
    }
    let mut detail = format!("WebView2 process failed: kind {}", kind.0);
    if let Ok(args2) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
        let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON(-1);
        let mut exit_code = 0i32;
        let mut description = windows_core::PWSTR::null();
        // SAFETY: 同上；系统分配的描述字符串交给 CoTaskMemPWSTR，用完自动释放
        unsafe {
            let _ = args2.Reason(&mut reason);
            let _ = args2.ExitCode(&mut exit_code);
            let _ = args2.ProcessDescription(&mut description);
        }
        detail.push_str(&format!(", reason {}, exit code {exit_code:#x}", reason.0));
        if !description.is_null() {
            let text = CoTaskMemPWSTR::from(description).to_string();
            if !text.is_empty() {
                detail.push_str(&format!(", process {text}"));
            }
        }
    }
    (kind, detail)
}

fn on_process_failed(
    app: &AppHandle,
    sender: Option<ICoreWebView2>,
    args: &ICoreWebView2ProcessFailedEventArgs,
    browser_pid: u32,
) {
    let (kind, detail) = describe(args);
    let failure = classify(kind);
    let ready = guard::is_ready();
    let reaction = {
        let mut health = HEALTH
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard::react_to_webview_failure(&mut health, failure, ready, guard::can_recover())
    };
    log::error!(
        target: "webview",
        "{detail} (interface ready: {ready}, graphics: {}) -> {reaction:?}",
        guard::describe_active_mode(),
    );
    match reaction {
        WebviewReaction::Ignore => {}
        WebviewReaction::Reload => {
            if let Some(core) = sender {
                // SAFETY: 回调在 UI 线程上，sender 就是出事的那个 WebView
                if let Err(error) = unsafe { core.Reload() } {
                    log::warn!(target: "webview", "reload after renderer failure failed: {error}");
                }
            }
        }
        WebviewReaction::Recover => {
            let wait_for = vec![std::process::id(), browser_pid];
            if guard::prepare_recovery(&detail, wait_for) {
                log::warn!(
                    target: "webview",
                    "switching to compatibility rendering (hardware acceleration off) and restarting"
                );
                app.request_restart();
            } else {
                give_up(app, &detail, ready);
            }
        }
        WebviewReaction::GiveUp => give_up(app, &detail, ready),
    }
}

/// 兼容渲染下界面也起不来：说明原因与日志位置后退出，不留一个永远空白的窗口
fn give_up(app: &AppHandle, detail: &str, ready: bool) {
    guard::record_failure(guard::FailureKind::WebviewProcessFailed, detail);
    let stage = if ready {
        FailureStage::Running
    } else {
        FailureStage::Startup
    };
    show_failure_dialog(failure_message(stage, detail, &crate::logging::log_dir()));
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    app.exit(1);
}
