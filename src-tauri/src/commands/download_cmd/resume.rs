//! 同一下载任务内的断点续传（对齐 Android AudioDownloadTransferPolicy 的续传校验）
//!
//! 重试或刷新直链后，上一次已写入的前缀先比资源（主机、路径、非易变参数），再要强 ETag 或同一媒体版本的
//! googlevideo 签名直链才接着写；对不上就删掉从头下，绝不把不同版本的数据拼在一起。
//! 强 ETag 只在同一资源内有效，跳转到别的目标时同样从头下

use std::path::{Path, PathBuf};

use neri_common::error::{AppError, AppResult};
use neri_platform::api::subsonic::resource::{self, public_location};
use parking_lot::Mutex;
use reqwest::header::{ACCEPT_ENCODING, CONTENT_RANGE, ETAG, IF_RANGE, LAST_MODIFIED, RANGE};
use reqwest::StatusCode;

use super::{parallel_range, recovery};

/// 上一次尝试留下的已落盘前缀
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Checkpoint {
    pub part: PathBuf,
    pub bytes: u64,
    pub url: String,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub total: Option<u64>,
    /// 整文件响应实际来自的地址（跟随跳转后）；分块下载靠签名直链校验，不记
    pub served_from: Option<String>,
}

/// 一次下载任务各次尝试之间交接工作文件；任务结束时没被接走的一律删掉
#[derive(Default)]
pub(super) struct ResumeSlot(Mutex<Option<Checkpoint>>);

impl ResumeSlot {
    pub fn peek(&self) -> Option<Checkpoint> {
        self.0.lock().clone()
    }

    pub fn take(&self) -> Option<Checkpoint> {
        self.0.lock().take()
    }

    /// 存下失败时的前缀。换个独立文件名：两次尝试之间本任务不占保留标记，
    /// 别的同名下载可能拿到同一个 `.part`
    pub fn keep(&self, mut checkpoint: Checkpoint) {
        let parked = checkpoint
            .part
            .with_extension(format!("{}.part", uuid::Uuid::new_v4().simple()));
        if std::fs::rename(&checkpoint.part, &parked).is_err() {
            let _ = std::fs::remove_file(&checkpoint.part);
            return;
        }
        checkpoint.part = parked;
        if let Some(previous) = self.0.lock().replace(checkpoint) {
            let _ = std::fs::remove_file(previous.part);
        }
    }
}

impl Drop for ResumeSlot {
    fn drop(&mut self) {
        if let Some(checkpoint) = self.0.get_mut().take() {
            let _ = std::fs::remove_file(checkpoint.part);
        }
    }
}

/// 失败后已写入的前缀值不值得留：链路类错误和直链被拒都能续，416 与完整性错误说明版本对不上
pub(super) fn keeps_prefix_after(error: &AppError) -> bool {
    match error {
        AppError::Network(_) => true,
        AppError::Api(message) => !message.starts_with("HTTP 416"),
        AppError::Other(message) => {
            message.starts_with("Download stalled:")
                || message.starts_with(recovery::RANGE_INTERRUPTED)
        }
        _ => false,
    }
}

/// 以后还能不能校验这个前缀：没有强 ETag 又不是签名直链的，留着也续不上
pub(super) fn has_validator(checkpoint: &Checkpoint) -> bool {
    checkpoint.etag.as_deref().is_some_and(is_strong_etag)
        || parallel_range::signed_googlevideo_total(&checkpoint.url)
            .is_some_and(|total| checkpoint.total == Some(total))
}

/// 记录的前缀能接到这个地址上时返回可续传的字节数
pub(super) fn resumable_bytes(checkpoint: &Checkpoint, url: &str) -> Option<u64> {
    if checkpoint.bytes == 0 || !same_resource(&checkpoint.url, url) {
        return None;
    }
    let validated = checkpoint.etag.as_deref().is_some_and(is_strong_etag)
        || same_signed_googlevideo_version(checkpoint, url);
    let within_total = checkpoint
        .total
        .is_none_or(|total| checkpoint.bytes <= total);
    (validated && within_total).then_some(checkpoint.bytes)
}

fn is_strong_etag(value: &str) -> bool {
    let value = value.trim();
    value.len() >= 2
        && !value.to_ascii_lowercase().starts_with("w/")
        && value.starts_with('"')
        && value.ends_with('"')
}

