use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;

use parking_lot::Mutex;
use reqwest::dns::{Name, Resolve};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

use super::dns::tests::{read_request, spawn_doh_server, CountingDns};
use super::dns::DnsLookup;
use super::{
    generation, install, is_system_proxy_host, remember_intercepted_proxy_hosts,
    remember_proxy_host, Installed, NetworkRoute, ProxyEndpoint, RouteScoped,
};

const NO_CONTENT: &[u8] =
    b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

fn route(bypass_proxy: bool, proxy: Option<&str>, doh: Option<&str>) -> NetworkRoute {
    NetworkRoute {
        bypass_proxy,
        proxy: proxy.map(|value| ProxyEndpoint::parse(value).unwrap()),
        doh: doh.map(|value| Url::parse(value).unwrap()),
    }
}

/// 只回 204 的 HTTP 服务，记录请求行；当 HTTP 代理用时请求行是绝对 URI
async fn spawn_recording_server() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let lines = Arc::new(Mutex::new(Vec::new()));
    let seen = lines.clone();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (head, _) = read_request(&mut socket).await;
            seen.lock()
                .push(head.lines().next().unwrap_or_default().to_owned());
            socket.write_all(NO_CONTENT).await.unwrap();
        }
    });
    (address, lines)
}

#[test]
fn a_custom_proxy_takes_priority_over_bypassing_the_system_proxy() {
    assert!(route(true, None, None).prefers_direct());
    assert!(!route(false, None, None).prefers_direct());
    assert!(!route(true, Some("http://proxy.example:8080"), None).prefers_direct());
    assert!(!route(false, Some("socks5://[::1]:1080"), None).prefers_direct());
}

#[tokio::test]
async fn music_api_and_media_requests_reach_the_configured_http_proxy() {
    let (proxy, lines) = spawn_recording_server().await;
    let installed = Installed::new(&route(true, Some(&format!("http://{proxy}")), None));
    let client = installed
        .configure(reqwest::Client::builder(), false)
        .build()
        .unwrap();

    for url in [
        "http://api.test.invalid/browse",
        "http://stream.test.invalid/media",
    ] {
        let response = client.get(url).send().await.unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::NO_CONTENT);
    }
    assert_eq!(
        *lines.lock(),
        [
            "GET http://api.test.invalid/browse HTTP/1.1",
            "GET http://stream.test.invalid/media HTTP/1.1",
        ]
    );
}

#[tokio::test]
async fn the_direct_route_ignores_the_custom_proxy() {
    let (proxy, proxied) = spawn_recording_server().await;
    let (target, direct) = spawn_recording_server().await;
    let installed = Installed::new(&route(true, Some(&format!("http://{proxy}")), None));
    let client = installed
        .configure(reqwest::Client::builder(), true)
        .build()
        .unwrap();

    client
        .get(format!("http://{target}/direct"))
        .send()
        .await
        .unwrap();
    assert!(proxied.lock().is_empty());
    assert_eq!(*direct.lock(), ["GET /direct HTTP/1.1"]);
}

#[tokio::test]
async fn socks_proxies_receive_unresolved_target_names() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut greeting = [0; 2];
        socket.read_exact(&mut greeting).await.unwrap();
        let mut methods = vec![0; usize::from(greeting[1])];
        socket.read_exact(&mut methods).await.unwrap();
        assert!(methods.contains(&0));
        socket.write_all(&[5, 0]).await.unwrap();

        let mut request = [0; 4];
        socket.read_exact(&mut request).await.unwrap();
        // 3 = 域名：目标由代理解析，本机不做 DNS 查询
        assert_eq!(request, [5, 1, 0, 3]);
        let mut length = [0; 1];
        socket.read_exact(&mut length).await.unwrap();
        let mut name = vec![0; usize::from(length[0])];
        socket.read_exact(&mut name).await.unwrap();
        let mut port = [0; 2];
        socket.read_exact(&mut port).await.unwrap();
        socket
            .write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
            .await
            .unwrap();
        let (head, _) = read_request(&mut socket).await;
        socket.write_all(NO_CONTENT).await.unwrap();
        (
            String::from_utf8(name).unwrap(),
            u16::from_be_bytes(port),
            head,
        )
    });
    let installed = Installed::new(&route(false, Some(&format!("socks5://{proxy}")), None));
    let client = installed
        .configure(reqwest::Client::builder(), false)
        .build()
        .unwrap();

    let response = client
        .get("http://api.test.invalid/browse")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::NO_CONTENT);
    let (name, port, head) = server.await.unwrap();
    assert_eq!((name.as_str(), port), ("api.test.invalid", 80));
    assert!(head.starts_with("GET /browse HTTP/1.1"), "{head}");
}

