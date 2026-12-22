//! Linux 高刷新率 / Linux high refresh rate.
//!
//! WebKitGTK + GTK3 有三处把界面锁在 60fps，少处理一处都还是 60：
//! 1. 显示链接：nvidia-drm 不支持 `drmWaitVBlank`（EOPNOTSUPP），WebKit 的 DRM vblank 监视器建不起来，
//!    退回写死 60Hz 的定时器。可执行文件导出同名函数盖过 libdrm 的：驱动不支持时按 CRTC 当前模式的
//!    刷新周期、用绝对时间定时模拟 vblank；驱动支持时原样转发。`WEBKIT_FORCE_VBLANK_TIMER=1`
//!    （NVIDIA 兼容层默认设置）会直接跳过 DRM 监视器，所以开启时先把它设成 0。
//! 2. `PreferPageRenderingUpdatesNear60FPS`（默认开）让页面渲染更新向 60fps 靠拢。只能在页面加载前关：
//!    运行中改不会重新计算节奏，实测 requestAnimationFrame 会停住。wry 在建好 WebView 之后、`load_uri`
//!    之前调用一次 `webkit_web_view_get_settings`，这里定义同名函数接住这次调用。
//! 3. GTK3 帧节奏：GL 模式下 GTK3 拿不到合成器的刷新间隔，帧时钟按默认的 16.667ms 排帧。每帧画完后把
//!    当前帧计时的 `refresh_interval` 填成显示器的真实值。`GdkFrameTimings` 是私有结构，第一次写之前
//!    先用公开 getter 校验字段位置，对不上就停用这一项。
//!
//! WebKitGTK + GTK3 cap the UI at 60fps in three places, and all three must be handled:
//! 1. Display link: nvidia-drm rejects `drmWaitVBlank` (EOPNOTSUPP), so WebKit falls back to a
//!    hard-coded 60Hz timer. The executable exports its own `drmWaitVBlank`, which emulates vblank
//!    at the CRTC mode's period when the driver refuses and forwards to libdrm otherwise.
//!    `WEBKIT_FORCE_VBLANK_TIMER=1` (set by the NVIDIA quirk) skips the DRM monitor, so it is set
//!    to 0 first.
//! 2. `PreferPageRenderingUpdatesNear60FPS` (on by default) must be turned off before the first
//!    page load; changing it later stalls requestAnimationFrame. wry calls
//!    `webkit_web_view_get_settings` once between creating the view and `load_uri`, so the
//!    executable defines that symbol to catch the call.
//! 3. GTK3 frame pacing: in GL mode GTK3 never learns the compositor's refresh interval and
//!    schedules frames every 16.667ms. After each paint the frame's `refresh_interval` is filled
//!    in with the monitor's real value; the private `GdkFrameTimings` layout is checked against
//!    the public getters before the first write, and the fix is skipped on a mismatch.
//!
//! 开关在「性能与诊断」里，存成配置目录里的空标记文件：只属于这台电脑，不进设置快照也不同步，重启后生效。
//! 默认关闭：渲染频率随刷新率成倍增加，GPU 占用与功耗也跟着增加。
//! The toggle lives in Settings → Motion as an empty marker file in the config directory: local to
//! this machine, outside the settings snapshot and sync, applied on the next launch. Off by default
//! because rendering work scales with the refresh rate.

use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

const MARKER_FILE: &str = "linux-high-refresh-rate";

/// 这次启动是否已接管帧节奏；启动后不再变化。
static ACTIVE: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HighRefreshStatus {
    /// 保存的开关，下次启动按它来 / Saved toggle, used from the next launch.
    pub saved: bool,
    /// 这次启动是否已生效 / Whether this launch applied it.
    pub active: bool,
}

fn marker_path() -> Option<PathBuf> {
    crate::logging::app_config_dir().map(|dir| dir.join(MARKER_FILE))
}

fn saved_enabled() -> bool {
    marker_path().is_some_and(|path| path.exists())
}

pub fn status() -> HighRefreshStatus {
    HighRefreshStatus {
        saved: saved_enabled(),
        active: ACTIVE.load(Ordering::Relaxed),
    }
}

