//! 服务器歌词：优先 OpenSubsonic 的结构化歌词，旧服务器回退到按歌名查询

use std::collections::HashMap;
use std::sync::LazyLock;

use parking_lot::Mutex;
use serde_json::Value;

use super::client::{Object, SubsonicClient};
use super::error::SubsonicResult;
use super::library::{required_object, rows};

const MAX_OFFSET_MS: i64 = 24 * 60 * 60 * 1000;
const MAX_START_MS: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimedLine {
    pub start_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerLyrics {
    /// 按时间排好的逐行歌词
    Timed(Vec<TimedLine>),
    /// 旧接口返回的整段文本，可能带 LRC 时间戳
    Text(String),
    Plain(String),
    None,
}

/// 各账号支持的 songLyrics 扩展版本；账号改过就重新查
static EXTENSION_VERSIONS: LazyLock<Mutex<HashMap<String, (u64, i64)>>> =
    LazyLock::new(Mutex::default);

impl SubsonicClient {
    pub async fn lyrics(
        &self,
        song_id: &str,
        artist: &str,
        title: &str,
    ) -> SubsonicResult<ServerLyrics> {
        if self.lyrics_extension().await? < 1 {
            return self.legacy_lyrics(artist, title).await;
        }
        let response = match self.call("getLyricsBySongId", &[("id", song_id)]).await {
            Ok(response) => response,
            Err(error) if error.is_optional_miss() => {
                return self.legacy_lyrics(artist, title).await
            }
            Err(error) => return Err(error),
        };
        let list = required_object(&response, "lyricsList")?;
        Ok(first_usable(&rows(list, "structuredLyrics", false)?))
    }

    async fn lyrics_extension(&self) -> SubsonicResult<i64> {
        let profile = &self.credentials().profile;
        let known = EXTENSION_VERSIONS.lock().get(&profile.id).copied();
        if let Some((revision, version)) = known {
            if revision == profile.revision {
                return Ok(version);
            }
        }
        let version = match self.call("getOpenSubsonicExtensions", &[]).await {
            Ok(response) => song_lyrics_version(&response),
            Err(error) if error.is_optional_miss() => 0,
            Err(error) => return Err(error),
        };
        EXTENSION_VERSIONS
            .lock()
            .insert(profile.id.clone(), (profile.revision, version));
        Ok(version)
    }

    async fn legacy_lyrics(&self, artist: &str, title: &str) -> SubsonicResult<ServerLyrics> {
        let parameters: Vec<_> = [("artist", artist.trim()), ("title", title.trim())]
            .into_iter()
            .filter(|(_, value)| !value.is_empty())
            .collect();
        if parameters.is_empty() {
            return Ok(ServerLyrics::None);
        }
        match self.call("getLyrics", &parameters).await {
            Ok(response) => Ok(legacy_text(&response)),
            Err(error) if error.is_optional_miss() => Ok(ServerLyrics::None),
            Err(error) => Err(error),
        }
    }
}

fn song_lyrics_version(response: &Object) -> i64 {
    response
        .get("openSubsonicExtensions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|extension| extension.get("name").and_then(Value::as_str) == Some("songLyrics"))
        .and_then(|extension| extension.get("versions")?.as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .filter(|version| (1..=2).contains(version))
        .max()
        .unwrap_or(0)
}

fn legacy_text(response: &Object) -> ServerLyrics {
    let text = response
        .get("lyrics")
        .and_then(|lyrics| lyrics.get("value"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if text.is_empty() {
        ServerLyrics::None
    } else {
        ServerLyrics::Text(text.to_owned())
    }
}

/// 逐行歌词优先，同类里按服务器给的顺序；另一种语言是另一份歌词，不当作翻译
pub(super) fn first_usable(tracks: &[&Object]) -> ServerLyrics {
    let is_synced = |track: &&&Object| track.get("synced").and_then(Value::as_bool) == Some(true);
    tracks
        .iter()
        .filter(is_synced)
        .chain(tracks.iter().filter(|track| !is_synced(track)))
        .map(|track| parse_track(track))
        .find(|lyrics| *lyrics != ServerLyrics::None)
        .unwrap_or(ServerLyrics::None)
}

fn parse_track(track: &Object) -> ServerLyrics {
    let lines: Vec<&Value> = track
        .get("line")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .collect();
    let text = |line: &Value| {
        line.get("value")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    if track.get("synced").and_then(Value::as_bool) != Some(true) {
        let plain = lines
            .iter()
            .map(|line| text(line))
            .collect::<Vec<_>>()
            .join("\n");
        return if plain.trim().is_empty() {
            ServerLyrics::None
        } else {
            ServerLyrics::Plain(plain)
        };
    }
    // 正的偏移表示歌词要提前
    let offset = track
        .get("offset")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        .clamp(-MAX_OFFSET_MS, MAX_OFFSET_MS);
    let mut timed: Vec<TimedLine> = lines
        .iter()
        .filter_map(|line| {
            let start = line
                .get("start")
                .and_then(Value::as_i64)
                .filter(|start| *start >= 0)?;
            let text = text(line);
            (!text.trim().is_empty()).then(|| TimedLine {
                start_ms: (start.min(MAX_START_MS) - offset).max(0) as u64,
                text,
            })
        })
        .collect();
    if timed.is_empty() {
        return ServerLyrics::None;
    }
    timed.sort_by_key(|line| line.start_ms);
    ServerLyrics::Timed(timed)
}
