// 歌词管理器：多源瀑布获取
// YouTube 曲目对齐 Android：逐个平台取身份可靠的高置信度匹配，再 LRCLIB、视频自带歌词。
// B 站/本地优先 LRCLIB(带时长精确匹配), 再 QQ/网易,
// 候选必须过时长硬门槛, 避免同名不同版本歌词(如王心凌「爱你」Rap 版)。
use crate::lyrics::lrclib::{self, LrcLibLyrics};
use crate::lyrics::matcher::{
    self, LyricMatcher, MatchConfidence, MatchRequest, MatchSource, RankedMatch,
};
use crate::lyrics::parser::{self, LyricLine};
use crate::lyrics::sanitize;
use crate::lyrics::{FetchedLyrics, LyricSource, QqSongLyrics};
use neri_common::error::AppResult;
use neri_platform::api::lrclib::LrcLibClient;
use neri_platform::api::netease::client::NeteaseClient;
use neri_platform::api::qq::client::{QqMusicClient, QqSearchResult};
use neri_platform::api::transport::FallbackHttp;
use neri_platform::api::youtube::client::YouTubeClient;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// YouTube 曲目自动匹配的平台顺序，对齐 Android automaticYouTubeExternalLyricSourceOrder
const AUTOMATIC_MATCH_SOURCES: [MatchSource; 4] = [
    MatchSource::Kugou,
    MatchSource::Netease,
    MatchSource::Qq,
    MatchSource::Lrclib,
];
/// 逐个平台串行匹配，总时长封顶，免得每个平台都卡到单平台预算时迟迟出不了歌词
const AUTOMATIC_MATCH_BUDGET: Duration = Duration::from_secs(30);

pub struct LyricsManager {
    transport: FallbackHttp,
    netease_csrf: String,
    /// 带登录态的网易云匹配器；网易云拒绝匿名搜索，调用方没给时退回只带 csrf 的客户端
    matcher: Option<LyricMatcher>,
    /// YouTube 曲目自动匹配用的专辑名和逐词偏好（对齐 Android loadDurationMatchedExternalLyrics）
    match_album: String,
    prefer_word_timed: bool,
}

impl LyricsManager {
    pub async fn fetch_word_timed_lyrics(
        &self,
        track_title: &str,
        track_artist: &str,
        duration_ms: u64,
    ) -> AppResult<FetchedLyrics> {
        Ok(
            super::external::ExternalLyricsClient::new(self.transport.clone())
                .fetch(track_title, track_artist, duration_ms, true)
                .await,
        )
    }

    /// 「获取歌曲信息」选中 QQ 结果后按 songmid 取歌词，对齐 Android QQMusicLyricsRepository.getSongInfo：
    /// with_amll 时并发查 AMLL TTML，有逐字歌词就整份换掉
    pub async fn fetch_qq_song_lyrics(
        &self,
        song_mid: &str,
        title: &str,
        artist: &str,
        duration_ms: u64,
        with_amll: bool,
    ) -> AppResult<QqSongLyrics> {
        let qq = QqMusicClient::with_transport(self.transport.clone());
        let external = super::external::ExternalLyricsClient::new(self.transport.clone());
        let amll = async {
            if !with_amll {
                return Vec::new();
            }
            external
                .fetch_amll_word_timed(title, artist, duration_ms)
                .await
                .unwrap_or_default()
        };
        let (native, amll) = tokio::join!(qq.get_lyrics(song_mid), amll);
        QqSongLyrics::choose(native, amll, title, artist)
    }

    pub fn new(http: &reqwest::Client) -> Self {
        Self::with_transport(FallbackHttp::new(http, "lyrics"), String::new())
    }

    pub fn with_transport(transport: FallbackHttp, netease_csrf: String) -> Self {
        Self {
            transport,
            netease_csrf,
            matcher: None,
            match_album: String::new(),
            // 与设置项「优先使用逐词歌词」的默认值一致，调用方没给偏好时沿用
            prefer_word_timed: true,
        }
    }

    /// YouTube 曲目自动匹配网易云时用这个带登录态的客户端
    pub fn with_netease(mut self, netease: NeteaseClient) -> Self {
        self.matcher = Some(LyricMatcher::new(self.transport.clone(), netease));
        self
    }

    /// YouTube 曲目自动匹配时带上曲目专辑和用户的逐词偏好
    pub fn with_match_preferences(mut self, album: &str, prefer_word_timed: bool) -> Self {
        self.match_album = album.trim().to_owned();
        self.prefer_word_timed = prefer_word_timed;
        self
    }

    /// 多源获取歌词
    /// 顺序:
    /// 1. 本地 sidecar
    /// 2. YouTube 曲目: 见 fetch_youtube_track_lyrics, 没有再走 AMLL/酷狗兜底
    /// 3. 明确 QQ songmid / 网易 id
    /// 4. 无平台 id 时: LRCLIB 精确(含时长) → LRCLIB 搜索(时长过滤)
    /// 5. QQ / 网易 搜索(标题+歌手+时长硬门槛)
    /// 6. YouTube 原生歌词(若有 video_id)
    /// 7. LRCLIB 再兜底一次(搜索)
    // 播放/下载编排函数的参数都是相互独立的运行时上下文，聚成结构体只是换个地方堆字段
    #[allow(clippy::too_many_arguments)]
    pub async fn fetch_lyrics(
        &self,
        track_title: &str,
        track_artist: &str,
        duration_secs: u64,
        audio_path: Option<&str>,
        netease_id: Option<u64>,
        qq_song_mid: Option<&str>,
        youtube_video_id: Option<&str>,
    ) -> AppResult<FetchedLyrics> {
        log::info!(
            target: "lyrics",
            "fetch: title={}, artist={}, dur={}s, netease_id={:?}, qq_song_mid={:?}, yt={:?}",
            track_title,
            track_artist,
            duration_secs,
            netease_id,
            qq_song_mid,
            youtube_video_id
        );

        if let Some(path) = audio_path {
            if let Some(lines) = load_local_sidecar_lyrics(path) {
                log::info!(target: "lyrics", "found local sidecar: {} lines", lines.len());
                return Ok(FetchedLyrics::from(LyricSource::Local, lines));
            }
        }

        let target_duration_ms = duration_secs.saturating_mul(1000);
        let has_platform_id =
            netease_id.is_some() || qq_song_mid.map(|s| !s.trim().is_empty()).unwrap_or(false);

        if let Some(video_id) =
            youtube_video_id.filter(|id| !has_platform_id && !id.trim().is_empty())
        {
            if let Some(fetched) = self
                .fetch_youtube_track_lyrics(track_title, track_artist, duration_secs, video_id)
                .await
            {
                return Ok(fetched);
            }
            return Ok(self
                .fetch_external_fallback(track_title, track_artist, target_duration_ms)
                .await);
        }

        // 明确平台 id: 直接取对应源
        if let Some(song_mid) = qq_song_mid.filter(|id| !id.trim().is_empty()) {
            let qq = QqMusicClient::with_transport(self.transport.clone());
            match self.parse_qq_lyrics(&qq, song_mid).await {
                Ok(Some(lines)) => {
                    if lyrics_duration_acceptable(&lines, target_duration_ms) {
                        return Ok(FetchedLyrics::from(LyricSource::Qq, lines));
                    }
                    log::info!(
                        target: "lyrics",
                        "QQ lyrics for song_mid={} rejected by duration gate (target={}ms)",
                        song_mid,
                        target_duration_ms
                    );
                }
                Ok(None) => {
                    log::info!(target: "lyrics", "QQ lyrics empty for song_mid={}", song_mid)
                }
                Err(e) => log::warn!(
                    target: "lyrics",
                    "QQ get_lyrics failed for song_mid={}: {}",
                    song_mid,
                    e
                ),
            }
        }

        if let Some(id) = netease_id {
            let client = NeteaseClient::with_transport(self.transport.clone())
                .with_csrf(self.netease_csrf.clone());
            if let Some(lines) = self
                .fetch_netease_lyrics(&client, id, target_duration_ms)
                .await
            {
                return Ok(FetchedLyrics::from(LyricSource::Netease, lines));
            }
        }

        // 跨平台: 先 LRCLIB (API 自带 duration, 最不容易错版)
        if !has_platform_id {
            if let Some(lines) = self
                .fetch_lrclib_lyrics(track_title, track_artist, duration_secs, target_duration_ms)
                .await
            {
                return Ok(FetchedLyrics::from(LyricSource::Lrclib, lines));
            }
        }

        // QQ 搜索匹配 (标题+歌手, 时长硬门槛)
        if netease_id.is_none() && qq_song_mid.map(|s| s.trim().is_empty()).unwrap_or(true) {
            let qq = QqMusicClient::with_transport(self.transport.clone());
            match self
                .search_qq_song_mid(&qq, track_title, track_artist, target_duration_ms)
                .await
            {
                Some(song_mid) => match self.parse_qq_lyrics(&qq, &song_mid).await {
                    Ok(Some(lines)) => {
                        if lyrics_duration_acceptable(&lines, target_duration_ms) {
                            return Ok(FetchedLyrics::from(LyricSource::Qq, lines));
                        }
                        log::info!(
                            target: "lyrics",
                            "matched QQ lyrics rejected by lyric-span duration gate"
                        );
                    }
                    Ok(None) => log::info!(
                        target: "lyrics",
                        "matched QQ lyrics empty for song_mid={}",
                        song_mid
                    ),
                    Err(e) => log::warn!(
                        target: "lyrics",
                        "matched QQ get_lyrics failed for song_mid={}: {}",
                        song_mid,
                        e
                    ),
                },
                None => log::info!(
                    target: "lyrics",
                    "QQ candidate not found for {} / {}",
                    track_title,
                    track_artist
                ),
            }
        }

        // 网易云搜索匹配
        if netease_id.is_none() {
            let client = NeteaseClient::with_transport(self.transport.clone())
                .with_csrf(self.netease_csrf.clone());
            if let Some(id) = self
                .search_netease_id(&client, track_title, track_artist, target_duration_ms)
                .await
            {
                if let Some(lines) = self
                    .fetch_netease_lyrics(&client, id, target_duration_ms)
                    .await
                {
                    return Ok(FetchedLyrics::from(LyricSource::Netease, lines));
                }
            }
        }

        // YouTube 原生歌词 (plain 居多, 有 timed 则用)
        if let Some(video_id) = youtube_video_id.filter(|id| !id.trim().is_empty()) {
            if let Some(lines) = self
                .fetch_youtube_lyrics(video_id, target_duration_ms)
                .await
            {
                return Ok(FetchedLyrics::from(LyricSource::Youtube, lines));
            }
        }

        // 最后再试 LRCLIB (平台 id 路径失败时)
        if has_platform_id {
            if let Some(lines) = self
                .fetch_lrclib_lyrics(track_title, track_artist, duration_secs, target_duration_ms)
                .await
            {
                return Ok(FetchedLyrics::from(LyricSource::Lrclib, lines));
            }
        }

        Ok(self
            .fetch_external_fallback(track_title, track_artist, target_duration_ms)
            .await)
    }

