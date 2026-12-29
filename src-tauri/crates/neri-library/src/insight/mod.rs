//! 逐曲音乐情绪（对齐 Android `data/stats/insight`）：平台标签与本地分析各存一行，
//! 读取时合成一份结论。结论跟着收听统计一起同步，按身份键对上

mod exchange;
mod fusion;
mod netease;
mod store;

pub(crate) use exchange::known_moods;
pub use exchange::learn_moods;
pub use netease::{mood_of, platform_subject, PlatformSubject};
pub use store::{find, read_moods, save, save_matched_lookup, InsightRecord};

use neri_model::insight::InsightSource;

/// 算法或标签规则变化后加一，旧版本的结论会重新得出。
/// 结论会同步，同一个版本号在 Android 和 iOS 上必须指同一套规则，要改就一起改。
///
/// 本地第 7 版加入了一个小网络，与手写规则各占一半；网易云第 2 版扩充了标签词表
pub const fn revision(source: InsightSource) -> i64 {
    match source {
        InsightSource::Netease => 2,
        InsightSource::Local => 7,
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
    // 旧记录里曲风和场景共用一列，丢失了原始标签顺序，只补查可能新增的情绪
    known.revision < 1
        || known.revision == 1 && netease::contains_mood(&known.tags)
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
    fn only_old_platform_tags_that_may_contain_new_moods_need_an_early_refresh() {
        let subject = PlatformSubject {
            song_id: 186_016,
            direct: true,
        };
        let ask =
            |known: &InsightRecord| needs_platform_lookup(Some(known), &subject, 269_000, DAY);
        let mut known = record(InsightSource::Netease);
        known.revision = 1;
        known.tags = vec!["民谣".into(), "助眠".into()];
        assert!(!ask(&known));
        known.tags.push(" 心碎 ".into());
        assert!(ask(&known));
        known.moods = mood_of(&["孤独".into()], &[], None).moods;
        assert!(ask(&known));
        known.revision = revision(InsightSource::Netease);
        assert!(!ask(&known));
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
        for old in [3, 4, 5] {
            known.revision = old;
            assert!(needs_local_analysis(Some(&known), 269_000));
        }
        known.moods = mood_of(&["平静".into()], &[], None).moods;
        assert!(needs_local_analysis(Some(&known), 269_000));
        known.revision = revision(InsightSource::Local);
        assert!(!needs_local_analysis(Some(&known), 269_000));
    }
}
