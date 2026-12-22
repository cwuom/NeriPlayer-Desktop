// LRC / YRC 歌词解析器
use super::sanitize::{is_lyric_notice_or_promotion, lyric_credit_metadata_mask};
use regex::Regex;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Serialize)]
pub struct LyricLine {
    pub start_ms: u64,
    pub duration_ms: u64,
    pub text: String,
    pub translation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roman: Option<String>,
    pub words: Vec<LyricWord>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LyricWord {
    pub start_ms: u64,
    pub duration_ms: u64,
    pub text: String,
}

/// 自动检测格式并解析（对齐 Android parseNeteaseLyricsAuto）
pub fn parse_auto(content: &str) -> Vec<LyricLine> {
    if super::ttml::looks_like(content) {
        return super::ttml::parse(content).unwrap_or_default();
    }
    static YRC_DETECT: OnceLock<Regex> = OnceLock::new();
    let re = YRC_DETECT.get_or_init(|| Regex::new(r"\[\d+,\s*\d+\]\(\d+,").unwrap());
    if re.is_match(content) {
        parse_yrc(content)
    } else {
        parse_lrc(content)
    }
}

fn yrc_word_times_are_relative(line_start_ms: u64, words: &[LyricWord]) -> bool {
    let Some(first_word_start) = words.iter().map(|w| w.start_ms).min() else {
        return false;
    };

    // 对齐 Android accompanist normalizeSyllableTimes: 仅以首词起点早于行起点判定相对
    // 时间轴（保留 250ms 容差防浮点抖动）。去掉 last_word_end<=duration+500 上限, 否则
    // 词轨略超行长的相对时间轴（YRC 拖尾常见）会被误判为绝对导致逐字整行跳回曲首（LY-5）
    first_word_start < line_start_ms.saturating_sub(250)
}

/// 归一化 YRC 逐字词间空格（对齐 Android accompanist normalizeSyllableSpacing，LY-4）
///
/// 网易 YRC 数据里部分英文词吞掉了词尾空格（如 `(..)in(..)the` 应为 "in the"），
/// 逐字渲染直接拼接会粘连成 "inthe"；相邻两词首尾均为 ASCII 字母数字且前词未以空白
/// 结尾时，给前词补一个尾空格。
fn normalize_yrc_syllable_spacing(words: &mut [LyricWord]) {
    if words.len() < 2 {
        return;
    }
    for i in 0..words.len() - 1 {
        let prev_last = words[i].text.chars().last();
        let next_first = words[i + 1].text.chars().next();
        if let (Some(a), Some(b)) = (prev_last, next_first) {
            if a.is_ascii_alphanumeric() && b.is_ascii_alphanumeric() {
                words[i].text.push(' ');
            }
        }
    }
}

/// 解析网易云 YRC 逐字歌词
/// 格式：[startMs,durationMs](wordStartMs,wordDurationMs,0)文字...
pub fn parse_yrc(content: &str) -> Vec<LyricLine> {
    static LINE_RE: OnceLock<Regex> = OnceLock::new();
    static WORD_RE: OnceLock<Regex> = OnceLock::new();
    let line_re = LINE_RE.get_or_init(|| Regex::new(r"\[(\d+),\s*(\d+)\](.+)").unwrap());
    let word_re =
        WORD_RE.get_or_init(|| Regex::new(r"\((\d+),\s*(\d+),\s*[-\d]+\)([^()\n\r]+)").unwrap());

    let mut lines: Vec<LyricLine> = Vec::new();

    for line in content.lines() {
        if let Some(caps) = line_re.captures(line) {
            let start_ms: u64 = caps[1].parse().unwrap_or(0);
            let duration_ms: u64 = caps[2].parse().unwrap_or(0);
            let rest = &caps[3];

            let mut words = Vec::new();
            for wcap in word_re.captures_iter(rest) {
                let ws: u64 = wcap[1].parse().unwrap_or(0);
                let wd: u64 = wcap[2].parse().unwrap_or(0);
                let wt = wcap[3].to_string();
                words.push(LyricWord {
                    start_ms: ws,
                    duration_ms: wd,
                    text: wt,
                });
            }

            // 先补齐吞掉的词尾空格，再由归一化后的逐字拼出整行文本，避免英文粘连
            normalize_yrc_syllable_spacing(&mut words);
            let mut full_text: String = words.iter().map(|w| w.text.as_str()).collect();

            // 无逐字段时保留行文本, 对齐 Android parseNeteaseYrc (混排 YRC 导出走 [start,dur]text)
            if words.is_empty() {
                full_text = rest.trim().to_string();
            }

            if full_text.trim().is_empty() {
                continue;
            }

            if yrc_word_times_are_relative(start_ms, &words) {
                for word in &mut words {
                    word.start_ms = start_ms.saturating_add(word.start_ms);
                }
            }

            lines.push(LyricLine {
                start_ms,
                duration_ms,
                text: full_text,
                translation: None,
                roman: None,
                words,
            });
        }
    }

    // 按开始时间稳定排序，与 parse_lrc 及 Android 行为一致（LY-10）：
    // 在野 YRC 偶有乱序时间轴，消费端二分查找当前行依赖有序
    lines.sort_by_key(|line| line.start_ms);

    lines
}

/// 只匹配【行首】的单个时间标签：毫秒段可选，分隔符兼容 '.' 与 ':'（网易 legacy [mm:ss:ff]），
/// 分钟 1~2 位（对齐 Android LyricTimestampNormalizer，LY-1）
fn lrc_tag_regex() -> &'static Regex {
    static TAG_RE: OnceLock<Regex> = OnceLock::new();
    TAG_RE.get_or_init(|| Regex::new(r"^\[(\d{1,2}):(\d{2})(?:[.:](\d{2,3}))?\]").unwrap())
}

