//! 从歌词里挑出唱的行，查好读音，整理成对齐器要的数组

use super::text::{
    bracketed_units, languages, pronounceable, split_units, utf16, Language, ScriptCount,
};
use super::{AlignedLine, Alignment, LyricLine};
use crate::native::{PronunciationTable, SongLyrics, SongTiming};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

const MIN_SUNG_LINES: usize = 2;
/// 超过这个数多半不是歌词；配上最长的音频，原生层也还算得下
const MAX_SYMBOLS: usize = 10_000;
/// 整份歌词的字节数上限，查读音之前先挡住写坏的歌词。翻译写成单独的行时也算在内，正常的歌用不到十分之一
const MAX_TEXT_BYTES: usize = 200_000;
/// 写坏的时间可以大到放不进 i32，原生层相减时还会溢出；一天以后的都当成一天
const LATEST_LINE_MS: i64 = 24 * 60 * 60 * 1_000;
/// 按粤语读得出的字，至少要有按普通话读得出的这么多；表里没有粤语时几乎都读不出
const MIN_CANTONESE_SHARE: f64 = 0.9;

/// 查一行歌词的读音，每个单位一组符号编号，读不出的是空的
pub(super) trait Pronouncer {
    fn pronounce(&self, text: &[u16], unit_ends: &[usize], language: Language) -> Vec<Vec<i32>>;
}

impl Pronouncer for PronunciationTable {
    fn pronounce(&self, text: &[u16], unit_ends: &[usize], language: Language) -> Vec<Vec<i32>> {
        let ends: Vec<i32> = unit_ends.iter().map(|end| *end as i32).collect();
        self.read(text, &ends, language as i32)
    }
}

/// 交给对齐器的全部输入
#[derive(Debug)]
pub(super) struct Plan {
    /// 每一行在歌词里的下标，以及各个字在原文里的终点
    lines: Vec<(usize, Vec<usize>)>,
    symbols: Vec<i32>,
    unit_ends: Vec<i32>,
    line_ends: Vec<i32>,
    /// 歌词自带的行时间；歌词没有时间戳时是空的
    line_start_ms: Vec<i32>,
    /// 括号里的垫词，听不到时可以跳过；每行至少有一个字不是
    asides: Vec<bool>,
    /// 同一份歌词，汉字改按粤语读。从文字分不出唱的是哪种，听过才知道
    pub cantonese: Option<Box<Plan>>,
}

struct ReadLine {
    index: usize,
    unit_ends: Vec<usize>,
    symbols: Vec<Vec<i32>>,
    asides: Vec<bool>,
}

impl Plan {
    /// 没有模型读得出来的歌词时返回 None
    pub(super) fn new(entries: &[LyricLine], pronouncer: &dyn Pronouncer) -> Option<Self> {
        let length: usize = entries
            .iter()
            .map(|line| {
                line.text.len() + line.words.iter().map(|word| word.text.len()).sum::<usize>()
            })
            .sum();
        if length > MAX_TEXT_BYTES {
            return None;
        }
        let timed = has_real_line_times(entries);
        let sung = LineRoles::of(entries, timed).sung;
        let counts: Vec<_> = sung
            .iter()
            .map(|&index| ScriptCount::of(&entries[index].sung_text()))
            .collect();
        let languages = languages(&counts);
        let mandarin: Vec<_> = sung
            .iter()
            .zip(&languages)
            .filter_map(|(&index, &language)| read_line(index, entries, language, pronouncer))
            .collect();
        let cantonese = languages.contains(&Language::Mandarin).then(|| {
            sung.iter()
                .zip(&languages)
                .filter_map(|(&index, &language)| {
                    let language = if language == Language::Mandarin {
                        Language::Cantonese
                    } else {
                        language
                    };
                    read_line(index, entries, language, pronouncer)
                })
                .collect::<Vec<_>>()
        });
        let cantonese = cantonese
            .filter(|lines| covers(lines, &mandarin))
            .and_then(|lines| Self::assemble(lines, entries, timed))
            .map(Box::new);
        Self::assemble(mandarin, entries, timed).map(|plan| Self { cantonese, ..plan })
    }

