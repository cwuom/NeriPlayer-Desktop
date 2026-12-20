//! 网易云侧：把业务标签分成情绪与场景，并确定一首歌对应哪首平台曲目

use neri_model::insight::{InsightSource, MoodShare, MusicMood, TrackMood};
use neri_model::sync::models::trimmed_text;
use neri_model::TrackInfo;

/// 平台把「悲伤」「KTV」「助眠」放在同一组里返回，只有真正描述情绪的才进情绪画像；
/// 其余原样保留为标签，不认识的词同样归入标签，不猜测含义
fn mood_tag(tag: &str) -> Option<MusicMood> {
    match tag.trim() {
        "欢快" | "快乐" | "开心" | "愉悦" | "愉快" | "欢乐" | "喜悦" | "歡快" | "快樂" | "開心" => {
            Some(MusicMood::Happy)
        }
        "活力" | "动感" | "动感十足" | "活力四射" | "元气" | "充满活力" | "動感" | "元氣" => {
            Some(MusicMood::Energetic)
        }
        "狂欢" | "兴奋" | "亢奋" | "狂喜" | "狂歡" | "興奮" | "亢奮" => {
            Some(MusicMood::Euphoric)
        }
        "热血励志" | "热血" | "励志" | "激情" | "激昂" | "激励" | "振奋" | "慷慨激昂" | "熱血"
        | "勵志" => Some(MusicMood::Passionate),
        "自信" | "自信满满" | "信心满满" | "无畏" | "自信滿滿" | "無畏" => {
            Some(MusicMood::Confident)
        }
        "甜蜜" | "甜美" | "甜甜" | "甜蜜幸福" | "甜蜜恋爱" | "甜蜜戀愛" => {
            Some(MusicMood::Sweet)
        }
        "浪漫" | "温馨浪漫" | "柔情" | "深情" | "浪漫甜蜜" | "溫馨浪漫" => {
            Some(MusicMood::Romantic)
        }
        "治愈" | "温暖" | "感动" | "暖心" | "温馨" | "疗愈" | "治癒" | "溫暖" | "療癒" => {
            Some(MusicMood::Healing)
        }
        "放松" | "轻松" | "悠闲" | "惬意" | "舒心" | "慵懒" | "放鬆" | "輕鬆" | "悠閒" => {
            Some(MusicMood::Relaxed)
        }
        "平静" | "安静" | "冥想" | "宁静" | "安宁" | "静谧" | "平和" | "平靜" | "安靜" | "寧靜" => {
            Some(MusicMood::Calm)
        }
        "梦幻" | "空灵" | "迷幻梦境" | "如梦似幻" | "夢幻" | "空靈" => {
            Some(MusicMood::Dreamy)
        }
        "思念" | "怀旧" | "想念" | "怀念" | "眷恋" | "乡愁" | "相思" | "懷舊" | "懷念" | "鄉愁" => {
            Some(MusicMood::Longing)
        }
        "孤独" | "孤单" | "寂寞" | "孤寂" | "落寞" | "孤獨" | "孤單" => {
            Some(MusicMood::Lonely)
        }
        "悲伤" | "伤感" | "悲情" | "伤心" | "难过" | "哀伤" | "悲痛" | "悲傷" | "傷感" | "傷心" => {
            Some(MusicMood::Sad)
        }
        "苦情" | "心碎" | "心痛" | "失恋" | "撕心裂肺" | "失戀" => {
            Some(MusicMood::Heartbroken)
        }
        "抑郁" | "忧郁" | "忧伤" | "惆怅" | "低落" | "压抑" | "消沉" | "憂鬱" | "憂傷" | "抑鬱" => {
            Some(MusicMood::Melancholy)
        }
        "紧张" | "愤怒" | "焦虑" | "不安" | "恐惧" | "紧迫" | "緊張" | "憤怒" | "焦慮" | "恐懼" => {
            Some(MusicMood::Tense)
        }
        _ => None,
    }
}

pub fn contains_mood(tags: &[String]) -> bool {
    tags.iter().any(|tag| mood_tag(tag).is_some())
}

/// 由百科的标签与曲风得出情绪；平台可能只给曲风，此时 `moods` 为空，标签仍然有效
pub fn mood_of(tags: &[String], genres: &[String], bpm: Option<u32>) -> TrackMood {
    let mut found: Vec<MusicMood> = Vec::new();
    for mood in tags.iter().filter_map(|tag| mood_tag(tag)) {
        if !found.contains(&mood) {
            found.push(mood);
        }
    }
    // 平台按相关度排序但不给分数，用逐级递减的权重还原主次
    let weight = |index: usize| 1.0 / (1.0 + 0.35 * index as f32);
    let total: f32 = (0..found.len()).map(weight).sum();
    TrackMood {
        moods: found
            .into_iter()
            .enumerate()
            .map(|(index, mood)| MoodShare {
                mood,
                weight: weight(index) / total,
            })
            .collect(),
        tags: genres
            .iter()
            .chain(tags.iter().filter(|tag| mood_tag(tag).is_none()))
            .map(|tag| tag.trim().to_string())
            .filter(|tag| !tag.is_empty())
            .collect(),
        bpm,
        source: InsightSource::Netease,
        supplement: None,
    }
}

