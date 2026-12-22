//! 系统媒体会话：把当前曲目、播放状态与音量交给桌面环境展示，并把那边的操作交回播放器
//!
//! | 平台 | 后端 | 协议 |
//! | --- | --- | --- |
//! | Linux | `mpris` | 直接在会话总线上实现 MPRIS |
//! | Windows / macOS | `native` | souvlaki 封装的 SMTC / Now Playing |
//!
//! 后端运行在自己的线程上：D-Bus 往返、SMTC 读封面都可能阻塞，不能拖慢播放心跳

mod cover;
#[cfg(target_os = "linux")]
mod mpris;
#[cfg(not(target_os = "linux"))]
mod native;
#[cfg(target_os = "macos")]
mod now_playing;

use std::sync::mpsc::{self, Receiver, Sender};

#[cfg(target_os = "linux")]
use mpris::Mpris as PlatformSession;
#[cfg(not(target_os = "linux"))]
use native::NativeSession as PlatformSession;

const THREAD_NAME: &str = "media-session";
const LOG_TARGET: &str = "media-session";

/// 桌面环境发来的操作
#[derive(Debug, Clone, PartialEq)]
pub enum MediaAction {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    /// 目标位置（毫秒）
    SeekTo(u64),
    /// 目标音量，已收进 0.0–1.0
    SetVolume(f64),
    /// 把主窗口带到前台
    Raise,
    Quit,
}

/// 会话里展示的曲目
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackMetadata {
    /// 应用内的曲目 ID；相同时只是信息有更新，不算换歌
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_url: Option<String>,
    /// 0 表示未知
    pub duration_ms: u64,
}

/// 某一刻的播放进度
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaybackProgress {
    pub playing: bool,
    pub position_ms: u64,
    /// 倍速：桌面环境据此推算两次更新之间的进度
    pub rate: f64,
}

#[derive(Debug, Clone, PartialEq)]
enum SessionUpdate {
    Track(TrackMetadata),
    Progress(PlaybackProgress),
    Volume(f32),
    Stopped,
}

/// 各平台后端。只在会话线程上调用，单次更新失败由后端自己记日志，不影响播放
trait SessionBackend: Sized {
    fn connect(
        window: Option<*mut std::ffi::c_void>,
        actions: Sender<MediaAction>,
    ) -> Result<Self, String>;
    fn set_track(&mut self, track: &TrackMetadata);
    fn set_progress(&mut self, progress: PlaybackProgress);
    /// 播放器音量变化；没有音量概念的后端沿用空实现
    fn set_volume(&mut self, _volume: f32) {}
    fn stop(&mut self);
}

/// 系统媒体会话的句柄；各个方法只投递更新，不等后端处理
pub struct MediaSessionController {
    updates: Sender<SessionUpdate>,
}

impl MediaSessionController {
    /// - `hwnd`：Windows 窗口句柄（SMTC 必需），其他平台传 None
    /// - `actions`：接收桌面环境发来的操作；会话建不起来时它会断开
    pub fn new(hwnd: Option<*mut std::ffi::c_void>, actions: Sender<MediaAction>) -> Option<Self> {
        let (updates, receiver) = mpsc::channel();
        // 裸指针不是 Send，转成整数带进线程；句柄由调用方保证与进程同寿命
        let hwnd = hwnd.map(|handle| handle as usize);
        std::thread::Builder::new()
            .name(THREAD_NAME.into())
            .spawn(move || {
                let window = hwnd.map(|handle| handle as *mut std::ffi::c_void);
                match PlatformSession::connect(window, actions) {
                    Ok(session) => {
                        log::info!(target: LOG_TARGET, "system media session ready");
                        run(session, &receiver);
                    }
                    Err(error) => {
                        log::error!(target: LOG_TARGET, "system media session unavailable: {error}");
                    }
                }
            })
            .ok()?;
        Some(Self { updates })
    }

    pub fn set_track(&self, track: TrackMetadata) {
        self.send(SessionUpdate::Track(track));
    }

    pub fn set_progress(&self, progress: PlaybackProgress) {
        self.send(SessionUpdate::Progress(progress));
    }

    pub fn set_volume(&self, volume: f32) {
        self.send(SessionUpdate::Volume(volume));
    }

    pub fn stop(&self) {
        self.send(SessionUpdate::Stopped);
    }

    /// 会话没建起来时接收端已经不在，丢弃即可
    fn send(&self, update: SessionUpdate) {
        let _ = self.updates.send(update);
    }
}

/// 没有更新时一直阻塞，不轮询；句柄释放后退出
fn run(mut session: impl SessionBackend, updates: &Receiver<SessionUpdate>) {
    while let Ok(update) = updates.recv() {
        match update {
            SessionUpdate::Track(track) => session.set_track(&track),
            SessionUpdate::Progress(progress) => session.set_progress(progress),
            SessionUpdate::Volume(volume) => session.set_volume(volume),
            SessionUpdate::Stopped => session.stop(),
        }
    }
    log::info!(target: LOG_TARGET, "system media session closed");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Recorder(Vec<SessionUpdate>);

    impl SessionBackend for &mut Recorder {
        fn connect(
            _window: Option<*mut std::ffi::c_void>,
            _actions: Sender<MediaAction>,
        ) -> Result<Self, String> {
            Err("not used".into())
        }
        fn set_track(&mut self, track: &TrackMetadata) {
            self.0.push(SessionUpdate::Track(track.clone()));
        }
        fn set_progress(&mut self, progress: PlaybackProgress) {
            self.0.push(SessionUpdate::Progress(progress));
        }
        fn set_volume(&mut self, volume: f32) {
            self.0.push(SessionUpdate::Volume(volume));
        }
        fn stop(&mut self) {
            self.0.push(SessionUpdate::Stopped);
        }
    }

    #[test]
    fn updates_reach_the_backend_in_order_until_the_controller_is_dropped() {
        let (updates, receiver) = mpsc::channel();
        let controller = MediaSessionController { updates };
        let track = TrackMetadata {
            title: "Song".into(),
            ..TrackMetadata::default()
        };
        let progress = PlaybackProgress {
            playing: true,
            position_ms: 1_500,
            rate: 1.0,
        };
        controller.set_volume(0.4);
        controller.set_track(track.clone());
        controller.set_progress(progress);
        controller.stop();
        drop(controller);

        let mut recorder = Recorder::default();
        run(&mut recorder, &receiver);
        assert_eq!(
            recorder.0,
            [
                SessionUpdate::Volume(0.4),
                SessionUpdate::Track(track),
                SessionUpdate::Progress(progress),
                SessionUpdate::Stopped,
            ],
        );
    }
}
