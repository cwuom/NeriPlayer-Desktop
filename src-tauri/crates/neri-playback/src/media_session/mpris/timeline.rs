//! 桌面环境此刻显示的进度
//!
//! MPRIS 客户端不轮询进度：收到播放状态或倍速变化后按倍速自己往前推，只有收到 `Seeked` 才重新对时。
//! 所以除了真实进度，还要记住客户端推算到了哪里，两者差得多了就发一次 `Seeked`——
//! 拖动进度、缓冲卡住、循环回到开头都靠它纠正

use std::time::Instant;

/// 客户端推算的进度与真实进度允许的差距；引擎按输出缓冲报进度，几百毫秒以内的抖动不算跳转
const DRIFT_TOLERANCE_US: i64 = 1_000_000;
const RATE_EPSILON: f64 = 1e-3;

#[derive(Debug, Clone, Copy)]
struct Anchor {
    position_us: i64,
    at: Instant,
    playing: bool,
    rate: f64,
}

impl Anchor {
    fn position_at(&self, now: Instant) -> i64 {
        if !self.playing {
            return self.position_us;
        }
        let elapsed = now.saturating_duration_since(self.at).as_micros() as f64;
        self.position_us + (elapsed * self.rate).round() as i64
    }
}

/// 一次进度更新后要通知客户端的内容
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Change {
    pub rate: bool,
    /// 进度跳到了这里（微秒）
    pub seeked: Option<i64>,
}

#[derive(Debug)]
pub(super) struct Timeline {
    /// 引擎最近一次报告的进度
    actual: Anchor,
    /// 客户端按收到的通知推算出的进度
    announced: Anchor,
}

impl Timeline {
    pub fn new(now: Instant) -> Self {
        let anchor = Anchor {
            position_us: 0,
            at: now,
            playing: false,
            rate: 1.0,
        };
        Self {
            actual: anchor,
            announced: anchor,
        }
    }

    pub fn rate(&self) -> f64 {
        self.actual.rate
    }

    pub fn position_at(&self, now: Instant) -> i64 {
        self.actual.position_at(now).max(0)
    }

    pub fn observe(&mut self, now: Instant, playing: bool, position_us: i64, rate: f64) -> Change {
        let mut change = Change {
            rate: (rate - self.actual.rate).abs() > RATE_EPSILON,
            seeked: None,
        };
        let expected_us = self.announced.position_at(now);
        self.actual = Anchor {
            position_us,
            at: now,
            playing,
            rate,
        };
        self.announced = Anchor {
            position_us: expected_us,
            ..self.actual
        };
        if (position_us - expected_us).abs() > DRIFT_TOLERANCE_US {
            self.announced.position_us = position_us;
            change.seeked = Some(position_us);
        }
        change
    }

    /// 换歌：客户端收到新的元数据后从头算起
    pub fn restart(&mut self, now: Instant) {
        self.actual.position_us = 0;
        self.actual.at = now;
        self.announced = self.actual;
    }

    pub fn stop(&mut self, now: Instant) {
        self.actual.playing = false;
        self.restart(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const SECOND: i64 = 1_000_000;

    fn after(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    #[test]
    fn steady_playback_announces_nothing() {
        let start = Instant::now();
        let mut timeline = Timeline::new(start);
        assert_eq!(timeline.observe(start, true, 0, 1.0), Change::default());
        for tick in 1..=300 {
            let millis = tick * 200;
            // 进度按输出缓冲跳动
            let jitter = if tick % 2 == 0 { 90_000 } else { -90_000 };
            let position = millis as i64 * 1_000 + jitter;
            assert_eq!(
                timeline.observe(after(start, millis), true, position, 1.0),
                Change::default(),
                "tick {tick}",
            );
        }
    }

    #[test]
    fn seeks_are_announced_once_in_both_directions() {
        let start = Instant::now();
        let mut timeline = Timeline::new(start);
        timeline.observe(start, true, 0, 1.0);
        let forward = timeline.observe(after(start, 200), true, 90 * SECOND, 1.0);
        assert_eq!(forward.seeked, Some(90 * SECOND));
        let settled = timeline.observe(after(start, 400), true, 90 * SECOND + 200_000, 1.0);
        assert_eq!(settled, Change::default());
        let back = timeline.observe(after(start, 600), true, 5 * SECOND, 1.0);
        assert_eq!(back.seeked, Some(5 * SECOND));
    }

    #[test]
    fn seeking_while_paused_is_announced() {
        let start = Instant::now();
        let mut timeline = Timeline::new(start);
        let change = timeline.observe(after(start, 200), false, 30 * SECOND, 1.0);
        assert_eq!(change.seeked, Some(30 * SECOND));
        assert_eq!(timeline.position_at(after(start, 9_000)), 30 * SECOND);
    }

    #[test]
    fn a_stalled_stream_is_corrected_instead_of_drifting_away() {
        let start = Instant::now();
        let mut timeline = Timeline::new(start);
        timeline.observe(start, true, 0, 1.0);
        let corrections = (1..=20)
            .filter(|tick| {
                timeline
                    .observe(after(start, tick * 200), true, 0, 1.0)
                    .seeked
                    .is_some()
            })
            .count();
        assert!((2..=4).contains(&corrections), "{corrections}");
    }

    #[test]
    fn position_follows_the_playback_rate_between_updates() {
        let start = Instant::now();
        let mut timeline = Timeline::new(start);
        let change = timeline.observe(start, true, 10 * SECOND, 1.5);
        assert!(change.rate);
        assert_eq!(timeline.position_at(after(start, 2_000)), 13 * SECOND);
        let steady = timeline.observe(after(start, 4_000), true, 16 * SECOND, 1.5);
        assert_eq!(steady, Change::default());
    }

    #[test]
    fn a_new_track_starts_over_without_a_seek() {
        let start = Instant::now();
        let mut timeline = Timeline::new(start);
        timeline.observe(start, true, 200 * SECOND, 1.0);
        timeline.restart(after(start, 200));
        let change = timeline.observe(after(start, 400), true, 150_000, 1.0);
        assert_eq!(change, Change::default());
        // 从记住的位置续播：客户端以为从 0 开始，需要纠正
        timeline.restart(after(start, 600));
        let resumed = timeline.observe(after(start, 800), true, 60 * SECOND, 1.0);
        assert_eq!(resumed.seeked, Some(60 * SECOND));
    }

    #[test]
    fn stopping_rewinds_and_freezes_the_position() {
        let start = Instant::now();
        let mut timeline = Timeline::new(start);
        timeline.observe(start, true, 42 * SECOND, 1.0);
        timeline.stop(after(start, 200));
        assert_eq!(timeline.position_at(after(start, 5_000)), 0);
    }
}
