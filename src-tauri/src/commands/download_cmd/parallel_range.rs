//! googlevideo 签名直链的并发分块下载（对齐 Android AudioDownloadParallelRangeTransfer、RangeSliceScheduler）
//!
//! 单条连接的整文件 GET 会被限速，同一直链各条连接的速度又能差十几倍。签名直链里的 lmt 和 clen 钉住了
//! 媒体版本和长度，所以分块并发拉进内存、按顺序追加到工作文件并逐块刷盘，恢复点仍是连续的已刷盘前缀；
//! 拖后腿的分块用空闲名额再拉一次，先拉完的那份胜出

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::future::{AbortHandle, Abortable, BoxFuture};
use futures_util::stream::{FuturesUnordered, StreamExt};
use neri_common::error::AppError;
use neri_platform::api::youtube::playback::redirect::{self, RedirectRoute};
use parking_lot::Mutex;
use reqwest::header::{
    ACCEPT_ENCODING, CONTENT_LENGTH, CONTENT_RANGE, LAST_MODIFIED, RANGE, REFERER, USER_AGENT,
};
use reqwest::StatusCode;
use tokio::io::AsyncWriteExt;

use super::{recovery, STREAM_STALL_TIMEOUT};

#[derive(Clone, Copy, Debug)]
pub(super) struct Tuning {
    pub slice_bytes: u64,
    pub workers: usize,
    pub window_slices: usize,
    /// 一片至少拉了这么久才考虑对冲，免得刚建连、速率还没稳定就重开连接
    pub hedge_min_delay: Duration,
    pub tick: Duration,
}

/// 并发数取 Metrolist 的 4 路，块大小取 NewPipe 的 512KiB；每路最多预领两块，内存上限 4MiB。
/// 经代理时首包常要 2~4 秒，至少等一个半秒再判断慢不慢
pub(super) const TUNING: Tuning = Tuning {
    slice_bytes: 512 * 1024,
    workers: 4,
    window_slices: 8,
    hedge_min_delay: Duration::from_millis(1_500),
    tick: Duration::from_millis(250),
};

/// 416 时逐级减半的下限，与顺序分块一致
const SHRINK_MIN_BYTES: u64 = 128 * 1024;
const HEDGE_GAIN_FACTOR: u64 = 2;
const NOT_RECEIVED: u64 = u64::MAX;

/// 带 lmt 和 clen 的 googlevideo 媒体直链才能把多个 Range 响应拼成一个文件
pub(super) fn signed_googlevideo_total(raw: &str) -> Option<u64> {
    let url = url::Url::parse(raw).ok()?;
    if !redirect::is_googlevideo_direct_media(&url) {
        return None;
    }
    let positive = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .and_then(|(_, value)| value.parse::<u64>().ok())
            .filter(|value| *value > 0)
    };
    positive("lmt")?;
    positive("clen")
}

/// `bytes S-E/T` → (S, E, T)
pub(crate) fn parse_content_range(value: &str) -> Option<(u64, u64, u64)> {
    let (range, total) = value.trim().strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    let (start, end, total) = (
        start.parse::<u64>().ok()?,
        end.parse::<u64>().ok()?,
        total.parse::<u64>().ok()?,
    );
    (start <= end && end < total).then_some((start, end, total))
}

#[derive(Debug)]
pub(super) enum SliceError {
    Status(StatusCode),
    /// 分片响应和签名直链对不上，已写入的前缀也不可信
    Integrity(String),
    Network(reqwest::Error),
    Interrupted(String),
    Stalled,
    Io(std::io::Error),
}

