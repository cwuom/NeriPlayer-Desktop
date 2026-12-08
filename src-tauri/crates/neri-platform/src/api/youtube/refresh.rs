// YouTube 登录会话主动保鲜: 轻量 InnerTube + Cookie 方案
// 通过加载 music/www 首页回收轮换 Cookie(SIDCC / __Secure-*SIDTS 等), 避免长期空闲掉登录;
// 不模拟完整浏览器, 因此不会与移动端同账号互相挤掉登录(对齐 Android YouTubeAuthAutoRefreshManager)
use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::api::transport::FallbackHttp;
use crate::auth::state::{CookieEntry, YouTubeAuth};
use neri_common::error::{AppError, AppResult};

use super::client::USER_AGENT;
use super::session;

// 常规保鲜冷却: 15 分钟
pub const REFRESH_COOLDOWN_MS: u64 = 15 * 60 * 1000;
// 强制保鲜退避: 90 秒, 用于 401/403 等恢复路径避免请求风暴
pub const FORCE_REFRESH_BACKOFF_MS: u64 = 90_000;
// 连续失败阈值, 达到即触发熔断
pub const MAX_CONSECUTIVE_FAILURES: u32 = 2;
// 熔断持续时间: 30 分钟
pub const CIRCUIT_BREAK_MS: u64 = 30 * 60 * 1000;

const MUSIC_HOME_URL: &str = "https://music.youtube.com/";
const WWW_REFRESH_URL: &str = "https://www.youtube.com/?themeRefresh=1";
/// 页面地址与取 Cookie 时对应的主机
const REFRESH_PAGES: [(&str, &str); 2] = [
    (MUSIC_HOME_URL, "music.youtube.com"),
    (WWW_REFRESH_URL, "www.youtube.com"),
];
/// 网页登录交接前校验会话用的页面（对齐 Android YouTubeWebLoginVerifier 的 music → www 顺序）
const WEB_LOGIN_VERIFY_PAGES: [(&str, &str); 2] = [
    (MUSIC_HOME_URL, "music.youtube.com"),
    ("https://www.youtube.com/", "www.youtube.com"),
];
/// 首页和歌单加载前会等这次保鲜，单页请求必须有总时限
const PAGE_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// 存档随 YouTube 请求发送的是 youtube.com 那套会话值，和 google.com 那套不同；
/// 拿它去 accounts.google.com 轮换只会得到 401（对齐 Android #859）
const ROTATE_COOKIES_URL: &str = "https://accounts.youtube.com/RotateCookies";
const ROTATE_COOKIES_ORIGIN: &str = "https://accounts.youtube.com";
const ROTATE_COOKIES_HOST: &str = "accounts.youtube.com";
const ROTATE_COOKIES_PAYLOAD: &str = "[000,\"-0000000000000000000\"]";
const ROTATION_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const ROTATION_RESPONSE_MAX_BYTES: usize = 8 * 1024 * 1024;
const ROTATED_COOKIE_KEYS: &[&str] = &["__Secure-1PSIDTS", "__Secure-3PSIDTS"];
const ROTATION_REQUEST_COOKIE_KEYS: &[&str] = &[
    "SID",
    "HSID",
    "SSID",
    "APISID",
    "SAPISID",
    "LSID",
    "OSID",
    "__Secure-1PSID",
    "__Secure-3PSID",
    "__Secure-1PAPISID",
    "__Secure-3PAPISID",
    "__Secure-1PSIDTS",
    "__Secure-3PSIDTS",
    "SIDCC",
    "__Secure-1PSIDCC",
    "__Secure-3PSIDCC",
];

pub const ROTATION_MIN_INTERVAL_MS: u64 = 60_000;
pub const ROTATION_DEFAULT_INTERVAL_MS: u64 = 600_000;
/// 强制轮换也要留出间隔，避免失败重试把端点打成请求风暴
pub const ROTATION_FORCE_MIN_INTERVAL_MS: u64 = 10_000;
const ROTATION_REJECTIONS_BEFORE_BACKOFF: u32 = 3;
const ROTATION_MAX_BACKOFF_MS: u64 = 6 * 60 * 60 * 1000;
const ROTATION_MAX_BACKOFF_EXPONENT: u32 = 16;

#[derive(Debug, Clone, Default)]
pub struct YouTubeCookieRotationResult {
    pub updated_auth: Option<YouTubeAuth>,
    pub next_interval_ms: u64,
}

#[derive(Debug)]
pub struct YouTubeCookieRotationGate {
    last_attempt_ms: Option<u64>,
    /// 最近一次轮换请求结束（成功或失败）的时间
    last_checked_ms: Option<u64>,
    next_interval_ms: u64,
    consecutive_rejections: u32,
}

impl Default for YouTubeCookieRotationGate {
    fn default() -> Self {
        Self {
            last_attempt_ms: None,
            last_checked_ms: None,
            next_interval_ms: ROTATION_DEFAULT_INTERVAL_MS,
            consecutive_rejections: 0,
        }
    }
}

/// 设置页展示的后台续期状态（对齐 Android youTubeSessionRenewalSummary）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YouTubeRenewalStatus {
    /// 存档缺少轮换前置条件，后台没法续期
    Incomplete,
    /// 本次启动还没完成过轮换
    Waiting,
    Checked {
        at_ms: u64,
    },
    Failed {
        at_ms: u64,
    },
}

impl YouTubeCookieRotationGate {
    pub fn should_attempt(&self, now_ms: u64, force: bool, has_prerequisites: bool) -> bool {
        if !has_prerequisites {
            return false;
        }
        let retry_interval = self.retry_interval_ms(force);
        // 墙钟回拨时放行，不能一直等到时间追上旧记录
        self.last_attempt_ms
            .is_none_or(|last| now_ms < last || now_ms - last >= retry_interval)
    }

    pub fn record_attempt(&mut self, now_ms: u64) {
        self.last_attempt_ms = Some(now_ms);
    }

    pub fn record_success(&mut self, now_ms: u64, interval_ms: u64) {
        self.last_checked_ms = Some(now_ms);
        self.next_interval_ms = interval_ms.max(ROTATION_MIN_INTERVAL_MS);
        self.consecutive_rejections = 0;
    }

    pub fn record_failure(&mut self, now_ms: u64) {
        self.last_checked_ms = Some(now_ms);
        self.consecutive_rejections = self.consecutive_rejections.saturating_add(1);
    }

    pub fn renewal_status(&self, has_prerequisites: bool) -> YouTubeRenewalStatus {
        if !has_prerequisites {
            return YouTubeRenewalStatus::Incomplete;
        }
        match self.last_checked_ms {
            None => YouTubeRenewalStatus::Waiting,
            Some(at_ms) if self.consecutive_rejections > 0 => {
                YouTubeRenewalStatus::Failed { at_ms }
            }
            Some(at_ms) => YouTubeRenewalStatus::Checked { at_ms },
        }
    }

