use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::*;
use crate::route::{GitHubProxy, RouteAccess};
use crate::signing::{generate_keypair, sign};

/// 假服务器对一次请求的回应
#[derive(Clone)]
enum Reply {
    /// 按 Range 给出内容
    Serve(Vec<u8>),
    /// 不认 Range，总是从头给整个文件
    Whole(Vec<u8>),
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

struct Asked {
    host: String,
    path: String,
    range: Option<Range<usize>>,
}

/// 直连和各个代理都解析到同一个本机服务，按 Host 决定怎么回应
struct FakeNet {
    port: u16,
    asked: Arc<Mutex<Vec<String>>>,
}

impl FakeNet {
    async fn start(answer: impl Fn(&Asked) -> Reply + Send + Sync + 'static) -> Self {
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

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    /// 依次问了哪些主机
    fn hosts(&self) -> Vec<String> {
        let host = |line: String| line.split(' ').next().unwrap_or_default().to_string();
        self.asked().into_iter().map(host).collect()
    }

    fn url(&self, name: &str) -> String {
        format!("http://github.com:{}/o/r/{name}", self.port)
    }

    fn proxy(&self, host: &str) -> GitHubProxy {
        GitHubProxy::for_test(&format!("http://{host}:{}/", self.port))
    }

    fn access(&self, hosts: &[&str]) -> Arc<RouteAccess> {
        let access = Arc::<RouteAccess>::default();
        access.allow(hosts.iter().map(|host| self.proxy(host)).collect());
        access
    }

    fn fetcher(&self, access: &Arc<RouteAccess>) -> HttpFetcher {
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

async fn serve(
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

/// 签好名的清单
struct Signed {
    manifest: Vec<u8>,
    signature: Vec<u8>,
    key: String,
}

fn signed(version: &str) -> Signed {
    let (private_key, key) = generate_keypair().unwrap();
    let manifest = format!(
        r#"{{"schema":1,"version":"{version}","buildEpoch":1,"releaseTag":"t","releaseUrl":"u","platforms":{{}}}}"#
    )
    .into_bytes();
    let signature = sign(&manifest, &private_key).unwrap().into_bytes();
    Signed {
        manifest,
        signature,
        key,
    }
}

impl Signed {
    fn reply(&self, asked: &Asked) -> Reply {
        let file = if asked.path.ends_with(".sig") {
            &self.signature
        } else {
            &self.manifest
        };
        Reply::Serve(file.clone())
    }
}

fn bytes(length: usize) -> Vec<u8> {
    (0..length)
        .map(|index| (index * 7 + index / 251) as u8)
        .collect()
}

/// 取 `blob` 里的一段，返回结果和每次回报的进度
async fn download(
    fetcher: &HttpFetcher,
    url: String,
    expected: &[u8],
    range: Range<u64>,
) -> (UpdateResult<Vec<u8>>, Vec<u64>) {
    let blob = BlobRef {
        url,
        size: expected.len() as u64,
        sha256: "0".repeat(64),
    };
    let wanted = &expected[range.start as usize..range.end as usize];
    let accept = |encoded: &[u8]| {
        if encoded == wanted {
            Ok(encoded.to_vec())
        } else {
            Err(UpdateError::Corrupted { path: "x".into() })
        }
    };
    let mut progress = Vec::new();
    let mut report = |received| progress.push(received);
    let result = fetcher.fetch(&blob, range, &mut report, &accept).await;
    (result, progress)
}

#[tokio::test]
async fn cancellation_wakes_a_pending_wait() {
    let cancel = Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        flag.store(true, Ordering::Relaxed);
    });
    // 模拟一直不来的下一块数据：只有取消能让 select 返回
    let result = tokio::time::timeout(Duration::from_secs(2), async {
        tokio::select! {
            () = std::future::pending::<()>() => "data",
            () = until_cancelled(&cancel) => "cancelled",
        }
    })
    .await;
    assert_eq!(result, Ok("cancelled"));
}

#[tokio::test]
async fn the_default_client_keeps_the_route_configured_by_the_host() {
    let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = proxy.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = proxy.accept().await.unwrap();
        let mut head = vec![0_u8; 1024];
        let read = socket.read(&mut head).await.unwrap();
        head.truncate(read);
        serve(&mut socket, "200 OK", "", b"{}").await.unwrap();
        String::from_utf8(head).unwrap().to_ascii_lowercase()
    });
    let builder =
        reqwest::Client::builder().proxy(reqwest::Proxy::all(format!("http://{address}")).unwrap());
    let client = HttpFetcher::default_client(builder, "NeriPlayer-Test/1").unwrap();

