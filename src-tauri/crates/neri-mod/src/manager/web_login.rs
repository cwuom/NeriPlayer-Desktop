//! 模组音源的登录网页（对齐 Android ModWebLoginPage）
//!
//! 页面上可以走到别的网站，例如用第三方账号登录，但那些网站的 Cookie 不会交给模组，
//! 交出去的只有它声明过要访问的主机的

use std::collections::BTreeMap;

use url::Url;

use super::Mods;
use crate::manifest::{NetworkRule, Permission, ANY_HOST};
use crate::net::is_local_host;
use crate::store::InstalledMod;

#[derive(Debug, Clone)]
pub struct WebLogin {
    pub title: String,
    pub url: Url,
    /// 出现这些 Cookie 就算登录好了；空着时由用户自己点完成
    done: Vec<String>,
    hosts: Vec<String>,
    local_allowed: bool,
}

impl WebLogin {
    /// 登录页不在模组声明的主机里时为空，这样的模组登录以后也用不了
    fn of(installed: &InstalledMod) -> Option<Self> {
        let source = installed.contributions.source.as_ref()?;
        let web = source.login.as_ref()?.web.as_ref()?;
        let page = Self {
            title: source.name.clone(),
            url: Url::parse(&web.url).ok()?,
            done: web.done.clone(),
            hosts: installed
                .allowed_hosts()
                .into_iter()
                .map(ToOwned::to_owned)
                .collect(),
            local_allowed: installed.is_granted(Permission::LocalNetwork),
        };
        let declared = page.rules().any(|rule| matches(&rule, &page.url));
        (declared && page.may_open(&page.url)).then_some(page)
    }

    fn rules(&self) -> impl Iterator<Item = NetworkRule> + '_ {
        self.hosts
            .iter()
            .filter_map(|host| NetworkRule::parse(host))
    }

    pub fn by_hand(&self) -> bool {
        self.done.is_empty()
    }

    /// 只打开走 https 的网页。明文的登录页在路上能被改掉，密码就到了别人手里
    pub fn may_open(&self, url: &Url) -> bool {
        if url.as_str() == "about:blank" {
            return true;
        }
        let local = url.host().is_some_and(|host| is_local_host(&host));
        url.scheme() == "https" && (self.local_allowed || !local)
    }

    /// 能访问任意网址的模组也只拿得到登录页自己那个主机的 Cookie
    fn belongs(&self, url: &Url) -> bool {
        let same = url.host_str() == self.url.host_str();
        let mut rules = self.hosts.iter().filter(|host| *host != ANY_HOST);
        same || rules.any(|host| NetworkRule::parse(host).is_some_and(|rule| matches(&rule, url)))
    }

    /// 去这些地址各取一次 Cookie，登录页自己的排在最前面，同名时以先出现的为准。
    /// 限定在某个路径下的 Cookie 只有拿那个路径去问才给，所以去过的网页还要按原来的路径再问一遍
    pub fn cookie_addresses(&self, visited: &[Url]) -> Vec<Url> {
        let declared = self.hosts.iter().filter(|host| *host != ANY_HOST);
        let declared: Vec<Url> = declared
            .filter_map(|host| {
                let host = host.replacen("*.", "www.", 1);
                Url::parse(&format!("https://{host}/")).ok()
            })
            .collect();
        let pages: Vec<&Url> = std::iter::once(&self.url)
            .chain(visited)
            .filter(|url| self.belongs(url))
            .collect();
        let sites = pages.iter().copied().chain(&declared);
        let mut addresses: Vec<Url> = Vec::new();
        let roots = sites.map(|url| at(url, "/"));
        for address in roots.chain(pages.iter().map(|url| at(url, url.path()))) {
            if !addresses.contains(&address) {
                addresses.push(address);
            }
        }
        addresses
    }

    pub fn is_done(&self, cookies: &BTreeMap<String, String>) -> bool {
        let filled = |name: &String| cookies.get(name).is_some_and(|value| !value.is_empty());
        !self.by_hand() && self.done.iter().all(filled)
    }
}

fn matches(rule: &NetworkRule, url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']);
    rule.matches(host, url.port_or_known_default().unwrap_or_default())
}

fn at(url: &Url, path: &str) -> Url {
    let mut url = url.clone();
    url.set_path(path);
    url.set_query(None);
    url.set_fragment(None);
    url
}

impl Mods {
    pub fn web_login(&self, mod_id: &str) -> Option<WebLogin> {
        WebLogin::of(&self.registry.find(mod_id)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{ModLoginSpec, ModSourceSpec, ModWebLogin};

    fn page(hosts: &[&str], url: &str) -> Option<WebLogin> {
        let mut installed = InstalledMod::default();
        installed.manifest.permissions = vec!["network".into()];
        installed.manifest.network_hosts = hosts.iter().map(|host| (*host).into()).collect();
        installed.grants.insert("network".into());
        installed.contributions.source = Some(ModSourceSpec {
            name: "Test".into(),
            login: Some(ModLoginSpec {
                web: Some(ModWebLogin {
                    url: url.into(),
                    done: vec!["token".into()],
                }),
                ..Default::default()
            }),
            ..Default::default()
        });
        WebLogin::of(&installed)
    }

    fn url(raw: &str) -> Url {
        Url::parse(raw).unwrap()
    }

    #[test]
    fn only_declared_https_pages_can_be_the_sign_in_page() {
        assert!(page(&["a.example"], "https://a.example/login").is_some());
        assert!(page(&["a.example"], "http://a.example/login").is_none());
        assert!(page(&["a.example"], "https://b.example/login").is_none());
        assert!(page(&["*"], "https://192.168.1.2/login").is_none());
    }

    #[test]
    fn cookies_of_other_sites_are_left_alone() {
        let page = page(&["a.example", "*.b.example"], "https://a.example/login").unwrap();
        let visited = [
            url("https://a.example/me/home?x=1"),
            url("https://accounts.other.example/oauth"),
            url("https://m.b.example/"),
        ];
        let addresses = page.cookie_addresses(&visited);
        let addresses: Vec<&str> = addresses.iter().map(Url::as_str).collect();
        assert_eq!(
            addresses,
            [
                "https://a.example/",
                "https://m.b.example/",
                "https://www.b.example/",
                "https://a.example/login",
                "https://a.example/me/home",
            ]
        );
        assert!(page.may_open(&visited[1]) && !page.may_open(&url("http://a.example/")));
        let known = |value: &str| BTreeMap::from([("token".to_owned(), value.to_owned())]);
        assert!(page.is_done(&known("1")) && !page.is_done(&known("")));
    }

    #[test]
    fn a_mod_that_may_go_anywhere_still_only_gets_the_page_it_opened() {
        let page = page(&["*"], "https://a.example/login").unwrap();
        let addresses = page.cookie_addresses(&[url("https://bank.example/")]);
        assert_eq!(addresses.len(), 2);
    }
}
