//! HTTP Range 分块拉取、吞吐估计与自适应块大小

use super::*;

pub(super) fn fetch_range_block(
    inner: &RemoteAudioInner,
    start: u64,
    end: u64,
    read_cancellation: Option<&RemoteReadCancellation>,
) -> io::Result<Vec<u8>> {
    crate::runtime::block_on(fetch_range_block_async(
        inner,
        start,
        end,
        read_cancellation,
    ))
}

/// 需求读的拉取放进运行时：读线程拿到第一段数据就能回去解码，剩下的继续边收边入缓存。
/// 结果只在一个字节都没等到时才有人看
pub(super) fn spawn_demand_fetch(
    inner: &Arc<RemoteAudioInner>,
    start: u64,
    end: u64,
    entry: Arc<InflightFetch>,
    read_cancellation: Option<RemoteReadCancellation>,
) -> std::sync::mpsc::Receiver<io::Result<()>> {
    let (finished, result) = std::sync::mpsc::channel();
    let inner = Arc::clone(inner);
    crate::runtime::spawn(async move {
        let fetched =
            demand_fetch_with_retry(&inner, start, end, &entry, read_cancellation.as_ref()).await;
        // 先给结果再摘登记：读线程被唤醒时一定看得到它
        let _ = finished.send(fetched);
        release_prefetch_start(&inner, start, &entry);
    });
    result
}

/// 超时/传输中断、5xx/408/429 绝不直接 fatal：对同一起点折半块大小重试（短退避），
/// 连续 REMOTE_DEMAND_MAX_ATTEMPTS 次失败才把错误抛给解码层。
/// 播放侧表现为 rebuffering（read 等在外面）而非会话死亡
async fn demand_fetch_with_retry(
    inner: &RemoteAudioInner,
    start: u64,
    end: u64,
    entry: &InflightFetch,
    read_cancellation: Option<&RemoteReadCancellation>,
) -> io::Result<()> {
    let mut attempt_end = end;
    let mut attempt = 0usize;
    loop {
        attempt += 1;
        let err = match fetch_range_block_async(inner, start, attempt_end, read_cancellation).await
        {
            Ok(_) => return Ok(()),
            Err(err) => err,
        };
        let retryable = is_transient_fetch_error(&err) || is_temporary_rejection(&err);
        if attempt >= REMOTE_DEMAND_MAX_ATTEMPTS || !retryable {
            return Err(err);
        }
        let current_len = attempt_end.saturating_sub(start).saturating_add(1);
        let next_len = halved_fetch_len(current_len);
        attempt_end = start
            .saturating_add(next_len)
            .saturating_sub(1)
            .min(inner.total_len.saturating_sub(1));
        // 收缩在途登记边界并唤醒等待方：落在收缩区外的等待方
        // 立即改走自己的 claim，不悬挂在本重试循环上
        entry.end.store(attempt_end, Ordering::Release);
        inner.range_available.notify_all();
        log::warn!(
            target: "remote-range",
            "demand fetch retry attempt={}/{} range={}..{} next_len={} error={}",
            attempt,
            REMOTE_DEMAND_MAX_ATTEMPTS,
            start,
            attempt_end,
            next_len,
            summarize_remote_error(&err),
        );
        // 短退避（按次数放大），期间保持取消即时性
        tokio::select! {
            () = tokio::time::sleep(Duration::from_millis(
                REMOTE_DEMAND_RETRY_BACKOFF_MS * attempt as u64,
            )) => {}
            () = wait_for_remote_read_cancellation(inner, read_cancellation) => {
                return Err(io::Error::other("remote read superseded"));
            }
        }
    }
}

pub(super) async fn fetch_range_block_async(
    inner: &RemoteAudioInner,
    start: u64,
    end: u64,
    read_cancellation: Option<&RemoteReadCancellation>,
) -> io::Result<Vec<u8>> {
    let mut end = end;
    let mut shrunk = false;
    loop {
        match fetch_range_once(inner, start, end, shrunk, read_cancellation).await {
            Err(error)
                if error
                    .get_ref()
                    .is_some_and(|inner| inner.is::<RangeNotSatisfiable>()) =>
            {
                let Some(shorter_end) = range_end_after_416(&inner.url, start, end) else {
                    return Err(error);
                };
                log::warn!(
                    target: "remote-range",
                    "range not satisfiable generation={}, range={}..{}, retry_end={}",
                    inner.expected_generation,
                    start,
                    end,
                    shorter_end,
                );
                end = shorter_end;
                shrunk = true;
            }
            result => return result,
        }
    }
}

