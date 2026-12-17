//! 歌词词义证据：只收歧义小的词；中文和日文按子串匹配，英文按整词匹配，避免 “glad” 命中 “gladiator”

use std::collections::{HashMap, HashSet};

use neri_model::insight::MusicMood;

const SATURATION: f32 = 3.2;

/// 情绪、按子串匹配的短语、按整词匹配的英文词；与 Android `LyricMoodLexicon` 一致
type Entry = (MusicMood, &'static [&'static str], &'static [&'static str]);

const LEXICON: &[Entry] = &[
    (
        MusicMood::Happy,
        &["开心", "快乐", "欢笑", "微笑", "嬉しい", "楽しい", "笑顔"],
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
        &[
            "梦境",
            "星空",
            "银河",
            "云端",
            "宇宙",
            "夢の中",
            "星空",
            "銀河",
        ],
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
        let words: HashSet<&str> = line
            .split(|c: char| !c.is_ascii_lowercase() && c != '\'')
            .collect();
        for (mood, phrases, terms) in LEXICON {
            let found = phrases
                .iter()
                .filter(|phrase| line.contains(*phrase))
                .count()
                + terms.iter().filter(|term| words.contains(*term)).count();
            if found > 0 {
                *hits.entry(*mood).or_default() += ((*count).min(2) * found.min(2) as u32) as f32;
            }
        }
    }
    hits.into_iter()
        .map(|(mood, hit)| (mood, 1.0 - (-hit / SATURATION).exp()))
        .collect()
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
}
