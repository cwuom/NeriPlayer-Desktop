//! 渲染线程的调度优先级（Windows）
//!
//! 独占流与共享流都靠事件驱动：设备每消耗完一个周期就唤醒渲染线程补数据。普通优先级的线程被
//! 游戏、编译、WebView 渲染抢占就会错过截止时间，设备播出旧数据或静音，听起来就是爆音和卡顿（#83）。
//! 共享流原本应由 cpal 提升优先级，但 cpal 0.15.3 把线程 ID 当成句柄传给 `SetThreadPriority`，
//! 调用总是失败、结果又被丢掉，共享流一直跑在普通优先级。
//! 这里按微软示例把线程登记为 MMCSS 的 Pro Audio 任务，服务不可用时退回时间关键优先级

use windows::core::w;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, GetCurrentThread,
    SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};

/// 当前线程登记的优先级；必须在同一个线程上释放，MMCSS 登记随之撤销
pub(super) enum RenderPriority {
    Mmcss(HANDLE),
    TimeCritical,
    Normal,
}

impl RenderPriority {
    /// 提升调用线程的优先级。`role` 只用于日志，区分独占流与共享流
    pub(super) fn raise(role: &str) -> Self {
        let mut task_index = 0u32;
        // SAFETY: 只作用于调用线程；任务名是静态的宽字符串
        let mmcss_error =
            match unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task_index) } {
                Ok(task) => return Self::Mmcss(task),
                Err(error) => error,
            };
        // SAFETY: GetCurrentThread 返回调用线程的伪句柄，不需要关闭
        match unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) } {
            Ok(()) => {
                log::warn!(
                    target: "cpal-output",
                    "{role} render thread not registered with MMCSS ({mmcss_error}), using time-critical priority"
                );
                Self::TimeCritical
            }
            Err(error) => {
                log::warn!(
                    target: "cpal-output",
                    "{role} render thread priority unchanged: MMCSS {mmcss_error}; SetThreadPriority {error}"
                );
                Self::Normal
            }
        }
    }

    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Mmcss(_) => "mmcss-pro-audio",
            Self::TimeCritical => "time-critical",
            Self::Normal => "normal",
        }
    }
}

impl Drop for RenderPriority {
    fn drop(&mut self) {
        if let Self::Mmcss(task) = self {
            // SAFETY: 句柄来自本线程的 AvSetMmThreadCharacteristicsW
            let _ = unsafe { AvRevertMmThreadCharacteristics(*task) };
        }
    }
}