/// ETag 只校验同一资源的表示，不能证明不同地址的内容相同；签名类参数换了不算换资源
fn same_resource(recorded: &str, current: &str) -> bool {
    recorded.trim() == current.trim()
        || resource_key(recorded).is_some_and(|key| Some(key) == resource_key(current))
}

fn resource_key(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw.trim()).ok()?;
    let host = url.host_str()?.to_ascii_lowercase();
    let volatile: &[&str] = if host == "googlevideo.com" || host.ends_with(".googlevideo.com") {
        &[
            "alr",
            "expire",
            "expires",
            "lsig",
            "n",
            "sig",
            "signature",
            "sp",
            "st",
            "token",
        ]
    } else if ["bilivideo.com", "bilivideo.cn", "mountaintoys.cn"]
        .iter()
        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
    {
        &["deadline", "upsig", "wstime", "wssecret", "token"]
    } else {
        &[]
    };
    let mut query = url
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|part| {
            let key = part
                .split('=')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase();
            !key.is_empty() && !volatile.contains(&key.as_str())
        })
        .collect::<Vec<_>>();
    query.sort_unstable();
    let port = url
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    Some(format!(
        "{}://{host}{port}{}?{}",
        url.scheme(),
        url.path(),
        query.join("&")
    ))
}

/// googlevideo 响应不带 ETag，但签名直链的 itag、lmt、clen 钉住了媒体版本和长度
fn same_signed_googlevideo_version(checkpoint: &Checkpoint, url: &str) -> bool {
    let Some(total) = parallel_range::signed_googlevideo_total(url) else {
        return false;
    };
    parallel_range::signed_googlevideo_total(&checkpoint.url) == Some(total)
        && checkpoint.total == Some(total)
        && ["itag", "lmt", "clen"]
            .iter()
            .all(|key| query_value(&checkpoint.url, key) == query_value(url, key))
}

pub(super) fn query_value(raw: &str, name: &str) -> Option<String> {
    url::Url::parse(raw)
        .ok()?
        .query_pairs()
        .find(|(key, value)| key == name && !value.is_empty())
        .map(|(_, value)| value.into_owned())
}

/// 整文件直链的第一个响应
pub(super) enum DirectStart {
    Fresh(reqwest::Response),
    Append {
        response: reqwest::Response,
        offset: u64,
        total: u64,
    },
    /// 416 且恰好停在末尾：前缀已经是完整文件
    Complete {
        offset: u64,
    },
}

impl DirectStart {
    pub fn offset(&self) -> u64 {
        match self {
            Self::Fresh(_) => 0,
            Self::Append { offset, .. } | Self::Complete { offset } => *offset,
        }
    }

    pub fn response(&self) -> Option<&reqwest::Response> {
        match self {
            Self::Fresh(response) | Self::Append { response, .. } => Some(response),
            Self::Complete { .. } => None,
        }
    }

    /// 完整文件的长度
    pub fn total(&self) -> Option<u64> {
        match self {
            Self::Fresh(response) => response.content_length(),
            Self::Append { total, .. } => Some(*total),
            Self::Complete { offset } => Some(*offset),
        }
    }

    pub fn into_response(self) -> Option<reqwest::Response> {
        match self {
            Self::Fresh(response) | Self::Append { response, .. } => Some(response),
            Self::Complete { .. } => None,
        }
    }

    /// 跟随跳转后实际给出内容的地址，留给下一次续传核对
    pub fn served_from(&self) -> Option<String> {
        self.response()
            .map(|response| public_location(response.url()))
    }
}

