use futures_util::{SinkExt, StreamExt};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::sync::watch;
use tokio::sync::Mutex as TokioMutex;
use tokio_tungstenite::tungstenite::handshake::{client::generate_key, derive_accept_key};
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;
use uuid::Uuid;

use neri_common::events::SharedEventSink;

use super::protocol::LtSocketEnvelope;

const WS_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const WS_CLOSE_TIMEOUT: Duration = Duration::from_millis(500);
/// 单条消息和单帧的上限（对齐 Android ListenTogetherSocketCodec）；超过的连接按读错误断开重连
const WS_MAX_MESSAGE_BYTES: usize = 2 * 1024 * 1024;

fn socket_config() -> WebSocketConfig {
    WebSocketConfig {
        max_message_size: Some(WS_MAX_MESSAGE_BYTES),
        max_frame_size: Some(WS_MAX_MESSAGE_BYTES),
        ..Default::default()
    }
}

/// 解析服务端消息；失败时把原因交给前端，不能让一个字段不对的整条房态更新悄悄消失
/// （对齐 Android 把 lastError 设为 "Protocol: …"）
pub(crate) fn decode_envelope(text: &str) -> Result<LtSocketEnvelope, String> {
    serde_json::from_str::<LtSocketEnvelope>(text).map_err(|error| format!("Protocol: {error}"))
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct LtSocketMessage<'a> {
    connection_id: &'a str,
    #[serde(flatten)]
    envelope: &'a LtSocketEnvelope,
}

/// RFC 6455 客户端握手：宿主把这些头加在自己的 HTTP/1.1 请求上发出 Upgrade，
/// 一起听的长连接就和房间接口走同一套代理、DoH 与兜底路由（对齐 Android 用 sharedOkHttpClient 建 WebSocket）
pub struct LtWsHandshake {
    key: String,
}

impl Default for LtWsHandshake {
    fn default() -> Self {
        Self {
            key: generate_key(),
        }
    }
}

impl LtWsHandshake {
    pub fn headers(&self) -> [(&'static str, &str); 4] {
        [
            ("Connection", "Upgrade"),
            ("Upgrade", "websocket"),
            ("Sec-WebSocket-Version", "13"),
            ("Sec-WebSocket-Key", &self.key),
        ]
    }

    /// 服务端的 Sec-WebSocket-Accept 是否由本次的 key 算出
    pub fn accepts(&self, accept: &[u8]) -> bool {
        accept == accept_key(self.key.as_bytes()).as_bytes()
    }
}

/// 服务端按请求的 Sec-WebSocket-Key 应答的 Sec-WebSocket-Accept
pub fn accept_key(key: &[u8]) -> String {
    derive_accept_key(key)
}

/// WebSocket 客户端：管理与一起听服务器的连接
pub struct LtWsClient {
    tx: mpsc::UnboundedSender<String>,
    shutdown: watch::Sender<bool>,
    // 读写循环句柄都必须在 disconnect/Drop 时终止，否则 split 的任一半仍会
    // 持有底层 TcpStream，半开连接会把 socket FD 与 tokio task 留到进程退出（MK-01）
    read_handle: tokio::task::JoinHandle<()>,
    write_handle: tokio::task::JoinHandle<()>,
}

impl LtWsClient {
    /// 在已经完成 Upgrade 握手（见 [`LtWsHandshake`]）的连接上启动读写循环
    pub async fn from_upgraded<S>(stream: S, events: SharedEventSink) -> Self
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let ws_stream =
            WebSocketStream::from_raw_socket(stream, Role::Client, Some(socket_config())).await;

        let (mut ws_write, mut ws_read) = ws_stream.split();

        // 写通道：前端 -> WS
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        // 关闭信号
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        // 每条连接使用独立 ID，旧连接的异步收尾事件不能影响新连接
        let connection_id = Uuid::new_v4().to_string();

        let _ = events.emit(
            "lt:connected",
            serde_json::json!({ "connectionId": connection_id }),
        );

