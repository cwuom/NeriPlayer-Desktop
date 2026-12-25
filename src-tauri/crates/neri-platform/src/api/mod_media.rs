//! 应用替模组去取的歌曲文件和封面（对齐 Android ModMedia）
//!
//! 取的人是应用，范围仍然是这个模组的：地址片段里写着是哪个模组给的，请求发出以前先问 [`MediaGate`]，
//! 重定向的每一跳都算。应用自己的登录信息不会跟着这些请求出去

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use parking_lot::Mutex;
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, COOKIE, LOCATION, ORIGIN, REFERER,
};
use reqwest::{Client, RequestBuilder, Response};
use url::Url;

const OWNER_MARK: &str = "#neri-mod=";
const MAX_REMEMBERED: usize = 512;
const MAX_HEADER_CHARS: usize = 4096;
const MAX_REDIRECTS: usize = 5;
/// 由播放器自己维护，改动会破坏断点续传和解压
const MANAGED: [&str; 6] = [
    "host",
    "range",
    "content-length",
    "connection",
    "accept-encoding",
    "transfer-encoding",
];

/// 知道每个模组能去哪里的那一方
pub trait MediaGate: Send + Sync {
    /// `moved` 说明这个地址不是模组给的，是跳转过来的，主机也要在模组的联网范围里
    fn client(&self, mod_id: &str, url: &Url, moved: bool) -> Result<Client, String>;
}

#[derive(Debug)]
pub enum MediaError {
    Transport(reqwest::Error),
    Refused(String),
}

impl From<MediaError> for neri_common::error::AppError {
    fn from(error: MediaError) -> Self {
        match error {
            MediaError::Transport(error) => Self::Network(error),
            MediaError::Refused(message) => Self::Api(message),
        }
    }
}

static GATE: OnceLock<Arc<dyn MediaGate>> = OnceLock::new();

/// 模组为它的播放地址声明的请求头，按最近用过的保留
#[derive(Default)]
struct Declared {
    headers: HashMap<String, HeaderMap>,
    order: Vec<String>,
}

static DECLARED: Mutex<Option<Declared>> = parking_lot::const_mutex(None);

/// 启动时装一次；没有装时带标记的地址一律不发
pub fn install(gate: Arc<dyn MediaGate>) {
    let _ = GATE.set(gate);
}

/// 地址归哪个模组。片段不会发给服务器，不认识它的旧版本照常显示
pub fn owner(url: &str) -> Option<&str> {
    let (_, mark) = url.rsplit_once(OWNER_MARK)?;
    mark.split('&').next().filter(|id| !id.is_empty())
}

/// 模组歌曲的封面：只认带标记的网址
pub fn is_cover(url: &str) -> bool {
    owner(url).is_some() && (url.starts_with("https://") || url.starts_with("http://"))
}

/// 写上归哪个模组，并记住它要的请求头。同一个地址以最后一次为准
pub fn mark(url: &str, mod_id: &str, headers: &HashMap<String, String>) -> String {
    let plain = url.split('#').next().unwrap_or(url);
    let marked = format!("{plain}{OWNER_MARK}{mod_id}");
    let mut usable = HeaderMap::new();
    for (name, value) in headers {
        let managed = MANAGED.contains(&name.to_ascii_lowercase().as_str());
        let name = HeaderName::from_bytes(name.as_bytes());
        let value = HeaderValue::from_str(value);
        if let (false, Ok(name), Ok(value)) = (managed, name, value) {
            if value.len() <= MAX_HEADER_CHARS {
                usable.insert(name, value);
            }
        }
    }
    let mut declared = DECLARED.lock();
    let declared = declared.get_or_insert_default();
    declared.order.retain(|known| *known != marked);
    declared.headers.remove(&marked);
    if !usable.is_empty() {
        declared.order.push(marked.clone());
        declared.headers.insert(marked.clone(), usable);
        if declared.order.len() > MAX_REMEMBERED {
            let oldest = declared.order.remove(0);
            declared.headers.remove(&oldest);
        }
    }
    marked
}

fn declared_headers(marked: &str) -> HeaderMap {
    let declared = DECLARED.lock();
    let known = declared.as_ref().and_then(|all| all.headers.get(marked));
    known.cloned().unwrap_or_default()
}

fn same_place(one: &Url, other: &Url) -> bool {
    one.host_str() == other.host_str()
        && one.port_or_known_default() == other.port_or_known_default()
}

