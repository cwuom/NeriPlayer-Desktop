//! 歌词词义证据：只收歧义小的词；中文和日文按子串匹配，英文按整词匹配，避免 “glad” 命中 “gladiator”。
//! 被否定的词（“不开心”“not happy”）不算证据，也不反过来猜成相反的情绪

use std::collections::{HashMap, HashSet};

use neri_model::insight::MusicMood;

const SATURATION: f32 = 3.2;
/// 否定词与情绪词之间最多隔这么多个修饰语
const MAX_MODIFIERS: usize = 3;

const NEGATIVES: &[&str] = &["not", "no", "never", "neither", "nor", "without", "cannot"];
/// 夹在否定词与情绪词之间时不打断否定，例如 “not at all happy”
const MODIFIERS: &[&str] = &[
    "at", "all", "so", "very", "quite", "too", "really", "even", "more", "longer", "ever", "that",
    "as", "feel", "feeling", "be", "been", "seem",
];
/// 长的在前，“不是” 先于 “不” 匹配
const NEGATORS: &[&str] = &[
    "不是", "不得", "没有", "沒有", "未曾", "无法", "無法", "并非", "並非", "不", "没", "沒", "未",
    "非",
];
/// 夹在否定词与情绪词之间时不打断否定，例如 “不太开心”
const PARTICLES: &[&str] = &[
    "那么", "那麼", "这么", "這麼", "怎么", "怎麼", "真的", "觉得", "覺得", "很", "太", "再", "够",
    "夠", "会", "會", "能", "想",
];
const NEGATIVE_ENDINGS: &[&str] = &["じゃない", "ではない", "じゃなかった", "ではなかった"];

/// 情绪、按子串匹配的短语、按整词匹配的英文词；与 Android `LyricMoodLexicon` 一致
type Entry = (MusicMood, &'static [&'static str], &'static [&'static str]);

const LEXICON: &[Entry] = &[
    (
        MusicMood::Happy,
        &[
            "开心",
            "開心",
            "快乐",
            "快樂",
            "欢笑",
            "微笑",
            "嬉しい",
            "楽しい",
            "笑顔",
        ],
        &["happy", "smile", "smiling", "sunshine", "glad"],
    ),
    (
        MusicMood::Energetic,
        &["奔跑", "跳动", "出发", "走り出", "踊ろう", "飛び出"],
        &["run", "running", "jump", "move", "alive"],
    ),
    (
        MusicMood::Euphoric,
        &["狂欢", "派对", "尖叫", "沸腾", "嗨起来", "パーティー"],
        &["party", "tonight", "dance", "dancing", "club", "dj"],
    ),
    (
        MusicMood::Passionate,
        &[
            "燃烧",
            "热血",
            "不放弃",
            "战斗",
            "勇敢",
            "逆风",
            "闘",
            "諦めない",
            "立ち上が",
            "負けない",
        ],
        &[
            "fight", "fighting", "rise", "fire", "burning", "warrior", "brave",
        ],
    ),
    (
        MusicMood::Confident,
        &["无所畏惧", "王者", "巅峰", "称霸", "不服", "最強"],
        &["boss", "money", "king", "queen", "flex", "legend"],
    ),
    (
        MusicMood::Sweet,
        &[
            "甜蜜",
            "甜甜",
            "撒娇",
            "宝贝",
            "亲亲",
            "可爱",
            "大好き",
            "可愛い",
        ],
        &["honey", "sweet", "sugar", "darling", "cute"],
    ),
    (
        MusicMood::Romantic,
        &[
            "拥抱",
            "亲吻",
            "我爱你",
            "牵手",
            "浪漫",
            "心动",
            "一生一世",
            "愛してる",
            "抱きしめ",
            "恋をし",
        ],
        &["kiss", "romance", "lover", "valentine", "forever"],
    ),
    (
        MusicMood::Healing,
        &[
            "温暖",
            "阳光",
            "陪伴",
            "别怕",
            "会好的",
            "治愈",
            "大丈夫",
            "そばにいる",
            "光が",
        ],
        &["heal", "healing", "hope", "warm", "shelter"],
    ),
    (
        MusicMood::Relaxed,
        &["微风", "午后", "悠闲", "散步", "慢慢走", "のんびり"],
        &["breeze", "chill", "easy", "lazy"],
    ),
    (
        MusicMood::Calm,
        &["宁静", "平静", "安静地", "静か"],
        &["calm", "peace", "quiet", "silence"],
    ),
    (
        MusicMood::Dreamy,
        &["梦境", "星空", "银河", "云端", "宇宙", "夢の中", "銀河"],
        &[
            "dream",
            "dreams",
            "dreaming",
            "stars",
            "galaxy",
            "moonlight",
        ],
    ),
    (
        MusicMood::Longing,
        &[
            "想念",
            "思念",
            "想你",
            "回忆",
            "从前",
            "那年",
            "当年",
            "会いたい",
            "思い出",
            "あの日",
            "懐かし",
        ],
        &["miss", "missing", "remember", "memories", "yesterday"],
    ),
    (
        MusicMood::Lonely,
        &[
            "孤独",
            "孤单",
            "寂寞",
            "一个人",
            "没有人懂",
            "独り",
            "ひとりぼっち",
            "寂しい",
        ],
        &["lonely", "alone", "lonesome"],
    ),
    (
        MusicMood::Sad,
        &[
            "眼泪",
            "哭泣",
            "难过",
            "悲伤",
            "泪水",
            "泪流",
            "遗憾",
            "涙",
            "悲しい",
            "悲しみ",
            "泣いて",
            "泣き",
        ],
        &["cry", "crying", "tears", "sad", "sorrow"],
    ),
    (
        MusicMood::Heartbroken,
        &[
            "分手",
            "心碎",
            "离开我",
            "忘了我",
            "不爱我",
            "辜负",
            "背叛",
            "心痛",
            "さよなら",
            "別れ",
        ],
        &["goodbye", "heartbreak", "heartbroken", "broken", "ex"],
    ),
    (
        MusicMood::Melancholy,
        &[
            "绝望",
            "崩溃",
            "黑暗中",
            "窒息",
            "麻木",
            "厌倦",
            "死にたい",
            "消えたい",
            "絶望",
        ],
        &["numb", "hopeless", "drowning", "depressed", "empty"],
    ),
    (
        MusicMood::Tense,
        &[
            "危险", "逃离", "深渊", "恐惧", "杀戮", "狂気", "地獄", "呪い",
        ],
        &["danger", "kill", "demon", "hell", "scream", "nightmare"],
    ),
];

