//! 把歌词拆成逐个点亮的字，并判断每行按哪种语言读
//!
//! 位置一律按 UTF-16 计：界面用 JavaScript 字符串，C++ 的读音表也按它查。

use unicode_normalization::UnicodeNormalization;

/// 对齐模型认识的语言；决定汉字按哪种语言读，编号与原生层一致
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub(super) enum Language {
    Mandarin = 0,
    English = 1,
    Japanese = 2,
    Cantonese = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Han,
    Kana,
    /// 拉丁字母、数字和撇号，连在一起是一个词
    Word,
    /// 其他文字，模型读不出来
    OtherLetter,
    /// 左括号和左引号，跟着后面的字走
    Opening,
    /// 空格、标点和符号，跟着前面的字走
    Trailing,
}

const SMALL_KANA: &str = "ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮヵー";
const OPENING: &str = "([{（［｛｟〈《「『【〔〖〘〚〝｢“‘„‚«‹‛‟⁽₍〈❨❪❬❮❰❲❴⟦⟨⟪";
const HAN_MARKS: &str = "々〆";
const APOSTROPHES: &str = "'’";
/// 全角 ASCII 与半角之间的距离
const FULLWIDTH_SHIFT: u16 = 0xFEE0;

fn is_latin_letter(character: char) -> bool {
    character.is_alphabetic()
        && matches!(character as u32,
            0x41..=0x5A | 0x61..=0x7A | 0xAA | 0xBA | 0xC0..=0x2B8 | 0x2E0..=0x2E4
            | 0x1D00..=0x1D25 | 0x1D2C..=0x1D5C | 0x1D62..=0x1D65 | 0x1D6B..=0x1D77
            | 0x1D79..=0x1DBE | 0x1E00..=0x1EFF | 0x2071 | 0x207F | 0x2090..=0x209C
            | 0x212A..=0x212B | 0x2C60..=0x2C7F | 0xA722..=0xA787 | 0xA78B..=0xA7FF
            | 0xAB30..=0xAB64 | 0xFB00..=0xFB06 | 0xFF21..=0xFF3A | 0xFF41..=0xFF5A)
}

fn is_digit(character: char) -> bool {
    character.is_ascii_digit() || matches!(character, '０'..='９')
}

fn kind_of(unit: u16) -> Kind {
    let Some(character) = char::from_u32(u32::from(unit)) else {
        // 代理对：基本平面以外的字模型读不出来，跟着前面的字走
        return Kind::Trailing;
    };
    if matches!(character, '\u{3400}'..='\u{9FFF}') || HAN_MARKS.contains(character) {
        Kind::Han
    } else if matches!(character, 'ぁ'..='ゖ' | 'ァ'..='ヺ' | 'ー') {
        Kind::Kana
    } else if APOSTROPHES.contains(character) || is_digit(character) || is_latin_letter(character) {
        Kind::Word
    } else if character.is_alphabetic() {
        Kind::OtherLetter
    } else if OPENING.contains(character) {
        Kind::Opening
    } else {
        Kind::Trailing
    }
}

/// 能唱的字：字母、数字和文字，不含标点与空格
pub(super) fn is_sung(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(|character| {
        (character.is_alphabetic() || is_digit(character)) && !APOSTROPHES.contains(character)
    })
}

pub(super) fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// 返回每个单位在原文里的终点；所有单位首尾相接，正好覆盖整行
///
/// 中文和日文一个字一个单位，英文一个词一个单位；标点和空格跟着前面的字，左括号跟着后面的字
pub(super) fn split_units(text: &[u16]) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut previous = None;
    let mut opening = None;
    for (index, &unit) in text.iter().enumerate() {
        let kind = kind_of(unit);
        let starts_unit = match kind {
            Kind::Han | Kind::OtherLetter => true,
            // 小写假名、促音和长音符号没有自己的音，跟前一个假名一起唱
            Kind::Kana => {
                !(is_dependent_kana(unit) && matches!(previous, Some(Kind::Kana | Kind::Han)))
            }
            Kind::Word => previous != Some(Kind::Word),
            Kind::Opening | Kind::Trailing => false,
        };
        if kind == Kind::Opening {
            opening.get_or_insert(index);
        } else {
            if starts_unit {
                starts.push(opening.unwrap_or(index));
            }
            opening = None;
        }
        previous = Some(kind);
    }
    if text.is_empty() {
        return Vec::new();
    }
    // 没有能唱的字时，整行是一个单位
    starts
        .into_iter()
        .skip(1)
        .chain(std::iter::once(text.len()))
        .collect()
}

