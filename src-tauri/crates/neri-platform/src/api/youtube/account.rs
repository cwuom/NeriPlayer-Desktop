use std::collections::BTreeMap;
use std::future::Future;
use std::time::Duration;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::api::transport::FallbackHttp;
use crate::auth::state::{CookieEntry, YouTubeAuth};
use neri_common::error::{AppError, AppResult};

use super::client::{RequestLocale, USER_AGENT};

const MUSIC_ORIGIN: &str = "https://music.youtube.com";
pub(super) const MUSIC_HOST: &str = "music.youtube.com";
const WEB_REMIX_CLIENT_NAME: &str = "67";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct YouTubeAccountProfile {
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
}

/// 单次读取资料的结果；网络或解析失败仍走 Err，由调用方决定是否重试（对齐 Android YouTubeAccountProfileResult）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YouTubeAccountProfileResult {
    Loaded(YouTubeAccountProfile),
    /// 页面明确按游客返回，存档里的会话已被服务端判为失效
    SignedOut,
    /// 没有可用授权，或账号菜单里找不到当前账号
    Unavailable,
}

/// 带重试读取资料后的结论（对齐 Android SettingsAccountProfileLoad）；K 是读取时实际发送的凭据版本
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YouTubeProfileLoad<K> {
    Loaded(YouTubeAccountProfile),
    /// 同一凭据版本紧挨着读到两次游客页，登录已失效；调用方写标记前要确认存档仍是这个版本
    SignedOut(K),
    /// 账号菜单里找不到当前账号，或读取期间换了号
    Unavailable,
    /// 重试用完仍没有结论：读取失败，或只读到一次游客页
    Failed(String),
}

/// 读取失败后的重读间隔；代理或网络抖一下不该让资料一直显示不可用
pub const ACCOUNT_PROFILE_RETRY_DELAYS: [Duration; 2] =
    [Duration::from_secs(2), Duration::from_secs(5)];