/// 一首歌对应的网易云曲目
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformSubject {
    pub song_id: u64,
    /// 歌曲本身就来自网易云；否则只是歌词匹配到的，要先核对录音时长
    pub direct: bool,
}

/// 只看已有信息，不产生请求
pub fn platform_subject(track: &TrackInfo) -> Option<PlatformSubject> {
    let positive = |text: &str| text.trim().parse::<u64>().ok().filter(|id| *id > 0);
    if let Some(song_id) = track.id.strip_prefix("netease:").and_then(positive) {
        return Some(PlatformSubject {
            song_id,
            direct: true,
        });
    }
    let payload = track.sync_payload.as_ref()?;
    let platform: String = payload
        .matched_lyric_source
        .as_deref()?
        .chars()
        .filter(char::is_ascii_alphabetic)
        .collect();
    if !["cloudmusic", "netease"]
        .iter()
        .any(|name| platform.eq_ignore_ascii_case(name))
    {
        return None;
    }
    let matched = trimmed_text(payload.matched_song_id.as_deref())?;
    Some(PlatformSubject {
        song_id: positive(matched.strip_prefix("netease:").unwrap_or(matched))?,
        direct: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use neri_model::sync::models::SyncSong;
    use neri_model::TrackSource;

    fn texts(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn mood_words_become_moods_and_everything_else_stays_a_tag() {
        let found = mood_of(
            &texts(&["伤感", "KTV", " 悲伤 ", "思念"]),
            &texts(&["流行-华语流行"]),
            Some(137),
        );
        let moods: Vec<_> = found.moods.iter().map(|share| share.mood).collect();
        assert_eq!(moods, [MusicMood::Sad, MusicMood::Longing]);
        assert!((found.moods[0].weight - 1.35 / 2.35).abs() < 1e-5);
        assert_eq!(found.tags, ["流行-华语流行", "KTV"]);
        assert_eq!(found.bpm, Some(137));
        assert!(mood_of(&[], &texts(&["摇滚"]), None).moods.is_empty());
    }

    #[test]
    fn aliases_cover_all_moods_without_counting_synonyms_or_scenes_twice() {
        let mut tags = texts(&[
            "开心",
            "动感十足",
            "亢奋",
            "激昂",
            "自信满满",
            "甜美",
            "温馨浪漫",
            "暖心",
            "轻松",
            "宁静",
            "空灵",
            "想念",
            "孤单",
            "悲情",
            "心碎",
            "忧郁",
            "焦虑",
        ]);
        let expected = mood_of(&tags, &[], None).moods;
        let moods: Vec<_> = expected.iter().map(|share| share.mood).collect();
        assert_eq!(moods, MusicMood::ALL);

        let scenes = texts(&["伤感情歌", "安静读书", "轻音乐", "KTV", "助眠", "未知标签"]);
        assert!(!contains_mood(&scenes));
        assert!(contains_mood(&texts(&["流行", " 憂鬱 "])));
        assert_eq!(mood_tag(" 憂鬱 "), Some(MusicMood::Melancholy));
        tags.extend(texts(&[" 寂寞 ", "心碎", "憂鬱"]));
        tags.extend_from_slice(&scenes);
        let found = mood_of(&tags, &[], None);
        assert_eq!(found.moods, expected);
        assert_eq!(found.tags, scenes);
    }

    #[test]
    fn only_netease_songs_and_netease_matches_have_a_subject() {
        let track = |id: &str, matched: Option<(&str, &str)>| TrackInfo {
            id: id.into(),
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            duration_ms: 0,
            source: TrackSource::Local,
            url: String::new(),
            cover_url: None,
            added_at: 0,
            sync_payload: matched.map(|(source, song)| SyncSong {
                matched_lyric_source: Some(source.into()),
                matched_song_id: Some(song.into()),
                ..Default::default()
            }),
            playlist_key: None,
        };
        let subject = |id: &str, matched| {
            platform_subject(&track(id, matched)).map(|found| (found.song_id, found.direct))
        };
        assert_eq!(
            subject("netease:186016", Some(("CLOUD_MUSIC", "7"))),
            Some((186_016, true))
        );
        assert_eq!(
            subject("local:/a.flac", Some(("CLOUD_MUSIC", "7"))),
            Some((7, false))
        );
        assert_eq!(subject("local:/a.flac", Some(("QQ_MUSIC", "7"))), None);
        assert_eq!(subject("local:/a.flac", None), None);
        assert_eq!(subject("netease:0", None), None);
    }
}
