mod external;
mod inline_times;
pub mod lrc_export;
pub mod lrc_text;
mod lrclib;
pub mod manager;
pub mod matcher;
pub mod parser;
pub mod sanitize;
mod server;
mod ttml;

use parser::LyricLine;

/// 歌词实际取自哪里；前端按它选默认偏移（对齐 Android LyricSourcePreference）
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LyricSource {
    /// 音频旁的 .lrc/.ttml 文件或内嵌歌词
    Local,
    Netease,
    Qq,
    Lrclib,
    Youtube,
    AmllTtml,
    Kugou,
    /// 自建服务器自带的歌词
    Subsonic,
}

/// 一次歌词获取的结果；没找到时来源为空、没有歌词行
#[derive(Debug, Default, serde::Serialize)]
pub struct FetchedLyrics {
    pub source: Option<LyricSource>,
    pub lines: Vec<LyricLine>,
}

impl FetchedLyrics {
    pub fn from(source: LyricSource, lines: Vec<LyricLine>) -> Self {
        Self {
            source: (!lines.is_empty()).then_some(source),
            lines,
        }
    }
}

/// 按 QQ songmid 取到的歌词：有 AMLL 逐字歌词时只给它，否则是 QQ 原文和翻译
#[derive(Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QqSongLyrics {
    pub lyric: Option<String>,
    pub translated_lyric: Option<String>,
    pub word_timed: FetchedLyrics,
}

impl QqSongLyrics {
    /// 对齐 Android chooseQQMusicLyrics：AMLL 逐字歌词整份替换 QQ 歌词，
    /// QQ 翻译属于另一条时间轴，不跟过去；AMLL 命中时 QQ 取词失败也不影响结果。
    /// AMLL 先去掉制作信息和歌名行再决定：只有署名的 AMLL 结果不能顶掉有正文的 QQ 歌词
    pub fn choose(
        native: neri_common::error::AppResult<(Option<String>, Option<String>)>,
        amll: Vec<LyricLine>,
        title: &str,
        artist: &str,
    ) -> neri_common::error::AppResult<Self> {
        let amll = sanitize::sanitize_matched_lines(amll, title, artist, "");
        if amll.iter().any(|line| !line.text.trim().is_empty()) {
            return Ok(Self {
                word_timed: FetchedLyrics::from(LyricSource::AmllTtml, amll),
                ..Self::default()
            });
        }
        let (lyric, translated_lyric) = native?;
        Ok(Self {
            lyric,
            translated_lyric,
            word_timed: FetchedLyrics::default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetched_lyrics_report_their_source_only_when_found() {
        let lines = parser::parse_lrc("[00:01.00]Hello");
        let json = serde_json::to_value(FetchedLyrics::from(LyricSource::AmllTtml, lines)).unwrap();
        assert_eq!(json["source"], "amll_ttml");
        assert_eq!(json["lines"].as_array().unwrap().len(), 1);
        let empty =
            serde_json::to_value(FetchedLyrics::from(LyricSource::Kugou, Vec::new())).unwrap();
        assert!(empty["source"].is_null(), "没找到歌词时不报来源");
    }

    fn qq_native() -> neri_common::error::AppResult<(Option<String>, Option<String>)> {
        Ok((
            Some("[00:00.00]QQ".to_owned()),
            Some("[00:00.00]翻译".to_owned()),
        ))
    }

    #[test]
    fn amll_replacement_drops_the_translation_from_another_timeline() {
        let chosen = QqSongLyrics::choose(
            qq_native(),
            parser::parse_lrc("[00:00.00]AMLL"),
            "Song",
            "Artist",
        )
        .unwrap();

        assert_eq!(chosen.lyric, None);
        assert_eq!(chosen.translated_lyric, None);
        assert_eq!(chosen.word_timed.source, Some(LyricSource::AmllTtml));
        assert_eq!(chosen.word_timed.lines[0].text, "AMLL");
        let json = serde_json::to_value(&chosen).unwrap();
        assert_eq!(json["wordTimed"]["source"], "amll_ttml");
        assert!(json["translatedLyric"].is_null());
    }

    #[test]
    fn without_amll_the_qq_lyric_and_translation_are_kept() {
        let chosen = QqSongLyrics::choose(qq_native(), Vec::new(), "Song", "Artist").unwrap();

        assert_eq!(chosen.lyric.as_deref(), Some("[00:00.00]QQ"));
        assert_eq!(chosen.translated_lyric.as_deref(), Some("[00:00.00]翻译"));
        assert_eq!(chosen.word_timed.source, None);
        assert!(chosen.word_timed.lines.is_empty());
    }

    #[test]
    fn a_failed_qq_lookup_only_matters_without_amll() {
        let failed = || {
            Err(neri_common::error::AppError::Api(
                "QQ Music HTTP 404".into(),
            ))
        };

        assert!(QqSongLyrics::choose(failed(), Vec::new(), "Song", "Artist").is_err());
        let rescued = QqSongLyrics::choose(
            failed(),
            parser::parse_lrc("[00:00.00]AMLL"),
            "Song",
            "Artist",
        )
        .unwrap();
        assert_eq!(rescued.word_timed.source, Some(LyricSource::AmllTtml));
    }

    #[test]
    fn amll_with_only_credits_does_not_replace_the_qq_lyrics() {
        let credits_only = parser::parse_lrc("[00:00.00]作词：某人\n[00:01.00]作曲：某人");
        let chosen = QqSongLyrics::choose(qq_native(), credits_only, "Song", "Artist").unwrap();
        assert_eq!(chosen.lyric.as_deref(), Some("[00:00.00]QQ"));
        assert_eq!(chosen.translated_lyric.as_deref(), Some("[00:00.00]翻译"));
        assert_eq!(chosen.word_timed.source, None);

        let with_body = parser::parse_lrc("[00:00.00]作词：某人\n[00:01.00]Hello\n[00:03.00]World");
        let chosen = QqSongLyrics::choose(qq_native(), with_body, "Song", "Artist").unwrap();
        assert_eq!(chosen.lyric, None, "有正文的 AMLL 仍整份替换 QQ 歌词");
        assert_eq!(chosen.word_timed.source, Some(LyricSource::AmllTtml));
        assert_eq!(
            chosen
                .word_timed
                .lines
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>(),
            ["Hello", "World"],
            "交给前端的 AMLL 歌词已去掉署名"
        );
    }

    #[tokio::test]
    async fn a_sidecar_next_to_the_audio_is_reported_as_local() {
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("Song.mp3");
        std::fs::write(&audio, b"").unwrap();
        std::fs::write(
            dir.path().join("Song.mp3.lrc"),
            "[00:01.00]Hello\n[00:05.00]World",
        )
        .unwrap();
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let fetched = manager::LyricsManager::new(&http)
            .fetch_lyrics("Song", "Artist", 0, audio.to_str(), None, None, None)
            .await
            .unwrap();
        assert_eq!(fetched.source, Some(LyricSource::Local));
        assert_eq!(fetched.lines.len(), 2);
    }
}