/// 远端回 416：内容长度变了时空 Vec 会被 Read 当作 EOF，导致无声截断并错误推进到下一首，
/// 必须作为错误交给上层的 URL 刷新/恢复路径（SR-03）
#[derive(Debug)]
struct RangeNotSatisfiable;

impl std::fmt::Display for RangeNotSatisfiable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("remote range no longer satisfiable: 416")
    }
}

impl std::error::Error for RangeNotSatisfiable {}

/// 远端一时处理不了（5xx/408/429），稍后重试同一区间通常就好。
/// kind 仍是 Other：重试用尽后对上层是永久错误，demuxer 打开期不会再逐包重复请求
#[derive(Debug)]
struct TemporaryRejection(StatusCode);

impl std::fmt::Display for TemporaryRejection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "remote range temporarily rejected: {}", self.0)
    }
}

impl std::error::Error for TemporaryRejection {}

fn is_temporary_rejection(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|inner| inner.is::<TemporaryRejection>())
}

/// 已知会因区间过大回 416 的来源（对齐 Android 的分块读取：googlevideo 直链与网易云 FLAC），
/// 逐级减半到 128KiB 再试；其它来源的 416 仍按永久错误上抛
fn range_end_after_416(url: &str, start: u64, end: u64) -> Option<u64> {
    let parsed = url::Url::parse(url).ok()?;
    if !redirect::is_googlevideo_direct_media(&parsed) && !is_netease_flac(&parsed) {
        return None;
    }
    let len = end.saturating_sub(start).saturating_add(1);
    if len <= REMOTE_RANGE_SHRINK_MIN_BYTES {
        return None;
    }
    let next = (len / 2).max(REMOTE_RANGE_SHRINK_MIN_BYTES);
    Some(start.saturating_add(next).saturating_sub(1))
}

/// 网易云 FLAC 经代理时会记住代理接受的较小块（Android #707），本次播放后续的块直接按它请求
fn remembers_range_limit(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|parsed| is_netease_flac(&parsed))
}

fn is_netease_flac(url: &url::Url) -> bool {
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    matches!(url.scheme(), "http" | "https")
        && (host == "music.126.net" || host.ends_with(".music.126.net"))
        && url.path().to_ascii_lowercase().ends_with(".flac")
}

/// 正在接收的一块：收到多少就先接进内存缓存多少，解码不用等整块下完。
/// 请求被取消（seek、换歌）时已收到的部分照样落盘，否则磁盘缓存会留下补不上的洞
struct ReceivingBlock<'a> {
    inner: &'a RemoteAudioInner,
    start: u64,
    /// Content-Range 声明的长度，多出来的字节不可信
    declared_len: usize,
    data: Vec<u8>,
    segment: Option<u64>,
    sampled: bool,
    window_bytes: u64,
    window_started: Instant,
}

impl<'a> ReceivingBlock<'a> {
    fn new(
        inner: &'a RemoteAudioInner,
        range: HttpByteRange,
        request_started: Instant,
    ) -> ReceivingBlock<'a> {
        let declared_len = (range.end - range.start).saturating_add(1) as usize;
        Self {
            inner,
            start: range.start,
            declared_len,
            data: Vec::with_capacity(declared_len),
            segment: None,
            sampled: false,
            window_bytes: 0,
            window_started: request_started,
        }
    }

    fn push(&mut self, chunk: &[u8]) {
        let room = self.declared_len.saturating_sub(self.data.len());
        append_to_cache(
            self.inner,
            &mut self.segment,
            self.start + self.data.len() as u64,
            &chunk[..chunk.len().min(room)],
            self.declared_len,
        );
        self.data.extend_from_slice(chunk);
        notify_range_available(self.inner);
        self.window_bytes += chunk.len() as u64;
        if self.window_started.elapsed() >= THROUGHPUT_SAMPLE_WINDOW {
            self.record_sample();
        }
    }

    fn record_sample(&mut self) {
        let elapsed_ms = self.window_started.elapsed().as_millis() as u64;
        self.inner
            .record_fetch_success(self.window_bytes, elapsed_ms.max(1));
        self.sampled = true;
        self.window_bytes = 0;
        self.window_started = Instant::now();
    }

    /// 整块正常收完：补记最后不足一个窗口的样本
    fn record_tail_sample(&mut self) {
        if !self.sampled || self.window_started.elapsed() >= THROUGHPUT_MIN_TAIL_SAMPLE {
            self.record_sample();
        }
    }

    fn finish(mut self) -> Vec<u8> {
        self.persist();
        std::mem::take(&mut self.data)
    }

    fn persist(&self) {
        if self.data.len() <= self.declared_len && !self.inner.playback_cancelled() {
            write_disk_range(self.inner, self.start, &self.data);
        }
    }
}

