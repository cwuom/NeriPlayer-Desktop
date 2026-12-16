//! macOS 红绿灯位置。
//!
//! tauri.conf.json 的 `trafficLightPosition` 由 tao 只在它自己的 NSView 重绘时套用，
//! 而主窗口内容被 WKWebView 整个盖住，那次重绘几乎不会发生；AppKit 在显示、改尺寸、
//! 切换外观等时机重新布局标题栏后，按钮就回到系统默认位置（贴着窗口顶部，与自绘顶栏
//! 错位）。复位的时机不固定（系统弹窗、失焦动画结束时都可能发生），只靠事件后定时补摆会
//! 漏掉，所以同时监听按钮容器与按钮自身的 frame 变化：一被系统改动就立即摆回。
//!
//! frame 通知在系统（或 tao、wry）逐个移动按钮的中途同步送达，此时几个按钮的位置新旧混杂。
//! 按钮间距不能从当前位置反算，否则算错一次就会一直错下去，所以只在开始监听前量一次。

#[cfg(target_os = "macos")]
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(target_os = "macos")]
use objc2::rc::{Retained, Weak};
#[cfg(target_os = "macos")]
use objc2::runtime::{NSObjectProtocol, ProtocolObject};
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSButton, NSView, NSWindow, NSWindowButton, NSWindowStyleMask};

/// 前端顶栏的默认高度（pt）；界面缩放后由前端通过 `set_titlebar_height` 更新
pub const DEFAULT_TITLEBAR_HEIGHT: f64 = 68.0;
static TITLEBAR_HEIGHT_BITS: AtomicU64 = AtomicU64::new(DEFAULT_TITLEBAR_HEIGHT.to_bits());

/// 一次摆放的几何结果（AppKit 坐标，原点在左下角）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrafficLightLayout {
    /// 按钮容器的新高度与 y 原点：容器与自绘顶栏等高
    pub container_height: f64,
    pub container_origin_y: f64,
    /// 按钮在容器内的 y 原点：垂直居中，与顶栏品牌、播放页收起按钮同一中线
    pub button_y: f64,
    /// 三个按钮各自的 x 原点（关闭、最小化、缩放）
    pub button_x: [f64; 3],
}

/// 把按钮容器拉到顶栏高度并让按钮垂直居中；横向从配置的 x 开始，按系统原有间距排开。
/// 不沿用 tao 的「容器高度 = 按钮高度 + y」，那样按钮中线取决于系统默认偏移，和自绘顶栏对不齐
pub fn layout(
    window_height: f64,
    titlebar_height: f64,
    button_height: f64,
    button_spacing: f64,
    x: f64,
) -> TrafficLightLayout {
    let container_height = titlebar_height.max(button_height);
    TrafficLightLayout {
        container_height,
        container_origin_y: window_height - container_height,
        button_y: ((container_height - button_height) / 2.0).round(),
        button_x: [x, x + button_spacing, x + button_spacing * 2.0],
    }
}

/// 由关闭与最小化按钮的位置得到系统间距；按钮重叠说明标题栏还没布局好，等下一次再量
pub fn system_spacing(close_x: f64, minimize_x: f64, button_width: f64) -> Option<f64> {
    let spacing = minimize_x - close_x;
    (button_width > 0.0 && spacing >= button_width).then_some(spacing)
}

pub fn titlebar_height() -> f64 {
    f64::from_bits(TITLEBAR_HEIGHT_BITS.load(Ordering::Relaxed))
}

/// 记录前端顶栏高度（pt），非法值回到默认
pub fn set_titlebar_height(height: f64) -> f64 {
    let height = if height.is_finite() && (24.0..=200.0).contains(&height) {
        height
    } else {
        DEFAULT_TITLEBAR_HEIGHT
    };
    TITLEBAR_HEIGHT_BITS.store(height.to_bits(), Ordering::Relaxed);
    height
}

/// 读取配置里主窗口的红绿灯位置
pub fn configured_position<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> Option<(f64, f64)> {
    // y 不再使用：纵向由顶栏高度决定
    let config = app.config();
    config
        .app
        .windows
        .iter()
        .find(|window| window.label == "main")
        .and_then(|window| window.traffic_light_position.as_ref())
        .map(|position| (position.x, position.y))
}

/// AppKit 在窗口激活、改尺寸、切换外观后的下一轮布局里才会把标题栏容器复位，
/// 只在事件当下摆放会被随后的布局覆盖（按钮被顶到窗口最上沿）。
/// 所以当下摆一次，再在布局完成后补摆两次；连续事件（拖动改尺寸）只保留最后一轮补摆
#[cfg(target_os = "macos")]
const SETTLE_DELAYS_MS: [u64; 2] = [60, 260];

