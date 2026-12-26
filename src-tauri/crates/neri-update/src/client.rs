//! HTTP 下载：清单与签名一次取完，文件内容按 Range 分段取。
//! 服务器或代理不支持 Range 时退回到读整个响应、跳过前面的字节，结果一样只是更慢。
//! 一条线路不通、太慢或给的内容不对，就换下一条；下到一半换线路时接着已有的部分取

use std::collections::VecDeque;
use std::future::Future;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::{Stream, StreamExt};
use reqwest::header::{CONTENT_RANGE, RANGE, RETRY_AFTER};
use reqwest::{Response, StatusCode, Url};
use tokio::time::Instant;

use crate::error::{UpdateError, UpdateResult};
use crate::manifest::{BlobRef, ReleaseManifest, MAX_MANIFEST_BYTES};
use crate::route::{has_internet_route, Attempts, Leg, Purpose, Route, RouteRun};
use crate::signing;
use crate::stage::{Accept, RangeFetcher};

const CANCEL_POLL: Duration = Duration::from_millis(100);
/// 判断是不是限流时最多读多少正文、等多久
const MAX_REASON_BYTES: usize = 4096;
const REASON_TIMEOUT: Duration = Duration::from_secs(5);

/// 后面还有别的线路时最多等多久；最后一条只受客户端自己的连接和读取超时限制
#[derive(Debug, Clone, Copy)]
struct Limits {
    /// 直连被挡时往往一直没有回应，早点换代理
    direct_response: Duration,
    /// 代理连得上，但常要好几秒才开始返回
    proxy_response: Duration,
    /// 清单和签名都很小，最后一条线路上也不会无限等
    small_file: Duration,
    /// 每过一个 `pace_window` 至少要收到 `pace_bytes`：有的代理小文件很快，整包却几乎不动
    pace_window: Duration,
    pace_bytes: u64,
}

const LIMITS: Limits = Limits {
    direct_response: Duration::from_secs(8),
    proxy_response: Duration::from_secs(12),
    small_file: Duration::from_secs(60),
    pace_window: Duration::from_secs(20),
    pace_bytes: 128 * 1024,
};

impl Limits {
    /// 多久没有回应就换下一条线路；`None` 表示一直等
    fn response(&self, leg: &Leg) -> Option<Duration> {
        match leg.route {
            _ if leg.last => None,
            // 刚走通过的多等一会儿，等到和「几乎不动」一样久为止
            _ if leg.proven => Some(self.pace_window),
            Route::Direct => Some(self.direct_response),
            Route::Proxy(_) => Some(self.proxy_response),
        }
    }
}

pub struct HttpFetcher {
    client: reqwest::Client,
    run: RouteRun,
    limits: Limits,
    connected: fn() -> bool,
}

impl HttpFetcher {
    pub fn new(client: reqwest::Client, run: RouteRun) -> Self {
        Self {
            client,
            run,
            limits: LIMITS,
            connected: has_internet_route,
        }
    }

    /// 应用内其它请求可能配置了 Cookie 或平台专用的请求头，这里单独建一个干净的客户端；
    /// `builder` 由宿主套好代理与 DNS，更新和其它请求走同一套网络设置
    pub fn default_client(
        builder: reqwest::ClientBuilder,
        user_agent: &str,
    ) -> UpdateResult<reqwest::Client> {
        builder
            .user_agent(user_agent)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .build()
            .map_err(network)
    }

