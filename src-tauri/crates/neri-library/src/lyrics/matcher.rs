//! 编辑器「匹配歌词」：按所选平台搜索候选歌词，统一打分排序后交给用户挑选
//!
//! 打分、置信度和排序逐条对齐 Android EditableLyricsMatcher / EditableLyricMatchPolicy /
//! SearchTextMatcher（关键字模糊匹配不含拼音候选），差异见 has_match_signal、youtube_candidate 和
//! may_be_high_confidence。
//! 与自动取歌词不同，这里把所有像样的候选都列出来；每个候选带完整歌词行，
//! 前端可以先预览再应用。各平台并发搜索。

use super::external::{self, AmllEntry, ExternalLyricsClient, KugouSong};
use super::lrclib::{self, LrcLibLyrics};
use super::parser::{self, LyricLine};
use super::LyricSource;
use futures_util::stream::{FuturesUnordered, StreamExt};
use neri_platform::api::lrclib::LrcLibClient;
use neri_platform::api::netease::client::{NeteaseClient, NeteaseLyrics, NeteaseSearchResult};
use neri_platform::api::qq::client::{QqMusicClient, QqSearchResult};
use neri_platform::api::transport::FallbackHttp;
use neri_platform::api::youtube::client::{YouTubeClient, YtSearchResult};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::cmp::{Ordering, Reverse};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

const MAX_SOURCE_RESULTS: usize = 5;
const MAX_DETAIL_RESULTS: usize = 4;
/// YouTube Music 只给排在最前的两首取歌词（Android rankYouTubeForDetailLookup）
const MAX_YOUTUBE_DETAIL_RESULTS: usize = 2;
const MAX_RESULTS: usize = 20;
/// 单个平台的总预算，到期保留已完成的候选
const SOURCE_BUDGET: Duration = Duration::from_secs(15);
const QUERY_BUDGET_DIVISOR: u32 = 3;

const MIN_MATCH_SCORE: i32 = 35;
const WORD_TIMED_BONUS: i32 = 36;
const MIN_RELIABLE_TITLE_SCORE: i32 = 52;
const MIN_RELIABLE_ARTIST_SCORE: i32 = 24;

// 补充信号，对齐 Android LyricMatchSupplementalSignals
const TIMELINE_MIN_TOLERANCE_MS: u64 = 10_000;
const TIMELINE_TOLERANCE_PERCENT: u64 = 8;
const TIMELINE_MIN_COVERAGE_PERCENT: u64 = 50;
const TIMELINE_FIT_BONUS: i32 = 8;
const TIMELINE_OVERFLOW_PENALTY: i32 = 60;
const LIVE_VERSION_MATCH_BONUS: i32 = 18;
const LIVE_VERSION_MISSING_PENALTY: i32 = 10;
const STUDIO_VERSION_LIVE_PENALTY: i32 = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchSource {
    Kugou,
    Netease,
    Qq,
    AmllTtml,
    Lrclib,
    YoutubeMusic,
}

impl MatchSource {
    /// Android 逐个平台取的顺序
    const SEARCH_ORDER: [MatchSource; 6] = [
        Self::Kugou,
        Self::Netease,
        Self::Qq,
        Self::Lrclib,
        Self::AmllTtml,
        Self::YoutubeMusic,
    ];

    fn priority(self) -> i32 {
        match self {
            Self::Kugou => 5,
            Self::Netease => 4,
            Self::Qq => 3,
            Self::Lrclib => 2,
            Self::AmllTtml => 1,
            Self::YoutubeMusic => 0,
        }
    }

    /// Android 枚举声明顺序，排序的最后兜底
    fn ordinal(self) -> i32 {
        match self {
            Self::Kugou => 0,
            Self::Netease => 1,
            Self::Qq => 2,
            Self::AmllTtml => 3,
            Self::Lrclib => 4,
            Self::YoutubeMusic => 5,
        }
    }

    /// 国内平台的搜索词先繁转简
    fn domestic(self) -> bool {
        matches!(self, Self::Kugou | Self::Netease | Self::Qq)
    }

    fn quality(self) -> i32 {
        match self {
            Self::Kugou | Self::Netease | Self::Qq => 4,
            Self::Lrclib => 2,
            Self::AmllTtml => 1,
            Self::YoutubeMusic => 0,
        }
    }

