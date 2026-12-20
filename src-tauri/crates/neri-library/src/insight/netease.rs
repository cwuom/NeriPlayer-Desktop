//! 网易云侧：把业务标签分成情绪与场景，并确定一首歌对应哪首平台曲目

use neri_model::insight::{InsightSource, MoodShare, MusicMood, TrackMood};
use neri_model::sync::models::trimmed_text;
use neri_model::TrackInfo;

/// 平台把「悲伤」「KTV」「助眠」放在同一组里返回，只有真正描述情绪的才进情绪画像；
/// 其余原样保留为标签，不认识的词同样归入标签，不猜测含义
const MOOD_TAGS: &[(&str, MusicMood)] = &[
    ("欢快", MusicMood::Happy),
    ("快乐", MusicMood::Happy),
    ("活力", MusicMood::Energetic),
    ("动感", MusicMood::Energetic),
    ("狂欢", MusicMood::Euphoric),
    ("兴奋", MusicMood::Euphoric),
    ("热血励志", MusicMood::Passionate),
    ("热血", MusicMood::Passionate),
    ("励志", MusicMood::Passionate),
    ("激情", MusicMood::Passionate),
    ("自信", MusicMood::Confident),
    ("甜蜜", MusicMood::Sweet),
    ("浪漫", MusicMood::Romantic),
    ("治愈", MusicMood::Healing),
    ("温暖", MusicMood::Healing),
    ("感动", MusicMood::Healing),
    ("放松", MusicMood::Relaxed),
    ("平静", MusicMood::Calm),
    ("安静", MusicMood::Calm),
    ("冥想", MusicMood::Calm),
    ("梦幻", MusicMood::Dreamy),
    ("思念", MusicMood::Longing),
    ("怀旧", MusicMood::Longing),
    ("孤独", MusicMood::Lonely),
    ("悲伤", MusicMood::Sad),
    ("伤感", MusicMood::Sad),
    ("苦情", MusicMood::Heartbroken),
    ("抑郁", MusicMood::Melancholy),
    ("紧张", MusicMood::Tense),
    ("愤怒", MusicMood::Tense),
];

fn mood_tag(tag: &str) -> Option<MusicMood> {
    MOOD_TAGS
        .iter()
        .find_map(|(word, mood)| (*word == tag.trim()).then_some(*mood))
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