pub(super) async fn start_direct(
    client: &reqwest::Client,
    url: &str,
    referer: &str,
    user_agent: &str,
    resume: Option<&Checkpoint>,
) -> AppResult<DirectStart> {
    let Some((checkpoint, offset)) =
        resume.and_then(|checkpoint| Some((checkpoint, resumable_bytes(checkpoint, url)?)))
    else {
        return Ok(DirectStart::Fresh(
            recovery::request(client, url, referer, user_agent).await?,
        ));
    };
    let etag = checkpoint
        .etag
        .as_deref()
        .filter(|etag| is_strong_etag(etag));
    let response = resource::get(client, url, |request| {
        let request = request
            .header("Referer", referer)
            .header("User-Agent", user_agent)
            .header(RANGE, format!("bytes={offset}-"))
            .header(ACCEPT_ENCODING, "identity");
        match etag {
            Some(etag) => request.header(IF_RANGE, etag.trim()),
            None => request,
        }
    })
    .await?;
    let content_range = response
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let expected_total = |total: u64| checkpoint.total.is_none_or(|known| known == total);
    // 同一入口可能跳到另一个目标，两边的 ETag 和总长碰巧一样也不是同一份文件
    let same_target = checkpoint
        .served_from
        .as_deref()
        .is_some_and(|recorded| same_resource(recorded, &public_location(response.url())));
    match response.status() {
        StatusCode::PARTIAL_CONTENT => {
            if let Some((start, end, total)) = content_range
                .as_deref()
                .and_then(parallel_range::parse_content_range)
            {
                // 单响应续传只读这一个响应：节点只给了中间一段时剩下的拿不到，按整文件重下
                if same_target && start == offset && end + 1 == total && expected_total(total) {
                    return Ok(DirectStart::Append {
                        response,
                        offset,
                        total,
                    });
                }
            }
        }
        StatusCode::RANGE_NOT_SATISFIABLE => {
            let total = content_range
                .as_deref()
                .and_then(|value| value.trim().strip_prefix("bytes */"))
                .and_then(|total| total.parse::<u64>().ok());
            if same_target && total == Some(offset) && expected_total(offset) {
                return Ok(DirectStart::Complete { offset });
            }
        }
        // If-Range 对不上或服务端不认 Range：整份重写
        status if status.is_success() => return Ok(DirectStart::Fresh(response)),
        status => return Err(AppError::Api(format!("HTTP {status}"))),
    }
    // 续传响应和记录对不上，前缀不可信，按整文件重下
    Ok(DirectStart::Fresh(
        recovery::request(client, url, referer, user_agent).await?,
    ))
}

/// 响应里能留作续传校验的头
pub(super) fn validators(response: &reqwest::Response) -> (Option<String>, Option<String>) {
    let header = |name| {
        response
            .headers()
            .get(name)
            .and_then(|value: &reqwest::header::HeaderValue| value.to_str().ok())
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    };
    (header(ETAG), header(LAST_MODIFIED))
}

/// 传输失败后把已写入的前缀刷盘交给下一次尝试；返回是否留下了它
pub(super) async fn keep_after_failure(
    slot: &ResumeSlot,
    error: &AppError,
    file: Option<tokio::fs::File>,
    checkpoint: Checkpoint,
) -> bool {
    use tokio::io::AsyncWriteExt;
    let Some(mut file) = file else {
        return false;
    };
    if checkpoint.bytes == 0
        || !keeps_prefix_after(error)
        || !has_validator(&checkpoint)
        || file.flush().await.is_err()
        || file.sync_data().await.is_err()
    {
        return false;
    }
    drop(file);
    slot.keep(checkpoint);
    true
}

