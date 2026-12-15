//! 盯住 WebView2 的子进程。GPU 进程起不来时 Chromium 会让浏览器进程退出，窗口里什么都
//! 不会画出来；以前要等用户放弃，现在当场切到兼容渲染模式重启，或者说明原因后退出。
//! 怎么处理由 `webview_failure` 决定，这里只订阅事件、在出事的 WebView 上执行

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

use super::guard::{self, WebviewFailure, WebviewReaction};
use super::webview_failure::{self, FailureContext};

/// 主窗口与桌面歌词等辅助窗口都装上；只有主窗口的失败会切兼容渲染或退出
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
                webview_failure::give_up(app, &detail, ready);
            }
        }
        WebviewReaction::GiveUp => webview_failure::give_up(app, &detail, ready),
    }
}
