//! WASAPI 独占模式的格式协商（纯计算部分，三端都编译以便单测）
//!
//! 独占模式绕过系统混音器，设备只接受它硬件真正支持的格式，所以按「32 位整数 →
//! 24 位有效位的 32 位容器 → 32 位浮点 → 16 位整数」依次尝试。采样率先试音源的原生
//! 采样率（直通、不经重采样），设备不支持再试与它成整数倍的标准采样率，最后才退回
//! 共享模式的混音格式；声道数沿用混音格式。

use std::sync::atomic::{AtomicBool, Ordering};

static EXCLUSIVE_OUTPUT_REQUESTED: AtomicBool = AtomicBool::new(false);

/// 设置是否请求独占输出，返回之前的值；只影响之后新建的输出流
pub fn set_exclusive_output(enabled: bool) -> bool {
    EXCLUSIVE_OUTPUT_REQUESTED.swap(enabled, Ordering::AcqRel)
}

pub fn exclusive_output_requested() -> bool {
    EXCLUSIVE_OUTPUT_REQUESTED.load(Ordering::Acquire)
}

/// 平台是否提供独占输出（目前只有 Windows WASAPI）
pub const EXCLUSIVE_OUTPUT_SUPPORTED: bool = cfg!(target_os = "windows");

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExclusiveSampleKind {
    F32,
    I32,
    I16,
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExclusiveFormat {
    pub kind: ExclusiveSampleKind,
    pub container_bits: u16,
    pub valid_bits: u16,
}

#[cfg(any(target_os = "windows", test))]
impl ExclusiveFormat {
    pub fn block_align(self, channels: u16) -> u16 {
        channels * (self.container_bits / 8)
    }
}

#[cfg(any(target_os = "windows", test))]
/// 依次尝试的独占格式。整数 PCM 在前：16/24 位音源换算成 32 位整数是精确的，
/// 交给硬件的就是原样本；浮点还要驱动再转一次整数，缩放系数和抖动由驱动决定，
/// 不保证逐位还原。浮点排在 16 位前面，免得只支持这两种的设备把 24 位音源截成 16 位。
/// 24-in-32 写入时仍按满幅 i32，驱动只取高 24 位
pub const EXCLUSIVE_FORMAT_CANDIDATES: [ExclusiveFormat; 4] = [
    ExclusiveFormat {
        kind: ExclusiveSampleKind::I32,
        container_bits: 32,
        valid_bits: 32,
    },
    ExclusiveFormat {
        kind: ExclusiveSampleKind::I32,
        container_bits: 32,
        valid_bits: 24,
    },
    ExclusiveFormat {
        kind: ExclusiveSampleKind::F32,
        container_bits: 32,
        valid_bits: 32,
    },
    ExclusiveFormat {
        kind: ExclusiveSampleKind::I16,
        container_bits: 16,
        valid_bits: 16,
    },
];

#[cfg(any(target_os = "windows", test))]
/// 标准扬声器布局掩码；独占模式下不少驱动拒绝 DIRECTOUT(0)，常见声道数要给真实布局
pub fn channel_mask(channels: u16) -> u32 {
    const FL: u32 = 0x1;
    const FR: u32 = 0x2;
    const FC: u32 = 0x4;
    const LFE: u32 = 0x8;
    const BL: u32 = 0x10;
    const BR: u32 = 0x20;
    const SL: u32 = 0x200;
    const SR: u32 = 0x400;
    match channels {
        1 => FC,
        2 => FL | FR,
        4 => FL | FR | BL | BR,
        6 => FL | FR | FC | LFE | BL | BR,
        8 => FL | FR | FC | LFE | BL | BR | SL | SR,
        _ => 0,
    }
}

#[cfg(any(target_os = "windows", test))]
/// 帧数换算成 100ns 单位的周期（四舍五入），用于 BUFFER_SIZE_NOT_ALIGNED 后按对齐帧数重试
pub fn frames_to_hns(frames: u32, sample_rate: u32) -> i64 {
    let rate = u64::from(sample_rate.max(1));
    ((10_000_000u64 * u64::from(frames) + rate / 2) / rate) as i64
}

#[cfg(any(target_os = "windows", test))]
/// 设备常见的标准采样率（44.1k、48k 两族）；音源采样率被拒时从这里找整数倍的替代
const STANDARD_SAMPLE_RATES: [u32; 10] = [
    44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 352_800, 384_000, 705_600, 768_000,
];

#[cfg(any(target_os = "windows", test))]
/// 独占流依次尝试的采样率
///
/// 先按音源采样率直通。设备不支持时（常见于低于 44.1k 的音源，或超出设备上限的高采样率），
/// 先试音源的整数倍，由近到远，升采样不丢信息；再试整数分之一，由高到低，不低于 44.1k。
/// 重采样器是线性插值，整数比时每隔固定几个样本就正好落在原样本上，失真比 44.1k↔48k
/// 这种非整数比小。都不行才用混音格式：它是用户在系统里设的固定值（常见 48k/192k），
/// 一直用它就是每首歌都在重采样
pub fn exclusive_sample_rates(source_rate: u32, mix_rate: u32) -> Vec<u32> {
    fn push(rates: &mut Vec<u32>, rate: u32) {
        if rate > 0 && !rates.contains(&rate) {
            rates.push(rate);
        }
    }
    let mut rates = Vec::new();
    push(&mut rates, source_rate);
    if source_rate > 0 {
        for rate in STANDARD_SAMPLE_RATES {
            if rate > source_rate && rate.is_multiple_of(source_rate) {
                push(&mut rates, rate);
            }
        }
        for rate in STANDARD_SAMPLE_RATES.into_iter().rev() {
            if rate < source_rate && source_rate.is_multiple_of(rate) {
                push(&mut rates, rate);
            }
        }
    }
    push(&mut rates, mix_rate);
    rates
}

#[cfg(any(target_os = "windows", test))]
/// 独占渲染线程的唤醒统计，暂停或停止时打进日志，用来判断爆音是否出在输出端
///
/// 设备每个周期触发一次事件，每次都要在一个周期内交出数据。两次唤醒相隔超过两个
/// 周期，说明中间那次事件晚了不止一个周期才处理，必然错过了截止时间。
/// 判据偏保守，只统计确定错过的；ring 欠载另有 underruns 计数
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ExclusiveWakeStats {
    pub wakeups: u64,
    pub late_wakeups: u64,
    pub max_gap_us: u64,
}

#[cfg(any(target_os = "windows", test))]
impl ExclusiveWakeStats {
    pub fn observe(&mut self, gap_us: u64, period_us: u64) {
        self.wakeups += 1;
        self.max_gap_us = self.max_gap_us.max(gap_us);
        if gap_us > period_us.saturating_mul(2) {
            self.late_wakeups += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_prefer_wide_integers_before_float() {
        // #96：比特完美输出要把整数样本原样交给硬件，浮点要经驱动转换
        let kinds: Vec<_> = EXCLUSIVE_FORMAT_CANDIDATES
            .iter()
            .map(|format| (format.kind, format.valid_bits))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (ExclusiveSampleKind::I32, 32),
                (ExclusiveSampleKind::I32, 24),
                (ExclusiveSampleKind::F32, 32),
                (ExclusiveSampleKind::I16, 16),
            ]
        );
        assert_eq!(EXCLUSIVE_FORMAT_CANDIDATES[0].block_align(2), 8);
        assert_eq!(EXCLUSIVE_FORMAT_CANDIDATES[3].block_align(2), 4);
    }

    #[test]
    fn channel_masks_follow_standard_layouts() {
        assert_eq!(channel_mask(1), 0x4);
        assert_eq!(channel_mask(2), 0x3);
        assert_eq!(channel_mask(6), 0x3F);
        assert_eq!(channel_mask(8), 0x63F);
        assert_eq!(channel_mask(3), 0);
    }

    #[test]
    fn aligned_period_rounds_to_nearest_hundred_nanoseconds() {
        // 48 kHz 下 480 帧正好 10ms
        assert_eq!(frames_to_hns(480, 48_000), 100_000);
        // 44.1 kHz 下 441 帧也是 10ms；448 帧（常见对齐值）≈ 10.1587ms
        assert_eq!(frames_to_hns(441, 44_100), 100_000);
        assert_eq!(frames_to_hns(448, 44_100), 101_587);
        assert_eq!(frames_to_hns(10, 0), 100_000_000);
    }

    #[test]
    fn exclusive_rates_try_source_rate_before_mix_format() {
        // 回归 #97：系统设成 192k 时 44.1k 的歌也被重采样到 192k 输出
        let rates = exclusive_sample_rates(44_100, 192_000);
        assert_eq!(rates.first(), Some(&44_100));
        assert_eq!(rates.last(), Some(&192_000));
        assert_eq!(
            exclusive_sample_rates(48_000, 48_000).first(),
            Some(&48_000)
        );
        assert_eq!(exclusive_sample_rates(0, 48_000), vec![48_000]);
        assert!(exclusive_sample_rates(0, 0).is_empty());
    }

    #[test]
    fn rejected_source_rate_falls_back_to_integer_multiples_first() {
        // #96：设备不支持音源采样率时，先找同族的整数倍，而不是直接回到系统设的采样率
        assert_eq!(
            exclusive_sample_rates(22_050, 48_000),
            vec![22_050, 44_100, 88_200, 176_400, 352_800, 705_600, 48_000]
        );
        assert_eq!(
            exclusive_sample_rates(44_100, 48_000),
            vec![44_100, 88_200, 176_400, 352_800, 705_600, 48_000]
        );
        // 超出设备上限的高采样率：升不上去就降到整数分之一，由高到低
        assert_eq!(
            exclusive_sample_rates(352_800, 192_000),
            vec![352_800, 705_600, 176_400, 88_200, 44_100, 192_000]
        );
        // 混音格式恰好同族时不重复尝试
        assert_eq!(
            exclusive_sample_rates(96_000, 48_000),
            vec![96_000, 192_000, 384_000, 768_000, 48_000]
        );
        // 非 2 的幂的整数倍也算：16k 的语音可以按 3 倍升到 48k
        assert_eq!(
            exclusive_sample_rates(16_000, 44_100),
            vec![16_000, 48_000, 96_000, 192_000, 384_000, 768_000, 44_100]
        );
    }

    #[test]
    fn fallback_never_downsamples_below_cd_rate() {
        // 44.1k 被拒时降到 22.05k 比用混音格式更糟，不能出现在候选里
        let rates = exclusive_sample_rates(44_100, 48_000);
        assert!(rates.iter().all(|rate| *rate >= 44_100));
        let rates = exclusive_sample_rates(88_200, 48_000);
        assert!(!rates.contains(&22_050));
        assert!(rates.contains(&44_100));
    }

    #[test]
    fn wake_stats_count_only_gaps_beyond_two_periods_as_late() {
        let mut stats = ExclusiveWakeStats::default();
        // 10ms 周期：正常抖动和刚好两个周期都不算错过
        stats.observe(10_400, 10_000);
        stats.observe(20_000, 10_000);
        assert_eq!(stats.late_wakeups, 0);
        stats.observe(20_001, 10_000);
        stats.observe(35_000, 10_000);
        assert_eq!(
            stats,
            ExclusiveWakeStats {
                wakeups: 4,
                late_wakeups: 2,
                max_gap_us: 35_000,
            }
        );
    }

    #[test]
    fn exclusive_request_flag_reports_previous_value() {
        let original = exclusive_output_requested();
        assert_eq!(set_exclusive_output(true), original);
        assert!(exclusive_output_requested());
        assert!(set_exclusive_output(original));
        assert_eq!(exclusive_output_requested(), original);
    }
}
