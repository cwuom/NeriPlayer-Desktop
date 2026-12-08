//! 网络路由：自定义代理与 DNS over HTTPS，对齐 Android 的 DynamicProxySelector / NetworkDns。
//!
//! 宿主安装当前路由后，各处构造 reqwest 客户端都经 [`configure`] 套用：首选路由在设了自定义代理时
//! 走该代理，否则按「绕过系统代理」直连或跟随系统；相反路由供 FallbackHttp 兜底，自定义代理时取直连。
//! DoH 只决定本机解析，走代理时目标域名由代理解析；DoH 查询与用它的客户端走同一条路由

mod dns;
mod proxy;

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};

use parking_lot::{Mutex, RwLock};
use reqwest::ClientBuilder;
use url::Url;

pub use dns::{parse_doh_endpoint, DnsProvider, DNS_PROVIDERS};
pub use proxy::{ProxyEndpoint, ProxyKind};

use dns::{CachingDns, DnsLookup, DohLookup, NetworkResolver};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkRoute {
    pub bypass_proxy: bool,
    pub proxy: Option<ProxyEndpoint>,
    pub doh: Option<Url>,
}

impl Default for NetworkRoute {
    fn default() -> Self {
        Self {
            bypass_proxy: true,
            proxy: None,
            doh: None,
        }
    }
}

impl NetworkRoute {
    /// 首选路由是否直连：自定义代理优先于「绕过系统代理」
    pub fn prefers_direct(&self) -> bool {
        self.proxy.is_none() && self.bypass_proxy
    }
}

#[derive(Default)]
struct Installed {
    proxy: Option<ProxyEndpoint>,
    /// 按 `direct` 下标分开：首选代理不通时，直连兜底的 DoH 查询不能也卡在那个代理上
    resolvers: [Option<Arc<NetworkResolver>>; 2],
}

impl Installed {
    fn new(route: &NetworkRoute) -> Self {
        Self::with_lookup(route, |direct| {
            let endpoint = route.doh.as_ref()?;
            // 与用这个解析器的客户端同一路由，对齐 Android 的 DoH transport 与平台请求同经 DynamicProxySelector
            let builder = apply_proxy(reqwest::Client::builder(), route.proxy.as_ref(), direct);
            match dns::doh_transport(endpoint, builder) {
                Ok(http) => Some(Arc::new(DohLookup {
                    endpoint: endpoint.clone(),
                    http,
                }) as Arc<dyn DnsLookup>),
                Err(error) => {
                    log::warn!(target: "network", "DNS over HTTPS client unavailable: {}", error.without_url());
                    None
                }
            }
        })
    }

    /// 每次安装都换一份空缓存，旧解析器或旧代理下得到的地址不会带到新配置
    fn with_lookup(
        route: &NetworkRoute,
        lookup: impl Fn(bool) -> Option<Arc<dyn DnsLookup>>,
    ) -> Self {
        let proxy_host = route.proxy.as_ref().map(ProxyEndpoint::host);
        let resolver = |direct| {
            lookup(direct).map(|lookup| {
                Arc::new(NetworkResolver::new(
                    CachingDns::new(lookup),
                    proxy_host,
                    is_system_proxy_host,
                ))
            })
        };
        Self {
            proxy: route.proxy.clone(),
            resolvers: [resolver(false), resolver(true)],
        }
    }

    fn configure(&self, builder: ClientBuilder, direct: bool) -> ClientBuilder {
        let builder = apply_proxy(builder, self.proxy.as_ref(), direct);
        match &self.resolvers[usize::from(direct)] {
            Some(resolver) => builder.dns_resolver(resolver.clone()),
            None => builder,
        }
    }
}

static INSTALLED: LazyLock<RwLock<Arc<Installed>>> = LazyLock::new(RwLock::default);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static SYSTEM_PROXY_HOSTS: LazyLock<RwLock<HashSet<String>>> = LazyLock::new(RwLock::default);

/// 安装新的路由；之后构造的客户端生效，[`RouteScoped`] 缓存的客户端在下次取用时重建
pub fn install(route: &NetworkRoute) {
    let installed = Arc::new(Installed::new(route));
    *INSTALLED.write() = installed;
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

/// 按当前路由给客户端套上代理与解析器；`direct` 为 true 时直连，否则走代理（自定义或系统）
pub fn configure(builder: ClientBuilder, direct: bool) -> ClientBuilder {
    let installed = INSTALLED.read().clone();
    installed.configure(builder, direct)
}

pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

fn apply_proxy(
    builder: ClientBuilder,
    proxy: Option<&ProxyEndpoint>,
    direct: bool,
) -> ClientBuilder {
    if direct {
        return builder.no_proxy();
    }
    let Some(proxy) = proxy else {
        record_system_proxy_hosts();
        return builder;
    };
    match proxy.reqwest_proxy() {
        Ok(proxy) => builder.proxy(proxy),
        Err(error) => {
            log::warn!(target: "network", "custom proxy rejected by reqwest, keeping the system proxy: {error}");
            builder
        }
    }
}

/// 向系统代理设置问代理主机用的目标：保留域名之外再加文档保留地址（RFC 5737 / RFC 3849），
/// 排除列表按域名排除了 `.invalid` 时仍能问出来；全部排除只能是 `*`，那时本来就不走代理
const SYSTEM_PROXY_PROBES: [&str; 6] = [
    "http://neriplayer.invalid/",
    "https://neriplayer.invalid/",
    "http://192.0.2.1/",
    "https://192.0.2.1/",
    "http://[2001:db8::1]/",
    "https://[2001:db8::1]/",
];

/// 记下 reqwest 跟随系统时会用的代理主机：解析它们要走系统 DNS，对齐 Android 的 systemProxyHosts
fn record_system_proxy_hosts() {
    remember_intercepted_proxy_hosts(&hyper_util::client::proxy::matcher::Matcher::from_system());
}

fn remember_intercepted_proxy_hosts(matcher: &hyper_util::client::proxy::matcher::Matcher) {
    for probe in SYSTEM_PROXY_PROBES {
        let Ok(uri) = probe.parse::<http::Uri>() else {
            continue;
        };
        if let Some(intercept) = matcher.intercept(&uri) {
            remember_proxy_host(intercept.uri());
        }
    }
}

fn remember_proxy_host(uri: &http::Uri) {
    if let Some(host) = uri.host() {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        if !SYSTEM_PROXY_HOSTS.read().contains(&host) {
            SYSTEM_PROXY_HOSTS.write().insert(host);
        }
    }
}

fn is_system_proxy_host(host: &str) -> bool {
    SYSTEM_PROXY_HOSTS.read().contains(host)
}

/// 跟随路由代次缓存的值：代理或 DoH 变化后，下一次取用时重建
pub struct RouteScoped<T> {
    slot: Mutex<Option<(u64, T)>>,
}

impl<T> Default for RouteScoped<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> RouteScoped<T> {
    pub const fn new() -> Self {
        Self {
            slot: parking_lot::const_mutex(None),
        }
    }
}

impl<T: Clone> RouteScoped<T> {
    pub fn get_or_try_init<E>(&self, build: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        let current = generation();
        let mut slot = self.slot.lock();
        if let Some((built, value)) = slot.as_ref() {
            if *built == current {
                return Ok(value.clone());
            }
        }
        let value = build()?;
        *slot = Some((current, value.clone()));
        Ok(value)
    }
}

#[cfg(test)]
mod tests;
