//! 把解码输出逐级减半到 22 或 24 kHz；频率映射都用输出采样率计算，44.1k 与 48k 系列不需要互相重采样

use std::f64::consts::PI;

const LOWEST_RATE: u32 = 20_000;
const STEEP_TAPS: usize = 25;
const STEEP_CUTOFF: f64 = 0.22;

pub(super) struct Decimator {
    stages: Vec<Halving>,
    output_rate: f32,
}

impl Decimator {
    pub fn new(input_rate: u32) -> Self {
        let mut count = 0;
        while input_rate >> (count + 1) >= LOWEST_RATE {
            count += 1;
        }
        let stages = (0..count)
            .map(|index| Halving::new(index + 1 == count))
            .collect();
        Self {
            stages,
            output_rate: input_rate as f32 / (1u32 << count) as f32,
        }
    }

    pub fn output_rate(&self) -> f32 {
        self.output_rate
    }

    /// 就地抽取，`samples` 缩短到剩下的样本
    pub fn process(&mut self, samples: &mut Vec<f32>) {
        for stage in &mut self.stages {
            stage.halve(samples);
        }
    }
}

/// 对称低通加二抽一；跨块的样本由 `line` 衔接
struct Halving {
    taps: Vec<f32>,
    line: Vec<f32>,
    phase: usize,
}

impl Halving {
    /// 最后一级要在保留频段边缘陡降；前几级离折返点还很远，用最平坦的 11 抽头半带滤波器即可
    fn new(steep: bool) -> Self {
        let taps = if steep {
            steep_low_pass()
        } else {
            let (outer, inner, near) = (3.0 / 512.0, -25.0 / 512.0, 150.0 / 512.0);
            vec![
                outer, 0.0, inner, 0.0, near, 0.5, near, 0.0, inner, 0.0, outer,
            ]
        };
        Self {
            line: vec![0.0; taps.len() - 1],
            taps,
            phase: 1,
        }
    }

    fn halve(&mut self, samples: &mut Vec<f32>) {
        let count = samples.len();
        self.line.extend_from_slice(samples);
        samples.clear();
        let mut start = self.phase;
        while start < count {
            let window = &self.line[start..start + self.taps.len()];
            samples.push(window.iter().zip(&self.taps).map(|(a, b)| a * b).sum());
            start += 2;
        }
        self.phase = start - count;
        self.line.drain(..count);
    }
}

fn steep_low_pass() -> Vec<f32> {
    let center = (STEEP_TAPS / 2) as f64;
    let raw: Vec<f64> = (0..STEEP_TAPS)
        .map(|index| {
            let x = index as f64 - center;
            let sinc = if x == 0.0 {
                2.0 * STEEP_CUTOFF
            } else {
                (2.0 * PI * STEEP_CUTOFF * x).sin() / (PI * x)
            };
            let ratio = index as f64 / (STEEP_TAPS - 1) as f64;
            sinc * (0.42 - 0.5 * (2.0 * PI * ratio).cos() + 0.08 * (4.0 * PI * ratio).cos())
        })
        .collect();
    let gain: f64 = raw.iter().sum();
    raw.into_iter().map(|tap| (tap / gain) as f32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hz: f32, count: usize) -> Vec<f32> {
        (0..count)
            .map(|index| (2.0 * std::f32::consts::PI * hz * index as f32 / rate as f32).sin())
            .collect()
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|value| value * value).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn common_rates_land_on_22_or_24_khz() {
        for (input, output) in [
            (8_000, 8_000.0),
            (22_050, 22_050.0),
            (44_100, 22_050.0),
            (48_000, 24_000.0),
            (96_000, 24_000.0),
            (176_400, 22_050.0),
            (192_000, 24_000.0),
        ] {
            assert_eq!(Decimator::new(input).output_rate(), output, "{input}");
        }
    }

    #[test]
    fn kept_tones_pass_and_tones_above_the_new_nyquist_are_removed() {
        for rate in [48_000, 96_000] {
            for (hz, expected) in [(1_000.0, 0.707), (16_000.0, 0.0)] {
                let mut samples = tone(rate, hz, rate as usize);
                Decimator::new(rate).process(&mut samples);
                assert!(
                    (rms(&samples[100..]) - expected).abs() < 0.01,
                    "{rate} {hz}"
                );
            }
        }
    }

    #[test]
    fn output_does_not_depend_on_how_the_input_is_split() {
        let input = tone(96_000, 440.0, 9_001);
        let mut whole = input.clone();
        Decimator::new(96_000).process(&mut whole);
        let mut split = Vec::new();
        let mut decimator = Decimator::new(96_000);
        for chunk in input.chunks(37) {
            let mut block = chunk.to_vec();
            decimator.process(&mut block);
            split.extend(block);
        }
        assert_eq!(whole, split);
    }
}