    fn retry_interval_ms(&self, force: bool) -> u64 {
        // 偶发失败按最小间隔重试，不必再等完整的服务端周期
        let interval = if !force && self.consecutive_rejections == 0 {
            self.next_interval_ms.max(ROTATION_MIN_INTERVAL_MS)
        } else {
            rotation_backoff_ms(self.consecutive_rejections)
        };
        // force 只放宽正常节流，不能绕过已经生效的指数退避
        if force && interval <= ROTATION_MIN_INTERVAL_MS {
            interval.min(ROTATION_FORCE_MIN_INTERVAL_MS)
        } else {
            interval
        }
    }
}

/// 连续被拒时的重试间隔：前几次按抖动处理，之后指数退避并封顶
fn rotation_backoff_ms(consecutive_rejections: u32) -> u64 {
    if consecutive_rejections < ROTATION_REJECTIONS_BEFORE_BACKOFF {
        return ROTATION_MIN_INTERVAL_MS;
    }
    let exponent = (consecutive_rejections - ROTATION_REJECTIONS_BEFORE_BACKOFF + 1)
        .min(ROTATION_MAX_BACKOFF_EXPONENT);
    ROTATION_MIN_INTERVAL_MS
        .saturating_mul(1_u64 << exponent)
        .min(ROTATION_MAX_BACKOFF_MS)
}

/// 会话保鲜闸门: 冷却窗口 + 熔断状态机(纯逻辑, 便于单测与并发去重)
#[derive(Debug, Default)]
pub struct YouTubeRefreshGate {
    last_attempt_ms: Option<u64>,
    /// 预记尝试之前的记录，轮换成功、页面保鲜没真正发起时退回它
    previous_attempt_ms: Option<u64>,
    last_success_ms: Option<u64>,
    consecutive_failures: u32,
    circuit_open_until_ms: Option<u64>,
}

impl YouTubeRefreshGate {
    /// 是否允许发起一次保鲜: 未登录不刷; 熔断期一律不刷(强制也不例外); 其余按冷却窗口
    pub fn should_attempt(&self, now_ms: u64, force: bool, has_login: bool) -> bool {
        if !has_login {
            return false;
        }
        if let Some(until) = self.circuit_open_until_ms {
            if now_ms < until {
                return false;
            }
        }
        match self.last_attempt_ms {
            None => true,
            Some(last) => {
                let cooldown = if force {
                    FORCE_REFRESH_BACKOFF_MS
                } else {
                    REFRESH_COOLDOWN_MS
                };
                now_ms.saturating_sub(last) >= cooldown
            }
        }
    }

    /// 决定发起后立即记录, 使冷却窗口对并发调用生效
    pub fn record_attempt(&mut self, now_ms: u64) {
        self.previous_attempt_ms = self.last_attempt_ms;
        self.last_attempt_ms = Some(now_ms);
    }

    /// 撤回 attempted_at_ms 那次预记的尝试；之后又有新尝试记进来就不动
    fn release_attempt(&mut self, attempted_at_ms: u64) {
        if self.last_attempt_ms == Some(attempted_at_ms) {
            self.last_attempt_ms = self.previous_attempt_ms.take();
        }
    }

    /// 成功后清零失败计数并解除熔断
    pub fn record_success(&mut self, now_ms: u64) {
        self.last_success_ms = Some(now_ms);
        self.consecutive_failures = 0;
        self.circuit_open_until_ms = None;
    }

    /// 失败累计, 达到阈值则打开熔断窗口
    pub fn record_failure(&mut self, now_ms: u64) {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
            self.circuit_open_until_ms = Some(now_ms.saturating_add(CIRCUIT_BREAK_MS));
        }
    }

    pub fn last_success_ms(&self) -> Option<u64> {
        self.last_success_ms
    }
}

/// 一次保鲜要做的事
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionRefreshPlan {
    pub page_refresh: bool,
    pub rotation: bool,
}

/// 决定这次保鲜做什么，并立即记下尝试时间，使冷却对并发调用生效。
/// 会话能走 RotateCookies 时，非强制保鲜只按服务端周期轮换、不抓整页
/// （对齐 Android shouldAttemptRefresh 的 auth_valid）；缺少轮换前置条件的存档没有别的保鲜途径，仍按冷却抓页面
pub fn plan_session_refresh(
    page_gate: &mut YouTubeRefreshGate,
    rotation_gate: &mut YouTubeCookieRotationGate,
    now_ms: u64,
    force: bool,
    can_rotate: bool,
) -> SessionRefreshPlan {
    let page_refresh = (force || !can_rotate) && page_gate.should_attempt(now_ms, force, true);
    if page_refresh {
        page_gate.record_attempt(now_ms);
    }
    let rotation = rotation_gate.should_attempt(now_ms, force, can_rotate);
    if rotation {
        rotation_gate.record_attempt(now_ms);
    }
    SessionRefreshPlan {
        page_refresh,
        rotation,
    }
}

/// 轮换已经换出新会话、跳过页面保鲜时退回计划里预记的页面尝试：Android 只在真正起 WebView 刷页面时
/// 才写 lastAttemptAtMs，没刷成的页面保鲜不该让紧接着的 401 恢复撞上冷却
pub fn skip_planned_page_refresh(
    page_gate: &mut YouTubeRefreshGate,
    plan: SessionRefreshPlan,
    planned_at_ms: u64,
) {
    if plan.page_refresh {
        page_gate.release_attempt(planned_at_ms);
    }
}

/// 换号后新会话不能继承旧账号累积的退避与熔断（对齐 Android resetForAccountChange）
pub fn reset_for_account_change(
    page_gate: &mut YouTubeRefreshGate,
    rotation_gate: &mut YouTubeCookieRotationGate,
) {
    *page_gate = YouTubeRefreshGate::default();
    *rotation_gate = YouTubeCookieRotationGate::default();
}

/// 当前 Unix 毫秒时间
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 按目标主机取那一份会话值并补 SOCS=CAI：不分域拼接会让同名 cookie 出现两次（SID=g; SID=y）
fn page_cookie_header(auth: &YouTubeAuth, host: &str) -> String {
    super::account::build_cookie_header(&super::account::select_cookie_values(&auth.cookies, host))
}

/// 轮换端点在 youtube.com 下，只能用浏览器会发给它的那套 cookie
fn rotation_cookie_values(auth: &YouTubeAuth) -> BTreeMap<String, String> {
    super::account::select_cookie_values(&auth.cookies, ROTATE_COOKIES_HOST)
}

