//! Linux MPRIS（<https://specifications.freedesktop.org/mpris-spec/latest/>）
//!
//! 直接用 zbus 实现，不经 souvlaki：它的 D-Bus 线程空闲时每次最多阻塞一秒才处理一条更新，
//! 音量、曲目和状态都会迟到，拖动音量条还会弹回旧值（#148）；它也不发 `Seeked`、不提供
//! `DesktopEntry`，桌面环境的进度条和应用图标都对不上。
//!
//! 由桌面环境改的音量在这里立即生效并回报（zbus 在 setter 返回后发 `PropertiesChanged`），
//! 同时作为 [`MediaAction::SetVolume`] 交给播放器；播放器自己改的音量经 `set_volume` 通知桌面环境。

mod timeline;

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::time::Instant;

use zbus::blocking::connection::Builder;
use zbus::blocking::object_server::InterfaceRef;
use zbus::blocking::Connection;
use zbus::fdo::RequestNameReply;
use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, Value};

use self::timeline::{Change, Timeline};
use super::cover::normalize_cover_uri;
use super::{MediaAction, PlaybackProgress, SessionBackend, TrackMetadata, LOG_TARGET};

/// Flatpak 清单的 `--own-name` 与 AppStream 元数据都写着这个名字，改名要一起改
const BUS_NAME: &str = "org.mpris.MediaPlayer2.neri_player";
const OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
const TRACK_PATH_PREFIX: &str = "/moe/ouom/neriplayer/track";
const IDENTITY: &str = "NeriPlayer";
/// deb、rpm 与 AppImage 里 desktop 文件的名字（不含扩展名），由 Tauri 按 productName 生成
const DESKTOP_ENTRY: &str = "NeriPlayer";

pub(super) struct Mpris {
    player: InterfaceRef<Player>,
    /// 连接断开后总线名随之释放，要与会话同寿命
    _connection: Connection,
}

impl SessionBackend for Mpris {
    fn connect(
        _window: Option<*mut std::ffi::c_void>,
        actions: Sender<MediaAction>,
    ) -> Result<Self, String> {
        let describe = |error: zbus::Error| error.to_string();
        let session = Builder::session()
            .and_then(|builder| Self::serve(builder, actions))
            .map_err(describe)?;
        // 接口先挂好再申请名字，桌面环境看到名字时属性已经可读。不带 DoNotQueue：应用内重启时
        // 旧进程可能还占着名字，排队等它退出，不能让新进程一直没有媒体会话
        let reply = session
            ._connection
            .request_name_with_flags(BUS_NAME, Default::default())
            .map_err(describe)?;
        if reply == RequestNameReply::InQueue {
            log::info!(target: LOG_TARGET, "{BUS_NAME} is still owned, waiting for it to be released");
        }
        Ok(session)
    }

    fn set_track(&mut self, track: &TrackMetadata) {
        self.update(|player, emitter| {
            player.load(track, Instant::now());
            zbus::block_on(player.metadata_changed(emitter))
        });
    }

    fn set_progress(&mut self, progress: PlaybackProgress) {
        self.update(|player, emitter| {
            let (status_changed, change) = player.observe(progress, Instant::now());
            zbus::block_on(async {
                if status_changed {
                    player.playback_status_changed(emitter).await?;
                }
                if change.rate {
                    player.rate_changed(emitter).await?;
                    player.minimum_rate_changed(emitter).await?;
                    player.maximum_rate_changed(emitter).await?;
                }
                if let Some(position) = change.seeked {
                    Player::seeked(emitter, position).await?;
                }
                Ok(())
            })
        });
    }

    fn set_volume(&mut self, volume: f32) {
        self.update(|player, emitter| {
            let volume = normalize_volume(f64::from(volume));
            if player.volume == volume {
                return Ok(());
            }
            player.volume = volume;
            zbus::block_on(player.volume_changed(emitter))
        });
    }

    fn stop(&mut self) {
        self.update(|player, emitter| {
            if player.status == PlaybackStatus::Stopped {
                return Ok(());
            }
            player.status = PlaybackStatus::Stopped;
            player.timeline.stop(Instant::now());
            zbus::block_on(player.playback_status_changed(emitter))
        });
    }
}

impl Mpris {
    fn serve(builder: Builder<'_>, actions: Sender<MediaAction>) -> zbus::Result<Self> {
        let application = Application {
            actions: actions.clone(),
            desktop_entry: desktop_entry(neri_common::flatpak::app_id()),
        };
        let connection = builder
            .serve_at(OBJECT_PATH, application)?
            .serve_at(OBJECT_PATH, Player::new(actions, Instant::now()))?
            .build()?;
        let player = connection.object_server().interface(OBJECT_PATH)?;
        Ok(Self {
            player,
            _connection: connection,
        })
    }

