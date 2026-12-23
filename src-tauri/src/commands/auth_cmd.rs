use serde::Serialize;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent};

// 三平台登录/登出命令
use crate::auth::cookies;
use crate::state::AppState;
use crate::webview_args::MainBrowserArgs;
use neri_common::error::{AppError, AppResult};
use neri_platform::api::youtube::account::{
    sent_login_credentials, YouTubeAccountProfile, YouTubeAccountProfileResult, YouTubeProfileLoad,
};
use neri_platform::api::youtube::client::YouTubeSessionUpdate;
use neri_platform::auth::cookie_jar;
use neri_platform::auth::coordination::{AuthOperation, AuthOperations, AuthPlatform};
use neri_platform::auth::state::{
    AuthInfo, AuthState, AuthStatusResponse, BiliAuth, CookieEntry, NeteaseAuth, YouTubeAuth,
};

const BILIBILI_LOGIN_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
const AUTH_PROFILE_REFRESH_TIMEOUT: Duration = Duration::from_secs(12);

struct PendingLogin<'a> {
    app: &'a AppHandle,
    state: &'a AppState,
    operation: AuthOperation,
}

impl<'a> PendingLogin<'a> {
    fn new(app: &'a AppHandle, state: &'a AppState, platform: AuthPlatform) -> Self {
        let operation = state.auth_operations.lock().begin_login(platform);
        Self {
            app,
            state,
            operation,
        }
    }
}

impl Drop for PendingLogin<'_> {
    fn drop(&mut self) {
        self.state
            .auth_operations
            .lock()
            .finish_login(self.operation);
        schedule_missing_account_profiles(self.app, self.state);
    }
}

fn login_window_label(operation: AuthOperation) -> String {
    format!(
        "{}-login-{}",
        operation.platform.as_str(),
        operation.generation()
    )
}

// 登录检测机制：
// 打开 WebviewWindow 加载平台登录页
// 每 800ms 调用 Tauri 内置 cookies_for_url() 读取 Cookie（含 HttpOnly）
// 检测到 sentinel cookie 后关闭窗口，保存 cookie

/// 登录页的渲染进程崩了就地重新加载，不让用户对着一个空白的登录窗口
fn watch_login_page(app: &AppHandle, window: &tauri::WebviewWindow) {
    #[cfg(windows)]
    crate::startup::webview_watch::install(app, window);
    #[cfg(target_os = "linux")]
    crate::startup::webkit_watch::install(app, window);
    // macOS 上 Tauri 自己会重新加载
    #[cfg(not(any(windows, target_os = "linux")))]
    let _ = (app, window);
}

fn track_login_window_close<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
) -> Arc<AtomicBool> {
    let close_requested = Arc::new(AtomicBool::new(false));
    let event_close_requested = close_requested.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            event_close_requested.store(true, Ordering::Release);
        }
        WindowEvent::Destroyed => {
            event_close_requested.store(true, Ordering::Release);
        }
        _ => {}
    });
    close_requested
}

fn cookie_domain_matches_urls(cookie_domain: &str, cookie_urls: &[&str]) -> bool {
    let cookie_domain = cookie_domain.trim_start_matches('.').to_ascii_lowercase();
    if cookie_domain.is_empty() {
        return false;
    }

    cookie_urls.iter().any(|url_str| {
        url::Url::parse(url_str)
            .ok()
            .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
            .is_some_and(|host| {
                host == cookie_domain || host.ends_with(&format!(".{cookie_domain}"))
            })
    })
}

fn insert_cookie_entry(
    entries: &mut Vec<CookieEntry>,
    name: String,
    value: String,
    domain: String,
) {
    if entries
        .iter()
        .any(|entry| entry.name == name && entry.domain == domain)
    {
        return;
    }
    entries.push(CookieEntry {
        name,
        value,
        domain,
    });
}

fn read_webview_cookies<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    cookie_urls: &[&str],
) -> Vec<CookieEntry> {
    let mut entries = Vec::new();

    if let Ok(all_cookies) = window.cookies() {
        for cookie in all_cookies {
            let domain = cookie.domain().unwrap_or("").to_string();
            if !cookie_domain_matches_urls(&domain, cookie_urls) {
                continue;
            }
            insert_cookie_entry(
                &mut entries,
                cookie.name().to_string(),
                cookie.value().to_string(),
                domain,
            );
        }
    }

    // URL 查询保留为跨平台兜底，避免全量 Cookie API 在旧版 WebView 上不可用
    for url_str in cookie_urls {
        let Ok(url) = url::Url::parse(url_str) else {
            continue;
        };
        let Ok(cookies) = window.cookies_for_url(url) else {
            continue;
        };
        for cookie in cookies {
            insert_cookie_entry(
                &mut entries,
                cookie.name().to_string(),
                cookie.value().to_string(),
                cookie.domain().unwrap_or("").to_string(),
            );
        }
    }

    entries
}

fn has_login_cookie(entries: &[CookieEntry], sentinel_cookie: &str) -> bool {
    login_sentinel_value(entries, sentinel_cookie).is_some()
}

fn login_sentinel_value(entries: &[CookieEntry], sentinel_cookie: &str) -> Option<String> {
    if sentinel_cookie == "SAPISID" {
        return neri_platform::auth::state::youtube_sapisid(entries).map(String::from);
    }
    entries
        .iter()
        .find(|entry| entry.name == sentinel_cookie && !entry.value.is_empty())
        .map(|entry| entry.value.clone())
}

fn has_completed_login(
    entries: &[CookieEntry],
    sentinel_cookie: &str,
    current_url: Option<&url::Url>,
    required_host: Option<&str>,
) -> bool {
    if !has_login_cookie(entries, sentinel_cookie) {
        return false;
    }

    required_host.is_none_or(|host| {
        current_url
            .and_then(url::Url::host_str)
            .is_some_and(|current_host| current_host.eq_ignore_ascii_case(host))
    })
}

fn has_new_completed_login(
    entries: &[CookieEntry],
    sentinel_cookie: &str,
    initial_sentinel: Option<&str>,
    initial_url: Option<&url::Url>,
    current_url: Option<&url::Url>,
    required_host: Option<&str>,
) -> bool {
    if !has_completed_login(entries, sentinel_cookie, current_url, required_host) {
        return false;
    }

    match (
        initial_sentinel,
        login_sentinel_value(entries, sentinel_cookie),
    ) {
        (Some(initial), Some(current)) if initial != current => true,
        // 同账号重新授权时平台可能保留原 sentinel 值。只要窗口已离开初始登录页，
        // 且 Cookie/目标 Host 都满足，就不能继续等一个永远不会变化的值
        (Some(_), Some(_)) => matches!(
            (initial_url, current_url),
            (Some(initial), Some(current)) if initial != current
        ),
        (Some(_), None) => false,
        (None, Some(_)) => true,
        (None, None) => false,
    }
}

async fn fetch_youtube_profile(
    state: &AppState,
    auth: &YouTubeAuth,
) -> AppResult<YouTubeAccountProfileResult> {
    let jar = isolated_cookie_jar(&auth.cookies);
    let (http, alternate) = state.auth_http_clients(jar)?;
    let client = neri_platform::api::youtube::client::YouTubeClient::with_transport(
        neri_platform::api::transport::FallbackHttp::with_fallback(
            &http,
            &alternate,
            "youtube-auth",
        ),
    );
    client.get_account_profile(auth).await
}

fn isolated_cookie_jar(entries: &[CookieEntry]) -> Arc<reqwest::cookie::Jar> {
    let jar = Arc::new(reqwest::cookie::Jar::default());
    cookie_jar::inject_cookies(&jar, entries);
    jar
}

fn filter_youtube_login_cookies(entries: &mut Vec<CookieEntry>) {
    entries.retain(|entry| {
        neri_platform::api::youtube::session::canonical_cookie_key(&entry.name).is_some()
    });
}

fn netease_auth_client(
    state: &AppState,
    jar: &Arc<reqwest::cookie::Jar>,
) -> AppResult<neri_platform::api::netease::client::NeteaseClient> {
    let (http, alternate) = state.auth_http_clients(jar.clone())?;
    Ok(
        neri_platform::api::netease::client::NeteaseClient::with_fallback(&http, &alternate)
            .with_cookie_jar(jar.clone()),
    )
}

fn bilibili_auth_client(
    state: &AppState,
    jar: &Arc<reqwest::cookie::Jar>,
) -> AppResult<neri_platform::api::bilibili::client::BiliClient> {
    let (http, alternate) = state.auth_http_clients(jar.clone())?;
    Ok(
        neri_platform::api::bilibili::client::BiliClient::with_transport(
            neri_platform::api::transport::FallbackHttp::with_fallback(
                &http,
                &alternate,
                "bilibili-auth",
            ),
        )
        .with_cookie_jar(jar.clone()),
    )
}

fn commit_login(
    app: &AppHandle,
    state: &AppState,
    operation: AuthOperation,
    mut candidate: AuthState,
    jar: &Arc<reqwest::cookie::Jar>,
) -> AppResult<AuthInfo> {
    cookie_jar::sync_auth_from_jar(jar, &mut candidate);
    let mut operations = state.auth_operations.lock();
    let mut auth = state.auth.lock();
    let info = commit_login_state(
        &operations,
        &mut auth,
        &state.cookie_jar,
        operation,
        candidate,
    )?;
    // 重新登录期间沿用的失效标记属于被替换掉的旧会话
    operations.clear_session_expired(operation);
    if operation.platform == AuthPlatform::Youtube {
        reset_youtube_session_gates(state);
    }
    cookies::save_auth(app, &auth);
    Ok(info)
}

/// 换号（登录、导入、登出）后新会话不能继承旧账号的续期退避与熔断（对齐 Android resetForAccountChange）。
/// 调用方已持有 auth_operations 与 auth 锁，闸门锁排在它们之后
pub(crate) fn reset_youtube_session_gates(state: &AppState) {
    let mut page_gate = state.youtube_refresh.lock();
    let mut rotation_gate = state.youtube_cookie_rotation.lock();
    neri_platform::api::youtube::refresh::reset_for_account_change(
        &mut page_gate,
        &mut rotation_gate,
    );
}

fn commit_login_state(
    operations: &AuthOperations,
    auth: &mut AuthState,
    shared_jar: &Arc<reqwest::cookie::Jar>,
    operation: AuthOperation,
    candidate: AuthState,
) -> AppResult<AuthInfo> {
    if !operations.is_current(operation) {
        return Err(AppError::Other(
            "Authentication superseded by a newer operation".into(),
        ));
    }
    cookie_jar::expire_platform_cookies(shared_jar, auth, operation.platform.as_str());
    cookie_jar::inject_all(shared_jar, &candidate);
    match operation.platform {
        AuthPlatform::Netease => auth.netease = candidate.netease,
        AuthPlatform::Bilibili => auth.bilibili = candidate.bilibili,
        AuthPlatform::Youtube => auth.youtube = candidate.youtube,
    }
    let status = auth.to_status_response();
    Ok(match operation.platform {
        AuthPlatform::Netease => status.netease,
        AuthPlatform::Bilibili => status.bilibili,
        AuthPlatform::Youtube => status.youtube,
    })
}

fn apply_youtube_profile(auth: &mut YouTubeAuth, profile: YouTubeAccountProfile) {
    if profile.nickname.is_some() {
        auth.nickname = profile.nickname;
    }
    if profile.avatar_url.is_some() {
        auth.avatar_url = profile.avatar_url;
    }
}

async fn apply_youtube_profile_best_effort(state: &AppState, auth: &mut YouTubeAuth) {
    match fetch_youtube_profile(state, auth).await {
        Ok(YouTubeAccountProfileResult::Loaded(profile)) => apply_youtube_profile(auth, profile),
        Ok(other) => log::warn!(target: "auth", "YouTube 账号资料不可用: {other:?}"),
        Err(e) => log::warn!(target: "auth", "YouTube 账号资料获取失败: {}", e),
    }
}

fn youtube_auth_info(auth: &YouTubeAuth) -> AuthInfo {
    AuthInfo {
        platform: "youtube".into(),
        logged_in: auth.has_login(),
        account_id: None,
        nickname: auth.nickname.clone(),
        avatar_url: auth.avatar_url.clone(),
    }
}

fn youtube_auth_matches(left: &YouTubeAuth, right: &YouTubeAuth) -> bool {
    left.get_sapisid()
        .zip(right.get_sapisid())
        .is_some_and(|(left, right)| left == right)
        && left.selected_auth_user().unwrap_or("0") == right.selected_auth_user().unwrap_or("0")
}

fn with_current_youtube_session<T>(
    operations: &parking_lot::Mutex<AuthOperations>,
    auth: &parking_lot::Mutex<AuthState>,
    operation: AuthOperation,
    previous: &YouTubeAuth,
    update: impl FnOnce() -> T,
) -> Option<T> {
    let operations = operations.lock();
    if !operations.is_current(operation) {
        return None;
    }
    let auth = auth.lock();
    let saved = auth.youtube.as_ref().filter(|saved| saved.has_login())?;
    if !youtube_auth_matches(saved, previous) || !youtube_rotating_cookies_match(saved, previous) {
        return None;
    }
    Some(update())
}

