//! Linux：把渲染线程提升为实时调度（SCHED_RR）
//!
//! cpal 的 ALSA 回调线程跑在普通优先级，编译、浏览器、WebKitGTK 渲染把 CPU 占满时会错过周期，
//! PipeWire / PulseAudio 那边听到的就是爆音和断续。普通用户进程不能自己改成实时调度，
//! 桌面发行版统一经 RealtimeKit（Flatpak 里经 Realtime 门户）代办，PipeWire、Firefox、Chromium 都这么做。
//! 依次尝试：直接 `sched_setscheduler`（用户有 rtprio 配额时）、RealtimeKit、Flatpak 门户。
//!
//! D-Bus 调用要几毫秒，不能放在音频回调里：回调只取一次线程号交给后台线程，由它代为申请。
//! 确定拿不到（没有 rtkit 服务、服务不允许实时优先级）后不再重试，免得每次换歌、拖动进度都白跑一趟；
//! rtkit 的频率限制等临时拒绝只跳过这一次

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::OnceLock;
use std::time::Duration;

use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
use dbus::blocking::{Connection, Proxy};

/// 与 Firefox、PipeWire 客户端一致：低于 PipeWire 自己的数据线程，高于所有普通线程
const TARGET_PRIORITY: u32 = 10;
const DBUS_TIMEOUT: Duration = Duration::from_secs(2);

const RTKIT_NAME: &str = "org.freedesktop.RealtimeKit1";
const RTKIT_PATH: &str = "/org/freedesktop/RealtimeKit1";
const PORTAL_NAME: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_INTERFACE: &str = "org.freedesktop.portal.Realtime";

/// 确定拿不到实时调度后置位，之后的申请直接跳过
static UNAVAILABLE: AtomicBool = AtomicBool::new(false);
static WORKER: OnceLock<Option<Sender<Request>>> = OnceLock::new();

struct Request {
    role: &'static str,
    thread: u64,
}

/// 在渲染线程上调用：记下当前线程号，交给后台线程申请实时调度，本身不阻塞
pub(in crate::player) fn request_realtime(role: &'static str) {
    if UNAVAILABLE.load(Ordering::Relaxed) {
        return;
    }
    // SAFETY: gettid 没有参数、不会失败，只返回调用线程的内核线程号
    let thread = unsafe { libc::syscall(libc::SYS_gettid) };
    let Ok(thread) = u64::try_from(thread) else {
        return;
    };
    if let Some(sender) = WORKER.get_or_init(start_worker) {
        let _ = sender.send(Request { role, thread });
    }
}

fn start_worker() -> Option<Sender<Request>> {
    let (sender, receiver) = mpsc::channel::<Request>();
    let spawned = std::thread::Builder::new()
        .name("render-priority".into())
        .spawn(move || {
            for request in receiver {
                if UNAVAILABLE.load(Ordering::Relaxed) {
                    continue;
                }
                match promote(request.thread) {
                    Ok(how) => log::info!(
                        target: "cpal-output",
                        "{} render thread priority={how}",
                        request.role
                    ),
                    Err(Failure::Unavailable(reason)) => {
                        UNAVAILABLE.store(true, Ordering::Relaxed);
                        log::info!(
                            target: "cpal-output",
                            "{} render thread priority=normal, realtime unavailable ({reason})",
                            request.role
                        );
                    }
                    Err(Failure::Refused(reason)) => log::debug!(
                        target: "cpal-output",
                        "{} render thread priority=normal ({reason})",
                        request.role
                    ),
                }
            }
        });
    match spawned {
        Ok(_) => Some(sender),
        Err(error) => {
            log::warn!(target: "cpal-output", "render priority worker not started: {error}");
            None
        }
    }
}

enum Failure {
    /// 这台机器上拿不到：没有总线或服务、服务不允许实时优先级
    Unavailable(String),
    /// 这一次被拒绝（频率限制、线程已退出等），下次建流再试
    Refused(String),
}

impl Failure {
    fn context(self, prefix: &str) -> Self {
        match self {
            Self::Unavailable(reason) => Self::Unavailable(format!("{prefix}; {reason}")),
            Self::Refused(reason) => Self::Refused(format!("{prefix}; {reason}")),
        }
    }
}

