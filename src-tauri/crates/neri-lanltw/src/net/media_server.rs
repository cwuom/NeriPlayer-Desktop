//! 会话内的媒体 HTTP 服务（对齐 Android LanMediaServer）：只服务登记过的资源，
//! 每个请求用成员令牌鉴权，支持单段 Range。路径和凭据只在主控本机，成员只拿到随机媒体 ID

use std::collections::HashMap;
use std::io::SeekFrom;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use uuid::Uuid;

use super::spool::Spool;

const HEADER_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_HEADER_BYTES: usize = 8 * 1024;
const MAX_CONNECTIONS: usize = 24;
const MAX_STREAMS_PER_MEMBER: usize = 2;
const CHUNK_BYTES: usize = 64 * 1024;

#[derive(Clone)]
pub enum MediaBody {
    File { path: PathBuf, len: u64 },
    Bytes(Arc<Vec<u8>>),
    Spool(Arc<Spool>),
}

#[derive(Clone)]
struct Resource {
    mime: String,
    body: MediaBody,
    ranges: bool,
}

#[derive(Default)]
struct Grant {
    peer: String,
    streams: usize,
}

#[derive(Default)]
struct Registry {
    resources: HashMap<String, Resource>,
    grants: HashMap<String, Grant>,
    connections: usize,
}

pub struct LanMediaServer {
    port: u16,
    registry: Arc<Mutex<Registry>>,
    stopped: Arc<AtomicBool>,
    accept: tokio::task::JoinHandle<()>,
}

impl LanMediaServer {
    pub async fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], 0))).await?;
        let port = listener.local_addr()?.port();
        let registry = Arc::new(Mutex::new(Registry::default()));
        let stopped = Arc::new(AtomicBool::new(false));
        let accept_registry = Arc::clone(&registry);
        let accept_stopped = Arc::clone(&stopped);
        let accept = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                if accept_stopped.load(Ordering::Acquire) {
                    break;
                }
                let admitted = {
                    let mut registry = accept_registry.lock();
                    let ok = registry.connections < MAX_CONNECTIONS;
                    if ok {
                        registry.connections += 1;
                    }
                    ok
                };
                let registry = Arc::clone(&accept_registry);
                let stopped = Arc::clone(&accept_stopped);
                tokio::spawn(async move {
                    let mut stream = stream;
                    if admitted {
                        let served = serve(&mut stream, &registry, &stopped).await;
                        registry.lock().connections -= 1;
                        if served.is_err() {
                            // 中继中断时直接复位连接：未知长度的响应若正常关闭，成员会把截断数据当成完整文件
                            #[allow(deprecated)]
                            let _ = stream.set_linger(Some(Duration::ZERO));
                            return;
                        }
                    } else {
                        let _ = write_status(
                            &mut stream,
                            503,
                            "Service Unavailable",
                            &[("Retry-After", "1")],
                        )
                        .await;
                    }
                    let _ = stream.shutdown().await;
                });
            }
        });
        Ok(Self {
            port,
            registry,
            stopped,
            accept,
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// 为成员签发媒体令牌；同一成员重新入房时旧令牌作废
    pub fn grant(&self, peer: &str) -> String {
        let token = Uuid::new_v4().to_string();
        let mut registry = self.registry.lock();
        registry.grants.retain(|_, grant| grant.peer != peer);
        registry.grants.insert(
            token.clone(),
            Grant {
                peer: peer.to_string(),
                streams: 0,
            },
        );
        token
    }

    pub fn revoke(&self, peer: &str) {
        self.registry
            .lock()
            .grants
            .retain(|_, grant| grant.peer != peer);
    }

    pub fn publish(&self, id: &str, mime: &str, body: MediaBody) {
        let ranges = !matches!(body, MediaBody::Bytes(_)) || mime.starts_with("audio/");
        self.registry.lock().resources.insert(
            id.to_string(),
            Resource {
                mime: mime.to_string(),
                body,
                ranges,
            },
        );
    }

    pub fn retire(&self, id: &str) {
        if let Some(resource) = self.registry.lock().resources.remove(id) {
            if let MediaBody::Spool(spool) = resource.body {
                spool.abort();
            }
        }
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.accept.abort();
        let mut registry = self.registry.lock();
        for (_, resource) in registry.resources.drain() {
            if let MediaBody::Spool(spool) = resource.body {
                spool.abort();
            }
        }
        registry.grants.clear();
    }
}

impl Drop for LanMediaServer {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Request {
    allowed: bool,
    head: bool,
    id: String,
    token: Option<String>,
    range: Option<(Option<u64>, Option<u64>)>,
    if_range: bool,
}

/// 请求头必须在总时限内收齐，慢速对端不能在鉴权前长期占着连接名额
async fn read_request(stream: &mut TcpStream) -> Option<Request> {
    tokio::time::timeout(HEADER_TIMEOUT, read_request_head(stream))
        .await
        .ok()
        .flatten()
}

/// 对端停止读取时写入不能无限等待
async fn send(stream: &mut TcpStream, bytes: &[u8]) -> std::io::Result<()> {
    tokio::time::timeout(WRITE_TIMEOUT, stream.write_all(bytes))
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "slow member"))?
}