        // 写循环
        let handle_w = events.clone();
        let writer_connection_id = connection_id.clone();
        let mut writer_shutdown_rx = shutdown_rx.clone();
        let writer_shutdown = shutdown_tx.clone();
        let write_handle = tokio::spawn(async move {
            loop {
                tokio::select! {
                    msg = rx.recv() => {
                        match msg {
                            Some(text) => {
                                match tokio::time::timeout(
                                    WS_WRITE_TIMEOUT,
                                    ws_write.send(Message::Text(text)),
                                )
                                .await
                                {
                                    Ok(Ok(())) => {}
                                    Ok(Err(e)) => {
                                        log::error!(target: "lt-ws", "write error: {e}");
                                        break;
                                    }
                                    Err(_) => {
                                        log::error!(
                                            target: "lt-ws",
                                            "write timed out after {}s",
                                            WS_WRITE_TIMEOUT.as_secs(),
                                        );
                                        break;
                                    }
                                }
                            }
                            None => break,
                        }
                    }
                    changed = writer_shutdown_rx.changed() => {
                        if changed.is_err() || *writer_shutdown_rx.borrow() {
                            let _ = tokio::time::timeout(WS_CLOSE_TIMEOUT, ws_write.close()).await;
                        }
                        break;
                    }
                }
            }
            let _ = writer_shutdown.send(true);
            let _ = handle_w.emit(
                "lt:disconnected",
                serde_json::json!({
                    "connectionId": writer_connection_id,
                    "code": 1000,
                    "reason": "client_closed"
                }),
            );
        });

        // 读循环
        let handle_r = events.clone();
        let reader_connection_id = connection_id;
        let mut reader_shutdown_rx = shutdown_rx;
        let reader_shutdown = shutdown_tx.clone();
        let read_handle = tokio::spawn(async move {
            loop {
                let result = tokio::select! {
                    result = ws_read.next() => result,
                    changed = reader_shutdown_rx.changed() => {
                        if changed.is_err() || *reader_shutdown_rx.borrow() {
                            break;
                        }
                        continue;
                    }
                };
                let Some(result) = result else { break };
                match result {
                    Ok(Message::Text(text)) => {
                        // 解析为 envelope 并转发给前端
                        match decode_envelope(&text) {
                            Ok(envelope) => {
                                let _ = handle_r.emit(
                                    "lt:message",
                                    LtSocketMessage {
                                        connection_id: &reader_connection_id,
                                        envelope: &envelope,
                                    },
                                );
                            }
                            Err(message) => {
                                log::warn!(target: "lt-ws", "{message}");
                                let _ = handle_r.emit(
                                    "lt:protocol_error",
                                    serde_json::json!({
                                        "connectionId": reader_connection_id,
                                        "message": message,
                                    }),
                                );
                            }
                        }
                    }
                    Ok(Message::Close(frame)) => {
                        let (code, reason) = frame
                            .map(|f| (f.code.into(), f.reason.to_string()))
                            .unwrap_or((1000u16, "closed".to_string()));
                        let _ = handle_r.emit(
                            "lt:disconnected",
                            serde_json::json!({
                                "connectionId": reader_connection_id,
                                "code": code,
                                "reason": reason
                            }),
                        );
                        break;
                    }
                    Ok(Message::Ping(data)) => {
                        // tungstenite 自动回 pong，忽略
                        let _ = data;
                    }
                    Err(e) => {
                        let _ = handle_r.emit(
                            "lt:disconnected",
                            serde_json::json!({
                                "connectionId": reader_connection_id,
                                "code": 1006,
                                "reason": format!("read error: {e}")
                            }),
                        );
                        break;
                    }
                    _ => {}
                }
            }
            let _ = reader_shutdown.send(true);
        });

        Self {
            tx,
            shutdown: shutdown_tx,
            read_handle,
            write_handle,
        }
    }

    /// 发送事件到 WebSocket
    pub fn send(&self, json: &str) -> Result<(), String> {
        self.tx
            .send(json.to_string())
            .map_err(|e| format!("send failed: {e}"))
    }

    /// 发送 ping；旧版服务端不认识 np_ping 时用 legacy 退回普通 ping（对齐 Android）
    pub fn send_ping(&self, client_time_ms: Option<i64>, legacy: bool) -> Result<(), String> {
        let timestamp = client_time_ms.unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64
        });
        let kind = if legacy { "ping" } else { "np_ping" };
        let payload = format!(r#"{{"type":"{kind}","t":{timestamp}}}"#);
        self.send(&payload)
    }

    /// 断开连接
    pub async fn disconnect(&self) {
        // 先广播关闭信号，再终止两个循环，避免任一 half 在半开连接上悬挂
        let _ = self.shutdown.send(true);
        self.read_handle.abort();
        self.write_handle.abort();
    }
}