/// 返回每种情绪 0..1 的证据强度；同一句反复唱只算两次，避免副歌一句话定调
pub(super) fn evidence(lines: &[String]) -> HashMap<MusicMood, f32> {
    let mut repeats: HashMap<String, u32> = HashMap::new();
    for line in lines {
        *repeats.entry(line.trim().to_lowercase()).or_default() += 1;
    }
    let mut hits: HashMap<MusicMood, f32> = HashMap::new();
    for (line, count) in &repeats {
        let words = affirmed_words(line);
        for (mood, phrases, terms) in LEXICON {
            let found = phrases
                .iter()
                .filter(|phrase| affirmed_phrase(line, phrase))
                .count()
                + terms.iter().filter(|term| words.contains(**term)).count();
            if found > 0 {
                *hits.entry(*mood).or_default() += ((*count).min(2) * found.min(2) as u32) as f32;
            }
        }
    }
    hits.into_iter()
        .map(|(mood, hit)| (mood, 1.0 - (-hit / SATURATION).exp()))
        .collect()
}

/// 没被否定的英文词。否定只撤销附近的证据，不猜反义词，也不跨标点或分句；
/// 否定词后面紧跟的第一个非修饰语承接否定，再出现一个否定词则负负得正
fn affirmed_words(line: &str) -> HashSet<String> {
    let line = line.replace('’', "'");
    let mut affirmed = HashSet::new();
    let mut end = 0;
    let mut remaining = 0;
    for (start, raw) in ascii_words(&line) {
        if remaining > 0 && has_break(&line[end..start]) {
            remaining = 0;
        }
        let word = raw.trim_matches('\'');
        remaining = if is_negator(word) {
            if remaining == 0 {
                MAX_MODIFIERS + 1
            } else {
                0
            }
        } else if remaining == 0 {
            affirmed.insert(word.to_owned());
            0
        } else if MODIFIERS.contains(&word) {
            remaining - 1
        } else {
            0
        };
        end = start + raw.len();
    }
    affirmed
}

