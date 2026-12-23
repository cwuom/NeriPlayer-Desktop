//! 把对齐结果并回歌词
//!
//! 界面按「播放位置加偏移」查歌词。字要在唱到的那一刻亮，所以写进歌词的时间是唱的时间加上偏移；
//! 之后用户再调偏移，照样整体移动。

use super::plan::LineRoles;
use super::text::{bracketed_units, is_sung, utf16};
use super::{AlignedLine, Alignment, LyricLine, LyricWord};
use std::collections::BTreeMap;

/// 行最多比人声早这么久出现
const MAX_LEAD_MS: i64 = 1_500;
/// 和原生层判断音频剪过一段的门槛相同
const MIN_PASSAGE_GAP_MS: i64 = 2_000;
const PASSAGE_LINES: usize = 3;

type Placed<'a> = BTreeMap<usize, &'a AlignedLine>;

/// `lyric_offset_ms` 是这首歌换上对齐结果时正在用的歌词偏移
///
/// 偏移大于零时，用户习惯歌词比人声早一点出现。行仍然提前亮，但不早于上一行唱完，
/// 否则上一行还没扫完，焦点就被抢走了
pub(super) fn apply(
    entries: &[LyricLine],
    alignment: &Alignment,
    lyric_offset_ms: i64,
) -> Vec<LyricLine> {
    let placed = alignment.placed_lines();
    let shift = i64::from(alignment.offset_ms.unwrap_or(0));
    let expected = if alignment.timed {
        shift_onsets(entries, &placed, alignment.offset_ms)
    } else {
        estimate_onsets(entries, &placed)
    };
    let onsets = in_order(&expected, &placed);
    let lead = lyric_offset_ms
        .min(lyric_offset_ms + shift)
        .clamp(0, MAX_LEAD_MS);
    let moved = move_words(entries, &expected, &onsets);
    let releases: Vec<Option<i64>> = moved
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            placed
                .get(&index)
                .map(|line| line.release())
                .or_else(|| entry.words.last().map(LyricWord::end_ms))
        })
        .collect();
    let starts = show_times(&onsets, &releases, lead);
    let retimed: Vec<LyricLine> = moved
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            let start = starts[index];
            match placed.get(&index).filter(|line| line.trusted) {
                Some(line) => with_words(&entries[index], line, start, lyric_offset_ms),
                None => {
                    let next = starts
                        .get(index + 1)
                        .copied()
                        .unwrap_or_else(|| start.max(entries[index].end_ms()));
                    moved_to(entry, start, next, lyric_offset_ms)
                }
            }
        })
        .collect();
    let translations = LineRoles::of(entries, alignment.timed).translation_of;
    fold_translations(retimed, &translations)
}

/// 没对上的行按歌词自带的时间，加上整体偏移
///
/// 自带逐字时间的歌词，行和字的时间一样准，跟着最近的那行对上的走；从中间断开过的歌词，前后两段才都对得上。
/// 只有行时间时，单独一行可能写错，附近几行都和整体偏移差得远，才说明这里是另一段
fn shift_onsets(entries: &[LyricLine], placed: &Placed, offset_ms: Option<i32>) -> Vec<i64> {
    let known: BTreeMap<usize, i64> = placed
        .iter()
        .map(|(&index, line)| (index, line_shift(line, &entries[index])))
        .collect();
    let nearest = |index: usize, count: usize| -> Vec<i64> {
        let mut near: Vec<_> = known.iter().collect();
        near.sort_by_key(|(known, _)| known.abs_diff(index));
        near.iter().take(count).map(|(_, shift)| **shift).collect()
    };
    let shift_at = |index: usize| -> i64 {
        if !entries[index].words.is_empty() {
            return nearest(index, 1)
                .first()
                .copied()
                .unwrap_or_else(|| i64::from(offset_ms.unwrap_or(0)));
        }
        let Some(song) = offset_ms.map(i64::from) else {
            return 0;
        };
        let mut nearby = nearest(index, PASSAGE_LINES);
        nearby.sort_unstable();
        match nearby.get(PASSAGE_LINES / 2) {
            Some(&middle)
                if nearby.len() == PASSAGE_LINES && (middle - song).abs() >= MIN_PASSAGE_GAP_MS =>
            {
                middle
            }
            _ => song,
        }
    };
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            placed
                .get(&index)
                .map_or_else(|| entry.start_ms + shift_at(index), |line| line.onset())
        })
        .collect()
}

