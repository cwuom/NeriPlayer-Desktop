//! 流式特征提取：边解码边喂样本，不在内存里保留整首 PCM。
//! 长窗（约 186 ms）负责音高、响度与音色，短窗（约 46 ms）只负责起音

use std::ops::{Range, RangeInclusive};

use symphonia::core::dsp::complex::Complex;
use symphonia::core::dsp::fft::Fft;

use super::decimate::Decimator;

pub(super) const BAND_COUNT: usize = 20;
/// 每半音 3 档的细分音级数
pub(super) const FINE_CHROMA: usize = 36;
/// 响度与频带能量的下限，一格里没有任何声音时取这个值
pub(super) const SILENCE_DB: f32 = -100.0;

const LONG_WINDOW: usize = 4_096;
const LONG_HOP: usize = 2_048;
const SHORT_WINDOW: usize = 1_024;
const SHORT_HOP: usize = 512;
const FRAMES_PER_CELL: usize = 4;
const MONO_SIDE_RATIO: f64 = 1e-5;
const HANN_POWER: f32 = 0.375;

const BAND_LOW_HZ: f32 = 40.0;
const BAND_HIGH_HZ: f32 = 10_000.0;
const VOCAL_LOW_HZ: f32 = 300.0;
const VOCAL_HIGH_HZ: f32 = 3_400.0;
const PITCH_LOW_HZ: f32 = 110.0;
const PITCH_HIGH_HZ: f32 = 2_100.0;

const ONSET_BANDS: usize = 12;
const ONSET_LOW_HZ: f32 = 60.0;
const ONSET_HIGH_HZ: f32 = 9_000.0;
const ONSET_MEAN_RADIUS: usize = 21;
/// 相对起音的噪声底跟随最近约 2 秒内最响的频带能量
const ONSET_PEAK_SECONDS: f32 = 2.0;
const ONSET_NOISE_FRACTION: f32 = 1e-4;

/// 一首歌的逐格特征，一格约 0.37 秒
#[derive(Debug, Default, Clone)]
pub(super) struct TrackFeatures {
    pub cell_seconds: f32,
    /// K 计权响度，单位 dB，未做绝对校准
    pub loudness: Vec<f32>,
    /// 各对数频带的能量，单位 dB，按格连续存放
    pub bands: Vec<f32>,
    /// 每半音 3 档的音级能量，每格按最强的一档归一，按格连续存放
    pub fine_chroma: Vec<f32>,
    /// 频谱质心，单位 Hz
    pub centroid: Vec<f32>,
    /// 人声频段内居中成分占比，0..1；单声道来源恒为 1
    pub center: Vec<f32>,
    /// 人声频段内谐波峰的突出程度
    pub harmonicity: Vec<f32>,
    /// 起音强度包络，采样率为 `onset_rate`
    pub onset: Vec<f32>,
    pub onset_rate: f32,
    /// 噪声底随曲内能量调整的起音包络，与 `onset` 同采样率；整体增益在比值中抵消，用于情绪和节拍
    pub mood_onset: Vec<f32>,
}

impl TrackFeatures {
    pub fn cells(&self) -> usize {
        self.loudness.len()
    }

    /// 取出连续的几格
    pub fn part(&self, cells: Range<usize>) -> Self {
        let cut =
            |values: &[f32], width: usize| values[cells.start * width..cells.end * width].to_vec();
        let per_cell = self.cell_seconds * self.onset_rate;
        let onsets = |values: &[f32]| {
            let at = |cell: usize| ((cell as f32 * per_cell) as usize).min(values.len());
            values[at(cells.start)..at(cells.end)].to_vec()
        };
        Self {
            cell_seconds: self.cell_seconds,
            loudness: cut(&self.loudness, 1),
            bands: cut(&self.bands, BAND_COUNT),
            fine_chroma: cut(&self.fine_chroma, FINE_CHROMA),
            centroid: cut(&self.centroid, 1),
            center: cut(&self.center, 1),
            harmonicity: cut(&self.harmonicity, 1),
            onset: onsets(&self.onset),
            onset_rate: self.onset_rate,
            mood_onset: onsets(&self.mood_onset),
        }
    }
}