    /// 取回并校验清单：签名不通过一律当作没有更新信息处理，不解析内容。
    /// 清单和签名从同一条线路取，免得代理缓存的旧清单配上新签名
    pub async fn fetch_manifest(
        &self,
        manifest_url: &str,
        public_key: &str,
    ) -> UpdateResult<ReleaseManifest> {
        let url = parse_url(manifest_url)?;
        let signature_url = parse_url(&format!("{manifest_url}.sig"))?;
        let mut attempts = Attempts::new(&self.run);
        for leg in self.run.legs(&url, Purpose::Manifest) {
            let result = async {
                let bytes = self.fetch_small(&leg, &url).await?;
                let signature = self.fetch_small(&leg, &signature_url).await?;
                let signature =
                    String::from_utf8(signature).map_err(|_| UpdateError::BadSignature)?;
                signing::verify(&bytes, &signature, public_key)?;
                ReleaseManifest::parse(&bytes)
            };
            match result.await {
                Ok(manifest) => {
                    self.run.worked(&leg)?;
                    return Ok(manifest);
                }
                Err(error) => attempts.record(&leg, error)?,
            }
        }
        Err(attempts.conclude(self.connected))
    }

    /// 取清单或签名这类小文件，超过上限直接放弃
    async fn fetch_small(&self, leg: &Leg, url: &Url) -> UpdateResult<Vec<u8>> {
        let limit = Some(self.limits.response(leg).unwrap_or(self.limits.small_file));
        let request = self.request(leg, url, None);
        let response = self.within(limit, request).await??;
        // 已经开始回应的，收正文另外计时，免得差一点就收完的又从头换一条
        let body = async {
            let mut body = Vec::new();
            let mut stream = response.bytes_stream();
            while let Some(chunk) = stream.next().await {
                body.extend_from_slice(&chunk.map_err(network)?);
                if body.len() > MAX_MANIFEST_BYTES {
                    return Err(UpdateError::InvalidManifest(format!("{url} is too large")));
                }
            }
            Ok(body)
        };
        self.within(limit, body).await?
    }

    async fn request(&self, leg: &Leg, url: &Url, range: Option<String>) -> UpdateResult<Response> {
        let mut request = self.client.get(leg.route.address(url)?);
        if let Some(range) = range {
            request = request.header(RANGE, range);
        }
        // 名单可能在上一个请求期间变了
        self.run.ensure_wanted()?;
        let response = request.send().await.map_err(network)?;
        if response.status().is_success() {
            return Ok(response);
        }
        Err(refusal(url, response).await)
    }

    /// 等一步网络操作，期间可以取消；超过 `limit` 算这条线路不通
    async fn within<T>(
        &self,
        limit: Option<Duration>,
        step: impl Future<Output = T>,
    ) -> UpdateResult<T> {
        let cancel = self.run.cancel_flag();
        tokio::select! {
            value = step => Ok(value),
            () = until_cancelled(&cancel) => Err(UpdateError::Cancelled),
            () = elapsed(limit) => Err(UpdateError::Network("no answer in time".into())),
        }
    }

    /// 把 `range` 里还没取到的部分接到 `body` 后面；中途断开时已收到的留着，下一条线路接着取
    async fn transfer(
        &self,
        leg: &Leg,
        url: &Url,
        range: &Range<u64>,
        body: &mut Vec<u8>,
        on_received: &mut (dyn FnMut(u64) + Send),
    ) -> UpdateResult<()> {
        let length = range.end - range.start;
        let kept = body.len();
        let offset = range.start + kept as u64;
        let header = format!("bytes={offset}-{}", range.end - 1);
        let request = self.request(leg, url, Some(header));
        let response = self.within(self.limits.response(leg), request).await??;
        let whole = response.status() != StatusCode::PARTIAL_CONTENT;
        let mut skip = bytes_to_skip(url, &response, offset)?;

        let mut stream = response.bytes_stream();
        let mut pace = Pace::new(&self.limits, leg);
        while (body.len() as u64) < length {
            // 服务器迟迟不发下一块时，取消也要立刻生效，不必等到读取超时
            let next = self.within(None, pace.next(&mut stream)).await??;
            let Some(chunk) = next else {
                // 给的是整个文件，却不够长：多半是代理的错误页，不能留给下一条线路接着取
                if whole {
                    body.truncate(kept);
                    on_received(kept as u64);
                }
                return Err(UpdateError::Network(format!("{url} ended early")));
            };
            let mut data: &[u8] = &chunk;
            if skip > 0 {
                let dropped = usize::try_from(skip).unwrap_or(usize::MAX).min(data.len());
                data = &data[dropped..];
                skip -= dropped as u64;
            }
            let missing = usize::try_from(length).unwrap_or(usize::MAX) - body.len();
            body.extend_from_slice(&data[..missing.min(data.len())]);
            on_received(body.len() as u64);
        }
        Ok(())
    }
}

