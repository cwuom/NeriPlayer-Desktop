//! 由逐格特征得出情绪：声学线索 → 效价与唤醒度 → 可以并存的多种情绪。
//! 线索与 Android `MoodCues` 一致：各线索围绕中性点取值，只比较曲内的相对差异，不看母带的绝对响度；
//! 分类与 Android `MoodClassifier` 一致

use std::collections::HashMap;
use std::ops::Range;

use neri_model::insight::{MoodShare, MusicMood};

use super::features::{TrackFeatures, BAND_COUNT, SILENCE_DB};
use super::tempo::{self, Tempo};
use super::tonality;

/// 40 Hz 起每带约 1/4 个十倍频程，前 5 带约到 160 Hz
const BASS_BANDS: usize = 5;
const MIN_CLARITY: f32 = 0.08;
const MIN_ONSETS_PER_SECOND: f32 = 0.5;
const SILENCE_DROP_DB: f32 = 22.0;
/// 比最响处低这么多以内的格才算在发声
const ACTIVE_RANGE_DB: f32 = 24.0;
/// 有声时间不足时谈不上情绪，一小段声音也撑不起整首歌的结论
const MIN_ACTIVE_SECONDS: f32 = 8.0;
const MIN_CENTROID_RATIO: f32 = 1.06;
const MIN_LEVEL_SPAN_DB: f32 = 0.3;
const MIN_MEAN_FLUX: f64 = 0.003;
/// 能量占一格总能量这么多以上的频带算作被占用
const OCCUPIED_SHARE: f64 = 0.02;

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

/// 声音证据不足时返回 None：没有声音、有声时间太短、测量值无效，或者只是恒定的音调与噪声。
/// 否则歌词或公式里的常数项会凭空给出一种情绪。权重是可解释的经验值，不代表标签概率
pub(super) fn read_cues(features: &TrackFeatures) -> Option<MoodCues> {
    let cells = active_cells(features)?;
    let level = at_cells(&features.loudness, &cells);
    let centroid = at_cells(&features.centroid, &cells);
    let span = quantile(&level, 0.9) - quantile(&level, 0.1);
    let bands = band_profile(features, &cells);
    if !has_musical_variation(&centroid, span, bands.width, &features.mood_onset) {
        return None;
    }
    let tempo = tempo::estimate(&features.mood_onset, features.onset_rate);
    let pulse = pulse(&tempo, &features.mood_onset);
    let bright = scale(quantile(&centroid, 0.5), 1_800.0, 1_200.0);
    let harmonicity = quantile(&at_cells(&features.harmonicity, &cells), 0.5);
    let rough = scale(0.91 - harmonicity, 0.0, 0.06);
    let bass = scale(bands.bass, 0.30, 0.30);
    // 只比较曲内的强弱落差和每格占用的频带，不使用母带的绝对响度
    let texture = (scale(bands.width, 9.0, 5.0) - scale(span, 6.0, 6.0)) / 2.0;
    let mode = scale(tonality::triad_balance(features, &cells), 0.0, 0.05);
    let arousal = 0.5 + 0.18 * bright + 0.14 * texture + 0.09 * rough + 0.07 * bass + 0.06 * pulse;
    let valence = 0.5 + 0.25 * pulse + 0.15 * texture + 0.07 * bright + 0.08 * mode;
    if !arousal.is_finite() || !valence.is_finite() {
        return None;
    }
    Some(MoodCues {
        arousal: arousal.clamp(0.0, 1.0),
        valence: valence.clamp(0.0, 1.0),
        bpm: reliable_bpm(&tempo),
    })
}

fn reliable_bpm(tempo: &Tempo) -> Option<u32> {
    (tempo.clarity >= MIN_CLARITY && tempo.onsets_per_second >= MIN_ONSETS_PER_SECOND)
        .then(|| tempo.bpm.round() as u32)
}