    let url = "http://updates.test.invalid/neri-update.json";
    let response = client.get(url).send().await.unwrap();

    assert_eq!(response.bytes().await.unwrap().as_ref(), b"{}");
    let head = server.await.unwrap();
    assert!(head.starts_with(&format!("get {url} http/1.1")), "{head}");
    assert!(head.contains("user-agent: neriplayer-test/1"), "{head}");
}

#[tokio::test]
async fn a_proxy_is_not_contacted_while_github_answers() {
    let release = Arc::new(signed("2.0.0"));
    let served = release.clone();
    let net = FakeNet::start(move |asked| served.reply(asked)).await;
    let access = net.access(&["a.test", "b.test"]);
    let manifest = (net.fetcher(&access))
        .fetch_manifest(&net.url("m.json"), &release.key)
        .await
        .unwrap();
    assert_eq!(manifest.version, "2.0.0");
    assert_eq!(net.asked(), ["github.com m.json", "github.com m.json.sig"]);
}

#[tokio::test]
async fn without_a_proxy_a_blocked_github_is_reported_and_nobody_else_is_asked() {
    let net = FakeNet::start(|_| Reply::Hangup).await;
    let url = net.url("m.json");
    let mut fetcher = net.fetcher(&net.access(&[]));
    let error = fetcher.fetch_manifest(&url, "").await.unwrap_err();
    assert_eq!(error.code(), "network");
    assert_eq!(net.asked(), ["github.com m.json"]);

    fetcher.connected = || false;
    let error = fetcher.fetch_manifest(&url, "").await.unwrap_err();
    assert_eq!(error.code(), "offline");
}

#[tokio::test]
async fn a_silent_github_gives_way_to_the_proxies_in_order() {
    let release = Arc::new(signed("2.0.0"));
    let served = release.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Silent,
        "a.test" => Reply::Refuse("404 Not Found", "", "<html>"),
        _ => served.reply(asked),
    })
    .await;
    let access = net.access(&["a.test", "b.test"]);
    let mut fetcher = net.fetcher(&access);
    fetcher.limits.direct_response = Duration::from_millis(100);
    let url = net.url("m.json");
    let manifest = fetcher.fetch_manifest(&url, &release.key).await.unwrap();
    assert_eq!(manifest.version, "2.0.0");
    let expected = [
        "github.com m.json",
        "a.test m.json",
        "b.test m.json",
        "b.test m.json.sig",
    ];
    assert_eq!(net.asked(), expected);

    // 再查一次：仍先问 GitHub，代理里从走通过的那个开始
    let mut fetcher = net.fetcher(&access);
    fetcher.limits.direct_response = Duration::from_millis(100);
    fetcher.fetch_manifest(&url, &release.key).await.unwrap();
    let expected = ["github.com m.json", "b.test m.json", "b.test m.json.sig"];
    assert_eq!(net.asked()[4..], expected);
}

#[tokio::test]
async fn a_manifest_a_proxy_changed_is_never_accepted() {
    let release = Arc::new(signed("2.0.0"));
    // 别人用自己的钥匙签的，格式完全正确
    let forged = signed("9.9.9");
    let served = release.clone();
    let honest = Arc::new(AtomicBool::new(true));
    let b_is_honest = honest.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Hangup,
        "b.test" if b_is_honest.load(Ordering::Relaxed) => served.reply(asked),
        _ => forged.reply(asked),
    })
    .await;
    let url = net.url("m.json");
    let fetcher = net.fetcher(&net.access(&["a.test", "b.test"]));
    let manifest = fetcher.fetch_manifest(&url, &release.key).await.unwrap();
    assert_eq!(manifest.version, "2.0.0");

    honest.store(false, Ordering::Relaxed);
    let fetcher = net.fetcher(&net.access(&["a.test", "b.test"]));
    let error = fetcher.fetch_manifest(&url, &release.key).await;
    assert_eq!(error.unwrap_err().code(), "signature");
}