fn promote(thread: u64) -> Result<String, Failure> {
    let direct = match set_round_robin(thread, TARGET_PRIORITY) {
        Ok(()) => return Ok(format!("sched-rr{TARGET_PRIORITY}")),
        Err(error) => error,
    };
    if Path::new("/.flatpak-info").exists() {
        return via_portal(thread)
            .map_err(|error| error.context(&format!("sched: {direct}; portal")));
    }
    via_rtkit(thread).map_err(|error| error.context(&format!("sched: {direct}; rtkit")))
}

/// 用户有 rtprio 配额（audio 组等）时不经 D-Bus 直接改；fork 出的子进程不继承实时调度
fn set_round_robin(thread: u64, priority: u32) -> Result<(), String> {
    let pid = libc::pid_t::try_from(thread).map_err(|_| "thread id out of range".to_string())?;
    let param = libc::sched_param {
        sched_priority: priority as libc::c_int,
    };
    // SAFETY: 只读取 param；线程号来自本进程的 gettid
    let result = unsafe {
        libc::sched_setscheduler(pid, libc::SCHED_RR | libc::SCHED_RESET_ON_FORK, &param)
    };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().to_string())
    }
}

fn via_rtkit(thread: u64) -> Result<String, Failure> {
    let connection =
        Connection::new_system().map_err(|error| Failure::Unavailable(describe(&error)))?;
    let proxy = connection.with_proxy(RTKIT_NAME, RTKIT_PATH, DBUS_TIMEOUT);
    let priority = prepare(&proxy, RTKIT_NAME)?;
    proxy
        .method_call::<(), _, _, _>(RTKIT_NAME, "MakeThreadRealtime", (thread, priority))
        .map_err(classify)?;
    Ok(format!("rtkit-rr{priority}"))
}

fn via_portal(thread: u64) -> Result<String, Failure> {
    let connection =
        Connection::new_session().map_err(|error| Failure::Unavailable(describe(&error)))?;
    let proxy = connection.with_proxy(PORTAL_NAME, PORTAL_PATH, DBUS_TIMEOUT);
    let priority = prepare(&proxy, PORTAL_INTERFACE)?;
    let process = u64::from(std::process::id());
    proxy
        .method_call::<(), _, _, _>(
            PORTAL_INTERFACE,
            "MakeThreadRealtimeWithPID",
            (process, thread, priority),
        )
        .map_err(classify)?;
    Ok(format!("portal-rr{priority}"))
}

/// 读出服务允许的上限，并按 rtkit 的要求给进程设好 RLIMIT_RTTIME
fn prepare(proxy: &Proxy<'_, &Connection>, interface: &str) -> Result<u32, Failure> {
    let max_priority: i32 = proxy
        .get(interface, "MaxRealtimePriority")
        .map_err(classify)?;
    let priority = priority_within(max_priority).ok_or_else(|| {
        Failure::Unavailable(format!(
            "realtime priority not allowed (max {max_priority})"
        ))
    })?;
    let rttime_max: i64 = proxy.get(interface, "RTTimeUSecMax").map_err(classify)?;
    limit_realtime_cpu(rttime_max).map_err(Failure::Unavailable)?;
    Ok(priority)
}

fn priority_within(max_priority: i32) -> Option<u32> {
    u32::try_from(max_priority)
        .ok()
        .filter(|&max| max > 0)
        .map(|max| max.min(TARGET_PRIORITY))
}

