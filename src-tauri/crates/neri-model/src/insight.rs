//! 音乐情绪模型（对齐 Android `TrackInsight.kt`）；情绪的键会落库，改名时不能动它

use serde::{Deserialize, Serialize};

/// 情绪结论的来源
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InsightSource {
    #[default]
    Netease,
    Local,
}

impl InsightSource {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Netease => "netease",
            Self::Local => "local",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [Self::Netease, Self::Local]
            .into_iter()
            .find(|source| source.key() == key)
    }

    /// 时长为 `audio_ms` 的录音上得出的结论，能否用在时长为 `playing_ms` 的音频上；任一时长未知时不作判断。
    ///
    /// 平台时长精确到毫秒；本地时长来自解码，封装格式报告的时长本身会有几秒误差
    pub fn covers_audio(self, audio_ms: Option<u64>, playing_ms: Option<u64>) -> bool {
        let (Some(audio), Some(playing)) = (
            audio_ms.filter(|value| *value > 0),
            playing_ms.filter(|value| *value > 0),
        ) else {
            return true;
        };
        let tolerance = match self {
            Self::Netease => 1_500,
            Self::Local => (playing.saturating_mul(3) / 100).max(6_000),
        };
        audio.abs_diff(playing) <= tolerance
    }
}

macro_rules! moods {
    ($($name:ident $key:literal $valence:literal $arousal:literal;)+) => {
        /// 音乐情绪；每一种是「效价 × 唤醒度」平面上的一个点
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum MusicMood { $($name),+ }

        impl MusicMood {
            pub const ALL: &'static [Self] = &[$(Self::$name),+];

            pub const fn key(self) -> &'static str {
                match self { $(Self::$name => $key),+ }
            }

            /// 效价，0 低落 1 明快
            pub const fn valence(self) -> f32 {
                match self { $(Self::$name => $valence),+ }
            }

            /// 唤醒度，0 沉静 1 亢奋
            pub const fn arousal(self) -> f32 {
                match self { $(Self::$name => $arousal),+ }
            }
        }
    };
}

moods! {
    Happy "happy" 0.80 0.62;
    Energetic "energetic" 0.64 0.78;
    Euphoric "euphoric" 0.66 0.90;
    Passionate "passionate" 0.50 0.80;
    Confident "confident" 0.55 0.70;
    Sweet "sweet" 0.76 0.46;
    Romantic "romantic" 0.60 0.42;
    Healing "healing" 0.60 0.34;
    Relaxed "relaxed" 0.64 0.28;
    Calm "calm" 0.50 0.14;
    Dreamy "dreamy" 0.46 0.32;
    Longing "longing" 0.34 0.36;
    Lonely "lonely" 0.24 0.26;
    Sad "sad" 0.20 0.34;
    Heartbroken "heartbroken" 0.20 0.46;
    Melancholy "melancholy" 0.15 0.26;
    Tense "tense" 0.22 0.78;
}

impl MusicMood {
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|mood| mood.key() == key)
    }
}

/// 一种情绪及其占比；同一首歌的 `weight` 之和为 1
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MoodShare {
    pub mood: MusicMood,
    pub weight: f32,
}

/// 一首歌的情绪画像
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrackMood {
    /// 按占比降序，可以有多种
    pub moods: Vec<MoodShare>,
    /// 情绪之外的原文标签，例如曲风与场景
    pub tags: Vec<String>,
    pub bpm: Option<u32>,
    pub source: InsightSource,
    /// 参与补充的另一来源
    pub supplement: Option<InsightSource>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mood_keys_are_unique_and_match_the_serialized_form() {
        assert_eq!(MusicMood::ALL.len(), 17);
        for mood in MusicMood::ALL {
            assert_eq!(MusicMood::from_key(mood.key()), Some(*mood));
            assert_eq!(serde_json::to_value(mood).unwrap(), mood.key());
        }
        assert_eq!(MusicMood::from_key("unheard"), None);
    }

    #[test]
    fn platform_results_need_the_same_recording_while_local_ones_tolerate_container_drift() {
        let playing = Some(200_000);
        assert!(InsightSource::Netease.covers_audio(Some(201_500), playing));
        assert!(!InsightSource::Netease.covers_audio(Some(201_501), playing));
        assert!(InsightSource::Local.covers_audio(Some(194_000), playing));
        assert!(!InsightSource::Local.covers_audio(Some(193_999), playing));
        assert!(InsightSource::Local.covers_audio(Some(582_000), Some(600_000)));
        assert!(InsightSource::Netease.covers_audio(None, playing));
        assert!(InsightSource::Netease.covers_audio(Some(0), playing));
    }
}
