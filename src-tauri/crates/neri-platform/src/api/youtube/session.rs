// YouTube 登录会话维护：合并 Set-Cookie，避免会话漂移
use std::collections::{HashMap, HashSet};

use crate::auth::state::{CookieEntry, YouTubeAuth};

const IDENTITY_COOKIE_KEYS: &[&str] = &[
    "SID",
    "HSID",
    "SSID",
    "LSID",
    "LOGIN_INFO",
    "__Secure-1PSID",
    "__Secure-3PSID",
];

// 与 Android sanitizePersistedCookies 对齐；LSID 只属于 accounts.google.com，
// 桌面端不再向该域发请求，存下来只会多留一份 Google 账号凭据
const PERSISTED_COOKIE_KEYS: &[&str] = &[
    "SID",
    "HSID",
    "SSID",
    "APISID",
    "SAPISID",
    "LOGIN_INFO",
    "SIDCC",
    "__Secure-1PSID",
    "__Secure-3PSID",
    "__Secure-1PAPISID",
    "__Secure-3PAPISID",
    "__Secure-1PSIDTS",
    "__Secure-3PSIDTS",
    "__Secure-1PSIDCC",
    "__Secure-3PSIDCC",
    "PREF",
    "SOCS",
    "CONSENT",
    "GPS",
    "VISITOR_INFO1_LIVE",
    "VISITOR_PRIVACY_METADATA",
    "YSC",
];

/// 带轮换语义的会话令牌：Google 每次签发新值都会作废旧值，必须收编，否则会重放已作废的令牌
const ROTATING_SESSION_COOKIE_KEYS: &[&str] = &["__Secure-1PSIDTS", "__Secure-3PSIDTS"];

fn is_rotating_session_cookie(name: &str) -> bool {
    ROTATING_SESSION_COOKIE_KEYS
        .iter()
        .any(|key| key.eq_ignore_ascii_case(name))
}

pub fn canonical_cookie_key(name: &str) -> Option<&'static str> {
    PERSISTED_COOKIE_KEYS
        .iter()
        .copied()
        .find(|key| key.eq_ignore_ascii_case(name))
}

pub(crate) fn cookie_key_allowed(name: &str) -> bool {
    canonical_cookie_key(name).is_some()
        || name.starts_with("__Secure-")
        || name.starts_with("__Host-")
}

/// Cookie 是否作用于 youtube.com（含子域）
///
/// 存档同时保存 .google.com 与 .youtube.com 两套同名会话，只有后者随 YouTube 请求发送
pub(crate) fn is_youtube_cookie_domain(domain: &str) -> bool {
    let domain = normalized_cookie_domain(domain);
    domain == "youtube.com" || domain.ends_with(".youtube.com")
}

fn normalized_cookie_domain(domain: &str) -> String {
    domain.trim_start_matches('.').to_ascii_lowercase()
}