#[cfg(target_os = "macos")]
static APPLY_GENERATION: AtomicU64 = AtomicU64::new(0);

#[cfg(target_os = "macos")]
pub fn apply<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>, x: f64) {
    let generation = APPLY_GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    apply_on_main_thread(window, x);
    let target = window.clone();
    let spawned = std::thread::Builder::new()
        .name("traffic-lights".into())
        .spawn(move || {
            let mut elapsed = 0;
            for delay in SETTLE_DELAYS_MS {
                std::thread::sleep(std::time::Duration::from_millis(delay - elapsed));
                elapsed = delay;
                if APPLY_GENERATION.load(Ordering::Relaxed) != generation {
                    return;
                }
                apply_on_main_thread(&target, x);
            }
        });
    if let Err(error) = spawned {
        log::warn!(target: "window", "could not schedule traffic light re-alignment: {error}");
    }
}

#[cfg(target_os = "macos")]
fn apply_on_main_thread<R: tauri::Runtime>(window: &tauri::WebviewWindow<R>, x: f64) {
    let target = window.clone();
    // AppKit 视图只能在主线程操作
    let _ = window.run_on_main_thread(move || {
        let Ok(pointer) = target.ns_window() else {
            return;
        };
        if pointer.is_null() {
            return;
        }
        // SAFETY: Tauri 返回的是当前存活窗口的 NSWindow 指针，且此处在主线程
        let ns_window = unsafe { &*(pointer as *const NSWindow) };
        align(ns_window, x);
    });
}

/// 正在监听的主窗口。轻量模式会销毁再重建主窗口，换了窗口要重新量间距、重装观察者
#[cfg(target_os = "macos")]
struct TrackedWindow {
    window: Weak<NSWindow>,
    /// 系统原有的按钮间距
    spacing: f64,
    observers: [Retained<ProtocolObject<dyn NSObjectProtocol>>; 2],
}

#[cfg(target_os = "macos")]
thread_local! {
    // 只在主线程使用：NSWindow 不能跨线程
    static TRACKED: RefCell<Option<TrackedWindow>> = const { RefCell::new(None) };
    /// 正在写 frame，由此产生的通知不用再处理
    static ALIGNING: Cell<bool> = const { Cell::new(false) };
    /// 已经排了一次布局完成后的摆放
    static ALIGN_QUEUED: Cell<bool> = const { Cell::new(false) };
}

#[cfg(target_os = "macos")]
struct TitlebarViews {
    container: Retained<NSView>,
    close: Retained<NSButton>,
    minimize: Retained<NSButton>,
    zoom: Retained<NSButton>,
}

#[cfg(target_os = "macos")]
impl TitlebarViews {
    fn of(window: &NSWindow) -> Option<Self> {
        let close = window.standardWindowButton(NSWindowButton::CloseButton)?;
        // SAFETY: superview 只读取视图层级，按钮存活期间其父视图同样存活
        let container = unsafe { close.superview()?.superview()? };
        Some(Self {
            container,
            close,
            minimize: window.standardWindowButton(NSWindowButton::MiniaturizeButton)?,
            zoom: window.standardWindowButton(NSWindowButton::ZoomButton)?,
        })
    }
}

/// 把红绿灯摆到自绘顶栏的中线上。第一次见到某个窗口时先量系统间距，再开始监听 frame 变化
#[cfg(target_os = "macos")]
pub fn align(window: &NSWindow, x: f64) {
    // 全屏时系统接管标题栏，不去改动
    if window.styleMask().contains(NSWindowStyleMask::FullScreen) {
        return;
    }
    let Some(views) = TitlebarViews::of(window) else {
        return;
    };
    let Some(spacing) = tracked_spacing(window).or_else(|| track(window, &views, x)) else {
        return;
    };
    if ALIGNING.replace(true) {
        return;
    }
    place(window, &views, spacing, x);
    ALIGNING.set(false);
}

#[cfg(target_os = "macos")]
fn tracked_spacing(window: &NSWindow) -> Option<f64> {
    TRACKED.with_borrow(|tracked| {
        let tracked = tracked.as_ref()?;
        let current = tracked.window.load()?;
        std::ptr::eq(&*current, window).then_some(tracked.spacing)
    })
}