/// 按 delays 重试读取资料。单次游客页可能撞上续期或风控抖动，必须紧挨着读到两次才算登录失效，
/// 中间夹着一次读取失败就重新计数（对齐 Android loadYouTubeAccountProfileIfCurrent）。
/// load 同时交回本次发送的凭据版本：*PSIDTS 轮换前后的游客页不算连续。
/// load 返回 None 表示账号已切换，结果作废
pub async fn load_account_profile_with_retry<K, F, Fut>(
    delays: &[Duration],
    mut load: F,
) -> YouTubeProfileLoad<K>
where
    K: PartialEq,
    F: FnMut() -> Fut,
    Fut: Future<Output = Option<(K, AppResult<YouTubeAccountProfileResult>)>>,
{
    let mut consecutive_guest_pages = 0;
    let mut guest_version: Option<K> = None;
    let mut last_error = None;
    for attempt in 0..=delays.len() {
        if let Some(delay) = attempt.checked_sub(1).and_then(|index| delays.get(index)) {
            tokio::time::sleep(*delay).await;
        }
        let Some((version, result)) = load().await else {
            return YouTubeProfileLoad::Unavailable;
        };
        match result {
            Ok(YouTubeAccountProfileResult::Loaded(profile)) => {
                return YouTubeProfileLoad::Loaded(profile)
            }
            Ok(YouTubeAccountProfileResult::Unavailable) => return YouTubeProfileLoad::Unavailable,
            Ok(YouTubeAccountProfileResult::SignedOut) => {
                if guest_version.as_ref() != Some(&version) {
                    consecutive_guest_pages = 0;
                }
                consecutive_guest_pages += 1;
                if consecutive_guest_pages >= 2 {
                    return YouTubeProfileLoad::SignedOut(version);
                }
                guest_version = Some(version);
            }
            Err(error) => {
                consecutive_guest_pages = 0;
                last_error = Some(error.to_string());
            }
        }
    }
    YouTubeProfileLoad::Failed(
        last_error.unwrap_or_else(|| "YouTube account profile saw a single guest page".into()),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct YouTubeBootstrap {
    pub(super) api_key: String,
    pub(super) client_version: String,
    pub(super) visitor_data: String,
    pub(super) session_index: String,
    pub(super) user_session_id: String,
    logged_in: Option<bool>,
}

impl YouTubeBootstrap {
    /// 缺 LOGGED_IN 按未确认处理（对齐 Android loggedIn 只认 "true"）
    pub(super) fn confirms_login(&self) -> bool {
        self.logged_in == Some(true)
    }

    pub(super) fn context(&self) -> Value {
        self.context_for(&RequestLocale::preferred())
    }

    pub(super) fn context_for(&self, locale: &RequestLocale) -> Value {
        json!({
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": self.client_version,
                "hl": locale.hl,
                "gl": locale.gl,
                "visitorData": self.visitor_data,
                "platform": "DESKTOP",
                "userAgent": USER_AGENT,
                "originalUrl": format!("{MUSIC_ORIGIN}/"),
                "utcOffsetMinutes": super::content::utc_offset_minutes()
            },
            "request": {
                "useSsl": true,
                "sessionIndex": self.session_index,
                "internalExperimentFlags": [],
                "consistencyTokenJars": []
            },
            "user": { "lockedSafetyMode": false }
        })
    }
}

/// bootstrap 缓存
///
/// 每次库请求都去抓一遍 music.youtube.com 的 HTML 太贵；但也不能永久缓存，
/// clientVersion / visitorData 会过期，同一 Cookie 下的账号索引也要分开缓存
const BOOTSTRAP_TTL: std::time::Duration = std::time::Duration::from_secs(30 * 60);

struct CachedBootstrap {
    account_key: String,
    value: YouTubeBootstrap,
    fetched_at: std::time::Instant,
}

static BOOTSTRAP_CACHE: std::sync::Mutex<Option<CachedBootstrap>> = std::sync::Mutex::new(None);

fn bootstrap_account_key(auth: &YouTubeAuth) -> String {
    let mut hash = Sha256::new();
    hash.update(auth.selected_auth_user().unwrap_or("0").as_bytes());
    hash.update([0]);
    // 只认会话的稳定 Cookie：续期轮换的 *PSIDTS、SIDCC 不代表换了账号
    for (name, value) in super::bootstrap::stable_session_cookies(&auth.cookies, MUSIC_HOST) {
        hash.update(name.as_bytes());
        hash.update([0]);
        hash.update(value.as_bytes());
        hash.update([0]);
    }
    hex::encode(hash.finalize())
}

/// 取一份可用的 bootstrap，命中缓存则直接返回
pub(super) async fn cached_bootstrap(
    http: &FallbackHttp,
    auth: &YouTubeAuth,
) -> AppResult<YouTubeBootstrap> {
    let account_key = bootstrap_account_key(auth);
    if let Ok(guard) = BOOTSTRAP_CACHE.lock() {
        if let Some(cached) = guard.as_ref() {
            if cached.account_key == account_key && cached.fetched_at.elapsed() < BOOTSTRAP_TTL {
                return Ok(cached.value.clone());
            }
        }
    }

    let cookie_values = select_cookie_values(&auth.cookies, MUSIC_HOST);
    if cookie_values.is_empty() {
        return Err(AppError::Api(
            "YouTube login is incomplete, please sign in again".into(),
        ));
    }
    let bootstrap = fetch_bootstrap(
        http,
        &build_cookie_header(&cookie_values),
        auth.selected_auth_user(),
    )
    .await?;
    log::info!(
        target: "youtube",
        "bootstrap ready: clientVersion={}, sessionIndex={}",
        bootstrap.client_version,
        bootstrap.session_index,
    );

    if let Ok(mut guard) = BOOTSTRAP_CACHE.lock() {
        *guard = Some(CachedBootstrap {
            account_key,
            value: bootstrap.clone(),
            fetched_at: std::time::Instant::now(),
        });
    }
    Ok(bootstrap)
}

/// 登录态变化或请求被拒时丢弃缓存，下次重新抓取
pub(super) fn invalidate_bootstrap_cache() {
    if let Ok(mut guard) = BOOTSTRAP_CACHE.lock() {
        *guard = None;
    }
}

/// 资料请求实际发给 Music 的登录凭据：SID 等身份 Cookie、SAPISID 家族和 *PSIDTS，加上账号索引；
/// SIDCC、访客 Cookie 每次响应都可能变，不算凭据版本
pub fn sent_login_credentials(auth: &YouTubeAuth) -> Vec<(String, String)> {
    const LOGIN_COOKIES: [&str; 12] = [
        "SID",
        "HSID",
        "SSID",
        "APISID",
        "SAPISID",
        "LOGIN_INFO",
        "__Secure-1PSID",
        "__Secure-3PSID",
        "__Secure-1PAPISID",
        "__Secure-3PAPISID",
        "__Secure-1PSIDTS",
        "__Secure-3PSIDTS",
    ];
    let mut sent: Vec<_> = select_cookie_values(&auth.cookies, MUSIC_HOST)
        .into_iter()
        .filter(|(name, _)| LOGIN_COOKIES.contains(&name.as_str()))
        .collect();
    sent.push((
        "authuser".into(),
        auth.selected_auth_user().unwrap_or("0").into(),
    ));
    sent
}

pub async fn get_account_profile(
    http: &FallbackHttp,
    auth: &YouTubeAuth,
) -> AppResult<YouTubeAccountProfileResult> {
    get_account_profile_at(http, auth, MUSIC_ORIGIN).await
}

async fn get_account_profile_at(
    http: &FallbackHttp,
    auth: &YouTubeAuth,
    base: &str,
) -> AppResult<YouTubeAccountProfileResult> {
    if !super::client::YouTubeClient::has_music_login(auth) {
        return Ok(YouTubeAccountProfileResult::Unavailable);
    }
    let cookie_values = select_cookie_values(&auth.cookies, MUSIC_HOST);
    let cookie_header = build_cookie_header(&cookie_values);
    let auth_user = auth.selected_auth_user();
    let html = fetch_bootstrap_html(http, base, &cookie_header, auth_user).await?;
    // 不完整的页面（同意页、风控页）没有登录标志，按读取失败交给调用方重试，不能当成被登出
    match first_bootstrap_bool(&html, &["LOGGED_IN"]) {
        None => {
            return Err(AppError::Api(
                "YouTube account profile bootstrap has no LOGGED_IN flag".into(),
            ))
        }
        Some(false) => return Ok(YouTubeAccountProfileResult::SignedOut),
        Some(true) => {}
    }
    let bootstrap = parse_bootstrap_for(&html, auth_user)?;
    let response =
        fetch_account_menu(http, base, &cookie_values, &cookie_header, &bootstrap).await?;
    Ok(parse_account_profile(&response)
        .map(YouTubeAccountProfileResult::Loaded)
        .unwrap_or(YouTubeAccountProfileResult::Unavailable))
}

pub(super) async fn fetch_bootstrap(
    http: &FallbackHttp,
    cookie_header: &str,
    auth_user: Option<&str>,
) -> AppResult<YouTubeBootstrap> {
    let html = fetch_bootstrap_html(http, MUSIC_ORIGIN, cookie_header, auth_user).await?;
    parse_bootstrap_for(&html, auth_user)
}

async fn fetch_bootstrap_html(
    http: &FallbackHttp,
    base: &str,
    cookie_header: &str,
    auth_user: Option<&str>,
) -> AppResult<String> {
    let response = http
        .send(|client| build_bootstrap_request(client, base, cookie_header, auth_user))
        .await?;
    let status = response.status();
    if !status.is_success() {
        return Err(bootstrap_status_error(status));
    }
    Ok(response.text().await?)
}

fn parse_bootstrap_for(html: &str, auth_user: Option<&str>) -> AppResult<YouTubeBootstrap> {
    let mut bootstrap = parse_bootstrap(html)?;
    if let Some(auth_user) = auth_user.and_then(crate::auth::state::youtube_auth_user) {
        bootstrap.session_index = auth_user.to_string();
    }
    Ok(bootstrap)
}

/// 状态码写进文字而不是交给 reqwest：续期判定按 "HTTP 401" 识别，错误里也不带请求地址
pub(super) fn bootstrap_status_error(status: reqwest::StatusCode) -> AppError {
    AppError::Api(format!(
        "YouTube Music bootstrap request failed: HTTP {status}"
    ))
}

fn build_bootstrap_request(
    client: &reqwest::Client,
    base: &str,
    cookie_header: &str,
    auth_user: Option<&str>,
) -> reqwest::RequestBuilder {
    let request = client
        .get(format!("{base}/"))
        .header("User-Agent", USER_AGENT)
        .header("Accept-Language", preferred_accept_language())
        .header("Cookie", cookie_header);
    apply_auth_user(request, auth_user)
}

/// 页面和账号菜单跟随目录请求的语言（对齐 Android authenticatedBootstrap 的 Accept-Language）
pub(super) fn preferred_accept_language() -> String {
    super::content::accept_language(&RequestLocale::preferred().hl)
}

pub(super) fn apply_auth_user(
    request: reqwest::RequestBuilder,
    auth_user: Option<&str>,
) -> reqwest::RequestBuilder {
    match auth_user.and_then(crate::auth::state::youtube_auth_user) {
        Some(auth_user) => request
            .query(&[("authuser", auth_user)])
            .header("X-Goog-AuthUser", auth_user),
        None => request,
    }
}

async fn fetch_account_menu(
    http: &FallbackHttp,
    base: &str,
    cookie_values: &BTreeMap<String, String>,
    cookie_header: &str,
    bootstrap: &YouTubeBootstrap,
) -> AppResult<Value> {
    let authorization = crate::auth::youtube_hash::build_youtube_authorization(
        cookie_values.get("SAPISID").map(String::as_str),
        cookie_values.get("__Secure-1PAPISID").map(String::as_str),
        cookie_values.get("__Secure-3PAPISID").map(String::as_str),
        cookie_values.get("APISID").map(String::as_str),
        MUSIC_ORIGIN,
        &bootstrap.user_session_id,
    )
    .ok_or_else(|| AppError::Api("No SAPISID for YouTube auth".into()))?;
    let url = format!(
        "{base}/youtubei/v1/account/account_menu?prettyPrint=false&key={}",
        bootstrap.api_key
    );
    let body = json!({ "context": bootstrap.context() });

    let response = http
        .send(|client| {
            client
                .post(&url)
                .header("User-Agent", USER_AGENT)
                .header("Accept-Language", preferred_accept_language())
                .header("Content-Type", "application/json")
                .header("Origin", MUSIC_ORIGIN)
                .header("X-Origin", MUSIC_ORIGIN)
                .header("Referer", format!("{MUSIC_ORIGIN}/"))
                .header("X-Goog-AuthUser", &bootstrap.session_index)
                .header("X-Goog-Visitor-Id", &bootstrap.visitor_data)
                .header("X-YouTube-Client-Name", WEB_REMIX_CLIENT_NAME)
                .header("X-YouTube-Client-Version", &bootstrap.client_version)
                .header("X-YouTube-Bootstrap-Logged-In", "true")
                .header("Authorization", &authorization)
                .header("Cookie", cookie_header)
                .json(&body)
        })
        .await?;

    let status = response.status();
    if !status.is_success() {
        return Err(AppError::Api(format!(
            "YouTube account menu request failed: HTTP {status}"
        )));
    }
    Ok(response.json().await?)
}

fn parse_bootstrap(html: &str) -> AppResult<YouTubeBootstrap> {
    let api_key = require_bootstrap_string(html, &["INNERTUBE_API_KEY", "innertubeApiKey"])?;
    let client_version = require_bootstrap_string(
        html,
        &[
            "INNERTUBE_CLIENT_VERSION",
            "INNERTUBE_CONTEXT_CLIENT_VERSION",
            "innertubeContextClientVersion",
        ],
    )?;
    let visitor_data = require_bootstrap_string(html, &["VISITOR_DATA", "visitorData"])?;
    let session_index =
        first_bootstrap_number(html, &["SESSION_INDEX"]).unwrap_or_else(|| "0".into());
    // 页面没确认登录只是个标记，不是错误：存档里有登录 Cookie 就照旧带着请求（对齐 Android hasEffectiveLogin），
    // 真失效时 InnerTube 的 401/loggedOut 会触发续期，资料库和首页空结果另有一次续期重试
    let logged_in = first_bootstrap_bool(html, &["LOGGED_IN"]);

    let data_sync_id =
        first_bootstrap_string(html, &["DATASYNC_ID", "datasyncId"]).unwrap_or_default();
    let user_session_id = first_bootstrap_string(html, &["USER_SESSION_ID"])
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| parse_user_session_id(&data_sync_id));

    Ok(YouTubeBootstrap {
        api_key,
        client_version,
        visitor_data,
        session_index,
        user_session_id,
        logged_in,
    })
}