    async fn fetch_external_fallback(
        &self,
        track_title: &str,
        track_artist: &str,
        target_duration_ms: u64,
    ) -> FetchedLyrics {
        let external = super::external::ExternalLyricsClient::new(self.transport.clone())
            .fetch(track_title, track_artist, target_duration_ms, false)
            .await;
        if external.lines.is_empty() {
            log::info!(
                target: "lyrics",
                "no lyrics found for: {} - {}",
                track_title,
                track_artist
            );
        }
        external
    }

    /// YouTube 曲目对齐 Android getYouTubeMusicLyrics：先按酷狗、网易云、QQ、LRCLIB 的顺序取身份
    /// 和时长都可靠的高置信度匹配，再 LRCLIB 同步歌词、LRCLIB 纯文本、视频自带歌词，
    /// 从塌缩时间轴恢复的 LRCLIB 纯文本排在最后
    async fn fetch_youtube_track_lyrics(
        &self,
        title: &str,
        artist: &str,
        duration_secs: u64,
        video_id: &str,
    ) -> Option<FetchedLyrics> {
        let target_duration_ms = duration_secs.saturating_mul(1000);
        if let Some(matched) = self
            .fetch_matched_external(title, artist, target_duration_ms)
            .await
        {
            return Some(matched);
        }
        let client = LrcLibClient::with_transport(self.transport.clone());
        let (preferred, recovered) =
            youtube_lrclib_lookup(&client, title, artist, duration_secs).await;
        if let Some(lines) = preferred {
            log::info!(target: "lyrics", "using LRCLIB for YouTube track: {} lines", lines.len());
            return Some(FetchedLyrics::from(LyricSource::Lrclib, lines));
        }
        if let Some(lines) = self
            .fetch_youtube_lyrics(video_id, target_duration_ms)
            .await
        {
            return Some(FetchedLyrics::from(LyricSource::Youtube, lines));
        }
        recovered.map(|lines| FetchedLyrics::from(LyricSource::Lrclib, lines))
    }

    /// 对齐 Android loadDurationMatchedExternalLyrics：按平台顺序串行匹配，取第一个可用结果
    async fn fetch_matched_external(
        &self,
        title: &str,
        artist: &str,
        duration_ms: u64,
    ) -> Option<FetchedLyrics> {
        if duration_ms == 0 || title.trim().is_empty() || artist.trim().is_empty() {
            return None;
        }
        let anonymous;
        let matcher = match &self.matcher {
            Some(matcher) => matcher,
            None => {
                anonymous = LyricMatcher::new(
                    self.transport.clone(),
                    NeteaseClient::with_transport(self.transport.clone())
                        .with_csrf(self.netease_csrf.clone()),
                );
                &anonymous
            }
        };
        let request = self.automatic_match_request(title, artist, duration_ms);
        let deadline = tokio::time::Instant::now() + AUTOMATIC_MATCH_BUDGET;
        for source in AUTOMATIC_MATCH_SOURCES {
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            let matches = matcher
                .find_high_confidence(&request, source, deadline)
                .await;
            if let Some(found) = select_automatic_match(&request, matches) {
                log::info!(
                    target: "lyrics",
                    "using matched {:?} lyrics for YouTube track: delta={:?}ms, lines={}",
                    source,
                    found.duration_delta_ms,
                    found.lines.len()
                );
                return Some(FetchedLyrics::from(source.lyric_source(), found.lines));
            }
        }
        None
    }

    fn automatic_match_request(&self, title: &str, artist: &str, duration_ms: u64) -> MatchRequest {
        MatchRequest {
            keyword: format!("{} {}", title.trim(), artist.trim()),
            title: title.to_owned(),
            artist: artist.to_owned(),
            album: self.match_album.clone(),
            duration_ms,
            prefer_word_timed: self.prefer_word_timed,
            sources: AUTOMATIC_MATCH_SOURCES.to_vec(),
        }
    }

    async fn fetch_netease_lyrics(
        &self,
        client: &NeteaseClient,
        id: u64,
        target_duration_ms: u64,
    ) -> Option<Vec<LyricLine>> {
        match client.get_lyrics(id).await {
            Ok(lyrics_data) => {
                log::info!(
                    target: "lyrics",
                    "netease lyrics for id={}: lrc={}, tlyric={}, yrc={}, romalrc={}",
                    id,
                    lyrics_data.lrc.as_ref().map_or(0, |s| s.len()),
                    lyrics_data.tlyric.as_ref().map_or(0, |s| s.len()),
                    lyrics_data.yrc.as_ref().map_or(0, |s| s.len()),
                    lyrics_data.romalrc.as_ref().map_or(0, |s| s.len()),
                );

                let translation = lyrics_data
                    .ytlrc
                    .as_deref()
                    .or(lyrics_data.tlyric.as_deref())
                    .filter(|s| !s.is_empty());

                if let Some(ref yrc_str) = lyrics_data.yrc {
                    if !yrc_str.trim().is_empty() {
                        let mut lines = parser::parse_yrc(yrc_str);
                        if !lines.is_empty() {
                            if let Some(tl) = translation {
                                parser::merge_translation(&mut lines, tl);
                            }
                            if let Some(roman) = lyrics_data
                                .romalrc
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                            {
                                parser::merge_roman(&mut lines, roman);
                            }
                            if lyrics_duration_acceptable(&lines, target_duration_ms) {
                                log::info!(
                                    target: "lyrics",
                                    "using netease YRC: {} lines",
                                    lines.len()
                                );
                                return Some(lines);
                            }
                            log::info!(
                                target: "lyrics",
                                "netease YRC rejected by duration gate id={}",
                                id
                            );
                        }
                    }
                }

                if let Some(ref lrc_str) = lyrics_data.lrc {
                    let mut lines = parser::parse_auto(lrc_str);
                    if !lines.is_empty() {
                        if let Some(tl) = translation {
                            parser::merge_translation(&mut lines, tl);
                        }
                        if let Some(roman) = lyrics_data
                            .romalrc
                            .as_deref()
                            .filter(|s| !s.trim().is_empty())
                        {
                            parser::merge_roman(&mut lines, roman);
                        }
                        if lyrics_duration_acceptable(&lines, target_duration_ms) {
                            log::info!(target: "lyrics", "using netease LRC: {} lines", lines.len());
                            return Some(lines);
                        }
                        log::info!(
                            target: "lyrics",
                            "netease LRC rejected by duration gate id={}",
                            id
                        );
                    }
                }
                None
            }
            Err(e) => {
                log::warn!(target: "lyrics", "netease get_lyrics failed for id={}: {}", id, e);
                None
            }
        }
    }