/// 这一行自己错开多少。歌词带逐字时间时看每个字，否则只有行首可以比
///
/// 括号里的垫词没唱出来时，时间是按前后的字估的，不参加比较
fn line_shift(line: &AlignedLine, entry: &LyricLine) -> i64 {
    let text = utf16(&entry.sung_text());
    let first_sung = |from: usize, to: usize| (from..to).find(|&index| is_sung(text[index]));
    let mut written = BTreeMap::new();
    let mut from = 0;
    for word in &entry.words {
        let to = (from + word.text.encode_utf16().count()).min(text.len());
        if let Some(at) = first_sung(from, to) {
            written.entry(at).or_insert(word.start_ms);
        }
        from = to;
    }
    let asides = bracketed_units(&text, &line.unit_ends);
    let all_asides = asides.iter().all(|aside| *aside);
    let mut from = 0;
    let mut shifts = Vec::new();
    for (unit, &end) in line.unit_ends.iter().enumerate() {
        let start = std::mem::replace(&mut from, end);
        if asides[unit] && !all_asides {
            continue;
        }
        // 两边切分的粗细不一样，也不一定把空格和标点放在同一边，只比从同一个字开始的
        if let Some(at) = first_sung(start, end).and_then(|index| written.get(&index)) {
            shifts.push(i64::from(line.start_ms[unit]) - at);
        }
    }
    if shifts.is_empty() {
        return line.onset() - entry.start_ms;
    }
    shifts.sort_unstable();
    let size = shifts.len();
    (shifts[(size - 1) / 2] + shifts[size / 2]) / 2
}

/// 没有时间戳、又没对上的行（作者、段落名之类），在前后两个对上的行之间均匀分布
fn estimate_onsets(entries: &[LyricLine], placed: &Placed) -> Vec<i64> {
    let mut onsets = Vec::with_capacity(entries.len());
    let song_end = entries.last().map_or(0, LyricLine::end_ms);
    let mut from = 0;
    while onsets.len() < entries.len() {
        let index = onsets.len();
        if let Some(known) = placed.get(&index) {
            onsets.push(known.onset());
            from = known.release();
            continue;
        }
        let next = placed.range(index..).next();
        let end = next.map_or(entries.len(), |(end, _)| *end);
        let to = next.map_or(song_end, |(_, line)| line.onset()).max(from);
        let count = (end - index) as i64;
        onsets.extend((0..count).map(|line| from + (to - from) * line / count));
    }
    onsets
}

/// 没对上的行夹在前后两个对上的行之间
fn in_order(onsets: &[i64], placed: &Placed) -> Vec<i64> {
    let mut latest = onsets.to_vec();
    let mut next_known = i64::MAX;
    for index in (0..onsets.len()).rev() {
        next_known = placed.get(&index).map_or(next_known, |line| line.onset());
        latest[index] = onsets[index].min(next_known);
    }
    let mut earliest = 0;
    for (index, onset) in latest.iter_mut().enumerate() {
        *onset = placed
            .get(&index)
            .map_or_else(|| (*onset).max(earliest), |line| line.onset());
        earliest = *onset;
    }
    latest
}