pub(super) struct FeatureExtractor {
    mid_decimator: Decimator,
    side_decimator: Decimator,
    long: Spectrum,
    short: Spectrum,
    tables: SpectralTables,
    mid: Vec<f32>,
    side: Vec<f32>,
    /// 下一个短窗在 `mid` 里的起点
    short_start: usize,
    mid_energy: f64,
    side_energy: f64,
    cell: Cell,
    onset: OnsetEnvelope,
    output: TrackFeatures,
}

impl FeatureExtractor {
    pub fn new(input_rate: u32) -> Self {
        let mid_decimator = Decimator::new(input_rate);
        let rate = mid_decimator.output_rate();
        Self {
            mid_decimator,
            side_decimator: Decimator::new(input_rate),
            long: Spectrum::new(LONG_WINDOW),
            short: Spectrum::new(SHORT_WINDOW),
            tables: SpectralTables::new(rate),
            mid: Vec::with_capacity(LONG_WINDOW * 2),
            side: Vec::with_capacity(LONG_WINDOW * 2),
            short_start: LONG_WINDOW - SHORT_WINDOW,
            mid_energy: 0.0,
            side_energy: 0.0,
            cell: Cell::default(),
            onset: OnsetEnvelope::new(rate),
            output: TrackFeatures {
                cell_seconds: (FRAMES_PER_CELL * LONG_HOP) as f32 / rate,
                onset_rate: rate / SHORT_HOP as f32,
                ..Default::default()
            },
        }
    }

    /// 喂入一块样本，`mid` 与 `side` 分别是左右声道的半和与半差；两个缓冲会被就地改写
    pub fn push(&mut self, mid: &mut Vec<f32>, side: &mut Vec<f32>) {
        self.mid_decimator.process(mid);
        self.side_decimator.process(side);
        self.mid_energy += energy(mid);
        self.side_energy += energy(side);
        self.mid.extend_from_slice(mid);
        self.side.extend_from_slice(side);
        loop {
            // 同一时刻填满时先出短窗，长窗移位后短窗的位置才仍然有效
            if self.mid.len() >= self.short_start + SHORT_WINDOW && self.short_start < LONG_WINDOW {
                let window = &self.mid[self.short_start..self.short_start + SHORT_WINDOW];
                self.onset.push(self.short.power(window, None).0);
                self.short_start += SHORT_HOP;
            } else if self.mid.len() >= LONG_WINDOW {
                self.complete_long_frame();
            } else {
                return;
            }
        }
    }

    fn complete_long_frame(&mut self) {
        let (mid, side) = self
            .long
            .power(&self.mid[..LONG_WINDOW], Some(&self.side[..LONG_WINDOW]));
        self.cell.add_frame(mid, side, &self.tables);
        if self.cell.frames == FRAMES_PER_CELL {
            std::mem::take(&mut self.cell).emit(&mut self.output);
        }
        self.mid.drain(..LONG_HOP);
        self.side.drain(..LONG_HOP);
        self.short_start -= LONG_HOP;
    }

    /// 收尾并返回特征；不足一格的尾部直接丢弃
    pub fn finish(mut self) -> TrackFeatures {
        if self.side_energy <= self.mid_energy * MONO_SIDE_RATIO {
            self.output.center.fill(1.0);
        }
        (self.output.onset, self.output.mood_onset) = self.onset.finish();
        self.output
    }
}

fn energy(samples: &[f32]) -> f64 {
    f64::from(samples.iter().map(|value| value * value).sum::<f32>())
}

/// 加汉宁窗的功率谱，已按窗能量归一。
/// 两路实信号分别放进复数序列的实部与虚部，一次变换得到两份谱
struct Spectrum {
    fft: Fft,
    window: Vec<f32>,
    buffer: Vec<Complex>,
    first: Vec<f32>,
    second: Vec<f32>,
}