fn netease_verified_account_id(account: &serde_json::Value) -> Option<u64> {
    if account["code"].as_i64() != Some(200) {
        return None;
    }
    [&account["profile"]["userId"], &account["account"]["id"]]
        .into_iter()
        .find_map(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|value| value.trim().parse().ok()))
                .filter(|id| *id > 0)
        })
}

fn bili_verified_nav_mid(info: &serde_json::Value, entries: &[CookieEntry]) -> Option<u64> {
    if info["code"].as_i64() != Some(0) || info["data"]["isLogin"].as_bool() != Some(true) {
        return None;
    }
    // nav 属于服务端验证的当前会话，不能让旧 DedeUserID 覆盖它
    info["data"]["mid"]
        .as_u64()
        .or_else(|| {
            info["data"]["mid"]
                .as_str()
                .and_then(|value| value.trim().parse().ok())
        })
        .filter(|mid| *mid > 0)
        .or_else(|| {
            entries
                .iter()
                .find(|entry| entry.name == "DedeUserID")
                .and_then(|entry| entry.value.trim().parse().ok())
                .filter(|mid| *mid > 0)
        })
}

#[cfg(test)]
mod tests {
    use super::{
        bili_verified_nav_mid, cookie_domain_matches_urls, has_completed_login,
        has_new_completed_login, netease_verified_account_id,
    };
    use neri_platform::auth::state::CookieEntry;

    #[test]
    fn new_web_login_has_its_own_window_while_the_previous_poll_is_still_running() {
        let mut operations = neri_platform::auth::coordination::AuthOperations::default();
        for platform in neri_platform::auth::coordination::AuthPlatform::ALL {
            let old = operations.begin_login(platform);
            let current = operations.begin_login(platform);
            let old_label = super::login_window_label(old);
            let current_label = super::login_window_label(current);
            assert_ne!(old_label, current_label);
            assert!(current_label.starts_with(&format!("{}-login-", platform.as_str())));
            assert!(!operations.is_current(old));
        }
    }

    #[test]
    fn rejected_candidate_cookies_cannot_replace_a_new_login_or_restore_a_logout() {
        use reqwest::cookie::CookieStore;
        let entry = |value: &str| CookieEntry {
            name: "MUSIC_U".into(),
            value: value.into(),
            domain: "music.163.com".into(),
        };
        let url = "https://music.163.com".parse().unwrap();
        for current in [Some("new-login"), None] {
            let shared = super::isolated_cookie_jar(
                &current.map(|value| vec![entry(value)]).unwrap_or_default(),
            );
            let candidate = super::isolated_cookie_jar(&[entry("candidate")]);
            super::cookie_jar::inject_cookies(&candidate, &[entry("candidate-server-response")]);
            drop(candidate);
            let saved = shared
                .cookies(&url)
                .map(|value| value.to_str().unwrap().to_string());
            match current {
                Some(_) => assert!(saved.unwrap().contains("MUSIC_U=new-login")),
                None => assert!(saved.is_none()),
            }
        }
    }

    #[test]
    fn superseded_login_commit_keeps_auth_state_and_shared_cookies_unchanged() {
        use neri_platform::auth::coordination::{AuthOperations, AuthPlatform};
        use reqwest::cookie::CookieStore;
        for platform in AuthPlatform::ALL {
            for logged_out in [false, true] {
                let mut operations = AuthOperations::default();
                let stale = operations.begin_login(platform);
                operations.begin(platform);
                let fixture = serde_json::json!({
                    "netease": {"cookies": [{"name": "MUSIC_U", "value": "current", "domain": "music.163.com"}]},
                    "bilibili": {"cookies": [{"name": "SESSDATA", "value": "current", "domain": ".bilibili.com"}]},
                    "youtube": {"cookies": [{"name": "SAPISID", "value": "current", "domain": ".youtube.com"}]},
                });
                let mut auth: super::AuthState = serde_json::from_value(fixture.clone()).unwrap();
                if logged_out {
                    match platform {
                        AuthPlatform::Netease => auth.netease = None,
                        AuthPlatform::Bilibili => auth.bilibili = None,
                        AuthPlatform::Youtube => auth.youtube = None,
                    }
                }
                let shared = super::isolated_cookie_jar(&[]);
                super::cookie_jar::inject_all(&shared, &auth);
                let urls = [
                    "https://music.163.com",
                    "https://api.bilibili.com",
                    "https://music.youtube.com",
                ];
                let before_cookies: Vec<_> = urls
                    .iter()
                    .map(|url| shared.cookies(&url.parse().unwrap()))
                    .collect();
                let before_auth = serde_json::to_value(&auth).unwrap();
                let mut candidate: super::AuthState = serde_json::from_value(fixture).unwrap();
                candidate.netease.as_mut().unwrap().cookies[0].value = "stale".into();
                candidate.bilibili.as_mut().unwrap().cookies[0].value = "stale".into();
                candidate.youtube.as_mut().unwrap().cookies[0].value = "stale".into();
                let result =
                    super::commit_login_state(&operations, &mut auth, &shared, stale, candidate);
                assert!(result
                    .unwrap_err()
                    .to_string()
                    .contains("Authentication superseded"));
                assert_eq!(serde_json::to_value(&auth).unwrap(), before_auth);
                let after_cookies: Vec<_> = urls
                    .iter()
                    .map(|url| shared.cookies(&url.parse().unwrap()))
                    .collect();
                assert_eq!(
                    after_cookies, before_cookies,
                    "{platform:?}, logged out: {logged_out}"
                );
            }
        }
    }

    #[test]
    fn current_login_commit_replaces_only_its_platform_state_and_cookies() {
        use neri_platform::auth::coordination::{AuthOperations, AuthPlatform};
        use reqwest::cookie::CookieStore;
        let cases = [
            (
                AuthPlatform::Netease,
                "MUSIC_U",
                "music.163.com",
                "https://music.163.com",
                "__csrf",
            ),
            (
                AuthPlatform::Bilibili,
                "SESSDATA",
                ".bilibili.com",
                "https://api.bilibili.com",
                "bili_jct",
            ),
            (
                AuthPlatform::Youtube,
                "SAPISID",
                ".youtube.com",
                "https://music.youtube.com",
                "SIDCC",
            ),
        ];
        for (platform, sentinel, domain, url, jar_only_name) in cases {
            let mut operations = AuthOperations::default();
            let operation = operations.begin_login(platform);
            let mut auth: super::AuthState = serde_json::from_value(serde_json::json!({
                "netease": {"cookies": [{"name": "MUSIC_U", "value": "old", "domain": "music.163.com"}]},
                "bilibili": {"cookies": [{"name": "SESSDATA", "value": "old", "domain": ".bilibili.com"}]},
                "youtube": {"cookies": [{"name": "SAPISID", "value": "old", "domain": ".youtube.com"}]},
            })).unwrap();
            let candidate: super::AuthState = serde_json::from_value(serde_json::json!({
                (platform.as_str()): {"cookies": [{"name": sentinel, "value": "new", "domain": domain}], "nickname": "new account"},
            })).unwrap();
            let shared = super::isolated_cookie_jar(&[]);
            super::cookie_jar::inject_all(&shared, &auth);
            super::cookie_jar::inject_cookies(
                &shared,
                &[CookieEntry {
                    name: jar_only_name.into(),
                    value: "jar-only-old".into(),
                    domain: domain.into(),
                }],
            );
            if platform == AuthPlatform::Youtube {
                super::cookie_jar::inject_cookies(
                    &shared,
                    &[
                        CookieEntry {
                            name: "__Secure-1PSIDTS".into(),
                            value: "first-jar-only".into(),
                            domain: "music.youtube.com".into(),
                        },
                        CookieEntry {
                            name: "__Secure-3PSIDTS".into(),
                            value: "third-jar-only".into(),
                            domain: "music.youtube.com".into(),
                        },
                    ],
                );
            }
            let current_url = url.parse().unwrap();
            assert!(shared
                .cookies(&current_url)
                .unwrap()
                .to_str()
                .unwrap()
                .contains(&format!("{jar_only_name}=jar-only-old")));
            let info =
                super::commit_login_state(&operations, &mut auth, &shared, operation, candidate)
                    .unwrap();
            assert!(info.logged_in);
            assert_eq!(info.nickname.as_deref(), Some("new account"));
            let saved = serde_json::to_value(&auth).unwrap();
            for (other, other_sentinel, _, other_url, _) in cases {
                let expected = if other == platform { "new" } else { "old" };
                assert_eq!(saved[other.as_str()]["cookies"][0]["value"], expected);
                assert!(shared
                    .cookies(&other_url.parse().unwrap())
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .contains(&format!("{other_sentinel}={expected}")));
            }
            let current_cookies = shared.cookies(&current_url).unwrap();
            let current_cookies = current_cookies.to_str().unwrap();
            assert!(
                !current_cookies.contains(&format!("{jar_only_name}=")),
                "{platform:?}"
            );
            if platform == AuthPlatform::Youtube {
                assert!(current_cookies.contains("__Secure-1PSIDTS=first-jar-only"));
                assert!(current_cookies.contains("__Secure-3PSIDTS=third-jar-only"));
            }
        }
    }

    fn youtube_refresh_fixture() -> super::YouTubeAuth {
        serde_json::from_value(serde_json::json!({
            "cookies": [
                {"name": "SAPISID", "value": "identity", "domain": ".youtube.com"},
                {"name": "SID", "value": "sid", "domain": ".youtube.com"},
                {"name": "__Secure-1PSIDTS", "value": "first-old", "domain": ".google.com"},
                {"name": "__Secure-3PSIDTS", "value": "third-old", "domain": ".google.com"},
                {"name": "__Secure-1PSIDTS", "value": "first-youtube", "domain": ".youtube.com"},
                {"name": "__Secure-3PSIDTS", "value": "third-youtube", "domain": ".youtube.com"},
            ],
            "nickname": "saved account", "avatar_url": "saved.png", "auth_user": "2",
        }))
        .unwrap()
    }

    #[test]
    fn stale_youtube_page_refresh_cannot_overwrite_rotated_session() {
        use neri_platform::api::youtube::session::{
            merge_rotated_youtube_cookies, merge_youtube_auth_cookies,
        };
        for name in ["__Secure-1PSIDTS", "__Secure-3PSIDTS"] {
            for previously_present in [false, true] {
                let mut snapshot = youtube_refresh_fixture();
                if !previously_present {
                    snapshot.cookies.retain(|cookie| cookie.name != name);
                }
                let page_result = merge_youtube_auth_cookies(
                    &snapshot,
                    &[CookieEntry {
                        name: "SIDCC".into(),
                        value: "page-update".into(),
                        domain: ".youtube.com".into(),
                    }],
                );
                let mut saved = merge_rotated_youtube_cookies(
                    &snapshot,
                    &[CookieEntry {
                        name: name.into(),
                        value: "rotation-update".into(),
                        domain: ".youtube.com".into(),
                    }],
                );
                let before = serde_json::to_value(&saved).unwrap();
                assert!(
                    !super::merge_youtube_session_update_state(&mut saved, &snapshot, page_result,),
                    "{name}, previous token present: {previously_present}"
                );
                assert_eq!(serde_json::to_value(&saved).unwrap(), before);
            }
        }
    }

    #[test]
    fn youtube_page_refresh_updates_unrotated_session() {
        let snapshot = youtube_refresh_fixture();
        let mut saved = snapshot.clone();
        saved.cookies.reverse();
        for cookie in &mut saved.cookies {
            if cookie.name.ends_with("PSIDTS") && cookie.domain == ".google.com" {
                cookie.domain = "GOOGLE.COM".into();
            }
        }
        let mut page_result = neri_platform::api::youtube::session::merge_youtube_auth_cookies(
            &snapshot,
            &[CookieEntry {
                name: "SIDCC".into(),
                value: "page-update".into(),
                domain: ".youtube.com".into(),
            }],
        );
        page_result.nickname = None;
        page_result.avatar_url = None;
        assert!(super::merge_youtube_session_update_state(
            &mut saved,
            &snapshot,
            page_result,
        ));
        assert!(saved
            .cookies
            .iter()
            .any(|cookie| cookie.name == "SIDCC" && cookie.value == "page-update"));
        assert_eq!(saved.nickname.as_deref(), Some("saved account"));
        assert_eq!(saved.avatar_url.as_deref(), Some("saved.png"));
        assert_eq!(saved.selected_auth_user(), Some("2"));
    }

    #[test]
    fn youtube_page_refresh_rejects_a_changed_rotating_cookie_domain() {
        let snapshot = youtube_refresh_fixture();
        let mut saved = snapshot.clone();
        saved
            .cookies
            .iter_mut()
            .find(|cookie| cookie.name == "__Secure-1PSIDTS")
            .unwrap()
            .domain = "accounts.google.com".into();
        let before = serde_json::to_value(&saved).unwrap();
        assert!(!super::merge_youtube_session_update_state(
            &mut saved,
            &snapshot,
            snapshot.clone(),
        ));
        assert_eq!(serde_json::to_value(&saved).unwrap(), before);
    }

