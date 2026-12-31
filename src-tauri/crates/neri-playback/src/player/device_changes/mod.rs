//! 输出设备何时该重新检查一遍。
//!
//! macOS 与 Windows 由系统在设备变化时通知：拔下耳机要马上停住，不能等下一次轮询，
//! 那段时间声音会从扬声器放出来；Windows 上枚举一次设备要两三百毫秒，也不该每两秒来一次。
//! 有通知时轮询只用来兜底。Linux 没有统一的通知（ALSA 直连、PipeWire、PulseAudio 各不相同），仍靠轮询

#[cfg(target_os = "macos")]
#[path = "coreaudio.rs"]
mod system;
#[cfg(target_os = "windows")]
#[path = "wasapi.rs"]
mod system;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod system {
    /// 没有实现，也就建不出实例
    pub enum Subscription {}

    pub fn subscribe(_notify: impl Fn() + Send + Sync + 'static) -> Result<Subscription, String> {
        Err("not available on this platform".to_string())
    }
}

use std::sync::mpsc;
use std::time::Duration;

/// 没有系统通知、正在出声时的轮询间隔
const POLL_WHILE_PLAYING: Duration = Duration::from_secs(2);
/// 没有系统通知、没在出声，或者有通知、正在出声时的轮询间隔
const POLL_AS_FALLBACK: Duration = Duration::from_secs(15);
/// 有系统通知、没在出声时几乎不必轮询：恢复播放会立即检查一遍
const POLL_WHILE_IDLE: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WatchEvent {
    /// 开始出声或停下
    Playing(bool),
    /// 系统通知设备有变化
    DevicesChanged,
}

/// 由控制线程持有：丢弃后取消系统通知，监视线程也随之退出
pub(super) struct OutputDeviceWatch {
    events: mpsc::Sender<WatchEvent>,
    /// 是否在接收系统通知
    subscription: Option<system::Subscription>,
}

impl OutputDeviceWatch {
    pub(super) fn new() -> (Self, mpsc::Receiver<WatchEvent>) {
        let (events, receiver) = mpsc::channel();
        let notify = events.clone();
        let subscription = system::subscribe(move || {
            let _ = notify.send(WatchEvent::DevicesChanged);
        });
        let subscription = match subscription {
            Ok(subscription) => Some(subscription),
            Err(error) => {
                if cfg!(any(target_os = "macos", target_os = "windows")) {
                    log::warn!(target: "cpal-output", "no output device notifications, polling instead: {error}");
                }
                None
            }
        };
        let watch = Self {
            events,
            subscription,
        };
        (watch, receiver)
    }

    pub(super) fn schedule(&self) -> PollSchedule {
        PollSchedule::new(self.subscription.is_some())
    }

    pub(super) fn set_playing(&self, playing: bool) {
        let _ = self.events.send(WatchEvent::Playing(playing));
    }
}

/// 监视线程据此决定何时枚举设备
pub(super) struct PollSchedule {
    notified: bool,
    pub(super) playing: bool,
    /// 停过（哪怕很快又恢复）。暂停期间拔掉的设备不算恢复后刚拔出，由监视线程读过后清掉
    pub(super) went_inactive: bool,
}

impl PollSchedule {
    pub(super) fn new(notified: bool) -> Self {
        Self {
            notified,
            playing: false,
            went_inactive: false,
        }
    }

    fn interval(&self) -> Duration {
        match (self.notified, self.playing) {
            (false, true) => POLL_WHILE_PLAYING,
            (true, false) => POLL_WHILE_IDLE,
            _ => POLL_AS_FALLBACK,
        }
    }

    /// 等到该检查设备时返回 true，控制线程已退出时返回 false
    pub(super) fn wait(&mut self, events: &mpsc::Receiver<WatchEvent>) -> bool {
        let mut due = false;
        loop {
            // 一次插拔会连着来好几条通知：排着的一起收下，只检查一遍
            let event = if due {
                match events.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => return true,
                    Err(mpsc::TryRecvError::Disconnected) => return false,
                }
            } else {
                match events.recv_timeout(self.interval()) {
                    Ok(event) => event,
                    Err(mpsc::RecvTimeoutError::Timeout) => return true,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return false,
                }
            };
            match event {
                WatchEvent::DevicesChanged => due = true,
                WatchEvent::Playing(playing) => {
                    self.went_inactive |= !playing;
                    // 状态变化直接唤醒，不需要另设空闲 tick；恢复播放时立即检查设备
                    due |= playing && !self.playing;
                    self.playing = playing;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queued(events: &[WatchEvent]) -> (mpsc::Sender<WatchEvent>, mpsc::Receiver<WatchEvent>) {
        let (sender, receiver) = mpsc::channel();
        for event in events {
            sender.send(*event).unwrap();
        }
        (sender, receiver)
    }

    #[test]
    fn playback_start_checks_the_devices_after_idle_updates() {
        let (_sender, receiver) = queued(&[
            WatchEvent::Playing(false),
            WatchEvent::Playing(false),
            WatchEvent::Playing(true),
        ]);
        let mut schedule = PollSchedule::new(false);
        assert!(schedule.wait(&receiver));
        assert!(schedule.playing);
        assert!(schedule.went_inactive);
    }

    #[test]
    fn pausing_or_repeated_updates_do_not_check_the_devices() {
        let (sender, receiver) = queued(&[WatchEvent::Playing(true), WatchEvent::Playing(false)]);
        drop(sender);
        let mut schedule = PollSchedule::new(false);
        schedule.playing = true;
        assert!(!schedule.wait(&receiver));
        assert!(!schedule.playing);
        assert!(schedule.went_inactive);
    }

    #[test]
    fn the_watch_ends_with_the_controller() {
        let (sender, receiver) = queued(&[]);
        drop(sender);
        let mut schedule = PollSchedule::new(true);
        assert!(!schedule.wait(&receiver));
        assert!(!schedule.went_inactive);
    }

    #[test]
    fn a_burst_of_notifications_is_one_check() {
        let (_sender, receiver) = queued(&[
            WatchEvent::DevicesChanged,
            WatchEvent::Playing(false),
            WatchEvent::DevicesChanged,
            WatchEvent::DevicesChanged,
        ]);
        let mut schedule = PollSchedule::new(true);
        schedule.playing = true;
        assert!(schedule.wait(&receiver));
        assert!(receiver.try_recv().is_err());
        assert!(!schedule.playing);
        assert!(schedule.went_inactive);
    }

    #[test]
    fn notifications_make_frequent_polling_unnecessary() {
        let interval = |notified, playing| {
            let mut schedule = PollSchedule::new(notified);
            schedule.playing = playing;
            schedule.interval()
        };
        assert_eq!(interval(false, true), POLL_WHILE_PLAYING);
        assert_eq!(interval(false, false), POLL_AS_FALLBACK);
        assert_eq!(interval(true, true), POLL_AS_FALLBACK);
        assert_eq!(interval(true, false), POLL_WHILE_IDLE);
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn the_system_accepts_and_releases_a_subscription() {
        for _ in 0..3 {
            drop(system::subscribe(|| {}).expect("device notifications"));
        }
    }
}
