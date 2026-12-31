//! LRC 一行正文里的时间标记：`<mm:ss.xx>` 逐字，正文中间的 `[mm:ss.xx]` 分句；规则对齐 Android parseLrcTimelineEntries

use super::parser::{LyricLine, LyricWord};
use regex::{Captures, Regex};
use std::sync::OnceLock;

const LAST_LINE_MS: u64 = 5000;

/// 应用自己导出的 LRC 第一行这样开头，后面写着已经从所有时间里减掉的歌词偏移，单位毫秒
pub(super) const EXPORTED_LRC_SHIFT_TAG: &str = "[nerishift:";

/// 分钟、秒、小数三段，兼容网易旧格式的 `mm:ss:ff`
const TIMESTAMP: &str = r"(\d{1,3}):(\d{2})(?:[.:](\d{1,3}))?";

/// 只匹配行首的一个时间标签
pub(super) fn leading_line_tag() -> &'static Regex {
    static TAG: OnceLock<Regex> = OnceLock::new();
    TAG.get_or_init(|| Regex::new(&format!(r"^\[{TIMESTAMP}\]")).unwrap())
}

fn line_tag() -> &'static Regex {
    static TAG: OnceLock<Regex> = OnceLock::new();
    TAG.get_or_init(|| Regex::new(&format!(r"\[{TIMESTAMP}\]")).unwrap())
}

fn word_tag() -> &'static Regex {
    static TAG: OnceLock<Regex> = OnceLock::new();
    TAG.get_or_init(|| Regex::new(&format!("<{TIMESTAMP}>")).unwrap())
}

/// 小数按位数换算：一位是十分之一秒，两位是百分之一秒
pub(super) fn timestamp_ms(captures: &Captures) -> u64 {
    let part = |index: usize| {
        captures
            .get(index)
            .and_then(|value| value.as_str().parse::<u64>().ok())
            .unwrap_or(0)
    };
    let fraction = match captures.get(3).map_or(0, |value| value.len()) {
        1 => part(3) * 100,
        2 => part(3) * 10,
        _ => part(3),
    };
    part(1) * 60_000 + part(2) * 1000 + fraction
}

#[derive(Clone, Copy)]
struct TimedText<'a> {
    text: &'a str,
    start_ms: u64,
    end_ms: Option<u64>,
}

/// 按标记切开：标记前的一段从 `start_ms` 开始，每段到下一个标记为止，最后一段的结束时间未知
fn split_at<'a>(tag: &Regex, text: &'a str, start_ms: u64) -> Vec<TimedText<'a>> {
    let mut pieces = Vec::new();
    let (mut from, mut start_ms) = (0, start_ms);
    for captures in tag.captures_iter(text) {
        let Some(marker) = captures.get(0) else {
            continue;
        };
        let time = timestamp_ms(&captures);
        pieces.push(TimedText {
            text: &text[from..marker.start()],
            start_ms,
            end_ms: Some(time),
        });
        (from, start_ms) = (marker.end(), time);
    }
    pieces.push(TimedText {
        text: &text[from..],
        start_ms,
        end_ms: None,
    });
    pieces
}

fn words_of(phrase: TimedText, is_line_start: bool) -> Vec<TimedText> {
    let mut words = split_at(word_tag(), phrase.text, phrase.start_ms);
    // 只有行首缩进可以丢，句子之间的空白是真实的词间分隔
    if is_line_start && words.len() > 1 && words[0].text.trim().is_empty() {
        words.remove(0);
    }
    words.retain(|word| !word.text.is_empty());
    if let Some(last) = words.last_mut() {
        last.end_ms = last.end_ms.or(phrase.end_ms);
    }
    words
}

/// 去掉行首标签后的正文；`starts` 是行首的全部时间，每个时间各唱一遍同样的内容
pub(super) struct ParsedLine<'a> {
    starts: &'a [u64],
    pieces: Vec<TimedText<'a>>,
    /// 逐字时间按哪个行首时间写的，其余行首时间整行平移；不逐字的行为空
    words_written_for: Option<u64>,
}

/// 一行歌词，结束时间要等全部行排好序才能定
pub(super) struct TimedRow {
    pub start_ms: u64,
    text: String,
    words: Vec<(u64, Option<u64>, String)>,
    end_ms: Option<u64>,
}

