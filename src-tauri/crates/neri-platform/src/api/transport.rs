// 平台请求的传输层兜底
//
// 单一的「绕过代理」开关覆盖不了现实：系统代理配错时只有直连能通，
// 处在需要代理才能出网的网络里又只有走代理能通，而用户不一定知道该拨哪边。
// 这里统一提供「主客户端失败后用相反代理设置重试一次」的能力，
// 各平台客户端共用，避免每个平台各写一份。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use neri_common::error::{AppError, AppResult};
use reqwest::{Client, RequestBuilder, Response, StatusCode};

/// YouTube 成功响应体上限，对齐 Android YOUTUBE_TEXT_RESPONSE_MAX_BYTES；
/// 远大于正常的大响应（超长歌单的 browse 结果），只拦异常或被劫持的超大页面
const MAX_TEXT_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// 只有 YouTube 的文本响应设上限，与 Android 只在 YouTube 传输层限制一致：
/// 网易云超大歌单的完整详情可能超过 8MiB，Android 读这些接口不设限
const CAPPED_TEXT_RESPONSE_DOMAINS: [&str; 3] = ["youtube.com", "googleapis.com", "google.com"];
/// 错误响应只用来做摘要，对齐 Android YOUTUBE_ERROR_RESPONSE_MAX_BYTES
const MAX_ERROR_RESPONSE_BYTES: usize = 64 * 1024;
/// 兜底路由走通后优先用它的时长；过期后回头再试一次主路由，网络恢复时能回到用户选的设置
const ROUTE_MEMORY_TTL: Duration = Duration::from_secs(10 * 60);

/// 是否属于「换个代理设置可能就通」的失败
///
/// 只认连接建立阶段的错误。HTTP 状态码错误在 reqwest 里是 `Ok(response)`，
/// 本来就到不了这里；解析错误重试也没有意义，只会把一次业务失败放大成两次请求。
pub fn is_transport_failure(error: &reqwest::Error) -> bool {
    error.is_connect() || error.is_timeout() || (error.is_request() && !error.is_decode())
}

/// 是否说明这条路由本身不通，只有这类失败才值得记住换路
///
/// HTTP/2 流重置、连接中途被断这类请求级错误与出口无关，记下来会把后续请求都引到另一条路上
fn is_route_failure(error: &reqwest::Error) -> bool {
    error.is_connect() || error.is_timeout()
}

/// HTTP/2 流是否被以 CANCEL 或 REFUSED_STREAM 重置（对齐 Android isTransientHttp2StreamReset）
///
/// 沿 source 链找 hyper 包在里面的 h2::Error；其它错误码不当作可重试
pub fn is_transient_h2_stream_reset(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(cause) = current {
        let reason = cause
            .downcast_ref::<h2::Error>()
            .and_then(h2::Error::reason);
        if reason == Some(h2::Reason::CANCEL) || reason == Some(h2::Reason::REFUSED_STREAM) {
            return true;
        }
        current = cause.source();
    }
    false
}

/// 每个平台的路由结论
///
/// 按 FallbackHttp 的 target 而不是主机名记：API 与 CDN 主机不同，而直链常绑定解析时的出口，
/// 取流和下载要按平台沿用 API 实际走通的那条路
#[derive(Default)]
struct RouteMemory {
    /// 每次清空加一；通道构造时记下，代理设置改了之后，旧通道在途请求得出的结论不再写回
    epoch: AtomicU64,
    routes: parking_lot::Mutex<Routes>,
}

#[derive(Default)]
struct Routes {
    /// 最近一次确认「主路由不通、兜底路由能通」的时间，只决定 API 请求先试哪条路
    fallback_since: HashMap<&'static str, Instant>,
    /// 最近一次请求实际走通的路由，不随上面的记忆过期：预取的直链常在记忆过期后才取流，
    /// 这时还没有 API 请求重新探测主路由，取流要沿用解析它时走通的那条路
    last_worked: HashMap<&'static str, Route>,
}

impl RouteMemory {
    fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    fn prefers_fallback(&self, target: &str, now: Instant) -> bool {
        self.routes
            .lock()
            .fallback_since
            .get(target)
            .is_some_and(|since| now.saturating_duration_since(*since) < ROUTE_MEMORY_TTL)
    }

    fn last_worked_on_fallback(&self, target: &str) -> bool {
        self.routes.lock().last_worked.get(target) == Some(&Route::Fallback)
    }

    fn remember(&self, target: &'static str, fallback_works: bool, epoch: u64, now: Instant) {
        let mut routes = self.routes.lock();
        if epoch != self.epoch() {
            return;
        }
        if fallback_works {
            routes.fallback_since.insert(target, now);
        } else {
            routes.fallback_since.remove(target);
        }
    }

    fn worked(&self, target: &'static str, route: Route, epoch: u64) {
        let mut routes = self.routes.lock();
        if epoch == self.epoch() {
            routes.last_worked.insert(target, route);
        }
    }

    fn clear(&self) {
        // 与 remember、worked 同一把锁：清空之后不会再混进旧代次的结论
        let mut routes = self.routes.lock();
        self.epoch.fetch_add(1, Ordering::AcqRel);
        *routes = Routes::default();
    }
}

static ROUTE_MEMORY: LazyLock<RouteMemory> = LazyLock::new(RouteMemory::default);

/// 该平台最近一次走通的请求是否用的兜底路由；取流、下载据此挑客户端，与解析直链时的出口保持一致
pub fn prefers_fallback_route(target: &str) -> bool {
    ROUTE_MEMORY.last_worked_on_fallback(target)
}

/// 代理设置变了，按旧设置得出的路由结论都不再成立
pub fn forget_routes() {
    ROUTE_MEMORY.clear();
}

/// 当前路由记忆的代次；按代理偏好挑客户端顺序的调用方要在读偏好之前取，见 [`FallbackHttp::with_route_epoch`]
pub fn route_epoch() -> u64 {
    ROUTE_MEMORY.epoch()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Primary,
    Fallback,
}

/// 带代理兜底的 HTTP 通道
#[derive(Clone)]
pub struct FallbackHttp {
    primary: Client,
    /// 代理设置与 primary 相反；None 表示不做兜底
    fallback: Option<Client>,
    /// 分别与 primary / fallback 代理设置相同、只走 HTTP/1.1 的客户端，HTTP/2 流被重置时重发用
    http1: Option<(Client, Client)>,
    /// 日志标签，同时是路由记忆的键
    target: &'static str,
    routes: &'static RouteMemory,
    /// 构造时路由记忆的代次；客户端是按当时的代理设置建的
    route_epoch: u64,
    /// 取流通道钉住的路由，克隆间共享，见 [`FallbackHttp::pinned_to_last_worked_route`]
    pinned: Option<Arc<parking_lot::Mutex<Route>>>,
}

impl FallbackHttp {
    pub fn new(primary: &Client, target: &'static str) -> Self {
        Self {
            primary: primary.clone(),
            fallback: None,
            http1: None,
            target,
            routes: &ROUTE_MEMORY,
            route_epoch: ROUTE_MEMORY.epoch(),
            pinned: None,
        }
    }

    pub fn with_fallback(primary: &Client, fallback: &Client, target: &'static str) -> Self {
        Self {
            fallback: Some(fallback.clone()),
            ..Self::new(primary, target)
        }
    }

    /// 附上与主、兜底客户端代理设置分别相同的 HTTP/1.1 客户端，供 `fetch_json` 重发
    pub fn with_http1_retry(mut self, primary: &Client, fallback: &Client) -> Self {
        self.http1 = Some((primary.clone(), fallback.clone()));
        self
    }

