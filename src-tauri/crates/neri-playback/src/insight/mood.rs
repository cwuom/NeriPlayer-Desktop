//! 由逐格特征得出情绪：声学线索 → 效价与唤醒度 → 可以并存的多种情绪。
//! 系数与 Android `MoodCues` / `MoodClassifier` 一致，由带情绪标签的真实歌曲拟合而来

use std::collections::HashMap;
use std::ops::Range;

use neri_model::insight::{MoodShare, MusicMood};

use super::features::{prefix_sums, TrackFeatures, BAND_COUNT, SILENCE_DB};
use super::tempo;

/// 40 Hz 起每带约 1/4 个十倍频程，前 5 带约到 160 Hz
const BASS_BANDS: usize = 5;
const MIN_CLARITY: f32 = 0.08;
const SMOOTH_SECONDS: f32 = 1.6;
const SILENCE_DROP_DB: f32 = 22.0;

const MAX_MOODS: usize = 4;
const KEEP_RATIO: f32 = 0.5;
const SPREAD: f32 = 0.2;
const LYRIC_GAIN: f32 = 3.0;
const LYRIC_TONE: f32 = 0.44;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct MoodCues {
    pub arousal: f32,
    /// 只含声音给出的部分，歌词在分类时再补充
    pub valence: f32,
    pub bpm: Option<u32>,
}

/// 从头到尾没有声音时返回 None，否则公式里的常数项会凭空给出一种情绪
pub(super) fn read_cues(features: &TrackFeatures) -> Option<MoodCues> {
    let audible = audible_range(features)?;
    let tempo = tempo::estimate(&features.onset, features.onset_rate);
    let level = intensity(features);
    let loud = scale(
        quantile(&features.loudness[audible.clone()], 0.7),
        -20.0,
        -6.0,
    );
    let bright = scale(
        quantile(&features.centroid[audible.clone()], 0.5),
        1_000.0,
        3_400.0,
    );
    let consonant = scale(quantile(&features.harmonicity, 0.5), 0.80, 0.95);
    let punch = scale(quantile(&features.onset, 0.9), 0.10, 0.70);
    let bass = scale(bass_share(features, audible), 0.10, 0.55);
    let drive = 0.45 * bass + 0.30 * tempo.clarity + 0.25 * punch;
    // 主副歌落差大的多是抒情歌，鼓点干脆的多半轻快
    let swell = scale(quantile(&level, 0.9) - quantile(&level, 0.15), 0.12, 0.50);
    Some(MoodCues {
        arousal: 0.12 + 0.28 * loud + 0.36 * bright + 0.26 * drive - 0.15 * consonant,
        valence: 0.56 + 0.27 * punch - 0.29 * swell,
        bpm: (tempo.clarity >= MIN_CLARITY).then(|| tempo.bpm.round() as u32),
    })
}

/// 返回按占比降序的情绪，总和为 1；至少一种，至多 [`MAX_MOODS`] 种。
///
/// 离得越近占比越高，所以相邻的情绪会自然并存。歌词词义先整体拉动效价，再推高具体的情绪；
/// 两者都只作用在本来就说得通的邻域里，几个伤感的词不会把一首快歌判成悲伤
pub(super) fn classify(cues: &MoodCues, lyrics: &HashMap<MusicMood, f32>) -> Vec<MoodShare> {
    let evidence = |mood: MusicMood| lyrics.get(&mood).copied().unwrap_or(0.0);
    let tone: f32 = MusicMood::ALL
        .iter()
        .map(|mood| (mood.valence() - 0.5) * evidence(*mood))
        .sum();
    let valence = (cues.valence + LYRIC_TONE * tone).clamp(0.0, 1.0);
    let arousal = cues.arousal.clamp(0.0, 1.0);
    let mut scored: Vec<MoodShare> = MusicMood::ALL
        .iter()
        .map(|&mood| {
            let dv = (valence - mood.valence()) / SPREAD;
            let da = (arousal - mood.arousal()) / SPREAD;
            let near = (-0.5 * (dv * dv + da * da)).exp();
            MoodShare {
                mood,
                weight: near * (1.0 + LYRIC_GAIN * evidence(mood)),
            }
        })
        .collect();
    scored.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    scored.truncate(MAX_MOODS);
    let strongest = scored[0].weight;
    scored.retain(|share| share.weight >= strongest * KEEP_RATIO);
    let total: f32 = scored.iter().map(|share| share.weight).sum();
    for share in &mut scored {
        share.weight /= total;
    }
    scored
}

/// 去掉首尾静音后的格范围；数字静音不参与定门槛，有的文件大半是空白
fn audible_range(features: &TrackFeatures) -> Option<Range<usize>> {
    let sounding: Vec<f32> = features
        .loudness
        .iter()
        .copied()
        .filter(|level| *level > SILENCE_DB)
        .collect();
    if sounding.is_empty() {
        return None;
    }
    let threshold = (quantile(&sounding, 0.5) - SILENCE_DROP_DB).max(SILENCE_DB);
    let first = features
        .loudness
        .iter()
        .position(|level| *level > threshold)?;
    let last = features
        .loudness
        .iter()
        .rposition(|level| *level > threshold)?;
    Some(first..last + 1)
}

fn bass_share(features: &TrackFeatures, audible: Range<usize>) -> f32 {
    let (mut low, mut total) = (0.0, 0.0);
    for cell in
        features.bands[audible.start * BAND_COUNT..audible.end * BAND_COUNT].chunks(BAND_COUNT)
    {
        for (band, level) in cell.iter().enumerate() {
            let power = 10f64.powf(f64::from(*level) / 10.0);
            total += power;
            if band < BASS_BANDS {
                low += power;
            }
        }
    }
    if total <= 0.0 {
        0.0
    } else {
        (low / total) as f32
    }
}

