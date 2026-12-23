//! 盯住 WebView2 的子进程。GPU 进程起不来时 Chromium 会让浏览器进程退出，窗口里什么都
//! 不会画出来；以前要等用户放弃，现在当场切到兼容渲染模式重启，或者说明原因后退出。
//! 怎么处理由 `webview_failure` 决定，这里只订阅事件、在出事的 WebView 上执行

use std::time::Duration;

use tauri::{AppHandle, WebviewWindow};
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
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SHUTTINGDOWN};

use super::guard::{self, WebviewFailure, WebviewReaction};
use super::webview_failure::{self, FailureContext};

/// 注销关机时系统会先结束浏览器进程，等这么久再看是不是在关机。期间本进程多半已经被结束
const SESSION_END_GRACE: Duration = Duration::from_secs(2);

/// 主窗口与桌面歌词、托盘面板等辅助窗口都装上；只有主窗口的失败会重启、切兼容渲染或退出
pub fn install(app: &AppHandle, window: &WebviewWindow) {
    let handle = app.clone();
    let label = window.label().to_string();
    let result = window.with_webview(move |webview| {
        // SAFETY: with_webview 的回调在 UI 线程上执行，控制器在窗口存活期间有效
        let registered = unsafe { webview.controller().CoreWebView2() }
            .and_then(|core| register(&core, handle, label));
        if let Err(error) = registered {
            log::warn!(target: "webview", "could not watch WebView2 process failures: {error}");
        }
    });
    if let Err(error) = result {
        log::warn!(target: "webview", "could not reach the main webview to watch it: {error}");
    }
}

/// 只在 UI 线程上调用（with_webview 的回调里）
fn register(core: &ICoreWebView2, app: AppHandle, label: String) -> windows_core::Result<()> {
    let mut browser_pid = 0u32;
    // SAFETY: 在 UI 线程上，core 有效
    unsafe {
        let _ = core.BrowserProcessId(&mut browser_pid);
    }
    log::info!(target: "webview", "WebView2 browser process {browser_pid} for `{label}`");
    let handler = ProcessFailedEventHandler::create(Box::new(move |sender, args| {
        if let Some(args) = args {
            on_process_failed(&app, &label, sender, &args, browser_pid);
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
    label: &str,
    sender: Option<ICoreWebView2>,
    args: &ICoreWebView2ProcessFailedEventArgs,
    browser_pid: u32,
) {
    let (kind, detail) = describe(args);
    let failure = classify(kind);
    let context = FailureContext::current(label);
    let reaction = webview_failure::react(label, failure, context);
    log::error!(
        target: "webview",
        "`{label}`: {detail} (interface ready: {}, graphics: {}) -> {reaction:?}",
        context.ready,
        guard::describe_active_mode(),
    );
    let ready = context.ready;
    webview_failure::pause_if_page_lost(app, label, failure, reaction);
    match reaction {
        // 托盘面板的浏览器进程没了：关掉它，下次右键时重建
        WebviewReaction::Ignore => {
            if failure == WebviewFailure::BrowserExited {
                crate::commands::tray_cmd::discard_popup(app, label);
            }
        }
        WebviewReaction::Reload => {
            if let Some(core) = sender {
                // SAFETY: 回调在 UI 线程上，sender 就是出事的那个 WebView
                if let Err(error) = unsafe { core.Reload() } {
                    log::warn!(target: "webview", "reload after renderer failure failed: {error}");
                }
            }
        }
        // 界面出来之前就失败：不会是注销关机，当场处理
        reaction if !ready => replace_process(app, reaction, &detail, browser_pid, ready),
        reaction => {
            let app = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(SESSION_END_GRACE);
                if session_ending() {
                    log::info!(target: "webview", "Windows is ending the session, leaving the app as it is");
                    return;
                }
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    replace_process(&handle, reaction, &detail, browser_pid, ready);
                });
            });
        }
    }
}

fn session_ending() -> bool {
    // SAFETY: 只读一项系统状态
    unsafe { GetSystemMetrics(SM_SHUTTINGDOWN) != 0 }
}

/// 换一个新进程，或者说明原因后退出
fn replace_process(
    app: &AppHandle,
    reaction: WebviewReaction,
    detail: &str,
    browser_pid: u32,
    ready: bool,
) {
    let wait_for = vec![std::process::id(), browser_pid];
    match reaction {
        WebviewReaction::Restart if guard::prepare_restart(detail, wait_for.clone()) => {
            log::warn!(target: "webview", "restarting because the WebView2 browser process is gone");
            app.request_restart();
        }
        WebviewReaction::Recover if guard::prepare_recovery(detail, wait_for) => {
            log::warn!(
                target: "webview",
                "switching to compatibility rendering (hardware acceleration off) and restarting"
            );
            app.request_restart();
        }
        _ => webview_failure::give_up(app, detail, ready),
    }
}
