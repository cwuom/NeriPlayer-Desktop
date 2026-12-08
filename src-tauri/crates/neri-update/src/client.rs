//! HTTP 下载：清单与签名一次取完，文件内容按 Range 分段取。
//! 服务器或代理不支持 Range 时退回到读整个响应、跳过前面的字节，结果一样只是更慢

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::header::{CONTENT_RANGE, RANGE};
use reqwest::StatusCode;

use crate::error::{UpdateError, UpdateResult};
use crate::manifest::{BlobRef, MAX_MANIFEST_BYTES};
use crate::stage::RangeFetcher;

const CANCEL_POLL: Duration = Duration::from_millis(100);

pub struct HttpFetcher {
    client: reqwest::Client,
    cancel: Arc<AtomicBool>,
}

impl HttpFetcher {
    pub fn new(client: reqwest::Client, cancel: Arc<AtomicBool>) -> Self {
        Self { client, cancel }
    }

    /// 应用内其它请求可能配置了 Cookie 或平台专用的请求头，这里单独建一个干净的客户端；
    /// `builder` 由宿主套好代理与 DNS，更新和其它请求走同一套网络设置
    pub fn default_client(
        builder: reqwest::ClientBuilder,
        user_agent: &str,
    ) -> UpdateResult<reqwest::Client> {
        builder
            .user_agent(user_agent)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .build()
            .map_err(network)
    }

    /// 取清单或签名这类小文件，超过上限直接放弃
    pub async fn fetch_small(&self, url: &str) -> UpdateResult<Vec<u8>> {
        let response = self.client.get(url).send().await.map_err(network)?;
        if !response.status().is_success() {
            return Err(UpdateError::Network(format!(
                "{url}: HTTP {}",
                response.status()
            )));
        }
        let mut body = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            body.extend_from_slice(&chunk.map_err(network)?);
            if body.len() > MAX_MANIFEST_BYTES {
                return Err(UpdateError::InvalidManifest(format!("{url} is too large")));
            }
        }
        Ok(body)
    }
}

impl RangeFetcher for HttpFetcher {
    async fn fetch(
        &self,
        blob: &BlobRef,
        offset: u64,
        length: u64,
        on_bytes: &mut (dyn FnMut(u64) + Send),
    ) -> UpdateResult<Vec<u8>> {
        let end = offset + length - 1;
        let request = self
            .client
            .get(&blob.url)
            .header(RANGE, format!("bytes={offset}-{end}"))
            .send();
        let response = tokio::select! {
            response = request => response.map_err(network)?,
            () = until_cancelled(&self.cancel) => return Err(UpdateError::Cancelled),
        };
        let mut skip = match response.status() {
            StatusCode::PARTIAL_CONTENT => {
                let range = response
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default();
                if range_start(range) != Some(offset) {
                    return Err(UpdateError::Network(format!(
                        "unexpected Content-Range {range:?}"
                    )));
                }
                0
            }
            StatusCode::OK => {
                log::info!(target: "update", "server ignored Range, streaming {}", blob.url);
                offset
            }
            status => return Err(UpdateError::Network(format!("{}: HTTP {status}", blob.url))),
        };

        let capacity =
            usize::try_from(length).map_err(|_| UpdateError::Other("range too large".into()))?;
        let mut body = Vec::with_capacity(capacity);
        let mut stream = response.bytes_stream();
        loop {
            // 服务器迟迟不发下一块时，取消也要立刻生效，不必等到读取超时
            let next = tokio::select! {
                next = stream.next() => next,
                () = until_cancelled(&self.cancel) => return Err(UpdateError::Cancelled),
            };
            let Some(chunk) = next else { break };
            let chunk = chunk.map_err(network)?;
            let mut data: &[u8] = &chunk;
            if skip > 0 {
                let dropped = (skip as usize).min(data.len());
                data = &data[dropped..];
                skip -= dropped as u64;
            }
            let wanted = (length as usize - body.len()).min(data.len());
            body.extend_from_slice(&data[..wanted]);
            on_bytes(wanted as u64);
            if body.len() as u64 == length {
                break;
            }
        }
        if body.len() as u64 != length {
            return Err(UpdateError::Network(format!("{} ended early", blob.url)));
        }
        Ok(body)
    }
}

/// 取消标志是普通的 AtomicBool（界面线程直接置位），这里定期查看，把它变成可等待的信号
async fn until_cancelled(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(CANCEL_POLL).await;
    }
}

/// `bytes 100-199/1000` → 100
fn range_start(header: &str) -> Option<u64> {
    header
        .strip_prefix("bytes ")?
        .split('-')
        .next()?
        .trim()
        .parse()
        .ok()
}

fn network(error: reqwest::Error) -> UpdateError {
    UpdateError::Network(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = proxy.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = proxy.accept().await.unwrap();
            let mut head = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = socket.read(&mut buffer).await.unwrap();
                assert!(read > 0, "request ended early");
                head.extend_from_slice(&buffer[..read]);
            }
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await
                .unwrap();
            String::from_utf8(head).unwrap()
        });
        let builder = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{address}")).unwrap());
        let fetcher = HttpFetcher::new(
            HttpFetcher::default_client(builder, "NeriPlayer-Test/1").unwrap(),
            Arc::new(AtomicBool::new(false)),
        );

        let body = fetcher
            .fetch_small("http://updates.test.invalid/neri-update.json")
            .await
            .unwrap();

        assert_eq!(body, b"{}");
        let head = server.await.unwrap().to_ascii_lowercase();
        assert!(
            head.starts_with("get http://updates.test.invalid/neri-update.json http/1.1"),
            "{head}"
        );
        assert!(head.contains("user-agent: neriplayer-test/1"), "{head}");
    }

    #[test]
    fn parses_content_range_start() {
        assert_eq!(range_start("bytes 100-199/1000"), Some(100));
        assert_eq!(range_start("bytes 0-0/*"), Some(0));
        assert_eq!(range_start("items 1-2/3"), None);
        assert_eq!(range_start(""), None);
    }
}
