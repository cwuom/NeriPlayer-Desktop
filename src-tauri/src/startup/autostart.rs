//! 开机自启：登记交给系统，Windows 写当前用户的 Run 注册表，macOS 放 LaunchAgent，Linux 放 XDG autostart。
//! 开没开以系统里的登记为准，不存进设置：用户可能在任务管理器或登录项里把它关掉，配置同步到别的电脑
//! 也不该替那台电脑开机自启。系统拉起时带上 [`LAUNCH_ARG`]，据此决定这次启动要不要弹出主窗口

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use auto_launch::{
    AutoLaunch, AutoLaunchBuilder, LinuxLaunchMode, MacOSLaunchMode, WindowsEnableMode,
};
use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::commands::tray_cmd;
use neri_common::error::{AppError, AppResult};

/// 系统登录时拉起应用带的参数
pub const LAUNCH_ARG: &str = "--autostart";

/// 应用自己重启（安装更新、切换渲染方式、WebView 自救）会原样带上启动参数，重启前主窗口开着时
/// 留下这个标记，新进程照常显示窗口，不再藏回托盘
const RESTART_MARKER_FILE: &str = "restart-shows-window";
/// 重启没成功时标记会留下来，过了这段时间就不再算数，不影响之后真正的开机拉起
const RESTART_MARKER_TTL: Duration = Duration::from_secs(120);

/// 这次是开机拉起、要留在托盘：setup 里定下
static START_IN_TRAY: AtomicBool = AtomicBool::new(false);
/// 启动过程中用户又打开了一次应用（主窗口还没建好时这次激活无处可去），这次就不再留在托盘
static WINDOW_REQUESTED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutostartStatus {
    pub supported: bool,
    pub enabled: bool,
}

/// 命令行里有没有开机自启的参数（第一个参数是程序路径，不会与之相同）
pub fn launched_at_login<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    args.into_iter()
        .any(|arg| arg.as_ref() == OsStr::new(LAUNCH_ARG))
}

/// main() 一开始调用：带着开机自启的参数，且不是应用开着窗口时自己重启的
pub fn launched_at_login_now() -> bool {
    let restarted_with_window = take_restart_marker();
    launched_at_login(std::env::args_os()) && !restarted_with_window
}

/// 只有系统登录时拉起、用户选了留在托盘、托盘也建起来了、启动途中也没人要看窗口，才不弹出主窗口：
/// 手动打开的总要看到窗口；没有托盘时窗口一藏就找不回来了
pub fn should_start_in_tray(
    launched_at_login: bool,
    to_tray: bool,
    tray_available: bool,
    window_requested: bool,
) -> bool {
    launched_at_login && to_tray && tray_available && !window_requested
}

/// 单实例回调里，非开机拉起的再次打开：记下用户要看窗口
pub fn request_window() {
    WINDOW_REQUESTED.store(true, Ordering::Release);
}

/// setup 里在主窗口和托盘建好之后定下这次启动要不要留在托盘；设置读不出来时照常显示窗口
pub fn decide_start_in_tray(app: &AppHandle, launched_at_login: bool) -> bool {
    let to_tray = launched_at_login
        && crate::settings::store::load_settings(app)
            .map(|loaded| loaded.settings.autostart_to_tray)
            .unwrap_or(false);
    let in_tray = should_start_in_tray(
        launched_at_login,
        to_tray,
        tray_cmd::is_available(),
        WINDOW_REQUESTED.load(Ordering::Acquire),
    );
    if launched_at_login {
        log::info!(target: "startup", "launched at login (stay in tray: {in_tray})");
    }
    START_IN_TRAY.store(in_tray, Ordering::Release);
    in_tray
}

/// 前端每次挂载完都问：开机拉起留在托盘、主窗口此刻也没在显示，就继续留在托盘。
/// 不能只问一次：渲染进程出错时页面会自动重新加载，那时也不该把窗口弹出来
pub fn stays_in_tray(window_visible: bool) -> bool {
    START_IN_TRAY.load(Ordering::Acquire) && !window_visible
}

/// 应用自己重启前调用（RunEvent::ExitRequested 带重启退出码）
pub fn before_restart(app: &AppHandle) {
    let visible = app
        .get_webview_window("main")
        .and_then(|window| window.is_visible().ok())
        .unwrap_or(false);
    if !visible {
        return;
    }
    if let Some(path) = restart_marker_path() {
        if let Err(error) = std::fs::write(&path, unix_millis().to_string()) {
            log::warn!(target: "startup", "could not leave the restart marker: {error}");
        }
    }
}

fn take_restart_marker() -> bool {
    let Some(path) = restart_marker_path() else {
        return false;
    };
    let Ok(content) = std::fs::read_to_string(&path) else {
        return false;
    };
    let _ = std::fs::remove_file(&path);
    restart_marker_fresh(&content, unix_millis())
}