    fn assemble(lines: Vec<ReadLine>, entries: &[LyricLine], timed: bool) -> Option<Self> {
        let mut plan = Self {
            lines: Vec::with_capacity(lines.len()),
            symbols: Vec::new(),
            unit_ends: Vec::new(),
            line_ends: Vec::new(),
            line_start_ms: Vec::new(),
            asides: Vec::new(),
            cantonese: None,
        };
        for line in lines {
            for symbols in line.symbols {
                plan.symbols.extend(symbols);
                plan.unit_ends.push(plan.symbols.len() as i32);
            }
            plan.line_ends.push(plan.unit_ends.len() as i32);
            plan.asides.extend(line.asides);
            if timed {
                let start = entries[line.index].start_ms.clamp(0, LATEST_LINE_MS);
                plan.line_start_ms.push(start as i32);
            }
            plan.lines.push((line.index, line.unit_ends));
        }
        (plan.lines.len() >= MIN_SUNG_LINES && plan.symbols.len() <= MAX_SYMBOLS).then_some(plan)
    }

    pub(super) fn lyrics(&self) -> SongLyrics<'_> {
        SongLyrics {
            symbols: &self.symbols,
            unit_ends: &self.unit_ends,
            line_ends: &self.line_ends,
            asides: &self.asides,
            line_start_ms: &self.line_start_ms,
        }
    }

    pub(super) fn to_alignment(&self, timing: &SongTiming) -> Alignment {
        let mut from = 0;
        let lines = self
            .lines
            .iter()
            .enumerate()
            .map(|(line, (index, unit_ends))| {
                let to = self.line_ends[line] as usize;
                let range = std::mem::replace(&mut from, to)..to;
                AlignedLine {
                    index: *index,
                    unit_ends: unit_ends.clone(),
                    trusted: timing.trusted[line] && timing.start_ms[range.start] >= 0,
                    start_ms: timing.start_ms[range.clone()].to_vec(),
                    end_ms: timing.end_ms[range].to_vec(),
                }
            })
            .collect();
        Alignment {
            lines,
            offset_ms: timing.offset_ms,
            timed: !self.line_start_ms.is_empty(),
        }
    }
}

/// 按粤语也读得出同样的行，字也没有少多少
fn covers(cantonese: &[ReadLine], mandarin: &[ReadLine]) -> bool {
    let units = |lines: &[ReadLine]| lines.iter().map(|line| line.unit_ends.len()).sum::<usize>();
    cantonese.len() == mandarin.len()
        && cantonese
            .iter()
            .zip(mandarin)
            .all(|(left, right)| left.index == right.index)
        && units(cantonese) as f64 >= MIN_CANTONESE_SHARE * units(mandarin) as f64
}

/// 读不出的字并进前一个字；整行都读不出时返回 None
fn read_line(
    index: usize,
    entries: &[LyricLine],
    language: Language,
    pronouncer: &dyn Pronouncer,
) -> Option<ReadLine> {
    let text = utf16(&entries[index].sung_text());
    let units = split_units(&text);
    let mut read = pronouncer.pronounce(&pronounceable(&text), &units, language);
    read.resize(units.len(), Vec::new());
    let readable: Vec<usize> = (0..units.len())
        .filter(|&unit| !read[unit].is_empty())
        .collect();
    if readable.is_empty() {
        return None;
    }
    let unit_ends = readable
        .iter()
        .skip(1)
        .map(|&next| units[next - 1])
        .chain(std::iter::once(text.len()))
        .collect();
    let bracketed = bracketed_units(&text, &units);
    let mut asides: Vec<bool> = readable.iter().map(|&unit| bracketed[unit]).collect();
    if asides.iter().all(|aside| *aside) {
        // 整行都在括号里时，这一行就是它们
        asides.fill(false);
    }
    Some(ReadLine {
        index,
        unit_ends,
        symbols: readable
            .iter()
            .map(|&unit| std::mem::take(&mut read[unit]))
            .collect(),
        asides,
    })
}

