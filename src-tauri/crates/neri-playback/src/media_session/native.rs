//! Windows SMTC 与 macOS Now Playing，由 souvlaki 封装

use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
};

use super::cover::normalize_cover_uri;
use super::{MediaAction, PlaybackProgress, SessionBackend, TrackMetadata};

/// 进度最多约 1s 写一次；系统按播放状态自己推算中间的进度
const PROGRESS_INTERVAL: Duration = Duration::from_millis(950);

pub(super) struct NativeSession {
    controls: MediaControls,
    last_progress: Option<Instant>,
}

impl SessionBackend for NativeSession {
    fn connect(
        window: Option<*mut std::ffi::c_void>,
        actions: Sender<MediaAction>,
    ) -> Result<Self, String> {
        let mut controls = MediaControls::new(PlatformConfig {
            dbus_name: "neri_player",
            display_name: "Neri Player",
            hwnd: window,
        })
        .map_err(|error| format!("could not create media controls: {error:?}"))?;
        controls
            .attach(move |event| {
                if let Some(action) = action_for(&event) {
                    let _ = actions.send(action);
                }
            })
            .map_err(|error| format!("could not attach the event handler: {error:?}"))?;
        Ok(Self {
            controls,
            last_progress: None,
        })
    }

    fn set_track(&mut self, track: &TrackMetadata) {
        let cover_url = track.cover_url.as_deref().and_then(normalize_cover_uri);
        let metadata = |cover_url| MediaMetadata {
            title: Some(&track.title),
            artist: Some(&track.artist),
            album: Some(&track.album),
            cover_url,
            duration: (track.duration_ms > 0).then(|| Duration::from_millis(track.duration_ms)),
        };
        #[cfg(target_os = "macos")]
        super::now_playing::change_track(cover_url.clone(), || {
            let _ = self.controls.set_metadata(metadata(None));
        });
        // Windows 上封面读取失败会让 set_metadata 提前返回、整条元数据都不提交，
        // 去掉封面再试一次，至少保证标题和歌手更新
        #[cfg(not(target_os = "macos"))]
        if let Err(error) = self.controls.set_metadata(metadata(cover_url.as_deref())) {
            if cover_url.is_some() {
                log::warn!(target: super::LOG_TARGET, "set metadata with cover failed, retrying without cover: {error:?}");
                let _ = self.controls.set_metadata(metadata(None));
            }
        }
    }

    fn set_progress(&mut self, progress: PlaybackProgress) {
        let now = Instant::now();
        if self
            .last_progress
            .is_some_and(|last| now.duration_since(last) < PROGRESS_INTERVAL)
        {
            return;
        }
        self.last_progress = Some(now);
        let position = Some(MediaPosition(Duration::from_millis(progress.position_ms)));
        self.write_playback(if progress.playing {
            MediaPlayback::Playing { progress: position }
        } else {
            MediaPlayback::Paused { progress: position }
        });
    }

    fn stop(&mut self) {
        self.last_progress = None;
        self.write_playback(MediaPlayback::Stopped);
    }
}

impl NativeSession {
    fn write_playback(&mut self, playback: MediaPlayback) {
        let write = || {
            let _ = self.controls.set_playback(playback);
        };
        #[cfg(target_os = "macos")]
        super::now_playing::update(write);
        #[cfg(not(target_os = "macos"))]
        write();
    }
}

fn action_for(event: &MediaControlEvent) -> Option<MediaAction> {
    match event {
        MediaControlEvent::Play => Some(MediaAction::Play),
        MediaControlEvent::Pause => Some(MediaAction::Pause),
        MediaControlEvent::Toggle => Some(MediaAction::Toggle),
        MediaControlEvent::Next => Some(MediaAction::Next),
        MediaControlEvent::Previous => Some(MediaAction::Previous),
        MediaControlEvent::SetPosition(position) => {
            Some(MediaAction::SeekTo(position.0.as_millis() as u64))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_events_become_actions() {
        for (event, action) in [
            (MediaControlEvent::Play, MediaAction::Play),
            (MediaControlEvent::Pause, MediaAction::Pause),
            (MediaControlEvent::Toggle, MediaAction::Toggle),
            (MediaControlEvent::Next, MediaAction::Next),
            (MediaControlEvent::Previous, MediaAction::Previous),
            (
                MediaControlEvent::SetPosition(MediaPosition(Duration::from_millis(1_500))),
                MediaAction::SeekTo(1_500),
            ),
        ] {
            assert_eq!(action_for(&event), Some(action), "{event:?}");
        }
        assert_eq!(action_for(&MediaControlEvent::Stop), None);
    }
}