impl Spectrum {
    fn new(size: usize) -> Self {
        let window = (0..size)
            .map(|index| {
                let angle = 2.0 * std::f64::consts::PI * index as f64 / size as f64;
                (0.5 - 0.5 * angle.cos()) as f32
            })
            .collect();
        Self {
            fft: Fft::new(size),
            window,
            buffer: vec![Complex::new(0.0, 0.0); size],
            first: vec![0.0; size / 2 + 1],
            second: vec![0.0; size / 2 + 1],
        }
    }

    fn power(&mut self, first: &[f32], second: Option<&[f32]>) -> (&[f32], &[f32]) {
        for (index, slot) in self.buffer.iter_mut().enumerate() {
            let paired = second.map_or(0.0, |values| values[index]);
            *slot = Complex::new(first[index], paired).scale(self.window[index]);
        }
        self.fft.fft_inplace(&mut self.buffer);
        let size = self.buffer.len();
        // 除直流与奈奎斯特外，正负频率的能量合在一起；拆分两路时的 1/4 一并算入
        let scale = 0.5 / (size as f32 * size as f32 * HANN_POWER);
        for bin in 0..=size / 2 {
            let value = self.buffer[bin];
            let mirror = self.buffer[(size - bin) % size].conj();
            let sides = if bin == 0 || bin == size / 2 {
                0.5
            } else {
                1.0
            };
            self.first[bin] = norm(value + mirror) * scale * sides;
            self.second[bin] = norm(value - mirror) * scale * sides;
        }
        (&self.first, &self.second)
    }
}

fn norm(value: Complex) -> f32 {
    value.re * value.re + value.im * value.im
}

/// 频点到频带、音级和响度计权的查找表，只依赖采样率
struct SpectralTables {
    bin_hz: f32,
    loudness_weight: Vec<f32>,
    band_of_bin: Vec<Option<usize>>,
    fine_class: Vec<usize>,
    pitch_bins: RangeInclusive<usize>,
    vocal_bins: RangeInclusive<usize>,
}

impl SpectralTables {
    fn new(rate: f32) -> Self {
        let bin_hz = rate / LONG_WINDOW as f32;
        let bins = LONG_WINDOW / 2 + 1;
        // 找谱峰要看左右相邻的频点；采样率很低的录音频带会伸出频谱之外，只取有的那部分
        let within = |low_hz: f32, high_hz: f32| {
            ((low_hz / bin_hz).round() as usize).max(1)
                ..=((high_hz / bin_hz).round() as usize).min(bins - 2)
        };
        Self {
            bin_hz,
            loudness_weight: (0..bins).map(|bin| k_weight(bin as f32 * bin_hz)).collect(),
            band_of_bin: (0..bins).map(|bin| band_of(bin as f32 * bin_hz)).collect(),
            fine_class: (0..bins)
                .map(|bin| {
                    if bin == 0 {
                        0
                    } else {
                        fine_pitch_class(bin as f32 * bin_hz)
                    }
                })
                .collect(),
            pitch_bins: within(PITCH_LOW_HZ, PITCH_HIGH_HZ),
            vocal_bins: within(VOCAL_LOW_HZ, VOCAL_HIGH_HZ),
        }
    }
}

/// 以 A4 = 440 Hz 为准，把频率落到 36 档细分音级之一
fn fine_pitch_class(hz: f32) -> usize {
    let semitones = 12.0 * (hz / 440.0).ln() / 2f32.ln() + 69.0;
    ((semitones * 3.0).round() as i64).rem_euclid(FINE_CHROMA as i64) as usize
}

fn band_of(hz: f32) -> Option<usize> {
    if !(BAND_LOW_HZ..BAND_HIGH_HZ).contains(&hz) {
        return None;
    }
    let position = (hz / BAND_LOW_HZ).ln() / (BAND_HIGH_HZ / BAND_LOW_HZ).ln();
    Some(((position * BAND_COUNT as f32) as usize).min(BAND_COUNT - 1))
}

