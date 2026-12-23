//! 一个窗口的人声分离：响度归一化、频谱、推理、还原

use super::stream::RateLayout;
use crate::assets::VocalModel;
use crate::native::{StftLayout, WindowCodec};
use crate::runtime::Model;
use std::path::Path;

/// 归一化后的目标响度和不再继续放大的下限，与训练时一致
const TARGET_RMS: f32 = 0.1;
const RMS_FLOOR: f32 = 1e-3;
const TRAINED_RATE: u32 = 44_100;

pub(super) struct Separator {
    model: Model,
    codec: WindowCodec,
    /// 频谱幅度随 FFT 长度变化，换采样率后要折算回训练时的尺度
    spectrum_scale: f32,
}

/// 48 kHz 的歌用更长的 FFT，频点对应的频率与训练时几乎相同，不必先换算采样率
fn layout_for(spec: &VocalModel, model_rate: u32) -> StftLayout {
    let (fft, hop) = if model_rate == TRAINED_RATE {
        (spec.fft, spec.hop)
    } else {
        let hop = f64::from(spec.hop) * f64::from(model_rate) / f64::from(TRAINED_RATE);
        (spec.fft / 32 * 35, hop.round() as u32)
    };
    StftLayout {
        fft,
        hop,
        bins: spec.bins,
        frames: spec.frames,
    }
}

/// 一个窗口有多少帧，按模型采样率计
pub(super) fn window_frames(spec: &VocalModel, model_rate: u32) -> usize {
    let layout = layout_for(spec, model_rate);
    ((layout.frames - 1) * layout.hop) as usize
}

impl Separator {
    pub(super) fn open(
        spec: &VocalModel,
        path: &Path,
        rate: RateLayout,
        threads: usize,
    ) -> Result<Self, String> {
        let model = Model::open(path, threads)?;
        let layout = layout_for(spec, rate.model_rate);
        let codec = WindowCodec::new(layout)
            .ok_or_else(|| format!("unsupported spectrum layout {layout:?}"))?;
        if model.input_len() != codec.spectrum_len() || model.output_len() != codec.spectrum_len() {
            return Err(format!(
                "{} does not match its spectrum layout: {} / {} floats, expected {}",
                spec.id,
                model.input_len(),
                model.output_len(),
                codec.spectrum_len()
            ));
        }
        Ok(Self {
            model,
            codec,
            spectrum_scale: spec.fft as f32 / layout.fft as f32,
        })
    }

    /// 就地把一个窗口的立体声换成其中的人声；`valid_frames` 之后是补的静音，不计入响度
    pub(super) fn separate(
        &mut self,
        stereo: &mut [f32],
        valid_frames: usize,
    ) -> Result<(), String> {
        silence_invalid(stereo);
        let gain = loudness_gain(&stereo[..valid_frames * 2]) * self.spectrum_scale;
        self.codec.analyze(stereo, gain, self.model.input());
        let vocals = self.model.run()?;
        self.codec.synthesize(vocals, 1.0 / gain, stereo);
        if stereo.iter().all(|sample| sample.is_finite()) {
            Ok(())
        } else {
            Err("the model produced invalid samples".into())
        }
    }
}

/// 解码器给出的浮点声音里偶尔有坏的样本，一个就会毁掉整个窗口
fn silence_invalid(samples: &mut [f32]) {
    for sample in samples.iter_mut().filter(|sample| !sample.is_finite()) {
        *sample = 0.0;
    }
}

fn loudness_gain(samples: &[f32]) -> f32 {
    let energy: f64 = samples
        .iter()
        .map(|sample| f64::from(*sample) * f64::from(*sample))
        .sum();
    let rms = (energy / samples.len().max(1) as f64).sqrt() as f32;
    TARGET_RMS / rms.max(RMS_FLOOR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::VOCAL_MODELS;

    #[test]
    fn the_48k_layout_keeps_bins_and_window_length() {
        let layouts: Vec<_> = VOCAL_MODELS
            .iter()
            .map(|spec| layout_for(spec, 48_000))
            .map(|layout| (layout.fft, layout.hop))
            .collect();
        assert_eq!(layouts, [(4_480, 1_115), (2_240, 480)]);
        for spec in &VOCAL_MODELS {
            for rate in [44_100, 48_000] {
                let codec = WindowCodec::new(layout_for(spec, rate)).expect("supported layout");
                assert_eq!(codec.window_frames(), window_frames(spec, rate));
                let seconds = codec.window_frames() as f32 / rate as f32;
                assert!((5.5..8.0).contains(&seconds), "{} s", seconds);
                assert_eq!(codec.spectrum_len(), (4 * spec.bins * spec.frames) as usize);
            }
        }
    }

    #[test]
    fn a_broken_sample_does_not_ruin_the_window() {
        let mut samples = [0.1, f32::NAN, f32::INFINITY, -0.1];
        silence_invalid(&mut samples);
        assert_eq!(samples, [0.1, 0.0, 0.0, -0.1]);
        assert!(loudness_gain(&samples).is_finite());
    }

    #[test]
    fn quiet_windows_are_not_amplified_without_limit() {
        assert!((loudness_gain(&[0.1; 64]) - 1.0).abs() < 1e-5);
        assert_eq!(loudness_gain(&[0.0; 64]), TARGET_RMS / RMS_FLOOR);
        assert_eq!(loudness_gain(&[]), TARGET_RMS / RMS_FLOOR);
    }
}