impl Drop for LtWsClient {
    fn drop(&mut self) {
        // 兜底：即便未显式 disconnect，销毁时也终止读写循环，防止 FD/任务泄漏
        let _ = self.shutdown.send(true);
        self.read_handle.abort();
        self.write_handle.abort();
    }
}

/// 全局 WS 客户端引用（存在 AppState 中）
pub type SharedWsClient = Arc<TokioMutex<Option<LtWsClient>>>;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn unreadable_messages_are_reported_instead_of_dropped_silently() {
        assert!(decode_envelope(r#"{"type":"pong"}"#).is_ok());
        for broken in [
            "not json",
            r#"{"state":{}}"#,
            r#"{"type":"room_state_updated","state":{"version":"x"}}"#,
        ] {
            let error = decode_envelope(broken).expect_err(broken);
            assert!(error.starts_with("Protocol: "), "{error}");
        }
        let config = socket_config();
        assert_eq!(config.max_message_size, Some(2 * 1024 * 1024));
        assert_eq!(config.max_frame_size, Some(2 * 1024 * 1024));
    }

    #[derive(Default)]
    struct Recorder(std::sync::Mutex<Vec<(String, serde_json::Value)>>);

    impl neri_common::events::EventSink for Recorder {
        fn emit_json(&self, event: &str, payload: serde_json::Value) {
            self.0.lock().unwrap().push((event.to_owned(), payload));
        }
    }

    #[test]
    fn handshake_headers_carry_a_key_that_only_its_own_accept_value_matches() {
        let handshake = LtWsHandshake::default();
        let headers = handshake.headers();
        let key = headers
            .iter()
            .find(|(name, _)| *name == "Sec-WebSocket-Key")
            .map(|(_, value)| *value)
            .unwrap();
        assert!(handshake.accepts(accept_key(key.as_bytes()).as_bytes()));
        assert!(!handshake.accepts(accept_key(b"another key").as_bytes()));
        assert_ne!(key, LtWsHandshake::default().key);
        // RFC 6455 第 1.3 节的示例
        assert_eq!(
            accept_key(b"dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[tokio::test]
    async fn an_upgraded_stream_carries_room_messages_both_ways() {
        let (client_side, server_side) = tokio::io::duplex(64 * 1024);
        let recorder = Arc::new(Recorder::default());
        let client = LtWsClient::from_upgraded(client_side, recorder.clone()).await;
        let mut server = WebSocketStream::from_raw_socket(server_side, Role::Server, None).await;

        server
            .send(Message::Text(
                r#"{"type":"np_pong","t":1,"nowMs":2}"#.into(),
            ))
            .await
            .unwrap();
        client.send_ping(Some(42), false).unwrap();
        let sent = tokio::time::timeout(Duration::from_secs(5), server.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(sent, Message::Text(r#"{"type":"np_ping","t":42}"#.into()));

        tokio::time::timeout(Duration::from_secs(5), async {
            while !recorder
                .0
                .lock()
                .unwrap()
                .iter()
                .any(|(event, _)| event == "lt:message")
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let events = recorder.0.lock().unwrap();
        assert_eq!(events[0].0, "lt:connected");
        let (_, message) = events
            .iter()
            .find(|(event, _)| event == "lt:message")
            .unwrap();
        assert_eq!(message["type"], "np_pong");
        assert_eq!(message["connectionId"], events[0].1["connectionId"]);
    }

    #[test]
    fn connection_identity_is_added_only_to_local_socket_messages() {
        let envelope: LtSocketEnvelope = serde_json::from_value(json!({
            "type": "np_pong",
            "t": 123,
            "nowMs": 456
        }))
        .unwrap();
        let payload = serde_json::to_value(LtSocketMessage {
            connection_id: "connection-1",
            envelope: &envelope,
        })
        .unwrap();

        assert_eq!(payload["connectionId"], "connection-1");
        assert_eq!(payload["type"], "np_pong");
        assert_eq!(payload["t"], 123);
        assert!(serde_json::to_value(envelope)
            .unwrap()
            .get("connectionId")
            .is_none());
    }
}
