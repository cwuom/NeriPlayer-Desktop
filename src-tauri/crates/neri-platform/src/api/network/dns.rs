//! DNS over HTTPS，对齐 Android NetworkDns：RFC 8484 POST 查询 A 与 AAAA，按主机缓存成功结果。
//! 没有点的主机名、局域网后缀和代理主机仍走系统 DNS，代理要先连得上才能替 DoH 转发查询

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use reqwest::{Client, ClientBuilder};
use url::Url;

use super::proxy::SystemProxyHosts;

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;
pub(super) type LookupFuture = Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, BoxError>> + Send>>;

const DNS_MESSAGE: &str = "application/dns-message";
const TYPE_A: u16 = 1;
const TYPE_AAAA: u16 = 28;
const RCODE_NXDOMAIN: u16 = 3;
/// 与 OkHttp DnsOverHttps 相同的应答上限
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const DOH_TIMEOUT: Duration = Duration::from_secs(8);
const CACHE_TTL: Duration = Duration::from_secs(60);
const CACHE_MAX_ENTRIES: usize = 64;
const LOCAL_SUFFIXES: [&str; 4] = [".local", ".lan", ".localhost", ".home.arpa"];

pub struct DnsProvider {
    pub title: &'static str,
    pub url: &'static str,
    /// 预设服务器自身的地址，解析 DoH 主机名不依赖可能被污染的系统 DNS
    bootstrap: &'static [IpAddr],
}

const fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(a, b, c, d))
}

const fn v6(s: [u16; 8]) -> IpAddr {
    IpAddr::V6(Ipv6Addr::new(
        s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
    ))
}

pub const DNS_PROVIDERS: [DnsProvider; 4] = [
    DnsProvider {
        title: "Cloudflare",
        url: "https://cloudflare-dns.com/dns-query",
        bootstrap: &[
            v4(1, 1, 1, 1),
            v4(1, 0, 0, 1),
            v6([0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111]),
        ],
    },
    DnsProvider {
        title: "Google",
        url: "https://dns.google/dns-query",
        bootstrap: &[
            v4(8, 8, 8, 8),
            v4(8, 8, 4, 4),
            v6([0x2001, 0x4860, 0x4860, 0, 0, 0, 0, 0x8888]),
        ],
    },
    DnsProvider {
        title: "AdGuard",
        url: "https://dns.adguard-dns.com/dns-query",
        bootstrap: &[
            v4(94, 140, 14, 14),
            v4(94, 140, 15, 15),
            v6([0x2a10, 0x50c0, 0, 0, 0, 0, 0x0ad1, 0x00ff]),
        ],
    },
    DnsProvider {
        title: "Quad9",
        url: "https://dns.quad9.net/dns-query",
        bootstrap: &[
            v4(9, 9, 9, 9),
            v4(149, 112, 112, 112),
            v6([0x2620, 0x00fe, 0, 0, 0, 0, 0, 0x00fe]),
        ],
    },
];

/// 只接受不带账号和片段的 HTTPS 地址
pub fn parse_doh_endpoint(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    (url.scheme() == "https"
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none())
    .then_some(url)
}

/// DoH 查询用的客户端：不跟随重定向，预设服务器用内置地址，其余主机走系统 DNS
pub(super) fn doh_transport(endpoint: &Url, builder: ClientBuilder) -> reqwest::Result<Client> {
    let mut builder = builder
        .redirect(reqwest::redirect::Policy::none())
        .timeout(DOH_TIMEOUT);
    let preset = DNS_PROVIDERS
        .iter()
        .find(|provider| provider.url == endpoint.as_str());
    if let (Some(preset), Some(host)) = (preset, endpoint.host_str()) {
        let addresses: Vec<_> = preset
            .bootstrap
            .iter()
            .map(|ip| SocketAddr::new(*ip, 0))
            .collect();
        builder = builder.resolve_to_addrs(host, &addresses);
    }
    builder.build()
}

pub(super) trait DnsLookup: Send + Sync {
    fn lookup(&self, host: &str) -> LookupFuture;
}

pub(super) struct DohLookup {
    pub(super) endpoint: Url,
    pub(super) http: Client,
}

