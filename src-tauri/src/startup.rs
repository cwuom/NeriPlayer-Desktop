//! 启动兜底：主窗口默认隐藏，等前端挂载完才显示。WebView 建不起来、页面脚本没跑通时，
//! 用户看到的只是「双击没反应」，所以失败要弹出可见的说明，页面卡住也要把窗口显示出来

/// 页面能直接读哪些文件夹里的封面
pub mod asset_scope;
/// 开机自启的登记，与开机拉起时留在托盘
pub mod autostart;
/// 启动守护与兼容渲染模式
pub mod guard;
/// 主窗口的创建与建不起来时的自救
pub mod main_window;
/// 访问违例等原生崩溃的现场记录
pub mod native_crash;
/// Linux 上的兼容渲染：换用 Mesa 的软件实现
#[cfg(target_os = "linux")]
pub mod software_rendering;
/// 系统、显卡与 WebView 版本摘要
pub mod system_info;
/// WebKitGTK web 进程退出时的处理
#[cfg(target_os = "linux")]
pub mod webkit_watch;
/// WebView 子进程失败后与平台无关的处理：限速重新加载、空白窗口再次打开时恢复
pub mod webview_failure;
/// 主窗口 WebView2 建不起来时的自救顺序
pub mod webview_recovery;
/// 没有可用的 WebView2 运行时时帮用户装上
pub mod webview_runtime;
/// WebView2 子进程失败时的处理
#[cfg(windows)]
pub mod webview_watch;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use crate::commands::tray_cmd;

/// 前端通常一秒内就显示窗口；首次启动 WebView2 要建数据目录，慢的机器也远低于这个时间
pub const MAIN_WINDOW_REVEAL_TIMEOUT: Duration = Duration::from_secs(15);
const REVEAL_POLL_INTERVAL: Duration = Duration::from_millis(250);
pub(crate) const WEBVIEW2_DOWNLOAD_URL: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";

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

/// 把渲染方式写进窗口配置的附加浏览器参数。所有窗口都经 `MainBrowserArgs` 读主窗口这一份，
/// 同一个 WebView2 用户数据目录下参数一致，之后再建的窗口才不会因环境参数不同而失败
pub fn apply_graphics_mode(config: &mut tauri::Config, mode: guard::GraphicsMode) {
    for window in &mut config.app.windows {
        window.additional_browser_args =
            guard::compose_browser_args(window.additional_browser_args.as_deref(), mode);
    }
}

/// Linux 的单实例保护靠会话总线。总线地址是插件不认识的写法（沙箱、su 里常见的 `disabled:`）时它会直接
/// panic，应用打不开；这时只靠 [`instance_lock_plugin`]
#[cfg(target_os = "linux")]
pub fn single_instance_supported() -> bool {
    zbus::Address::session().is_ok()
}

#[cfg(not(target_os = "linux"))]
pub fn single_instance_supported() -> bool {
    true
}

/// 另一个实例正在使用同一个数据目录
#[derive(Debug)]
pub struct AlreadyRunning;

/// 会话总线只认得同一条总线上的实例，总线不可用或另开的登录会话要靠数据目录的锁挡住；
/// macOS 上两个实例同时启动时，插件会先后删掉重建同一个套接字，两边都以为自己是唯一的。
/// 注册在单实例插件之后：同一条总线上的已有实例由它唤到前台，轮不到这里退出
pub fn instance_lock_plugin<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("instance-lock")
        .setup(|app, _| {
            // 应用自行重启时先拉起新进程，旧进程随后才退出，要等它放开
            let dir = neri_library::db::user_data_dir();
            let Ok(lock) = await_instance_lock(&dir, Duration::from_secs(5)) else {
                eprintln!("NeriPlayer is already running");
                app.cleanup_before_exit();
                std::process::exit(0);
            };
            // 锁要一直占到进程结束
            std::mem::forget(lock);
            // 建 AppState 时还没拿到锁，读到的收听统计可能缺了上一个实例退出前写下的部分
            let state = app.state::<crate::state::AppState>();
            *state.stats.lock() = neri_library::stats::load();
            Ok(())
        })
        .build()
}

