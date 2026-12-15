//! 主窗口在 setup 钩子里由这里创建，配置里的 `create: false` 让 Tauri 不再自动建它：自动建失败时
//! Tauri 直接 panic，进程没有机会补救。这里建不起来就按 `webview_recovery` 的顺序自救，
//! 都不行才说明原因退出

use std::time::Duration;

use tauri::{App, AppHandle, Manager, WebviewWindow, WebviewWindowBuilder};

use super::guard::{self, FailureKind};
use super::webview_recovery::{self, CreateFailure, RecoveryPlan, RecoveryStep, PROFILE_DIR_NAME};
use super::{failure_message, show_failure_dialog, wait_until, write_failure_report, FailureStage};

pub const LABEL: &str = "main";
/// 失败那次起来的浏览器进程可能还拿着数据目录里的文件，挪目录前最多等这么久
const PROFILE_RELEASE_TIMEOUT: Duration = Duration::from_secs(5);
const PROFILE_RELEASE_POLL: Duration = Duration::from_millis(250);
const MISSING_CONFIG: &str = "the main window is missing from tauri.conf.json";

/// 在 setup 钩子最前面调用，之后 `get_webview_window("main")` 才拿得到窗口。
/// 建不起来且自救无望时弹出说明并结束进程，不会返回
pub fn create(app: &App) {
    // 配置缺失不是 WebView2 故障，重试、重置数据目录都无济于事
    if !app
        .config()
        .app
        .windows
        .iter()
        .any(|window| window.label == LABEL)
    {
        give_up(app, MISSING_CONFIG, &RecoveryPlan::new(false, false));
    }
    let mut plan = RecoveryPlan::new(
        cfg!(windows) && guard::profile_reset_allowed(),
        guard::can_recover(),
    );
    loop {
        let error = match build(app.handle()) {
            Ok(_) => {
                if plan.has_tried_anything() {
                    log::warn!(target: "webview", "main window created after recovering from earlier failures");
                }
                return;
            }
            Err(error) => error,
        };
        let failure = CreateFailure::classify(&error);
        let step = plan.next(failure);
        log::error!(
            target: "webview",
            "could not create the main window ({failure:?}): {error} -> {step:?}",
        );
        match step {
            RecoveryStep::Retry(delay) => std::thread::sleep(delay),
            RecoveryStep::ResetProfile => {
                if reset_profile(app) {
                    plan.note_profile_reset();
                }
            }
            RecoveryStep::RestartInCompatibility => restart_in_compatibility(app, &error),
            RecoveryStep::GiveUp => give_up(app, &error, &plan),
        }
    }
}

/// 首次创建与从托盘恢复共用窗口配置和每个窗口都要安装的原生钩子。
/// 恢复失败时让托盘保留重试机会，启动期的重置与重启策略仅在 create 中执行。
pub fn build(app: &AppHandle) -> Result<WebviewWindow, String> {
    let config = app
        .config()
        .app
        .windows
        .iter()
        .find(|window| window.label == LABEL)
        .ok_or(MISSING_CONFIG)?;
    let window = WebviewWindowBuilder::from_config(app, config)
        .and_then(|builder| builder.build())
        .map_err(|error| error.to_string())?;
    #[cfg(not(target_os = "macos"))]
    let _ = window.set_decorations(false);
    #[cfg(windows)]
    {
        super::webview_watch::install(app, &window);
        pause_rendering_while_minimized(&window);
        let handle = app.clone();
        let win = window.clone();
        if let Err(error) =
            app.run_on_main_thread(move || crate::taskbar_thumbbar::install(&handle, &win))
        {
            log::warn!(target: "thumbbar", "could not install main window toolbar: {error}");
        }
    }
    // 从托盘重建的窗口也要盯住 web 进程，崩溃后才能就地重新加载
    #[cfg(target_os = "linux")]
    super::webkit_watch::install(app, &window);
    Ok(window)
}