    async fn fetch_lrclib_lyrics(
        &self,
        track_title: &str,
        track_artist: &str,
        duration_secs: u64,
        target_duration_ms: u64,
    ) -> Option<Vec<LyricLine>> {
        let lrclib = LrcLibClient::with_transport(self.transport.clone());

        // 精确匹配 (API 按 duration 查)
        if duration_secs > 0 {
            if let Ok(Some(result)) = lrclib
                .get_lyrics(track_title, track_artist, duration_secs)
                .await
            {
                if let Some(synced) = result.synced_lyrics {
                    let lines = parser::parse_lrc(&synced);
                    if !lines.is_empty() && lyrics_duration_acceptable(&lines, target_duration_ms) {
                        log::info!(
                            target: "lyrics",
                            "using LRCLIB exact: {} lines, api_dur={}",
                            lines.len(),
                            result.duration
                        );
                        return Some(lines);
                    }
                }
            }
            // duration ±2s 再试, LRCLIB 有时按 206/208 入库
            for delta in [-2i64, -1, 1, 2] {
                let d = (duration_secs as i64 + delta).max(1) as u64;
                if d == duration_secs {
                    continue;
                }
                if let Ok(Some(result)) = lrclib.get_lyrics(track_title, track_artist, d).await {
                    if let Some(synced) = result.synced_lyrics {
                        let lines = parser::parse_lrc(&synced);
                        if !lines.is_empty()
                            && lyrics_duration_acceptable(&lines, target_duration_ms)
                        {
                            log::info!(
                                target: "lyrics",
                                "using LRCLIB exact(delta={}): {} lines",
                                delta,
                                lines.len()
                            );
                            return Some(lines);
                        }
                    }
                }
            }
        }

        // 模糊搜索 + 时长过滤
        let query = format!("{} {}", track_title, track_artist);
        if let Ok(results) = lrclib.search(&query).await {
            let target_title = normalize_match_text(track_title);
            let target_artist = normalize_match_text(track_artist);
            let target_artists = normalize_artists(track_artist);

            let mut ranked: Vec<_> = results
                .into_iter()
                .filter(|r| {
                    r.synced_lyrics
                        .as_ref()
                        .map(|s| !s.trim().is_empty())
                        .unwrap_or(false)
                })
                .map(|r| {
                    let cand_dur_ms = (r.duration * 1000.0).round().max(0.0) as u64;
                    let score = score_lyric_candidate(
                        &r.track_name,
                        &r.artist_name,
                        cand_dur_ms,
                        &target_title,
                        &target_artist,
                        &target_artists,
                        target_duration_ms,
                    );
                    (r, score, cand_dur_ms)
                })
                .filter(|(_, score, _)| *score >= MINIMUM_MATCH_SCORE)
                .collect();
            ranked.sort_by_key(|entry| std::cmp::Reverse(entry.1));

            for (r, score, cand_dur) in ranked {
                let synced = r.synced_lyrics.as_deref().unwrap_or("");
                let lines = parser::parse_lrc(synced);
                if lines.is_empty() {
                    continue;
                }
                if !lyrics_duration_acceptable(&lines, target_duration_ms) {
                    continue;
                }
                // 候选元数据时长也要过硬门槛
                if target_duration_ms > 0
                    && cand_dur > 0
                    && !duration_within_hard_tolerance(cand_dur, target_duration_ms)
                {
                    continue;
                }
                log::info!(
                    target: "lyrics",
                    "using LRCLIB search: score={}, dur={}ms, lines={}",
                    score,
                    cand_dur,
                    lines.len()
                );
                return Some(lines);
            }
        }
        None
    }

    async fn fetch_youtube_lyrics(
        &self,
        video_id: &str,
        target_duration_ms: u64,
    ) -> Option<Vec<LyricLine>> {
        let yt = YouTubeClient::with_transport(self.transport.clone());
        match yt.get_lyrics(video_id).await {
            Ok(Some(text)) if !text.trim().is_empty() => {
                // timed LRC / 纯文本
                let lines = if text.contains('[') && text.contains(':') {
                    parser::parse_auto(&text)
                } else {
                    plain_text_to_lines(&text, target_duration_ms)
                };
                if lines.is_empty() {
                    return None;
                }
                log::info!(
                    target: "lyrics",
                    "using YouTube native lyrics: {} lines for {}",
                    lines.len(),
                    video_id
                );
                Some(lines)
            }
            Ok(_) => {
                log::info!(target: "lyrics", "YouTube lyrics empty for {}", video_id);
                None
            }
            Err(e) => {
                log::warn!(
                    target: "lyrics",
                    "YouTube get_lyrics failed for {}: {}",
                    video_id,
                    e
                );
                None
            }
        }
    }

    async fn parse_qq_lyrics(
        &self,
        client: &QqMusicClient,
        song_mid: &str,
    ) -> AppResult<Option<Vec<LyricLine>>> {
        let (lrc, translated) = client.get_lyrics(song_mid).await?;
        let Some(lrc) = lrc else {
            return Ok(None);
        };
        let mut lines = parser::parse_lrc(&lrc);
        if lines.is_empty() {
            return Ok(None);
        }
        if let Some(tl) = translated.as_deref() {
            parser::merge_translation(&mut lines, tl);
        }
        log::info!(target: "lyrics", "using QQ LRC: {} lines", lines.len());
        Ok(Some(lines))
    }

    async fn search_qq_song_mid(
        &self,
        client: &QqMusicClient,
        title: &str,
        artist: &str,
        target_duration_ms: u64,
    ) -> Option<String> {
        let results = search_qq_candidates(title, artist, |query| async move {
            client.search(&query, 1, 15).await
        })
        .await;
        if results.is_empty() {
            return None;
        }

        let target_title = normalize_match_text(title);
        let target_artist = normalize_match_text(artist);
        let target_artists = normalize_artists(artist);

        let best = results
            .into_iter()
            .map(|candidate| {
                let score = score_lyric_candidate(
                    &candidate.song_name,
                    &candidate.artists.join(" / "),
                    candidate.duration_ms,
                    &target_title,
                    &target_artist,
                    &target_artists,
                    target_duration_ms,
                );
                (candidate, score)
            })
            .max_by_key(|(_, score)| *score)?;

        if best.1 < MINIMUM_MATCH_SCORE {
            log::info!(
                target: "lyrics",
                "no confident QQ match for {} / {}, best_score={}, target_dur={}ms",
                title,
                artist,
                best.1,
                target_duration_ms
            );
            return None;
        }

        // 有目标时长时必须过硬门槛
        if target_duration_ms > 0
            && best.0.duration_ms > 0
            && !duration_within_hard_tolerance(best.0.duration_ms, target_duration_ms)
        {
            log::info!(
                target: "lyrics",
                "best QQ match rejected by hard duration: mid={}, cand={}ms, target={}ms, score={}",
                best.0.song_mid,
                best.0.duration_ms,
                target_duration_ms,
                best.1
            );
            return None;
        }

        log::info!(
            target: "lyrics",
            "matched QQ song_mid={}, score={}, name={}, dur={}ms (target={}ms)",
            best.0.song_mid,
            best.1,
            best.0.song_name,
            best.0.duration_ms,
            target_duration_ms
        );
        Some(best.0.song_mid)
    }

    /// 通过搜索网易云获取匹配歌曲 ID (标题/歌手/时长综合打分 + 硬门槛)
    async fn search_netease_id(
        &self,
        client: &NeteaseClient,
        title: &str,
        artist: &str,
        target_duration_ms: u64,
    ) -> Option<u64> {
        let query = format!("{} {}", title, artist);
        let results = client.search(&query, 15, 0).await.ok()?;
        if results.is_empty() {
            return None;
        }

        let target_title = normalize_match_text(title);
        let target_artist = normalize_match_text(artist);
        let target_artists = normalize_artists(artist);

        let best = results
            .into_iter()
            .map(|candidate| {
                let score = score_lyric_candidate(
                    &candidate.name,
                    &candidate.artists.join(" / "),
                    candidate.duration_ms,
                    &target_title,
                    &target_artist,
                    &target_artists,
                    target_duration_ms,
                );
                (candidate, score)
            })
            .max_by_key(|(_, score)| *score)?;

        if best.1 < MINIMUM_MATCH_SCORE {
            log::info!(
                target: "lyrics",
                "no confident netease match for {} / {}, best_score={}, target_dur={}ms",
                title,
                artist,
                best.1,
                target_duration_ms
            );
            return None;
        }

        if target_duration_ms > 0
            && best.0.duration_ms > 0
            && !duration_within_hard_tolerance(best.0.duration_ms, target_duration_ms)
        {
            log::info!(
                target: "lyrics",
                "best netease match rejected by hard duration: id={}, cand={}ms, target={}ms, score={}",
                best.0.id,
                best.0.duration_ms,
                target_duration_ms,
                best.1
            );
            return None;
        }

        log::info!(
            target: "lyrics",
            "matched netease id={}, score={}, name={}, dur={}ms (target={}ms)",
            best.0.id,
            best.1,
            best.0.name,
            best.0.duration_ms,
            target_duration_ms
        );
        Some(best.0.id)
    }
}