/// 同样的文字和行时间得到同样的值，用来认出以前对齐过的歌词
pub(super) fn fingerprint(entries: &[LyricLine]) -> String {
    let mut digest = Sha256::new();
    for entry in entries {
        digest.update(entry.start_ms.to_string());
        digest.update([0]);
        digest.update(entry.sung_text().as_bytes());
        digest.update([0]);
    }
    hex::encode(&digest.finalize()[..16])
}

/// 行时间是真的，还是按行数均分出来的
///
/// 均分之后可能又去掉了几行制作信息，所以第一行的时间和每个间隔都是最小间隔的整数倍就算均分。
/// 真实的歌词就算行行等长，也不会从 0 开始数得这么整齐
pub(super) fn has_real_line_times(entries: &[LyricLine]) -> bool {
    let gaps: Vec<i64> = entries
        .windows(2)
        .map(|pair| pair[1].start_ms - pair[0].start_ms)
        .collect();
    if gaps.iter().all(|gap| *gap == 0) {
        return false;
    }
    entries.iter().any(|entry| !entry.words.is_empty()) || !evenly_spread(entries, &gaps)
}

fn evenly_spread(entries: &[LyricLine], gaps: &[i64]) -> bool {
    /// 行数比这少时，几个间隔碰巧一样并不稀奇，还要看最后一行的长度
    const MIN_LINES_TO_JUDGE: usize = 4;
    const MIN_INTERVAL_MS: i64 = 500;
    /// LRC 的时间戳只到百分之一秒，一个间隔最多差这么多
    const TIMESTAMP_STEP_MS: i64 = 10;
    let interval = gaps.iter().copied().min().unwrap_or(0);
    if interval < MIN_INTERVAL_MS {
        return false;
    }
    let is_multiple = |value: i64| {
        let count = (value + interval / 2) / interval;
        (value - count * interval).abs() <= (count + 1) * TIMESTAMP_STEP_MS
    };
    let last = &entries[entries.len() - 1];
    std::iter::once(entries[0].start_ms)
        .chain(gaps.iter().copied())
        .all(is_multiple)
        && (entries.len() >= MIN_LINES_TO_JUDGE
            || (last.duration_ms - interval).abs() <= 2 * TIMESTAMP_STEP_MS)
}