/// 打开本次尝试的工作文件：要续传就接过上一次的前缀，否则删掉它从头写。
/// 从 slot 取走前缀到交给调用方之间不能有等待点：任务在那里被取消的话，接管的文件既不在 slot 里也没登记给调用方
pub(super) async fn open_part(
    slot: &ResumeSlot,
    part: &Path,
    offset: u64,
) -> AppResult<tokio::fs::File> {
    let previous = slot.take();
    if offset == 0 {
        if let Some(previous) = previous {
            let _ = std::fs::remove_file(previous.part);
        }
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(part)?;
        return Ok(tokio::fs::File::from_std(file));
    }
    let parked = previous.map(|previous| previous.part);
    let adopted = (|| -> std::io::Result<std::fs::File> {
        use std::io::Seek;
        let parked = parked
            .as_deref()
            .ok_or_else(|| std::io::Error::other("no recorded prefix"))?;
        if parked != part {
            std::fs::rename(parked, part)?;
        }
        let mut file = std::fs::OpenOptions::new().write(true).open(part)?;
        if file.metadata()?.len() < offset {
            return Err(std::io::Error::other(
                "recorded prefix is shorter than expected",
            ));
        }
        // 只认记录里已刷盘的长度，后面没落盘的尾巴丢掉
        file.set_len(offset)?;
        file.seek(std::io::SeekFrom::Start(offset))?;
        Ok(file)
    })();
    let file = adopted.map_err(|error| {
        for path in parked.iter().map(PathBuf::as_path).chain([part]) {
            let _ = std::fs::remove_file(path);
        }
        AppError::Other(format!("{} {error}", recovery::RANGE_INTERRUPTED))
    })?;
    Ok(tokio::fs::File::from_std(file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn checkpoint(url: &str, etag: Option<&str>, total: Option<u64>) -> Checkpoint {
        Checkpoint {
            part: PathBuf::from("song.m4a.part"),
            bytes: 2_048,
            url: url.into(),
            etag: etag.map(str::to_owned),
            last_modified: None,
            total,
            served_from: Some(url.into()),
        }
    }

    #[test]
    fn matching_strong_etags_never_authorize_joining_different_resources() {
        let original = checkpoint(
            "https://cdn.example/audio.m4a?quality=high",
            Some("\"1\""),
            Some(4_096),
        );
        for url in [
            "https://cdn.example/other.m4a?quality=high",
            "https://other.example/audio.m4a?quality=high",
            "https://cdn.example/audio.m4a?quality=low",
        ] {
            assert_eq!(resumable_bytes(&original, url), None, "{url}");
        }
        assert_eq!(
            resumable_bytes(&original, "https://cdn.example/audio.m4a?quality=high"),
            Some(2_048)
        );
    }

    #[test]
    fn unknown_hosts_cannot_treat_generic_token_query_as_renewable_authentication() {
        let original = checkpoint(
            "https://library.example/audio?token=song-a",
            Some("\"1\""),
            None,
        );
        assert_eq!(
            resumable_bytes(&original, "https://library.example/audio?token=song-b"),
            None
        );
    }

    #[test]
    fn known_signed_urls_keep_the_same_resource_on_credential_renewal() {
        let original =
            "https://rr1.googlevideo.com/videoplayback?id=track&itag=140&expire=1&sig=old";
        assert!(same_resource(
            original,
            "https://rr1.googlevideo.com/videoplayback?sig=new&itag=140&id=track&expire=2"
        ));
        assert!(!same_resource(
            original,
            "https://rr1.googlevideo.com/videoplayback?sig=new&itag=251&id=track&expire=2"
        ));
        // 重新解析常换节点主机，资源键不同就不续，哪怕 itag/lmt/clen 都一样
        assert!(!same_resource(
            original,
            "https://rr5---sn-x.googlevideo.com/videoplayback?id=track&itag=140&expire=2&sig=new"
        ));
        assert!(same_resource(
            "https://upos-sz.bilivideo.com/a.m4s?deadline=1&upsig=a&id=7",
            "https://upos-sz.bilivideo.com/a.m4s?id=7&deadline=2&upsig=b"
        ));
    }

    #[test]
    fn signed_googlevideo_prefix_resumes_only_for_the_same_media_version_and_length() {
        let renewed =
            "https://rr1.googlevideo.com/videoplayback?id=track&itag=140&lmt=17&clen=4500&sig=new";
        let recorded = checkpoint(
            "https://rr1.googlevideo.com/videoplayback?id=track&itag=140&lmt=17&clen=4500&sig=old",
            None,
            Some(4_500),
        );
        assert_eq!(resumable_bytes(&recorded, renewed), Some(2_048));
        assert!(has_validator(&recorded));
        for url in [
            renewed.replace("lmt=17", "lmt=18"),
            renewed.replace("itag=140", "itag=251"),
            renewed.replace("&lmt=17", ""),
        ] {
            assert_eq!(resumable_bytes(&recorded, &url), None, "{url}");
        }
        let wrong_length = Checkpoint {
            total: Some(4_499),
            ..recorded.clone()
        };
        assert_eq!(resumable_bytes(&wrong_length, renewed), None);
        let oversized = Checkpoint {
            bytes: 4_501,
            ..recorded
        };
        assert_eq!(resumable_bytes(&oversized, renewed), None);
        let plain = checkpoint("https://cdn.example/audio.m4a", None, Some(10));
        assert!(!has_validator(&plain));
        assert_eq!(
            resumable_bytes(&plain, "https://cdn.example/audio.m4a"),
            None
        );
        let weak = checkpoint("https://cdn.example/audio.m4a", Some("W/\"1\""), None);
        assert_eq!(
            resumable_bytes(&weak, "https://cdn.example/audio.m4a"),
            None
        );
    }

    #[test]
    fn a_retry_on_the_same_signed_link_resumes_but_a_re_resolved_link_starts_over() {
        let resolved = "https://rr3---sn-a.googlevideo.com/videoplayback?expire=1&ei=first&id=o-A&itag=140&source=youtube&mime=audio%2Fmp4&ns=a&mt=1700000000&clen=4500&lmt=17&c=WEB_REMIX&sig=s1&lsig=l1&pot=p1";
        let recorded = checkpoint(resolved, None, Some(4_500));
        assert_eq!(resumable_bytes(&recorded, resolved), Some(2_048));
        // 重新解析出的直链换了节点和 ei、mt、ns，和 Android 一样不拿它接旧前缀，所以中断后先原样重试
        let re_resolved = "https://rr5---sn-b.googlevideo.com/videoplayback?expire=2&ei=second&id=o-A&itag=140&source=youtube&mime=audio%2Fmp4&ns=b&mt=1700000100&clen=4500&lmt=17&c=WEB_REMIX&sig=s2&lsig=l2&pot=p1";
        assert_eq!(resumable_bytes(&recorded, re_resolved), None);
    }

    #[test]
    fn only_transient_failures_and_rejections_keep_the_written_prefix() {
        assert!(keeps_prefix_after(&AppError::Api(
            "HTTP 403 Forbidden".into()
        )));
        assert!(keeps_prefix_after(&AppError::Api("HTTP 503".into())));
        assert!(keeps_prefix_after(&AppError::Other(
            "Download stalled: no data received for 30s".into()
        )));
        assert!(keeps_prefix_after(&AppError::Other(format!(
            "{} short body",
            recovery::RANGE_INTERRUPTED
        ))));
        assert!(!keeps_prefix_after(&AppError::Api(
            "HTTP 416 Range Not Satisfiable".into()
        )));
        assert!(!keeps_prefix_after(&AppError::Other(format!(
            "{} total mismatch",
            recovery::RANGE_INTEGRITY
        ))));
        assert!(!keeps_prefix_after(&AppError::Other(
            "Download cancelled".into()
        )));
        assert!(!keeps_prefix_after(&AppError::Audio(
            "Download MD5 mismatch".into()
        )));
    }

    /// 每个请求带的 (Range, If-Range)
    type SeenHeaders = Arc<Mutex<Vec<(Option<String>, Option<String>)>>>;

    #[derive(Clone, Default)]
    struct ServerOptions {
        /// 每个 206 最多给这么多字节，模拟给区间封顶的 CDN
        range_cap: Option<usize>,
        /// 入口 `/audio.flac` 先 302 到这个路径
        redirect_to: Option<Arc<Mutex<String>>>,
    }

    fn spawn_etag_server(body: Vec<u8>, etag: Arc<Mutex<String>>) -> (String, SeenHeaders) {
        spawn_etag_server_with(body, etag, ServerOptions::default())
    }

    /// 整文件下载的假 CDN：带强 ETag，认 `Range: bytes=N-` 和 If-Range；第一次整文件响应传到一半断开
    fn spawn_etag_server_with(
        body: Vec<u8>,
        etag: Arc<Mutex<String>>,
        options: ServerOptions,
    ) -> (String, SeenHeaders) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/audio.flac", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        std::thread::spawn(move || {
            let mut truncated_once = false;
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut request = Vec::new();
                let mut chunk = [0u8; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => request.extend_from_slice(&chunk[..read]),
                    }
                }
                let text = String::from_utf8_lossy(&request).to_string();
                let path = text.split_whitespace().nth(1).unwrap_or("/").to_owned();
                if let Some(target) = options
                    .redirect_to
                    .as_ref()
                    .filter(|_| path == "/audio.flac")
                {
                    let response = format!(
                        "HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        target.lock()
                    );
                    let _ = stream.write_all(response.as_bytes());
                    continue;
                }
                let header = |name: &str| {
                    text.lines().find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case(name)
                            .then(|| value.trim().to_owned())
                    })
                };
                let (range, if_range) = (header("range"), header("if-range"));
                seen.lock().push((range.clone(), if_range.clone()));
                let current = etag.lock().clone();
                let total = body.len();
                let offset = range
                    .as_deref()
                    .and_then(|range| range.strip_prefix("bytes="))
                    .and_then(|range| range.strip_suffix('-'))
                    .and_then(|start| start.parse::<usize>().ok())
                    .filter(|_| if_range.as_deref() == Some(current.as_str()));
                let response = match offset {
                    Some(offset) if offset >= total => format!(
                        "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                    .into_bytes(),
                    Some(offset) => {
                        let end = total.min(offset.saturating_add(options.range_cap.unwrap_or(total)));
                        let mut response = format!(
                            "HTTP/1.1 206 Partial Content\r\nETag: {current}\r\nContent-Range: bytes {offset}-{}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            end - 1,
                            end - offset
                        )
                        .into_bytes();
                        response.extend_from_slice(&body[offset..end]);
                        response
                    }
                    None => {
                        let mut response = format!(
                            "HTTP/1.1 200 OK\r\nETag: {current}\r\nContent-Type: audio/flac\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                        )
                        .into_bytes();
                        let sent = if truncated_once { total } else { total / 2 };
                        truncated_once = true;
                        response.extend_from_slice(&body[..sent]);
                        response
                    }
                };
                let _ = stream.write_all(&response);
            }
        });
        (url, requests)
    }

    /// 走一次整文件传输：返回写入的字节数，中途断开时按续传规则把前缀交给 slot
    async fn transfer_once(
        slot: &ResumeSlot,
        client: &reqwest::Client,
        url: &str,
        part: &Path,
    ) -> AppResult<(u64, &'static str)> {
        use futures_util::StreamExt;
        use tokio::io::AsyncWriteExt;
        let previous = slot.peek();
        let start = start_direct(client, url, "fixture", "fixture", previous.as_ref()).await?;
        let kind = match &start {
            DirectStart::Fresh(_) => "fresh",
            DirectStart::Append { .. } => "append",
            DirectStart::Complete { .. } => "complete",
        };
        let (etag, last_modified) = start.response().map(validators).unwrap_or_default();
        let served_from = start.served_from();
        let (offset, total) = (start.offset(), start.total());
        let mut file = open_part(slot, part, offset).await?;
        let mut written = offset;
        let mut stream = start.into_response().map(reqwest::Response::bytes_stream);
        while let Some(chunk) = match stream.as_mut() {
            Some(stream) => stream.next().await,
            None => None,
        } {
            match chunk {
                Ok(chunk) => {
                    file.write_all(&chunk).await?;
                    written += chunk.len() as u64;
                }
                Err(error) => {
                    let error = AppError::Network(error.without_url());
                    let checkpoint = Checkpoint {
                        part: part.to_path_buf(),
                        bytes: written,
                        url: url.into(),
                        etag,
                        last_modified,
                        total,
                        served_from,
                    };
                    assert!(keep_after_failure(slot, &error, Some(file), checkpoint).await);
                    return Err(error);
                }
            }
        }
        file.flush().await?;
        Ok((written, kind))
    }

    #[tokio::test]
    async fn direct_retry_appends_after_the_kept_prefix_while_the_strong_etag_matches() {
        let body = (0..64 * 1024)
            .map(|index| (index % 239) as u8)
            .collect::<Vec<_>>();
        let etag = Arc::new(Mutex::new("\"v1\"".to_string()));
        let (url, requests) = spawn_etag_server(body.clone(), Arc::clone(&etag));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let root = tempfile::tempdir().unwrap();
        let slot = ResumeSlot::default();

        let first = root.path().join("audio.flac.part");
        assert!(transfer_once(&slot, &client, &url, &first).await.is_err());
        let kept = slot.peek().unwrap();
        assert_eq!(kept.bytes, 32 * 1024);
        assert_eq!(kept.etag.as_deref(), Some("\"v1\""));

        // 重试时保留名可能换了，前缀跟着搬过去
        let second = root.path().join("audio (2).flac.part");
        let (written, kind) = transfer_once(&slot, &client, &url, &second).await.unwrap();
        assert_eq!((written, kind), (body.len() as u64, "append"));
        assert!(std::fs::read(&second).unwrap() == body);
        assert_eq!(
            requests.lock()[1],
            (Some("bytes=32768-".into()), Some("\"v1\"".into()))
        );

        // 前缀已经是完整文件：416 且停在末尾就直接收尾
        slot.keep(Checkpoint {
            part: second.clone(),
            bytes: body.len() as u64,
            url: url.clone(),
            etag: Some("\"v1\"".into()),
            last_modified: None,
            total: Some(body.len() as u64),
            served_from: Some(url.clone()),
        });
        let (written, kind) = transfer_once(&slot, &client, &url, &second).await.unwrap();
        assert_eq!((written, kind), (body.len() as u64, "complete"));
        assert!(std::fs::read(&second).unwrap() == body);
    }

    #[tokio::test]
    async fn direct_retry_rewrites_from_scratch_when_the_etag_changed() {
        let body = (0..64 * 1024)
            .map(|index| (index % 233) as u8)
            .collect::<Vec<_>>();
        let etag = Arc::new(Mutex::new("\"v1\"".to_string()));
        let (url, requests) = spawn_etag_server(body.clone(), Arc::clone(&etag));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let root = tempfile::tempdir().unwrap();
        let slot = ResumeSlot::default();
        let part = root.path().join("audio.flac.part");
        assert!(transfer_once(&slot, &client, &url, &part).await.is_err());
        let parked = slot.peek().unwrap().part;

        *etag.lock() = "\"v2\"".into();
        let (written, kind) = transfer_once(&slot, &client, &url, &part).await.unwrap();
        assert_eq!((written, kind), (body.len() as u64, "fresh"));
        assert!(std::fs::read(&part).unwrap() == body);
        assert!(!parked.exists(), "版本变了，旧前缀要删掉");
        assert_eq!(requests.lock()[1].1.as_deref(), Some("\"v1\""));
    }

    #[tokio::test]
    async fn a_resume_answered_with_only_part_of_the_rest_restarts_the_whole_file() {
        let body = (0..64 * 1024)
            .map(|index| (index % 229) as u8)
            .collect::<Vec<_>>();
        let etag = Arc::new(Mutex::new("\"v1\"".to_string()));
        let (url, requests) = spawn_etag_server_with(
            body.clone(),
            etag,
            ServerOptions {
                range_cap: Some(1024),
                ..ServerOptions::default()
            },
        );
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let root = tempfile::tempdir().unwrap();
        let slot = ResumeSlot::default();
        let part = root.path().join("audio.flac.part");
        assert!(transfer_once(&slot, &client, &url, &part).await.is_err());
        let parked = slot.peek().unwrap().part;
        // 节点只给了 32768-33791：只追加这一段会在整文件长度上判成不完整并删掉前缀
        let (written, kind) = transfer_once(&slot, &client, &url, &part).await.unwrap();
        assert_eq!((written, kind), (body.len() as u64, "fresh"));
        assert!(std::fs::read(&part).unwrap() == body);
        assert!(!parked.exists());
        assert_eq!(requests.lock()[1].0.as_deref(), Some("bytes=32768-"));
        assert_eq!(requests.lock()[2].0, None);
    }

    #[tokio::test]
    async fn a_resume_redirected_to_another_target_starts_over_even_with_the_same_etag() {
        let body = (0..64 * 1024)
            .map(|index| (index % 227) as u8)
            .collect::<Vec<_>>();
        let target = Arc::new(Mutex::new("/a.flac".to_string()));
        let (url, _) = spawn_etag_server_with(
            body.clone(),
            Arc::new(Mutex::new("\"same\"".to_string())),
            ServerOptions {
                redirect_to: Some(Arc::clone(&target)),
                ..ServerOptions::default()
            },
        );
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let root = tempfile::tempdir().unwrap();

        // 入口还跳到同一个目标：照常续传
        let slot = ResumeSlot::default();
        let part = root.path().join("same.flac.part");
        assert!(transfer_once(&slot, &client, &url, &part).await.is_err());
        assert!(slot
            .peek()
            .unwrap()
            .served_from
            .unwrap()
            .ends_with("/a.flac"));
        let (written, kind) = transfer_once(&slot, &client, &url, &part).await.unwrap();
        assert_eq!((written, kind), (body.len() as u64, "append"));
        assert!(std::fs::read(&part).unwrap() == body);

        // 入口改跳 /b：ETag 和总长碰巧一样也不能把 /b 的后半截拼到 /a 的前缀上
        let slot = ResumeSlot::default();
        let part = root.path().join("moved.flac.part");
        slot.keep(Checkpoint {
            part: {
                std::fs::write(&part, &body[..1024]).unwrap();
                part.clone()
            },
            bytes: 1024,
            url: url.clone(),
            etag: Some("\"same\"".into()),
            last_modified: None,
            total: Some(body.len() as u64),
            served_from: Some(url.replace("/audio.flac", "/a.flac")),
        });
        let parked = slot.peek().unwrap().part;
        *target.lock() = "/b.flac".into();
        let (written, kind) = transfer_once(&slot, &client, &url, &part).await.unwrap();
        assert_eq!((written, kind), (body.len() as u64, "fresh"));
        assert!(std::fs::read(&part).unwrap() == body);
        assert!(!parked.exists());
    }

    #[test]
    fn adopting_a_prefix_never_yields_before_the_caller_owns_the_file() {
        use futures_util::FutureExt;
        let root = tempfile::tempdir().unwrap();
        let part = root.path().join("song.m4a.part");
        std::fs::write(&part, b"0123456789").unwrap();
        let slot = ResumeSlot::default();
        slot.keep(Checkpoint {
            part: part.clone(),
            bytes: 6,
            url: "https://cdn.example/a.flac".into(),
            etag: Some("\"v1\"".into()),
            last_modified: None,
            total: Some(10),
            served_from: None,
        });
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        // 取消只会发生在等待点上：接管前缀一次轮询就完成，就不会留下 slot 和调用方都不认领的文件
        let file = runtime.block_on(async {
            open_part(&slot, &part, 6)
                .now_or_never()
                .expect("adopting a prefix must not wait")
                .unwrap()
        });
        let mut file = file.try_into_std().unwrap();
        std::io::Write::write_all(&mut file, b"X").unwrap();
        drop(file);
        assert_eq!(std::fs::read(&part).unwrap(), b"012345X");
    }

    #[tokio::test]
    async fn a_prefix_shorter_than_its_record_is_dropped_instead_of_resumed() {
        let root = tempfile::tempdir().unwrap();
        let part = root.path().join("song.m4a.part");
        std::fs::write(&part, b"012345").unwrap();
        let slot = ResumeSlot::default();
        slot.keep(Checkpoint {
            part: part.clone(),
            bytes: 10,
            url: "https://cdn.example/a.flac".into(),
            etag: Some("\"v1\"".into()),
            last_modified: None,
            total: Some(20),
            served_from: None,
        });
        let parked = slot.peek().unwrap().part;
        let error = open_part(&slot, &part, 10).await.unwrap_err();
        assert!(error.to_string().contains(recovery::RANGE_INTERRUPTED));
        assert_eq!(recovery::retry(&error), recovery::Retry::Refresh);
        assert!(!parked.exists() && !part.exists());
        assert!(slot.peek().is_none());
    }

    #[test]
    fn slot_hands_the_prefix_to_the_next_attempt_and_deletes_what_nobody_took() {
        let root = tempfile::tempdir().unwrap();
        let part = root.path().join("song.m4a.part");
        std::fs::write(&part, b"0123456789").unwrap();
        let slot = ResumeSlot::default();
        slot.keep(Checkpoint {
            part: part.clone(),
            bytes: 6,
            url: "https://cdn.example/a.flac".into(),
            etag: Some("\"v1\"".into()),
            last_modified: None,
            total: Some(10),
            served_from: None,
        });
        assert!(!part.exists(), "两次尝试之间前缀改用独立文件名");
        let parked = slot.peek().unwrap().part;
        assert!(parked.is_file());

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let file = open_part(&slot, &part, 6).await.unwrap();
            drop(file);
        });
        assert_eq!(
            std::fs::read(&part).unwrap(),
            b"012345",
            "没落盘的尾巴要截掉"
        );
        assert!(!parked.exists());

        let leftover = root.path().join("other.m4a.part");
        std::fs::write(&leftover, b"abc").unwrap();
        slot.keep(Checkpoint {
            part: leftover,
            bytes: 3,
            url: "https://cdn.example/b.flac".into(),
            etag: Some("\"v1\"".into()),
            last_modified: None,
            total: None,
            served_from: None,
        });
        let parked = slot.peek().unwrap().part;
        drop(slot);
        assert!(!parked.exists(), "任务结束时没被接走的前缀要删掉");
    }
}