#[tokio::test]
async fn an_old_manifest_with_a_new_signature_is_not_mixed_across_routes() {
    let (old, new) = (signed("1.0.0"), Arc::new(signed("2.0.0")));
    let served = new.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Hangup,
        // 缓存着旧清单，签名却是新的
        "a.test" if !asked.path.ends_with(".sig") => old.reply(asked),
        _ => served.reply(asked),
    })
    .await;
    let fetcher = net.fetcher(&net.access(&["a.test", "b.test"]));
    let manifest = fetcher.fetch_manifest(&net.url("m.json"), &new.key).await;
    assert_eq!(manifest.unwrap().version, "2.0.0");
    assert_eq!(net.asked()[3..], ["b.test m.json", "b.test m.json.sig"]);
}

#[tokio::test]
async fn turning_the_proxy_off_stops_a_running_check_at_once() {
    let net = FakeNet::start(|asked| match asked.host.as_str() {
        "github.com" => Reply::Hangup,
        _ => Reply::Silent,
    })
    .await;
    let access = net.access(&["a.test", "b.test"]);
    let fetcher = net.fetcher(&access);
    let url = net.url("m.json");
    let check = tokio::spawn(async move { fetcher.fetch_manifest(&url, "").await });
    while net.asked().len() < 2 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    access.allow(Vec::new());
    let stopped = tokio::time::timeout(Duration::from_secs(3), check).await;
    let error = stopped.expect("stops quickly").unwrap().unwrap_err();
    assert_eq!(error.code(), "cancelled");
    assert_eq!(net.asked(), ["github.com m.json", "a.test m.json"]);
}

#[tokio::test]
async fn a_download_continues_on_the_next_route_from_what_it_already_has() {
    let blob = bytes(5000);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Cut(content.clone(), 1500),
        _ => Reply::Serve(content.clone()),
    })
    .await;
    let access = net.access(&["a.test"]);
    let fetcher = net.fetcher(&access);
    let (result, progress) = download(&fetcher, net.url("blob"), &blob, 1000..4000).await;
    assert_eq!(result.unwrap(), blob[1000..4000]);
    let expected = ["github.com blob 1000..4000", "a.test blob 2500..4000"];
    assert_eq!(net.asked(), expected);
    assert!(progress.is_sorted(), "{progress:?}");
    assert_eq!(progress.last(), Some(&3000));

    // 下一个文件直接从走通的线路开始
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..1000).await;
    assert_eq!(result.unwrap(), blob[..1000]);
    assert_eq!(net.asked()[2..], ["a.test blob 0..1000"]);
}

#[tokio::test]
async fn a_proxy_that_answers_from_an_earlier_start_still_completes_the_file() {
    let blob = bytes(5000);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Cut(content.clone(), 1500),
        "a.test" => Reply::Cached(content.clone(), 3000..4000),
        _ => Reply::Cached(content.clone(), 1000..4000),
    })
    .await;
    let fetcher = net.fetcher(&net.access(&["a.test", "b.test"]));
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 1000..4000).await;
    assert_eq!(result.unwrap(), blob[1000..4000]);
    // a 从 2500 之后才开始给，接不上；b 给的是从头缓存的整段，跳过已有的就行
    assert_eq!(net.asked().len(), 3);
}

#[tokio::test]
async fn an_error_page_is_not_kept_as_the_beginning_of_the_file() {
    let blob = bytes(5000);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Hangup,
        "a.test" => Reply::Whole(b"<html>try again later</html>".to_vec()),
        _ => Reply::Serve(content.clone()),
    })
    .await;
    let fetcher = net.fetcher(&net.access(&["a.test", "b.test"]));
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..5000).await;
    assert_eq!(result.unwrap(), blob);
    // 从头取一次就对，不用下两遍
    assert_eq!(net.asked()[2..], ["b.test blob 0..5000"]);
}

