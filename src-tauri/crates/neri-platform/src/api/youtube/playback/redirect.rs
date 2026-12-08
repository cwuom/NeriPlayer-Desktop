//! googlevideo 分块请求复用跳转目标（对齐 Android RedirectTargetReuseInterceptor）
//!
//! 请求出口和签发直链时的 IP 对不上时，googlevideo 会先 302 到另一个节点。播放和下载都按 Range 分块，
//! 每块都要重走一次跳转，走代理时每块多付一到两秒。目标失败时作废记录、按原地址重发，最坏只多一次请求

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use reqwest::{RequestBuilder, Response, StatusCode};
use url::Url;

const MAX_ENTRIES: usize = 64;
// 签名直链通常数小时才过期，节点分配变化更快，十分钟后重新学一次
const MAX_AGE: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedirectRoute {
    Reuse,
    /// 按原地址发，也不改动记录：慢分片的对冲请求要靠调度节点重新分配，直发记住的目标只会再撞上同一个慢节点
    Fresh,
}

struct Target {
    original: String,
    url: Url,
    learned_at: Instant,
}

pub struct RedirectTargets {
    // 末尾是最近用过的
    targets: Mutex<Vec<Target>>,
    reusable: fn(&Url) -> bool,
    max_entries: usize,
    max_age: Duration,
}

static SHARED: LazyLock<RedirectTargets> =
    LazyLock::new(|| RedirectTargets::new(is_googlevideo_direct_media, MAX_ENTRIES, MAX_AGE));

/// 播放和下载拉的是同一批直链，共用一份记录
pub fn shared() -> &'static RedirectTargets {
    &SHARED
}

/// 只认 googlevideo 的媒体直链，清单和 HLS 分段不算（对齐 Android isGoogleVideoDirectMediaUrl）
pub fn is_googlevideo_direct_media(url: &Url) -> bool {
    let Some(host) = url.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    if host != "googlevideo.com" && !host.ends_with(".googlevideo.com") {
        return false;
    }
    let path = url.path().to_ascii_lowercase();
    if host.starts_with("manifest.")
        || path.contains("/api/manifest/")
        || path.contains("/playlist/index.m3u8")
        || path.contains("/file/seg.ts")
    {
        return false;
    }
    let raw = url.as_str().to_ascii_lowercase();
    raw.contains("source=youtube") || raw.contains("/videoplayback")
}

impl RedirectTargets {
    pub fn new(reusable: fn(&Url) -> bool, max_entries: usize, max_age: Duration) -> Self {
        Self {
            targets: Mutex::new(Vec::new()),
            reusable,
            max_entries,
            max_age,
        }
    }

    /// 发一个 Range 请求，`build` 按给定地址构造同一个请求。整文件请求只跳一次，不要经过这里
    pub async fn send<F>(
        &self,
        original: &str,
        route: RedirectRoute,
        build: F,
    ) -> reqwest::Result<Response>
    where
        F: Fn(&str) -> RequestBuilder,
    {
        let tracked = route == RedirectRoute::Reuse
            && Url::parse(original).is_ok_and(|url| (self.reusable)(&url));
        if tracked {
            if let Some(target) = self.lookup(original, Instant::now()) {
                match build(target.as_str()).send().await {
                    Ok(response)
                        if response.status().is_success()
                            || response.status() == StatusCode::RANGE_NOT_SATISFIABLE =>
                    {
                        return Ok(response)
                    }
                    Ok(response) => self.forget(
                        original,
                        &target,
                        &format!("HTTP {}", response.status().as_u16()),
                    ),
                    Err(error) => self.forget(original, &target, error_kind(&error)),
                }
            }
        }
        let response = build(original).send().await?;
        if tracked {
            self.remember(original, &response);
        }
        Ok(response)
    }

    fn lookup(&self, original: &str, now: Instant) -> Option<Url> {
        let mut targets = self.targets.lock();
        let index = targets
            .iter()
            .position(|target| target.original == original)?;
        let target = targets.remove(index);
        if now.saturating_duration_since(target.learned_at) >= self.max_age {
            return None;
        }
        let url = target.url.clone();
        targets.push(target);
        Some(url)
    }

    fn remember(&self, original: &str, response: &Response) {
        let target = response.url();
        // 直发目标会带上原请求的全部头，目标只能是同类地址
        if !response.status().is_success()
            || !(self.reusable)(target)
            || Url::parse(original).is_ok_and(|url| url == *target)
        {
            return;
        }
        // 只记主机名：完整直链带签名和出口 IP
        if self.store(original, target.clone(), Instant::now()) {
            log::debug!(
                target: "youtube-redirect",
                "redirect target learned: {} -> {}",
                host_of(original),
                target.host_str().unwrap_or_default(),
            );
        }
    }

