//! 逐曲音乐情绪（对齐 Android `data/stats/insight`）：平台标签与本地分析各存一行，
//! 读取时合成一份结论。结论只留在本机，不进同步存档；同步来的播放统计按身份键对上它

mod fusion;
mod netease;
mod store;

pub use netease::{mood_of, platform_subject, PlatformSubject};
pub use store::{find, read_moods, save, InsightRecord};

use neri_model::insight::InsightSource;

/// 算法或标签规则变化后加一，旧版本的结论会重新得出；与 Android 的版本号各自独立演进。
///
/// 本地第 4 版：被否定的歌词不算证据，恒定音调与噪声不给结论，
/// 情绪与速度只用曲内相对的声学线索和大小调（对齐 Android #991–#993）
pub const fn revision(source: InsightSource) -> i64 {
    match source {
        InsightSource::Netease => 1,
        InsightSource::Local => 4,
    }
}

const EMPTY_ANSWER_TTL_MS: i64 = 14 * 24 * 60 * 60 * 1_000;

/// 还要不要向平台询问。
///
/// 匹配的曲目换了、录音时长变了，旧答案都不算数；空答案过了有效期再问一次，平台可能后来补录
pub fn needs_platform_lookup(
    known: Option<&InsightRecord>,
    subject: &PlatformSubject,
    duration_ms: u64,
    now_ms: i64,
) -> bool {
    let Some(known) = known else {
        return true;
    };
    known.revision < revision(InsightSource::Netease)
        || known.subject.as_deref() != Some(subject.song_id.to_string().as_str())
        || !InsightSource::Netease.covers_audio(known.audio_ms, Some(duration_ms))
        || known.moods.is_empty() && now_ms - known.updated_at > EMPTY_ANSWER_TTL_MS
}

/// 同一版录音只分析一次；换了音源、时长对不上时重新分析
pub fn needs_local_analysis(known: Option<&InsightRecord>, playing_ms: u64) -> bool {
    known.is_none_or(|known| {
        known.revision < revision(InsightSource::Local)
            || !InsightSource::Local.covers_audio(known.audio_ms, Some(playing_ms))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 24 * 60 * 60 * 1_000;

    fn record(source: InsightSource) -> InsightRecord {
        InsightRecord {
            moods: Vec::new(),
            tags: Vec::new(),
            bpm: None,
            subject: Some("186016".into()),
            audio_ms: Some(269_000),
            revision: revision(source),
            updated_at: 0,
        }
    }

    #[test]
    fn the_platform_is_asked_again_only_when_the_old_answer_no_longer_applies() {
        let subject = PlatformSubject {
            song_id: 186_016,
            direct: true,
        };
        let ask = |known: &InsightRecord, duration, now| {
            needs_platform_lookup(Some(known), &subject, duration, now)
        };
        assert!(needs_platform_lookup(None, &subject, 269_000, 0));
        let empty = record(InsightSource::Netease);
        assert!(!ask(&empty, 269_000, 14 * DAY));
        assert!(ask(&empty, 269_000, 14 * DAY + 1));
        assert!(!ask(&empty, 0, DAY), "时长未知时不作判断");
        assert!(ask(&empty, 300_000, DAY));
        let mut answered = empty.clone();
        answered.moods = mood_of(&["浪漫".into()], &[], None).moods;
        assert!(!ask(&answered, 269_000, 400 * DAY));
        answered.subject = Some("1".into());
        assert!(ask(&answered, 269_000, DAY));
    }

    #[test]
    fn one_recording_is_analysed_once() {
        let mut known = record(InsightSource::Local);
        assert!(needs_local_analysis(None, 269_000));
        assert!(!needs_local_analysis(Some(&known), 270_000));
        assert!(needs_local_analysis(Some(&known), 320_000));
        known.revision = 0;
        assert!(needs_local_analysis(Some(&known), 269_000));
    }

    /// 旧版算法的本地结论（包括判断不出来的空结论）都要按新算法重算一次
    #[test]
    fn local_answers_from_the_previous_algorithm_are_recomputed() {
        let mut known = record(InsightSource::Local);
        known.revision = 3;
        assert!(needs_local_analysis(Some(&known), 269_000));
        known.revision = revision(InsightSource::Local);
        assert!(!needs_local_analysis(Some(&known), 269_000));
    }
}
