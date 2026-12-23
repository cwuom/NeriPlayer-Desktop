//! 在输出回调里按两路响度重新混合：不加锁，不分配内存
//!
//! 伴奏是原曲减去人声，所以 `y = 伴奏响度·x + (人声响度 − 伴奏响度)·v`。

use super::stream::VocalStream;
use super::Karaoke;
use std::sync::Arc;

/// 响度变化与开关走完全程的时间
const RAMP_SECONDS: f32 = 0.12;
/// 手上的人声少于这么多就先退回原声，攒够了再接上，避免来回跳
const LEAVE_RESERVE_SECONDS: f32 = 0.25;
const RETURN_RESERVE_SECONDS: f32 = 0.75;

/// 按固定速度走向目标的值
#[derive(Clone, Copy, Debug)]
struct Slew {
    value: f32,
    target: f32,
}

impl Slew {
    fn at(value: f32) -> Self {
        Self {
            value,
            target: value,
        }
    }

    fn settled(self) -> bool {
        self.value == self.target
    }

    fn next(&mut self, step: f32) -> f32 {
        let gap = self.target - self.value;
        self.value = if gap.abs() <= step {
            self.target
        } else {
            self.value + step.copysign(gap)
        };
        self.value
    }
}

pub struct VocalMixer {
    karaoke: Arc<Karaoke>,
    stream: Arc<VocalStream>,
    /// 下一帧的会话帧号
    position: u64,
    step: f32,
    /// 0 是原声，1 是重新混合过的
    wet: Slew,
    vocals: Slew,
    accompaniment: Slew,
    /// 放原声时的响度：人声还没算好时，两路都调低了就不能突然放出全音量的原曲
    dry: Slew,
}

impl VocalMixer {
    pub(super) fn new(karaoke: Arc<Karaoke>, stream: Arc<VocalStream>) -> Self {
        Self {
            step: 1.0 / (RAMP_SECONDS * stream.rate().max(1) as f32),
            karaoke,
            stream,
            position: 0,
            wet: Slew::at(0.0),
            vocals: Slew::at(1.0),
            accompaniment: Slew::at(1.0),
            dry: Slew::at(1.0),
        }
    }

    /// 丢掉了这么多帧，没有出声
    pub fn skip(&mut self, frames: usize) {
        self.position += frames as u64;
        self.stream.set_played(self.position);
    }

    /// `samples` 是刚从输出缓冲里按顺序取出的整帧
    pub fn process(&mut self, samples: &mut [f32], channels: usize) {
        let channels = channels.max(1);
        let frames = samples.len() / channels;
        if frames == 0 {
            return;
        }
        let first = self.position;
        self.retarget(first, frames);
        if first == 0 {
            // 起播前已经等过人声，第一帧就该是调好的响度
            for slew in [
                &mut self.wet,
                &mut self.vocals,
                &mut self.accompaniment,
                &mut self.dry,
            ] {
                slew.value = slew.target;
            }
        }
        self.skip(frames);
        let untouched = self.wet.settled()
            && self.wet.value == 0.0
            && self.dry.settled()
            && self.dry.value == 1.0;
        if !untouched {
            self.mix(first, samples, channels);
        }
    }

    fn retarget(&mut self, first: u64, frames: usize) {
        if !(self.stream.is_engaged() && self.karaoke.is_running()) {
            self.wet.target = 0.0;
            self.dry.target = 1.0;
            return;
        }
        let (vocals, accompaniment) = self.karaoke.gains();
        self.vocals.target = vocals;
        self.accompaniment.target = accompaniment;
        self.dry.target = vocals.max(accompaniment);
        let last = first + frames as u64;
        let reserve = self.stream.timeline.reserve_from(first) as f32 / self.stream.rate() as f32;
        let enough = if self.stream.is_complete() {
            // 歌曲快放完时手上自然越来越少，不算断流
            self.stream.timeline.reserve_from(first) >= last - first
        } else if self.wet.target > 0.0 {
            reserve >= LEAVE_RESERVE_SECONDS
        } else {
            reserve >= RETURN_RESERVE_SECONDS || (first == 0 && reserve >= LEAVE_RESERVE_SECONDS)
        };
        self.wet.target = if enough { 1.0 } else { 0.0 };
    }