/// 鼓点有多干脆、多规整、多快，-1..1
fn pulse(tempo: &Tempo, onset: &[f32]) -> f32 {
    let attack = scale(quantile(onset, 0.9), 0.30, 0.30);
    let regularity = scale(tempo.clarity, 0.25, 0.25);
    let speed = scale(tempo.bpm, 100.0, 45.0) * (tempo.clarity / 0.25).clamp(0.0, 1.0);
    0.4 * attack + 0.4 * regularity + 0.2 * speed
}

/// 有声范围内、离最响处不太远的格；任一格的测量值无效，或有声时间不够时返回 None
fn active_cells(features: &TrackFeatures) -> Option<Vec<usize>> {
    let audible = audible_range(features)?;
    let upper = quantile(&features.loudness[audible.clone()], 0.9);
    let floor = SILENCE_DB.max(upper - ACTIVE_RANGE_DB);
    let mut cells = Vec::with_capacity(audible.len());
    for cell in audible {
        let (level, centroid) = (features.loudness[cell], features.centroid[cell]);
        if !level.is_finite() || !centroid.is_finite() {
            return None;
        }
        if level > floor && centroid > 0.0 {
            cells.push(cell);
        }
    }
    if cells.is_empty() || cells.len() as f32 * features.cell_seconds < MIN_ACTIVE_SECONDS {
        return None;
    }
    Some(cells)
}

/// 恒音的量化误差也会产生很强的周期性，先看音色与动态有没有变化，再看起音
fn has_musical_variation(centroid: &[f32], span: f32, width: f32, onset: &[f32]) -> bool {
    // 宽频编配的质心可能很稳定，仍可从曲内动态判断是否有变化
    if width >= 4.0 && span >= 1.0 {
        return true;
    }
    if quantile(centroid, 0.9) <= quantile(centroid, 0.1) * MIN_CENTROID_RATIO {
        return false;
    }
    // 浮点相位误差会抬高高频噪声和质心，至少还要有可测的动态或起音
    span >= MIN_LEVEL_SPAN_DB || mean(onset) >= MIN_MEAN_FLUX
}

struct BandProfile {
    /// 低频占每格能量的平均比例
    bass: f32,
    /// 每格平均占用的频带数
    width: f32,
}

fn band_profile(features: &TrackFeatures, cells: &[usize]) -> BandProfile {
    let mut bass = 0.0;
    let mut occupied = 0usize;
    for &cell in cells {
        let levels = &features.bands[cell * BAND_COUNT..(cell + 1) * BAND_COUNT];
        let powers: [f64; BAND_COUNT] = std::array::from_fn(|band| {
            if levels[band] <= SILENCE_DB {
                0.0
            } else {
                10f64.powf(f64::from(levels[band]) / 10.0)
            }
        });
        let total: f64 = powers.iter().sum();
        if total <= 0.0 {
            continue;
        }
        bass += powers[..BASS_BANDS].iter().sum::<f64>() / total;
        occupied += powers
            .iter()
            .filter(|power| **power >= total * OCCUPIED_SHARE)
            .count();
    }
    BandProfile {
        bass: (bass / cells.len() as f64) as f32,
        width: occupied as f32 / cells.len() as f32,
    }
}

fn at_cells(values: &[f32], cells: &[usize]) -> Vec<f32> {
    cells.iter().map(|cell| values[*cell]).collect()
}

/// 空序列为 NaN，与有限值比较都不成立
fn mean(values: &[f32]) -> f64 {
    values.iter().copied().map(f64::from).sum::<f64>() / values.len() as f64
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

fn quantile(values: &[f32], fraction: f32) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f32::total_cmp);
    sorted[((sorted.len() - 1) as f32 * fraction).round() as usize]
}

/// 以 `center` 为中性点、`radius` 为满幅，映射到 -1..1
fn scale(value: f32, center: f32, radius: f32) -> f32 {
    ((value - center) / radius).clamp(-1.0, 1.0)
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