fn restart_marker_fresh(content: &str, now_ms: u64) -> bool {
    let ttl = u64::try_from(RESTART_MARKER_TTL.as_millis()).unwrap_or(u64::MAX);
    content
        .trim()
        .parse::<u64>()
        .is_ok_and(|written| now_ms.saturating_sub(written) <= ttl)
}

fn restart_marker_path() -> Option<PathBuf> {
    crate::logging::app_config_dir().map(|dir| dir.join(RESTART_MARKER_FILE))
}

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

pub fn status(app: &AppHandle) -> AppResult<AutostartStatus> {
    if !supported() {
        return Ok(AutostartStatus {
            supported: false,
            enabled: false,
        });
    }
    let registered = launcher(app)?
        .is_enabled()
        .map_err(|error| AppError::Other(format!("could not read the autostart entry: {error}")))?;
    Ok(AutostartStatus {
        supported: true,
        enabled: registered && !launchd::disabled(&entry_name(app)),
    })
}

/// 开关后重新读一遍系统里的登记，界面显示的是实际结果
pub fn set_enabled(app: &AppHandle, enabled: bool) -> AppResult<AutostartStatus> {
    if !supported() {
        return Err(AppError::Other(
            "autostart is not available in this package".into(),
        ));
    }
    let launcher = launcher(app)?;
    let result = if enabled {
        launcher.enable()
    } else {
        launcher.disable()
    };
    result.map_err(|error| {
        AppError::Other(format!(
            "could not {} autostart: {error}",
            if enabled { "enable" } else { "disable" }
        ))
    })?;
    // 在系统设置里关掉过的登录项，launchd 还记着禁用；用户在这里重新打开就一并解除
    if enabled {
        launchd::enable(&entry_name(app));
    }
    log::info!(target: "startup", "autostart {}", if enabled { "enabled" } else { "disabled" });
    status(app)
}

/// Flatpak 里写到的是沙箱内的 ~/.config/autostart，系统不会去读，要走 Background 门户，暂不提供
fn supported() -> bool {
    !cfg!(target_os = "linux") || !std::path::Path::new("/.flatpak-info").exists()
}

/// Windows 的卸载程序按产品名删除 Run 项；macOS 的 LaunchAgent 习惯以包标识作 Label 与文件名
fn entry_name(app: &AppHandle) -> String {
    if cfg!(target_os = "macos") {
        app.config().identifier.clone()
    } else {
        app.package_info().name.clone()
    }
}

fn launcher(app: &AppHandle) -> AppResult<AutoLaunch> {
    let identifier = app.config().identifier.clone();
    let mut builder = AutoLaunchBuilder::new();
    builder
        .set_app_name(&entry_name(app))
        .set_app_path(&executable_path(app)?)
        .set_args(&[LAUNCH_ARG])
        // 应用按当前用户安装，卸载也只清 HKCU；默认的 Dynamic 在以管理员身份运行时会写进 HKLM，替所有用户自启
        .set_windows_enable_mode(WindowsEnableMode::CurrentUser)
        // 登录项（AppleScript）带不了启动参数，还要申请控制「系统事件」的权限
        .set_macos_launch_mode(MacOSLaunchMode::LaunchAgent)
        // 系统设置的登录项里显示成应用本身，而不是包里的可执行文件
        .set_bundle_identifiers(&[identifier.as_str()])
        .set_linux_launch_mode(LinuxLaunchMode::XdgAutostart);
    builder
        .build()
        .map_err(|error| AppError::Other(format!("could not prepare the autostart entry: {error}")))
}

