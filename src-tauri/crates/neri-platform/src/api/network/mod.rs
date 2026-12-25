//! 网络路由：自定义代理与 DNS over HTTPS，对齐 Android 的 DynamicProxySelector / NetworkDns。
//!
//! 宿主安装当前路由后，各处构造 reqwest 客户端都经 [`configure`] 套用：首选路由在设了自定义代理时
//! 走该代理，否则按「绕过系统代理」直连或跟随系统；相反路由供 FallbackHttp 兜底，自定义代理时取直连。
//! DoH 只决定本机解析，走代理时目标域名由代理解析；DoH 查询与用它的客户端走同一条路由

mod dns;
mod proxy;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};

use parking_lot::{Mutex, RwLock};
use reqwest::ClientBuilder;
use url::Url;

pub use dns::{parse_doh_endpoint, AddressScreen, BoxError, DnsProvider, DNS_PROVIDERS};
pub use proxy::{ProxyEndpoint, ProxyKind};

use dns::{CachingDns, DnsLookup, DohLookup, NetworkResolver, ScreenedResolver};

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

    /// 每次安装都换一份空缓存和空的系统代理主机记录，旧解析器或旧代理下得到的结论不会带到新配置；
    /// 代理主机只在走那个代理的路由上绕开 DoH，直连路由一律走 DoH
    fn with_lookup(
        route: &NetworkRoute,
        lookup: impl Fn(bool) -> Option<Arc<dyn DnsLookup>>,
    ) -> Self {
        let proxy_host = route.proxy.as_ref().map(ProxyEndpoint::host);
        // 自定义代理被 reqwest 拒收时 apply_proxy 留用系统代理
        let system_proxy_hosts = route
            .proxy
            .as_ref()
            .is_none_or(|proxy| proxy.reqwest_proxy().is_err())
            .then(Arc::default);
        let resolver = |direct: bool| {
            let (proxy_host, system_proxy_hosts) = if direct {
                (None, None)
            } else {
                (proxy_host, system_proxy_hosts.clone())
            };
            lookup(direct).map(|lookup| {
                Arc::new(NetworkResolver::new(
                    CachingDns::new(lookup),
                    proxy_host,
                    system_proxy_hosts,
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
        let Some(resolver) = &self.resolvers[usize::from(direct)] else {
            return builder;
        };
        resolver.record_system_proxy_hosts();
        builder.dns_resolver(resolver.clone())
    }

    fn configure_screened(
        &self,
        builder: ClientBuilder,
        direct: bool,
        screen: AddressScreen,
    ) -> ClientBuilder {
        let proxy = self.proxy.as_ref().filter(|_| !direct);
        let host = proxy.map(ProxyEndpoint::host);
        let follows_system = !direct && proxy.is_none_or(|proxy| proxy.reqwest_proxy().is_err());
        let resolver = self.resolvers[usize::from(direct)].clone();
        let resolver = ScreenedResolver::new(resolver, host, follows_system, screen);
        apply_proxy(builder, self.proxy.as_ref(), direct).dns_resolver(Arc::new(resolver))
    }
}

static INSTALLED: LazyLock<RwLock<Arc<Installed>>> = LazyLock::new(RwLock::default);
static GENERATION: AtomicU64 = AtomicU64::new(0);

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

/// 同 [`configure`]，连接以前由 `screen` 核对解析出来的每个地址。走代理时目标域名由代理解析，核对不到
pub fn configure_screened(
    builder: ClientBuilder,
    direct: bool,
    screen: AddressScreen,
) -> ClientBuilder {
    let installed = INSTALLED.read().clone();
    installed.configure_screened(builder, direct, screen)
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