/// 两个参数都是规范化后的域：domain 等于 parent 或是它的子域
fn domain_within(domain: &str, parent: &str) -> bool {
    domain == parent
        || domain
            .strip_suffix(parent)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

/// 解析响应 Set-Cookie 头为 CookieEntry
///
/// 过期、删除指令一律丢弃：合并从不删除存档里的值，把它们当新凭据收下只会让
/// `SID=EXPIRED` 这类值覆盖登录态并落盘。host 是响应最终所在的主机：没有 Domain 的
/// Cookie 只属于该主机，按不带前导点的主机名保存，不能放大成整个 youtube.com
pub fn parse_set_cookie_headers(headers: &[String], host: &str) -> Vec<CookieEntry> {
    let mut out = Vec::new();
    for header in headers {
        if let Some(entry) = parse_single_set_cookie(header, host) {
            out.push(entry);
        }
    }
    out
}

fn parse_single_set_cookie(header: &str, host: &str) -> Option<CookieEntry> {
    let mut segments = header.split(';');
    let (name, value) = segments.next()?.trim().split_once('=')?;
    let name = name.trim();
    let value = value.trim();
    if name.is_empty() || value.is_empty() || !cookie_key_allowed(name) {
        return None;
    }

    let mut domain = host.trim_start_matches('.').to_ascii_lowercase();
    let mut max_age = None;
    let mut expired = false;
    for part in segments {
        let (key, attribute) = part.split_once('=').unwrap_or((part, ""));
        let key = key.trim();
        let attribute = attribute.trim();
        if key.eq_ignore_ascii_case("Domain") {
            if !attribute.is_empty() {
                domain = format!(".{}", attribute.trim_start_matches('.'));
            }
        } else if key.eq_ignore_ascii_case("Max-Age") {
            max_age = attribute.parse::<i64>().ok().or(max_age);
        } else if key.eq_ignore_ascii_case("Expires") {
            expired |= expires_in_past(attribute);
        }
    }
    // RFC 6265：有效的 Max-Age 优先于 Expires
    let removal = match max_age {
        Some(max_age) => max_age <= 0,
        None => expired,
    };
    if domain.is_empty() || removal || is_removal_value(value) {
        return None;
    }

    Some(CookieEntry {
        name: name.to_string(),
        value: value.to_string(),
        domain,
    })
}

/// Google 下发登出时用 `SID=EXPIRED; Expires=...1990`，Android 只识别 1969/1970，这里额外加固
fn is_removal_value(value: &str) -> bool {
    value.eq_ignore_ascii_case("EXPIRED") || value.eq_ignore_ascii_case("deleted")
}

fn expires_in_past(raw: &str) -> bool {
    // Cookie 常用 `01-Jan-1990` 写法，换成空格后按 RFC 2822 解析
    match chrono::DateTime::parse_from_rfc2822(&raw.replace('-', " ")) {
        Ok(expires) => expires < chrono::Utc::now(),
        Err(_) => raw.contains("1970") || raw.contains("1969"),
    }
}

type CookieKey = (String, String);

/// 按「名字 + 规范化域」建索引：两套域下的同名会话值不同，按名字去重会丢掉其中一份
fn cookies_to_map(entries: &[CookieEntry]) -> HashMap<CookieKey, CookieEntry> {
    let mut map = HashMap::new();
    for entry in entries {
        if entry.name.is_empty() || entry.value.is_empty() {
            continue;
        }
        map.insert(cookie_map_key(entry), entry.clone());
    }
    map
}

fn cookie_map_key(entry: &CookieEntry) -> CookieKey {
    (entry.name.clone(), normalized_cookie_domain(&entry.domain))
}

fn has_conflicting_identity(
    previous: &HashMap<CookieKey, CookieEntry>,
    observed: &[CookieEntry],
) -> bool {
    observed.iter().any(|entry| {
        IDENTITY_COOKIE_KEYS.contains(&entry.name.as_str())
            && !entry.value.is_empty()
            && previous
                .get(&cookie_map_key(entry))
                .is_some_and(|saved| !saved.value.is_empty() && saved.value != entry.value)
    })
}

fn sort_cookies(cookies: &mut [CookieEntry]) {
    cookies.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.domain.cmp(&right.domain))
    });
}

/// 合并观察值到现有会话：按域更新，从不删除或清空旧值，登录身份不会被单条响应抹掉
pub fn merge_youtube_auth_cookies(base: &YouTubeAuth, observed: &[CookieEntry]) -> YouTubeAuth {
    if observed.is_empty() {
        return base.clone();
    }

    let previous = cookies_to_map(&base.cookies);
    // 同一批响应换了身份时不收轮换令牌，免得把另一个会话的 *PSIDTS 配到当前身份上
    let identity_changed = has_conflicting_identity(&previous, observed);
    let mut merged = previous;
    let mut adopted = HashSet::new();
    for entry in observed {
        if entry.name.is_empty() || entry.value.is_empty() || !cookie_key_allowed(&entry.name) {
            continue;
        }
        if is_rotating_session_cookie(&entry.name)
            && (identity_changed || !is_youtube_cookie_domain(&entry.domain))
        {
            continue;
        }
        let key = cookie_map_key(entry);
        // 新值覆盖的主机上，旧的窄域副本（WebView 留下的 host-only）会被优先选中，得一并清掉；
        // 更宽域的同名值仍服务其它主机，保留。同一批响应刚收下的窄域值是有效的，不清
        if is_youtube_cookie_domain(&key.1) {
            merged.retain(|stored, _| {
                stored.0 != key.0 || adopted.contains(stored) || !domain_within(&stored.1, &key.1)
            });
        }
        adopted.insert(key.clone());
        merged.insert(key, entry.clone());
    }

    let mut cookies: Vec<CookieEntry> = merged.into_values().collect();
    sort_cookies(&mut cookies);
    YouTubeAuth {
        cookies,
        nickname: base.nickname.clone(),
        avatar_url: base.avatar_url.clone(),
        auth_user: base.auth_user.clone(),
    }
}