fn executable_path(app: &AppHandle) -> AppResult<String> {
    // AppImage 每次运行都挂到新的临时目录，要登记 AppImage 文件本身
    #[cfg(target_os = "linux")]
    if let Some(appimage) = app.env().appimage {
        return path_string(appimage);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = app;
    let exe = std::env::current_exe()?;
    // macOS 上可能经由符号链接启动，登记真实位置
    let exe = if cfg!(target_os = "macos") {
        exe.canonicalize()?
    } else {
        exe
    };
    path_string(exe.into_os_string())
}

/// 路径里有无法表示的字符时宁可报错，也不登记一个打不开的路径
fn path_string(path: std::ffi::OsString) -> AppResult<String> {
    path.into_string().map_err(|path| {
        AppError::Other(format!(
            "the executable path cannot be registered for autostart: {}",
            std::path::Path::new(&path).display()
        ))
    })
}

/// macOS 系统设置「登录项」里关掉「允许在后台」后，plist 还在，但 launchd 把这个 Label 记为禁用，
/// 登录时不会拉起；只看 plist 在不在会把它当成已开启
mod launchd {
    #[cfg(target_os = "macos")]
    fn domain() -> String {
        // SAFETY: getuid 没有前置条件，总能成功
        format!("gui/{}", unsafe { libc::getuid() })
    }

    #[cfg(target_os = "macos")]
    pub fn disabled(label: &str) -> bool {
        match std::process::Command::new("/bin/launchctl")
            .args(["print-disabled", &domain()])
            .output()
        {
            Ok(output) => lists_disabled(&String::from_utf8_lossy(&output.stdout), label),
            Err(error) => {
                log::warn!(target: "startup", "could not ask launchd whether autostart is disabled: {error}");
                false
            }
        }
    }

    #[cfg(target_os = "macos")]
    pub fn enable(label: &str) {
        if !disabled(label) {
            return;
        }
        let target = format!("{}/{label}", domain());
        match std::process::Command::new("/bin/launchctl")
            .args(["enable", &target])
            .status()
        {
            Ok(status) if status.success() => {}
            Ok(status) => {
                log::warn!(target: "startup", "launchctl enable {target} exited with {status}")
            }
            Err(error) => log::warn!(target: "startup", "could not run launchctl enable: {error}"),
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub fn disabled(_label: &str) -> bool {
        false
    }

    #[cfg(not(target_os = "macos"))]
    pub fn enable(_label: &str) {}

    /// `launchctl print-disabled` 每行形如 `"label" => disabled`（旧系统是 `=> true`）
    #[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
    pub fn lists_disabled(output: &str, label: &str) -> bool {
        let quoted = format!("\"{label}\"");
        output.lines().any(|line| {
            let mut parts = line.trim().splitn(2, "=>");
            parts.next().map(str::trim) == Some(quoted.as_str())
                && matches!(parts.next().map(str::trim), Some("disabled" | "true"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_argument_is_recognised_anywhere_on_the_command_line() {
        assert!(launched_at_login(["neri-player-desktop", "--autostart"]));
        assert!(launched_at_login([
            "neri-player-desktop",
            "--safe-mode",
            "--autostart"
        ]));
        assert!(!launched_at_login(["neri-player-desktop"]));
        assert!(!launched_at_login(["neri-player-desktop", "--autostart=1"]));
        assert!(!launched_at_login(["neri-player-desktop", "--AUTOSTART"]));
        assert!(!launched_at_login(Vec::<String>::new()));
    }

    #[test]
    fn only_a_login_launch_with_the_option_and_a_tray_stays_hidden() {
        assert!(should_start_in_tray(true, true, true, false));
        // 手动打开总要看到窗口
        assert!(!should_start_in_tray(false, true, true, false));
        assert!(!should_start_in_tray(true, false, true, false));
        // 没有托盘时藏起来就找不回来了
        assert!(!should_start_in_tray(true, true, false, false));
        // 启动途中用户又打开了一次应用
        assert!(!should_start_in_tray(true, true, true, true));
    }

    #[test]
    fn staying_in_the_tray_lasts_until_the_window_is_shown() {
        START_IN_TRAY.store(true, Ordering::Release);
        assert!(stays_in_tray(false));
        // 页面重新加载时窗口仍藏着，继续留在托盘
        assert!(stays_in_tray(false));
        assert!(!stays_in_tray(true));
        START_IN_TRAY.store(false, Ordering::Release);
        assert!(!stays_in_tray(false));
    }

    #[test]
    fn restart_markers_only_count_while_fresh() {
        let now: u64 = 1_800_000_000_000;
        assert!(restart_marker_fresh(&now.to_string(), now));
        assert!(restart_marker_fresh(&format!("{}\n", now - 60_000), now));
        assert!(!restart_marker_fresh(&(now - 121_000).to_string(), now));
        assert!(!restart_marker_fresh("", now));
        assert!(!restart_marker_fresh("not a time", now));
        // 时钟往回拨时仍算新标记
        assert!(restart_marker_fresh(&(now + 5_000).to_string(), now));
    }

    #[test]
    fn launchd_disabled_labels_are_read_from_print_disabled() {
        let output = "\tdisabled services = {\n\
                      \t\t\"com.example.other\" => disabled\n\
                      \t\t\"moe.ouom.neriplayer.desktop\" => disabled\n\
                      \t\t\"com.apple.weather.menu\" => enabled\n\
                      \t}\n";
        assert!(launchd::lists_disabled(
            output,
            "moe.ouom.neriplayer.desktop"
        ));
        assert!(!launchd::lists_disabled(output, "com.apple.weather.menu"));
        assert!(!launchd::lists_disabled(output, "moe.ouom.neriplayer"));
        assert!(launchd::lists_disabled(
            "\"moe.ouom.neriplayer.desktop\" => true",
            "moe.ouom.neriplayer.desktop"
        ));
        assert!(!launchd::lists_disabled("", "moe.ouom.neriplayer.desktop"));
    }

    #[test]
    fn status_is_serialized_for_the_settings_page() {
        let status = AutostartStatus {
            supported: true,
            enabled: false,
        };
        assert_eq!(
            serde_json::to_value(status).unwrap(),
            serde_json::json!({ "supported": true, "enabled": false })
        );
    }
}