#[tokio::test]
async fn direct_connections_resolve_names_through_the_configured_resolver() {
    let (doh, queries) = spawn_doh_server([127, 0, 0, 1]).await;
    let (target, lines) = spawn_recording_server().await;
    let installed = Installed::new(&route(true, None, Some(&format!("http://{doh}/dns-query"))));
    let client = installed
        .configure(reqwest::Client::builder(), true)
        .build()
        .unwrap();

    let response = client
        .get(format!(
            "http://music.test.example:{}/resolved",
            target.port()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::NO_CONTENT);
    assert_eq!(*lines.lock(), ["GET /resolved HTTP/1.1"]);
    assert_eq!(*queries.lock(), ["/dns-query", "/dns-query"]);
}

/// 本机没有在听的端口：代理进程关了或端口写错时连不上代理
fn refused_address() -> (SocketAddr, tokio::net::TcpSocket) {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    (socket.local_addr().unwrap(), socket)
}

#[tokio::test]
async fn the_direct_fallback_still_resolves_names_when_the_preferred_proxy_is_down() {
    let (doh, queries) = spawn_doh_server([127, 0, 0, 1]).await;
    let (target, lines) = spawn_recording_server().await;
    let (proxy, _reservation) = refused_address();
    let installed = Installed::new(&route(
        false,
        Some(&format!("http://{proxy}")),
        Some(&format!("http://{doh}/dns-query")),
    ));
    let client = installed
        .configure(reqwest::Client::builder(), true)
        .build()
        .unwrap();

    let response = client
        .get(format!(
            "http://music.test.example:{}/fallback",
            target.port()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::NO_CONTENT);
    assert_eq!(*lines.lock(), ["GET /fallback HTTP/1.1"]);
    // 请求行是相对路径：DoH 查询直接发到解析服务，没有经过连不上的代理
    assert_eq!(*queries.lock(), ["/dns-query", "/dns-query"]);
}

#[tokio::test]
async fn proxied_clients_send_their_doh_queries_through_the_same_proxy() {
    // 这个 DoH 服务同时充当 HTTP 代理：经代理的查询请求行是绝对 URI
    let (proxy, queries) = spawn_doh_server([10, 20, 30, 40]).await;
    let installed = Installed::new(&route(
        true,
        Some(&format!("http://{proxy}")),
        Some("http://doh.test.invalid/dns-query"),
    ));

    assert_eq!(
        resolve_on(&installed, false, "music.test.example").await,
        [SocketAddr::from(([10, 20, 30, 40], 0))]
    );
    assert_eq!(
        *queries.lock(),
        [
            "http://doh.test.invalid/dns-query",
            "http://doh.test.invalid/dns-query"
        ]
    );
}

async fn resolve_on(installed: &Installed, direct: bool, host: &str) -> Vec<SocketAddr> {
    installed.resolvers[usize::from(direct)]
        .as_ref()
        .unwrap()
        .resolve(Name::from_str(host).unwrap())
        .await
        .unwrap()
        .collect()
}

async fn resolve(installed: &Installed, host: &str) -> Vec<SocketAddr> {
    resolve_on(installed, true, host).await
}

fn counting(upstream: &Arc<CountingDns>) -> impl Fn(bool) -> Option<Arc<dyn DnsLookup>> + '_ {
    move |_| Some(upstream.clone() as Arc<dyn DnsLookup>)
}

#[tokio::test]
async fn installing_a_route_starts_from_an_empty_cache() {
    let upstream = Arc::new(CountingDns::default());
    let route = route(true, None, None);

    let first = Installed::with_lookup(&route, counting(&upstream));
    let addresses = resolve(&first, "music.example.com").await;
    assert_eq!(resolve(&first, "music.example.com").await, addresses);
    assert_eq!(upstream.queries.lock().len(), 1);

    let second = Installed::with_lookup(&route, counting(&upstream));
    assert_eq!(resolve(&second, "music.example.com").await, addresses);
    assert_eq!(upstream.queries.lock().len(), 2);
}

#[test]
fn proxy_hosts_never_go_to_the_encrypted_resolver() {
    let upstream = Arc::new(CountingDns::default());
    let installed = Installed::with_lookup(
        &route(true, Some("http://Proxy.Example:8080"), None),
        counting(&upstream),
    );
    let resolver = installed.resolvers[1].as_ref().unwrap();
    assert!(resolver.uses_system_dns("proxy.example"));
    assert!(!resolver.uses_system_dns("music.youtube.com"));

    remember_proxy_host(&"http://Gateway.Corp.Example.:3128".parse().unwrap());
    assert!(is_system_proxy_host("gateway.corp.example"));
    assert!(resolver.uses_system_dns("GATEWAY.CORP.EXAMPLE."));
}

#[test]
fn system_proxy_hosts_are_found_even_when_the_probe_domain_is_excluded() {
    use hyper_util::client::proxy::matcher::Matcher;
    // Windows 的 ProxyOverride 会去掉 `*.`，`*.invalid` 到这里就是 `invalid`
    for (index, excluded) in [".invalid", "invalid", "neriplayer.invalid, 192.0.2.0/24"]
        .into_iter()
        .enumerate()
    {
        let gateway = format!("excluded-probe-{index}.corp.example");
        let matcher = Matcher::builder()
            .all(format!("http://{gateway}:3128"))
            .no(excluded)
            .build();

        remember_intercepted_proxy_hosts(&matcher);

        assert!(is_system_proxy_host(&gateway), "{excluded}");
    }
}

#[test]
fn route_scoped_values_are_rebuilt_after_a_new_route_is_installed() {
    static CACHED: RouteScoped<u64> = RouteScoped::new();
    let mut builds = 0;
    let mut build = || {
        builds += 1;
        Ok::<_, ()>(builds)
    };
    let first = CACHED.get_or_try_init(&mut build).unwrap();
    // 与初始路由相同，不影响同进程里其他测试构造的客户端
    install(&NetworkRoute::default());
    let before = generation();
    let second = CACHED.get_or_try_init(&mut build).unwrap();
    assert_ne!(first, second);
    if generation() == before {
        assert_eq!(CACHED.get_or_try_init(&mut build).unwrap(), second);
    }
}
