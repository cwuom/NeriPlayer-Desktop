//! 判断一首歌的效价和唤醒度：手写的规则看整首，一个小网络一段一段地听，两边各占一半。
//! 与 Android `MoodListener`、`MoodNetwork` 一致。
//!
//! 规则在常见的歌上稳，但分不清“响而不快乐”和“静而不悲伤”；网络补上这一块，
//! 遇到没见过的声音时又有规则拉着，不会离谱。训练方法和成绩见 Android 仓库的
//! `docs/research/music-emotion-recognition.md`

use std::ops::Range;

use super::features::{TrackFeatures, BAND_COUNT, FINE_CHROMA};
use super::mood::{self, MoodCues, MoodMeasures};
use super::weights::{HIDDEN_BIAS, HIDDEN_WEIGHTS, OUTPUT_BIAS, OUTPUT_WEIGHTS};

pub(super) const INPUTS: usize = 44;
pub(super) const HIDDEN: usize = 16;
const PITCHES: usize = 12;

/// 网络是照着这么长的片段学的
const PART_SECONDS: f32 = 30.0;
const NETWORK_SHARE: f32 = 0.5;
/// 比最响的频带低这么多就当作没有声音，单位 dB
const BAND_RANGE: f32 = 70.0;

/// 声音证据不足时返回 None，规则与 [`mood::measure`] 相同
pub(super) fn read_cues(features: &TrackFeatures) -> Option<MoodCues> {
    let rules = mood::judge(&mood::measure(features)?)?;
    let heard: Vec<[f32; 2]> = parts(features)
        .into_iter()
        .filter_map(|part| listen(&features.part(part)))
        .collect();
    if heard.is_empty() {
        return Some(rules);
    }
    let mix = |rules: f32, output: usize| {
        let sum: f64 = heard.iter().map(|part| f64::from(part[output])).sum();
        let average = (sum / heard.len() as f64) as f32;
        (rules + NETWORK_SHARE * (average - rules)).clamp(0.0, 1.0)
    };
    Some(MoodCues {
        valence: mix(rules.valence, 0),
        arousal: mix(rules.arousal, 1),
        bpm: rules.bpm,
    })
}

/// 去掉首尾静音，平均分成约 [`PART_SECONDS`] 秒一段
fn parts(features: &TrackFeatures) -> Vec<Range<usize>> {
    let Some(audible) = mood::audible_range(features) else {
        return Vec::new();
    };
    let cells = audible.len();
    let count = ((cells as f32 * features.cell_seconds / PART_SECONDS).round() as usize).max(1);
    (0..count)
        .map(|part| {
            audible.start + cells * part / count..audible.start + cells * (part + 1) / count
        })
        .collect()
}

/// 这一段的效价和唤醒度，没有限制在 0..1。声音证据不足或数据不完整时返回 None，
/// 前奏的一段静音不影响整首歌的结论
fn listen(part: &TrackFeatures) -> Option<[f32; 2]> {
    let measured = mood::measure(part)?;
    let rules = mood::judge(&measured)?;
    let heard = run(&inputs(part, &measured, &rules));
    heard.iter().all(|value| value.is_finite()).then_some(heard)
}

fn run(inputs: &[f32; INPUTS]) -> [f32; 2] {
    let hidden: [f32; HIDDEN] = std::array::from_fn(|node| {
        let weights = &HIDDEN_WEIGHTS[node * INPUTS..(node + 1) * INPUTS];
        (HIDDEN_BIAS[node] + dot(weights, inputs)).tanh()
    });
    std::array::from_fn(|output| {
        let weights = &OUTPUT_WEIGHTS[output * HIDDEN..(output + 1) * HIDDEN];
        OUTPUT_BIAS[output] + dot(weights, &hidden)
    })
}

fn dot(weights: &[f32], values: &[f32]) -> f32 {
    weights.iter().zip(values).map(|(a, b)| a * b).sum()
}

/// 顺序和训练时一致，改了就要重新训练。不含音量，同一首歌整体变响，结果不变
fn inputs(features: &TrackFeatures, measured: &MoodMeasures, rules: &MoodCues) -> [f32; INPUTS] {
    let tempo = &measured.tempo;
    let mut inputs = [0.0; INPUTS];
    inputs[..PITCHES].copy_from_slice(&pitches(features, &measured.cells));
    inputs[PITCHES..INPUTS - BAND_COUNT].copy_from_slice(&[
        rules.valence,
        rules.arousal,
        tempo.bpm * tempo.clarity,
        tempo.clarity,
        tempo.onsets_per_second,
        measured.attack,
        measured.brightness,
        measured.brightness_span,
        measured.harmonicity,
        measured.span,
        measured.triads,
        mood::mean(&features.mood_onset) as f32,
    ]);
    inputs[INPUTS - BAND_COUNT..].copy_from_slice(&bands(features, &measured.cells));
    inputs
}