/// BS.1770 K 计权幅频响应的平方近似：38 Hz 二阶高通加 1.5 kHz 以上 4 dB 高架
fn k_weight(hz: f32) -> f32 {
    if hz <= 0.0 {
        return 0.0;
    }
    let low = (hz / 38.0).powi(4);
    let shelf = 1.0 + 1.51 / (1.0 + (1_500.0 / hz).powi(4));
    low / (1.0 + low) * shelf
}

/// 把若干帧汇成一格
struct Cell {
    frames: usize,
    loudness: f64,
    bands: [f64; BAND_COUNT],
    chroma: [f64; FINE_CHROMA],
    centroid_sum: f64,
    centroid_weight: f64,
    vocal_mid: f64,
    vocal_side: f64,
    harmonicity: f64,
}

/// 36 维数组没有 `Default`，逐项置零
impl Default for Cell {
    fn default() -> Self {
        Self {
            frames: 0,
            loudness: 0.0,
            bands: [0.0; BAND_COUNT],
            chroma: [0.0; FINE_CHROMA],
            centroid_sum: 0.0,
            centroid_weight: 0.0,
            vocal_mid: 0.0,
            vocal_side: 0.0,
            harmonicity: 0.0,
        }
    }
}

impl Cell {
    fn add_frame(&mut self, mid: &[f32], side: &[f32], tables: &SpectralTables) {
        for bin in 1..mid.len() {
            let total = mid[bin] + side[bin];
            self.loudness += f64::from(total * tables.loudness_weight[bin]);
            if let Some(band) = tables.band_of_bin[bin] {
                self.bands[band] += f64::from(total);
            }
            let magnitude = total.sqrt();
            self.centroid_sum += f64::from(magnitude * bin as f32 * tables.bin_hz);
            self.centroid_weight += f64::from(magnitude);
        }
        self.add_pitch(mid, tables);
        let (mut peak, mut sum) = (0.0, 0.0);
        for bin in tables.vocal_bins.clone() {
            self.vocal_mid += f64::from(mid[bin]);
            self.vocal_side += f64::from(side[bin]);
            sum += f64::from(mid[bin]);
            if mid[bin] > mid[bin - 1] && mid[bin] >= mid[bin + 1] {
                peak += f64::from(mid[bin] + mid[bin - 1] + mid[bin + 1]);
            }
        }
        if sum > 0.0 {
            self.harmonicity += peak / sum;
        }
        self.frames += 1;
    }

    /// 只累计局部谱峰，鼓和噪声的宽带能量不会糊住和声
    fn add_pitch(&mut self, power: &[f32], tables: &SpectralTables) {
        for bin in tables.pitch_bins.clone() {
            let value = power[bin];
            if value <= power[bin - 1] || value < power[bin + 1] {
                continue;
            }
            self.chroma[tables.fine_class[bin]] += f64::from(value.sqrt().sqrt());
        }
    }

    fn emit(self, output: &mut TrackFeatures) {
        let frames = self.frames as f64;
        output.loudness.push(decibels(self.loudness / frames));
        output
            .bands
            .extend(self.bands.iter().map(|power| decibels(power / frames)));
        let strongest = self.chroma.iter().copied().fold(1e-9, f64::max);
        output
            .fine_chroma
            .extend(self.chroma.iter().map(|value| (value / strongest) as f32));
        output.centroid.push(if self.centroid_weight > 0.0 {
            (self.centroid_sum / self.centroid_weight) as f32
        } else {
            0.0
        });
        output
            .center
            .push((self.vocal_mid / (self.vocal_mid + self.vocal_side + 1e-12)) as f32);
        output.harmonicity.push((self.harmonicity / frames) as f32);
    }
}

fn decibels(power: f64) -> f32 {
    (10.0 * power.log10()).max(f64::from(SILENCE_DB)) as f32
}

