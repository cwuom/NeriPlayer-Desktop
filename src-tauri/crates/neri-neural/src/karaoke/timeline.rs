//! 分离好的人声：推理线程写、输出回调读，两边都不加锁
//!
//! 按会话里的绝对帧号存放。推理线程写完样本再公布范围；换模型时会改写已经公布、但离播放位置还远的部分，
//! 回调读到新旧哪一个都是有效的人声。

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::OnceLock;

pub(super) struct Timeline {
    capacity: usize,
    /// 第一次用到才分配：没开卡拉 OK 时不占内存
    samples: OnceLock<Box<[AtomicU32]>>,
    start: AtomicU64,
    end: AtomicU64,
}

impl Timeline {
    pub(super) fn new(capacity_frames: usize) -> Self {
        Self {
            capacity: capacity_frames.max(1),
            samples: OnceLock::new(),
            start: AtomicU64::new(0),
            end: AtomicU64::new(0),
        }
    }

    /// 已经公布的范围 `[start, end)`
    pub(super) fn range(&self) -> (u64, u64) {
        // 先读终点：改到别处重新开始时先收起终点，这样读到的范围不会比实际的大
        let end = self.end.load(Ordering::Acquire);
        (self.start.load(Ordering::Acquire), end)
    }

    /// 从 `frame` 起还有多少帧人声
    pub(super) fn reserve_from(&self, frame: u64) -> u64 {
        let (start, end) = self.range();
        if frame < start {
            0
        } else {
            end.saturating_sub(frame)
        }
    }

    pub(super) fn reader(&self) -> Option<TimelineReader<'_>> {
        let samples = self.samples.get()?;
        let (start, end) = self.range();
        Some(TimelineReader {
            samples,
            capacity: self.capacity as u64,
            start,
            end,
        })
    }

    /// 从 `at` 帧起写入立体声；与已有的人声重叠时，开头 `fade_frames` 帧从旧的过渡到新的
    ///
    /// 只能由推理线程调用。`played` 是回调已经用到的位置，超出容量的部分不写
    pub(super) fn publish(&self, at: u64, stereo: &[f32], fade_frames: usize, played: u64) {
        let samples = self
            .samples
            .get_or_init(|| (0..self.capacity * 2).map(|_| AtomicU32::new(0)).collect());
        let limit = played.saturating_add(self.capacity as u64);
        let frames = (stereo.len() / 2).min(usize::try_from(limit.saturating_sub(at)).unwrap_or(0));
        if frames == 0 {
            return;
        }
        let (start, end) = self.range();
        let connected = start <= at && at <= end && start < end;
        let new_end = at + frames as u64;
        if connected {
            // 即将被盖掉的旧样本先从范围里去掉
            let oldest = new_end.max(end).saturating_sub(self.capacity as u64);
            self.start.store(start.max(oldest), Ordering::Release);
        } else {
            self.end.store(0, Ordering::Release);
            self.start.store(at, Ordering::Release);
        }
        let overlap = if connected {
            usize::try_from(end - at).unwrap_or(usize::MAX)
        } else {
            0
        };
        let fade = fade_frames.min(overlap).min(frames);
        for (frame, pair) in stereo.chunks_exact(2).take(frames).enumerate() {
            let slot = (at + frame as u64) % self.capacity as u64 * 2;
            for (channel, &value) in pair.iter().enumerate() {
                let sample = &samples[slot as usize + channel];
                let value = if frame < fade {
                    let rising = (frame + 1) as f32 / (fade + 1) as f32;
                    let old = f32::from_bits(sample.load(Ordering::Relaxed));
                    old + (value - old) * rising
                } else {
                    value
                };
                sample.store(value.to_bits(), Ordering::Relaxed);
            }
        }
        let published = if connected { new_end.max(end) } else { new_end };
        self.end.store(published, Ordering::Release);
    }
}

/// 一次回调里用的只读视图：范围只取一次
pub(super) struct TimelineReader<'a> {
    samples: &'a [AtomicU32],
    capacity: u64,
    start: u64,
    end: u64,
}

impl TimelineReader<'_> {
    pub(super) fn get(&self, frame: u64) -> Option<[f32; 2]> {
        if frame < self.start || frame >= self.end {
            return None;
        }
        let slot = (frame % self.capacity) as usize * 2;
        Some(
            [slot, slot + 1].map(|slot| f32::from_bits(self.samples[slot].load(Ordering::Relaxed))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn constant(value: f32, frames: usize) -> Vec<f32> {
        vec![value; frames * 2]
    }

    #[test]
    fn nothing_is_allocated_before_the_first_write() {
        let timeline = Timeline::new(1_000);
        assert!(timeline.reader().is_none());
        assert_eq!(timeline.reserve_from(0), 0);
    }

    #[test]
    fn appended_vocals_extend_the_range_and_drop_the_oldest() {
        let timeline = Timeline::new(10);
        timeline.publish(0, &constant(0.1, 6), 0, 0);
        assert_eq!(timeline.range(), (0, 6));
        timeline.publish(6, &constant(0.2, 6), 0, 5);
        assert_eq!(timeline.range(), (2, 12));
        let reader = timeline.reader().unwrap();
        assert_eq!(reader.get(1), None);
        assert_eq!(reader.get(5), Some([0.1; 2]));
        assert_eq!(reader.get(11), Some([0.2; 2]));
        assert_eq!(reader.get(12), None);
    }

    #[test]
    fn frames_beyond_the_capacity_are_not_written() {
        let timeline = Timeline::new(10);
        timeline.publish(0, &constant(0.5, 30), 0, 0);
        assert_eq!(timeline.range(), (0, 10));
        timeline.publish(10, &constant(0.6, 5), 0, 3);
        assert_eq!(timeline.range(), (3, 13));
    }

    #[test]
    fn a_takeover_fades_from_the_old_vocals_and_keeps_the_rest() {
        let timeline = Timeline::new(100);
        timeline.publish(0, &constant(1.0, 50), 0, 0);
        timeline.publish(20, &constant(0.0, 10), 4, 0);
        assert_eq!(timeline.range(), (0, 50));
        let reader = timeline.reader().unwrap();
        assert_eq!(reader.get(19), Some([1.0; 2]));
        let faded: Vec<f32> = (20..24)
            .map(|frame| reader.get(frame).unwrap()[0])
            .collect();
        assert!(faded.windows(2).all(|pair| pair[0] > pair[1]) && faded[0] < 1.0);
        assert_eq!(reader.get(25), Some([0.0; 2]));
        assert_eq!(reader.get(30), Some([1.0; 2]), "新的还没算到的地方照旧");
    }

    #[test]
    fn a_jump_forgets_what_came_before() {
        let timeline = Timeline::new(100);
        timeline.publish(0, &constant(1.0, 10), 0, 0);
        timeline.publish(40, &constant(0.5, 10), 4, 30);
        assert_eq!(timeline.range(), (40, 50));
        assert_eq!(timeline.reserve_from(20), 0);
        assert_eq!(timeline.reader().unwrap().get(40), Some([0.5; 2]));
    }
}
