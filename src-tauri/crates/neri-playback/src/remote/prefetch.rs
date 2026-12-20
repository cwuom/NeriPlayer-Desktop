//! 预取窗口规划、并发 lane 调度与在途请求登记

use super::*;

pub(super) fn prefetch_window(total_len: u64, duration_hint_ms: u64) -> PrefetchWindow {
    let target_bytes = estimated_buffer_bytes(
        total_len,
        duration_hint_ms,
        REMOTE_PREFETCH_TARGET_MS,
        REMOTE_PREFETCH_FALLBACK_TARGET_BYTES,
        REMOTE_PREFETCH_MIN_TARGET_BYTES,
        REMOTE_PREFETCH_MAX_TARGET_BYTES,
    );
    let low_water_bytes = estimated_buffer_bytes(
        total_len,
        duration_hint_ms,
        REMOTE_PREFETCH_LOW_WATER_MS,
        REMOTE_PREFETCH_FALLBACK_LOW_WATER_BYTES,
        REMOTE_PREFETCH_MIN_LOW_WATER_BYTES,
        REMOTE_PREFETCH_MAX_LOW_WATER_BYTES,
    )
    .min((target_bytes / 2).max(1));

    PrefetchWindow {
        low_water_bytes,
        target_bytes,
    }
}

fn estimated_buffer_bytes(
    total_len: u64,
    duration_hint_ms: u64,
    buffer_duration_ms: u64,
    fallback_bytes: u64,
    min_bytes: u64,
    max_bytes: u64,
) -> u64 {
    if total_len == 0 {
        return 0;
    }
    if duration_hint_ms == 0 {
        return fallback_bytes.clamp(min_bytes, max_bytes).min(total_len);
    }

    let estimated = (u128::from(total_len) * u128::from(buffer_duration_ms))
        .div_ceil(u128::from(duration_hint_ms))
        .min(u128::from(u64::MAX)) as u64;
    estimated.clamp(min_bytes, max_bytes).min(total_len)
}

/// 读头前的连续缓冲降到低水位、窗口里还有没下完的部分时才需要补
pub(super) fn needs_prefetch(
    read_pos: u64,
    cached_end: u64,
    total_len: u64,
    window: PrefetchWindow,
) -> bool {
    let read_pos = read_pos.min(total_len);
    let cached_end = cached_end.clamp(read_pos, total_len);
    let target_end = read_pos.saturating_add(window.target_bytes).min(total_len);
    cached_end - read_pos <= window.low_water_bytes && cached_end < target_end
}

pub(super) fn replenish_prefetch_window(inner: &Arc<RemoteAudioInner>, read_pos: u64) {
    if inner.playback_cancelled() {
        return;
    }
    // 远端已 403/401：直链对新 range 永久拒绝，不再孵化任何预取
    if inner.remote_forbidden.load(Ordering::Acquire) {
        return;
    }
    let cached_end = contiguous_cached_end(inner, read_pos);
    if cached_end >= inner.total_len {
        try_mark_disk_cache_ready(inner);
        return;
    }
    if needs_prefetch(read_pos, cached_end, inner.total_len, inner.prefetch_window) {
        spawn_prefetch_lanes(inner);
    }
}

/// 把 lane 补到当前吞吐需要的条数。整批领齐再启动：边领边启动的话，前面的 lane 可能已经失败退出，
/// 名额清零后停止标记也跟着清掉，同一次读就会接着发起新的请求
fn spawn_prefetch_lanes(inner: &Arc<RemoteAudioInner>) {
    for (slot, block) in claim_prefetch_batch(inner) {
        crate::runtime::spawn(prefetch_lane(slot, block));
    }
}