/// 带上歌手一起搜, 避免「爱你」命中王心凌；接口确实回了空列表再只按标题搜（仍走时长硬门槛）。
/// 第一次就失败（网络、限流、被拦截）时不再补搜：每次搜索已含退避和换代理重试，再搜一遍只会拖慢后面的歌词源
async fn search_qq_candidates<F, Fut>(title: &str, artist: &str, search: F) -> Vec<QqSearchResult>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = AppResult<Vec<QqSearchResult>>>,
{
    let with_artist = !artist.trim().is_empty();
    let query = if with_artist {
        format!("{} {}", title, artist)
    } else {
        title.to_string()
    };
    match search(query).await {
        Ok(results) if !results.is_empty() || !with_artist => results,
        Ok(_) => search(title.to_string()).await.unwrap_or_default(),
        Err(error) => {
            log::info!(target: "lyrics", "QQ search failed, skipping the title-only retry: {error}");
            Vec::new()
        }
    }
}

/// 对齐 Android selectFirstUsableAutomaticExternalLyrics：高置信度、候选时长已知且相符、
/// 身份可靠（版本、标题、首位歌手）、有歌词行，按匹配器的排序取第一个
fn select_automatic_match(
    request: &MatchRequest,
    matches: Vec<RankedMatch>,
) -> Option<RankedMatch> {
    matches.into_iter().find(|found| {
        found.confidence == MatchConfidence::High
            && found.duration_ms > 0
            && matcher::duration_compatible(request.duration_ms, found.duration_ms)
            && matcher::is_reliable_identity(
                &request.title,
                &request.artist,
                &found.title,
                &found.artist,
            )
            && found.lines.iter().any(|line| !line.text.trim().is_empty())
            // 塌缩时间轴恢复的纯文本均分出来的时间轴不可信，排在视频自带歌词之后（youtube_lrclib_lines）
            && !found.recovered_text
    })
}

/// YouTube 曲目的 LRCLIB 查询：先精确查询，再搜索（对齐 Android getLyrics ?: searchLyrics）。
/// 与 Android 的差异：精确查询只给出兜底文本（塌缩时间轴恢复的纯文本、时间轴越界记录的纯文本）时也接着搜索，
/// 同一首歌在 LRCLIB 常有好几条记录，搜索可能找到正常同步的那条；搜索也没有首选歌词时，
/// 兜底文本先用精确查询的
async fn youtube_lrclib_lookup(
    client: &LrcLibClient,
    title: &str,
    artist: &str,
    duration_secs: u64,
) -> (Option<Vec<LyricLine>>, Option<Vec<LyricLine>>) {
    let target_duration_ms = duration_secs.saturating_mul(1000);
    let exact = lrclib::get_lyrics(client, title, artist, duration_secs).await;
    let (preferred, fallback) = youtube_lrclib_lines(exact.as_ref(), target_duration_ms);
    if preferred.is_some() {
        return (preferred, fallback);
    }
    let searched = lrclib::search_lyrics(client, title, artist, duration_secs).await;
    let (preferred, searched_fallback) =
        youtube_lrclib_lines(searched.as_ref(), target_duration_ms);
    (preferred, fallback.or(searched_fallback))
}

/// YouTube 曲目里 LRCLIB 结果的先后：同步歌词、记录自带的纯文本排在视频自带歌词之前（第一项），
/// 从塌缩时间轴恢复的纯文本排在它之后（第二项）。
/// 同步歌词的时间轴越过歌曲时长时，这条记录多半是加长版、现场版：自动匹配已经因此淘汰过它，
/// 这里也不能让它抢在视频自带歌词前面，只把纯文本留作最后兜底
fn youtube_lrclib_lines(
    found: Option<&LrcLibLyrics>,
    target_duration_ms: u64,
) -> (Option<Vec<LyricLine>>, Option<Vec<LyricLine>>) {
    let Some(found) = found else {
        return (None, None);
    };
    let synced = found
        .synced
        .as_deref()
        .map(parser::parse_lrc)
        .filter(|lines| !lines.is_empty());
    let overflowing = synced.as_ref().is_some_and(|lines| {
        // 与自动匹配量同一份歌词：制作人员、宣传语行常打在歌曲结束之后，先去掉再看时间轴
        let measured = sanitize::sanitize_matched_lines(
            lines.clone(),
            &found.track_name,
            &found.artist_name,
            "",
        );
        matcher::lrc_timeline_overflows(target_duration_ms, &measured)
    });
    if let Some(lines) = synced.filter(|_| !overflowing) {
        return (Some(lines), None);
    }
    let plain = found
        .plain
        .as_deref()
        .map(|plain| matcher::plain_lyrics_to_lines(plain, target_duration_ms))
        .filter(|lines| !lines.is_empty());
    if found.plain_recovered || overflowing {
        (None, plain)
    } else {
        (plain, None)
    }
}

/// 最低置信分: 标题至少部分匹配
const MINIMUM_MATCH_SCORE: i32 = 60;

/// 歌词候选打分: 标题 + 歌手 + 时长
/// 有目标时长时: 时长不在硬容差内直接淘汰(返回 0)
fn score_lyric_candidate(
    candidate_title: &str,
    candidate_artist: &str,
    candidate_duration_ms: u64,
    target_title: &str,
    target_artist: &str,
    target_artists: &std::collections::HashSet<String>,
    target_duration_ms: u64,
) -> i32 {
    let candidate_title = normalize_match_text(candidate_title);
    let candidate_artist_normalized = normalize_match_text(candidate_artist);
    let candidate_artists = normalize_artists(candidate_artist);

    // 有目标时长 + 候选时长时, 先过硬门槛 (防止王心凌 219s 抢走陈芳语 207s)
    if target_duration_ms > 0
        && candidate_duration_ms > 0
        && !duration_within_hard_tolerance(candidate_duration_ms, target_duration_ms)
    {
        return 0;
    }

    let mut score = if candidate_title == target_title {
        100
    } else if !target_title.is_empty()
        && !candidate_title.is_empty()
        && (candidate_title.contains(target_title) || target_title.contains(&candidate_title))
    {
        60
    } else {
        0
    };

    // 标题完全对不上时不靠歌手/时长硬凑
    if score == 0 {
        return 0;
    }

    if !target_artist.is_empty() || !target_artists.is_empty() {
        score += if candidate_artist_normalized == target_artist {
            40
        } else if !candidate_artists.is_disjoint(target_artists) {
            25
        } else if !target_artist.is_empty()
            && (candidate_artist_normalized.contains(target_artist)
                || target_artist.contains(&candidate_artist_normalized))
        {
            15
        } else {
            // 歌手对不上: 有目标时长时重罚, 无时长时轻微罚
            if target_duration_ms > 0 {
                -35
            } else {
                -10
            }
        };
    }

    score += duration_match_bonus(candidate_duration_ms, target_duration_ms);
    score
}

/// 硬容差: 对齐 Android isAmllDurationCompatible 偏紧版
/// 目标 207s 时约允许 ±12~20s, 卡住 219s 王心凌 vs 207s 陈芳语仍靠歌手分区分,
/// 但 234s 云汐 / 明显不同版本直接淘汰
fn duration_within_hard_tolerance(candidate_duration_ms: u64, target_duration_ms: u64) -> bool {
    if candidate_duration_ms == 0 || target_duration_ms == 0 {
        return true;
    }
    let delta = (candidate_duration_ms as i64 - target_duration_ms as i64).unsigned_abs();
    let tolerance = std::cmp::max(12_000, target_duration_ms / 10).min(25_000);
    delta <= tolerance
}

/// 时长匹配加分
fn duration_match_bonus(candidate_duration_ms: u64, target_duration_ms: u64) -> i32 {
    if candidate_duration_ms == 0 || target_duration_ms == 0 {
        return 0;
    }
    let delta = (candidate_duration_ms as i64 - target_duration_ms as i64).unsigned_abs();
    if delta <= 3_000 {
        30
    } else if delta <= 6_000 {
        20
    } else if delta <= 12_000 {
        10
    } else if delta <= 25_000 {
        0
    } else {
        -40
    }
}