fn build_rotation_cookie_header(cookies: &BTreeMap<String, String>) -> String {
    ROTATION_REQUEST_COOKIE_KEYS
        .iter()
        .filter_map(|key| {
            cookies
                .get(*key)
                .filter(|value| !value.trim().is_empty())
                .map(|value| format!("{key}={value}"))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn rotation_prerequisites_met(cookies: &BTreeMap<String, String>) -> bool {
    let present = |key: &str| {
        cookies
            .get(key)
            .is_some_and(|value| !value.trim().is_empty())
    };
    (present("__Secure-1PSID") || present("__Secure-3PSID"))
        && (present("SAPISID") || present("APISID"))
}

pub fn has_rotation_prerequisites(auth: &YouTubeAuth) -> bool {
    rotation_prerequisites_met(&rotation_cookie_values(auth))
}

fn parse_rotation_interval_ms(body: &str) -> u64 {
    let seconds = regex::Regex::new(r#"\"identity\.hfcr\"\s*,\s*(\d+)"#)
        .ok()
        .and_then(|pattern| pattern.captures(body))
        .and_then(|captures| captures.get(1))
        .and_then(|value| value.as_str().parse::<u64>().ok());
    seconds
        .filter(|seconds| *seconds > 0)
        .map(|seconds| seconds.saturating_mul(1000))
        .unwrap_or(ROTATION_DEFAULT_INTERVAL_MS)
}

fn collect_rotated_cookies(headers: &[String], host: &str) -> Vec<CookieEntry> {
    let mut rotated = Vec::new();
    for cookie in session::parse_set_cookie_headers(headers, host) {
        if !ROTATED_COOKIE_KEYS.iter().any(|key| *key == cookie.name)
            || !session::is_youtube_cookie_domain(&cookie.domain)
        {
            continue;
        }
        // 同名不同域的两份作用域不同，都要交给合并器
        if let Some(existing) = rotated.iter_mut().find(|entry: &&mut CookieEntry| {
            entry.name == cookie.name && entry.domain.eq_ignore_ascii_case(&cookie.domain)
        }) {
            *existing = cookie;
        } else {
            rotated.push(cookie);
        }
    }
    rotated
}

fn rotation_request(
    client: &reqwest::Client,
    endpoint: &str,
    cookie_header: &str,
) -> reqwest::RequestBuilder {
    client
        .post(endpoint)
        .timeout(ROTATION_REQUEST_TIMEOUT)
        .header("Origin", ROTATE_COOKIES_ORIGIN)
        .header("Referer", ROTATE_COOKIES_ORIGIN)
        .header("User-Agent", USER_AGENT)
        .header("Content-Type", "application/json")
        .header("Cookie", cookie_header)
        .body(ROTATE_COOKIES_PAYLOAD)
}

async fn request_rotated_cookies_at(
    http: &FallbackHttp,
    auth: &YouTubeAuth,
    endpoint: &str,
) -> AppResult<(Vec<CookieEntry>, u64)> {
    let cookie_header = build_rotation_cookie_header(&rotation_cookie_values(auth));
    let mut response = http
        .send_once(|client| rotation_request(client, endpoint, &cookie_header))
        .await
        .map_err(|error| AppError::Api(format!("YouTube RotateCookies network: {error}")))?;

    // 共享客户端会跟随重定向：会话失效时被带到登录页，最终仍可能是 200 HTML
    if reqwest::Url::parse(endpoint).ok().as_ref() != Some(response.url()) {
        return Err(AppError::Api("YouTube RotateCookies was redirected".into()));
    }
    let status = response.status();
    if status != reqwest::StatusCode::OK {
        return Err(AppError::Api(format!(
            "YouTube RotateCookies failed: HTTP {status}"
        )));
    }
    let headers: Vec<String> = response
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok().map(str::to_string))
        .collect();
    let host = response.url().host_str().unwrap_or_default().to_string();
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| AppError::Api(format!("YouTube RotateCookies network: {error}")))?
    {
        if body.len().saturating_add(chunk.len()) > ROTATION_RESPONSE_MAX_BYTES {
            return Err(AppError::Api(
                "YouTube RotateCookies response exceeds size limit".into(),
            ));
        }
        body.extend_from_slice(&chunk);
    }

    Ok((
        collect_rotated_cookies(&headers, &host),
        parse_rotation_interval_ms(&String::from_utf8_lossy(&body)),
    ))
}

/// 主动向 accounts.youtube.com 申请 *PSIDTS 轮换，并把新值写回存档里 youtube.com 那套会话
pub async fn rotate_youtube_session(
    http: &FallbackHttp,
    auth: &YouTubeAuth,
) -> AppResult<YouTubeCookieRotationResult> {
    rotate_youtube_session_at(http, auth, ROTATE_COOKIES_URL).await
}

async fn rotate_youtube_session_at(
    http: &FallbackHttp,
    auth: &YouTubeAuth,
    endpoint: &str,
) -> AppResult<YouTubeCookieRotationResult> {
    if !has_rotation_prerequisites(auth) {
        return Ok(YouTubeCookieRotationResult {
            updated_auth: None,
            next_interval_ms: ROTATION_DEFAULT_INTERVAL_MS,
        });
    }

    let (rotated, next_interval_ms) = request_rotated_cookies_at(http, auth, endpoint).await?;
    if rotated.is_empty() {
        return Ok(YouTubeCookieRotationResult {
            updated_auth: None,
            next_interval_ms,
        });
    }

    let updated = session::merge_rotated_youtube_cookies(auth, &rotated);
    Ok(YouTubeCookieRotationResult {
        updated_auth: session::youtube_auth_changed(auth, &updated).then_some(updated),
        next_interval_ms,
    })
}

/// 解析页面登录信号: Some(true)=已登录, Some(false)=游客, None=无法判断
pub fn html_session_logged_in(html: &str) -> Option<bool> {
    let mut logged_in = None;
    if let Ok(pattern) = regex::Regex::new(r#""LOGGED_IN"\s*:\s*(true|false)"#) {
        for captures in pattern.captures_iter(html) {
            let value = captures
                .get(1)
                .is_some_and(|value| value.as_str() == "true");
            logged_in = Some(logged_in.unwrap_or(false) || value);
        }
    }
    // 游客页也可能带空的会话 id 字段，只有非空值才算登录信号（对齐 Android hasLiveSessionSignal）
    let has_session_id =
        regex::Regex::new(r#""(?:DELEGATED_SESSION_ID|USER_SESSION_ID)"\s*:\s*"([^"]*)""#)
            .ok()
            .is_some_and(|pattern| {
                pattern.captures_iter(html).any(|captures| {
                    captures
                        .get(1)
                        .is_some_and(|value| !value.as_str().trim().is_empty())
                })
            });
    if has_session_id {
        return Some(true);
    }
    logged_in
}

fn page_request(
    client: &reqwest::Client,
    url: &str,
    cookie_header: &str,
    auth_user: Option<&str>,
) -> reqwest::RequestBuilder {
    let request = client
        .get(url)
        .timeout(PAGE_REQUEST_TIMEOUT)
        .header("User-Agent", USER_AGENT)
        .header(
            "Accept-Language",
            super::account::preferred_accept_language(),
        )
        .header("Cookie", cookie_header);
    super::account::apply_auth_user(request, auth_user)
}

async fn fetch_with_cookies(
    http: &FallbackHttp,
    url: &str,
    cookie_header: &str,
    auth_user: Option<&str>,
) -> AppResult<(Vec<CookieEntry>, String)> {
    let resp = http
        .send(|client| page_request(client, url, cookie_header, auth_user))
        .await
        .map_err(|e| AppError::Api(format!("youtube refresh network: {e}")))?;

    let set_cookie: Vec<String> = resp
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok().map(str::to_string))
        .collect();
    let observed =
        session::parse_set_cookie_headers(&set_cookie, resp.url().host_str().unwrap_or_default());
    // 登录信号只认成功响应：503 之类的错误页即便带 LOGGED_IN:false 也不算明确的游客页
    let body = if resp.status().is_success() {
        resp.text().await.unwrap_or_default()
    } else {
        String::new()
    };
    Ok((observed, body))
}

/// 主动保鲜一次: 加载 music/www 首页, 回收 Set-Cookie 并按身份安全合并
/// 返回 Some(新会话)=cookie 有更新且身份一致; None=无变化;
/// Err=网络失败或明确游客态(交由调用方计入失败, 触发熔断; 但绝不清除本地登录)
pub async fn refresh_youtube_session(
    http: &FallbackHttp,
    auth: &YouTubeAuth,
) -> AppResult<Option<YouTubeAuth>> {
    refresh_youtube_session_pages(http, auth, &REFRESH_PAGES).await
}

async fn refresh_youtube_session_pages(
    http: &FallbackHttp,
    auth: &YouTubeAuth,
    pages: &[(&str, &str)],
) -> AppResult<Option<YouTubeAuth>> {
    if !auth.has_login() {
        return Ok(None);
    }

    let mut observed = Vec::new();
    let mut saw_logged_in = false;
    let mut saw_guest = false;
    let mut network_ok = false;

    for (url, host) in pages {
        let cookie_header = page_cookie_header(auth, host);
        match fetch_with_cookies(http, url, &cookie_header, auth.selected_auth_user()).await {
            Ok((cookies, body)) => {
                network_ok = true;
                observed.extend(cookies);
                match html_session_logged_in(&body) {
                    Some(true) => saw_logged_in = true,
                    Some(false) => saw_guest = true,
                    None => {}
                }
            }
            Err(e) => {
                log::warn!(target: "youtube-refresh", "load {url} failed: {e}");
            }
        }
    }

    if !network_ok {
        return Err(AppError::Api("youtube refresh network unreachable".into()));
    }

    // 明确游客态且无任何已登录信号: 拒绝合并, 避免用游客 cookie 冲掉完整登录
    if saw_guest && !saw_logged_in {
        return Err(AppError::Api(
            "youtube refresh saw a signed-out session".into(),
        ));
    }

    if observed.is_empty() {
        return Ok(None);
    }

    let merged = session::merge_youtube_auth_cookies(auth, &observed);
    if session::youtube_auth_changed(auth, &merged) {
        Ok(Some(merged))
    } else {
        Ok(None)
    }
}

/// 网页登录交接前服务端看到的会话状态
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WebLoginVerification {
    /// Some(true)=页面确认已登录，Some(false)=页面明确是游客，None=没拿到可判断的页面
    pub logged_in: Option<bool>,
    pub session_index: Option<String>,
}

/// 用候选 Cookie 依次加载 music/www 首页，任一页面出现实时会话信号即确认（对齐 Android YouTubeWebLoginVerifier）
pub async fn verify_web_login(http: &FallbackHttp, auth: &YouTubeAuth) -> WebLoginVerification {
    verify_web_login_pages(http, auth, &WEB_LOGIN_VERIFY_PAGES).await
}

async fn verify_web_login_pages(
    http: &FallbackHttp,
    auth: &YouTubeAuth,
    pages: &[(&str, &str)],
) -> WebLoginVerification {
    let mut observed = WebLoginVerification::default();
    for (url, host) in pages {
        let cookie_header = page_cookie_header(auth, host);
        let body = match fetch_with_cookies(http, url, &cookie_header, auth.selected_auth_user())
            .await
        {
            Ok((_, body)) => body,
            Err(error) => {
                log::warn!(target: "youtube-refresh", "verify login page {url} failed: {error}");
                continue;
            }
        };
        let state = WebLoginVerification {
            logged_in: html_session_logged_in(&body),
            session_index: super::account::first_bootstrap_number(&body, &["SESSION_INDEX"]),
        };
        if state.logged_in == Some(true) {
            return state;
        }
        // 没有信号的页面不能盖掉前一页明确的游客结论
        if state.logged_in.is_some() || observed.logged_in.is_none() {
            observed = state;
        }
    }
    observed
}

#[cfg(test)]
mod tests {
    use super::super::test_http::{http_response, serve, test_transport};
    use super::*;

    const MIN: u64 = 60 * 1000;

    #[test]
    fn skips_when_not_logged_in() {
        let gate = YouTubeRefreshGate::default();
        assert!(!gate.should_attempt(0, false, false));
        assert!(!gate.should_attempt(0, true, false));
    }

    #[test]
    fn first_attempt_allowed_then_cooldown() {
        let mut gate = YouTubeRefreshGate::default();
        assert!(gate.should_attempt(0, false, true));
        gate.record_attempt(0);
        // 冷却窗口内被拒
        assert!(!gate.should_attempt(MIN, false, true));
        assert!(!gate.should_attempt(REFRESH_COOLDOWN_MS - 1, false, true));
        // 冷却到期后放行
        assert!(gate.should_attempt(REFRESH_COOLDOWN_MS, false, true));
    }

    #[test]
    fn force_uses_shorter_backoff() {
        let mut gate = YouTubeRefreshGate::default();
        gate.record_attempt(0);
        // 常规冷却仍在, 但强制退避已过
        assert!(!gate.should_attempt(FORCE_REFRESH_BACKOFF_MS, false, true));
        assert!(gate.should_attempt(FORCE_REFRESH_BACKOFF_MS, true, true));
        assert!(!gate.should_attempt(FORCE_REFRESH_BACKOFF_MS - 1, true, true));
    }

    #[test]
    fn circuit_breaker_opens_after_threshold_failures() {
        let mut gate = YouTubeRefreshGate::default();
        gate.record_attempt(0);
        gate.record_failure(0);
        // 未达阈值仍可按冷却重试
        assert!(gate.should_attempt(REFRESH_COOLDOWN_MS, false, true));
        gate.record_attempt(REFRESH_COOLDOWN_MS);
        gate.record_failure(REFRESH_COOLDOWN_MS);
        // 达阈值后熔断: 即便强制也不放行
        let after = REFRESH_COOLDOWN_MS + 1;
        assert!(!gate.should_attempt(after, false, true));
        assert!(!gate.should_attempt(after, true, true));
        // 熔断到期后恢复
        let recovered = REFRESH_COOLDOWN_MS + CIRCUIT_BREAK_MS;
        assert!(gate.should_attempt(recovered, true, true));
    }

    #[test]
    fn success_resets_failures_and_circuit() {
        let mut gate = YouTubeRefreshGate::default();
        gate.record_failure(0);
        gate.record_failure(0);
        assert!(!gate.should_attempt(1, true, true));
        gate.record_success(CIRCUIT_BREAK_MS + 1);
        // 成功清零后, 只受冷却约束
        assert!(gate.should_attempt(CIRCUIT_BREAK_MS + 1 + REFRESH_COOLDOWN_MS, false, true));
    }

    #[test]
    fn healthy_session_rotates_on_schedule_without_loading_pages() {
        let mut pages = YouTubeRefreshGate::default();
        let mut rotation = YouTubeCookieRotationGate::default();
        assert_eq!(
            plan_session_refresh(&mut pages, &mut rotation, 0, false, true),
            SessionRefreshPlan {
                page_refresh: false,
                rotation: true,
            }
        );
        // 两次轮换之间什么都不做，页面冷却也不被占用
        assert_eq!(
            plan_session_refresh(&mut pages, &mut rotation, MIN, false, true),
            SessionRefreshPlan::default()
        );
        assert!(pages.should_attempt(MIN, false, true));
        assert!(
            plan_session_refresh(
                &mut pages,
                &mut rotation,
                ROTATION_DEFAULT_INTERVAL_MS,
                false,
                true
            )
            .rotation
        );
    }

    #[test]
    fn forced_or_unrotatable_sessions_still_load_pages() {
        let mut pages = YouTubeRefreshGate::default();
        let mut rotation = YouTubeCookieRotationGate::default();
        assert_eq!(
            plan_session_refresh(&mut pages, &mut rotation, 0, true, true),
            SessionRefreshPlan {
                page_refresh: true,
                rotation: true,
            }
        );
        // 强制保鲜仍受页面退避约束
        assert!(!plan_session_refresh(&mut pages, &mut rotation, MIN, true, true).page_refresh);

        let mut pages = YouTubeRefreshGate::default();
        let mut rotation = YouTubeCookieRotationGate::default();
        assert_eq!(
            plan_session_refresh(&mut pages, &mut rotation, 0, false, false),
            SessionRefreshPlan {
                page_refresh: true,
                rotation: false,
            }
        );
        assert!(!plan_session_refresh(&mut pages, &mut rotation, MIN, false, false).page_refresh);
        assert!(
            plan_session_refresh(&mut pages, &mut rotation, REFRESH_COOLDOWN_MS, false, false)
                .page_refresh
        );
    }

    #[test]
    fn a_page_refresh_skipped_after_a_successful_rotation_does_not_hold_the_cooldown() {
        let mut pages = YouTubeRefreshGate::default();
        let mut rotation = YouTubeCookieRotationGate::default();
        let plan = plan_session_refresh(&mut pages, &mut rotation, 0, true, true);
        assert!(plan.page_refresh && plan.rotation);
        assert!(!pages.should_attempt(MIN, true, true));

        skip_planned_page_refresh(&mut pages, plan, 0);
        // 轮换刚成功、页面没刷过：紧接着的 401 恢复仍可立即抓页面
        assert!(pages.should_attempt(MIN, true, true));
        assert!(plan_session_refresh(&mut pages, &mut rotation, MIN, true, true).page_refresh);

        // 真正刷过的页面保留冷却，撤回只认自己那次预记
        let mut pages = YouTubeRefreshGate::default();
        pages.record_attempt(0);
        let mut rotation = YouTubeCookieRotationGate::default();
        let plan = plan_session_refresh(
            &mut pages,
            &mut rotation,
            FORCE_REFRESH_BACKOFF_MS,
            true,
            true,
        );
        assert!(plan.page_refresh);
        skip_planned_page_refresh(&mut pages, plan, FORCE_REFRESH_BACKOFF_MS);
        assert!(!pages.should_attempt(FORCE_REFRESH_BACKOFF_MS - 1, true, true));
        assert!(pages.should_attempt(FORCE_REFRESH_BACKOFF_MS, true, true));

        let mut pages = YouTubeRefreshGate::default();
        pages.record_attempt(5);
        pages.release_attempt(4);
        assert!(!pages.should_attempt(6, true, true));
        // 没计划页面保鲜时什么都不撤
        skip_planned_page_refresh(&mut pages, SessionRefreshPlan::default(), 5);
        assert!(!pages.should_attempt(6, true, true));
    }

    #[test]
    fn account_change_drops_the_previous_account_backoff_and_circuit() {
        let mut pages = YouTubeRefreshGate::default();
        let mut rotation = YouTubeCookieRotationGate::default();
        pages.record_attempt(0);
        pages.record_failure(0);
        pages.record_failure(0);
        rotation.record_attempt(0);
        for _ in 0..10 {
            rotation.record_failure(0);
        }
        assert!(!pages.should_attempt(1, true, true));
        assert!(!rotation.should_attempt(1, true, true));

        reset_for_account_change(&mut pages, &mut rotation);

        assert!(pages.should_attempt(1, false, true));
        assert!(rotation.should_attempt(1, false, true));
    }

    #[test]
    fn page_requests_are_bounded_and_carry_the_account_index() {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let request = page_request(&client, MUSIC_HOME_URL, "SID=v", Some("2"))
            .build()
            .unwrap();
        assert_eq!(request.timeout(), Some(&PAGE_REQUEST_TIMEOUT));
        assert_eq!(request.headers().get("X-Goog-AuthUser").unwrap(), "2");
        assert_eq!(request.headers().get("Cookie").unwrap(), "SID=v");
    }

    #[test]
    fn logged_in_signal_detection() {
        assert_eq!(
            html_session_logged_in(r#"ytcfg.set({"LOGGED_IN":true});"#),
            Some(true)
        );
        assert_eq!(html_session_logged_in(r#"{"LOGGED_IN": true}"#), Some(true));
        assert_eq!(
            html_session_logged_in(r#"{"LOGGED_IN":false}"#),
            Some(false)
        );
        assert_eq!(
            html_session_logged_in(r#"{"DELEGATED_SESSION_ID":"abc"}"#),
            Some(true)
        );
        assert_eq!(html_session_logged_in("no signal here"), None);
        assert_eq!(
            html_session_logged_in(r#"{"LOGGED_IN" : true}"#),
            Some(true)
        );
        assert_eq!(
            html_session_logged_in(r#"{"LOGGED_IN":false,"USER_SESSION_ID":"123"}"#),
            Some(true)
        );
    }

    #[test]
    fn empty_session_ids_are_not_a_login_signal() {
        assert_eq!(
            html_session_logged_in(
                r#"{"USER_SESSION_ID":"","DELEGATED_SESSION_ID":" ","LOGGED_IN":false}"#
            ),
            Some(false)
        );
        assert_eq!(
            html_session_logged_in(r#"{"DELEGATED_SESSION_ID":"","USER_SESSION_ID":""}"#),
            None
        );
    }

    #[test]
    fn rotation_gate_uses_server_interval_and_force_minimum() {
        let mut gate = YouTubeCookieRotationGate::default();
        assert!(gate.should_attempt(0, false, true));
        gate.record_attempt(0);
        assert!(!gate.should_attempt(ROTATION_DEFAULT_INTERVAL_MS - 1, false, true));
        assert!(gate.should_attempt(ROTATION_DEFAULT_INTERVAL_MS, false, true));

        gate.record_attempt(ROTATION_DEFAULT_INTERVAL_MS);
        assert!(!gate.should_attempt(
            ROTATION_DEFAULT_INTERVAL_MS + ROTATION_FORCE_MIN_INTERVAL_MS - 1,
            true,
            true,
        ));
        assert!(gate.should_attempt(
            ROTATION_DEFAULT_INTERVAL_MS + ROTATION_FORCE_MIN_INTERVAL_MS,
            true,
            true,
        ));
    }

    #[test]
    fn rotation_gate_retries_at_the_minimum_interval_while_failures_look_like_noise() {
        for rejections in 1..ROTATION_REJECTIONS_BEFORE_BACKOFF {
            let mut gate = YouTubeCookieRotationGate::default();
            gate.record_success(0, 900_000);
            gate.record_attempt(1_000);
            for _ in 0..rejections {
                gate.record_failure(1_000);
            }
            assert!(!gate.should_attempt(1_000 + ROTATION_MIN_INTERVAL_MS - 1, false, true));
            assert!(gate.should_attempt(1_000 + ROTATION_MIN_INTERVAL_MS, false, true));
        }
        for rejections in 0..ROTATION_REJECTIONS_BEFORE_BACKOFF {
            assert_eq!(rotation_backoff_ms(rejections), ROTATION_MIN_INTERVAL_MS);
        }
    }

    #[test]
    fn rotation_backoff_grows_exponentially_and_stays_capped() {
        assert_eq!(
            rotation_backoff_ms(ROTATION_REJECTIONS_BEFORE_BACKOFF),
            ROTATION_MIN_INTERVAL_MS * 2
        );
        assert_eq!(
            rotation_backoff_ms(ROTATION_REJECTIONS_BEFORE_BACKOFF + 1),
            ROTATION_MIN_INTERVAL_MS * 4
        );
        assert_eq!(
            rotation_backoff_ms(ROTATION_REJECTIONS_BEFORE_BACKOFF + 2),
            ROTATION_MIN_INTERVAL_MS * 8
        );
        assert_eq!(rotation_backoff_ms(100), ROTATION_MAX_BACKOFF_MS);
        assert_eq!(rotation_backoff_ms(u32::MAX), ROTATION_MAX_BACKOFF_MS);
    }

    #[test]
    fn forced_rotation_does_not_bypass_exponential_backoff() {
        let mut gate = YouTubeCookieRotationGate::default();
        gate.record_attempt(1_000);
        for _ in 0..ROTATION_REJECTIONS_BEFORE_BACKOFF {
            gate.record_failure(1_000);
        }
        let backoff = rotation_backoff_ms(ROTATION_REJECTIONS_BEFORE_BACKOFF);
        assert!(!gate.should_attempt(1_000 + backoff - 1, true, true));
        assert!(gate.should_attempt(1_000 + backoff, true, true));

        gate.record_success(1_000, ROTATION_DEFAULT_INTERVAL_MS);
        assert!(gate.should_attempt(1_000 + ROTATION_FORCE_MIN_INTERVAL_MS, true, true));
    }

    #[test]
    fn renewal_status_reports_the_last_finished_rotation() {
        let mut gate = YouTubeCookieRotationGate::default();
        assert_eq!(gate.renewal_status(false), YouTubeRenewalStatus::Incomplete);
        assert_eq!(gate.renewal_status(true), YouTubeRenewalStatus::Waiting);
        // 请求还没结束时不能提前报成功
        gate.record_attempt(1_000);
        assert_eq!(gate.renewal_status(true), YouTubeRenewalStatus::Waiting);

        gate.record_failure(2_000);
        assert_eq!(
            gate.renewal_status(true),
            YouTubeRenewalStatus::Failed { at_ms: 2_000 }
        );
        gate.record_success(3_000, ROTATION_DEFAULT_INTERVAL_MS);
        assert_eq!(
            gate.renewal_status(true),
            YouTubeRenewalStatus::Checked { at_ms: 3_000 }
        );
        assert_eq!(gate.renewal_status(false), YouTubeRenewalStatus::Incomplete);

        reset_for_account_change(&mut YouTubeRefreshGate::default(), &mut gate);
        assert_eq!(gate.renewal_status(true), YouTubeRenewalStatus::Waiting);
    }

    #[test]
    fn rotation_gate_allows_the_first_attempt_and_a_clock_rollback() {
        let mut gate = YouTubeCookieRotationGate::default();
        assert!(gate.should_attempt(1_000, false, true));
        gate.record_attempt(90_000);
        assert!(gate.should_attempt(1_000, false, true));
        assert!(!gate.should_attempt(90_000 + 30_000, false, true));
        assert!(!gate.should_attempt(1_000, false, false));
    }

    #[test]
    fn rotation_parser_keeps_only_fresh_sidts_values() {
        let headers = vec![
            "__Secure-1PSIDTS=fresh-1; Domain=.youtube.com; Path=/".into(),
            "__Secure-3PSIDTS=; Max-Age=0; Domain=.youtube.com; Path=/".into(),
            "SIDCC=ignored; Domain=.youtube.com; Path=/".into(),
        ];
        let rotated = collect_rotated_cookies(&headers, "accounts.youtube.com");

        assert_eq!(rotated.len(), 1);
        assert_eq!(rotated[0].name, "__Secure-1PSIDTS");
        assert_eq!(rotated[0].value, "fresh-1");
        assert_eq!(
            parse_rotation_interval_ms(r#")]'[["identity.hfcr",600]]"#),
            ROTATION_DEFAULT_INTERVAL_MS
        );
        assert_eq!(
            parse_rotation_interval_ms(r#")]'[["identity.hfcr",900]]"#),
            900_000
        );
    }

    #[test]
    fn rotation_requires_primary_and_binding_cookies() {
        let auth = YouTubeAuth {
            cookies: vec![CookieEntry {
                name: "SAPISID".into(),
                value: "binding".into(),
                domain: ".google.com".into(),
            }],
            nickname: None,
            avatar_url: None,
            auth_user: None,
        };
        assert!(!has_rotation_prerequisites(&auth));
    }

    fn entry(name: &str, value: &str, domain: &str) -> CookieEntry {
        CookieEntry {
            name: name.into(),
            value: value.into(),
            domain: domain.into(),
        }
    }

    fn values(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    /// 网页登录存档同时有两套同名会话，google.com 那套不该出现在 YouTube 请求里
    fn dual_domain_auth() -> YouTubeAuth {
        YouTubeAuth {
            cookies: vec![
                entry("SAPISID", "binding-google", ".google.com"),
                entry("SAPISID", "binding-youtube", ".youtube.com"),
                entry("SID", "sid-google", ".google.com"),
                entry("SID", "sid-youtube", ".youtube.com"),
                entry("LSID", "accounts-only", "accounts.google.com"),
                entry("__Secure-1PSID", "primary-google", ".google.com"),
                entry("__Secure-1PSID", "primary-youtube", ".youtube.com"),
                entry("__Secure-1PSIDTS", "sidts-google", ".google.com"),
                entry("__Secure-1PSIDTS", "sidts-youtube", ".youtube.com"),
                entry("VISITOR_INFO1_LIVE", "visitor", ".youtube.com"),
            ],
            nickname: Some("saved".into()),
            avatar_url: None,
            auth_user: Some("2".into()),
        }
    }

    #[test]
    fn rotation_prerequisites_only_count_the_youtube_session() {
        let full = values(&[
            ("__Secure-1PSID", "1psid-value"),
            ("__Secure-3PSID", "3psid-value"),
            ("SAPISID", "sapisid-value"),
            ("APISID", "apisid-value"),
        ]);
        assert!(rotation_prerequisites_met(&full));
        assert!(!rotation_prerequisites_met(&values(&[(
            "__Secure-1PSID",
            "1psid-value"
        )])));
        assert!(!rotation_prerequisites_met(&values(&[(
            "SAPISID",
            "sapisid-value"
        )])));
        assert!(!rotation_prerequisites_met(&BTreeMap::new()));
        assert!(!rotation_prerequisites_met(&values(&[
            ("__Secure-1PSID", ""),
            ("SAPISID", "sapisid-value"),
        ])));

        // 只剩 google.com 那套时轮换必然被拒，不该发起
        let mut google_only = dual_domain_auth();
        google_only
            .cookies
            .retain(|cookie| cookie.domain == ".google.com");
        assert!(!has_rotation_prerequisites(&google_only));
        assert!(has_rotation_prerequisites(&dual_domain_auth()));
    }

    #[test]
    fn rotation_cookie_header_uses_a_stable_order_and_skips_blanks() {
        let header = build_rotation_cookie_header(&values(&[
            ("SAPISID", "sapisid-value"),
            ("__Secure-1PSID", "1psid-value"),
            ("VISITOR_INFO1_LIVE", "visitor-value"),
            ("HSID", ""),
        ]));
        assert_eq!(header, "SAPISID=sapisid-value; __Secure-1PSID=1psid-value");

        assert_eq!(
            build_rotation_cookie_header(&rotation_cookie_values(&dual_domain_auth())),
            "SID=sid-youtube; SAPISID=binding-youtube; __Secure-1PSID=primary-youtube; __Secure-1PSIDTS=sidts-youtube"
        );
    }

    #[test]
    fn rotation_targets_the_youtube_accounts_host_with_a_bounded_request() {
        assert_eq!(
            ROTATE_COOKIES_URL,
            "https://accounts.youtube.com/RotateCookies"
        );
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let request = rotation_request(&client, ROTATE_COOKIES_URL, "SID=v")
            .build()
            .unwrap();

        assert_eq!(request.url().as_str(), ROTATE_COOKIES_URL);
        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(request.timeout(), Some(&ROTATION_REQUEST_TIMEOUT));
        for header in ["Origin", "Referer"] {
            assert_eq!(
                request.headers().get(header).unwrap(),
                "https://accounts.youtube.com"
            );
        }
        assert_eq!(request.headers().get("Cookie").unwrap(), "SID=v");
    }

    #[tokio::test]
    async fn rotation_sends_youtube_values_and_writes_back_only_the_youtube_copy() {
        let (origin, server) = serve(vec![http_response(
            "200 OK",
            &[
                "Set-Cookie: __Secure-1PSIDTS=rotated; Domain=.youtube.com; Path=/; Secure; HttpOnly",
                "Set-Cookie: __Secure-3PSIDTS=; Max-Age=0; Domain=.youtube.com; Path=/",
            ],
            ")]}'[[\"identity.hfcr\",900],[\"di\",9]]",
        )])
        .await;
        let endpoint = format!("{origin}/RotateCookies");
        let auth = dual_domain_auth();

        let result = rotate_youtube_session_at(&test_transport(), &auth, &endpoint)
            .await
            .unwrap();

        let request = server.await.unwrap().remove(0);
        let request_lower = request.to_ascii_lowercase();
        assert!(request.contains(ROTATE_COOKIES_PAYLOAD));
        assert!(request_lower.contains("origin: https://accounts.youtube.com\r\n"));
        assert!(request_lower.contains("referer: https://accounts.youtube.com\r\n"));
        assert!(request.contains("SAPISID=binding-youtube"));
        assert!(request.contains("__Secure-1PSID=primary-youtube"));
        assert!(!request.contains("google"));
        assert!(!request.contains("accounts-only"));

        assert_eq!(result.next_interval_ms, 900_000);
        let updated = result
            .updated_auth
            .expect("rotation should update the session");
        assert!(updated.has_login());
        let token = |domain: &str| {
            updated
                .cookies
                .iter()
                .find(|cookie| cookie.name == "__Secure-1PSIDTS" && cookie.domain == domain)
                .map(|cookie| cookie.value.as_str())
        };
        assert_eq!(token(".youtube.com"), Some("rotated"));
        assert_eq!(token(".google.com"), Some("sidts-google"));
        assert_eq!(
            super::super::account::select_cookie_values(&updated.cookies, "music.youtube.com")
                .get("__Secure-1PSIDTS")
                .map(String::as_str),
            Some("rotated")
        );
    }

    #[tokio::test]
    async fn rotation_redirects_and_non_200_answers_are_failures() {
        let (origin, server) = serve(vec![
            http_response("302 Found", &["Location: /ServiceLogin"], ""),
            http_response(
                "200 OK",
                &["Set-Cookie: __Secure-1PSIDTS=login-page; Domain=.youtube.com"],
                "<html>sign in</html>",
            ),
            http_response(
                "204 No Content",
                &["Set-Cookie: __Secure-1PSIDTS=no-content; Domain=.youtube.com"],
                "",
            ),
            http_response("401 Unauthorized", &[], ""),
        ])
        .await;
        let endpoint = format!("{origin}/RotateCookies");
        let auth = dual_domain_auth();
        let transport = test_transport();

        for _ in 0..3 {
            assert!(rotate_youtube_session_at(&transport, &auth, &endpoint)
                .await
                .is_err());
        }
        assert_eq!(server.await.unwrap().len(), 4);
    }

    #[tokio::test]
    async fn page_refresh_sends_one_value_per_cookie_and_keeps_both_domain_copies() {
        let page = |set_cookie: &str| {
            http_response(
                "200 OK",
                &[set_cookie],
                r#"<script>ytcfg.set({"LOGGED_IN":true,"USER_SESSION_ID":"123"});</script>"#,
            )
        };
        let (origin, server) = serve(vec![
            page("Set-Cookie: SIDCC=music-page; Domain=.youtube.com; Path=/"),
            page("Set-Cookie: SID=EXPIRED; Domain=.youtube.com; Expires=Mon, 01-Jan-1990 00:00:00 GMT"),
        ])
        .await;
        let music = format!("{origin}/");
        let www = format!("{origin}/?themeRefresh=1");
        let auth = dual_domain_auth();

        let updated = refresh_youtube_session_pages(
            &test_transport(),
            &auth,
            &[(&music, "music.youtube.com"), (&www, "www.youtube.com")],
        )
        .await
        .unwrap()
        .expect("SIDCC should be adopted");

        for request in server.await.unwrap() {
            let cookie_line = request
                .lines()
                .find(|line| line.to_ascii_lowercase().starts_with("cookie:"))
                .unwrap()
                .to_string();
            let pairs: Vec<(&str, &str)> = cookie_line["cookie:".len()..]
                .split(';')
                .filter_map(|pair| pair.trim().split_once('='))
                .collect();
            let names: std::collections::HashSet<_> = pairs.iter().map(|(name, _)| *name).collect();
            assert_eq!(names.len(), pairs.len(), "{cookie_line}");
            assert!(pairs.contains(&("SID", "sid-youtube")));
            assert!(pairs.contains(&("SOCS", "CAI")));
            assert!(!cookie_line.contains("google"));
            assert!(request
                .to_ascii_lowercase()
                .contains("x-goog-authuser: 2\r\n"));
            assert!(request.lines().next().unwrap().contains("authuser=2"));
        }
        assert!(updated.has_login());
        for (name, domain, value) in [
            ("SIDCC", ".youtube.com", "music-page"),
            ("SID", ".youtube.com", "sid-youtube"),
            ("SID", ".google.com", "sid-google"),
            ("SAPISID", ".google.com", "binding-google"),
            ("SAPISID", ".youtube.com", "binding-youtube"),
        ] {
            assert!(
                updated.cookies.iter().any(|cookie| cookie.name == name
                    && cookie.domain == domain
                    && cookie.value == value),
                "{name} at {domain}"
            );
        }
    }

    fn html_page(config: &str) -> String {
        http_response(
            "200 OK",
            &[],
            &format!("<script>ytcfg.set({{{config}}});</script>"),
        )
    }

    #[tokio::test]
    async fn web_login_is_confirmed_by_the_first_page_with_a_live_session() {
        let (origin, server) = serve(vec![
            html_page(r#""LOGGED_IN":false,"SESSION_INDEX":"0""#),
            html_page(r#""LOGGED_IN":true,"SESSION_INDEX":"1","USER_SESSION_ID":"42""#),
        ])
        .await;
        let music = format!("{origin}/music");
        let www = format!("{origin}/www");
        let auth = dual_domain_auth();

        let verification = verify_web_login_pages(
            &test_transport(),
            &auth,
            &[(&music, "music.youtube.com"), (&www, "www.youtube.com")],
        )
        .await;

        assert_eq!(
            verification,
            WebLoginVerification {
                logged_in: Some(true),
                session_index: Some("1".into()),
            }
        );
        let requests = server.await.unwrap();
        assert!(requests[0].starts_with("GET /music?authuser=2 "));
        assert!(requests.iter().all(|request| !request.contains("google")));
    }

    #[tokio::test]
    async fn web_login_verification_keeps_an_explicit_guest_page_over_a_blank_one() {
        let (origin, server) = serve(vec![
            html_page(r#""LOGGED_IN":false,"USER_SESSION_ID":"""#),
            http_response("200 OK", &[], "<html>consent</html>"),
        ])
        .await;
        let music = format!("{origin}/music");
        let www = format!("{origin}/www");

        let verification = verify_web_login_pages(
            &test_transport(),
            &dual_domain_auth(),
            &[(&music, "music.youtube.com"), (&www, "www.youtube.com")],
        )
        .await;

        assert_eq!(verification.logged_in, Some(false));
        assert_eq!(server.await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn login_signals_come_only_from_successful_pages() {
        let guest = r#"<script>ytcfg.set({"LOGGED_IN":false,"USER_SESSION_ID":""});</script>"#;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed = format!("http://{}/", listener.local_addr().unwrap());
        drop(listener);
        let (origin, server) = serve(vec![
            http_response("503 Service Unavailable", &[], guest),
            http_response("200 OK", &[], guest),
        ])
        .await;
        let music = format!("{origin}/music");

        // 503 错误页带 LOGGED_IN:false，另一页又连不上：无法验证，不是明确的游客
        let verification = verify_web_login_pages(
            &test_transport(),
            &dual_domain_auth(),
            &[(&music, "music.youtube.com"), (&closed, "www.youtube.com")],
        )
        .await;
        assert_eq!(verification, WebLoginVerification::default());

        // HTTP 200 的游客页仍然拒绝提交
        let verification = verify_web_login_pages(
            &test_transport(),
            &dual_domain_auth(),
            &[(&music, "music.youtube.com")],
        )
        .await;
        assert_eq!(verification.logged_in, Some(false));
        assert_eq!(server.await.unwrap().len(), 2);
    }

    #[test]
    fn rotation_keeps_same_name_values_issued_for_different_scopes() {
        let headers = vec![
            "__Secure-1PSIDTS=parent; Domain=.youtube.com; Path=/".into(),
            "__Secure-1PSIDTS=accounts-only; Domain=accounts.youtube.com; Path=/".into(),
            "__Secure-1PSIDTS=parent-latest; Domain=.youtube.com; Path=/".into(),
        ];
        let rotated = collect_rotated_cookies(&headers, "accounts.youtube.com");
        assert_eq!(
            rotated
                .iter()
                .map(|cookie| (cookie.domain.as_str(), cookie.value.as_str()))
                .collect::<Vec<_>>(),
            [
                (".youtube.com", "parent-latest"),
                (".accounts.youtube.com", "accounts-only")
            ]
        );
    }

    #[tokio::test]
    async fn web_login_verification_without_any_page_is_inconclusive() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed = format!("http://{}/", listener.local_addr().unwrap());
        drop(listener);

        let verification = verify_web_login_pages(
            &test_transport(),
            &dual_domain_auth(),
            &[(&closed, "music.youtube.com")],
        )
        .await;

        assert_eq!(verification, WebLoginVerification::default());
    }
}