/// 量下系统间距并监听按钮及其容器的 frame，替换掉上一个窗口的观察者
#[cfg(target_os = "macos")]
fn track(window: &NSWindow, views: &TitlebarViews, x: f64) -> Option<f64> {
    use objc2_app_kit::NSViewFrameDidChangeNotification;
    use objc2_foundation::{NSNotificationCenter, NSOperationQueue};

    let close = views.close.frame();
    let spacing = system_spacing(
        close.origin.x,
        views.minimize.frame().origin.x,
        close.size.width,
    )?;

    let target = Weak::new(window);
    let after_layout = block2::RcBlock::new(move || {
        ALIGN_QUEUED.set(false);
        if let Some(window) = target.load() {
            align(&window, x);
        }
    });
    let target = Weak::new(window);
    let frame_changed = block2::RcBlock::new(move |_notification| {
        if ALIGNING.get() {
            return;
        }
        // 立即摆回，避免闪一帧；系统可能接着改剩下的按钮，布局完成后再摆一次
        if let Some(window) = target.load() {
            align(&window, x);
        }
        if !ALIGN_QUEUED.replace(true) {
            // SAFETY: 通知与主队列都在主线程，block 不会离开主线程
            unsafe { NSOperationQueue::mainQueue().addOperationWithBlock(&after_layout) };
        }
    });

    let center = NSNotificationCenter::defaultCenter();
    let close: &NSView = &views.close;
    let observers = [&*views.container, close].map(|view| {
        view.setPostsFrameChangedNotifications(true);
        // SAFETY: object 传入被观察的视图；queue 为 None 时回调在发通知的主线程同步执行
        unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(NSViewFrameDidChangeNotification),
                Some(view),
                None,
                &frame_changed,
            )
        }
    });
    let previous = TRACKED.replace(Some(TrackedWindow {
        window: Weak::new(window),
        spacing,
        observers,
    }));
    for observer in previous.iter().flat_map(|tracked| &tracked.observers) {
        // SAFETY: 传入的是注册时返回的观察者
        unsafe { center.removeObserver((**observer).as_ref()) };
    }
    Some(spacing)
}

#[cfg(target_os = "macos")]
fn place(window: &NSWindow, views: &TitlebarViews, spacing: f64, x: f64) {
    let geometry = layout(
        window.frame().size.height,
        titlebar_height(),
        views.close.frame().size.height,
        spacing,
        x,
    );
    // 位置已经正确时不写 frame，免得引起多余的重绘
    let mut container_frame = views.container.frame();
    if container_frame.size.height != geometry.container_height
        || container_frame.origin.y != geometry.container_origin_y
    {
        container_frame.size.height = geometry.container_height;
        container_frame.origin.y = geometry.container_origin_y;
        views.container.setFrame(container_frame);
    }

    let buttons = [&views.close, &views.minimize, &views.zoom];
    for (button, button_x) in buttons.into_iter().zip(geometry.button_x) {
        let mut origin = button.frame().origin;
        if origin.x == button_x && origin.y == geometry.button_y {
            continue;
        }
        origin.x = button_x;
        origin.y = geometry.button_y;
        button.setFrameOrigin(origin);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn apply<R: tauri::Runtime>(_window: &tauri::WebviewWindow<R>, _x: f64) {}

#[cfg(test)]
mod tests {
    use super::{layout, set_titlebar_height, system_spacing, DEFAULT_TITLEBAR_HEIGHT};

    #[test]
    fn buttons_are_centred_in_the_custom_titlebar() {
        let geometry = layout(800.0, 52.0, 14.0, 20.0, 20.0);
        assert_eq!(geometry.container_height, 52.0);
        assert_eq!(geometry.container_origin_y, 748.0);
        assert_eq!(geometry.button_y, 19.0);
        // 按钮中线 = 顶栏中线
        assert_eq!(geometry.button_y + 14.0 / 2.0, 52.0 / 2.0);
        assert_eq!(geometry.button_x, [20.0, 40.0, 60.0]);
    }

    #[test]
    fn layout_follows_a_scaled_titlebar_and_keeps_system_spacing() {
        let geometry = layout(600.0, 65.0, 16.0, 23.0, 20.0);
        assert_eq!(
            geometry.container_origin_y + geometry.container_height,
            600.0
        );
        assert_eq!(geometry.button_x[2] - geometry.button_x[1], 23.0);
        assert!((geometry.button_y + 8.0 - 32.5).abs() <= 0.5);
    }

    #[test]
    fn spacing_is_only_measured_from_a_finished_titlebar_layout() {
        assert_eq!(system_spacing(9.0, 29.0, 14.0), Some(20.0));
        assert_eq!(system_spacing(9.0, 32.0, 14.0), Some(23.0));
        assert_eq!(system_spacing(0.0, 0.0, 0.0), None);
        assert_eq!(system_spacing(20.0, 29.0, 14.0), None);
    }

    #[test]
    fn invalid_titlebar_heights_fall_back_to_the_default() {
        assert_eq!(set_titlebar_height(f64::NAN), DEFAULT_TITLEBAR_HEIGHT);
        assert_eq!(set_titlebar_height(5.0), DEFAULT_TITLEBAR_HEIGHT);
        assert_eq!(set_titlebar_height(65.0), 65.0);
        set_titlebar_height(DEFAULT_TITLEBAR_HEIGHT);
    }
}