/// 保存开关，下次启动生效 / Save the toggle; it applies on the next launch.
pub fn set_saved_enabled(enabled: bool) -> std::io::Result<()> {
    let path = marker_path().ok_or_else(|| std::io::Error::other("no config directory"))?;
    if enabled {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        return std::fs::write(&path, b"");
    }
    match std::fs::remove_file(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// 在 GTK/WebKit 初始化前、NVIDIA 兼容层之前调用；返回这次是否开启。
/// 显式设置的 `WEBKIT_FORCE_VBLANK_TIMER` 照旧优先。
/// Call before GTK/WebKit init and before the NVIDIA quirk; returns whether it is on for this
/// launch. An explicitly set `WEBKIT_FORCE_VBLANK_TIMER` still wins.
#[cfg(target_os = "linux")]
pub fn apply() -> bool {
    // 应用内重启会带着上一个进程设置的值启动，先去掉，否则关→开重启后仍是 60Hz 定时器
    crate::linux_graphics::forget_inherited_vblank_timer();
    let enabled = saved_enabled();
    if enabled {
        ACTIVE.store(true, Ordering::Relaxed);
        crate::linux_graphics::set_vblank_timer_if_unset("0");
    }
    eprintln!("neri: high refresh rate enabled={enabled}");
    enabled
}

/// 第 `current` 帧之后应等到哪一帧：相对请求往后数，绝对请求不早于当前帧。
#[cfg(any(target_os = "linux", test))]
fn vblank_target(current: u64, relative: bool, sequence: u32) -> u64 {
    if relative {
        current + u64::from(sequence)
    } else {
        current.max(u64::from(sequence))
    }
}

/// 显示模式的帧周期（纳秒），算法与内核 `drm_mode_vrefresh` 一致。
#[cfg(any(target_os = "linux", test))]
fn mode_period_ns(clock_khz: u32, htotal: u16, vtotal: u16, vscan: u16, flags: u32) -> u64 {
    const INTERLACE: u32 = 1 << 4;
    const DBLSCAN: u32 = 1 << 5;
    if clock_khz == 0 {
        return 0;
    }
    let mut period = u64::from(htotal) * u64::from(vtotal) * 1_000_000 / u64::from(clock_khz);
    if flags & INTERLACE != 0 {
        period /= 2;
    }
    if flags & DBLSCAN != 0 {
        period *= 2;
    }
    if vscan > 1 {
        period *= u64::from(vscan);
    }
    period
}

/// 一个 CRTC 的模拟 vblank 时间线：从 `base_ns` 起每 `period_ns` 一帧，帧号从 `first_seq` 数起。
#[cfg(any(target_os = "linux", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Timeline {
    base_ns: u64,
    period_ns: u64,
    first_seq: u64,
}

#[cfg(any(target_os = "linux", test))]
impl Timeline {
    fn current(&self, now_ns: u64) -> u64 {
        self.first_seq + (now_ns - self.base_ns) / self.period_ns
    }

    /// 第 `seq` 帧开始的时刻；`seq` 不能早于 `first_seq`。
    fn deadline(&self, seq: u64) -> u64 {
        self.base_ns + (seq - self.first_seq) * self.period_ns
    }

    /// 显示模式变了：从现在起换成新周期，帧号接着当前帧往下数，不会倒退。
    fn retimed(&self, now_ns: u64, period_ns: u64) -> Self {
        Self {
            base_ns: now_ns,
            period_ns,
            first_seq: self.current(now_ns),
        }
    }
}

#[cfg(target_os = "linux")]
mod hooks {
    use super::{mode_period_ns, vblank_target, Timeline, ACTIVE};
    use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void, CStr};
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::{Mutex, OnceLock};

    // GTK/GDK/GObject 已经由 wry 链接；WebKit 的特性开关 API 2.42 才有、libdrm 的模式查询没有链进
    // 可执行文件，这些用 dlsym 按需查找。
    extern "C" {
        fn g_object_get_data(object: *mut c_void, key: *const c_char) -> *mut c_void;
        fn g_object_set_data(object: *mut c_void, key: *const c_char, data: *mut c_void);
        fn g_signal_connect_data(
            instance: *mut c_void,
            signal: *const c_char,
            handler: *const c_void,
            data: *mut c_void,
            destroy: *const c_void,
            flags: c_int,
        ) -> c_ulong;
        fn g_signal_connect_object(
            instance: *mut c_void,
            signal: *const c_char,
            handler: *const c_void,
            object: *mut c_void,
            flags: c_int,
        ) -> c_ulong;
        fn gtk_widget_get_realized(widget: *mut c_void) -> c_int;
        fn gtk_widget_get_frame_clock(widget: *mut c_void) -> *mut c_void;
        fn gtk_widget_get_window(widget: *mut c_void) -> *mut c_void;
        fn gdk_window_get_display(window: *mut c_void) -> *mut c_void;
        fn gdk_display_get_monitor_at_window(
            display: *mut c_void,
            window: *mut c_void,
        ) -> *mut c_void;
        fn gdk_monitor_get_refresh_rate(monitor: *mut c_void) -> c_int;
        fn gdk_frame_clock_get_current_timings(clock: *mut c_void) -> *mut c_void;
        fn gdk_frame_timings_get_frame_counter(timings: *mut c_void) -> i64;
        fn gdk_frame_timings_get_refresh_interval(timings: *mut c_void) -> i64;
    }

    /// 按名字查找函数；`T` 必须是与 C 原型一致的函数指针类型。
    unsafe fn symbol<T: Copy>(handle: *mut c_void, name: &CStr) -> Option<T> {
        let pointer = libc::dlsym(handle, name.as_ptr());
        (!pointer.is_null()).then(|| std::mem::transmute_copy(&pointer))
    }

    fn now_ns() -> u64 {
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: 传入有效的 timespec；CLOCK_MONOTONIC 总是可用。
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now) };
        now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64
    }

    // ---- 1. drmWaitVBlank ----

    const DRM_VBLANK_RELATIVE: c_uint = 0x1;
    const DRM_VBLANK_HIGH_CRTC_MASK: c_uint = 0x3e;
    const DRM_VBLANK_EVENT: c_uint = 0x400_0000;
    const DRM_VBLANK_SECONDARY: c_uint = 0x2000_0000;
    const DRM_VBLANK_SIGNAL: c_uint = 0x4000_0000;

    // 以下结构体与 C 头文件逐字段对应，只读写其中几项
    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct VBlankRequest {
        kind: c_uint,
        sequence: c_uint,
        signal: c_ulong,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    #[allow(dead_code)]
    struct VBlankReply {
        kind: c_uint,
        sequence: c_uint,
        tval_sec: c_long,
        tval_usec: c_long,
    }

    #[repr(C)]
    union VBlank {
        request: VBlankRequest,
        reply: VBlankReply,
    }

    // libdrm 的结构体只声明到用得着的字段为止，内存都由 libdrm 分配
    #[repr(C)]
    #[allow(dead_code)]
    struct DrmModeRes {
        count_fbs: c_int,
        fbs: *mut u32,
        count_crtcs: c_int,
        crtcs: *mut u32,
    }

    /// `drmModeCrtc`，其中 `drmModeModeInfo mode` 的字段直接展开
    #[repr(C)]
    #[allow(dead_code)]
    struct DrmModeCrtc {
        crtc_id: u32,
        buffer_id: u32,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        mode_valid: c_int,
        clock: u32,
        hdisplay: u16,
        hsync_start: u16,
        hsync_end: u16,
        htotal: u16,
        hskew: u16,
        vdisplay: u16,
        vsync_start: u16,
        vsync_end: u16,
        vtotal: u16,
        vscan: u16,
        vrefresh: u32,
        flags: u32,
    }

    struct Emulated {
        fd: c_int,
        crtc: c_uint,
        timeline: Timeline,
        checked_ns: u64,
    }

    static EMULATED: Mutex<Vec<Emulated>> = Mutex::new(Vec::new());
    /// 运行中可能换显示模式（改刷新率），每秒最多重查一次 CRTC 周期
    const RECHECK_NS: u64 = 1_000_000_000;

    /// CRTC 当前模式的帧周期；查不到或不在 10–1000Hz 之间返回 `None`。
    unsafe fn crtc_period_ns(fd: c_int, index: c_uint) -> Option<u64> {
        type GetResources = unsafe extern "C" fn(c_int) -> *mut DrmModeRes;
        type FreeResources = unsafe extern "C" fn(*mut DrmModeRes);
        type GetCrtc = unsafe extern "C" fn(c_int, u32) -> *mut DrmModeCrtc;
        type FreeCrtc = unsafe extern "C" fn(*mut DrmModeCrtc);
        let get_resources: GetResources = symbol(libc::RTLD_DEFAULT, c"drmModeGetResources")?;
        let free_resources: FreeResources = symbol(libc::RTLD_DEFAULT, c"drmModeFreeResources")?;
        let get_crtc: GetCrtc = symbol(libc::RTLD_DEFAULT, c"drmModeGetCrtc")?;
        let free_crtc: FreeCrtc = symbol(libc::RTLD_DEFAULT, c"drmModeFreeCrtc")?;

        let resources = get_resources(fd);
        if resources.is_null() {
            return None;
        }
        let mut period = 0;
        if index < (*resources).count_crtcs as c_uint {
            let crtc = get_crtc(fd, *(*resources).crtcs.add(index as usize));
            if !crtc.is_null() {
                let c = &*crtc;
                if c.mode_valid != 0 {
                    period = mode_period_ns(c.clock, c.htotal, c.vtotal, c.vscan, c.flags);
                }
                free_crtc(crtc);
            }
        }
        free_resources(resources);
        (1_000_000..=100_000_000)
            .contains(&period)
            .then_some(period)
    }

    /// 取（或建立）某个 CRTC 的模拟时间线；显示模式变了就换成新周期。
    unsafe fn emulated_timeline(fd: c_int, crtc: c_uint) -> Option<Timeline> {
        let mut emulated = EMULATED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = now_ns();
        if let Some(e) = emulated.iter_mut().find(|e| e.fd == fd && e.crtc == crtc) {
            if now - e.checked_ns >= RECHECK_NS {
                e.checked_ns = now;
                match crtc_period_ns(fd, crtc) {
                    Some(period_ns) if period_ns != e.timeline.period_ns => {
                        e.timeline = e.timeline.retimed(now, period_ns);
                        log::info!(
                            target: "webview",
                            "display mode changed; emulating vblank on crtc {crtc}: {:.3} Hz",
                            1e9 / period_ns as f64
                        );
                    }
                    _ => {}
                }
            }
            return Some(e.timeline);
        }
        let period_ns = crtc_period_ns(fd, crtc)?;
        let timeline = Timeline {
            base_ns: now,
            period_ns,
            first_seq: 0,
        };
        emulated.push(Emulated {
            fd,
            crtc,
            timeline,
            checked_ns: now,
        });
        log::info!(
            target: "webview",
            "emulating vblank on crtc {crtc}: {:.3} Hz",
            1e9 / period_ns as f64
        );
        Some(timeline)
    }

    /// 盖过 libdrm 的同名函数（构建脚本把它导出到动态符号表）。驱动支持或未开启时原样转发。
    #[no_mangle]
    #[allow(non_snake_case)]
    unsafe extern "C" fn drmWaitVBlank(fd: c_int, vbl: *mut VBlank) -> c_int {
        type WaitVBlank = unsafe extern "C" fn(c_int, *mut VBlank) -> c_int;
        static REAL: OnceLock<Option<WaitVBlank>> = OnceLock::new();
        let Some(real) = *REAL.get_or_init(|| unsafe { symbol(libc::RTLD_NEXT, c"drmWaitVBlank") })
        else {
            return -1;
        };
        // libdrm 会改写请求（去掉 RELATIVE），先留一份
        let request = (*vbl).request;
        let result = real(fd, vbl);
        if result == 0
            || !ACTIVE.load(Ordering::Relaxed)
            || std::io::Error::last_os_error().raw_os_error() != Some(libc::EOPNOTSUPP)
            || request.kind & (DRM_VBLANK_EVENT | DRM_VBLANK_SIGNAL) != 0
        {
            return result;
        }
        let crtc = if request.kind & DRM_VBLANK_SECONDARY != 0 {
            1
        } else {
            (request.kind & DRM_VBLANK_HIGH_CRTC_MASK) >> 1
        };
        let Some(timeline) = emulated_timeline(fd, crtc) else {
            *libc::__errno_location() = libc::EOPNOTSUPP;
            return result;
        };
        let relative = request.kind & DRM_VBLANK_RELATIVE != 0;
        let target = vblank_target(timeline.current(now_ns()), relative, request.sequence);
        let deadline = timeline.deadline(target);
        let wake = libc::timespec {
            tv_sec: (deadline / 1_000_000_000) as libc::time_t,
            tv_nsec: (deadline % 1_000_000_000) as c_long,
        };
        while libc::clock_nanosleep(
            libc::CLOCK_MONOTONIC,
            libc::TIMER_ABSTIME,
            &wake,
            null_mut(),
        ) == libc::EINTR
        {}
        (*vbl).reply = VBlankReply {
            kind: request.kind & !DRM_VBLANK_RELATIVE,
            sequence: target as c_uint,
            tval_sec: (deadline / 1_000_000_000) as c_long,
            tval_usec: ((deadline % 1_000_000_000) / 1_000) as c_long,
        };
        *libc::__errno_location() = 0;
        0
    }

    // ---- 2 & 3. webkit_web_view_get_settings ----

    const MARK: &CStr = c"neri-high-refresh";

    /// 对象第一次经过时打上标记并返回 `true`。
    unsafe fn first_visit(object: *mut c_void) -> bool {
        if !g_object_get_data(object, MARK.as_ptr()).is_null() {
            return false;
        }
        g_object_set_data(object, MARK.as_ptr(), object);
        true
    }

    unsafe fn disable_60fps_preference(settings: *mut c_void) {
        type AllFeatures = unsafe extern "C" fn() -> *mut c_void;
        type ListLength = unsafe extern "C" fn(*mut c_void) -> usize;
        type ListGet = unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void;
        type ListUnref = unsafe extern "C" fn(*mut c_void);
        type Identifier = unsafe extern "C" fn(*mut c_void) -> *const c_char;
        type SetEnabled = unsafe extern "C" fn(*mut c_void, *mut c_void, c_int);
        let (Some(all), Some(length), Some(get), Some(unref), Some(identifier), Some(set_enabled)) = (
            symbol::<AllFeatures>(libc::RTLD_DEFAULT, c"webkit_settings_get_all_features"),
            symbol::<ListLength>(libc::RTLD_DEFAULT, c"webkit_feature_list_get_length"),
            symbol::<ListGet>(libc::RTLD_DEFAULT, c"webkit_feature_list_get"),
            symbol::<ListUnref>(libc::RTLD_DEFAULT, c"webkit_feature_list_unref"),
            symbol::<Identifier>(libc::RTLD_DEFAULT, c"webkit_feature_get_identifier"),
            symbol::<SetEnabled>(libc::RTLD_DEFAULT, c"webkit_settings_set_feature_enabled"),
        ) else {
            log::warn!(target: "webview", "WebKitGTK has no feature API; rendering stays near 60fps");
            return;
        };
        let features = all();
        for i in 0..length(features) {
            let feature = get(features, i);
            if CStr::from_ptr(identifier(feature)) == c"PreferPageRenderingUpdatesNear60FPS" {
                set_enabled(settings, feature, 0);
                log::info!(target: "webview", "PreferPageRenderingUpdatesNear60FPS disabled");
            }
        }
        unref(features);
    }

    // GTK 3.24 的 GdkFrameTimings：ref_count 之后依次是 frame_counter、cookie、frame_time、
    // smoothed_frame_time、drawn_time、presentation_time、refresh_interval（都是 64 位）
    const FRAME_COUNTER_OFFSET: usize = 8;
    const REFRESH_INTERVAL_OFFSET: usize = 56;
    const LAYOUT_UNCHECKED: u8 = 0;
    const LAYOUT_OK: u8 = 1;
    const LAYOUT_MISMATCH: u8 = 2;
    static LAYOUT: AtomicU8 = AtomicU8::new(LAYOUT_UNCHECKED);

    /// 写入前确认私有字段位置：哨兵值要能从公开 getter 读回，frame_counter 也要对得上。
    unsafe fn timings_layout_matches(timings: *mut c_void) -> bool {
        let base = timings.cast::<u8>();
        let slot = base.add(REFRESH_INTERVAL_OFFSET).cast::<i64>();
        let saved = slot.read();
        slot.write(0x5a5a_5a5a);
        let matches = gdk_frame_timings_get_refresh_interval(timings) == 0x5a5a_5a5a
            && gdk_frame_timings_get_frame_counter(timings)
                == base.add(FRAME_COUNTER_OFFSET).cast::<i64>().read();
        slot.write(saved);
        matches
    }

    unsafe extern "C" fn on_after_paint(clock: *mut c_void, widget: *mut c_void) {
        if LAYOUT.load(Ordering::Relaxed) == LAYOUT_MISMATCH {
            return;
        }
        let timings = gdk_frame_clock_get_current_timings(clock);
        if timings.is_null() {
            return;
        }
        if LAYOUT.load(Ordering::Relaxed) == LAYOUT_UNCHECKED {
            let ok = timings_layout_matches(timings);
            LAYOUT.store(
                if ok { LAYOUT_OK } else { LAYOUT_MISMATCH },
                Ordering::Relaxed,
            );
            if !ok {
                log::warn!(target: "webview", "unexpected GdkFrameTimings layout; GTK frame pacing left at 60Hz");
                return;
            }
        }
        // 合成器给过刷新间隔就不动
        let slot = timings
            .cast::<u8>()
            .add(REFRESH_INTERVAL_OFFSET)
            .cast::<i64>();
        if slot.read() != 0 {
            return;
        }
        let window = gtk_widget_get_window(widget);
        if window.is_null() {
            return;
        }
        let monitor = gdk_display_get_monitor_at_window(gdk_window_get_display(window), window);
        let millihertz = if monitor.is_null() {
            0
        } else {
            gdk_monitor_get_refresh_rate(monitor)
        };
        if (30_000..=1_000_000).contains(&millihertz) {
            // refresh_interval 的单位是微秒
            slot.write(1_000_000_000 / i64::from(millihertz));
        }
    }

    unsafe extern "C" fn on_realize(widget: *mut c_void, _data: *mut c_void) {
        let clock = gtk_widget_get_frame_clock(widget);
        if !clock.is_null() {
            // 绑在 widget 上：widget 销毁时自动断开
            g_signal_connect_object(
                clock,
                c"after-paint".as_ptr(),
                on_after_paint as *const c_void,
                widget,
                0,
            );
        }
    }

    /// 盖过 libwebkit2gtk 的同名函数，接住 wry 在加载页面前的那次调用。未开启时原样转发。
    #[no_mangle]
    unsafe extern "C" fn webkit_web_view_get_settings(view: *mut c_void) -> *mut c_void {
        type GetSettings = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
        static REAL: OnceLock<Option<GetSettings>> = OnceLock::new();
        let Some(real) = *REAL
            .get_or_init(|| unsafe { symbol(libc::RTLD_NEXT, c"webkit_web_view_get_settings") })
        else {
            return null_mut();
        };
        let settings = real(view);
        if ACTIVE.load(Ordering::Relaxed) && !settings.is_null() {
            if first_visit(settings) {
                disable_60fps_preference(settings);
            }
            if first_visit(view) {
                if gtk_widget_get_realized(view) != 0 {
                    on_realize(view, null_mut());
                } else {
                    g_signal_connect_data(
                        view,
                        c"realize".as_ptr(),
                        on_realize as *const c_void,
                        null_mut(),
                        std::ptr::null(),
                        0,
                    );
                }
            }
        }
        settings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_requests_count_forward_and_absolute_ones_never_wait_for_the_past() {
        assert_eq!(vblank_target(100, true, 1), 101);
        assert_eq!(vblank_target(100, true, 0), 100);
        assert_eq!(vblank_target(100, false, 105), 105);
        assert_eq!(vblank_target(100, false, 42), 100);
    }

    #[test]
    fn a_new_period_keeps_frame_numbers_increasing() {
        let timeline = Timeline {
            base_ns: 1_000,
            period_ns: 10,
            first_seq: 0,
        };
        assert_eq!(timeline.current(1_095), 9);
        assert_eq!(timeline.deadline(10), 1_100);
        let retimed = timeline.retimed(1_095, 4);
        assert_eq!(retimed.current(1_095), 9);
        assert_eq!(retimed.deadline(10), 1_099);
        assert_eq!(retimed.current(1_103), 11);
    }

    #[test]
    fn mode_period_matches_the_refresh_rate() {
        // 1920x1080@60 CEA：148.5MHz, 2200x1125
        assert_eq!(mode_period_ns(148_500, 2200, 1125, 0, 0), 16_666_666);
        // 2560x1440@180：htotal 2720, vtotal 1525 → 约 5.555ms
        let period = mode_period_ns(746_640, 2720, 1525, 0, 0);
        assert!((5_550_000..5_560_000).contains(&period), "{period}");
        assert_eq!(mode_period_ns(148_500, 2200, 1125, 0, 1 << 4), 8_333_333);
        assert_eq!(mode_period_ns(0, 2200, 1125, 0, 0), 0);
    }
}