impl<'a> ParsedLine<'a> {
    /// `starts` 不能为空
    pub fn new(content: &'a str, starts: &'a [u64]) -> Self {
        let (first, last) = (starts[0], starts[starts.len() - 1]);
        let content = content.trim_end();
        if word_tag().is_match(content) {
            let phrases = split_at(line_tag(), content, first);
            return Self {
                starts,
                pieces: phrases
                    .into_iter()
                    .enumerate()
                    .flat_map(|(index, phrase)| words_of(phrase, index == 0))
                    .collect(),
                words_written_for: Some(first),
            };
        }
        let mut pieces = split_at(line_tag(), content, last);
        if pieces[0].text.trim().is_empty() {
            pieces.remove(0);
        }
        pieces.retain(|piece| !piece.text.is_empty());
        if pieces.len() > 1 {
            return Self {
                starts: &starts[starts.len() - 1..],
                pieces,
                words_written_for: Some(last),
            };
        }
        for piece in &mut pieces {
            piece.text = piece.text.trim();
            piece.end_ms = piece.end_ms.filter(|_| starts.len() == 1);
        }
        Self {
            starts,
            pieces,
            words_written_for: None,
        }
    }

    /// 展开后大约占用的内存
    pub fn expanded_bytes(&self) -> usize {
        let one: usize = self
            .pieces
            .iter()
            .map(|piece| piece.text.len() * 2 + std::mem::size_of::<LyricWord>())
            .sum();
        one.saturating_mul(self.starts.len())
    }

    pub fn rows(&self) -> impl Iterator<Item = TimedRow> + '_ {
        self.starts.iter().map(|&start| self.row(start))
    }

    fn row(&self, start_ms: u64) -> TimedRow {
        let words = match self.words_written_for {
            Some(written_for) => {
                let moved = |time: u64| (time + start_ms).saturating_sub(written_for);
                self.pieces
                    .iter()
                    .map(|word| {
                        let end = word.end_ms.map(moved);
                        (moved(word.start_ms), end, word.text.to_string())
                    })
                    .collect()
            }
            None => Vec::new(),
        };
        TimedRow {
            start_ms,
            text: self.pieces.iter().map(|piece| piece.text).collect(),
            end_ms: self.pieces.last().and_then(|piece| piece.end_ms),
            words,
        }
    }
}

/// `rows` 按开始时间排好，空白行只用来给前一行收尾
pub(super) fn into_lines(rows: Vec<TimedRow>) -> Vec<LyricLine> {
    let mut lines: Vec<LyricLine> = Vec::with_capacity(rows.len());
    let mut next_moment = None;
    let mut next_row: Option<u64> = None;
    let mut next_text: Option<u64> = None;
    for row in rows.into_iter().rev() {
        let start = row.start_ms;
        if next_row.is_some_and(|next| next > start) {
            next_moment = next_row;
        }
        next_row = Some(start);
        if row.text.trim().is_empty() {
            continue;
        }
        let words = finish_words(row.words, next_moment.unwrap_or(start + LAST_LINE_MS));
        let end = words
            .iter()
            .map(|word| word.start_ms + word.duration_ms)
            .max()
            .or(row.end_ms)
            .or(next_text)
            .unwrap_or(start + LAST_LINE_MS);
        next_text = Some(start);
        lines.push(LyricLine {
            start_ms: start,
            duration_ms: end.saturating_sub(start),
            text: row.text,
            translation: None,
            roman: None,
            words,
        });
    }
    lines.reverse();
    lines
}

fn finish_words(words: Vec<(u64, Option<u64>, String)>, line_end: u64) -> Vec<LyricWord> {
    let starts: Vec<u64> = words.iter().map(|word| word.0).collect();
    words
        .into_iter()
        .enumerate()
        .map(|(index, (start_ms, end_ms, text))| {
            let end = end_ms
                .or(starts.get(index + 1).copied())
                .unwrap_or(line_end);
            LyricWord {
                start_ms,
                duration_ms: end.saturating_sub(start_ms),
                text,
            }
        })
        .collect()
}

/// 逐字行后面紧跟的同刻普通行是它的翻译
pub(super) fn fold_translations(lines: Vec<LyricLine>) -> Vec<LyricLine> {
    let mut folded: Vec<LyricLine> = Vec::with_capacity(lines.len());
    for line in lines {
        match folded.last_mut() {
            Some(original)
                if !original.words.is_empty()
                    && original.translation.is_none()
                    && line.words.is_empty()
                    && line.start_ms == original.start_ms
                    && !super::sanitize::is_lyric_credit_metadata_line(&line.text) =>
            {
                original.translation = Some(line.text);
            }
            _ => folded.push(line),
        }
    }
    folded
}