    /// 改状态并通知客户端。通知发不出去（会话总线已断开）不影响播放
    fn update(&self, apply: impl FnOnce(&mut Player, &SignalEmitter<'static>) -> zbus::Result<()>) {
        let result = apply(&mut self.player.get_mut(), self.player.signal_emitter());
        if let Err(error) = result {
            log::debug!(target: LOG_TARGET, "could not notify MPRIS clients: {error}");
        }
    }
}

/// Flatpak 只导出以应用 ID 命名的 desktop 文件
fn desktop_entry(flatpak_id: Option<String>) -> String {
    flatpak_id.unwrap_or_else(|| DESKTOP_ENTRY.into())
}

/// 收进 0–1 并去掉多余的精度：播放器用 f32 存音量，直接转成 f64 会把 0.3 报成 0.30000001192…，
/// 与桌面环境刚写进来的值对不上
fn normalize_volume(volume: f64) -> f64 {
    (volume.clamp(0.0, 1.0) * 1e4).round() / 1e4
}

struct Application {
    actions: Sender<MediaAction>,
    desktop_entry: String,
}

#[interface(name = "org.mpris.MediaPlayer2")]
impl Application {
    fn raise(&self) {
        let _ = self.actions.send(MediaAction::Raise);
    }

    fn quit(&self) {
        let _ = self.actions.send(MediaAction::Quit);
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn can_quit(&self) -> bool {
        true
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn can_raise(&self) -> bool {
        true
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn has_track_list(&self) -> bool {
        false
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn identity(&self) -> &str {
        IDENTITY
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn desktop_entry(&self) -> &str {
        &self.desktop_entry
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn supported_uri_schemes(&self) -> Vec<String> {
        Vec::new()
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn supported_mime_types(&self) -> Vec<String> {
        Vec::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaybackStatus {
    Playing,
    Paused,
    Stopped,
}

struct Track {
    id: OwnedObjectPath,
    metadata: TrackMetadata,
    length_us: Option<i64>,
}

struct Player {
    actions: Sender<MediaAction>,
    status: PlaybackStatus,
    timeline: Timeline,
    track: Option<Track>,
    /// 给曲目编号当 trackid：应用内的 ID 带有 D-Bus 对象路径不允许的字符
    tracks_loaded: u64,
    volume: f64,
}

impl Player {
    fn new(actions: Sender<MediaAction>, now: Instant) -> Self {
        Self {
            actions,
            status: PlaybackStatus::Stopped,
            timeline: Timeline::new(now),
            track: None,
            tracks_loaded: 0,
            volume: 1.0,
        }
    }

    fn act(&self, action: MediaAction) {
        let _ = self.actions.send(action);
    }

    fn load(&mut self, metadata: &TrackMetadata, now: Instant) {
        let length_us = i64::try_from(metadata.duration_ms)
            .ok()
            .filter(|&duration| duration > 0)
            .and_then(|duration| duration.checked_mul(1_000));
        if let Some(track) = &mut self.track {
            if track.metadata.id == metadata.id {
                track.metadata = metadata.clone();
                track.length_us = length_us;
                return;
            }
        }
        self.tracks_loaded += 1;
        let id = ObjectPath::try_from(format!("{TRACK_PATH_PREFIX}/{}", self.tracks_loaded))
            .expect("track path only contains ASCII letters, digits and slashes")
            .into();
        self.track = Some(Track {
            id,
            length_us,
            metadata: metadata.clone(),
        });
        self.timeline.restart(now);
    }

    /// 返回播放状态变没变，以及进度条要怎么通知
    fn observe(&mut self, progress: PlaybackProgress, now: Instant) -> (bool, Change) {
        let position_us =
            i64::try_from(progress.position_ms.saturating_mul(1_000)).unwrap_or(i64::MAX);
        let change = self
            .timeline
            .observe(now, progress.playing, position_us, progress.rate);
        let status = if progress.playing {
            PlaybackStatus::Playing
        } else {
            PlaybackStatus::Paused
        };
        let previous = std::mem::replace(&mut self.status, status);
        (status != previous, change)
    }

    fn length_us(&self) -> Option<i64> {
        self.track.as_ref().and_then(|track| track.length_us)
    }

    fn position_us(&self, now: Instant) -> i64 {
        let position = self.timeline.position_at(now);
        self.length_us()
            .map_or(position, |length| position.min(length))
    }

    /// 相对拖动。规范：早于开头按 0，超过曲尾等同「下一首」
    fn seek_by(&self, offset_us: i64, now: Instant) -> MediaAction {
        let target = self.position_us(now).saturating_add(offset_us).max(0);
        if self.length_us().is_some_and(|length| target > length) {
            return MediaAction::Next;
        }
        seek_to(target)
    }

    /// 绝对拖动。规范：曲目已经换了、位置为负或超过曲尾时忽略
    fn seek_within(&self, track_id: &ObjectPath<'_>, position_us: i64) -> Option<MediaAction> {
        let track = self.track.as_ref()?;
        let in_range =
            position_us >= 0 && track.length_us.is_none_or(|length| position_us <= length);
        (track.id.as_str() == track_id.as_str() && in_range).then(|| seek_to(position_us))
    }
}

fn seek_to(position_us: i64) -> MediaAction {
    MediaAction::SeekTo(u64::try_from(position_us / 1_000).unwrap_or(0))
}

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn next(&self) {
        self.act(MediaAction::Next);
    }

    fn previous(&self) {
        self.act(MediaAction::Previous);
    }

    fn pause(&self) {
        self.act(MediaAction::Pause);
    }

    fn play_pause(&self) {
        self.act(MediaAction::Toggle);
    }

    /// 应用没有单独的停止状态，按暂停处理，键盘上的停止键才有反应
    fn stop(&self) {
        self.act(MediaAction::Pause);
    }

    fn play(&self) {
        self.act(MediaAction::Play);
    }

    fn seek(&self, offset: i64) {
        self.act(self.seek_by(offset, Instant::now()));
    }

    fn set_position(&self, track_id: ObjectPath<'_>, position: i64) {
        if let Some(action) = self.seek_within(&track_id, position) {
            self.act(action);
        }
    }

    fn open_uri(&self, _uri: &str) -> zbus::fdo::Result<()> {
        Err(zbus::fdo::Error::NotSupported(
            "opening a URI is not supported".into(),
        ))
    }

    #[zbus(signal)]
    async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

    #[zbus(property)]
    fn playback_status(&self) -> &str {
        match self.status {
            PlaybackStatus::Playing => "Playing",
            PlaybackStatus::Paused => "Paused",
            PlaybackStatus::Stopped => "Stopped",
        }
    }

    /// 只报告应用里设的倍速，让客户端按它推算进度；倍速不能从这里改
    #[zbus(property)]
    fn rate(&self) -> f64 {
        self.timeline.rate()
    }

    #[zbus(property)]
    fn set_rate(&self, _rate: f64) {}

    #[zbus(property)]
    fn minimum_rate(&self) -> f64 {
        self.timeline.rate().min(1.0)
    }

    #[zbus(property)]
    fn maximum_rate(&self) -> f64 {
        self.timeline.rate().max(1.0)
    }

    #[zbus(property)]
    fn metadata(&self) -> HashMap<&str, Value<'_>> {
        let Some(track) = &self.track else {
            return HashMap::new();
        };
        let details = &track.metadata;
        let mut entries = HashMap::from([
            ("mpris:trackid", Value::from(track.id.as_ref())),
            ("xesam:title", Value::from(details.title.as_str())),
            ("xesam:artist", Value::from(vec![details.artist.as_str()])),
            ("xesam:album", Value::from(details.album.as_str())),
        ]);
        if let Some(length) = track.length_us {
            entries.insert("mpris:length", Value::from(length));
        }
        if let Some(cover) = details.cover_url.as_deref().and_then(normalize_cover_uri) {
            entries.insert("mpris:artUrl", Value::from(cover));
        }
        entries
    }

    #[zbus(property)]
    fn volume(&self) -> f64 {
        self.volume
    }

    /// 规范：负值按 0；应用没有增益，超过 1.0 按 1.0
    #[zbus(property)]
    fn set_volume(&mut self, volume: f64) -> zbus::fdo::Result<()> {
        if !volume.is_finite() {
            return Err(zbus::fdo::Error::InvalidArgs(
                "volume must be a finite number".into(),
            ));
        }
        self.volume = normalize_volume(volume);
        self.act(MediaAction::SetVolume(self.volume));
        Ok(())
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn position(&self) -> i64 {
        self.position_us(Instant::now())
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_play(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_seek(&self) -> bool {
        true
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn can_control(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
