//! 主控的 WebSocket 服务端（对齐 Android LanWebSocketServer）：只管连接、限速、积压和关闭，
//! 握手与房间语义由上层处理。校时请求在读循环里直接回包，接收时刻不受房间队列影响

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

use super::clock::now_ms;

pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
pub const ROOM_DESTROYED_CLOSE_CODE: u16 = 4000;
const MAX_SOCKETS: usize = 20;
const MAX_MESSAGES_PER_SECOND: u32 = 100;
const HANDSHAKE_TIMEOUT_MS: f64 = 5_000.0;
const SLOW_PEER_MS: f64 = 2_000.0;
const BACKLOG_BYTES: usize = 256 * 1024;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum ServerEvent {
    Text {
        peer: String,
        text: String,
        received_at: f64,
    },
    Closed {
        peer: String,
    },
}

/// 校时请求的快速回包：参数是原文、接收时刻，返回要立即写回的文本
pub type FastReply = Arc<dyn Fn(&str, f64) -> Option<String> + Send + Sync>;

enum Outgoing {
    Text(String),
    Close(u16, &'static str),
}

struct Peer {
    tx: mpsc::UnboundedSender<Outgoing>,
    queued: Arc<AtomicUsize>,
    connected_at: f64,
    joined: bool,
    backlog_since: Option<f64>,
}

#[derive(Default)]
struct Shared {
    peers: HashMap<String, Peer>,
    /// 含仍在升级握手的连接，连接上限和销毁回收都以它为准
    tasks: Vec<tokio::task::AbortHandle>,
}

pub struct LanWsServer {
    port: u16,
    shared: Arc<Mutex<Shared>>,
    stopped: Arc<AtomicBool>,
    accept: tokio::task::JoinHandle<()>,
}

fn socket_config() -> WebSocketConfig {
    WebSocketConfig {
        max_message_size: Some(MAX_MESSAGE_BYTES),
        max_frame_size: Some(MAX_MESSAGE_BYTES),
        ..Default::default()
    }
}

impl LanWsServer {
    pub async fn start(
        events: mpsc::UnboundedSender<ServerEvent>,
        fast_reply: FastReply,
    ) -> std::io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], 0))).await?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Mutex::new(Shared::default()));
        let stopped = Arc::new(AtomicBool::new(false));
        let accept_shared = Arc::clone(&shared);
        let accept_stopped = Arc::clone(&stopped);
        let accept = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                if accept_stopped.load(Ordering::Acquire) {
                    break;
                }
                let mut shared = accept_shared.lock();
                shared.tasks.retain(|task| !task.is_finished());
                if shared.tasks.len() >= MAX_SOCKETS {
                    drop(stream);
                    continue;
                }
                let _ = stream.set_nodelay(true);
                let task = tokio::spawn(serve(
                    stream,
                    Arc::clone(&accept_shared),
                    events.clone(),
                    Arc::clone(&fast_reply),
                ));
                shared.tasks.push(task.abort_handle());
            }
        });
        Ok(Self {
            port,
            shared,
            stopped,
            accept,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// 握手通过后才计入房间；之后不再受握手超时约束
    pub fn mark_joined(&self, peer: &str) {
        if let Some(entry) = self.shared.lock().peers.get_mut(peer) {
            entry.joined = true;
        }
    }

    pub fn send_to(&self, peer: &str, text: String) {
        let mut shared = self.shared.lock();
        let Some(entry) = shared.peers.get_mut(peer) else {
            return;
        };
        let now = now_ms();
        if entry.queued.load(Ordering::Acquire) > BACKLOG_BYTES {
            let since = *entry.backlog_since.get_or_insert(now);
            if now - since > SLOW_PEER_MS {
                let _ = entry.tx.send(Outgoing::Close(1008, "Slow peer"));
                return;
            }
        } else {
            entry.backlog_since = None;
        }
        entry.queued.fetch_add(text.len(), Ordering::AcqRel);
        let _ = entry.tx.send(Outgoing::Text(text));
    }

    pub fn disconnect(&self, peer: &str) {
        if let Some(entry) = self.shared.lock().peers.get(peer) {
            let _ = entry.tx.send(Outgoing::Close(1008, "Session closed"));
        }
    }

    /// 成员要找的房间已经不在了（房间号不符），与销毁房间同样处理，对端不再重连
    pub fn reject_room(&self, peer: &str) {
        if let Some(entry) = self.shared.lock().peers.get(peer) {
            let _ = entry.tx.send(Outgoing::Close(
                ROOM_DESTROYED_CLOSE_CODE,
                "Room no longer available",
            ));
        }
    }

    /// 主控主动结束房间：成员收到 4000 后直接退出，不再重连
    pub fn destroy_room(&self) {
        for entry in self.shared.lock().peers.values() {
            let _ = entry
                .tx
                .send(Outgoing::Close(ROOM_DESTROYED_CLOSE_CODE, "Room destroyed"));
        }
    }

    pub fn expire_handshakes(&self) {
        let now = now_ms();
        for entry in self.shared.lock().peers.values() {
            if !entry.joined && now - entry.connected_at > HANDSHAKE_TIMEOUT_MS {
                let _ = entry.tx.send(Outgoing::Close(1008, "Handshake timeout"));
            }
        }
    }

    pub async fn stop(&self, grace: Duration) {
        self.stopped.store(true, Ordering::Release);
        self.accept.abort();
        tokio::time::sleep(grace).await;
        // 关闭帧发不出去的连接（对端不读）在宽限期后直接回收
        let mut shared = self.shared.lock();
        shared.peers.clear();
        for task in shared.tasks.drain(..) {
            task.abort();
        }
    }
}

async fn serve(
    stream: TcpStream,
    shared: Arc<Mutex<Shared>>,
    events: mpsc::UnboundedSender<ServerEvent>,
    fast_reply: FastReply,
) {
    let Ok(Ok(socket)) = tokio::time::timeout(
        Duration::from_secs(5),
        tokio_tungstenite::accept_async_with_config(stream, Some(socket_config())),
    )
    .await
    else {
        return;
    };
    let peer = Uuid::new_v4().to_string();
    let (tx, mut rx) = mpsc::unbounded_channel::<Outgoing>();
    let queued = Arc::new(AtomicUsize::new(0));
    shared.lock().peers.insert(
        peer.clone(),
        Peer {
            tx: tx.clone(),
            queued: Arc::clone(&queued),
            connected_at: now_ms(),
            joined: false,
            backlog_since: None,
        },
    );
    let (mut write, mut read) = socket.split();
    let writer_queued = Arc::clone(&queued);
    let mut writer = tokio::spawn(async move {
        while let Some(next) = rx.recv().await {
            match next {
                Outgoing::Text(text) => {
                    let len = text.len();
                    let sent =
                        tokio::time::timeout(WRITE_TIMEOUT, write.send(Message::Text(text))).await;
                    writer_queued.fetch_sub(len, Ordering::AcqRel);
                    if !matches!(sent, Ok(Ok(()))) {
                        break;
                    }
                }
                Outgoing::Close(code, reason) => {
                    let frame = CloseFrame {
                        code: CloseCode::from(code),
                        reason: reason.into(),
                    };
                    let _ = tokio::time::timeout(
                        Duration::from_millis(1_500),
                        write.send(Message::Close(Some(frame))),
                    )
                    .await;
                    break;
                }
            }
        }
        let _ = tokio::time::timeout(Duration::from_millis(1_500), write.close()).await;
    });

    let read_loop = async {
        let mut window_start = now_ms();
        let mut count = 0u32;
        while let Some(Ok(message)) = read.next().await {
            let received_at = now_ms();
            let text = match message {
                Message::Text(text) => text,
                Message::Close(_) => break,
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
                Message::Binary(_) => {
                    let _ = tx.send(Outgoing::Close(1008, "Invalid message"));
                    break;
                }
            };
            if received_at - window_start >= 1_000.0 {
                window_start = received_at;
                count = 0;
            }
            count += 1;
            if count > MAX_MESSAGES_PER_SECOND {
                let _ = tx.send(Outgoing::Close(1008, "Rate limit"));
                break;
            }
            if let Some(reply) = fast_reply(&text, received_at) {
                queued.fetch_add(reply.len(), Ordering::AcqRel);
                let _ = tx.send(Outgoing::Text(reply));
            }
            if events
                .send(ServerEvent::Text {
                    peer: peer.clone(),
                    text,
                    received_at,
                })
                .is_err()
            {
                break;
            }
        }
    };
    // 写端退出（关闭帧已发或写超时）后对端可能既不回关闭也不再发消息：
    // 读端随之结束，连接不再占着名额
    let writer_done = tokio::select! {
        () = read_loop => false,
        _ = &mut writer => true,
    };
    shared.lock().peers.remove(&peer);
    drop(tx);
    if !writer_done {
        let _ = tokio::time::timeout(Duration::from_secs(5), writer).await;
    }
    let _ = events.send(ServerEvent::Closed { peer });
}
