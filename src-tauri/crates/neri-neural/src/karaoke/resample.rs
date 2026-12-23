//! 高采样率输出与模型采样率（44.1 / 48 kHz）之间的整数倍换算
//!
//! 系数左右对称，换算前后没有延迟：伴奏等于原曲减去人声，两边错开一个采样点都会留下残余。

use std::f64::consts::PI;

/// 换算一个点时，两侧各用到这么多个模型采样率的点
const REACH: usize = 24;
/// Kaiser 窗参数，对应约 80 dB 的阻带衰减
const KAISER_BETA: f64 = 7.86;

fn bessel_i0(x: f64) -> f64 {
    let (mut term, mut sum, mut k) = (1.0, 1.0, 1.0);
    while term > sum * 1e-12 {
        term *= (x / (2.0 * k)) * (x / (2.0 * k));
        sum += term;
        k += 1.0;
    }
    sum
}

/// 升采样和降采样共用的低通。下标是离中心的距离（高采样率的点），同一相位的系数之和为 1；
/// 距离中心整数倍 `factor` 的系数恰好为零，所以升采样时原有的点保持不变
fn kernel(factor: usize) -> Vec<f32> {
    let reach = REACH * factor;
    let raw: Vec<f64> = (0..=reach)
        .map(|distance| {
            if distance.is_multiple_of(factor) {
                return if distance == 0 { 1.0 } else { 0.0 };
            }
            let angle = PI * distance as f64 / factor as f64;
            let position = distance as f64 / reach as f64;
            angle.sin() / angle * bessel_i0(KAISER_BETA * (1.0 - position * position).sqrt())
                / bessel_i0(KAISER_BETA)
        })
        .collect();
    let phase_sum = |phase: usize| -> f64 {
        if phase == 0 {
            return 1.0;
        }
        (0..REACH)
            .map(|step| raw[phase + step * factor] + raw[(step + 1) * factor - phase])
            .sum()
    };
    let sums: Vec<f64> = (0..factor).map(phase_sum).collect();
    raw.iter()
        .enumerate()
        .map(|(distance, value)| (value / sums[distance % factor]) as f32)
        .collect()
}

/// 把一个窗口的立体声降到模型采样率
pub(super) struct Decimator {
    factor: usize,
    taps: Vec<f32>,
    padded: Vec<f32>,
}

impl Decimator {
    pub(super) fn new(factor: usize) -> Self {
        Self {
            factor,
            taps: kernel(factor),
            padded: Vec::new(),
        }
    }

    /// `source` 是 `target` 的 factor 倍长；窗口以外按静音处理
    pub(super) fn process(&mut self, source: &[f32], target: &mut [f32]) {
        let factor = self.factor;
        assert_eq!(source.len(), target.len() * factor);
        let margin = REACH * factor * 2;
        self.padded.clear();
        self.padded.resize(margin, 0.0);
        self.padded.extend_from_slice(source);
        self.padded.resize(source.len() + margin * 2, 0.0);
        let scale = 1.0 / factor as f32;
        for (frame, out) in target.chunks_exact_mut(2).enumerate() {
            let center = margin + frame * factor * 2;
            let mut sum = [self.padded[center], self.padded[center + 1]];
            for (distance, &tap) in self.taps.iter().enumerate().skip(1) {
                // 距离是 factor 整数倍的系数都是零
                if distance % factor == 0 {
                    continue;
                }
                let (before, after) = (center - distance * 2, center + distance * 2);
                sum[0] += tap * (self.padded[before] + self.padded[after]);
                sum[1] += tap * (self.padded[before + 1] + self.padded[after + 1]);
            }
            out[0] = sum[0] * scale;
            out[1] = sum[1] * scale;
        }
    }
}

/// 把分离好的人声接连升回输出采样率；末尾留 [`REACH`] 帧等下一段，免得段与段之间对不上
pub(super) struct Upsampler {
    factor: usize,
    taps: Vec<f32>,
    /// 立体声，开头总有 REACH - 1 帧已经输出过的前文
    history: Vec<f32>,
}

impl Upsampler {
    pub(super) fn new(factor: usize) -> Self {
        Self {
            factor,
            taps: if factor > 1 {
                kernel(factor)
            } else {
                Vec::new()
            },
            history: vec![0.0; (REACH - 1) * 2],
        }
    }

    /// 接在 `out` 后面；`last` 时把留着的尾巴也输出来
    pub(super) fn push(&mut self, stereo: &[f32], last: bool, out: &mut Vec<f32>) {
        if self.factor == 1 {
            out.extend_from_slice(stereo);
            return;
        }
        self.history.extend_from_slice(stereo);
        if last {
            self.history.resize(self.history.len() + REACH * 2, 0.0);
        }
        let frames = self.history.len() / 2;
        let ready = frames.saturating_sub(REACH - 1 + REACH);
        out.reserve(ready * self.factor * 2);
        for frame in 0..ready {
            let center = (REACH - 1 + frame) * 2;
            out.extend_from_slice(&self.history[center..center + 2]);
            for phase in 1..self.factor {
                out.extend_from_slice(&self.between(center, phase));
            }
        }
        self.history.drain(..ready * 2);
    }

    /// `center` 之后 phase / factor 处的样本
    fn between(&self, center: usize, phase: usize) -> [f32; 2] {
        let mut sum = [0.0f32; 2];
        for step in 0..REACH {
            let before = center - step * 2;
            let after = center + (step + 1) * 2;
            let before_tap = self.taps[step * self.factor + phase];
            let after_tap = self.taps[(step + 1) * self.factor - phase];
            for (channel, value) in sum.iter_mut().enumerate() {
                *value += before_tap * self.history[before + channel]
                    + after_tap * self.history[after + channel];
            }
        }
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frequency: f64, rate: f64, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|frame| {
                let value = (2.0 * PI * frequency * frame as f64 / rate).sin() as f32 * 0.5;
                [value, -value]
            })
            .collect()
    }

    #[test]
    fn a_round_trip_keeps_time_and_level() {
        for factor in [2usize, 4] {
            let rate = 48_000.0 * factor as f64;
            let source = tone(1_000.0, rate, 4_800 * factor);
            let mut low = vec![0.0; source.len() / factor];
            Decimator::new(factor).process(&source, &mut low);
            let mut upsampler = Upsampler::new(factor);
            let mut high = Vec::new();
            // 分成长短不一的几段送，结果与一次送完相同
            for (index, part) in low.chunks(1_234).enumerate() {
                upsampler.push(part, (index + 1) * 1_234 >= low.len(), &mut high);
            }
            assert_eq!(high.len(), source.len());
            let edge = 200 * factor;
            for index in edge..source.len() - edge {
                assert!(
                    (high[index] - source[index]).abs() < 1e-3,
                    "factor {factor}, sample {index}: {} vs {}",
                    high[index],
                    source[index]
                );
            }
        }
    }

    #[test]
    fn decimation_rejects_what_would_alias() {
        let source = tone(40_000.0, 96_000.0, 9_600);
        let mut low = vec![0.0; source.len() / 2];
        Decimator::new(2).process(&source, &mut low);
        let peak = low[400..low.len() - 400]
            .iter()
            .fold(0.0f32, |peak, value| peak.max(value.abs()));
        assert!(peak < 1e-3, "aliased peak {peak}");
    }

    #[test]
    fn an_unchanged_rate_passes_through() {
        let source = tone(440.0, 48_000.0, 100);
        let mut out = Vec::new();
        Upsampler::new(1).push(&source, false, &mut out);
        assert_eq!(out, source);
    }
}