    /// 返回记录是否有变化
    fn store(&self, original: &str, url: Url, now: Instant) -> bool {
        let mut targets = self.targets.lock();
        let previous = targets
            .iter()
            .position(|entry| entry.original == original)
            .map(|index| targets.remove(index));
        let changed = previous.is_none_or(|entry| entry.url != url);
        targets.push(Target {
            original: original.to_owned(),
            url,
            learned_at: now,
        });
        if targets.len() > self.max_entries {
            targets.remove(0);
        }
        changed
    }

    fn forget(&self, original: &str, target: &Url, reason: &str) {
        self.targets
            .lock()
            .retain(|entry| entry.original != original);
        log::debug!(
            target: "youtube-redirect",
            "redirect target dropped: {}, reason={}",
            target.host_str().unwrap_or_default(),
            reason,
        );
    }
}

fn host_of(raw: &str) -> String {
    Url::parse(raw)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default()
}

fn error_kind(error: &reqwest::Error) -> &'static str {
    if error.is_timeout() {
        "timeout"
    } else if error.is_connect() {
        "connect"
    } else {
        "request"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// 回环上的假服务：每个连接读完请求头就按 `respond` 回一个响应并关闭
    fn serve(
        respond: impl Fn(usize) -> String + Send + 'static,
    ) -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let ranges = Arc::new(Mutex::new(Vec::new()));
        let (served, seen) = (Arc::clone(&count), Arc::clone(&ranges));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut request = Vec::new();
                let mut chunk = [0u8; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => request.extend_from_slice(&chunk[..read]),
                    }
                }
                let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
                if let Some(range) = text
                    .lines()
                    .find_map(|line| line.strip_prefix("range: bytes="))
                {
                    seen.lock().push(range.trim().to_owned());
                }
                let index = served.fetch_add(1, Ordering::SeqCst);
                let _ = stream.write_all(respond(index).as_bytes());
            }
        });
        (base, count, ranges)
    }

    fn partial() -> String {
        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-3/12\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndata".into()
    }

    fn status(code: u16) -> String {
        format!("HTTP/1.1 {code} Status\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    }

    fn redirect_to(location: String) -> impl Fn(usize) -> String {
        move |_| {
            format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        }
    }

    fn media_path(url: &Url) -> bool {
        url.path() == "/videoplayback"
    }

    async fn fetch(targets: &RedirectTargets, url: &str, range: &str, route: RedirectRoute) -> u16 {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        targets
            .send(url, route, |url| {
                client
                    .get(url)
                    .header(reqwest::header::RANGE, format!("bytes={range}"))
            })
            .await
            .unwrap()
            .status()
            .as_u16()
    }

    #[tokio::test]
    async fn later_ranges_go_straight_to_the_learned_redirect_target() {
        let (target, target_count, target_ranges) = serve(|_| partial());
        let (origin, origin_count, _) = serve(redirect_to(format!(
            "{target}/videoplayback?id=track&cms_redirect=yes"
        )));
        let targets = RedirectTargets::new(media_path, MAX_ENTRIES, MAX_AGE);
        let url = format!("{origin}/videoplayback?id=track&lmt=1");
        for range in ["0-3", "4-7", "8-11"] {
            assert_eq!(
                fetch(&targets, &url, range, RedirectRoute::Reuse).await,
                206
            );
        }
        assert_eq!(origin_count.load(Ordering::SeqCst), 1);
        assert_eq!(target_count.load(Ordering::SeqCst), 3);
        assert_eq!(*target_ranges.lock(), ["0-3", "4-7", "8-11"]);
    }

    #[tokio::test]
    async fn failed_target_is_forgotten_and_the_original_address_is_asked_again() {
        let (target, target_count, _) =
            serve(|index| if index == 1 { status(403) } else { partial() });
        let (origin, origin_count, _) = serve(redirect_to(format!(
            "{target}/videoplayback?id=track&cms_redirect=yes"
        )));
        let targets = RedirectTargets::new(media_path, MAX_ENTRIES, MAX_AGE);
        let url = format!("{origin}/videoplayback?id=track&lmt=1");
        for _ in 0..3 {
            assert_eq!(
                fetch(&targets, &url, "0-3", RedirectRoute::Reuse).await,
                206
            );
        }
        // 第二次先打目标拿到 403，回原地址重新跳转；第三次又直接走目标
        assert_eq!(origin_count.load(Ordering::SeqCst), 2);
        assert_eq!(target_count.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn stale_targets_and_unrelated_addresses_always_use_the_original_address() {
        let (target, _, _) = serve(|_| partial());
        let (origin, origin_count, _) = serve(redirect_to(format!(
            "{target}/videoplayback?id=track&cms_redirect=yes"
        )));
        let stale = RedirectTargets::new(media_path, MAX_ENTRIES, Duration::ZERO);
        let url = format!("{origin}/videoplayback?id=track&lmt=1");
        for _ in 0..2 {
            fetch(&stale, &url, "0-3", RedirectRoute::Reuse).await;
        }
        assert_eq!(origin_count.load(Ordering::SeqCst), 2);

        let targets = RedirectTargets::new(media_path, MAX_ENTRIES, MAX_AGE);
        let other = format!("{origin}/other?id=track");
        for _ in 0..2 {
            fetch(&targets, &other, "0-3", RedirectRoute::Reuse).await;
        }
        assert_eq!(origin_count.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn redirect_target_outside_the_reusable_addresses_is_never_called_directly() {
        let (target, target_count, _) = serve(|_| partial());
        let (origin, origin_count, _) = serve(redirect_to(format!("{target}/elsewhere?id=track")));
        let targets = RedirectTargets::new(media_path, MAX_ENTRIES, MAX_AGE);
        let url = format!("{origin}/videoplayback?id=track&lmt=1");
        for _ in 0..2 {
            assert_eq!(
                fetch(&targets, &url, "0-3", RedirectRoute::Reuse).await,
                206
            );
        }
        assert_eq!(origin_count.load(Ordering::SeqCst), 2);
        assert_eq!(target_count.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_fresh_route_request_asks_the_original_address_and_leaves_the_learned_target_alone() {
        let (target, target_count, _) = serve(|_| partial());
        let (origin, origin_count, _) = serve(redirect_to(format!(
            "{target}/videoplayback?id=track&cms_redirect=yes"
        )));
        let targets = RedirectTargets::new(media_path, MAX_ENTRIES, MAX_AGE);
        let url = format!("{origin}/videoplayback?id=track&lmt=1");
        fetch(&targets, &url, "0-3", RedirectRoute::Reuse).await;
        assert_eq!(
            fetch(&targets, &url, "4-7", RedirectRoute::Fresh).await,
            206
        );
        fetch(&targets, &url, "8-11", RedirectRoute::Reuse).await;
        // 对冲那次重新经过跳转，之后的普通请求仍直发原来记住的目标
        assert_eq!(origin_count.load(Ordering::SeqCst), 2);
        assert_eq!(target_count.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn learned_targets_expire_and_keep_only_the_most_recently_used() {
        let targets = RedirectTargets::new(|_| true, 2, MAX_AGE);
        let node = Url::parse("https://rr2---sn-b.googlevideo.com/videoplayback").unwrap();
        let now = Instant::now();
        assert!(targets.store("a", node.clone(), now));
        assert!(targets.store("b", node.clone(), now));
        assert!(!targets.store("b", node.clone(), now));
        // 查过的 a 变成最近用过的，再记 c 时挤掉的是 b
        assert!(targets.lookup("a", now).is_some());
        assert!(targets.store("c", node.clone(), now));
        assert!(targets.lookup("b", now).is_none());
        assert!(targets.lookup("c", now).is_some());
        assert!(targets
            .lookup("a", now + MAX_AGE - Duration::from_secs(1))
            .is_some());
        assert!(targets.lookup("a", now + MAX_AGE).is_none());
        assert!(targets.lookup("a", now).is_none());
    }

    #[test]
    fn only_googlevideo_media_urls_reuse_redirect_targets() {
        let reusable = |raw: &str| is_googlevideo_direct_media(&Url::parse(raw).unwrap());
        assert!(reusable(
            "https://rr1---sn-a.googlevideo.com/videoplayback?id=x&itag=140"
        ));
        assert!(reusable("https://googlevideo.com/data?source=youtube"));
        assert!(!reusable("https://fakegooglevideo.com/videoplayback"));
        assert!(!reusable(
            "https://googlevideo.com.evil.example/videoplayback"
        ));
        assert!(!reusable(
            "https://manifest.googlevideo.com/api/manifest/hls_playlist/id/x"
        ));
        assert!(!reusable(
            "https://rr1---sn-a.googlevideo.com/videoplayback/playlist/index.m3u8"
        ));
        assert!(!reusable(
            "https://rr1---sn-a.googlevideo.com/videoplayback/file/seg.ts"
        ));
        assert!(!reusable("https://rr1---sn-a.googlevideo.com/other"));
    }
}