/// 分频带半波整流的谱通量，收尾时去掉局部均值。
///
/// 同时记一份相对通量：前后两帧加上同一个跟随曲内能量的噪声底再取比值，
/// 整体增益在比值中抵消，安静的母带不会因此显得起音更弱
struct OnsetEnvelope {
    edges: [usize; ONSET_BANDS + 1],
    /// 上一帧各频带的对数能量与原始能量
    previous: Option<([f32; ONSET_BANDS], [f32; ONSET_BANDS])>,
    decay: f32,
    peak: f32,
    flux: Vec<f32>,
    relative: Vec<f32>,
}

impl OnsetEnvelope {
    fn new(rate: f32) -> Self {
        let bin_hz = rate / SHORT_WINDOW as f32;
        let edges = std::array::from_fn(|index| {
            let octave = (ONSET_HIGH_HZ / ONSET_LOW_HZ).ln() * index as f32 / ONSET_BANDS as f32;
            ((ONSET_LOW_HZ * octave.exp() / bin_hz).round() as usize).max(1)
        });
        Self {
            edges,
            previous: None,
            decay: (-(SHORT_HOP as f32) / (rate * ONSET_PEAK_SECONDS)).exp(),
            peak: 0.0,
            flux: Vec::new(),
            relative: Vec::new(),
        }
    }

    fn push(&mut self, power: &[f32]) {
        let powers: [f32; ONSET_BANDS] = std::array::from_fn(|band| {
            let start = self.edges[band].min(power.len());
            let end = self.edges[band + 1]
                .max(self.edges[band] + 1)
                .min(power.len());
            power[start..end].iter().sum::<f32>()
        });
        self.peak = powers
            .iter()
            .fold(self.peak * self.decay, |peak, value| peak.max(*value));
        let levels = powers.map(|sum| (1.0 + 1e6 * sum).ln());
        let (flux, relative) = match self.previous {
            Some((before_levels, before_powers)) => (
                levels
                    .iter()
                    .zip(before_levels)
                    .map(|(level, before)| (level - before).max(0.0))
                    .sum::<f32>(),
                self.relative_flux(&powers, &before_powers),
            ),
            None => (0.0, 0.0),
        };
        self.previous = Some((levels, powers));
        self.flux.push(flux / ONSET_BANDS as f32);
        self.relative.push(relative);
    }

    fn relative_flux(&self, current: &[f32], previous: &[f32]) -> f32 {
        let floor = (self.peak * ONSET_NOISE_FRACTION).max(f32::MIN_POSITIVE);
        let rising: f32 = current
            .iter()
            .zip(previous)
            .filter(|(now, before)| now > before)
            .map(|(now, before)| ((now + floor) / (before + floor)).ln())
            .sum();
        rising / ONSET_BANDS as f32
    }

    /// 返回原包络与相对包络，都已去掉局部均值
    fn finish(self) -> (Vec<f32>, Vec<f32>) {
        (centered(&self.flux), centered(&self.relative))
    }
}

/// 减去前后各 [`ONSET_MEAN_RADIUS`] 帧的均值，负值归零
fn centered(values: &[f32]) -> Vec<f32> {
    let sums = prefix_sums(values);
    (0..values.len())
        .map(|index| {
            let from = index.saturating_sub(ONSET_MEAN_RADIUS);
            let until = (index + ONSET_MEAN_RADIUS + 1).min(values.len());
            let mean = (sums[until] - sums[from]) / (until - from) as f64;
            (values[index] - mean as f32).max(0.0)
        })
        .collect()
}