/// 用歌词时间轴估算总长, 与目标时长比对 (歌词末行常早于音频结束, 允许更宽下限)
pub fn lyrics_duration_acceptable(lines: &[LyricLine], target_duration_ms: u64) -> bool {
    if target_duration_ms == 0 || lines.is_empty() {
        return true;
    }
    let mut end_ms = 0u64;
    for line in lines {
        let line_end = line.start_ms.saturating_add(line.duration_ms.max(1));
        if line_end > end_ms {
            end_ms = line_end;
        }
        for w in &line.words {
            let we = w.start_ms.saturating_add(w.duration_ms.max(1));
            if we > end_ms {
                end_ms = we;
            }
        }
    }
    if end_ms == 0 {
        return true;
    }
    // 歌词跨度远短于歌曲(如只有前奏/错版) 或 明显超长
    let short_tol = std::cmp::max(35_000, (target_duration_ms * 20) / 100).min(70_000);
    let long_tol = std::cmp::max(15_000, target_duration_ms / 8).min(35_000);
    if end_ms + short_tol < target_duration_ms {
        // 末行过早: 可能是短版/截断, 仍接受 (片尾空白常见); 但若短超过 50% 则拒
        if end_ms.saturating_mul(2) < target_duration_ms {
            return false;
        }
        return true;
    }
    if end_ms > target_duration_ms.saturating_add(long_tol) {
        return false;
    }
    true
}

pub(super) fn plain_text_to_lines(text: &str, target_duration_ms: u64) -> Vec<LyricLine> {
    let rows: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if rows.is_empty() {
        return Vec::new();
    }
    let total = target_duration_ms.max(rows.len() as u64 * 3000);
    let step = (total / rows.len() as u64).max(2000);
    rows.into_iter()
        .enumerate()
        .map(|(i, line)| LyricLine {
            start_ms: i as u64 * step,
            duration_ms: step,
            text: line.to_string(),
            translation: None,
            roman: None,
            words: Vec::new(),
        })
        .collect()
}

fn normalize_match_text(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn normalize_artists(value: &str) -> std::collections::HashSet<String> {
    let normalized = value
        .replace(" feat. ", "/")
        .replace(" feat ", "/")
        .replace(" ft. ", "/")
        .replace(" ft ", "/")
        .replace(" x ", "/")
        .replace(" X ", "/");
    normalized
        .split(['/', ',', '、', '，', '&'])
        .map(normalize_match_text)
        .filter(|s| !s.is_empty())
        .collect()
}

/// Load saved lyrics and nearby lyric files, preserving translation and romanization metadata.
pub fn load_local_sidecar_lyrics(audio_path: &str) -> Option<Vec<LyricLine>> {
    let path = Path::new(audio_path);
    let metadata = crate::download_metadata::read_metadata(path);
    let matched = metadata
        .as_ref()
        .and_then(|metadata| metadata.matched_lyric.as_deref())
        .map(parse_sidecar_lyrics_text)
        .filter(|lines| !lines.is_empty());
    let prefer_matched = matched.is_some();
    let primary = metadata
        .as_ref()
        .and_then(|metadata| metadata.lyric_path.as_deref())
        .and_then(|reference| crate::download_metadata::resolve_asset(path, reference, "Lyrics"))
        .or_else(|| find_nearby_lyric(path));
    let fallback = find_nearby_lyric_with_suffixes(path, &["lrc", "txt"]);
    let mut lines = matched
        .or_else(|| {
            [primary, fallback]
                .into_iter()
                .flatten()
                .find_map(|lyric_path| {
                    let content = std::fs::read_to_string(&lyric_path).ok()?;
                    let lines = parse_sidecar_lyrics_text(&content);
                    (!lines.is_empty()).then_some(lines)
                })
        })
        .or_else(|| {
            metadata
                .as_ref()
                .and_then(|metadata| metadata.original_lyric.as_ref())
                .map(|text| parse_sidecar_lyrics_text(text))
                .filter(|lines| !lines.is_empty())
        })
        .or_else(|| load_embedded_lyrics(path))?;

    if prefer_matched {
        if let Some(translation) = metadata
            .as_ref()
            .and_then(|metadata| metadata.matched_translated_lyric.as_deref())
        {
            parser::merge_translation(&mut lines, translation);
        }
        if let Some(romanized) = metadata
            .as_ref()
            .and_then(|metadata| metadata.matched_romanized_lyric.as_deref())
        {
            parser::merge_roman(&mut lines, romanized);
        }
        return Some(lines);
    }
    let mut translated_from_sidecar = false;
    if let Some(translation_path) = find_nearby_translation(path) {
        if let Ok(translation) = std::fs::read_to_string(&translation_path) {
            parser::merge_translation(&mut lines, &translation);
            translated_from_sidecar = !parser::parse_lrc(&translation).is_empty();
        }
    }
    if !translated_from_sidecar {
        if let Some(translation) = metadata
            .as_ref()
            .and_then(|metadata| metadata.original_translated_lyric.as_ref())
        {
            parser::merge_translation(&mut lines, translation);
        }
    }
    if let Some(romanized_path) = find_nearby_romanized(path) {
        if let Ok(romanized) = std::fs::read_to_string(romanized_path) {
            parser::merge_roman(&mut lines, &romanized);
        }
    } else if let Some(romanized) = metadata
        .as_ref()
        .and_then(|metadata| metadata.original_romanized_lyric.as_ref())
    {
        parser::merge_roman(&mut lines, romanized);
    }

    Some(lines)
}

fn load_embedded_lyrics(audio_path: &Path) -> Option<Vec<LyricLine>> {
    use lofty::file::TaggedFileExt;
    use lofty::tag::{ItemKey, TagType};
    // 按内容认格式，扩展名写错的文件（FLAC 存成 .mp3）、带残缺 APE 标签的 MP3 也能读到内嵌歌词
    let tagged = crate::library::scanner::read_tagged_file(audio_path).ok()?;
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag())?;
    let custom = |name: &str| {
        let key = if tag.tag_type() == TagType::Mp4Ilst {
            format!("----:com.apple.iTunes:{name}")
        } else {
            name.to_string()
        };
        tag.get_string(&ItemKey::Unknown(key))
    };
    let original = custom("NERI_LYRICS_ORIGINAL").or_else(|| tag.get_string(&ItemKey::Lyrics))?;
    let mut lines = parse_sidecar_lyrics_text(original);
    if lines.is_empty() {
        return None;
    }
    if let Some(translation) = custom("NERI_LYRICS_TRANSLATED") {
        parser::merge_translation(&mut lines, translation);
    }
    if let Some(romanized) = custom("NERI_LYRICS_ROMANIZED") {
        parser::merge_roman(&mut lines, romanized);
    }
    Some(lines)
}

fn parse_sidecar_lyrics_text(content: &str) -> Vec<LyricLine> {
    let parsed = parser::parse_auto(content);
    if !parsed.is_empty() {
        return parsed;
    }

    if super::ttml::looks_like(content) {
        return Vec::new();
    }

    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .enumerate()
        .map(|(index, text)| LyricLine {
            start_ms: index as u64 * 3000,
            duration_ms: 3000,
            text: text.to_string(),
            translation: None,
            roman: None,
            words: Vec::new(),
        })
        .collect()
}

fn find_nearby_lyric(audio_path: &Path) -> Option<PathBuf> {
    find_nearby_lyric_with_suffixes(audio_path, &["ttml", "lrc", "txt"])
}

fn find_nearby_lyric_with_suffixes(audio_path: &Path, suffixes: &[&str]) -> Option<PathBuf> {
    let parent = audio_path.parent()?;
    let file_name = audio_path.file_name()?;
    let stem = audio_path.file_stem()?.to_str()?;

    // 下载器新写入的 sidecar 带完整音频名，例如 Song.m4a.lrc。
    // 先查这一形式，避免 Song.m4a 和 Song.flac 共用旧 Song.lrc 时串词
    if let Some(path) = find_audio_scoped_sidecar(parent, file_name, suffixes) {
        return Some(path);
    }

    let lyrics_dir = parent.join("Lyrics");
    if let Some(path) = find_audio_scoped_sidecar(&lyrics_dir, file_name, suffixes) {
        return Some(path);
    }

    // 保留旧版 stem 命名兼容，已有本地歌词无需迁移
    if let Some(path) = find_stem_sidecar(parent, stem, suffixes) {
        return Some(path);
    }
    if let Some(path) = find_stem_sidecar(&lyrics_dir, stem, suffixes) {
        return Some(path);
    }

    None
}