fn is_dependent_kana(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(|character| SMALL_KANA.contains(character))
}

/// 哪些单位在圆括号里：说唱和电子常把垫词、和声写在括号里，不一定唱得出来
pub(super) fn bracketed_units(text: &[u16], unit_ends: &[usize]) -> Vec<bool> {
    let is_open = |unit: u16| unit == u16::from(b'(') || unit == 0xFF08;
    let is_close = |unit: u16| unit == u16::from(b')') || unit == 0xFF09;
    let mut inside = vec![false; text.len()];
    let mut open = None;
    for (index, &unit) in text.iter().enumerate() {
        if is_open(unit) {
            open = Some(index);
        } else if is_close(unit) {
            if let Some(from) = open.take() {
                inside[from..=index].fill(true);
            }
        }
    }
    let mut from = 0;
    unit_ends
        .iter()
        .map(|&end| {
            let letter = (std::mem::replace(&mut from, end)..end)
                .find(|&index| !matches!(kind_of(text[index]), Kind::Opening | Kind::Trailing));
            letter.is_some_and(|index| inside[index])
        })
        .collect()
}

/// 查读音用的写法，长度与原文一致，字的位置不变
///
/// 全角字母换成半角，é 之类换成不带符号的字母，读音表里只有基本字母。
/// 假名和浊点分开写的合成一个，浊点留在原处，查读音时会跳过
pub(super) fn pronounceable(text: &[u16]) -> Vec<u16> {
    const VOICING_MARKS: [u16; 2] = [0x3099, 0x309A];
    text.iter()
        .enumerate()
        .map(|(index, &unit)| {
            let Some(character) = char::from_u32(u32::from(unit)) else {
                return unit;
            };
            let mark = text
                .get(index + 1)
                .filter(|mark| VOICING_MARKS.contains(mark))
                .and_then(|mark| char::from_u32(u32::from(*mark)));
            match mark {
                Some(mark) => {
                    let mut composed = [character, mark].into_iter().nfc();
                    match (composed.next(), composed.next()) {
                        (Some(voiced), None) => u16::try_from(voiced as u32).unwrap_or(unit),
                        _ => unit,
                    }
                }
                None => plain(character, unit),
            }
        })
        .collect()
}

fn plain(character: char, unit: u16) -> u16 {
    if character.is_whitespace() {
        return u16::from(b' ');
    }
    if matches!(character, '！'..='～') {
        return unit - FULLWIDTH_SHIFT;
    }
    if !character.is_ascii() && is_latin_letter(character) {
        return character
            .nfd()
            .next()
            .and_then(|base| u16::try_from(base as u32).ok())
            .unwrap_or(unit);
    }
    unit
}

/// 一行里能唱出来的字，按文字种类数一数
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ScriptCount {
    pub han: usize,
    pub kana: usize,
    pub word: usize,
    pub other: usize,
}

impl ScriptCount {
    pub(super) fn of(text: &str) -> Self {
        let mut count = Self::default();
        for unit in text.encode_utf16() {
            match kind_of(unit) {
                Kind::Han => count.han += 1,
                Kind::Kana => count.kana += 1,
                Kind::Word => count.word += 1,
                Kind::OtherLetter => count.other += 1,
                Kind::Opening | Kind::Trailing => {}
            }
        }
        count
    }

    pub(super) fn letters(&self) -> usize {
        self.han + self.kana + self.word + self.other
    }

    /// 夹着一两个别的文字不要紧；多了就不能逐字点亮，读不出的字会全挤在一起
    pub(super) fn readable(&self) -> bool {
        const MAX_UNREADABLE_RATIO: usize = 5;
        self.letters() > 0 && self.other * MAX_UNREADABLE_RATIO <= self.letters()
    }
}