/// 歌词里哪些行是唱出来的，哪些只是同一时间的译文
#[derive(Debug, PartialEq)]
pub(super) struct LineRoles {
    pub sung: Vec<usize>,
    /// 译文行的下标 -> 它翻译的那一行
    pub translation_of: BTreeMap<usize, usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LineScript {
    Han,
    Kana,
    Latin,
    Other,
}

/// 方括号里可以带演唱者，圆括号里常常是和声歌词，只认单独的段落名
static SECTION_TAG: LazyLock<regex::Regex> = LazyLock::new(|| {
    const NAMES: &str = "verse|pre-?chorus|post-?chorus|chorus|bridge|intro|outro|hook|refrain|interlude|instrumental|break|solo|主歌|副歌|前奏|间奏|間奏|尾奏|サビ|[ABC]メロ";
    regex::Regex::new(&format!(
        r"(?i)^(?:[\[【](?:{NAMES})(?:[\s\d:：].*)?[\]】]|[(（](?:{NAMES})[\s\d]*[)）])$"
    ))
    .expect("the section pattern is valid")
});

impl LineRoles {
    /// `timed` 为 false 时行时间是编的，不能靠它认译文
    ///
    /// 双语歌词把原文和译文写成时间相同的两行，后一行是译文。只要多数这样的行换了文字，
    /// 就把每一对都当成原文加译文：日文原文偶尔整行都是汉字，单看这一对分不出来。
    /// 有几行的译文会和原文差几秒，配不成对，也要认出来，否则会去音频里找一句没人唱的中文
    pub(super) fn of(entries: &[LyricLine], timed: bool) -> Self {
        let texts: Vec<String> = entries.iter().map(LyricLine::sung_text).collect();
        let lyrics: Vec<usize> = (0..entries.len())
            .filter(|&index| {
                ScriptCount::of(&texts[index]).letters() > 0
                    && !SECTION_TAG.is_match(texts[index].trim())
            })
            .collect();
        let scripts: Vec<LineScript> = texts.iter().map(|text| script_of(text)).collect();
        let pairs = if timed {
            same_time_pairs(entries, &lyrics)
        } else {
            BTreeMap::new()
        };
        let changed: BTreeMap<usize, usize> = pairs
            .iter()
            .filter(|(line, original)| scripts[**line] != scripts[**original])
            .map(|(line, original)| (*line, *original))
            .collect();
        let mut translation_of = if changed.len() * 2 >= pairs.len() {
            pairs
        } else {
            changed
        };
        let stray = stray_translations(&scripts, &lyrics, &translation_of);
        translation_of.extend(stray);
        let sung = lyrics
            .into_iter()
            .filter(|index| {
                !translation_of.contains_key(index) && ScriptCount::of(&texts[*index]).readable()
            })
            .collect();
        Self {
            sung,
            translation_of,
        }
    }
}

/// 和前一行同时开始的行 -> 这一组的第一行
fn same_time_pairs(entries: &[LyricLine], lyrics: &[usize]) -> BTreeMap<usize, usize> {
    let mut pairs = BTreeMap::new();
    for pair in lyrics.windows(2) {
        if entries[pair[0]].start_ms == entries[pair[1]].start_ms {
            let first = pairs.get(&pair[0]).copied().unwrap_or(pair[0]);
            pairs.insert(pair[1], first);
        }
    }
    pairs
}

/// 日文、英文歌配中文译文时，没有译文的一行后面单独跟着一行中文，是它的译文
fn stray_translations(
    scripts: &[LineScript],
    lyrics: &[usize],
    paired: &BTreeMap<usize, usize>,
) -> Vec<(usize, usize)> {
    const MIN_TRANSLATED_LINES: usize = 4;
    const MOSTLY: f64 = 0.8;
    let is_han = |index: usize| scripts[index] == LineScript::Han;
    let han = paired.keys().filter(|index| is_han(**index)).count();
    if paired.len() < MIN_TRANSLATED_LINES || (han as f64) < paired.len() as f64 * MOSTLY {
        return Vec::new();
    }
    let settled: HashSet<usize> = paired.iter().flat_map(|(line, of)| [*line, *of]).collect();
    lyrics
        .windows(2)
        .map(|pair| (pair[0], pair[1]))
        .filter(|(original, line)| !settled.contains(original) && !settled.contains(line))
        .filter(|(original, line)| is_han(*line) && !is_han(*original))
        .map(|(original, line)| (line, original))
        .collect()
}

fn script_of(text: &str) -> LineScript {
    /// 一个汉字大约相当于半个英文词的长度
    const LETTERS_PER_HAN: usize = 2;
    let count = ScriptCount::of(text);
    if count.other * 2 > count.letters() {
        LineScript::Other
    } else if count.kana > 0 {
        LineScript::Kana
    } else if count.han * LETTERS_PER_HAN >= count.word {
        LineScript::Han
    } else {
        LineScript::Latin
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{timed, untimed};
    use super::*;
    use std::cell::RefCell;

    /// 每个字母或汉字一个符号，"谜" 读不出来
    #[derive(Default)]
    struct Letters(RefCell<Vec<(String, Language)>>);

    impl Pronouncer for Letters {
        fn pronounce(&self, text: &[u16], ends: &[usize], language: Language) -> Vec<Vec<i32>> {
            self.0
                .borrow_mut()
                .push((String::from_utf16_lossy(text), language));
            each_unit(text, ends, |unit| {
                unit.chars()
                    .filter(|letter| letter.is_alphabetic() && *letter != '谜')
                    .map(|letter| (letter as i32) % 100 + 1)
                    .collect()
            })
        }
    }

    /// 粤语每个字两个符号，其他语言一个；里面是粤语读不出的字
    struct Bilingual(&'static str);

    impl Pronouncer for Bilingual {
        fn pronounce(&self, text: &[u16], ends: &[usize], language: Language) -> Vec<Vec<i32>> {
            each_unit(text, ends, |unit| {
                let letters: Vec<char> = unit.chars().filter(|c| c.is_alphabetic()).collect();
                if language != Language::Cantonese || letters.iter().all(|c| *c < '\u{3000}') {
                    vec![1; letters.len()]
                } else if letters.iter().any(|c| self.0.contains(*c)) {
                    Vec::new()
                } else {
                    vec![2; letters.len() * 2]
                }
            })
        }
    }

    fn each_unit(text: &[u16], ends: &[usize], read: impl Fn(&str) -> Vec<i32>) -> Vec<Vec<i32>> {
        let mut from = 0;
        ends.iter()
            .map(|&end| {
                read(&String::from_utf16_lossy(
                    &text[std::mem::replace(&mut from, end)..end],
                ))
            })
            .collect()
    }

    #[test]
    fn endless_lyrics_are_refused_before_they_are_read() {
        let letters = Letters::default();
        let endless = "啊".repeat(MAX_TEXT_BYTES / 3);
        let entries = timed(&[(1_000, "你好"), (2_000, &endless), (3_000, "再见")]);
        assert!(Plan::new(&entries, &letters).is_none());
        assert!(letters.0.borrow().is_empty());
    }

    #[test]
    fn the_plan_flattens_symbols_and_remembers_where_each_line_came_from() {
        let letters = Letters::default();
        let entries = timed(&[
            (10_000, "你好，"),
            (12_340, ""),
            (15_000, "big day"),
            (21_000, "再见"),
        ]);
        let plan = Plan::new(&entries, &letters).unwrap();
        let indices: Vec<_> = plan.lines.iter().map(|line| line.0).collect();
        assert_eq!(indices, [0, 2, 3]);
        assert_eq!(plan.unit_ends, [1, 2, 5, 8, 9, 10]);
        assert_eq!(plan.line_ends, [2, 4, 6]);
        assert_eq!(plan.line_start_ms, [10_000, 15_000, 21_000]);
        assert_eq!(plan.symbols.len(), 10);
        assert_eq!(plan.lines[0].1, [1, 3]);
        assert!(letters
            .0
            .borrow()
            .contains(&("big day".into(), Language::English)));
    }

    #[test]
    fn chinese_lyrics_can_also_be_read_in_cantonese() {
        let entries = timed(&[
            (10_000, "海阔天空"),
            (15_200, "oh baby"),
            (21_000, "你共我"),
        ]);
        let plan = Plan::new(&entries, &Bilingual("")).unwrap();
        let cantonese = plan.cantonese.as_ref().unwrap();
        assert_eq!(plan.symbols.len(), 4 + 6 + 3);
        assert_eq!(cantonese.symbols.len(), 8 + 6 + 6);
        assert_eq!(plan.lines, cantonese.lines, "哪一种读法胜出都能直接用");
        assert_eq!(plan.line_start_ms, cantonese.line_start_ms);
        assert!(cantonese.cantonese.is_none());
    }

    #[test]
    fn cantonese_is_only_tried_for_chinese_lyrics_it_can_read() {
        let tried = |lines: &[&str], unknown| {
            Plan::new(&untimed(lines), &Bilingual(unknown))
                .unwrap()
                .cantonese
                .is_some()
        };
        assert!(!tried(&["only words", "big day"], ""));
        assert!(!tried(&["永遠", "君の名は", "さよなら"], ""));
        assert!(!tried(&["你好", "再见"], "你好再见"));
        assert!(!tried(&["你好 baby", "再见 baby"], "你好再见"));
        assert!(
            tried(&["一二三四五六七八九十", "再见"], "五"),
            "偶尔一个生僻字不要紧"
        );
    }

    #[test]
    fn unreadable_characters_join_the_one_before_them() {
        let entries = timed(&[(1_000, "谜我谜谜你"), (5_300, "谜谜"), (9_000, "好的")]);
        let plan = Plan::new(&entries, &Letters::default()).unwrap();
        assert_eq!(plan.lines, [(0, vec![4, 5]), (2, vec![1, 2])]);
        assert_eq!(plan.unit_ends, [1, 2, 3, 4]);
    }

    #[test]
    fn bracketed_words_are_asides_unless_the_whole_line_is_bracketed() {
        let entries = timed(&[
            (1_000, "money on my mind (yeah, yeah)"),
            (5_200, "(skr) 我来了（来了）！"),
            (9_900, "(hey hey)"),
            (13_000, "half (open"),
            (16_300, "谜(谜)好"),
        ]);
        let plan = Plan::new(&entries, &Letters::default()).unwrap();
        let mut from = 0;
        let lines: Vec<&[bool]> = plan
            .line_ends
            .iter()
            .map(|&end| &plan.asides[std::mem::replace(&mut from, end as usize)..end as usize])
            .collect();
        assert_eq!(lines[0], [false, false, false, false, true, true]);
        assert_eq!(lines[1], [true, false, false, false, true, true]);
        assert_eq!(lines[2], [false, false]);
        assert_eq!(lines[3], [false, false]);
        assert_eq!(lines[4], [false]);
    }

    #[test]
    fn lyrics_without_timestamps_carry_no_line_times() {
        let entries = untimed(&["第一句歌词"; 8]);
        let plan = Plan::new(&entries, &Letters::default()).unwrap();
        assert!(plan.line_start_ms.is_empty());
        assert_eq!(plan.lines.len(), 8);
    }

    #[test]
    fn line_times_too_large_for_the_aligner_are_limited() {
        let entries = timed(&[
            (1_000, "你好"),
            (5_000, "你好"),
            (10_700, "你好"),
            (1 << 31, "你好"),
            (i64::MAX / 2, "你好"),
        ]);
        let plan = Plan::new(&entries, &Letters::default()).unwrap();
        assert_eq!(
            plan.line_start_ms,
            [1_000, 5_000, 10_700, 86_400_000, 86_400_000]
        );
    }

    #[test]
    fn nothing_to_align_returns_none() {
        let plan = |entries: &[LyricLine]| Plan::new(entries, &Letters::default());
        assert!(plan(&[]).is_none());
        assert!(plan(&timed(&[(0, "纯音乐，请欣赏")])).is_none());
        assert!(plan(&timed(&[(0, "사랑해"), (3_000, "안녕"), (7_500, "谜")])).is_none());
        let endless: Vec<_> = (0..3_000)
            .map(|index| (index * 1_000 + index % 7 * 90, "一二三四五六七八"))
            .collect();
        assert!(plan(&timed(&endless)).is_none());
    }

    #[test]
    fn a_line_of_the_same_time_in_another_script_is_a_translation() {
        let entries = timed(&[
            (1_000, "君の名は"),
            (1_000, "你的名字"),
            (5_200, "永遠"),
            (5_200, "永远"),
            (9_700, "hello"),
            (9_700, "你好"),
            (12_000, "さよなら"),
        ]);
        let roles = LineRoles::of(&entries, true);
        assert_eq!(roles.sung, [0, 2, 4, 6]);
        assert_eq!(
            roles.translation_of,
            BTreeMap::from([(1, 0), (3, 2), (5, 4)])
        );
        assert!(LineRoles::of(&entries, false).translation_of.is_empty());
    }

    #[test]
    fn a_chinese_line_that_lost_its_pair_translates_the_line_before_it() {
        let pairs = [
            (1_000, "君の名は"),
            (1_000, "你的名字"),
            (5_200, "声がする"),
            (5_200, "听见声音"),
            (9_700, "hello"),
            (9_700, "你好"),
            (12_000, "空を見る"),
            (12_000, "望着天空"),
        ];
        let with = |rest: &[(i64, &str)]| LineRoles::of(&timed(&[&pairs, rest].concat()), true);
        let stray = with(&[
            (15_600, "昨日のこと"),
            (18_850, "昨天的事"),
            (25_270, "さよなら"),
            (25_270, "再见"),
        ]);
        assert_eq!(stray.sung, [0, 2, 4, 6, 8, 10]);
        assert_eq!(stray.translation_of[&9], 8);
        // 前一行已经有译文，这一行汉字就是唱的
        let sung = with(&[(15_600, "永遠"), (18_000, "さよなら"), (18_000, "再见")]);
        assert_eq!(sung.sung, [0, 2, 4, 6, 8, 9]);
    }

    #[test]
    fn lines_sharing_a_time_in_the_same_script_are_all_sung() {
        let entries = timed(&[
            (1_000, "你唱"),
            (1_000, "我和"),
            (5_000, "一起"),
            (5_000, "唱吧"),
            (9_000, "再来"),
        ]);
        assert_eq!(LineRoles::of(&entries, true).sung, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn section_names_are_not_sung_but_bracketed_backing_vocals_are() {
        let entries = timed(&[
            (0, "[Verse 1: Someone]"),
            (1_000, "first line"),
            (3_300, "(Chorus)"),
            (4_000, "（副歌）"),
            (5_000, "(break it down)"),
            (8_800, "【间奏】"),
            (9_900, "[Aメロ]"),
            (12_000, "solo tonight"),
        ]);
        assert_eq!(LineRoles::of(&entries, true).sung, [1, 4, 7]);
    }

    #[test]
    fn times_from_the_aligner_are_split_back_into_lines() {
        let entries = timed(&[(1_000, "你好"), (5_300, "再见")]);
        let plan = Plan::new(&entries, &Letters::default()).unwrap();
        let alignment = plan.to_alignment(&SongTiming {
            start_ms: vec![900, 1_200, -1, -1],
            end_ms: vec![1_200, 1_500, -1, -1],
            confidence: vec![1.0, 1.0],
            trusted: vec![true, true],
            offset_ms: Some(-100),
        });
        assert_eq!(alignment.lines[0].start_ms, [900, 1_200]);
        assert_eq!(alignment.lines[0].end_ms, [1_200, 1_500]);
        assert!(alignment.lines[0].trusted && !alignment.lines[1].trusted);
        assert_eq!((alignment.trusted_lines(), alignment.usable()), (1, true));
    }

    #[test]
    fn the_fingerprint_changes_with_words_and_times() {
        let base = timed(&[(0, "你好"), (1_000, "再见")]);
        let mut longer = base.clone();
        longer[1].duration_ms = 9;
        assert_eq!(fingerprint(&base), fingerprint(&longer));
        for other in [
            [(0, "你好"), (1_010, "再见")],
            [(0, "你好再"), (1_000, "见")],
        ] {
            assert_ne!(fingerprint(&base), fingerprint(&timed(&other)));
        }
        assert_eq!(fingerprint(&[]).len(), 32);
    }

    #[test]
    fn evenly_spread_lines_have_no_real_times() {
        assert!(!has_real_line_times(&untimed(&["词"; 6])));
        assert!(!has_real_line_times(&timed(&[(0, "一"), (0, "二")])));
        assert!(has_real_line_times(&timed(&[
            (0, "一"),
            (4_120, "二"),
            (9_000, "三")
        ])));
    }
}