/// 歌词自带的逐字时间挪到唱的时间上；挪完和前后两行的先后对不上，就只按行显示。
/// 尾音不拖进后一行，行时间还没有动
fn move_words(entries: &[LyricLine], expected: &[i64], onsets: &[i64]) -> Vec<LyricLine> {
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let shift = expected[index] - entry.start_ms;
            let earliest = if index == 0 { 0 } else { onsets[index - 1] };
            let latest = onsets.get(index + 1).copied().unwrap_or(i64::MAX);
            let holds = |word: &LyricWord| (earliest..=latest).contains(&(word.start_ms + shift));
            let fits =
                entry.words.first().is_some_and(holds) && entry.words.last().is_some_and(holds);
            let words = if fits {
                entry
                    .words
                    .iter()
                    .map(|word| {
                        let start_ms = word.start_ms + shift;
                        LyricWord {
                            start_ms,
                            duration_ms: (word.end_ms() + shift).min(latest) - start_ms,
                            text: word.text.clone(),
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            };
            LyricLine {
                words,
                ..entry.clone()
            }
        })
        .collect()
}

/// 每一行开始显示的时间，按音频的时间轴；`releases` 是每一行唱完的时间，只按行显示的行不知道
fn show_times(onsets: &[i64], releases: &[Option<i64>], lead: i64) -> Vec<i64> {
    let mut previous_start = 0;
    let mut previous_release = 0;
    onsets
        .iter()
        .zip(releases)
        .map(|(&onset, release)| {
            previous_start = previous_start.max(onset.min((onset - lead).max(previous_release)));
            previous_release = previous_release.max(release.unwrap_or(previous_start));
            previous_start
        })
        .collect()
}

fn with_words(entry: &LyricLine, line: &AlignedLine, show_at: i64, offset_ms: i64) -> LyricLine {
    let text = utf16(&entry.sung_text());
    let mut from = 0;
    let words: Vec<LyricWord> = line
        .unit_ends
        .iter()
        .enumerate()
        .map(|(unit, &end)| {
            let start_ms = (i64::from(line.start_ms[unit]) + offset_ms).max(0);
            let end_ms = (i64::from(line.end_ms[unit]) + offset_ms).max(start_ms);
            LyricWord {
                start_ms,
                duration_ms: end_ms - start_ms,
                text: String::from_utf16_lossy(&text[std::mem::replace(&mut from, end)..end]),
            }
        })
        .collect();
    let start_ms = (show_at + offset_ms).max(0);
    let end_ms = words
        .last()
        .map_or(start_ms, LyricWord::end_ms)
        .max(start_ms);
    LyricLine {
        start_ms,
        duration_ms: end_ms - start_ms,
        words,
        ..entry.clone()
    }
}

fn moved_to(entry: LyricLine, show_at: i64, next_show_at: i64, offset_ms: i64) -> LyricLine {
    let words: Vec<LyricWord> = entry
        .words
        .into_iter()
        .map(|word| {
            let start_ms = (word.start_ms + offset_ms).max(0);
            LyricWord {
                start_ms,
                duration_ms: (word.start_ms + word.duration_ms + offset_ms).max(start_ms)
                    - start_ms,
                text: word.text,
            }
        })
        .collect();
    let first = words.first().map_or(i64::MAX, |word| word.start_ms);
    let start_ms = (show_at + offset_ms).max(0).min(first);
    let end_ms = words
        .last()
        .map_or(next_show_at + offset_ms, LyricWord::end_ms)
        .max(start_ms);
    LyricLine {
        start_ms,
        duration_ms: end_ms - start_ms,
        words,
        ..entry
    }
}

/// 译文并进逐字的那一行，和带逐字时间的歌词文件一样显示；原文没有逐字时间时保持两行，由界面合并。
/// 歌词里已经给了译文的，以它为准
fn fold_translations(
    retimed: Vec<LyricLine>,
    translation_of: &BTreeMap<usize, usize>,
) -> Vec<LyricLine> {
    let folded = |index: &usize| {
        translation_of
            .get(index)
            .is_some_and(|original| !retimed[*original].words.is_empty())
    };
    let mut lines = Vec::with_capacity(retimed.len());
    for (index, entry) in retimed.iter().enumerate() {
        if folded(&index) {
            continue;
        }
        let mut entry = entry.clone();
        let translated = entry
            .translation
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty());
        if !translated {
            let texts: Vec<String> = translation_of
                .iter()
                .filter(|(line, original)| **original == index && folded(line))
                .map(|(line, _)| retimed[*line].sung_text())
                .collect();
            if !texts.is_empty() {
                entry.translation = Some(texts.join("\n"));
            }
        }
        if let Some(original) = translation_of.get(&index) {
            let end_ms = entry.end_ms();
            entry.start_ms = retimed[*original].start_ms;
            entry.duration_ms = (end_ms - entry.start_ms).max(0);
        }
        lines.push(entry);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::super::testing::{timed, untimed};
    use super::*;

    /// 从 start 开始，每个字唱 300 毫秒
    fn sung(index: usize, text: &str, start: i32, trusted: bool) -> AlignedLine {
        let units = text.encode_utf16().count();
        AlignedLine {
            index,
            unit_ends: (1..=units).collect(),
            start_ms: (0..units as i32).map(|unit| start + unit * 300).collect(),
            end_ms: (1..=units as i32).map(|unit| start + unit * 300).collect(),
            trusted,
        }
    }

    fn alignment(lines: Vec<AlignedLine>, offset_ms: i32) -> Alignment {
        Alignment {
            lines,
            offset_ms: Some(offset_ms),
            timed: true,
        }
    }

    fn starts(lines: &[LyricLine]) -> Vec<i64> {
        lines.iter().map(|line| line.start_ms).collect()
    }

    fn word_starts(line: &LyricLine) -> Vec<i64> {
        line.words.iter().map(|word| word.start_ms).collect()
    }

    /// 每行两个词，第一个一个字，时间相对行首
    fn with_own_words(lines: &[(i64, &str)], words: &[(i64, i64, &str)]) -> Vec<LyricLine> {
        let mut entries = timed(lines);
        for entry in &mut entries {
            entry.words = words
                .iter()
                .map(|(start, duration, text)| LyricWord {
                    start_ms: entry.start_ms + start,
                    duration_ms: *duration,
                    text: (*text).into(),
                })
                .collect();
        }
        entries
    }

    #[test]
    fn words_follow_the_singing_and_the_line_may_appear_earlier() {
        let entries = timed(&[(10_000, "你好吗"), (15_000, "我很好")]);
        let aligned = apply(
            &entries,
            &alignment(
                vec![
                    sung(0, "你好吗", 10_100, true),
                    sung(1, "我很好", 14_900, true),
                ],
                0,
            ),
            1_000,
        );
        // 界面用播放位置加偏移查歌词，11100 正好在唱到 10100 时点亮
        assert_eq!(word_starts(&aligned[0]), [11_100, 11_400, 11_700]);
        assert_eq!(aligned[0].words[1].text, "好");
        assert_eq!((aligned[0].start_ms, aligned[0].end_ms()), (10_100, 12_000));
    }

    #[test]
    fn a_line_never_takes_over_before_the_previous_one_is_finished() {
        let entries = timed(&[(10_000, "你好吗"), (11_000, "我很好")]);
        let aligned = apply(
            &entries,
            &alignment(
                vec![
                    sung(0, "你好吗", 10_000, true),
                    sung(1, "我很好", 11_200, true),
                ],
                0,
            ),
            1_000,
        );
        assert_eq!(
            aligned[0].words.last().unwrap().end_ms(),
            aligned[1].start_ms
        );
        assert!(aligned[1].start_ms <= aligned[1].words[0].start_ms);
    }

    #[test]
    fn lines_that_were_not_matched_move_with_the_rest_and_stay_in_order() {
        let entries = timed(&[
            (8_000, "你"),
            (12_000, "听不清"),
            (20_000, "我"),
            (24_000, "他"),
        ]);
        let aligned = apply(
            &entries,
            &alignment(
                vec![
                    sung(0, "你", 10_000, true),
                    sung(1, "听不清", 3_000, false),
                    sung(2, "我", 13_500, true),
                    sung(3, "他", 26_000, true),
                ],
                2_000,
            ),
            0,
        );
        assert!(aligned[1].words.is_empty());
        // 本来该在 14000，后一行 13500 就唱了，不能排到它后面
        assert_eq!(starts(&aligned), [10_000, 13_500, 13_500, 26_000]);
    }

    #[test]
    fn an_unmatched_line_keeps_its_own_words_and_moves_with_the_closest_matched_one() {
        let entries = with_own_words(
            &[(8_000, "你啊啊"), (12_000, "听不清"), (20_000, "我啊啊")],
            &[(0, 400, "听"), (400, 600, "不清")],
        );
        // 中间断开过，前面晚半秒，后面晚五秒
        let aligned = apply(
            &entries,
            &alignment(
                vec![
                    sung(0, "你", 8_500, true),
                    sung(1, "听不清", 3_000, false),
                    sung(2, "我", 25_000, true),
                ],
                5_000,
            ),
            100,
        );
        assert_eq!(word_starts(&aligned[1]), [12_600, 13_000]);
        assert_eq!((aligned[1].start_ms, aligned[1].end_ms()), (12_500, 13_600));
        assert_eq!(word_starts(&aligned[2]), [25_100]);
    }

    #[test]
    fn words_that_would_contradict_the_matched_lines_around_them_are_not_shown() {
        let entries = with_own_words(
            &[(8_000, "你"), (12_000, "听不清"), (20_000, "我")],
            &[(0, 400, "听"), (400, 600, "不清")],
        );
        let unmatched = |before, after| {
            apply(
                &entries,
                &alignment(
                    vec![sung(0, "你", before, true), sung(2, "我", after, true)],
                    0,
                ),
                0,
            )
            .swap_remove(1)
        };
        let late = unmatched(13_000, 14_000);
        assert!(late.words.is_empty());
        assert_eq!(late.start_ms, 14_000);
        // 第一个字还来得及，第二个字 17400 才唱，后一行 17200 已经开始了
        assert!(unmatched(13_000, 17_200).words.is_empty());
        let fits = unmatched(13_000, 24_000);
        assert_eq!(word_starts(&fits), [17_000, 17_400]);
        assert_eq!(fits.start_ms, 17_000);
    }

    #[test]
    fn kept_words_end_before_the_next_line_is_sung() {
        let entries = with_own_words(
            &[(8_000, "你"), (12_000, "听不清"), (20_000, "我")],
            &[(0, 400, "听"), (400, 3_600, "不清")],
        );
        let aligned = apply(
            &entries,
            &alignment(
                vec![sung(0, "你", 8_000, true), sung(2, "我", 14_000, true)],
                0,
            ),
            200,
        );
        assert_eq!(word_starts(&aligned[1]), [12_200, 12_600]);
        assert_eq!(aligned[1].end_ms(), 14_200);
        // 后一行本来可以提前 200 毫秒出现，但前一行还没唱完
        assert_eq!(aligned[2].start_ms, 14_200);
    }

    #[test]
    fn an_unmatched_line_moves_with_its_part_of_the_song_when_the_recording_was_cut() {
        // 前六行偏移是零，后四行早了二十秒；最后一行没听清
        let lines: Vec<_> = (1..=10).map(|line| (line * 10_000, "词")).collect();
        let entries = timed(&lines);
        let shown = |matched: &[usize], line: usize| {
            let placed = matched
                .iter()
                .map(|&index| {
                    let start = (index as i32 + 1) * 10_000 - if index < 6 { 0 } else { 20_000 };
                    sung(index, "词", start, true)
                })
                .collect();
            apply(&entries, &alignment(placed, 0), 0)[line].start_ms
        };
        assert_eq!(shown(&[0, 1, 2, 3, 4, 5, 6, 7, 8], 9), 80_000);
        // 只有一行这样，多半是那一行自己写错了
        assert_eq!(shown(&[0, 1, 2, 3, 4, 5, 8], 9), 100_000);
        assert_eq!(shown(&[0, 1, 3, 4], 2), 30_000);
    }

    #[test]
    fn untimed_lines_spread_between_the_ones_that_were_found() {
        let entries = untimed(&["词"; 5]);
        let found = Alignment {
            lines: vec![sung(1, "词", 30_000, true), sung(3, "词", 50_300, true)],
            offset_ms: None,
            timed: false,
        };
        let aligned = apply(&entries, &found, 0);
        assert_eq!(starts(&aligned), [0, 30_000, 30_300, 50_300, 50_600]);
        assert_eq!(aligned[4].end_ms(), 100_000);
        let worded: Vec<_> = aligned.iter().map(|line| !line.words.is_empty()).collect();
        assert_eq!(worded, [false, true, false, true, false]);
    }

    #[test]
    fn an_untimed_line_too_unclear_for_words_still_appears_where_it_was_heard() {
        let found = Alignment {
            lines: vec![
                sung(0, "词", 5_000, true),
                sung(1, "词", 8_200, false),
                sung(2, "词", 30_000, true),
            ],
            offset_ms: None,
            timed: false,
        };
        let aligned = apply(&untimed(&["词"; 3]), &found, 0);
        assert_eq!(starts(&aligned), [5_000, 8_200, 30_000]);
        assert!(aligned[1].words.is_empty());
    }

    #[test]
    fn a_translation_on_its_own_line_joins_the_sung_line() {
        let entries = timed(&[
            (1_000, "さよなら"),
            (1_000, "再见"),
            (5_000, "またね"),
            (5_000, "下次见"),
            (9_000, "ね"),
        ]);
        let aligned = apply(
            &entries,
            &alignment(
                vec![
                    sung(0, "さよなら", 1_500, true),
                    sung(2, "またね", 0, false),
                    sung(4, "ね", 9_500, true),
                ],
                500,
            ),
            0,
        );
        let texts: Vec<_> = aligned.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, ["さよなら", "またね", "下次见", "ね"]);
        assert_eq!(aligned[0].translation.as_deref(), Some("再见"));
        // 没有逐字时间的仍是时间相同的两行，界面会合并显示
        assert_eq!(starts(&aligned)[1..3], [5_500, 5_500]);
    }

    #[test]
    fn a_translation_the_lyrics_already_carry_is_kept() {
        let mut entries = timed(&[(1_000, "さよなら"), (1_000, "再见"), (5_000, "またね")]);
        entries[0].translation = Some("别了".into());
        let aligned = apply(
            &entries,
            &alignment(
                vec![
                    sung(0, "さよなら", 1_500, true),
                    sung(2, "またね", 5_500, true),
                ],
                500,
            ),
            0,
        );
        assert_eq!(aligned.len(), 2);
        assert_eq!(aligned[0].translation.as_deref(), Some("别了"));
    }

    #[test]
    fn times_before_the_song_starts_are_clamped() {
        let aligned = apply(
            &timed(&[(0, "你"), (5_000, "我")]),
            &alignment(
                vec![sung(0, "你", 100, true), sung(1, "我", 5_000, true)],
                0,
            ),
            -500,
        );
        assert_eq!((aligned[0].start_ms, aligned[0].words[0].start_ms), (0, 0));
        assert!(aligned.iter().all(|line| line.duration_ms >= 0));
    }

    #[test]
    fn a_stray_matched_line_is_not_enough_to_change_the_lyrics() {
        let matched = |count: usize| {
            alignment(
                (0..20)
                    .map(|index| sung(index, "词", index as i32 * 1_000, index < count))
                    .collect(),
                0,
            )
            .usable()
        };
        assert!(!matched(0) && !matched(1) && matched(2));
    }
}
