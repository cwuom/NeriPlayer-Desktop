//! 测试用的假网络：直连和各个代理都是同一个本机服务

use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::*;
use crate::route::{GitHubProxy, RouteAccess};

/// 假服务器对一次请求的回应
#[derive(Clone)]
pub(super) enum Reply {
    /// 按 Range 给出内容
    Serve(Vec<u8>),
    /// 不认 Range，总是从头给整个文件
    Whole(Vec<u8>),
    /// 也不认 Range，而且每 10 毫秒只发这么多字节
    WholeSlowly(Vec<u8>, usize),
    /// 不管要哪一段，都拿缓存的这一段来答复
    Cached(Vec<u8>, Range<usize>),
    /// 按 Range 给，发了这么多字节就断开
    Cut(Vec<u8>, usize),
    /// 按 Range 给，但每隔这么多毫秒只发一个字节
    Drip(Vec<u8>, u64),
    /// 等这么久才给回应头，再等这么久才给正文
    Late(Vec<u8>, Duration),
    Refuse(&'static str, &'static str, &'static str),
    /// 收下请求，一直不回应
    Silent,
    Hangup,
}

pub(super) struct Asked {
    pub host: String,
    pub path: String,
    range: Option<Range<usize>>,
}

/// 直连和各个代理都解析到同一个本机服务，按 Host 决定怎么回应
pub(super) struct FakeNet {
    port: u16,
    asked: Arc<Mutex<Vec<String>>>,
}

impl FakeNet {
    pub async fn start(answer: impl Fn(&Asked) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::<Mutex<Vec<String>>>::default();
        let log = asked.clone();
        let answer = Arc::new(answer);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let (log, answer) = (log.clone(), answer.clone());
                tokio::spawn(async move {
                    let request = read_request(&mut socket).await;
                    let range = request.range.as_ref().map_or(String::new(), |range| {
                        format!(" {}..{}", range.start, range.end)
                    });
                    let name = request.path.rsplit('/').next().unwrap();
                    let line = format!("{} {name}{range}", request.host);
                    log.lock().unwrap().push(line);
                    let _ = respond(&mut socket, answer(&request), request.range).await;
                });
            }
        });
        Self { port, asked }
    }

    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    /// 依次问了哪些主机
    pub fn hosts(&self) -> Vec<String> {
        let host = |line: String| line.split(' ').next().unwrap_or_default().to_string();
        self.asked().into_iter().map(host).collect()
    }

    pub fn url(&self, name: &str) -> String {
        format!("http://github.com:{}/o/r/{name}", self.port)
    }

    fn proxy(&self, host: &str) -> GitHubProxy {
        GitHubProxy::for_test(&format!("http://{host}:{}/", self.port))
    }

    pub fn access(&self, hosts: &[&str]) -> Arc<RouteAccess> {
        let access = Arc::<RouteAccess>::default();
        access.allow(hosts.iter().map(|host| self.proxy(host)).collect());
        access
    }

    pub fn fetcher(&self, access: &Arc<RouteAccess>) -> HttpFetcher {
        let address = ([127, 0, 0, 1], self.port).into();
        let builder = ["github.com", "a.test", "b.test"]
            .into_iter()
            .fold(reqwest::Client::builder().no_proxy(), |builder, host| {
                builder.resolve(host, address)
            });
        let client = HttpFetcher::default_client(builder, "NeriPlayer-Test/1").unwrap();
        HttpFetcher {
            connected: || true,
            ..HttpFetcher::new(client, access.start())
        }
    }
}

async fn read_request(socket: &mut TcpStream) -> Asked {
    let mut head = Vec::new();
    let mut buffer = [0_u8; 1024];
    while !head.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = socket.read(&mut buffer).await.unwrap();
        assert!(read > 0, "request ended early");
        head.extend_from_slice(&buffer[..read]);
    }
    let head = String::from_utf8(head).unwrap();
    let field = |name: &str| {
        head.lines().find_map(|line| {
            let (key, value) = line.split_once(": ")?;
            key.eq_ignore_ascii_case(name).then(|| value.to_string())
        })
    };
    let range = field("range").map(|value| {
        let (start, last) = value
            .strip_prefix("bytes=")
            .unwrap()
            .split_once('-')
            .unwrap();
        start.parse().unwrap()..last.parse::<usize>().unwrap() + 1
    });
    Asked {
        host: field("host").unwrap().split(':').next().unwrap().into(),
        path: head.split(' ').nth(1).unwrap().into(),
        range,
    }
}

async fn respond(
    socket: &mut TcpStream,
    reply: Reply,
    range: Option<Range<usize>>,
) -> std::io::Result<()> {
    let (content, limit, drip) = match reply {
        Reply::Hangup => return Ok(()),
        Reply::Silent => {
            tokio::time::sleep(Duration::from_secs(30)).await;
            return Ok(());
        }
        Reply::Refuse(status, headers, body) => {
            let head = format!(
                "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            return socket.write_all(head.as_bytes()).await;
        }
        Reply::Whole(content) => return serve(socket, "200 OK", "", &content).await,
        Reply::WholeSlowly(content, step) => {
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                content.len()
            );
            socket.write_all(head.as_bytes()).await?;
            for part in content.chunks(step) {
                socket.write_all(part).await?;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            return Ok(());
        }
        Reply::Late(content, wait) => {
            tokio::time::sleep(wait).await;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                content.len()
            );
            socket.write_all(head.as_bytes()).await?;
            tokio::time::sleep(wait).await;
            return socket.write_all(&content).await;
        }
        Reply::Serve(content) => (content, usize::MAX, None),
        Reply::Cut(content, limit) => (content, limit, None),
        Reply::Drip(content, interval) => (content, usize::MAX, Some(interval)),
        Reply::Cached(content, cached) => {
            let span = content_range(&cached, content.len());
            return serve(socket, "206 Partial Content", &span, &content[cached]).await;
        }
    };
    let Some(range) = range else {
        return serve(socket, "200 OK", "", &content).await;
    };
    let span = content_range(&range, content.len());
    let part = &content[range];
    if let Some(interval) = drip {
        let head = format!(
            "HTTP/1.1 206 Partial Content\r\n{span}Content-Length: {}\r\n\r\n",
            part.len()
        );
        socket.write_all(head.as_bytes()).await?;
        for byte in part {
            socket.write_all(&[*byte]).await?;
            tokio::time::sleep(Duration::from_millis(interval)).await;
        }
        return Ok(());
    }
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\n{span}Content-Length: {}\r\nConnection: close\r\n\r\n",
        part.len()
    );
    socket.write_all(head.as_bytes()).await?;
    socket.write_all(&part[..limit.min(part.len())]).await
}

fn content_range(range: &Range<usize>, total: usize) -> String {
    let last = range.end - 1;
    format!("Content-Range: bytes {}-{last}/{total}\r\n", range.start)
}

pub(super) async fn serve(
    socket: &mut TcpStream,
    status: &str,
    headers: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    socket.write_all(head.as_bytes()).await?;
    socket.write_all(body).await
}
