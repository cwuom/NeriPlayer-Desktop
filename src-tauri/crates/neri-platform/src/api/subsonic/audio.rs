//! 原文件的格式信息，播放信息、下载扩展名和音质标签都从这里来

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use neri_model::ServerSongRef;
use parking_lot::Mutex;
use serde::Serialize;
use serde_json::Value;

use super::client::{Object, SubsonicClient};
use super::error::SubsonicResult;
use super::library::required_entity;

const MAX_ENTRIES: usize = 2_048;
const MAX_AGE: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioDetails {
    pub mime_type: Option<String>,
    pub codec_label: Option<String>,
    pub bitrate_kbps: Option<u64>,
    pub sample_rate_hz: Option<u64>,
    pub bit_depth: Option<u64>,
    pub channel_count: Option<u64>,
    /// 服务器登记的文件大小；文件换过而曲库没重扫时会对不上，只作展示
    pub size: Option<u64>,
    /// 原文件扩展名，已确认只含字母和数字
    pub suffix: Option<String>,
    pub duration_ms: Option<u64>,
}

impl AudioDetails {
    pub(super) fn from_song(song: &Object) -> Self {
        let text = |key: &str| {
            song.get(key)
                .and_then(Value::as_str)
                .map(|value| value.trim().to_ascii_lowercase())
                .filter(|value| !value.is_empty())
        };
        let positive = |key: &str| song.get(key).and_then(Value::as_u64).filter(|n| *n > 0);
        let suffix = text("suffix").filter(|suffix| {
            suffix.len() <= 12 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
        });
        let mime_type = text("contentType")
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_owned()
            })
            .filter(|value| value.starts_with("audio/"))
            .or_else(|| mime_from_suffix(suffix.as_deref()?).map(str::to_owned));
        Self {
            codec_label: codec_label(suffix.as_deref(), mime_type.as_deref()),
            mime_type,
            bitrate_kbps: positive("bitRate"),
            sample_rate_hz: positive("samplingRate"),
            bit_depth: positive("bitDepth"),
            channel_count: positive("channelCount"),
            size: positive("size"),
            suffix,
            duration_ms: positive("duration")
                .filter(|seconds| *seconds <= super::library::MAX_DURATION_SECS)
                .map(|seconds| seconds * 1000),
        }
    }
}

fn mime_from_suffix(suffix: &str) -> Option<&'static str> {
    Some(match suffix {
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "m4a" | "mp4" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "aiff" | "aif" => "audio/aiff",
        _ => return None,
    })
}

/// MP4 只是容器，里面可能是 AAC 也可能是 ALAC，不猜编码
fn codec_label(suffix: Option<&str>, mime_type: Option<&str>) -> Option<String> {
    if suffix == Some("opus") {
        return Some("OPUS".into());
    }
    Some(match mime_type? {
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" => "M4A".into(),
        "audio/flac" | "audio/x-flac" => "FLAC".into(),
        "audio/aac" => "AAC".into(),
        "audio/mpeg" | "audio/mp3" => "MP3".into(),
        "audio/webm" => "OPUS".into(),
        other => other
            .rsplit('/')
            .next()
            .unwrap_or(other)
            .trim_start_matches("x-")
            .to_ascii_uppercase(),
    })
}

struct Entry {
    revision: u64,
    saved_at: Instant,
    details: AudioDetails,
}

/// 列表里已经带了格式信息，点歌时不必再查一次
#[derive(Default)]
pub(super) struct AudioCache {
    entries: Mutex<HashMap<ServerSongRef, Entry>>,
}

pub(super) static AUDIO_CACHE: LazyLock<AudioCache> = LazyLock::new(AudioCache::default);

impl AudioCache {
    pub(super) fn remember(&self, song: ServerSongRef, revision: u64, details: AudioDetails) {
        let mut entries = self.entries.lock();
        if entries.len() >= MAX_ENTRIES && !entries.contains_key(&song) {
            entries.retain(|_, entry| entry.saved_at.elapsed() < MAX_AGE);
            if entries.len() >= MAX_ENTRIES {
                let oldest = entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.saved_at)
                    .map(|(song, _)| song.clone());
                if let Some(oldest) = oldest {
                    entries.remove(&oldest);
                }
            }
        }
        entries.insert(
            song,
            Entry {
                revision,
                saved_at: Instant::now(),
                details,
            },
        );
    }

    fn get(&self, song: &ServerSongRef, revision: u64) -> Option<AudioDetails> {
        self.entries
            .lock()
            .get(song)
            .filter(|entry| entry.revision == revision && entry.saved_at.elapsed() < MAX_AGE)
            .map(|entry| entry.details.clone())
    }
}

impl SubsonicClient {
    /// `refresh` 时一定重新读取：下载不能沿用播放期间记下的格式
    pub async fn audio_details(
        &self,
        song: &ServerSongRef,
        refresh: bool,
    ) -> SubsonicResult<AudioDetails> {
        let revision = self.credentials().profile.revision;
        if !refresh {
            if let Some(details) = AUDIO_CACHE.get(song, revision) {
                return Ok(details);
            }
        }
        let response = self.call("getSong", &[("id", &song.song_id)]).await?;
        let details = AudioDetails::from_song(required_entity(&response, "song", &song.song_id)?);
        AUDIO_CACHE.remember(song.clone(), revision, details.clone());
        Ok(details)
    }
}