impl DnsLookup for DohLookup {
    fn lookup(&self, host: &str) -> LookupFuture {
        let endpoint = self.endpoint.clone();
        let http = self.http.clone();
        let host = host.to_owned();
        Box::pin(async move {
            let (ipv4, ipv6) = tokio::join!(
                query(&http, &endpoint, &host, TYPE_A),
                query(&http, &endpoint, &host, TYPE_AAAA),
            );
            let addresses = match (ipv4, ipv6) {
                (Err(error), Err(_)) => return Err(error),
                (ipv4, ipv6) => ipv4
                    .unwrap_or_default()
                    .into_iter()
                    .chain(ipv6.unwrap_or_default())
                    .collect::<Vec<_>>(),
            };
            if addresses.is_empty() {
                return Err(format!("{host}: no addresses from DNS over HTTPS").into());
            }
            Ok(addresses)
        })
    }
}

async fn query(
    http: &Client,
    endpoint: &Url,
    host: &str,
    record_type: u16,
) -> Result<Vec<IpAddr>, BoxError> {
    // 自定义解析地址的路径里可能带账号标识，错误信息里不带 URL
    let mut response = http
        .post(endpoint.clone())
        .header(CONTENT_TYPE, DNS_MESSAGE)
        .header(ACCEPT, DNS_MESSAGE)
        .body(encode_query(host, record_type)?)
        .send()
        .await
        .map_err(reqwest::Error::without_url)?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("{host}: DNS over HTTPS answered HTTP {status}").into());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        if body.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(format!("{host}: DNS over HTTPS response is too large").into());
        }
        body.extend_from_slice(&chunk);
    }
    decode_answers(&body, record_type).map_err(|error| format!("{host}: {error}").into())
}

/// 请求 ID 固定为 0，与 OkHttp 一致，便于 HTTP 缓存
pub(super) fn encode_query(host: &str, record_type: u16) -> Result<Vec<u8>, BoxError> {
    if host.is_empty() || host.len() > 253 {
        return Err(format!("invalid DNS name: {host}").into());
    }
    let mut message = vec![0, 0, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(format!("invalid DNS name: {host}").into());
        }
        message.push(label.len() as u8);
        message.extend_from_slice(label.as_bytes());
    }
    message.push(0);
    message.extend_from_slice(&record_type.to_be_bytes());
    message.extend_from_slice(&1u16.to_be_bytes());
    Ok(message)
}

pub(super) fn decode_answers(message: &[u8], record_type: u16) -> Result<Vec<IpAddr>, String> {
    let mut reader = Reader { message, offset: 0 };
    reader.skip(2)?;
    match reader.u16()? & 0x0f {
        0 => {}
        RCODE_NXDOMAIN => return Err("NXDOMAIN".into()),
        code => return Err(format!("DNS response code {code}")),
    }
    let questions = reader.u16()?;
    let answers = reader.u16()?;
    reader.skip(4)?;
    for _ in 0..questions {
        reader.skip_name()?;
        reader.skip(4)?;
    }
    let mut addresses = Vec::new();
    for _ in 0..answers {
        reader.skip_name()?;
        let answer_type = reader.u16()?;
        reader.skip(6)?;
        let length = usize::from(reader.u16()?);
        let data = reader.take(length)?;
        if answer_type != record_type {
            continue;
        }
        let address = if answer_type == TYPE_A {
            <[u8; 4]>::try_from(data).ok().map(IpAddr::from)
        } else {
            <[u8; 16]>::try_from(data).ok().map(IpAddr::from)
        };
        addresses.extend(address);
    }
    Ok(addresses)
}

struct Reader<'a> {
    message: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], String> {
        let end = self
            .offset
            .checked_add(length)
            .filter(|end| *end <= self.message.len())
            .ok_or("truncated DNS response")?;
        let data = &self.message[self.offset..end];
        self.offset = end;
        Ok(data)
    }

    fn skip(&mut self, length: usize) -> Result<(), String> {
        self.take(length).map(drop)
    }

    fn u16(&mut self) -> Result<u16, String> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn skip_name(&mut self) -> Result<(), String> {
        loop {
            let length = self.take(1)?[0];
            match length & 0xc0 {
                0xc0 => return self.skip(1),
                0 if length == 0 => return Ok(()),
                0 => self.skip(usize::from(length))?,
                _ => return Err("malformed DNS name".into()),
            }
        }
    }
}

