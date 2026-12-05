//! 成员到主控的 WebSocket 连接（对齐 Android LanWebSocketClient）。主控自己也经回环连接走同一条路径

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::Message;

use super::clock::now_ms;
use super::ws_server::{MAX_MESSAGE_BYTES, ROOM_DESTROYED_CLOSE_CODE};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// 主控不再读取时发送缓冲会被填满，写入不能无限等待，否则既收不到消息也无法离房
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_QUEUED: usize = 256;

#[derive(Debug)]
pub enum ClientEvent {
    Text {
        text: String,
        received_at: f64,
    },
    /// 连接意外中断，上层按重连策略处理
    Failed,
    /// 主控销毁了房间（关闭码 4000），不再重连
    RoomClosed,
}

/// 释放全部发送端后写循环先发关闭帧再退出，因此不在 Drop 里中止任务
pub struct LanWsClient {
    tx: mpsc::Sender<String>,
}

impl LanWsClient {
    /// 连接成功后先发 HELLO；连接失败通过事件通道上报，调用方不必区分同步错误
    pub fn connect(url: String, hello: String, events: mpsc::UnboundedSender<ClientEvent>) -> Self {
        let (tx, mut rx) = mpsc::channel::<String>(MAX_QUEUED);
        tokio::spawn(async move {
            let config = WebSocketConfig {
                max_message_size: Some(MAX_MESSAGE_BYTES),
                max_frame_size: Some(MAX_MESSAGE_BYTES),
                ..Default::default()
            };
            let connected = tokio::time::timeout(
                CONNECT_TIMEOUT,
                tokio_tungstenite::connect_async_with_config(url.as_str(), Some(config), true),
            )
            .await;
            let Ok(Ok((socket, _))) = connected else {
                let _ = events.send(ClientEvent::Failed);
                return;
            };
            let (mut write, mut read) = socket.split();
            let sent = tokio::time::timeout(WRITE_TIMEOUT, write.send(Message::Text(hello))).await;
            if !matches!(sent, Ok(Ok(()))) {
                let _ = events.send(ClientEvent::Failed);
                return;
            }
            let outcome = loop {
                tokio::select! {
                    outgoing = rx.recv() => {
                        let Some(text) = outgoing else {
                            let frame = CloseFrame { code: CloseCode::Normal, reason: "Leave".into() };
                            let _ = tokio::time::timeout(Duration::from_millis(500), write.send(Message::Close(Some(frame)))).await;
                            break None;
                        };
                        let sent = tokio::time::timeout(WRITE_TIMEOUT, write.send(Message::Text(text))).await;
                        if !matches!(sent, Ok(Ok(()))) {
                            break Some(ClientEvent::Failed);
                        }
                    }
                    incoming = read.next() => {
                        let received_at = now_ms();
                        match incoming {
                            Some(Ok(Message::Text(text))) => {
                                if events.send(ClientEvent::Text { text, received_at }).is_err() {
                                    break None;
                                }
                            }
                            Some(Ok(Message::Close(frame))) => {
                                let destroyed = frame.is_some_and(|frame| u16::from(frame.code) == ROOM_DESTROYED_CLOSE_CODE);
                                break Some(if destroyed { ClientEvent::RoomClosed } else { ClientEvent::Failed });
                            }
                            Some(Ok(_)) => {}
                            Some(Err(_)) | None => break Some(ClientEvent::Failed),
                        }
                    }
                }
            };
            if let Some(event) = outcome {
                let _ = events.send(event);
            }
        });
        Self { tx }
    }

    /// 队列分片发送器复用同一条连接
    pub fn sender(&self) -> mpsc::Sender<String> {
        self.tx.clone()
    }

    /// 发送队列积压过多说明连接已经不可用，返回 false 让上层按断线处理
    pub fn send(&self, text: String) -> bool {
        self.tx.try_send(text).is_ok()
    }
}
