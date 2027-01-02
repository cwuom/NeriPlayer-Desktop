use serde_json::Value;
use tokio::io::{AsyncBufReadExt, BufReader};

use super::*;
use crate::{LyricsState, LyricsUpdate, PlaybackSample, Track};

const TOKEN: &str = "test-token";

async fn start() -> (Arc<Hub>, Server) {
    let hub = Arc::new(Hub::default());
    let server = Server::start(Arc::clone(&hub), 0, TOKEN.into())
        .await
        .unwrap();
    (hub, server)
}

fn observe(hub: &Hub, id: &str, playing: bool, position_ms: u64) {
    hub.observe(Some((
        Track {
            id: id.into(),
            title: format!("歌曲 {id}"),
            duration_ms: 200_000,
            ..Track::default()
        },
        PlaybackSample {
            playing,
            position_ms,
            rate: 1.0,
        },
    )));
}

async fn request(server: &Server, path: &str, token: &str) -> TcpStream {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, server.port))
        .await
        .unwrap();
    let head = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {token}\r\n\r\n",
        server.port
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream
}

async fn response(server: &Server, path: &str, token: &str) -> (String, Value) {
    let mut text = String::new();
    request(server, path, token)
        .await
        .read_to_string(&mut text)
        .await
        .unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    (head.to_string(), serde_json::from_str(body).unwrap())
}

struct Events {
    reader: BufReader<TcpStream>,
}

impl Events {
    async fn open(server: &Server) -> Self {
        let mut events = Self {
            reader: BufReader::new(request(server, "/v1/events", TOKEN).await),
        };
        while !events.line().await.is_empty() {}
        assert_eq!(events.line().await, "retry: 3000");
        assert_eq!(events.line().await, "");
        events
    }

    async fn line(&mut self) -> String {
        let mut line = String::new();
        let read = tokio::time::timeout(Duration::from_secs(5), self.reader.read_line(&mut line))
            .await
            .expect("event arrives in time")
            .unwrap();
        assert_ne!(read, 0, "stream closed");
        line.trim_end_matches(['\r', '\n']).to_string()
    }

    async fn next(&mut self) -> (String, Value) {
        let name = self
            .line()
            .await
            .strip_prefix("event: ")
            .unwrap()
            .to_string();
        assert!(self.line().await.starts_with("id: "));
        let data = self.line().await;
        assert_eq!(self.line().await, "");
        (
            name,
            serde_json::from_str(data.strip_prefix("data: ").unwrap()).unwrap(),
        )
    }

    async fn closed(&mut self) -> bool {
        let mut rest = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), self.reader.read_to_end(&mut rest))
            .await
            .is_ok()
    }
}

#[tokio::test]
async fn returns_the_current_snapshot_once() {
    let (hub, server) = start().await;
    observe(&hub, "a", true, 1_000);
    let (head, body) = response(&server, "/v1/current", TOKEN).await;
    assert!(head.starts_with("HTTP/1.1 200 OK"));
    assert!(head.contains("Cache-Control: no-store"));
    assert!(head.contains("X-Content-Type-Options: nosniff"));
    assert!(!head.to_lowercase().contains("access-control"));
    assert_eq!(body["track"]["title"], "歌曲 a");
}

#[tokio::test]
async fn explains_why_a_request_is_refused() {
    let (_hub, server) = start().await;
    let (head, body) = response(&server, "/v1/current", "wrong").await;
    assert!(head.starts_with("HTTP/1.1 401"));
    assert!(head.contains("WWW-Authenticate: Bearer"));
    assert_eq!(body["error"], "unauthorized");
    let (head, body) = response(&server, "/v2", TOKEN).await;
    assert!(head.starts_with("HTTP/1.1 404"));
    assert_eq!(body["error"], "not_found");
}

#[tokio::test]
async fn pushes_a_snapshot_then_only_changes() {
    let (hub, server) = start().await;
    observe(&hub, "a", true, 1_000);
    let mut events = Events::open(&server).await;
    let (name, first) = events.next().await;
    assert_eq!(name, "snapshot");
    assert_eq!(first["lyrics"]["status"], "loading");

    hub.set_lyrics(LyricsUpdate {
        track_id: "a".into(),
        state: LyricsState::Ready,
        source: "local".into(),
        source_name: "本地".into(),
        spl: "[00:01.000]第一句\n[00:01.000]First".into(),
        track_offset_ms: 0,
        source_offset_ms: 0,
    });
    let (name, lyrics) = events.next().await;
    assert_eq!(name, "snapshot");
    assert_eq!(
        lyrics["lyrics"]["spl"],
        "[00:01.000]第一句\n[00:01.000]First"
    );

    observe(&hub, "a", false, 1_000);
    let (name, paused) = events.next().await;
    assert_eq!(name, "playback");
    assert_eq!(paused["playing"], false);
    assert_eq!(paused["revision"], lyrics["revision"]);
    assert!(paused.get("lyrics").is_none());

    hub.observe(None);
    let (name, stopped) = events.next().await;
    assert_eq!(name, "snapshot");
    assert_eq!(stopped["active"], false);
}

#[tokio::test]
async fn limits_streams_and_frees_them_when_clients_leave() {
    let (_hub, server) = start().await;
    let mut streams = Vec::new();
    for _ in 0..MAX_STREAMS {
        streams.push(Events::open(&server).await);
    }
    let (head, body) = response(&server, "/v1/events", TOKEN).await;
    assert!(head.starts_with("HTTP/1.1 429"));
    assert_eq!(body["error"], "too_many_connections");
    // 订阅占满时一次性读取不受影响
    assert!(response(&server, "/v1/current", TOKEN)
        .await
        .0
        .starts_with("HTTP/1.1 200"));

    streams.pop();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let mut stream = request(&server, "/v1/events", TOKEN).await;
            let mut status = [0u8; 12];
            stream.read_exact(&mut status).await.unwrap();
            if &status == b"HTTP/1.1 200" {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a stream slot is released");
}

#[tokio::test]
async fn silent_connections_cannot_exhaust_memory() {
    let (_hub, server) = start().await;
    let mut idle = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        idle.push(
            TcpStream::connect((Ipv4Addr::LOCALHOST, server.port))
                .await
                .unwrap(),
        );
    }
    let mut refused = TcpStream::connect((Ipv4Addr::LOCALHOST, server.port))
        .await
        .unwrap();
    let mut text = String::new();
    refused.read_to_string(&mut text).await.unwrap();
    assert!(text.starts_with("HTTP/1.1 503"), "{text}");
}

#[tokio::test]
async fn stopping_closes_every_stream() {
    let (_hub, server) = start().await;
    let port = server.port;
    let mut events = Events::open(&server).await;
    server.stop().await;
    assert!(events.closed().await);
    assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .is_err());
    // 同一端口马上可以再用
    Server::start(Arc::new(Hub::default()), port, TOKEN.into())
        .await
        .unwrap();
}
