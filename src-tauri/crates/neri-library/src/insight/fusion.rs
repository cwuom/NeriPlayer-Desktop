//! 把平台标注与本地分析合成一份情绪：以平台为主，本地补充相近的几种

use neri_model::insight::{InsightSource, MoodShare, TrackMood};

const MAX_MOODS: usize = 4;
const LOCAL_MOOD_SHARE: f32 = 0.35;
const CONFLICT_DISTANCE: f32 = 0.5;

/// 情绪、标签与速度各自取有值的来源；`preferred` 为本地时不掺入平台情绪，本地没有结论才用它
pub(super) fn fuse(mut candidates: Vec<TrackMood>, preferred: InsightSource) -> Option<TrackMood> {
    candidates.sort_by_key(|mood| mood.source != preferred);
    let origin = candidates.iter().find(|mood| !mood.moods.is_empty());
    let source = origin
        .or_else(|| {
            candidates
                .iter()
                .find(|mood| !mood.tags.is_empty() || mood.bpm.is_some())
        })?
        .source;
    let moods = origin.map(|mood| mood.moods.clone()).unwrap_or_default();
    let added: Vec<MoodShare> = match source {
        InsightSource::Local => Vec::new(),
        InsightSource::Netease => candidates
            .iter()
            .filter(|mood| mood.source == InsightSource::Local)
            .flat_map(|mood| &mood.moods)
            .filter(|share| share.weight > 0.0 && agrees(share, &moods))
            .copied()
            .collect(),
    };
    let moods = if added.is_empty() {
        moods
    } else {
        blend(&moods, &added)
    };
    let supplemented = added
        .iter()
        .any(|share| moods.iter().any(|item| item.mood == share.mood));
    Some(TrackMood {
        supplement: supplemented.then_some(InsightSource::Local),
        moods,
        tags: candidates
            .iter()
            .find(|mood| !mood.tags.is_empty())
            .map(|mood| mood.tags.clone())
            .unwrap_or_default(),
        bpm: candidates.iter().find_map(|mood| mood.bpm),
        source,
    })
}

/// 伤感的歌不会同时亢奋；离平台给出的每一种情绪都很远，说明本地这次听错了
fn agrees(share: &MoodShare, known: &[MoodShare]) -> bool {
    known.iter().any(|other| {
        let valence = other.mood.valence() - share.mood.valence();
        let arousal = other.mood.arousal() - share.mood.arousal();
        valence.hypot(arousal) <= CONFLICT_DISTANCE
    })
}

fn blend(platform: &[MoodShare], local: &[MoodShare]) -> Vec<MoodShare> {
    let mut blended: Vec<MoodShare> = Vec::new();
    // 被过滤的份额还给平台，避免只剩一条微弱的本地线索时反而排到首位
    let local_share =
        LOCAL_MOOD_SHARE * local.iter().map(|share| share.weight).sum::<f32>().min(1.0);
    for (shares, portion) in [(platform, 1.0 - local_share), (local, local_share)] {
        let total: f32 = shares.iter().map(|share| share.weight).sum();
        for share in shares {
            let weight = share.weight / total * portion;
            match blended.iter_mut().find(|known| known.mood == share.mood) {
                Some(known) => known.weight += weight,
                None => blended.push(MoodShare { weight, ..*share }),
            }
        }
    }
    blended.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    blended.truncate(MAX_MOODS);
    normalize(&mut blended);
    blended
}

