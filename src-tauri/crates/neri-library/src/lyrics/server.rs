//! 自建服务器曲目的歌词：先用服务器自己的，没有再在线匹配（对齐 Android ServerLyricsResolver）

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use neri_common::error::AppResult;
use neri_model::ServerSongRef;
use neri_platform::api::subsonic::lyrics::{ServerLyrics, TimedLine};
use neri_platform::api::subsonic::{SubsonicClient, SubsonicResult};
use parking_lot::Mutex;

use super::manager::{plain_text_to_lines, LyricsManager};
use super::parser::{self, LyricLine};
use super::{FetchedLyrics, LyricSource};

const MAX_CACHED_SONGS: usize = 32;
const FOUND_AGE: Duration = Duration::from_secs(10 * 60);
/// 没有歌词只记一小会儿：用户可能正在服务器上补歌词
const MISSING_AGE: Duration = Duration::from_secs(60);
/// 最后一行没有下一行可以参照，也不知道歌曲时长时的显示时间
const LAST_LINE_MS: u64 = 5_000;

struct Entry {
    song: ServerSongRef,
    saved_at: Instant,
    lines: Vec<LyricLine>,
}

/// 按最近使用排列，末尾最新
static CACHE: LazyLock<Mutex<Vec<Entry>>> = LazyLock::new(Mutex::default);

fn cached(song: &ServerSongRef) -> Option<Vec<LyricLine>> {
    let mut entries = CACHE.lock();
    entries.retain(|entry| {
        let age = if entry.lines.is_empty() {
            MISSING_AGE
        } else {
            FOUND_AGE
        };
        entry.saved_at.elapsed() < age
    });
    let index = entries.iter().position(|entry| entry.song == *song)?;
    let entry = entries.remove(index);
    let lines = entry.lines.clone();
    entries.push(entry);
    Some(lines)
}

fn remember(song: &ServerSongRef, lines: &[LyricLine]) {
    let mut entries = CACHE.lock();
    entries.retain(|entry| entry.song != *song);
    if entries.len() >= MAX_CACHED_SONGS {
        entries.remove(0);
    }
    entries.push(Entry {
        song: song.clone(),
        saved_at: Instant::now(),
        lines: lines.to_vec(),
    });
}

impl LyricsManager {
    /// `client` 是取客户端的结果：账号被移除时照样可以在线匹配，匹配不到才报告原来的失败
    pub async fn fetch_server_lyrics(
        &self,
        client: SubsonicResult<SubsonicClient>,
        song: &ServerSongRef,
        title: &str,
        artist: &str,
        duration_ms: u64,
    ) -> AppResult<FetchedLyrics> {
        let own = match cached(song) {
            Some(lines) => Ok(lines),
            None => match client {
                Ok(client) => client
                    .lyrics(&song.song_id, artist, title)
                    .await
                    .map(|lyrics| {
                        let lines = server_lines(lyrics, duration_ms);
                        remember(song, &lines);
                        lines
                    }),
                Err(error) => Err(error),
            },
        };
        if let Ok(lines) = &own {
            if !lines.is_empty() {
                return Ok(FetchedLyrics::from(LyricSource::Subsonic, lines.clone()));
            }
        }
        if let Some(matched) = self
            .fetch_matched_external(title, artist, duration_ms)
            .await
        {
            return Ok(matched);
        }
        own.map(|_| FetchedLyrics::default()).map_err(Into::into)
    }
}

fn server_lines(lyrics: ServerLyrics, duration_ms: u64) -> Vec<LyricLine> {
    match lyrics {
        ServerLyrics::Timed(lines) => timed_lines(&lines, duration_ms),
        ServerLyrics::Text(text) => {
            let parsed = parser::parse_auto(&text);
            if parsed.iter().any(|line| !line.text.trim().is_empty()) {
                parsed
            } else {
                plain_text_to_lines(&text, duration_ms)
            }
        }
        ServerLyrics::Plain(text) => plain_text_to_lines(&text, duration_ms),
        ServerLyrics::None => Vec::new(),
    }
}

/// 同一时刻的几行（原文和译文）一起显示到下一个时间点
fn timed_lines(lines: &[TimedLine], duration_ms: u64) -> Vec<LyricLine> {
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let end_ms = lines[index + 1..]
                .iter()
                .map(|next| next.start_ms)
                .find(|start| *start > line.start_ms)
                .or_else(|| (duration_ms > line.start_ms).then_some(duration_ms))
                .unwrap_or(line.start_ms + LAST_LINE_MS);
            LyricLine {
                start_ms: line.start_ms,
                duration_ms: end_ms - line.start_ms,
                text: line.text.clone(),
                translation: None,
                roman: None,
                words: Vec::new(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timed(rows: &[(u64, &str)]) -> ServerLyrics {
        ServerLyrics::Timed(
            rows.iter()
                .map(|(start_ms, text)| TimedLine {
                    start_ms: *start_ms,
                    text: (*text).into(),
                })
                .collect(),
        )
    }

    fn spans(lines: &[LyricLine]) -> Vec<(u64, u64, &str)> {
        lines
            .iter()
            .map(|line| (line.start_ms, line.duration_ms, line.text.as_str()))
            .collect()
    }

    #[test]
    fn structured_lines_last_until_the_next_start() {
        let rows = [(1_000, "a"), (1_000, "译"), (4_000, "b")];
        assert_eq!(
            spans(&server_lines(timed(&rows), 9_000)),
            [
                (1_000, 3_000, "a"),
                (1_000, 3_000, "译"),
                (4_000, 5_000, "b")
            ]
        );
        assert_eq!(
            spans(&server_lines(timed(&[(4_000, "b")]), 0)),
            [(4_000, LAST_LINE_MS, "b")]
        );
    }

    #[test]
    fn legacy_text_is_read_as_lrc_when_it_has_timestamps() {
        let lrc = server_lines(
            ServerLyrics::Text("[00:01.00]one\n[00:03.00]two".into()),
            10_000,
        );
        assert_eq!(
            lrc.iter().map(|line| line.start_ms).collect::<Vec<_>>(),
            [1_000, 3_000]
        );

        let plain = server_lines(ServerLyrics::Text("one\n\ntwo".into()), 10_000);
        assert_eq!(spans(&plain), [(0, 5_000, "one"), (5_000, 5_000, "two")]);
        assert!(server_lines(ServerLyrics::None, 10_000).is_empty());
    }

    #[test]
    fn the_cache_keeps_the_most_recent_songs() {
        let song = |id: usize| ServerSongRef {
            profile_id: "0d9e3c7a-4c52-4c07-9b7e-0a4f6a0f7a11".into(),
            song_id: format!("lyrics-cache-{id}"),
        };
        for id in 0..=MAX_CACHED_SONGS {
            remember(&song(id), &[]);
        }
        assert!(cached(&song(0)).is_none());
        assert!(cached(&song(MAX_CACHED_SONGS)).is_some_and(|lines| lines.is_empty()));
    }
}