fn require_bootstrap_string(html: &str, keys: &[&str]) -> AppResult<String> {
    first_bootstrap_string(html, keys).ok_or_else(|| {
        AppError::Api(format!(
            "YouTube Music bootstrap missing {}",
            keys.first().copied().unwrap_or("field")
        ))
    })
}

fn first_bootstrap_string(html: &str, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        let pattern = format!(r#""{}"\s*:\s*"([^"]*)""#, regex::escape(key));
        let captures = Regex::new(&pattern).ok()?.captures(html)?;
        decode_json_string(captures.get(1)?.as_str())
    })
}

pub(super) fn first_bootstrap_number(html: &str, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        let pattern = format!(r#""{}"\s*:\s*"?([0-9]+)"?"#, regex::escape(key));
        Regex::new(&pattern)
            .ok()?
            .captures(html)?
            .get(1)
            .map(|value| value.as_str().to_string())
    })
}

fn first_bootstrap_bool(html: &str, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|key| {
        let pattern = format!(r#""{}"\s*:\s*(true|false)"#, regex::escape(key));
        Regex::new(&pattern)
            .ok()?
            .captures(html)?
            .get(1)
            .map(|value| value.as_str() == "true")
    })
}

fn decode_json_string(raw: &str) -> Option<String> {
    serde_json::from_str::<String>(&format!("\"{raw}\""))
        .ok()
        .or_else(|| Some(raw.replace("\\x3d", "=").replace("\\u003d", "=")))
}