    pub fn lyric_source(self) -> LyricSource {
        match self {
            Self::Kugou => LyricSource::Kugou,
            Self::Netease => LyricSource::Netease,
            Self::Qq => LyricSource::Qq,
            Self::AmllTtml => LyricSource::AmllTtml,
            Self::Lrclib => LyricSource::Lrclib,
            Self::YoutubeMusic => LyricSource::Youtube,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LyricFormat {
    Lrc,
    Yrc,
    Ttml,
    Plain,
}

impl LyricFormat {
    fn quality(self) -> i32 {
        match self {
            Self::Ttml => 16,
            Self::Yrc => 14,
            Self::Lrc => 10,
            Self::Plain => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchConfidence {
    Low,
    Medium,
    High,
}

/// 带时间轴歌词的最后一行与歌曲时长的关系；纯文本、TTML 或缺少时长时为 Unknown
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineFit {
    Unknown,
    Fits,
    Overflows,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchRequest {
    /// 用户可改的搜索关键字，默认「歌名 歌手」
    pub keyword: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub album: String,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default = "default_true")]
    pub prefer_word_timed: bool,
    pub sources: Vec<MatchSource>,
}

impl MatchRequest {
    fn trimmed(self) -> Self {
        Self {
            keyword: self.keyword.trim().to_owned(),
            title: self.title.trim().to_owned(),
            artist: self.artist.trim().to_owned(),
            album: self.album.trim().to_owned(),
            ..self
        }
    }
}

#[derive(Debug, Clone)]
pub struct MatchCandidate {
    pub id: String,
    pub source: MatchSource,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub lines: Vec<LyricLine>,
    pub format: LyricFormat,
    /// 平台自身给的可信度，0–20
    pub source_score: i32,
    /// 同一曲目在来源平台上的封面，供批量补全让封面和歌词来自同一身份（Android coverUrl）
    pub cover_url: Option<String>,
    /// LRCLIB 塌缩时间轴里恢复的纯文本：编辑器里照样列出，播放时的自动匹配不采用，
    /// 留到视频自带歌词之后兜底
    pub recovered_text: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RankedMatch {
    pub id: String,
    pub source: MatchSource,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub format: LyricFormat,
    pub score: i32,
    pub duration_delta_ms: Option<u64>,
    pub confidence: MatchConfidence,
    pub word_timed: bool,
    pub has_translation: bool,
    pub has_romanization: bool,
    pub timeline_fit: TimelineFit,
    pub cover_url: Option<String>,
    pub lines: Vec<LyricLine>,
    /// 同 MatchCandidate::recovered_text；只给后端自动匹配用，不进编辑器的结果
    #[serde(skip)]
    pub recovered_text: bool,
}

pub struct LyricMatcher {
    transport: FallbackHttp,
    /// 网易云搜索要带登录态和 cookie 存储，未登录的匿名请求直接被拒
    netease: NeteaseClient,
}

impl LyricMatcher {
    pub fn new(transport: FallbackHttp, netease: NeteaseClient) -> Self {
        Self { transport, netease }
    }

    /// 自动取词只查一个平台，留下高置信度结果（对齐 Android matchHighConfidenceLyricsForSource）；
    /// deadline 早于单平台预算时以它为准
    pub async fn find_high_confidence(
        &self,
        request: &MatchRequest,
        source: MatchSource,
        deadline: tokio::time::Instant,
    ) -> Vec<RankedMatch> {
        let request = request.clone().trimmed();
        if request.keyword.is_empty() || !request.sources.contains(&source) {
            return Vec::new();
        }
        let deadline = deadline.min(tokio::time::Instant::now() + SOURCE_BUDGET);
        let mut ranked = rank(&request, self.search(source, &request, deadline).await);
        ranked.retain(|result| result.confidence == MatchConfidence::High);
        ranked
    }

    pub async fn find(
        &self,
        request: MatchRequest,
        on_results: impl FnMut(&[RankedMatch]),
    ) -> Vec<RankedMatch> {
        let request = request.trimmed();
        if request.keyword.is_empty() || request.sources.is_empty() {
            return Vec::new();
        }
        let searches = MatchSource::SEARCH_ORDER
            .into_iter()
            .enumerate()
            .filter(|(_, source)| request.sources.contains(source))
            .map(|(index, source)| {
                let request = &request;
                async move {
                    let started = Instant::now();
                    let deadline = tokio::time::Instant::now() + SOURCE_BUDGET;
                    let found = self.search(source, request, deadline).await;
                    log::info!(
                        target: "lyric-match",
                        "source={source:?} candidates={} elapsed_ms={}",
                        found.len(),
                        started.elapsed().as_millis(),
                    );
                    (index, found)
                }
            });
        rank_searches(&request, searches, on_results).await
    }

    async fn search(
        &self,
        source: MatchSource,
        request: &MatchRequest,
        deadline: tokio::time::Instant,
    ) -> Vec<MatchCandidate> {
        let queries = search_queries(request, source.domestic());
        match source {
            MatchSource::Netease => self.search_netease(request, &queries, deadline).await,
            MatchSource::Qq => self.search_qq(request, &queries, deadline).await,
            MatchSource::Kugou => self.search_kugou(request, &queries, deadline).await,
            MatchSource::AmllTtml => self.search_amll(request, &queries, deadline).await,
            MatchSource::Lrclib => self.search_lrclib(request, &queries, deadline).await,
            MatchSource::YoutubeMusic => self.search_youtube(request, &queries, deadline).await,
        }
    }

    async fn search_netease(
        &self,
        request: &MatchRequest,
        queries: &[String],
        deadline: tokio::time::Instant,
    ) -> Vec<MatchCandidate> {
        let client = &self.netease;
        let hits = collect(
            queries,
            deadline,
            |song: &NeteaseSearchResult| song.id.to_string(),
            |query| async move {
                log_failure(
                    "netease search",
                    client.search(&query, MAX_SOURCE_RESULTS as u32, 0).await,
                )
            },
        )
        .await;
        let songs = for_detail(request, hits, |song| {
            (song.name.clone(), song.artists.join("/"), song.duration_ms)
        });
        collect_details(songs, deadline, |song| async move {
            let lyrics = log_failure("netease lyric", client.get_lyrics(song.id).await)?;
            let (lines, format) = netease_lines(&lyrics)?;
            Some(MatchCandidate {
                id: song.id.to_string(),
                source: MatchSource::Netease,
                artist: song.artists.join("/"),
                title: song.name,
                album: song.album,
                duration_ms: song.duration_ms,
                lines,
                format,
                source_score: 4,
                cover_url: song.cover_url.filter(|url| !url.trim().is_empty()),
                recovered_text: false,
            })
        })
        .await
    }

    async fn search_qq(
        &self,
        request: &MatchRequest,
        queries: &[String],
        deadline: tokio::time::Instant,
    ) -> Vec<MatchCandidate> {
        let client = QqMusicClient::with_transport(self.transport.clone());
        let hits = collect(
            queries,
            deadline,
            |song: &QqSearchResult| song.song_mid.clone(),
            |query| {
                let client = &client;
                async move {
                    log_failure(
                        "qq search",
                        client.search(&query, 1, MAX_SOURCE_RESULTS as u32).await,
                    )
                }
            },
        )
        .await;
        let songs = for_detail(request, hits, |song| {
            (
                song.song_name.clone(),
                song.artists.join("/"),
                song.duration_ms,
            )
        });
        collect_details(songs, deadline, |song| {
            let client = &client;
            async move {
                let (lrc, translation) =
                    log_failure("qq lyric", client.get_lyrics(&song.song_mid).await)?;
                let mut lines = parser::parse_lrc(&lrc?);
                if lines.is_empty() {
                    return None;
                }
                if let Some(translation) = translation
                    .as_deref()
                    .filter(|value| !value.trim().is_empty())
                {
                    parser::merge_translation(&mut lines, translation);
                }
                Some(MatchCandidate {
                    cover_url: song.cover_url(),
                    recovered_text: false,
                    id: song.song_mid,
                    source: MatchSource::Qq,
                    artist: song.artists.join("/"),
                    title: song.song_name,
                    album: song.album_name,
                    duration_ms: song.duration_ms,
                    lines,
                    format: LyricFormat::Lrc,
                    source_score: 3,
                })
            }
        })
        .await
    }

    async fn search_kugou(
        &self,
        request: &MatchRequest,
        queries: &[String],
        deadline: tokio::time::Instant,
    ) -> Vec<MatchCandidate> {
        let client = ExternalLyricsClient::new(self.transport.clone());
        let hits = collect(
            queries,
            deadline,
            |song: &KugouSong| song.hash.clone(),
            |query| {
                let client = &client;
                async move { client.kugou_songs(&query).await }
            },
        )
        .await;
        let songs = for_detail(request, hits, |song| {
            (song.title.clone(), song.artist.clone(), song.duration)
        });
        collect_details(songs, deadline, |song| {
            let client = &client;
            async move {
                let lines = client.kugou_lyrics(&song).await?;
                let format = if external::has_word_timing(&lines) {
                    LyricFormat::Yrc
                } else {
                    LyricFormat::Lrc
                };
                Some(MatchCandidate {
                    id: song.hash,
                    source: MatchSource::Kugou,
                    title: song.title,
                    artist: song.artist,
                    album: song.album,
                    duration_ms: song.duration,
                    lines,
                    format,
                    source_score: 4,
                    cover_url: None,
                    recovered_text: false,
                })
            }
        })
        .await
    }

    async fn search_amll(
        &self,
        request: &MatchRequest,
        queries: &[String],
        deadline: tokio::time::Instant,
    ) -> Vec<MatchCandidate> {
        let client = ExternalLyricsClient::new(self.transport.clone());
        let mut hits = collect(
            queries,
            deadline,
            |entry: &AmllEntry| entry.file.clone(),
            |query| {
                let client = &client;
                async move { client.amll_search(&query).await }
            },
        )
        .await;
        hits.sort_by_cached_key(|entry| {
            Reverse((
                external::identity_score(
                    &request.title,
                    &request.artist,
                    &entry.titles,
                    &entry.artists,
                ),
                entry.score,
            ))
        });
        hits.truncate(MAX_DETAIL_RESULTS);
        collect_details(hits, deadline, |entry| {
            let client = &client;
            async move {
                let lines = client.amll_lyrics(&entry.file).await?;
                Some(MatchCandidate {
                    title: entry.titles.first().cloned().unwrap_or_default(),
                    artist: entry.artists.join("/"),
                    album: entry.albums.first().cloned().unwrap_or_default(),
                    duration_ms: external::lyric_end(&lines),
                    source_score: (entry.score / 20).min(10) as i32,
                    id: entry.file,
                    source: MatchSource::AmllTtml,
                    lines,
                    format: LyricFormat::Ttml,
                    cover_url: None,
                    recovered_text: false,
                })
            }
        })
        .await
    }

    async fn search_lrclib(
        &self,
        request: &MatchRequest,
        queries: &[String],
        deadline: tokio::time::Instant,
    ) -> Vec<MatchCandidate> {
        let client = LrcLibClient::with_transport(self.transport.clone());
        let hits = collect(queries, deadline, lrclib_key, |query| {
            let client = &client;
            async move {
                log_failure(
                    "lrclib search",
                    lrclib::search_candidates(client, &query).await,
                )
            }
        })
        .await;
        hits.into_iter()
            .take(MAX_SOURCE_RESULTS)
            .filter_map(|result| lrclib_candidate(result, request.duration_ms, lrclib_key))
            .collect()
    }

    async fn search_youtube(
        &self,
        request: &MatchRequest,
        queries: &[String],
        deadline: tokio::time::Instant,
    ) -> Vec<MatchCandidate> {
        let client = YouTubeClient::with_transport(self.transport.clone());
        let hits = collect(
            queries,
            deadline,
            |result: &YtSearchResult| result.video_id.clone(),
            |query| {
                let client = &client;
                // Android 只搜歌曲分类
                async move {
                    log_failure(
                        "youtube search",
                        client
                            .search_tracks_page(&query, false, None)
                            .await
                            .map(|page| page.items),
                    )
                }
            },
        )
        .await;
        collect_details(for_youtube_detail(request, hits), deadline, |result| {
            let client = &client;
            async move {
                let lyrics =
                    log_failure("youtube lyric", client.get_lyrics(&result.video_id).await)??;
                youtube_candidate(request, result, &lyrics)
            }
        })
        .await
    }
}

async fn rank_searches<Fut>(
    request: &MatchRequest,
    searches: impl IntoIterator<Item = Fut>,
    mut on_results: impl FnMut(&[RankedMatch]),
) -> Vec<RankedMatch>
where
    Fut: Future<Output = (usize, Vec<MatchCandidate>)>,
{
    let mut pending: FuturesUnordered<_> = searches.into_iter().collect();
    let mut batches = Vec::new();
    let mut results = Vec::new();
    while let Some(batch) = pending.next().await {
        batches.push(batch);
        // 按平台原顺序合并，保持同分候选和去重的选择稳定
        batches.sort_by_key(|(index, _)| *index);
        results = rank(
            request,
            batches
                .iter()
                .flat_map(|(_, found)| found.iter().cloned())
                .collect(),
        );
        on_results(&results);
    }
    results
}

fn log_failure<T>(what: &str, result: neri_common::error::AppResult<T>) -> Option<T> {
    result
        .map_err(|error| log::info!(target: "lyric-match", "{what} failed: {error}"))
        .ok()
}

/// 网易云：有逐字 YRC 用 YRC，否则 LRC；翻译、音译并到行上
fn netease_lines(lyrics: &NeteaseLyrics) -> Option<(Vec<LyricLine>, LyricFormat)> {
    let nonblank = |value: &Option<String>| {
        value
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
    };
    let (mut lines, format) = match nonblank(&lyrics.yrc)
        .map(|yrc| parser::parse_yrc(&yrc))
        .filter(|lines| !lines.is_empty())
    {
        Some(lines) => (lines, LyricFormat::Yrc),
        None => (
            parser::parse_auto(&nonblank(&lyrics.lrc)?),
            LyricFormat::Lrc,
        ),
    };
    if lines.is_empty() {
        return None;
    }
    if let Some(translation) = nonblank(&lyrics.ytlrc).or_else(|| nonblank(&lyrics.tlyric)) {
        parser::merge_translation(&mut lines, &translation);
    }
    if let Some(roman) = nonblank(&lyrics.romalrc) {
        parser::merge_roman(&mut lines, &roman);
    }
    Some((lines, format))
}

/// 搜索词：关键字 →「歌名 歌手」→ 歌名，按规整后去重；国内平台先繁转简
fn search_queries(request: &MatchRequest, domestic: bool) -> Vec<String> {
    let metadata = [request.title.trim(), request.artist.trim()]
        .into_iter()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut seen = HashSet::new();
    [
        request.keyword.as_str(),
        metadata.as_str(),
        request.title.as_str(),
    ]
    .into_iter()
    .map(|query| {
        if domestic {
            fast2s::convert(query.trim())
        } else {
            query.trim().to_owned()
        }
    })
    .filter(|query| !query.is_empty() && seen.insert(normalize_text(query)))
    .collect()
}

/// 每个搜索词取前 5 条，按 key 去重保序
async fn collect<T, Search, Fut>(
    queries: &[String],
    deadline: tokio::time::Instant,
    key: impl Fn(&T) -> String,
    search: Search,
) -> Vec<T>
where
    Search: Fn(String) -> Fut,
    Fut: Future<Output = Option<Vec<T>>>,
{
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    // 搜索只用总预算的三分之一，为已命中的歌曲保留歌词详情时间
    let started = tokio::time::Instant::now();
    let query_deadline =
        started + deadline.saturating_duration_since(started) / QUERY_BUDGET_DIVISOR;
    let batches = futures_util::future::join_all(queries.iter().map(|query| {
        let search = &search;
        async move {
            tokio::time::timeout_at(query_deadline, search(query.clone()))
                .await
                .ok()
                .flatten()
        }
    }))
    .await;
    for items in batches.into_iter().flatten() {
        for item in items.into_iter().take(MAX_SOURCE_RESULTS) {
            if seen.insert(key(&item)) {
                found.push(item);
            }
        }
    }
    found
}

async fn collect_details<T, Load, Fut>(
    items: Vec<T>,
    deadline: tokio::time::Instant,
    load: Load,
) -> Vec<MatchCandidate>
where
    Load: Fn(T) -> Fut,
    Fut: Future<Output = Option<MatchCandidate>>,
{
    futures_util::future::join_all(items.into_iter().map(|item| {
        let load = &load;
        async move {
            tokio::time::timeout_at(deadline, load(item))
                .await
                .ok()
                .flatten()
        }
    }))
    .await
    .into_iter()
    .flatten()
    .collect()
}

/// 取详情前的初筛：时长明显不对的不取，其余按「时长相符、标题、歌手、时长」排前 4 个
fn for_detail<T>(
    request: &MatchRequest,
    items: Vec<T>,
    identity: impl Fn(&T) -> (String, String, u64),
) -> Vec<T> {
    let mut items = items
        .into_iter()
        .filter(|item| {
            let duration = identity(item).2;
            request.duration_ms == 0
                || duration == 0
                || duration_compatible(request.duration_ms, duration)
        })
        .collect::<Vec<_>>();
    items.sort_by_cached_key(|item| {
        let (title, artist, duration) = identity(item);
        Reverse((
            request.duration_ms > 0
                && duration > 0
                && duration_compatible(request.duration_ms, duration),
            score_title(&request.title, &title),
            score_artist(&request.artist, &artist),
            score_duration(request.duration_ms, duration),
        ))
    });
    items.truncate(MAX_DETAIL_RESULTS);
    items
}

/// YouTube 不按时长预筛，只按标题、歌手、时长排序取前两首（对齐 Android rankYouTubeForDetailLookup）
fn for_youtube_detail(
    request: &MatchRequest,
    mut items: Vec<YtSearchResult>,
) -> Vec<YtSearchResult> {
    items.sort_by_cached_key(|item| {
        Reverse((
            score_title(&request.title, &item.title),
            score_artist(&request.artist, &item.artist),
            score_duration(request.duration_ms, item.duration_ms),
        ))
    });
    items.truncate(MAX_YOUTUBE_DETAIL_RESULTS);
    items
}

/// 带 LRC 时间戳的歌词原样解析；纯文本按时长均分成 LRC 并按 LRC 计分（对齐 Android searchYouTubeMusic
/// 的 plainLyricsToEditableLrc）。两边都不知道时长时没法均分，留作纯文本。
/// 是否带时间戳与解析器同一口径：只认行首的时间标签，正文里提到的 [12:34] 仍按纯文本处理
fn youtube_candidate(
    request: &MatchRequest,
    result: YtSearchResult,
    lyrics: &str,
) -> Option<MatchCandidate> {
    let lyrics = lyrics.trim();
    if lyrics.is_empty() {
        return None;
    }
    let (lines, format) = if parser::has_lrc_line_timestamp(lyrics) {
        let lines = parser::parse_auto(lyrics);
        let format = if external::has_word_timing(&lines) {
            LyricFormat::Yrc
        } else {
            LyricFormat::Lrc
        };
        (lines, format)
    } else {
        let span = if result.duration_ms > 0 {
            result.duration_ms
        } else {
            request.duration_ms
        };
        let format = if span > 0 {
            LyricFormat::Lrc
        } else {
            LyricFormat::Plain
        };
        (plain_lyrics_to_lines(lyrics, span), format)
    };
    if lines.is_empty() {
        return None;
    }
    Some(MatchCandidate {
        id: result.video_id,
        source: MatchSource::YoutubeMusic,
        title: result.title,
        artist: result.artist,
        album: result.album,
        source_score: if result.duration_ms > 0 { 3 } else { 0 },
        duration_ms: result.duration_ms,
        lines,
        format,
        cover_url: result.thumbnail_url.filter(|url| !url.trim().is_empty()),
        recovered_text: false,
    })
}

/// 纯文本歌词转成歌词行：知道时长时在时长内均分（对齐 Android convertPlainLyricsToEntries），
/// 不知道时长才退回固定行距；固定行距下行数一多，后面的行会排到歌曲结束之后
pub(super) fn plain_lyrics_to_lines(text: &str, span_ms: u64) -> Vec<LyricLine> {
    if span_ms > 0 {
        spread_plain_lyrics(text, span_ms)
    } else {
        super::manager::plain_text_to_lines(text, span_ms)
    }
}

/// 非空行在整首时长内等分，最后一行收到时长末尾（对齐 Android convertPlainLyricsToEntries）
fn spread_plain_lyrics(text: &str, span_ms: u64) -> Vec<LyricLine> {
    let rows: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|row| !row.is_empty())
        .collect();
    let Some(interval) = span_ms.checked_div(rows.len() as u64) else {
        return Vec::new();
    };
    let last = rows.len() - 1;
    rows.into_iter()
        .enumerate()
        .map(|(index, row)| {
            let start_ms = index as u64 * interval;
            LyricLine {
                start_ms,
                duration_ms: if index == last {
                    span_ms - start_ms
                } else {
                    interval
                },
                text: row.to_owned(),
                translation: None,
                roman: None,
                words: Vec::new(),
            }
        })
        .collect()
}

/// 编辑器里 LRCLIB 候选的去重键，时长按秒四舍五入。先取整秒再看余数进位：
/// 时长异常大的记录换算成毫秒时已经饱和到 u64::MAX，再加 500 会溢出
fn lrclib_key(result: &LrcLibLyrics) -> String {
    let seconds = result.duration_ms / 1000 + u64::from(result.duration_ms % 1000 >= 500);
    format!("{}:{}:{seconds}", result.track_name, result.artist_name)
}

/// 时间轴塌缩的记录已经降级成纯文本，这里照样能列出来，但标记为恢复文本
fn lrclib_candidate(
    result: LrcLibLyrics,
    request_duration_ms: u64,
    key: impl Fn(&LrcLibLyrics) -> String,
) -> Option<MatchCandidate> {
    let (lines, format, source_score) = match (result.synced.as_deref(), result.plain.as_deref()) {
        (Some(synced), _) => (parser::parse_lrc(synced), LyricFormat::Lrc, 4),
        (None, Some(plain)) => {
            let span = if result.duration_ms > 0 {
                result.duration_ms
            } else {
                request_duration_ms
            };
            (plain_lyrics_to_lines(plain, span), LyricFormat::Plain, 1)
        }
        (None, None) => return None,
    };
    (!lines.is_empty()).then(|| MatchCandidate {
        id: key(&result),
        recovered_text: result.synced.is_none() && result.plain_recovered,
        source: MatchSource::Lrclib,
        title: result.track_name,
        artist: result.artist_name,
        album: String::new(),
        duration_ms: result.duration_ms,
        lines,
        format,
        source_score,
        cover_url: None,
    })
}

// ---- 打分与排序（对齐 EditableLyricMatchPolicy） ----

pub fn rank(request: &MatchRequest, candidates: Vec<MatchCandidate>) -> Vec<RankedMatch> {
    let usable = candidates
        .into_iter()
        .map(|mut candidate| {
            let lines = std::mem::take(&mut candidate.lines);
            candidate.lines = super::sanitize::sanitize_matched_lines(
                lines,
                &candidate.title,
                &candidate.artist,
                &candidate.album,
            );
            candidate
        })
        .filter(|candidate| {
            candidate
                .lines
                .iter()
                .any(|line| !line.text.trim().is_empty())
        })
        .filter(|candidate| !has_collapsed_timeline(&candidate.lines))
        .collect::<Vec<_>>();
    let mut ranked = Vec::new();
    let mut keys = HashSet::new();
    for candidate in &usable {
        if let Some(result) = score_candidate(request, candidate) {
            keys.insert(identity_key(candidate));
            ranked.push(result);
        }
    }
    // 没过身份门槛但标题/关键字和歌手对得上的，作为低置信度结果列在后面，由用户核对
    for candidate in &usable {
        if keys.contains(&identity_key(candidate)) || !has_match_signal(request, candidate) {
            continue;
        }
        let (timeline_fit, supplemental_score) = supplemental_signals(request, candidate);
        let score = score_title(&request.title, &candidate.title)
            + score_artist(&request.artist, &candidate.artist)
            + score_duration(request.duration_ms, candidate.duration_ms)
            + score_keyword(&request.keyword, candidate)
            + supplemental_score
            + candidate.source_score.clamp(0, 20);
        ranked.push(ranked_match(
            request,
            candidate,
            score,
            MatchConfidence::Low,
            timeline_fit,
        ));
    }
    let mut seen = HashSet::new();
    ranked.retain(|result| {
        seen.insert(format!(
            "{:?}:{}:{}:{}",
            result.source,
            normalize_text(&result.title),
            normalize_text(&result.artist),
            lines_hash(&result.lines)
        ))
    });
    ranked.sort_by(|left, right| compare_results(left, right, request.prefer_word_timed));
    ranked.truncate(MAX_RESULTS);
    ranked
}

fn identity_key(candidate: &MatchCandidate) -> String {
    format!(
        "{:?}:{}:{}:{}",
        candidate.source,
        normalize_text(&candidate.title),
        normalize_text(&candidate.artist),
        lines_hash(&candidate.lines)
    )
}

fn lines_hash(lines: &[LyricLine]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for line in lines {
        line.start_ms.hash(&mut hasher);
        line.text.hash(&mut hasher);
    }
    hasher.finish()
}

fn score_candidate(request: &MatchRequest, candidate: &MatchCandidate) -> Option<RankedMatch> {
    let title_score = score_title(&request.title, &candidate.title);
    let artist_score = score_artist(&request.artist, &candidate.artist);
    let album_score = score_album(&request.album, &candidate.album);
    let duration_score = score_duration(request.duration_ms, candidate.duration_ms);
    let quality_score = score_quality(candidate);
    let word_timing_score =
        if request.prefer_word_timed && external::has_word_timing(&candidate.lines) {
            WORD_TIMED_BONUS
        } else {
            0
        };
    let keyword_score = score_keyword(&request.keyword, candidate);
    let keyword_fallback = is_placeholder(&request.title) || is_placeholder(&request.artist);
    let primary_artist = has_primary_artist(&request.artist, &candidate.artist);
    let duration_signal = request.duration_ms == 0
        || candidate.duration_ms == 0
        || duration_compatible(request.duration_ms, candidate.duration_ms);
    let reliable = is_reliable_identity(
        &request.title,
        &request.artist,
        &candidate.title,
        &candidate.artist,
    );
    let plausible = is_plausible_identity(
        &request.title,
        &request.artist,
        &candidate.title,
        &candidate.artist,
        duration_signal,
    ) || (keyword_fallback && (keyword_score > 0 || title_score >= 20));
    if !plausible {
        return None;
    }
    let (timeline_fit, supplemental_score) = supplemental_signals(request, candidate);
    let score = title_score
        + artist_score
        + album_score
        + duration_score
        + quality_score
        + word_timing_score
        + keyword_score
        + supplemental_score
        + candidate.source_score.clamp(0, 20);
    if score < MIN_MATCH_SCORE {
        return None;
    }
    let confidence = if timeline_fit == TimelineFit::Overflows {
        MatchConfidence::Low
    } else if reliable && duration_signal && may_be_high_confidence(request, candidate) {
        MatchConfidence::High
    } else if (primary_artist && duration_signal && title_score >= 20)
        || (title_score >= MIN_RELIABLE_TITLE_SCORE && duration_signal)
    {
        MatchConfidence::Medium
    } else {
        MatchConfidence::Low
    };
    Some(ranked_match(
        request,
        candidate,
        score,
        confidence,
        timeline_fit,
    ))
}

/// 自动取词和默认歌词源只认 High，下面两种身份对得上也最多给到 Medium，留在编辑器里由用户核对
/// （与 Android 的差异，Android 两种都会给 High）：从塌缩时间轴恢复的纯文本，时间轴是均分出来的；
/// 曲目不是现场版，候选却在标题或专辑名上标了现场版（标题上的现场标记已经让 is_reliable_identity
/// 不成立，这里补上只写在专辑名里的情况）
fn may_be_high_confidence(request: &MatchRequest, candidate: &MatchCandidate) -> bool {
    !candidate.recovered_text
        && (is_live_version(&request.title, "")
            || is_live_album(&request.album)
            || !(is_live_version(&candidate.title, "") || is_live_album(&candidate.album)))
}

/// 专辑名封顶用的现场标记比 is_live_version 严：ラブライブ!、Love Live!、Live Through This、
/// ドライブ・マイ・カー 这类录音室专辑名只是碰巧含 live / ライブ，误判会让录音室歌词进不了自动匹配。
/// 英文 live 只认括号或破折号后的标注、Live at/in/from 和单独成名；ライブ 前面不能紧跟片假名
fn is_live_album(album: &str) -> bool {
    static LIVE_ALBUM: OnceLock<Regex> = OnceLock::new();
    LIVE_ALBUM
        .get_or_init(|| {
            Regex::new(concat!(
                r"(?i)[(\[（【]\s*live\b|\blive\s*[)\]）】]|[-–—]\s*live\b|\blive\s+(?:at|in|from|on)\b",
                r"|^\s*live\s*(?:$|\d)|\b(?:concert|unplugged)\b",
                r"|现场|現場|演唱会|演唱會|音乐会|音樂會|巡演|(?:^|[^\p{Katakana}ー])ライブ",
            ))
            .unwrap()
        })
        .is_match(album)
}

/// 时间轴和现场版两项补充信号。Android 还按 LRC 头部 [ti:]/[ar:]/[al:] 加减分，但它在打分前
/// 已经 sanitize 掉这些标签行，实际恒为 0，这里不接
fn supplemental_signals(request: &MatchRequest, candidate: &MatchCandidate) -> (TimelineFit, i32) {
    let fit = timeline_fit(request.duration_ms, candidate);
    let timeline_score = match fit {
        TimelineFit::Fits => TIMELINE_FIT_BONUS,
        TimelineFit::Overflows => -TIMELINE_OVERFLOW_PENALTY,
        TimelineFit::Unknown => 0,
    };
    (
        fit,
        timeline_score
            + score_version_preference(&request.title, &candidate.title, &candidate.album),
    )
}

/// 只看自带时间轴的 LRC/YRC，纯文本的时间轴是按时长均分出来的，不能当证据。
/// 最后一行越过歌曲时长加容差，基本可以确定是加长版、现场版这类其他版本
fn timeline_fit(expected_ms: u64, candidate: &MatchCandidate) -> TimelineFit {
    timeline_end_ms(candidate).map_or(TimelineFit::Unknown, |end_ms| {
        fit_of_timeline_end(expected_ms, end_ms)
    })
}

/// LRCLIB 兜底歌词和自动匹配用同一套容差：LRC 时间轴越过歌曲时长时，自动匹配会把它降级淘汰
pub(super) fn lrc_timeline_overflows(expected_ms: u64, lines: &[LyricLine]) -> bool {
    latest_text_line_end(lines, false)
        .is_some_and(|end_ms| fit_of_timeline_end(expected_ms, end_ms) == TimelineFit::Overflows)
}

fn fit_of_timeline_end(expected_ms: u64, end_ms: u64) -> TimelineFit {
    if expected_ms == 0 {
        return TimelineFit::Unknown;
    }
    let tolerance = TIMELINE_MIN_TOLERANCE_MS.max(expected_ms * TIMELINE_TOLERANCE_PERCENT / 100);
    if end_ms > expected_ms.saturating_add(tolerance) {
        TimelineFit::Overflows
    } else if end_ms.saturating_mul(100) >= expected_ms * TIMELINE_MIN_COVERAGE_PERCENT {
        TimelineFit::Fits
    } else {
        TimelineFit::Unknown
    }
}

/// 有正文的最晚一行：LRC 取起点，YRC 的行时长来自行头，取起点加时长
fn timeline_end_ms(candidate: &MatchCandidate) -> Option<u64> {
    let with_duration = match candidate.format {
        LyricFormat::Lrc => false,
        LyricFormat::Yrc => true,
        LyricFormat::Ttml | LyricFormat::Plain => return None,
    };
    latest_text_line_end(&candidate.lines, with_duration)
}

fn latest_text_line_end(lines: &[LyricLine], with_duration: bool) -> Option<u64> {
    lines
        .iter()
        .filter(|line| !line.text.trim().is_empty())
        .map(|line| {
            if with_duration {
                line.start_ms.saturating_add(line.duration_ms)
            } else {
                line.start_ms
            }
        })
        .max()
}

fn is_live_version(title: &str, album: &str) -> bool {
    static LIVE: OnceLock<Regex> = OnceLock::new();
    let live = LIVE.get_or_init(|| {
        Regex::new(r"(?i)\blive\b|\bconcert\b|\bunplugged\b|现场|現場|演唱会|演唱會|音乐会|音樂會|巡演|ライブ")
            .unwrap()
    });
    live.is_match(title) || live.is_match(album)
}

/// 标题明确是现场版时优先现场版歌词；否则优先录音室版，免得把演唱会口白和报幕嵌进录音室音轨
fn score_version_preference(
    expected_title: &str,
    candidate_title: &str,
    candidate_album: &str,
) -> i32 {
    match (
        is_live_version(expected_title, ""),
        is_live_version(candidate_title, candidate_album),
    ) {
        (true, true) => LIVE_VERSION_MATCH_BONUS,
        (true, false) => -LIVE_VERSION_MISSING_PENALTY,
        (false, true) => -STUDIO_VERSION_LIVE_PENALTY,
        (false, false) => 0,
    }
}

fn ranked_match(
    request: &MatchRequest,
    candidate: &MatchCandidate,
    score: i32,
    confidence: MatchConfidence,
    timeline_fit: TimelineFit,
) -> RankedMatch {
    RankedMatch {
        id: candidate.id.clone(),
        source: candidate.source,
        title: candidate.title.clone(),
        artist: candidate.artist.clone(),
        album: candidate.album.clone(),
        duration_ms: candidate.duration_ms,
        format: candidate.format,
        score,
        duration_delta_ms: (request.duration_ms > 0 && candidate.duration_ms > 0)
            .then(|| request.duration_ms.abs_diff(candidate.duration_ms)),
        confidence,
        word_timed: external::has_word_timing(&candidate.lines),
        has_translation: candidate.lines.iter().any(|line| {
            line.translation
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        }),
        has_romanization: candidate.lines.iter().any(|line| {
            line.roman
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        }),
        timeline_fit,
        cover_url: candidate.cover_url.clone(),
        lines: candidate.lines.clone(),
        recovered_text: candidate.recovered_text,
    }
}

/// 偏好逐字时逐字结果整体提一档，再按置信度、分数、时长差、平台排
fn compare_results(left: &RankedMatch, right: &RankedMatch, prefer_word_timed: bool) -> Ordering {
    let word_tier = if prefer_word_timed {
        right.word_timed.cmp(&left.word_timed)
    } else {
        Ordering::Equal
    };
    word_tier
        .then(right.confidence.cmp(&left.confidence))
        .then(right.score.cmp(&left.score))
        .then(
            left.duration_delta_ms
                .unwrap_or(u64::MAX)
                .cmp(&right.duration_delta_ms.unwrap_or(u64::MAX)),
        )
        .then(right.source.priority().cmp(&left.source.priority()))
        .then(left.source.ordinal().cmp(&right.source.ordinal()))
        .then_with(|| normalize_text(&left.title).cmp(&normalize_text(&right.title)))
}

fn has_match_signal(request: &MatchRequest, candidate: &MatchCandidate) -> bool {
    let title_score = score_title(&request.title, &candidate.title);
    let artist_score = score_artist(&request.artist, &candidate.artist);
    let keyword_score = score_keyword(&request.keyword, candidate);
    if artist_score >= MIN_RELIABLE_ARTIST_SCORE || candidate.artist.trim().is_empty() {
        return title_score >= 20 || keyword_score > 0;
    }
    // 与 Android hasLyricMatchSignal 的差异（#53，Android 待同步）：关键字没带曲目歌手，说明用户
    // 只按歌名搜。B 站翻唱的「歌手」是 UP 主，按歌手卡会把原唱歌词全部滤掉，此时只要候选对得上
    // 关键字就列出，仍是低置信度，由用户预览核对
    keyword_score > 0 && !keyword_names_artist(request)
}

/// 关键字里有没有作为独立词出现的曲目歌手；歌名里碰巧含歌手名（歌手「信」、搜「信仰」）不算。
/// 两边都和 score_keyword 的模糊匹配一样去掉重音，输入「Beyonce」也认得出「Beyoncé」
fn keyword_names_artist(request: &MatchRequest) -> bool {
    let fold = |value: &str| normalize_text(&fold_search_text(value, true));
    let keyword = format!(" {} ", fold(&request.keyword));
    split_artists(&request.artist)
        .iter()
        .map(|artist| fold(artist))
        .any(|artist| !artist.is_empty() && keyword.contains(&format!(" {artist} ")))
}

/// 至少 3 行、所有行时间戳都一样：时间轴塌缩，不能用来同步
pub(super) fn has_collapsed_timeline(lines: &[LyricLine]) -> bool {
    let timed = lines
        .iter()
        .filter(|line| !line.text.trim().is_empty())
        .map(|line| line.start_ms)
        .collect::<Vec<_>>();
    timed.len() >= 3 && timed.iter().collect::<HashSet<_>>().len() < 2
}

pub fn duration_compatible(expected: u64, candidate: u64) -> bool {
    if expected == 0 || candidate == 0 {
        return false;
    }
    let tolerance = 7_000.max(expected * 6 / 100).min(15_000);
    expected.abs_diff(candidate) <= tolerance
}

pub fn score_title(expected: &str, candidate: &str) -> i32 {
    let expected = normalize_text(expected);
    let candidate = normalize_text(candidate);
    if expected.is_empty() || candidate.is_empty() {
        return 0;
    }
    if candidate == expected {
        80
    } else if candidate.starts_with(&format!("{expected} ")) {
        68
    } else if expected.starts_with(&format!("{candidate} ")) {
        62
    } else if candidate.contains(&expected) || expected.contains(&candidate) {
        52
    } else {
        (token_overlap(&expected, &candidate) * 44.0).round() as i32
    }
}

pub fn score_artist(expected: &str, candidate: &str) -> i32 {
    let expected_artists = split_artists(expected);
    let candidate_artists = split_artists(candidate);
    if expected_artists.is_empty() || candidate_artists.is_empty() {
        return 0;
    }
    if expected_artists == candidate_artists {
        return 55;
    }
    if expected_artists.is_subset(&candidate_artists) {
        return 46;
    }
    let shared = expected_artists.intersection(&candidate_artists).count() as i32;
    if shared > 0 {
        return 28 + 18 * shared / (expected_artists.len() as i32).max(1);
    }
    expected_artists
        .iter()
        .flat_map(|expected| {
            candidate_artists.iter().map(move |candidate| {
                if expected == candidate || candidate.starts_with(&format!("{expected} ")) {
                    24
                } else {
                    (token_overlap(expected, candidate) * 20.0).round() as i32
                }
            })
        })
        .max()
        .unwrap_or(0)
}

fn score_album(expected: &str, candidate: &str) -> i32 {
    let expected = normalize_text(expected);
    let candidate = normalize_text(candidate);
    if expected.is_empty() || candidate.is_empty() {
        0
    } else if candidate == expected {
        8
    } else if candidate.contains(&expected) || expected.contains(&candidate) {
        4
    } else {
        0
    }
}

pub fn score_duration(expected: u64, candidate: u64) -> i32 {
    if expected == 0 || candidate == 0 {
        return 0;
    }
    let delta = expected.abs_diff(candidate);
    if duration_compatible(expected, candidate) {
        (42 - (delta / 500) as i32).max(22)
    } else {
        -((delta / 3_000).min(48) as i32)
    }
}

fn score_quality(candidate: &MatchCandidate) -> i32 {
    let translation = candidate.lines.iter().any(|line| {
        line.translation
            .as_deref()
            .is_some_and(|value| !value.trim().is_empty())
    });
    candidate.format.quality() + if translation { 5 } else { 0 } + candidate.source.quality()
}

fn score_keyword(keyword: &str, candidate: &MatchCandidate) -> i32 {
    let query = fast2s::convert(keyword.trim());
    if query.trim().is_empty() {
        return 0;
    }
    let values =
        [&candidate.title, &candidate.artist, &candidate.album].map(|value| fast2s::convert(value));
    match fuzzy_score(&query, &values) {
        Some(fuzzy) => (48 - fuzzy / 2).clamp(12, 48),
        None => 0,
    }
}

fn is_placeholder(value: &str) -> bool {
    matches!(
        normalize_text(value).as_str(),
        "unknown"
            | "unknown artist"
            | "unknown song"
            | "unknown title"
            | "未知"
            | "未知歌手"
            | "未知歌曲"
            | "未知标题"
    )
}

pub fn is_reliable_identity(
    expected_title: &str,
    expected_artist: &str,
    candidate_title: &str,
    candidate_artist: &str,
) -> bool {
    if [
        expected_title,
        expected_artist,
        candidate_title,
        candidate_artist,
    ]
    .iter()
    .any(|value| value.trim().is_empty())
    {
        return false;
    }
    if version_signature(expected_title) != version_signature(candidate_title) {
        return false;
    }
    let Some(primary) = artist_segments(expected_artist).into_iter().next() else {
        return false;
    };
    let primary_matches = split_artists(candidate_artist)
        .iter()
        .any(|name| *name == primary || has_collaborator_suffix(name, &primary));
    primary_matches
        && canonical_title(expected_title) == canonical_title(candidate_title)
        && score_title(expected_title, candidate_title) >= MIN_RELIABLE_TITLE_SCORE
        && score_artist(expected_artist, candidate_artist) >= MIN_RELIABLE_ARTIST_SCORE
}

fn is_plausible_identity(
    expected_title: &str,
    expected_artist: &str,
    candidate_title: &str,
    candidate_artist: &str,
    duration_compatible: bool,
) -> bool {
    if is_reliable_identity(
        expected_title,
        expected_artist,
        candidate_title,
        candidate_artist,
    ) {
        return true;
    }
    let title_score = score_title(expected_title, candidate_title);
    let artist_score = score_artist(expected_artist, candidate_artist);
    (has_primary_artist(expected_artist, candidate_artist)
        && title_score >= 20
        && duration_compatible)
        || (title_score >= MIN_RELIABLE_TITLE_SCORE
            && duration_compatible
            && candidate_artist.trim().is_empty())
        || (title_score >= 20 && artist_score >= MIN_RELIABLE_ARTIST_SCORE && duration_compatible)
}

fn has_primary_artist(expected: &str, candidate: &str) -> bool {
    let Some(primary) = artist_segments(expected).into_iter().next() else {
        return false;
    };
    split_artists(candidate).contains(&primary)
}

/// 「主歌手 and/with/x 嘉宾」算同一主歌手，「主歌手 Tribute」不算
fn has_collaborator_suffix(candidate: &str, primary: &str) -> bool {
    let Some(rest) = candidate.strip_prefix(&format!("{primary} ")) else {
        return false;
    };
    let connective = rest.trim_start().split(' ').next().unwrap_or_default();
    matches!(
        connective,
        "and" | "with" | "x" | "vs" | "versus" | "和" | "与"
    )
}

fn split_artists(value: &str) -> HashSet<String> {
    std::iter::once(normalize_text(value))
        .chain(artist_segments(value))
        .filter(|value| !value.is_empty())
        .collect()
}

fn artist_segments(value: &str) -> Vec<String> {
    static FEATURED: OnceLock<Regex> = OnceLock::new();
    static HARD: OnceLock<Regex> = OnceLock::new();
    let featured =
        FEATURED.get_or_init(|| Regex::new(r"(?i)\b(?:feat\.?|ft\.?|featuring)\b").unwrap());
    let hard = HARD.get_or_init(|| Regex::new(r"[/,，、&+]|\s+[xX]\s+").unwrap());
    featured
        .split(value)
        .flat_map(|segment| hard.split(segment))
        .map(normalize_text)
        .filter(|value| !value.is_empty())
        .collect()
}

fn version_signature(value: &str) -> HashSet<String> {
    let mut signature: HashSet<String> = version_modifier()
        .find_iter(&normalize_text(value))
        .map(|found| {
            if found.as_str() == "remastered" {
                "remaster".to_owned()
            } else {
                found.as_str().to_owned()
            }
        })
        .collect();
    // concert、unplugged、巡演这类现场标记不在版本词里，单独归到 live
    if is_live_version(value, "") {
        signature.insert("live".to_owned());
    }
    signature
}

fn version_modifier() -> &'static Regex {
    static VERSION: OnceLock<Regex> = OnceLock::new();
    VERSION.get_or_init(|| {
        Regex::new(r"\b(?:remaster(?:ed)?|remix|live|acoustic|instrumental|karaoke|demo|cover|rework|slowed|sped\s+up|version|edit|extended|radio|clean|explicit)\b").unwrap()
    })
}

fn canonical_title(value: &str) -> String {
    static DESCRIPTOR: OnceLock<Regex> = OnceLock::new();
    static SPACES: OnceLock<Regex> = OnceLock::new();
    let words = "official|audio|video|lyrics?|visualizer|hd|hq|4k|mv|官方|官方版|官方视频|音频|歌词|歌词版|高清|完整版";
    let descriptor = DESCRIPTOR
        .get_or_init(|| Regex::new(&format!(r"(?:\s+|^)(?:{words})(?:\s+(?:{words}))*$")).unwrap());
    let without_descriptor = descriptor.replace(&normalize_text(value), " ").into_owned();
    let without_version = version_modifier().replace_all(&without_descriptor, " ");
    SPACES
        .get_or_init(|| Regex::new(r"\s+").unwrap())
        .replace_all(&without_version, " ")
        .trim()
        .to_owned()
}

fn token_overlap(left: &str, right: &str) -> f64 {
    let left = left
        .split(' ')
        .filter(|token| !token.is_empty())
        .collect::<HashSet<_>>();
    let right = right
        .split(' ')
        .filter(|token| !token.is_empty())
        .collect::<HashSet<_>>();
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    left.intersection(&right).count() as f64 / left.len().max(right.len()) as f64
}

/// 与 Android normalizeLyricMatchText 一致：繁转简、NFKC、小写、现场标记归成 live、去 feat 和括号、
/// 非字母数字变空格
pub fn normalize_text(value: &str) -> String {
    static LIVE_VERSION: OnceLock<Regex> = OnceLock::new();
    static CJK_LIVE: OnceLock<Regex> = OnceLock::new();
    static FEAT: OnceLock<Regex> = OnceLock::new();
    static BRACKETS: OnceLock<Regex> = OnceLock::new();
    static NON_WORD: OnceLock<Regex> = OnceLock::new();
    static SPACES: OnceLock<Regex> = OnceLock::new();
    let text = fast2s::convert(value)
        .nfkc()
        .collect::<String>()
        .to_lowercase();
    // 现场版在各平台有中英日多种写法，统一成 live 才能参与标题与版本比较
    let text = LIVE_VERSION
        .get_or_init(|| Regex::new(r"(?:现场|現場|演唱会|演唱會|ライブ|live)版").unwrap())
        .replace_all(&text, " live ");
    let text = CJK_LIVE
        .get_or_init(|| Regex::new(r"现场|現場|演唱会|演唱會|ライブ").unwrap())
        .replace_all(&text, " live ")
        .replace('&', " and ");
    let text = FEAT
        .get_or_init(|| Regex::new(r"\b(?:feat|ft|featuring)\.?\b").unwrap())
        .replace_all(&text, " ");
    let text = BRACKETS
        .get_or_init(|| Regex::new(r"[(){}\[\]【】（）]").unwrap())
        .replace_all(&text, " ");
    let text = NON_WORD
        .get_or_init(|| Regex::new(r"[^\p{L}\p{N}]+").unwrap())
        .replace_all(&text, " ");
    SPACES
        .get_or_init(|| Regex::new(r"\s+").unwrap())
        .replace_all(text.trim(), " ")
        .into_owned()
}

// ---- 关键字模糊匹配（对齐 Android SearchTextMatcher，不含拼音候选） ----

const WHOLE_TEXT_BIAS: i32 = 0;
const SPLIT_TOKEN_BIAS: i32 = 2;
const COMPACT_TOKEN_BIAS: i32 = 4;
const ACRONYM_BIAS: i32 = 10;
const PREFIX_MATCH_SCORE: i32 = 16;
const CONTAINS_MATCH_SCORE: i32 = 48;
const FUZZY_MATCH_SCORE: i32 = 96;

/// 每个查询词取最佳候选的分数之和，越小越好；有词完全对不上时为 None
pub fn fuzzy_score(query: &str, values: &[String]) -> Option<i32> {
    let tokens = search_tokens(&fold_search_text(query, true));
    if tokens.is_empty() {
        return Some(0);
    }
    let mut best_bias = HashMap::<String, i32>::new();
    for value in values {
        for (text, bias) in candidate_tokens(value) {
            best_bias
                .entry(text)
                .and_modify(|current| *current = (*current).min(bias))
                .or_insert(bias);
        }
    }
    if best_bias.is_empty() {
        return None;
    }
    tokens.iter().try_fold(0, |total, token| {
        best_bias
            .iter()
            .filter_map(|(text, bias)| match_score(token, text, *bias))
            .min()
            .map(|best| total + best)
    })
}

fn fold_search_text(value: &str, lowercase: bool) -> String {
    value
        .trim()
        .nfkd()
        .filter(|character| !is_combining_mark(*character))
        .map(|character| {
            if character == '\u{3000}' {
                ' '
            } else {
                character
            }
        })
        .flat_map(|character| {
            let lowered: Vec<char> = if lowercase {
                character.to_lowercase().collect()
            } else {
                vec![character]
            };
            lowered
        })
        .collect()
}

fn search_tokens(value: &str) -> Vec<String> {
    static SEPARATOR: OnceLock<Regex> = OnceLock::new();
    SEPARATOR
        .get_or_init(|| Regex::new(r"[^\p{L}\p{Nd}]+").unwrap())
        .split(value)
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect()
}

fn split_camel(value: &str) -> Vec<String> {
    let characters = value.chars().collect::<Vec<_>>();
    let mut parts = Vec::new();
    let mut start = 0;
    for index in 1..characters.len() {
        if characters[index - 1].is_lowercase() && characters[index].is_uppercase() {
            parts.push(
                characters[start..index]
                    .iter()
                    .collect::<String>()
                    .to_lowercase(),
            );
            start = index;
        }
    }
    parts.push(
        characters[start..]
            .iter()
            .collect::<String>()
            .to_lowercase(),
    );
    parts
}

fn candidate_tokens(value: &str) -> Vec<(String, i32)> {
    let normalized = fold_search_text(value, true);
    if normalized.trim().is_empty() {
        return Vec::new();
    }
    let split = search_tokens(&fold_search_text(value, false))
        .iter()
        .flat_map(|token| split_camel(token))
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>();
    let compact = split.concat();
    let acronym = split
        .iter()
        .filter_map(|token| token.chars().next())
        .collect::<String>();
    let mut tokens = vec![(normalized, WHOLE_TEXT_BIAS)];
    tokens.extend(split.into_iter().map(|token| (token, SPLIT_TOKEN_BIAS)));
    if !compact.is_empty() {
        tokens.push((compact, COMPACT_TOKEN_BIAS));
    }
    if acronym.chars().count() > 1 {
        tokens.push((acronym, ACRONYM_BIAS));
    }
    tokens
}

fn match_score(query: &str, text: &str, bias: i32) -> Option<i32> {
    let query_length = query.chars().count() as i32;
    let text_length = text.chars().count() as i32;
    if query == text {
        Some(bias)
    } else if text.starts_with(query) {
        Some(PREFIX_MATCH_SCORE + bias + (text_length - query_length))
    } else if let Some(byte_index) = text.find(query) {
        Some(CONTAINS_MATCH_SCORE + bias + text[..byte_index].chars().count() as i32 * 2)
    } else if query_length > 1 {
        let gap = subsequence_gap(text, query)?;
        allows_fuzzy(query, text, gap)
            .then(|| FUZZY_MATCH_SCORE + bias + gap * 4 + (text_length - query_length))
    } else {
        None
    }
}

fn allows_fuzzy(query: &str, text: &str, gap: i32) -> bool {
    let ascii_token = |value: &str| {
        !value.is_empty()
            && value
                .chars()
                .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit())
    };
    if !ascii_token(query) || !ascii_token(text) {
        return true;
    }
    if query.chars().next() != text.chars().next() {
        return false;
    }
    gap <= (query.chars().count() as i32).max(1)
}

/// query 作为子序列出现在 text 中时，首尾之间多出来的字符数
fn subsequence_gap(text: &str, query: &str) -> Option<i32> {
    let query = query.chars().collect::<Vec<_>>();
    let mut matched = 0;
    let mut start = None;
    let mut end = 0;
    for (index, character) in text.chars().enumerate() {
        if matched < query.len() && character == query[matched] {
            start.get_or_insert(index);
            end = index;
            matched += 1;
        }
    }
    let start = start?;
    (matched == query.len()).then(|| (end - start + 1) as i32 - query.len() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(start_ms: u64, text: &str) -> LyricLine {
        LyricLine {
            start_ms,
            duration_ms: 1_000,
            text: text.into(),
            translation: None,
            roman: None,
            words: Vec::new(),
        }
    }

    fn lrc_lines(count: u64) -> Vec<LyricLine> {
        (0..count)
            .map(|index| line(index * 4_000, &format!("line {index}")))
            .collect()
    }

    fn request(title: &str, artist: &str, duration_ms: u64) -> MatchRequest {
        MatchRequest {
            keyword: format!("{title} {artist}"),
            title: title.into(),
            artist: artist.into(),
            album: String::new(),
            duration_ms,
            prefer_word_timed: true,
            sources: MatchSource::SEARCH_ORDER.to_vec(),
        }
    }

    fn candidate(
        source: MatchSource,
        title: &str,
        artist: &str,
        duration_ms: u64,
    ) -> MatchCandidate {
        MatchCandidate {
            id: format!("{source:?}:{title}:{artist}"),
            source,
            title: title.into(),
            artist: artist.into(),
            album: String::new(),
            duration_ms,
            lines: lrc_lines(6),
            format: LyricFormat::Lrc,
            source_score: 4,
            cover_url: None,
            recovered_text: false,
        }
    }

    #[test]
    fn text_is_normalized_like_android() {
        assert_eq!(
            normalize_text("  Hello (feat. Someone) & Friends!  "),
            "hello someone and friends"
        );
        assert_eq!(
            normalize_text("愛你【Live】"),
            "爱你 live",
            "繁转简、去括号"
        );
        assert_eq!(
            normalize_text("ＡＢＣ　１２３"),
            "abc 123",
            "NFKC 把全角变半角"
        );
    }

    #[test]
    fn title_and_artist_scores_follow_the_android_table() {
        assert_eq!(score_title("Lemon", "Lemon"), 80);
        assert_eq!(score_title("Lemon", "Lemon Remix"), 68);
        assert_eq!(score_title("Lemon Remix", "Lemon"), 62);
        assert_eq!(score_title("unravel", "unravel acoustic version"), 68);
        assert_eq!(score_title("Lemon", "Peach"), 0);
        assert_eq!(
            score_artist("米津玄師", "米津玄师"),
            55,
            "繁简不同也算同一歌手"
        );
        assert_eq!(score_artist("A", "A / B"), 46, "期望歌手全在候选里");
        assert_eq!(
            score_artist("A / B", "A/B/C"),
            40,
            "共享两位：28 + 18 × 2 / 3（整体名也算一个）"
        );
        assert_eq!(score_artist("A / B", "A / C"), 34);
        assert_eq!(score_artist("Artist One", "Artist One Tribute"), 24);
    }

    #[test]
    fn duration_tolerance_and_score_follow_android() {
        assert!(duration_compatible(100_000, 107_000), "7 s 下限");
        assert!(!duration_compatible(100_000, 107_001));
        assert!(duration_compatible(200_000, 212_000), "6%");
        assert!(duration_compatible(300_000, 315_000), "6% 封顶 15 s");
        assert!(!duration_compatible(300_000, 315_001));
        assert_eq!(score_duration(200_000, 200_000), 42);
        assert_eq!(score_duration(200_000, 206_000), 30);
        assert_eq!(score_duration(200_000, 260_000), -20);
        assert_eq!(score_duration(0, 200_000), 0);
    }

    #[test]
    fn version_mismatch_is_not_a_reliable_identity() {
        assert!(is_reliable_identity(
            "Lemon",
            "米津玄師",
            "Lemon",
            "米津玄师"
        ));
        assert!(!is_reliable_identity(
            "Lemon",
            "米津玄師",
            "Lemon (Live)",
            "米津玄师"
        ));
        assert!(
            is_reliable_identity("Lemon", "米津玄師", "Lemon (Official Audio)", "米津玄師"),
            "官方音频这类描述不算版本"
        );
        assert!(is_reliable_identity(
            "Song",
            "Artist One",
            "Song",
            "Artist One and Guest"
        ));
        assert!(!is_reliable_identity(
            "Song",
            "Artist One",
            "Song",
            "Artist One Tribute"
        ));
    }

    #[test]
    fn cjk_live_markers_normalize_to_live() {
        assert_eq!(normalize_text("晴天 (现场版)"), "晴天 live");
        assert_eq!(normalize_text("晴天 現場"), "晴天 live");
        assert_eq!(normalize_text("Song ライブ"), "song live");
        assert!(
            is_reliable_identity("晴天 (Live)", "周杰伦", "晴天 现场版", "周杰伦"),
            "中英文现场标记是同一个版本"
        );
        assert!(!is_reliable_identity(
            "晴天",
            "周杰伦",
            "晴天 (现场版)",
            "周杰伦"
        ));
        assert_eq!(
            version_signature("Song (Unplugged)"),
            version_signature("Song (Live)"),
            "unplugged、concert 也归到 live"
        );
    }

    fn timed(format: LyricFormat, lines: Vec<LyricLine>) -> MatchCandidate {
        let mut found = candidate(MatchSource::Netease, "Signal", "Artist", 0);
        found.format = format;
        found.lines = lines;
        found
    }

    #[test]
    fn timeline_end_uses_the_latest_timed_line_like_android() {
        let lrc = |text: &str| timed(LyricFormat::Lrc, parser::parse_lrc(text));
        assert_eq!(
            timeline_end_ms(&lrc(
                "[ti:Signal]\n[ar:Artist]\n[00:01.00]First\n[03:10.50][00:20.00]Chorus\n[03:59.00]"
            )),
            Some(190_500),
            "头部标签和没有正文的时间戳不算"
        );
        assert_eq!(
            timeline_end_ms(&lrc(
                "[03:20.00]Outro first\n[00:05.00]Intro later\n[01:00.00]Middle"
            )),
            Some(200_000)
        );
        let late_seconds = lrc("[00:10.00]Start\n[01:99.90]Late line");
        assert_eq!(
            timeline_end_ms(&late_seconds),
            Some(159_900),
            "秒数超过 59 时和播放解析器一样计入"
        );
        assert_eq!(timeline_fit(100_000, &late_seconds), TimelineFit::Overflows);
        let yrc = timed(
            LyricFormat::Yrc,
            parser::parse_yrc("[1000,2000](1000,500,0)Hello\n[200000,4500](200000,4500,0)Bye"),
        );
        assert_eq!(timeline_end_ms(&yrc), Some(204_500), "YRC 取行头起点加时长");
    }

    #[test]
    fn lrclib_candidates_mark_text_recovered_from_a_collapsed_timeline() {
        let record =
            |synced: Option<&str>, plain: Option<&str>, plain_recovered: bool| LrcLibLyrics {
                track_name: "Signal".into(),
                artist_name: "Artist".into(),
                duration_ms: 180_000,
                synced: synced.map(str::to_owned),
                plain: plain.map(str::to_owned),
                plain_recovered,
            };
        let key = |found: &LrcLibLyrics| found.track_name.clone();
        let convert =
            |found| lrclib_candidate(found, 200_000, key).map(|c| (c.format, c.recovered_text));

        assert_eq!(
            convert(record(None, Some("one\ntwo"), true)),
            Some((LyricFormat::Plain, true))
        );
        assert_eq!(
            convert(record(None, Some("one\ntwo"), false)),
            Some((LyricFormat::Plain, false)),
            "记录自带的纯文本不算恢复文本"
        );
        assert_eq!(
            convert(record(Some("[00:01.00]one"), Some("one"), false)),
            Some((LyricFormat::Lrc, false))
        );
        assert_eq!(convert(record(None, None, false)), None);
        let plain = lrclib_candidate(record(None, Some("one\ntwo"), true), 200_000, key).unwrap();
        assert_eq!(plain.lines.len(), 2);
    }

    #[test]
    fn lrclib_key_rounds_to_seconds_without_overflowing() {
        let record = |duration| neri_platform::api::lrclib::LrcLibResult {
            id: 1,
            track_name: "Signal".into(),
            artist_name: "Artist".into(),
            duration,
            synced_lyrics: Some("[00:01.00]one".into()),
            plain_lyrics: None,
        };
        let key = |duration| lrclib_key(&lrclib::normalize(record(duration)).unwrap());
        assert_eq!(key(180.499), "Signal:Artist:180");
        assert_eq!(key(180.5), "Signal:Artist:181");
        assert_eq!(
            key(1e20),
            format!("Signal:Artist:{}", u64::MAX / 1000 + 1),
            "超大时长换算后饱和到 u64::MAX，去重键不能溢出"
        );
    }

    #[test]
    fn lrclib_plain_text_is_spread_within_the_known_duration() {
        let rows: Vec<String> = (0..90).map(|index| format!("row {index}")).collect();
        let record = |duration_ms| LrcLibLyrics {
            track_name: "Signal".into(),
            artist_name: "Artist".into(),
            duration_ms,
            synced: None,
            plain: Some(rows.join("\n")),
            plain_recovered: false,
        };
        let lines = |found, request_duration_ms| {
            lrclib_candidate(found, request_duration_ms, lrclib_key)
                .unwrap()
                .lines
        };
        let spread = lines(record(180_000), 0);
        assert_eq!(spread.len(), 90);
        assert!(
            spread.iter().all(|line| line.start_ms < 180_000),
            "行数再多也排在 180 s 以内"
        );
        assert_eq!(spread[1].start_ms, 2_000);
        assert_eq!(
            lines(record(0), 270_000)[1].start_ms,
            3_000,
            "记录没有时长时按曲目时长均分"
        );
        assert_eq!(
            lines(record(0), 0)[1].start_ms,
            3_000,
            "两边都没有时长时退回固定行距"
        );
    }

    #[test]
    fn recovered_text_is_listed_but_never_high_confidence() {
        let request = request("Signal", "Artist", 180_000);
        let mut recovered = candidate(MatchSource::Lrclib, "Signal", "Artist", 180_000);
        recovered.format = LyricFormat::Plain;
        recovered.lines = plain_lyrics_to_lines("one\ntwo\nthree", 180_000);
        recovered.recovered_text = true;
        let ranked = rank(&request, vec![recovered.clone()]);
        assert_eq!(ranked.len(), 1, "编辑器里照样能选");
        assert_eq!(ranked[0].confidence, MatchConfidence::Medium);

        recovered.recovered_text = false;
        assert_eq!(
            rank(&request, vec![recovered])[0].confidence,
            MatchConfidence::High,
            "记录自带的纯文本不受影响"
        );
    }

    #[test]
    fn a_live_album_is_not_high_confidence_for_a_studio_track() {
        let mut live_album = candidate(MatchSource::Kugou, "Signal", "Artist", 200_000);
        live_album.album = "Signal (Live)".into();
        let studio = request("Signal", "Artist", 200_000);
        let ranked = rank(&studio, vec![live_album.clone()]);
        assert_eq!(ranked.len(), 1, "编辑器里照样能预览");
        assert_eq!(ranked[0].confidence, MatchConfidence::Medium);

        let mut on_live_album = studio.clone();
        on_live_album.album = "Live at the Arena".into();
        assert_eq!(
            rank(&on_live_album, vec![live_album.clone()])[0].confidence,
            MatchConfidence::High,
            "曲目本身在现场专辑里时现场版对得上"
        );
        let mut studio_album = live_album;
        studio_album.album = "Signal".into();
        assert_eq!(
            rank(&studio, vec![studio_album])[0].confidence,
            MatchConfidence::High
        );
    }

    #[test]
    fn a_studio_album_that_merely_mentions_live_keeps_high_confidence() {
        let studio = request("青空Jumping Heart", "Aqours", 260_000);
        for album in [
            "TVアニメ『ラブライブ!サンシャイン!!』OP主題歌「青空Jumping Heart」",
            "Love Live! School idol project",
            "Live Through This",
            "ドライブ・マイ・カー オリジナル・サウンドトラック",
        ] {
            let mut on_album =
                candidate(MatchSource::Netease, "青空Jumping Heart", "Aqours", 260_000);
            on_album.album = album.into();
            assert_eq!(
                rank(&studio, vec![on_album])[0].confidence,
                MatchConfidence::High,
                "{album}"
            );
        }
        for album in [
            "Signal (Live)",
            "Signal - Live",
            "Live at the Arena",
            "Live",
            "Live 1975-85",
            "MTV Unplugged",
            "地表最强世界巡回演唱会",
            "ライブ・アット・武道館",
            "Aqours 2nd LoveLive! ライブ音源",
        ] {
            assert!(is_live_album(album), "{album}");
        }
        assert!(!is_live_album("Alive"));
        assert!(!is_live_album("Deliver"));
    }

    #[test]
    fn a_studio_album_mentioning_live_does_not_unlock_a_live_candidate() {
        let mut studio = request("Snow halation", "μ's", 260_000);
        studio.album = "Love Live! School idol project".into();
        let mut live_album = candidate(MatchSource::Kugou, "Snow halation", "μ's", 260_000);
        live_album.album = "Snow halation (Live)".into();
        assert_eq!(
            rank(&studio, vec![live_album])[0].confidence,
            MatchConfidence::Medium,
            "请求专辑只是碰巧含 Live，不能让现场专辑候选拿到 High"
        );
    }

    #[test]
    fn timeline_fit_flags_lyrics_running_past_the_song() {
        let long = timed(
            LyricFormat::Lrc,
            parser::parse_lrc("[00:01.00]Intro\n[04:30.00]Outro"),
        );
        assert_eq!(timeline_fit(200_000, &long), TimelineFit::Overflows);
        assert_eq!(timeline_fit(275_000, &long), TimelineFit::Fits);
        assert!(lrc_timeline_overflows(200_000, &long.lines));
        assert!(!lrc_timeline_overflows(250_000, &long.lines));
        assert!(
            !lrc_timeline_overflows(0, &long.lines),
            "没有歌曲时长时无从判断"
        );
        assert!(!lrc_timeline_overflows(200_000, &[]));
        assert_eq!(
            timeline_fit(250_000, &long),
            TimelineFit::Fits,
            "250 s 的歌按 8% 容差允许最后一行落在 270 s 以内"
        );
        let lines = parser::parse_lrc("[00:01.00]Intro\n[09:00.00]Outro");
        assert_eq!(
            timeline_fit(0, &timed(LyricFormat::Lrc, lines.clone())),
            TimelineFit::Unknown
        );
        assert_eq!(
            timeline_fit(100_000, &timed(LyricFormat::Plain, lines.clone())),
            TimelineFit::Unknown,
            "纯文本的时间轴是均分出来的"
        );
        assert_eq!(
            timeline_fit(100_000, &timed(LyricFormat::Ttml, lines)),
            TimelineFit::Unknown
        );
        assert_eq!(
            timeline_fit(
                600_000,
                &timed(
                    LyricFormat::Lrc,
                    parser::parse_lrc("[00:01.00]a\n[00:30.00]b")
                )
            ),
            TimelineFit::Unknown,
            "覆盖不到一半时长的不算相符"
        );
    }

    #[test]
    fn live_markers_are_detected_in_latin_and_cjk_titles_and_albums() {
        assert!(is_live_version("Signal (Live)", ""));
        assert!(is_live_version("晴天 现场版", ""));
        assert!(is_live_version("晴天", "地表最强世界巡回演唱会"));
        assert!(is_live_version("Song - ライブ", ""));
        assert!(!is_live_version("Alive", ""));
        assert!(!is_live_version("Deliver", ""));
        assert!(!is_live_version("晴天", ""));
    }

    #[test]
    fn version_preference_favours_matching_live_state_and_studio_by_default() {
        assert!(score_version_preference("晴天 (Live)", "晴天 现场", "") > 0);
        assert!(score_version_preference("晴天 (Live)", "晴天", "") < 0);
        assert!(score_version_preference("晴天", "晴天 (Live)", "") < 0);
        assert!(
            score_version_preference("晴天", "晴天 (Live)", "")
                < score_version_preference("晴天 (Live)", "晴天", "")
        );
        assert_eq!(score_version_preference("晴天", "晴天", "叶惠美"), 0);
    }

    #[test]
    fn overflowing_timeline_is_demoted_below_a_fitting_match() {
        let request = request("Signal", "Artist", 200_000);
        let mut overflow = timed(
            LyricFormat::Lrc,
            parser::parse_lrc("[00:01.00]a\n[05:30.00]b"),
        );
        overflow.id = "extended".into();
        let mut fitting = timed(
            LyricFormat::Lrc,
            parser::parse_lrc("[00:01.00]a\n[03:10.00]b"),
        );
        fitting.id = "fit".into();
        let ranked = rank(&request, vec![overflow, fitting]);
        assert_eq!(ranked[0].id, "fit");
        assert_eq!(ranked[0].confidence, MatchConfidence::High);
        assert_eq!(ranked[0].timeline_fit, TimelineFit::Fits);
        let extended = ranked
            .iter()
            .find(|result| result.id == "extended")
            .unwrap();
        assert_eq!(
            extended.confidence,
            MatchConfidence::Low,
            "身份对得上也只能列为低置信度"
        );
        assert_eq!(extended.timeline_fit, TimelineFit::Overflows);
    }

    #[test]
    fn studio_lyrics_win_for_a_studio_title_and_live_lyrics_for_a_live_title() {
        let mut studio = candidate(MatchSource::Netease, "Signal", "Artist", 0);
        studio.id = "studio".into();
        let mut live = candidate(MatchSource::Netease, "Signal (现场)", "Artist", 0);
        live.id = "live".into();
        let ranked = rank(
            &request("Signal", "Artist", 200_000),
            vec![live.clone(), studio.clone()],
        );
        assert_eq!(ranked[0].id, "studio");
        let ranked = rank(
            &request("Signal (Live)", "Artist", 200_000),
            vec![studio, live],
        );
        assert_eq!(ranked[0].id, "live");
        assert_eq!(ranked[0].confidence, MatchConfidence::High);
    }

    #[test]
    fn confidence_reflects_identity_and_duration() {
        let request = request("Lemon", "米津玄師", 255_000);
        let ranked = rank(
            &request,
            vec![
                candidate(MatchSource::Netease, "Lemon", "米津玄师", 256_000),
                candidate(MatchSource::Qq, "Lemon", "米津玄师", 300_000),
                candidate(MatchSource::Lrclib, "Lemon", "", 255_000),
                candidate(MatchSource::Kugou, "Lemon", "Someone Else", 255_000),
            ],
        );
        let by_source = |source| ranked.iter().find(|result| result.source == source);
        assert_eq!(
            by_source(MatchSource::Netease).unwrap().confidence,
            MatchConfidence::High
        );
        assert_eq!(
            by_source(MatchSource::Netease).unwrap().duration_delta_ms,
            Some(1_000)
        );
        assert_eq!(
            by_source(MatchSource::Qq).unwrap().confidence,
            MatchConfidence::Low,
            "时长差 45 s 只能列为低置信度"
        );
        assert_eq!(
            by_source(MatchSource::Lrclib).unwrap().confidence,
            MatchConfidence::Medium,
            "没有歌手信息，但标题一致、时长对得上"
        );
        assert!(
            by_source(MatchSource::Kugou).is_none(),
            "同名但歌手不同的不列出"
        );
        assert_eq!(
            ranked
                .iter()
                .map(|result| result.source)
                .collect::<Vec<_>>(),
            [MatchSource::Netease, MatchSource::Lrclib, MatchSource::Qq]
        );
    }

    #[test]
    fn word_timed_results_form_their_own_tier_when_preferred() {
        let mut word_timed = candidate(MatchSource::Kugou, "Lemon", "米津玄師", 300_000);
        word_timed.lines[0].words = vec![parser::LyricWord {
            start_ms: 0,
            duration_ms: 400,
            text: "line".into(),
        }];
        word_timed.format = LyricFormat::Yrc;
        let line_timed = candidate(MatchSource::Netease, "Lemon", "米津玄師", 255_000);
        let mut request = request("Lemon", "米津玄師", 255_000);
        let ranked = rank(&request, vec![line_timed.clone(), word_timed.clone()]);
        assert_eq!(
            ranked[0].source,
            MatchSource::Kugou,
            "偏好逐字时，逐字结果整体排在逐行前面，哪怕置信度低"
        );
        assert!(ranked[0].word_timed);
        request.prefer_word_timed = false;
        let ranked = rank(&request, vec![line_timed, word_timed]);
        assert_eq!(
            ranked[0].source,
            MatchSource::Netease,
            "不偏好逐字时按置信度排"
        );
    }

    #[test]
    fn unusable_and_unrelated_candidates_are_dropped() {
        let request = request("Lemon", "米津玄師", 255_000);
        let mut collapsed = candidate(MatchSource::Qq, "Lemon", "米津玄師", 255_000);
        collapsed.lines = (0..4)
            .map(|index| line(0, &format!("row {index}")))
            .collect();
        let mut empty = candidate(MatchSource::Kugou, "Lemon", "米津玄師", 255_000);
        empty.lines = vec![line(0, "  ")];
        let unrelated = candidate(MatchSource::Netease, "Peach", "Somebody", 255_000);
        assert!(rank(&request, vec![collapsed, empty, unrelated]).is_empty());
    }

    #[test]
    fn title_only_keyword_lists_other_artists_for_review() {
        // B 站翻唱：歌手是 UP 主，用户把关键字改成歌名后，原唱歌词也要能列出来（#53）
        let mut request = request("【洛天依】《夜航星》翻唱", "某UP主", 240_000);
        let original = candidate(MatchSource::Netease, "夜航星", "不才", 243_000);
        let unrelated = candidate(MatchSource::Qq, "晴天", "周杰伦", 240_000);

        request.keyword = "夜航星".into();
        let ranked = rank(&request, vec![original.clone(), unrelated.clone()]);
        assert_eq!(ranked.len(), 1, "对不上关键字的候选仍不列出");
        assert_eq!(ranked[0].title, "夜航星");
        assert_eq!(ranked[0].confidence, MatchConfidence::Low);

        request.keyword = "夜航星 某UP主".into();
        assert!(
            rank(&request, vec![original, unrelated]).is_empty(),
            "关键字带了歌手时仍按歌手把关"
        );
    }

    #[test]
    fn artist_named_without_accents_still_counts() {
        let mut request = request("Halo", "Beyoncé", 261_000);
        let tribute = candidate(MatchSource::Netease, "Halo", "Beyonce Tribute", 261_000);
        request.keyword = "Halo Beyonce".into();
        assert!(
            rank(&request, vec![tribute]).is_empty(),
            "去掉重音写出的歌手同样按歌手把关"
        );
    }

    #[test]
    fn artist_inside_the_song_name_does_not_count_as_naming_the_artist() {
        let mut request = request("信仰", "信", 240_000);
        let cover = candidate(MatchSource::Netease, "信仰", "张信哲", 240_000);

        request.keyword = "信仰".into();
        let ranked = rank(&request, vec![cover.clone()]);
        assert_eq!(ranked.len(), 1, "歌名里含歌手名不算带了歌手");
        assert_eq!(ranked[0].artist, "张信哲");

        request.keyword = "信仰 信".into();
        assert!(
            rank(&request, vec![cover]).is_empty(),
            "单独写出歌手时仍按歌手把关"
        );
    }

    #[test]
    fn duplicates_from_one_source_are_listed_once() {
        let request = request("Lemon", "米津玄師", 255_000);
        let mut again = candidate(MatchSource::Netease, "Lemon", "米津玄師", 255_000);
        again.id = "other-id".into();
        let ranked = rank(
            &request,
            vec![
                candidate(MatchSource::Netease, "Lemon", "米津玄師", 255_000),
                again,
            ],
        );
        assert_eq!(ranked.len(), 1);
    }

    fn youtube_hit(video_id: &str, title: &str, artist: &str, duration_ms: u64) -> YtSearchResult {
        YtSearchResult {
            video_id: video_id.into(),
            title: title.into(),
            artist: artist.into(),
            album: "Album".into(),
            duration_ms,
            thumbnail_url: Some(format!("https://i.ytimg.com/vi/{video_id}/hq.jpg")),
        }
    }

    #[test]
    fn youtube_music_is_the_last_source_like_android() {
        let source = MatchSource::YoutubeMusic;
        assert_eq!(MatchSource::SEARCH_ORDER.last(), Some(&source));
        assert_eq!(
            (source.priority(), source.ordinal(), source.quality()),
            (0, 5, 0)
        );
        assert!(!source.domestic(), "搜索词不繁转简");
        assert_eq!(source.lyric_source(), LyricSource::Youtube);
        assert_eq!(serde_json::to_value(source).unwrap(), "youtube_music");

        let request = request("Lemon", "米津玄師", 255_000);
        let mut youtube = candidate(source, "Lemon", "米津玄師", 255_000);
        youtube.source_score = 3;
        let mut lrclib = candidate(MatchSource::Lrclib, "Lemon", "米津玄師", 255_000);
        lrclib.source_score = 3;
        let ranked = rank(&request, vec![youtube, lrclib]);
        assert_eq!(
            ranked
                .iter()
                .map(|result| result.source)
                .collect::<Vec<_>>(),
            [MatchSource::Lrclib, MatchSource::YoutubeMusic],
            "同一份歌词时 YouTube Music 排在最后"
        );
    }

    #[test]
    fn youtube_detail_lookup_takes_the_two_best_identities_without_a_duration_filter() {
        let request = request("Lemon", "米津玄師", 255_000);
        let picked = for_youtube_detail(
            &request,
            vec![
                youtube_hit("other", "Peach", "米津玄師", 255_000),
                youtube_hit("long", "Lemon", "米津玄師", 330_000),
                youtube_hit("cover", "Lemon", "Somebody", 255_000),
                youtube_hit("exact", "Lemon", "米津玄師", 255_000),
            ],
        );
        assert_eq!(
            picked
                .iter()
                .map(|hit| hit.video_id.as_str())
                .collect::<Vec<_>>(),
            ["exact", "long"],
            "时长对不上的同名同歌手结果也取歌词，交给打分处理"
        );
    }

    #[test]
    fn youtube_lyrics_keep_timestamps_and_spread_plain_text_over_the_duration() {
        let request = request("Lemon", "米津玄師", 180_000);
        let timed = youtube_candidate(
            &request,
            youtube_hit("timed", "Lemon", "米津玄師", 255_000),
            "[00:01.00]First\n[00:05.50]Second",
        )
        .unwrap();
        assert_eq!(timed.format, LyricFormat::Lrc);
        assert_eq!(
            timed
                .lines
                .iter()
                .map(|line| (line.start_ms, line.text.as_str()))
                .collect::<Vec<_>>(),
            [(1_000, "First"), (5_500, "Second")]
        );
        assert_eq!(timed.id, "timed");
        assert_eq!(timed.source_score, 3);
        assert_eq!(
            timed.cover_url.as_deref(),
            Some("https://i.ytimg.com/vi/timed/hq.jpg")
        );

        let spread = youtube_candidate(
            &request,
            youtube_hit("plain", "Lemon", "米津玄師", 90_000),
            "First\n\n  Second  \nThird",
        )
        .unwrap();
        assert_eq!(spread.format, LyricFormat::Lrc, "均分成 LRC 后按 LRC 计分");
        assert_eq!(
            spread
                .lines
                .iter()
                .map(|line| (line.start_ms, line.duration_ms, line.text.as_str()))
                .collect::<Vec<_>>(),
            [
                (0, 30_000, "First"),
                (30_000, 30_000, "Second"),
                (60_000, 30_000, "Third")
            ],
            "按搜索结果的时长均分"
        );

        let mut unknown = youtube_hit("unknown", "Lemon", "米津玄師", 0);
        unknown.thumbnail_url = Some("  ".into());
        let fallback = youtube_candidate(&request, unknown, "First\nSecond\nThird").unwrap();
        assert_eq!(
            fallback.lines[1].start_ms, 60_000,
            "搜索结果没有时长时按曲目时长均分"
        );
        assert_eq!(fallback.source_score, 0, "没有时长不给平台分");
        assert_eq!(fallback.cover_url, None);

        let no_duration = youtube_candidate(
            &MatchRequest {
                duration_ms: 0,
                ..request.clone()
            },
            youtube_hit("none", "Lemon", "米津玄師", 0),
            "First\nSecond",
        )
        .unwrap();
        assert_eq!(
            no_duration.format,
            LyricFormat::Plain,
            "两边都没有时长时没法均分"
        );

        assert!(youtube_candidate(
            &request,
            youtube_hit("blank", "Lemon", "米津玄師", 255_000),
            " \n "
        )
        .is_none());
    }

    #[test]
    fn youtube_plain_lyrics_mentioning_a_time_stay_plain_text() {
        let request = request("Lemon", "米津玄師", 180_000);
        let plain = youtube_candidate(
            &request,
            youtube_hit("plain", "Lemon", "米津玄師", 90_000),
            "Meet me at [12:34] tonight\nSecond line\nThird line",
        )
        .unwrap();
        assert_eq!(
            plain
                .lines
                .iter()
                .map(|line| (line.start_ms, line.text.as_str()))
                .collect::<Vec<_>>(),
            [
                (0, "Meet me at [12:34] tonight"),
                (30_000, "Second line"),
                (60_000, "Third line")
            ],
            "行中间的 [12:34] 不是 LRC 时间标签，整份按纯文本均分"
        );
        assert_eq!(plain.format, LyricFormat::Lrc);
        assert!(parser::has_lrc_line_timestamp("intro\n[00:01.00]First"));
        assert!(!parser::has_lrc_line_timestamp(
            "Meet me at [12:34] tonight"
        ));
    }

    #[test]
    fn youtube_plain_lyrics_score_like_the_equivalent_lrc() {
        let request = request("Lemon", "米津玄師", 255_000);
        let rows: Vec<String> = (0..90).map(|index| format!("row {index}")).collect();
        let plain = youtube_candidate(
            &request,
            youtube_hit("plain", "Lemon", "米津玄師", 255_000),
            &rows.join("\n"),
        )
        .unwrap();
        assert!(
            plain.lines.iter().all(|line| line.start_ms < 255_000),
            "行数再多也在歌曲时长内均分，不会越过时长"
        );
        let mut lrc = plain.clone();
        lrc.id = "lrc".into();
        lrc.format = LyricFormat::Lrc;
        lrc.lines = parser::parse_lrc(
            &plain
                .lines
                .iter()
                .map(|line| {
                    format!(
                        "[{:02}:{:02}.{:02}]{}",
                        line.start_ms / 60_000,
                        line.start_ms / 1_000 % 60,
                        line.start_ms % 1_000 / 10,
                        line.text
                    )
                })
                .collect::<Vec<_>>()
                .join("\n"),
        );
        let plain = rank(&request, vec![plain]).remove(0);
        let lrc = rank(&request, vec![lrc]).remove(0);
        assert_eq!(plain.timeline_fit, TimelineFit::Fits);
        assert_eq!(
            plain.score, lrc.score,
            "均分出来的纯文本和同样时间轴的 LRC 得分一致（对齐 Android）"
        );
    }

    #[test]
    fn ranked_results_carry_the_candidate_cover() {
        let request: MatchRequest = serde_json::from_value(serde_json::json!({
            "keyword": "Lemon", "title": "Lemon", "artist": "米津玄師", "durationMs": 255000,
            "sources": ["youtube_music", "qq"]
        }))
        .unwrap();
        assert_eq!(
            request.sources,
            [MatchSource::YoutubeMusic, MatchSource::Qq]
        );
        let mut covered = candidate(MatchSource::Qq, "Lemon", "米津玄師", 255_000);
        covered.cover_url = Some("https://y.qq.com/music/photo_new/T002R800x800M000alb.jpg".into());
        let bare = candidate(MatchSource::Kugou, "Lemon", "米津玄師", 255_000);
        let ranked = serde_json::to_value(rank(&request, vec![covered, bare])).unwrap();
        let cover_of = |source: &str| {
            ranked
                .as_array()
                .unwrap()
                .iter()
                .find(|result| result["source"] == source)
                .unwrap()["coverUrl"]
                .clone()
        };
        assert_eq!(
            cover_of("qq"),
            "https://y.qq.com/music/photo_new/T002R800x800M000alb.jpg"
        );
        assert_eq!(cover_of("kugou"), serde_json::Value::Null);
    }

    #[test]
    fn keyword_fuzzy_score_matches_android_search_text_matcher() {
        let values = ["Lemon".to_owned(), "米津玄師".to_owned(), String::new()];
        assert_eq!(fuzzy_score("lemon", &values), Some(0), "整词相等");
        assert_eq!(
            fuzzy_score("lem", &values),
            Some(PREFIX_MATCH_SCORE + 2),
            "前缀匹配 lemon 比 lem 长 2"
        );
        assert_eq!(
            fuzzy_score("mon", &values),
            Some(CONTAINS_MATCH_SCORE + 2 * 2)
        );
        assert_eq!(fuzzy_score("peach", &values), None);
        let lemon = candidate(MatchSource::Netease, "Lemon", "米津玄師", 255_000);
        assert_eq!(score_keyword("Lemon 米津玄師", &lemon), 48);
        assert_eq!(score_keyword("Peach", &lemon), 0);
    }

    #[test]
    fn search_queries_try_keyword_then_metadata_then_title() {
        let mut request = request("愛你", "王心凌", 200_000);
        request.keyword = "愛你 王心凌".into();
        assert_eq!(search_queries(&request, false), ["愛你 王心凌", "愛你"]);
        assert_eq!(
            search_queries(&request, true),
            ["爱你 王心凌", "爱你"],
            "国内平台繁转简后搜"
        );
    }

    #[tokio::test]
    async fn query_searches_start_together_and_deduplicate_in_query_order() {
        let queries = vec![
            "keyword".to_owned(),
            "metadata".to_owned(),
            "title".to_owned(),
        ];
        let started = std::cell::RefCell::new(Vec::new());
        let (release, blocked) = tokio::sync::oneshot::channel::<()>();
        let blocked = std::cell::RefCell::new(Some(blocked));
        let search = |query: String| {
            started.borrow_mut().push(query.clone());
            let blocked = if query == "keyword" {
                blocked.borrow_mut().take()
            } else {
                None
            };
            async move {
                if let Some(blocked) = blocked {
                    let _ = blocked.await;
                }
                Some(vec![
                    ("same-id".to_owned(), query.clone()),
                    (query.clone(), query),
                ])
            }
        };
        let found = collect(
            &queries,
            tokio::time::Instant::now() + SOURCE_BUDGET,
            |item: &(String, String)| item.0.clone(),
            search,
        );
        let mut found = std::pin::pin!(found);
        assert!(futures_util::poll!(&mut found).is_pending());
        assert_eq!(
            *started.borrow(),
            ["keyword", "metadata", "title"],
            "a pending query must not delay the others"
        );
        release.send(()).unwrap();
        assert_eq!(
            found.await,
            [
                ("same-id".to_owned(), "keyword".to_owned()),
                ("keyword".to_owned(), "keyword".to_owned()),
                ("metadata".to_owned(), "metadata".to_owned()),
                ("title".to_owned(), "title".to_owned()),
            ]
        );
    }

    #[tokio::test]
    async fn completed_sources_are_ranked_before_a_pending_source_finishes() {
        let request = request("Lemon", "米津玄師", 255_000);
        let fast = candidate(MatchSource::Netease, "Lemon", "米津玄師", 255_000);
        let mut duplicate = fast.clone();
        duplicate.id = "duplicate".into();
        let mut slow = candidate(MatchSource::Kugou, "Lemon", "米津玄師", 300_000);
        slow.lines[0].words = vec![parser::LyricWord {
            start_ms: 0,
            duration_ms: 400,
            text: "line".into(),
        }];
        slow.format = LyricFormat::Yrc;
        let (release, blocked) = tokio::sync::oneshot::channel::<()>();
        let searches = [
            (0, Some(blocked), vec![slow]),
            (1, None, vec![fast, duplicate]),
        ]
        .into_iter()
        .map(|(index, blocked, found)| async move {
            if let Some(blocked) = blocked {
                let _ = blocked.await;
            }
            (index, found)
        });
        let snapshots = std::cell::RefCell::new(Vec::new());
        let results = rank_searches(&request, searches, |results| {
            snapshots.borrow_mut().push(
                results
                    .iter()
                    .map(|result| result.source)
                    .collect::<Vec<_>>(),
            );
        });
        let mut results = std::pin::pin!(results);
        assert!(futures_util::poll!(&mut results).is_pending());
        assert_eq!(
            *snapshots.borrow(),
            [vec![MatchSource::Netease]],
            "fast candidates must be available before the slow source completes"
        );
        release.send(()).unwrap();
        assert_eq!(
            results
                .await
                .iter()
                .map(|result| result.source)
                .collect::<Vec<_>>(),
            [MatchSource::Kugou, MatchSource::Netease]
        );
        assert_eq!(
            *snapshots.borrow(),
            [
                vec![MatchSource::Netease],
                vec![MatchSource::Kugou, MatchSource::Netease]
            ],
            "snapshots retain content deduplication and word-timed preference"
        );
    }

    #[tokio::test]
    async fn detail_requests_start_together_and_keep_completed_candidates_at_the_deadline() {
        let started = std::cell::RefCell::new(Vec::new());
        let found = collect_details(
            vec!["slow", "fast"],
            tokio::time::Instant::now() + Duration::from_millis(50),
            |id| {
                started.borrow_mut().push(id);
                async move {
                    if id == "slow" {
                        std::future::pending::<()>().await;
                    }
                    let mut found = candidate(MatchSource::Netease, "Lemon", "米津玄師", 255_000);
                    found.id = id.into();
                    Some(found)
                }
            },
        );
        let mut found = std::pin::pin!(found);
        assert!(futures_util::poll!(&mut found).is_pending());
        assert_eq!(*started.borrow(), ["slow", "fast"]);
        assert_eq!(
            found
                .await
                .iter()
                .map(|candidate| candidate.id.as_str())
                .collect::<Vec<_>>(),
            ["fast"],
            "a timed-out detail must not discard the completed detail"
        );
    }

    #[tokio::test]
    async fn a_timed_out_query_leaves_time_for_completed_hits_to_fetch_lyrics() {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(120);
        let queries = vec!["slow".to_owned(), "fast".to_owned()];
        let hits = collect(
            &queries,
            deadline,
            |id: &String| id.clone(),
            |query| async move {
                if query == "slow" {
                    std::future::pending::<()>().await;
                }
                Some(vec![query])
            },
        )
        .await;
        let found = collect_details(hits, deadline, |id| async move {
            tokio::task::yield_now().await;
            let mut found = candidate(MatchSource::Netease, "Lemon", "米津玄師", 255_000);
            found.id = id;
            Some(found)
        })
        .await;
        assert_eq!(
            found
                .iter()
                .map(|candidate| candidate.id.as_str())
                .collect::<Vec<_>>(),
            ["fast"],
            "query timeouts must leave a detail budget for successful hits"
        );
    }

    /// 访问真实平台，手动运行：cargo test --lib live_match -- --ignored --nocapture
    /// 这里没有登录态，网易云会拒绝匿名搜索；应用里用的是带 cookie 的客户端
    #[tokio::test]
    #[ignore = "访问真实歌词平台"]
    async fn live_match_lists_candidates_from_every_platform() {
        let http = reqwest::Client::builder().build().unwrap();
        let transport = FallbackHttp::new(&http, "lyrics");
        let matcher =
            LyricMatcher::new(transport.clone(), NeteaseClient::with_transport(transport));
        for (title, artist, duration_ms) in [
            ("Lemon", "米津玄師", 255_000),
            ("unravel", "TK from 凛として時雨", 239_000),
        ] {
            let started = Instant::now();
            let results = matcher
                .find(request(title, artist, duration_ms), |_| {})
                .await;
            eprintln!(
                "== {title} / {artist}: {} results in {} ms",
                results.len(),
                started.elapsed().as_millis()
            );
            for result in &results {
                eprintln!(
                    "{:?} {:?} score={} delta={:?} word={} trans={} roman={} lines={} | {} - {} ({})",
                    result.source, result.confidence, result.score, result.duration_delta_ms, result.word_timed,
                    result.has_translation, result.has_romanization, result.lines.len(), result.title, result.artist, result.album,
                );
            }
            assert!(!results.is_empty());
        }
    }

    #[test]
    fn requests_from_the_frontend_default_to_word_timed() {
        let request: MatchRequest = serde_json::from_value(serde_json::json!({
            "keyword": "Lemon", "title": "Lemon", "artist": "米津玄師", "durationMs": 255000,
            "sources": ["amll_ttml", "netease", "kugou"]
        }))
        .unwrap();
        assert!(request.prefer_word_timed);
        assert_eq!(
            request.sources,
            [
                MatchSource::AmllTtml,
                MatchSource::Netease,
                MatchSource::Kugou
            ]
        );
        let ranked = serde_json::to_value(rank(
            &request,
            vec![candidate(
                MatchSource::Netease,
                "Lemon",
                "米津玄師",
                255_000,
            )],
        ))
        .unwrap();
        assert_eq!(ranked[0]["source"], "netease");
        assert_eq!(ranked[0]["confidence"], "high");
        assert_eq!(ranked[0]["durationDeltaMs"], 0);
        assert_eq!(ranked[0]["timelineFit"], "unknown");
        assert_eq!(
            ranked[0]["lines"][0]["start_ms"], 0,
            "歌词行沿用后端的 snake_case，前端已有映射"
        );
    }
}
