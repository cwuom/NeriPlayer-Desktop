//! 到 GitHub 的线路：先直连，用户开了 GitHub 代理才会再经第三方代理。
//!
//! 代理是一个 https 前缀，完整的 GitHub 地址接在它后面。代理给的内容和直连的一样要过签名与
//! SHA-256，换线路不放宽任何校验；代理看得到用户的 IP 和下载了哪些文件，所以没开启时绝不连接它们

use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use reqwest::Url;

use crate::error::{UpdateError, UpdateResult};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubProxy {
    prefix: Url,
}

impl GitHubProxy {
    /// 只接受以斜杠结尾的 https 前缀，不带账号、查询和片段，也不能是 GitHub 自己。
    /// 用户随手填的写法由界面先整理好
    pub fn parse(value: &str) -> Option<Self> {
        let prefix = Url::parse(value).ok()?;
        let plain = prefix.username().is_empty()
            && prefix.password().is_none()
            && prefix.query().is_none()
            && prefix.fragment().is_none();
        let valid = prefix.scheme() == "https"
            && plain
            && prefix.path().ends_with('/')
            && prefix.host_str().is_some_and(|host| host.contains('.'))
            && !is_github(&prefix);
        valid.then_some(Self { prefix })
    }

    /// 测试里的代理是本机的 http 服务
    #[cfg(test)]
    pub(crate) fn for_test(prefix: &str) -> Self {
        Self {
            prefix: Url::parse(prefix).unwrap(),
        }
    }
}

