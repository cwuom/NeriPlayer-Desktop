//! 输出级安全限幅：音量之后、写进设备之前的最后一道
//!
//! 带限重采样会在满幅母带上重建出超过 0 dBFS 的样间峰值，均衡、DSP 增益也可能把信号推过满幅；
//! 这些样本原来直接硬削波到 ±1，听起来是"噼啪"失真。这里改成按帧算出不过线所需的增益：
//! 倒序一遍让增益在峰值前最多 `ATTACK_SECONDS` 提前压下（只在本块内预看，不增加延迟），
//! 正序一遍限制回升速度。没有样本超过满幅且增益已回到 1 时整块原样跳过，比特完美输出不受影响

/// 只处理真正超出满幅的样本；恰好 ±1.0 的满幅母带原样通过
const CEILING: f32 = 1.0;
const ATTACK_SECONDS: f32 = 0.005;
const RELEASE_SECONDS: f32 = 0.1;

pub(crate) struct SafetyLimiter {
    channels: usize,
    /// 上一块结束时的增益，跨回调延续，回升不会在块边界上跳变
    gain: f32,
    attack_step: f32,
    release_step: f32,
    /// 每帧所需增益；建流时按回调最大块长一次分配，回调里只复用
    envelope: Vec<f32>,
    limited_frames: u64,
}

impl SafetyLimiter {
    pub(crate) fn new(channels: usize, sample_rate: u32, max_frames: usize) -> Self {
        let rate = sample_rate.max(1) as f32;
        Self {
            channels: channels.max(1),
            gain: 1.0,
            attack_step: step(rate, ATTACK_SECONDS),
            release_step: step(rate, RELEASE_SECONDS),
            envelope: vec![1.0; max_frames.max(1)],
            limited_frames: 0,
        }
    }

    /// 原地压低超出满幅的部分；`block` 为交错样本，长度按整帧计
    pub(crate) fn process(&mut self, block: &mut [f32]) {
        let piece = self.envelope.len() * self.channels;
        for part in block.chunks_mut(piece) {
            self.process_piece(part);
        }
    }

    /// 取走并清零累计被压过的帧数
    pub(crate) fn take_limited_frames(&mut self) -> u64 {
        std::mem::take(&mut self.limited_frames)
    }

    fn process_piece(&mut self, block: &mut [f32]) {
        let frames = block.len() / self.channels;
        if frames == 0 {
            return;
        }
        let envelope = &mut self.envelope[..frames];
        let mut over = false;
        for (gain, frame) in envelope.iter_mut().zip(block.chunks_exact(self.channels)) {
            // 非有限值最后会按静音输出，不能让它把整段增益拉到 0
            let peak = frame
                .iter()
                .filter(|sample| sample.is_finite())
                .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
            *gain = if peak > CEILING {
                over = true;
                CEILING / peak
            } else {
                1.0
            };
        }
        if !over && self.gain >= 1.0 {
            return;
        }
        for index in (0..frames - 1).rev() {
            envelope[index] = envelope[index].min(envelope[index + 1] + self.attack_step);
        }
        let mut previous = self.gain;
        for gain in envelope.iter_mut() {
            *gain = gain.min(previous + self.release_step);
            previous = *gain;
        }
        self.gain = previous.min(1.0);
        for (frame, &gain) in block.chunks_exact_mut(self.channels).zip(envelope.iter()) {
            if gain < 1.0 {
                self.limited_frames += 1;
                for sample in frame {
                    *sample *= gain;
                }
            }
        }
    }
}

/// 增益每帧最多变化多少：`seconds` 内能从 0 走到 1
fn step(sample_rate: f32, seconds: f32) -> f32 {
    let frames = sample_rate * seconds;
    if frames <= 1.0 {
        1.0
    } else {
        1.0 / frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(samples: &[f32]) -> f32 {
        samples
            .iter()
            .fold(0.0f32, |peak, sample| peak.max(sample.abs()))
    }

    #[test]
    fn full_scale_audio_passes_bit_exact() {
        let mut limiter = SafetyLimiter::new(2, 48_000, 256);
        let original: Vec<f32> = (0..512)
            .map(|index| {
                if index % 7 == 0 {
                    -1.0
                } else {
                    (index as f32 * 0.37).sin()
                }
            })
            .collect();
        let mut block = original.clone();
        limiter.process(&mut block);
        assert_eq!(block, original);
        assert_eq!(limiter.take_limited_frames(), 0);
    }

    #[test]
    fn overs_are_pulled_under_full_scale_ahead_of_the_peak() {
        let mut limiter = SafetyLimiter::new(1, 48_000, 1024);
        let mut block = vec![0.9f32; 1024];
        block[600] = 1.25;
        limiter.process(&mut block);
        assert!(peak(&block) <= 1.0, "peak {}", peak(&block));
        // 预看：峰值前几十帧已经开始压，而不是只在峰值那一帧跳变
        assert!(block[580] < 0.9);
        // 远离峰值处保持原样
        assert_eq!(block[100], 0.9);
        assert!(limiter.take_limited_frames() > 0);
    }

    #[test]
    fn gain_recovers_smoothly_across_callbacks() {
        let mut limiter = SafetyLimiter::new(1, 48_000, 480);
        let mut first = vec![0.5f32; 480];
        first[479] = 2.0;
        limiter.process(&mut first);
        assert!((limiter.gain - 0.5).abs() < 1e-6);
        let mut second = vec![0.5f32; 480];
        limiter.process(&mut second);
        // 回升受速度限制：100 ms 才能从 0 回到 1，10 ms 的块里只回升约 0.1
        assert!(second.windows(2).all(|pair| pair[1] >= pair[0]));
        assert!(second[479] < 0.5 && second[479] > 0.27, "{}", second[479]);
        // 回到 1 之后又是原样直通
        for _ in 0..20 {
            let mut block = vec![0.5f32; 480];
            limiter.process(&mut block);
        }
        let mut block = vec![0.5f32; 480];
        limiter.process(&mut block);
        assert!(block.iter().all(|&sample| sample == 0.5));
    }

    #[test]
    fn stereo_frames_share_one_gain() {
        let mut limiter = SafetyLimiter::new(2, 48_000, 64);
        let mut block = vec![0.5f32; 128];
        block[64] = 1.5; // 第 32 帧左声道过线
        limiter.process(&mut block);
        let (left, right) = (block[64], block[65]);
        assert!(left <= 1.0);
        assert!((left / 1.5 - right / 0.5).abs() < 1e-6, "声像不能偏");
    }

    #[test]
    fn non_finite_samples_do_not_mute_their_neighbours() {
        let mut limiter = SafetyLimiter::new(1, 48_000, 64);
        let mut block = vec![0.5f32; 64];
        block[10] = f32::INFINITY;
        block[20] = f32::NAN;
        limiter.process(&mut block);
        assert_eq!(block[0], 0.5);
        assert_eq!(block[30], 0.5);
    }

    #[test]
    fn blocks_longer_than_the_envelope_are_processed_in_pieces() {
        let mut limiter = SafetyLimiter::new(1, 48_000, 100);
        let mut block = vec![0.5f32; 350];
        block[250] = 3.0;
        limiter.process(&mut block);
        assert!(peak(&block) <= 1.0);
    }
}
