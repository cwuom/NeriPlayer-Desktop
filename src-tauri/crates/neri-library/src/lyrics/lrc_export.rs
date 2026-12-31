//! 整首歌词导出成别的播放器也能放的逐字 LRC，与 Android toEnhancedLrcText 写出的内容相同

use super::inline_times::EXPORTED_LRC_SHIFT_TAG;
use super::lrc_text::make_lrc_timestamp;
use super::parser::LyricLine;
use std::path::Path;

/// 播放时按“进度 + 偏移”找歌词，文件里则写音频本身的时间。第一行记下减掉了多少，读回来时再加上
pub fn to_enhanced_lrc(lines: &[LyricLine], offset_ms: i64) -> String {
    let timestamp =
        |ms: u64| make_lrc_timestamp(ms.saturating_add_signed(offset_ms.saturating_neg()));
    let mut rows = Vec::with_capacity(lines.len() + 1);
    if offset_ms != 0 {
        rows.push(format!("{EXPORTED_LRC_SHIFT_TAG}{offset_ms}]"));
    }
    let mut timed_start = None;
    for line in lines {
        let start = timestamp(line.start_ms);
        let mut row = format!("[{start}]");
        let mut words: Vec<(u64, u64, &str)> = line
            .words
            .iter()
            .filter(|word| !word.text.is_empty())
            .map(|word| (word.start_ms, word.duration_ms, word.text.as_str()))
            .collect();
        let is_blank = if words.is_empty() {
            line.text.trim().is_empty()
        } else {
            words.iter().all(|word| word.2.trim().is_empty())
        };
        if is_blank {
            rows.push(row);
            continue;
        }
        // 逐字行后面同一时刻的普通行，读回来会被当成它的译文，所以整行写成一个字
        if words.is_empty() && timed_start.as_ref() == Some(&start) {
            words.push((line.start_ms, line.duration_ms, &line.text));
        }
        if words.is_empty() {
            row.push_str(&single_line(&line.text));
            timed_start = None;
        } else {
            push_words(&mut row, &words, timestamp);
            timed_start = Some(start);
        }
        rows.push(row);
    }
    rows.join("\n")
}

fn push_words(row: &mut String, words: &[(u64, u64, &str)], timestamp: impl Fn(u64) -> String) {
    let mut previous_end = None;
    for (start_ms, duration_ms, text) in words {
        let onset = timestamp(*start_ms);
        if previous_end.as_ref() != Some(&onset) {
            row.push_str(&format!("<{onset}>"));
        }
        let end = timestamp(start_ms.saturating_add(*duration_ms));
        row.push_str(&format!("{}<{end}>", single_line(text)));
        previous_end = Some(end);
    }
}

fn single_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