impl Drop for ReceivingBlock<'_> {
    fn drop(&mut self) {
        if !self.data.is_empty() {
            self.persist();
        }
    }
}

/// `shrunk`：这个区间是 416 之后缩小过的，远端接受了就记住它的大小
async fn fetch_range_once(
    inner: &RemoteAudioInner,
    start: u64,
    end: u64,
    shrunk: bool,
    read_cancellation: Option<&RemoteReadCancellation>,
) -> io::Result<Vec<u8>> {
    let request_started = Instant::now();
    inner.ensure_playback_current()?;
    if read_cancellation.is_some_and(RemoteReadCancellation::is_cancelled) {
        return Err(io::Error::other("remote read superseded"));
    }
    let requested_len = end.saturating_sub(start).saturating_add(1);
    // 超时预算随块大小/近期吞吐缩放：块大或网慢时给足传输时间，
    // 防止固定 15s 在慢链路上"块越大越必超时"
    let request_timeout = request_timeout_for(requested_len, inner.throughput_bps());
    let request = async {
        let mut response = redirect::shared()
            .send(&inner.url, RedirectRoute::Reuse, |url| {
                inner
                    .client
                    .get(url)
                    .header(REFERER, inner.referer.as_str())
                    .header(USER_AGENT, playback_user_agent(&inner.url))
                    .header(RANGE, format!("bytes={}-{}", start, end))
                    .timeout(request_timeout)
            })
            .await?;
        let status = response.status();
        let content_range = response
            .headers()
            .get(CONTENT_RANGE)
            .and_then(parse_content_range);
        // 只有 206 且区间、总长都对得上的响应体才会进入缓存。对 200/4xx 直接丢弃 response，
        // 避免 Range 被网关忽略时把整首音频读进内存后再报错（SR-04）。
        // 中途断开时已收到的部分照样留下，下一次从断开处接着要
        let usable = content_range.filter(|range| {
            status == StatusCode::PARTIAL_CONTENT
                && range.total == inner.total_len
                && range.start == start
                && range.end <= end
        });
        // 读的人不等整块收完就会去要下一块，这里就得记下来，否则下一块又先撞一次 416
        if usable.is_some() && shrunk && remembers_range_limit(&inner.url) {
            inner.limit_range_block(requested_len);
        }
        let mut received = usable.map(|range| ReceivingBlock::new(inner, range, request_started));
        let mut interrupted = None;
        if let Some(block) = received.as_mut() {
            // 最多多读一个字节，分得清正常结束和超长
            while block.data.len() <= block.declared_len {
                match response.chunk().await {
                    Ok(Some(chunk)) => block.push(&chunk),
                    Ok(None) => break,
                    Err(error) => {
                        interrupted = Some(error);
                        break;
                    }
                }
            }
        }
        Ok::<_, reqwest::Error>((status, content_range, received, interrupted))
    };
    tokio::pin!(request);
    let failed = |error: reqwest::Error| {
        let elapsed_ms = request_started.elapsed().as_millis() as u64;
        let kind = classify_reqwest_error(&error);
        // 超时/中断说明链路吞吐撑不起当前块：向下修正估计，
        // 让下一个块（含折半重试）自动缩小
        if matches!(
            kind,
            io::ErrorKind::TimedOut | io::ErrorKind::ConnectionAborted
        ) {
            inner.record_fetch_failure(requested_len, elapsed_ms);
        }
        log::warn!(
            target: "remote-range",
            "request failed generation={}, range={}..{}, elapsed_ms={}, timeout_ms={}, kind={:?}, error={}",
            inner.expected_generation,
            start,
            end,
            elapsed_ms,
            request_timeout.as_millis(),
            kind,
            summarize_remote_error(&error),
        );
        io::Error::new(kind, error.to_string())
    };
    let result = tokio::select! {
        result = &mut request => result.map_err(failed)?,
        () = wait_for_remote_read_cancellation(inner, read_cancellation) => {
            log::info!(
                target: "remote-range",
                "request cancelled generation={}, range={}..{}, elapsed_ms={}",
                inner.expected_generation,
                start,
                end,
                request_started.elapsed().as_millis(),
            );
            return Err(io::Error::other("remote read superseded"));
        }
    };

    let (status, content_range, received, interrupted) = result;
    let received_len = received.as_ref().map_or(0, |block| block.data.len());
    let interrupted = match interrupted {
        Some(error) if received_len == 0 => return Err(failed(error)),
        Some(error) => {
            // 记一次失败样本并照常打日志，已收到的前缀仍按 206 校验后入缓存
            let error = failed(error);
            log::warn!(
                target: "remote-range",
                "keeping interrupted prefix generation={}, start={}, bytes={}, kind={:?}",
                inner.expected_generation,
                start,
                received_len,
                error.kind(),
            );
            true
        }
        None => false,
    };
    let elapsed_ms = request_started.elapsed().as_millis();
    if start == 0 || elapsed_ms >= 200 {
        log::info!(
            target: "remote-range",
            "response generation={}, range={}..{}, status={}, bytes={}, elapsed_ms={}",
            inner.expected_generation,
            start,
            end,
            status,
            received_len,
            elapsed_ms,
        );
    } else {
        log::debug!(
            target: "remote-range",
            "response generation={}, range={}..{}, status={}, bytes={}, elapsed_ms={}",
            inner.expected_generation,
            start,
            end,
            status,
            received_len,
            elapsed_ms,
        );
    }
    if status == StatusCode::PARTIAL_CONTENT {
        let content_range = content_range.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "partial response omitted Content-Range",
            )
        })?;
        if content_range.total != inner.total_len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "remote length changed from {} to {}",
                    inner.total_len, content_range.total
                ),
            ));
        }
        let data = received.as_ref().map_or(&[][..], |block| &block.data);
        validate_http_range_data(served_prefix(content_range, data), start, end, data)?;
        let Some(mut block) = received else {
            return Ok(Vec::new());
        };
        if !interrupted {
            block.record_tail_sample();
        }
        return Ok(block.finish());
    }

    if status == StatusCode::RANGE_NOT_SATISFIABLE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            RangeNotSatisfiable,
        ));
    }

    if status == StatusCode::FORBIDDEN || status == StatusCode::UNAUTHORIZED {
        // 对齐 Android YouTubeGoogleVideoRangeSupport.shouldRetryChunkError：
        // 403 是 CDN 拒绝访问（直链过期/远端 range 风控），重试与缩块都无解，
        // 必须按永久错误上抛让上层回滚或换直链；同时停掉本源后续预取孵化，
        // 否则每次读都会重新发起注定 403 的后台请求
        inner.remote_forbidden.store(true, Ordering::Release);
        // 只有 403 才交回解析端作废令牌（对齐 Android forbiddenStreamUrl 只认 403），401 照常断流恢复
        let verdict = if status == StatusCode::FORBIDDEN {
            note_remote_forbidden(inner.expected_generation, &inner.url);
            "forbidden"
        } else {
            "unauthorized"
        };
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("remote range request {verdict}: {status}"),
        ));
    }

    if status.is_server_error()
        || status == StatusCode::REQUEST_TIMEOUT
        || status == StatusCode::TOO_MANY_REQUESTS
    {
        return Err(io::Error::other(TemporaryRejection(status)));
    }

    Err(io::Error::other(format!(
        "unexpected remote range status: {}",
        status
    )))
}

