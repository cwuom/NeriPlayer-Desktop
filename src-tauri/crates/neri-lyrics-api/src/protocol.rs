//! 对外的 JSON 结构，字段与 SPW Local Lyrics API v1 一致

use serde::Serialize;

pub(crate) const PROTOCOL_VERSION: u32 = 1;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot<'a> {
    pub protocol_version: u32,
    pub session_id: &'a str,
    pub revision: u64,
    pub track_revision: u64,
    pub active: bool,
    pub identity: Identity<'a>,
    pub track: Option<TrackInfo<'a>>,
    pub playback: Playback,
    pub lyrics: Lyrics<'a>,
    pub emitted_at_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Identity<'a> {
    pub session_id: &'a str,
    pub track_revision: u64,
    pub track_key: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrackInfo<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub artists: &'a [String],
    pub album: &'a str,
    pub duration_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Playback {
    pub state: &'static str,
    pub playing: bool,
    pub position_ms: u64,
    pub playback_rate: f64,
    pub sampled_at_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Lyrics<'a> {
    pub available: bool,
    pub status: &'static str,
    pub updating: bool,
    pub origin: &'static str,
    pub source: &'a str,
    pub source_name: &'a str,
    pub format: &'static str,
    pub ttml: &'static str,
    pub spl: &'a str,
    pub offset_ms: i64,
    pub track_offset_ms: i64,
    pub source_offset_ms: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PlaybackEvent<'a> {
    pub protocol_version: u32,
    pub session_id: &'a str,
    pub revision: u64,
    pub track_revision: u64,
    pub track_key: &'a str,
    pub playback_revision: u64,
    #[serde(flatten)]
    pub playback: Playback,
    pub duration_ms: u64,
    pub reason: &'static str,
}

#[derive(Serialize)]
pub(crate) struct ErrorBody {
    pub error: &'static str,
    pub message: &'static str,
}

/// 拆开的歌手名；规则与界面里的 `splitArtistNames` 一致
pub(crate) fn split_artists(raw: &str) -> Vec<String> {
    use std::sync::LazyLock;
    static SEPARATORS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)[/、,;&]|(?-u:\b)(?:feat|ft|vs)(?-u:\b)\.?")
            .expect("separators are valid")
    });

    let mut names: Vec<String> = Vec::new();
    for name in SEPARATORS
        .split(raw)
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        if !names
            .iter()
            .any(|known| known.to_lowercase() == name.to_lowercase())
        {
            names.push(name.to_string());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::split_artists;

    #[test]
    fn splits_artists_like_the_interface_does() {
        assert_eq!(split_artists("歌手A / 歌手B、歌手a"), ["歌手A", "歌手B"]);
        assert_eq!(split_artists("Foo feat. Bar & Baz"), ["Foo", "Bar", "Baz"]);
        assert_eq!(split_artists("歌手A FT.歌手B"), ["歌手A", "歌手B"]);
        // 名字里碰巧含有分隔词的不拆
        assert_eq!(split_artists("Daft Punk"), ["Daft Punk"]);
        assert!(split_artists("  ").is_empty());
    }
}