#[tokio::test]
async fn damaged_bytes_are_thrown_away_before_another_route_is_used() {
    let blob = bytes(3000);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Cut(content.clone(), 1000),
        "a.test" => Reply::Serve(vec![0; content.len()]),
        _ => Reply::Serve(content.clone()),
    })
    .await;
    let fetcher = net.fetcher(&net.access(&["a.test", "b.test"]));
    let (result, progress) = download(&fetcher, net.url("blob"), &blob, 0..3000).await;
    assert_eq!(result.unwrap(), blob);
    let expected = [
        "github.com blob 0..3000",
        // 接着下完发现不对，分不清是哪一段的错，先在同一条线路上从头再取
        "a.test blob 1000..3000",
        "a.test blob 0..3000",
        "b.test blob 0..3000",
    ];
    assert_eq!(net.asked(), expected);
    assert!(progress.contains(&0), "{progress:?}");
    assert_eq!(progress.last(), Some(&3000));

    let content = blob.clone();
    let net = FakeNet::start(move |_| Reply::Serve(vec![0; content.len()])).await;
    let fetcher = net.fetcher(&net.access(&["a.test"]));
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..3000).await;
    assert_eq!(result.unwrap_err().code(), "corrupted");
}

#[tokio::test]
async fn a_route_that_hardly_moves_is_left_unless_it_is_the_last_one() {
    let blob = bytes(60);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Drip(content.clone(), 10),
        _ => Reply::Serve(content.clone()),
    })
    .await;
    let slow = |fetcher: &mut HttpFetcher| {
        fetcher.limits.pace_window = Duration::from_millis(100);
        fetcher.limits.pace_bytes = 1000;
    };
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    slow(&mut fetcher);
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..60).await;
    assert_eq!(result.unwrap(), blob);
    assert_eq!(net.asked().len(), 2);

    // 刚取过清单的线路也一样：小文件给得快，不代表大文件下得动
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    slow(&mut fetcher);
    let github = parse_url(&net.url("blob")).unwrap();
    let direct = &fetcher.run.legs(&github, Purpose::Files)[0];
    fetcher.run.worked(direct).unwrap();
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..60).await;
    assert_eq!(result.unwrap(), blob);
    assert_eq!(net.hosts()[2..], ["github.com", "a.test"]);

    // 没有别的线路时，再慢也等它下完
    let mut fetcher = net.fetcher(&net.access(&[]));
    slow(&mut fetcher);
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..60).await;
    assert_eq!(result.unwrap(), blob);
}

#[tokio::test]
async fn a_route_that_worked_before_is_left_when_it_goes_silent() {
    let blob = bytes(60);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Silent,
        _ => Reply::Serve(content.clone()),
    })
    .await;
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    fetcher.limits.pace_window = Duration::from_millis(100);
    let github = parse_url(&net.url("blob")).unwrap();
    let direct = &fetcher.run.legs(&github, Purpose::Files)[0];
    fetcher.run.worked(direct).unwrap();
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..60).await;
    assert_eq!(result.unwrap(), blob);
    assert_eq!(net.hosts(), ["github.com", "a.test"]);
}

#[tokio::test]
async fn a_slow_route_is_used_after_all_when_the_others_do_not_work() {
    let blob = bytes(60);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Drip(content.clone(), 10),
        _ => Reply::Refuse("502 Bad Gateway", "", ""),
    })
    .await;
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    fetcher.limits.pace_window = Duration::from_millis(100);
    fetcher.limits.pace_bytes = 1000;
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..60).await;
    assert_eq!(result.unwrap(), blob);
    assert_eq!(net.hosts(), ["github.com", "a.test", "github.com"]);
}