/// 响应体比 Content-Range 短（中途断开或提前结束）时，实际拿到的那段前缀
pub(super) fn served_prefix(content_range: HttpByteRange, data: &[u8]) -> HttpByteRange {
    let declared = content_range
        .end
        .saturating_sub(content_range.start)
        .saturating_add(1);
    if data.is_empty() || data.len() as u64 >= declared {
        return content_range;
    }
    HttpByteRange {
        end: content_range.start + data.len() as u64 - 1,
        ..content_range
    }
}

async fn wait_for_remote_read_cancellation(
    inner: &RemoteAudioInner,
    read_cancellation: Option<&RemoteReadCancellation>,
) {
    while !inner.playback_cancelled()
        && !read_cancellation.is_some_and(RemoteReadCancellation::is_cancelled)
    {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

pub(super) async fn wait_for_generation_change(generation: &AtomicU64, expected: u64) {
    while generation.load(Ordering::Acquire) == expected {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// 单请求实测吞吐样本（bytes/s）
pub(super) fn throughput_sample_bps(bytes: u64, elapsed_ms: u64) -> u64 {
    if bytes == 0 || elapsed_ms == 0 {
        return 0;
    }
    (u128::from(bytes) * 1000 / u128::from(elapsed_ms)) as u64
}

/// 成功样本按固定权重混入 EWMA；首个样本直接采纳
pub(super) fn ewma_bps_after_success(old_bps: u64, sample_bps: u64) -> u64 {
    if sample_bps == 0 {
        return old_bps;
    }
    if old_bps == 0 {
        return sample_bps;
    }
    let keep = 100 - THROUGHPUT_EWMA_NEW_WEIGHT_PERCENT;
    ((u128::from(old_bps) * u128::from(keep)
        + u128::from(sample_bps) * u128::from(THROUGHPUT_EWMA_NEW_WEIGHT_PERCENT))
        / 100) as u64
}

/// 失败样本（超时/传输中断）：requested/elapsed 只是真实吞吐的上界，
/// 只允许把估计往下拉；跑得太短的失败（连接秒断）不计入
pub(super) fn ewma_bps_after_failure(old_bps: u64, requested_bytes: u64, elapsed_ms: u64) -> u64 {
    if elapsed_ms < THROUGHPUT_FAILURE_MIN_ELAPSED_MS {
        return old_bps;
    }
    let upper_bound = throughput_sample_bps(requested_bytes, elapsed_ms);
    if upper_bound == 0 {
        return old_bps;
    }
    if old_bps == 0 {
        return upper_bound;
    }
    if upper_bound >= old_bps {
        return old_bps;
    }
    ewma_bps_after_success(old_bps, upper_bound)
}

/// 按近期吞吐选块：目标 fill_secs 内可完成，64KB 对齐，夹在 [64KB, max_block]。
/// 无样本时用调用方默认块（保持冷启动行为不变）
pub(super) fn adaptive_block_bytes(
    ewma_bps: u64,
    default_block: u64,
    max_block: u64,
    fill_secs: u64,
) -> u64 {
    if ewma_bps == 0 {
        return default_block.clamp(
            REMOTE_MIN_BLOCK_BYTES,
            max_block.max(REMOTE_MIN_BLOCK_BYTES),
        );
    }
    let raw = ewma_bps.saturating_mul(fill_secs);
    let aligned = (raw / REMOTE_MIN_BLOCK_BYTES) * REMOTE_MIN_BLOCK_BYTES;
    aligned.clamp(
        REMOTE_MIN_BLOCK_BYTES,
        max_block.max(REMOTE_MIN_BLOCK_BYTES),
    )
}

/// per-request 超时预算：预计传输时长 ×1.5 + 5s 固定裕量，夹在 [20s, 60s]。
/// 无吞吐样本时用 20s 下限（冷启动块都不大，20s 足够 40KB/s 拉完 512KB）
pub(super) fn request_timeout_for(len: u64, ewma_bps: u64) -> Duration {
    if ewma_bps == 0 {
        return REMOTE_REQUEST_TIMEOUT_FLOOR;
    }
    let expected_ms =
        (u128::from(len) * 1000 / u128::from(ewma_bps)).min(u128::from(u64::MAX)) as u64;
    let budget = Duration::from_millis(expected_ms.saturating_mul(3) / 2 + 5_000);
    budget.clamp(REMOTE_REQUEST_TIMEOUT_FLOOR, REMOTE_REQUEST_TIMEOUT_CEILING)
}

/// 预取并发数：凑够 1.5 倍码率需要几条连接就开几条，码率或吞吐未知时用默认值。
///
/// 吞吐是单条连接的。CDN 限速和高延迟链路限的往往是每条连接，总带宽还有富余，
/// 单连接低于码率时只能靠多开来凑。总带宽本来就不够时多开不会更快，但也不会更糟：
/// 读头附近的块很小，需求读等第一个字节时 lane 也会让路
pub(super) fn prefetch_lane_count(ewma_bps: u64, bitrate_bps: u64) -> usize {
    if ewma_bps == 0 {
        return REMOTE_PREFETCH_CONCURRENCY;
    }
    let wanted = bitrate_bps
        .saturating_mul(3)
        .div_ceil(ewma_bps.saturating_mul(2));
    usize::try_from(wanted)
        .unwrap_or(usize::MAX)
        .clamp(REMOTE_PREFETCH_CONCURRENCY, REMOTE_PREFETCH_MAX_CONCURRENCY)
}

/// 需求读折半重试的下一个长度（下限 64KB）
pub(super) fn halved_fetch_len(len: u64) -> u64 {
    (len / 2).clamp(REMOTE_MIN_BLOCK_BYTES.min(len), len.max(1))
}

/// 超时/传输中断类错误：可通过折半重试恢复；
/// 4xx、长度变化和主动取消等永久失败不在此列（5xx/408/429 见 [`is_temporary_rejection`]）
/// splice 打开期能否把 next_packet/decode 错误当「moov 假样本区」继续跳过：
/// 解码/格式类错误可跳；IO 错误里只有预取边缘的瞬时类可跳。
/// PermissionDenied（403 直链失效）、Other（读已被更新操作取消）等
/// 永久态必须立即上抛——每次重试都会对同一 range 重发注定失败的网络请求，
/// 4096 次上限等于无限刷 403（实机日志：seek 后每 ~600ms 一次 403 卡死）
pub(super) fn splice_skip_retryable(err: &SymphoniaError) -> bool {
    match err {
        SymphoniaError::IoError(io_err) => matches!(
            io_err.kind(),
            io::ErrorKind::UnexpectedEof
                | io::ErrorKind::WouldBlock
                | io::ErrorKind::TimedOut
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::BrokenPipe
        ),
        _ => true,
    }
}

pub(super) fn is_transient_fetch_error(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::TimedOut
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::BrokenPipe
    )
}

pub(super) fn can_return_partial_read(err: &io::Error) -> bool {
    is_transient_fetch_error(err) || err.kind() == io::ErrorKind::UnexpectedEof
}

/// reqwest 错误分类：超时（含 body 读取被 per-request 超时打断的
/// "error decoding response body"）与传输中断映射为可重试 kind
fn classify_reqwest_error(error: &reqwest::Error) -> io::ErrorKind {
    if error.is_timeout() {
        io::ErrorKind::TimedOut
    } else if error.is_connect() || error.is_body() || error.is_decode() || error.is_request() {
        io::ErrorKind::ConnectionAborted
    } else {
        io::ErrorKind::Other
    }
}

pub(super) fn parse_content_range(value: &reqwest::header::HeaderValue) -> Option<HttpByteRange> {
    let text = value.to_str().ok()?;
    let value = text.strip_prefix("bytes ")?;
    let (range, total) = value.split_once('/')?;
    if total == "*" || range == "*" {
        return None;
    }
    let (start, end) = range.split_once('-')?;
    let parsed = HttpByteRange {
        start: start.parse::<u64>().ok()?,
        end: end.parse::<u64>().ok()?,
        total: total.parse::<u64>().ok()?,
    };
    (parsed.start <= parsed.end && parsed.end < parsed.total).then_some(parsed)
}

pub(super) fn validate_http_range_data(
    actual: HttpByteRange,
    requested_start: u64,
    requested_end: u64,
    data: &[u8],
) -> io::Result<()> {
    if actual.start != requested_start || actual.end > requested_end {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "unexpected Content-Range {}-{}/{} for request {}-{}",
                actual.start, actual.end, actual.total, requested_start, requested_end
            ),
        ));
    }
    let expected_len = actual
        .end
        .checked_sub(actual.start)
        .and_then(|length| length.checked_add(1))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid byte range"))?;
    if data.len() as u64 != expected_len {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!(
                "range body length {} does not match Content-Range length {}",
                data.len(),
                expected_len
            ),
        ));
    }
    Ok(())
}
