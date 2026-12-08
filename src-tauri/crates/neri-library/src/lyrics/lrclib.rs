//! LRCLIB 自动取词：记录归一、查询变体和身份校验，对齐 Android LrcLibLyricsRepository

use super::matcher::{
    duration_compatible, has_collapsed_timeline, is_reliable_identity, lrc_timeline_overflows,
};
use super::parser::{self, LyricLine};
use super::sanitize;
use neri_common::error::AppResult;
use neri_platform::api::lrclib::{LrcLibClient, LrcLibResult};
use regex::Regex;
use std::collections::HashSet;
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

const MAX_GET_LOOKUP_VARIANTS: usize = 1;
const MAX_SEARCH_LOOKUP_QUERIES: usize = 2;

#[derive(Debug, Clone, PartialEq)]
pub struct LrcLibLyrics {
    pub track_name: String,
    pub artist_name: String,
    pub duration_ms: u64,
    pub synced: Option<String>,
    pub plain: Option<String>,
    /// 纯文本是从塌缩时间轴里恢复的，其它歌词都没有时才用
    pub plain_recovered: bool,
}

/// 同步歌词没有时间戳、去掉署名后没有正文或时间轴塌缩时丢掉，记录本身没有纯文本就从塌缩的时间轴里恢复一份；
/// 两样都没有的记录不要
pub fn normalize(record: LrcLibResult) -> Option<LrcLibLyrics> {
    let synced_lines = record
        .synced_lyrics
        .as_deref()
        .map(parser::parse_lrc)
        .unwrap_or_default();
    // 单独占一个时刻的署名会让塌缩的正文看起来有两个时间戳；按匹配时同样去掉署名后再判
    let body_lines =
        sanitize::sanitize_matched_lines(synced_lines, &record.track_name, &record.artist_name, "");
    let collapsed = has_collapsed_timeline(&body_lines);
    let recovered = (record.plain_lyrics.is_none() && collapsed)
        .then(|| {
            body_lines
                .iter()
                .map(|line| line.text.trim())
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|text| !text.is_empty());
    let synced = record
        .synced_lyrics
        .filter(|_| !body_lines.is_empty() && !collapsed);
    let plain_recovered = recovered.is_some();
    let plain = record.plain_lyrics.or(recovered);
    if synced.is_none() && plain.is_none() {
        return None;
    }
    Some(LrcLibLyrics {
        track_name: record.track_name,
        artist_name: record.artist_name,
        duration_ms: (record.duration * 1000.0).round() as u64,
        synced,
        plain,
        plain_recovered,
    })
}

/// 精确查询：只试清理后的第一组标题和歌手，结果还要过身份和时长校验
pub async fn get_lyrics(
    client: &LrcLibClient,
    title: &str,
    artist: &str,
    duration_secs: u64,
) -> Option<LrcLibLyrics> {
    if duration_secs == 0 {
        return None;
    }
    for (track, track_artist) in lookup_variants(title, artist)
        .into_iter()
        .take(MAX_GET_LOOKUP_VARIANTS)
    {
        match client
            .get_lyrics(&track, &track_artist, duration_secs)
            .await
        {
            Ok(found) => {
                if let Some(found) = found
                    .and_then(normalize)
                    .filter(|found| is_compatible(found, title, artist, duration_secs))
                {
                    return Some(found);
                }
            }
            Err(error) => {
                log::info!(target: "lyrics", "LRCLIB get failed: {error}");
                return None;
            }
        }
    }
    None
}

/// 搜索最多两个查询词；每次只收身份和时长都对得上的，按 lookup_rank 分档，同档挑时长最接近的
pub async fn search_lyrics(
    client: &LrcLibClient,
    title: &str,
    artist: &str,
    duration_secs: u64,
) -> Option<LrcLibLyrics> {
    if duration_secs == 0 {
        return None;
    }
    let expected_ms = duration_secs.saturating_mul(1000);
    for query in lookup_queries(title, artist)
        .into_iter()
        .take(MAX_SEARCH_LOOKUP_QUERIES)
    {
        let results = match client.search_skipping_http_errors(&query).await {
            Ok(results) => results,
            Err(error) => {
                log::info!(target: "lyrics", "LRCLIB search failed: {error}");
                return None;
            }
        };
        let mut matches = results
            .into_iter()
            .filter_map(normalize)
            .filter(|found| is_compatible(found, title, artist, duration_secs))
            .collect::<Vec<_>>();
        // 稳定排序，条件相同时保留 LRCLIB 的返回顺序
        matches.sort_by_cached_key(|found| {
            (
                lookup_rank(found, expected_ms),
                found.duration_ms.abs_diff(expected_ms),
            )
        });
        if let Some(best) = matches.into_iter().next() {
            return Some(best);
        }
    }
    None
}

/// 编辑器匹配用的候选：只做记录归一，身份由匹配器打分
pub async fn search_candidates(
    client: &LrcLibClient,
    keyword: &str,
) -> AppResult<Vec<LrcLibLyrics>> {
    if keyword.trim().is_empty() {
        return Ok(Vec::new());
    }
    Ok(client
        .search(keyword)
        .await?
        .into_iter()
        .filter_map(normalize)
        .collect())
}

/// 同步歌词的时间轴越过歌曲时长时，这条记录多半是加长版、现场版，自动匹配会因此淘汰它
pub(super) fn synced_timeline_overflows(
    found: &LrcLibLyrics,
    lines: &[LyricLine],
    expected_ms: u64,
) -> bool {
    // 与自动匹配量同一份歌词：制作人员、宣传语行常打在歌曲结束之后，先去掉再看时间轴
    let measured =
        sanitize::sanitize_matched_lines(lines.to_vec(), &found.track_name, &found.artist_name, "");
    lrc_timeline_overflows(expected_ms, &measured)
}

/// 搜索只留一条记录，得在挑之前就排除越界的同步歌词，否则时长更近的越界记录会挤掉可用的那条。
/// 分档与 YouTube 取词的先后一致：可用的同步歌词，记录自带的纯文本，只能兜底的（越界、塌缩恢复）
fn lookup_rank(found: &LrcLibLyrics, expected_ms: u64) -> u8 {
    match found.synced.as_deref().map(parser::parse_lrc) {
        Some(lines) if !synced_timeline_overflows(found, &lines, expected_ms) => 0,
        Some(_) => 2,
        None if found.plain_recovered => 2,
        None => 1,
    }
}

fn is_compatible(found: &LrcLibLyrics, title: &str, artist: &str, duration_secs: u64) -> bool {
    is_reliable_identity(title, artist, &found.track_name, &found.artist_name)
        && duration_compatible(duration_secs.saturating_mul(1000), found.duration_ms)
}

/// 先清理后的标题和首位歌手，再原样的标题歌手；缺标题或歌手的不查
fn lookup_variants(title: &str, artist: &str) -> Vec<(String, String)> {
    let mut seen = HashSet::new();
    [
        (clean_track_name(title), clean_artist_name(artist)),
        (title.trim().to_owned(), artist.trim().to_owned()),
    ]
    .into_iter()
    .filter(|(track, artist)| !track.trim().is_empty() && !artist.trim().is_empty())
    .filter(|(track, artist)| {
        seen.insert(format!(
            "{}|{}",
            normalize_lookup_text(track),
            normalize_lookup_text(artist)
        ))
    })
    .collect()
}

/// 各变体的「标题 歌手」，再各变体标题，最后原标题，按规整后去重
fn lookup_queries(title: &str, artist: &str) -> Vec<String> {
    let variants = lookup_variants(title, artist);
    let mut seen = HashSet::new();
    variants
        .iter()
        .map(|(track, artist)| format!("{track} {artist}"))
        .chain(variants.iter().map(|(track, _)| track.clone()))
        .chain(std::iter::once(title.trim().to_owned()))
        .filter(|query| !query.trim().is_empty() && seen.insert(normalize_lookup_text(query)))
        .collect()
}

/// 去掉 (Official Video)、[Lyrics]、【…】和「- Official」这类视频标题后缀
fn clean_track_name(value: &str) -> String {
    static DESCRIPTOR: OnceLock<Regex> = OnceLock::new();
    static SUFFIX: OnceLock<Regex> = OnceLock::new();
    let descriptor = DESCRIPTOR.get_or_init(|| {
        Regex::new(r"(?i)\s*(?:\(.*?(?:official|video|audio|lyrics?|visualizer|hd|hq|4k).*?\)|\[.*?(?:official|video|audio|lyrics?|visualizer|hd|hq|4k).*?\]|【.*?】)")
            .unwrap()
    });
    let suffix =
        SUFFIX.get_or_init(|| Regex::new(r"(?i)\s*-\s*(?:official|video|audio|lyrics?)$").unwrap());
    let cleaned = descriptor.replace_all(value.trim(), "");
    suffix.replace(&cleaned, "").trim().to_owned()
}

/// 只留 feat/with/x/&/and 之前的首位歌手
fn clean_artist_name(value: &str) -> String {
    static SEPARATOR: OnceLock<Regex> = OnceLock::new();
    SEPARATOR
        .get_or_init(|| {
            Regex::new(r"(?i)\s+(?:feat\.?|ft\.?|featuring|with)\s+|\s+[xX]\s+|\s*&\s*|\s+and\s+")
                .unwrap()
        })
        .splitn(value.trim(), 2)
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn normalize_lookup_text(value: &str) -> String {
    static NON_WORD: OnceLock<Regex> = OnceLock::new();
    let lowered = value.nfkc().collect::<String>().to_lowercase();
    NON_WORD
        .get_or_init(|| Regex::new(r"[^\p{L}\p{N}]+").unwrap())
        .replace_all(&lowered, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::external::tests::{fixture_server_with_status, Requests};
    use neri_platform::api::transport::FallbackHttp;

    fn fixture(bodies: &[&str]) -> (LrcLibClient, Requests) {
        fixture_with_status(&bodies.iter().map(|body| (200, *body)).collect::<Vec<_>>())
    }

    fn fixture_with_status(replies: &[(u16, &str)]) -> (LrcLibClient, Requests) {
        let (base, requests, _) = fixture_server_with_status(
            replies
                .iter()
                .map(|(status, body)| (*status, body.to_string()))
                .collect(),
        );
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let client = LrcLibClient::with_transport(FallbackHttp::new(&http, "lrclib-test"))
            .with_base_url(base);
        (client, requests)
    }

    fn requested(requests: &Requests, name: &str) -> Vec<String> {
        requests
            .lock()
            .unwrap()
            .iter()
            .filter_map(|request| {
                let target = request.split_whitespace().nth(1)?;
                url::Url::parse(&format!("http://fixture{target}"))
                    .ok()?
                    .query_pairs()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.into_owned())
            })
            .collect()
    }

    fn record(track: &str, artist: &str, duration: u32, synced: &str) -> String {
        serde_json::json!({
            "trackName": track, "artistName": artist, "duration": duration, "syncedLyrics": synced
        })
        .to_string()
    }

    #[tokio::test]
    async fn search_skips_an_unrelated_first_result_and_keeps_a_nearby_match() {
        let body = format!(
            "[{},{}]",
            record("Signal", "Artist One", 240, "[00:00.00]wrong"),
            record("Signal", "Artist One", 188, "[00:00.00]matched"),
        );
        let (client, _) = fixture(&[&body]);
        let found = search_lyrics(&client, "Signal", "Artist One", 180).await;
        assert_eq!(found.unwrap().synced.as_deref(), Some("[00:00.00]matched"));
    }

    #[tokio::test]
    async fn search_moves_on_to_the_next_query_after_an_http_error() {
        let body = format!(
            "[{}]",
            record("Signal", "Artist One", 180, "[00:00.00]matched")
        );
        let (client, requests) = fixture_with_status(&[(503, "busy"), (200, body.as_str())]);
        let found = search_lyrics(
            &client,
            "Signal (Official Video)",
            "Artist One feat. Guest",
            180,
        )
        .await;
        assert_eq!(found.unwrap().synced.as_deref(), Some("[00:00.00]matched"));
        assert_eq!(
            requested(&requests, "q"),
            [
                "Signal Artist One",
                "Signal (Official Video) Artist One feat. Guest"
            ]
        );

        let (client, requests) =
            fixture_with_status(&[(200, "<html>portal</html>"), (200, body.as_str())]);
        assert_eq!(
            search_lyrics(&client, "Signal", "Artist One", 180).await,
            None,
            "响应不是 JSON 时与 Android 一样整体放弃"
        );
        assert_eq!(requested(&requests, "q"), ["Signal Artist One"]);
    }

    #[tokio::test]
    async fn get_rejects_metadata_from_another_artist() {
        let body = record("Signal", "Another Artist", 180, "[00:00.00]wrong");
        let (client, _) = fixture(&[&body]);
        assert_eq!(get_lyrics(&client, "Signal", "Artist One", 180).await, None);
    }

    #[tokio::test]
    async fn get_queries_the_cleaned_title_and_primary_artist() {
        let body = record("Signal", "Artist One", 180, "[00:00.00]matched");
        let (client, requests) = fixture(&[&body]);
        let found = get_lyrics(
            &client,
            "Signal (Official Video)",
            "Artist One feat. Guest",
            180,
        )
        .await;
        assert_eq!(found.unwrap().synced.as_deref(), Some("[00:00.00]matched"));
        assert_eq!(requested(&requests, "track_name"), ["Signal"]);
        assert_eq!(requested(&requests, "artist_name"), ["Artist One"]);
        assert_eq!(requested(&requests, "duration"), ["180"]);
    }

    #[tokio::test]
    async fn collapsed_synced_lyrics_fall_back_to_plain_text() {
        let collapsed = "[00:00.00]First line\n[00:00.00]Second line\n[00:00.00]Third line";
        let with_plain = serde_json::json!({
            "trackName": "Hello", "artistName": "Artist One", "duration": 180,
            "syncedLyrics": collapsed, "plainLyrics": "First line\nSecond line\nThird line"
        })
        .to_string();
        let (client, _) = fixture(&[&with_plain]);
        let found = get_lyrics(&client, "Hello", "Artist One", 180)
            .await
            .unwrap();
        assert_eq!(found.synced, None);
        assert_eq!(
            found.plain.as_deref(),
            Some("First line\nSecond line\nThird line")
        );
        assert!(!found.plain_recovered);

        let (client, _) = fixture(&[&record("Hello", "Artist One", 180, collapsed)]);
        let found = get_lyrics(&client, "Hello", "Artist One", 180)
            .await
            .unwrap();
        assert_eq!(found.synced, None);
        assert_eq!(
            found.plain.as_deref(),
            Some("First line\nSecond line\nThird line")
        );
        assert!(found.plain_recovered, "从塌缩时间轴恢复的纯文本要标出来");

        // 署名单独一个时刻、正文全挤在同一时刻：去掉署名后仍算塌缩
        let credited = "[00:00.00]作词：某人\n[00:01.00]First line\n[00:01.00]Second line\n[00:01.00]Third line";
        let (client, _) = fixture(&[&record("Hello", "Artist One", 180, credited)]);
        let found = get_lyrics(&client, "Hello", "Artist One", 180)
            .await
            .unwrap();
        assert_eq!(found.synced, None);
        assert_eq!(
            found.plain.as_deref(),
            Some("First line\nSecond line\nThird line")
        );
        assert!(found.plain_recovered);

        let progressing = "[00:00.00]First line\n[00:12.50]Second line\n[00:25.00]Third line";
        let (client, _) = fixture(&[&record("Hello", "Artist One", 180, progressing)]);
        let found = get_lyrics(&client, "Hello", "Artist One", 180)
            .await
            .unwrap();
        assert_eq!(found.synced.as_deref(), Some(progressing));
    }

    #[tokio::test]
    async fn synced_lyrics_with_only_credits_are_not_kept() {
        let credits_only = "[00:00.00]作词：某人\n[00:01.00]作曲：某人";
        let (client, _) = fixture(&[&record("Hello", "Artist One", 180, credits_only)]);
        assert_eq!(
            get_lyrics(&client, "Hello", "Artist One", 180).await,
            None,
            "只有署名的同步歌词不能当成找到了歌词，否则会挡住后面的兜底"
        );

        let with_plain = serde_json::json!({
            "trackName": "Hello", "artistName": "Artist One", "duration": 180,
            "syncedLyrics": credits_only, "plainLyrics": "First line\nSecond line"
        })
        .to_string();
        let (client, _) = fixture(&[&with_plain]);
        let found = get_lyrics(&client, "Hello", "Artist One", 180)
            .await
            .unwrap();
        assert_eq!(found.synced, None);
        assert_eq!(found.plain.as_deref(), Some("First line\nSecond line"));
    }

    #[tokio::test]
    async fn search_caps_and_deduplicates_lookup_queries() {
        let (client, requests) = fixture(&["[]", "[]", "[]"]);
        assert_eq!(
            search_lyrics(
                &client,
                "Signal (Official Video)",
                "Artist One feat. Guest",
                180
            )
            .await,
            None
        );
        assert_eq!(
            requested(&requests, "q"),
            [
                "Signal Artist One",
                "Signal (Official Video) Artist One feat. Guest"
            ]
        );

        let (client, requests) = fixture(&["[]", "[]", "[]"]);
        assert_eq!(
            search_lyrics(&client, " Signal ", " Artist One ", 180).await,
            None
        );
        assert_eq!(requested(&requests, "q"), ["Signal Artist One", "Signal"]);

        let (client, requests) = fixture(&["[]", "[]"]);
        assert_eq!(search_lyrics(&client, " Signal ", "  ", 180).await, None);
        assert_eq!(requested(&requests, "q"), ["Signal"]);
    }

    #[tokio::test]
    async fn lookups_without_duration_or_identity_send_no_request() {
        let (client, requests) = fixture(&["[]"]);
        assert_eq!(get_lyrics(&client, "Signal", "Artist One", 0).await, None);
        assert_eq!(
            search_lyrics(&client, "Signal", "Artist One", 0).await,
            None
        );
        assert_eq!(get_lyrics(&client, "  ", "Artist One", 180).await, None);
        assert_eq!(get_lyrics(&client, "Signal", "  ", 180).await, None);
        assert!(requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn get_only_requests_the_first_variant_when_nothing_usable_returns() {
        for body in [
            "{}".to_owned(),
            r#"{"trackName":"Signal","artistName":"Artist One","duration":180}"#.to_owned(),
            record("Signal", "Artist One", 180, "Lyrics without timestamps"),
        ] {
            let (client, requests) = fixture(&[&body, &body]);
            assert_eq!(
                get_lyrics(
                    &client,
                    "Signal (Official Video)",
                    "Artist One feat. Guest",
                    180
                )
                .await,
                None
            );
            assert_eq!(requested(&requests, "track_name"), ["Signal"], "{body}");
        }

        let (client, requests) = fixture(&["{}"]);
        assert_eq!(
            get_lyrics(&client, " (Official Video) ", " Artist One ", 180).await,
            None
        );
        assert_eq!(
            requested(&requests, "track_name"),
            ["(Official Video)"],
            "清理后标题为空时用原标题"
        );
    }

    #[tokio::test]
    async fn failures_stop_without_trying_later_queries() {
        let (client, requests) = fixture(&["not json", "[]"]);
        assert_eq!(
            search_lyrics(
                &client,
                "Signal (Official Video)",
                "Artist One feat. Guest",
                180
            )
            .await,
            None
        );
        assert_eq!(requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn search_prefers_synced_lyrics_then_the_closest_duration() {
        let body = format!(
            "[{},{},{},{}]",
            serde_json::json!({"trackName":"Signal","artistName":"Artist One","duration":180,"plainLyrics":"Exact duration plain lyrics"}),
            record(
                "Signal",
                "Artist One",
                184,
                "[00:01.00]Farther synced lyrics"
            ),
            record(
                "Signal",
                "Artist One",
                182,
                "[00:01.00]First nearest synced lyrics"
            ),
            record(
                "Signal",
                "Artist One",
                178,
                "[00:01.00]Second nearest synced lyrics"
            ),
        );
        let (client, requests) = fixture(&[&body]);
        let found = search_lyrics(
            &client,
            "Signal (Official Video)",
            "Artist One feat. Guest",
            180,
        )
        .await
        .unwrap();
        assert_eq!(
            found.synced.as_deref(),
            Some("[00:01.00]First nearest synced lyrics")
        );
        assert_eq!(found.duration_ms, 182_000);
        assert_eq!(requested(&requests, "q"), ["Signal Artist One"]);
    }

    #[tokio::test]
    async fn search_skips_a_closer_record_whose_timeline_overruns_the_track() {
        let body = format!(
            "[{},{},{}]",
            record(
                "Signal",
                "Artist One",
                180,
                "[00:01.00]Extended intro\n[05:30.00]Extended outro"
            ),
            serde_json::json!({"trackName":"Signal","artistName":"Artist One","duration":180,"plainLyrics":"Plain lyrics"}),
            record(
                "Signal",
                "Artist One",
                181,
                "[00:01.00]Usable intro\n[02:50.00]Usable outro"
            ),
        );
        let (client, _) = fixture(&[&body]);
        let found = search_lyrics(&client, "Signal", "Artist One", 180)
            .await
            .unwrap();
        assert_eq!(
            found.synced.as_deref(),
            Some("[00:01.00]Usable intro\n[02:50.00]Usable outro"),
            "时长更近的记录时间轴越界时，选时间轴可用的同步歌词"
        );

        let only_overflowing_and_plain = format!(
            "[{},{}]",
            record(
                "Signal",
                "Artist One",
                180,
                "[00:01.00]Extended intro\n[05:30.00]Extended outro"
            ),
            serde_json::json!({"trackName":"Signal","artistName":"Artist One","duration":182,"plainLyrics":"Plain lyrics"}),
        );
        let (client, _) = fixture(&[&only_overflowing_and_plain]);
        let found = search_lyrics(&client, "Signal", "Artist One", 180)
            .await
            .unwrap();
        assert_eq!(
            found.plain.as_deref(),
            Some("Plain lyrics"),
            "越界的同步歌词只能兜底，排在记录自带的纯文本之后"
        );
    }

    #[tokio::test]
    async fn editor_candidates_keep_plain_lyrics_and_drop_unusable_records() {
        let body = serde_json::json!([
            {"trackName":"Missing","artistName":"Artist One","duration":180},
            {"trackName":"Invalid timeline","artistName":"Artist One","duration":180,"syncedLyrics":"Lyrics without timestamps"},
            {"trackName":"Plain only","artistName":"Artist Two","duration":210,"plainLyrics":"Original plain lyrics"}
        ])
        .to_string();
        let (client, _) = fixture(&[&body]);
        assert_eq!(
            search_candidates(&client, "Signal").await.unwrap(),
            [LrcLibLyrics {
                track_name: "Plain only".into(),
                artist_name: "Artist Two".into(),
                duration_ms: 210_000,
                synced: None,
                plain: Some("Original plain lyrics".into()),
                plain_recovered: false,
            }]
        );
    }
}