/// 领到块才占名额：窗口里没有空档时不空起 lane
pub(super) fn claim_prefetch_batch(
    inner: &Arc<RemoteAudioInner>,
) -> Vec<(PrefetchLaneSlot, ClaimedBlock)> {
    let epoch = inner.prefetch_epoch.load(Ordering::Acquire);
    let lanes = prefetch_lane_count(inner.throughput_bps(), inner.bitrate_bps);
    std::iter::from_fn(|| {
        let slot = PrefetchLaneSlot::acquire(inner, epoch, lanes)?;
        Some((slot, claim_next_prefetch_block(inner)?))
    })
    .collect()
}

/// 在跑的预取 lane 计数
#[derive(Default)]
pub(super) struct PrefetchLanes {
    epoch: u64,
    active: usize,
    /// 有 lane 失败：其余 lane 做完手上的块就停，等全部退出后由下一次读重新发起，
    /// 远端不可用时不会每条 lane 各自反复重试
    halted: bool,
}

/// 一条 lane 的名额，退出时归还。seek 换代后旧 lane 不再占新一代的名额
pub(super) struct PrefetchLaneSlot {
    inner: Arc<RemoteAudioInner>,
    epoch: u64,
}

impl PrefetchLaneSlot {
    fn acquire(inner: &Arc<RemoteAudioInner>, epoch: u64, max: usize) -> Option<Self> {
        let mut lanes = inner.prefetch_lanes.lock().ok()?;
        if lanes.epoch > epoch {
            return None;
        }
        if lanes.epoch < epoch || lanes.active == 0 {
            *lanes = PrefetchLanes {
                epoch,
                ..PrefetchLanes::default()
            };
        }
        if lanes.halted || lanes.active >= max {
            return None;
        }
        lanes.active += 1;
        Some(Self {
            inner: Arc::clone(inner),
            epoch,
        })
    }

    pub(super) fn halt(&self) {
        if let Ok(mut lanes) = self.inner.prefetch_lanes.lock() {
            if lanes.epoch == self.epoch {
                lanes.halted = true;
            }
        }
    }

    fn cancelled(&self) -> bool {
        self.inner.playback_cancelled()
            || self.inner.remote_forbidden.load(Ordering::Acquire)
            || self.inner.prefetch_epoch.load(Ordering::Acquire) != self.epoch
            || self
                .inner
                .prefetch_lanes
                .lock()
                .is_ok_and(|lanes| lanes.epoch == self.epoch && lanes.halted)
    }
}

impl Drop for PrefetchLaneSlot {
    fn drop(&mut self) {
        if let Ok(mut lanes) = self.inner.prefetch_lanes.lock() {
            if lanes.epoch == self.epoch {
                lanes.active = lanes.active.saturating_sub(1);
            }
        }
    }
}

/// 已登记为在途、等着拉取的一块 [start, end]
pub(super) struct ClaimedBlock {
    pub(super) start: u64,
    pub(super) end: u64,
    pub(super) entry: Arc<InflightFetch>,
}

/// 预取块大小：按近期吞吐自适应，无样本时用 512KB 默认。
/// 快要读到的部分切小：并发的几块各自从头往后到，块越大，读头越要干等自己那块
fn prefetch_block_bytes(inner: &RemoteAudioInner, distance: u64) -> u64 {
    let fill_secs = if distance < inner.prefetch_window.low_water_bytes / 2 {
        REMOTE_URGENT_FILL_TARGET_SECS
    } else {
        REMOTE_BLOCK_FILL_TARGET_SECS
    };
    inner.capped_block_bytes(adaptive_block_bytes(
        inner.throughput_bps(),
        REMOTE_PREFETCH_BLOCK_BYTES,
        REMOTE_ADAPTIVE_MAX_BLOCK_BYTES,
        fill_secs,
    ))
}