    fn mix(&mut self, first: u64, samples: &mut [f32], channels: usize) {
        let timeline = self.stream.timeline.reader();
        let mono_source = self.stream.is_mono_source();
        for (offset, frame) in samples.chunks_exact_mut(channels).enumerate() {
            let wet = self.wet.next(self.step);
            let vocals = self.vocals.next(self.step);
            let accompaniment = self.accompaniment.next(self.step);
            let dry = self.dry.next(self.step);
            let voice = timeline
                .as_ref()
                .filter(|_| wet > 0.0)
                .and_then(|timeline| timeline.get(first + offset as u64))
                .unwrap_or([0.0; 2]);
            let original = dry + (accompaniment - dry) * wet;
            let voiced = (vocals - accompaniment) * wet;
            let middle = (voice[0] + voice[1]) * 0.5;
            match frame {
                [mono] => *mono = original * *mono + voiced * middle,
                // 同一份声音铺到了所有声道，环绕声道里也有人声
                same if mono_source => {
                    for sample in same {
                        *sample = original * *sample + voiced * middle;
                    }
                }
                [left, right, others @ ..] => {
                    *left = original * *left + voiced * voice[0];
                    *right = original * *right + voiced * voice[1];
                    for sample in others {
                        *sample *= original;
                    }
                }
                [] => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::karaoke::VocalFeed;

    const RATE: u32 = 48_000;

    struct Bench {
        karaoke: Arc<Karaoke>,
        stream: Arc<VocalStream>,
        mixer: VocalMixer,
    }

    fn bench() -> Bench {
        let karaoke = Karaoke::new_shared();
        karaoke.pretend_running();
        let stream = Arc::new(VocalStream::new(RATE, 2, 2));
        VocalFeed::new(Arc::clone(&karaoke), Arc::clone(&stream)).engage(0, &[]);
        Bench {
            mixer: VocalMixer::new(Arc::clone(&karaoke), Arc::clone(&stream)),
            karaoke,
            stream,
        }
    }

    fn play(bench: &mut Bench, value: f32, frames: usize) -> Vec<f32> {
        let mut samples = vec![value; frames * 2];
        bench.mixer.process(&mut samples, 2);
        samples
    }

    #[test]
    fn samples_are_untouched_when_karaoke_is_off() {
        let karaoke = Karaoke::new_shared();
        let stream = Arc::new(VocalStream::new(RATE, 2, 2));
        let mut mixer = VocalMixer::new(karaoke, Arc::clone(&stream));
        let source: Vec<f32> = (0..200).map(|value| value as f32 * 0.001_234_5).collect();
        let mut samples = source.clone();
        mixer.process(&mut samples, 2);
        assert_eq!(samples, source);
        assert_eq!(stream.played(), 100);
    }

    #[test]
    fn accompaniment_only_removes_the_vocals_from_the_first_frame() {
        let mut bench = bench();
        bench.karaoke.set_gains(0.0, 1.0);
        bench
            .stream
            .timeline
            .publish(0, &vec![0.3; RATE as usize * 2], 0, 0);
        let out = play(&mut bench, 0.5, 256);
        assert!(out.iter().all(|value| (value - 0.2).abs() < 1e-6));
    }

    #[test]
    fn each_level_scales_its_own_part() {
        let mut bench = bench();
        bench.karaoke.set_gains(1.5, 0.5);
        bench
            .stream
            .timeline
            .publish(0, &vec![0.3; RATE as usize * 2], 0, 0);
        let out = play(&mut bench, 0.5, 16);
        // 人声 0.3 × 1.5 + 伴奏 0.2 × 0.5
        assert!(out.iter().all(|value| (value - 0.55).abs() < 1e-6));
    }

    #[test]
    fn switching_on_mid_song_waits_for_vocals_and_ramps() {
        let mut bench = bench();
        bench.karaoke.set_gains(0.0, 1.0);
        let out = play(&mut bench, 0.5, 4_800);
        assert!(out.iter().all(|value| *value == 0.5), "人声没好先放原声");
        bench
            .stream
            .timeline
            .publish(4_800, &vec![0.5; RATE as usize * 2], 0, 4_800);
        let out = play(&mut bench, 0.5, 9_600);
        assert!(out[0] > 0.49);
        assert!(out
            .windows(3)
            .all(|samples| samples[2] <= samples[0] + 1e-6));
        assert!(out[9_600 * 2 - 1].abs() < 1e-6);
    }

    #[test]
    fn starving_returns_to_the_original_without_a_jump() {
        let mut bench = bench();
        bench.karaoke.set_gains(0.0, 1.0);
        bench
            .stream
            .timeline
            .publish(0, &vec![0.4; 12_000 * 2], 0, 0);
        play(&mut bench, 0.4, 1);
        let mut previous = 0.0;
        for _ in 0..60 {
            for value in play(&mut bench, 0.4, 480).iter().step_by(2) {
                assert!((value - previous).abs() < 0.01, "{previous} -> {value}");
                previous = *value;
            }
        }
        assert_eq!(previous, 0.4);
    }

    #[test]
    fn a_song_that_is_fully_separated_never_starves() {
        let mut bench = bench();
        bench.karaoke.set_gains(0.0, 1.0);
        bench
            .stream
            .timeline
            .publish(0, &vec![0.4; 2_400 * 2], 0, 0);
        bench.stream.set_complete(true);
        for _ in 0..5 {
            let out = play(&mut bench, 0.4, 480);
            assert!(out.iter().all(|value| value.abs() < 1e-6));
        }
    }

    #[test]
    fn a_gap_before_the_ending_plays_the_original_instead_of_silence() {
        let mut bench = bench();
        bench.karaoke.set_gains(1.0, 0.0);
        let vocals = vec![0.4; RATE as usize * 2];
        bench.stream.timeline.publish(0, &vocals, 0, 0);
        play(&mut bench, 0.4, 480);
        // 中间跳过了一段，结尾算好了
        bench.stream.timeline.publish(96_000, &vocals, 0, 480);
        bench.stream.set_complete(true);
        for _ in 0..20 {
            play(&mut bench, 0.4, 480);
        }
        let out = play(&mut bench, 0.4, 480);
        assert!(out.iter().all(|value| (value - 0.4).abs() < 1e-6));
    }

    #[test]
    fn mono_songs_lose_their_vocals_on_every_channel() {
        let karaoke = Karaoke::new_shared();
        karaoke.pretend_running();
        karaoke.set_gains(0.0, 1.0);
        let stream = Arc::new(VocalStream::new(RATE, 6, 1));
        VocalFeed::new(Arc::clone(&karaoke), Arc::clone(&stream)).engage(0, &[]);
        stream
            .timeline
            .publish(0, &vec![0.3; RATE as usize * 2], 0, 0);
        let mut samples = [0.5; 6 * 8];
        VocalMixer::new(karaoke, stream).process(&mut samples, 6);
        assert!(samples.iter().all(|value| (value - 0.2).abs() < 1e-6));
    }

    #[test]
    fn a_quiet_setting_does_not_burst_out_while_waiting() {
        let mut bench = bench();
        bench.karaoke.set_gains(0.2, 0.3);
        let out = play(&mut bench, 1.0, 64);
        assert!(out.iter().all(|value| (value - 0.3).abs() < 1e-6));
    }

    #[test]
    fn mono_and_extra_channels_are_mixed_too() {
        let mut bench = bench();
        bench.karaoke.set_gains(0.0, 1.0);
        bench
            .stream
            .timeline
            .publish(0, &[0.2, 0.4].repeat(RATE as usize), 0, 0);
        let mut mono = [0.5; 4];
        bench.mixer.process(&mut mono, 1);
        assert!(mono.iter().all(|value| (value - 0.2).abs() < 1e-6));
        let mut wide = [0.5, 0.5, 0.0, 0.0];
        bench.mixer.process(&mut wide, 4);
        assert!((wide[0] - 0.3).abs() < 1e-6 && (wide[1] - 0.1).abs() < 1e-6);
        assert_eq!(&wide[2..], &[0.0, 0.0]);
    }
}