impl RangeFetcher for HttpFetcher {
    async fn fetch(
        &self,
        blob: &BlobRef,
        range: Range<u64>,
        on_received: &mut (dyn FnMut(u64) + Send),
        accept: &Accept<'_>,
    ) -> UpdateResult<Vec<u8>> {
        let url = parse_url(&blob.url)?;
        let capacity = usize::try_from(range.end - range.start)
            .map_err(|_| UpdateError::Other("range too large".into()))?;
        let mut body = Vec::with_capacity(capacity);
        let mut attempts = Attempts::new(&self.run);
        let mut legs = VecDeque::from(self.run.legs(&url, Purpose::Files));
        while let Some(mut leg) = legs.pop_front() {
            // 太慢的会排到最后再来一次，那时才不看速度；还有它排着，别的线路就都不算最后一条
            leg.last = legs.is_empty() || attempts.tried(&leg);
            loop {
                let resumed = !body.is_empty();
                let received = self
                    .transfer(&leg, &url, &range, &mut body, on_received)
                    .await;
                let error = match received.and_then(|()| accept(&body)) {
                    Ok(content) => {
                        self.run.worked(&leg)?;
                        return Ok(content);
                    }
                    Err(error) => error,
                };
                let corrupted = matches!(error, UpdateError::Corrupted { .. });
                if corrupted {
                    // 内容不对的不能留给下一条线路接着取
                    body.clear();
                    on_received(0);
                }
                // 前半段来自别的线路，分不清是谁给错的，在这条线路上从头再取一次
                if corrupted && resumed {
                    self.run.ensure_wanted()?;
                    continue;
                }
                // 只是慢的线路还通着，别的都不行时再回来慢慢下完
                if matches!(error, UpdateError::TooSlow(_)) {
                    legs.push_back(leg.clone());
                }
                attempts.record(&leg, error)?;
                break;
            }
        }
        Err(attempts.conclude(self.connected))
    }
}

/// 后面还有别的线路时，盯着这条线路是不是几乎不动
struct Pace {
    window: Option<(Duration, u64)>,
    ends: Instant,
    received: u64,
}

impl Pace {
    fn new(limits: &Limits, leg: &Leg) -> Self {
        Self {
            window: (!leg.last).then_some((limits.pace_window, limits.pace_bytes)),
            ends: Instant::now() + limits.pace_window,
            received: 0,
        }
    }

    /// 等下一块数据；一个时间窗里收到的太少就放弃这条线路
    async fn next<T: AsRef<[u8]>>(
        &mut self,
        stream: &mut (impl Stream<Item = reqwest::Result<T>> + Unpin),
    ) -> UpdateResult<Option<T>> {
        loop {
            let Some((window, minimum)) = self.window else {
                return stream.next().await.transpose().map_err(network);
            };
            tokio::select! {
                chunk = stream.next() => {
                    let chunk = chunk.transpose().map_err(network)?;
                    self.received += chunk.as_ref().map_or(0, |chunk| chunk.as_ref().len() as u64);
                    return Ok(chunk);
                }
                () = tokio::time::sleep_until(self.ends) => {}
            }
            if self.received < minimum {
                let reason = format!("{} bytes in {window:?}", self.received);
                return Err(UpdateError::TooSlow(reason));
            }
            self.received = 0;
            self.ends = Instant::now() + window;
        }
    }
}

/// 取消标志是普通的 AtomicBool（界面线程直接置位），这里定期查看，把它变成可等待的信号
async fn until_cancelled(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(CANCEL_POLL).await;
    }
}

