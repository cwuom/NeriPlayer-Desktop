//! 红绿灯在真实 AppKit 窗口里的摆放回归。NSWindow 只能在主线程创建，所以不用默认测试框架

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    macos::buttons_keep_their_spacing_when_the_title_changes();
    macos::a_rebuilt_window_is_watched_again();
    println!("macos_traffic_lights: ok");
}

#[cfg(target_os = "macos")]
mod macos {
    use neri_player_desktop::macos_traffic_lights::{align, set_titlebar_height};
    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSBackingStoreType, NSButton, NSView, NSWindow, NSWindowButton, NSWindowStyleMask,
    };
    use objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString};

    const X: f64 = 20.0;
    const TITLEBAR: f64 = 68.0;

    fn window() -> Retained<NSWindow> {
        let mtm = MainThreadMarker::new().expect("main thread");
        let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1280.0, 800.0));
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::Resizable
            | NSWindowStyleMask::FullSizeContentView;
        // SAFETY: 在主线程创建，窗口由 Retained 持有，关闭时不额外释放
        let window = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect,
                style,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window
        };
        window.setTitlebarAppearsTransparent(true);
        window
    }

    fn buttons(window: &NSWindow) -> [Retained<NSButton>; 3] {
        [
            NSWindowButton::CloseButton,
            NSWindowButton::MiniaturizeButton,
            NSWindowButton::ZoomButton,
        ]
        .map(|button| window.standardWindowButton(button).expect("window button"))
    }

    fn positions(window: &NSWindow) -> [f64; 3] {
        buttons(window).map(|button| button.frame().origin.x)
    }

    fn spin() {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.05));
    }

    /// tao 0.37 与 wry 0.57 的 `inset_traffic_lights`，改标题或重绘时调用。关闭按钮的位置在
    /// 移动容器之前读，最小化按钮的位置在之后读，读写顺序必须照搬才能复现
    fn library_inset(window: &NSWindow) {
        let [close, minimize, zoom] = buttons(window);
        // SAFETY: 只读取视图层级
        let container = unsafe { close.superview().and_then(|view| view.superview()) };
        let container: Retained<NSView> = container.expect("titlebar container");
        let close_rect = close.frame();
        let height = close_rect.size.height + X;
        let mut rect = container.frame();
        rect.size.height = height;
        rect.origin.y = window.frame().size.height - height;
        container.setFrame(rect);
        let spacing = minimize.frame().origin.x - close_rect.origin.x;
        for (index, button) in [close, minimize, zoom].iter().enumerate() {
            let mut origin = button.frame().origin;
            origin.x = X + index as f64 * spacing;
            button.setFrameOrigin(origin);
        }
    }

    /// 系统默认间距随 macOS 与链接的 SDK 版本变化，从没动过的窗口上量
    fn expected() -> [f64; 3] {
        let [close, minimize, _] = positions(&window());
        let spacing = minimize - close;
        [X, X + spacing, X + spacing * 2.0]
    }

    fn change_title(window: &NSWindow, title: &str) {
        window.setTitle(&NSString::from_str(title));
        library_inset(window);
        spin();
    }

    fn assert_centred(window: &NSWindow) {
        let close = &buttons(window)[0];
        let frame = close.frame();
        let middle = frame.origin.y + frame.size.height / 2.0;
        assert!(
            (middle - TITLEBAR / 2.0).abs() <= 0.5,
            "button middle: {middle}"
        );
    }

    pub fn buttons_keep_their_spacing_when_the_title_changes() {
        set_titlebar_height(TITLEBAR);
        let expected = expected();
        let window = window();
        align(&window, X);
        assert_eq!(positions(&window), expected);

        for track in 0..5 {
            change_title(&window, &format!("Song {track}"));
            assert_eq!(positions(&window), expected, "after title change {track}");
            assert_centred(&window);
        }

        // 系统自己重新布局标题栏、没有任何窗口事件时，也要摆回来
        window.setTitle(&NSString::from_str("Relayout"));
        spin();
        assert_eq!(positions(&window), expected, "after a system relayout");
        assert_centred(&window);

        window.setContentSize(NSSize::new(1000.0, 700.0));
        spin();
        assert_eq!(positions(&window), expected, "after a resize");
        assert_centred(&window);
    }

    pub fn a_rebuilt_window_is_watched_again() {
        let expected = expected();
        for _ in 0..2 {
            let window = window();
            align(&window, X);
            window.setTitle(&NSString::from_str("Rebuilt"));
            spin();
            assert_eq!(positions(&window), expected);
            assert_centred(&window);
            window.close();
        }
    }
}
