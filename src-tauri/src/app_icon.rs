//! 应用图标：和手机端相同的几款预设，在设置里选。
//!
//! 能在运行时更换的只有程序自己画的部分：macOS 程序坞、Windows 与 X11 的窗口和任务栏、
//! 非 macOS 的托盘。安装包里的图标不动（改动会破坏签名），所以没有运行时的程序坞、
//! 固定在任务栏上的快捷方式仍是经典图标；Wayland 由桌面文件决定窗口图标，也换不了

use parking_lot::Mutex;
use tauri::{AppHandle, WebviewWindow};

pub const CLASSIC: &str = "classic";

/// 正在使用的图标；窗口从托盘重建时按它恢复
static CURRENT: Mutex<&'static str> = Mutex::new(CLASSIC);

/// macOS 程序坞不裁剪运行时设置的图片，用的是按系统图标网格留好边距的版本
macro_rules! presets {
    ($($id:literal),+ $(,)?) => {
        /// 经典图标就是安装包自带的那个，没有单独的图片
        pub const IDS: &[&str] = &[CLASSIC, $($id),+];

        fn png(id: &str) -> Option<&'static [u8]> {
            match id {
                $(
                    #[cfg(target_os = "macos")]
                    $id => Some(include_bytes!(concat!("../icons/presets/macos/", $id, ".png"))),
                    #[cfg(not(target_os = "macos"))]
                    $id => Some(include_bytes!(concat!("../icons/presets/", $id, ".png"))),
                )+
                _ => None,
            }
        }
    };
}
presets!("sakura", "minimal", "wave", "ribbon", "gold", "vinyl", "cassette", "ink");

/// 认不出的名字（来自更新的版本或改坏的配置）按经典处理
pub fn known(id: &str) -> &'static str {
    IDS.iter().find(|known| **known == id).unwrap_or(&CLASSIC)
}

/// 启动和保存设置时调用；没有变化就不打扰窗口系统
pub fn apply(app: &AppHandle, id: &str) {
    let id = known(id);
    if std::mem::replace(&mut *CURRENT.lock(), id) == id {
        return;
    }
    let handle = app.clone();
    if let Err(error) = app.run_on_main_thread(move || show(&handle, id)) {
        log::warn!(target: "window", "app icon not changed: {error}");
    }
}

fn show(app: &AppHandle, id: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = app;
        macos::set_dock_icon(png(id));
    }
    #[cfg(not(target_os = "macos"))]
    {
        use tauri::Manager;
        if let Some(window) = app.get_webview_window("main") {
            set_window_icon(&window, id);
        }
        crate::commands::tray_cmd::set_icon(app, image(app, id));
    }
}

/// 主窗口每次建好后调用：新窗口带的是安装包里的图标。程序坞图标属于整个程序，不用恢复
pub fn restore(window: &WebviewWindow) {
    #[cfg(target_os = "macos")]
    let _ = window;
    #[cfg(not(target_os = "macos"))]
    {
        let id = *CURRENT.lock();
        if id != CLASSIC {
            set_window_icon(window, id);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn image(app: &AppHandle, id: &str) -> Option<tauri::image::Image<'static>> {
    match png(id) {
        Some(bytes) => tauri::image::Image::from_bytes(bytes)
            .inspect_err(|error| log::warn!(target: "window", "app icon {id} not decoded: {error}"))
            .ok(),
        None => app
            .default_window_icon()
            .cloned()
            .map(tauri::image::Image::to_owned),
    }
}

#[cfg(not(target_os = "macos"))]
fn set_window_icon(window: &WebviewWindow, id: &str) {
    use tauri::Manager;
    let Some(icon) = image(window.app_handle(), id) else {
        return;
    };
    if let Err(error) = window.set_icon(icon) {
        log::warn!(target: "window", "window icon not changed: {error}");
    }
    #[cfg(windows)]
    windows_taskbar::set(window, png(id));
}

#[cfg(target_os = "macos")]
mod macos {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    /// 传 None 恢复安装包自带的图标
    pub fn set_dock_icon(png: Option<&'static [u8]>) {
        let Some(main_thread) = MainThreadMarker::new() else {
            return;
        };
        let image = png
            .and_then(|bytes| NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(bytes)));
        // SAFETY: 在主线程调用；图片由 AppKit 持有，传空值是文档写明的恢复方式
        unsafe {
            NSApplication::sharedApplication(main_thread).setApplicationIconImage(image.as_deref())
        };
    }
}

/// Tauri 的 `set_icon` 在 Windows 上只换标题栏用的小图标；任务栏和 Alt+Tab 读的是大图标，要自己发
#[cfg(windows)]
mod windows_taskbar {
    use std::cell::Cell;

    use tauri::WebviewWindow;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, DestroyIcon, SendMessageW, HICON, ICON_BIG, LR_DEFAULTCOLOR,
        WM_SETICON,
    };

    const SIZE: i32 = 256;
    /// 图标资源的格式版本，系统只接受这个值
    const RESOURCE_VERSION: u32 = 0x0003_0000;

    thread_local! {
        /// 窗口不会接管图标，换下来之前要一直留着
        static SHOWN: Cell<Option<HICON>> = const { Cell::new(None) };
    }

    /// 传 None 时窗口没有自己的大图标，任务栏改用程序文件里的
    pub fn set(window: &WebviewWindow, png: Option<&'static [u8]>) {
        let Ok(handle) = window.hwnd() else {
            return;
        };
        // SAFETY: 图标资源可以直接是 PNG 数据；句柄由系统新建，失败时返回错误
        let icon = png.and_then(|bytes| unsafe {
            CreateIconFromResourceEx(bytes, true, RESOURCE_VERSION, SIZE, SIZE, LR_DEFAULTCOLOR)
                .inspect_err(
                    |error| log::warn!(target: "window", "taskbar icon not created: {error}"),
                )
                .ok()
        });
        // SAFETY: 在窗口所属的主线程上发送；旧图标由本模块创建，窗口已经换到新图标
        unsafe {
            SendMessageW(
                HWND(handle.0 as isize),
                WM_SETICON,
                WPARAM(ICON_BIG as usize),
                LPARAM(icon.map_or(0, |icon| icon.0)),
            );
            if let Some(previous) = SHOWN.replace(icon) {
                let _ = DestroyIcon(previous);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_icons_fall_back_to_the_classic_one() {
        assert_eq!(known("vinyl"), "vinyl");
        for id in ["", "Vinyl", "custom", "../secret"] {
            assert_eq!(known(id), CLASSIC, "{id}");
        }
    }

    #[test]
    fn every_preset_has_a_square_picture() {
        assert!(png(CLASSIC).is_none());
        for id in IDS.iter().filter(|id| **id != CLASSIC) {
            let bytes = png(id).unwrap_or_else(|| panic!("{id} has no picture"));
            assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "{id}");
            assert_eq!(bytes[16..20], bytes[20..24], "{id} is not square");
        }
    }
}