    #[test]
    fn youtube_cookie_rotation_can_update_rotating_session_tokens() {
        let snapshot = youtube_refresh_fixture();
        let mut saved = snapshot.clone();
        let updated = neri_platform::api::youtube::session::merge_rotated_youtube_cookies(
            &snapshot,
            &[
                CookieEntry {
                    name: "__Secure-1PSIDTS".into(),
                    value: "first-new".into(),
                    domain: ".youtube.com".into(),
                },
                CookieEntry {
                    name: "__Secure-3PSIDTS".into(),
                    value: "third-new".into(),
                    domain: ".youtube.com".into(),
                },
            ],
        );
        assert!(super::merge_youtube_session_update_state(
            &mut saved, &snapshot, updated,
        ));
        for (name, domain, value) in [
            ("__Secure-1PSIDTS", ".youtube.com", "first-new"),
            ("__Secure-3PSIDTS", ".youtube.com", "third-new"),
            ("__Secure-1PSIDTS", ".google.com", "first-old"),
            ("__Secure-3PSIDTS", ".google.com", "third-old"),
        ] {
            assert!(saved.cookies.iter().any(|cookie| cookie.name == name
                && cookie.domain == domain
                && cookie.value == value));
        }
    }

    #[test]
    fn youtube_session_update_that_loses_the_login_is_not_saved() {
        let snapshot = youtube_refresh_fixture();
        let mut saved = snapshot.clone();
        let mut updated = snapshot.clone();
        for cookie in &mut updated.cookies {
            if cookie.name == "SAPISID" {
                cookie.domain = ".google.com".into();
            }
        }
        assert!(!updated.has_login());
        let before = serde_json::to_value(&saved).unwrap();
        assert!(!super::merge_youtube_session_update_state(
            &mut saved, &snapshot, updated,
        ));
        assert_eq!(serde_json::to_value(&saved).unwrap(), before);
    }

    #[test]
    fn overlapping_youtube_cookie_rotations_cannot_restore_an_older_snapshot() {
        use neri_platform::api::youtube::session::merge_rotated_youtube_cookies;
        for name in ["__Secure-1PSIDTS", "__Secure-3PSIDTS"] {
            let snapshot = youtube_refresh_fixture();
            let first_result = merge_rotated_youtube_cookies(
                &snapshot,
                &[CookieEntry {
                    name: name.into(),
                    value: "committed-rotation".into(),
                    domain: ".youtube.com".into(),
                }],
            );
            let delayed_result = merge_rotated_youtube_cookies(
                &snapshot,
                &[CookieEntry {
                    name: name.into(),
                    value: "late-rotation".into(),
                    domain: ".youtube.com".into(),
                }],
            );
            let mut saved = snapshot.clone();
            assert!(super::merge_youtube_session_update_state(
                &mut saved,
                &snapshot,
                first_result,
            ));
            let committed = serde_json::to_value(&saved).unwrap();
            assert!(
                !super::merge_youtube_session_update_state(&mut saved, &snapshot, delayed_result,),
                "{name}"
            );
            assert_eq!(serde_json::to_value(&saved).unwrap(), committed);
        }
    }

    #[test]
    fn stale_youtube_rotating_snapshot_cannot_change_gate_success_or_failure() {
        use neri_platform::api::youtube::refresh::{
            YouTubeCookieRotationGate, ROTATION_DEFAULT_INTERVAL_MS,
        };
        use neri_platform::auth::coordination::{AuthOperations, AuthPlatform};
        for success in [false, true] {
            let operations = parking_lot::Mutex::new(AuthOperations::default());
            let operation = operations.lock().begin(AuthPlatform::Youtube);
            let snapshot = youtube_refresh_fixture();
            let current = neri_platform::api::youtube::session::merge_rotated_youtube_cookies(
                &snapshot,
                &[CookieEntry {
                    name: "__Secure-1PSIDTS".into(),
                    value: "committed-rotation".into(),
                    domain: ".youtube.com".into(),
                }],
            );
            let auth = parking_lot::Mutex::new(super::AuthState {
                youtube: Some(current),
                ..Default::default()
            });
            let mut gate = YouTubeCookieRotationGate::default();
            gate.record_attempt(0);
            let applied = super::with_current_youtube_session(
                &operations,
                &auth,
                operation,
                &snapshot,
                || {
                    if success {
                        gate.record_success(0, 60_000);
                    } else {
                        for _ in 0..3 {
                            gate.record_failure(0);
                        }
                    }
                },
            );
            assert!(applied.is_none(), "success: {success}");
            assert!(!gate.should_attempt(60_000, false, true));
            assert!(gate.should_attempt(ROTATION_DEFAULT_INTERVAL_MS, false, true));
        }
    }

    #[test]
    fn stale_youtube_rotation_responses_cannot_change_the_current_gate() {
        use neri_platform::api::youtube::refresh::{
            YouTubeCookieRotationGate, ROTATION_DEFAULT_INTERVAL_MS,
        };
        use neri_platform::auth::coordination::{AuthOperations, AuthPlatform};
        for changed_generation in [false, true] {
            let operations = parking_lot::Mutex::new(AuthOperations::default());
            let operation = operations.lock().begin(AuthPlatform::Youtube);
            let previous: super::YouTubeAuth = serde_json::from_value(serde_json::json!({
                "cookies": [{"name": "SAPISID", "value": "old", "domain": ".youtube.com"}],
            }))
            .unwrap();
            let mut current = previous.clone();
            if !changed_generation {
                current.cookies[0].value = "new".into();
            }
            let auth = parking_lot::Mutex::new(super::AuthState {
                youtube: Some(current),
                ..Default::default()
            });
            if changed_generation {
                operations.lock().begin(AuthPlatform::Youtube);
            }
            let mut gate = YouTubeCookieRotationGate::default();
            gate.record_attempt(0);
            let applied = super::with_current_youtube_session(
                &operations,
                &auth,
                operation,
                &previous,
                || gate.record_success(0, 60_000),
            );
            assert!(
                applied.is_none(),
                "generation changed: {changed_generation}"
            );
            assert!(!gate.should_attempt(60_000, false, true));
            assert!(gate.should_attempt(ROTATION_DEFAULT_INTERVAL_MS, false, true));
        }
    }

    #[test]
    fn current_youtube_rotation_response_updates_the_gate() {
        use neri_platform::api::youtube::refresh::YouTubeCookieRotationGate;
        use neri_platform::auth::coordination::{AuthOperations, AuthPlatform};
        let operations = parking_lot::Mutex::new(AuthOperations::default());
        let operation = operations.lock().begin(AuthPlatform::Youtube);
        let current: super::YouTubeAuth = serde_json::from_value(serde_json::json!({
            "cookies": [{"name": "SAPISID", "value": "current", "domain": ".youtube.com"}],
            "auth_user": "2",
        }))
        .unwrap();
        let auth = parking_lot::Mutex::new(super::AuthState {
            youtube: Some(current.clone()),
            ..Default::default()
        });
        let mut gate = YouTubeCookieRotationGate::default();
        gate.record_attempt(0);
        assert!(super::with_current_youtube_session(
            &operations,
            &auth,
            operation,
            &current,
            || gate.record_success(0, 60_000)
        )
        .is_some());
        assert!(gate.should_attempt(60_000, false, true));
    }

    #[test]
    fn catalog_commit_writes_only_its_own_cookie_changes() {
        use neri_platform::api::youtube::session::merge_youtube_auth_cookies;
        let cookie = |name: &str, value: &str| CookieEntry {
            name: name.into(),
            value: value.into(),
            domain: ".youtube.com".into(),
        };
        let mut snapshot = youtube_refresh_fixture();
        snapshot.cookies.push(cookie("SIDCC", "snapshot"));
        snapshot.cookies.push(cookie("YSC", "snapshot"));
        snapshot.cookies.push(CookieEntry {
            name: "VISITOR_INFO1_LIVE".into(),
            value: "host-only-old".into(),
            domain: "music.youtube.com".into(),
        });
        // 同一快照发出的另一个目录请求先提交了 SIDCC
        let mut saved = snapshot.clone();
        assert!(super::merge_youtube_session_update_state(
            &mut saved,
            &snapshot,
            merge_youtube_auth_cookies(&snapshot, &[cookie("SIDCC", "first-request")]),
        ));
        // 后完成的请求只改了 YSC，并清掉了被宽域新值覆盖的窄域旧副本
        let late = merge_youtube_auth_cookies(
            &snapshot,
            &[
                cookie("YSC", "second-request"),
                cookie("VISITOR_INFO1_LIVE", "fresh"),
            ],
        );
        assert!(super::merge_youtube_session_update_state(
            &mut saved, &snapshot, late,
        ));
        let value = |name: &str, domain: &str| {
            saved
                .cookies
                .iter()
                .find(|cookie| cookie.name == name && cookie.domain == domain)
                .map(|cookie| cookie.value.clone())
        };
        assert_eq!(
            value("SIDCC", ".youtube.com").as_deref(),
            Some("first-request")
        );
        assert_eq!(
            value("YSC", ".youtube.com").as_deref(),
            Some("second-request")
        );
        assert_eq!(
            value("VISITOR_INFO1_LIVE", ".youtube.com").as_deref(),
            Some("fresh")
        );
        assert_eq!(value("VISITOR_INFO1_LIVE", "music.youtube.com"), None);
        assert_eq!(value("SID", ".youtube.com").as_deref(), Some("sid"));
    }

    #[test]
    fn catalog_commit_keeps_a_narrow_copy_another_request_already_updated() {
        use neri_platform::api::youtube::session::merge_youtube_auth_cookies;
        let narrow = |value: &str| CookieEntry {
            name: "SIDCC".into(),
            value: value.into(),
            domain: "music.youtube.com".into(),
        };
        let mut snapshot = youtube_refresh_fixture();
        snapshot.cookies.push(narrow("snapshot"));
        let mut saved = snapshot.clone();
        // 第一个请求更新了窄域 SIDCC
        assert!(super::merge_youtube_session_update_state(
            &mut saved,
            &snapshot,
            merge_youtube_auth_cookies(&snapshot, &[narrow("first-request")]),
        ));
        // 第二个请求只下发父域 SIDCC，它的局部结果里窄域旧副本被清掉了
        let late = merge_youtube_auth_cookies(
            &snapshot,
            &[CookieEntry {
                name: "SIDCC".into(),
                value: "parent".into(),
                domain: ".youtube.com".into(),
            }],
        );
        assert!(super::merge_youtube_session_update_state(
            &mut saved, &snapshot, late,
        ));
        assert!(saved
            .cookies
            .iter()
            .any(|cookie| cookie.domain == "music.youtube.com" && cookie.value == "first-request"));
        assert!(saved
            .cookies
            .iter()
            .any(|cookie| cookie.domain == ".youtube.com" && cookie.value == "parent"));
    }

    #[test]
    fn catalog_commit_after_a_renewal_is_checked_against_the_renewed_session() {
        use neri_platform::api::youtube::session::merge_rotated_youtube_cookies;
        let rotate = |auth: &super::YouTubeAuth, value: &str| {
            merge_rotated_youtube_cookies(
                auth,
                &[CookieEntry {
                    name: "__Secure-1PSIDTS".into(),
                    value: value.into(),
                    domain: ".youtube.com".into(),
                }],
            )
        };
        let t0 = youtube_refresh_fixture();
        // 401 后续期把 T1 写进存档，重试又收到 T2
        let t1 = rotate(&t0, "T1");
        let t2 = rotate(&t1, "T2");
        let mut saved = t1.clone();
        // 以请求前的 T0 为基准是过期快照，照旧拒绝
        assert!(!super::merge_youtube_session_update_state(
            &mut saved,
            &t0,
            t2.clone()
        ));
        assert!(super::merge_youtube_session_update_state(
            &mut saved, &t1, t2,
        ));
        assert!(saved
            .cookies
            .iter()
            .any(|cookie| cookie.name == "__Secure-1PSIDTS"
                && cookie.domain == ".youtube.com"
                && cookie.value == "T2"));
    }

    #[test]
    fn catalog_renewal_requires_the_request_generation_and_account() {
        use neri_platform::auth::coordination::{AuthOperations, AuthPlatform};
        let mut operations = AuthOperations::default();
        let request = operations.begin(AuthPlatform::Youtube);
        let previous = youtube_refresh_fixture();
        assert!(super::renewal_target_is_current(
            &operations,
            Some(&previous),
            request,
            &previous,
        ));

        let mut other_account = previous.clone();
        other_account
            .cookies
            .iter_mut()
            .find(|cookie| cookie.name == "SAPISID")
            .unwrap()
            .value = "someone-else".into();
        assert!(!super::renewal_target_is_current(
            &operations,
            Some(&other_account),
            request,
            &previous,
        ));
        assert!(!super::renewal_target_is_current(
            &operations,
            None,
            request,
            &previous,
        ));

        // 账号 A 的请求在账号 B 登录后才收到 401：代际已换，不能续期 B
        operations.begin_login(AuthPlatform::Youtube);
        assert!(!super::renewal_target_is_current(
            &operations,
            Some(&previous),
            request,
            &previous,
        ));
    }