#[tokio::test]
async fn a_proxy_that_stalls_does_not_keep_a_slower_but_working_route_waiting() {
    let blob = bytes(60);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Drip(content.clone(), 10),
        // 比直连还慢，等它下完要一分多钟
        _ => Reply::Drip(content.clone(), 1500),
    })
    .await;
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    fetcher.limits.pace_window = Duration::from_millis(100);
    fetcher.limits.pace_bytes = 1000;
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..60).await;
    assert_eq!(result.unwrap(), blob);
    assert_eq!(net.hosts(), ["github.com", "a.test", "github.com"]);
}

#[tokio::test]
async fn a_manifest_that_is_already_arriving_is_not_given_up_for_a_proxy() {
    let release = Arc::new(signed("2.0.0"));
    let served = release.clone();
    let net = FakeNet::start(move |asked| match served.reply(asked) {
        // 回应头和正文各等一会儿，单看都没超时
        Reply::Serve(content) => Reply::Late(content, Duration::from_millis(300)),
        other => other,
    })
    .await;
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    fetcher.limits.direct_response = Duration::from_millis(500);
    let url = net.url("m.json");
    fetcher.fetch_manifest(&url, &release.key).await.unwrap();
    assert_eq!(net.hosts(), ["github.com", "github.com"]);
}

#[tokio::test]
async fn a_server_without_range_support_still_delivers_the_right_part() {
    let blob = bytes(5000);
    let content = blob.clone();
    let net = FakeNet::start(move |_| Reply::Whole(content.clone())).await;
    let fetcher = net.fetcher(&net.access(&[]));
    let (result, progress) = download(&fetcher, net.url("blob"), &blob, 3000..4000).await;
    assert_eq!(result.unwrap(), blob[3000..4000]);
    assert_eq!(progress.last(), Some(&1000));
}

#[tokio::test]
async fn refusals_are_told_apart_from_an_unreachable_server() {
    for (status, headers, body, code) in [
        ("429 Too Many Requests", "", "", "rateLimited"),
        (
            "403 Forbidden",
            "X-RateLimit-Remaining: 0\r\n",
            "",
            "rateLimited",
        ),
        ("403 Forbidden", "Retry-After: 60\r\n", "", "rateLimited"),
        ("403 Forbidden", "", "Secondary Rate Limit", "rateLimited"),
        ("403 Forbidden", "", "go away", "unavailable"),
        ("404 Not Found", "", "", "unavailable"),
        ("502 Bad Gateway", "", "", "unavailable"),
    ] {
        let net = FakeNet::start(move |_| Reply::Refuse(status, headers, body)).await;
        let fetcher = net.fetcher(&net.access(&[]));
        let error = fetcher.fetch_manifest(&net.url("m.json"), "").await;
        assert_eq!(error.unwrap_err().code(), code, "{status} {headers}{body}");
    }
}

#[test]
fn parses_content_range_start() {
    assert_eq!(range_start("bytes 100-199/1000"), Some(100));
    assert_eq!(range_start("bytes 0-0/*"), Some(0));
    assert_eq!(range_start("items 1-2/3"), None);
    assert_eq!(range_start(""), None);
}

#[test]
fn certificates_outside_their_dates_point_to_the_clock() {
    // 前两条是 macOS 和 Windows 连 expired.badssl.com 时真实的调试输出（2026-12-26），只留关键部分；
    // 最后一条照 openssl crate 的写法拼出，说明文字和 OpenSSL 3.0 实际给出的一致
    for debug in [
        r#"Error(Connect, Error { code: -67818, message: "An expired certificate was detected." })"#,
        r#"Error(Connect, Os { code: -2146762495, kind: Uncategorized, message: "…" })"#,
        r#"Error(Connect, Ssl(Error { code: ErrorCode(1), cause: None }, X509VerifyResult { code: 10, error: "certificate has expired" }))"#,
    ] {
        assert!(is_clock_problem(debug), "{debug}");
    }
    // 证书不受信任、域名不符都和时间无关
    for debug in [
        r#"Error(Connect, Error { code: -67843, message: "The certificate was not trusted." })"#,
        r#"Error(Connect, Os { code: -2146762481, kind: Uncategorized, message: "…" })"#,
    ] {
        assert!(!is_clock_problem(debug), "{debug}");
    }
}