/// 从读头往后找第一段既没缓存也没在途的空档并登记。窗口跟着读头走，
/// 中途断开留下的空档总是排在最前面，由下一个空出来的 lane 补上
pub(super) fn claim_next_prefetch_block(inner: &RemoteAudioInner) -> Option<ClaimedBlock> {
    // 全程持登记锁：请求结束时先入缓存再摘登记，这样不会把刚下完的块看成空档
    let mut in_flight = inner.in_flight.lock().ok()?;
    let read_pos = cache_center(inner, 0);
    let limit = read_pos
        .saturating_add(inner.prefetch_window.target_bytes)
        .min(inner.total_len);
    let (start, gap_end) = first_gap(
        occupied_ranges(inner, &in_flight),
        read_pos,
        inner.total_len,
    )?;
    if start >= limit {
        return None;
    }
    // 块可以越过窗口末尾：按末尾截断的话，读头每前进一点就会多出一个几 KB 的小请求
    let len = prefetch_block_bytes(inner, start - read_pos).min(gap_end - start);
    let end = start + len - 1;
    let entry = Arc::new(InflightFetch {
        end: AtomicU64::new(end),
        done: AtomicBool::new(false),
    });
    in_flight.insert(start, Arc::clone(&entry));
    Some(ClaimedBlock { start, end, entry })
}

/// 已缓存和在途的区间
fn occupied_ranges(
    inner: &RemoteAudioInner,
    in_flight: &HashMap<u64, Arc<InflightFetch>>,
) -> Vec<CachedRange> {
    let mut ranges = cached_ranges(inner);
    ranges.extend(in_flight.iter().map(|(start, entry)| CachedRange {
        start: *start,
        end: entry.end.load(Ordering::Acquire).saturating_add(1),
    }));
    ranges
}

/// [from, limit) 里第一段没被覆盖的区间
pub(super) fn first_gap(
    mut covered: Vec<CachedRange>,
    from: u64,
    limit: u64,
) -> Option<(u64, u64)> {
    covered.sort_by_key(|range| range.start);
    let mut start = from;
    for range in covered {
        if range.end <= start {
            continue;
        }
        if range.start > start {
            return (start < limit).then(|| (start, range.start.min(limit)));
        }
        start = range.end;
    }
    (start < limit).then_some((start, limit))
}

/// 需求读的块尾夹到下一段已缓存或在途的数据之前，不重复拉别人手上的部分
pub(super) fn clip_to_gap(inner: &RemoteAudioInner, start: u64, end: u64) -> u64 {
    let Ok(in_flight) = inner.in_flight.lock() else {
        return end;
    };
    match first_gap(
        occupied_ranges(inner, &in_flight),
        start,
        end.saturating_add(1),
    ) {
        Some((gap_start, gap_end)) if gap_start == start => gap_end - 1,
        _ => end,
    }
}

/// 单条预取 lane：拉一块（边收边入缓存）→ 摘登记 → 领下一块，直到窗口补满。
/// 返回装箱的 future：lane 会反过来补起新的 lane，类型不能互相嵌套
fn prefetch_lane(
    slot: PrefetchLaneSlot,
    first: ClaimedBlock,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move {
        let inner = Arc::clone(&slot.inner);
        let mut next = Some(first);
        while let Some(block) = next.take() {
            if slot.cancelled() {
                release_prefetch_start(&inner, block.start, &block.entry);
                return;
            }
            // seek 换代时立刻中止在途预取请求，不让旧位置继续吃带宽
            let result = {
                let fetch = fetch_range_block_async(&inner, block.start, block.end, None);
                tokio::pin!(fetch);
                tokio::select! {
                    result = &mut fetch => result,
                    () = wait_for_generation_change(&inner.prefetch_epoch, slot.epoch) => Err(
                        io::Error::new(io::ErrorKind::Interrupted, "prefetch epoch invalidated"),
                    ),
                }
            };
            release_prefetch_start(&inner, block.start, &block.entry);
            match result {
                // 中途断开时只收到前缀也算成功，剩下的空档由下面重新领
                Ok(data) if !data.is_empty() => {}
                Ok(_) => {
                    slot.halt();
                    return;
                }
                Err(err) => {
                    slot.halt();
                    if err.kind() != io::ErrorKind::Interrupted && !inner.playback_cancelled() {
                        log::warn!(
                            target: "remote-audio",
                            "prefetch stopped at {}: {}",
                            block.start, err
                        );
                    }
                    return;
                }
            }
            // 需求读优先：解码线程一个字节都没等到时暂缓开新请求，在途的照常跑完
            while inner.demand_fetches.load(Ordering::Acquire) > 0 && !slot.cancelled() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            if slot.cancelled() {
                return;
            }
            next = claim_next_prefetch_block(&inner);
            // 吞吐估计刚更新过：链路变慢时读的人可能正卡着，等不到它来补 lane
            if next.is_some() {
                spawn_prefetch_lanes(&inner);
            }
        }
        // 下到文件尾时触发磁盘缓存收尾检查（内部校验覆盖完整性，幂等）
        try_mark_disk_cache_ready(&inner);
    })
}

