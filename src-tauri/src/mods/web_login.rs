//! 打开模组音源的登录网页。每次都是干净的浏览环境，登录好了只把模组声明过的网站的 Cookie 交出去

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use neri_mod::{CallError, WebLogin};
use parking_lot::Mutex;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use url::Url;

use crate::webview_args::MainBrowserArgs;

const CHECK_EVERY: Duration = Duration::from_millis(800);
/// 网页自己就能不停地换地址，不能跟着一直记
const MAX_VISITED: usize = 50;
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

static OPENED: AtomicU64 = AtomicU64::new(0);
/// 用户点了“我登录好了”
static CONFIRMED: AtomicBool = AtomicBool::new(false);

pub struct WebAnswer {
    pub cookies: BTreeMap<String, String>,
    pub url: String,
    pub user_agent: &'static str,
}

/// 没有写要等哪些 Cookie 的登录页，由用户自己说登录好了
pub fn confirm() {
    CONFIRMED.store(true, Ordering::Release);
}

fn window_error(error: impl std::fmt::Display) -> CallError {
    CallError::new(format!("the sign-in window could not be opened: {error}"))
}

/// 一直等到登录好了，用户关掉窗口时为空
pub async fn open(app: &AppHandle, page: WebLogin) -> Result<Option<WebAnswer>, CallError> {
    let attempt = OPENED.fetch_add(1, Ordering::AcqRel) + 1;
    CONFIRMED.store(false, Ordering::Release);
    let visited = Arc::new(Mutex::new(Vec::<Url>::new()));
    let (seen, allowed) = (visited.clone(), page.clone());
    let window = WebviewWindowBuilder::new(
        app,
        format!("mod-login-{attempt}"),
        WebviewUrl::External(page.url.clone()),
    )
    .title(title(&page.title, &page.url))
    .inner_size(460.0, 680.0)
    .center()
    .incognito(true)
    .user_agent(USER_AGENT)
    .main_browser_args(app)
    .on_navigation(move |url| {
        let open = allowed.may_open(url);
        if open {
            let mut seen = seen.lock();
            if !seen.contains(url) {
                seen.push(url.clone());
            }
            if seen.len() > MAX_VISITED {
                seen.remove(0);
            }
        }
        open
    })
    .build()
    .map_err(window_error)?;
    let label = window.label().to_owned();
    drop(window);
    let mut shown = None;
    let answer = loop {
        tokio::time::sleep(CHECK_EVERY).await;
        // 又开了一个登录窗口，这一个不等了
        let current = OPENED.load(Ordering::Acquire) == attempt;
        let Some(window) = app.get_webview_window(&label).filter(|_| current) else {
            break None;
        };
        let url = window.url().ok();
        if url != shown {
            // 标题上一直写着正在看哪个网站，账号密码只有那个网站看得到
            let _ = window.set_title(&title(&page.title, url.as_ref().unwrap_or(&page.url)));
            shown.clone_from(&url);
        }
        let cookies = cookies(&window, &page, &visited.lock().clone());
        let confirmed = CONFIRMED.swap(false, Ordering::AcqRel) && !cookies.is_empty();
        if page.is_done(&cookies) || confirmed {
            break Some(WebAnswer {
                cookies,
                url: url.map(String::from).unwrap_or_default(),
                user_agent: USER_AGENT,
            });
        }
    };
    if let Some(window) = app.get_webview_window(&label) {
        let _ = window.destroy();
    }
    Ok(answer)
}

fn title(name: &str, url: &Url) -> String {
    format!("{name} - {}", url.host_str().unwrap_or_default())
}

fn cookies(window: &WebviewWindow, page: &WebLogin, visited: &[Url]) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for address in page.cookie_addresses(visited) {
        for cookie in window.cookies_for_url(address).unwrap_or_default() {
            found
                .entry(cookie.name().to_owned())
                .or_insert_with(|| cookie.value().to_owned());
        }
    }
    found
}