fn parse_user_session_id(data_sync_id: &str) -> String {
    match data_sync_id.split_once("||") {
        Some((_, session_id)) if !session_id.is_empty() => session_id.to_string(),
        _ => data_sync_id.to_string(),
    }
}

/// 同名 Cookie 在多个匹配域上都有时取作用域最具体的那份，不看存档顺序：
/// 会话合并写入宽域新值时已清掉其下的窄域旧副本，留下的窄域副本不会比宽域的旧
pub(super) fn select_cookie_values(
    cookies: &[CookieEntry],
    host: &str,
) -> BTreeMap<String, String> {
    let mut selected: BTreeMap<String, (usize, String)> = BTreeMap::new();
    for cookie in cookies
        .iter()
        .filter(|cookie| cookie_domain_matches_host(&cookie.domain, host))
    {
        let specificity = cookie.domain.trim_start_matches('.').len();
        if selected
            .get(&cookie.name)
            .is_some_and(|(chosen, _)| *chosen > specificity)
        {
            continue;
        }
        selected.insert(cookie.name.clone(), (specificity, cookie.value.clone()));
    }
    selected
        .into_iter()
        .map(|(name, (_, value))| (name, value))
        .collect()
}

fn cookie_domain_matches_host(domain: &str, host: &str) -> bool {
    let domain = domain.trim_start_matches('.').to_ascii_lowercase();
    let host = host.to_ascii_lowercase();
    !domain.is_empty() && (host == domain || host.ends_with(&format!(".{domain}")))
}

pub(super) fn build_cookie_header(cookie_values: &BTreeMap<String, String>) -> String {
    let mut values = cookie_values.clone();
    values.entry("SOCS".into()).or_insert_with(|| "CAI".into());
    values
        .into_iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// 优先当前账号页头；退回账号条目时只认标明选中的那条，或整个菜单只有一条（对齐 Android parseYouTubeAccountProfile）
fn parse_account_profile(value: &Value) -> Option<YouTubeAccountProfile> {
    let mut headers = Vec::new();
    collect_account_renderers(value, &["activeAccountHeaderRenderer"], &mut headers);
    if let Some(profile) = headers.into_iter().find_map(profile_from_renderer) {
        return Some(profile);
    }

    let mut accounts = Vec::new();
    collect_account_renderers(
        value,
        &["accountItemRenderer", "accountItem"],
        &mut accounts,
    );
    let selected: Vec<_> = accounts
        .iter()
        .copied()
        .filter(|renderer| is_selected_account(renderer))
        .collect();
    if !selected.is_empty() {
        return selected.into_iter().find_map(profile_from_renderer);
    }
    // 多账号菜单没标明当前账号时，宁可不显示，也不能把别的账号资料当成当前身份；
    // 唯一条目明确标了未选中时同理
    match accounts.as_slice() {
        [only] if !is_unselected_account(only) => profile_from_renderer(only),
        _ => None,
    }
}

fn collect_account_renderers<'a>(value: &'a Value, keys: &[&str], out: &mut Vec<&'a Value>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                if child.is_object() && keys.contains(&key.as_str()) {
                    out.push(child);
                }
                collect_account_renderers(child, keys, out);
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_account_renderers(child, keys, out);
            }
        }
        _ => {}
    }
}

fn is_selected_account(renderer: &Value) -> bool {
    account_selection_is(renderer, true)
}

fn is_unselected_account(renderer: &Value) -> bool {
    account_selection_is(renderer, false)
}

fn account_selection_is(renderer: &Value, selected: bool) -> bool {
    let expected = if selected { "true" } else { "false" };
    ["isSelected", "selected"].into_iter().any(|key| {
        renderer.get(key).is_some_and(|value| {
            value.as_bool() == Some(selected)
                || value
                    .as_str()
                    .is_some_and(|text| text.eq_ignore_ascii_case(expected))
        })
    })
}

/// 没有昵称不算资料：只有头像无法让用户确认是哪个账号
fn profile_from_renderer(value: &Value) -> Option<YouTubeAccountProfile> {
    Some(YouTubeAccountProfile {
        nickname: Some(first_text_field(
            value,
            &["accountName", "displayName", "channelName", "title"],
        )?),
        avatar_url: first_thumbnail_field(value, &["accountPhoto", "avatar", "thumbnail"]),
    })
}

fn first_text_field(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| value.get(*key))
        .find_map(extract_text)
}

fn extract_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => clean_text(text),
        Value::Object(map) => {
            if let Some(text) = map.get("simpleText").and_then(Value::as_str) {
                return clean_text(text);
            }
            if let Some(text) = map.get("text").and_then(Value::as_str) {
                return clean_text(text);
            }
            let joined = map
                .get("runs")
                .and_then(Value::as_array)?
                .iter()
                .filter_map(|run| run.get("text").and_then(Value::as_str))
                .collect::<String>();
            clean_text(&joined)
        }
        _ => None,
    }
}

fn clean_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn first_thumbnail_field(value: &Value, keys: &[&str]) -> Option<String> {
    keys.iter()
        .filter_map(|key| value.get(*key))
        .find_map(extract_thumbnail_url)
}

fn extract_thumbnail_url(value: &Value) -> Option<String> {
    if let Some(url) = value.as_str() {
        return normalize_thumbnail_url(url);
    }
    if let Some(thumbnails) = value.get("thumbnails").and_then(Value::as_array) {
        return thumbnails
            .iter()
            .rev()
            .filter_map(|item| item.get("url").and_then(Value::as_str))
            .find_map(normalize_thumbnail_url);
    }
    value.get("thumbnail").and_then(extract_thumbnail_url)
}

