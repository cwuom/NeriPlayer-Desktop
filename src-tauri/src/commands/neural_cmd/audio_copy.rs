//! 正在播放的歌另取的一份最低音质，只用来在后台听一遍
//!
//! 播放缓存只提前下一小段，高音质的歌要到快放完时才完整，等它就太晚了。
//! 这份存成临时文件，听完就删；不进播放缓存，否则以后会用低音质播放

use std::path::Path;
use std::time::Duration;

use neri_common::error::{AppError, AppResult};
use neri_platform::api::subsonic::resource;
use reqwest::header::{CONTENT_RANGE, RANGE};
use reqwest::StatusCode;
use tempfile::TempPath;
use tokio::io::AsyncWriteExt;

use crate::commands::download_cmd::parse_content_range;
use crate::commands::player_cmd::{new_temp_audio, upstream_headers};

/// 给一首歌最多下这么多，试几个地址都算在内。最低音质的 15 分钟歌曲也只有十几 MB
pub(super) const MAX_BYTES: u64 = 40 * 1024 * 1024;
/// YouTube 会给整文件的请求限速，所以分段取
const RANGE_BYTES: u64 = 2 * 1024 * 1024;
/// 这么久都收不到新数据就放弃
const STALL_TIMEOUT: Duration = Duration::from_secs(20);

/// 返回的文件在 `TempPath` 释放时删除；下了多少从 `budget` 里扣，失败的也算
pub(super) async fn fetch(
    client: &reqwest::Client,
    url: &str,
    budget: &mut u64,
) -> AppResult<TempPath> {
    let path = tokio::task::spawn_blocking(new_temp_audio)
        .await
        .map_err(|error| AppError::Other(error.to_string()))??;
    copy_to(&path, client, url, budget).await?;
    Ok(path)
}

async fn copy_to(
    path: &Path,
    client: &reqwest::Client,
    url: &str,
    budget: &mut u64,
) -> AppResult<()> {
    let mut file = tokio::fs::File::create(path).await?;
    let mut written = 0;
    loop {
        let range = format!("bytes={written}-{}", written + RANGE_BYTES - 1);
        // 自建服务器的地址只是引用，发送时才签名
        let request = resource::get(client, url, |request| {
            upstream_headers(url)
                .into_iter()
                .fold(request.header(RANGE, &range), |request, (name, value)| {
                    request.header(name, value)
                })
        });
        let mut response = before_stall(request).await?;
        let total = expected_total(&response, written)?;
        if total.is_some_and(|total| total - written > *budget) {
            return Err(too_large());
        }
        let before = written;
        while let Some(chunk) = before_stall(next_chunk(&mut response)).await? {
            let chunk = chunk.as_ref();
            written += chunk.len() as u64;
            *budget = budget
                .checked_sub(chunk.len() as u64)
                .ok_or_else(too_large)?;
            file.write_all(chunk).await?;
        }
        match total {
            Some(total) if written < total && written > before => {}
            Some(total) if written < total => {
                return Err(AppError::Api("the server sent an empty part".into()));
            }
            _ => break,
        }
    }
    file.flush().await?;
    Ok(())
}

/// 整个文件有多大；服务器不理会分段、一次给完整个文件时不知道
fn expected_total(response: &reqwest::Response, written: u64) -> AppResult<Option<u64>> {
    if response.status() == StatusCode::OK && written == 0 {
        return Ok(None);
    }
    let range = response
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_content_range);
    match range {
        Some((start, _, total))
            if response.status() == StatusCode::PARTIAL_CONTENT
                && start == written
                && total >= written =>
        {
            Ok(Some(total))
        }
        _ => Err(AppError::Api(format!(
            "unexpected answer: HTTP {}",
            response.status()
        ))),
    }
}

fn too_large() -> AppError {
    AppError::Audio("the copy is larger than a low quality song".into())
}

/// 地址带着签名，不能出现在错误里
async fn next_chunk(response: &mut reqwest::Response) -> AppResult<Option<impl AsRef<[u8]>>> {
    response
        .chunk()
        .await
        .map_err(|error| AppError::Network(error.without_url()))
}