/// 逐格的“有多满”，0..1。每个分量都先按本曲自己的中位数与四分位距归一，
/// 因此安静的民谣和被压得很满的电子乐用同一把尺子
fn intensity(features: &TrackFeatures) -> Vec<f32> {
    let vocal: Vec<f32> = features
        .harmonicity
        .iter()
        .zip(&features.center)
        .map(|(peaks, center)| peaks * center)
        .collect();
    let loud = robust_scale(&features.loudness, 2.5);
    let dense = robust_scale(&band_density(features), 0.08);
    let onset = robust_scale(&onset_per_cell(features), 0.02);
    let bright = robust_scale(&features.centroid, 180.0);
    let vocal = robust_scale(&vocal, 0.05);
    let raw: Vec<f32> = (0..features.cells())
        .map(|cell| {
            0.40 * loud[cell]
                + 0.20 * dense[cell]
                + 0.14 * onset[cell]
                + 0.12 * bright[cell]
                + 0.14 * vocal[cell]
        })
        .collect();
    let radius = ((SMOOTH_SECONDS / features.cell_seconds).round() as usize / 2).max(1);
    smoothed(&raw, radius)
}

/// 同时发声的频带占比；副歌铺满，主歌通常只占一部分
fn band_density(features: &TrackFeatures) -> Vec<f32> {
    let ceiling: [f32; BAND_COUNT] = std::array::from_fn(|band| {
        let levels: Vec<f32> = features
            .bands
            .iter()
            .skip(band)
            .step_by(BAND_COUNT)
            .copied()
            .collect();
        quantile(&levels, 0.95)
    });
    features
        .bands
        .chunks(BAND_COUNT)
        .map(|cell| {
            let filled: f32 = cell
                .iter()
                .zip(ceiling)
                .map(|(level, top)| (1.0 - (top - level) / 24.0).clamp(0.0, 1.0))
                .sum();
            filled / BAND_COUNT as f32
        })
        .collect()
}

fn onset_per_cell(features: &TrackFeatures) -> Vec<f32> {
    let per_cell = features.cell_seconds * features.onset_rate;
    (0..features.cells())
        .map(|cell| {
            let from = (cell as f32 * per_cell).round() as usize;
            let until = ((cell + 1) as f32 * per_cell).round() as usize;
            let part = features
                .onset
                .get(from..until.min(features.onset.len()))
                .unwrap_or_default();
            part.iter().sum::<f32>() / part.len().max(1) as f32
        })
        .collect()
}

fn smoothed(values: &[f32], radius: usize) -> Vec<f32> {
    let sums = prefix_sums(values);
    (0..values.len())
        .map(|index| {
            let from = index.saturating_sub(radius);
            let until = (index + radius + 1).min(values.len());
            ((sums[until] - sums[from]) / (until - from) as f64) as f32
        })
        .collect()
}

/// 映射到 0..1：中位数落在 0.5，四分位距小于 `floor` 时不放大噪声
fn robust_scale(values: &[f32], floor: f32) -> Vec<f32> {
    let median = quantile(values, 0.5);
    let spread = (quantile(values, 0.85) - quantile(values, 0.15)).max(floor);
    values
        .iter()
        .map(|value| (0.5 + 0.5 * (value - median) / spread).clamp(0.0, 1.0))
        .collect()
}

fn quantile(values: &[f32], fraction: f32) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted[((sorted.len() - 1) as f32 * fraction).round() as usize]
}

fn scale(value: f32, low: f32, high: f32) -> f32 {
    ((value - low) / (high - low)).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cues(valence: f32, arousal: f32) -> MoodCues {
        MoodCues {
            arousal,
            valence,
            bpm: None,
        }
    }

    #[test]
    fn neighbouring_moods_share_the_result_and_sum_to_one() {
        let moods = classify(&cues(0.62, 0.36), &HashMap::new());
        assert_eq!(moods[0].mood, MusicMood::Healing);
        assert!((2..=MAX_MOODS).contains(&moods.len()));
        assert!((moods.iter().map(|share| share.weight).sum::<f32>() - 1.0).abs() < 1e-5);
        assert!(moods
            .windows(2)
            .all(|pair| pair[0].weight >= pair[1].weight));
    }

    #[test]
    fn sad_words_turn_a_slow_song_but_not_a_fast_one() {
        let sad = HashMap::from([(MusicMood::Sad, 0.9), (MusicMood::Longing, 0.6)]);
        assert_eq!(classify(&cues(0.40, 0.34), &sad)[0].mood, MusicMood::Sad);
        let fast = classify(&cues(0.70, 0.85), &sad);
        assert!(fast.iter().all(|share| share.mood != MusicMood::Sad));
    }

    #[test]
    fn extreme_input_still_has_a_nearest_mood() {
        assert!(!classify(&cues(9.0, -9.0), &HashMap::new()).is_empty());
    }

    #[test]
    fn quantiles_round_to_an_actual_value() {
        assert_eq!(quantile(&[], 0.5), 0.0);
        assert_eq!(quantile(&[3.0, 1.0, 2.0], 0.5), 2.0);
        assert_eq!(quantile(&[1.0, 2.0], 0.9), 2.0);
    }

    #[test]
    fn leading_and_trailing_silence_is_not_audible() {
        let mut features = TrackFeatures {
            loudness: vec![SILENCE_DB, SILENCE_DB, -12.0, -10.0, -60.0, -11.0, -70.0],
            ..Default::default()
        };
        assert_eq!(audible_range(&features), Some(2..6));
        features.loudness.fill(SILENCE_DB);
        assert_eq!(audible_range(&features), None);
    }
}