    /// 改用调用方读代理偏好之前取的代次
    ///
    /// 宿主换设置时先清空记忆再放出新偏好，所以先取的代次不会比偏好新：偏好读旧了，代次一定也旧，
    /// 按旧顺序得出的结论不会写进新代次
    pub fn with_route_epoch(mut self, epoch: u64) -> Self {
        self.route_epoch = epoch;
        self
    }

    /// 取流用：构造时钉住该平台最近一次实际走通的路由，与 [`prefers_fallback_route`] 给直链选客户端
    /// 同一时机、同一规则；之后只按这条流自己的结果换路，不读也不写共享的路由记忆
    ///
    /// HLS 清单和分片与直链一样绑定解析时的出口。播放途中换出口（记忆过期，或别的解析、下载改写了
    /// 共享记忆），CDN 回 403 不算传输失败，不会再换回来
    pub fn pinned_to_last_worked_route(mut self) -> Self {
        let route = if self.routes.last_worked_on_fallback(self.target) {
            Route::Fallback
        } else {
            Route::Primary
        };
        self.pinned = Some(Arc::new(parking_lot::Mutex::new(route)));
        self
    }

    fn starts_on_fallback(&self) -> bool {
        match &self.pinned {
            Some(pinned) => *pinned.lock() == Route::Fallback,
            None => self.routes.prefers_fallback(self.target, Instant::now()),
        }
    }

    fn record_worked(&self, route: Route) {
        match &self.pinned {
            Some(pinned) => *pinned.lock() = route,
            None => self.routes.worked(self.target, route, self.route_epoch),
        }
    }

    /// 主客户端，供不需要兜底或需要自行构造请求的调用方使用
    pub fn primary(&self) -> &Client {
        &self.primary
    }

    /// 发送幂等请求；传输层失败时用相反代理设置重试一次
    ///
    /// `build` 会被调用最多两次，因此必须是可重复执行的纯构造，
    /// 不要在里面做带副作用的操作。
    pub async fn send(
        &self,
        build: impl Fn(&Client) -> RequestBuilder,
    ) -> Result<Response, reqwest::Error> {
        self.send_routed(&build, is_transport_failure, &mut false)
            .await
            .map(|(response, _)| response)
    }

    /// 与 [`Self::send`] 相同，但换通道前先问 `still_valid`，理由见 [`Self::send_once_if`]
    pub async fn send_if(
        &self,
        build: impl Fn(&Client) -> RequestBuilder,
        still_valid: impl Fn() -> bool,
    ) -> Result<Response, reqwest::Error> {
        self.send_routed(
            &build,
            |error| is_transport_failure(error) && still_valid(),
            &mut false,
        )
        .await
        .map(|(response, _)| response)
    }

    /// 发送非幂等写请求；只在连接建立阶段失败时换代理重试一次
    ///
    /// 读超时发生在请求体已送达服务端之后，此时重发会造成重复提交
    /// （建歌单、加歌、点赞等），因此写请求不做超时/解码重试，只认
    /// `is_connect()`——此时 TCP/TLS/代理握手尚未完成，服务端不可能已处理。
    pub async fn send_once(
        &self,
        build: impl Fn(&Client) -> RequestBuilder,
    ) -> Result<Response, reqwest::Error> {
        self.send_routed(&build, |error| error.is_connect(), &mut false)
            .await
            .map(|(response, _)| response)
    }

    /// 与 [`Self::send_once`] 相同，但换通道前先问 `still_valid`：等主通道失败的这段时间里
    /// 请求所代表的身份已经失效（例如换了账号）时不再补发，直接返回主通道的错误
    pub async fn send_once_if(
        &self,
        build: impl Fn(&Client) -> RequestBuilder,
        still_valid: impl Fn() -> bool,
    ) -> Result<Response, reqwest::Error> {
        self.send_routed(
            &build,
            |error| error.is_connect() && still_valid(),
            &mut false,
        )
        .await
        .map(|(response, _)| response)
    }

    /// 发送幂等读请求并按上限读出 JSON
    ///
    /// 对齐 Android retryHttp1OnStreamReset：发送或读 body 时 HTTP/2 流被重置，
    /// 就在同一条路由上用 HTTP/1.1 客户端重发一次。只给 Android 同样开启的接口用。
    /// 发送、读 body 和两条路由共用这一次：Android 每个请求只降级一次，换路后再被重置不再降级
    pub async fn fetch_json<T: serde::de::DeserializeOwned>(
        &self,
        build: impl Fn(&Client) -> RequestBuilder,
        context: &str,
    ) -> AppResult<T> {
        let mut http1_retry = true;
        let (response, route) = self
            .send_routed(&build, is_transport_failure, &mut http1_retry)
            .await?;
        let body = read_text_limited(response).await;
        let reset = h2_body_reset(&body);
        let http1 = self.http1_client(route).filter(|_| http1_retry);
        let (Some(reason), Some(http1)) = (reset, http1) else {
            return json_from_body(body, context);
        };
        log::warn!(
            target: "transport",
            "{} HTTP/2 stream reset while reading the body, retrying with HTTP/1.1: {reason}",
            self.target,
        );
        let response = build(http1)
            .send()
            .await
            .map_err(reqwest::Error::without_url)?;
        json_from_body(read_text_limited(response).await, context)
    }

    fn http1_client(&self, route: Route) -> Option<&Client> {
        self.http1.as_ref().map(|(primary, fallback)| match route {
            Route::Primary => primary,
            Route::Fallback => fallback,
        })
    }

    /// `http1_retry` 为 true 表示还能改走一次 HTTP/1.1，用掉后置为 false
    async fn send_routed<B: Fn(&Client) -> RequestBuilder>(
        &self,
        build: &B,
        retryable: impl Fn(&reqwest::Error) -> bool,
        http1_retry: &mut bool,
    ) -> Result<(Response, Route), reqwest::Error> {
        // 没有兜底的通道不记走通的路由：它借用的客户端不一定是这套主、兜底客户端之一
        let Some(fallback) = self.fallback.as_ref() else {
            let response = self
                .attempt(Route::Primary, &self.primary, build, http1_retry)
                .await?;
            return Ok((response, Route::Primary));
        };
        let mut order = [(Route::Primary, &self.primary), (Route::Fallback, fallback)];
        if self.starts_on_fallback() {
            order.reverse();
        }
        let [(first, first_client), (second, second_client)] = order;
        let error = match self.attempt(first, first_client, build, http1_retry).await {
            Ok(response) => {
                self.record_worked(first);
                return Ok((response, first));
            }
            Err(error) => error,
        };
        if !retryable(&error) {
            return Err(error);
        }
        log::warn!(
            target: "transport",
            "{} {} transport failed, retrying with the opposite proxy setting: {}",
            self.target,
            if first == Route::Primary { "primary" } else { "remembered fallback" },
            describe_error(&error),
        );
        let response = self
            .attempt(second, second_client, build, http1_retry)
            .await?;
        if self.pinned.is_none() && is_route_failure(&error) {
            self.routes.remember(
                self.target,
                second == Route::Fallback,
                self.route_epoch,
                Instant::now(),
            );
        }
        self.record_worked(second);
        Ok((response, second))
    }