/// 头像只认 http(s) 地址并统一升到 https；file:、javascript: 之类一律丢弃
fn normalize_thumbnail_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let absolute = if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else {
        trimmed.to_string()
    };
    let mut parsed = url::Url::parse(&absolute).ok()?;
    match parsed.scheme() {
        "https" => {}
        "http" => parsed.set_scheme("https").ok()?,
        _ => return None,
    }
    parsed.host_str()?;
    Some(parsed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_status_errors_keep_the_status_but_not_the_request_url() {
        let error = bootstrap_status_error(reqwest::StatusCode::UNAUTHORIZED);
        assert_eq!(
            error.to_string(),
            "API error: YouTube Music bootstrap request failed: HTTP 401 Unauthorized"
        );
    }

    #[test]
    fn bootstrap_request_preserves_explicit_account_selection() {
        let client = reqwest::Client::new();
        let request = build_bootstrap_request(&client, MUSIC_ORIGIN, "SAPISID=fixture", Some("2"))
            .build()
            .unwrap();
        assert_eq!(request.headers()["X-Goog-AuthUser"], "2");
        assert!(request
            .url()
            .query_pairs()
            .any(|(key, value)| key == "authuser" && value == "2"));
        let request = build_bootstrap_request(&client, MUSIC_ORIGIN, "SAPISID=fixture", None)
            .build()
            .unwrap();
        assert!(!request.headers().contains_key("X-Goog-AuthUser"));
        assert!(request.url().query().is_none());
    }

    #[test]
    fn account_bootstrap_cache_distinguishes_accounts_sharing_cookies() {
        let mut auth: YouTubeAuth = serde_json::from_value(json!({
            "cookies": [{"name":"SAPISID", "value":"fixture", "domain":".youtube.com"}],
        }))
        .unwrap();
        let default = bootstrap_account_key(&auth);
        auth.auth_user = Some("2".into());
        assert_ne!(default, bootstrap_account_key(&auth));
    }

    #[test]
    fn account_bootstrap_cache_tracks_music_session_but_not_renewals() {
        let auth: YouTubeAuth = serde_json::from_value(json!({
            "cookies": [
                {"name":"SAPISID", "value":"fixture-sapisid", "domain":".youtube.com"},
                {"name":"SID", "value":"fixture-sid", "domain":".youtube.com"},
                {"name":"LOGIN_INFO", "value":"fixture-login", "domain":"music.youtube.com"},
                {"name":"SIDCC", "value":"fixture-sidcc", "domain":".youtube.com"},
                {"name":"__Secure-1PSIDTS", "value":"fixture-ts", "domain":".youtube.com"},
            ],
            "auth_user": "2",
        }))
        .unwrap();
        let original = bootstrap_account_key(&auth);
        let changed = |name: &str| {
            let mut updated = auth.clone();
            updated
                .cookies
                .iter_mut()
                .find(|cookie| cookie.name == name)
                .unwrap()
                .value = "changed".into();
            bootstrap_account_key(&updated)
        };
        for name in ["SID", "SAPISID"] {
            assert_ne!(original, changed(name), "Music cookie {name} changed");
        }
        for name in ["LOGIN_INFO", "SIDCC", "__Secure-1PSIDTS"] {
            assert_eq!(original, changed(name), "renewed cookie {name}");
        }
    }

    #[test]
    fn account_bootstrap_cache_ignores_unrelated_domains_and_cookie_order() {
        let mut auth: YouTubeAuth = serde_json::from_value(json!({
            "cookies": [
                {"name":"SAPISID", "value":"fixture-sapisid", "domain":".youtube.com"},
                {"name":"SID", "value":"fixture-music", "domain":"music.youtube.com"},
                {"name":"SID", "value":"fixture-google", "domain":".google.com"},
                {"name":"LOGIN_INFO", "value":"fixture-web", "domain":"www.youtube.com"},
            ],
            "auth_user": "2",
        }))
        .unwrap();
        let original = bootstrap_account_key(&auth);
        auth.cookies[2].value = "changed-google".into();
        auth.cookies[3].value = "changed-web".into();
        assert_eq!(original, bootstrap_account_key(&auth));
        auth.cookies.reverse();
        assert_eq!(original, bootstrap_account_key(&auth));
    }

    #[test]
    fn parses_current_music_bootstrap_fields() {
        let html = r#"<script>ytcfg.set({"INNERTUBE_API_KEY":"key","INNERTUBE_CLIENT_VERSION":"1.20260712.05.00","VISITOR_DATA":"visitor\u003d","SESSION_INDEX":"0","DATASYNC_ID":"channel||session","LOGGED_IN":true});</script>"#;

        assert_eq!(
            parse_bootstrap(html).unwrap(),
            YouTubeBootstrap {
                api_key: "key".into(),
                client_version: "1.20260712.05.00".into(),
                visitor_data: "visitor=".into(),
                session_index: "0".into(),
                user_session_id: "session".into(),
                logged_in: Some(true),
            }
        );
    }

    /// 移植 Android hasEffectiveLogin_acceptsSavedLoginCookiesWhenBootstrapIsFalse：
    /// 页面渲染成游客不妨碍带着存档会话请求目录，只记成未确认登录
    #[test]
    fn catalog_bootstrap_keeps_a_guest_page_usable_and_only_flags_it() {
        let page = r#"{"INNERTUBE_API_KEY":"key","INNERTUBE_CLIENT_VERSION":"1.2","VISITOR_DATA":"v","LOGGED_IN":false}"#;
        let guest = parse_bootstrap_for(page, Some("1")).unwrap();
        assert_eq!(guest.logged_in, Some(false));
        assert!(!guest.confirms_login());
        assert_eq!(guest.api_key, "key");
        assert_eq!(guest.session_index, "1");

        let incomplete = page.replace(r#","LOGGED_IN":false"#, "");
        let incomplete = parse_bootstrap(&incomplete).unwrap();
        assert_eq!(incomplete.logged_in, None);
        assert!(!incomplete.confirms_login());

        let signed_in = page.replace("false", "true");
        assert!(parse_bootstrap(&signed_in).unwrap().confirms_login());
    }

    #[test]
    fn account_context_carries_the_session_index() {
        let html = r#"{"INNERTUBE_API_KEY":"key","INNERTUBE_CLIENT_VERSION":"1.2","VISITOR_DATA":"v","SESSION_INDEX":"0","LOGGED_IN":true}"#;
        let bootstrap = parse_bootstrap_for(html, Some("2")).unwrap();
        assert_eq!(bootstrap.context()["request"]["sessionIndex"], "2");
    }

    fn music_auth(auth_user: Option<&str>) -> YouTubeAuth {
        serde_json::from_value(json!({
            "cookies": [{"name":"SAPISID", "value":"fixture", "domain":".youtube.com"}],
            "auth_user": auth_user,
        }))
        .unwrap()
    }

    const PROFILE_BOOTSTRAP: &str = r#"<script>ytcfg.set({"INNERTUBE_API_KEY":"fixture-key","INNERTUBE_CLIENT_VERSION":"1.2","VISITOR_DATA":"visitor","SESSION_INDEX":"0","DATASYNC_ID":"channel||session","LOGGED_IN":true});</script>"#;

    #[tokio::test]
    async fn profile_reads_the_selected_account_with_its_session_index() {
        use super::super::test_http::{http_response, serve, test_transport};
        let menu = json!({"actions": [{"openPopupAction": {"popup": {"multiPageMenuRenderer": {"header": {
            "activeAccountHeaderRenderer": {
                "accountName": {"simpleText": "Fixture User"},
                "accountPhoto": {"thumbnails": [{"url": "//yt3.ggpht.com/avatar=s88"}]}
            }
        }}}}}]});
        let (origin, server) = serve(vec![
            http_response("200 OK", &[], PROFILE_BOOTSTRAP),
            http_response(
                "200 OK",
                &["Content-Type: application/json"],
                &menu.to_string(),
            ),
        ])
        .await;

        let result = get_account_profile_at(&test_transport(), &music_auth(Some("2")), &origin)
            .await
            .unwrap();

        assert_eq!(
            result,
            YouTubeAccountProfileResult::Loaded(YouTubeAccountProfile {
                nickname: Some("Fixture User".into()),
                avatar_url: Some("https://yt3.ggpht.com/avatar=s88".into()),
            })
        );
        let requests = server.await.unwrap();
        assert!(requests[0].starts_with("GET /?authuser=2 "));
        let menu_request = requests[1].to_ascii_lowercase();
        assert!(menu_request.starts_with("post /youtubei/v1/account/account_menu?"));
        assert!(menu_request.contains("x-goog-authuser: 2\r\n"));
        assert!(requests[1].contains(r#""sessionIndex":"2""#));
        // 页面与账号菜单跟随目录 locale，不再写死 zh-CN；界面语言是全局状态，可能被并行的 locale 测试切换
        let expected: Vec<String> = ["zh-CN", "zh-TW", "ja", "en-US"]
            .into_iter()
            .map(|hl| {
                format!(
                    "accept-language: {}\r\n",
                    crate::api::youtube::content::accept_language(hl)
                )
                .to_ascii_lowercase()
            })
            .collect();
        for request in &requests {
            let request = request.to_ascii_lowercase();
            assert!(
                expected.iter().any(|header| request.contains(header)),
                "{request}"
            );
        }
        assert!(requests[1].contains(&format!(
            r#""utcOffsetMinutes":{}"#,
            crate::api::youtube::content::utc_offset_minutes()
        )));
    }

    #[tokio::test]
    async fn profile_reports_a_guest_page_as_signed_out_without_reading_the_menu() {
        use super::super::test_http::{http_response, serve, test_transport};
        let guest = PROFILE_BOOTSTRAP.replace(r#""LOGGED_IN":true"#, r#""LOGGED_IN":false"#);
        let (origin, server) = serve(vec![http_response("200 OK", &[], &guest)]).await;

        let result = get_account_profile_at(&test_transport(), &music_auth(None), &origin)
            .await
            .unwrap();

        assert_eq!(result, YouTubeAccountProfileResult::SignedOut);
        assert_eq!(server.await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn profile_page_without_a_login_flag_is_a_read_failure() {
        use super::super::test_http::{http_response, serve, test_transport};
        let incomplete = PROFILE_BOOTSTRAP.replace(r#","LOGGED_IN":true"#, "");
        let (origin, server) = serve(vec![http_response("200 OK", &[], &incomplete)]).await;

        let error = get_account_profile_at(&test_transport(), &music_auth(None), &origin)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("no LOGGED_IN flag"));
        assert_eq!(server.await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn profile_without_a_music_session_is_unavailable_without_any_request() {
        let auth: YouTubeAuth = serde_json::from_value(json!({
            "cookies": [{"name":"SAPISID", "value":"fixture", "domain":"www.youtube.com"}],
        }))
        .unwrap();
        // 地址上没有应答服务，真的发出请求会因连接失败报错
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let result =
            get_account_profile_at(&super::super::test_http::test_transport(), &auth, &closed)
                .await
                .unwrap();
        assert_eq!(result, YouTubeAccountProfileResult::Unavailable);
    }

    fn loaded(name: &str) -> YouTubeAccountProfileResult {
        YouTubeAccountProfileResult::Loaded(YouTubeAccountProfile {
            nickname: Some(name.into()),
            avatar_url: None,
        })
    }

    /// 按顺序回放每次读取的结果，并记录调用次数
    async fn run_retry(
        delays: &[Duration],
        script: Vec<Option<AppResult<YouTubeAccountProfileResult>>>,
    ) -> (YouTubeProfileLoad<u32>, usize) {
        let script = script
            .into_iter()
            .map(|step| step.map(|result| (1, result)))
            .collect();
        run_versioned_retry(delays, script).await
    }

    /// 同 run_retry，但每一步带上发送时的凭据版本
    async fn run_versioned_retry(
        delays: &[Duration],
        script: Vec<Option<(u32, AppResult<YouTubeAccountProfileResult>)>>,
    ) -> (YouTubeProfileLoad<u32>, usize) {
        let script = std::cell::RefCell::new(std::collections::VecDeque::from(script));
        let calls = std::cell::Cell::new(0);
        let load = load_account_profile_with_retry(delays, || {
            calls.set(calls.get() + 1);
            let next = script
                .borrow_mut()
                .pop_front()
                .expect("unexpected profile read");
            async move { next }
        })
        .await;
        (load, calls.get())
    }

    fn read_failure() -> Option<AppResult<YouTubeAccountProfileResult>> {
        Some(Err(AppError::Api("fixture proxy reset".into())))
    }

    #[tokio::test]
    async fn profile_read_failures_are_retried_before_giving_up() {
        let delays = [Duration::ZERO, Duration::ZERO];
        let (load, calls) = run_retry(
            &delays,
            vec![read_failure(), read_failure(), Some(Ok(loaded("Fixture")))],
        )
        .await;
        assert_eq!(
            load,
            YouTubeProfileLoad::Loaded(YouTubeAccountProfile {
                nickname: Some("Fixture".into()),
                avatar_url: None,
            })
        );
        assert_eq!(calls, 3);

        let (load, calls) = run_retry(&delays[..1], vec![read_failure(), read_failure()]).await;
        assert_eq!(
            load,
            YouTubeProfileLoad::Failed("API error: fixture proxy reset".into())
        );
        assert_eq!(calls, 2);
    }

    #[tokio::test]
    async fn signed_out_needs_two_guest_pages_in_a_row() {
        let delays = [Duration::ZERO, Duration::ZERO];
        let guest = || Some(Ok(YouTubeAccountProfileResult::SignedOut));

        let (load, calls) = run_retry(&delays, vec![guest(), guest()]).await;
        assert_eq!(load, YouTubeProfileLoad::SignedOut(1));
        assert_eq!(calls, 2);

        // 一次游客页之后读到资料，说明只是续期或风控抖动
        let (load, _) = run_retry(&delays, vec![guest(), Some(Ok(loaded("Fixture")))]).await;
        assert!(matches!(load, YouTubeProfileLoad::Loaded(_)));

        // 最后一次才读到游客页，不算确认
        let (load, calls) = run_retry(&delays, vec![read_failure(), read_failure(), guest()]).await;
        assert!(matches!(load, YouTubeProfileLoad::Failed(_)));
        assert_eq!(calls, 3);

        // 中间夹着一次读取失败的两次游客页不算连续
        let (load, calls) = run_retry(&delays, vec![guest(), read_failure(), guest()]).await;
        assert!(matches!(load, YouTubeProfileLoad::Failed(_)));
        assert_eq!(calls, 3);

        let (load, _) = run_retry(&[], vec![guest()]).await;
        assert!(matches!(load, YouTubeProfileLoad::Failed(_)));
    }

    #[tokio::test]
    async fn guest_pages_only_count_against_the_credentials_that_were_sent() {
        let delays = [Duration::ZERO, Duration::ZERO];
        let guest = |version| Some((version, Ok(YouTubeAccountProfileResult::SignedOut)));

        // 第二次请求前 *PSIDTS 已轮换：两张游客页分属两个凭据版本，不算连续
        let failure = Some((2, Err(AppError::Api("fixture proxy reset".into()))));
        let (load, calls) = run_versioned_retry(&delays, vec![guest(1), guest(2), failure]).await;
        assert!(matches!(load, YouTubeProfileLoad::Failed(_)));
        assert_eq!(calls, 3);

        // 新版本上又紧挨着读到两次游客页才算失效，并交回该版本供调用方复核
        let (load, _) = run_versioned_retry(&delays, vec![guest(1), guest(2), guest(2)]).await;
        assert_eq!(load, YouTubeProfileLoad::SignedOut(2));
    }

    #[tokio::test]
    async fn account_switch_or_missing_account_stops_the_retry_loop() {
        let delays = [Duration::ZERO, Duration::ZERO];
        let (load, calls) = run_retry(&delays, vec![read_failure(), None]).await;
        assert_eq!(load, YouTubeProfileLoad::Unavailable);
        assert_eq!(calls, 2);

        let (load, calls) = run_retry(
            &delays,
            vec![Some(Ok(YouTubeAccountProfileResult::Unavailable))],
        )
        .await;
        assert_eq!(load, YouTubeProfileLoad::Unavailable);
        assert_eq!(calls, 1);
    }

    #[test]
    fn sent_login_credentials_track_identity_cookies_but_not_visitor_ones() {
        let cookie = |name: &str, value: &str, domain: &str| CookieEntry {
            name: name.into(),
            value: value.into(),
            domain: domain.into(),
        };
        let auth = |sid: &str, sidcc: &str| YouTubeAuth {
            cookies: vec![
                cookie("SAPISID", "binding", ".youtube.com"),
                cookie("SID", sid, ".youtube.com"),
                cookie("SID", "google", ".google.com"),
                cookie("SIDCC", sidcc, ".youtube.com"),
                cookie("VISITOR_INFO1_LIVE", sidcc, ".youtube.com"),
                cookie("__Secure-1PSIDTS", "sidts", ".youtube.com"),
            ],
            nickname: None,
            avatar_url: None,
            auth_user: None,
        };
        let before = sent_login_credentials(&auth("sid-old", "cc-1"));
        assert!(before.contains(&("SID".into(), "sid-old".into())));
        assert!(before.contains(&("authuser".into(), "0".into())));
        // 只换了 SIDCC / 访客 Cookie 仍是同一版本；换了 SID 就是新凭据
        assert_eq!(sent_login_credentials(&auth("sid-old", "cc-2")), before);
        assert_ne!(sent_login_credentials(&auth("sid-new", "cc-1")), before);
    }

    #[test]
    fn filters_cookie_header_to_youtube_domain() {
        let cookies = vec![
            CookieEntry {
                name: "SAPISID".into(),
                value: "google".into(),
                domain: "google.com".into(),
            },
            CookieEntry {
                name: "SAPISID".into(),
                value: "youtube".into(),
                domain: "youtube.com".into(),
            },
            CookieEntry {
                name: "__Host-GAPS".into(),
                value: "accounts".into(),
                domain: "accounts.google.com".into(),
            },
        ];

        let selected = select_cookie_values(&cookies, MUSIC_HOST);
        assert_eq!(selected.get("SAPISID").map(String::as_str), Some("youtube"));
        assert!(!selected.contains_key("__Host-GAPS"));
        assert_eq!(build_cookie_header(&selected), "SAPISID=youtube; SOCS=CAI");
    }

    #[test]
    fn the_most_specific_matching_cookie_wins_regardless_of_store_order() {
        let mut cookies = vec![
            CookieEntry {
                name: "SIDCC".into(),
                value: "music".into(),
                domain: ".music.youtube.com".into(),
            },
            CookieEntry {
                name: "SIDCC".into(),
                value: "youtube".into(),
                domain: ".youtube.com".into(),
            },
        ];
        for _ in 0..2 {
            let music = select_cookie_values(&cookies, MUSIC_HOST);
            assert_eq!(music.get("SIDCC").map(String::as_str), Some("music"));
            let www = select_cookie_values(&cookies, "www.youtube.com");
            assert_eq!(www.get("SIDCC").map(String::as_str), Some("youtube"));
            cookies.reverse();
        }
    }

    #[test]
    fn parses_active_account_header_profile() {
        let value = json!({
            "actions": [{
                "openPopupAction": {
                    "popup": {
                        "multiPageMenuRenderer": {
                            "header": {
                                "activeAccountHeaderRenderer": {
                                    "accountName": { "runs": [{ "text": "Neri User" }] },
                                    "accountPhoto": {
                                        "thumbnails": [
                                            { "url": "//yt3.ggpht.com/small=s32" },
                                            { "url": "//yt3.ggpht.com/large=s88" }
                                        ]
                                    }
                                }
                            }
                        }
                    }
                }
            }]
        });

        assert_eq!(
            parse_account_profile(&value),
            Some(YouTubeAccountProfile {
                nickname: Some("Neri User".into()),
                avatar_url: Some("https://yt3.ggpht.com/large=s88".into()),
            })
        );
    }

    #[test]
    fn current_account_header_wins_over_another_account_item() {
        let value = json!({
            "items": [{"accountItemRenderer": {"accountName": {"simpleText": "Other account"}}}],
            "actions": [{"openPopupAction": {"popup": {"multiPageMenuRenderer": {"header": {
                "activeAccountHeaderRenderer": {"accountName": {"runs": [{"text": " Neri "}, {"text": "User "}]}}
            }}}}}]
        });
        assert_eq!(
            parse_account_profile(&value),
            Some(YouTubeAccountProfile {
                nickname: Some("Neri User".into()),
                avatar_url: None,
            })
        );
    }

    #[test]
    fn selected_account_fallback_never_picks_the_first_unselected_item() {
        let value = json!({"items": [
            {"accountItemRenderer": {"accountName": {"simpleText": "Other account"}, "isSelected": false}},
            {"accountItem": {
                "displayName": {"text": "Current account"},
                "isSelected": true,
                "avatar": {"thumbnail": {"thumbnails": [{"url": "https://yt3.ggpht.com/a.png"}]}}
            }}
        ]});
        assert_eq!(
            parse_account_profile(&value),
            Some(YouTubeAccountProfile {
                nickname: Some("Current account".into()),
                avatar_url: Some("https://yt3.ggpht.com/a.png".into()),
            })
        );
    }

    #[test]
    fn unselected_multi_account_menus_are_ambiguous() {
        // 未命名的条目同样算一个账号，多账号又没标明当前账号时不能挑一个顶上
        for value in [
            json!({"contents": [
                {"accountItemRenderer": {"accountName": {"simpleText": ""}}},
                {"accountItemRenderer": {"channelName": "Music Account", "thumbnail": "//yt3.ggpht.com/avatar=s64"}}
            ]}),
            json!({"items": [
                {"accountItemRenderer": {"accountName": "First"}},
                {"accountItemRenderer": {"accountName": "Second"}}
            ]}),
        ] {
            assert_eq!(parse_account_profile(&value), None);
        }
    }

    #[test]
    fn exactly_one_account_item_allows_the_single_account_fallback() {
        let value = json!({"contents": [
            {"accountItemRenderer": {"channelName": "Music Account", "thumbnail": "//yt3.ggpht.com/avatar=s64"}}
        ]});
        assert_eq!(
            parse_account_profile(&value),
            Some(YouTubeAccountProfile {
                nickname: Some("Music Account".into()),
                avatar_url: Some("https://yt3.ggpht.com/avatar=s64".into()),
            })
        );
        // 唯一条目明确标了未选中，不能当成当前账号
        for flag in [json!(false), json!("false")] {
            let value = json!({"contents": [
                {"accountItemRenderer": {"channelName": "Other Account", "isSelected": flag}}
            ]});
            assert_eq!(parse_account_profile(&value), None, "{flag}");
        }
    }

    #[test]
    fn failed_empty_and_nameless_menus_cannot_fabricate_an_account() {
        for value in [
            json!({}),
            json!({"error": {"code": 401, "message": "signed out"}}),
            json!({"items": [{"title": "Your channel", "thumbnail": "https://yt3.ggpht.com/a.png"}]}),
            json!({"activeAccountHeaderRenderer": {"accountName": null, "accountPhoto": "https://yt3.ggpht.com/a.png"}}),
        ] {
            assert_eq!(parse_account_profile(&value), None, "{value}");
        }
    }

    #[test]
    fn invalid_avatar_keeps_the_nickname_and_picks_a_safe_thumbnail() {
        assert_eq!(
            parse_account_profile(&json!({"activeAccountHeaderRenderer": {
                "title": "Fixture", "avatar": "file:///private/a.png"
            }})),
            Some(YouTubeAccountProfile {
                nickname: Some("Fixture".into()),
                avatar_url: None,
            })
        );
        assert_eq!(
            parse_account_profile(&json!({"activeAccountHeaderRenderer": {
                "title": "Fixture",
                "avatar": {"thumbnails": [
                    {"url": "http://yt3.ggpht.com/a.png"},
                    {"url": "javascript:invalid"}
                ]}
            }})),
            Some(YouTubeAccountProfile {
                nickname: Some("Fixture".into()),
                avatar_url: Some("https://yt3.ggpht.com/a.png".into()),
            })
        );
    }
}