/// `bytes 100-199/1000` → 100
fn range_start(header: &str) -> Option<u64> {
    header
        .strip_prefix("bytes ")?
        .split('-')
        .next()?
        .trim()
        .parse()
        .ok()
}

async fn elapsed(limit: Option<Duration>) {
    match limit {
        Some(limit) => tokio::time::sleep(limit).await,
        None => std::future::pending().await,
    }
}

fn parse_url(value: &str) -> UpdateResult<Url> {
    Url::parse(value).map_err(|error| UpdateError::InvalidManifest(format!("{value}: {error}")))
}

/// 对方从更靠前的地方给起时要跳过多少字节：不认 Range 的给整个文件，有的代理拿缓存的整段来答复续传
fn bytes_to_skip(url: &Url, response: &Response, offset: u64) -> UpdateResult<u64> {
    if response.status() != StatusCode::PARTIAL_CONTENT {
        log::info!(target: "update", "server ignored Range, streaming {url}");
        return Ok(offset);
    }
    let range = header(response, CONTENT_RANGE.as_str());
    range_start(range)
        .and_then(|start| offset.checked_sub(start))
        .ok_or_else(|| {
            UpdateError::Unavailable(format!("{url}: unexpected Content-Range {range:?}"))
        })
}

/// 对方没有给文件。短时间请求过多时 GitHub 可能回 429，也可能回 403 再在响应头或正文里说明
async fn refusal(url: &Url, response: Response) -> UpdateError {
    let status = response.status();
    let reason = format!("{url}: HTTP {status}");
    let limited = match status {
        StatusCode::TOO_MANY_REQUESTS => true,
        StatusCode::FORBIDDEN => {
            header(&response, "x-ratelimit-remaining") == "0"
                || response.headers().contains_key(RETRY_AFTER)
                || tokio::time::timeout(REASON_TIMEOUT, mentions_rate_limit(response))
                    .await
                    .unwrap_or(false)
        }
        _ => false,
    };
    if limited {
        UpdateError::RateLimited(reason)
    } else {
        UpdateError::Unavailable(reason)
    }
}

async fn mentions_rate_limit(response: Response) -> bool {
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(Ok(chunk)) = stream.next().await {
        body.extend_from_slice(&chunk);
        if body.len() >= MAX_REASON_BYTES {
            break;
        }
    }
    String::from_utf8_lossy(&body)
        .to_ascii_lowercase()
        .contains("rate limit")
}

fn header<'a>(response: &'a Response, name: &str) -> &'a str {
    let value = response.headers().get(name);
    value
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

/// 日志里不带地址：跳转后的下载地址里有临时签名
fn network(error: reqwest::Error) -> UpdateError {
    let error = error.without_url();
    let mut reason = error.to_string();
    let mut source = std::error::Error::source(&error);
    while let Some(cause) = source {
        reason = format!("{reason}: {cause}");
        source = cause.source();
    }
    if is_clock_problem(&format!("{error:?}")) {
        UpdateError::Clock(reason)
    } else {
        UpdateError::Network(reason)
    }
}

/// 证书已过期或还没生效。native-tls 不公开系统的错误码，说明文字又会随系统语言变，
/// 只有调试输出里带着原始错误码
fn is_clock_problem(debug: &str) -> bool {
    const MARKERS: [&str; 8] = [
        // macOS：errSecCertificateExpired、errSecCertificateNotValidYet
        "code: -67818",
        "code: -67819",
        // macOS 旧接口：errSSLCertExpired、errSSLCertNotYetValid
        "code: -9814",
        "code: -9815",
        // Windows：CERT_E_EXPIRED、SEC_E_CERT_EXPIRED，还没生效也报这两个
        "code: -2146762495",
        "code: -2146893016",
        // Linux：OpenSSL 的说明固定是英文
        "certificate has expired",
        "certificate is not yet valid",
    ];
    MARKERS.iter().any(|marker| debug.contains(marker))
}

#[cfg(test)]
mod tests;
