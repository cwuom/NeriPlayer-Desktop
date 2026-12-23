//! 电脑现在是不是在省流：系统里标了按流量计费、开了低数据模式，或者连着手机热点
//!
//! 只用来决定要不要在后台多下东西

use std::time::Duration;

use super::blocking;

/// 系统服务没有回应时最多等这么久
const TIMEOUT: Duration = Duration::from_secs(1);

/// 查不到时为空
pub(super) async fn is_metered() -> Option<bool> {
    match tokio::time::timeout(TIMEOUT, blocking(system::is_metered)).await {
        Ok(Ok(Ok(metered))) => Some(metered),
        Ok(Ok(Err(error))) => {
            log::debug!(target: "network", "network cost unknown: {error}");
            None
        }
        Ok(Err(_)) | Err(_) => None,
    }
}

/// 反复查同一台电脑。这次查不到就沿用上次的答案，一次都没查到过时当作不省流
pub(super) struct Meter<F> {
    ask: F,
    metered: bool,
}

impl<F: AsyncFn() -> Option<bool>> Meter<F> {
    pub(super) fn new(ask: F) -> Self {
        Self {
            ask,
            metered: false,
        }
    }

    pub(super) async fn is_metered(&mut self) -> bool {
        self.metered = (self.ask)().await.unwrap_or(self.metered);
        self.metered
    }

    /// 每隔 `every` 看一次，换到计费网络时返回
    pub(super) async fn until_metered(&mut self, every: Duration) {
        loop {
            tokio::time::sleep(every).await;
            if self.is_metered().await {
                return;
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::ffi::c_void;
    use std::sync::mpsc;

    use block2::{Block, RcBlock};

    type Object = *mut c_void;

    #[link(name = "Network", kind = "framework")]
    extern "C" {
        fn nw_path_monitor_create() -> Object;
        fn nw_path_monitor_set_queue(monitor: Object, queue: Object);
        fn nw_path_monitor_set_update_handler(monitor: Object, handler: &Block<dyn Fn(Object)>);
        fn nw_path_monitor_start(monitor: Object);
        fn nw_path_monitor_cancel(monitor: Object);
        fn nw_path_is_expensive(path: Object) -> bool;
        fn nw_path_is_constrained(path: Object) -> bool;
        fn nw_release(object: Object);
    }

    extern "C" {
        fn dispatch_get_global_queue(identifier: isize, flags: usize) -> Object;
    }

    /// 蜂窝网络和手机热点算「昂贵」，用户给网络开了低数据模式算「受限」
    pub fn is_metered() -> Result<bool, String> {
        let (sender, receiver) = mpsc::channel();
        let handler = RcBlock::new(move |path: Object| {
            // SAFETY: 系统在回调期间保证 path 有效
            let metered = unsafe { nw_path_is_expensive(path) || nw_path_is_constrained(path) };
            let _ = sender.send(metered);
        });
        // SAFETY: 按 Network.framework 的顺序设队列和回调再启动；回调由系统复制持有，
        // 取消后不再使用 monitor，最后放开创建时得到的那一份引用
        let monitor = unsafe {
            let monitor = nw_path_monitor_create();
            if monitor.is_null() {
                return Err("no path monitor".into());
            }
            nw_path_monitor_set_queue(monitor, dispatch_get_global_queue(0, 0));
            nw_path_monitor_set_update_handler(monitor, &handler);
            nw_path_monitor_start(monitor);
            monitor
        };
        // 启动后马上会报一次当前的网络
        let metered = receiver.recv_timeout(super::TIMEOUT);
        // SAFETY: monitor 是上面创建的，只在这里取消和放开一次
        unsafe {
            nw_path_monitor_cancel(monitor);
            nw_release(monitor);
        }
        metered.map_err(|error| error.to_string())
    }
}

#[cfg(windows)]
mod system {
    use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};

    /// 「按流量计费的连接」、漫游、超出套餐，以及系统的流量节省程序
    pub fn is_metered() -> Result<bool, String> {
        let query = || -> windows::core::Result<bool> {
            let cost = NetworkInformation::GetInternetConnectionProfile()?.GetConnectionCost()?;
            let kind = cost.NetworkCostType()?;
            Ok(kind == NetworkCostType::Fixed
                || kind == NetworkCostType::Variable
                || cost.Roaming()?
                || cost.OverDataLimit()?
                // Windows 10 1703 之前没有这一项
                || cost.BackgroundDataUsageRestricted().unwrap_or(false))
        };
        query().map_err(|error| error.to_string())
    }
}

#[cfg(target_os = "linux")]
mod system {
    use gtk::gio::{prelude::NetworkMonitorExt, NetworkMonitor};

    /// 平时问 NetworkManager，在 Flatpak 里问桌面门户，都由 GIO 选
    pub fn is_metered() -> Result<bool, String> {
        Ok(NetworkMonitor::default().is_network_metered())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_unknown_answer_keeps_the_last_known_one() {
        let answers = std::sync::Mutex::new(vec![None, Some(false), None, Some(true), None]);
        let mut meter = Meter::new(async || answers.lock().unwrap().pop().unwrap());
        for expected in [false, true, true, false, false] {
            assert_eq!(meter.is_metered().await, expected);
        }
    }

    #[tokio::test]
    async fn the_system_answers_in_time() {
        // 结果取决于这台电脑的网络，只确认问得到、不会卡住
        let answer = tokio::time::timeout(TIMEOUT * 5, blocking(system::is_metered)).await;
        assert!(answer.expect("no answer in time").is_ok());
    }
}
