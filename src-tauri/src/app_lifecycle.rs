//! 应用运行期的窗口与退出事件：关闭主窗口收进托盘、退出前落盘轮换的 Cookie、
//! macOS 红绿灯复位、主窗口销毁时收尾子窗口

use tauri::{AppHandle, Manager, RunEvent, WindowEvent};

use crate::commands::{auth_cmd, desktop_lyrics_cmd, tray_cmd};
use crate::state::AppState;

/// 交给 `tauri::App::run` 的事件处理
pub fn handle_run_event(app: &AppHandle, event: RunEvent) {
    match event {
        // 窗口与 setup 都已成功，之后的致命错误不再算启动失败
        RunEvent::Ready => crate::startup::mark_started(),
        // 轻量模式释放主窗口后没有窗口了，Tauri 会自动请求退出；播放还在继续，不能退
        RunEvent::ExitRequested {
            code: None, api, ..
        } if tray_cmd::lightweight::prevent_implicit_exit() => api.prevent_exit(),
        RunEvent::ExitRequested { code, .. } => {
            if code == Some(tauri::RESTART_EXIT_CODE) {
                crate::startup::autostart::before_restart(app);
            }
            save_rotated_cookies(app);
        }
        // Windows 注销、关机由系统结束进程，没有 ExitRequested，也来不及等页面
        RunEvent::Exit => {
            tray_cmd::quit::flush_before_forced_exit(app);
            save_rotated_cookies(app)
        }
        RunEvent::WindowEvent { label, event, .. } if label == "main" => {
            handle_main_window_event(app, event)
        }
        // 主窗口收进托盘后点 Dock 图标恢复
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => tray_cmd::show_main_window(app),
        _ => {}
    }
}

/// 退出前 flush 一次轮转 Cookie：60s 定时器之外，退出前最后一窗口的
/// Set-Cookie 轮换令牌若不落盘，下次启动会重放旧令牌导致偶发掉登录（AU-05）
fn save_rotated_cookies(app: &AppHandle) {
    static SAVED: std::sync::Once = std::sync::Once::new();
    SAVED.call_once(|| {
        let state = app.state::<AppState>();
        auth_cmd::persist_rotated_cookies(app, state.inner());
    });
}

fn handle_main_window_event(app: &AppHandle, event: WindowEvent) {
    match event {
        // 关闭主窗口 = 收进托盘，播放继续；是否改为退出由前端按设置决定（quit_app）。
        // 没有托盘时不拦截：前端挂上后由它走退出流程（tray_available），没挂上就直接关窗退出。
        // prevent_close 在 GTK 层真正取消 delete-event，不会重发；前端若在 JS 侧
        // hide()/close() 回退会与平台关闭状态互扰，在 WebKitGTK 下造成
        // CloseRequested 死循环并拖垮 GPU 上下文。桌面歌词、托盘面板照常关闭销毁
        WindowEvent::CloseRequested { api, .. } if tray_cmd::is_available() => {
            api.prevent_close();
            tray_cmd::hide_main_window(app);
        }
        WindowEvent::Focused(true) => {
            reapply_traffic_lights(app);
            tray_cmd::main_window_focused(app)
        }
        // AppKit 在改尺寸、换屏、切换外观后会把红绿灯放回默认位置
        #[cfg(target_os = "macos")]
        WindowEvent::Resized(_)
        | WindowEvent::ScaleFactorChanged { .. }
        | WindowEvent::ThemeChanged(_)
        | WindowEvent::Focused(false) => reapply_traffic_lights(app),
        WindowEvent::Destroyed => {
            if let Some(service) = crate::mods::service() {
                service.bridge.disconnect();
            }
            // 轻量模式主动释放的窗口之后还会重建
            if tray_cmd::lightweight::destroyed(app) {
                return;
            }
            // 主窗口销毁时一并关闭桌面歌词窗口与托盘面板
            for child in [desktop_lyrics_cmd::WINDOW_LABEL, tray_cmd::POPUP_LABEL] {
                if let Some(window) = app.get_webview_window(child) {
                    let _ = window.close();
                }
            }
        }
        _ => {}
    }
}

/// 把主窗口红绿灯重新摆回 tauri.conf.json 里配置的位置（非 macOS 为空操作）
fn reapply_traffic_lights(app: &AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if let Some((x, _)) = crate::macos_traffic_lights::configured_position(app) {
        crate::macos_traffic_lights::apply(&window, x);
    }
}

#[cfg(test)]
mod tests {
    /// macOS 14+ 的 WKWebView 默认在窗口隐藏后挂起整个页面进程：收进托盘时前端计时器全停，
    /// 挂起久了再显示窗口会停在一片背景色上。主窗口必须关掉这项挂起，帧循环已按
    /// document.hidden 自行暂停，不会因此空转
    #[test]
    fn main_window_is_not_suspended_while_hidden() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri.conf.json");
        let windows = config["app"]["windows"].as_array().expect("windows");
        let main = windows
            .iter()
            .find(|window| window["label"].as_str().unwrap_or("main") == "main")
            .expect("main window");
        assert_eq!(main["backgroundThrottling"], "disabled");
    }
}