/// 发一个 GET。`decorate` 照常加请求头，其中的来源和登录信息会换成模组自己声明的
pub async fn get(
    marked: &str,
    decorate: impl Fn(RequestBuilder) -> RequestBuilder,
) -> Result<Response, MediaError> {
    let refused = |message: &str| MediaError::Refused(message.to_owned());
    let mod_id = owner(marked).ok_or_else(|| refused("the address belongs to no mod"))?;
    let gate = GATE.get().ok_or_else(|| refused("mods are not ready"))?;
    let first = Url::parse(marked).map_err(|_| refused("the address is not valid"))?;
    let declared = declared_headers(marked);
    let mut target = first.clone();
    for _ in 0..=MAX_REDIRECTS {
        let moved = !same_place(&first, &target);
        let client = gate
            .client(mod_id, &target, moved)
            .map_err(MediaError::Refused)?;
        let (client, request) = decorate(client.get(target.clone())).build_split();
        let mut request = request.map_err(MediaError::Transport)?;
        let headers = request.headers_mut();
        for name in [AUTHORIZATION, COOKIE, ORIGIN, REFERER] {
            headers.remove(name);
        }
        for (name, value) in &declared {
            // 换了主机以后，模组给原来那台的登录信息也不带过去
            if !moved || ![AUTHORIZATION, COOKIE].contains(name) {
                headers.insert(name, value.clone());
            }
        }
        let response = client.execute(request).await;
        let response = response.map_err(|error| MediaError::Transport(error.without_url()))?;
        let next = response
            .headers()
            .get(LOCATION)
            .filter(|_| response.status().is_redirection())
            .and_then(|location| target.join(location.to_str().ok()?).ok());
        match next {
            Some(next) if matches!(next.scheme(), "http" | "https") => target = next,
            Some(_) => return Err(refused("redirected to something that is not http(s)")),
            None => return Ok(response),
        }
    }
    Err(refused("too many redirects"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_remembers_its_mod_and_the_headers_it_asked_for() {
        let headers = HashMap::from([
            ("Referer".to_owned(), "https://a.example/".to_owned()),
            ("Range".to_owned(), "bytes=0-1".to_owned()),
            ("X-Bad".to_owned(), "line\nbreak".to_owned()),
        ]);
        let marked = mark("https://a.example/x.mp3?k=1#old", "com.example", &headers);
        assert_eq!(marked, "https://a.example/x.mp3?k=1#neri-mod=com.example");
        assert_eq!(owner(&marked), Some("com.example"));
        let known = declared_headers(&marked);
        assert_eq!(known.len(), 1);
        assert_eq!(known[REFERER], "https://a.example/");
        // 别的模组留下的请求头不会混进来
        mark(&marked, "com.example", &HashMap::new());
        assert!(declared_headers(&marked).is_empty());
        assert_eq!(owner("https://a.example/x.mp3"), None);
        assert_eq!(owner("https://a.example/x.mp3#neri-mod="), None);
    }

    struct Gate(u16);

    impl MediaGate for Gate {
        fn client(&self, _mod_id: &str, url: &Url, moved: bool) -> Result<Client, String> {
            if moved && url.port() != Some(self.0) {
                return Err("the host is not allowed".into());
            }
            let builder = Client::builder().no_proxy();
            Ok(builder
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap())
        }
    }

    /// 依次回答，返回收到的每个请求头
    async fn server(answers: Vec<String>) -> (u16, Arc<Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let known = seen.clone();
        tokio::spawn(async move {
            for answer in answers {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut head = vec![0; 8192];
                let read = socket.read(&mut head).await.unwrap();
                known
                    .lock()
                    .push(String::from_utf8_lossy(&head[..read]).to_lowercase());
                socket.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        (port, seen)
    }

    #[tokio::test]
    async fn redirects_are_checked_and_lose_the_credentials() {
        let done = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
        let (allowed, moved) = server(vec![done.to_owned()]).await;
        let (other, untouched) = server(vec![done.to_owned()]).await;
        let to = |port: u16| {
            format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        };
        let (start, first) = server(vec![to(allowed), to(other)]).await;
        install(Arc::new(Gate(allowed)));
        let headers = HashMap::from([
            ("Cookie".to_owned(), "secret=1".to_owned()),
            ("X-Kind".to_owned(), "flac".to_owned()),
        ]);
        let marked = mark(
            &format!("http://127.0.0.1:{start}/a.mp3"),
            "com.example",
            &headers,
        );
        let decorate = |request: RequestBuilder| {
            request
                .header(REFERER, "https://music.163.com")
                .header("Range", "bytes=0-9")
        };
        let response = get(&marked, decorate).await.unwrap();
        assert_eq!(response.text().await.unwrap(), "ok");
        let sent = first.lock()[0].clone();
        assert!(sent.contains("cookie: secret=1") && sent.contains("range: bytes=0-9"));
        assert!(!sent.contains("music.163.com") && !sent.contains("neri-mod"));
        let sent = moved.lock()[0].clone();
        assert!(sent.contains("x-kind: flac") && !sent.contains("secret"));

        let error = get(&marked, decorate).await.unwrap_err();
        assert!(matches!(error, MediaError::Refused(message) if message.contains("not allowed")));
        assert!(untouched.lock().is_empty());
    }
}