async fn read_request_head(stream: &mut TcpStream) -> Option<Request> {
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
        if buffer.len() > MAX_HEADER_BYTES {
            return None;
        }
    }
    parse_request(&String::from_utf8_lossy(&buffer))
}

fn parse_request(text: &str) -> Option<Request> {
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?;
    let path = first.next()?;
    let head = match method {
        "GET" => false,
        "HEAD" => true,
        _ => {
            return Some(Request {
                allowed: false,
                head: false,
                id: String::new(),
                token: None,
                range: None,
                if_range: false,
            })
        }
    };
    let id = path.strip_prefix("/media/").unwrap_or_default().to_string();
    let mut token = None;
    let mut range = None;
    let mut if_range = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "authorization"
                if value.len() > 7
                    && value
                        .get(..7)
                        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("bearer ")) =>
            {
                token = Some(value[7..].to_string());
            }
            "range" => range = parse_range(value),
            "if-range" => if_range = true,
            _ => {}
        }
    }
    Some(Request {
        allowed: true,
        head,
        id,
        token,
        range,
        if_range,
    })
}

pub(crate) fn parse_range(value: &str) -> Option<(Option<u64>, Option<u64>)> {
    let spec = value
        .strip_prefix("bytes=")
        .or_else(|| value.strip_prefix("Bytes="))?;
    let (first, last) = spec.split_once('-')?;
    if first
        .chars()
        .chain(last.chars())
        .any(|c| !c.is_ascii_digit())
    {
        return None;
    }
    let start = if first.is_empty() {
        None
    } else {
        Some(first.parse().ok()?)
    };
    let end = if last.is_empty() {
        None
    } else {
        Some(last.parse().ok()?)
    };
    match (start, end) {
        (None, None) => None,
        (Some(start), Some(end)) if start > end => None,
        pair => Some(pair),
    }
}

/// 按总长解析出闭区间；后缀形式取最后 N 字节
pub(crate) fn resolve_range(range: (Option<u64>, Option<u64>), total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let (start, end) = match range {
        (Some(start), end) => (start, end.unwrap_or(u64::MAX).min(total - 1)),
        (None, Some(suffix)) => (total.saturating_sub(suffix), total - 1),
        (None, None) => return None,
    };
    (start <= end).then_some((start, end))
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase() || c == '-')
}

async fn serve(
    stream: &mut TcpStream,
    registry: &Arc<Mutex<Registry>>,
    stopped: &AtomicBool,
) -> std::io::Result<()> {
    let Some(request) = read_request(stream).await else {
        return Ok(());
    };
    if !request.allowed {
        return write_status(stream, 405, "Method Not Allowed", &[]).await;
    }
    if !valid_id(&request.id) {
        return write_status(stream, 404, "Not Found", &[]).await;
    }
    let Some(token) = request.token.clone() else {
        return write_status(
            stream,
            401,
            "Unauthorized",
            &[("WWW-Authenticate", "Bearer")],
        )
        .await;
    };
    // 判定在锁内完成、写回在锁外进行，持锁跨 await 会让连接任务不能跨线程调度
    let admitted = {
        let mut registry = registry.lock();
        match registry.resources.get(&request.id).cloned() {
            _ if !registry.grants.contains_key(&token) => Err(401),
            None => Err(404),
            Some(resource) => {
                let grant = registry.grants.get_mut(&token).expect("checked above");
                if request.head {
                    Ok(resource)
                } else if grant.streams >= MAX_STREAMS_PER_MEMBER {
                    Err(503)
                } else {
                    grant.streams += 1;
                    Ok(resource)
                }
            }
        }
    };
    let resource = match admitted {
        Ok(resource) => resource,
        Err(401) => {
            return write_status(
                stream,
                401,
                "Unauthorized",
                &[("WWW-Authenticate", "Bearer")],
            )
            .await
        }
        Err(404) => return write_status(stream, 404, "Not Found", &[]).await,
        Err(_) => {
            return write_status(stream, 503, "Service Unavailable", &[("Retry-After", "1")]).await
        }
    };
    let result = respond(stream, &request, &resource, registry, &token, stopped).await;
    if !request.head {
        if let Some(grant) = registry.lock().grants.get_mut(&token) {
            grant.streams = grant.streams.saturating_sub(1);
        }
    }
    result
}

