//! 启动守护：记住每次启动有没有走到「界面就绪」，接连失败时改用兼容渲染模式。
//!
//! Windows 上界面跑在 WebView2 里。部分显卡驱动（旧版、精简系统上装不全的驱动，反馈里多是 AMD）
//! 会让 Chromium 的 GPU 进程起不来，浏览器进程随之退出；主窗口要等界面挂载完才显示，用户看到的就是
//! 双击没反应。这类机器关掉硬件加速、改用软件渲染就能正常用，所以：
//! - 界面出来前 WebView2 报告浏览器进程退出、GPU 进程反复崩溃时，切到兼容渲染模式并重启；
//! - 界面出来以后浏览器进程才没的，所有窗口都不会再有反应，按原来的渲染方式重启；
//! - 进程直接崩溃或被结束、来不及处理时，下次启动看到接连没走到就绪，也切过去；
//! - 切换后提示用户，用户随时可以在设置里改回自动。
//!
//! Linux 上 WebKitGTK 的 web 进程也会因显卡驱动起不来，走同一套规则，具体怎么换成软件渲染见
//! `software_rendering`。macOS 的 WebView 没有这类开关
//!
//! 状态写在配置目录的 startup-guard.json，只属于这台机器，不进设置快照，也不参与同步

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// 这个平台能不能切换渲染方式
const COMPATIBILITY_SUPPORTED: bool = cfg!(any(windows, target_os = "linux"));
const GUARD_FILE_NAME: &str = "startup-guard.json";
/// 接连这么多次启动都没走到界面就绪，就改用兼容渲染模式
pub const AUTO_COMPAT_THRESHOLD: u32 = 2;
/// 启动前等待上一个进程（自动恢复时的旧进程与它的 WebView2 浏览器进程）退出的上限
pub const PREVIOUS_EXIT_TIMEOUT_MS: u32 = 10_000;
/// 关闭 GPU 后 Chromium 全部改走软件渲染；两项都要写，只关前者时合成仍可能走 GPU
pub const COMPATIBILITY_BROWSER_ARGS: [&str; 2] = ["--disable-gpu", "--disable-gpu-compositing"];
/// 界面就绪后渲染进程退出时，`RUNTIME_RELOAD_WINDOW` 内最多自动重新加载几次：页面本身有问题时
/// 不会无限重载，长时间开着的播放器隔很久崩一次也总能恢复，不会用完一辈子的次数后留下空白窗口
const MAX_RUNTIME_RELOADS: usize = 3;
const RUNTIME_RELOAD_WINDOW: Duration = Duration::from_secs(10 * 60);
/// 界面就绪后用了这么久才出的事，才算与启动无关
const SETTLED_AFTER: Duration = Duration::from_secs(60);

/// WebView 的渲染方式
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GraphicsMode {
    /// 交给 Chromium 按显卡与驱动决定，驱动在它的黑名单上时会自己退回软件渲染
    #[default]
    Auto,
    /// 关闭硬件加速：慢一些，但不碰显卡驱动
    Compatibility,
}

/// 本次启动所用渲染方式的来源
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModeOrigin {
    Default,
    /// 用户在设置里选的
    User,
    /// 启动失败后自动切换
    Recovery,
    /// 按住 Shift 启动
    ShiftKey,
    /// 命令行参数 `--safe-mode`、`--disable-gpu`、`--graphics=`，只对这一次生效
    CommandLine,
    /// 环境变量 `NERI_GRAPHICS_MODE`，只对这一次生效
    Environment,
}

impl ModeOrigin {
    /// 用户为这一次启动明确指定的模式，自动恢复不能改掉它
    fn is_launch_override(self) -> bool {
        matches!(self, Self::CommandLine | Self::Environment)
    }
}