/// 前缀和，长度比输入多一
pub(super) fn prefix_sums(values: &[f32]) -> Vec<f64> {
    let mut sums = Vec::with_capacity(values.len() + 1);
    let mut total = 0.0;
    sums.push(total);
    for value in values {
        total += f64::from(*value);
        sums.push(total);
    }
    sums
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, amplitude: f32, count: usize) -> Vec<f32> {
        (0..count)
            .map(|index| {
                amplitude * (2.0 * std::f32::consts::PI * hz * index as f32 / 22_050.0).sin()
            })
            .collect()
    }

    #[test]
    fn one_transform_separates_both_signals_and_keeps_their_energy() {
        // 正好落在频点上的正弦，加窗后的总功率等于幅值平方的一半
        let bin_hz = 22_050.0 / LONG_WINDOW as f32;
        let first = tone(100.0 * bin_hz, 0.8, LONG_WINDOW);
        let second = tone(300.0 * bin_hz, 0.2, LONG_WINDOW);
        let mut spectrum = Spectrum::new(LONG_WINDOW);
        let (a, b) = spectrum.power(&first, Some(&second));
        assert!((a.iter().sum::<f32>() - 0.32).abs() < 1e-3);
        assert!((b.iter().sum::<f32>() - 0.02).abs() < 1e-3);
        assert!(a[300] < 1e-8 && b[100] < 1e-8);
    }

    #[test]
    fn cells_do_not_depend_on_block_size_and_mono_sources_count_as_centered() {
        let source = tone(440.0, 0.5, 22_050 * 4);
        let extract = |block: usize| {
            let mut extractor = FeatureExtractor::new(22_050);
            for chunk in source.chunks(block) {
                extractor.push(&mut chunk.to_vec(), &mut vec![0.0; chunk.len()]);
            }
            extractor.finish()
        };
        let (small, large) = (extract(100), extract(9_000));
        assert_eq!(small.loudness, large.loudness);
        assert_eq!(small.onset, large.onset);
        assert_eq!(small.mood_onset, large.mood_onset);
        assert_eq!(small.fine_chroma, large.fine_chroma);
        assert_eq!(small.cells(), 10);
        assert_eq!(small.bands.len(), small.cells() * BAND_COUNT);
        assert_eq!(small.fine_chroma.len(), small.cells() * FINE_CHROMA);
        assert!(small.center.iter().all(|center| *center == 1.0));
        assert!(small
            .centroid
            .iter()
            .all(|hz| (400.0..1_200.0).contains(hz)));
    }

    #[test]
    fn silence_stays_at_the_floor() {
        let mut extractor = FeatureExtractor::new(22_050);
        extractor.push(&mut vec![0.0; 44_100], &mut vec![0.0; 44_100]);
        let features = extractor.finish();
        assert!(features.loudness.iter().all(|level| *level == SILENCE_DB));
        assert!(features.onset.iter().all(|value| *value == 0.0));
        assert!(features.mood_onset.iter().all(|value| *value == 0.0));
        assert!(features.fine_chroma.iter().all(|value| *value == 0.0));
    }

    #[test]
    fn a_tone_lands_on_its_own_pitch_class() {
        // A4 在第 69 个半音，细分音级落在 69 × 3 mod 36 = 27
        assert_eq!(fine_pitch_class(440.0), 27);
        assert_eq!(fine_pitch_class(220.0), 27);
        let mut extractor = FeatureExtractor::new(22_050);
        let mut samples = tone(440.0, 0.5, 22_050 * 2);
        extractor.push(&mut samples, &mut vec![0.0; 22_050 * 2]);
        let features = extractor.finish();
        for cell in features.fine_chroma.chunks(FINE_CHROMA) {
            assert_eq!(cell[27], 1.0);
        }
    }

    /// 相对包络只看前后两帧的比值，整体音量减半后起音位置与强度不变
    #[test]
    fn relative_onsets_ignore_the_overall_gain() {
        let extract = |gain: f32| {
            let mut samples: Vec<f32> = (0..22_050 * 4)
                .map(|index| {
                    let beat = index % 11_025;
                    let decay = (-(beat as f32) / 900.0).exp();
                    gain * decay * (index as f32 * 0.31).sin()
                })
                .collect();
            let mut extractor = FeatureExtractor::new(22_050);
            let mut side = vec![0.0; samples.len()];
            extractor.push(&mut samples, &mut side);
            extractor.finish()
        };
        let (loud, quiet) = (extract(0.8), extract(0.1));
        assert!(loud.mood_onset.iter().any(|value| *value > 0.1));
        for (a, b) in loud.mood_onset.iter().zip(&quiet.mood_onset) {
            assert!((a - b).abs() < 1e-3, "{a} vs {b}");
        }
        assert_ne!(loud.onset, quiet.onset);
    }
}