async fn respond(
    stream: &mut TcpStream,
    request: &Request,
    resource: &Resource,
    registry: &Arc<Mutex<Registry>>,
    token: &str,
    stopped: &AtomicBool,
) -> std::io::Result<()> {
    let total = match &resource.body {
        MediaBody::File { len, .. } => Some(*len),
        MediaBody::Bytes(bytes) => Some(bytes.len() as u64),
        MediaBody::Spool(spool) => spool.total_len().await,
    };
    let accept_ranges = if resource.ranges {
        Some(("Accept-Ranges", "bytes"))
    } else {
        None
    };
    let requested = if resource.ranges && !request.if_range {
        request.range
    } else {
        None
    };
    let (status, start, end) = match (requested, total) {
        (Some(range), Some(total)) => match resolve_range(range, total) {
            Some((start, end)) => (206, start, Some(end)),
            None => {
                let content_range = format!("bytes */{total}");
                return write_status(
                    stream,
                    416,
                    "Range Not Satisfiable",
                    &[("Content-Range", content_range.as_str())],
                )
                .await;
            }
        },
        // 未知长度的流跳转必须从头顺序读，交给成员按完整响应处理
        (_, Some(total)) => (200, 0, total.checked_sub(1)),
        (_, None) => (200, 0, None),
    };
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {}\r\nCache-Control: no-store\r\nConnection: close\r\n",
        if status == 206 { "Partial Content" } else { "OK" },
        resource.mime
    );
    if let Some((name, value)) = accept_ranges {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some(end) = end {
        head.push_str(&format!("Content-Length: {}\r\n", end + 1 - start));
        if status == 206 {
            head.push_str(&format!(
                "Content-Range: bytes {start}-{end}/{}\r\n",
                total.unwrap_or(end + 1)
            ));
        }
    } else if total == Some(0) {
        head.push_str("Content-Length: 0\r\n");
    }
    head.push_str("\r\n");
    send(stream, head.as_bytes()).await?;
    if request.head || total == Some(0) {
        return Ok(());
    }
    let alive = || !stopped.load(Ordering::Acquire) && registry.lock().grants.contains_key(token);
    match &resource.body {
        MediaBody::Bytes(bytes) => {
            let end = end.unwrap_or(0) as usize;
            send(stream, &bytes[start as usize..=end]).await?;
        }
        MediaBody::File { path, .. } => {
            let mut file = tokio::fs::File::open(path).await?;
            file.seek(SeekFrom::Start(start)).await?;
            let mut left = end.map(|end| end + 1 - start).unwrap_or(0);
            let mut buffer = vec![0u8; CHUNK_BYTES];
            while left > 0 && alive() {
                let want = buffer.len().min(left as usize);
                let read = file.read(&mut buffer[..want]).await?;
                if read == 0 {
                    break;
                }
                send(stream, &buffer[..read]).await?;
                left -= read as u64;
            }
        }
        MediaBody::Spool(spool) => {
            let limit = end.map(|end| end + 1);
            let mut position = start;
            let mut buffer = vec![0u8; CHUNK_BYTES];
            loop {
                if !alive() {
                    break;
                }
                if limit.is_some_and(|limit| position >= limit) {
                    break;
                }
                let want = limit
                    .map(|limit| (limit - position).min(CHUNK_BYTES as u64) as usize)
                    .unwrap_or(CHUNK_BYTES);
                let read = spool.read_at(position, &mut buffer[..want]).await?;
                if read == 0 {
                    break;
                }
                send(stream, &buffer[..read]).await?;
                position += read as u64;
            }
        }
    }
    stream.flush().await
}

async fn write_status(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    headers: &[(&str, &str)],
) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {code} {reason}\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nConnection: close\r\n");
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!("Content-Length: {}\r\n\r\n{reason}", reason.len()));
    send(stream, head.as_bytes()).await?;
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_follow_android_rules() {
        assert_eq!(parse_range("bytes=10-"), Some((Some(10), None)));
        assert_eq!(parse_range("bytes=-500"), Some((None, Some(500))));
        assert_eq!(parse_range("bytes=5-1"), None);
        assert_eq!(parse_range("bytes=-"), None);
        assert_eq!(parse_range("bytes=1-2,4-5"), None);
        assert_eq!(resolve_range((Some(10), None), 100), Some((10, 99)));
        assert_eq!(resolve_range((Some(10), Some(500)), 100), Some((10, 99)));
        assert_eq!(resolve_range((None, Some(500)), 100), Some((0, 99)));
        assert_eq!(resolve_range((Some(100), None), 100), None);
    }

    #[test]
    fn media_ids_must_be_lowercase_uuids() {
        assert!(valid_id("0f8fad5b-d9cb-469f-a165-70867728950e"));
        assert!(!valid_id("0F8FAD5B-D9CB-469F-A165-70867728950E"));
        assert!(!valid_id("../../etc/passwd"));
    }
}