    #[test]
    fn credential_version_changes_only_when_a_session_token_rotates() {
        use neri_platform::api::youtube::session::{
            merge_rotated_youtube_cookies, merge_youtube_auth_cookies,
        };
        let snapshot = youtube_refresh_fixture();
        let version = super::youtube_credential_version(&snapshot);
        let page = merge_youtube_auth_cookies(
            &snapshot,
            &[CookieEntry {
                name: "SIDCC".into(),
                value: "page".into(),
                domain: ".youtube.com".into(),
            }],
        );
        assert_eq!(super::youtube_credential_version(&page), version);
        let rotated = merge_rotated_youtube_cookies(
            &snapshot,
            &[CookieEntry {
                name: "__Secure-3PSIDTS".into(),
                value: "third-new".into(),
                domain: ".youtube.com".into(),
            }],
        );
        assert_ne!(super::youtube_credential_version(&rotated), version);
    }

    #[test]
    fn catalog_renewal_hands_back_only_the_same_account() {
        let previous: super::YouTubeAuth = serde_json::from_value(serde_json::json!({
            "cookies": [
                {"name": "SAPISID", "value": "identity", "domain": ".youtube.com"},
                {"name": "__Secure-1PSIDTS", "value": "old", "domain": ".youtube.com"},
            ],
            "auth_user": "1",
        }))
        .unwrap();
        let mut rotated = previous.clone();
        rotated.cookies[1].value = "rotated".into();
        assert_eq!(
            super::latest_youtube_session_for(Some(rotated), &previous)
                .map(|auth| auth.cookies[1].value.clone())
                .as_deref(),
            Some("rotated")
        );

        let mut other_account = previous.clone();
        other_account.cookies[0].value = "someone-else".into();
        let mut other_index = previous.clone();
        other_index.auth_user = Some("2".into());
        let mut signed_out = previous.clone();
        signed_out.cookies.retain(|cookie| cookie.name != "SAPISID");
        for latest in [
            Some(other_account),
            Some(other_index),
            Some(signed_out),
            None,
        ] {
            assert!(super::latest_youtube_session_for(latest, &previous).is_none());
        }
    }

    #[test]
    fn youtube_session_status_serializes_the_shape_the_settings_page_reads() {
        use neri_platform::api::youtube::refresh::YouTubeRenewalStatus;
        let cases = [
            (YouTubeRenewalStatus::Incomplete, "incomplete", None),
            (YouTubeRenewalStatus::Waiting, "waiting", None),
            (
                YouTubeRenewalStatus::Checked { at_ms: 3_000 },
                "checked",
                Some(3_000),
            ),
            (
                YouTubeRenewalStatus::Failed { at_ms: 4_000 },
                "failed",
                Some(4_000),
            ),
        ];
        for (renewal, label, checked_at) in cases {
            assert_eq!(
                serde_json::to_value(super::youtube_session_status(true, renewal)).unwrap(),
                serde_json::json!({
                    "sessionExpired": true,
                    "renewal": label,
                    "checkedAtMs": checked_at,
                })
            );
        }
    }

    #[test]
    fn webview_cookie_cleanup_enumerates_without_holding_the_auth_lock() {
        use neri_platform::auth::coordination::{AuthOperations, AuthPlatform};
        let operations = parking_lot::Mutex::new(AuthOperations::default());
        let logout = operations.lock().begin(AuthPlatform::Youtube);
        let mut deleted = Vec::new();

        super::delete_cookies_while_current(
            &operations,
            &[logout],
            || {
                // 真实的 cookies() 要等主线程应答，主线程上的命令此刻必须还能拿到这把锁
                assert!(operations.try_lock().is_some());
                Ok::<_, ()>(vec!["SID", "SAPISID"])
            },
            |cookie| deleted.push(cookie),
        )
        .unwrap();
        assert_eq!(deleted, ["SID", "SAPISID"]);

        // 枚举期间有新的登录接手时，不能删掉新会话的 Cookie
        deleted.clear();
        super::delete_cookies_while_current(
            &operations,
            &[logout],
            || {
                operations.lock().begin_login(AuthPlatform::Youtube);
                Ok::<_, ()>(vec!["SID"])
            },
            |cookie| deleted.push(cookie),
        )
        .unwrap();
        assert!(deleted.is_empty());

        // 已经被取代的清理连枚举都不做
        let mut listed = false;
        super::delete_cookies_while_current(
            &operations,
            &[logout],
            || {
                listed = true;
                Ok::<Vec<&str>, ()>(Vec::new())
            },
            |_| unreachable!(),
        )
        .unwrap();
        assert!(!listed);
    }

    #[test]
    fn web_login_is_rejected_only_when_the_server_reports_a_guest_page() {
        use neri_platform::api::youtube::refresh::WebLoginVerification;
        let candidate = || -> super::YouTubeAuth {
            serde_json::from_value(serde_json::json!({
                "cookies": [{"name": "SAPISID", "value": "identity", "domain": ".youtube.com"}],
            }))
            .unwrap()
        };
        let verified = |logged_in, session_index: Option<&str>| WebLoginVerification {
            logged_in,
            session_index: session_index.map(String::from),
        };

        let mut auth = candidate();
        assert!(
            super::apply_web_login_verification(&mut auth, verified(Some(false), Some("0")))
                .is_err()
        );

        let mut auth = candidate();
        super::apply_web_login_verification(&mut auth, verified(Some(true), Some("1"))).unwrap();
        assert_eq!(auth.selected_auth_user(), Some("1"));

        // 登录页地址里带的账号序号优先于默认页面的 SESSION_INDEX
        let mut auth = candidate();
        auth.auth_user = Some("2".into());
        super::apply_web_login_verification(&mut auth, verified(Some(true), Some("0"))).unwrap();
        assert_eq!(auth.selected_auth_user(), Some("2"));

        for verification in [
            verified(None, Some("3")),
            verified(Some(true), Some("x; injected")),
            verified(Some(true), None),
        ] {
            let mut auth = candidate();
            super::apply_web_login_verification(&mut auth, verification).unwrap();
            assert_eq!(auth.selected_auth_user(), None);
        }
    }

    #[test]
    fn login_landing_authuser_selects_the_chosen_account() {
        let parse = |raw: &str| super::url_auth_user(Some(&url::Url::parse(raw).unwrap()));
        assert_eq!(
            parse("https://music.youtube.com/?authuser=1").as_deref(),
            Some("1")
        );
        assert_eq!(parse("https://music.youtube.com/"), None);
        assert_eq!(parse("https://music.youtube.com/?authuser=a%0D"), None);
        assert_eq!(super::url_auth_user(None), None);
    }

    #[test]
    fn youtube_webview_release_covers_google_and_youtube_session_domains() {
        let domains = super::platform_cookie_domains("youtube");
        for domain in [
            ".youtube.com",
            "music.youtube.com",
            ".google.com",
            "accounts.google.com",
        ] {
            assert!(super::cookie_domain_belongs_to(domain, domains), "{domain}");
        }
        for domain in ["music.163.com", ".bilibili.com", "notyoutube.com", ""] {
            assert!(
                !super::cookie_domain_belongs_to(domain, domains),
                "{domain}"
            );
        }
    }

    #[test]
    fn youtube_login_persists_known_session_cookies_without_unrelated_prefixed_keys() {
        let required = [
            "SAPISID",
            "__Secure-1PSID",
            "__Secure-3PSID",
            "__Secure-1PAPISID",
            "__Secure-3PAPISID",
            "__Secure-1PSIDTS",
            "__Secure-3PSIDTS",
            "__Secure-1PSIDCC",
            "__Secure-3PSIDCC",
        ];
        let mut entries: Vec<_> = required
            .into_iter()
            .chain(["__Secure-unrelated", "__Host-unrelated"])
            .map(|name| CookieEntry {
                name: name.into(),
                value: "fixture".into(),
                domain: ".google.com".into(),
            })
            .collect();
        super::filter_youtube_login_cookies(&mut entries);
        assert_eq!(
            entries
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            required
        );
    }

    #[test]
    fn youtube_login_accepts_secure_sapisid_aliases_after_music_landing() {
        let initial_url = url::Url::parse("https://accounts.google.com/ServiceLogin").unwrap();
        let music_url = url::Url::parse("https://music.youtube.com/").unwrap();
        for name in ["__Secure-1PAPISID", "__Secure-3PAPISID"] {
            let entries = [CookieEntry {
                name: name.into(),
                value: "alias-session".into(),
                domain: ".youtube.com".into(),
            }];
            assert_eq!(
                super::login_sentinel_value(&entries, "SAPISID").as_deref(),
                Some("alias-session")
            );
            assert!(!has_completed_login(
                &entries,
                "SAPISID",
                Some(&initial_url),
                Some("music.youtube.com")
            ));
            assert!(has_completed_login(
                &entries,
                "SAPISID",
                Some(&music_url),
                Some("music.youtube.com")
            ));
            assert!(!has_new_completed_login(
                &entries,
                "SAPISID",
                Some("alias-session"),
                Some(&music_url),
                Some(&music_url),
                Some("music.youtube.com")
            ));
            assert!(has_new_completed_login(
                &entries,
                "SAPISID",
                Some("alias-session"),
                Some(&initial_url),
                Some(&music_url),
                Some("music.youtube.com")
            ));
            assert!(has_new_completed_login(
                &entries,
                "SAPISID",
                Some("older-session"),
                Some(&music_url),
                Some(&music_url),
                Some("music.youtube.com")
            ));
        }
    }

    #[test]
    fn youtube_login_rejects_google_only_sapisid_even_after_music_landing() {
        let music_url = url::Url::parse("https://music.youtube.com/").unwrap();
        for name in ["SAPISID", "__Secure-1PAPISID", "__Secure-3PAPISID"] {
            let entries = [CookieEntry {
                name: name.into(),
                value: "google-only".into(),
                domain: ".google.com".into(),
            }];
            assert!(super::login_sentinel_value(&entries, "SAPISID").is_none());
            assert!(!has_completed_login(
                &entries,
                "SAPISID",
                Some(&music_url),
                Some("music.youtube.com")
            ));
        }
    }

    const BILIBILI_URLS: &[&str] = &[
        "https://www.bilibili.com",
        "https://passport.bilibili.com",
        "https://api.bilibili.com",
    ];

    #[test]
    fn netease_cookie_validation_requires_success_and_a_positive_server_identity() {
        for account in [
            serde_json::json!({"code": 200, "profile": {"userId": 123}}),
            serde_json::json!({"code": 200, "profile": {"userId": "123"}}),
            serde_json::json!({"code": 200, "account": {"id": 123}}),
        ] {
            assert_eq!(netease_verified_account_id(&account), Some(123));
        }
        for account in [
            serde_json::json!({"code": 200, "profile": null}),
            serde_json::json!({"code": 200, "profile": {"userId": 0}}),
            serde_json::json!({"code": 301, "profile": {"userId": 123}}),
            serde_json::json!({"code": 200, "profile": {"userId": -1}}),
        ] {
            assert_eq!(netease_verified_account_id(&account), None);
        }
    }

    #[test]
    fn bilibili_imported_session_resolves_verified_nav_identity_without_dedeuserid_cookie() {
        let nav = serde_json::json!({ "code": 0, "data": { "isLogin": true, "mid": 123 } });
        assert_eq!(bili_verified_nav_mid(&nav, &[]), Some(123));
        let nav = serde_json::json!({ "code": 0, "data": { "isLogin": true, "mid": "123" } });
        assert_eq!(bili_verified_nav_mid(&nav, &[]), Some(123));
    }

    #[test]
    fn bilibili_verified_nav_identity_wins_over_stale_cookie_and_fallback_is_positive() {
        let entries = [CookieEntry {
            name: "DedeUserID".into(),
            value: "999".into(),
            domain: ".bilibili.com".into(),
        }];
        let nav = serde_json::json!({ "code": 0, "data": { "isLogin": true, "mid": 123 } });
        assert_eq!(bili_verified_nav_mid(&nav, &entries), Some(123));
        let nav = serde_json::json!({ "code": 0, "data": { "isLogin": true } });
        assert_eq!(bili_verified_nav_mid(&nav, &entries), Some(999));
        let invalid = [CookieEntry {
            value: "0".into(),
            ..entries[0].clone()
        }];
        assert_eq!(bili_verified_nav_mid(&nav, &invalid), None);
        let nav = serde_json::json!({ "code": -101, "data": { "isLogin": false, "mid": 123 } });
        assert_eq!(bili_verified_nav_mid(&nav, &entries), None);
    }