struct CacheEntry {
    host: String,
    addresses: Vec<IpAddr>,
    resolved_at: Duration,
}

/// DoH 本身不缓存，每条新连接都要多一次往返；按主机缓存成功结果，
/// 失败不缓存，免得把一次网络抖动固定成解析失败
pub(super) struct CachingDns {
    delegate: Arc<dyn DnsLookup>,
    ttl: Duration,
    max_entries: usize,
    clock: Box<dyn Fn() -> Duration + Send + Sync>,
    /// 最近用过的排在末尾
    entries: Mutex<Vec<CacheEntry>>,
}

static CLOCK_ORIGIN: LazyLock<Instant> = LazyLock::new(Instant::now);

impl CachingDns {
    pub(super) fn new(delegate: Arc<dyn DnsLookup>) -> Self {
        Self::with_limits(delegate, CACHE_TTL, CACHE_MAX_ENTRIES, || {
            CLOCK_ORIGIN.elapsed()
        })
    }

    fn with_limits(
        delegate: Arc<dyn DnsLookup>,
        ttl: Duration,
        max_entries: usize,
        clock: impl Fn() -> Duration + Send + Sync + 'static,
    ) -> Self {
        Self {
            delegate,
            ttl,
            max_entries,
            clock: Box::new(clock),
            entries: Mutex::new(Vec::new()),
        }
    }

    pub(super) async fn lookup(&self, host: &str) -> Result<Vec<IpAddr>, BoxError> {
        {
            let mut entries = self.entries.lock();
            if let Some(index) = entries.iter().position(|entry| entry.host == host) {
                let entry = entries.remove(index);
                if (self.clock)().saturating_sub(entry.resolved_at) < self.ttl {
                    let addresses = entry.addresses.clone();
                    entries.push(entry);
                    return Ok(addresses);
                }
            }
        }
        let addresses = self.delegate.lookup(host).await?;
        if !addresses.is_empty() {
            let mut entries = self.entries.lock();
            entries.retain(|entry| entry.host != host);
            entries.push(CacheEntry {
                host: host.to_owned(),
                addresses: addresses.clone(),
                resolved_at: (self.clock)(),
            });
            let overflow = entries.len().saturating_sub(self.max_entries);
            entries.drain(..overflow);
        }
        Ok(addresses)
    }
}

/// 交给 reqwest 的解析器：普通域名走 DoH 缓存，本地名称和这条路由要连的代理主机走系统 DNS
pub(super) struct NetworkResolver {
    cache: Arc<CachingDns>,
    proxy_host: Option<String>,
    /// 只有跟随系统代理的路由才有
    pub(super) system_proxy_hosts: Option<Arc<SystemProxyHosts>>,
}

impl NetworkResolver {
    pub(super) fn new(
        cache: CachingDns,
        proxy_host: Option<&str>,
        system_proxy_hosts: Option<Arc<SystemProxyHosts>>,
    ) -> Self {
        Self {
            cache: Arc::new(cache),
            proxy_host: proxy_host.map(str::to_ascii_lowercase),
            system_proxy_hosts,
        }
    }

    /// 给跟随系统代理的客户端套上解析器时调用：reqwest 在 build 时才读系统代理
    pub(super) fn record_system_proxy_hosts(&self) {
        if let Some(hosts) = &self.system_proxy_hosts {
            hosts.record();
        }
    }

    pub(super) fn uses_system_dns(&self, host: &str) -> bool {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        !host.contains('.')
            || LOCAL_SUFFIXES.iter().any(|suffix| host.ends_with(suffix))
            || self.proxy_host.as_deref() == Some(host.as_str())
            || self
                .system_proxy_hosts
                .as_ref()
                .is_some_and(|hosts| hosts.contains(&host))
    }
}

impl Resolve for NetworkResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().trim_end_matches('.').to_ascii_lowercase();
        if self.uses_system_dns(&host) {
            return Box::pin(async move {
                let addresses: Vec<SocketAddr> =
                    tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
                Ok(Box::new(addresses.into_iter()) as Addrs)
            });
        }
        let cache = self.cache.clone();
        Box::pin(async move {
            let addresses = cache.lookup(&host).await?;
            Ok(Box::new(addresses.into_iter().map(|ip| SocketAddr::new(ip, 0))) as Addrs)
        })
    }
}

