//! 只绑本机回环地址的 HTTP 服务：`/v1/current` 返回一次快照，`/v1/events` 保持连接推送变化

use std::io;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, JoinSet};

use crate::hub::{Hub, Version};
use crate::protocol::ErrorBody;
use crate::request::{self, Endpoint, Rejection};

const MAX_CONNECTIONS: usize = 32;
const MAX_STREAMS: usize = 8;
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT: Duration = Duration::from_secs(15);
/// 关连接前最多等对端这么久，让它先读完应答
const LINGER: Duration = Duration::from_millis(500);
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

struct Shared {
    hub: Arc<Hub>,
    port: u16,
    token: String,
    streams: Semaphore,
}

/// 运行中的服务。停止或释放后立即不再监听，已有连接一并断开
pub(crate) struct Server {
    accept: JoinHandle<()>,
    #[cfg(test)]
    port: u16,
}

impl Server {
    pub async fn start(hub: Arc<Hub>, port: u16, token: String) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Shared {
            hub,
            port,
            token,
            streams: Semaphore::new(MAX_STREAMS),
        });
        Ok(Self {
            accept: tokio::spawn(accept_loop(listener, shared)),
            #[cfg(test)]
            port,
        })
    }

    /// 等监听套接字真正关掉再返回，同一端口才能马上重新绑定
    pub async fn stop(mut self) {
        self.accept.abort();
        let _ = (&mut self.accept).await;
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

async fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    // 接受循环被中止时 JoinSet 随之释放，所有连接一起断开
    let mut connections = JoinSet::new();
    let mut failing = false;
    loop {
        let mut stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(error) => {
                // 文件描述符用完时每次重试都会失败，一轮只记一条
                if !std::mem::replace(&mut failing, true) {
                    log::warn!(target: "lyrics-api", "accept failed, retrying: {error}");
                }
                tokio::time::sleep(ACCEPT_RETRY).await;
                continue;
            }
        };
        failing = false;
        while connections.try_join_next().is_some() {}
        if connections.len() >= MAX_CONNECTIONS {
            // 名额已满时不再等它发请求；新连接的发送缓冲是空的，说明原因不会耽误接下一条
            let refusal = rejection_bytes(&request::BUSY);
            let _ = tokio::time::timeout(ACCEPT_RETRY, stream.write_all(&refusal)).await;
            continue;
        }
        connections.spawn(handle(stream, Arc::clone(&shared)));
    }
}

async fn handle(mut stream: TcpStream, shared: Arc<Shared>) {
    // 逐条小事件不该等 Nagle 合并
    let _ = stream.set_nodelay(true);
    let Some(request) = request::read(&mut stream, shared.port, &shared.token).await else {
        return;
    };
    let served = match request {
        Ok(Endpoint::Current) => current(&mut stream, &shared.hub).await,
        Ok(Endpoint::Events) => match shared.streams.try_acquire() {
            Ok(_permit) => events(&mut stream, &shared.hub).await,
            Err(_) => send(&mut stream, &rejection_bytes(&request::TOO_MANY)).await,
        },
        Err(rejection) => send(&mut stream, &rejection_bytes(&rejection)).await,
    };
    if served.is_ok() {
        finish(stream).await;
    }
}

async fn current(stream: &mut TcpStream, hub: &Hub) -> io::Result<()> {
    let (_, body) = hub.snapshot()?;
    send(stream, &json_response(200, "OK", None, body.as_bytes())).await
}

async fn events(stream: &mut TcpStream, hub: &Hub) -> io::Result<()> {
    let mut version = hub.subscribe();
    version.mark_unchanged();
    let (mut sent, body) = hub.snapshot()?;
    let opening = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: text/event-stream; charset=utf-8\r\n\
         Cache-Control: no-cache, no-store\r\n\
         {SAFETY_HEADERS}\
         Connection: close\r\n\r\n\
         retry: 3000\n\n{}",
        event("snapshot", &hub.event_id(sent), &body)
    );
    send(stream, opening.as_bytes()).await?;

    let mut discarded = [0u8; 256];
    loop {
        tokio::select! {
            changed = version.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
                // 写得慢的客户端错过的中间状态直接跳过，每次都取最新的
                if let Some((now, frame)) = next_event(hub, sent)? {
                    send(stream, frame.as_bytes()).await?;
                    sent = now;
                }
            }
            () = tokio::time::sleep(HEARTBEAT) => send(stream, b": heartbeat\n\n").await?,
            read = stream.read(&mut discarded) => {
                if read? == 0 {
                    return Ok(());
                }
            }
        }
    }
}

fn next_event(hub: &Hub, sent: Version) -> serde_json::Result<Option<(Version, String)>> {
    if hub.version().revision == sent.revision {
        match hub.playback_event()? {
            // 取内容前又换了歌时，这条轻量事件对不上客户端手里的快照
            Some((now, body)) if now.revision == sent.revision => {
                return Ok(
                    (now != sent).then(|| (now, event("playback", &hub.event_id(now), &body)))
                );
            }
            _ => {}
        }
    }
    let (now, body) = hub.snapshot()?;
    Ok((now != sent).then(|| (now, event("snapshot", &hub.event_id(now), &body))))
}

/// JSON 里的换行都已转义，一条事件只占一行 data
fn event(name: &str, id: &str, body: &str) -> String {
    format!("event: {name}\nid: {id}\ndata: {body}\n\n")
}

/// 不返回 CORS 头，网页脚本读不到内容
const SAFETY_HEADERS: &str = "X-Content-Type-Options: nosniff\r\nVary: Authorization\r\n";

fn json_response(status: u16, reason: &str, header: Option<(&str, &str)>, body: &[u8]) -> Vec<u8> {
    let extra = header.map_or_else(String::new, |(name, value)| format!("{name}: {value}\r\n"));
    let mut response = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: application/json; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         {SAFETY_HEADERS}{extra}\
         Connection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend_from_slice(body);
    response
}

fn rejection_bytes(rejection: &Rejection) -> Vec<u8> {
    let body = serde_json::to_vec(&ErrorBody {
        error: rejection.code,
        message: rejection.message,
    })
    .unwrap_or_default();
    json_response(rejection.status, rejection.reason, rejection.header, &body)
}

/// 对端停止读取时写入不能无限等待
async fn send(stream: &mut TcpStream, bytes: &[u8]) -> io::Result<()> {
    tokio::time::timeout(WRITE_TIMEOUT, stream.write_all(bytes))
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "slow client"))?
}

/// 请求带了没读的内容时直接关闭会复位连接，对端可能收不到刚发出的应答
async fn finish(mut stream: TcpStream) {
    if stream.shutdown().await.is_err() {
        return;
    }
    let mut discarded = [0u8; 1024];
    let _ = tokio::time::timeout(LINGER, async {
        while matches!(stream.read(&mut discarded).await, Ok(read) if read > 0) {}
    })
    .await;
}

#[cfg(test)]
mod tests;