fn find_nearby_translation(audio_path: &Path) -> Option<PathBuf> {
    let parent = audio_path.parent()?;
    let file_name = audio_path.file_name()?;
    let stem = audio_path.file_stem()?.to_str()?;
    let suffixes = ["tlrc", "translated.lrc", "translation.lrc"];
    let metadata = crate::download_metadata::read_metadata(audio_path);
    if let Some(translation) = metadata
        .as_ref()
        .and_then(|metadata| metadata.translated_lyric_path.as_deref())
        .and_then(|reference| {
            crate::download_metadata::resolve_asset(audio_path, reference, "Lyrics")
        })
    {
        return Some(translation);
    }

    if let Some(path) = find_audio_scoped_sidecar(parent, file_name, &suffixes) {
        return Some(path);
    }

    let lyrics_dir = parent.join("Lyrics");
    if let Some(path) = find_audio_scoped_sidecar(&lyrics_dir, file_name, &suffixes) {
        return Some(path);
    }
    if let Some(path) = find_stem_sidecar(parent, stem, &suffixes) {
        return Some(path);
    }
    if let Some(path) = find_stem_sidecar(&lyrics_dir, stem, &suffixes) {
        return Some(path);
    }
    for directory in [parent, lyrics_dir.as_path()] {
        for suffix in ["_trans.lrc", "_trans.lrc.txt"] {
            let path = directory.join(format!("{stem}{suffix}"));
            if path.is_file() {
                return Some(path);
            }
        }
    }

    None
}