/// 核对解析出来的每个地址，返回不能连的原因
pub type AddressScreen = fn(IpAddr) -> Result<(), BoxError>;

/// 连接以前先核对地址。代理自己的地址常常就在本机，不归它管
pub(super) struct ScreenedResolver {
    /// 没有开 DNS over HTTPS 时为空，走系统 DNS
    resolver: Option<Arc<NetworkResolver>>,
    proxy_host: Option<String>,
    system_proxy_hosts: Option<Arc<SystemProxyHosts>>,
    screen: AddressScreen,
}

impl ScreenedResolver {
    /// `follows_system` 说明这条路由跟随系统代理
    pub(super) fn new(
        resolver: Option<Arc<NetworkResolver>>,
        proxy_host: Option<&str>,
        follows_system: bool,
        screen: AddressScreen,
    ) -> Self {
        // reqwest 在 build 时才读系统代理，这里自己记一份
        let system_proxy_hosts: Option<Arc<SystemProxyHosts>> = follows_system.then(Arc::default);
        if let Some(hosts) = &system_proxy_hosts {
            hosts.record();
        }
        Self {
            resolver,
            proxy_host: proxy_host.map(str::to_ascii_lowercase),
            system_proxy_hosts,
            screen,
        }
    }

    fn is_proxy(&self, host: &str) -> bool {
        let recorded = self.system_proxy_hosts.as_ref();
        self.proxy_host.as_deref() == Some(host)
            || recorded.is_some_and(|hosts| hosts.contains(host))
    }
}