    async fn attempt<B: Fn(&Client) -> RequestBuilder>(
        &self,
        route: Route,
        client: &Client,
        build: &B,
        http1_retry: &mut bool,
    ) -> Result<Response, reqwest::Error> {
        let error = match build(client).send().await {
            Ok(response) => return Ok(response),
            Err(error) => error.without_url(),
        };
        let http1 = self
            .http1_client(route)
            .filter(|_| *http1_retry && is_transient_h2_stream_reset(&error));
        let Some(http1) = http1 else {
            return Err(error);
        };
        *http1_retry = false;
        log::warn!(
            target: "transport",
            "{} HTTP/2 stream reset, retrying with HTTP/1.1: {}",
            self.target,
            describe_error(&error),
        );
        build(http1)
            .send()
            .await
            .map_err(reqwest::Error::without_url)
    }

    #[cfg(test)]
    pub(crate) fn route_epoch_for_test(&self) -> u64 {
        self.route_epoch
    }

    #[cfg(test)]
    fn with_routes(mut self, routes: &'static RouteMemory) -> Self {
        self.routes = routes;
        self.route_epoch = routes.epoch();
        self
    }
}

/// reqwest 的 Display 只有「error sending request」，DNS、拒绝连接、TLS、超时这些真正原因在 source 链里，
/// 不展开的话日志里两种代理设置失败看起来一模一样，无从判断是哪条路不通
pub fn describe_error(error: &reqwest::Error) -> String {
    let mut text = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        let message = cause.to_string();
        if !text.contains(&message) {
            text.push_str(": ");
            text.push_str(&message);
        }
        source = cause.source();
    }
    text
}

/// 解析 JSON 响应，先判状态码再解析
///
/// 直接 `resp.json()` 会把错误响应当成正常内容：
/// - 4xx/5xx 的 JSON 错误体解析成功后，业务层看到的是"合法但没有内容"，
///   界面只会渲染成空列表，整条链路不报错（YouTube 云端歌单就栽在这里）
/// - 返回 HTML 错误页时，用户看到的是「Parse error: expected value」，
///   完全指不到真正的问题
///
/// 响应体按上限读取，代理返回的超大页面不会被整个读进内存
pub async fn parse_json_response<T: serde::de::DeserializeOwned>(
    response: Response,
    context: &str,
) -> AppResult<T> {
    json_from_body(read_text_limited(response).await, context)
}

/// 读出的响应体
struct TextBody {
    status: StatusCode,
    text: String,
    /// HTTP/2 响应没声明长度：读 body 时流被 CANCEL 重置也会当成正常结束，只能看内容是否完整
    h2_unsized: bool,
}

enum BodyFailure {
    Read(reqwest::Error),
    /// YouTube 成功响应超过上限；Some 为 Content-Length 声明的长度
    TooLarge(Option<u64>),
    /// body 没报错就结束了，但短于 Content-Length 声明的长度
    Truncated {
        expected: u64,
        received: usize,
    },
}

impl BodyFailure {
    /// 读 body 时 HTTP/2 流被重置
    ///
    /// hyper 把读 body 时收到的 CANCEL / NO_ERROR 重置当成正常结束，不会报错，
    /// 声明了长度时从 body 偏短看出来；HTTP/1.1 提前断开 hyper 会直接报错，到不了 Truncated
    fn is_h2_stream_reset(&self) -> bool {
        match self {
            Self::Read(error) => is_transient_h2_stream_reset(error),
            Self::Truncated { .. } => true,
            Self::TooLarge(_) => false,
        }
    }

    fn describe(&self) -> String {
        match self {
            Self::Read(error) => describe_error(error),
            Self::TooLarge(declared) => format!(
                "response exceeds {MAX_TEXT_RESPONSE_BYTES} bytes{}",
                declared
                    .map(|length| format!(" (declared {length})"))
                    .unwrap_or_default()
            ),
            Self::Truncated { expected, received } => {
                format!("body ended after {received} of {expected} bytes")
            }
        }
    }
}

/// 成功响应的上限：只有 YouTube 的主机有，见 [`CAPPED_TEXT_RESPONSE_DOMAINS`]
fn success_body_limit(url: &reqwest::Url) -> Option<usize> {
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    CAPPED_TEXT_RESPONSE_DOMAINS
        .iter()
        .any(|domain| {
            host.strip_suffix(domain)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        })
        .then_some(MAX_TEXT_RESPONSE_BYTES)
}

/// 成功响应超过上限直接报错（先看 Content-Length，再边读边计数）；错误响应只读开头一段做摘要
async fn read_text_limited(mut response: Response) -> Result<TextBody, BodyFailure> {
    let status = response.status();
    let limit = if status.is_success() {
        success_body_limit(response.url())
    } else {
        Some(MAX_ERROR_RESPONSE_BYTES)
    };
    let declared = response.content_length();
    let h2_unsized = response.version() == reqwest::Version::HTTP_2 && declared.is_none();
    if let Some(declared) = declared
        .filter(|length| status.is_success() && limit.is_some_and(|limit| *length > limit as u64))
    {
        return Err(BodyFailure::TooLarge(Some(declared)));
    }
    let body = read_capped(&mut response, limit, status.is_success()).await?;
    if let Some(expected) =
        declared.filter(|expected| status.is_success() && (body.len() as u64) < *expected)
    {
        return Err(BodyFailure::Truncated {
            expected,
            received: body.len(),
        });
    }
    // JSON 只能是 UTF-8；与 reqwest text() 一样去掉 BOM、非法字节替换成 U+FFFD
    let body = body.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&body);
    Ok(TextBody {
        status,
        text: String::from_utf8_lossy(body).into_owned(),
        h2_unsized,
    })
}

/// 边读边计数：成功响应超过上限报错，恰好到上限仍有效；错误响应读满上限就停
async fn read_capped(
    response: &mut Response,
    limit: Option<usize>,
    success: bool,
) -> Result<Vec<u8>, BodyFailure> {
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| BodyFailure::Read(error.without_url()))?
    {
        let room = limit.map_or(usize::MAX, |limit| limit - body.len());
        if success && chunk.len() > room {
            return Err(BodyFailure::TooLarge(None));
        }
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
        // 摘要只要开头一段：连接还开着时再等下一块只会等到超时，丢掉已收到的状态码和摘要
        if !success && limit.is_some_and(|limit| body.len() >= limit) {
            break;
        }
    }
    Ok(body)
}

/// 读 body 时 HTTP/2 流是否疑似被重置，是的话给出日志里的原因
///
/// 没声明长度的 h2 响应被 CANCEL 打断时 hyper 照常结束，只能从 JSON 提前结束看出来，
/// 对齐 OkHttp 不论有没有长度都抛 StreamResetException。hyper 不保留重置原因，服务端正常结束
/// 却只发了半截 JSON 也会被当成重置、用 HTTP/1.1 多发一次；那次本来就是失败响应，重发仍失败时
/// 报的还是 JSON 错误
fn h2_body_reset(body: &Result<TextBody, BodyFailure>) -> Option<String> {
    match body {
        Err(failure) => failure.is_h2_stream_reset().then(|| failure.describe()),
        Ok(body) => (body.h2_unsized
            && body.status.is_success()
            && serde_json::from_str::<serde::de::IgnoredAny>(&body.text)
                .is_err_and(|error| error.is_eof()))
        .then(|| {
            format!(
                "HTTP/2 body without Content-Length ended inside the JSON after {} bytes",
                body.text.len()
            )
        }),
    }
}