/// 窗口最小化时告诉 WebView2 页面不可见，恢复时再设回可见
///
/// WebView2 不会自己察觉窗口最小化：页面仍报告可见，并按没有 vsync 的 300 多帧每秒驱动 rAF、
/// 动画与合成，只放着听歌也要吃掉半个核。设为不可见后 Chromium 暂停这些渲染；计时器节流已在
/// 启动参数里关掉，播放、桌面歌词等后台逻辑照常运行。
#[cfg(windows)]
fn pause_rendering_while_minimized(window: &WebviewWindow) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let visible = Arc::new(AtomicBool::new(true));
    let handle = window.clone();
    window.on_window_event(move |event| {
        if !matches!(event, tauri::WindowEvent::Resized(_)) {
            return;
        }
        let show = !handle.is_minimized().unwrap_or(false);
        if visible.swap(show, Ordering::AcqRel) == show {
            return;
        }
        let result = handle.with_webview(move |webview| {
            // SAFETY: with_webview 的回调在 UI 线程上执行，控制器在窗口存活期间有效
            if let Err(error) = unsafe { webview.controller().SetIsVisible(show) } {
                log::warn!(target: "window", "WebView2 visibility not set to {show}: {error}");
            }
        });
        match result {
            Ok(()) => log::info!(
                target: "window",
                "webview rendering {}",
                if show { "resumed" } else { "paused while minimized" },
            ),
            Err(error) => log::warn!(
                target: "window",
                "could not reach the webview to set visibility {show}: {error}",
            ),
        }
    });
}

/// 把 WebView2 数据目录里的 `EBWebView` 改名挪开。设置、歌单、播放记录与登录信息由后端另存，
/// 不受影响；存在 localStorage 里的少量数据（未完成的下载队列、一起听身份等）留在改名后的旧目录里
fn reset_profile(app: &App) -> bool {
    // Tauri 在 Windows 上把应用本地数据目录交给 WebView2 当数据目录
    let data_dir = match app.path().app_local_data_dir() {
        Ok(dir) => dir,
        Err(error) => {
            log::error!(target: "webview", "cannot locate the WebView2 data folder: {error}");
            return false;
        }
    };
    if std::fs::symlink_metadata(data_dir.join(PROFILE_DIR_NAME)).is_err() {
        log::warn!(
            target: "webview",
            "no WebView2 data folder to reset in {}",
            data_dir.display(),
        );
        return false;
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let backup = webview_recovery::backup_path(&data_dir, &stamp);
    if !guard::begin_profile_reset(&backup) {
        log::error!(
            target: "webview",
            "cannot record the WebView2 data folder reset in the startup guard, leaving the folder alone",
        );
        return false;
    }
    let mut outcome: std::io::Result<bool> = Ok(false);
    wait_until(
        || {
            outcome = webview_recovery::set_aside_profile(&data_dir, &backup);
            outcome.is_ok()
        },
        PROFILE_RELEASE_TIMEOUT,
        PROFILE_RELEASE_POLL,
    );
    match outcome {
        Ok(true) => {
            log::warn!(
                target: "webview",
                "moved the WebView2 data folder aside to {}",
                backup.display(),
            );
            true
        }
        Ok(false) => {
            guard::cancel_profile_reset();
            false
        }
        Err(error) => {
            guard::cancel_profile_reset();
            log::error!(target: "webview", "could not move the WebView2 data folder aside: {error}");
            false
        }
    }
}

/// 存下兼容渲染模式后重启。新进程启动前会等本进程退出，两份浏览器参数不会撞在同一个数据目录上
fn restart_in_compatibility(app: &App, error: &str) {
    if !guard::prepare_recovery(error, vec![std::process::id()]) {
        log::error!(
            target: "webview",
            "cannot save compatibility rendering in the startup guard, not restarting",
        );
        return;
    }
    log::warn!(
        target: "webview",
        "switching to compatibility rendering (hardware acceleration off) and restarting",
    );
    log::logger().flush();
    tauri::process::restart(&app.env());
}

fn give_up(app: &App, error: &str, plan: &RecoveryPlan) -> ! {
    guard::record_failure(FailureKind::WebviewProcessFailed, error);
    let profile_dir = if cfg!(windows) {
        app.path()
            .app_local_data_dir()
            .ok()
            .map(|dir| dir.join(PROFILE_DIR_NAME))
    } else {
        None
    };
    let message = failure_message(
        FailureStage::Startup,
        &webview_recovery::give_up_detail(error, plan, profile_dir.as_deref()),
        &crate::logging::log_dir(),
    );
    log::error!(target: "startup", "{message}");
    eprintln!("{message}");
    log::logger().flush();
    write_failure_report(&message);
    show_failure_dialog(message);
    std::process::exit(1);
}