    #[test]
    fn parent_cookie_domain_matches_bilibili_subdomains() {
        assert!(cookie_domain_matches_urls(".bilibili.com", BILIBILI_URLS));
    }

    #[test]
    fn host_cookie_domain_matches_exact_url() {
        assert!(cookie_domain_matches_urls(
            "passport.bilibili.com",
            BILIBILI_URLS
        ));
    }

    #[test]
    fn unrelated_cookie_domain_is_rejected() {
        assert!(!cookie_domain_matches_urls(
            "evilbilibili.com",
            BILIBILI_URLS
        ));
    }

    #[test]
    fn youtube_google_sapisid_does_not_finish_login_before_music_landing() {
        let entries = vec![CookieEntry {
            name: "SAPISID".into(),
            value: "google-session".into(),
            domain: "google.com".into(),
        }];
        let current_url = url::Url::parse("https://accounts.google.com/ServiceLogin").unwrap();

        assert!(!has_completed_login(
            &entries,
            "SAPISID",
            Some(&current_url),
            Some("music.youtube.com"),
        ));
    }

    #[test]
    fn youtube_login_finishes_after_music_landing() {
        let entries = vec![CookieEntry {
            name: "SAPISID".into(),
            value: "google-session".into(),
            domain: ".youtube.com".into(),
        }];
        let current_url = url::Url::parse("https://music.youtube.com/").unwrap();

        assert!(has_completed_login(
            &entries,
            "SAPISID",
            Some(&current_url),
            Some("music.youtube.com"),
        ));
    }

    #[test]
    fn unchanged_sentinel_does_not_finish_before_navigation() {
        let entries = vec![CookieEntry {
            name: "MUSIC_U".into(),
            value: "old-session".into(),
            domain: "music.163.com".into(),
        }];
        let initial_url = url::Url::parse("https://music.163.com/#/login").unwrap();
        let current_url = url::Url::parse("https://music.163.com/#/login").unwrap();

        assert!(!has_new_completed_login(
            &entries,
            "MUSIC_U",
            Some("old-session"),
            Some(&initial_url),
            Some(&current_url),
            None,
        ));
    }

    #[test]
    fn unchanged_sentinel_finishes_after_leaving_login_page() {
        let entries = vec![CookieEntry {
            name: "MUSIC_U".into(),
            value: "old-session".into(),
            domain: "music.163.com".into(),
        }];
        let initial_url = url::Url::parse("https://music.163.com/#/login").unwrap();
        let current_url = url::Url::parse("https://music.163.com/#/discover/recommend").unwrap();

        assert!(has_new_completed_login(
            &entries,
            "MUSIC_U",
            Some("old-session"),
            Some(&initial_url),
            Some(&current_url),
            None,
        ));
    }

    #[test]
    fn changed_sentinel_finishes_after_required_host_is_reached() {
        let entries = vec![CookieEntry {
            name: "SAPISID".into(),
            value: "new-session".into(),
            domain: ".youtube.com".into(),
        }];
        let current_url = url::Url::parse("https://music.youtube.com/").unwrap();

        assert!(has_new_completed_login(
            &entries,
            "SAPISID",
            Some("old-session"),
            None,
            Some(&current_url),
            Some("music.youtube.com"),
        ));
    }
}

/// 从 WebView 窗口轮询提取 Cookie（使用 Tauri 内置 API 读取 HttpOnly）
async fn poll_webview_cookies(
    pending: &PendingLogin<'_>,
    window_label: &str,
    sentinel_cookie: &str,
    required_host: Option<&str>,
    cookie_urls: &[&str],
    timeout_secs: u64,
    close_requested: &AtomicBool,
) -> AppResult<Vec<CookieEntry>> {
    poll_webview_login(
        pending,
        window_label,
        sentinel_cookie,
        required_host,
        cookie_urls,
        timeout_secs,
        close_requested,
    )
    .await
    .map(|(entries, _)| entries)
}

/// 同 poll_webview_cookies，另外交回登录完成时窗口所在的地址
async fn poll_webview_login(
    pending: &PendingLogin<'_>,
    window_label: &str,
    sentinel_cookie: &str,
    required_host: Option<&str>,
    cookie_urls: &[&str],
    timeout_secs: u64,
    close_requested: &AtomicBool,
) -> AppResult<(Vec<CookieEntry>, Option<url::Url>)> {
    let app = pending.app;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
    let poll_interval = Duration::from_millis(800);
    let initial_window = app.get_webview_window(window_label);
    let initial_sentinel = initial_window
        .as_ref()
        .map(|window| read_webview_cookies(window, cookie_urls))
        .and_then(|entries| login_sentinel_value(&entries, sentinel_cookie));
    let initial_url = initial_window.and_then(|window| window.url().ok());

    loop {
        if !pending
            .state
            .auth_operations
            .lock()
            .is_current(pending.operation)
        {
            if let Some(window) = app.get_webview_window(window_label) {
                let _ = window.destroy();
            }
            return Err(AppError::Other(
                "Authentication superseded by a newer operation".into(),
            ));
        }
        if close_requested.load(Ordering::Acquire) {
            if let Some(window) = app.get_webview_window(window_label) {
                let entries = read_webview_cookies(&window, cookie_urls);
                // 用户主动关闭代表流程已结束，此处只验证 Cookie 和目标 Host。
                // 不要求 sentinel 变化，否则同账号重新授权会被错误判为取消
                let current_url = window.url().ok();
                let login_succeeded = has_completed_login(
                    &entries,
                    sentinel_cookie,
                    current_url.as_ref(),
                    required_host,
                );
                let _ = window.destroy();
                if login_succeeded {
                    return Ok((entries, current_url));
                }
            }
            return Err(AppError::Other("Login cancelled".into()));
        }

        if tokio::time::Instant::now() > deadline {
            if let Some(w) = app.get_webview_window(window_label) {
                let _ = w.destroy();
            }
            return Err(AppError::Other("Login timeout".into()));
        }

        // 检测窗口是否仍然存在
        let window = match app.get_webview_window(window_label) {
            Some(w) => w,
            None => return Err(AppError::Other("Login cancelled".into())),
        };

        let all_entries = read_webview_cookies(&window, cookie_urls);
        let current_url = window.url().ok();

        if has_new_completed_login(
            &all_entries,
            sentinel_cookie,
            initial_sentinel.as_deref(),
            initial_url.as_ref(),
            current_url.as_ref(),
            required_host,
        ) {
            let _ = window.destroy();
            return Ok((all_entries, current_url));
        }

        tokio::time::sleep(poll_interval).await;
    }
}

/// 网易云登录
#[tauri::command]
pub async fn login_netease(app: AppHandle, state: State<'_, AppState>) -> AppResult<AuthInfo> {
    let pending = PendingLogin::new(&app, &state, AuthPlatform::Netease);
    let operation = pending.operation;
    let label = login_window_label(operation);
    let window = WebviewWindowBuilder::new(
        &app,
        &label,
        WebviewUrl::External("https://music.163.com/#/login".parse().unwrap()),
    )
    .title("NeriPlayer - 网易云音乐登录")
    .inner_size(420.0, 600.0)
    .center()
    .main_browser_args(&app)
    .build()
    .map_err(|e| AppError::Other(format!("Failed to create login window: {}", e)))?;
    watch_login_page(&app, &window);
    let close_requested = track_login_window_close(&window);
    drop(window);

    let cookie_urls = &[
        "https://music.163.com",
        "https://interface.music.163.com",
        "https://interface3.music.163.com",
    ];
    let mut entries = poll_webview_cookies(
        &pending,
        &label,
        "MUSIC_U",
        None,
        cookie_urls,
        300,
        &close_requested,
    )
    .await?;

    // 补全默认 Cookie（与 Android 一致）
    if !entries.iter().any(|c| c.name == "os") {
        entries.push(CookieEntry {
            name: "os".into(),
            value: "pc".into(),
            domain: "music.163.com".into(),
        });
    }
    if !entries.iter().any(|c| c.name == "appver") {
        entries.push(CookieEntry {
            name: "appver".into(),
            value: "8.10.35".into(),
            domain: "music.163.com".into(),
        });
    }

    let jar = isolated_cookie_jar(&entries);

    // 调用 API 获取用户信息
    let client = netease_auth_client(&state, &jar)?;
    let (user_id, nickname, avatar_url) = match client.get_user_account().await {
        Ok(account) => {
            let profile = &account["profile"];
            (
                profile["userId"].as_u64(),
                profile["nickname"].as_str().map(String::from),
                profile["avatarUrl"].as_str().map(String::from),
            )
        }
        Err(_) => (None, None, None),
    };

    let auth = NeteaseAuth {
        cookies: entries,
        user_id,
        nickname: nickname.clone(),
        avatar_url: avatar_url.clone(),
    };
    commit_login(
        &app,
        &state,
        operation,
        AuthState {
            netease: Some(auth),
            ..AuthState::default()
        },
        &jar,
    )
}

/// B站登录
#[tauri::command]
pub async fn login_bilibili(app: AppHandle, state: State<'_, AppState>) -> AppResult<AuthInfo> {
    let pending = PendingLogin::new(&app, &state, AuthPlatform::Bilibili);
    let operation = pending.operation;
    let label = login_window_label(operation);
    let window = WebviewWindowBuilder::new(
        &app,
        &label,
        WebviewUrl::External("https://passport.bilibili.com/login".parse().unwrap()),
    )
    .title("NeriPlayer - 哔哩哔哩登录")
    .inner_size(420.0, 600.0)
    .center()
    .user_agent(BILIBILI_LOGIN_USER_AGENT)
    .main_browser_args(&app)
    .build()
    .map_err(|e| AppError::Other(format!("Failed to create login window: {}", e)))?;
    watch_login_page(&app, &window);
    let close_requested = track_login_window_close(&window);
    drop(window);

    let cookie_urls = &[
        "https://www.bilibili.com",
        "https://passport.bilibili.com",
        "https://api.bilibili.com",
    ];
    let mut entries = poll_webview_cookies(
        &pending,
        &label,
        "SESSDATA",
        None,
        cookie_urls,
        300,
        &close_requested,
    )
    .await?;

    // B 站登录 cookie 必须关联到 .bilibili.com 域，确保 api.bilibili.com 子域名也能发送
    let bili_core_cookies = [
        "SESSDATA",
        "DedeUserID",
        "DedeUserID__ckMd5",
        "bili_jct",
        "sid",
    ];
    for entry in &mut entries {
        if bili_core_cookies.contains(&entry.name.as_str()) && !entry.domain.starts_with('.') {
            entry.domain = ".bilibili.com".to_string();
        }
    }

    let jar = isolated_cookie_jar(&entries);

    // 从 Cookie 提取 DedeUserID
    let mid = entries
        .iter()
        .find(|c| c.name == "DedeUserID")
        .and_then(|c| c.value.parse::<u64>().ok());

    // 调用 B站 nav API 获取用户信息
    let client = bilibili_auth_client(&state, &jar)?;
    let (mid, nickname, avatar_url) = match client.get_user_info().await {
        Ok(info) => {
            let data = &info["data"];
            // 必须检查 isLogin，未登录时 data 中无有效用户信息
            let is_login = data["isLogin"].as_bool().unwrap_or(false);
            if is_login {
                (
                    bili_verified_nav_mid(&info, &entries),
                    data["uname"].as_str().map(String::from),
                    data["face"].as_str().map(String::from),
                )
            } else {
                log::warn!(target: "auth", "Bilibili nav API 返回 isLogin=false，cookie 可能未生效");
                (mid, None, None)
            }
        }
        Err(e) => {
            log::warn!(target: "auth", "Bilibili get_user_info 失败: {}", e);
            (mid, None, None)
        }
    };

    let auth = BiliAuth {
        cookies: entries,
        mid,
        nickname: nickname.clone(),
        avatar_url: avatar_url.clone(),
    };
    commit_login(
        &app,
        &state,
        operation,
        AuthState {
            bilibili: Some(auth),
            ..AuthState::default()
        },
        &jar,
    )
}