/// 在 `timeout` 内等到锁为止
fn await_instance_lock(
    dir: &Path,
    timeout: Duration,
) -> Result<Option<std::fs::File>, AlreadyRunning> {
    let mut claimed = Err(AlreadyRunning);
    wait_until(
        || {
            claimed = claim_instance_lock(dir);
            claimed.is_ok()
        },
        timeout,
        Duration::from_millis(100),
    );
    claimed
}

/// 占住数据目录，两个实例同时写会互相覆盖歌单和同步数据。锁随返回的文件关闭或进程结束释放；
/// 目录建不了或文件系统不支持加锁时返回 `None`，不因此挡住启动
fn claim_instance_lock(dir: &Path) -> Result<Option<std::fs::File>, AlreadyRunning> {
    let opened = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::File::create(dir.join("instance.lock")));
    let Ok(file) = opened else { return Ok(None) };
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(AlreadyRunning),
        Err(std::fs::TryLockError::Error(_)) => Ok(None),
    }
}

/// 日志插件就绪后记下这次的渲染方式与系统摘要：默认不写日志文件，内存日志会进崩溃报告与诊断报告
pub fn log_launch(plan: &guard::LaunchPlan) {
    log::info!(
        target: "startup",
        "graphics mode {:?} ({:?}), consecutive unfinished starts {}",
        plan.mode,
        plan.origin,
        plan.state.failed_starts,
    );
    if plan.switched_to_compatibility {
        log::warn!(
            target: "startup",
            "previous starts never reached the interface ({:?}); hardware acceleration is off from now on",
            plan.state.last_failure.as_ref().map(|failure| &failure.detail),
        );
    }
    for line in system_info::summary().lines() {
        log::info!(target: "system", "{line}");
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

/// 出错时应用所处的阶段，决定说明的标题
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureStage {
    Startup,
    Running,
}

/// 事件循环收到 Ready 时置位：配置里的窗口和 setup 钩子都在这之前执行
static STARTED: AtomicBool = AtomicBool::new(false);

/// 在 `RunEvent::Ready` 时调用，之后的致命错误不再算作启动失败
pub fn mark_started() {
    STARTED.store(true, Ordering::Release);
}

/// 配置里的窗口与 setup 钩子是否都已跑完
pub fn has_started() -> bool {
    STARTED.load(Ordering::Acquire)
}

/// Linux 启动失败时怎么进兼容渲染；已经在兼容渲染下失败的，再试一次也没有用，不提
fn safe_mode_hint(stage: FailureStage, compatibility_active: bool) -> &'static str {
    if !cfg!(target_os = "linux") || stage != FailureStage::Startup || compatibility_active {
        return "";
    }
    "\n\n显卡驱动不兼容时，可在终端运行 neri-player-desktop --safe-mode，改用兼容渲染模式（关闭硬件加速）。\n\
     If the graphics driver is the problem, run neri-player-desktop --safe-mode in a terminal to use \
     compatibility rendering (hardware acceleration off)."
}

/// 致命错误的说明：中英双语，附错误原文与日志位置，方便用户截图反馈
pub fn failure_message(stage: FailureStage, error: &str, log_dir: &Path) -> String {
    let title = match stage {
        FailureStage::Startup => "NeriPlayer 启动失败\nNeriPlayer failed to start",
        FailureStage::Running => {
            "NeriPlayer 遇到错误，需要关闭\nNeriPlayer ran into an error and has to close"
        }
    };
    let mut message = format!(
        "{title}\n\n{error}\n\n日志与崩溃报告 / Logs and crash reports:\n{}",
        log_dir.display()
    );
    if cfg!(windows) && error.to_ascii_lowercase().contains("webview") {
        message.push_str(&format!(
            "\n\n可尝试修复或重新安装 Microsoft Edge WebView2 Runtime：\n\
             Try repairing or reinstalling the Microsoft Edge WebView2 Runtime:\n{WEBVIEW2_DOWNLOAD_URL}"
        ));
    }
    if cfg!(windows) && stage == FailureStage::Startup {
        message.push_str(
            "\n\n显卡驱动不兼容时，可按住 Shift 键启动 NeriPlayer，改用兼容渲染模式（关闭硬件加速）；\
             也建议从显卡厂商官网更新驱动。\n\
             If the graphics driver is the problem, hold Shift while starting NeriPlayer to use \
             compatibility rendering (hardware acceleration off), and update the driver from the vendor's website.",
        );
    }
    message.push_str(safe_mode_hint(stage, guard::compatibility_active()));
    message.push_str(
        "\n\n问题持续时请到 GitHub Issues 反馈并附上以上信息。\n\
         If it keeps happening, please report it on GitHub Issues with the details above.",
    );
    message
}

/// `Builder::build` 失败（插件初始化失败等）时弹出说明后退出。
/// 不再 panic：窗口程序没有控制台，panic 只会让进程悄悄消失
pub fn exit_on_startup_failure(error: tauri::Error) -> ! {
    let message = failure_message(
        FailureStage::Startup,
        &error.to_string(),
        &crate::logging::log_dir(),
    );
    log::error!(target: "startup", "{message}");
    eprintln!("{message}");
    show_failure_dialog(message);
    std::process::exit(1);
}

/// 不经 panic 结束的启动失败也在崩溃目录留一份现场：默认不写日志文件，
/// 不落盘的话内存里的日志（包括每一步自救）随进程一起没了，反馈问题时什么都拿不出来
pub(crate) fn write_failure_report(detail: &str) {
    let now = chrono::Local::now();
    let logs = crate::logging::try_recent_log_lines(FAILURE_REPORT_LOG_LINES).unwrap_or_default();
    let report = format_failure_report(
        env!("CARGO_PKG_VERSION"),
        &now.format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
        &guard::describe_active_mode(),
        detail,
        // 不在崩溃路径上，可以等后台把系统信息收完
        system_info::summary(),
        &logs,
    );
    let dir = crate::logging::crash_dir();
    let _ = std::fs::create_dir_all(&dir);
    let name = format!("crash-{}-startup.txt", now.format("%Y%m%d-%H%M%S%.3f"));
    let _ = std::fs::write(dir.join(name), report);
    crate::logging::rotate_crash_reports(&dir);
}

const FAILURE_REPORT_LOG_LINES: usize = 120;

fn format_failure_report(
    version: &str,
    time: &str,
    graphics: &str,
    detail: &str,
    system: &str,
    logs: &[String],
) -> String {
    format!(
        "NeriPlayer Desktop startup failure report\n\
         version: {version}\n\
         os: {} {}\n\
         time: {time}\n\
         graphics: {graphics}\n\n\
         failure:\n{detail}\n\n\
         system:\n{system}\n\n\
         recent logs (oldest first):\n{}\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        logs.join("\n"),
    )
}

/// 主线程跑着事件循环，在那里 panic 整个进程都会退出。setup 钩子在 `run()` 里执行、
/// 失败时由 Tauri panic，`build()` 的返回值接不住（主窗口建不起来由 `main_window` 自己处理），
/// 所以在 panic 钩子里补上可见的说明。必须在 `logging::install_panic_hook` 之后安装，
/// 先写崩溃报告再弹窗
pub fn install_fatal_error_dialog() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        if std::thread::current().name() != Some("main") {
            return;
        }
        let stage = if has_started() {
            FailureStage::Running
        } else {
            FailureStage::Startup
        };
        if stage == FailureStage::Startup {
            guard::record_failure(guard::FailureKind::Panic, &info.to_string());
        }
        // 没装 WebView2 时 Tauri 建窗口前已经弹过安装说明，这里的 panic 就是它的后续，不再叠一个
        if stage == FailureStage::Startup && webview_runtime_missing() {
            return;
        }
        show_failure_dialog(failure_message(
            stage,
            &info.to_string(),
            &crate::logging::log_dir(),
        ));
    }));
}

