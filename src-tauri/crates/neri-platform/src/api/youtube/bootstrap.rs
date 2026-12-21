use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::api::transport::FallbackHttp;
use crate::auth::state::{CookieEntry, YouTubeAuth};
use neri_common::error::{AppError, AppResult};

const TTL: Duration = Duration::from_secs(10 * 60);
const SNAPSHOT_TTL_MS: u64 = 12 * 60 * 60 * 1000;
const SNAPSHOT_VERSION: u32 = 2;
const MAX_HTML_BYTES: usize = 8 * 1024 * 1024;
// 登录用户同时要用三份：自己的 music 页，加上匿名客户端的 www 页和搜索、歌词的游客 music 页
const MAX_CACHED: usize = 4;
static CACHE: LazyLock<Mutex<VecDeque<Cached>>> = LazyLock::new(|| Mutex::new(VecDeque::new()));
static REFRESHING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct PlaybackBootstrap {
    pub(super) api_key: String,
    pub(super) client_version: String,
    pub(super) visitor_data: String,
    pub(super) player_js_url: String,
    pub(super) signature_timestamp: Option<u64>,
    pub(super) session_index: String,
    pub(super) user_session_id: String,
    pub(super) delegated_session_id: String,
    pub(super) logged_in: bool,
    #[serde(default)]
    pub(super) remote_host: String,
    #[serde(default)]
    pub(super) config_info: serde_json::Value,
    #[serde(default)]
    pub(super) rollout_token: String,
    #[serde(default)]
    pub(super) device_experiment_id: String,
    #[serde(default)]
    pub(super) data_sync_id: String,
    #[serde(skip)]
    pub(super) cookies: Vec<CookieEntry>,
}

