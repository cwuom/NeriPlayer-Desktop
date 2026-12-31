//! 桌面端宿主：Tauri 命令、窗口与托盘、设置持久化、日志，以及把领域 crate 需要的
//! 宿主能力（事件出口、WebView 令牌、同步状态存储、异步运行时）接到 Tauri 上。
//! 业务逻辑位于 crates/ 下的 neri-* crate

/// 可以在设置里更换的应用图标
pub mod app_icon;
/// 应用运行期的窗口与退出事件（收进托盘、退出前落盘、红绿灯复位）
pub mod app_lifecycle;
/// 页面能直接读哪些文件夹里的封面
pub mod asset_scope;
pub mod auth;
pub mod commands;
pub mod events;
/// 前端可调用的命令注册表与按窗口放行的 IPC 护栏
pub mod ipc_registry;
pub mod lan;
/// Linux WebKitGTK/NVIDIA 图形兼容（启动前设置环境变量）。
/// Linux WebKitGTK/NVIDIA graphics compatibility (sets env vars before startup).
#[cfg(target_os = "linux")]
pub mod linux_graphics;
/// Linux 高刷新率：解开 WebKitGTK/GTK3 的 60fps 上限；开关读写与平台无关。
pub mod linux_high_refresh;
/// WebKitGTK 2.54 Skia 合成器闪烁规避；决策逻辑与平台无关，便于单测。
pub mod linux_webkit_compositor;
pub mod logging;
/// macOS 红绿灯在 AppKit 重新布局后复位到配置位置
pub mod macos_traffic_lights;
/// 模组：隔离运行的脚本和它们能做的事
pub mod mods;
/// 全局鼠标快捷键：Windows 低级鼠标钩子
pub mod mouse_hook;
pub mod platform_webview;
/// 播放心跳：位置、电平、媒体会话与曲终检测
pub mod playback_ticker;
pub mod settings;
/// 启动失败时的可见提示与主窗口兜底显示
pub mod startup;
pub mod state;
pub mod sync_state;
/// Windows 任务栏缩略图工具栏（上一首 / 播放暂停 / 下一首）
pub mod taskbar_thumbbar;
pub mod webview_args;
/// 主窗口标题跟随当前歌曲，任务栏和窗口列表直接显示在放什么
pub mod window_title;
