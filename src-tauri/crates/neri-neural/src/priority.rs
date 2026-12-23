//! 推理线程让着播放、界面和其他程序：迟到几百毫秒没有关系

/// 线程启动时调用一次
pub fn lower_current_thread() {
    #[cfg(target_os = "linux")]
    // SAFETY: Linux 上 who 为 0 表示当前线程；失败时保持原来的优先级
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 5);
    }
    #[cfg(target_os = "windows")]
    // SAFETY: 伪句柄总是有效；失败时保持原来的优先级
    unsafe {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// macOS 按服务质量等级挑核心，`background` 时尽量用能效核心；其他平台由系统自己安排
pub fn prefer_efficiency(background: bool) {
    #[cfg(target_os = "macos")]
    // SAFETY: 只影响当前线程；失败时保持原来的等级
    unsafe {
        let class = if background {
            libc::qos_class_t::QOS_CLASS_UTILITY
        } else {
            libc::qos_class_t::QOS_CLASS_USER_INITIATED
        };
        libc::pthread_set_qos_class_self_np(class, 0);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = background;
}