/// 有没有哪一行以 parse_lrc 认得的时间标签开头；只在正文中间出现的 [12:34] 解析不出任何行
pub fn has_lrc_line_timestamp(content: &str) -> bool {
    content.lines().any(|line| lrc_tag_regex().is_match(line))
}

/// 一行歌词可以挂任意多个时间戳，展开时每个都复制一份正文；构造出来的几百 KB 文件能展开成几个 GB。
/// 正常歌词展开后也就几百 KB
const MAX_EXPANDED_LRC_BYTES: usize = 16 * 1024 * 1024;

/// 解析标准 LRC 格式
pub fn parse_lrc(content: &str) -> Vec<LyricLine> {
    // 循环消费行首标签可支持压缩多标签行（LY-8）
    let tag_re = lrc_tag_regex();
    // Enhanced LRC 行内音节标签 <mm:ss.xx>，在循环外只编译一次（LY-9）
    static WORD_TAG_RE: OnceLock<Regex> = OnceLock::new();
    let word_tag =
        WORD_TAG_RE.get_or_init(|| Regex::new(r"<\d{1,2}:\d{2}(?:[.:]\d{2,3})?>").unwrap());
    let mut lines: Vec<LyricLine> = Vec::new();
    let mut expanded_bytes = 0_usize;

    for line in content.lines() {
        // 逐个吃掉行首连续时间标签，收集全部时间戳（压缩 LRC `[a][b]text` 一行多时间）
        let mut rest = line;
        let mut stamps: Vec<u64> = Vec::new();
        while let Some(caps) = tag_re.captures(rest) {
            let min: u64 = caps[1].parse().unwrap_or(0);
            let sec: u64 = caps[2].parse().unwrap_or(0);
            let ms: u64 = match caps.get(3).map(|m| m.as_str()) {
                Some(ms_str) if ms_str.len() == 2 => ms_str.parse::<u64>().unwrap_or(0) * 10,
                Some(ms_str) => ms_str.parse().unwrap_or(0),
                None => 0,
            };
            stamps.push(min * 60000 + sec * 1000 + ms);
            let consumed = caps.get(0).map(|m| m.end()).unwrap_or(0);
            if consumed == 0 {
                break;
            }
            rest = &rest[consumed..];
        }
        if stamps.is_empty() {
            continue;
        }
        // 去掉 Enhanced LRC 行内音节标签 <mm:ss.xx>，否则会作为字面文本显示（LY-9）
        let text = word_tag.replace_all(rest.trim(), "").trim().to_string();
        if text.is_empty() {
            continue;
        }
        expanded_bytes = expanded_bytes.saturating_add(text.len().saturating_mul(stamps.len()));
        if expanded_bytes > MAX_EXPANDED_LRC_BYTES {
            log::warn!(target: "lyrics", "LRC expands past {MAX_EXPANDED_LRC_BYTES} bytes, ignoring the rest");
            break;
        }
        for start_ms in stamps {
            lines.push(LyricLine {
                start_ms,
                duration_ms: 0,
                text: text.clone(),
                translation: None,
                roman: None,
                words: Vec::new(),
            });
        }
    }

    // 先按开始时间稳定排序：在野 LRC 存在乱序时间轴，直接按行序差分会 u64 下溢
    // （debug panic / release 得到天文数字时长）；同刻多行保持原文相对顺序
    lines.sort_by_key(|line| line.start_ms);

    // 计算每行持续时间；saturating_sub 兜底防御排序后仍可能出现的相等时间戳
    for i in 0..lines.len() {
        if i + 1 < lines.len() {
            lines[i].duration_ms = lines[i + 1].start_ms.saturating_sub(lines[i].start_ms);
        } else {
            lines[i].duration_ms = 5000;
        }
    }

    lines
}

const TRANSLATION_ALIGNMENT_TOLERANCE_MS: u64 = 450;
const TRANSLATION_CLOSEST_MATCH_TOLERANCE_MS: u64 = 2000;

/// 「//」之类的未翻译占位，占住这一行但不显示
fn is_untranslated_placeholder_text(text: &str) -> bool {
    let normalized: Vec<char> = text
        .chars()
        .map(|c| if c == '／' { '/' } else { c })
        .filter(|c| !c.is_whitespace())
        .collect();
    normalized.len() >= 2 && normalized.iter().all(|c| *c == '/')
}

