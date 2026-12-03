//! 启动兜底：主窗口默认隐藏，等前端挂载完才显示。WebView 建不起来、页面脚本没跑通时，
//! 用户看到的只是「双击没反应」，所以失败要弹出可见的说明，页面卡住也要把窗口显示出来

use std::path::Path;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use crate::commands::tray_cmd;

/// 前端通常一秒内就显示窗口；首次启动 WebView2 要建数据目录，慢的机器也远低于这个时间
pub const MAIN_WINDOW_REVEAL_TIMEOUT: Duration = Duration::from_secs(15);
const REVEAL_POLL_INTERVAL: Duration = Duration::from_millis(250);
const WEBVIEW2_DOWNLOAD_URL: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";

/// 在 `timeout` 内轮询 `condition`，成立就返回 true
pub fn wait_until(mut condition: impl FnMut() -> bool, timeout: Duration, poll: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        std::thread::sleep(poll.min(deadline - now));
    }
}

/// 前端超时仍没显示主窗口时由后端显示：页面出错时至少能看到窗口，二次启动也不必靠托盘找回
pub fn reveal_main_window_when_stuck(app: &AppHandle) {
    let handle = app.clone();
    let spawned = std::thread::Builder::new()
        .name("main-window-reveal".into())
        .spawn(move || {
            let Some(window) = handle.get_webview_window("main") else {
                return;
            };
            // 读不到可见状态时按已显示处理，不去打扰
            let shown = wait_until(
                || window.is_visible().unwrap_or(true),
                MAIN_WINDOW_REVEAL_TIMEOUT,
                REVEAL_POLL_INTERVAL,
            );
            if shown {
                return;
            }
            log::warn!(
                target: "window",
                "main window still hidden {}s after startup, showing it without waiting for the page",
                MAIN_WINDOW_REVEAL_TIMEOUT.as_secs(),
            );
            tray_cmd::show_main_window(&handle);
        });
    if let Err(error) = spawned {
        log::warn!(target: "window", "could not start the main window reveal timer: {error}");
    }
}

/// 启动失败时的说明：中英双语，附错误原文与日志位置，方便用户截图反馈
pub fn startup_failure_message(error: &str, log_dir: &Path) -> String {
    let mut message = format!(
        "NeriPlayer 启动失败\nNeriPlayer failed to start\n\n{error}\n\n\
         日志与崩溃报告 / Logs and crash reports:\n{}",
        log_dir.display()
    );
    if error.to_ascii_lowercase().contains("webview") {
        message.push_str(&format!(
            "\n\n可尝试修复或重新安装 Microsoft Edge WebView2 Runtime：\n\
             Try repairing or reinstalling the Microsoft Edge WebView2 Runtime:\n{WEBVIEW2_DOWNLOAD_URL}"
        ));
    }
    message.push_str(
        "\n\n问题持续时请到 GitHub Issues 反馈并附上以上信息。\n\
         If it keeps happening, please report it on GitHub Issues with the details above.",
    );
    message
}

/// 构建 Tauri 应用失败（WebView 建不起来、数据目录不可写等）时弹出说明后退出，
/// 不再 panic：窗口程序没有控制台，panic 只会让进程悄悄消失
pub fn exit_on_startup_failure(error: tauri::Error) -> ! {
    let message = startup_failure_message(&error.to_string(), &crate::logging::log_dir());
    log::error!(target: "startup", "{message}");
    eprintln!("{message}");
    show_failure_dialog(&message);
    std::process::exit(1);
}

#[cfg(windows)]
fn show_failure_dialog(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND,
    };

    // 没装 WebView2 时 Tauri 已经弹过安装说明，不再叠一个
    if tauri::webview_version().is_err() {
        return;
    }
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (text, caption) = (wide(message), wide("NeriPlayer"));
    // SAFETY: 两个字符串都以 0 结尾，在调用期间有效；无父窗口
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        );
    }
}

#[cfg(not(windows))]
fn show_failure_dialog(_message: &str) {}

#[cfg(test)]
mod tests {
    use super::{startup_failure_message, wait_until};
    use std::path::Path;
    use std::time::{Duration, Instant};

    #[test]
    fn wait_until_returns_as_soon_as_the_window_shows() {
        let mut polls = 0;
        let started = Instant::now();
        let shown = wait_until(
            || {
                polls += 1;
                polls == 3
            },
            Duration::from_secs(5),
            Duration::from_millis(1),
        );
        assert!(shown);
        assert_eq!(polls, 3);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn wait_until_gives_up_after_the_timeout() {
        let started = Instant::now();
        let shown = wait_until(
            || false,
            Duration::from_millis(30),
            Duration::from_millis(5),
        );
        assert!(!shown);
        assert!(started.elapsed() >= Duration::from_millis(30));
    }

    #[test]
    fn wait_until_checks_once_even_without_time_left() {
        assert!(wait_until(
            || true,
            Duration::ZERO,
            Duration::from_millis(5)
        ));
    }

    #[test]
    fn failure_message_carries_the_error_and_log_location() {
        let message = startup_failure_message(
            "failed to create the data directory",
            Path::new("C:\\Users\\张三\\AppData\\Roaming\\NeriPlayer\\logs"),
        );
        assert!(message.starts_with("NeriPlayer 启动失败\nNeriPlayer failed to start"));
        assert!(message.contains("failed to create the data directory"));
        assert!(message.contains("C:\\Users\\张三\\AppData\\Roaming\\NeriPlayer\\logs"));
        assert!(message.contains("GitHub Issues"));
        assert!(!message.contains("WebView2 Runtime"));
    }

    #[test]
    fn webview_failures_point_to_the_webview2_runtime() {
        let message = startup_failure_message(
            "runtime error: failed to create webview: WebView2 error: WindowsError(0x8007139F)",
            Path::new("/tmp/logs"),
        );
        assert!(message.contains("WebView2 Runtime"));
        assert!(message.contains("https://go.microsoft.com/fwlink/p/?LinkId=2124703"));
    }
}