#[cfg(windows)]
fn webview_runtime_missing() -> bool {
    tauri::webview_version().is_err()
}

#[cfg(not(windows))]
fn webview_runtime_missing() -> bool {
    false
}

/// 在单独的线程里弹窗并等它关闭：出错时主线程可能正处在事件循环的窗口回调里，
/// 对话框自带的消息循环跑在主线程上会把消息再派发回出错的窗口
#[cfg(windows)]
fn show_failure_dialog(message: String) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MB_TOPMOST,
    };

    let dialog = std::thread::Builder::new()
        .name("failure-dialog".into())
        .spawn(move || {
            let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
            let (text, caption) = (wide(&message), wide("NeriPlayer"));
            // SAFETY: 两个字符串都以 0 结尾，在调用期间有效；无父窗口
            unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    text.as_ptr(),
                    caption.as_ptr(),
                    MB_OK | MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST,
                );
            }
        });
    if let Ok(dialog) = dialog {
        let _ = dialog.join();
    }
}

/// 启动早期 GTK 还没初始化就先初始化；连不上显示服务器时没法弹窗，说明已经写到标准错误
#[cfg(target_os = "linux")]
fn show_failure_dialog(message: String) {
    use gtk::prelude::*;

    let on_gtk_thread =
        gtk::is_initialized_main_thread() || (!gtk::is_initialized() && gtk::init().is_ok());
    if !on_gtk_thread {
        return;
    }
    let dialog = gtk::MessageDialog::new(
        None::<&gtk::Window>,
        gtk::DialogFlags::MODAL,
        gtk::MessageType::Error,
        gtk::ButtonsType::Close,
        &message,
    );
    dialog.set_title("NeriPlayer");
    dialog.set_keep_above(true);
    dialog.run();
    dialog.close();
}