impl SliceError {
    pub fn into_app_error(self) -> AppError {
        match self {
            Self::Status(status) => AppError::Api(format!("HTTP {status}")),
            Self::Integrity(message) => {
                AppError::Other(format!("{} {message}", recovery::RANGE_INTEGRITY))
            }
            Self::Network(error) => AppError::Network(error.without_url()),
            Self::Interrupted(message) => {
                AppError::Other(format!("{} {message}", recovery::RANGE_INTERRUPTED))
            }
            Self::Stalled => AppError::Other(format!(
                "Download stalled: range slice received no data for {}s",
                STREAM_STALL_TIMEOUT.as_secs()
            )),
            Self::Io(error) => AppError::Io(error),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Slice {
    pub start: u64,
    pub len: u64,
}

/// 每一片按下标现算，规划占用的内存不随 clen 增长
#[derive(Clone, Copy, Debug)]
pub(super) struct SlicePlan {
    first: u64,
    total: u64,
    slice_bytes: u64,
}

impl SlicePlan {
    pub fn new(first: u64, total: u64, slice_bytes: u64) -> Self {
        Self {
            first: first.min(total),
            total,
            slice_bytes: slice_bytes.max(1),
        }
    }

    pub fn count(&self) -> u64 {
        (self.total - self.first).div_ceil(self.slice_bytes)
    }

    pub fn get(&self, index: u64) -> Option<Slice> {
        let start = self
            .first
            .checked_add(index.checked_mul(self.slice_bytes)?)?;
        (start < self.total).then(|| Slice {
            start,
            len: self.slice_bytes.min(self.total - start),
        })
    }
}

/// 原连接预计还要多久超过新连接的两倍时才对冲。新连接要多久按已完成整片的耗时中位数估，一个字节都还没收到时
/// 按已等待时长判断；网络整体慢时参照也跟着变大，不会在慢网上白白多耗流量
pub(super) fn should_hedge_slice(
    slice_len: u64,
    elapsed_ms: u64,
    received: u64,
    receiving_ms: Option<u64>,
    typical_ms: u64,
    min_delay_ms: u64,
) -> bool {
    if elapsed_ms < min_delay_ms.max(typical_ms) {
        return false;
    }
    let budget_ms = typical_ms.saturating_mul(HEDGE_GAIN_FACTOR);
    match receiving_ms.filter(|ms| *ms > 0 && received > 0) {
        None => elapsed_ms >= budget_ms,
        Some(receiving_ms) => {
            let remaining = u128::from(slice_len.saturating_sub(received));
            remaining * u128::from(receiving_ms) / u128::from(received) > u128::from(budget_ms)
        }
    }
}

struct AttemptProgress {
    started: Instant,
    first_byte_ms: AtomicU64,
    received: AtomicU64,
}

/// 一个分片的一次请求；对冲后同一分片会有两次
pub(super) struct SliceAttempt {
    pub slice: Slice,
    pub hedge: bool,
    progress: Arc<AttemptProgress>,
    slice_received: Arc<AtomicU64>,
    total_received: Arc<AtomicU64>,
}

impl SliceAttempt {
    /// 同一分片两次请求的进度只按较多的那份往上报，对冲不会把进度算两遍
    pub fn on_bytes(&self, count: u64) {
        let elapsed = self.progress.started.elapsed().as_millis() as u64;
        let _ = self.progress.first_byte_ms.compare_exchange(
            NOT_RECEIVED,
            elapsed,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        let mine = self.progress.received.fetch_add(count, Ordering::AcqRel) + count;
        let previous = self.slice_received.fetch_max(mine, Ordering::AcqRel);
        if mine > previous {
            self.total_received
                .fetch_add(mine - previous, Ordering::AcqRel);
        }
    }
}

impl AttemptProgress {
    fn is_lagging(&self, slice_len: u64, typical_ms: u64, min_delay_ms: u64) -> bool {
        let elapsed_ms = self.started.elapsed().as_millis() as u64;
        let first_byte = self.first_byte_ms.load(Ordering::Acquire);
        should_hedge_slice(
            slice_len,
            elapsed_ms,
            self.received.load(Ordering::Acquire),
            (first_byte != NOT_RECEIVED).then(|| elapsed_ms.saturating_sub(first_byte)),
            typical_ms,
            min_delay_ms,
        )
    }
}

struct Task<T> {
    slice: Slice,
    received: Arc<AtomicU64>,
    running: usize,
    hedged: bool,
    first: Option<Arc<AttemptProgress>>,
    aborts: Vec<AbortHandle>,
    failures: Vec<SliceError>,
    result: Option<T>,
}

type Settled<T> = (u64, Option<Result<T, SliceError>>, u64);

/// 最多 workers 个请求同时在途，结果按原顺序交出。空出来的连接领下一片，但已领未交出的分片最多
/// window_slices 个；有空闲名额且某片明显拖后腿就对同一区间再发一次，先拉完的胜出、另一份取消。
/// 同一分片的请求全部失败才算失败
pub(super) struct SliceScheduler<'a, T, F> {
    plan: SlicePlan,
    tuning: Tuning,
    hedging: bool,
    fetch: F,
    received: Arc<AtomicU64>,
    window: VecDeque<Task<T>>,
    base: u64,
    next: u64,
    full_slice_len: u64,
    finished_ms: Vec<u64>,
    // 落败后还没退出的请求仍占着连接，也算在并发数里
    attempts: FuturesUnordered<BoxFuture<'a, Settled<T>>>,
}

impl<'a, T, F> SliceScheduler<'a, T, F>
where
    T: Send + 'a,
    F: Fn(SliceAttempt) -> BoxFuture<'a, Result<T, SliceError>>,
{
    pub fn new(plan: SlicePlan, tuning: Tuning, hedging: bool, fetch: F) -> Self {
        Self {
            plan,
            tuning,
            hedging,
            fetch,
            received: Arc::new(AtomicU64::new(0)),
            window: VecDeque::new(),
            base: 0,
            next: 0,
            full_slice_len: plan.get(0).map_or(0, |slice| slice.len),
            finished_ms: Vec::new(),
            attempts: FuturesUnordered::new(),
        }
    }

    /// 各分片已收到的字节数之和
    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Acquire)
    }

    /// 等到队首分片拉完交出；等待期间每轮把已接收的总字节数报给 `on_progress`
    pub async fn next_in_order(
        &mut self,
        on_progress: &mut impl FnMut(u64),
    ) -> Result<Option<(Slice, T)>, SliceError> {
        loop {
            if self
                .window
                .front()
                .is_some_and(|task| task.result.is_some())
            {
                let task = self.window.pop_front().expect("front task exists");
                self.base += 1;
                return Ok(task.result.map(|value| (task.slice, value)));
            }
            if self.window.is_empty() && self.next >= self.plan.count() {
                return Ok(None);
            }
            self.schedule();
            let settled = tokio::select! {
                settled = self.attempts.next(), if !self.attempts.is_empty() => settled,
                () = tokio::time::sleep(self.tuning.tick) => None,
            };
            if let Some(settled) = settled {
                self.settle(settled)?;
            }
            on_progress(self.received());
        }
    }

    fn schedule(&mut self) {
        while self.attempts.len() < self.tuning.workers {
            if let Some(index) = self.lagging_task() {
                self.launch(index, true);
            } else if self.next < self.plan.count() && self.window.len() < self.tuning.window_slices
            {
                let Some(slice) = self.plan.get(self.next) else {
                    return;
                };
                self.window.push_back(Task {
                    slice,
                    received: Arc::new(AtomicU64::new(0)),
                    running: 0,
                    hedged: false,
                    first: None,
                    aborts: Vec::new(),
                    failures: Vec::new(),
                    result: None,
                });
                self.next += 1;
                self.launch(self.window.len() - 1, false);
            } else {
                return;
            }
        }
    }

    fn lagging_task(&self) -> Option<usize> {
        if !self.hedging || self.finished_ms.is_empty() {
            return None;
        }
        let mut finished = self.finished_ms.clone();
        finished.sort_unstable();
        let typical_ms = finished[finished.len() / 2];
        let min_delay_ms = self.tuning.hedge_min_delay.as_millis() as u64;
        self.window.iter().position(|task| {
            task.result.is_none()
                && !task.hedged
                && task.running == 1
                && task.first.as_ref().is_some_and(|progress| {
                    progress.is_lagging(task.slice.len, typical_ms, min_delay_ms)
                })
        })
    }

    fn launch(&mut self, position: usize, hedge: bool) {
        let index = self.base + position as u64;
        let task = &mut self.window[position];
        task.hedged |= hedge;
        task.running += 1;
        let progress = Arc::new(AttemptProgress {
            started: Instant::now(),
            first_byte_ms: AtomicU64::new(NOT_RECEIVED),
            received: AtomicU64::new(0),
        });
        if !hedge {
            task.first = Some(Arc::clone(&progress));
        }
        let fetch = (self.fetch)(SliceAttempt {
            slice: task.slice,
            hedge,
            progress,
            slice_received: Arc::clone(&task.received),
            total_received: Arc::clone(&self.received),
        });
        let (abort, registration) = AbortHandle::new_pair();
        task.aborts.push(abort);
        let started = Instant::now();
        self.attempts.push(Box::pin(async move {
            let outcome = Abortable::new(fetch, registration).await.ok();
            (index, outcome, started.elapsed().as_millis() as u64)
        }));
    }

    fn settle(&mut self, (index, outcome, elapsed_ms): Settled<T>) -> Result<(), SliceError> {
        // 已交出的分片里落败请求的结果一律不看
        let Some(task) = index
            .checked_sub(self.base)
            .and_then(|position| self.window.get_mut(position as usize))
        else {
            return Ok(());
        };
        task.running = task.running.saturating_sub(1);
        match outcome {
            None => {}
            Some(_) if task.result.is_some() => {}
            Some(Ok(value)) => {
                // 末尾短片几乎全是首包耗时，拿它当参照会把正常的整片误判成拖后腿
                if task.slice.len == self.full_slice_len {
                    self.finished_ms.push(elapsed_ms);
                }
                task.result = Some(value);
                task.aborts.drain(..).for_each(|abort| abort.abort());
            }
            Some(Err(error)) => task.failures.push(error),
        }
        if task.result.is_none() && task.running == 0 && !task.failures.is_empty() {
            // 先失败的那次多半带着状态码（403/416），后失败的常是拖到超时的慢连接；报前者调用方才会刷新直链
            return Err(task.failures.remove(0));
        }
        Ok(())
    }
}

/// 一次并发下载；传输结束后调用方从这里读已刷盘的长度和认下的 Last-Modified
pub(super) struct ParallelJob<'a> {
    pub client: &'a reqwest::Client,
    pub url: &'a str,
    pub referer: &'a str,
    pub user_agent: &'a str,
    pub total: u64,
    pub tuning: Tuning,
    pub durable: AtomicU64,
    /// Last-Modified 由 lmt 生成，前后不一致说明边缘节点给的不是同一份文件
    pub last_modified: Mutex<Option<String>>,
}