impl Resolve for ScreenedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().trim_end_matches('.').to_ascii_lowercase();
        let screen = (!self.is_proxy(&host)).then_some(self.screen);
        let resolving = self
            .resolver
            .as_ref()
            .map(|resolver| resolver.resolve(name));
        Box::pin(async move {
            let addresses: Vec<SocketAddr> = match resolving {
                Some(resolving) => resolving.await?.collect(),
                None => tokio::net::lookup_host((host.as_str(), 0)).await?.collect(),
            };
            if let Some(screen) = screen {
                for address in &addresses {
                    screen(address.ip())?;
                }
            }
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};
    use std::str::FromStr;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use parking_lot::Mutex;
    use reqwest::dns::{Name, Resolve};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use url::Url;

    use super::{
        decode_answers, encode_query, parse_doh_endpoint, CachingDns, DnsLookup, DohLookup,
        LookupFuture, NetworkResolver, SystemProxyHosts, DNS_PROVIDERS, TYPE_A, TYPE_AAAA,
    };

    const ADDRESS: IpAddr = IpAddr::V4(Ipv4Addr::new(10, 20, 30, 40));

    #[derive(Default)]
    pub(in crate::api::network) struct CountingDns {
        pub(in crate::api::network) queries: Mutex<Vec<String>>,
        failure: Mutex<Option<String>>,
    }

    impl DnsLookup for CountingDns {
        fn lookup(&self, host: &str) -> LookupFuture {
            self.queries.lock().push(host.to_owned());
            let result = match self.failure.lock().clone() {
                Some(failure) => Err(failure.into()),
                None => Ok(vec![ADDRESS]),
            };
            Box::pin(async move { result })
        }
    }

    fn refuse_all(_: IpAddr) -> Result<(), super::BoxError> {
        Err("refused".into())
    }

    #[tokio::test]
    async fn every_address_is_screened_before_a_connection_except_the_proxy_itself() {
        let dns = Arc::new(NetworkResolver::new(
            CachingDns::new(Arc::new(CountingDns::default())),
            None,
            None,
        ));
        let resolver =
            super::ScreenedResolver::new(Some(dns), Some("Proxy.Example"), false, refuse_all);
        let name = |host: &str| Name::from_str(host).unwrap();
        assert!(resolver.resolve(name("song.example")).await.is_err());
        let proxy: Vec<_> = resolver
            .resolve(name("proxy.example"))
            .await
            .unwrap()
            .collect();
        assert_eq!(proxy[0].ip(), ADDRESS);
    }

    fn manual_clock() -> (
        Arc<AtomicU64>,
        impl Fn() -> Duration + Send + Sync + 'static,
    ) {
        let now = Arc::new(AtomicU64::new(0));
        let clock = now.clone();
        (now, move || {
            Duration::from_nanos(clock.load(Ordering::SeqCst))
        })
    }

    #[test]
    fn only_https_resolvers_without_credentials_or_fragments_are_accepted() {
        for value in [
            "http://resolver.example",
            "https://user@resolver.example/dns-query",
            "https://user:secret@resolver.example/dns-query",
            "invalid",
            "https://resolver.example/dns-query#extra",
        ] {
            assert_eq!(parse_doh_endpoint(value), None, "{value}");
        }
        for provider in &DNS_PROVIDERS {
            assert_eq!(
                parse_doh_endpoint(provider.url).map(String::from),
                Some(provider.url.to_owned())
            );
        }
        assert_eq!(
            parse_doh_endpoint(" https://resolver.example/custom?ct ").map(String::from),
            Some("https://resolver.example/custom?ct".to_owned())
        );
    }

    #[tokio::test]
    async fn answers_are_reused_per_host_until_the_ttl_expires() {
        let upstream = Arc::new(CountingDns::default());
        let (now, clock) = manual_clock();
        let dns = CachingDns::with_limits(upstream.clone(), Duration::from_nanos(1_000), 64, clock);

        assert_eq!(dns.lookup("music.example").await.unwrap(), vec![ADDRESS]);
        now.store(999, Ordering::SeqCst);
        assert_eq!(dns.lookup("music.example").await.unwrap(), vec![ADDRESS]);
        assert_eq!(*upstream.queries.lock(), ["music.example"]);

        dns.lookup("cdn.example").await.unwrap();
        now.store(1_000, Ordering::SeqCst);
        dns.lookup("music.example").await.unwrap();
        assert_eq!(
            *upstream.queries.lock(),
            ["music.example", "cdn.example", "music.example"]
        );
    }

    #[tokio::test]
    async fn failed_lookups_are_not_cached() {
        let upstream = Arc::new(CountingDns::default());
        *upstream.failure.lock() = Some("offline".into());
        let dns = CachingDns::with_limits(upstream.clone(), Duration::from_secs(60), 64, || {
            Duration::ZERO
        });

        assert!(dns.lookup("music.example").await.is_err());
        *upstream.failure.lock() = None;
        assert_eq!(dns.lookup("music.example").await.unwrap(), vec![ADDRESS]);
        dns.lookup("music.example").await.unwrap();

        assert_eq!(*upstream.queries.lock(), ["music.example", "music.example"]);
    }

    #[tokio::test]
    async fn the_cache_keeps_only_the_most_recently_used_hosts() {
        let upstream = Arc::new(CountingDns::default());
        let dns = CachingDns::with_limits(upstream.clone(), Duration::from_secs(60), 2, || {
            Duration::ZERO
        });

        for host in [
            "a.example",
            "b.example",
            "a.example",
            "c.example",
            "a.example",
            "b.example",
        ] {
            dns.lookup(host).await.unwrap();
        }

        assert_eq!(
            *upstream.queries.lock(),
            ["a.example", "b.example", "c.example", "b.example"]
        );
    }

    #[test]
    fn queries_use_the_wire_format_with_a_zero_id_and_recursion() {
        assert_eq!(
            encode_query("a.bc", TYPE_AAAA).unwrap(),
            [0, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, b'a', 2, b'b', b'c', 0, 0, 28, 0, 1]
        );
        assert!(encode_query("a..example", TYPE_A).is_err());
        assert!(encode_query(&"a".repeat(64), TYPE_A).is_err());
    }

    #[test]
    fn answers_follow_compressed_names_and_skip_other_records() {
        let mut message = response_header(encode_query("music.example", TYPE_A).unwrap(), 2);
        // CNAME 指向压缩名，随后是 A 记录
        message.extend_from_slice(&[0xc0, 0x0c, 0, 5, 0, 1, 0, 0, 0, 60, 0, 2, 0xc0, 0x0c]);
        message.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 10, 20, 30, 40]);
        assert_eq!(decode_answers(&message, TYPE_A).unwrap(), vec![ADDRESS]);
        assert!(decode_answers(&message, TYPE_AAAA).unwrap().is_empty());

        let mut nxdomain = encode_query("missing.example", TYPE_A).unwrap();
        nxdomain[2] = 0x81;
        nxdomain[3] = 0x83;
        assert_eq!(decode_answers(&nxdomain, TYPE_A).unwrap_err(), "NXDOMAIN");
        assert!(decode_answers(&message[..message.len() - 1], TYPE_A).is_err());
    }

    fn response_header(question: Vec<u8>, answers: u8) -> Vec<u8> {
        let mut message = question;
        message[2] = 0x81;
        message[3] = 0x80;
        message[7] = answers;
        message
    }

    /// 对齐 Android 测试里的 answerFor：A 查询返回 10.20.30.40，其余只回问题
    pub(in crate::api::network) fn answer_for(question: &[u8], address: [u8; 4]) -> Vec<u8> {
        let record_type =
            u16::from_be_bytes([question[question.len() - 4], question[question.len() - 3]]);
        if record_type != TYPE_A {
            return response_header(question.to_vec(), 0);
        }
        let mut message = response_header(question.to_vec(), 1);
        message.extend_from_slice(&[0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        message.extend_from_slice(&address);
        message
    }

    /// 本地 DoH 服务：校验 POST 与 dns-message 头，记录收到的请求路径
    pub(in crate::api::network) async fn spawn_doh_server(
        address: [u8; 4],
    ) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let local = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let seen = seen.clone();
                tokio::spawn(async move {
                    let (head, body) = read_request(&mut socket).await;
                    let lower = head.to_ascii_lowercase();
                    assert!(head.starts_with("POST "), "{head}");
                    assert!(lower.contains("content-type: application/dns-message"));
                    assert!(lower.contains("accept: application/dns-message"));
                    seen.lock()
                        .push(head.split(' ').nth(1).unwrap_or_default().to_owned());
                    let answer = answer_for(&body, address);
                    let mut response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/dns-message\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        answer.len()
                    )
                    .into_bytes();
                    response.extend_from_slice(&answer);
                    socket.write_all(&response).await.unwrap();
                });
            }
        });
        (local, requests)
    }

    pub(in crate::api::network) async fn read_request(
        socket: &mut tokio::net::TcpStream,
    ) -> (String, Vec<u8>) {
        let mut buffer = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            let read = socket.read(&mut chunk).await.unwrap();
            assert!(read > 0, "connection closed before the request ended");
            buffer.extend_from_slice(&chunk[..read]);
            let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") else {
                continue;
            };
            let head = String::from_utf8_lossy(&buffer[..end]).into_owned();
            let length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if buffer.len() >= end + 4 + length {
                return (head, buffer[end + 4..end + 4 + length].to_vec());
            }
        }
    }

    #[tokio::test]
    async fn custom_resolver_receives_wire_format_queries_and_supplies_the_address() {
        let (server, requests) = spawn_doh_server([10, 20, 30, 40]).await;
        let lookup = DohLookup {
            endpoint: Url::parse(&format!("http://{server}/custom")).unwrap(),
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
        };

        assert_eq!(
            lookup.lookup("music.youtube.com").await.unwrap(),
            vec![ADDRESS]
        );
        assert_eq!(*requests.lock(), ["/custom", "/custom"]);
    }

    #[tokio::test]
    async fn local_names_and_proxy_hosts_use_system_dns() {
        let system_proxy = Arc::new(SystemProxyHosts::default());
        system_proxy.remember(&"http://proxy.corp.example:3128".parse().unwrap());
        let upstream = Arc::new(CountingDns::default());
        let resolver = NetworkResolver::new(
            CachingDns::new(upstream.clone()),
            Some("Proxy.Example"),
            Some(system_proxy),
        );
        for host in [
            "localhost",
            "nas",
            "printer.local",
            "router.LAN",
            "app.localhost",
            "media.home.arpa",
            "PROXY.EXAMPLE.",
            "proxy.corp.example",
        ] {
            assert!(resolver.uses_system_dns(host), "{host}");
        }
        assert!(!resolver.uses_system_dns("music.youtube.com"));

        let addresses: Vec<_> = resolver
            .resolve(Name::from_str("Music.Example.").unwrap())
            .await
            .unwrap()
            .collect();
        assert_eq!(addresses, vec![SocketAddr::new(ADDRESS, 0)]);
        assert_eq!(*upstream.queries.lock(), ["music.example"]);
    }
}