/// 归一到总和为 1；没有有效占比时清空
pub(super) fn normalize(shares: &mut Vec<MoodShare>) {
    let total: f32 = shares.iter().map(|share| share.weight).sum();
    if total <= 0.0 {
        shares.clear();
    }
    for share in shares {
        share.weight /= total;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neri_model::insight::MusicMood;

    fn mood(source: InsightSource, shares: &[(MusicMood, f32)], tags: &[&str]) -> TrackMood {
        TrackMood {
            moods: shares
                .iter()
                .map(|&(mood, weight)| MoodShare { mood, weight })
                .collect(),
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            bpm: None,
            source,
            supplement: None,
        }
    }

    #[test]
    fn local_moods_supplement_the_platform_unless_they_contradict_it() {
        let platform = mood(InsightSource::Netease, &[(MusicMood::Sad, 1.0)], &["流行"]);
        let local = mood(
            InsightSource::Local,
            &[(MusicMood::Longing, 0.5), (MusicMood::Euphoric, 0.5)],
            &[],
        );
        let found = fuse(
            vec![local.clone(), platform.clone()],
            InsightSource::Netease,
        )
        .unwrap();
        assert_eq!(found.source, InsightSource::Netease);
        assert_eq!(found.supplement, Some(InsightSource::Local));
        let kept: Vec<_> = found.moods.iter().map(|share| share.mood).collect();
        assert_eq!(kept, [MusicMood::Sad, MusicMood::Longing]);
        assert!((found.moods[0].weight - 0.825).abs() < 1e-5);
        assert!((found.moods[1].weight - 0.175).abs() < 1e-5);

        let found = fuse(vec![platform, local.clone()], InsightSource::Local).unwrap();
        assert_eq!(
            (found.source, found.supplement),
            (InsightSource::Local, None)
        );
        assert_eq!(found.moods, local.moods);
        assert_eq!(found.tags, ["流行"]);
    }

    #[test]
    fn filtering_conflicting_moods_does_not_promote_the_weakest_match() {
        let platform = mood(
            InsightSource::Netease,
            &[
                (MusicMood::Lonely, 0.43),
                (MusicMood::Calm, 0.32),
                (MusicMood::Melancholy, 0.25),
            ],
            &[],
        );
        let local = mood(
            InsightSource::Local,
            &[
                (MusicMood::Tense, 0.30),
                (MusicMood::Passionate, 0.27),
                (MusicMood::Confident, 0.25),
                (MusicMood::Heartbroken, 0.18),
            ],
            &[],
        );
        let found = fuse(vec![platform, local], InsightSource::Netease).unwrap();
        let kept: Vec<_> = found.moods.iter().map(|share| share.mood).collect();
        assert_eq!(
            kept,
            [
                MusicMood::Lonely,
                MusicMood::Calm,
                MusicMood::Melancholy,
                MusicMood::Heartbroken
            ]
        );
        assert!((found.moods[3].weight - 0.18 * 0.35).abs() < 1e-5);
        let total: f32 = found.moods.iter().map(|share| share.weight).sum();
        assert!((total - 1.0).abs() < 1e-5);
    }

    #[test]
    fn only_local_votes_kept_in_the_final_mix_count_as_a_supplement() {
        let platform = mood(
            InsightSource::Netease,
            &[
                (MusicMood::Lonely, 0.25),
                (MusicMood::Calm, 0.25),
                (MusicMood::Melancholy, 0.25),
                (MusicMood::Dreamy, 0.25),
            ],
            &[],
        );
        let mix = |last| {
            let local = mood(
                InsightSource::Local,
                &[
                    (MusicMood::Tense, 0.30),
                    (MusicMood::Passionate, 0.27),
                    (MusicMood::Confident, 0.25),
                    (last, 0.18),
                ],
                &[],
            );
            fuse(vec![platform.clone(), local], InsightSource::Netease).unwrap()
        };
        assert_eq!(mix(MusicMood::Heartbroken), platform);
        let merged = mix(MusicMood::Calm);
        assert_eq!(merged.supplement, Some(InsightSource::Local));
        assert_eq!(merged.moods[0].mood, MusicMood::Calm);
    }

    #[test]
    fn fully_compatible_moods_keep_the_full_local_share() {
        let platform = mood(InsightSource::Netease, &[(MusicMood::Sad, 1.0)], &[]);
        let local = mood(InsightSource::Local, &[(MusicMood::Longing, 1.0)], &[]);
        let found = fuse(vec![platform, local], InsightSource::Netease).unwrap();
        assert!((found.moods[0].weight - 0.65).abs() < 1e-5);
        assert!((found.moods[1].weight - 0.35).abs() < 1e-5);
    }

    #[test]
    fn a_source_without_moods_leaves_room_for_the_other_one() {
        let platform = mood(InsightSource::Netease, &[], &["摇滚"]);
        let local = mood(InsightSource::Local, &[(MusicMood::Tense, 1.0)], &[]);
        let found = fuse(vec![platform.clone(), local], InsightSource::Netease).unwrap();
        assert_eq!(found.source, InsightSource::Local);
        assert_eq!((found.moods.len(), found.tags.len()), (1, 1));
        let tags_only = fuse(vec![platform], InsightSource::Netease).unwrap();
        assert!(tags_only.moods.is_empty());
        let nothing = mood(InsightSource::Local, &[], &[]);
        assert_eq!(fuse(vec![nothing], InsightSource::Netease), None);
    }
}
