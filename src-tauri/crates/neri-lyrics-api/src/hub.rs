//! 当前曲目、播放进度和歌词的最新状态，以及订阅者据以取变化的版本号

use std::collections::VecDeque;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::protocol::{
    split_artists, Identity, Lyrics, Playback, PlaybackEvent, Snapshot, TrackInfo, PROTOCOL_VERSION,
};

/// 客户端按上次的进度自己推算，误差到这里才需要校准
const DRIFT_MS: f64 = 250.0;
/// 差这么多是跳转，不是校准
const SEEK_MS: f64 = 1000.0;
/// 协议规定的偏移范围
const MAX_OFFSET_MS: i64 = 600_000;
/// 同时记着几首歌的歌词。两次心跳之间最多换几首，多出来的只会是跳过的
const MAX_KNOWN_LYRICS: usize = 8;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Track {
    /// 只用来识别切歌和对上歌词，不会原样交给外部软件
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlaybackSample {
    pub playing: bool,
    pub position_ms: u64,
    pub rate: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LyricsState {
    /// 已有歌词正文
    Ready,
    /// 正在取词
    Loading,
    /// 没有歌词
    Unavailable,
}

/// 界面推来的歌词，属于 `track_id` 这首歌
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricsUpdate {
    pub track_id: String,
    pub state: LyricsState,
    pub source: String,
    pub source_name: String,
    /// 逐字扩展 LRC，没有叠加偏移
    pub spl: String,
    /// 正值表示延后显示
    pub track_offset_ms: i64,
    pub source_offset_ms: i64,
}

/// 订阅者上次看到的版本；完整快照变了要重发快照，只有播放变了发轻量事件
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Version {
    pub revision: u64,
    pub playback_revision: u64,
}

/// 某一时刻的播放进度
#[derive(Clone, Copy)]
struct Anchor {
    sample: PlaybackSample,
    at: Instant,
    at_epoch_ms: u64,
}

impl Anchor {
    fn expected_position(&self, now: Instant) -> f64 {
        let elapsed = if self.sample.playing {
            now.saturating_duration_since(self.at).as_secs_f64() * 1000.0 * self.sample.rate
        } else {
            0.0
        };
        self.sample.position_ms as f64 + elapsed
    }
}

struct Current {
    track: Track,
    key: String,
    artists: Vec<String>,
    /// 客户端据以推算的进度：上次发出通知时的那一份
    announced: Anchor,
    /// 最近一次采样
    latest: Anchor,
}

impl Current {
    /// 给订阅者的进度：从上次通知的那一份推算到最近一次采样。
    /// 误差就是相对那一份算的，中途连上的客户端拿实际进度当起点，误差会比约定的大
    fn shared_anchor(&self) -> Anchor {
        let position_ms = self.announced.expected_position(self.latest.at).round() as u64;
        Anchor {
            sample: PlaybackSample {
                position_ms,
                ..self.announced.sample
            },
            ..self.latest
        }
    }
}

struct KnownLyrics {
    update: LyricsUpdate,
    /// 已有歌词时又在取更好的版本
    updating: bool,
}

impl KnownLyrics {
    /// 换成同一首歌新推来的内容，返回有没有变化
    fn replace(&mut self, update: LyricsUpdate) -> bool {
        // 轻量模式重建页面时会重新取词，取到之前手上这份仍然有效
        if update.state == LyricsState::Loading && self.update.state == LyricsState::Ready {
            return !std::mem::replace(&mut self.updating, true);
        }
        let was_updating = std::mem::take(&mut self.updating);
        let different = self.update != update;
        self.update = update;
        was_updating || different
    }
}

#[derive(Default)]
struct State {
    current: Option<Current>,
    /// 最近推来的歌词，越靠后越新。界面选中的歌比原生端先换，两次心跳之间还可能连换几首，
    /// 所以各首分开记，放到哪首就用哪首的
    lyrics: VecDeque<KnownLyrics>,
    track_revision: u64,
    reason: &'static str,
}

impl State {
    fn is_current(&self, track_id: &str) -> bool {
        self.current
            .as_ref()
            .is_some_and(|current| current.track.id == track_id)
    }

    /// 正在放的那首的歌词
    fn lyrics(&self) -> Option<&KnownLyrics> {
        self.lyrics
            .iter()
            .find(|known| self.is_current(&known.update.track_id))
    }

    /// 记下推来的歌词，返回这首歌的内容有没有变化
    fn remember(&mut self, update: LyricsUpdate) -> bool {
        let known = self
            .lyrics
            .iter()
            .position(|known| known.update.track_id == update.track_id)
            .and_then(|index| self.lyrics.remove(index));
        if let Some(mut known) = known {
            let changed = known.replace(update);
            self.lyrics.push_back(known);
            return changed;
        }
        self.lyrics.push_back(KnownLyrics {
            update,
            updating: false,
        });
        if self.lyrics.len() > MAX_KNOWN_LYRICS {
            let oldest = self
                .lyrics
                .iter()
                .position(|known| !self.is_current(&known.update.track_id));
            if let Some(index) = oldest {
                self.lyrics.remove(index);
            }
        }
        true
    }
}

pub struct Hub {
    session_id: String,
    state: Mutex<State>,
    version: watch::Sender<Version>,
}

impl Default for Hub {
    fn default() -> Self {
        Self {
            session_id: uuid::Uuid::new_v4().to_string(),
            state: Mutex::new(State::default()),
            version: watch::Sender::new(Version::default()),
        }
    }
}

impl Hub {
    /// 播放心跳的一次采样；没有在播的曲目时传 None
    pub fn observe(&self, playing: Option<(Track, PlaybackSample)>) {
        self.observe_at(playing, Instant::now(), epoch_ms());
    }

    fn observe_at(&self, playing: Option<(Track, PlaybackSample)>, now: Instant, at_epoch_ms: u64) {
        let mut state = self.state.lock();
        let Some((track, sample)) = playing.filter(|(track, _)| !track.id.is_empty()) else {
            if state.current.take().is_some() {
                state.track_revision += 1;
                self.bump_revision();
            }
            return;
        };
        let latest = Anchor {
            sample: PlaybackSample {
                rate: normalize_rate(sample.rate),
                ..sample
            },
            at: now,
            at_epoch_ms,
        };

        match &mut state.current {
            Some(current) if current.track == track => {
                current.latest = latest;
                let Some(reason) = change_reason(&current.announced, &latest) else {
                    return;
                };
                current.announced = latest;
                state.reason = reason;
                self.version
                    .send_modify(|version| version.playback_revision += 1);
            }
            _ => {
                let current = &mut state.current;
                let switched = current
                    .as_ref()
                    .is_none_or(|current| current.track.id != track.id);
                *current = Some(Current {
                    key: hex::encode(Sha256::digest(track.id.as_bytes())),
                    artists: split_artists(&track.artist),
                    track,
                    announced: latest,
                    latest,
                });
                if switched {
                    state.track_revision += 1;
                }
                self.bump_revision();
            }
        }
    }

    /// 界面推来的歌词；内容没变时不通知
    pub fn set_lyrics(&self, update: LyricsUpdate) {
        let mut state = self.state.lock();
        let audible = state.is_current(&update.track_id);
        if state.remember(update) && audible {
            // 所有订阅者都会收到新快照，顺便换成准确的进度
            if let Some(current) = &mut state.current {
                current.announced = current.latest;
            }
            self.bump_revision();
        }
    }

    fn bump_revision(&self) {
        self.version.send_modify(|version| version.revision += 1);
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<Version> {
        self.version.subscribe()
    }

    pub(crate) fn version(&self) -> Version {
        *self.version.borrow()
    }

    /// 只查一次的客户端不会再收到校准，给它最近一次采样
    pub(crate) fn current(&self) -> serde_json::Result<String> {
        Ok(self.render(|current| current.latest)?.1)
    }

    /// 给订阅者的完整快照，以及它对应的版本
    pub(crate) fn snapshot(&self) -> serde_json::Result<(Version, String)> {
        self.render(Current::shared_anchor)
    }

    fn render(&self, anchor: fn(&Current) -> Anchor) -> serde_json::Result<(Version, String)> {
        let state = self.state.lock();
        // 版本只在持有状态锁时改动，这里读到的与内容对得上
        let version = self.version();
        let current = state.current.as_ref();
        let key = current.map_or("", |current| current.key.as_str());
        let json = serde_json::to_string(&Snapshot {
            protocol_version: PROTOCOL_VERSION,
            session_id: &self.session_id,
            revision: version.revision,
            track_revision: state.track_revision,
            active: current.is_some(),
            identity: Identity {
                session_id: &self.session_id,
                track_revision: state.track_revision,
                track_key: key,
            },
            track: current.map(|current| TrackInfo {
                title: &current.track.title,
                artist: &current.track.artist,
                artists: &current.artists,
                album: &current.track.album,
                duration_ms: current.track.duration_ms,
            }),
            playback: current.map_or_else(stopped, |current| playback(&anchor(current))),
            lyrics: lyrics_view(&state),
            emitted_at_ms: epoch_ms(),
        })?;
        Ok((version, json))
    }

    /// 只有播放状态变化时的轻量事件；没有在播的曲目时为 None
    pub(crate) fn playback_event(&self) -> serde_json::Result<Option<(Version, String)>> {
        let state = self.state.lock();
        let version = self.version();
        let Some(current) = &state.current else {
            return Ok(None);
        };
        let json = serde_json::to_string(&PlaybackEvent {
            protocol_version: PROTOCOL_VERSION,
            session_id: &self.session_id,
            revision: version.revision,
            track_revision: state.track_revision,
            track_key: &current.key,
            playback_revision: version.playback_revision,
            playback: playback(&current.shared_anchor()),
            duration_ms: current.track.duration_ms,
            reason: state.reason,
        })?;
        Ok(Some((version, json)))
    }

    pub(crate) fn event_id(&self, version: Version) -> String {
        format!(
            "{}:{}:{}",
            self.session_id, version.revision, version.playback_revision
        )
    }
}

fn lyrics_view(state: &State) -> Lyrics<'_> {
    let known = state.lyrics();
    let status = match known.map(|known| known.update.state) {
        Some(LyricsState::Ready) => "ready",
        Some(LyricsState::Unavailable) => "unavailable",
        Some(LyricsState::Loading) => "loading",
        // 换歌后界面还没推来新的歌词
        None if state.current.is_some() => "loading",
        None => "unavailable",
    };
    let updating = known.is_some_and(|known| known.updating);
    let ready = known
        .map(|known| &known.update)
        .filter(|lyrics| lyrics.state == LyricsState::Ready);
    let text = |pick: fn(&LyricsUpdate) -> &str| ready.map_or("", pick);
    let offset = |pick: fn(&LyricsUpdate) -> i64| {
        ready.map_or(0, |lyrics| {
            pick(lyrics).clamp(-MAX_OFFSET_MS, MAX_OFFSET_MS)
        })
    };
    let track_offset_ms = offset(|lyrics| lyrics.track_offset_ms);
    let source_offset_ms = offset(|lyrics| lyrics.source_offset_ms);
    Lyrics {
        available: ready.is_some(),
        status,
        updating: status == "loading" || (ready.is_some() && updating),
        origin: if ready.is_some() { "host" } else { "" },
        source: text(|lyrics| &lyrics.source),
        source_name: text(|lyrics| &lyrics.source_name),
        format: if ready.is_some() { "lrc" } else { "" },
        ttml: "",
        spl: text(|lyrics| &lyrics.spl),
        offset_ms: (track_offset_ms + source_offset_ms).clamp(-MAX_OFFSET_MS, MAX_OFFSET_MS),
        track_offset_ms,
        source_offset_ms,
    }
}

fn playback(anchor: &Anchor) -> Playback {
    let PlaybackSample {
        playing,
        position_ms,
        rate,
    } = anchor.sample;
    Playback {
        state: if playing { "playing" } else { "paused" },
        playing,
        position_ms,
        playback_rate: rate,
        sampled_at_ms: anchor.at_epoch_ms,
    }
}

fn stopped() -> Playback {
    Playback {
        state: "stopped",
        playing: false,
        position_ms: 0,
        playback_rate: 1.0,
        sampled_at_ms: epoch_ms(),
    }
}

/// 客户端推算不出来的变化；推算得到的正常前进返回 None
fn change_reason(announced: &Anchor, latest: &Anchor) -> Option<&'static str> {
    if announced.sample.playing != latest.sample.playing {
        return Some(if latest.sample.playing {
            "play"
        } else {
            "pause"
        });
    }
    let drift = (latest.sample.position_ms as f64 - announced.expected_position(latest.at)).abs();
    if drift >= SEEK_MS {
        Some("seek")
    } else if announced.sample.rate != latest.sample.rate {
        Some("rate")
    } else if drift >= DRIFT_MS {
        Some("sync")
    } else {
        None
    }
}

/// 播放器用 f32 存倍速，直接转换会得到 1.100000023841858
fn normalize_rate(rate: f64) -> f64 {
    if rate.is_finite() && rate > 0.0 {
        (rate * 1000.0).round() / 1000.0
    } else {
        1.0
    }
}

fn epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(test)]
mod tests;