/// 十二个音各占多少，从最强的那个音开始数，因此与调无关
fn pitches(features: &TrackFeatures, cells: &[usize]) -> [f32; PITCHES] {
    let mut sums = [0.0f64; PITCHES];
    for &cell in cells {
        let levels = &features.fine_chroma[cell * FINE_CHROMA..(cell + 1) * FINE_CHROMA];
        for (fine, level) in levels.iter().enumerate() {
            sums[fine / 3] += f64::from(*level);
        }
    }
    let strongest = (1..PITCHES).fold(0, |best, pitch| {
        if sums[pitch] > sums[best] {
            pitch
        } else {
            best
        }
    });
    std::array::from_fn(|step| (sums[(strongest + step) % PITCHES] / cells.len() as f64) as f32)
}

/// 每个频带比整体平均高多少，单位 100 dB
fn bands(features: &TrackFeatures, cells: &[usize]) -> [f32; BAND_COUNT] {
    let level = |cell: usize, band: usize| features.bands[cell * BAND_COUNT + band];
    let loudest = cells
        .iter()
        .flat_map(|&cell| (0..BAND_COUNT).map(move |band| level(cell, band)))
        .fold(f32::NEG_INFINITY, f32::max);
    let floor = loudest - BAND_RANGE;
    let means: [f64; BAND_COUNT] = std::array::from_fn(|band| {
        let sum: f64 = cells
            .iter()
            .map(|&cell| f64::from(level(cell, band).max(floor)))
            .sum();
        sum / cells.len() as f64 / 100.0
    });
    let average = means.iter().sum::<f64>() / BAND_COUNT as f64;
    means.map(|mean| (mean - average) as f32)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{features_of, song, CHORUS, VERSE};
    use super::*;

    /// 四段真实音乐的输入，和训练脚本算出的答案：最低落、最明快、最沉静、最亢奋
    #[rustfmt::skip]
    const TRAINED: [([f32; 2], [f32; INPUTS]); 4] = [
        (
            [-0.0099, 0.5908],
            [
                2.21009, 1.33413, 1.60459, 1.24243, 1.50864, 1.61929, 1.64713, 1.67128, 1.68275,
                1.86148, 1.97694, 2.07194, 0.501218, 0.501888, 0.269557, 0.00203421, 6.32538,
                0.197645, 1425.58, 498.853, 0.923514, 5.07018, 0.00382578, 0.0579738, 0.0236414,
                0.0462956, 0.0616768, 0.0656124, 0.0721999, 0.0621171, 0.0581192, 0.0493808,
                0.0467031, 0.0349477, 0.0207922, 0.00628923, 0.00832371, 0.0175223, -0.00920053,
                -0.0469543, -0.0794025, -0.109263, -0.139749, -0.189052,
            ],
        ),
        (
            [1.0151, 0.7677],
            [
                1.19621, 1.05735, 0.497839, 0.636054, 0.34331, 1.14057, 0.445916, 0.527713,
                0.979668, 0.609066, 0.948011, 0.601936, 0.894332, 0.80379, 73.9276, 0.52529,
                4.77768, 0.873189, 2746.62, 959.099, 0.909, 2.05292, 0.0420852, 0.196733,
                -0.0305417, -0.00125805, 0.02632, 0.0171652, 0.0231382, 0.0460425, 0.0383428,
                0.0187962, 0.0553721, 0.0472607, 0.00902067, 0.0145509, -0.00453785, -0.00478206,
                -0.0173176, -0.0355942, -0.0443716, -0.027176, -0.0445243, -0.0859059,
            ],
        ),
        (
            [0.3298, 0.0262],
            [
                1.31464, 0.393854, 0.459319, 0.183041, 0.556958, 0.39409, 0.194445, 0.628217,
                0.487012, 0.379701, 0.495963, 0.427432, 0.113592, 0.0477354, 5.35211, 0.0896036,
                1.53275, 0.0438969, 591.273, 961.367, 0.972621, 13.3645, -0.00210264, 0.0628032,
                -0.165918, -0.103105, 0.0425613, 0.188865, 0.13781, 0.160606, 0.234047, 0.144928,
                0.127097, -0.0275816, -0.00926663, -0.0115462, 0.0297268, 0.00864796, -0.0581334,
                -0.0732924, -0.0948502, -0.146273, -0.171189, -0.213134,
            ],
        ),
        (
            [0.4284, 0.9755],
            [
                2.04123, 1.18695, 1.17257, 1.09052, 1.27628, 1.46276, 1.29337, 1.28242, 1.47407,
                1.50847, 1.74063, 1.85311, 0.621506, 0.78318, 35.5218, 0.311443, 4.81133,
                0.370626, 2955.21, 279.745, 0.892901, 1.54895, 0.00370366, 0.0954739, -0.0845634,
                -0.00302823, 0.0441957, 0.053394, 0.0301835, 0.0333388, 0.0331529, -0.0436157,
                -0.0527181, -0.0402929, 0.0170248, -0.00736089, 0.00866068, 0.000392333,
                0.0388168, 0.0305652, 0.0568301, 0.0267432, -0.0350818, -0.106637,
            ],
        ),
    ];

    fn close(a: f32, b: f32, tolerance: f32) -> bool {
        (a - b).abs() <= tolerance
    }

    fn track() -> TrackFeatures {
        features_of(&song(104.0, &[&VERSE, &CHORUS, &VERSE, &CHORUS]), 22_050)
    }

    fn inputs_of(features: &TrackFeatures) -> [f32; INPUTS] {
        let measured = mood::measure(features).unwrap();
        inputs(features, &measured, &mood::judge(&measured).unwrap())
    }

    #[test]
    fn the_network_gives_the_answers_it_was_trained_to_give() {
        for (expected, inputs) in &TRAINED {
            let heard = run(inputs);
            assert!(close(heard[0], expected[0], 1e-3), "{heard:?} {expected:?}");
            assert!(close(heard[1], expected[1], 1e-3), "{heard:?} {expected:?}");
        }
    }

    #[test]
    fn neither_volume_nor_the_name_of_the_key_changes_the_inputs() {
        let original = track();
        let expected = inputs_of(&original);
        let mut louder = original.clone();
        for level in louder.loudness.iter_mut().chain(&mut louder.bands) {
            *level += 9.0;
        }
        let mut higher = original.clone();
        for cell in higher.fine_chroma.chunks_mut(FINE_CHROMA) {
            cell.rotate_right(9);
        }
        for (other, tolerance) in [(louder, 2e-3), (higher, 1e-4)] {
            let found = inputs_of(&other);
            for (index, (a, b)) in found.iter().zip(&expected).enumerate() {
                assert!(close(*a, *b, tolerance), "{index}: {a} {b}");
            }
        }
    }

    #[test]
    fn a_song_is_heard_in_parts_of_about_thirty_seconds() {
        let features = track();
        let found = parts(&features);
        assert!(found.len() >= 2, "{found:?}");
        for part in &found {
            assert!(close(part.len() as f32 * features.cell_seconds, 30.0, 10.0));
        }
        assert!(found.windows(2).all(|pair| pair[0].end == pair[1].start));
        let audible = mood::audible_range(&features).unwrap();
        assert_eq!(audible, found[0].start..found[found.len() - 1].end);
    }

    #[test]
    fn a_part_keeps_its_own_stretch_of_every_measurement() {
        let features = track();
        let part = features.part(10..30);
        assert_eq!(part.cells(), 20);
        assert_eq!(part.loudness[0], features.loudness[10]);
        assert_eq!(part.centroid[19], features.centroid[29]);
        assert_eq!(
            part.bands[19 * BAND_COUNT + 3],
            features.bands[29 * BAND_COUNT + 3]
        );
        assert_eq!(
            part.fine_chroma[7],
            features.fine_chroma[10 * FINE_CHROMA + 7]
        );
        let onsets = (features.cell_seconds * features.onset_rate) as usize;
        assert_eq!(part.mood_onset.len(), 20 * onsets);
        assert_eq!(part.mood_onset[0], features.mood_onset[10 * onsets]);
    }

    #[test]
    fn the_rules_and_the_network_each_decide_half() {
        let features = track();
        let rules = mood::read_cues(&features).unwrap();
        let heard: Vec<[f32; 2]> = parts(&features)
            .into_iter()
            .map(|part| listen(&features.part(part)).unwrap())
            .collect();
        let average =
            |output: usize| heard.iter().map(|part| part[output]).sum::<f32>() / heard.len() as f32;
        let both = read_cues(&features).unwrap();
        assert!(close(
            both.valence,
            (rules.valence + average(0)) / 2.0,
            1e-4
        ));
        assert!(close(
            both.arousal,
            (rules.arousal + average(1)) / 2.0,
            1e-4
        ));
        assert_eq!(both.bpm, rules.bpm);
    }

    #[test]
    fn the_rules_decide_alone_when_measurements_are_missing() {
        let mut features = track();
        let per_cell = features.cell_seconds * features.onset_rate;
        for part in parts(&features) {
            features.mood_onset[(part.start as f32 * per_cell) as usize + 1] = f32::NAN;
        }
        for part in parts(&features) {
            assert_eq!(listen(&features.part(part)), None);
        }
        assert_eq!(read_cues(&features), mood::read_cues(&features));
    }
}