#[derive(Clone, Copy)]
struct TimedSpan {
    start: u64,
    end: u64,
}

fn line_span(line: &LyricLine) -> TimedSpan {
    let start = line.start_ms;
    let word_end = line
        .words
        .iter()
        .map(|w| w.start_ms.saturating_add(w.duration_ms))
        .max()
        .unwrap_or(0);
    let end = start.saturating_add(line.duration_ms).max(word_end);
    TimedSpan {
        start,
        end: if end > start { end } else { start + 1 },
    }
}

fn start_distance_to_span(timestamp: u64, span: TimedSpan) -> u64 {
    if timestamp < span.start {
        span.start - timestamp
    } else if timestamp >= span.end {
        timestamp - span.end + 1
    } else {
        0
    }
}

fn span_overlap(a: TimedSpan, b: TimedSpan) -> i64 {
    a.end.min(b.end) as i64 - a.start.max(b.start) as i64
}

enum TranslationDecision {
    Skip,
    Match,
    Stop,
}

fn decide_translation_for_line(
    line: TimedSpan,
    next: Option<TimedSpan>,
    translation: TimedSpan,
) -> TranslationDecision {
    let current_distance = start_distance_to_span(translation.start, line);
    let next_distance = next.map_or(u64::MAX, |n| start_distance_to_span(translation.start, n));
    let current_overlap = span_overlap(line, translation);
    let next_overlap = next.map_or(0, |n| span_overlap(n, translation));
    if translation.start < line.start
        && current_distance > TRANSLATION_CLOSEST_MATCH_TOLERANCE_MS
        && current_overlap <= 0
    {
        return TranslationDecision::Skip;
    }
    let matches = (current_overlap > 0 && current_overlap >= next_overlap)
        || (current_distance <= TRANSLATION_ALIGNMENT_TOLERANCE_MS
            && current_distance <= next_distance)
        || (current_distance <= TRANSLATION_CLOSEST_MATCH_TOLERANCE_MS
            && current_distance <= next_distance);
    if matches {
        TranslationDecision::Match
    } else {
        TranslationDecision::Stop
    }
}

/// 副轨行和它是否参与配对。制作信息、空行先被排除，但位置要留着：声明的对应行按同刻位置配对
type SecondarySlot<'a> = (&'a LyricLine, bool);