fn find_nearby_romanized(audio_path: &Path) -> Option<PathBuf> {
    let metadata = crate::download_metadata::read_metadata(audio_path);
    if let Some(path) = metadata
        .as_ref()
        .and_then(|metadata| metadata.romanized_lyric_path.as_deref())
        .and_then(|reference| {
            crate::download_metadata::resolve_asset(audio_path, reference, "Lyrics")
        })
    {
        return Some(path);
    }
    let parent = audio_path.parent()?;
    let stem = audio_path.file_stem()?.to_str()?;
    for directory in [parent.to_path_buf(), parent.join("Lyrics")] {
        for suffix in [
            "_roma.lrc",
            "_romalrc.lrc",
            "_romanized.lrc",
            "_roma.lrc.txt",
        ] {
            let path = directory.join(format!("{stem}{suffix}"));
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn find_audio_scoped_sidecar(
    dir: &Path,
    audio_file_name: &std::ffi::OsStr,
    suffixes: &[&str],
) -> Option<PathBuf> {
    suffixes.iter().find_map(|suffix| {
        let mut name = audio_file_name.to_os_string();
        name.push(format!(".{suffix}"));
        let path = dir.join(name);
        path.is_file().then_some(path)
    })
}

fn find_stem_sidecar(dir: &Path, stem: &str, suffixes: &[&str]) -> Option<PathBuf> {
    suffixes.iter().find_map(|suffix| {
        let path = dir.join(format!("{stem}.{suffix}"));
        path.is_file().then_some(path)
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn matched_metadata_lyrics_override_original_sidecars_with_their_own_translation() {
        let root = tempfile::tempdir().unwrap();
        let audio = root.path().join("Song.aac");
        let lyrics = root.path().join("Lyrics");
        std::fs::create_dir(&lyrics).unwrap();
        std::fs::write(lyrics.join("Song.lrc"), "[00:01.00]original").unwrap();
        std::fs::write(
            lyrics.join("Song_trans.lrc"),
            "[00:01.00]original translation",
        )
        .unwrap();
        let mut metadata = crate::download_metadata::DownloadMetadata {
            original_lyric: Some("[00:01.00]original".into()),
            original_translated_lyric: Some("[00:01.00]original translation".into()),
            matched_lyric: Some("[00:02.00]matched".into()),
            matched_translated_lyric: Some("[00:02.00]matched translation".into()),
            matched_romanized_lyric: Some("[00:02.00]matched romanization".into()),
            ..Default::default()
        };
        metadata.write(&audio).unwrap();
        let lines = super::load_local_sidecar_lyrics(audio.to_str().unwrap()).unwrap();
        assert_eq!(lines[0].text, "matched");
        assert_eq!(lines[0].start_ms, 2000);
        assert_eq!(lines[0].translation.as_deref(), Some("matched translation"));
        assert_eq!(lines[0].roman.as_deref(), Some("matched romanization"));
        metadata.matched_translated_lyric = None;
        metadata.write(&audio).unwrap();
        let lines = super::load_local_sidecar_lyrics(audio.to_str().unwrap()).unwrap();
        assert!(lines[0].translation.is_none());
    }
    #[test]
    fn android_lyrics_directory_restores_translation_and_romanization() {
        let root = tempfile::tempdir().unwrap();
        let audio = root.path().join("Song.aac");
        let lyrics = root.path().join("Lyrics");
        std::fs::create_dir_all(&lyrics).unwrap();
        std::fs::write(lyrics.join("Song.lrc"), "[00:01.00]你好").unwrap();
        std::fs::write(lyrics.join("Song_trans.lrc"), "[00:01.00]Hello").unwrap();
        std::fs::write(lyrics.join("Song_roma.lrc"), "[00:01.00]ni hao").unwrap();
        let lines = super::load_local_sidecar_lyrics(audio.to_str().unwrap()).unwrap();
        assert_eq!(lines[0].translation.as_deref(), Some("Hello"));
        assert_eq!(lines[0].roman.as_deref(), Some("ni hao"));
    }

    #[test]
    fn locally_embedded_original_yrc_restores_words_translation_and_romanization() {
        let root = tempfile::tempdir().unwrap();
        let audio = root.path().join("Song.aac");
        std::fs::write(
            &audio,
            include_bytes!("../../../neri-playback/src/fixtures/hls-silence.aac"),
        )
        .unwrap();
        let metadata = crate::download_metadata::DownloadMetadata {
            name: Some("Song".into()),
            artist: Some("Artist".into()),
            original_lyric: Some("[1000,3000](1000,1000,0)你好".into()),
            original_translated_lyric: Some("[00:01.00]Hello".into()),
            original_romanized_lyric: Some("[00:01.00]ni hao".into()),
            ..Default::default()
        };
        crate::download_metadata::prepare_audio_tags(&audio, &metadata, false)
            .unwrap()
            .persist(&audio)
            .unwrap();
        let lines = super::load_local_sidecar_lyrics(audio.to_str().unwrap()).unwrap();
        assert_eq!(lines[0].text, "你好");
        assert_eq!(lines[0].words.len(), 1);
        assert_eq!(lines[0].translation.as_deref(), Some("Hello"));
        assert_eq!(lines[0].roman.as_deref(), Some("ni hao"));
    }
    use super::{
        duration_match_bonus, duration_within_hard_tolerance, lyrics_duration_acceptable,
        score_lyric_candidate, LyricLine,
    };
    use std::collections::HashSet;

    fn artists(value: &str) -> HashSet<String> {
        super::normalize_artists(value)
    }

    #[test]
    fn duration_bonus_prefers_close_lengths() {
        assert_eq!(duration_match_bonus(207_000, 207_000), 30);
        assert_eq!(duration_match_bonus(210_000, 207_000), 30);
        assert_eq!(duration_match_bonus(212_000, 207_000), 20);
        assert_eq!(duration_match_bonus(218_000, 207_000), 10);
        assert_eq!(duration_match_bonus(230_000, 207_000), 0);
        assert_eq!(duration_match_bonus(300_000, 207_000), -40);
        assert_eq!(duration_match_bonus(0, 207_000), 0);
        assert_eq!(duration_match_bonus(207_000, 0), 0);
    }

    #[test]
    fn hard_tolerance_rejects_far_versions() {
        // 207s vs 219s = 12s, 边界内
        assert!(duration_within_hard_tolerance(219_000, 207_000));
        // 207s vs 234s = 27s, 淘汰
        assert!(!duration_within_hard_tolerance(234_000, 207_000));
        // 207s vs 260s 淘汰
        assert!(!duration_within_hard_tolerance(260_000, 207_000));
    }

    #[test]
    fn score_prefers_correct_artist_same_title() {
        let target_title = "爱你";
        let target_artist = "陈芳语";
        let target_artists = artists(target_artist);
        let target_dur = 207_000;

        let cyndi = score_lyric_candidate(
            "爱你",
            "陈芳语",
            207_000,
            target_title,
            target_artist,
            &target_artists,
            target_dur,
        );
        let wang = score_lyric_candidate(
            "爱你",
            "王心凌",
            219_000,
            target_title,
            target_artist,
            &target_artists,
            target_dur,
        );
        assert!(cyndi > wang, "cyndi={cyndi} wang={wang}");
        assert!(cyndi >= 60);
        // 王心凌歌手不对应被扣分, 即使时长擦边
        assert!(wang < cyndi);
    }

    #[test]
    fn score_rejects_far_duration_even_same_title() {
        let target_artists = artists("陈芳语");
        let score = score_lyric_candidate(
            "爱你",
            "云汐",
            234_000,
            "爱你",
            "陈芳语",
            &target_artists,
            207_000,
        );
        assert_eq!(score, 0);
    }

    #[test]
    fn score_rejects_title_mismatch() {
        let target_artists = artists("罗言");
        let score = score_lyric_candidate(
            "完全不同的歌",
            "罗言",
            161_000,
            "红",
            "罗言",
            &target_artists,
            161_000,
        );
        assert_eq!(score, 0);
    }

    #[test]
    fn lyrics_span_rejects_half_length() {
        let lines = vec![LyricLine {
            start_ms: 0,
            duration_ms: 5_000,
            text: "a".into(),
            translation: None,
            roman: None,
            words: vec![],
        }];
        assert!(!lyrics_duration_acceptable(&lines, 207_000));
    }

    #[test]
    fn audio_scoped_sidecars_override_legacy_stem_sidecars() {
        let dir =
            std::env::temp_dir().join(format!("neri-lyrics-sidecar-scope-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let audio = dir.join("Song.m4a");
        std::fs::write(&audio, b"audio").unwrap();
        let legacy_lyric = dir.join("Song.lrc");
        let scoped_lyric = dir.join("Song.m4a.lrc");
        let legacy_translation = dir.join("Song.tlrc");
        let scoped_translation = dir.join("Song.m4a.tlrc");
        std::fs::write(&legacy_lyric, "[00:00.00]legacy").unwrap();
        std::fs::write(&scoped_lyric, "[00:00.00]scoped").unwrap();
        std::fs::write(&legacy_translation, "[00:00.00]旧翻译").unwrap();
        std::fs::write(&scoped_translation, "[00:00.00]新翻译").unwrap();

        assert_eq!(super::find_nearby_lyric(&audio), Some(scoped_lyric));
        assert_eq!(
            super::find_nearby_translation(&audio),
            Some(scoped_translation)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_ttml_sidecar_keeps_valid_existing_lrc() {
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("Song.m4a");
        std::fs::write(dir.path().join("Song.m4a.ttml"), "<tt><body>unfinished").unwrap();
        std::fs::write(dir.path().join("Song.m4a.lrc"), "[00:01.00]valid baseline").unwrap();
        let lines = super::load_local_sidecar_lyrics(audio.to_str().unwrap()).unwrap();
        assert_eq!(lines[0].text, "valid baseline");
    }

    use crate::lyrics::matcher::{LyricFormat, MatchCandidate, MatchRequest, MatchSource};
    use neri_common::error::{AppError, AppResult};
    use neri_platform::api::lrclib::LrcLibClient;
    use neri_platform::api::qq::client::QqSearchResult;

    fn youtube_candidate(
        source: MatchSource,
        title: &str,
        artist: &str,
        duration_ms: u64,
        lrc: &str,
    ) -> MatchCandidate {
        MatchCandidate {
            id: format!("{source:?}:{title}:{artist}:{duration_ms}"),
            source,
            title: title.into(),
            artist: artist.into(),
            album: String::new(),
            duration_ms,
            lines: crate::lyrics::parser::parse_lrc(lrc),
            format: LyricFormat::Lrc,
            source_score: 4,
            cover_url: None,
            recovered_text: false,
        }
    }

    #[test]
    fn youtube_auto_match_requires_a_reliable_studio_identity_with_known_duration() {
        let request = MatchRequest {
            keyword: "Lemon 米津玄師".into(),
            title: "Lemon".into(),
            artist: "米津玄師".into(),
            album: String::new(),
            duration_ms: 255_000,
            prefer_word_timed: true,
            sources: super::AUTOMATIC_MATCH_SOURCES.to_vec(),
        };
        let fitting = "[00:01.00]a\n[01:30.00]b\n[04:00.00]c";
        let pick = |candidates: Vec<MatchCandidate>| {
            super::select_automatic_match(
                &request,
                crate::lyrics::matcher::rank(&request, candidates),
            )
            .map(|found| found.id)
        };
        for (title, artist, duration_ms, lrc, reason) in [
            ("Lemon (Live)", "米津玄師", 256_000, fitting, "现场版"),
            ("Lemon (现场版)", "米津玄師", 256_000, fitting, "中文现场版"),
            ("Lemon (Remix)", "米津玄師", 256_000, fitting, "混音版"),
            ("Lemon", "Someone Else", 255_000, fitting, "同名不同歌手"),
            ("Lemon", "米津玄师", 0, fitting, "候选时长未知"),
            ("Lemon", "米津玄师", 300_000, fitting, "时长对不上"),
            (
                "Lemon",
                "米津玄师",
                256_000,
                "[00:01.00]a\n[05:30.00]b",
                "歌词时间轴越过歌曲时长",
            ),
        ] {
            assert_eq!(
                pick(vec![youtube_candidate(
                    MatchSource::Kugou,
                    title,
                    artist,
                    duration_ms,
                    lrc
                )]),
                None,
                "{reason}不能自动采用"
            );
        }
        assert_eq!(
            pick(vec![
                youtube_candidate(
                    MatchSource::Kugou,
                    "Lemon (Live)",
                    "米津玄師",
                    255_000,
                    fitting
                ),
                youtube_candidate(MatchSource::Kugou, "Lemon", "米津玄师", 256_000, fitting),
            ])
            .as_deref(),
            Some("Kugou:Lemon:米津玄师:256000")
        );

        let recovered = MatchCandidate {
            recovered_text: true,
            ..youtube_candidate(MatchSource::Lrclib, "Lemon", "米津玄师", 256_000, fitting)
        };
        assert_eq!(
            pick(vec![recovered.clone()]),
            None,
            "塌缩时间轴恢复的纯文本不能抢在视频自带歌词之前"
        );
        let synced = youtube_candidate(
            MatchSource::Lrclib,
            "Lemon",
            "米津玄师",
            255_000,
            "[00:01.00]x\n[01:30.00]y\n[04:00.00]z",
        );
        assert_eq!(
            pick(vec![recovered, synced.clone()]),
            Some(synced.id),
            "同一来源里真正同步的结果照常采用"
        );
    }

    #[test]
    fn youtube_auto_match_follows_the_word_timed_preference_and_album() {
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let defaults = super::LyricsManager::new(&http);
        let request = defaults.automatic_match_request("Lemon", "米津玄師", 255_000);
        assert!(request.prefer_word_timed, "调用方没给偏好时沿用设置默认值");
        assert_eq!(request.album, "");

        let manager = defaults.with_match_preferences(" STRAY SHEEP ", false);
        let mut request = manager.automatic_match_request("Lemon", "米津玄師", 255_000);
        assert_eq!(request.album, "STRAY SHEEP");
        assert!(!request.prefer_word_timed);

        let fitting = "[00:01.00]a\n[01:30.00]b\n[04:00.00]c";
        let line_timed =
            youtube_candidate(MatchSource::Netease, "Lemon", "米津玄师", 255_000, fitting);
        // 歌词内容不同，免得两份候选被当成同一份去重
        let mut word_timed = youtube_candidate(
            MatchSource::Netease,
            "Lemon",
            "米津玄师",
            259_000,
            "[00:01.00]x\n[01:30.00]y\n[04:00.00]z",
        );
        for line in &mut word_timed.lines {
            line.duration_ms = 1_000;
            line.words = vec![crate::lyrics::parser::LyricWord {
                start_ms: line.start_ms,
                duration_ms: 1_000,
                text: line.text.clone(),
            }];
        }
        word_timed.format = LyricFormat::Yrc;
        let pick = |request: &MatchRequest| {
            super::select_automatic_match(
                request,
                crate::lyrics::matcher::rank(request, vec![line_timed.clone(), word_timed.clone()]),
            )
            .map(|found| found.id)
        };
        assert_eq!(
            pick(&request),
            Some(line_timed.id.clone()),
            "关掉逐词偏好时逐字结果不加分，按时长更接近的选"
        );
        request.prefer_word_timed = true;
        assert_eq!(pick(&request), Some(word_timed.id.clone()));
    }

    #[tokio::test]
    async fn youtube_auto_match_needs_a_known_track_duration_like_android() {
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let manager = super::LyricsManager::new(&http);
        assert!(manager
            .fetch_matched_external("Lemon", "米津玄師", 0)
            .await
            .is_none());
    }

    fn qq_hit(song_mid: &str) -> QqSearchResult {
        QqSearchResult {
            song_mid: song_mid.into(),
            song_name: "Lemon".into(),
            artists: vec!["米津玄師".into()],
            album_name: String::new(),
            album_mid: None,
            singer_mid: None,
            duration_ms: 255_000,
        }
    }

    #[tokio::test]
    async fn qq_search_retries_title_only_after_an_empty_answer_but_not_after_a_failure() {
        let run = |first: fn() -> AppResult<Vec<QqSearchResult>>, artist: &'static str| async move {
            let queries = std::sync::Mutex::new(Vec::new());
            let found = super::search_qq_candidates("Lemon", artist, |query| {
                let first_call = {
                    let mut queries = queries.lock().unwrap();
                    queries.push(query);
                    queries.len() == 1
                };
                async move {
                    if first_call {
                        first()
                    } else {
                        Ok(vec![qq_hit("title-only")])
                    }
                }
            })
            .await;
            let ids: Vec<String> = found.into_iter().map(|hit| hit.song_mid).collect();
            (ids, queries.into_inner().unwrap())
        };

        assert_eq!(
            run(|| Ok(Vec::new()), "米津玄師").await,
            (
                vec!["title-only".to_owned()],
                vec!["Lemon 米津玄師".to_owned(), "Lemon".to_owned()]
            )
        );
        assert_eq!(
            run(
                || Err(AppError::Api("QQ Music HTTP 429".into())),
                "米津玄師"
            )
            .await,
            (Vec::new(), vec!["Lemon 米津玄師".to_owned()]),
            "第一次搜索失败时不再补搜"
        );
        assert_eq!(
            run(|| Ok(vec![qq_hit("with-artist")]), "米津玄師").await,
            (
                vec!["with-artist".to_owned()],
                vec!["Lemon 米津玄師".to_owned()]
            )
        );
        assert_eq!(
            run(|| Ok(Vec::new()), " ").await,
            (Vec::new(), vec!["Lemon".to_owned()]),
            "没有歌手时只搜一次标题"
        );
    }

    fn texts(lines: Option<Vec<LyricLine>>) -> Option<Vec<String>> {
        lines.map(|lines| lines.into_iter().map(|line| line.text).collect())
    }

    #[test]
    fn youtube_lrclib_plain_text_is_spread_within_the_track() {
        use crate::lyrics::lrclib::LrcLibLyrics;
        let rows: Vec<String> = (0..90).map(|index| format!("row {index}")).collect();
        for plain_recovered in [false, true] {
            let found = LrcLibLyrics {
                track_name: "Signal".into(),
                artist_name: "Artist".into(),
                duration_ms: 180_000,
                synced: None,
                plain: Some(rows.join("\n")),
                plain_recovered,
            };
            let (preferred, recovered) = super::youtube_lrclib_lines(Some(&found), 180_000);
            let lines = preferred.or(recovered).unwrap();
            assert_eq!(lines.len(), 90);
            assert!(
                lines.iter().all(|line| line.start_ms < 180_000),
                "90 行纯文本也要在 180 s 内排完，不能按 3 s 行距排到歌曲结束之后"
            );
            assert_eq!(lines[1].start_ms, 2_000);
        }
    }

    fn lrclib_fixture(
        replies: &[&str],
    ) -> (LrcLibClient, crate::lyrics::external::tests::Requests) {
        let (base, requests, _) = crate::lyrics::external::tests::fixture_server_with_status(
            replies.iter().map(|body| (200, body.to_string())).collect(),
        );
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let client = LrcLibClient::with_transport(
            neri_platform::api::transport::FallbackHttp::new(&http, "lrclib-test"),
        )
        .with_base_url(base);
        (client, requests)
    }

    fn requested_paths(requests: &crate::lyrics::external::tests::Requests) -> Vec<String> {
        requests
            .lock()
            .unwrap()
            .iter()
            .filter_map(|request| {
                let target = request.split_whitespace().nth(1)?;
                Some(target.split('?').next()?.to_owned())
            })
            .collect()
    }

    #[tokio::test]
    async fn an_exact_lrclib_hit_with_only_fallback_text_still_searches_for_synced_lyrics() {
        let collapsed = serde_json::json!({
            "trackName": "Signal", "artistName": "Artist One", "duration": 180,
            "syncedLyrics": "[00:00.00]a\n[00:00.00]b\n[00:00.00]c"
        })
        .to_string();
        let synced = serde_json::json!([{
            "trackName": "Signal", "artistName": "Artist One", "duration": 181,
            "syncedLyrics": "[00:01.00]First\n[01:30.00]Second\n[02:50.00]Third"
        }])
        .to_string();

        let (client, requests) = lrclib_fixture(&[&collapsed, &synced]);
        let (preferred, fallback) =
            super::youtube_lrclib_lookup(&client, "Signal", "Artist One", 180).await;
        assert_eq!(
            texts(preferred),
            Some(vec![
                "First".to_owned(),
                "Second".to_owned(),
                "Third".to_owned()
            ]),
            "精确查询只有恢复文本时，搜索到的同步歌词排在视频自带歌词之前"
        );
        assert_eq!(
            texts(fallback),
            Some(vec!["a".to_owned(), "b".to_owned(), "c".to_owned()])
        );
        assert_eq!(requested_paths(&requests), ["/get", "/search"]);

        let (client, requests) = lrclib_fixture(&[&collapsed, "[]", "[]"]);
        let (preferred, fallback) =
            super::youtube_lrclib_lookup(&client, "Signal", "Artist One", 180).await;
        assert_eq!(texts(preferred), None);
        assert_eq!(
            texts(fallback),
            Some(vec!["a".to_owned(), "b".to_owned(), "c".to_owned()]),
            "搜索没有结果时仍保留精确查询恢复出的文本，排在视频自带歌词之后"
        );
        assert_eq!(requested_paths(&requests), ["/get", "/search", "/search"]);

        let exact = serde_json::json!({
            "trackName": "Signal", "artistName": "Artist One", "duration": 180,
            "syncedLyrics": "[00:01.00]Exact\n[01:30.00]Hit"
        })
        .to_string();
        let (client, requests) = lrclib_fixture(&[&exact, &synced]);
        let (preferred, _) =
            super::youtube_lrclib_lookup(&client, "Signal", "Artist One", 180).await;
        assert_eq!(
            texts(preferred),
            Some(vec!["Exact".to_owned(), "Hit".to_owned()])
        );
        assert_eq!(
            requested_paths(&requests),
            ["/get"],
            "精确查询有同步歌词时不再搜索"
        );
    }

    #[test]
    fn youtube_lrclib_lyrics_keep_recovered_plain_text_after_video_lyrics() {
        use crate::lyrics::lrclib::LrcLibLyrics;
        let found =
            |synced: Option<&str>, plain: Option<&str>, plain_recovered: bool| LrcLibLyrics {
                track_name: "Signal".into(),
                artist_name: "Artist".into(),
                duration_ms: 180_000,
                synced: synced.map(str::to_owned),
                plain: plain.map(str::to_owned),
                plain_recovered,
            };
        let order = |found: Option<&LrcLibLyrics>| {
            let (preferred, recovered) = super::youtube_lrclib_lines(found, 180_000);
            (texts(preferred), texts(recovered))
        };
        assert_eq!(order(None), (None, None));
        assert_eq!(
            order(Some(&found(Some("[00:01.00]synced"), Some("plain"), false))),
            (Some(vec!["synced".to_owned()]), None)
        );
        assert_eq!(
            order(Some(&found(None, Some("one\ntwo"), false))),
            (Some(vec!["one".to_owned(), "two".to_owned()]), None),
            "记录自带的纯文本排在视频自带歌词之前"
        );
        assert_eq!(
            order(Some(&found(None, Some("one\ntwo"), true))),
            (None, Some(vec!["one".to_owned(), "two".to_owned()])),
            "恢复出来的纯文本排在视频自带歌词之后"
        );
        assert_eq!(
            order(Some(&found(
                Some("[00:01.00]intro\n[03:14.00]outro"),
                Some("plain"),
                false
            ))),
            (Some(vec!["intro".to_owned(), "outro".to_owned()]), None),
            "180 s 的歌按 8% 容差允许最后一行落在 194.4 s 以内"
        );
        assert_eq!(
            order(Some(&found(
                Some("[00:01.00]intro\n[05:30.00]outro"),
                Some("one\ntwo"),
                false
            ))),
            (None, Some(vec!["one".to_owned(), "two".to_owned()])),
            "时间轴越过歌曲时长的记录不抢视频自带歌词，纯文本只做最后兜底"
        );
        assert_eq!(
            order(Some(&found(
                Some("[00:01.00]intro\n[05:30.00]outro"),
                None,
                false
            ))),
            (None, None),
            "越界又没有纯文本的记录整条不用"
        );
        assert_eq!(
            order(Some(&found(
                Some("[00:01.00]intro\n[02:50.00]outro\n[03:30.00]作曲：某某"),
                None,
                false
            ))),
            (
                Some(vec![
                    "intro".to_owned(),
                    "outro".to_owned(),
                    "作曲：某某".to_owned()
                ]),
                None
            ),
            "歌曲结束后的制作人员行不算越界，和自动匹配的判断一致"
        );
    }
}
