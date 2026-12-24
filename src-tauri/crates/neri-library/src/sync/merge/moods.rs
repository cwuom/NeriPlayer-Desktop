//! 各设备认出的情绪怎样合到一起（对齐 Android SyncTrackMoodPolicy）

use std::cmp::Ordering;

use super::*;
use crate::insight::revision;
use neri_model::insight::InsightSource;

/// 问过但什么都没有的不算结论；只有节拍也算有
fn is_answered(mood: &SyncTrackMood) -> bool {
    let has_text = |text: &str| !text.trim().is_empty();
    has_text(&mood.source)
        && (has_text(&mood.moods) || has_text(&mood.tags) || mood.bpm.is_some_and(|bpm| bpm > 0))
}

/// 去掉空结论，每个来源只留一条，按来源排好
pub(crate) fn normalize_moods(moods: &[SyncTrackMood]) -> Vec<SyncTrackMood> {
    let mut kept: Vec<SyncTrackMood> = Vec::new();
    for mood in moods.iter().filter(|mood| is_answered(mood)) {
        let mood = tidied(mood);
        match kept.iter_mut().find(|other| other.source == mood.source) {
            Some(other) if preference(&mood, other).is_gt() => *other = mood,
            Some(_) => {}
            None => kept.push(mood),
        }
    }
    kept.sort_by(|left, right| utf16_order(&left.source, &right.source));
    kept
}

pub(super) fn merge_moods(left: &[SyncTrackMood], right: &[SyncTrackMood]) -> Vec<SyncTrackMood> {
    if left.is_empty() && right.is_empty() {
        return Vec::new();
    }
    normalize_moods(&[left, right].concat())
}

/// `offered` 里这台设备应该记下来的部分。
///
/// 自己换过匹配的歌保留自己的结论；更新版本才会产出的结论先不动，留给升级后的版本处理
pub(crate) fn mood_lessons(
    known: &[SyncTrackMood],
    offered: &[SyncTrackMood],
) -> Vec<SyncTrackMood> {
    if known == offered {
        return Vec::new();
    }
    let mut lessons = normalize_moods(offered);
    lessons.retain(|mood| {
        let own = known.iter().find(|own| own.source == mood.source);
        is_understood(mood)
            && own.is_none_or(|own| own.subject == mood.subject && preference(mood, own).is_gt())
    });
    lessons
}

/// 这一版应用自己也会产出这样的结论
fn is_understood(mood: &SyncTrackMood) -> bool {
    InsightSource::from_key(&mood.source)
        .is_some_and(|source| i64::from(mood.revision) <= revision(source))
}

/// “没有”只留一种写法，否则内容相同的两条会被当成不同
fn tidied(mood: &SyncTrackMood) -> SyncTrackMood {
    let mut mood = mood.clone();
    mood.bpm = mood.bpm.filter(|bpm| *bpm > 0);
    mood.subject = mood.subject.filter(|subject| !subject.trim().is_empty());
    mood
}

/// 两台设备各自分析会有细微出入，取谁都行，但每台设备必须取到同一个，否则会反复互相改写
fn preference(left: &SyncTrackMood, right: &SyncTrackMood) -> Ordering {
    let subject = |mood: &SyncTrackMood| -> Option<Vec<u16>> {
        mood.subject
            .as_deref()
            .map(|subject| subject.encode_utf16().collect())
    };
    left.revision
        .cmp(&right.revision)
        .then_with(|| utf16_order(&left.moods, &right.moods))
        .then_with(|| utf16_order(&left.tags, &right.tags))
        .then_with(|| left.bpm.cmp(&right.bpm))
        .then_with(|| subject(left).cmp(&subject(right)))
}

/// Kotlin 按 UTF-16 码元比较字符串，含 emoji 的标签与 Rust 的码点顺序不同
fn utf16_order(left: &str, right: &str) -> Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::slice::from_ref;

    fn mood(source: &str, moods: &str) -> SyncTrackMood {
        SyncTrackMood {
            source: source.into(),
            moods: moods.into(),
            revision: revision(InsightSource::from_key(source).unwrap()) as i32,
            ..Default::default()
        }
    }

    #[test]
    fn each_source_keeps_one_answer_and_both_devices_pick_the_same_one() {
        let platform = SyncTrackMood {
            subject: Some("9".into()),
            ..mood("netease", "happy,1000")
        };
        let sad = mood("local", "sad,1000");
        let calm = mood("local", "calm,1000");
        let merged = merge_moods(&[platform.clone(), calm.clone()], from_ref(&sad));
        assert_eq!(merged, [sad.clone(), platform.clone()]);
        assert_eq!(
            merge_moods(from_ref(&sad), &[calm.clone(), platform]),
            merged
        );
        assert_eq!(merge_moods(&merged, &merged), merged);
        // 新算法的结论优先，不看内容
        let newer = SyncTrackMood {
            revision: sad.revision + 1,
            ..calm
        };
        assert_eq!(merge_moods(&[sad], from_ref(&newer)), [newer]);
    }

    /// 与 Kotlin 的比较结果相反：U+1F600 的码点更大，但它的第一个 UTF-16 码元更小
    #[test]
    fn ties_are_broken_in_the_same_order_as_on_android() {
        let tagged = |tags: &str| SyncTrackMood {
            tags: tags.into(),
            ..mood("netease", "happy,1000")
        };
        let (emoji, wide) = (tagged("😀"), tagged("\u{ff01}"));
        assert!(emoji.tags > wide.tags);
        assert_eq!(merge_moods(&[emoji], from_ref(&wide)), [wide]);
    }

    #[test]
    fn empty_answers_are_dropped_and_missing_values_have_one_spelling() {
        let empty = mood("local", " ");
        assert!(normalize_moods(from_ref(&empty)).is_empty());
        let tempo = SyncTrackMood {
            bpm: Some(90),
            subject: Some(" ".into()),
            ..empty
        };
        assert_eq!(normalize_moods(from_ref(&tempo))[0].subject, None);
        let silent = SyncTrackMood {
            bpm: Some(0),
            ..mood("local", "sad,1000")
        };
        assert_eq!(normalize_moods(&[silent])[0].bpm, None);
    }

    #[test]
    fn a_device_learns_only_what_fits_its_own_match_and_version() {
        let platform = |subject: &str, moods: &str| SyncTrackMood {
            subject: Some(subject.into()),
            ..mood("netease", moods)
        };
        let own = platform("9", "happy,1000");
        let better = platform("9", "sad,1000");
        assert_eq!(mood_lessons(&[], from_ref(&own)), from_ref(&own));
        assert_eq!(
            mood_lessons(from_ref(&own), from_ref(&better)),
            from_ref(&better)
        );
        assert!(mood_lessons(from_ref(&better), from_ref(&own)).is_empty());
        assert!(mood_lessons(from_ref(&own), from_ref(&own)).is_empty());
        assert!(mood_lessons(&[own], &[platform("7", "sad,1000")]).is_empty());
        let newer = SyncTrackMood {
            revision: better.revision + 1,
            ..better.clone()
        };
        let unknown = SyncTrackMood {
            source: "elsewhere".into(),
            ..better
        };
        assert!(mood_lessons(&[], &[newer, unknown]).is_empty());
    }
}
