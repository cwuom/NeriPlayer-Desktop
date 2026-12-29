//! 由逐格特征得出情绪：声学线索 → 效价与唤醒度 → 可以并存的多种情绪。
//! 线索与 Android `MoodCueReader` 一致：各线索围绕中性点取值，只比较曲内的相对差异，不看母带的绝对响度；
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
const UNSUPPORTED_THEME: f32 = 0.85;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct MoodCues {
    pub arousal: f32,
    /// 只含声音给出的部分，歌词在分类时再补充
    pub valence: f32,
    pub bpm: Option<u32>,
}

/// 一段音乐量出来的东西，手写规则和 [`super::network`] 都从这里取数
pub(super) struct MoodMeasures {
    /// 有声音的格
    pub cells: Vec<usize>,
    pub tempo: Tempo,
    /// 起音强度的九成分位
    pub attack: f32,
    /// 频谱质心的中位数和起伏，单位 Hz
    pub brightness: f32,
    pub brightness_span: f32,
    pub harmonicity: f32,
    /// 曲内强弱落差，单位 dB
    pub span: f32,
    /// 低频占比，和每格占用的频带数
    pub bass: f32,
    pub width: f32,
    /// 大三和弦比小三和弦多出多少
    pub triads: f32,
}

/// 只用手写规则听整段音乐；权重是可解释的经验值，不代表标签概率
#[cfg(test)]
pub(super) fn read_cues(features: &TrackFeatures) -> Option<MoodCues> {
    judge(&measure(features)?)
}

/// 声音证据不足时返回 None：没有声音、有声时间太短、测量值无效，或者只是恒定的音调与噪声。
/// 否则歌词或公式里的常数项会凭空给出一种情绪
pub(super) fn measure(features: &TrackFeatures) -> Option<MoodMeasures> {
    let cells = active_cells(features)?;
    let level = at_cells(&features.loudness, &cells);
    let centroid = at_cells(&features.centroid, &cells);
    let span = quantile(&level, 0.9) - quantile(&level, 0.1);
    let bands = band_profile(features, &cells);
    if !has_musical_variation(&centroid, span, bands.width, &features.mood_onset) {
        return None;
    }
    Some(MoodMeasures {
        tempo: tempo::estimate(&features.mood_onset, features.onset_rate),
        attack: quantile(&features.mood_onset, 0.9),
        brightness: quantile(&centroid, 0.5),
        brightness_span: quantile(&centroid, 0.9) - quantile(&centroid, 0.1),
        harmonicity: quantile(&at_cells(&features.harmonicity, &cells), 0.5),
        span,
        bass: bands.bass,
        width: bands.width,
        triads: tonality::triad_balance(features, &cells),
        cells,
    })
}

pub(super) fn judge(measured: &MoodMeasures) -> Option<MoodCues> {
    let tempo = &measured.tempo;
    let attack = scale(measured.attack, 0.30, 0.30);
    let regularity = scale(tempo.clarity, 0.25, 0.25);
    let speed = scale(tempo.bpm, 100.0, 45.0) * (tempo.clarity / 0.25).clamp(0.0, 1.0);
    let density = scale(tempo.onsets_per_second, 4.0, 2.0);
    let bright = scale(measured.brightness, 1_800.0, 1_200.0);
    let rough = scale(0.91 - measured.harmonicity, 0.0, 0.06);
    let bass = scale(measured.bass, 0.30, 0.30);
    // 只比较曲内的强弱落差和每格占用的频带，不使用母带的绝对响度
    let width = scale(measured.width, 9.0, 5.0);
    let compression = scale(6.0 - measured.span, 0.0, 6.0);
    let mode = scale(measured.triads, 0.0, 0.05);
    // 快速且密集的起音提高唤醒度，不能单凭速度把激烈的小调推向欢快
    let drive = 0.05 * speed + 0.05 * density + 0.04 * regularity + 0.02 * attack;
    let arousal = 0.47 + 0.15 * bright + 0.06 * (width + compression + rough) + 0.04 * bass + drive;
    // 节拍不清晰时降低它的权重，避免把听不出拍子当成低落
    let beat = regularity * (tempo.clarity / MIN_CLARITY).clamp(0.0, 1.0);
    let tone =
        0.46 + 0.13 * attack + 0.09 * width + 0.06 * compression + 0.06 * bright + 0.10 * mode;
    // 音色明亮且起音密集也可能是紧张，重音、稳定节拍或大调能减弱这条线索
    let tension =
        bright.max(0.0) * density.max(0.0) * (1.0 - attack.max(regularity).max(mode).max(0.0));
    let valence = 0.5 + 0.90 * (tone - 0.5) + 0.09 * beat - 0.20 * tension;
    if !arousal.is_finite() || !valence.is_finite() {
        return None;
    }
    Some(MoodCues {
        arousal: arousal.clamp(0.0, 1.0),
        valence: valence.clamp(0.0, 1.0),
        bpm: reliable_bpm(tempo),
    })
}