/// 界面就绪后要告诉用户的事
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoticeReason {
    Recovery,
    ShiftKey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FailureKind {
    /// 进程没走到界面就绪就没了：崩溃、卡住后被结束，或者断电
    UnfinishedStart,
    Panic,
    NativeCrash,
    /// WebView2 子进程失败，或主窗口的 WebView2 建不起来（区别看 detail）。
    /// 不为后者另加种类：旧版本读到不认识的值会把整个文件当坏文件丢掉
    WebviewProcessFailed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartFailure {
    pub kind: FailureKind,
    pub detail: String,
    pub at_ms: i64,
    pub version: String,
    pub graphics_mode: GraphicsMode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingStart {
    pub pid: u32,
    pub version: String,
    pub graphics_mode: GraphicsMode,
    pub started_at_ms: i64,
}

/// startup-guard.json 的内容；字段缺失或文件损坏都按默认值处理
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GuardState {
    pub graphics_mode: GraphicsMode,
    pub graphics_origin: Option<ModeOrigin>,
    /// 已越过单实例检查、还没走到界面就绪的那次启动
    pub pending_start: Option<PendingStart>,
    pub failed_starts: u32,
    pub last_failure: Option<StartFailure>,
    pub notice: Option<NoticeReason>,
    /// 自动恢复重启前记下的旧进程，新进程先等它们退出
    pub wait_for_exit: Vec<u32>,
    /// 为救主窗口要把 WebView2 数据目录挪到的位置，挪之前就记下，界面就绪后清掉。
    /// 记的是路径而不是「挪过了」：挪到一半进程被结束时，下次启动看备份在不在就知道挪成没有
    pub webview_profile_backup: Option<PathBuf>,
}

impl GuardState {
    /// 界面就绪：这次启动成功，之前的失败都不再算数
    fn on_ready(&mut self) {
        self.pending_start = None;
        self.failed_starts = 0;
        self.webview_profile_backup = None;
    }

    /// 这一轮失败里已经把数据目录挪走了：记着的备份确实在磁盘上
    fn profile_reset_done(&self) -> bool {
        self.webview_profile_backup
            .as_deref()
            .is_some_and(|backup| std::fs::symlink_metadata(backup).is_ok())
    }
}

/// 启动时从外部读到的信号
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaunchSignals {
    pub command_line: Option<GraphicsMode>,
    pub environment: Option<GraphicsMode>,
    pub shift_held: bool,
    /// 记录里那次未完成的启动对应的进程还活着：多半是它还在启动，本进程只是二次启动
    pub previous_still_running: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchPlan {
    pub mode: GraphicsMode,
    pub origin: ModeOrigin,
    pub state: GuardState,
    /// 状态相对读到的有变化（这次启动越过单实例检查后随启动记录一起写回）
    pub state_changed: bool,
    pub switched_to_compatibility: bool,
    pub wait_for_exit: Vec<u32>,
}

/// 读命令行：`--safe-mode`、`--disable-gpu` 或 `--graphics=compatibility` 用兼容渲染，`--graphics=auto` 用自动
pub fn parse_command_line<I, S>(args: I) -> Option<GraphicsMode>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut mode = None;
    for arg in args {
        let arg = arg.as_ref().trim().to_ascii_lowercase();
        if arg == "--safe-mode" || arg == "--disable-gpu" {
            mode = Some(GraphicsMode::Compatibility);
        } else if let Some(value) = arg.strip_prefix("--graphics=") {
            mode = parse_mode_name(value).or(mode);
        }
    }
    mode
}

/// 读环境变量 `NERI_GRAPHICS_MODE` 的值
pub fn parse_environment(value: Option<&str>) -> Option<GraphicsMode> {
    value.and_then(|value| parse_mode_name(&value.trim().to_ascii_lowercase()))
}

fn parse_mode_name(value: &str) -> Option<GraphicsMode> {
    match value {
        "compatibility" | "compat" | "software" | "safe" => Some(GraphicsMode::Compatibility),
        "auto" | "hardware" => Some(GraphicsMode::Auto),
        _ => None,
    }
}

/// 决定这次启动用哪种渲染方式，并整理好要写回的状态。
/// `supports_compatibility` 为假时（macOS）始终用自动渲染
pub fn plan_launch(
    mut state: GuardState,
    signals: LaunchSignals,
    supports_compatibility: bool,
) -> LaunchPlan {
    let mut state_changed = false;
    let mut switched_to_compatibility = false;

    if let Some(pending) = state.pending_start.clone() {
        if signals.previous_still_running {
            // 另一个实例还在启动：本进程马上会在单实例检查时退出，状态留给它
            let (mode, origin) = effective_mode(&state, signals, supports_compatibility);
            return LaunchPlan {
                mode,
                origin,
                state,
                state_changed: false,
                switched_to_compatibility: false,
                wait_for_exit: Vec::new(),
            };
        }
        state.pending_start = None;
        state.failed_starts = state.failed_starts.saturating_add(1);
        // 崩溃时已经记下了更具体的原因，就不再用笼统的「没走到就绪」覆盖
        let recorded_later = state
            .last_failure
            .as_ref()
            .is_some_and(|failure| failure.at_ms >= pending.started_at_ms);
        if !recorded_later {
            state.last_failure = Some(StartFailure {
                kind: FailureKind::UnfinishedStart,
                detail: format!(
                    "the start of process {} never reached the interface",
                    pending.pid
                ),
                at_ms: pending.started_at_ms,
                version: pending.version.clone(),
                graphics_mode: pending.graphics_mode,
            });
        }
        state_changed = true;
    }

    if supports_compatibility {
        if signals.shift_held {
            state.graphics_mode = GraphicsMode::Compatibility;
            state.graphics_origin = Some(ModeOrigin::ShiftKey);
            state.notice = Some(NoticeReason::ShiftKey);
            state_changed = true;
        } else if state.failed_starts >= AUTO_COMPAT_THRESHOLD
            && state.graphics_mode == GraphicsMode::Auto
            && state
                .last_failure
                .as_ref()
                .is_some_and(|failure| failure.graphics_mode == GraphicsMode::Auto)
        {
            state.graphics_mode = GraphicsMode::Compatibility;
            state.graphics_origin = Some(ModeOrigin::Recovery);
            state.notice = Some(NoticeReason::Recovery);
            state.failed_starts = 0;
            switched_to_compatibility = true;
            state_changed = true;
        }
    }

    let wait_for_exit = std::mem::take(&mut state.wait_for_exit);
    state_changed |= !wait_for_exit.is_empty();
    let (mode, origin) = effective_mode(&state, signals, supports_compatibility);
    LaunchPlan {
        mode,
        origin,
        state,
        state_changed,
        switched_to_compatibility,
        wait_for_exit,
    }
}

fn effective_mode(
    state: &GuardState,
    signals: LaunchSignals,
    supports_compatibility: bool,
) -> (GraphicsMode, ModeOrigin) {
    if !supports_compatibility {
        return (GraphicsMode::Auto, ModeOrigin::Default);
    }
    if let Some(mode) = signals.command_line {
        return (mode, ModeOrigin::CommandLine);
    }
    if let Some(mode) = signals.environment {
        return (mode, ModeOrigin::Environment);
    }
    (
        state.graphics_mode,
        state.graphics_origin.unwrap_or(ModeOrigin::Default),
    )
}

/// 在主窗口配置的附加浏览器参数后补上兼容渲染的开关；自动模式原样返回，不再强开任何 GPU 功能
pub fn compose_browser_args(base: Option<&str>, mode: GraphicsMode) -> Option<String> {
    let base = base.map(str::trim).filter(|args| !args.is_empty());
    if mode == GraphicsMode::Auto {
        return base.map(str::to_string);
    }
    let mut args: Vec<&str> = base
        .map(|args| args.split_whitespace().collect())
        .unwrap_or_default();
    for switch in COMPATIBILITY_BROWSER_ARGS {
        if !args.contains(&switch) {
            args.push(switch);
        }
    }
    Some(args.join(" "))
}

/// WebView 报告的子进程失败，只区分处理方式不同的几类
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebviewFailure {
    BrowserExited,
    GpuExited,
    RendererExited,
    RendererUnresponsive,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebviewReaction {
    Ignore,
    /// 重新加载页面：渲染进程没了，页面已经是空白
    Reload,
    /// 按原来的渲染方式重启：浏览器进程没了，重新加载救不回来
    Restart,
    /// 切到兼容渲染模式并重启
    Recover,
    /// 已经没有可退的了：说明原因后退出
    GiveUp,
}

#[derive(Debug, Default)]
pub struct WebviewHealth {
    gpu_exits: u32,
    renderer_exits: u32,
    /// 界面就绪后最近几次自动重新加载的时刻；过了 `RUNTIME_RELOAD_WINDOW` 的格子可以再用
    runtime_reloads: [Option<Instant>; MAX_RUNTIME_RELOADS],
}

impl WebviewHealth {
    pub const fn new() -> Self {
        Self {
            gpu_exits: 0,
            renderer_exits: 0,
            runtime_reloads: [None; MAX_RUNTIME_RELOADS],
        }
    }

    /// 窗口期内还有重新加载的余量就记下这一次并返回 true
    fn take_runtime_reload(&mut self, now: Instant) -> bool {
        let free = self.runtime_reloads.iter_mut().find(|at| {
            at.is_none_or(|at| now.saturating_duration_since(at) >= RUNTIME_RELOAD_WINDOW)
        });
        match free {
            Some(slot) => {
                *slot = Some(now);
                true
            }
            None => false,
        }
    }
}

/// 决定怎么处理 WebView 的子进程失败（Windows 的 WebView2、Linux 的 WebKitGTK web 进程）。
/// `can_recover`：当前是自动模式，且这次启动没被参数指定模式；`now` 用来给运行中的重新加载限速
pub fn react_to_webview_failure(
    health: &mut WebviewHealth,
    failure: WebviewFailure,
    ready: bool,
    can_recover: bool,
    now: Instant,
) -> WebviewReaction {
    let recover_or_give_up = if can_recover {
        WebviewReaction::Recover
    } else {
        WebviewReaction::GiveUp
    };
    match failure {
        // 浏览器进程没了，WebView 不会自己恢复；GPU 不可用时 Chromium 走的就是这条路。
        // 界面出来以后再退出，多半是有人结束了 msedgewebview2.exe，不能据此改渲染方式，但窗口和
        // 托盘面板都已经不会动，连退出都点不到，只能重启。注销关机时也会走到这里，由调用方排除
        WebviewFailure::BrowserExited if ready => WebviewReaction::Restart,
        WebviewFailure::BrowserExited => recover_or_give_up,
        // Chromium 会重启 GPU 进程，偶尔一次不用管；界面出来前接连崩溃说明驱动有问题
        WebviewFailure::GpuExited => {
            health.gpu_exits = health.gpu_exits.saturating_add(1);
            if !ready && health.gpu_exits >= 2 && can_recover {
                WebviewReaction::Recover
            } else {
                WebviewReaction::Ignore
            }
        }
        WebviewFailure::RendererExited => {
            health.renderer_exits = health.renderer_exits.saturating_add(1);
            if ready {
                if health.take_runtime_reload(now) {
                    WebviewReaction::Reload
                } else {
                    WebviewReaction::Ignore
                }
            } else if health.renderer_exits == 1 {
                WebviewReaction::Reload
            } else {
                recover_or_give_up
            }
        }
        WebviewFailure::RendererUnresponsive | WebviewFailure::Other => WebviewReaction::Ignore,
    }
}

/// 运行中的状态：启动时读出、改动后立即写回
struct Session {
    path: Option<PathBuf>,
    state: GuardState,
    version: String,
    mode: GraphicsMode,
    origin: ModeOrigin,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static READY: AtomicBool = AtomicBool::new(false);
static READY_AT: OnceLock<Instant> = OnceLock::new();
/// 本进程用的渲染方式，启动后不再变。另存一份给崩溃报告读，出错的线程可能正拿着 SESSION 的锁
static ACTIVE_MODE: OnceLock<(GraphicsMode, ModeOrigin)> = OnceLock::new();

fn guard_path() -> Option<PathBuf> {
    crate::logging::app_config_dir().map(|dir| dir.join(GUARD_FILE_NAME))
}

fn load_state(path: &Path) -> GuardState {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())
        .unwrap_or_default()
}

/// 先写临时文件再改名，进程在写的时候没了也不会留下半个文件。返回是否写成
fn save_state(path: &Path, state: &GuardState) -> bool {
    let Ok(content) = serde_json::to_vec_pretty(state) else {
        return false;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let temp = path.with_extension("json.tmp");
    if std::fs::write(&temp, content).is_err() {
        return false;
    }
    if std::fs::rename(&temp, path).is_err() {
        let _ = std::fs::remove_file(&temp);
        return false;
    }
    true
}

fn now_ms() -> i64 {
    chrono::Local::now().timestamp_millis()
}

fn with_session<T>(update: impl FnOnce(&mut Session) -> T) -> Option<T> {
    let mut guard = SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.as_mut().map(update)
}

/// 返回是否写成；没有配置目录时也算没写成
fn persist(session: &Session) -> bool {
    session
        .path
        .as_deref()
        .is_some_and(|path| save_state(path, &session.state))
}

/// 在建 Tauri 应用之前调用：读状态、看启动参数，决定这次的渲染方式。
/// 自动恢复重启时会在这里等旧进程退出，否则新旧两份 WebView2 参数不同，建窗口会失败。
/// 这里不写文件：二次启动会在单实例检查时退出，它的改动不能盖掉正在运行的实例的状态
pub fn begin(version: &str) -> LaunchPlan {
    let path = guard_path();
    let state = path.as_deref().map(load_state).unwrap_or_default();
    let previous_still_running = state.pending_start.as_ref().is_some_and(|pending| {
        pending.pid != std::process::id() && platform::is_same_app_running(pending.pid)
    });
    let signals = LaunchSignals {
        command_line: parse_command_line(std::env::args().skip(1)),
        environment: parse_environment(std::env::var("NERI_GRAPHICS_MODE").ok().as_deref()),
        shift_held: platform::shift_held(),
        previous_still_running,
    };
    let plan = plan_launch(state, signals, COMPATIBILITY_SUPPORTED);
    for pid in &plan.wait_for_exit {
        platform::wait_for_exit(*pid, PREVIOUS_EXIT_TIMEOUT_MS);
    }
    let _ = ACTIVE_MODE.set((plan.mode, plan.origin));
    let session = Session {
        path,
        state: plan.state.clone(),
        version: version.to_string(),
        mode: plan.mode,
        origin: plan.origin,
    };
    *SESSION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(session);
    plan
}

/// `Builder::build` 返回之后调用：单实例检查在里面，走到这里说明本进程是唯一的实例。
/// 启动时算出的状态变化（失败计数、自动切换、Shift）与这次的启动记录一起写回
pub fn mark_primary_instance() {
    with_session(|session| {
        session.state.pending_start = Some(PendingStart {
            pid: std::process::id(),
            version: session.version.clone(),
            graphics_mode: session.mode,
            started_at_ms: now_ms(),
        });
        persist(session);
    });
}

/// 前端挂载完、窗口已显示：这次启动成功
pub fn mark_ready() {
    if READY.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = READY_AT.set(Instant::now());
    with_session(|session| {
        session.state.on_ready();
        persist(session);
    });
}

/// 这一轮失败里还没挪过 WebView2 数据目录。读不到状态时不挪：没有记录就可能每次启动都挪一遍
pub fn profile_reset_allowed() -> bool {
    with_session(|session| !session.state.profile_reset_done()).unwrap_or(false)
}

/// 挪 WebView2 数据目录之前先把要挪到的位置记下来，直到界面就绪前都不再挪。记不下来就不能挪：
/// 下次启动不知道挪过，会把新建的目录再挪一遍
pub fn begin_profile_reset(backup: &Path) -> bool {
    with_session(|session| {
        session.state.webview_profile_backup = Some(backup.to_path_buf());
        if persist(session) {
            true
        } else {
            session.state.webview_profile_backup = None;
            false
        }
    })
    .unwrap_or(false)
}

/// 记下了要挪，结果没挪成：撤回记录，这一轮里还可以再试
pub fn cancel_profile_reset() {
    with_session(|session| {
        session.state.webview_profile_backup = None;
        persist(session);
    });
}

pub fn is_ready() -> bool {
    READY.load(Ordering::Acquire)
}

/// 界面已经稳定用了一阵，而且不久前没有因为 WebView 失败重启过。不满足时浏览器进程又没了，
/// 说明这样重启解决不了，要当成没走到就绪处理，否则会一遍遍重启
pub fn is_settled() -> bool {
    let up_for_a_while = READY_AT
        .get()
        .is_some_and(|ready_at| ready_at.elapsed() >= SETTLED_AFTER);
    up_for_a_while
        && with_session(|session| !failed_recently(session.state.last_failure.as_ref(), now_ms()))
            .unwrap_or(true)
}

fn failed_recently(last_failure: Option<&StartFailure>, now_ms: i64) -> bool {
    let window = i64::try_from(RUNTIME_RELOAD_WINDOW.as_millis()).unwrap_or(i64::MAX);
    last_failure.is_some_and(|failure| {
        failure.kind == FailureKind::WebviewProcessFailed
            && (0..window).contains(&now_ms.saturating_sub(failure.at_ms))
    })
}

/// 记下失败原因，供下次启动判断与诊断报告使用。崩溃路径上调用：拿不到锁就放弃，不能卡住
pub fn record_failure(kind: FailureKind, detail: &str) {
    let Ok(mut guard) = SESSION.try_lock() else {
        return;
    };
    let Some(session) = guard.as_mut() else {
        return;
    };
    session.state.last_failure = Some(StartFailure {
        kind,
        detail: detail.chars().take(2_000).collect(),
        at_ms: now_ms(),
        version: session.version.clone(),
        graphics_mode: session.mode,
    });
    persist(session);
}

/// 本次运行能否自动切到兼容渲染：自动模式、没被启动参数指定、平台支持
pub fn can_recover() -> bool {
    with_session(|session| {
        COMPATIBILITY_SUPPORTED
            && session.mode == GraphicsMode::Auto
            && !session.origin.is_launch_override()
    })
    .unwrap_or(false)
}

/// 切到兼容渲染模式，供紧接着的重启使用。`wait_for_exit` 是新进程启动前要等的旧进程。
/// 写不进文件时返回 false 且不改动状态：新进程读不到兼容模式，重启只会原样再失败一次，接着又重启
pub fn prepare_recovery(detail: &str, wait_for_exit: Vec<u32>) -> bool {
    if !can_recover() {
        return false;
    }
    with_session(|session| {
        let previous = session.state.clone();
        session.state.graphics_mode = GraphicsMode::Compatibility;
        session.state.graphics_origin = Some(ModeOrigin::Recovery);
        session.state.notice = Some(NoticeReason::Recovery);
        // 这次启动的结局已经清楚，不要再让下次启动把它算成一次未完成
        session.state.pending_start = None;
        session.state.failed_starts = 0;
        session.state.wait_for_exit = wait_for_exit;
        session.state.last_failure = Some(webview_process_failure(session, detail));
        if persist(session) {
            true
        } else {
            session.state = previous;
            false
        }
    })
    .unwrap_or(false)
}

/// 按原来的渲染方式重启之前调用：记下原因，和新进程启动前要等的旧进程。
/// 写不进文件时返回 false：新进程不知道刚重启过，再出错又会重启，停不下来
pub fn prepare_restart(detail: &str, wait_for_exit: Vec<u32>) -> bool {
    with_session(|session| {
        let previous = session.state.clone();
        session.state.wait_for_exit = wait_for_exit;
        session.state.last_failure = Some(webview_process_failure(session, detail));
        if persist(session) {
            true
        } else {
            session.state = previous;
            false
        }
    })
    .unwrap_or(false)
}

fn webview_process_failure(session: &Session, detail: &str) -> StartFailure {
    StartFailure {
        kind: FailureKind::WebviewProcessFailed,
        detail: detail.chars().take(2_000).collect(),
        at_ms: now_ms(),
        version: session.version.clone(),
        graphics_mode: session.mode,
    }
}

/// 前端读一次就清掉的提示
pub fn take_notice() -> Option<NoticeReason> {
    with_session(|session| {
        let notice = session.state.notice.take();
        if notice.is_some() {
            persist(session);
        }
        notice
    })
    .flatten()
}

/// 用户在设置里改渲染方式，重启后生效
pub fn set_saved_mode(mode: GraphicsMode) {
    with_session(|session| {
        session.state.graphics_mode = mode;
        session.state.graphics_origin = Some(ModeOrigin::User);
        session.state.failed_starts = 0;
        persist(session);
    });
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphicsStatus {
    pub supported: bool,
    pub saved_mode: GraphicsMode,
    pub saved_origin: Option<ModeOrigin>,
    pub active_mode: GraphicsMode,
    pub active_origin: ModeOrigin,
    pub last_failure: Option<StartFailure>,
}

pub fn status() -> GraphicsStatus {
    with_session(|session| GraphicsStatus {
        supported: COMPATIBILITY_SUPPORTED,
        saved_mode: session.state.graphics_mode,
        saved_origin: session.state.graphics_origin,
        active_mode: session.mode,
        active_origin: session.origin,
        last_failure: session.state.last_failure.clone(),
    })
    .unwrap_or(GraphicsStatus {
        supported: COMPATIBILITY_SUPPORTED,
        saved_mode: GraphicsMode::Auto,
        saved_origin: None,
        active_mode: GraphicsMode::Auto,
        active_origin: ModeOrigin::Default,
        last_failure: None,
    })
}

/// 这次启动用的是不是兼容渲染
pub fn compatibility_active() -> bool {
    matches!(ACTIVE_MODE.get(), Some((GraphicsMode::Compatibility, _)))
}

/// 本次运行的渲染方式，写进日志与崩溃报告；不拿锁，崩溃路径上也能调用
pub fn describe_active_mode() -> String {
    ACTIVE_MODE.get().map_or_else(
        || "unknown".into(),
        |(mode, origin)| format!("{mode:?} ({origin:?})"),
    )
}

#[cfg(windows)]
mod platform {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
        PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_SHIFT};

    pub fn shift_held() -> bool {
        // SAFETY: 只读当前按键状态；最高位为 1 表示按着
        unsafe { GetAsyncKeyState(i32::from(VK_SHIFT)) < 0 }
    }

    /// 进程还活着，并且就是本程序（防 PID 被别的程序复用）
    pub fn is_same_app_running(pid: u32) -> bool {
        let Ok(current) = std::env::current_exe() else {
            return false;
        };
        // SAFETY: 句柄只在本函数里用，最后关闭；缓冲区长度与传入的大小一致
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return false;
            }
            let mut exit_code = 0u32;
            let alive = GetExitCodeProcess(process, &mut exit_code) != 0
                && exit_code == STILL_ACTIVE as u32;
            let mut buffer = vec![0u16; 32_768];
            let mut length = buffer.len() as u32;
            let named = QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                buffer.as_mut_ptr(),
                &mut length,
            ) != 0;
            CloseHandle(process);
            if !alive || !named {
                return false;
            }
            let image = String::from_utf16_lossy(&buffer[..length as usize]);
            image.eq_ignore_ascii_case(&current.to_string_lossy())
        }
    }

    pub fn wait_for_exit(pid: u32, timeout_ms: u32) {
        // SAFETY: 句柄只在本函数里用，最后关闭；打不开说明进程已经不在
        unsafe {
            let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if process.is_null() {
                return;
            }
            WaitForSingleObject(process, timeout_ms);
            CloseHandle(process);
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::path::PathBuf;
    use std::time::Duration;

    /// 建 GTK 之前没有统一的办法读按键状态，Linux 用 `--safe-mode`
    pub fn shift_held() -> bool {
        false
    }

    /// 进程还活着，并且就是本程序（防 PID 被别的程序复用）
    pub fn is_same_app_running(pid: u32) -> bool {
        // 升级后旧进程的 exe 链接会带上「 (deleted)」，与新文件对不上，按已退出处理
        std::fs::read_link(proc_dir(pid).join("exe"))
            .is_ok_and(|image| std::env::current_exe().is_ok_and(|current| current == image))
    }

    pub fn wait_for_exit(pid: u32, timeout_ms: u32) {
        crate::startup::wait_until(
            || !is_same_app_running(pid),
            Duration::from_millis(u64::from(timeout_ms)),
            Duration::from_millis(50),
        );
    }

    fn proc_dir(pid: u32) -> PathBuf {
        PathBuf::from(format!("/proc/{pid}"))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn only_a_live_process_of_this_program_counts() {
            assert!(is_same_app_running(std::process::id()));
            let mut other = std::process::Command::new("sleep")
                .arg("30")
                .spawn()
                .expect("spawn");
            // spawn 返回时子进程可能还没换成新程序，这一瞬间 /proc 里仍是测试程序自己
            wait_for_exit(other.id(), 5_000);
            assert!(!is_same_app_running(other.id()));
            let _ = other.kill();
            let _ = other.wait();
            assert!(!is_same_app_running(other.id()));
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    pub fn shift_held() -> bool {
        false
    }

    pub fn is_same_app_running(_pid: u32) -> bool {
        false
    }

    pub fn wait_for_exit(_pid: u32, _timeout_ms: u32) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(pid: u32, mode: GraphicsMode, at: i64) -> PendingStart {
        PendingStart {
            pid,
            version: "1.0.0".into(),
            graphics_mode: mode,
            started_at_ms: at,
        }
    }

    fn signals() -> LaunchSignals {
        LaunchSignals::default()
    }

    /// 不关心时间窗的用例都按同一时刻处理
    fn react_now(
        health: &mut WebviewHealth,
        failure: WebviewFailure,
        ready: bool,
        can_recover: bool,
    ) -> WebviewReaction {
        react_to_webview_failure(health, failure, ready, can_recover, Instant::now())
    }

    #[test]
    fn a_clean_start_keeps_hardware_acceleration_and_writes_nothing() {
        let plan = plan_launch(GuardState::default(), signals(), true);
        assert_eq!(plan.mode, GraphicsMode::Auto);
        assert_eq!(plan.origin, ModeOrigin::Default);
        assert!(!plan.state_changed);
        assert!(!plan.switched_to_compatibility);
    }

    #[test]
    fn one_unfinished_start_is_counted_but_does_not_switch_yet() {
        let state = GuardState {
            pending_start: Some(pending(42, GraphicsMode::Auto, 500)),
            ..GuardState::default()
        };
        let plan = plan_launch(state, signals(), true);
        assert_eq!(plan.mode, GraphicsMode::Auto);
        assert_eq!(plan.state.failed_starts, 1);
        assert!(plan.state.pending_start.is_none());
        assert!(plan.state_changed);
        let failure = plan.state.last_failure.expect("failure recorded");
        assert_eq!(failure.kind, FailureKind::UnfinishedStart);
        assert_eq!(failure.at_ms, 500);
        assert!(failure.detail.contains("42"));
    }

    /// 反馈：AMD 显卡 + Windows 11 LTSC 双击没反应。接连两次没走到就绪就该改用兼容渲染并提示
    #[test]
    fn repeated_unfinished_starts_switch_to_compatibility_with_a_notice() {
        let state = GuardState {
            pending_start: Some(pending(42, GraphicsMode::Auto, 500)),
            failed_starts: 1,
            ..GuardState::default()
        };
        let plan = plan_launch(state, signals(), true);
        assert_eq!(plan.mode, GraphicsMode::Compatibility);
        assert_eq!(plan.origin, ModeOrigin::Recovery);
        assert!(plan.switched_to_compatibility);
        assert_eq!(plan.state.notice, Some(NoticeReason::Recovery));
        assert_eq!(plan.state.failed_starts, 0);
        assert!(plan.state_changed);
    }

    #[test]
    fn failures_in_compatibility_mode_do_not_flip_anything() {
        let state = GuardState {
            graphics_mode: GraphicsMode::Compatibility,
            graphics_origin: Some(ModeOrigin::Recovery),
            pending_start: Some(pending(42, GraphicsMode::Compatibility, 500)),
            failed_starts: 4,
            ..GuardState::default()
        };
        let plan = plan_launch(state, signals(), true);
        assert_eq!(plan.mode, GraphicsMode::Compatibility);
        assert_eq!(plan.state.failed_starts, 5);
        assert!(!plan.switched_to_compatibility);
        assert_eq!(plan.state.notice, None);
    }

    /// 用户用 --safe-mode 跑过、还是失败：问题不在显卡，不能因此把保存的模式改掉
    #[test]
    fn failures_under_a_forced_compatibility_run_do_not_change_the_saved_mode() {
        let state = GuardState {
            pending_start: Some(pending(42, GraphicsMode::Compatibility, 500)),
            failed_starts: 3,
            ..GuardState::default()
        };
        let plan = plan_launch(state, signals(), true);
        assert_eq!(plan.state.graphics_mode, GraphicsMode::Auto);
        assert!(!plan.switched_to_compatibility);
    }

    #[test]
    fn a_specific_failure_recorded_by_the_crash_handler_is_kept() {
        let state = GuardState {
            pending_start: Some(pending(42, GraphicsMode::Auto, 500)),
            last_failure: Some(StartFailure {
                kind: FailureKind::NativeCrash,
                detail: "0xC0000005 in avcodec-61.dll".into(),
                at_ms: 700,
                version: "1.0.0".into(),
                graphics_mode: GraphicsMode::Auto,
            }),
            ..GuardState::default()
        };
        let plan = plan_launch(state, signals(), true);
        let failure = plan.state.last_failure.expect("failure kept");
        assert_eq!(failure.kind, FailureKind::NativeCrash);
        assert_eq!(plan.state.failed_starts, 1);
    }

    #[test]
    fn an_old_failure_from_an_earlier_run_is_replaced() {
        let state = GuardState {
            pending_start: Some(pending(42, GraphicsMode::Auto, 500)),
            last_failure: Some(StartFailure {
                kind: FailureKind::NativeCrash,
                detail: "old".into(),
                at_ms: 100,
                version: "0.9.0".into(),
                graphics_mode: GraphicsMode::Auto,
            }),
            ..GuardState::default()
        };
        let plan = plan_launch(state, signals(), true);
        assert_eq!(
            plan.state.last_failure.map(|failure| failure.kind),
            Some(FailureKind::UnfinishedStart)
        );
    }

    /// 首个实例还在启动时用户又双击：二次启动不能把它算成一次失败
    #[test]
    fn a_second_launch_while_the_first_is_starting_changes_nothing() {
        let state = GuardState {
            pending_start: Some(pending(42, GraphicsMode::Auto, 500)),
            failed_starts: 1,
            ..GuardState::default()
        };
        let plan = plan_launch(
            state.clone(),
            LaunchSignals {
                previous_still_running: true,
                ..signals()
            },
            true,
        );
        assert_eq!(plan.state, state);
        assert!(!plan.state_changed);
        assert_eq!(plan.mode, GraphicsMode::Auto);
    }

    #[test]
    fn holding_shift_saves_compatibility_and_explains_it() {
        let plan = plan_launch(
            GuardState::default(),
            LaunchSignals {
                shift_held: true,
                ..signals()
            },
            true,
        );
        assert_eq!(plan.mode, GraphicsMode::Compatibility);
        assert_eq!(plan.origin, ModeOrigin::ShiftKey);
        assert_eq!(plan.state.notice, Some(NoticeReason::ShiftKey));
        assert!(plan.state_changed);
    }

    #[test]
    fn command_line_and_environment_apply_to_this_run_only() {
        let from_args = plan_launch(
            GuardState::default(),
            LaunchSignals {
                command_line: Some(GraphicsMode::Compatibility),
                environment: Some(GraphicsMode::Auto),
                ..signals()
            },
            true,
        );
        assert_eq!(from_args.mode, GraphicsMode::Compatibility);
        assert_eq!(from_args.origin, ModeOrigin::CommandLine);
        assert_eq!(from_args.state.graphics_mode, GraphicsMode::Auto);
        assert!(!from_args.state_changed);

        let saved = GuardState {
            graphics_mode: GraphicsMode::Compatibility,
            graphics_origin: Some(ModeOrigin::User),
            ..GuardState::default()
        };
        let from_env = plan_launch(
            saved,
            LaunchSignals {
                environment: Some(GraphicsMode::Auto),
                ..signals()
            },
            true,
        );
        assert_eq!(from_env.mode, GraphicsMode::Auto);
        assert_eq!(from_env.origin, ModeOrigin::Environment);
    }

    #[test]
    fn other_platforms_always_use_their_default_rendering() {
        let state = GuardState {
            graphics_mode: GraphicsMode::Compatibility,
            pending_start: Some(pending(42, GraphicsMode::Auto, 500)),
            failed_starts: 5,
            ..GuardState::default()
        };
        let plan = plan_launch(
            state,
            LaunchSignals {
                shift_held: true,
                command_line: Some(GraphicsMode::Compatibility),
                ..signals()
            },
            false,
        );
        assert_eq!(plan.mode, GraphicsMode::Auto);
        assert_eq!(plan.origin, ModeOrigin::Default);
        assert_eq!(plan.state.notice, None);
    }

    #[test]
    fn processes_left_by_a_recovery_restart_are_waited_for_once() {
        let state = GuardState {
            wait_for_exit: vec![10, 11],
            ..GuardState::default()
        };
        let plan = plan_launch(state, signals(), true);
        assert_eq!(plan.wait_for_exit, vec![10, 11]);
        assert!(plan.state.wait_for_exit.is_empty());
        assert!(plan.state_changed);
    }

    #[test]
    fn command_line_switches_are_recognised() {
        assert_eq!(
            parse_command_line(["--safe-mode"]),
            Some(GraphicsMode::Compatibility)
        );
        assert_eq!(
            parse_command_line(["--disable-gpu"]),
            Some(GraphicsMode::Compatibility)
        );
        assert_eq!(
            parse_command_line(["--graphics=Compatibility"]),
            Some(GraphicsMode::Compatibility)
        );
        assert_eq!(
            parse_command_line(["--graphics=auto"]),
            Some(GraphicsMode::Auto)
        );
        assert_eq!(parse_command_line(["--graphics=fast"]), None);
        assert_eq!(parse_command_line(["--minimized", "song.flac"]), None);
        assert_eq!(
            parse_environment(Some(" software ")),
            Some(GraphicsMode::Compatibility)
        );
        assert_eq!(
            parse_environment(Some("hardware")),
            Some(GraphicsMode::Auto)
        );
        assert_eq!(parse_environment(Some("")), None);
        assert_eq!(parse_environment(None), None);
    }

    /// 回归：以前对所有 Windows 机器强开 GPU 光栅化与 zero-copy，绕过了 Chromium 的驱动黑名单
    #[test]
    fn automatic_mode_does_not_force_gpu_features_past_the_driver_blocklist() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).expect("tauri.conf.json");
        let base = config["app"]["windows"][0]["additionalBrowserArgs"].as_str();
        let args = compose_browser_args(base, GraphicsMode::Auto).unwrap_or_default();
        for forced in [
            "--enable-gpu-rasterization",
            "--enable-zero-copy",
            "--ignore-gpu-blocklist",
            "--ignore-gpu-blacklist",
            "--enable-native-gpu-memory-buffers",
        ] {
            assert!(
                !args.contains(forced),
                "{forced} overrides the GPU blocklist"
            );
        }
        assert_eq!(args, base.unwrap_or_default());
    }

    #[test]
    fn compatibility_mode_appends_the_software_rendering_switches_once() {
        let base = "--disable-features=msWebOOUI --disable-pinch";
        assert_eq!(
            compose_browser_args(Some(base), GraphicsMode::Compatibility).as_deref(),
            Some("--disable-features=msWebOOUI --disable-pinch --disable-gpu --disable-gpu-compositing")
        );
        assert_eq!(
            compose_browser_args(Some("--disable-gpu"), GraphicsMode::Compatibility).as_deref(),
            Some("--disable-gpu --disable-gpu-compositing")
        );
        assert_eq!(
            compose_browser_args(None, GraphicsMode::Compatibility).as_deref(),
            Some("--disable-gpu --disable-gpu-compositing")
        );
        assert_eq!(compose_browser_args(Some("  "), GraphicsMode::Auto), None);
    }

    /// 挪过数据目录后界面出来了：这轮失败已经过去，下次再坏还能再挪一次
    #[test]
    fn reaching_the_interface_ends_the_failure_streak() {
        let mut state = GuardState {
            pending_start: Some(pending(42, GraphicsMode::Auto, 500)),
            failed_starts: 1,
            webview_profile_backup: Some(PathBuf::from("EBWebView.broken-1")),
            graphics_mode: GraphicsMode::Compatibility,
            ..GuardState::default()
        };
        state.on_ready();
        assert_eq!(state.pending_start, None);
        assert_eq!(state.failed_starts, 0);
        assert_eq!(state.webview_profile_backup, None);
        assert_eq!(state.graphics_mode, GraphicsMode::Compatibility);
    }

    /// 挪过数据目录、界面还没出来就又失败：下次启动不能再挪一次
    #[test]
    fn a_profile_reset_survives_an_unfinished_start() {
        let backup = PathBuf::from("EBWebView.broken-1");
        let state = GuardState {
            pending_start: Some(pending(42, GraphicsMode::Auto, 500)),
            webview_profile_backup: Some(backup.clone()),
            ..GuardState::default()
        };
        let plan = plan_launch(state, signals(), true);
        assert_eq!(plan.state.webview_profile_backup, Some(backup));
    }

    /// 记下了要挪、还没挪成进程就没了：备份不在，下次启动还要再挪；挪成了就不再挪
    #[test]
    fn a_reset_counts_as_done_only_when_the_backup_exists() {
        let dir = tempfile::tempdir().expect("temp dir");
        let backup = dir.path().join("EBWebView.broken-1");
        let mut state = GuardState::default();
        assert!(!state.profile_reset_done());
        state.webview_profile_backup = Some(backup.clone());
        assert!(!state.profile_reset_done());
        std::fs::create_dir_all(&backup).expect("backup");
        assert!(state.profile_reset_done());
    }

    /// 旧版本写的文件里没有新字段
    #[test]
    fn guard_files_from_older_versions_still_load() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(GUARD_FILE_NAME);
        std::fs::write(
            &path,
            r#"{"graphicsMode":"compatibility","failedStarts":1,"waitForExit":[]}"#,
        )
        .expect("write");
        let state = load_state(&path);
        assert_eq!(state.graphics_mode, GraphicsMode::Compatibility);
        assert_eq!(state.failed_starts, 1);
        assert_eq!(state.webview_profile_backup, None);
    }

    /// 写不进去要让调用方知道：自动重启和挪数据目录都靠这份记录防止循环
    #[test]
    fn a_failed_save_is_reported_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let blocker = dir.path().join("not-a-directory");
        std::fs::write(&blocker, "file").expect("write");
        let path = blocker.join(GUARD_FILE_NAME);
        assert!(!save_state(&path, &GuardState::default()));

        let taken = dir.path().join("taken");
        std::fs::create_dir_all(taken.join("child")).expect("dir");
        assert!(!save_state(&taken, &GuardState::default()));
        assert!(!taken.with_extension("json.tmp").exists());

        let good = dir.path().join(GUARD_FILE_NAME);
        assert!(save_state(&good, &GuardState::default()));
    }

    #[test]
    fn a_damaged_or_old_guard_file_falls_back_to_defaults() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join(GUARD_FILE_NAME);
        assert_eq!(load_state(&path), GuardState::default());
        std::fs::write(&path, "{ not json").expect("write");
        assert_eq!(load_state(&path), GuardState::default());
        std::fs::write(
            &path,
            r#"{"graphicsMode":"compatibility","someFutureField":1}"#,
        )
        .expect("write");
        assert_eq!(load_state(&path).graphics_mode, GraphicsMode::Compatibility);
    }

    #[test]
    fn saved_state_round_trips() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("nested").join(GUARD_FILE_NAME);
        let state = GuardState {
            graphics_mode: GraphicsMode::Compatibility,
            graphics_origin: Some(ModeOrigin::Recovery),
            pending_start: Some(pending(7, GraphicsMode::Auto, 9)),
            failed_starts: 2,
            last_failure: None,
            notice: Some(NoticeReason::Recovery),
            wait_for_exit: vec![1, 2],
            webview_profile_backup: Some(PathBuf::from("EBWebView.broken-3")),
        };
        save_state(&path, &state);
        assert_eq!(load_state(&path), state);
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn a_browser_process_exit_during_startup_recovers_or_gives_up() {
        let mut health = WebviewHealth::default();
        assert_eq!(
            react_now(&mut health, WebviewFailure::BrowserExited, false, true),
            WebviewReaction::Recover
        );
        assert_eq!(
            react_now(&mut health, WebviewFailure::BrowserExited, false, false),
            WebviewReaction::GiveUp
        );
    }

    /// 界面已经出来后浏览器进程退出（#157）：所有窗口都不会再动，要重启，但不能改渲染方式，也不弹窗
    #[test]
    fn a_browser_process_exit_after_the_interface_showed_restarts_in_the_same_mode() {
        let mut health = WebviewHealth::default();
        for can_recover in [true, false] {
            assert_eq!(
                react_now(
                    &mut health,
                    WebviewFailure::BrowserExited,
                    true,
                    can_recover
                ),
                WebviewReaction::Restart
            );
        }
    }

    #[test]
    fn only_a_recent_webview_failure_counts_against_another_restart() {
        let failure = |kind, at_ms| StartFailure {
            kind,
            detail: String::new(),
            at_ms,
            version: "1".into(),
            graphics_mode: GraphicsMode::Auto,
        };
        let now = 100_000_000;
        let recent = failure(FailureKind::WebviewProcessFailed, now - 60_000);
        assert!(failed_recently(Some(&recent), now));
        let long_ago = failure(FailureKind::WebviewProcessFailed, now - 11 * 60_000);
        assert!(!failed_recently(Some(&long_ago), now));
        // 系统时钟往回拨过、别的原因的失败都不算
        let future = failure(FailureKind::WebviewProcessFailed, now + 60_000);
        assert!(!failed_recently(Some(&future), now));
        let unfinished = failure(FailureKind::UnfinishedStart, now - 1_000);
        assert!(!failed_recently(Some(&unfinished), now));
        assert!(!failed_recently(None, now));
    }

    #[test]
    fn repeated_gpu_crashes_before_the_interface_shows_trigger_recovery() {
        let mut health = WebviewHealth::default();
        assert_eq!(
            react_now(&mut health, WebviewFailure::GpuExited, false, true),
            WebviewReaction::Ignore
        );
        assert_eq!(
            react_now(&mut health, WebviewFailure::GpuExited, false, true),
            WebviewReaction::Recover
        );

        let mut running = WebviewHealth::default();
        for _ in 0..5 {
            assert_eq!(
                react_now(&mut running, WebviewFailure::GpuExited, true, true),
                WebviewReaction::Ignore
            );
        }
        let mut forced = WebviewHealth::default();
        for _ in 0..3 {
            assert_eq!(
                react_now(&mut forced, WebviewFailure::GpuExited, false, false),
                WebviewReaction::Ignore
            );
        }
    }

    #[test]
    fn a_dead_renderer_is_reloaded_a_bounded_number_of_times() {
        let mut starting = WebviewHealth::default();
        assert_eq!(
            react_now(&mut starting, WebviewFailure::RendererExited, false, true),
            WebviewReaction::Reload
        );
        assert_eq!(
            react_now(&mut starting, WebviewFailure::RendererExited, false, true),
            WebviewReaction::Recover
        );

        let mut running = WebviewHealth::default();
        for _ in 0..MAX_RUNTIME_RELOADS {
            assert_eq!(
                react_now(&mut running, WebviewFailure::RendererExited, true, true),
                WebviewReaction::Reload
            );
        }
        assert_eq!(
            react_now(&mut running, WebviewFailure::RendererExited, true, true),
            WebviewReaction::Ignore
        );
        assert_eq!(
            react_now(
                &mut running,
                WebviewFailure::RendererUnresponsive,
                false,
                true
            ),
            WebviewReaction::Ignore
        );
    }

    /// 运行中的重新加载按时间窗限速：窗口期内用完就不再重载，过了窗口期又能恢复，
    /// 长时间开着的播放器不会因为很久以前的几次崩溃而永远停在空白页
    #[test]
    fn runtime_reloads_are_limited_per_window_not_per_process() {
        let start = Instant::now();
        let mut running = WebviewHealth::default();
        let mut crash_at = |at: Instant| {
            react_to_webview_failure(
                &mut running,
                WebviewFailure::RendererExited,
                true,
                false,
                at,
            )
        };
        for minute in 0..MAX_RUNTIME_RELOADS as u64 {
            let at = start + Duration::from_secs(minute * 60);
            assert_eq!(crash_at(at), WebviewReaction::Reload);
        }
        assert_eq!(
            crash_at(start + Duration::from_secs(5 * 60)),
            WebviewReaction::Ignore
        );
        // 第一次重载过去整整一个窗口期后，腾出一次余量
        let later = start + RUNTIME_RELOAD_WINDOW;
        assert_eq!(crash_at(later), WebviewReaction::Reload);
        assert_eq!(crash_at(later), WebviewReaction::Ignore);
        // 隔了几个小时再崩一次，照样恢复
        assert_eq!(
            crash_at(start + Duration::from_secs(5 * 60 * 60)),
            WebviewReaction::Reload
        );
    }

    #[test]
    fn the_active_mode_is_described_without_the_session_lock() {
        let _ = ACTIVE_MODE.set((GraphicsMode::Compatibility, ModeOrigin::Recovery));
        let _held = SESSION
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(describe_active_mode(), "Compatibility (Recovery)");
    }
}