/// 由系统的通知服务显示，不依赖本进程的窗口和事件循环，启动到哪一步出错都能弹
#[cfg(target_os = "macos")]
fn show_failure_dialog(message: String) {
    use objc2_core_foundation::{kCFUserNotificationStopAlertLevel, CFString, CFUserNotification};

    let (title, message) = (
        CFString::from_static_str("NeriPlayer"),
        CFString::from_str(&message),
    );
    // SAFETY: 字符串在调用期间有效；不关心用户按了哪个按钮，结果指针允许为空；没有超时，等用户关掉
    let status = unsafe {
        CFUserNotification::display_alert(
            0.0,
            kCFUserNotificationStopAlertLevel,
            None,
            None,
            None,
            Some(&title),
            Some(&message),
            None,
            None,
            None,
            std::ptr::null_mut(),
        )
    };
    if status != 0 {
        log::warn!(target: "startup", "the failure dialog could not be shown: {status}");
    }
}

#[cfg(test)]
mod tests {
    use super::{failure_message, safe_mode_hint, wait_until, FailureStage};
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

    /// 会话总线地址写成 `disabled:` 时单实例插件会 panic，不能用它；数据目录仍只许一个实例使用
    #[test]
    fn only_one_instance_can_claim_the_data_directory() {
        use super::{await_instance_lock, claim_instance_lock};
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("NeriPlayer");
        let first = claim_instance_lock(&dir).unwrap();
        assert!(first.is_some());
        assert!(await_instance_lock(&dir, Duration::ZERO).is_err());
        // 自行重启：旧进程稍后才退出，新进程等到它放开为止
        let leaving = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(first);
        });
        let second = await_instance_lock(&dir, Duration::from_secs(10)).unwrap();
        leaving.join().unwrap();
        assert!(second.is_some());

        std::fs::write(root.path().join("file"), b"").unwrap();
        assert!(claim_instance_lock(&root.path().join("file"))
            .unwrap()
            .is_none());
        #[cfg(target_os = "linux")]
        assert!("disabled:".parse::<zbus::Address>().is_err());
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
        let message = failure_message(
            FailureStage::Startup,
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
    fn failures_after_startup_are_not_called_startup_failures() {
        let message = failure_message(
            FailureStage::Running,
            "panicked at src/main.rs:1:1:\nindex out of bounds",
            Path::new("/tmp/logs"),
        );
        assert!(message.starts_with("NeriPlayer 遇到错误，需要关闭\nNeriPlayer ran into an error"));
        assert!(!message.contains("启动失败"));
        assert!(message.contains("index out of bounds"));
    }

    /// 启动失败的说明要告诉用户怎么进兼容渲染模式；运行中出错、macOS 与已在兼容渲染时不提。
    /// 渲染方式是进程全局的，其它测试会改它，所以 Linux 的提示单独测
    #[test]
    fn startup_failures_mention_compatibility_rendering() {
        let startup = failure_message(FailureStage::Startup, "boom", Path::new("/tmp/logs"));
        assert_eq!(startup.contains("Shift"), cfg!(windows));
        let hint = safe_mode_hint(FailureStage::Startup, false);
        assert_eq!(hint.contains("--safe-mode"), cfg!(target_os = "linux"));
        assert!(safe_mode_hint(FailureStage::Startup, true).is_empty());
        let running = failure_message(FailureStage::Running, "boom", Path::new("/tmp/logs"));
        assert!(!running.contains("Shift"));
        assert!(!running.contains("--safe-mode"));
    }

    /// 兼容渲染的开关要写进每个配置窗口，其余窗口经 MainBrowserArgs 读到同一份
    #[test]
    fn graphics_mode_is_written_into_every_configured_window() {
        let mut config: tauri::Config = serde_json::from_value(serde_json::json!({
            "identifier": "moe.ouom.neriplayer.test",
            "app": { "windows": [
                { "label": "main", "additionalBrowserArgs": "--disable-pinch" },
                { "label": "other" }
            ] }
        }))
        .expect("config");
        super::apply_graphics_mode(&mut config, super::guard::GraphicsMode::Auto);
        assert_eq!(
            config.app.windows[0].additional_browser_args.as_deref(),
            Some("--disable-pinch")
        );
        assert_eq!(config.app.windows[1].additional_browser_args, None);

        super::apply_graphics_mode(&mut config, super::guard::GraphicsMode::Compatibility);
        assert_eq!(
            config.app.windows[0].additional_browser_args.as_deref(),
            Some("--disable-pinch --disable-gpu --disable-gpu-compositing")
        );
        assert_eq!(
            config.app.windows[1].additional_browser_args.as_deref(),
            Some("--disable-gpu --disable-gpu-compositing")
        );
    }

    #[test]
    fn startup_failure_reports_carry_the_failure_system_and_logs() {
        let report = super::format_failure_report(
            "1.2.3",
            "2026-12-05 10:00:00.000",
            "Auto (Default)",
            "failed to create webview: HRESULT(0x8000FFFF)",
            "os: Windows 11",
            &["1 [webview] [ERROR] could not create the main window".into()],
        );
        assert!(report.starts_with("NeriPlayer Desktop startup failure report"));
        assert!(report.contains("version: 1.2.3"));
        assert!(report.contains("graphics: Auto (Default)"));
        assert!(report.contains("HRESULT(0x8000FFFF)"));
        assert!(report.contains("os: Windows 11"));
        assert!(report.contains("could not create the main window"));
    }

    /// Tauri 在 run() 里建配置窗口失败时 panic 的原文：弹窗要指向 WebView2
    #[test]
    fn webview_failures_point_to_the_webview2_runtime() {
        let message = failure_message(
            FailureStage::Startup,
            "panicked at tauri-2.12.1/src/app.rs:1443:11:\nFailed to setup app: runtime error: \
             failed to create webview: WebView2 error: WindowsError(0x8007139F)",
            Path::new("/tmp/logs"),
        );
        assert!(message.contains("Failed to setup app"));
        // 其他平台的错误里也常有 webview 字样，但装 WebView2 帮不上忙
        assert_eq!(message.contains("WebView2 Runtime"), cfg!(windows));
        assert_eq!(
            message.contains("https://go.microsoft.com/fwlink/p/?LinkId=2124703"),
            cfg!(windows)
        );
    }
}