fn reliable_bpm(tempo: &Tempo) -> Option<u32> {
    (tempo.clarity >= MIN_CLARITY && tempo.onsets_per_second >= MIN_ONSETS_PER_SECOND)
        .then(|| tempo.bpm.round() as u32)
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
pub(super) fn mean(values: &[f32]) -> f64 {
    values.iter().copied().map(f64::from).sum::<f64>() / values.len() as f64
}

/// 返回按占比降序的情绪，总和为 1；至少一种，至多 [`MAX_MOODS`] 种。
///
/// 离得越近占比越高，所以相邻的情绪会自然并存。歌词词义先整体拉动效价，再推高具体的情绪；
/// 两者都只作用在本来就说得通的邻域里，几个伤感的词不会把一首快歌判成悲伤
pub(super) fn classify(cues: &MoodCues, lyrics: &HashMap<MusicMood, f32>) -> Vec<MoodShare> {
    // 近义词可能分属多个情绪，共享一次偏移上限，零星的单词仍按原强度参与
    let mut strength = 0.0_f32;
    let mut sum = 0.0;
    for &mood in MusicMood::ALL {
        if let Some(&weight) = lyrics.get(&mood) {
            strength += weight;
            sum += (f64::from(mood.valence()) - 0.5) * f64::from(weight);
        }
    }
    let tone = sum as f32 / strength.max(1.0);
    let valence = (cues.valence + LYRIC_TONE * tone).clamp(0.0, 1.0);
    let arousal = cues.arousal.clamp(0.0, 1.0);
    let mut scored: Vec<MoodShare> = MusicMood::ALL
        .iter()
        .map(|&mood| {
            // 歌词越明确，越不依赖音色猜测正负情绪，快慢和激烈程度仍需吻合
            let evidence = lyrics.get(&mood).copied();
            let dv = (valence - mood.valence()) / SPREAD * (1.0 - evidence.unwrap_or(0.0));
            let da = (arousal - mood.arousal()) / SPREAD;
            let near = (-0.5 * (dv * dv + da * da)).exp();
            // 浪漫和自信靠近中性区域，单靠音色难以确认主题
            let text_weight = match evidence {
                Some(weight) => 1.0 + LYRIC_GAIN * weight,
                None if matches!(mood, MusicMood::Romantic | MusicMood::Confident) => {
                    UNSUPPORTED_THEME
                }
                None => 1.0,
            };
            MoodShare {
                mood,
                weight: near * text_weight,
            }
        })
        .collect();
    scored.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    scored.truncate(MAX_MOODS);
    let strongest = scored[0].weight;
    scored.retain(|share| share.weight >= strongest * KEEP_RATIO);
    let total = scored
        .iter()
        .map(|share| f64::from(share.weight))
        .sum::<f64>() as f32;
    for share in &mut scored {
        share.weight /= total;
    }
    scored
}

/// 去掉首尾静音后的格范围；数字静音不参与定门槛，有的文件大半是空白
pub(super) fn audible_range(features: &TrackFeatures) -> Option<Range<usize>> {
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
    fn related_sad_words_do_not_turn_dance_music_tense() {
        let sad = HashMap::from([
            (MusicMood::Sad, 0.8),
            (MusicMood::Melancholy, 0.8),
            (MusicMood::Heartbroken, 0.8),
            (MusicMood::Lonely, 0.8),
            (MusicMood::Longing, 0.8),
        ]);
        let dance = classify(&cues(0.70, 0.92), &sad);
        assert!(dance.iter().all(|share| share.mood != MusicMood::Tense));
        assert!(matches!(
            dance[0].mood,
            MusicMood::Energetic | MusicMood::Euphoric
        ));
        let fear = HashMap::from([(MusicMood::Tense, 0.7)]);
        assert_eq!(classify(&cues(0.51, 0.79), &fear)[0].mood, MusicMood::Tense);
    }

    #[test]
    fn strong_tension_can_outweigh_bright_timbre_but_one_word_cannot() {
        let fast = cues(0.72, 0.80);
        let mut evidence = HashMap::from([
            (MusicMood::Energetic, 0.27),
            (MusicMood::Passionate, 0.4),
            (MusicMood::Tense, 0.27),
        ]);
        assert_ne!(classify(&fast, &evidence)[0].mood, MusicMood::Tense);
        evidence.insert(MusicMood::Tense, 0.8);
        assert_eq!(classify(&fast, &evidence)[0].mood, MusicMood::Tense);
        assert!(classify(&cues(0.4, 0.24), &evidence)
            .iter()
            .all(|share| share.mood != MusicMood::Tense));
    }

    #[test]
    fn lyrical_support_distinguishes_themes_from_nearby_moods() {
        for (sound, theme, nearby) in [
            (cues(0.60, 0.42), MusicMood::Romantic, MusicMood::Healing),
            (
                cues(0.55, 0.71),
                MusicMood::Confident,
                MusicMood::Passionate,
            ),
        ] {
            assert_eq!(classify(&sound, &HashMap::new())[0].mood, nearby);
            let evidence = HashMap::from([(theme, 0.3)]);
            assert_eq!(classify(&sound, &evidence)[0].mood, theme);
        }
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
