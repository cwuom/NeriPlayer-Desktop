//! 播放器状态 → 系统媒体会话。只发变化，会话后端按各平台的节奏展示

use std::time::{Duration, Instant};

use neri_lyrics_api::{PlaybackSample, Track};
use neri_playback::media_session::{
    MediaAction, MediaSessionController, PlaybackProgress, TrackMetadata,
};

use crate::state::MediaMetadataMirror;

/// 桌面环境改过音量后，隔这么久没有新的改动才把播放器音量报回去
const VOLUME_QUIET_PERIOD: Duration = Duration::from_millis(200);

pub(super) struct MediaSync {
    session: Option<MediaSessionController>,
    /// 上次发给会话的曲目，没有变化就不重复设置
    track: Option<TrackMetadata>,
    volume: VolumeSync,
}

impl MediaSync {
    pub fn new(session: Option<MediaSessionController>) -> Self {
        Self {
            session,
            track: None,
            volume: VolumeSync::default(),
        }
    }

    /// 没有曲目时也同步：桌面环境随时会读音量，不能等到开始播放
    pub fn volume(&mut self, volume: f32) {
        if let (Some(session), Some(volume)) =
            (&self.session, self.volume.report(Instant::now(), volume))
        {
            session.set_volume(volume);
        }
    }

    pub fn volume_changed_by_session(&mut self) {
        self.volume.changed_by_session(Instant::now());
    }

    pub fn playback(&mut self, metadata: Option<MediaMetadataMirror>, progress: PlaybackProgress) {
        let Some(session) = &self.session else {
            return;
        };
        if let Some(track) = metadata.and_then(track_from) {
            if self.track.as_ref() != Some(&track) {
                session.set_track(track.clone());
                self.track = Some(track);
            }
        }
        session.set_progress(progress);
    }

    pub fn stop(&mut self) {
        if self.track.take().is_none() {
            return;
        }
        if let Some(session) = &self.session {
            session.stop();
        }
    }
}

/// 界面一选歌就推来新曲目，原生端装载好之前放的仍是上一首。
/// 歌词接口要让曲目和进度属于同一首歌，装载期间继续报告上一首；装载失败时也一样
#[derive(Default)]
pub(super) struct AudibleTrack {
    shown: Option<MediaMetadataMirror>,
    position_ms: u64,
}