/// 连续的小写英文字母与撇号，连同它们在行内的起点
fn ascii_words(line: &str) -> Vec<(usize, &str)> {
    let mut words = Vec::new();
    let mut start = None;
    for (index, char) in line.char_indices() {
        let inside = char.is_ascii_lowercase() || char == '\'';
        match (inside, start) {
            (true, None) => start = Some(index),
            (false, Some(from)) => {
                words.push((from, &line[from..index]));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(from) = start {
        words.push((from, &line[from..]));
    }
    words
}

fn is_negator(word: &str) -> bool {
    NEGATIVES.contains(&word) || word.ends_with("n't")
}

/// 两个词之间除了同一行内的空白还有别的东西，例如标点或换行
fn has_break(gap: &str) -> bool {
    gap.chars().any(|char| !is_inline_space(char))
}

fn is_inline_space(char: char) -> bool {
    char.is_whitespace() && char != '\n' && char != '\r'
}

/// 这一行里至少有一处 `phrase` 没被前面的否定词或后面的日语否定结尾否定
fn affirmed_phrase(line: &str, phrase: &str) -> bool {
    let mut from = 0;
    while let Some(offset) = line[from..].find(phrase) {
        let start = from + offset;
        let end = start + phrase.len();
        let denied = NEGATIVE_ENDINGS
            .iter()
            .any(|ending| line[end..].starts_with(ending));
        if !denied && !negated_before(&line[..start]) {
            return true;
        }
        from = end;
    }
    false
}

/// 只检查词组之外的修饰语，保留 “不放弃” 和 “没有人懂” 等固定表达
fn negated_before(before: &str) -> bool {
    let mut rest = before;
    let mut negated = false;
    for _ in 0..=MAX_MODIFIERS {
        rest = rest.trim_end_matches(is_inline_space);
        if let Some(negator) = NEGATORS.iter().find(|word| rest.ends_with(*word)) {
            negated = !negated;
            rest = &rest[..rest.len() - negator.len()];
        } else if let Some(particle) = PARTICLES.iter().find(|word| rest.ends_with(*word)) {
            rest = &rest[..rest.len() - particle.len()];
        } else {
            return negated;
        }
    }
    negated
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(lines: &[&str]) -> HashMap<MusicMood, f32> {
        evidence(
            &lines
                .iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn every_mood_has_its_own_words() {
        assert!(LEXICON.iter().map(|entry| &entry.0).eq(MusicMood::ALL));
    }

    #[test]
    fn chinese_matches_inside_a_line_and_english_needs_the_whole_word() {
        assert!(read(&["我的眼泪落下"]).contains_key(&MusicMood::Sad));
        assert!(read(&["I'm GLAD you came"]).contains_key(&MusicMood::Happy));
        assert!(read(&["Gladiator"]).is_empty());
        assert!(read(&[]).is_empty());
    }

    #[test]
    fn a_repeated_line_counts_at_most_twice() {
        let twice = read(&["眼泪", "眼泪"])[&MusicMood::Sad];
        assert_eq!(read(&["眼泪"; 9])[&MusicMood::Sad], twice);
        assert!(read(&["眼泪"])[&MusicMood::Sad] < twice);
        assert!(twice < 1.0);
    }

    #[test]
    fn negation_suppresses_the_match_without_inventing_an_opposite_mood() {
        for line in [
            "不微笑",
            "不得微笑",
            "不开心",
            "不開心",
            "並不太快樂",
            "并不太开心",
            "不是很快乐",
            "一点也不开心",
            "我不再孤独",
            "没有希望也没有眼泪",
            "not happy",
            "not at all happy",
            "I’m NOT so happy",
            "isn't very happy",
            "never sad",
            "I can't smile",
            "no more tears",
            "without hope",
            "大丈夫じゃない",
        ] {
            assert!(read(&[line]).is_empty(), "{line}");
        }
    }

    #[test]
    fn negation_stays_local_and_keeps_later_assertions() {
        let happy = read(&["happy"]);
        for line in [
            "不开心，但今天很开心",
            "不是不开心",
            "不得不微笑",
            "不能不微笑",
            "特别开心",
            "not unhappy, happy",
            "not not happy",
            "快樂",
            "not\nhappy",
            "不\n开心",
            "not only happy",
            "not sad but happy",
            "never sad. happy",
            "not happy, happy",
            "no! happy",
        ] {
            assert_eq!(read(&[line]), happy, "{line}");
        }
        assert_eq!(read(&["not", "happy"]), happy);
    }

    #[test]
    fn modifiers_keep_negation_local_to_the_next_few_words() {
        let happy = read(&["happy"]);
        assert!(read(&["not\tat all very happy"]).is_empty());
        assert_eq!(read(&["not at all very very happy"]), happy);
        assert_eq!(read(&["not at all\rhappy"]), happy);
        assert_eq!(read(&["isn't ever not happy"]), happy);
    }

    #[test]
    fn fixed_phrases_retain_their_own_meaning_and_count_once() {
        let single = read(&["happy"])[&MusicMood::Happy];
        for (line, mood) in [
            ("不放弃", MusicMood::Passionate),
            ("别怕", MusicMood::Healing),
            ("不爱我", MusicMood::Heartbroken),
            ("没有人懂", MusicMood::Lonely),
            ("星空", MusicMood::Dreamy),
        ] {
            assert_eq!(read(&[line])[&mood], single, "{line}");
        }
    }
}