impl ParallelJob<'_> {
    /// 从 `resumed` 处开始把剩余分片按序追加到 `file`；`on_progress` 收到的是已接收的总字节数
    pub async fn transfer(
        &self,
        resumed: u64,
        file: &mut tokio::fs::File,
        mut on_progress: impl FnMut(u64),
    ) -> Result<(), SliceError> {
        self.durable.store(resumed, Ordering::Release);
        let plan = SlicePlan::new(resumed, self.total, self.tuning.slice_bytes);
        let mut scheduler = SliceScheduler::new(plan, self.tuning, true, |attempt| {
            Box::pin(self.fetch_slice(attempt))
        });
        let mut report = |received: u64| on_progress(resumed + received);
        while let Some((slice, body)) = scheduler.next_in_order(&mut report).await? {
            file.write_all(&body).await.map_err(SliceError::Io)?;
            file.flush().await.map_err(SliceError::Io)?;
            file.sync_data().await.map_err(SliceError::Io)?;
            self.durable
                .store(slice.start + slice.len, Ordering::Release);
        }
        report(scheduler.received());
        Ok(())
    }

    async fn fetch_slice(&self, attempt: SliceAttempt) -> Result<Vec<u8>, SliceError> {
        let slice = attempt.slice;
        let mut body = Vec::with_capacity(slice.len as usize);
        while (body.len() as u64) < slice.len {
            let start = slice.start + body.len() as u64;
            let mut len = slice.len - body.len() as u64;
            loop {
                match self.fetch_piece(&attempt, start, len, &mut body).await {
                    Err(SliceError::Status(StatusCode::RANGE_NOT_SATISFIABLE))
                        if len > SHRINK_MIN_BYTES =>
                    {
                        len = (len / 2).max(SHRINK_MIN_BYTES);
                    }
                    result => {
                        result?;
                        break;
                    }
                }
            }
        }
        Ok(body)
    }

    /// 节点可以只给请求区间的开头一段（206 合法），剩下的由调用方从实际结束处接着请求
    async fn fetch_piece(
        &self,
        attempt: &SliceAttempt,
        start: u64,
        len: u64,
        body: &mut Vec<u8>,
    ) -> Result<(), SliceError> {
        // 慢连接所在节点上的对冲连接一样慢，让调度节点重新分配才有机会换到快的节点
        let route = if attempt.hedge {
            RedirectRoute::Fresh
        } else {
            RedirectRoute::Reuse
        };
        let range = format!("bytes={start}-{}", start + len - 1);
        let mut response = redirect::shared()
            .send(self.url, route, |url| {
                self.client
                    .get(url)
                    .header(REFERER, self.referer)
                    .header(USER_AGENT, self.user_agent)
                    .header(RANGE, range.as_str())
                    .header(ACCEPT_ENCODING, "identity")
            })
            .await
            .map_err(SliceError::Network)?;
        if response.status() != StatusCode::PARTIAL_CONTENT {
            return Err(SliceError::Status(response.status()));
        }
        let served = self.validate_piece(&response, start, len)?;
        let target = body.len() as u64 + served;
        loop {
            let chunk = tokio::time::timeout(STREAM_STALL_TIMEOUT, response.chunk())
                .await
                .map_err(|_| SliceError::Stalled)?
                .map_err(SliceError::Network)?;
            let Some(chunk) = chunk else { break };
            // 不报长度、内容又比请求长时只有读的一方自己设上限
            if body.len() as u64 + chunk.len() as u64 > target {
                return Err(SliceError::Integrity(format!(
                    "slice response overruns its range: start={start}, length={served}"
                )));
            }
            body.extend_from_slice(&chunk);
            attempt.on_bytes(chunk.len() as u64);
        }
        if body.len() as u64 != target {
            return Err(SliceError::Interrupted(format!(
                "slice response ended early: start={start}, length={served}"
            )));
        }
        Ok(())
    }

    fn validate_piece(
        &self,
        response: &reqwest::Response,
        start: u64,
        len: u64,
    ) -> Result<u64, SliceError> {
        let header = |name| {
            response
                .headers()
                .get(name)
                .and_then(|value: &reqwest::header::HeaderValue| value.to_str().ok())
                .map(str::trim)
                .filter(|value| !value.is_empty())
        };
        let (served_start, served_end, total) = header(CONTENT_RANGE)
            .and_then(parse_content_range)
            .ok_or_else(|| SliceError::Integrity("missing or invalid Content-Range".into()))?;
        let served = served_end - served_start + 1;
        let declared = header(CONTENT_LENGTH).and_then(|value| value.parse::<u64>().ok());
        if served_start != start
            || total != self.total
            || served > len
            || declared.is_some_and(|declared| declared != served)
        {
            return Err(SliceError::Integrity(format!(
                "slice range {served_start}-{served_end}/{total} does not match {start}+{len}/{}",
                self.total
            )));
        }
        if let Some(actual) = header(LAST_MODIFIED) {
            let mut accepted = self.last_modified.lock();
            match accepted.as_deref() {
                None => *accepted = Some(actual.to_owned()),
                Some(expected) if expected != actual => {
                    return Err(SliceError::Integrity(
                        "slice Last-Modified does not match".into(),
                    ))
                }
                Some(_) => {}
            }
        }
        Ok(served)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    fn plan(first: u64, total: u64, slice_bytes: u64) -> Vec<Slice> {
        let plan = SlicePlan::new(first, total, slice_bytes);
        (0..plan.count())
            .filter_map(|index| plan.get(index))
            .collect()
    }

    fn tuning(workers: usize, window_slices: usize) -> Tuning {
        Tuning {
            slice_bytes: 1,
            workers,
            window_slices,
            hedge_min_delay: Duration::from_millis(10),
            tick: Duration::from_millis(5),
        }
    }

    async fn drain<T: Send + 'static>(
        plan: SlicePlan,
        tuning: Tuning,
        hedging: bool,
        fetch: impl Fn(SliceAttempt) -> BoxFuture<'static, Result<T, SliceError>>,
    ) -> Result<Vec<T>, SliceError> {
        let mut scheduler = SliceScheduler::new(plan, tuning, hedging, fetch);
        let mut consumed = Vec::new();
        while let Some((_, value)) = scheduler.next_in_order(&mut |_| {}).await? {
            consumed.push(value);
        }
        Ok(consumed)
    }

    #[test]
    fn slice_plan_covers_the_remaining_bytes_with_a_short_tail() {
        assert_eq!(
            plan(1_000, 2_500, 1_024),
            [
                Slice {
                    start: 1_000,
                    len: 1_024
                },
                Slice {
                    start: 2_024,
                    len: 476
                }
            ]
        );
        assert!(plan(2_500, 2_500, 1_024).is_empty());
        let total = 9 * 1024 * 1024 * 1024 * 1024 + 7;
        let absurd = SlicePlan::new(0, total, 512 * 1024);
        assert_eq!(absurd.count(), 18_874_369);
        assert_eq!(
            absurd.get(absurd.count() - 1),
            Some(Slice {
                start: total - 7,
                len: 7
            })
        );
        assert_eq!(absurd.get(absurd.count()), None);
    }

    #[test]
    fn hedging_waits_for_a_clearly_slower_connection_measured_against_finished_slices() {
        let len = 1_048_576;
        // 手机实测：其余分片约 6 秒拉完，最慢那条 23KB/s，要 47 秒
        assert!(should_hedge_slice(
            len,
            6_000,
            92_000,
            Some(4_000),
            6_000,
            1_500
        ));
        // 速度正常、只是首包慢的分片不重拉
        assert!(!should_hedge_slice(
            len,
            6_000,
            900_000,
            Some(3_000),
            6_000,
            1_500
        ));
        // 还没到典型耗时，或不到最短等待
        assert!(!should_hedge_slice(
            len,
            5_000,
            10_000,
            Some(3_000),
            6_000,
            1_500
        ));
        assert!(!should_hedge_slice(len, 1_000, 1_000, Some(900), 10, 1_500));
        // 一个字节都没收到时按已等待时长判断
        assert!(!should_hedge_slice(len, 8_000, 0, None, 6_000, 1_500));
        assert!(should_hedge_slice(len, 12_000, 0, None, 6_000, 1_500));
    }

    #[test]
    fn signed_googlevideo_total_needs_lmt_and_clen_on_a_googlevideo_media_url() {
        assert_eq!(
            signed_googlevideo_total(
                "https://rr1.googlevideo.com/videoplayback?id=track&itag=140&lmt=17&clen=4500&sig=a"
            ),
            Some(4_500)
        );
        for url in [
            "https://rr1.googlevideo.com/videoplayback?id=track&itag=140&clen=4500&sig=a",
            "https://rr1.googlevideo.com/videoplayback?id=track&itag=140&lmt=17&sig=a",
            "https://rr1.googlevideo.com/videoplayback?id=track&itag=140&lmt=0&clen=4500",
            "https://cdn.example/videoplayback?id=track&itag=140&lmt=17&clen=4500",
            "https://manifest.googlevideo.com/api/manifest/hls_playlist/lmt/17/clen/4500",
        ] {
            assert_eq!(signed_googlevideo_total(url), None, "{url}");
        }
    }

    #[tokio::test]
    async fn ordered_slice_window_bounds_in_flight_fetches_and_hands_results_over_in_order() {
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_in_flight = Arc::new(AtomicUsize::new(0));
        let consumed = drain(SlicePlan::new(0, 10, 1), tuning(3, 3), false, |attempt| {
            let (in_flight, max_in_flight) = (Arc::clone(&in_flight), Arc::clone(&max_in_flight));
            Box::pin(async move {
                max_in_flight.fetch_max(
                    in_flight.fetch_add(1, Ordering::SeqCst) + 1,
                    Ordering::SeqCst,
                );
                // 越靠后的分片越早完成，交付顺序仍要按偏移
                tokio::time::sleep(Duration::from_millis((10 - attempt.slice.start) * 5)).await;
                in_flight.fetch_sub(1, Ordering::SeqCst);
                Ok(attempt.slice.start)
            })
        })
        .await
        .unwrap();
        assert_eq!(consumed, (0..10).collect::<Vec<_>>());
        assert!((2..=3).contains(&max_in_flight.load(Ordering::SeqCst)));
    }

    #[tokio::test]
    async fn free_connections_keep_claiming_slices_past_a_slow_head_up_to_the_window() {
        let head_done = Arc::new(AtomicBool::new(false));
        let claimed = Arc::new(Mutex::new(Vec::new()));
        drain(SlicePlan::new(0, 6, 1), tuning(2, 4), false, |attempt| {
            let (head_done, claimed) = (Arc::clone(&head_done), Arc::clone(&claimed));
            Box::pin(async move {
                if attempt.slice.start == 0 {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    head_done.store(true, Ordering::SeqCst);
                } else if !head_done.load(Ordering::SeqCst) {
                    claimed.lock().push(attempt.slice.start);
                }
                Ok(attempt.slice.start)
            })
        })
        .await
        .unwrap();
        // 队首没交付前最多领到窗口末尾，不会无限预读
        let mut claimed = claimed.lock().clone();
        claimed.sort_unstable();
        assert_eq!(claimed, [1, 2, 3]);
    }

    #[tokio::test]
    async fn a_failed_copy_is_ignored_while_the_other_copy_of_the_same_slice_is_still_running() {
        let hedge_started = Arc::new(tokio::sync::Semaphore::new(0));
        let consumed = drain(SlicePlan::new(0, 3, 1), tuning(2, 2), true, |attempt| {
            let hedge_started = Arc::clone(&hedge_started);
            Box::pin(async move {
                match (attempt.slice.start, attempt.hedge) {
                    (0, true) => {
                        hedge_started.add_permits(1);
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        Ok("hedge".to_string())
                    }
                    (0, false) => {
                        let _ = hedge_started.acquire().await;
                        Err(SliceError::Interrupted("connection reset".into()))
                    }
                    (start, _) => Ok(format!("fast-{start}")),
                }
            })
        })
        .await
        .unwrap();
        assert_eq!(consumed, ["hedge", "fast-1", "fast-2"]);
    }

    #[tokio::test]
    async fn when_every_copy_of_a_slice_fails_the_earliest_failure_is_reported() {
        let hedge_started = Arc::new(tokio::sync::Semaphore::new(0));
        let failure = drain(SlicePlan::new(0, 2, 1), tuning(2, 2), true, |attempt| {
            let hedge_started = Arc::clone(&hedge_started);
            Box::pin(async move {
                match (attempt.slice.start, attempt.hedge) {
                    (0, true) => {
                        hedge_started.add_permits(1);
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        Err(SliceError::Status(StatusCode::NOT_FOUND))
                    }
                    (0, false) => {
                        let _ = hedge_started.acquire().await;
                        Err(SliceError::Status(StatusCode::FORBIDDEN))
                    }
                    _ => Ok(1),
                }
            })
        })
        .await
        .unwrap_err();
        // 403 才会让调用方刷新直链，不能被后到的 404 盖掉
        assert!(matches!(failure, SliceError::Status(StatusCode::FORBIDDEN)));
    }

    #[tokio::test]
    async fn a_short_tail_slice_alone_is_not_a_baseline_for_hedging() {
        let hedges = Arc::new(AtomicUsize::new(0));
        let plan = SlicePlan::new(0, 1_040, 1_024);
        drain(plan, tuning(2, 2), true, |attempt| {
            let hedges = Arc::clone(&hedges);
            Box::pin(async move {
                if attempt.hedge {
                    hedges.fetch_add(1, Ordering::SeqCst);
                }
                // 末尾短片几乎立刻拉完，整片按正常速度要 200ms
                if attempt.slice.start == 0 {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                Ok(attempt.slice.start)
            })
        })
        .await
        .unwrap();
        assert_eq!(hedges.load(Ordering::SeqCst), 0);
    }

    const LAST_MODIFIED_VALUE: &str = "Mon, 01 Jan 2024 00:00:00 GMT";

    /// 按 Range 切 body 的假 googlevideo：和真实服务一样不带 ETag，只带由 lmt 生成的 Last-Modified
    #[derive(Clone)]
    struct RangeServer {
        body: Arc<Vec<u8>>,
        status_for: fn(u64) -> u16,
        total_for: fn(u64, u64) -> u64,
        last_modified_for: fn(u64) -> Option<&'static str>,
        max_range_len: Option<u64>,
        max_served_len: Option<u64>,
        trickle_first_at: Option<u64>,
        overlong_at: Option<u64>,
        respond_delay: Duration,
        ranges: Arc<Mutex<Vec<(u64, u64)>>>,
        delivered: Arc<AtomicUsize>,
        in_flight: Arc<AtomicUsize>,
        max_in_flight: Arc<AtomicUsize>,
    }

    impl RangeServer {
        fn new(body: Vec<u8>) -> Self {
            Self {
                body: Arc::new(body),
                status_for: |_| 206,
                total_for: |_, total| total,
                last_modified_for: |_| Some(LAST_MODIFIED_VALUE),
                max_range_len: None,
                max_served_len: None,
                trickle_first_at: None,
                overlong_at: None,
                respond_delay: Duration::ZERO,
                ranges: Arc::default(),
                delivered: Arc::default(),
                in_flight: Arc::default(),
                max_in_flight: Arc::default(),
            }
        }

        fn start(&self) -> String {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/videoplayback", listener.local_addr().unwrap());
            let server = self.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { break };
                    let server = server.clone();
                    std::thread::spawn(move || server.handle(stream));
                }
            });
            url
        }

        fn starts(&self) -> Vec<u64> {
            let mut starts = self
                .ranges
                .lock()
                .iter()
                .map(|range| range.0)
                .collect::<Vec<_>>();
            starts.sort_unstable();
            starts
        }

        fn handle(&self, mut stream: std::net::TcpStream) {
            let mut request = Vec::new();
            let mut chunk = [0u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => return,
                    Ok(read) => request.extend_from_slice(&chunk[..read]),
                }
            }
            let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
            let Some((start, end)) = text
                .lines()
                .find_map(|line| line.strip_prefix("range: bytes="))
                .and_then(|range| range.trim().split_once('-'))
                .map(|(start, end)| (start.parse::<u64>().unwrap(), end.parse::<u64>().unwrap()))
            else {
                return;
            };
            let attempt = {
                let mut ranges = self.ranges.lock();
                ranges.push((start, end));
                ranges.iter().filter(|range| range.0 == start).count()
            };
            let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_in_flight.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(self.respond_delay);
            // 先减再回应：客户端一收到响应就会发下一个请求，回应之后才减会把它算成多出来的并发
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            self.respond(&mut stream, start, end, attempt);
        }

        fn respond(&self, stream: &mut std::net::TcpStream, start: u64, end: u64, attempt: usize) {
            let total = self.body.len() as u64;
            let too_long = self.max_range_len.is_some_and(|max| end - start + 1 > max);
            let status = if too_long {
                416
            } else {
                (self.status_for)(start)
            };
            if status != 206 {
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                return;
            }
            let end = end
                .min(total - 1)
                .min(start + self.max_served_len.unwrap_or(u64::MAX / 2) - 1);
            let payload = &self.body[start as usize..=end as usize];
            let last_modified = (self.last_modified_for)(start)
                .map(|value| format!("Last-Modified: {value}\r\n"))
                .unwrap_or_default();
            let range = format!(
                "Content-Range: bytes {start}-{end}/{}\r\n",
                (self.total_for)(start, total)
            );
            if self.overlong_at == Some(start) {
                // 不报长度、内容又比请求长：只有读的一方自己设上限
                let _ = write!(stream, "HTTP/1.1 206 Partial Content\r\n{range}{last_modified}Connection: close\r\n\r\n");
                let filler = vec![0u8; 64 * 1024];
                for piece in std::iter::once(payload).chain(std::iter::repeat_n(&filler[..], 256)) {
                    if stream.write_all(piece).is_err() {
                        return;
                    }
                    self.delivered.fetch_add(piece.len(), Ordering::SeqCst);
                }
                return;
            }
            let _ = write!(
                stream,
                "HTTP/1.1 206 Partial Content\r\n{range}{last_modified}Content-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            );
            if self.trickle_first_at == Some(start) && attempt == 1 {
                // 被限速的那条连接：每 100ms 只给 16 字节
                for piece in payload.chunks(16) {
                    std::thread::sleep(Duration::from_millis(100));
                    if stream.write_all(piece).is_err() {
                        return;
                    }
                    self.delivered.fetch_add(piece.len(), Ordering::SeqCst);
                }
                return;
            }
            let _ = stream.write_all(payload);
        }
    }

    fn body(len: usize) -> Vec<u8> {
        (0..len).map(|index| (index % 251) as u8).collect()
    }

    fn job<'a>(
        client: &'a reqwest::Client,
        url: &'a str,
        total: u64,
        tuning: Tuning,
    ) -> ParallelJob<'a> {
        ParallelJob {
            client,
            url,
            referer: "https://music.youtube.com",
            user_agent: "fixture",
            total,
            tuning,
            durable: AtomicU64::new(0),
            last_modified: Mutex::new(None),
        }
    }

    const HTTP_TUNING: Tuning = Tuning {
        slice_bytes: 1_024,
        workers: 4,
        window_slices: 8,
        hedge_min_delay: Duration::from_millis(100),
        tick: Duration::from_millis(10),
    };

    /// 机器忙的时候正常的连接也会显得慢，不测重取的用例不能让它插进来
    const NO_HEDGE: Tuning = Tuning {
        hedge_min_delay: Duration::from_secs(600),
        ..HTTP_TUNING
    };

    async fn download(
        server: &RangeServer,
        resumed: &[u8],
        tuning: Tuning,
    ) -> (
        Result<(), SliceError>,
        Vec<u8>,
        ParallelJob<'static>,
        Vec<u64>,
    ) {
        let client: &'static reqwest::Client = Box::leak(Box::new(
            reqwest::Client::builder().no_proxy().build().unwrap(),
        ));
        let url: &'static str = Box::leak(server.start().into_boxed_str());
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("song.m4a.part");
        std::fs::write(&path, resumed).unwrap();
        let mut file = tokio::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .await
            .unwrap();
        let job = job(client, url, server.body.len() as u64, tuning);
        let mut progress = Vec::new();
        let result = job
            .transfer(resumed.len() as u64, &mut file, |received| {
                progress.push(received)
            })
            .await;
        drop(file);
        (result, std::fs::read(&path).unwrap(), job, progress)
    }

    #[tokio::test]
    async fn signed_ranges_are_fetched_concurrently_and_written_in_order() {
        let mut server = RangeServer::new(body(4_500));
        server.respond_delay = Duration::from_millis(200);
        let (result, written, job, progress) = download(&server, &[], NO_HEDGE).await;
        result.unwrap();
        assert!(written == *server.body);
        assert_eq!(server.starts(), [0, 1_024, 2_048, 3_072, 4_096]);
        assert_eq!(
            server.max_in_flight.load(Ordering::SeqCst),
            4,
            "首批分块应同时在途"
        );
        assert_eq!(job.durable.load(Ordering::SeqCst), 4_500);
        assert!(progress.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(progress.last(), Some(&4_500));
        assert_eq!(
            job.last_modified.lock().as_deref(),
            Some(LAST_MODIFIED_VALUE)
        );
    }

    #[tokio::test]
    async fn signed_download_resumes_after_the_durable_prefix() {
        let server = RangeServer::new(body(4_500));
        let (result, written, _, _) = download(&server, &server.body[..2_048], HTTP_TUNING).await;
        result.unwrap();
        assert!(written == *server.body);
        assert_eq!(server.starts(), [2_048, 3_072, 4_096]);
    }

    #[tokio::test]
    async fn slices_from_another_length_or_media_version_restart_the_transfer() {
        let mut server = RangeServer::new(body(4_500));
        server.total_for = |start, total| if start == 2_048 { total + 1 } else { total };
        let (result, _, _, _) = download(&server, &[], HTTP_TUNING).await;
        let error = result.unwrap_err().into_app_error();
        assert_eq!(recovery::retry(&error), recovery::Retry::Refresh);
        assert!(!super::super::resume::keeps_prefix_after(&error));

        let mut server = RangeServer::new(body(4_500));
        server.last_modified_for = |start| {
            (start != 3_072)
                .then_some(LAST_MODIFIED_VALUE)
                .or(Some("Tue, 02 Jan 2024 00:00:00 GMT"))
        };
        let (result, _, _, _) = download(&server, &[], HTTP_TUNING).await;
        assert!(matches!(result, Err(SliceError::Integrity(_))));
    }

    #[tokio::test]
    async fn forbidden_slice_surfaces_its_status_and_keeps_the_durable_prefix() {
        let mut server = RangeServer::new(body(4_500));
        server.status_for = |start| if start == 2_048 { 403 } else { 206 };
        server.respond_delay = Duration::from_millis(20);
        let tuning = Tuning {
            workers: 1,
            ..HTTP_TUNING
        };
        let (result, written, job, _) = download(&server, &[], tuning).await;
        let error = result.unwrap_err().into_app_error();
        assert_eq!(recovery::retry(&error), recovery::Retry::Playable);
        assert!(super::super::resume::keeps_prefix_after(&error));
        assert_eq!(job.durable.load(Ordering::SeqCst), 2_048);
        assert!(written[..] == server.body[..2_048]);
    }

    #[tokio::test]
    async fn unsatisfiable_slices_are_refetched_in_smaller_ranges_then_surfaced() {
        let mut server = RangeServer::new(body(300_000));
        server.max_range_len = Some(131_072);
        let tuning = Tuning {
            slice_bytes: 262_144,
            ..HTTP_TUNING
        };
        let (result, written, _, _) = download(&server, &[], tuning).await;
        result.unwrap();
        assert!(written == *server.body);
        let mut ranges = server.ranges.lock().clone();
        ranges.sort_by_key(|range| (range.0, std::cmp::Reverse(range.1)));
        assert_eq!(
            ranges,
            [
                (0, 262_143),
                (0, 131_071),
                (131_072, 262_143),
                (262_144, 299_999)
            ]
        );

        let mut server = RangeServer::new(body(4_500));
        server.status_for = |_| 416;
        let (result, _, _, _) = download(&server, &[], HTTP_TUNING).await;
        let error = result.unwrap_err().into_app_error();
        assert_eq!(recovery::retry(&error), recovery::Retry::Refresh);
        assert!(!super::super::resume::keeps_prefix_after(&error));
    }

    #[tokio::test]
    async fn a_node_that_serves_only_the_head_of_a_range_is_asked_again_for_the_rest() {
        let mut server = RangeServer::new(body(4_500));
        server.max_served_len = Some(300);
        let (result, written, _, _) = download(&server, &[], HTTP_TUNING).await;
        result.unwrap();
        assert!(written == *server.body);
        let mut first_slice = server
            .ranges
            .lock()
            .iter()
            .filter(|range| range.1 == 1_023)
            .copied()
            .collect::<Vec<_>>();
        first_slice.sort_unstable();
        assert_eq!(
            first_slice,
            [(0, 1_023), (300, 1_023), (600, 1_023), (900, 1_023)]
        );
    }

    #[tokio::test]
    async fn an_overlong_slice_without_a_length_is_cut_off() {
        let mut server = RangeServer::new(body(4_500));
        server.overlong_at = Some(1_024);
        let (result, _, _, _) = download(&server, &[], HTTP_TUNING).await;
        assert!(matches!(result, Err(SliceError::Integrity(_))));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(server.delivered.load(Ordering::SeqCst) < 16 * 1024 * 1024);
    }

    #[tokio::test]
    async fn a_lagging_slice_is_fetched_again_and_the_faster_copy_wins() {
        let mut server = RangeServer::new(body(4_500));
        server.trickle_first_at = Some(0);
        let started = Instant::now();
        // 等得久一点，别的连接只是被机器拖慢时不会也重取一份
        let tuning = Tuning {
            hedge_min_delay: Duration::from_millis(500),
            ..HTTP_TUNING
        };
        let (result, written, _, progress) = download(&server, &[], tuning).await;
        result.unwrap();
        assert!(written == *server.body);
        assert_eq!(server.starts(), [0, 0, 1_024, 2_048, 3_072, 4_096]);
        // 慢连接按每 100ms 16 字节要 6.4 秒才拉得完
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert!(server.delivered.load(Ordering::SeqCst) < 1_024);
        assert!(
            progress.iter().all(|received| *received <= 4_500),
            "两份副本的进度不能叠加"
        );
    }
}