/// 登记 [start, end] 的在途请求；起点已被在途请求覆盖或已被连续缓存覆盖时
/// 返回 None（调用方应转入等待/命中缓存，而不是重复发起请求）
pub(super) fn claim_prefetch_start(
    inner: &RemoteAudioInner,
    start: u64,
    end: u64,
) -> Option<Arc<InflightFetch>> {
    if contiguous_cached_end(inner, start) > start {
        return None;
    }
    let Ok(mut in_flight) = inner.in_flight.lock() else {
        return None;
    };
    // 只按「起点被覆盖」判重：部分尾部重叠的少量浪费可接受，
    // 若按整段重叠判重，需求读会在等不到对应登记项时陷入空转
    if in_flight.iter().any(|(entry_start, entry)| {
        *entry_start <= start && start <= entry.end.load(Ordering::Acquire)
    }) {
        return None;
    }
    let entry = Arc::new(InflightFetch {
        end: AtomicU64::new(end),
        done: AtomicBool::new(false),
    });
    in_flight.insert(start, Arc::clone(&entry));
    Some(entry)
}

/// 发布在途请求结果：置 done 唤醒共享等待方，并摘除登记项。
/// 摘除前校验仍是同一个 Arc——代际作废会清空注册表，同一起点可能已被
/// 新请求重新占用，不能误删别人的登记
pub(super) fn release_prefetch_start(
    inner: &RemoteAudioInner,
    start: u64,
    entry: &Arc<InflightFetch>,
) {
    if let Ok(mut in_flight) = inner.in_flight.lock() {
        // 置 done 和摘登记必须在同一把锁里：读线程常常正停在这块的末尾，
        // 若先看到 done 而登记还在，它会反复认为「有人在拉」又等不到数据，最后报错
        entry.done.store(true, Ordering::Release);
        if in_flight
            .get(&start)
            .is_some_and(|current| Arc::ptr_eq(current, entry))
        {
            in_flight.remove(&start);
        }
    }
    inner.range_available.notify_all();
}

/// 唤醒等数据的读线程。它在登记锁里复查缓存再睡，这里先过一遍锁，通知就不会落在两步之间
pub(super) fn notify_range_available(inner: &RemoteAudioInner) {
    drop(inner.in_flight.lock());
    inner.range_available.notify_all();
}

/// seek 时作废旧预取：抬 epoch + 置 done 解除所有共享等待方 + 清空注册表，
/// 让需求读立刻能 claim（seek 到未缓存位置保持低延迟）
pub(super) fn invalidate_prefetch_epoch(inner: &RemoteAudioInner) {
    inner.prefetch_epoch.fetch_add(1, Ordering::AcqRel);
    if let Ok(mut in_flight) = inner.in_flight.lock() {
        for entry in in_flight.values() {
            entry.done.store(true, Ordering::Release);
        }
        in_flight.clear();
    }
    inner.range_available.notify_all();
}
