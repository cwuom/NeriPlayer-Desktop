//! 退出与重启：先让主窗口把播放状态、统计和设置落盘，再结束进程。
//! 托盘「退出」、关闭即退出、macOS 的 Cmd+Q 与注销关机、装完更新后的重启都走这里。
//! Windows 注销关机时系统不等页面，只有轻量模式由原生端补写；页面在时最多丢最近一次定时保存
//! （15 秒）之后的进度

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use super::{hide_popup, lightweight};

/// 主窗口没在这段时间内落盘完成就直接退出，避免页面卡死时退不掉
const FLUSH_TIMEOUT: Duration = Duration::from_secs(3);
const QUIT_EVENT: &str = "tray:quit";

static QUITTING: AtomicBool = AtomicBool::new(false);
/// 落盘之后是重新打开应用，不是退出
static RESTARTING: AtomicBool = AtomicBool::new(false);

pub fn in_progress() -> bool {
    QUITTING.load(Ordering::Acquire)
}

/// 主窗口落盘完成后由它调用 quit_app 结束进程；超时则直接退出
pub fn request_quit(app: &AppHandle) {
    if QUITTING.swap(true, Ordering::AcqRel) {
        return;
    }
    log::info!(target: "tray", "saving the playback state before exiting");
    hide_popup(app);
    let flushing_in_rust = lightweight::quit_if_unloaded(app);
    if !flushing_in_rust
        && (app.get_webview_window("main").is_none()
            || app.emit_to("main", QUIT_EVENT, ()).is_err())
    {
        finish(app);
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(FLUSH_TIMEOUT);
        log::warn!(target: "tray", "playback state did not finish flushing in time, exiting anyway");
        finish(&app);
    });
}

/// 进程马上被系统结束。轻量模式的进度和统计记在原生端，不靠页面也写得了
pub fn flush_before_forced_exit(app: &AppHandle) {
    if !in_progress() {
        lightweight::flush_now(app, FLUSH_TIMEOUT);
    }
}

/// 与退出走同一套落盘，最后重新打开应用
pub fn request_restart(app: &AppHandle) {
    RESTARTING.store(true, Ordering::Release);
    request_quit(app);
}

/// 该落盘的都已落盘，结束进程
pub fn finish(app: &AppHandle) {
    QUITTING.store(true, Ordering::Release);
    log::info!(target: "tray", "exiting");
    #[cfg(target_os = "macos")]
    if macos::answer_system(app) {
        return;
    }
    if RESTARTING.load(Ordering::Acquire) {
        app.request_restart();
    } else {
        app.exit(0);
    }
}

/// 应用菜单和程序坞里的「退出」、注销与关机都由系统直接发 `terminate:`，默认立刻结束进程，
/// 最后几秒的播放位置、收听统计和没保存完的设置会丢。拦下来先落盘，完成后再答复系统
#[cfg(target_os = "macos")]
pub mod macos {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::OnceLock;

    use objc2::ffi::class_addMethod;
    use objc2::runtime::{AnyObject, Sel};
    use objc2::{sel, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};
    use tauri::AppHandle;

    static APP: OnceLock<AppHandle> = OnceLock::new();
    /// 系统正等着答复能不能退出
    static SYSTEM_WAITING: AtomicBool = AtomicBool::new(false);

    /// 建好事件循环之后、在主线程调用一次
    pub fn install(app: &AppHandle) {
        let Some(main_thread) = MainThreadMarker::new() else {
            return;
        };
        let ns_app = NSApplication::sharedApplication(main_thread);
        let Some(delegate) = ns_app.delegate() else {
            return;
        };
        if APP.set(app.clone()).is_err() {
            return;
        }
        let object: &AnyObject = (*delegate).as_ref();
        let implementation: extern "C-unwind" fn(
            &AnyObject,
            Sel,
            &NSApplication,
        ) -> NSApplicationTerminateReply = should_terminate;
        // SAFETY: 实现的参数与返回值和类型编码一致（NSUInteger 返回值，一个对象参数）；
        // 委托类由 tao 注册、进程内一直存在，已有同名方法时系统不会覆盖
        let added = unsafe {
            class_addMethod(
                std::ptr::from_ref(object.class()).cast_mut(),
                sel!(applicationShouldTerminate:),
                std::mem::transmute::<
                    extern "C-unwind" fn(
                        &AnyObject,
                        Sel,
                        &NSApplication,
                    ) -> NSApplicationTerminateReply,
                    objc2::runtime::Imp,
                >(implementation),
                c"Q@:@".as_ptr(),
            )
        };
        if !added.as_bool() {
            log::warn!(target: "tray", "quitting from the menu cannot save the playback state first");
            return;
        }
        // 委托实现了哪些方法在设置时就查好了，重新设置一次让它看到新加的
        ns_app.setDelegate(Some(&delegate));
    }

    extern "C-unwind" fn should_terminate(
        _delegate: &AnyObject,
        _selector: Sel,
        _application: &NSApplication,
    ) -> NSApplicationTerminateReply {
        let Some(app) = APP.get() else {
            return NSApplicationTerminateReply::TerminateNow;
        };
        SYSTEM_WAITING.store(true, Ordering::Release);
        super::request_quit(app);
        NSApplicationTerminateReply::TerminateLater
    }

    /// 退出是系统发起的就答复它可以结束了；不是时返回 false
    pub(super) fn answer_system(app: &AppHandle) -> bool {
        if !SYSTEM_WAITING.load(Ordering::Acquire) {
            return false;
        }
        app.run_on_main_thread(|| {
            if let Some(main_thread) = MainThreadMarker::new() {
                NSApplication::sharedApplication(main_thread)
                    .replyToApplicationShouldTerminate(true);
            }
        })
        .is_ok()
    }
}
