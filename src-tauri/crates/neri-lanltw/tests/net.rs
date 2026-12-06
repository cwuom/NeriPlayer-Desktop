//! 回环上的网络层：握手前后的消息流、校时快速回包、房间销毁关闭码和媒体服务鉴权与分段

use std::sync::Arc;
use std::time::Duration;

use neri_lanltw::codec;
use neri_lanltw::model::LanMessage;
use neri_lanltw::net::media_server::{LanMediaServer, MediaBody};
use neri_lanltw::net::ws_client::{ClientEvent, LanWsClient};
use neri_lanltw::net::ws_server::{LanWsServer, ServerEvent};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

async fn next<T>(rx: &mut mpsc::UnboundedReceiver<T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("timed out")
        .expect("closed")
}

fn ntp_reply() -> neri_lanltw::net::ws_server::FastReply {
    Arc::new(|text: &str, received_at: f64| {
        let request = codec::decode(text).filter(|m| m.r#type == "NTP_REQUEST")?;
        codec::encode(&LanMessage {
            t0: request.t0,
            t1: Some(received_at),
            t2: Some(received_at),
            probe_group_id: request.probe_group_id,
            probe_group_index: request.probe_group_index,
            ..LanMessage::new("NTP_RESPONSE")
        })
        .ok()
    })
}

#[tokio::test]
async fn websocket_round_trip_answers_probes_and_reports_room_destroyed() {
    let (server_tx, mut server_rx) = mpsc::unbounded_channel();
    let server = LanWsServer::start(server_tx, ntp_reply()).await.unwrap();
    let (client_tx, mut client_rx) = mpsc::unbounded_channel();
    let hello = codec::encode(&LanMessage {
        name: Some("Desk".into()),
        ..LanMessage::new("HELLO")
    })
    .unwrap();
    let client = LanWsClient::connect(
        format!("ws://127.0.0.1:{}/ws", server.port()),
        hello,
        client_tx,
    );

    let ServerEvent::Text { peer, text, .. } = next(&mut server_rx).await else {
        panic!("expected hello")
    };
    assert_eq!(codec::decode(&text).unwrap().r#type, "HELLO");
    server.mark_joined(&peer);

    let probe = LanMessage {
        t0: Some(1.0),
        probe_group_id: Some(3),
        probe_group_index: Some(1),
        ..LanMessage::new("NTP_REQUEST")
    };
    assert!(client.send(codec::encode(&probe).unwrap()));
    let ClientEvent::Text { text, .. } = next(&mut client_rx).await else {
        panic!("expected response")
    };
    let response = codec::decode(&text).unwrap();
    assert_eq!(
        (
            response.r#type.as_str(),
            response.probe_group_id,
            response.probe_group_index
        ),
        ("NTP_RESPONSE", Some(3), Some(1))
    );

    server.send_to(
        &peer,
        codec::encode(&LanMessage::new("LIVENESS_PING")).unwrap(),
    );
    let ClientEvent::Text { text, .. } = next(&mut client_rx).await else {
        panic!("expected ping")
    };
    assert_eq!(codec::decode(&text).unwrap().r#type, "LIVENESS_PING");

    server.destroy_room();
    loop {
        match next(&mut client_rx).await {
            ClientEvent::RoomClosed => break,
            ClientEvent::Text { .. } => continue,
            ClientEvent::Failed => panic!("room destruction must not look like a network failure"),
        }
    }
    server.stop(Duration::from_millis(50)).await;
}

async fn http(port: u16, request: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response))
        .await
        .unwrap()
        .unwrap();
    String::from_utf8_lossy(&response).into_owned()
}

#[tokio::test]
async fn media_server_requires_member_token_and_serves_ranges() {
    let media = LanMediaServer::start().await.unwrap();
    let id = "0123abcd-0123-4567-89ab-0123456789ab";
    media.publish(
        id,
        "audio/mpeg",
        MediaBody::Bytes(Arc::new(b"0123456789".to_vec())),
    );
    let token = media.grant("member");

    let anonymous = http(
        media.port(),
        &format!("GET /media/{id} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert!(anonymous.starts_with("HTTP/1.1 401"), "{anonymous}");

    let ranged = http(
        media.port(),
        &format!("GET /media/{id} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nRange: bytes=2-5\r\nConnection: close\r\n\r\n"),
    )
    .await;
    assert!(ranged.starts_with("HTTP/1.1 206"), "{ranged}");
    assert!(ranged.contains("Content-Range: bytes 2-5/10"), "{ranged}");
    assert!(ranged.ends_with("2345"), "{ranged}");

    media.revoke("member");
    let revoked = http(media.port(), &format!("GET /media/{id} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n")).await;
    assert!(revoked.starts_with("HTTP/1.1 401"), "{revoked}");
    media.stop();
}

#[tokio::test]
async fn closing_a_silent_peer_frees_its_connection() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;

    let (server_tx, mut server_rx) = mpsc::unbounded_channel();
    let server = LanWsServer::start(server_tx, ntp_reply()).await.unwrap();
    let (mut socket, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}/ws", server.port()))
            .await
            .unwrap();
    socket.send(Message::Text("{}".into())).await.unwrap();
    let ServerEvent::Text { peer, .. } = next(&mut server_rx).await else {
        panic!("expected text")
    };

    // 对端从此既不读也不写，关闭帧得不到回应：服务端也必须回收这条连接
    server.disconnect(&peer);
    let ServerEvent::Closed { peer: closed } = next(&mut server_rx).await else {
        panic!("expected close")
    };
    assert_eq!(closed, peer);
    drop(socket);
}

/// 成员可能从系统广播里拿到 IPv6 地址：房间和媒体服务都要在同一端口同时接受 IPv4 和 IPv6
#[tokio::test]
async fn room_and_media_servers_accept_ipv4_and_ipv6_on_one_port() {
    let (server_tx, mut server_rx) = mpsc::unbounded_channel();
    let server = LanWsServer::start(server_tx, ntp_reply()).await.unwrap();
    let media = LanMediaServer::start().await.unwrap();
    // 代理的 TUN 等会让本机 IPv6 回环不通，这时只能验证 IPv4 一侧（双栈属性见 listen.rs 单测）
    let hosts: &[&str] = if ipv6_loopback_works() {
        &["127.0.0.1", "[::1]"]
    } else {
        eprintln!("IPv6 loopback unusable here, checking IPv4 only");
        &["127.0.0.1"]
    };
    for &host in hosts {
        let (client_tx, _client_rx) = mpsc::unbounded_channel();
        let hello = codec::encode(&LanMessage::new("HELLO")).unwrap();
        let client = LanWsClient::connect(
            format!("ws://{host}:{}/ws", server.port()),
            hello,
            client_tx,
        );
        // 上一轮连接关闭的事件可能先到
        let text = loop {
            if let ServerEvent::Text { text, .. } = next(&mut server_rx).await {
                break text;
            }
        };
        assert_eq!(codec::decode(&text).unwrap().r#type, "HELLO", "over {host}");
        drop(client);

        let address = host.trim_matches(['[', ']']);
        let mut stream = tokio::net::TcpStream::connect((address, media.port()))
            .await
            .unwrap_or_else(|error| panic!("media over {host}: {error}"));
        stream
            .write_all(b"GET /media/0123abcd-0123-4567-89ab-0123456789ab HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut response = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response))
            .await
            .unwrap()
            .unwrap();
        assert!(
            response.starts_with(b"HTTP/1.1 401"),
            "media over {host}: {}",
            String::from_utf8_lossy(&response)
        );
    }
    media.stop();
    server.stop(Duration::from_millis(50)).await;
}

fn ipv6_loopback_works() -> bool {
    let Ok(listener) = std::net::TcpListener::bind("[::1]:0") else {
        return false;
    };
    let Ok(address) = listener.local_addr() else {
        return false;
    };
    std::net::TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_ok()
}