/// YouTube Music 登录
#[tauri::command]
pub async fn login_youtube(app: AppHandle, state: State<'_, AppState>) -> AppResult<AuthInfo> {
    let pending = PendingLogin::new(&app, &state, AuthPlatform::Youtube);
    let operation = pending.operation;
    let login_url = "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F";
    let label = login_window_label(operation);

    // 登录窗口用的是共享的持久化 profile，先清掉残留的 Google/YouTube 会话，
    // 免得旧会话在登录页里自行续期、和存档分叉（对齐 Android 登录前清空 WebView）
    if let Err(e) = clear_webview_cookies(&app, Some("youtube"), &[operation]).await {
        log::warn!(target: "auth", "登录前清除 YouTube WebView 会话失败: {}", e);
    }

    let window = WebviewWindowBuilder::new(
        &app,
        &label,
        WebviewUrl::External(login_url.parse().unwrap()),
    )
    .title("NeriPlayer - YouTube Music Login")
    .inner_size(480.0, 680.0)
    .center()
    .main_browser_args(&app)
    .build()
    .map_err(|e| AppError::Other(format!("Failed to create login window: {}", e)))?;
    watch_login_page(&app, &window);
    let close_requested = track_login_window_close(&window);
    drop(window);

    // YouTube cookie 分布在多个域
    let cookie_urls = &[
        "https://music.youtube.com",
        "https://www.youtube.com",
        "https://youtube.com",
        "https://accounts.google.com",
        "https://www.google.com",
        "https://google.com",
        "https://m.youtube.com",
    ];
    let (entries, final_url) = poll_webview_login(
        &pending,
        &label,
        "SAPISID",
        Some("music.youtube.com"),
        cookie_urls,
        300,
        &close_requested,
    )
    .await?;

    // 入库前按 session 持久化白名单过滤（键集合同 Android sanitizePersistedCookies,
    // 只少了 accounts.google.com 专用的 LSID）; google.com 与 youtube.com 两套同名会话都保留,
    // 发请求时按目标主机各取一份（AU-13）
    let mut entries = entries;
    filter_youtube_login_cookies(&mut entries);

    let jar = isolated_cookie_jar(&entries);

    let mut auth = YouTubeAuth {
        cookies: entries,
        nickname: None,
        avatar_url: None,
        auth_user: url_auth_user(final_url.as_ref()),
    };
    let verification = verify_youtube_web_login(&state, &jar, &auth).await;
    apply_web_login_verification(&mut auth, verification)?;
    apply_youtube_profile_best_effort(&state, &mut auth).await;
    let info = commit_login(
        &app,
        &state,
        operation,
        AuthState {
            youtube: Some(auth),
            ..AuthState::default()
        },
        &jar,
    )?;
    release_youtube_webview_session(&app, operation);
    Ok(info)
}

/// 登录页落到 music.youtube.com 时带的 authuser 就是用户在账号选择器里选的那个序号
fn url_auth_user(url: Option<&url::Url>) -> Option<String> {
    url?.query_pairs()
        .find(|(name, _)| name == "authuser")
        .and_then(|(_, value)| {
            neri_platform::auth::state::youtube_auth_user(&value).map(String::from)
        })
}

async fn verify_youtube_web_login(
    state: &AppState,
    jar: &Arc<reqwest::cookie::Jar>,
    auth: &YouTubeAuth,
) -> neri_platform::api::youtube::refresh::WebLoginVerification {
    let Ok((http, alternate)) = state.auth_http_clients(jar.clone()) else {
        return Default::default();
    };
    let http = neri_platform::api::transport::FallbackHttp::with_fallback(
        &http,
        &alternate,
        "youtube-auth",
    );
    neri_platform::api::youtube::refresh::verify_web_login(&http, auth).await
}

/// 交接前服务端明确回了游客页就不提交，免得存下一份没生效的会话（对齐 Android YouTubeWebLoginVerifier）；
/// 网络不通或页面没有信号时不拦登录，只记一条警告。确认登录且没有选定账号时用页面的 SESSION_INDEX 补上
fn apply_web_login_verification(
    auth: &mut YouTubeAuth,
    verification: neri_platform::api::youtube::refresh::WebLoginVerification,
) -> AppResult<()> {
    match verification.logged_in {
        Some(false) => Err(AppError::Other(
            "YouTube web login was not confirmed by the server".into(),
        )),
        Some(true) => {
            if auth.selected_auth_user().is_none() {
                auth.auth_user = verification
                    .session_index
                    .as_deref()
                    .and_then(neri_platform::auth::state::youtube_auth_user)
                    .map(String::from);
            }
            Ok(())
        }
        None => {
            log::warn!(target: "auth", "YouTube 网页登录未能向服务端确认会话，按 Cookie 提交");
            Ok(())
        }
    }
}

/// 会话交给存档后，登录 WebView 里那份就成了同一会话的第二个持有者，还以明文留在 cookie 库里
/// （对齐 Android releaseHandedOverSession）；换号期间有新操作时 clear_webview_cookies 会放弃清理
pub(crate) fn release_youtube_webview_session(app: &AppHandle, operation: AuthOperation) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = clear_webview_cookies(&app, Some("youtube"), &[operation]).await {
            log::warn!(target: "auth", "清除已交接的 YouTube WebView 会话失败: {}", e);
        }
    });
}

/// Cookie 粘贴登录（对齐 Android 端）
#[tauri::command]
pub async fn login_with_cookies(
    platform: String,
    raw_cookies: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<AuthInfo> {
    let auth_platform = AuthPlatform::from_name(&platform)
        .ok_or_else(|| AppError::Other(format!("Unknown platform: {platform}")))?;
    let pending = PendingLogin::new(&app, &state, auth_platform);
    let operation = pending.operation;
    let mut entries = cookie_jar::parse_raw_cookie_text(&raw_cookies, &platform);

    if entries.is_empty() {
        return Err(AppError::Other("No valid cookies found".into()));
    }

    if platform == "youtube" {
        filter_youtube_login_cookies(&mut entries);
    }

    // 候选凭据只进入隔离 Jar，验证中的响应不能污染当前登录
    match platform.as_str() {
        "netease"
            if !entries
                .iter()
                .any(|c| c.name == "MUSIC_U" && !c.value.is_empty()) =>
        {
            return Err(AppError::Other("Missing required cookie: MUSIC_U".into()));
        }
        "bilibili"
            if !entries
                .iter()
                .any(|c| c.name == "SESSDATA" && !c.value.is_empty()) =>
        {
            return Err(AppError::Other("Missing required cookie: SESSDATA".into()));
        }
        "netease" | "bilibili" | "youtube" => {}
        _ => return Err(AppError::Other(format!("Unknown platform: {}", platform))),
    }

    let jar = isolated_cookie_jar(&entries);

    let result = match platform.as_str() {
        "netease" => {
            let client = netease_auth_client(&state, &jar)?;
            let (user_id, nickname, avatar_url) = match client.get_user_account().await {
                Ok(account) => {
                    let profile = &account["profile"];
                    let Some(user_id) = netease_verified_account_id(&account) else {
                        return Err(AppError::Other(
                            "Cookie 验证失败：网易云未返回有效登录身份".into(),
                        ));
                    };
                    (
                        Some(user_id),
                        profile["nickname"].as_str().map(String::from),
                        profile["avatarUrl"].as_str().map(String::from),
                    )
                }
                Err(e) => {
                    return Err(AppError::Other(format!("Cookie validation failed: {e}")));
                }
            };

            let auth = NeteaseAuth {
                cookies: entries,
                user_id,
                nickname: nickname.clone(),
                avatar_url: avatar_url.clone(),
            };
            commit_login(
                &app,
                &state,
                operation,
                AuthState {
                    netease: Some(auth),
                    ..AuthState::default()
                },
                &jar,
            )
        }
        "bilibili" => {
            let client = bilibili_auth_client(&state, &jar)?;
            let (mid, nickname, avatar_url) = match client.get_user_info().await {
                Ok(info) => {
                    let data = &info["data"];
                    if let Some(mid) = bili_verified_nav_mid(&info, &entries) {
                        (
                            Some(mid),
                            data["uname"].as_str().map(String::from),
                            data["face"].as_str().map(String::from),
                        )
                    } else {
                        return Err(AppError::Other(
                            "Cookie 验证失败：B站未返回有效登录身份".into(),
                        ));
                    }
                }
                Err(e) => {
                    return Err(AppError::Other(format!("Cookie validation failed: {e}")));
                }
            };

            let auth = BiliAuth {
                cookies: entries,
                mid,
                nickname: nickname.clone(),
                avatar_url: avatar_url.clone(),
            };
            commit_login(
                &app,
                &state,
                operation,
                AuthState {
                    bilibili: Some(auth),
                    ..AuthState::default()
                },
                &jar,
            )
        }
        "youtube" => {
            let auth_user = raw_cookies.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                if !name.trim().eq_ignore_ascii_case("x-goog-authuser") {
                    return None;
                }
                neri_platform::auth::state::youtube_auth_user(value).map(String::from)
            });
            let mut auth = YouTubeAuth {
                cookies: entries,
                nickname: None,
                avatar_url: None,
                auth_user,
            };
            if !auth.has_login() {
                return Err(AppError::Other(
                    "Missing required cookie: SAPISID / __Secure-1PAPISID / __Secure-3PAPISID"
                        .into(),
                ));
            }

            apply_youtube_profile_best_effort(&state, &mut auth).await;
            let info = commit_login(
                &app,
                &state,
                operation,
                AuthState {
                    youtube: Some(auth),
                    ..AuthState::default()
                },
                &jar,
            )?;
            release_youtube_webview_session(&app, operation);
            Ok(info)
        }
        _ => Err(AppError::Other(format!("Unknown platform: {}", platform))),
    };

    result
}