/// 逐行判断按哪种语言读；只有汉字的行要看整首歌里有没有足够多的假名
///
/// 普通话和粤语的歌词写法一样，从文字分不出来，这里都先当成普通话
pub(super) fn languages(lines: &[ScriptCount]) -> Vec<Language> {
    const JAPANESE_LINE_SHARE: f64 = 0.2;
    let east_asian = lines.iter().filter(|line| line.han + line.kana > 0).count();
    let with_kana = lines.iter().filter(|line| line.kana > 0).count();
    let japanese = with_kana > 0 && with_kana as f64 >= east_asian as f64 * JAPANESE_LINE_SHARE;
    lines
        .iter()
        .map(|line| match line {
            line if line.kana > 0 => Language::Japanese,
            line if line.han > 0 && japanese => Language::Japanese,
            line if line.han > 0 => Language::Mandarin,
            _ => Language::English,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(text: &str) -> Vec<String> {
        let units = utf16(text);
        let mut from = 0;
        split_units(&units)
            .into_iter()
            .map(|end| String::from_utf16_lossy(&units[std::mem::replace(&mut from, end)..end]))
            .collect()
    }

    fn reading(text: &str) -> String {
        String::from_utf16(&pronounceable(&utf16(text))).unwrap()
    }

    #[test]
    fn chinese_lights_up_one_character_at_a_time_and_keeps_punctuation_attached() {
        assert_eq!(split("你好，世界！"), ["你", "好，", "世", "界！"]);
        assert_eq!(
            split("（啦啦）再 「来」"),
            ["（啦", "啦）", "再 ", "「来」"]
        );
    }

    #[test]
    fn english_lights_up_one_word_at_a_time() {
        assert_eq!(
            split("Don't stop, (no no)"),
            ["Don't ", "stop, ", "(no ", "no)"]
        );
        assert_eq!(
            split("la-la-la 24 hours"),
            ["la-", "la-", "la ", "24 ", "hours"]
        );
        assert_eq!(split("\"Hello there\""), ["\"Hello ", "there\""]);
    }

    #[test]
    fn small_kana_and_long_marks_stay_with_the_sound_before_them() {
        assert_eq!(split("きょうは"), ["きょ", "う", "は"]);
        assert_eq!(split("ヒーロー"), ["ヒー", "ロー"]);
        assert_eq!(split("言って"), ["言っ", "て"]);
    }

    #[test]
    fn mixed_lines_switch_between_characters_and_words() {
        assert_eq!(split("我 love 你baby"), ["我 ", "love ", "你", "baby"]);
        assert_eq!(split("人々"), ["人", "々"]);
    }

    #[test]
    fn units_always_cover_the_whole_line() {
        assert!(split_units(&[]).is_empty());
        assert_eq!(split_units(&utf16("...")), [3]);
        for text in ["  你好", "「", "a", "♪ 好 ♪", "ー", "안녕 hi", "𠮷野家"] {
            let ends = split_units(&utf16(text));
            assert_eq!(*ends.last().unwrap(), utf16(text).len(), "{text}");
            assert!(ends.windows(2).all(|pair| pair[0] < pair[1]), "{text}");
        }
    }

    #[test]
    fn reading_text_keeps_every_character_in_place() {
        assert_eq!(reading("café 'Ａｂ１'\u{3000}"), "cafe 'Ab1' ");
        assert_eq!(reading("Über"), "Uber");
        assert_eq!(reading("你好★й"), "你好★й");
        assert_eq!(reading("東京"), "東京");
    }

    #[test]
    fn kana_written_apart_from_their_voicing_mark_read_the_same() {
        assert_eq!(
            reading("か\u{3099}は\u{3099}は\u{309A}"),
            "が\u{3099}ば\u{3099}ぱ\u{309A}"
        );
        assert_eq!(split("か\u{3099}く"), ["か\u{3099}", "く"]);
        assert_eq!(
            reading("あ\u{3099}"),
            "あ\u{3099}",
            "没有对应写法的保持原样"
        );
    }

    #[test]
    fn kanji_only_lines_follow_the_language_of_the_song() {
        let of = |lines: &[&str]| {
            languages(
                &lines
                    .iter()
                    .map(|line| ScriptCount::of(line))
                    .collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            of(&["君の名は", "永遠", "forever"]),
            [Language::Japanese, Language::Japanese, Language::English]
        );
        assert_eq!(of(&["永远"]), [Language::Mandarin]);
        // 中文歌里夹一句日文，其余仍按中文读
        let mixed = of(&["我爱你", "你爱我", "天天", "年年", "月月", "さよなら"]);
        assert_eq!(mixed[..5], [Language::Mandarin; 5]);
        assert_eq!(mixed[5], Language::Japanese);
    }

    #[test]
    fn lines_mostly_in_other_scripts_are_left_alone() {
        assert!(ScriptCount::of("我爱你 baby").readable());
        assert!(ScriptCount::of("summer night в").readable());
        assert!(!ScriptCount::of("사랑해 baby").readable());
        assert!(!ScriptCount::of("♪ ~").readable());
    }
}