/// 先写好旁边的临时文件再换上去，写到一半失败时原来的同名文件还在
pub fn save_enhanced_lrc(path: &Path, lines: &[LyricLine], offset_ms: i64) -> std::io::Result<()> {
    neri_common::fsutil::atomic_write(path, to_enhanced_lrc(lines, offset_ms))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lyrics::lrc_text::build_translation_lrc_text;
    use crate::lyrics::parser::{merge_translation, parse_auto, LyricWord};

    fn line(text: &str, start_ms: u64, end_ms: u64, words: &[(&str, u64, u64)]) -> LyricLine {
        LyricLine {
            start_ms,
            duration_ms: end_ms - start_ms,
            text: text.into(),
            translation: None,
            roman: None,
            words: words
                .iter()
                .map(|(text, start_ms, end_ms)| LyricWord {
                    start_ms: *start_ms,
                    duration_ms: end_ms - start_ms,
                    text: (*text).into(),
                })
                .collect(),
        }
    }

    type Shown = (String, u64, Option<String>, Vec<(String, u64, u64)>);

    /// 不比较普通行的时长：文件里没有写，读回来时按下一行推算
    fn shown(lines: &[LyricLine]) -> Vec<Shown> {
        lines
            .iter()
            .map(|line| {
                let words = line
                    .words
                    .iter()
                    .map(|word| (word.text.clone(), word.start_ms, word.duration_ms));
                (
                    line.text.clone(),
                    line.start_ms,
                    line.translation.clone(),
                    words.collect(),
                )
            })
            .collect()
    }

    /// 输入和期望输出都取自 Android EnhancedLrcExportTest，两端导出的文件必须逐字节相同
    #[test]
    fn writes_the_same_file_as_android() {
        let mut translated = line(
            "云和风",
            1000,
            2800,
            &[("云", 1100, 1350), ("和", 1500, 2000), ("风", 2000, 2800)],
        );
        translated.translation = Some("not exported".into());
        let two_words = line("甲乙", 100, 1600, &[("甲", 100, 1000), ("乙", 1000, 1600)]);
        let cases = [
            (
                vec![translated, line("Ordinary line", 4000, 5000, &[])],
                0,
                "[00:01.00]<00:01.10>云<00:01.35><00:01.50>和<00:02.00>风<00:02.80>\n[00:04.00]Ordinary line",
            ),
            (
                vec![two_words.clone()],
                500,
                "[nerishift:500]\n[00:00.00]<00:00.00>甲<00:00.50>乙<00:01.10>",
            ),
            (
                vec![two_words],
                -500,
                "[nerishift:-500]\n[00:00.60]<00:00.60>甲<00:01.50>乙<00:02.10>",
            ),
            (
                vec![
                    line("甲", 200, 600, &[("甲", 200, 600)]),
                    line("", 650, 650, &[]),
                    line("乙", 700, 3000, &[]),
                ],
                1000,
                "[nerishift:1000]\n[00:00.00]<00:00.00>甲<00:00.00>\n[00:00.00]\n[00:00.00]<00:00.00>乙<00:02.00>",
            ),
            (
                vec![line(
                    "🌱 A",
                    60123,
                    62000,
                    &[("🌱", 60123, 61000), (" A", 61000, 62000)],
                )],
                0,
                "[01:00.12]<01:00.12>🌱<01:01.00> A<01:02.00>",
            ),
            (vec![line("a\nb", 62349, 64000, &[])], 0, "[01:02.34]a b"),
            (vec![line(" ", 3000, 3500, &[(" ", 3000, 3500)])], 0, "[00:03.00]"),
        ];
        for (lines, offset, expected) in cases {
            assert_eq!(to_enhanced_lrc(&lines, offset), expected);
        }
    }

    #[test]
    fn an_exported_song_reads_back_the_same_at_any_offset() {
        let mut lines = vec![
            line(
                "云和",
                10_000,
                11_500,
                &[("云", 10_000, 10_700), ("和", 10_900, 11_500)],
            ),
            line("Hello world", 14_000, 15_000, &[]),
            line(
                "春风 吹",
                20_000,
                21_500,
                &[("春风 ", 20_000, 21_000), ("吹", 21_000, 21_500)],
            ),
        ];
        for (line, translation) in lines.iter_mut().zip(["Cloud", "你好", "Spring wind"]) {
            line.translation = Some(translation.into());
        }
        let translations = build_translation_lrc_text(&lines).unwrap();
        for offset in [1000, 0, -700] {
            let exported = to_enhanced_lrc(&lines, offset);
            let mut reloaded = parse_auto(&exported);
            assert!(reloaded.iter().all(|line| line.translation.is_none()));
            assert_eq!(to_enhanced_lrc(&reloaded, offset), exported);
            // 译文和 Android 一样另存，时间要对得上才能并回来
            merge_translation(&mut reloaded, &translations);
            assert_eq!(shown(&reloaded), shown(&lines), "{offset}");
        }
    }

    #[test]
    fn voices_that_start_together_stay_separate_lines() {
        let lead = line(
            "春风",
            1000,
            2000,
            &[("春", 1000, 1500), ("风", 1500, 2000)],
        );
        let both = line("一起唱", 1000, 2400, &[]);
        let reloaded = parse_auto(&to_enhanced_lrc(&[lead, both.clone(), both], 0));
        assert_eq!(
            reloaded
                .iter()
                .map(|line| (line.text.as_str(), line.translation.as_deref()))
                .collect::<Vec<_>>(),
            [("春风", None), ("一起唱", None), ("一起唱", None)]
        );
    }

    #[test]
    fn saving_replaces_a_file_as_utf8_and_a_failure_leaves_it_alone() {
        let root = tempfile::tempdir().unwrap();
        let lines = [line("云", 1000, 2000, &[])];
        let path = root.path().join("歌.lrc");
        std::fs::write(&path, "old, and much longer than the new lyrics").unwrap();
        save_enhanced_lrc(&path, &lines, 0).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), "[00:01.00]云".as_bytes());

        // 目标是非空目录时换不上去
        let blocked = root.path().join("blocked.lrc");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("kept"), "kept").unwrap();
        assert!(save_enhanced_lrc(&blocked, &lines, 0).is_err());
        assert_eq!(std::fs::read(blocked.join("kept")).unwrap(), b"kept");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 2);
    }
}