/// rtkit 只接受设了 RLIMIT_RTTIME 上限的进程：实时线程连续占用 CPU 超过上限会收到 SIGXCPU，
/// 防止失控的实时线程卡死整个桌面。渲染线程每个周期都会阻塞等设备，远到不了这个上限
fn limit_realtime_cpu(rttime_max_us: i64) -> Result<(), String> {
    let max = u64::try_from(rttime_max_us)
        .ok()
        .filter(|&max| max > 0)
        .ok_or_else(|| format!("invalid RTTimeUSecMax {rttime_max_us}"))?;
    let mut current = libc::rlimit64 {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: 只写入 current
    if unsafe { libc::getrlimit64(libc::RLIMIT_RTTIME, &mut current) } != 0 {
        return Err(format!("getrlimit: {}", std::io::Error::last_os_error()));
    }
    let Some(limit) = rttime_limit(current.rlim_cur, current.rlim_max, max) else {
        return Ok(());
    };
    // SAFETY: 只读取 limit
    if unsafe { libc::setrlimit64(libc::RLIMIT_RTTIME, &limit) } != 0 {
        return Err(format!("setrlimit: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

/// 当前限制已经不超过服务允许的上限时不用改（返回 None）；否则软硬限制都收进上限
fn rttime_limit(current_soft: u64, current_hard: u64, max: u64) -> Option<libc::rlimit64> {
    if current_hard <= max {
        return None;
    }
    Some(libc::rlimit64 {
        rlim_cur: current_soft.min(max),
        rlim_max: max,
    })
}

/// 服务或接口不存在算拿不到，其余（权限、频率限制、超时）只算这次被拒
fn classify(error: dbus::Error) -> Failure {
    const MISSING: [&str; 4] = [
        "org.freedesktop.DBus.Error.ServiceUnknown",
        "org.freedesktop.DBus.Error.NameHasNoOwner",
        "org.freedesktop.DBus.Error.UnknownInterface",
        "org.freedesktop.DBus.Error.UnknownMethod",
    ];
    let reason = describe(&error);
    if error.name().is_some_and(|name| MISSING.contains(&name)) {
        Failure::Unavailable(reason)
    } else {
        Failure::Refused(reason)
    }
}

fn describe(error: &dbus::Error) -> String {
    match (error.name(), error.message()) {
        (Some(name), Some(message)) => format!("{name}: {message}"),
        (Some(name), None) => name.to_string(),
        (None, Some(message)) => message.to_string(),
        (None, None) => "unknown D-Bus error".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn priority_is_capped_by_the_service() {
        assert_eq!(priority_within(20), Some(TARGET_PRIORITY));
        assert_eq!(priority_within(5), Some(5));
        assert_eq!(priority_within(0), None);
        assert_eq!(priority_within(-1), None);
    }

    #[test]
    fn an_unlimited_rttime_is_tightened_to_the_service_maximum() {
        let limit = rttime_limit(libc::RLIM64_INFINITY, libc::RLIM64_INFINITY, 200_000)
            .expect("infinite limit must be tightened");
        assert_eq!((limit.rlim_cur, limit.rlim_max), (200_000, 200_000));
        // 软限制本来就更低时保留
        let limit = rttime_limit(50_000, libc::RLIM64_INFINITY, 200_000).unwrap();
        assert_eq!((limit.rlim_cur, limit.rlim_max), (50_000, 200_000));
        // 已经在上限之内：不动
        assert!(rttime_limit(100_000, 150_000, 200_000).is_none());
    }

    /// 需要能跑 rtkit 的环境（系统总线上有 org.freedesktop.RealtimeKit1）：
    /// NERI_RTKIT_TEST=1 cargo test -p neri-playback -- --ignored promotes_a_thread
    #[test]
    #[ignore = "needs a running RealtimeKit daemon"]
    fn promotes_a_thread_through_rtkit() {
        if std::env::var_os("NERI_RTKIT_TEST").is_none() {
            return;
        }
        let worker = std::thread::spawn(|| {
            // SAFETY: 同上，只取线程号
            let thread = unsafe { libc::syscall(libc::SYS_gettid) } as u64;
            let how = via_rtkit(thread).unwrap_or_else(|error| match error {
                Failure::Unavailable(reason) | Failure::Refused(reason) => panic!("{reason}"),
            });
            // SAFETY: 查询本线程的调度策略
            let policy = unsafe { libc::sched_getscheduler(0) };
            (how, policy & !libc::SCHED_RESET_ON_FORK)
        });
        let (how, policy) = worker.join().unwrap();
        assert!(how.starts_with("rtkit-rr"), "{how}");
        assert_eq!(policy, libc::SCHED_RR);
    }
}