impl AudibleTrack {
    /// `loaded` 表示引擎装着的就是最新请求的那首
    pub fn observe(
        &mut self,
        published: Option<MediaMetadataMirror>,
        loaded: bool,
        sample: PlaybackSample,
    ) -> Option<(&MediaMetadataMirror, PlaybackSample)> {
        let moved =
            std::mem::replace(&mut self.position_ms, sample.position_ms) != sample.position_ms;
        let id = |meta: &Option<MediaMetadataMirror>| meta.as_ref().map(|meta| meta.id.clone());
        // 同一首歌改了显示的文字，不用等重新装载
        if loaded || id(&published) == id(&self.shown) {
            self.shown = published;
        }
        // 不用交叉淡化时上一首已经静音，引擎却仍算在播放，只有位置能看出来
        let playing = sample.playing && (loaded || moved);
        self.shown
            .as_ref()
            .map(|meta| (meta, PlaybackSample { playing, ..sample }))
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

fn track_from(meta: MediaMetadataMirror) -> Option<TrackMetadata> {
    (!meta.id.is_empty()).then_some(TrackMetadata {
        id: meta.id,
        title: meta.title,
        artist: meta.artist,
        album: meta.album,
        cover_url: meta.cover_url,
        duration_ms: meta.duration_ms,
    })
}

/// 曲目自带的时长有时要到起播后才知道，缺的时候用播放器读到的
pub(super) fn lyrics_track(meta: &MediaMetadataMirror, player_duration_ms: u64) -> Track {
    Track {
        id: meta.id.clone(),
        title: meta.title.clone(),
        artist: meta.artist.clone(),
        album: meta.album.clone(),
        duration_ms: if meta.duration_ms > 0 {
            meta.duration_ms
        } else {
            player_duration_ms
        },
    }
}

/// 决定何时把播放器音量报给媒体会话。
///
/// 桌面环境写入的音量在会话那边已经生效，立刻报回去可能赶在下一次写入之后才到，
/// 正在拖动的滑块就会弹回旧值；停手后再对一次账，两边撞在一起时以播放器为准
#[derive(Default)]
struct VolumeSync {
    reported: Option<f32>,
    changed_by_session: Option<Instant>,
}

impl VolumeSync {
    fn changed_by_session(&mut self, now: Instant) {
        self.reported = None;
        self.changed_by_session = Some(now);
    }

    fn report(&mut self, now: Instant, volume: f32) -> Option<f32> {
        let settling = self
            .changed_by_session
            .is_some_and(|at| now.duration_since(at) < VOLUME_QUIET_PERIOD);
        if settling || self.reported == Some(volume) {
            return None;
        }
        self.reported = Some(volume);
        Some(volume)
    }
}

/// 拖动音量条会连着来一串，播放线程一时没空时只有最后一个值还有意义；不跨过别的操作合并
pub(super) fn drop_superseded_volumes(actions: &mut Vec<MediaAction>) {
    actions.dedup_by(|next, kept| {
        let superseded = matches!(
            (&*kept, &*next),
            (MediaAction::SetVolume(_), MediaAction::SetVolume(_))
        );
        if superseded {
            std::mem::swap(kept, next);
        }
        superseded
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_player_volume_is_reported_at_startup_and_then_only_when_it_changes() {
        let now = Instant::now();
        let mut sync = VolumeSync::default();
        assert_eq!(sync.report(now, 0.4), Some(0.4));
        assert_eq!(sync.report(now, 0.4), None);
        assert_eq!(sync.report(now, 0.6), Some(0.6));
    }

    #[test]
    fn a_volume_being_dragged_by_the_desktop_is_not_echoed_until_it_settles() {
        let start = Instant::now();
        let mut sync = VolumeSync::default();
        sync.report(start, 1.0);
        for step in 0..20 {
            let now = start + Duration::from_millis(step * 50);
            sync.changed_by_session(now);
            assert_eq!(sync.report(now, 0.9 - step as f32 * 0.01), None);
        }
        let settled = start + Duration::from_millis(19 * 50) + VOLUME_QUIET_PERIOD;
        assert_eq!(sync.report(settled, 0.71), Some(0.71));
        assert_eq!(sync.report(settled, 0.71), None);
    }

    #[test]
    fn only_the_last_of_consecutive_volume_changes_is_kept() {
        let mut actions = vec![
            MediaAction::SetVolume(0.9),
            MediaAction::SetVolume(0.8),
            MediaAction::Next,
            MediaAction::Next,
            MediaAction::SetVolume(0.7),
            MediaAction::SetVolume(0.6),
            MediaAction::SetVolume(0.5),
        ];
        drop_superseded_volumes(&mut actions);
        assert_eq!(
            actions,
            [
                MediaAction::SetVolume(0.8),
                MediaAction::Next,
                MediaAction::Next,
                MediaAction::SetVolume(0.5),
            ],
        );
    }

    #[test]
    fn a_mirror_without_a_track_is_not_shown() {
        assert_eq!(track_from(MediaMetadataMirror::default()), None);
        let track = track_from(MediaMetadataMirror {
            id: "local:1".into(),
            title: "Song".into(),
            ..MediaMetadataMirror::default()
        })
        .expect("track");
        assert_eq!(
            (track.id.as_str(), track.title.as_str()),
            ("local:1", "Song")
        );
    }

    fn mirror(id: &str, title: &str) -> Option<MediaMetadataMirror> {
        Some(MediaMetadataMirror {
            id: id.into(),
            title: title.into(),
            ..MediaMetadataMirror::default()
        })
    }

    fn observed(
        audible: &mut AudibleTrack,
        published: Option<MediaMetadataMirror>,
        loaded: bool,
        position_ms: u64,
    ) -> Option<(String, bool)> {
        let sample = PlaybackSample {
            playing: true,
            position_ms,
            rate: 1.0,
        };
        audible
            .observe(published, loaded, sample)
            .map(|(meta, sample)| (meta.title.clone(), sample.playing))
    }

    #[test]
    fn a_track_is_reported_only_once_its_audio_is_loaded() {
        let mut audible = AudibleTrack::default();
        let shown = |title: &str, playing| Some((title.to_owned(), playing));
        assert_eq!(
            observed(&mut audible, mirror("a", "A"), true, 9_000),
            shown("A", true)
        );
        // 交叉淡化：上一首还在响，进度仍是它的
        assert_eq!(
            observed(&mut audible, mirror("b", "B"), false, 9_200),
            shown("A", true)
        );
        // 装载失败后上一首继续放
        assert_eq!(
            observed(&mut audible, mirror("b", "B"), false, 9_400),
            shown("A", true)
        );
        assert_eq!(
            observed(&mut audible, mirror("b", "B"), true, 0),
            shown("B", true)
        );
    }

    #[test]
    fn a_silenced_previous_track_is_reported_as_paused() {
        let mut audible = AudibleTrack::default();
        observed(&mut audible, mirror("a", "A"), true, 9_000);
        observed(&mut audible, mirror("b", "B"), false, 9_100);
        assert_eq!(
            observed(&mut audible, mirror("b", "B"), false, 9_100),
            Some(("A".to_owned(), false))
        );
    }

    #[test]
    fn reloading_the_same_track_still_follows_its_text() {
        let mut audible = AudibleTrack::default();
        observed(&mut audible, mirror("a", "A"), true, 9_000);
        assert_eq!(
            observed(&mut audible, mirror("a", "A2"), false, 9_200),
            Some(("A2".to_owned(), true))
        );
    }

    #[test]
    fn an_unknown_previous_track_is_not_named_after_the_next_one() {
        let mut audible = AudibleTrack::default();
        observed(&mut audible, mirror("a", "A"), true, 9_000);
        audible.clear();
        assert_eq!(observed(&mut audible, mirror("b", "B"), false, 9_200), None);
    }

    #[test]
    fn the_lyrics_api_describes_the_same_track_as_the_media_session() {
        let mut meta = MediaMetadataMirror {
            id: "netease:1".into(),
            title: "Song".into(),
            artist: "A / B".into(),
            album: "Album".into(),
            ..MediaMetadataMirror::default()
        };
        let track = lyrics_track(&meta, 180_000);
        let shown = track_from(meta.clone()).expect("track");
        assert_eq!(
            (track.title, track.artist, track.album),
            (shown.title, shown.artist, shown.album)
        );
        assert_eq!(track.duration_ms, 180_000);
        meta.duration_ms = 200_000;
        assert_eq!(lyrics_track(&meta, 180_000).duration_ms, 200_000);
    }
}