impl PlaybackBootstrap {
    /// GVS PoToken 要绑这份 bootstrap 发 /player 请求时的身份：确认登录用 DATASYNC_ID，否则用 visitorData。
    /// 游客页面同样带着 "V…||" 形式的 DATASYNC_ID，那不是 googlevideo 认的身份
    pub(super) fn po_token_identity(&self) -> &str {
        if self.logged_in && !self.data_sync_id.is_empty() {
            &self.data_sync_id
        } else {
            &self.visitor_data
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u32,
    key: String,
    fetched_at_ms: u64,
    value: PlaybackBootstrap,
}

struct Cached {
    key: String,
    value: PlaybackBootstrap,
    /// 拉首页时存档里的 Cookie，命中时据此认出之后被续期换掉的键
    auth_cookies: Vec<CookieEntry>,
    fetched_at: Instant,
}

// 与 Android YOUTUBE_AUTH_CACHE_STABLE_COOKIE_KEYS 一致。LOGIN_INFO、SIDCC 经常抖，
// *PSIDTS 每次续期都变，算进指纹会让每次续期都作废 bootstrap、PoToken 和流缓存
const STABLE_SESSION_COOKIES: [&str; 10] = [
    "SAPISID",
    "APISID",
    "__Secure-1PAPISID",
    "__Secure-3PAPISID",
    "SID",
    "HSID",
    "SSID",
    "LSID",
    "__Secure-1PSID",
    "__Secure-3PSID",
];

/// 某个页面域名下标识账号会话的 Cookie。游客没有这些键，结果为空：
/// 访客 Cookie 连 VISITOR_INFO1_LIVE 都会被响应反复换掉，游客令牌另按 visitorData 区分
pub(super) fn stable_session_cookies(
    cookies: &[CookieEntry],
    host: &str,
) -> BTreeMap<String, String> {
    let mut values = super::account::select_cookie_values(cookies, host);
    values
        .retain(|name, value| !value.is_empty() && STABLE_SESSION_COOKIES.contains(&name.as_str()));
    values
}

pub fn auth_fingerprint(auth: Option<&YouTubeAuth>) -> String {
    let mut hash = Sha256::new();
    hash.update(b"authuser\0");
    hash.update(
        auth.and_then(YouTubeAuth::selected_auth_user)
            .unwrap_or("0")
            .as_bytes(),
    );
    hash.update([0]);
    // Music 和 Web/TV 各自的会话 Cookie 都影响取流身份，域外登录 Cookie 不参与
    for host in ["music.youtube.com", "www.youtube.com"] {
        let values = auth
            .map(|auth| stable_session_cookies(&auth.cookies, host))
            .unwrap_or_default();
        hash.update(host.as_bytes());
        hash.update([0]);
        for (name, value) in values {
            hash.update(name.as_bytes());
            hash.update([0]);
            hash.update(value.as_bytes());
            hash.update([0]);
        }
    }
    hex::encode(hash.finalize())
}

fn config_string(html: &str, keys: &[&str]) -> Option<String> {
    for key in keys {
        let pattern = format!(r#""{}"\s*:\s*("(?:[^"\\]|\\.)*")"#, regex::escape(key));
        if let Some(value) = Regex::new(&pattern)
            .ok()?
            .captures(html)
            .and_then(|capture| capture.get(1))
        {
            if let Ok(value) = serde_json::from_str::<String>(value.as_str()) {
                if !value.trim().is_empty() {
                    return Some(value);
                }
            }
        }
    }
    None
}

fn config_number(html: &str, key: &str) -> Option<u64> {
    let pattern = format!(r#""{}"\s*:\s*"?(\d+)"?"#, regex::escape(key));
    Regex::new(&pattern)
        .ok()?
        .captures(html)?
        .get(1)?
        .as_str()
        .parse()
        .ok()
}

fn parse(html: &str) -> AppResult<PlaybackBootstrap> {
    let logged_in = Regex::new(r#""LOGGED_IN"\s*:\s*true"#)
        .expect("static regex")
        .is_match(html);
    let data_sync_id = config_string(html, &["DATASYNC_ID", "datasyncId"]).unwrap_or_default();
    let mut data_sync = data_sync_id.split("||");
    let first_session = data_sync.next().unwrap_or_default();
    let second_session = data_sync.next().unwrap_or_default();
    let mut config_info = serde_json::json!({});
    for (name, keys) in [
        ("appInstallData", &["appInstallData"][..]),
        ("coldConfigData", &["coldConfigData"][..]),
        (
            "coldHashData",
            &["coldHashData", "SERIALIZED_COLD_HASH_DATA"][..],
        ),
        (
            "hotHashData",
            &["hotHashData", "SERIALIZED_HOT_HASH_DATA"][..],
        ),
    ] {
        if let Some(value) = config_string(html, keys) {
            config_info[name] = serde_json::json!(value);
        }
    }
    let player_js_url = config_string(html, &["PLAYER_JS_URL", "jsUrl", "js"])
        .and_then(|url| super::challenge::trusted_player_script_url(&url))
        .or_else(|| {
            Regex::new(r#"(?i)<script[^>]+src\s*=\s*["']([^"']+/s/player/[^"']+\.js|/s/player/[^"']+\.js)["']"#)
                .ok()?
                .captures_iter(html)
                .find_map(|capture| super::challenge::trusted_player_script_url(capture.get(1)?.as_str()))
        })
        .unwrap_or_default();
    Ok(PlaybackBootstrap {
        api_key: config_string(html, &["INNERTUBE_API_KEY", "innertubeApiKey"])
            .ok_or_else(|| AppError::Api("YouTube playback bootstrap has no API key".into()))?,
        client_version: config_string(
            html,
            &[
                "INNERTUBE_CLIENT_VERSION",
                "INNERTUBE_CONTEXT_CLIENT_VERSION",
                "innertubeContextClientVersion",
            ],
        )
        .unwrap_or_else(|| "1.20260403.09.00".into()),
        visitor_data: config_string(html, &["VISITOR_DATA", "visitorData"]).unwrap_or_default(),
        player_js_url,
        signature_timestamp: config_number(html, "STS")
            .or_else(|| config_number(html, "signatureTimestamp")),
        session_index: config_number(html, "SESSION_INDEX")
            .unwrap_or(0)
            .to_string(),
        user_session_id: config_string(html, &["USER_SESSION_ID"]).unwrap_or_else(|| {
            if second_session.is_empty() {
                first_session
            } else {
                second_session
            }
            .into()
        }),
        delegated_session_id: config_string(html, &["DELEGATED_SESSION_ID"]).unwrap_or_else(|| {
            if second_session.is_empty() {
                ""
            } else {
                first_session
            }
            .into()
        }),
        logged_in,
        remote_host: config_string(html, &["remoteHost"]).unwrap_or_default(),
        config_info,
        rollout_token: config_string(html, &["rolloutToken"]).unwrap_or_default(),
        device_experiment_id: config_string(html, &["deviceExperimentId"]).unwrap_or_default(),
        data_sync_id,
        cookies: Vec::new(),
    })
}

fn cache_key(auth: Option<&YouTubeAuth>, music_context: bool) -> String {
    let locale = super::innertube_locale();
    format!(
        "{}|{music_context}|{}|{}",
        auth_fingerprint(auth),
        locale.0,
        locale.1
    )
}

fn fresh_in_memory(key: &str, auth: Option<&YouTubeAuth>) -> Option<PlaybackBootstrap> {
    let cache = CACHE.lock().ok()?;
    lookup(&cache, key, auth)
}

fn lookup(
    cache: &VecDeque<Cached>,
    key: &str,
    auth: Option<&YouTubeAuth>,
) -> Option<PlaybackBootstrap> {
    let entry = cache
        .iter()
        .find(|entry| entry.key == key && entry.fetched_at.elapsed() < TTL)?;
    let mut value = entry.value.clone();
    value.cookies = current_cookies(
        &value.cookies,
        &entry.auth_cookies,
        auth.map_or(&[][..], |auth| &auth.cookies),
    );
    Some(value)
}

/// 指纹只认稳定 Cookie，存档续期（RotateCookies 换掉 *PSIDTS、SIDCC）后内存里的配置照样命中，
/// 这时 player 请求和令牌页面还带着被顶掉的旧值。拉首页之后存档改过、删掉的键以存档为准，
/// 首页下发而存档没动过的照旧
fn current_cookies(
    bootstrap: &[CookieEntry],
    fetched_with: &[CookieEntry],
    now: &[CookieEntry],
) -> Vec<CookieEntry> {
    let same_key = |a: &CookieEntry, b: &CookieEntry| a.name == b.name && a.domain == b.domain;
    let mut cookies = bootstrap.to_vec();
    for old in fetched_with {
        // 按键删：首页可能已经续过这个键，按旧值比对删不掉续过的那份
        if !now.iter().any(|cookie| same_key(cookie, old)) {
            cookies.retain(|cookie| !same_key(cookie, old));
        }
    }
    for cookie in now.iter().filter(|cookie| !fetched_with.contains(cookie)) {
        cookies.retain(|existing| !same_key(existing, cookie));
        cookies.push(cookie.clone());
    }
    cookies
}

/// 不发请求，只取内存或磁盘快照。快照过了新鲜期但仍在保留期内时照样先拿来起播，
/// 同时后台刷新——这与在线获取失败时回退到快照是同一个取舍
pub(super) fn cached(
    http: &FallbackHttp,
    auth: Option<&YouTubeAuth>,
    music_context: bool,
) -> Option<PlaybackBootstrap> {
    let key = cache_key(auth, music_context);
    if let Some(value) = fresh_in_memory(&key, auth) {
        return Some(value);
    }
    let (value, age) = snapshot_path(auth, music_context)
        .and_then(|path| load_snapshot(&path, &key, auth, now_ms()))?;
    if age >= TTL.as_millis() as u64 {
        refresh_in_background(http, auth, music_context);
    }
    Some(value)
}

pub(super) fn refresh_in_background(
    http: &FallbackHttp,
    auth: Option<&YouTubeAuth>,
    music_context: bool,
) {
    let key = cache_key(auth, music_context);
    if !REFRESHING
        .lock()
        .map(|mut keys| keys.insert(key.clone()))
        .unwrap_or(false)
    {
        return;
    }
    let http = http.clone();
    let auth = auth.cloned();
    tokio::spawn(async move {
        tokio::time::sleep(super::BACKGROUND_WARMUP_DELAY).await;
        let _ = fetch(&http, auth.as_ref(), music_context, false).await;
        if let Ok(mut keys) = REFRESHING.lock() {
            keys.remove(&key);
        }
    });
}

pub(super) async fn fetch(
    http: &FallbackHttp,
    auth: Option<&YouTubeAuth>,
    music_context: bool,
    force_refresh: bool,
) -> AppResult<PlaybackBootstrap> {
    let key = cache_key(auth, music_context);
    if !force_refresh {
        if let Some(value) = fresh_in_memory(&key, auth) {
            return Ok(value);
        }
    }
    let archived = if force_refresh {
        None
    } else {
        snapshot_path(auth, music_context)
            .and_then(|path| load_snapshot(&path, &key, auth, now_ms()))
    };
    if let Some((value, age)) = &archived {
        if *age < TTL.as_millis() as u64 {
            return Ok(value.clone());
        }
    }
    let started = Instant::now();
    let fetched = fetch_live(http, auth, music_context).await;
    log::info!(
        target: "youtube-playback",
        "bootstrap fetched music={music_context}, ok={}, archived={}, elapsed_ms={}",
        fetched.is_ok(),
        archived.is_some(),
        started.elapsed().as_millis(),
    );
    let bootstrap = match fetched {
        Ok(value) => value,
        Err(error) => return archived.map(|(value, _)| value).ok_or(error),
    };
    if let Some(path) = snapshot_path(auth, music_context) {
        let _ = save_snapshot(&path, &key, &bootstrap, now_ms());
    }
    if let Ok(mut cache) = CACHE.lock() {
        remember(
            &mut cache,
            Cached {
                key,
                value: bootstrap.clone(),
                auth_cookies: auth.map(|auth| auth.cookies.clone()).unwrap_or_default(),
                fetched_at: Instant::now(),
            },
        );
    }
    Ok(bootstrap)
}

fn remember(cache: &mut VecDeque<Cached>, entry: Cached) {
    cache.retain(|cached| cached.key != entry.key);
    cache.push_back(entry);
    while cache.len() > MAX_CACHED {
        cache.pop_front();
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

fn snapshot_path(auth: Option<&YouTubeAuth>, music_context: bool) -> Option<std::path::PathBuf> {
    dirs_next::cache_dir().map(|root| {
        root.join("NeriPlayer")
            .join("youtube-playback")
            .join(snapshot_file_name(auth, music_context))
    })
}

/// 登录用户搜索、取歌词走的是游客 music 页，和自己的那份共用一个文件会互相覆盖
fn snapshot_file_name(auth: Option<&YouTubeAuth>, music_context: bool) -> &'static str {
    match (auth.is_some_and(YouTubeAuth::has_login), music_context) {
        (true, true) => "bootstrap-music.json",
        (false, true) => "bootstrap-music-guest.json",
        (_, false) => "bootstrap-web.json",
    }
}

fn load_snapshot(
    path: &std::path::Path,
    key: &str,
    auth: Option<&YouTubeAuth>,
    now: u64,
) -> Option<(PlaybackBootstrap, u64)> {
    if std::fs::metadata(path).ok()?.len() > 256 * 1024 {
        return None;
    }
    let snapshot: Snapshot = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let age = now.checked_sub(snapshot.fetched_at_ms)?;
    if snapshot.version != SNAPSHOT_VERSION
        || snapshot.key != key
        || age >= SNAPSHOT_TTL_MS
        || snapshot.value.api_key.is_empty()
        || super::challenge::trusted_player_script_url(&snapshot.value.player_js_url).is_none()
        || (auth.is_some_and(YouTubeAuth::has_login) && !snapshot.value.logged_in)
    {
        return None;
    }
    let mut value = snapshot.value;
    value.cookies = auth.map(|auth| auth.cookies.clone()).unwrap_or_default();
    Some((value, age))
}

fn save_snapshot(
    path: &std::path::Path,
    key: &str,
    value: &PlaybackBootstrap,
    now: u64,
) -> std::io::Result<()> {
    if value.api_key.is_empty()
        || super::challenge::trusted_player_script_url(&value.player_js_url).is_none()
    {
        return Ok(());
    }
    let bytes = serde_json::to_vec(&Snapshot {
        version: SNAPSHOT_VERSION,
        key: key.into(),
        fetched_at_ms: now,
        value: value.clone(),
    })?;
    if bytes.len() > 256 * 1024 {
        return Ok(());
    }
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Missing bootstrap cache directory",
        )
    })?;
    std::fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".bootstrap-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

/// 欧盟、英国出口不带 SOCS 会被 302 到 consent.youtube.com，游客因此拿不到首页配置；登录会话照存档原样发
fn page_cookie_header(values: &BTreeMap<String, String>, authenticated: bool) -> String {
    if !authenticated {
        return super::account::build_cookie_header(values);
    }
    values
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("; ")
}

async fn fetch_live(
    http: &FallbackHttp,
    auth: Option<&YouTubeAuth>,
    music_context: bool,
) -> AppResult<PlaybackBootstrap> {
    let authenticated = auth.is_some_and(YouTubeAuth::has_login);
    let auth_user = auth.and_then(YouTubeAuth::selected_auth_user);
    let cookie_values = auth
        .map(|auth| {
            super::account::select_cookie_values(
                &auth.cookies,
                if music_context {
                    "music.youtube.com"
                } else {
                    "www.youtube.com"
                },
            )
        })
        .unwrap_or_default();
    let cookie_header = page_cookie_header(&cookie_values, authenticated);
    let page_url = if music_context {
        "https://music.youtube.com/"
    } else {
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ&bpctr=9999999999&has_verified=1"
    };
    let mut response = http
        .send(|client| {
            let request = client
                .get(page_url)
                .header("User-Agent", super::client::USER_AGENT)
                .header(
                    "Accept-Language",
                    format!("{},en;q=0.8", super::innertube_locale().0),
                );
            let request = super::account::apply_auth_user(request, auth_user);
            if cookie_header.is_empty() {
                request
            } else {
                request.header("Cookie", &cookie_header)
            }
        })
        .await?
        .error_for_status()?;
    if response.url().scheme() != "https"
        || response.url().port_or_known_default() != Some(443)
        || !matches!(
            response.url().host_str(),
            Some("music.youtube.com" | "www.youtube.com")
        )
    {
        return Err(AppError::Api(
            "YouTube playback bootstrap redirected to login or an untrusted host".into(),
        ));
    }
    let observed = response
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok().map(String::from))
        .collect::<Vec<_>>();
    let host = response.url().host_str().unwrap_or_default().to_string();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len().saturating_add(chunk.len()) > MAX_HTML_BYTES {
            return Err(AppError::Api("YouTube bootstrap exceeds size limit".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    let html = String::from_utf8(bytes)
        .map_err(|_| AppError::Api("YouTube bootstrap is not UTF-8".into()))?;
    let mut bootstrap = parse(&html)?;
    if let Some(auth_user) = auth_user {
        bootstrap.session_index = auth_user.to_string();
    }
    if authenticated && !bootstrap.logged_in {
        return Err(AppError::Api(
            "YouTube playback bootstrap rejected login session".into(),
        ));
    }
    bootstrap.cookies = auth.map(|auth| auth.cookies.clone()).unwrap_or_default();
    // 新的父域值要顶掉它覆盖的旧窄域副本，否则选择器按最具体的域仍会把旧值发给 /player
    let observed = super::session::parse_set_cookie_headers(&observed, &host);
    super::session::replace_covered_cookies(&mut bootstrap.cookies, &observed);
    Ok(bootstrap)
}

pub(super) fn timestamp_from_script(script: &str) -> Option<u64> {
    config_number(script, "signatureTimestamp").or_else(|| {
        Regex::new(r"\bsignatureTimestamp\s*:\s*(\d+)")
            .ok()?
            .captures(script)?
            .get(1)?
            .as_str()
            .parse()
            .ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_bootstrap_fingerprint_distinguishes_selected_accounts() {
        let mut auth: YouTubeAuth = serde_json::from_value(serde_json::json!({
            "cookies": [{"name":"SAPISID", "value":"fixture", "domain":".youtube.com"}],
        }))
        .unwrap();
        let default = auth_fingerprint(Some(&auth));
        auth.auth_user = Some("2".into());
        assert_ne!(default, auth_fingerprint(Some(&auth)));
    }

    #[test]
    fn parses_dynamic_bootstrap_with_json_escapes_and_account_context() {
        let value = parse(r#"{"INNERTUBE_API_KEY":"key","VISITOR_DATA":"visit\u006fr","INNERTUBE_CLIENT_VERSION":"1.20260403.09.00","PLAYER_JS_URL":"\/s\/player\/abc\/base.js","STS":1234,"SESSION_INDEX":2,"LOGGED_IN":true,"DATASYNC_ID":"page||session"}"#).unwrap();
        assert_eq!(value.visitor_data, "visitor");
        assert_eq!(
            value.player_js_url,
            "https://www.youtube.com/s/player/abc/base.js"
        );
        assert_eq!(value.signature_timestamp, Some(1234));
        assert_eq!(value.session_index, "2");
        assert_eq!(value.user_session_id, "session");
        assert_eq!(value.delegated_session_id, "page");
        assert!(value.logged_in);
    }

    #[test]
    fn gvs_token_identity_binds_to_the_bootstrap_session_and_ignores_a_logged_out_datasync_id() {
        let logged_in = parse(r#"{"INNERTUBE_API_KEY":"key","VISITOR_DATA":"visitor","LOGGED_IN":true,"DATASYNC_ID":"account||session"}"#).unwrap();
        assert_eq!(logged_in.po_token_identity(), "account||session");
        // 游客页面同样带 "V…||" 形式的 DATASYNC_ID，拿它当身份 googlevideo 不认
        let logged_out = parse(
            r#"{"INNERTUBE_API_KEY":"key","VISITOR_DATA":"visitor","DATASYNC_ID":"Vvisitor||"}"#,
        )
        .unwrap();
        assert_eq!(logged_out.po_token_identity(), "visitor");
        let missing =
            parse(r#"{"INNERTUBE_API_KEY":"key","VISITOR_DATA":"visitor","LOGGED_IN":true}"#)
                .unwrap();
        assert_eq!(missing.po_token_identity(), "visitor");
    }

    fn cookie(name: &str, value: &str) -> CookieEntry {
        CookieEntry {
            name: name.into(),
            value: value.into(),
            domain: ".youtube.com".into(),
        }
    }

    fn auth_with(cookies: Vec<CookieEntry>, auth_user: Option<&str>) -> YouTubeAuth {
        YouTubeAuth {
            cookies,
            nickname: None,
            avatar_url: None,
            auth_user: auth_user.map(String::from),
        }
    }

    #[test]
    fn auth_fingerprint_survives_renewal_but_not_an_account_or_session_switch() {
        let session = vec![
            cookie("SAPISID", "sap"),
            cookie("SID", "test-session"),
            cookie("__Secure-1PSID", "psid"),
            cookie("__Secure-1PSIDTS", "ts-a"),
            cookie("SIDCC", "cc-a"),
            cookie("LOGIN_INFO", "login-a"),
        ];
        let first = auth_fingerprint(Some(&auth_with(session.clone(), Some("1"))));
        assert!(!first.contains("test-session"));
        // 续期和页面保鲜换掉的 Cookie 不算换会话
        let mut renewed = session.clone();
        for (name, value) in [
            ("__Secure-1PSIDTS", "ts-b"),
            ("SIDCC", "cc-b"),
            ("LOGIN_INFO", "login-b"),
        ] {
            renewed.iter_mut().find(|c| c.name == name).unwrap().value = value.into();
        }
        renewed.extend([
            cookie("YSC", "ysc"),
            cookie("VISITOR_INFO1_LIVE", "visitor"),
            cookie("__Secure-3PSIDCC", "cc"),
        ]);
        assert_eq!(
            first,
            auth_fingerprint(Some(&auth_with(renewed, Some("1"))))
        );
        let mut switched = session.clone();
        switched
            .iter_mut()
            .find(|c| c.name == "__Secure-1PSID")
            .unwrap()
            .value = "other-session".into();
        assert_ne!(
            first,
            auth_fingerprint(Some(&auth_with(switched, Some("1"))))
        );
        assert_ne!(
            first,
            auth_fingerprint(Some(&auth_with(session, Some("0"))))
        );
    }

    #[test]
    fn a_cached_bootstrap_sends_the_cookies_the_session_was_renewed_with() {
        let fetched_with = vec![
            cookie("SAPISID", "sap"),
            cookie("__Secure-1PSIDTS", "ts-a"),
            cookie("SIDCC", "cc-a"),
            cookie("LOGIN_INFO", "login"),
        ];
        let auth = auth_with(fetched_with.clone(), Some("1"));
        // 首页响应顺带续了 SIDCC，又发了访客 Cookie
        let mut value = parse(r#"{"INNERTUBE_API_KEY":"key","LOGGED_IN":true}"#).unwrap();
        value.cookies = fetched_with.clone();
        value.cookies[2].value = "cc-page".into();
        value.cookies.push(cookie("YSC", "ysc"));
        let key = cache_key(Some(&auth), true);
        let cache = VecDeque::from([Cached {
            key: key.clone(),
            value,
            auth_cookies: fetched_with.clone(),
            fetched_at: Instant::now(),
        }]);
        let value_of = |cookies: &[CookieEntry], name: &str| {
            cookies
                .iter()
                .find(|cookie| cookie.name == name)
                .map(|cookie| cookie.value.clone())
        };
        let unchanged = lookup(&cache, &key, Some(&auth)).unwrap().cookies;
        assert_eq!(value_of(&unchanged, "SIDCC").as_deref(), Some("cc-page"));
        assert_eq!(value_of(&unchanged, "YSC").as_deref(), Some("ysc"));
        // RotateCookies 换掉了 *PSIDTS 并删掉了 LOGIN_INFO：指纹不变照样命中，但要带上新值
        let mut renewed = fetched_with.clone();
        renewed[1].value = "ts-b".into();
        renewed.remove(3);
        let renewed = auth_with(renewed, Some("1"));
        assert_eq!(key, cache_key(Some(&renewed), true));
        let cookies = lookup(&cache, &key, Some(&renewed)).unwrap().cookies;
        assert_eq!(
            value_of(&cookies, "__Secure-1PSIDTS").as_deref(),
            Some("ts-b")
        );
        assert_eq!(value_of(&cookies, "SIDCC").as_deref(), Some("cc-page"));
        assert_eq!(value_of(&cookies, "YSC").as_deref(), Some("ysc"));
        assert!(value_of(&cookies, "LOGIN_INFO").is_none());
        assert_eq!(
            cookies
                .iter()
                .filter(|cookie| cookie.name == "__Secure-1PSIDTS")
                .count(),
            1
        );
        // 存档删掉了首页续过的 SIDCC：续出来的那份也不能再带
        let mut dropped = fetched_with.clone();
        dropped.remove(2);
        let dropped = auth_with(dropped, Some("1"));
        assert_eq!(key, cache_key(Some(&dropped), true));
        let cookies = lookup(&cache, &key, Some(&dropped)).unwrap().cookies;
        assert!(value_of(&cookies, "SIDCC").is_none());
        assert_eq!(value_of(&cookies, "YSC").as_deref(), Some("ysc"));
    }

    #[test]
    fn guest_and_signed_in_bootstraps_do_not_evict_each_other() {
        let auth = auth_with(vec![cookie("SAPISID", "account")], None);
        // 登录用户播放要用自己的 music 页和匿名 www 页，搜索、歌词再要一份游客 music 页
        let users = [(Some(&auth), true), (None, false), (None, true)];
        let mut files = users.map(|(auth, music)| snapshot_file_name(auth, music));
        files.sort_unstable();
        assert!(files.windows(2).all(|pair| pair[0] != pair[1]));

        let mut cache = VecDeque::new();
        for _ in 0..2 {
            for (auth, music) in users {
                remember(
                    &mut cache,
                    Cached {
                        key: cache_key(auth, music),
                        value: parse(r#"{"INNERTUBE_API_KEY":"key"}"#).unwrap(),
                        auth_cookies: Vec::new(),
                        fetched_at: Instant::now(),
                    },
                );
            }
        }
        assert_eq!(cache.len(), users.len());
        for (auth, music) in users {
            assert!(lookup(&cache, &cache_key(auth, music), auth).is_some());
        }
        for index in 0..10 {
            remember(
                &mut cache,
                Cached {
                    key: index.to_string(),
                    value: parse(r#"{"INNERTUBE_API_KEY":"key"}"#).unwrap(),
                    auth_cookies: Vec::new(),
                    fetched_at: Instant::now(),
                },
            );
        }
        assert_eq!(cache.len(), MAX_CACHED);
    }

    #[test]
    fn consent_cookie_is_added_for_guests_only() {
        let guest = BTreeMap::new();
        assert_eq!(page_cookie_header(&guest, false), "SOCS=CAI");
        let session = BTreeMap::from([("SAPISID".to_string(), "account".to_string())]);
        assert_eq!(page_cookie_header(&session, true), "SAPISID=account");
    }

    #[test]
    fn guest_fingerprint_ignores_visitor_cookies() {
        let guest = auth_with(
            vec![
                cookie("VISITOR_INFO1_LIVE", "visitor-a"),
                cookie("YSC", "ysc-a"),
                cookie("SID", ""),
            ],
            None,
        );
        let constant = auth_fingerprint(None);
        assert_eq!(constant, auth_fingerprint(Some(&guest)));
        let rotated = auth_with(vec![cookie("VISITOR_INFO1_LIVE", "visitor-b")], None);
        assert_eq!(constant, auth_fingerprint(Some(&rotated)));
    }

    #[test]
    fn fingerprint_covers_both_player_cookie_views_and_ignores_unrelated_domains() {
        let mut auth = YouTubeAuth {
            cookies: vec![
                CookieEntry {
                    name: "SAPISID".into(),
                    value: "music-session".into(),
                    domain: "music.youtube.com".into(),
                },
                CookieEntry {
                    name: "SAPISID".into(),
                    value: "web-session".into(),
                    domain: "www.youtube.com".into(),
                },
                CookieEntry {
                    name: "SAPISID".into(),
                    value: "foreign-session".into(),
                    domain: "accounts.google.com".into(),
                },
            ],
            nickname: None,
            avatar_url: None,
            auth_user: None,
        };
        let initial = auth_fingerprint(Some(&auth));
        auth.cookies[1].value = "web-rotated".into();
        let web_rotated = auth_fingerprint(Some(&auth));
        assert_ne!(initial, web_rotated);
        auth.cookies[0].value = "music-rotated".into();
        let both_rotated = auth_fingerprint(Some(&auth));
        assert_ne!(web_rotated, both_rotated);
        auth.cookies[2].value = "foreign-rotated".into();
        assert_eq!(both_rotated, auth_fingerprint(Some(&auth)));
        auth.cookies.reverse();
        assert_eq!(both_rotated, auth_fingerprint(Some(&auth)));
    }

    #[test]
    fn reads_signature_timestamp_from_player_script() {
        assert_eq!(
            timestamp_from_script("var config={signatureTimestamp:12345};"),
            Some(12345)
        );
    }

    #[test]
    fn dynamic_web_context_and_script_tag_fallback_match_android() {
        let value = parse(r#"<script>ytcfg.set({"INNERTUBE_API_KEY":"key","innertubeContextClientVersion":"dynamic","DATASYNC_ID":"derived-page||derived-user","USER_SESSION_ID":"explicit-user","DELEGATED_SESSION_ID":"explicit-page","remoteHost":"remote","appInstallData":"install","coldConfigData":"config","SERIALIZED_COLD_HASH_DATA":"cold","hotHashData":"hot","rolloutToken":"rollout","deviceExperimentId":"device"});</script><script src="/s/player/abc/base.js"></script>"#).unwrap();
        assert_eq!(value.client_version, "dynamic");
        assert_eq!(
            value.player_js_url,
            "https://www.youtube.com/s/player/abc/base.js"
        );
        assert_eq!(value.user_session_id, "explicit-user");
        assert_eq!(value.delegated_session_id, "explicit-page");
        assert_eq!(value.config_info["coldHashData"], "cold");
        assert_eq!(value.config_info["hotHashData"], "hot");
        assert_eq!(value.remote_host, "remote");
        assert_eq!(value.rollout_token, "rollout");
        assert_eq!(value.device_experiment_id, "device");
    }

    #[test]
    fn persisted_bootstrap_never_archives_cookies_and_checks_identity_and_age() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bootstrap.json");
        let mut value = parse(r#"{"INNERTUBE_API_KEY":"key","PLAYER_JS_URL":"/s/player/abc/base.js","LOGGED_IN":true}"#).unwrap();
        value.cookies.push(CookieEntry {
            name: "SAPISID".into(),
            value: "not-on-disk".into(),
            domain: ".youtube.com".into(),
        });
        save_snapshot(&path, "account-one", &value, 100).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("not-on-disk"));
        assert!(!saved.contains("cookies"));
        assert!(load_snapshot(&path, "account-one", None, 101)
            .unwrap()
            .0
            .cookies
            .is_empty());
        assert!(load_snapshot(&path, "account-two", None, 101).is_none());
        assert!(load_snapshot(&path, "account-one", None, 99).is_none());
        assert!(load_snapshot(&path, "account-one", None, 100 + SNAPSHOT_TTL_MS).is_none());
        assert!(load_snapshot(&path, "account-one", None, 100 + SNAPSHOT_TTL_MS - 1).is_some());
        let auth = YouTubeAuth {
            cookies: value.cookies.clone(),
            nickname: None,
            avatar_url: None,
            auth_user: None,
        };
        assert_eq!(
            load_snapshot(&path, "account-one", Some(&auth), 101)
                .unwrap()
                .0
                .cookies[0]
                .value,
            "not-on-disk"
        );
        value.logged_in = false;
        save_snapshot(&path, "account-one", &value, 100).unwrap();
        assert!(load_snapshot(&path, "account-one", Some(&auth), 101).is_none());
        let mut snapshot: Snapshot =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        snapshot.version += 1;
        std::fs::write(&path, serde_json::to_vec(&snapshot).unwrap()).unwrap();
        assert!(load_snapshot(&path, "account-one", None, 101).is_none());
    }
}
