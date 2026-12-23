//! 盯住 Linux 上 WebKitGTK 的 web 进程。web 进程崩溃后窗口只剩一片空白，主进程、播放和托盘都还在，
//! 以前只能结束进程重开（#131：AppImage 自带的 WebKitGTK 2.50.4 在 JSC 垃圾回收里段错误）。
//! 现在与 Windows 用同一套规则：就地重新加载页面，余量用完就等用户再打开窗口时重新加载

use tauri::{AppHandle, WebviewWindow};
use webkit2gtk::{WebProcessTerminationReason, WebView, WebViewExt};

use super::guard::{self, WebviewFailure, WebviewReaction};
use super::webview_failure::{self, FailureContext};

/// 主窗口与桌面歌词窗口都装上；只有主窗口的失败会让应用退出
pub fn install(app: &AppHandle, window: &WebviewWindow) {
    let handle = app.clone();
    let label = window.label().to_string();
    let result = window.with_webview(move |webview| {
        // 信号在 GTK 主线程上发出，处理器随 WebView 一起释放
        webview
            .inner()
            .connect_web_process_terminated(move |view, reason| {
                on_terminated(&handle, &label, view, reason);
            });
    });
    if let Err(error) = result {
        log::warn!(
            target: "webview",
            "could not watch the WebKitGTK web process of `{}`: {error}",
            window.label(),
        );
    }
}

/// web 进程退出的原因归到与 WebView2 相同的几类；应用自己结束的不算失败
fn classify(reason: WebProcessTerminationReason) -> Option<WebviewFailure> {
    match reason {
        WebProcessTerminationReason::Crashed | WebProcessTerminationReason::ExceededMemoryLimit => {
            Some(WebviewFailure::RendererExited)
        }
        WebProcessTerminationReason::TerminatedByApi => None,
        _ => Some(WebviewFailure::Other),
    }
}

fn on_terminated(
    app: &AppHandle,
    label: &str,
    view: &WebView,
    reason: WebProcessTerminationReason,
) {
    let Some(failure) = classify(reason) else {
        log::info!(target: "webview", "WebKitGTK web process of `{label}` was terminated on request");
        return;
    };
    let context = FailureContext::current(label);
    let reaction = webview_failure::react(label, failure, context);
    let detail = format!("WebKitGTK web process terminated: {reason:?}");
    log::error!(
        target: "webview",
        "`{label}`: {detail} (interface ready: {}, graphics: {}) -> {reaction:?}",
        context.ready,
        guard::describe_active_mode(),
    );
    webview_failure::pause_if_page_lost(app, label, failure, reaction);
    match reaction {
        WebviewReaction::Ignore => {}
        // 重新加载会拉起新的 web 进程，页面从保存的状态恢复
        WebviewReaction::Reload => view.reload(),
        // WebKitGTK 没有单独的浏览器进程，不会走到这里
        WebviewReaction::Restart => {}
        WebviewReaction::Recover => {
            if guard::prepare_recovery(&detail, vec![std::process::id()]) {
                log::warn!(target: "webview", "switching to software rendering and restarting");
                app.request_restart();
            } else {
                webview_failure::give_up(app, &detail, context.ready);
            }
        }
        WebviewReaction::GiveUp => webview_failure::give_up(app, &detail, context.ready),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crashes_and_memory_kills_count_as_renderer_exits() {
        assert_eq!(
            classify(WebProcessTerminationReason::Crashed),
            Some(WebviewFailure::RendererExited)
        );
        assert_eq!(
            classify(WebProcessTerminationReason::ExceededMemoryLimit),
            Some(WebviewFailure::RendererExited)
        );
    }

    #[test]
    fn terminations_requested_by_the_app_are_not_failures() {
        assert_eq!(classify(WebProcessTerminationReason::TerminatedByApi), None);
    }
}
