//! 用多少线程、窗口重叠多少，以及实测速度不够时怎么调

use serde::{Deserialize, Serialize};

/// 性能与占用的取舍，用户选的
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PerformanceMode {
    /// 按实测速度增减线程，够快就尽量少占，必要时换较轻的模型
    #[default]
    Auto,
    Efficient,
    Balanced,
    Quality,
}

/// 推理线程按它运行
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Tuning {
    pub threads: usize,
    /// 相邻窗口重叠的比例，越高衔接越平滑，计算量也越大
    pub overlap: f32,
    /// 让系统优先保证其他程序，能用能效核心时用能效核心
    pub background: bool,
}

const OVERLAP: f32 = 0.12;
const TIGHT_OVERLAP: f32 = 0.06;
const SMOOTH_OVERLAP: f32 = 0.25;
/// 再多线程，内存带宽先成为瓶颈，也会挤占界面和其他程序
const MAX_THREADS: usize = 4;

/// 低于这个倍数的实时速度，系统一忙就会断流
const SLOW_SPEED: f32 = 1.6;
const SLOW_WINDOWS: u32 = 2;
/// 按线程数折算后仍有这么快，才退回少用线程的一档
const RELAXED_SPEED: f32 = 3.0;
const RELAXED_WINDOWS: u32 = 8;

/// 根据实测速度自动调整的状态；只有 [`PerformanceMode::Auto`] 会动
#[derive(Debug)]
pub(super) struct Tuner {
    mode: PerformanceMode,
    max_threads: usize,
    level: usize,
    slow: u32,
    relaxed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Verdict {
    Keep,
    /// 参数变了，按新的 [`Tuner::tuning`] 继续
    Changed,
    /// 已经调到头还是跟不上，该换较轻的模型
    TooSlow,
}

impl Tuner {
    /// `heavy`：模型很重，单线程多半赶不上播放。先用足线程，有富余再退，免得开头一直放原唱
    pub(super) fn new(mode: PerformanceMode, cores: usize, heavy: bool) -> Self {
        let mut tuner = Self {
            mode,
            // 至少留一个核心给解码、界面和音频输出
            max_threads: cores.saturating_sub(1).clamp(1, MAX_THREADS),
            level: 0,
            slow: 0,
            relaxed: 0,
        };
        if heavy {
            tuner.level = tuner.levels().len() - 1;
        }
        tuner
    }

    fn levels(&self) -> Vec<Tuning> {
        let level = |threads: usize, overlap| Tuning {
            threads: threads.min(self.max_threads),
            overlap,
            background: false,
        };
        let mut levels = vec![
            level(1, OVERLAP),
            level(2, OVERLAP),
            level(MAX_THREADS, TIGHT_OVERLAP),
        ];
        levels.dedup();
        levels
    }

    pub(super) fn tuning(&self) -> Tuning {
        let threads = |wanted: usize| wanted.min(self.max_threads);
        match self.mode {
            PerformanceMode::Auto => {
                let levels = self.levels();
                levels[self.level.min(levels.len() - 1)]
            }
            PerformanceMode::Efficient => Tuning {
                threads: 1,
                overlap: TIGHT_OVERLAP,
                background: true,
            },
            PerformanceMode::Balanced => Tuning {
                threads: threads(2),
                overlap: OVERLAP,
                background: false,
            },
            PerformanceMode::Quality => Tuning {
                threads: threads(MAX_THREADS),
                overlap: SMOOTH_OVERLAP,
                background: false,
            },
        }
    }

