//! 自定义代理端点，取值规则对齐 Android NetworkProxyEndpoint：只有 `http://` 或 `socks5://`
//! 加主机和端口，不带账号、路径、查询和片段；设置里存规范化后的 URI

use std::collections::HashSet;
use std::net::Ipv6Addr;
use std::sync::LazyLock;

use hyper_util::client::proxy::matcher::Matcher;
use parking_lot::RwLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyKind {
    Http,
    Socks5,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProxyEndpoint {
    kind: ProxyKind,
    /// ASCII 主机名或 IP，IPv6 不带方括号
    host: String,
    port: u16,
}

impl ProxyEndpoint {
    pub fn parse(raw: &str) -> Option<Self> {
        let (scheme, authority) = raw.trim().split_once("://")?;
        let kind = match scheme.to_ascii_lowercase().as_str() {
            "http" => ProxyKind::Http,
            "socks5" => ProxyKind::Socks5,
            _ => return None,
        };
        if authority.contains(['@', '/', '?', '#']) {
            return None;
        }
        let (host, port) = match authority.strip_prefix('[') {
            Some(rest) => {
                let (literal, port) = rest.split_once(']')?;
                (
                    literal.parse::<Ipv6Addr>().ok()?.to_string(),
                    port.strip_prefix(':')?,
                )
            }
            None => {
                let (host, port) = authority.rsplit_once(':')?;
                (normalize_host(host)?, port)
            }
        };
        Some(Self {
            kind,
            host,
            port: parse_port(port)?,
        })
    }

    pub fn kind(&self) -> ProxyKind {
        self.kind
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn uri(&self) -> String {
        let scheme = match self.kind {
            ProxyKind::Http => "http",
            ProxyKind::Socks5 => "socks5",
        };
        self.with_scheme(scheme)
    }

    /// SOCKS5 用 socks5h，把目标域名交给代理解析，对齐 Android 的 createUnresolved
    pub(super) fn reqwest_proxy(&self) -> reqwest::Result<reqwest::Proxy> {
        let scheme = match self.kind {
            ProxyKind::Http => "http",
            ProxyKind::Socks5 => "socks5h",
        };
        reqwest::Proxy::all(self.with_scheme(scheme))
    }

    fn with_scheme(&self, scheme: &str) -> String {
        if self.host.contains(':') {
            format!("{scheme}://[{}]:{}", self.host, self.port)
        } else {
            format!("{scheme}://{}:{}", self.host, self.port)
        }
    }
}

/// 端口必须显式写出且在 1..=65535，只接受十进制数字
fn parse_port(value: &str) -> Option<u16> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse::<u16>().ok().filter(|port| *port != 0)
}

/// 国际化域名转成 ASCII；域名标签按 STD3 规则校验，与 Android 的 IDN.USE_STD3_ASCII_RULES 一致
fn normalize_host(host: &str) -> Option<String> {
    match url::Host::parse(host).ok()? {
        url::Host::Ipv4(address) => Some(address.to_string()),
        url::Host::Ipv6(_) => None,
        url::Host::Domain(domain) => {
            let valid = domain.len() <= 253
                && domain.split('.').all(|label| {
                    !label.is_empty()
                        && label.len() <= 63
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                });
            valid.then_some(domain)
        }
    }
}

/// 向系统代理设置问代理主机用的目标主机：hyper-util 0.1.20 的 Matcher 不公开 http/https 代理，
/// 只能经 `intercept` 按目标问，而问的时候会套用排除列表。排除列表的域名项只认整个主机或以点
/// 分隔的后缀，不带点的随机主机只有 `*` 能排除，而那时 reqwest 对任何目标都不走系统代理
static SYSTEM_PROXY_PROBE_HOST: LazyLock<String> =
    LazyLock::new(|| format!("neriplayer-{}", uuid::Uuid::new_v4().simple()));

/// 跟随系统代理时 reqwest 会连的代理主机，解析它们要走系统 DNS，对齐 Android 的 systemProxyHosts；
/// 每套路由的代理侧解析器各持一份，换了设置，旧系统代理的主机不会让直连或自定义代理绕开 DoH
#[derive(Default)]
pub(super) struct SystemProxyHosts(RwLock<HashSet<String>>);

impl SystemProxyHosts {
    pub(super) fn record(&self) {
        self.remember_intercepted(&Matcher::from_system());
    }

    pub(super) fn remember_intercepted(&self, matcher: &Matcher) {
        for scheme in ["http", "https"] {
            let probe = format!("{scheme}://{}/", *SYSTEM_PROXY_PROBE_HOST);
            if let Some(intercept) = probe
                .parse::<http::Uri>()
                .ok()
                .and_then(|uri| matcher.intercept(&uri))
            {
                self.remember(intercept.uri());
            }
        }
    }

    pub(super) fn remember(&self, uri: &http::Uri) {
        if let Some(host) = uri.host() {
            let host = host.trim_end_matches('.').to_ascii_lowercase();
            if !self.contains(&host) {
                self.0.write().insert(host);
            }
        }
    }

    pub(super) fn contains(&self, host: &str) -> bool {
        self.0.read().contains(host)
    }
}

#[cfg(test)]
mod tests {
    use super::{ProxyEndpoint, ProxyKind};

    #[test]
    fn explicit_http_and_socks_endpoints_keep_their_canonical_uri() {
        for value in ["http://proxy.local:8080", "socks5://[::1]:1080"] {
            let endpoint = ProxyEndpoint::parse(value).expect(value);
            assert_eq!(endpoint.uri(), value);
        }
        let socks = ProxyEndpoint::parse(" SOCKS5://Proxy.Example:1080 ").unwrap();
        assert_eq!(socks.kind(), ProxyKind::Socks5);
        assert_eq!(socks.host(), "proxy.example");
        assert_eq!(socks.port(), 1080);
    }

    #[test]
    fn international_domain_names_and_literal_addresses_are_accepted() {
        assert_eq!(
            ProxyEndpoint::parse("http://代理.example:1").map(|endpoint| endpoint.uri()),
            Some("http://xn--mnq481g.example:1".into())
        );
        assert_eq!(
            ProxyEndpoint::parse("http://127.0.0.1:65535").map(|endpoint| endpoint.uri()),
            Some("http://127.0.0.1:65535".into())
        );
        assert_eq!(
            ProxyEndpoint::parse("socks5://[2001:0db8::0001]:1080").map(|endpoint| endpoint.uri()),
            Some("socks5://[2001:db8::1]:1080".into())
        );
    }

    #[test]
    fn invalid_ports_paths_and_credentials_are_not_proxy_endpoints() {
        for value in [
            "http://host",
            "http://host:0",
            "socks5://host:65536",
            "http://host:99/path",
            "http://host:99/",
            "http://user@proxy:80",
            "https://host:443",
            "http://host:99?q=x",
            "http://host:99#frag",
            "socks4://host:1080",
            "http://host:+80",
            "proxy.example:8080",
            "",
        ] {
            assert_eq!(ProxyEndpoint::parse(value), None, "{value}");
        }
    }

    #[test]
    fn malformed_hosts_are_rejected() {
        for host in [
            "",
            "bad host",
            "a..example",
            "-proxy.example",
            "proxy_.example",
            "host:8080",
            "[2001:db8:::1]",
            "2001:db8::1",
            "proxy.example\\ignored",
        ] {
            assert_eq!(
                ProxyEndpoint::parse(&format!("http://{host}:8080")),
                None,
                "{host}"
            );
        }
    }
}
