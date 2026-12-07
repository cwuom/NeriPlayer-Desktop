//! 局域网一起听的定时起播闸门
//!
//! 房间要求全员在同一个未来时刻发出第一个音乐样本：闸门关着时输出流照常运行、只写静音，
//! 时钟停在请求的位置，解码继续把 ring 填满；放行时按设备回调给出的出声延迟，
//! 在缓冲内精确到帧地切入音乐。稳定播放中的 nudge 也在这里以插入静音或跳过样本生效，
//! 不重建输出流。应用里只有一个播放引擎，所以闸门是进程级状态

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};

use crate::metrics;

const OPEN: u64 = 0;
const HOLD: u64 = u64::MAX;

struct Gate {
    target_ns: AtomicU64,
    output_latency_ns: AtomicU64,
    buffered_ms: AtomicU64,
    decode_finished: AtomicBool,
    callback_ns: AtomicU64,
    started_ns: AtomicU64,
    sample_rate: AtomicU32,
    /// 待生效的帧偏移：正数是还要插入的静音帧，负数是还要跳过的样本帧
    pending_shift_frames: AtomicI64,
    /// 按计划起播之后的欠载次数
    underruns: AtomicU64,
}

impl Gate {
    const fn new() -> Self {
        Self {
            target_ns: AtomicU64::new(OPEN),
            output_latency_ns: AtomicU64::new(0),
            buffered_ms: AtomicU64::new(0),
            decode_finished: AtomicBool::new(false),
            callback_ns: AtomicU64::new(0),
            started_ns: AtomicU64::new(0),
            sample_rate: AtomicU32::new(48_000),
            pending_shift_frames: AtomicI64::new(0),
            underruns: AtomicU64::new(0),
        }
    }
}

#[cfg(not(test))]
static GATE: Gate = Gate::new();

#[cfg(not(test))]
fn gate() -> &'static Gate {
    &GATE
}

// 单测并行跑，各线程各用一份闸门，互不影响其它渲染测试
#[cfg(test)]
thread_local! {
    static GATE: &'static Gate = Box::leak(Box::new(Gate::new()));
}

#[cfg(test)]
fn gate() -> &'static Gate {
    GATE.with(|gate| *gate)
}

/// 关闭闸门：之后的回调只写静音，直到 [`release_at`] 或 [`open`]
pub fn hold() {
    gate().started_ns.store(0, Ordering::Release);
    gate().underruns.store(0, Ordering::Release);
    gate().pending_shift_frames.store(0, Ordering::Release);
    gate().target_ns.store(HOLD, Ordering::Release);
}

/// 让第一个音乐样本在单调时钟（[`metrics::monotonic_ns`]）的 `target_ns` 时刻出声
pub fn release_at(target_ns: u64) {
    gate()
        .target_ns
        .store(target_ns.clamp(1, HOLD - 1), Ordering::Release);
}

/// 不再受房间调度约束，恢复普通播放
pub fn open() {
    gate().pending_shift_frames.store(0, Ordering::Release);
    gate().target_ns.store(OPEN, Ordering::Release);
}

pub fn is_holding() -> bool {
    gate().target_ns.load(Ordering::Acquire) == HOLD
}

pub fn is_engaged() -> bool {
    gate().target_ns.load(Ordering::Acquire) != OPEN
}

/// 输出设备最近一次回调报告的出声延迟
pub fn output_latency_ms() -> f64 {
    gate().output_latency_ns.load(Ordering::Acquire) as f64 / 1_000_000.0
}

/// ring 里已解码、尚未送到设备的时长；解码已到文件尾时 `finished` 为真
pub fn buffered_ahead() -> (u64, bool) {
    (
        gate().buffered_ms.load(Ordering::Acquire),
        gate().decode_finished.load(Ordering::Acquire),
    )
}

/// 最近一次输出回调的时刻，用来确认输出流确实在跑（预热完成）
pub fn last_callback_ns() -> u64 {
    gate().callback_ns.load(Ordering::Acquire)
}