/// 刷新已保存的 YouTube Music 账号资料。读取失败按 2s、5s 重试，
/// 紧挨着读到两次游客页才把当前登录标成已失效（对齐 Android loadYouTubeAccountProfileIfCurrent）
#[tauri::command]
pub async fn refresh_youtube_profile(
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<AuthInfo> {
    let (operation, initial_auth) = {
        let operations = state.auth_operations.lock();
        let auth_state = state.auth.lock();
        let auth = auth_state
            .youtube
            .clone()
            .filter(YouTubeAuth::has_login)
            .ok_or_else(|| AppError::Other("YouTube not logged in".into()))?;
        (operations.current(AuthPlatform::Youtube), auth)
    };

    let app_state = state.inner();
    let load = neri_platform::api::youtube::account::load_account_profile_with_retry(
        &neri_platform::api::youtube::account::ACCOUNT_PROFILE_RETRY_DELAYS,
        || {
            // 每次都用最新存档：快照里的 *PSIDTS 可能已经轮换作废
            let current = current_youtube_profile_session(app_state, operation, &initial_auth);
            async move {
                let current = current?;
                let version = sent_login_credentials(&current);
                Some((version, fetch_youtube_profile(app_state, &current).await))
            }
        },
    )
    .await;

    let profile = match load {
        YouTubeProfileLoad::Loaded(profile) => profile,
        YouTubeProfileLoad::SignedOut(version) => {
            let mut operations = state.auth_operations.lock();
            let auth_state = state.auth.lock();
            let saved = auth_state
                .youtube
                .as_ref()
                .filter(|saved| saved.has_login() && youtube_auth_matches(saved, &initial_auth))
                .ok_or_else(|| AppError::Other("YouTube not logged in".into()))?;
            // 游客页之后存档里的登录凭据又变过：结论只属于旧凭据，留给下次核验，不标记新会话
            if sent_login_credentials(saved) != version {
                return Err(AppError::Api(
                    "YouTube session rotated during profile verification".into(),
                ));
            }
            if operations.mark_session_expired(operation) {
                log::warn!(target: "auth", "YouTube 连续两次读到游客页，登录已失效");
            }
            return Ok(youtube_auth_info(saved));
        }
        YouTubeProfileLoad::Unavailable => {
            return Err(AppError::Api(
                "YouTube account profile is unavailable for the current account".into(),
            ))
        }
        YouTubeProfileLoad::Failed(message) => return Err(AppError::Api(message)),
    };

    let mut operations = state.auth_operations.lock();
    if !operations.is_current(operation) {
        return Err(AppError::Other(
            "Authentication superseded by a newer operation".into(),
        ));
    }
    let mut auth_state = state.auth.lock();
    let Some(saved_auth) = auth_state.youtube.as_mut() else {
        return Err(AppError::Other("YouTube not logged in".into()));
    };
    if !saved_auth.has_login() {
        return Err(AppError::Other("YouTube not logged in".into()));
    }
    if !youtube_auth_matches(saved_auth, &initial_auth) {
        return Ok(youtube_auth_info(saved_auth));
    }
    operations.clear_session_expired(operation);
    // 重试期间存档可能已续期或改过其它字段，只把资料写到最新存档上
    apply_youtube_profile(saved_auth, profile);
    let info = youtube_auth_info(saved_auth);
    cookies::save_auth(&app, &auth_state);
    Ok(info)
}

/// 资料重读和目录续期取同一代际、同一账号的最新存档；期间登录、导入或登出过就返回 None
fn current_youtube_profile_session(
    state: &AppState,
    operation: AuthOperation,
    initial: &YouTubeAuth,
) -> Option<YouTubeAuth> {
    let operations = state.auth_operations.lock();
    if !operations.is_current(operation) {
        return None;
    }
    let latest = state.auth.lock().youtube.clone();
    latest_youtube_session_for(latest, initial)
}

/// 设置页账号卡展示的 YouTube 会话状态
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct YouTubeSessionStatus {
    session_expired: bool,
    /// incomplete / waiting / checked / failed
    renewal: &'static str,
    checked_at_ms: Option<u64>,
}

fn youtube_session_status(
    session_expired: bool,
    renewal: neri_platform::api::youtube::refresh::YouTubeRenewalStatus,
) -> YouTubeSessionStatus {
    use neri_platform::api::youtube::refresh::YouTubeRenewalStatus;
    let (renewal, checked_at_ms) = match renewal {
        YouTubeRenewalStatus::Incomplete => ("incomplete", None),
        YouTubeRenewalStatus::Waiting => ("waiting", None),
        YouTubeRenewalStatus::Checked { at_ms } => ("checked", Some(at_ms)),
        YouTubeRenewalStatus::Failed { at_ms } => ("failed", Some(at_ms)),
    };
    YouTubeSessionStatus {
        session_expired,
        renewal,
        checked_at_ms,
    }
}

/// 读取 YouTube 登录失效标记与后台续期状态，不发网络请求；未登录时返回 None。
/// 同步命令默认跑在主线程上，在那里阻塞等 auth_operations 时，持锁方若正等主线程处理 WebView 消息就会卡死整个应用
#[tauri::command(async)]
pub fn get_youtube_session_status(state: State<'_, AppState>) -> Option<YouTubeSessionStatus> {
    let operations = state.auth_operations.lock();
    let auth = state.auth.lock();
    let current = auth.youtube.as_ref().filter(|auth| auth.has_login())?;
    let can_rotate = neri_platform::api::youtube::refresh::has_rotation_prerequisites(current);
    let renewal = state
        .youtube_cookie_rotation
        .lock()
        .renewal_status(can_rotate);
    Some(youtube_session_status(
        operations.is_session_expired(AuthPlatform::Youtube),
        renewal,
    ))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum YouTubeSessionUpdateSource {
    PageRefresh,
    CookieRotation,
}

/// 目录请求前同时取操作代次和存档会话，写回轮换结果时据此拒绝已换号的旧快照
pub(crate) fn youtube_catalog_session(state: &AppState) -> (AuthOperation, Option<YouTubeAuth>) {
    let operations = state.auth_operations.lock();
    let auth = state.auth.lock();
    (
        operations.current(AuthPlatform::Youtube),
        auth.youtube.clone(),
    )
}

/// 目录响应里 YouTube 轮换出的新 Cookie 写回存档；游客请求或会话没变时什么都不做。
/// 按更新自带的基准核对存档：续期后重试的请求以续期交回的会话为基准，真正过期的快照仍被拒绝
pub(crate) fn commit_youtube_catalog_session(
    app: &AppHandle,
    state: &AppState,
    operation: AuthOperation,
    update: Option<YouTubeSessionUpdate>,
) {
    if let Some(update) = update {
        apply_youtube_session_update(
            app,
            state,
            operation,
            &update.base,
            update.updated,
            YouTubeSessionUpdateSource::PageRefresh,
        );
    }
}

/// 机会式/强制保鲜 YouTube 登录会话(受冷却 + 熔断闸门约束)
/// 成功回收轮换 cookie 后持久化并注入共享 Jar; 失败仅计数熔断, 绝不清除本地登录
pub(crate) fn apply_youtube_session_update(
    app: &AppHandle,
    state: &AppState,
    operation: AuthOperation,
    current: &YouTubeAuth,
    updated: YouTubeAuth,
    source: YouTubeSessionUpdateSource,
) -> bool {
    let operations = state.auth_operations.lock();
    if !operations.is_current(operation) {
        return false;
    }
    let mut auth_state = state.auth.lock();
    let Some(saved) = auth_state.youtube.as_mut() else {
        return false;
    };
    if !merge_youtube_session_update_state(saved, current, updated) {
        return false;
    }
    let refreshed_cookies = saved.cookies.clone();
    cookies::save_auth(app, &auth_state);
    neri_platform::auth::cookie_jar::inject_cookies(&state.cookie_jar, &refreshed_cookies);
    let reason = match source {
        YouTubeSessionUpdateSource::PageRefresh => "page refresh",
        YouTubeSessionUpdateSource::CookieRotation => "RotateCookies",
    };
    log::info!(target: "youtube-refresh", "YouTube session cookies updated: {reason}");
    true
}

/// 会话的轮换令牌版本：*PSIDTS 各域副本的值，轮换一次就变
fn youtube_credential_version(
    auth: &YouTubeAuth,
) -> std::collections::BTreeSet<(String, String, String)> {
    auth.cookies
        .iter()
        .filter_map(|cookie| {
            let name = ["__Secure-1PSIDTS", "__Secure-3PSIDTS"]
                .into_iter()
                .find(|name| cookie.name.eq_ignore_ascii_case(name))?;
            Some((
                name.to_string(),
                cookie.domain.trim_start_matches('.').to_ascii_lowercase(),
                cookie.value.clone(),
            ))
        })
        .collect()
}

fn youtube_rotating_cookies_match(left: &YouTubeAuth, right: &YouTubeAuth) -> bool {
    youtube_credential_version(left) == youtube_credential_version(right)
}

/// 目录响应只带回请求快照的整份 Cookie：只把相对快照真正变了的那几项落到存档上，
/// 其它请求在此期间写入的 SIDCC、YSC 等不能被旧快照退回去
fn apply_youtube_cookie_changes(
    saved: &[CookieEntry],
    current: &YouTubeAuth,
    updated: &YouTubeAuth,
) -> Vec<CookieEntry> {
    let key = |cookie: &CookieEntry| {
        (
            cookie.name.clone(),
            cookie.domain.trim_start_matches('.').to_ascii_lowercase(),
        )
    };
    let before: std::collections::HashMap<_, _> = current
        .cookies
        .iter()
        .map(|cookie| (key(cookie), cookie.value.as_str()))
        .collect();
    let after: std::collections::HashSet<_> = updated.cookies.iter().map(key).collect();
    let mut merged: Vec<CookieEntry> = saved
        .iter()
        // 快照里有、新结果里没有的是合并时清掉的窄域旧副本；存档里那份已被其它请求更新过就保留
        .filter(|cookie| {
            after.contains(&key(cookie)) || before.get(&key(cookie)) != Some(&cookie.value.as_str())
        })
        .cloned()
        .collect();
    for cookie in &updated.cookies {
        if before.get(&key(cookie)) == Some(&cookie.value.as_str()) {
            continue;
        }
        merged.retain(|existing| key(existing) != key(cookie));
        merged.push(cookie.clone());
    }
    merged
}

fn merge_youtube_session_update_state(
    saved: &mut YouTubeAuth,
    current: &YouTubeAuth,
    updated: YouTubeAuth,
) -> bool {
    // 仅当仍是同一账号且未登出时才落盘, 避免刷新期间账号切换被旧 cookie 覆盖;
    // 合并结果本身跌回未登录也整体放弃（对齐 Android mergeYouTubeAuthCookieUpdates）
    if !saved.has_login() || !updated.has_login() || !youtube_auth_matches(saved, current) {
        return false;
    }
    // 会话已更新时丢弃旧请求结果，避免并发响应回退轮换令牌
    if !youtube_rotating_cookies_match(saved, current) {
        return false;
    }

    let mut merged = updated;
    merged.cookies = apply_youtube_cookie_changes(&saved.cookies, current, &merged);
    if merged.nickname.is_none() {
        merged.nickname = saved.nickname.clone();
    }
    if merged.avatar_url.is_none() {
        merged.avatar_url = saved.avatar_url.clone();
    }
    *saved = merged;
    true
}

pub async fn maybe_refresh_youtube_session(app: &AppHandle, state: &AppState, force: bool) {
    refresh_youtube_session_as(app, state, force, None).await;
}

/// expected 是调用方核对过的操作代际：此刻已换号就什么都不做，闸门只在同一代际下预记
async fn refresh_youtube_session_as(
    app: &AppHandle,
    state: &AppState,
    force: bool,
    expected: Option<AuthOperation>,
) {
    use neri_platform::api::youtube::refresh;

    let now = refresh::now_ms();
    let (operation, current) = {
        let operations = state.auth_operations.lock();
        let auth = state.auth.lock();
        (
            operations.current(AuthPlatform::Youtube),
            auth.youtube.clone().filter(YouTubeAuth::has_login),
        )
    };
    if expected.is_some_and(|expected| expected.generation() != operation.generation()) {
        return;
    }
    let Some(current) = current else { return };

    let can_rotate = refresh::has_rotation_prerequisites(&current);
    let Some(plan) = with_current_youtube_session(
        &state.auth_operations,
        &state.auth,
        operation,
        &current,
        || {
            let mut page_gate = state.youtube_refresh.lock();
            let mut rotation_gate = state.youtube_cookie_rotation.lock();
            refresh::plan_session_refresh(
                &mut page_gate,
                &mut rotation_gate,
                now,
                force,
                can_rotate,
            )
        },
    ) else {
        return;
    };
    if !plan.page_refresh && !plan.rotation {
        return;
    }

    let jar = isolated_cookie_jar(&current.cookies);
    let Ok((primary, alternate)) = state.auth_http_clients(jar) else {
        return;
    };
    let http = neri_platform::api::transport::FallbackHttp::with_fallback(
        &primary,
        &alternate,
        "youtube-refresh",
    );
    if plan.rotation {
        match refresh::rotate_youtube_session(&http, &current).await {
            Ok(result) => {
                if with_current_youtube_session(
                    &state.auth_operations,
                    &state.auth,
                    operation,
                    &current,
                    || {
                        state
                            .youtube_cookie_rotation
                            .lock()
                            .record_success(refresh::now_ms(), result.next_interval_ms);
                    },
                )
                .is_none()
                {
                    return;
                }
                if let Some(updated) = result.updated_auth {
                    if apply_youtube_session_update(
                        app,
                        state,
                        operation,
                        &current,
                        updated,
                        YouTubeSessionUpdateSource::CookieRotation,
                    ) {
                        refresh::skip_planned_page_refresh(
                            &mut state.youtube_refresh.lock(),
                            plan,
                            now,
                        );
                        return;
                    }
                }
            }
            Err(error) => {
                if with_current_youtube_session(
                    &state.auth_operations,
                    &state.auth,
                    operation,
                    &current,
                    || {
                        state
                            .youtube_cookie_rotation
                            .lock()
                            .record_failure(refresh::now_ms());
                    },
                )
                .is_none()
                {
                    return;
                }
                log::warn!(target: "youtube-refresh", "RotateCookies failed: {error}");
            }
        }
    }

    if !plan.page_refresh {
        return;
    }

    match refresh::refresh_youtube_session(&http, &current).await {
        Ok(updated) => {
            if with_current_youtube_session(
                &state.auth_operations,
                &state.auth,
                operation,
                &current,
                || {
                    state
                        .youtube_refresh
                        .lock()
                        .record_success(refresh::now_ms());
                },
            )
            .is_none()
            {
                return;
            }
            if let Some(new_auth) = updated {
                apply_youtube_session_update(
                    app,
                    state,
                    operation,
                    &current,
                    new_auth,
                    YouTubeSessionUpdateSource::PageRefresh,
                );
            }
        }
        Err(e) => {
            if with_current_youtube_session(
                &state.auth_operations,
                &state.auth,
                operation,
                &current,
                || {
                    state
                        .youtube_refresh
                        .lock()
                        .record_failure(refresh::now_ms());
                },
            )
            .is_none()
            {
                return;
            }
            log::warn!(target: "youtube-refresh", "refresh failed: {e}");
        }
    }
}

/// 目录请求遇到 401 或已登出时由客户端回调：强制续期一次，只交回同一账号的最新登录态。
/// operation 是发起目录请求时的操作代际：期间换了号就不续期当前账号，也不把新账号的结果交给旧请求
pub(crate) fn youtube_catalog_client(
    app: &AppHandle,
    state: &AppState,
    operation: AuthOperation,
) -> neri_platform::api::youtube::client::YouTubeClient {
    let app = app.clone();
    state
        .youtube()
        .with_auth_renewal(move |previous: YouTubeAuth| {
            let app = app.clone();
            async move {
                let state = app.state::<AppState>();
                renew_youtube_session_for(&app, &state, operation, &previous).await;
                // 期间重新导入同一账号也会换代际：只在请求的代际内交回最新凭据
                current_youtube_profile_session(state.inner(), operation, &previous)
            }
        })
}

/// 续期入口先核对请求时的代际和账号快照，旧账号的 401 不能起续期、也不能预记当前账号的闸门
async fn renew_youtube_session_for(
    app: &AppHandle,
    state: &AppState,
    operation: AuthOperation,
    previous: &YouTubeAuth,
) {
    let still_current = {
        let operations = state.auth_operations.lock();
        let auth = state.auth.lock();
        renewal_target_is_current(&operations, auth.youtube.as_ref(), operation, previous)
    };
    if still_current {
        refresh_youtube_session_as(app, state, true, Some(operation)).await;
    }
}

fn renewal_target_is_current(
    operations: &AuthOperations,
    saved: Option<&YouTubeAuth>,
    operation: AuthOperation,
    previous: &YouTubeAuth,
) -> bool {
    operations.is_current(operation)
        && saved.is_some_and(|saved| saved.has_login() && youtube_auth_matches(saved, previous))
}

fn latest_youtube_session_for(
    latest: Option<YouTubeAuth>,
    previous: &YouTubeAuth,
) -> Option<YouTubeAuth> {
    latest.filter(|latest| latest.has_login() && youtube_auth_matches(latest, previous))
}

fn schedule_missing_account_profiles(app: &AppHandle, state: &AppState) {
    let (netease, bilibili) = {
        let mut operations = state.auth_operations.lock();
        let auth = state.auth.lock();
        (
            auth.netease
                .as_ref()
                .filter(|auth| auth.has_login() && auth.user_id.is_none())
                .and_then(|auth| {
                    operations
                        .claim_profile_refresh(AuthPlatform::Netease, std::time::Instant::now())
                        .map(|operation| {
                            (
                                operation,
                                AuthState {
                                    netease: Some(auth.clone()),
                                    ..AuthState::default()
                                },
                            )
                        })
                }),
            auth.bilibili
                .as_ref()
                .filter(|auth| auth.has_login() && auth.mid.is_none())
                .and_then(|auth| {
                    operations
                        .claim_profile_refresh(AuthPlatform::Bilibili, std::time::Instant::now())
                        .map(|operation| {
                            (
                                operation,
                                AuthState {
                                    bilibili: Some(auth.clone()),
                                    ..AuthState::default()
                                },
                            )
                        })
                }),
        )
    };
    for (operation, previous) in [netease, bilibili].into_iter().flatten() {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let state = app.state::<AppState>();
            let result = refresh_missing_account_profile(&app, &state, operation, previous).await;
            state.auth_operations.lock().finish_profile_refresh(
                operation,
                result.is_ok(),
                std::time::Instant::now(),
            );
            if result.is_err() {
                log::warn!(target: "auth", "{} 登录资料补齐失败，保留已保存凭据", operation.platform.as_str());
            }
        });
    }
}