/// 应用 accounts.youtube.com RotateCookies 签发的新 *PSIDTS
///
/// 只替换 youtube.com 那套会话里被新值作用域覆盖的同名值；google.com 那套不由该端点签发，原样保留
pub fn merge_rotated_youtube_cookies(base: &YouTubeAuth, rotated: &[CookieEntry]) -> YouTubeAuth {
    let mut cookies = base.cookies.clone();
    for observed in rotated {
        if !is_rotating_session_cookie(&observed.name)
            || observed.value.is_empty()
            || !is_youtube_cookie_domain(&observed.domain)
        {
            continue;
        }
        // 只替换新值作用域覆盖的旧副本：accounts 子域的新值不发给 Music，不能删掉 .youtube.com 那份
        let scope = normalized_cookie_domain(&observed.domain);
        cookies.retain(|cookie| {
            cookie.name != observed.name
                || !domain_within(&normalized_cookie_domain(&cookie.domain), &scope)
        });
        cookies.push(observed.clone());
    }
    cookies.sort_by(|left, right| left.name.cmp(&right.name));
    YouTubeAuth {
        cookies,
        nickname: base.nickname.clone(),
        avatar_url: base.avatar_url.clone(),
        auth_user: base.auth_user.clone(),
    }
}

pub fn youtube_auth_changed(previous: &YouTubeAuth, current: &YouTubeAuth) -> bool {
    let left: HashSet<_> = previous
        .cookies
        .iter()
        .map(|c| (c.name.as_str(), c.value.as_str(), c.domain.as_str()))
        .collect();
    let right: HashSet<_> = current
        .cookies
        .iter()
        .map(|c| (c.name.as_str(), c.value.as_str(), c.domain.as_str()))
        .collect();
    left != right || previous.selected_auth_user() != current.selected_auth_user()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MUSIC: &str = "music.youtube.com";

    #[test]
    fn parse_set_cookie_keeps_sapisid() {
        let headers = vec![
            "SAPISID=abc123; Path=/; Domain=.youtube.com; Secure".into(),
            "random=1; Path=/".into(),
        ];
        let parsed = parse_set_cookie_headers(&headers, MUSIC);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "SAPISID");
        assert_eq!(parsed[0].value, "abc123");
    }

    #[test]
    fn merge_preserves_identity_cookies() {
        let base = YouTubeAuth {
            cookies: vec![
                CookieEntry {
                    name: "SID".into(),
                    value: "sid-old".into(),
                    domain: ".youtube.com".into(),
                },
                CookieEntry {
                    name: "SAPISID".into(),
                    value: "sap-old".into(),
                    domain: ".youtube.com".into(),
                },
            ],
            nickname: Some("n".into()),
            avatar_url: None,
            auth_user: Some("2".into()),
        };
        let observed = vec![CookieEntry {
            name: "SAPISID".into(),
            value: "sap-new".into(),
            domain: ".youtube.com".into(),
        }];
        let merged = merge_youtube_auth_cookies(&base, &observed);
        assert_eq!(merged.selected_auth_user(), Some("2"));
        assert!(merged
            .cookies
            .iter()
            .any(|c| c.name == "SID" && c.value == "sid-old"));
        assert!(merged
            .cookies
            .iter()
            .any(|c| c.name == "SAPISID" && c.value == "sap-new"));
    }

    #[test]
    fn google_domain_rotating_tokens_are_not_adopted_from_youtube_responses() {
        let base = YouTubeAuth {
            cookies: vec![
                CookieEntry {
                    name: "SID".into(),
                    value: "sid".into(),
                    domain: ".youtube.com".into(),
                },
                CookieEntry {
                    name: "__Secure-3PSIDTS".into(),
                    value: "sidts-login".into(),
                    domain: ".google.com".into(),
                },
            ],
            nickname: None,
            avatar_url: None,
            auth_user: None,
        };
        let observed = vec![
            CookieEntry {
                name: "__Secure-3PSIDTS".into(),
                value: "sidts-rotated".into(),
                domain: ".google.com".into(),
            },
            CookieEntry {
                name: "SIDCC".into(),
                value: "sidcc-new".into(),
                domain: ".youtube.com".into(),
            },
        ];

        let merged = merge_youtube_auth_cookies(&base, &observed);

        assert!(merged
            .cookies
            .iter()
            .any(|c| c.name == "__Secure-3PSIDTS" && c.value == "sidts-login"));
        // 非轮换令牌照常收编
        assert!(merged
            .cookies
            .iter()
            .any(|c| c.name == "SIDCC" && c.value == "sidcc-new"));
    }

    #[test]
    fn rotating_session_tokens_are_adopted_when_absent() {
        let base = YouTubeAuth {
            cookies: vec![CookieEntry {
                name: "SID".into(),
                value: "sid".into(),
                domain: ".youtube.com".into(),
            }],
            nickname: None,
            avatar_url: None,
            auth_user: None,
        };
        let observed = vec![CookieEntry {
            name: "__Secure-1PSIDTS".into(),
            value: "sidts-first".into(),
            domain: ".youtube.com".into(),
        }];

        let merged = merge_youtube_auth_cookies(&base, &observed);

        assert!(merged
            .cookies
            .iter()
            .any(|c| c.name == "__Secure-1PSIDTS" && c.value == "sidts-first"));
    }

    #[test]
    fn explicit_rotation_replaces_existing_session_tokens() {
        let base = YouTubeAuth {
            cookies: vec![CookieEntry {
                name: "__Secure-3PSIDTS".into(),
                value: "sidts-old".into(),
                domain: ".youtube.com".into(),
            }],
            nickname: Some("name".into()),
            avatar_url: None,
            auth_user: None,
        };
        let rotated = vec![CookieEntry {
            name: "__Secure-3PSIDTS".into(),
            value: "sidts-new".into(),
            domain: ".youtube.com".into(),
        }];

        let merged = merge_rotated_youtube_cookies(&base, &rotated);

        assert_eq!(
            merged
                .cookies
                .iter()
                .find(|cookie| cookie.name == "__Secure-3PSIDTS")
                .map(|cookie| cookie.value.as_str()),
            Some("sidts-new")
        );
        assert_eq!(merged.nickname.as_deref(), Some("name"));
    }

    fn entry(name: &str, value: &str, domain: &str) -> CookieEntry {
        CookieEntry {
            name: name.into(),
            value: value.into(),
            domain: domain.into(),
        }
    }

    fn auth_with(cookies: Vec<CookieEntry>) -> YouTubeAuth {
        YouTubeAuth {
            cookies,
            nickname: None,
            avatar_url: None,
            auth_user: None,
        }
    }

    fn value_at<'a>(auth: &'a YouTubeAuth, name: &str, domain: &str) -> Option<&'a str> {
        auth.cookies
            .iter()
            .find(|cookie| cookie.name == name && cookie.domain == domain)
            .map(|cookie| cookie.value.as_str())
    }

    /// 网页登录后的双域存档：google.com 和 youtube.com 下同名但不同值
    fn dual_domain_session() -> Vec<CookieEntry> {
        vec![
            entry("SID", "sid-google", ".google.com"),
            entry("SID", "sid-youtube", ".youtube.com"),
            entry("SAPISID", "sapisid-google", ".google.com"),
            entry("SAPISID", "sapisid-youtube", ".youtube.com"),
            entry("__Secure-1PSID", "psid-google", ".google.com"),
            entry("__Secure-1PSID", "psid-youtube", ".youtube.com"),
            entry("__Secure-1PSIDTS", "sidts-google", ".google.com"),
            entry("__Secure-1PSIDTS", "sidts-youtube", ".youtube.com"),
        ]
    }

    /// 移植 Android YouTubeAuthCookieLogoutGuardTest：一份登录态存档
    fn logged_in_session() -> YouTubeAuth {
        auth_with(vec![
            entry("SID", "sid-value", ".youtube.com"),
            entry("HSID", "hsid-value", ".youtube.com"),
            entry("SSID", "ssid-value", ".youtube.com"),
            entry("APISID", "apisid-value", ".youtube.com"),
            entry("SAPISID", "sapisid-value", ".youtube.com"),
            entry("LOGIN_INFO", "login-info-value", ".youtube.com"),
            entry("__Secure-1PSID", "secure-1psid", ".youtube.com"),
            entry("__Secure-3PSID", "secure-3psid", ".youtube.com"),
            entry("VISITOR_INFO1_LIVE", "visitor-value", ".youtube.com"),
        ])
    }

    fn merge_headers(base: &YouTubeAuth, headers: &[&str]) -> YouTubeAuth {
        let headers: Vec<String> = headers.iter().map(|header| header.to_string()).collect();
        merge_youtube_auth_cookies(base, &parse_set_cookie_headers(&headers, MUSIC))
    }

    #[test]
    fn expiry_and_deletion_directives_are_never_parsed_as_credentials() {
        let headers: Vec<String> = [
            "SID=EXPIRED; Max-Age=0; Path=/; Domain=.youtube.com",
            "HSID=stale; Max-Age=-1; Path=/",
            "SSID=stale; Max-Age= 0; Path=/",
            "__Secure-3PSIDTS=dead; Expires=Thu, 01 Jan 1970 00:00:00 GMT; Path=/",
            "__Secure-1PSIDTS=stale; Expires=Wed, 31 Dec 1969 23:59:59 GMT; Path=/",
            "LOGIN_INFO=; Max-Age=0; Path=/",
            // Google 登出时下发的真实形态，Android 的 1969/1970 判断漏掉了它
            "SAPISID=EXPIRED; Domain=.youtube.com; Path=/; Expires=Mon, 01-Jan-1990 00:00:00 GMT",
            "APISID=stale; domain=.youtube.com; path=/; expires=Mon, 01-Jan-1990 00:00:00 GMT",
            "__Secure-1PSID=EXPIRED; Path=/",
            "YSC=deleted; Path=/",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        assert!(parse_set_cookie_headers(&headers, MUSIC).is_empty());
    }

    #[test]
    fn live_set_cookie_attributes_are_parsed_case_insensitively() {
        let headers: Vec<String> = [
            "SIDCC=fresh; expires=Fri, 01-Jan-2100 00:00:00 GMT; path=/; domain=.youtube.com; priority=high",
            "__Secure-3PSIDCC=fresh-3; Max-Age=63072000; DOMAIN=music.youtube.com; Secure",
            // 缺省 Domain 时只属于响应所在的主机，不能放大成整个 youtube.com
            "__Secure-1PSIDTS=no-domain; Path=/; Secure; HttpOnly",
            // 有效的 Max-Age 优先于已过去的 Expires
            "YSC=max-age-wins; Max-Age=3600; Expires=Thu, 01 Jan 1970 00:00:00 GMT; Path=/",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        let parsed = parse_set_cookie_headers(&headers, "Music.YouTube.com");

        assert_eq!(
            parsed,
            vec![
                entry("SIDCC", "fresh", ".youtube.com"),
                entry("__Secure-3PSIDCC", "fresh-3", ".music.youtube.com"),
                entry("__Secure-1PSIDTS", "no-domain", "music.youtube.com"),
                entry("YSC", "max-age-wins", "music.youtube.com"),
            ]
        );
        // Max-Age=0 仍是删除指令，哪怕 Expires 在将来
        let removal = ["SIDCC=gone; Max-Age=0; Expires=Fri, 01-Jan-2100 00:00:00 GMT".to_string()];
        assert!(parse_set_cookie_headers(&removal, MUSIC).is_empty());
    }

    #[test]
    fn host_only_response_cookies_stay_on_the_host_that_set_them() {
        let base = auth_with(vec![
            entry("SAPISID", "sapisid", ".youtube.com"),
            entry("__Secure-1PSIDTS", "sidts-parent", ".youtube.com"),
        ]);

        let merged = merge_headers(&base, &["__Secure-1PSIDTS=music-only; Path=/; Secure"]);

        let select = |host| super::super::account::select_cookie_values(&merged.cookies, host);
        assert_eq!(
            select("music.youtube.com")
                .get("__Secure-1PSIDTS")
                .map(String::as_str),
            Some("music-only")
        );
        for host in ["www.youtube.com", "accounts.youtube.com"] {
            assert_eq!(
                select(host).get("__Secure-1PSIDTS").map(String::as_str),
                Some("sidts-parent"),
                "{host}"
            );
        }
    }

    #[test]
    fn narrow_cookies_from_the_same_response_survive_a_later_parent_domain_value() {
        let base = auth_with(vec![entry("SIDCC", "stale-music", "music.youtube.com")]);
        for headers in [
            [
                "SIDCC=music-new; Domain=music.youtube.com; Path=/",
                "SIDCC=parent-new; Domain=.youtube.com; Path=/",
            ],
            [
                "SIDCC=parent-new; Domain=.youtube.com; Path=/",
                "SIDCC=music-new; Domain=music.youtube.com; Path=/",
            ],
        ] {
            let merged = merge_headers(&base, &headers);
            let select = |host| super::super::account::select_cookie_values(&merged.cookies, host);
            assert_eq!(
                select("music.youtube.com").get("SIDCC").map(String::as_str),
                Some("music-new"),
                "{headers:?}"
            );
            assert_eq!(
                select("www.youtube.com").get("SIDCC").map(String::as_str),
                Some("parent-new")
            );
            assert!(!merged
                .cookies
                .iter()
                .any(|cookie| cookie.value == "stale-music"));
        }
    }

    #[test]
    fn expired_identity_cookies_from_a_response_do_not_log_the_user_out() {
        let base = logged_in_session();

        let merged = merge_headers(
            &base,
            &[
                "SID=EXPIRED; Max-Age=0; Path=/; Domain=.youtube.com",
                "__Secure-1PSID=EXPIRED; Max-Age=0; Path=/",
                "__Secure-3PSID=EXPIRED; Max-Age=0; Path=/",
                "SAPISID=EXPIRED; Domain=.youtube.com; Expires=Mon, 01-Jan-1990 00:00:00 GMT",
                "HSID=EXPIRED; Max-Age=0; Path=/; Domain=.youtube.com",
                "LOGIN_INFO=; Max-Age=0; Path=/; Domain=.youtube.com",
                "LSID=EXPIRED; Max-Age=0; Path=/",
                "HSID=; Path=/; Domain=.youtube.com",
                "SID=; Path=/; Domain=.youtube.com",
            ],
        );

        assert!(merged.has_login());
        assert!(!youtube_auth_changed(&base, &merged));
        assert_eq!(value_at(&merged, "SID", ".youtube.com"), Some("sid-value"));
        assert_eq!(
            value_at(&merged, "HSID", ".youtube.com"),
            Some("hsid-value")
        );
        assert_eq!(
            value_at(&merged, "LOGIN_INFO", ".youtube.com"),
            Some("login-info-value")
        );
        assert_eq!(
            value_at(&merged, "SAPISID", ".youtube.com"),
            Some("sapisid-value")
        );
    }

    #[test]
    fn anonymous_response_cookies_and_identity_rotation_are_still_adopted() {
        let base = logged_in_session();

        let merged = merge_headers(
            &base,
            &[
                "VISITOR_INFO1_LIVE=new-visitor; Path=/; Domain=.youtube.com",
                "YSC=new-ysc; Path=/",
                "SID=rotated-sid; Path=/; Domain=.youtube.com",
            ],
        );

        assert!(merged.has_login());
        assert_eq!(
            value_at(&merged, "VISITOR_INFO1_LIVE", ".youtube.com"),
            Some("new-visitor")
        );
        assert_eq!(value_at(&merged, "YSC", MUSIC), Some("new-ysc"));
        assert_eq!(
            value_at(&merged, "SID", ".youtube.com"),
            Some("rotated-sid")
        );
        assert!(!youtube_auth_changed(
            &base,
            &merge_headers(&base, &["SID=sid-value; Path=/; Domain=.youtube.com"])
        ));
    }

    #[test]
    fn page_merge_keeps_both_domain_copies_regardless_of_store_order() {
        for reversed in [false, true] {
            let mut cookies = dual_domain_session();
            if reversed {
                cookies.reverse();
            }
            let base = auth_with(cookies);
            assert!(base.has_login());

            let merged = merge_headers(&base, &["SIDCC=page; Domain=.youtube.com; Path=/"]);

            assert!(merged.has_login(), "reversed: {reversed}");
            for (name, google, youtube) in [
                ("SID", "sid-google", "sid-youtube"),
                ("SAPISID", "sapisid-google", "sapisid-youtube"),
                ("__Secure-1PSID", "psid-google", "psid-youtube"),
                ("__Secure-1PSIDTS", "sidts-google", "sidts-youtube"),
            ] {
                assert_eq!(value_at(&merged, name, ".google.com"), Some(google));
                assert_eq!(value_at(&merged, name, ".youtube.com"), Some(youtube));
            }
            assert_eq!(value_at(&merged, "SIDCC", ".youtube.com"), Some("page"));
            assert_eq!(merged.cookies.len(), base.cookies.len() + 1);
        }
    }

    #[test]
    fn rotating_tokens_from_youtube_responses_replace_only_the_youtube_copy() {
        let base = auth_with(dual_domain_session());

        let merged = merge_headers(
            &base,
            &["__Secure-1PSIDTS=server-rotated; Domain=.youtube.com; Path=/; Secure"],
        );

        assert_eq!(
            value_at(&merged, "__Secure-1PSIDTS", ".youtube.com"),
            Some("server-rotated")
        );
        assert_eq!(
            value_at(&merged, "__Secure-1PSIDTS", ".google.com"),
            Some("sidts-google")
        );
    }

    #[test]
    fn response_cookies_replace_stale_host_only_copies_on_the_hosts_they_cover() {
        let mut cookies = dual_domain_session();
        // WebView 登录留下的 host-only 旧副本，排序后会排在 .youtube.com 之后
        cookies.push(entry(
            "__Secure-1PSIDTS",
            "sidts-host-only",
            "music.youtube.com",
        ));
        cookies.push(entry(
            "__Secure-3PSIDCC",
            "sidcc-host-only",
            "music.youtube.com",
        ));
        cookies.push(entry("__Secure-3PSIDCC", "sidcc-youtube", ".youtube.com"));
        cookies.push(entry("__Secure-3PSIDCC", "sidcc-google", ".google.com"));
        let base = auth_with(cookies);

        let merged = merge_headers(
            &base,
            &[
                "__Secure-1PSIDTS=sidts-new; Domain=.youtube.com; Path=/; Secure",
                "__Secure-3PSIDCC=sidcc-new; Domain=.youtube.com; Path=/; Secure",
            ],
        );

        let music =
            super::super::account::select_cookie_values(&merged.cookies, "music.youtube.com");
        assert_eq!(
            music.get("__Secure-1PSIDTS").map(String::as_str),
            Some("sidts-new")
        );
        assert_eq!(
            music.get("__Secure-3PSIDCC").map(String::as_str),
            Some("sidcc-new")
        );
        assert_eq!(
            value_at(&merged, "__Secure-1PSIDTS", "music.youtube.com"),
            None
        );
        assert_eq!(
            value_at(&merged, "__Secure-3PSIDCC", ".google.com"),
            Some("sidcc-google")
        );

        // 只发给 music 主机的新值不能抹掉服务 www 的宽域值
        let narrowed = merge_headers(
            &merged,
            &["__Secure-3PSIDCC=sidcc-music; Domain=music.youtube.com; Path=/; Secure"],
        );
        let music =
            super::super::account::select_cookie_values(&narrowed.cookies, "music.youtube.com");
        let www = super::super::account::select_cookie_values(&narrowed.cookies, "www.youtube.com");
        assert_eq!(
            music.get("__Secure-3PSIDCC").map(String::as_str),
            Some("sidcc-music")
        );
        assert_eq!(
            www.get("__Secure-3PSIDCC").map(String::as_str),
            Some("sidcc-new")
        );
    }

    #[test]
    fn rotating_tokens_are_not_adopted_when_the_response_switches_identity() {
        let base = auth_with(dual_domain_session());

        let merged = merge_headers(
            &base,
            &[
                "__Secure-1PSID=other-account; Domain=.youtube.com; Path=/",
                "__Secure-1PSIDTS=other-sidts; Domain=.youtube.com; Path=/",
            ],
        );

        assert_eq!(
            value_at(&merged, "__Secure-1PSIDTS", ".youtube.com"),
            Some("sidts-youtube")
        );
    }

    #[test]
    fn rotation_updates_only_the_youtube_copy_of_a_dual_domain_session() {
        let mut cookies = dual_domain_session();
        // WebView 偶尔会留下 host-only 副本，新值写回后不能继续被它遮住
        cookies.push(entry(
            "__Secure-1PSIDTS",
            "sidts-host-only",
            "music.youtube.com",
        ));
        let base = auth_with(cookies);

        let merged = merge_rotated_youtube_cookies(
            &base,
            &[
                entry("__Secure-1PSIDTS", "sidts-rotated", ".youtube.com"),
                // accounts.youtube.com 不能替 google.com 签发 cookie
                entry("__Secure-3PSIDTS", "cross-domain", ".google.com"),
            ],
        );

        assert_eq!(
            value_at(&merged, "__Secure-1PSIDTS", ".google.com"),
            Some("sidts-google")
        );
        assert_eq!(
            merged
                .cookies
                .iter()
                .filter(|cookie| cookie.name == "__Secure-1PSIDTS"
                    && is_youtube_cookie_domain(&cookie.domain))
                .map(|cookie| cookie.value.as_str())
                .collect::<Vec<_>>(),
            ["sidts-rotated"]
        );
        assert!(!merged
            .cookies
            .iter()
            .any(|cookie| cookie.name == "__Secure-3PSIDTS"));
        assert!(merged.has_login());
        let music =
            super::super::account::select_cookie_values(&merged.cookies, "music.youtube.com");
        assert_eq!(
            music.get("__Secure-1PSIDTS").map(String::as_str),
            Some("sidts-rotated")
        );
        assert_eq!(music.get("SID").map(String::as_str), Some("sid-youtube"));
    }

    #[test]
    fn rotation_replaces_only_the_copies_its_scope_covers() {
        let base = auth_with(vec![
            entry("SAPISID", "sapisid", ".youtube.com"),
            entry("__Secure-1PSIDTS", "sidts-parent", ".youtube.com"),
            entry("__Secure-1PSIDTS", "sidts-music", "music.youtube.com"),
        ]);

        // accounts 子域的新值不随 Music 请求发送，Music 仍要用原来那份
        let accounts_only = merge_rotated_youtube_cookies(
            &base,
            &[entry(
                "__Secure-1PSIDTS",
                "sidts-accounts",
                "accounts.youtube.com",
            )],
        );
        let music = super::super::account::select_cookie_values(&accounts_only.cookies, MUSIC);
        assert_eq!(
            music.get("__Secure-1PSIDTS").map(String::as_str),
            Some("sidts-music")
        );
        assert_eq!(
            value_at(&accounts_only, "__Secure-1PSIDTS", ".youtube.com"),
            Some("sidts-parent")
        );
        assert_eq!(
            value_at(&accounts_only, "__Secure-1PSIDTS", "accounts.youtube.com"),
            Some("sidts-accounts")
        );

        // 父域轮换仍清掉遮住它的窄域旧值
        let parent = merge_rotated_youtube_cookies(
            &accounts_only,
            &[entry("__Secure-1PSIDTS", "sidts-rotated", ".youtube.com")],
        );
        assert_eq!(
            parent
                .cookies
                .iter()
                .filter(|cookie| cookie.name == "__Secure-1PSIDTS")
                .map(|cookie| cookie.value.as_str())
                .collect::<Vec<_>>(),
            ["sidts-rotated"]
        );
    }

    #[test]
    fn consent_cookies_follow_the_android_persisted_allowlist() {
        for name in ["SOCS", "CONSENT", "GPS", "VISITOR_PRIVACY_METADATA"] {
            assert_eq!(canonical_cookie_key(&name.to_ascii_lowercase()), Some(name));
        }
        assert_eq!(canonical_cookie_key("LSID"), None);
    }
}