async fn before_stall<T>(step: impl std::future::Future<Output = AppResult<T>>) -> AppResult<T> {
    tokio::time::timeout(STALL_TIMEOUT, step)
        .await
        .unwrap_or_else(|_| Err(AppError::Audio("no data arrived in time".into())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::AsyncReadExt;

    struct Server {
        url: String,
        ranges: Arc<Mutex<Vec<String>>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    /// 每个请求交给 `answer`，参数是请求的起点和终点
    async fn serve(answer: impl Fn(usize, usize) -> Vec<u8> + Send + 'static) -> Server {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/song", listener.local_addr().unwrap());
        let ranges = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&ranges);
        let task = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    socket.read_exact(&mut byte).await.unwrap();
                    request.push(byte[0]);
                }
                let request = String::from_utf8(request).unwrap().to_lowercase();
                let range = request
                    .lines()
                    .find_map(|line| line.strip_prefix("range: bytes="))
                    .unwrap()
                    .to_owned();
                let (start, end) = range.split_once('-').unwrap();
                let response = answer(start.parse().unwrap(), end.parse().unwrap());
                seen.lock().unwrap().push(range);
                let _ = socket.write_all(&response).await;
            }
        });
        Server { url, ranges, task }
    }

    fn response(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
        let head = format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        [head.as_bytes(), body].concat()
    }

    fn part(song: &[u8], start: usize, end: usize) -> Vec<u8> {
        let end = end.min(song.len() - 1);
        let range = format!("Content-Range: bytes {start}-{end}/{}\r\n", song.len());
        response("206 Partial Content", &range, &song[start..=end])
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    fn song(bytes: u64) -> Vec<u8> {
        (0..bytes).map(|index| (index % 251) as u8).collect()
    }

    #[tokio::test]
    async fn a_song_is_put_together_from_its_parts_and_deleted_afterwards() {
        let content = song(RANGE_BYTES * 2 + 7);
        let served = content.clone();
        let server = serve(move |start, end| part(&served, start, end)).await;
        let copy = fetch(&client(), &server.url, &mut MAX_BYTES.clone())
            .await
            .unwrap();
        assert!(std::fs::read(&copy).unwrap() == content);
        assert_eq!(server.ranges.lock().unwrap().len(), 3);
        let path = copy.to_path_buf();
        drop(copy);
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn a_server_that_sends_the_whole_file_at_once_is_fine() {
        let content = song(5_000);
        let served = content.clone();
        let server = serve(move |_, _| response("200 OK", "", &served)).await;
        let copy = fetch(&client(), &server.url, &mut MAX_BYTES.clone())
            .await
            .unwrap();
        assert!(std::fs::read(&copy).unwrap() == content);
    }

    #[tokio::test]
    async fn a_file_that_is_not_low_quality_is_left_alone() {
        let server = serve(|start, end| {
            let range = format!("Content-Range: bytes {start}-{end}/{}\r\n", MAX_BYTES + 1);
            response("206 Partial Content", &range, b"")
        })
        .await;
        assert!(fetch(&client(), &server.url, &mut MAX_BYTES.clone())
            .await
            .is_err());
        assert_eq!(server.ranges.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn every_address_tried_for_a_song_uses_the_same_allowance() {
        let content = song(5_000);
        let served = content.clone();
        let server = serve(move |start, end| part(&served, start, end)).await;
        let mut budget = 12_000;
        for left in [7_000, 2_000] {
            fetch(&client(), &server.url, &mut budget).await.unwrap();
            assert_eq!(budget, left);
        }
        assert!(fetch(&client(), &server.url, &mut budget).await.is_err());
        assert_eq!(budget, 2_000, "知道放不下时不下载");

        let whole = serve(move |_, _| response("200 OK", "", &content)).await;
        assert!(fetch(&client(), &whole.url, &mut budget).await.is_err());
    }

    #[tokio::test]
    async fn an_empty_part_does_not_ask_forever() {
        let server = serve(|start, end| {
            let range = format!("Content-Range: bytes {start}-{end}/9000000\r\n");
            response("206 Partial Content", &range, b"")
        })
        .await;
        assert!(fetch(&client(), &server.url, &mut MAX_BYTES.clone())
            .await
            .is_err());
        assert_eq!(server.ranges.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn refusals_and_wrong_parts_are_errors_without_the_address() {
        let refused = serve(|_, _| response("403 Forbidden", "", b"")).await;
        let shifted = serve(|_, _| {
            response(
                "206 Partial Content",
                "Content-Range: bytes 5-6/9\r\n",
                b"ab",
            )
        })
        .await;
        for server in [&refused, &shifted] {
            assert!(fetch(&client(), &server.url, &mut MAX_BYTES.clone())
                .await
                .is_err());
        }
        let url = refused.url.clone();
        drop(refused);
        tokio::time::sleep(Duration::from_millis(50)).await;
        let error = fetch(&client(), &url, &mut MAX_BYTES.clone())
            .await
            .unwrap_err();
        assert!(!error.to_string().contains("/song"), "{error}");
    }
}
