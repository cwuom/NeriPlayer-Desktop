//! 主控把上游音频写进会话临时文件，同时向成员提供已到达的部分；音源只打开一次

use std::sync::Arc;

use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;

use super::spool::{Spool, SpoolState};

const CHUNK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const MAX_RELAY_BYTES: u64 = 1024 * 1024 * 1024;

/// 上游给出的音频类型；没有或不是音频时交给成员按内容嗅探
pub fn audio_mime(content_type: Option<&str>) -> String {
    content_type
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .filter(|value| {
            (value.starts_with("audio/") || *value == "application/octet-stream")
                && value.len() <= 128
        })
        .unwrap_or("application/octet-stream")
        .to_string()
}

/// 打开上游并返回其音频类型，正文在后台写入 spool；打开失败时直接返回错误
pub async fn open_relay(
    client: reqwest::Client,
    url: &str,
    headers: Vec<(String, String)>,
    spool: Arc<Spool>,
) -> Result<String, String> {
    let mut request = client.get(url).header("Accept-Encoding", "identity");
    for (name, value) in headers {
        request = request.header(name, value);
    }
    let response = request.send().await.map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let mime = audio_mime(
        response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
    );
    spool
        .set_total(response.content_length().filter(|len| *len > 0))
        .await;
    let mut file = tokio::fs::File::create(spool.path())
        .await
        .map_err(|error| error.to_string())?;
    tokio::spawn(async move {
        let mut body = response.bytes_stream();
        let mut written = 0u64;
        let ok = loop {
            // 每段都先看是否已被取消；上游停住太久也放弃，不让旧任务一直占着文件
            if spool.state() != SpoolState::Filling {
                return;
            }
            let chunk = match tokio::time::timeout(CHUNK_TIMEOUT, body.next()).await {
                Ok(Some(Ok(chunk))) => chunk,
                Ok(None) => break written > 0,
                _ => break false,
            };
            written += chunk.len() as u64;
            if written > MAX_RELAY_BYTES || spool.state() != SpoolState::Filling {
                break false;
            }
            if file.write_all(&chunk).await.is_err() || file.flush().await.is_err() {
                break false;
            }
            spool.advance(written);
        };
        spool.finish(ok);
    });
    Ok(mime)
}