fn is_github(url: &Url) -> bool {
    url.host_str()
        .is_some_and(|host| host == "github.com" || host.ends_with(".github.com"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Route {
    Direct,
    Proxy(GitHubProxy),
}

impl Route {
    pub fn is_proxy(&self) -> bool {
        matches!(self, Self::Proxy(_))
    }

    pub fn address(&self, url: &Url) -> UpdateResult<Url> {
        match self {
            Self::Direct => Ok(url.clone()),
            Self::Proxy(proxy) => Url::parse(&format!("{}{url}", proxy.prefix))
                .map_err(|error| UpdateError::Other(format!("proxy address: {error}"))),
        }
    }

    /// 写日志用
    fn label(&self) -> &str {
        match self {
            Self::Direct => "direct",
            Self::Proxy(proxy) => proxy.prefix.host_str().unwrap_or_default(),
        }
    }
}

/// 要依次尝试的一条线路
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Leg {
    pub route: Route,
    /// 刚走通过，迟迟没有回应时多等一会儿。只说明它连得上，下大文件快不快还得看
    pub proven: bool,
    /// 没有别的线路可换了，再慢也等它
    pub last: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// 清单每次都先问 GitHub：代理可能缓存着旧的
    Manifest,
    /// 文件从刚走通的线路开始，不必把不通的再等一遍
    Files,
}

/// 用户允许的代理和刚走通的线路。检查和下载共用一份，关掉代理时靠它停下正在用的请求
#[derive(Default)]
pub struct RouteAccess {
    state: Mutex<AccessState>,
}

#[derive(Default)]
struct AccessState {
    proxies: Vec<GitHubProxy>,
    working: Option<Route>,
    runs: Vec<Weak<Run>>,
}

struct Run {
    proxies: Vec<GitHubProxy>,
    cancel: Arc<AtomicBool>,
}

impl RouteAccess {
    /// 换成新的代理名单；空名单就是关闭。正在进行的检查或下载只要可能用到被去掉的代理，就马上停下
    pub fn allow(&self, proxies: Vec<GitHubProxy>) {
        let mut state = self.lock();
        for run in state.runs.iter().filter_map(Weak::upgrade) {
            if run.proxies.iter().any(|proxy| !proxies.contains(proxy)) {
                run.cancel.store(true, Ordering::Release);
            }
        }
        if let Some(Route::Proxy(proxy)) = &state.working {
            if !proxies.contains(proxy) {
                state.working = None;
            }
        }
        state.proxies = proxies;
    }

    /// 开始一次检查或下载。名单在这一刻定下，和 [`Self::allow`] 用同一把锁：
    /// 要么拿到的已经是新名单，要么登记在前、会被停下
    pub fn start(self: &Arc<Self>) -> RouteRun {
        let mut state = self.lock();
        let run = Arc::new(Run {
            proxies: state.proxies.clone(),
            cancel: Arc::default(),
        });
        state.runs.retain(|run| run.strong_count() > 0);
        state.runs.push(Arc::downgrade(&run));
        RouteRun {
            access: self.clone(),
            run,
        }
    }

    fn lock(&self) -> MutexGuard<'_, AccessState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 一次检查或下载
pub struct RouteRun {
    access: Arc<RouteAccess>,
    run: Arc<Run>,
}

impl RouteRun {
    /// 置位后这次检查或下载停下；用户取消下载和代理被关掉用的是同一个
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        self.run.cancel.clone()
    }

    pub(crate) fn ensure_wanted(&self) -> UpdateResult<()> {
        if self.run.cancel.load(Ordering::Acquire) {
            return Err(UpdateError::Cancelled);
        }
        Ok(())
    }

    pub(crate) fn legs(&self, url: &Url, purpose: Purpose) -> Vec<Leg> {
        let mut routes = vec![Route::Direct];
        if is_github(url) {
            routes.extend(self.run.proxies.iter().cloned().map(Route::Proxy));
        }
        let working = (self.access.lock().working.clone())
            .filter(|route| purpose == Purpose::Files || route.is_proxy());
        let is_working = |route: &Route| working.as_ref() == Some(route);
        let fixed = usize::from(purpose == Purpose::Manifest);
        routes[fixed..].sort_by_key(|route| !is_working(route));
        let last = routes.len() - 1;
        routes
            .into_iter()
            .enumerate()
            .map(|(index, route)| Leg {
                proven: is_working(&route),
                last: index == last,
                route,
            })
            .collect()
    }

    /// 这条线路取到了要的东西，记住它。和 [`RouteAccess::allow`] 用同一把锁：代理要是在收尾时
    /// 刚被关掉，结果就作废，也不会又被记成可用的
    pub(crate) fn worked(&self, leg: &Leg) -> UpdateResult<()> {
        let mut state = self.access.lock();
        self.ensure_wanted()?;
        state.working = Some(leg.route.clone());
        Ok(())
    }

    fn failed(&self, leg: &Leg) {
        let mut state = self.access.lock();
        if state.working.as_ref() == Some(&leg.route) {
            state.working = None;
        }
    }
}

/// 各条线路失败的原因；全都不通时从中挑出最能说明该怎么办的一个
pub(crate) struct Attempts<'a> {
    run: &'a RouteRun,
    failures: Vec<(Route, UpdateError)>,
}

impl<'a> Attempts<'a> {
    pub fn new(run: &'a RouteRun) -> Self {
        Self {
            run,
            failures: Vec::new(),
        }
    }

    /// 记下这条线路的失败，接着试下一条；换线路也没有用的错误直接返回
    pub fn record(&mut self, leg: &Leg, error: UpdateError) -> UpdateResult<()> {
        self.run.ensure_wanted()?;
        if !(error.is_unreachable() || error.is_answer()) {
            return Err(error);
        }
        log::warn!(target: "update", "route {} failed: {error}", leg.route.label());
        self.run.failed(leg);
        self.failures.push((leg.route.clone(), error));
        Ok(())
    }

    pub fn tried(&self, leg: &Leg) -> bool {
        self.failures.iter().any(|(route, _)| *route == leg.route)
    }

    /// 先看 GitHub 自己的答复，再看代理的；都没有答复才是线路不通
    pub fn conclude(self, connected: impl FnOnce() -> bool) -> UpdateError {
        let (proxied, direct): (Vec<_>, Vec<_>) = self
            .failures
            .into_iter()
            .partition(|(route, _)| route.is_proxy());
        let used_proxy = !proxied.is_empty();
        let mut unreachable = Vec::new();
        let mut answers = Vec::new();
        for (route, error) in direct.into_iter().chain(proxied) {
            // 代理自己回的 404 之类只说明它转不了，不代表 GitHub 上没有
            let relays_nothing = route.is_proxy() && matches!(error, UpdateError::Unavailable(_));
            if error.is_answer() && !relays_nothing {
                answers.push((route.is_proxy(), error));
            } else {
                unreachable.push(error);
            }
        }
        // GitHub 的在前；代理之间，“请求太多”比“内容不对”更能说明该怎么办
        answers.sort_by_key(|(proxied, error)| {
            (*proxied, !matches!(error, UpdateError::RateLimited(_)))
        });
        if let Some((_, error)) = answers.into_iter().next() {
            return error;
        }
        if !connected() {
            return UpdateError::Offline;
        }
        // 时钟不对时每条线路都会失败，但先失败的可能是别的原因
        if let Some(index) =
            (unreachable.iter()).position(|error| matches!(error, UpdateError::Clock(_)))
        {
            return unreachable.swap_remove(index);
        }
        let reason = match unreachable.into_iter().next() {
            Some(UpdateError::Network(reason)) => reason,
            other => other.map_or_else(String::new, |error| error.to_string()),
        };
        if used_proxy {
            UpdateError::ProxyUnreachable(reason)
        } else {
            UpdateError::Network(reason)
        }
    }
}

/// 电脑有没有连着网：系统找不找得到通往公网的路由。UDP 的 connect 只查路由表，不发任何数据
pub(crate) fn has_internet_route() -> bool {
    [
        ("0.0.0.0:0", "1.1.1.1:443"),
        ("[::]:0", "[2606:4700:4700::1111]:443"),
    ]
    .iter()
    .any(|(local, remote)| {
        UdpSocket::bind(local)
            .and_then(|socket| socket.connect(remote))
            .is_ok()
    })
}

#[cfg(test)]
mod tests;