/// 第一个音乐样本按计划出声的时刻；尚未起播时为 0
pub fn started_ns() -> u64 {
    gate().started_ns.load(Ordering::Acquire)
}

/// 稳定播放中调整补偿：正值提前（跳过样本），负值延后（插入静音）
pub fn shift_ms(delta_ms: i64) {
    let sample_rate = gate().sample_rate.load(Ordering::Acquire);
    let frames = delta_ms.saturating_mul(i64::from(sample_rate)) / 1_000;
    gate()
        .pending_shift_frames
        .fetch_sub(frames, Ordering::AcqRel);
}

/// 欠载后本机会从同一样本接着放，时钟就此落后于房间；只记按计划起播之后的
pub(super) fn record_underrun() {
    if gate().started_ns.load(Ordering::Acquire) != 0 {
        gate().underruns.fetch_add(1, Ordering::AcqRel);
    }
}

/// 取走累计的欠载次数，由房间会话决定是否重新对齐
pub fn take_underruns() -> u64 {
    gate().underruns.swap(0, Ordering::AcqRel)
}

pub(super) fn record_callback(latency_ns: Option<u64>) {
    gate()
        .callback_ns
        .store(metrics::monotonic_ns().max(1), Ordering::Release);
    if let Some(latency) = latency_ns {
        gate().output_latency_ns.store(latency, Ordering::Release);
    }
}

pub(super) fn record_buffer(buffered_frames: usize, sample_rate: u32, finished: bool) {
    let ms = (buffered_frames as u64).saturating_mul(1_000) / u64::from(sample_rate.max(1));
    gate()
        .sample_rate
        .store(sample_rate.max(1), Ordering::Release);
    gate().buffered_ms.store(ms, Ordering::Release);
    gate().decode_finished.store(finished, Ordering::Release);
}

/// 这次回调里音乐之前要写多少静音帧；返回 `frames` 表示整段都是静音
pub(super) fn silent_prefix_frames(now_ns: u64, frames: usize, sample_rate: u32) -> usize {
    let target = gate().target_ns.load(Ordering::Acquire);
    if target == OPEN {
        return 0;
    }
    if target == HOLD {
        return frames;
    }
    let heard_ns = now_ns.saturating_add(gate().output_latency_ns.load(Ordering::Acquire));
    let wait_frames = frames_for_ns(target.saturating_sub(heard_ns), sample_rate);
    if wait_frames >= frames as u64 {
        return frames;
    }
    // 闸门在本次回调内放行：记录首个音乐样本的实际出声时刻
    let _ = gate()
        .target_ns
        .compare_exchange(target, OPEN, Ordering::AcqRel, Ordering::Acquire);
    gate()
        .started_ns
        .store(heard_ns.max(target), Ordering::Release);
    wait_frames as usize
}

/// 取出本次回调要处理的帧偏移：插入的静音最多 `limit` 帧，其余留到下次；跳过的样本一次取完
pub(super) fn take_shift(limit: usize) -> i64 {
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let pending = gate().pending_shift_frames.load(Ordering::Acquire);
    let take = pending.min(limit);
    if take != 0 {
        gate()
            .pending_shift_frames
            .fetch_sub(take, Ordering::AcqRel);
    }
    take
}

/// ring 里暂时不够跳的样本留到下一次回调
pub(super) fn defer_skip(frames: usize) {
    let frames = i64::try_from(frames).unwrap_or(i64::MAX);
    gate()
        .pending_shift_frames
        .fetch_sub(frames, Ordering::AcqRel);
}

fn frames_for_ns(ns: u64, sample_rate: u32) -> u64 {
    ((ns as u128 * u128::from(sample_rate)) / 1_000_000_000) as u64
}

#[cfg(test)]
pub(super) fn reset_for_test() {
    open();
    gate().underruns.store(0, Ordering::Release);
    gate().output_latency_ns.store(0, Ordering::Release);
    gate().started_ns.store(0, Ordering::Release);
}

#[cfg(test)]
pub(super) fn set_latency_for_test(latency_ns: u64) {
    gate()
        .output_latency_ns
        .store(latency_ns, Ordering::Release);
}