async fn refresh_missing_account_profile(
    app: &AppHandle,
    state: &AppState,
    operation: AuthOperation,
    previous: AuthState,
) -> AppResult<()> {
    let (id, nickname, avatar_url) = match operation.platform {
        AuthPlatform::Netease => {
            let previous = previous
                .netease
                .ok_or_else(|| AppError::Other("Netease session missing".into()))?;
            let jar = isolated_cookie_jar(&previous.cookies);
            let client = netease_auth_client(state, &jar)?;
            let account =
                tokio::time::timeout(AUTH_PROFILE_REFRESH_TIMEOUT, client.get_user_account())
                    .await
                    .map_err(|_| AppError::Other("Account profile request timed out".into()))??;
            let id = netease_verified_account_id(&account)
                .ok_or_else(|| AppError::Other("Netease account identity missing".into()))?;
            (
                id,
                account["profile"]["nickname"].as_str().map(String::from),
                account["profile"]["avatarUrl"].as_str().map(String::from),
            )
        }
        AuthPlatform::Bilibili => {
            let previous = previous
                .bilibili
                .ok_or_else(|| AppError::Other("Bilibili session missing".into()))?;
            let jar = isolated_cookie_jar(&previous.cookies);
            let client = bilibili_auth_client(state, &jar)?;
            let info = tokio::time::timeout(AUTH_PROFILE_REFRESH_TIMEOUT, client.get_user_info())
                .await
                .map_err(|_| AppError::Other("Account profile request timed out".into()))??;
            let id = bili_verified_nav_mid(&info, &previous.cookies)
                .ok_or_else(|| AppError::Other("Bilibili account identity missing".into()))?;
            (
                id,
                info["data"]["uname"].as_str().map(String::from),
                info["data"]["face"].as_str().map(String::from),
            )
        }
        AuthPlatform::Youtube => return Ok(()),
    };
    {
        let operations = state.auth_operations.lock();
        if !operations.is_current(operation) {
            return Ok(());
        }
        let mut auth = state.auth.lock();
        match operation.platform {
            AuthPlatform::Netease => {
                let Some(saved) = auth.netease.as_mut().filter(|auth| auth.has_login()) else {
                    return Ok(());
                };
                saved.user_id = Some(id);
                saved.nickname = nickname.or_else(|| saved.nickname.clone());
                saved.avatar_url = avatar_url.or_else(|| saved.avatar_url.clone());
            }
            AuthPlatform::Bilibili => {
                let Some(saved) = auth.bilibili.as_mut().filter(|auth| auth.has_login()) else {
                    return Ok(());
                };
                saved.mid = Some(id);
                saved.nickname = nickname.or_else(|| saved.nickname.clone());
                saved.avatar_url = avatar_url.or_else(|| saved.avatar_url.clone());
            }
            AuthPlatform::Youtube => return Ok(()),
        }
        cookies::save_auth(app, &auth);
    }
    let _ = app.emit("auth-profile-updated", operation.platform.as_str());
    Ok(())
}

/// 立即返回保存状态，缺失的账号 ID 在后台按会话去重补齐
#[tauri::command]
pub async fn check_auth_status(
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<AuthStatusResponse> {
    let status = state.auth.lock().to_status_response();
    schedule_missing_account_profiles(&app, &state);
    Ok(status)
}

#[derive(Serialize)]
pub struct DebugCookieStorageStatus {
    available: bool,
    stored: bool,
}

/// 查询 Debug Cookie 存储状态，不读取 Cookie 内容
#[tauri::command]
pub fn get_debug_cookie_storage_status() -> DebugCookieStorageStatus {
    DebugCookieStorageStatus {
        available: cfg!(debug_assertions),
        stored: neri_common::security::debug_secret_exists(neri_common::security::AUTH_STATE_KEY),
    }
}

/// Debug 构建中删除持久化、内存、请求 Jar 和 WebView 中的全部登录 Cookie
#[tauri::command]
pub async fn clear_debug_cookie_storage(
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<()> {
    #[cfg(not(debug_assertions))]
    {
        let _ = app;
        let _ = state;
        Err(AppError::Other(
            "Debug Cookie storage is unavailable in release builds".into(),
        ))
    }

    #[cfg(debug_assertions)]
    {
        let operations = {
            let mut operations = state.auth_operations.lock();
            let mut auth = state.auth.lock();
            if !cookies::delete_persisted_auth(&app) {
                return Err(AppError::Other(
                    "Failed to delete debug Cookie storage".into(),
                ));
            }
            let invalidated = operations.invalidate_all();
            let previous_auth = std::mem::take(&mut *auth);
            for platform in ["netease", "bilibili", "youtube"] {
                cookie_jar::expire_platform_cookies(&state.cookie_jar, &previous_auth, platform);
            }
            reset_youtube_session_gates(&state);
            invalidated
        };
        clear_webview_cookies(&app, None, &operations).await
    }
}

/// 登出指定平台
#[tauri::command]
pub async fn logout(platform: String, app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    let auth_platform = AuthPlatform::from_name(&platform)
        .ok_or_else(|| AppError::Other(format!("Unknown platform: {platform}")))?;
    let mut operations = state.auth_operations.lock();
    let operation = operations.begin(auth_platform);
    let mut auth = state.auth.lock();

    // 过期 reqwest Jar 中的 Cookie
    cookie_jar::expire_platform_cookies(&state.cookie_jar, &auth, &platform);

    // 清除内存状态
    match platform.as_str() {
        "netease" => auth.netease = None,
        "bilibili" => auth.bilibili = None,
        "youtube" => {
            auth.youtube = None;
            reset_youtube_session_gates(&state);
        }
        _ => return Err(AppError::Other(format!("Unknown platform: {}", platform))),
    }

    // 持久化
    cookies::save_auth(&app, &auth);

    // 清除 WebView2 浏览器 cookie（所有平台共享一个 cookie store）
    drop(auth);
    drop(operations);

    // 在后台清除该平台的 WebView cookie
    let app_clone = app.clone();
    tokio::task::spawn(async move {
        if let Err(e) = clear_webview_cookies(&app_clone, Some(&platform), &[operation]).await {
            log::warn!(target: "auth", "清除 WebView cookie 失败: {}", e);
        }
    });

    Ok(())
}

/// 把共享 Jar 中被服务端轮换过的 Cookie 回写到持久层
///
/// 只在真的发生变更时落盘，避免心跳频繁写钥匙串。
pub fn persist_rotated_cookies(app: &AppHandle, state: &AppState) {
    let mut auth = state.auth.lock();
    // 启动时没读出来的登录凭据可能已经可读，补回登录态并让页面刷新
    let restored = cookies::recover_auth(&mut auth);
    cookie_jar::inject_all(&state.cookie_jar, &restored);
    if cookie_jar::sync_auth_from_jar(&state.cookie_jar, &mut auth) {
        cookies::save_auth(app, &auth);
        log::info!(target: "auth", "已回收服务端轮换的 Cookie 并落盘");
    }
    drop(auth);
    for (platform, present) in [
        (AuthPlatform::Netease, restored.netease.is_some()),
        (AuthPlatform::Bilibili, restored.bilibili.is_some()),
        (AuthPlatform::Youtube, restored.youtube.is_some()),
    ] {
        if present {
            log::info!(target: "auth", "restored the stored {} login", platform.as_str());
            let _ = app.emit("auth-profile-updated", platform.as_str());
        }
    }
}

/// 各平台在 WebView cookie store 中占用的域
fn platform_cookie_domains(platform: &str) -> &'static [&'static str] {
    match platform {
        "netease" => &["163.com"],
        "bilibili" => &["bilibili.com", "bilivideo.com", "biliapi.net"],
        "youtube" => &["youtube.com", "google.com", "googleapis.com", "ytimg.com"],
        _ => &[],
    }
}

fn cookie_domain_belongs_to(cookie_domain: &str, domains: &[&str]) -> bool {
    let cookie_domain = cookie_domain.trim_start_matches('.').to_ascii_lowercase();
    if cookie_domain.is_empty() {
        return false;
    }
    domains
        .iter()
        .any(|domain| cookie_domain == *domain || cookie_domain.ends_with(&format!(".{domain}")))
}

/// 仅在对应会话仍未改变时清除 WebView Cookie
///
/// `platform` 为 None 时清空全部（仅 Debug 的清库入口使用）。
/// 三个平台共用同一个 WebView cookie store，所以绝不能用
/// `clear_all_browsing_data()` —— 登出一个平台会把另外两个的浏览器登录态一起抹掉。
async fn clear_webview_cookies(
    app: &AppHandle,
    platform: Option<&str>,
    expected: &[AuthOperation],
) -> AppResult<()> {
    // 创建一个不可见的临时窗口来操作 WebView cookie；各平台的清理可能重叠，标签不能重名
    static CLEANER_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let label = format!(
        "cookie-cleaner-{}",
        CLEANER_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let window = WebviewWindowBuilder::new(
        app,
        &label,
        WebviewUrl::External("about:blank".parse().unwrap()),
    )
    .visible(false)
    .main_browser_args(app)
    .build()
    .map_err(|e| AppError::Other(format!("Failed to create cleaner window: {}", e)))?;

    // 短暂等待窗口初始化
    tokio::time::sleep(Duration::from_millis(200)).await;

    let state = app.state::<AppState>();
    match platform {
        None => {
            let operations = state.auth_operations.lock();
            if operations_still_current(&operations, expected) {
                let _ = window.clear_all_browsing_data();
            }
        }
        Some(platform) => {
            let domains = platform_cookie_domains(platform);
            let cleared = delete_cookies_while_current(
                &state.auth_operations,
                expected,
                || window.cookies(),
                |cookie| {
                    let domain = cookie.domain().unwrap_or_default().to_string();
                    if !cookie_domain_belongs_to(&domain, domains) {
                        return;
                    }
                    if let Err(e) = window.delete_cookie(cookie) {
                        log::warn!(target: "auth", "删除 WebView cookie 失败: {}", e);
                    }
                },
            );
            if let Err(e) = cleared {
                log::warn!(
                    target: "auth",
                    "无法枚举 WebView cookie，跳过按域清理: {}",
                    e,
                );
            }
        }
    }

    // 关闭临时窗口
    let _ = window.close();

    Ok(())
}

fn operations_still_current(operations: &AuthOperations, expected: &[AuthOperation]) -> bool {
    expected
        .iter()
        .all(|operation| operations.is_current(*operation))
}

/// 枚举时不持 auth_operations：WebView 的 cookies() 会阻塞到主线程事件循环应答，
/// 主线程上的调用若正等这把锁，两边就互相卡死。枚举前后各核一次代际，期间换号或登出就不删；
/// 删除只投递消息、不等主线程，可以在锁内做
fn delete_cookies_while_current<T, E>(
    operations: &parking_lot::Mutex<AuthOperations>,
    expected: &[AuthOperation],
    list: impl FnOnce() -> Result<Vec<T>, E>,
    delete: impl FnMut(T),
) -> Result<(), E> {
    if !operations_still_current(&operations.lock(), expected) {
        return Ok(());
    }
    let cookies = list()?;
    let operations = operations.lock();
    if operations_still_current(&operations, expected) {
        cookies.into_iter().for_each(delete);
    }
    Ok(())
}
