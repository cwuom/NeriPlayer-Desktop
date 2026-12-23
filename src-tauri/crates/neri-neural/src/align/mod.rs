//! 歌词逐字对齐：歌词只有整行时间时，把歌听一遍，给每个字标上时间
//!
//! 一首歌只处理一次，结果按「录音 + 歌词内容」存在缓存里。两个小模型各听一遍再互相核对，
//! 四分钟的歌算下来不到一秒，时间主要花在解码上；算完立即释放，不常驻。

mod apply;
mod engine;
mod plan;
mod store;
mod text;

pub use engine::{listen, AlignError, AlignFiles, HeardSong, ReadableLyrics, SongAudio};
pub use store::{AlignmentStore, RecalibratedLyrics, StoredAlignment};

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 与前端 `src/types/track.ts` 的 `LyricWord` 一致
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricWord {
    pub start_ms: i64,
    pub duration_ms: i64,
    #[serde(default)]
    pub text: String,
}

impl LyricWord {
    fn end_ms(&self) -> i64 {
        self.start_ms.saturating_add(self.duration_ms)
    }
}

/// 与前端 `src/types/track.ts` 的 `LyricLine` 一致
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    pub start_ms: i64,
    pub duration_ms: i64,
    #[serde(default)]
    pub words: Vec<LyricWord>,
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roman: Option<String>,
}

impl LyricLine {
    fn end_ms(&self) -> i64 {
        self.start_ms.saturating_add(self.duration_ms)
    }

    /// 逐字歌词以各个字拼起来的为准：界面显示的就是它们，字的位置也要按它算
    fn sung_text(&self) -> String {
        if self.words.iter().all(|word| word.text.is_empty()) {
            return self.text.clone();
        }
        self.words.iter().map(|word| word.text.as_str()).collect()
    }
}

/// 一行里每个字唱的时间，按音频的时间轴；`unit_ends` 是各个字在原文里的终点（UTF-16）
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct AlignedLine {
    index: usize,
    unit_ends: Vec<usize>,
    start_ms: Vec<i32>,
    end_ms: Vec<i32>,
    /// 准到可以逐字显示
    trusted: bool,
}

impl AlignedLine {
    fn onset(&self) -> i64 {
        self.start_ms.first().copied().map_or(0, i64::from)
    }

    fn release(&self) -> i64 {
        self.end_ms.last().copied().map_or(0, i64::from)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Alignment {
    lines: Vec<AlignedLine>,
    /// 歌词自带的时间加上它才是唱的时间；没有自带时间或看不出规律时为空
    offset_ms: Option<i32>,
    /// 歌词原本有没有行时间
    timed: bool,
}

impl Alignment {
    pub fn trusted_lines(&self) -> usize {
        self.lines.iter().filter(|line| line.trusted).count()
    }

    pub fn total_lines(&self) -> usize {
        self.lines.len()
    }

    /// 歌词是不是这首歌的，对齐时已经判断过；这里只排除零星几行碰巧对上的情况
    pub fn usable(&self) -> bool {
        const MIN_TRUSTED_SHARE: f32 = 0.1;
        let trusted = self.trusted_lines();
        trusted > 0 && trusted as f32 >= self.lines.len() as f32 * MIN_TRUSTED_SHARE
    }

    /// 换上逐字时间之后的歌词；`lyric_offset_ms` 是第一次换上时这首歌的歌词偏移
    pub fn apply(&self, lines: &[LyricLine], lyric_offset_ms: i64) -> Vec<LyricLine> {
        apply::apply(lines, self, lyric_offset_ms)
    }

    /// 知道什么时候唱的行。没有时间戳的歌词里，不够准到逐字显示的行，对齐的位置也比平均分布准得多
    fn placed_lines(&self) -> BTreeMap<usize, &AlignedLine> {
        self.lines
            .iter()
            .filter(|line| line.trusted || (!self.timed && line.onset() >= 0))
            .map(|line| (line.index, line))
            .collect()
    }

    /// 存下来的结果与歌词对得上：内容损坏或来自别的版本时不能拿来切分文字
    fn fits(&self, lines: &[LyricLine]) -> bool {
        self.lines.iter().all(|line| {
            let units = line.unit_ends.len();
            units > 0
                && line.start_ms.len() == units
                && line.end_ms.len() == units
                && line.unit_ends.windows(2).all(|pair| pair[0] < pair[1])
                && lines.get(line.index).is_some_and(|entry| {
                    line.unit_ends.last() == Some(&entry.sung_text().encode_utf16().count())
                })
        })
    }
}

/// 两份音频的长度像不像同一段录音，单位毫秒；0 表示不知道，不能据此排除
pub fn same_length(left_ms: u64, right_ms: u64) -> bool {
    /// 编码器各自补的静音、按整秒记的时长都在这以内，另一个版本多半不止
    const TOLERANCE_MS: u64 = 2_000;
    left_ms == 0 || right_ms == 0 || left_ms.abs_diff(right_ms) <= TOLERANCE_MS
}

/// 同样的文字和行时间得到同样的值
pub fn lyric_fingerprint(lines: &[LyricLine]) -> String {
    plan::fingerprint(lines)
}

#[cfg(test)]
mod testing {
    use super::LyricLine;

    /// 每行到下一行开始为止，最后一行 4 秒
    pub(super) fn timed(lines: &[(i64, &str)]) -> Vec<LyricLine> {
        lines
            .iter()
            .enumerate()
            .map(|(index, (start, text))| LyricLine {
                start_ms: *start,
                duration_ms: lines.get(index + 1).map_or(4_000, |next| next.0 - start),
                text: (*text).into(),
                ..LyricLine::default()
            })
            .collect()
    }

    /// 没有时间戳、按行数均分的歌词，每行 20 秒
    pub(super) fn untimed(lines: &[&str]) -> Vec<LyricLine> {
        lines
            .iter()
            .enumerate()
            .map(|(index, text)| LyricLine {
                start_ms: index as i64 * 20_000,
                duration_ms: 20_000,
                text: (*text).into(),
                ..LyricLine::default()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::timed;
    use super::*;

    #[test]
    fn stored_results_must_match_the_lyrics() {
        let lines = timed(&[(0, "你好"), (3_100, "再见")]);
        let line = AlignedLine {
            index: 1,
            unit_ends: vec![1, 2],
            start_ms: vec![0, 1],
            end_ms: vec![1, 2],
            trusted: true,
        };
        let fits = |line: AlignedLine| {
            Alignment {
                lines: vec![line],
                offset_ms: None,
                timed: true,
            }
            .fits(&lines)
        };
        assert!(fits(line.clone()));
        assert!(!fits(AlignedLine {
            index: 2,
            ..line.clone()
        }));
        assert!(!fits(AlignedLine {
            unit_ends: vec![1, 3],
            ..line.clone()
        }));
        assert!(!fits(AlignedLine {
            end_ms: vec![1],
            ..line
        }));
    }

    #[test]
    fn lines_travel_in_the_shape_the_interface_uses() {
        let line: LyricLine = serde_json::from_value(serde_json::json!({
            "startMs": 10, "durationMs": 20, "text": "a", "words": [{"startMs": 10, "durationMs": 5, "text": "a"}],
            "translation": "b"
        }))
        .unwrap();
        assert_eq!(line.words[0].end_ms(), 15);
        let json = serde_json::to_value(&line).unwrap();
        assert_eq!(json["translation"], "b");
        assert!(json.get("roman").is_none());
    }
}