    /// 每算完一个窗口报一次速度（几倍实时）
    pub(super) fn observe(&mut self, speed: f32) -> Verdict {
        if self.mode != PerformanceMode::Auto {
            return Verdict::Keep;
        }
        let levels = self.levels();
        if speed < SLOW_SPEED {
            self.relaxed = 0;
            self.slow += 1;
            if self.slow < SLOW_WINDOWS {
                return Verdict::Keep;
            }
            self.slow = 0;
            if self.level + 1 >= levels.len() {
                return Verdict::TooSlow;
            }
            self.level += 1;
            return Verdict::Changed;
        }
        self.slow = 0;
        if self.level == 0 {
            return Verdict::Keep;
        }
        let (current, lower) = (levels[self.level], levels[self.level - 1]);
        let expected = speed * lower.threads as f32 / current.threads as f32;
        if expected < RELAXED_SPEED {
            self.relaxed = 0;
            return Verdict::Keep;
        }
        self.relaxed += 1;
        if self.relaxed < RELAXED_WINDOWS {
            return Verdict::Keep;
        }
        self.relaxed = 0;
        self.level -= 1;
        Verdict::Changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_starts_with_one_thread_and_adds_them_when_slow() {
        let mut tuner = Tuner::new(PerformanceMode::Auto, 8, false);
        assert_eq!(tuner.tuning().threads, 1);
        assert_eq!(tuner.observe(1.2), Verdict::Keep, "偶尔慢一次不算");
        assert_eq!(tuner.observe(1.2), Verdict::Changed);
        assert_eq!(tuner.tuning().threads, 2);
        tuner.observe(1.2);
        assert_eq!(tuner.observe(1.2), Verdict::Changed);
        assert_eq!(tuner.tuning().threads, 4);
        assert!(tuner.tuning().overlap < OVERLAP);
        tuner.observe(1.2);
        assert_eq!(tuner.observe(1.2), Verdict::TooSlow);
    }

    #[test]
    fn a_heavy_model_starts_with_every_thread_and_gives_them_back() {
        let mut tuner = Tuner::new(PerformanceMode::Auto, 8, true);
        assert_eq!(tuner.tuning().threads, 4);
        // 折算到一个线程还有 4 倍，一路退到底
        for (speed, threads) in [(16.0, 2), (8.0, 1)] {
            for _ in 1..RELAXED_WINDOWS {
                assert_eq!(tuner.observe(speed), Verdict::Keep);
            }
            assert_eq!(tuner.observe(speed), Verdict::Changed);
            assert_eq!(tuner.tuning().threads, threads);
        }
        let mut tuner = Tuner::new(PerformanceMode::Auto, 8, true);
        tuner.observe(1.0);
        assert_eq!(tuner.observe(1.0), Verdict::TooSlow, "已经用足了线程");
        assert_eq!(
            Tuner::new(PerformanceMode::Efficient, 8, true)
                .tuning()
                .threads,
            1
        );
    }

    #[test]
    fn auto_gives_threads_back_only_with_enough_margin() {
        let mut tuner = Tuner::new(PerformanceMode::Auto, 8, false);
        tuner.observe(1.0);
        tuner.observe(1.0);
        for _ in 0..RELAXED_WINDOWS * 2 {
            assert_eq!(tuner.observe(4.0), Verdict::Keep, "退回去只剩两倍，不退");
        }
        for _ in 1..RELAXED_WINDOWS {
            assert_eq!(tuner.observe(8.0), Verdict::Keep);
        }
        assert_eq!(tuner.observe(8.0), Verdict::Changed);
        assert_eq!(tuner.tuning().threads, 1);
    }

    #[test]
    fn small_machines_never_use_every_core() {
        let mut tuner = Tuner::new(PerformanceMode::Auto, 2, false);
        assert_eq!(tuner.tuning().threads, 1);
        tuner.observe(1.0);
        assert_eq!(tuner.observe(1.0), Verdict::Changed, "还能减少重叠");
        assert_eq!(tuner.tuning().threads, 1);
        tuner.observe(1.0);
        assert_eq!(tuner.observe(1.0), Verdict::TooSlow);
        assert_eq!(
            Tuner::new(PerformanceMode::Quality, 1, false)
                .tuning()
                .threads,
            1
        );
    }

    #[test]
    fn chosen_modes_stay_as_they_are() {
        let mut tuner = Tuner::new(PerformanceMode::Efficient, 8, false);
        let before = tuner.tuning();
        assert!(before.background);
        for _ in 0..10 {
            assert_eq!(tuner.observe(0.5), Verdict::Keep);
        }
        assert_eq!(tuner.tuning(), before);
    }
}