/// 应用导出的 LRC 里，所有时间已经减掉了多少毫秒；不是应用导出的为 0
fn exported_shift_ms(content: &str) -> i64 {
    content
        .split_once(EXPORTED_LRC_SHIFT_TAG)
        .and_then(|(_, rest)| rest.split(']').next())
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

/// 导出的文件按音频的时间写，别的播放器才能直接用。读回来时要加回减掉的那一段，
/// 不然播放时又提前一次，旁边的译文文件也对不上
pub(super) fn restore_exported_shift(lines: &mut [LyricLine], content: &str) {
    let shift = exported_shift_ms(content);
    if shift == 0 {
        return;
    }
    let restore = |start: &mut u64, duration: &mut u64| {
        let end = start.saturating_add(*duration).saturating_add_signed(shift);
        *start = start.saturating_add_signed(shift);
        *duration = end - *start;
    };
    for line in lines {
        restore(&mut line.start_ms, &mut line.duration_ms);
        for word in &mut line.words {
            restore(&mut word.start_ms, &mut word.duration_ms);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::lyrics::parser::{merge_translation, parse_auto, parse_lrc, LyricLine};

    fn shown(lines: &[LyricLine]) -> Vec<(&str, u64, u64)> {
        lines
            .iter()
            .map(|line| {
                (
                    line.text.as_str(),
                    line.start_ms,
                    line.start_ms + line.duration_ms,
                )
            })
            .collect()
    }

    fn words(line: &LyricLine) -> Vec<(&str, u64, u64)> {
        line.words
            .iter()
            .map(|word| {
                (
                    word.text.as_str(),
                    word.start_ms,
                    word.start_ms + word.duration_ms,
                )
            })
            .collect()
    }

    /// 样例取自 Android EnhancedLrcExportTest 的期望输出
    #[test]
    fn lyrics_exported_by_the_phone_keep_their_words() {
        let lines = parse_auto(
            "[00:01.00]<00:01.10>云<00:01.35><00:01.50>和<00:02.00>风<00:02.80>\n[00:04.00]Ordinary line",
        );
        assert_eq!(
            shown(&lines),
            [("云和风", 1000, 2800), ("Ordinary line", 4000, 9000)]
        );
        assert_eq!(
            words(&lines[0]),
            [("云", 1100, 1350), ("和", 1500, 2000), ("风", 2000, 2800)]
        );
        assert!(lines[1].words.is_empty());
    }

    #[test]
    fn the_offset_taken_out_by_the_phone_is_put_back() {
        let later = parse_auto("[nerishift:1000]\n[00:09.00]Hello\n[00:13.00]World");
        assert_eq!(
            shown(&later),
            [("Hello", 10_000, 14_000), ("World", 14_000, 19_000)]
        );

        let earlier = parse_auto("[nerishift:-500]\n[00:00.60]<00:00.60>甲<00:01.50>乙<00:02.10>");
        assert_eq!(shown(&earlier), [("甲乙", 100, 1600)]);
        assert_eq!(words(&earlier[0]), [("甲", 100, 1000), ("乙", 1000, 1600)]);

        let clamped = parse_auto("[nerishift:-500]\n[00:00.20]甲\n[00:02.00]乙");
        assert_eq!(shown(&clamped)[0], ("甲", 0, 1500));
    }

    #[test]
    fn a_translation_beside_an_exported_file_still_lines_up() {
        let mut lines = parse_auto("[nerishift:3000]\n[00:07.00]Hello\n[00:11.00]World");
        merge_translation(&mut lines, "[00:10.00]你好\n[00:14.00]世界");
        assert_eq!(
            lines
                .iter()
                .map(|line| line.translation.as_deref())
                .collect::<Vec<_>>(),
            [Some("你好"), Some("世界")]
        );
    }

    #[test]
    fn files_of_other_players_keep_their_times() {
        for tag in [
            "[offset:500]",
            "[nerishift:]",
            "[nerishift:x]",
            "[nerishift",
        ] {
            let lines = parse_auto(&format!(
                "[ti:Song]\n{tag}\n[00:09.00]Hello\n[00:13.00]World"
            ));
            assert_eq!(
                shown(&lines),
                [("Hello", 9000, 13_000), ("World", 13_000, 18_000)],
                "{tag}"
            );
        }
    }

    #[test]
    fn a_missing_last_tag_ends_the_word_at_the_next_moment() {
        let lines = parse_lrc("[00:01.00]<00:01.00>Hello\n[00:01.00]你好\n[00:03.00]World");
        assert_eq!(
            shown(&lines),
            [("Hello", 1000, 3000), ("World", 3000, 8000)]
        );
        assert_eq!(lines[0].translation.as_deref(), Some("你好"));
        assert_eq!(words(&lines[0]), [("Hello", 1000, 3000)]);

        let ended = parse_lrc("[00:01.00]<00:01.00>Hello\n[00:02.50]");
        assert_eq!(words(&ended[0]), [("Hello", 1000, 2500)]);
        let last = parse_lrc("[00:01.00]<00:01.00>Hello <00:01.50>world");
        assert_eq!(
            words(&last[0]),
            [("Hello ", 1000, 1500), ("world", 1500, 6000)]
        );
    }

    #[test]
    fn a_repeated_line_moves_its_words_along() {
        let lines = parse_lrc("[00:01.00][00:03.00]<00:01.20>Hello<00:01.80> world<00:02.00>");
        assert_eq!(
            shown(&lines),
            [("Hello world", 1000, 2000), ("Hello world", 3000, 4000)]
        );
        assert_eq!(
            words(&lines[1]),
            [("Hello", 3200, 3800), (" world", 3800, 4000)]
        );
    }

    #[test]
    fn line_tags_inside_the_text_split_it_instead_of_showing() {
        let lines = parse_lrc("[00:01.00]<00:01.20>Hello<00:01.80>[00:02.00]World");
        assert_eq!(
            words(&lines[0]),
            [("Hello", 1200, 1800), ("World", 2000, 6000)]
        );
        let lines = parse_lrc("[00:01.00]<00:01.00>Hello[00:02.00] <00:02.00>world");
        assert_eq!(lines[0].text, "Hello world");
        let lines = parse_lrc("[00:01.00]Hello [00:02.00]world[00:03.00]");
        assert_eq!(
            words(&lines[0]),
            [("Hello ", 1000, 2000), ("world", 2000, 3000)]
        );
        let lines = parse_lrc("[00:01.00]Hello[00:02.00]\n[00:05.00]World");
        assert_eq!(shown(&lines)[0], ("Hello", 1000, 2000));
        assert!(lines[0].words.is_empty());
    }

    #[test]
    fn broken_and_empty_word_tags_do_not_hide_or_reverse_lyrics() {
        let lines = parse_lrc("[00:01.00] <00:01.00>Hello<00:0x>");
        assert_eq!(lines[0].text, "Hello<00:0x>");
        let reversed = parse_lrc("[00:05.00]<00:05.00>a<00:04.00>b<00:06.00>");
        assert_eq!(words(&reversed[0]), [("a", 5000, 5000), ("b", 4000, 6000)]);
        assert!(parse_lrc("[00:01.00]<00:01.00><00:02.00>").is_empty());
        assert_eq!(
            parse_lrc("[00:01.00]<00:01.00>[00:02.00]World")[0].text,
            "World"
        );
    }

    #[test]
    fn long_recordings_and_short_fractions_are_read() {
        let lines = parse_lrc("[100:00.5]<100:00.5>a<100:01.250>");
        assert_eq!(shown(&lines), [("a", 6_000_500, 6_001_250)]);
    }

    #[test]
    fn a_credit_after_a_word_timed_line_is_not_its_translation() {
        let lines = parse_lrc("[00:01.00]<00:01.00>Hello<00:02.00>\n[00:01.00]作曲：某人");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].translation, None);
    }

    /// 两个人同时开口，后一行导出时写成一整个词，读回来仍是两行
    #[test]
    fn two_voices_that_start_together_stay_two_lines() {
        let lines = parse_lrc(
            "[00:01.00]<00:01.00>春<00:01.50>风<00:02.00>\n[00:01.00]<00:01.00>一起唱<00:02.40>",
        );
        assert_eq!(
            lines
                .iter()
                .map(|line| (line.text.as_str(), line.translation.as_deref()))
                .collect::<Vec<_>>(),
            [("春风", None), ("一起唱", None)]
        );
    }

    #[test]
    fn a_word_timed_line_repeated_by_thousands_of_timestamps_cannot_exhaust_memory() {
        let bomb = format!(
            "[00:01.00]before\n{}{}",
            "[00:02.00]".repeat(5000),
            "<00:02.00>a".repeat(5000)
        );
        assert_eq!(parse_lrc(&bomb).len(), 1);
    }
}