/// 原文里排除掉的声明、宣传语在副轨里常有同一时间戳的对应行（如宣传语的拼音），要一起丢掉，
/// 否则它会顺延配给下一句正文，后面的副轨整体错位。
/// 角色署名不在此列，翻译轨时间戳不准时署名时刻的翻译仍要能落到下一句正文
fn drop_secondary_lines_of_notices(
    slots: &mut [SecondarySlot],
    lines: &[LyricLine],
    excluded: &[bool],
) {
    // 时间戳 → 同刻各行（原文顺序）
    let mut moments: BTreeMap<u64, Vec<MomentSlot>> = BTreeMap::new();
    for (line, &excluded) in lines.iter().zip(excluded) {
        moments
            .entry(line.start_ms)
            .or_default()
            .push(MomentSlot::of(line, excluded));
    }
    let body_moments: Vec<(u64, usize)> = moments
        .iter()
        .map(|(&start, moment)| (start, count_slots(moment, MomentSlot::Body)))
        .filter(|&(_, body)| body > 0)
        .collect();
    let mut dropped = Vec::new();
    for (&start, moment) in moments
        .iter()
        .filter(|(_, moment)| moment.contains(&MomentSlot::Notice))
    {
        let secondary: Vec<usize> = (0..slots.len())
            .filter(|&index| slots[index].0.start_ms == start)
            .collect();
        if moment.contains(&MomentSlot::Body) {
            dropped.extend(shared_notice_counterparts(moment, &secondary, slots));
        } else {
            dropped.extend(lone_notice_counterparts(
                start,
                &body_moments,
                &secondary,
                slots,
            ));
        }
    }
    for index in dropped {
        slots[index].1 = false;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MomentSlot {
    Body,
    Notice,
    Credit,
}

impl MomentSlot {
    fn of(line: &LyricLine, excluded: bool) -> Self {
        if !excluded {
            Self::Body
        } else if is_lyric_notice_or_promotion(&line.text) {
            Self::Notice
        } else {
            Self::Credit
        }
    }
}

fn count_slots(moment: &[MomentSlot], kind: MomentSlot) -> usize {
    moment.iter().filter(|&&slot| slot == kind).count()
}

/// 只有声明的时刻：副轨同刻的行不一定属于声明，翻译轨整体提前时它其实是下一句正文的翻译。
/// 数一数从这一刻到下一句正文（以它与再下一句的中点为界）之间的副轨行，比那句正文多出几行才丢几行
fn lone_notice_counterparts(
    start: u64,
    body_moments: &[(u64, usize)],
    secondary: &[usize],
    slots: &[SecondarySlot],
) -> Vec<usize> {
    let mut upcoming = body_moments.iter().filter(|(moment, _)| *moment > start);
    let (body, end) = match upcoming.next() {
        None => (0, u64::MAX),
        Some(&(next, body)) => (
            body,
            upcoming
                .next()
                .map_or(u64::MAX, |&(after, _)| next + (after - next) / 2),
        ),
    };
    let nearby = slots
        .iter()
        .filter(|(line, kept)| *kept && (start..end).contains(&line.start_ms))
        .count();
    secondary
        .iter()
        .copied()
        .filter(|&index| slots[index].1)
        .take(nearby.saturating_sub(body))
        .collect()
}

/// 声明与正文同刻：照主循环的组尾对齐，把落在声明位置上的副轨行挑出来（位置按预过滤前算），
/// 但副轨行数只多出正文多少就最多挑多少，免得正文分不到
fn shared_notice_counterparts(
    moment: &[MomentSlot],
    secondary: &[usize],
    slots: &[SecondarySlot],
) -> Vec<usize> {
    let aligned = aligned_moment_slots(moment, secondary, slots);
    let body = count_slots(&aligned, MomentSlot::Body);
    let present = secondary.iter().filter(|&&index| slots[index].1).count();
    let paired = secondary.len().min(aligned.len());
    // 两组都取组尾：副轨同刻行多于原文时，多出的在组头
    let paired_slots = &aligned[aligned.len() - paired..];
    let paired_secondary = &secondary[secondary.len() - paired..];
    (0..paired)
        .rev()
        .filter(|&offset| {
            paired_slots[offset] == MomentSlot::Notice && slots[paired_secondary[offset]].1
        })
        .take(present.saturating_sub(body))
        .map(|offset| paired_secondary[offset])
        .collect()
}

/// 副轨同刻留着署名之类的不参与行时，原文署名也照样占位，两边位置才对得上；副轨没有这类行时原文署名不占位
fn aligned_moment_slots(
    moment: &[MomentSlot],
    secondary: &[usize],
    slots: &[SecondarySlot],
) -> Vec<MomentSlot> {
    let keep_credits = secondary.iter().any(|&index| !slots[index].1);
    moment
        .iter()
        .copied()
        .filter(|&slot| keep_credits || slot != MomentSlot::Credit)
        .collect()
}

/// 翻译行 → 原文行下标，移植 Android matchTranslationsToLineIndices
///
/// 按时间顺序双指针推进：先看区间重叠，再按 450ms / 2000ms 容差取比下一行更近的那行；
/// 同一时间戳的多行（制作信息与正文同刻）作为一组，翻译向组尾对齐；制作信息翻译直接丢弃。
/// 网易云翻译与 YRC 行首常差 0.5~1s，单纯 450ms 最近匹配会整行丢翻译。
fn match_translations_to_line_indices(
    lines: &[LyricLine],
    translations: &[LyricLine],
) -> Vec<(usize, String)> {
    let translation_credits = lyric_credit_metadata_mask(
        &translations
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>(),
    );
    let mut slots: Vec<SecondarySlot> = translations
        .iter()
        .zip(translation_credits)
        .map(|(line, credit)| (line, !credit && !line.text.trim().is_empty()))
        .collect();
    slots.sort_by_key(|(line, _)| line.start_ms);
    // 原文里的制作信息行不接收翻译：它常紧挨着第一句正文，会把第一句的翻译抢走
    let credits = lyric_credit_metadata_mask(
        &lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>(),
    );
    let body: Vec<usize> = (0..lines.len()).filter(|&index| !credits[index]).collect();
    let candidates: Vec<usize> = if body.is_empty() {
        (0..lines.len()).collect()
    } else {
        drop_secondary_lines_of_notices(&mut slots, lines, &credits);
        body
    };
    let effective: Vec<&LyricLine> = slots
        .into_iter()
        .filter_map(|(line, kept)| kept.then_some(line))
        .collect();
    let spans: Vec<TimedSpan> = candidates
        .iter()
        .map(|&index| line_span(&lines[index]))
        .collect();
    let mut matches = Vec::new();
    let mut translation_index = 0;
    let mut line_index = 0;
    while line_index < candidates.len() && translation_index < effective.len() {
        let group_start = spans[line_index].start;
        let mut group_end = line_index;
        while group_end < candidates.len() && spans[group_end].start == group_start {
            group_end += 1;
        }
        let group_size = group_end - line_index;
        let representative = spans[group_end - 1];
        let next = spans.get(group_end).copied();
        let mut group: Vec<Option<String>> = Vec::with_capacity(group_size);
        while translation_index < effective.len() && group.len() < group_size {
            let translation = effective[translation_index];
            match decide_translation_for_line(representative, next, line_span(translation)) {
                TranslationDecision::Stop => break,
                TranslationDecision::Skip => {}
                TranslationDecision::Match => {
                    let text = translation.text.clone();
                    group.push((!is_untranslated_placeholder_text(&text)).then_some(text));
                }
            }
            translation_index += 1;
        }
        let matched = group.len();
        for (offset, text) in group.into_iter().enumerate() {
            if let Some(text) = text {
                matches.push((candidates[group_end - matched + offset], text));
            }
        }
        line_index = group_end;
    }
    matches
}

/// 合并翻译到已有歌词行（匹配规则见 match_translations_to_line_indices）
pub fn merge_translation(lines: &mut [LyricLine], translation_lrc: &str) {
    merge_secondary_text(lines, translation_lrc, |line, text| {
        line.translation = Some(text.to_string());
    });
}

/// 合并音译歌词到原文行，使用与翻译相同的时间容差和同刻向后对齐规则
pub fn merge_roman(lines: &mut [LyricLine], roman_lrc: &str) {
    merge_secondary_text(lines, roman_lrc, |line, text| {
        line.roman = Some(text.to_string());
    });
}

fn merge_secondary_text(
    lines: &mut [LyricLine],
    secondary_lrc: &str,
    mut assign: impl FnMut(&mut LyricLine, &str),
) {
    let trans = parse_lrc(secondary_lrc);
    for (index, text) in match_translations_to_line_indices(lines, &trans) {
        assign(&mut lines[index], &text);
    }
}

#[cfg(test)]
mod tests {
    use super::{merge_roman, merge_translation, parse_auto, parse_lrc, parse_yrc};

    #[test]
    fn parse_lrc_expands_compressed_multi_timestamp_lines() {
        // 压缩 LRC：一行多时间戳共享同一文本，应展开成多行而非把第二个标签当字面文本
        let lines = parse_lrc("[00:01.00][00:05.00]chorus");
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|l| l.text == "chorus"));
        assert_eq!(lines[0].start_ms, 1000);
        assert_eq!(lines[1].start_ms, 5000);
    }

    /// 回归：每个时间戳各复制一份正文，几百 KB 的歌词能吃掉几个 GB 内存
    #[test]
    fn a_line_repeated_by_thousands_of_timestamps_cannot_exhaust_memory() {
        let bomb = format!(
            "[00:01.00]before\n{}{}\n[00:09.00]after",
            "[00:02.00]".repeat(20_000),
            "x".repeat(100_000)
        );
        let lines = parse_lrc(&bomb);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "before");

        let repeated = format!("{}chorus", "[00:02.00]".repeat(500));
        assert_eq!(parse_lrc(&repeated).len(), 500);
    }

    #[test]
    fn translation_aligns_to_body_not_credit_metadata_line() {
        // 制作信息行与正文行同一时间戳：翻译必须落到正文行，而非被最靠前的元数据行窃取
        let mut lines = parse_lrc("[00:01.00]作词：someone\n[00:01.00]Hello world");
        merge_translation(&mut lines, "[00:01.00]你好世界");
        let body = lines.iter().find(|l| l.text == "Hello world").unwrap();
        assert_eq!(body.translation.as_deref(), Some("你好世界"));
        let credit = lines.iter().find(|l| l.text.contains("作词")).unwrap();
        assert_eq!(credit.translation, None);
    }

    #[test]
    fn multilingual_credit_detection_matches_display_filter_fixtures() {
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/credit-lines.json")).unwrap();
        for value in fixtures["credits"].as_array().unwrap() {
            let text = value.as_str().unwrap();
            assert!(
                crate::lyrics::sanitize::is_lyric_credit_metadata_line(text),
                "未识别署名：{text}"
            );
        }
        for value in fixtures["lyrics"].as_array().unwrap() {
            let text = value.as_str().unwrap();
            assert!(
                !crate::lyrics::sanitize::is_lyric_credit_metadata_line(text),
                "误伤歌词：{text}"
            );
        }
    }

    #[test]
    fn midi_credit_does_not_take_the_first_verse_translation() {
        let mut lines = parse_lrc("[00:00.00]MIDI Programming: John Smith\n[00:01.00]Hello");
        merge_translation(&mut lines, "[00:00.50]你好");
        assert_eq!(lines[0].translation, None);
        assert_eq!(lines[1].translation.as_deref(), Some("你好"));
    }

    #[test]
    fn translation_notice_does_not_shift_verse_translations() {
        // QQ 翻译轨开头常带版权声明，不跳过的话它会占掉第一句的翻译，后面整体错位
        let mut lines = parse_lrc("[00:01.00]Hello\n[00:03.00]World");
        merge_translation(
            &mut lines,
            "[00:00.50]TME享有本翻译作品的著作权\n[00:01.00]你好\n[00:03.00]世界",
        );
        assert_eq!(lines[0].translation.as_deref(), Some("你好"));
        assert_eq!(lines[1].translation.as_deref(), Some("世界"));
    }

    #[test]
    fn a_promotion_takes_its_own_romanization_out_of_the_alignment() {
        let mut lines = parse_lrc("[00:00.00]酷狗音乐 就是歌多\n[00:02.00]你好\n[00:04.00]再见");
        merge_roman(
            &mut lines,
            "[00:00.00]ku gou yin yue jiu shi ge duo\n[00:02.00]ni hao\n[00:04.00]zai jian",
        );
        merge_translation(
            &mut lines,
            "[00:00.00]Kugou Music has every song\n[00:02.00]Hello\n[00:04.00]Goodbye",
        );
        let aligned: Vec<_> = lines
            .iter()
            .map(|line| {
                (
                    line.text.as_str(),
                    line.roman.as_deref(),
                    line.translation.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            aligned,
            [
                ("酷狗音乐 就是歌多", None, None),
                ("你好", Some("ni hao"), Some("Hello")),
                ("再见", Some("zai jian"), Some("Goodbye")),
            ],
            "宣传语的拼音和翻译不能顺延给下一句"
        );

        let mut lines = parse_lrc("[00:00.00]酷狗音乐 就是歌多\n[00:00.00]你好");
        merge_roman(&mut lines, "[00:00.00]ni hao");
        assert_eq!(
            lines[1].roman.as_deref(),
            Some("ni hao"),
            "宣传语和正文同一时刻时副轨照常给正文"
        );

        let mut lines = parse_lrc("[00:00.00]纯音乐，请欣赏");
        merge_translation(&mut lines, "[00:00.00]Instrumental, enjoy");
        assert_eq!(
            lines[0].translation.as_deref(),
            Some("Instrumental, enjoy"),
            "整首都是声明时原文行照常接收副轨"
        );
    }

    #[test]
    fn a_notice_sharing_a_timestamp_with_lyrics_drops_only_its_own_secondary_line() {
        fn romans(original: &str, roman: &str) -> Vec<Option<String>> {
            let mut lines = parse_lrc(original);
            merge_roman(&mut lines, roman);
            lines.into_iter().map(|line| line.roman).collect()
        }
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(
            romans(
                "[00:00.00]酷狗音乐 就是歌多\n[00:00.00]你好\n[00:02.00]再见",
                "[00:00.00]ku gou yin yue jiu shi ge duo\n[00:00.00]ni hao\n[00:02.00]zai jian",
            ),
            [None, some("ni hao"), some("zai jian")],
            "同刻的宣传语带着自己的拼音时，拼音不能占掉正文的位置"
        );
        assert_eq!(
            romans(
                "[00:00.00]你好\n[00:00.00]酷狗音乐 就是歌多\n[00:02.00]再见",
                "[00:00.00]ni hao\n[00:00.00]ku gou yin yue jiu shi ge duo\n[00:02.00]zai jian",
            ),
            [some("ni hao"), None, some("zai jian")],
            "宣传语排在同刻正文之后时丢的是后面那行"
        );
        assert_eq!(
            romans(
                "[00:00.00]你好\n[00:00.00]酷狗音乐 就是歌多\n[00:00.00]未经许可，不得翻唱\n[00:02.00]再见",
                "[00:00.00]ni hao\n[00:00.00]ku gou yin yue jiu shi ge duo\n[00:02.00]zai jian",
            ),
            [some("ni hao"), None, None, some("zai jian")],
            "副轨只比正文多一行时只丢一行"
        );

        let mut lines =
            parse_lrc("[00:00.00]未经许可，不得翻唱或使用\n[00:00.00]你好\n[00:02.00]再见");
        merge_translation(
            &mut lines,
            "[00:00.00]//\n[00:00.00]Hello\n[00:02.00]Goodbye",
        );
        assert_eq!(
            lines
                .iter()
                .map(|line| line.translation.as_deref())
                .collect::<Vec<_>>(),
            [None, Some("Hello"), Some("Goodbye")],
            "声明的未翻译占位同样跟着声明丢掉"
        );
    }

    #[test]
    fn a_lone_notice_keeps_an_early_translation_track_on_the_next_verse() {
        let mut lines = parse_lrc("[00:00.00]酷狗音乐 就是歌多\n[00:01.00]Hello\n[00:03.00]World");
        merge_translation(&mut lines, "[00:00.00]你好\n[00:02.00]世界");
        assert_eq!(
            lines
                .iter()
                .map(|line| line.translation.as_deref())
                .collect::<Vec<_>>(),
            [None, Some("你好"), Some("世界")],
            "翻译轨整体提前时，宣传语时刻的那行是下一句正文的翻译，不能当成宣传语的副轨丢掉"
        );

        let mut lines = parse_lrc("[00:00.00]酷狗音乐 就是歌多\n[00:02.00]你好\n[00:04.00]再见");
        merge_translation(
            &mut lines,
            "[00:00.00]Kugou Music has every song\n[00:02.50]Hello\n[00:04.50]Goodbye",
        );
        assert_eq!(
            lines
                .iter()
                .map(|line| line.translation.as_deref())
                .collect::<Vec<_>>(),
            [None, Some("Hello"), Some("Goodbye")],
            "宣传语确有自己的翻译时，正文翻译稍晚也照样丢掉宣传语那行"
        );
    }

    #[test]
    fn notice_pairing_counts_secondary_lines_removed_as_credits() {
        let mut lines = parse_lrc(
            "[00:00.00]酷狗音乐 就是歌多\n[00:00.00]你好\n[00:00.00]未经许可，不得翻唱或使用\n[00:00.00]再见",
        );
        merge_translation(
            &mut lines,
            "[00:00.00]Kugou Music has every song\n[00:00.00]Hello\n[00:00.00]未经许可，不得翻唱或使用\n[00:00.00]Goodbye",
        );
        assert_eq!(
            lines
                .iter()
                .map(|line| line.translation.as_deref())
                .collect::<Vec<_>>(),
            [None, Some("Hello"), None, Some("Goodbye")],
            "副轨里的声明已被当成署名去掉，配对仍按它原来的位置算，丢的是宣传语那行"
        );
    }

    #[test]
    fn notice_pairing_aligns_a_longer_secondary_group_by_its_tail() {
        let mut lines = parse_lrc("[00:00.00]你好\n[00:00.00]酷狗音乐 就是歌多\n[00:02.00]再见");
        merge_translation(
            &mut lines,
            "[00:00.00]作词：某人\n[00:00.00]Hello\n[00:00.00]Kugou Music has every song\n[00:02.00]Goodbye",
        );
        assert_eq!(
            lines
                .iter()
                .map(|line| line.translation.as_deref())
                .collect::<Vec<_>>(),
            [Some("Hello"), None, Some("Goodbye")],
            "副轨同刻行比原文多时，多出的署名在组头，声明对应的是组尾的宣传语译文"
        );
    }

    #[test]
    fn notice_pairing_keeps_original_credit_positions_when_the_secondary_has_them() {
        fn translations(original: &str, translation: &str) -> Vec<Option<String>> {
            let mut lines = parse_lrc(original);
            merge_translation(&mut lines, translation);
            lines.into_iter().map(|line| line.translation).collect()
        }
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(
            translations(
                "[00:00.00]酷狗音乐 就是歌多\n[00:00.00]作词：某人\n[00:00.00]你好\n[00:02.00]再见",
                "[00:00.00]Kugou Music has every song\n[00:00.00]作词：某人\n[00:00.00]Hello\n[00:02.00]Goodbye",
            ),
            [None, None, some("Hello"), some("Goodbye")],
            "宣传语和正文之间夹着署名时，署名占位才能让宣传语对上自己的译文"
        );
        assert_eq!(
            translations(
                "[00:00.00]你好\n[00:00.00]酷狗音乐 就是歌多\n[00:00.00]作词：某人\n[00:02.00]再见",
                "[00:00.00]Hello\n[00:00.00]Kugou Music has every song\n[00:00.00]作词：某人\n[00:02.00]Goodbye",
            ),
            [some("Hello"), None, None, some("Goodbye")],
            "署名排在组尾时同样占位"
        );
        assert_eq!(
            translations(
                "[00:00.00]酷狗音乐 就是歌多\n[00:00.00]作词：某人\n[00:00.00]你好\n[00:02.00]再见",
                "[00:00.00]Kugou Music has every song\n[00:00.00]Hello\n[00:02.00]Goodbye",
            ),
            [None, None, some("Hello"), some("Goodbye")],
            "副轨没有署名行时原文署名不占位"
        );
    }

    #[test]
    fn ambiguous_role_verse_keeps_its_translation() {
        let mut lines = parse_lrc("[00:01.00]词：说不出口的爱\n[00:03.00]Another verse");
        merge_translation(&mut lines, "[00:01.00]Words I cannot say\n[00:03.00]另一句");
        assert_eq!(lines[0].translation.as_deref(), Some("Words I cannot say"));
        assert_eq!(lines[1].translation.as_deref(), Some("另一句"));
    }

    #[test]
    fn contextual_credits_do_not_take_the_first_verse_translation() {
        let fixtures: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/credit-lines.json")).unwrap();
        for value in fixtures["contextualCredits"].as_array().unwrap() {
            let text = value.as_str().unwrap();
            let mut lines = parse_lrc(&format!(
                "[00:00.00]编曲：张三\n[00:01.00]{text}\n[00:02.00]Hello"
            ));
            merge_translation(&mut lines, "[00:01.00]你好");
            assert_eq!(lines[0].translation, None);
            assert_eq!(
                lines[1].translation, None,
                "含糊署名有明确制作信息上下文：{text}"
            );
            assert_eq!(lines[2].translation.as_deref(), Some("你好"));
        }
    }

    #[test]
    fn translation_matches_lines_offset_beyond_strict_tolerance() {
        // 网易云 YRC 行首与翻译 LRC 时间差可达 0.6~1s，按区间重叠仍应逐行对上
        let yrc = "{\"t\":0,\"c\":[{\"tx\":\"作词: \"},{\"tx\":\"Orangestar\"}]}\n\
            [24300,3280](24300,360,0)下(24660,500,0)を\n\
            [27580,2220](27580,170,0)ま(27750,100,0)た\n\
            [33420,2750](33420,305,0)五(33725,305,0)月\n\
            [36200,3950](36200,180,0)く(36380,450,0)ら\n\
            [40390,5160](40390,320,0)世(40710,400,0)界\n\
            [45580,4170](45580,220,0)降(45800,230,0)り\n\
            [50070,2910](50070,180,0)わ(50250,160,0)か";
        let mut lines = parse_auto(yrc);
        merge_translation(
            &mut lines,
            "[00:24.450]向下望就能变得坚强\n[00:28.220]因为我也不过是人啊\n[00:32.760]吵死了\n\
             [00:36.950]如此\n[00:40.650]这般的世界\n[00:44.560]降雨的天空\n[00:49.990]我不懂啊",
        );
        let got: Vec<_> = lines
            .iter()
            .map(|l| l.translation.as_deref().unwrap_or(""))
            .collect();
        assert_eq!(
            got,
            vec![
                "向下望就能变得坚强",
                "因为我也不过是人啊",
                "吵死了",
                "如此",
                "这般的世界",
                "降雨的天空",
                "我不懂啊"
            ]
        );
    }

    #[test]
    fn credit_line_next_to_the_first_verse_does_not_take_its_romanization() {
        // 网易云《Sincerely》开头：编曲信息行 [0,1150] 紧挨第一句，音译 0.50s 落在信息行时段里
        let yrc = "[0,1150](0,115,0)编(115,115,0)曲 (230,115,0): (345,115,0)堀(460,115,0)江\n\
            [1150,6150](1150,60,0)知(1210,270,0)ら\n\
            [7460,6190](7460,180,0)お(7640,470,0)も";
        let mut lines = parse_auto(yrc);
        merge_roman(
            &mut lines,
            "[00:00.400]\n[00:00.50]shi ra na i\n[00:07.50]o mo ka ge",
        );
        assert_eq!(lines[0].roman, None);
        assert_eq!(lines[1].roman.as_deref(), Some("shi ra na i"));
        assert_eq!(lines[2].roman.as_deref(), Some("o mo ka ge"));
    }

    #[test]
    fn credit_translation_and_placeholder_are_not_shown() {
        let mut lines = parse_lrc("[00:01.00]作词：someone\n[00:03.00]Hello\n[00:05.00]World");
        merge_translation(
            &mut lines,
            "[00:01.00]作词：某人\n[00:03.00]//\n[00:05.00]世界",
        );
        assert_eq!(lines[0].translation, None);
        assert_eq!(lines[1].translation, None);
        assert_eq!(lines[2].translation.as_deref(), Some("世界"));
    }

    #[test]
    fn roman_lyrics_align_to_body_lines() {
        let mut lines = parse_lrc("[00:01.00]作词：someone\n[00:01.00]Hello world");
        merge_roman(&mut lines, "[00:01.02]annai");
        let body = lines.iter().find(|l| l.text == "Hello world").unwrap();
        assert_eq!(body.roman.as_deref(), Some("annai"));
        let credit = lines.iter().find(|l| l.text.contains("作词")).unwrap();
        assert_eq!(credit.roman, None);
    }

    #[test]
    fn parse_lrc_sorts_out_of_order_timestamps_without_underflow() {
        // 乱序时间轴：第二行时间早于第一行，旧实现差分会 u64 下溢
        let lines = parse_lrc("[00:10.00]later\n[00:05.00]earlier\n[00:12.00]last");

        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(),
            vec!["earlier", "later", "last"]
        );
        assert_eq!(lines[0].start_ms, 5000);
        assert_eq!(lines[0].duration_ms, 5000);
        assert_eq!(lines[1].duration_ms, 2000);
        assert_eq!(lines[2].duration_ms, 5000);
    }

    #[test]
    fn parse_lrc_equal_timestamps_do_not_underflow() {
        let lines = parse_lrc("[00:05.00]a\n[00:05.00]b");

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].duration_ms, 0);
        assert_eq!(lines[1].duration_ms, 5000);
    }

    #[test]
    fn parse_yrc_normalizes_relative_word_times() {
        let lines = parse_yrc("[10000,2000](0,500,0)你(500,500,0)好");

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].words[0].start_ms, 10000);
        assert_eq!(lines[0].words[1].start_ms, 10500);
    }

    #[test]
    fn parse_yrc_keeps_absolute_word_times() {
        let lines = parse_yrc("[10000,2000](10000,500,0)你(10500,500,0)好");

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].words[0].start_ms, 10000);
        assert_eq!(lines[0].words[1].start_ms, 10500);
    }

    #[test]
    fn parse_yrc_keeps_text_only_lines_without_word_segments() {
        let lines = parse_yrc("[12000,3000]世界");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "世界");
        assert!(lines[0].words.is_empty());
        assert_eq!(lines[0].start_ms, 12000);
        assert_eq!(lines[0].duration_ms, 3000);
    }

    #[test]
    fn parse_auto_detects_mixed_yrc_block() {
        let content = "[10000,2000](10000,500,0)你(10500,500,0)好\n[12000,3000]世界";
        let lines = parse_auto(content);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].words.len(), 2);
        assert_eq!(lines[1].text, "世界");
    }
}