fn json_from_body<T: serde::de::DeserializeOwned>(
    body: Result<TextBody, BodyFailure>,
    context: &str,
) -> AppResult<T> {
    let TextBody {
        status, text: body, ..
    } = body.map_err(|failure| match failure {
        BodyFailure::Read(error) => {
            AppError::Api(format!("{context}: failed to read body: {error}"))
        }
        BodyFailure::TooLarge(_) => AppError::Api(format!("{context}: {}", failure.describe())),
        BodyFailure::Truncated { .. } => AppError::Api(format!(
            "{context}: failed to read body: {}",
            failure.describe()
        )),
    })?;

    if !status.is_success() {
        return Err(AppError::Api(format!(
            "{context}: HTTP {status}{}",
            summarize_body(&body)
        )));
    }

    serde_json::from_str(&body).map_err(|error| {
        AppError::Api(format!(
            "{context}: invalid JSON ({error}){}",
            summarize_body(&body)
        ))
    })
}

/// 把响应体压成一行短摘要，避免整页 HTML 灌进错误信息与日志
fn summarize_body(body: &str) -> String {
    const MAX: usize = 160;
    let normalized = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return String::new();
    }
    if normalized.chars().count() <= MAX {
        return format!(" - {normalized}");
    }
    let truncated: String = normalized.chars().take(MAX).collect();
    format!(" - {truncated}…")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpSocket, TcpStream};

    /// 测试必须绕开系统代理：mock server 监听回环地址
    fn client() -> Client {
        Client::builder()
            .no_proxy()
            .build()
            .expect("failed to build test client")
    }

    /// 起一个只回固定状态码的服务，并统计收到的请求数
    async fn mock_server(status: &'static str) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                counter.fetch_add(1, Ordering::SeqCst);
                let mut buffer = [0_u8; 1024];
                let _ = socket.read(&mut buffer).await;
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        (format!("http://{address}"), hits)
    }

    // 保留未监听的端口，避免并行测试的服务复用它并把失败请求接走
    fn dead_address() -> (String, TcpSocket) {
        let socket = TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let address = socket.local_addr().unwrap();
        (format!("http://{address}"), socket)
    }

    #[tokio::test]
    async fn primary_success_never_touches_the_fallback() {
        let (primary_url, primary_hits) = mock_server("200 OK").await;
        let (_fallback_url, fallback_hits) = mock_server("200 OK").await;
        let transport = FallbackHttp::with_fallback(&client(), &client(), "test");

        let response = transport
            .send(|client| client.get(&primary_url))
            .await
            .unwrap();

        assert!(response.status().is_success());
        assert_eq!(primary_hits.load(Ordering::SeqCst), 1);
        assert_eq!(fallback_hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn transport_failure_retries_once_on_the_fallback() {
        let (dead, _reservation) = dead_address();
        let (live_url, live_hits) = mock_server("200 OK").await;
        // 保留未监听端口，避免并行测试复用端口后误判主路成功
        let transport = FallbackHttp::with_fallback(&client(), &client(), "test");
        let attempt = AtomicUsize::new(0);

        let response = transport
            .send(|client| {
                let url = if attempt.fetch_add(1, Ordering::SeqCst) == 0 {
                    dead.clone()
                } else {
                    live_url.clone()
                };
                client.get(url)
            })
            .await
            .unwrap();

        assert!(response.status().is_success());
        assert_eq!(
            attempt.load(Ordering::SeqCst),
            2,
            "should have retried once"
        );
        assert_eq!(live_hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn http_error_status_is_not_retried() {
        // 5xx 在 reqwest 里是 Ok(response)，重试只会把一次业务失败放大成两次请求
        let (url, hits) = mock_server("500 Internal Server Error").await;
        let transport = FallbackHttp::with_fallback(&client(), &client(), "test");

        let response = transport.send(|client| client.get(&url)).await.unwrap();

        assert_eq!(response.status().as_u16(), 500);
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "must not double the request"
        );
    }

    #[tokio::test]
    async fn json_parse_rejects_error_statuses_instead_of_returning_empty_content() {
        // 这正是 YouTube 云端歌单静默变空的形态：错误体也是合法 JSON
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = [0_u8; 1024];
            let _ = socket.read(&mut buffer).await;
            let payload = r#"{"error":{"message":"session expired"}}"#;
            let response = format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                payload.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
        });

        let response = client()
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap();
        let error = parse_json_response::<serde_json::Value>(response, "test")
            .await
            .unwrap_err();
        let message = error.to_string();

        assert!(message.contains("401"), "{message}");
        assert!(message.contains("session expired"), "{message}");
    }

    #[tokio::test]
    async fn json_parse_reports_non_json_bodies_readably() {
        let (url, _) = mock_server("200 OK").await;
        let response = client().get(&url).send().await.unwrap();

        let error = parse_json_response::<serde_json::Value>(response, "test")
            .await
            .unwrap_err();

        assert!(error.to_string().contains("invalid JSON"), "{error}");
    }

    #[tokio::test]
    async fn transport_errors_preserve_failure_kind_without_signed_urls() {
        let (address, _reservation) = dead_address();
        let dead = format!("{address}?pot=private-fixture-token");
        for transport in [
            FallbackHttp::new(&client(), "test"),
            FallbackHttp::with_fallback(&client(), &client(), "test"),
        ] {
            let error = transport
                .send(|client| client.get(&dead))
                .await
                .unwrap_err();
            assert!(is_transport_failure(&error));
            assert!(error.url().is_none());
            assert!(!error.to_string().contains("private-fixture-token"));
        }
    }

    #[tokio::test]
    async fn described_errors_carry_the_underlying_cause() {
        let (dead, _reservation) = dead_address();
        let error = client().get(&dead).send().await.unwrap_err().without_url();

        let described = describe_error(&error);

        // 只有顶层文案时，日志里分不清拒绝连接、DNS 失败还是超时
        assert!(described.starts_with(&error.to_string()), "{described}");
        assert!(described.len() > error.to_string().len(), "{described}");
    }

    #[tokio::test]
    async fn without_a_fallback_the_original_error_is_returned() {
        let (dead, reservation) = dead_address();
        assert!(TcpListener::bind(reservation.local_addr().unwrap())
            .await
            .is_err());
        let transport = FallbackHttp::new(&client(), "test");

        let error = transport
            .send(|client| client.get(&dead))
            .await
            .unwrap_err();

        assert!(is_transport_failure(&error));
    }

    #[tokio::test]
    async fn a_guarded_write_falls_back_only_while_its_identity_is_still_valid() {
        let (dead, _reservation) = dead_address();
        let (live_url, live_hits) = mock_server("200 OK").await;
        let transport = FallbackHttp::with_fallback(&client(), &client(), "test");
        for still_valid in [false, true] {
            let attempt = AtomicUsize::new(0);
            let checks = AtomicUsize::new(0);
            let result = transport
                .send_once_if(
                    |client| {
                        let url = if attempt.fetch_add(1, Ordering::SeqCst) == 0 {
                            dead.clone()
                        } else {
                            live_url.clone()
                        };
                        client.post(url)
                    },
                    || {
                        checks.fetch_add(1, Ordering::SeqCst);
                        still_valid
                    },
                )
                .await;
            assert_eq!(result.is_ok(), still_valid);
            assert_eq!(checks.load(Ordering::SeqCst), 1);
            assert_eq!(attempt.load(Ordering::SeqCst), 1 + usize::from(still_valid));
        }
        assert_eq!(live_hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_guarded_read_falls_back_only_while_its_identity_is_still_valid() {
        let (dead, _reservation) = dead_address();
        let (live_url, live_hits) = mock_server("200 OK").await;
        let transport = FallbackHttp::with_fallback(&client(), &client(), "test");
        for still_valid in [false, true] {
            let attempt = AtomicUsize::new(0);
            let result = transport
                .send_if(
                    |client| match attempt.fetch_add(1, Ordering::SeqCst) {
                        0 => client.get(&dead),
                        _ => client.get(&live_url),
                    },
                    || still_valid,
                )
                .await;
            assert_eq!(result.is_ok(), still_valid);
        }
        assert_eq!(live_hits.load(Ordering::SeqCst), 1);
    }

    /// 每个用例独立的路由记忆，避免并行用例改写进程级记忆
    fn isolated_routes() -> &'static RouteMemory {
        Box::leak(Box::default())
    }

    /// 只接连接、从不回包，模拟出口不通的代理；返回地址与连接计数
    async fn black_hole() -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&hits);
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                counter.fetch_add(1, Ordering::SeqCst);
                held.push(socket);
            }
        });
        (format!("http://{address}"), hits)
    }

    /// 经由 `proxy` 出网的客户端；代理不回包时很快超时，等同于这条路由不通
    fn routed_through(proxy: &str) -> Client {
        Client::builder()
            .proxy(reqwest::Proxy::http(proxy).unwrap())
            .timeout(Duration::from_millis(300))
            .build()
            .unwrap()
    }

    /// 读完请求头就断开，不回任何响应
    async fn hang_up_server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buffer = [0_u8; 1024];
                let _ = socket.read(&mut buffer).await;
            }
        });
        format!("http://{address}")
    }

    #[tokio::test]
    async fn working_fallback_route_is_remembered_per_target() {
        let (dead_proxy, dead_hits) = black_hole().await;
        let (url, live_hits) = mock_server("200 OK").await;
        let routes = isolated_routes();
        let (primary, fallback) = (routed_through(&dead_proxy), client());
        // 每次新建通道，与 AppState::transport() 的用法一致：记忆跨实例共享
        let transport =
            |target| FallbackHttp::with_fallback(&primary, &fallback, target).with_routes(routes);

        for _ in 0..2 {
            let response = transport("route-test")
                .send(|client| client.get(&url))
                .await
                .unwrap();
            assert!(response.status().is_success());
        }

        assert_eq!(
            dead_hits.load(Ordering::SeqCst),
            1,
            "second request must go straight to the route that worked"
        );
        assert_eq!(live_hits.load(Ordering::SeqCst), 2);
        assert!(routes.prefers_fallback("route-test", Instant::now()));

        // 结论只属于这个平台，别的平台照常先走主路由
        transport("other-target")
            .send(|client| client.get(&url))
            .await
            .unwrap();
        assert_eq!(dead_hits.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn remembered_route_is_dropped_once_it_stops_working() {
        let (dead_proxy, dead_hits) = black_hole().await;
        let (url, live_hits) = mock_server("200 OK").await;
        let routes = isolated_routes();
        routes.remember("route-test", true, routes.epoch(), Instant::now());
        let transport =
            FallbackHttp::with_fallback(&client(), &routed_through(&dead_proxy), "route-test")
                .with_routes(routes);

        for _ in 0..2 {
            transport.send(|client| client.get(&url)).await.unwrap();
        }

        assert_eq!(dead_hits.load(Ordering::SeqCst), 1);
        assert_eq!(live_hits.load(Ordering::SeqCst), 2);
        assert!(!routes.prefers_fallback("route-test", Instant::now()));
    }

    #[tokio::test]
    async fn request_level_failures_do_not_switch_the_remembered_route() {
        // 连上之后被断开与出口无关：照旧换路重试一次，但不能记成「主路由不通」
        let hang_up = hang_up_server().await;
        let (url, live_hits) = mock_server("200 OK").await;
        let routes = isolated_routes();
        let transport =
            FallbackHttp::with_fallback(&client(), &client(), "route-test").with_routes(routes);
        let attempt = AtomicUsize::new(0);

        transport
            .send(|client| {
                if attempt.fetch_add(1, Ordering::SeqCst) == 0 {
                    client.get(&hang_up)
                } else {
                    client.get(&url)
                }
            })
            .await
            .unwrap();

        assert_eq!(attempt.load(Ordering::SeqCst), 2);
        assert_eq!(live_hits.load(Ordering::SeqCst), 1);
        assert!(!routes.prefers_fallback("route-test", Instant::now()));
    }

    #[tokio::test]
    async fn conclusions_from_channels_built_before_the_route_changed_are_dropped() {
        // 代理连不上：拒绝连接，不用等超时
        let (dead_proxy, _reservation) = dead_address();
        let (url, live_hits) = mock_server("200 OK").await;
        let routes = isolated_routes();
        let (primary, fallback) = (routed_through(&dead_proxy), client());
        let stale =
            FallbackHttp::with_fallback(&primary, &fallback, "route-test").with_routes(routes);

        // 请求还在路上时用户改了代理设置
        routes.clear();
        stale.send(|client| client.get(&url)).await.unwrap();
        assert!(!routes.prefers_fallback("route-test", Instant::now()));
        assert!(!routes.last_worked_on_fallback("route-test"));

        // 偏好在改设置前读出、通道在改设置后才建：按读偏好前的代次算，同样不写回
        let before_preference = routes.epoch();
        routes.clear();
        FallbackHttp::with_fallback(&primary, &fallback, "route-test")
            .with_routes(routes)
            .with_route_epoch(before_preference)
            .send(|client| client.get(&url))
            .await
            .unwrap();
        assert!(!routes.prefers_fallback("route-test", Instant::now()));
        assert!(!routes.last_worked_on_fallback("route-test"));

        FallbackHttp::with_fallback(&primary, &fallback, "route-test")
            .with_routes(routes)
            .send(|client| client.get(&url))
            .await
            .unwrap();
        assert!(routes.prefers_fallback("route-test", Instant::now()));
        assert!(routes.last_worked_on_fallback("route-test"));
        assert_eq!(live_hits.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn stream_channels_stay_on_the_route_that_last_worked_after_the_api_memory_expires() {
        // 主路由能到 CDN，但出口不同，签名绑定解析时出口的地址回 403
        let (other_exit, other_exit_hits) = mock_server("403 Forbidden").await;
        let (url, live_hits) = mock_server("200 OK").await;
        let routes = isolated_routes();
        let resolved_at = Instant::now()
            .checked_sub(ROUTE_MEMORY_TTL + Duration::from_secs(1))
            .unwrap();
        routes.remember("route-test", true, routes.epoch(), resolved_at);
        routes.worked("route-test", Route::Fallback, routes.epoch());
        let channel = || {
            FallbackHttp::with_fallback(&routed_through(&other_exit), &client(), "route-test")
                .with_routes(routes)
        };

        // API 请求的记忆过期了，照常回头先试主路由
        let api = channel().send(|client| client.get(&url)).await.unwrap();
        assert_eq!(api.status(), StatusCode::FORBIDDEN);
        assert_eq!(other_exit_hits.load(Ordering::SeqCst), 1);

        routes.worked("route-test", Route::Fallback, routes.epoch());
        let stream = channel().pinned_to_last_worked_route();
        for _ in 0..2 {
            let segment = stream.send(|client| client.get(&url)).await.unwrap();
            assert!(segment.status().is_success());
        }
        assert_eq!(other_exit_hits.load(Ordering::SeqCst), 1);
        assert_eq!(live_hits.load(Ordering::SeqCst), 2);
        assert!(routes.last_worked_on_fallback("route-test"));
    }

    #[tokio::test]
    async fn stream_channels_keep_their_own_route_when_other_requests_rewrite_the_memory() {
        let (other_exit, other_exit_hits) = mock_server("403 Forbidden").await;
        let (url, live_hits) = mock_server("200 OK").await;
        let routes = isolated_routes();
        routes.worked("route-test", Route::Primary, routes.epoch());
        let stream =
            FallbackHttp::with_fallback(&client(), &routed_through(&other_exit), "route-test")
                .with_routes(routes)
                .pinned_to_last_worked_route();

        // 播放途中，另一次解析或下载经兜底走通，改写了共享记忆
        routes.worked("route-test", Route::Fallback, routes.epoch());
        for _ in 0..2 {
            let segment = stream.send(|client| client.get(&url)).await.unwrap();
            assert!(segment.status().is_success());
        }

        assert_eq!(other_exit_hits.load(Ordering::SeqCst), 0);
        assert_eq!(live_hits.load(Ordering::SeqCst), 2);
        // 取流结果也不写回共享记忆，不会反过来带偏别的直链
        assert!(routes.last_worked_on_fallback("route-test"));
    }

    #[tokio::test]
    async fn a_stream_channel_moves_to_the_route_that_worked_for_it() {
        let (dead_proxy, _reservation) = dead_address();
        let (url, live_hits) = mock_server("200 OK").await;
        let routes = isolated_routes();
        let stream =
            FallbackHttp::with_fallback(&routed_through(&dead_proxy), &client(), "route-test")
                .with_routes(routes)
                .pinned_to_last_worked_route();
        let attempts = AtomicUsize::new(0);

        for _ in 0..2 {
            stream
                .send(|client| {
                    attempts.fetch_add(1, Ordering::SeqCst);
                    client.get(&url)
                })
                .await
                .unwrap();
        }

        // 钉住的主路由连不上，换到兜底后这条流之后直接走兜底
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
        assert_eq!(live_hits.load(Ordering::SeqCst), 2);
        assert!(!routes.prefers_fallback("route-test", Instant::now()));
        assert!(!routes.last_worked_on_fallback("route-test"));
    }

    #[tokio::test]
    async fn every_request_that_gets_through_sets_the_route_media_follows() {
        let (dead_proxy, dead_hits) = black_hole().await;
        let (url, live_hits) = mock_server("200 OK").await;
        let routes = isolated_routes();
        let dead = routed_through(&dead_proxy);
        let url = url.as_str();
        let send = |transport: FallbackHttp| async move {
            transport
                .with_routes(routes)
                .send(|client| client.get(url))
                .await
                .unwrap();
        };

        // 记忆有效期内直接走兜底：没有失败也就不续期记忆，但这次解析出的直链仍要按兜底取流
        routes.remember("route-test", true, routes.epoch(), Instant::now());
        send(FallbackHttp::with_fallback(&dead, &client(), "route-test")).await;
        assert_eq!(dead_hits.load(Ordering::SeqCst), 0);
        assert!(routes.last_worked_on_fallback("route-test"));

        // 没有兜底的通道借用的客户端不属于这套路由，不改结论
        send(FallbackHttp::new(&client(), "route-test")).await;
        assert!(routes.last_worked_on_fallback("route-test"));

        // 记忆过期后主路由重新走通，取流随之回到主路由
        routes.remember("route-test", false, routes.epoch(), Instant::now());
        send(FallbackHttp::with_fallback(&client(), &dead, "route-test")).await;
        assert!(!routes.last_worked_on_fallback("route-test"));
        assert_eq!(dead_hits.load(Ordering::SeqCst), 0);
        assert_eq!(live_hits.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn the_route_media_follows_outlives_the_preference_for_the_fallback() {
        let routes = RouteMemory::default();
        let since = Instant::now();
        let stale = routes.epoch();
        routes.remember("route-test", true, stale, since);
        routes.worked("route-test", Route::Fallback, stale);

        // 过期后 API 回头先试主路由；在那之前预取的直链取流时仍走兜底
        assert!(!routes.prefers_fallback("route-test", since + ROUTE_MEMORY_TTL));
        assert!(routes.last_worked_on_fallback("route-test"));
        routes.worked("route-test", Route::Primary, stale);
        assert!(!routes.last_worked_on_fallback("route-test"));

        routes.worked("route-test", Route::Fallback, stale);
        routes.clear();
        assert!(!routes.last_worked_on_fallback("route-test"));
        // 清空前的代次写不回来
        routes.worked("route-test", Route::Fallback, stale);
        assert!(!routes.last_worked_on_fallback("route-test"));
    }

    #[test]
    fn remembered_routes_expire_and_can_be_forgotten() {
        let routes = RouteMemory::default();
        let since = Instant::now();
        let stale = routes.epoch();
        routes.remember("route-test", true, stale, since);

        assert!(routes.prefers_fallback(
            "route-test",
            since + ROUTE_MEMORY_TTL - Duration::from_secs(1)
        ));
        assert!(!routes.prefers_fallback("route-test", since + ROUTE_MEMORY_TTL));

        routes.clear();
        assert!(!routes.prefers_fallback("route-test", since));
        // 清空前的代次写不回来，也删不掉新代次的结论
        routes.remember("route-test", true, stale, since);
        assert!(!routes.prefers_fallback("route-test", since));
        routes.remember("route-test", true, routes.epoch(), since);
        routes.remember("route-test", false, stale, since);
        assert!(routes.prefers_fallback("route-test", since));
    }

    /// 模拟 hyper 把 h2::Error 包在自己的错误里
    #[derive(Debug)]
    struct Wrapped(Box<dyn std::error::Error + Send + Sync>);

    impl std::fmt::Display for Wrapped {
        fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("wrapped")
        }
    }

    impl std::error::Error for Wrapped {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(self.0.as_ref())
        }
    }

    #[test]
    fn only_cancelled_or_refused_h2_streams_are_transient_resets() {
        for reason in [h2::Reason::REFUSED_STREAM, h2::Reason::CANCEL] {
            assert!(is_transient_h2_stream_reset(&h2::Error::from(reason)));
        }
        for reason in [h2::Reason::PROTOCOL_ERROR, h2::Reason::INTERNAL_ERROR] {
            assert!(!is_transient_h2_stream_reset(&h2::Error::from(reason)));
        }
        let plain = std::io::Error::other("stream was reset: CANCEL");
        assert!(!is_transient_h2_stream_reset(&plain));
    }

    #[test]
    fn stream_resets_are_found_behind_wrapping_errors() {
        let refused = h2::Error::from(h2::Reason::REFUSED_STREAM);
        let nested = Wrapped(Box::new(Wrapped(Box::new(refused))));
        let unrelated = Wrapped(Box::new(std::io::Error::other("unrelated")));

        assert!(is_transient_h2_stream_reset(&nested));
        assert!(!is_transient_h2_stream_reset(&unrelated));
    }

    #[derive(Clone, Copy)]
    enum H2Reset {
        /// 还没回响应头就重置
        BeforeHeaders(h2::Reason),
        /// 回了响应头和一段 body 之后重置
        MidBody(h2::Reason),
        /// 同上，但响应头不带 Content-Length（动态内容的常见形态）
        MidUnsizedBody(h2::Reason),
        /// 不带 Content-Length、正常发完的响应
        UnsizedComplete,
    }

    /// 同一端口：HTTP/2（prior knowledge）请求按 `reset` 重置，HTTP/1.1 请求回一个 JSON
    async fn h2_reset_server(reset: H2Reset) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let h2_hits = Arc::new(AtomicUsize::new(0));
        let h1_hits = Arc::new(AtomicUsize::new(0));
        let counters = (Arc::clone(&h2_hits), Arc::clone(&h1_hits));
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let (h2_counter, h1_counter) = (Arc::clone(&counters.0), Arc::clone(&counters.1));
                tokio::spawn(async move {
                    let mut prefix = [0_u8; 3];
                    loop {
                        match socket.peek(&mut prefix).await {
                            Ok(read) if read >= prefix.len() => break,
                            Ok(0) | Err(_) => return,
                            Ok(_) => tokio::task::yield_now().await,
                        }
                    }
                    if &prefix == b"PRI" {
                        serve_h2_reset(socket, reset, h2_counter).await;
                    } else {
                        h1_counter.fetch_add(1, Ordering::SeqCst);
                        serve_h1_json(socket).await;
                    }
                });
            }
        });
        (format!("http://{address}/song"), h2_hits, h1_hits)
    }

    async fn serve_h2_reset(socket: TcpStream, reset: H2Reset, hits: Arc<AtomicUsize>) {
        let Ok(mut connection) = h2::server::handshake(socket).await else {
            return;
        };
        while let Some(Ok((_request, mut respond))) = connection.accept().await {
            hits.fetch_add(1, Ordering::SeqCst);
            match reset {
                H2Reset::BeforeHeaders(reason) => respond.send_reset(reason),
                H2Reset::MidBody(reason) | H2Reset::MidUnsizedBody(reason) => {
                    let mut response = http::Response::builder();
                    if matches!(reset, H2Reset::MidBody(_)) {
                        response = response.header("content-length", r#"{"ok":true}"#.len());
                    }
                    let Ok(mut body) = respond.send_response(response.body(()).unwrap(), false)
                    else {
                        continue;
                    };
                    let _ = body.send_data(br#"{"ok":"#.to_vec().into(), false);
                    // 先让响应头和第一段 body 发出去，客户端是在读 body 时撞上重置
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        body.send_reset(reason);
                    });
                }
                H2Reset::UnsizedComplete => {
                    let response = http::Response::builder().body(()).unwrap();
                    if let Ok(mut body) = respond.send_response(response, false) {
                        let _ = body.send_data(br#"{"ok":true}"#.to_vec().into(), true);
                    }
                }
            }
        }
    }

    async fn serve_h1_json(mut socket: TcpStream) {
        let mut request = Vec::new();
        let mut buffer = [0_u8; 1024];
        while !request.windows(4).any(|window| window == b"\r\n\r\n") {
            match socket.read(&mut buffer).await {
                Ok(0) | Err(_) => return,
                Ok(read) => request.extend_from_slice(&buffer[..read]),
            }
        }
        let payload = r#"{"ok":true}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.shutdown().await;
    }

    fn h2_transport() -> FallbackHttp {
        let h2 = Client::builder()
            .no_proxy()
            .http2_prior_knowledge()
            .build()
            .unwrap();
        let h1 = Client::builder().no_proxy().http1_only().build().unwrap();
        FallbackHttp::new(&h2, "test").with_http1_retry(&h1, &h1)
    }

    #[tokio::test]
    async fn refused_h2_stream_is_resent_over_http1() {
        let (url, h2_hits, h1_hits) =
            h2_reset_server(H2Reset::BeforeHeaders(h2::Reason::REFUSED_STREAM)).await;

        let body: serde_json::Value = h2_transport()
            .fetch_json(|client| client.get(&url), "test")
            .await
            .unwrap();

        assert_eq!(body["ok"], true);
        // hyper 会先在同一连接上自行重发被拒的流，放弃后才轮到这里改走 HTTP/1.1
        assert!(h2_hits.load(Ordering::SeqCst) >= 1);
        assert_eq!(h1_hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn h2_stream_reset_while_reading_the_body_is_resent_over_http1() {
        let (url, h2_hits, h1_hits) = h2_reset_server(H2Reset::MidBody(h2::Reason::CANCEL)).await;

        let body: serde_json::Value = h2_transport()
            .fetch_json(|client| client.get(&url), "test")
            .await
            .unwrap();

        assert_eq!(body["ok"], true);
        assert_eq!(h2_hits.load(Ordering::SeqCst), 1);
        assert_eq!(h1_hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn unsized_h2_body_cut_short_by_a_reset_is_resent_over_http1() {
        // hyper 把读 body 时的 CANCEL 当成正常结束；没有长度可比，只能从 JSON 没写完看出来
        let (url, h2_hits, h1_hits) =
            h2_reset_server(H2Reset::MidUnsizedBody(h2::Reason::CANCEL)).await;

        let body: serde_json::Value = h2_transport()
            .fetch_json(|client| client.get(&url), "test")
            .await
            .unwrap();

        assert_eq!(body["ok"], true);
        assert_eq!(h2_hits.load(Ordering::SeqCst), 1);
        assert_eq!(h1_hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn complete_unsized_h2_json_is_not_resent() {
        let (url, h2_hits, h1_hits) = h2_reset_server(H2Reset::UnsizedComplete).await;

        let body: serde_json::Value = h2_transport()
            .fetch_json(|client| client.get(&url), "test")
            .await
            .unwrap();

        assert_eq!(body["ok"], true);
        assert_eq!(h2_hits.load(Ordering::SeqCst), 1);
        assert_eq!(h1_hits.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn other_resets_and_plain_sends_are_not_resent_over_http1() {
        // 对齐 Android：其它错误码不重发；没开启的接口走普通 send，也不切 HTTP/1.1
        let (url, _, h1_hits) =
            h2_reset_server(H2Reset::BeforeHeaders(h2::Reason::INTERNAL_ERROR)).await;
        let error = h2_transport()
            .fetch_json::<serde_json::Value>(|client| client.get(&url), "test")
            .await
            .unwrap_err();
        assert!(matches!(error, AppError::Network(_)), "{error}");
        assert_eq!(h1_hits.load(Ordering::SeqCst), 0);

        let (url, _, h1_hits) =
            h2_reset_server(H2Reset::BeforeHeaders(h2::Reason::REFUSED_STREAM)).await;
        let error = h2_transport()
            .send(|client| client.get(&url))
            .await
            .unwrap_err();
        // 真实 reqwest/hyper 错误链里也要能认出重置，否则重发永远不会触发
        assert!(
            is_transient_h2_stream_reset(&error),
            "{}",
            describe_error(&error)
        );
        assert_eq!(h1_hits.load(Ordering::SeqCst), 0);
    }

    /// 两条路由都是 HTTP/2；HTTP/1.1 重发经一个只接连接不回包的代理，必然超时，返回它收到的连接数
    async fn transport_with_stalled_http1() -> (FallbackHttp, Arc<AtomicUsize>) {
        let (stalled, http1_hits) = black_hole().await;
        let h2 = Client::builder()
            .no_proxy()
            .http2_prior_knowledge()
            .build()
            .unwrap();
        let http1 = routed_through(&stalled);
        let transport = FallbackHttp::with_fallback(&h2, &h2, "http1-budget")
            .with_http1_retry(&http1, &http1)
            .with_routes(isolated_routes());
        (transport, http1_hits)
    }

    #[tokio::test]
    async fn both_routes_share_a_single_http1_resend() {
        // 首路由被 CANCEL、改走 HTTP/1.1 又超时，换路后再被 CANCEL 时只换路不再降级
        let (url, h2_hits, _) = h2_reset_server(H2Reset::BeforeHeaders(h2::Reason::CANCEL)).await;
        let (transport, http1_hits) = transport_with_stalled_http1().await;

        let error = transport
            .fetch_json::<serde_json::Value>(|client| client.get(&url), "test")
            .await
            .unwrap_err();

        assert!(matches!(error, AppError::Network(_)), "{error}");
        assert_eq!(h2_hits.load(Ordering::SeqCst), 2, "both routes are tried");
        assert_eq!(http1_hits.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn a_resend_spent_while_sending_is_not_repeated_for_the_body() {
        let (cancelled, _, _) = h2_reset_server(H2Reset::BeforeHeaders(h2::Reason::CANCEL)).await;
        let (cut_short, _, _) = h2_reset_server(H2Reset::MidBody(h2::Reason::CANCEL)).await;
        let (transport, http1_hits) = transport_with_stalled_http1().await;
        let built = AtomicUsize::new(0);

        // 依次是：首路由 HTTP/2、首路由 HTTP/1.1、第二条路由 HTTP/2（读 body 时被重置）
        let error = transport
            .fetch_json::<serde_json::Value>(
                |client| {
                    let url = if built.fetch_add(1, Ordering::SeqCst) < 2 {
                        &cancelled
                    } else {
                        &cut_short
                    };
                    client.get(url)
                },
                "test",
            )
            .await
            .unwrap_err();

        assert!(error.to_string().contains("failed to read body"), "{error}");
        assert_eq!(built.load(Ordering::SeqCst), 3);
        assert_eq!(http1_hits.load(Ordering::SeqCst), 1);
    }

    /// 回一段原始 HTTP 响应；`body` 为 None 时发完响应头就挂着不动
    async fn raw_server(head: String, body: Option<Vec<u8>>) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut buffer = [0_u8; 1024];
            let _ = socket.read(&mut buffer).await;
            let _ = socket.write_all(head.as_bytes()).await;
            match body {
                Some(body) => {
                    let _ = socket.write_all(&body).await;
                    let _ = socket.shutdown().await;
                }
                None => tokio::time::sleep(Duration::from_secs(30)).await,
            }
        });
        address
    }

    async fn parse_from(address: std::net::SocketAddr) -> AppResult<serde_json::Value> {
        let response = client()
            .get(format!("http://{address}"))
            .send()
            .await
            .unwrap();
        parse_json_response(response, "test").await
    }

    /// 经 YouTube 的主机名请求本地服务：上限只作用于 YouTube 的响应
    async fn parse_youtube_from(address: std::net::SocketAddr) -> AppResult<serde_json::Value> {
        let response = Client::builder()
            .no_proxy()
            .resolve("music.youtube.com", address)
            .build()
            .unwrap()
            .get(format!(
                "http://music.youtube.com:{}/youtubei/v1/browse",
                address.port()
            ))
            .send()
            .await
            .unwrap();
        parse_json_response(response, "test").await
    }

    #[test]
    fn only_youtube_text_responses_are_capped() {
        for url in [
            "https://music.youtube.com/youtubei/v1/browse",
            "https://www.youtube.com/youtubei/v1/player",
            "https://youtubei.googleapis.com/youtubei/v1/player",
            "https://accounts.google.com/RotateCookies",
            "https://YOUTUBE.COM./x",
        ] {
            let url = reqwest::Url::parse(url).unwrap();
            assert_eq!(
                success_body_limit(&url),
                Some(MAX_TEXT_RESPONSE_BYTES),
                "{url}"
            );
        }
        for url in [
            "https://music.163.com/weapi/v3/playlist/detail",
            "https://api.bilibili.com/x/web-interface/nav",
            "https://neriplayer.hancat.work/api/rooms",
            "https://notyoutube.com/x",
            "https://youtube.com.example/x",
            "http://127.0.0.1:8080/x",
        ] {
            let url = reqwest::Url::parse(url).unwrap();
            assert_eq!(success_body_limit(&url), None, "{url}");
        }
    }

    #[tokio::test]
    async fn large_responses_from_other_platforms_are_read_in_full() {
        // 网易云超大歌单的完整详情可能超过 8MiB，Android 读这些接口不设限
        let payload = format!("\"{}\"", "a".repeat(MAX_TEXT_RESPONSE_BYTES));
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        let address = raw_server(head, Some(payload.into_bytes())).await;

        let body = parse_from(address).await.unwrap();

        assert_eq!(body.as_str().map(str::len), Some(MAX_TEXT_RESPONSE_BYTES));
    }

    #[tokio::test]
    async fn json_body_at_the_limit_is_accepted() {
        let payload = format!("\"{}\"", "a".repeat(MAX_TEXT_RESPONSE_BYTES - 2));
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        let address = raw_server(head, Some(payload.into_bytes())).await;

        let body = parse_youtube_from(address).await.unwrap();

        assert_eq!(
            body.as_str().map(str::len),
            Some(MAX_TEXT_RESPONSE_BYTES - 2)
        );
    }

    #[tokio::test]
    async fn declared_oversized_json_is_rejected_before_reading() {
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
            MAX_TEXT_RESPONSE_BYTES + 1
        );
        let address = raw_server(head, None).await;

        let error = tokio::time::timeout(Duration::from_secs(5), parse_youtube_from(address))
            .await
            .expect("must not wait for the body")
            .unwrap_err();

        let message = error.to_string();
        assert!(
            message.contains("exceeds") && message.contains("declared"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn undeclared_oversized_json_stops_at_the_limit() {
        let head = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_string();
        let address = raw_server(head, Some(vec![b' '; MAX_TEXT_RESPONSE_BYTES + 1])).await;

        let message = parse_youtube_from(address).await.unwrap_err().to_string();

        assert!(
            message.contains("exceeds") && !message.contains("declared"),
            "{message}"
        );
    }

    #[tokio::test]
    async fn oversized_error_bodies_are_still_summarized() {
        let mut page = b"<html>proxy blocked this request".to_vec();
        page.resize(4 * 1024 * 1024, b' ');
        let head = "HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n".to_string();
        let address = raw_server(head, Some(page)).await;

        let message = parse_from(address).await.unwrap_err().to_string();

        assert!(message.contains("502"), "{message}");
        assert!(message.contains("proxy blocked this request"), "{message}");
    }

    #[tokio::test]
    async fn error_body_filling_the_summary_buffer_is_summarized_without_waiting() {
        // 错误页正好 64KiB，之后连接挂着不动
        let mut page = "<html>proxy blocked this request".to_string();
        page.push_str(&" ".repeat(MAX_ERROR_RESPONSE_BYTES - page.len()));
        let head = format!(
            "HTTP/1.1 502 Bad Gateway\r\nContent-Length: {}\r\n\r\n{page}",
            MAX_ERROR_RESPONSE_BYTES + 1
        );
        let address = raw_server(head, None).await;

        let error = tokio::time::timeout(Duration::from_secs(5), parse_from(address))
            .await
            .expect("must not wait for bytes past the summary buffer")
            .unwrap_err();

        let message = error.to_string();
        assert!(message.contains("502"), "{message}");
        assert!(message.contains("proxy blocked this request"), "{message}");
    }

    #[tokio::test]
    async fn utf8_bom_is_skipped_like_reqwest_text() {
        let payload = "\u{feff}{\"ok\":true}";
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        let address = raw_server(head, Some(payload.as_bytes().to_vec())).await;

        assert_eq!(parse_from(address).await.unwrap()["ok"], true);
    }
}
