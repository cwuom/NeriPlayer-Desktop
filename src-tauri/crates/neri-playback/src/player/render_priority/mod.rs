//! 渲染线程的调度优先级
//!
//! 输出靠设备周期驱动：每个周期渲染线程都要按时补上数据。普通优先级的线程被游戏、编译、
//! WebView 渲染抢占就会错过截止时间，设备播出旧数据或静音，听起来就是爆音和卡顿（#83）。
//! Windows 登记 MMCSS（`windows`），Linux 申请实时调度（`linux`）；macOS 的 CoreAudio 回调线程
//! 本来就是实时线程，不需要处理

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
pub(super) use linux::request_realtime;
#[cfg(target_os = "windows")]
pub(super) use windows::RenderPriority;
