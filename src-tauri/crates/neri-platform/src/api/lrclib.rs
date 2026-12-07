// LRCLIB 歌词 API（开放 API，无鉴权）
use reqwest::{Client, StatusCode};
use serde_json::Value;

use crate::api::transport::{parse_json_response, FallbackHttp};
use neri_common::error::{AppError, AppResult};

const BASE_URL: &str = "https://lrclib.net/api";
/// LRCLIB 要求客户端带上名称和主页，与 Android 一致
const USER_AGENT: &str = "NeriPlayer/1.0 (https://github.com/cwuom/NeriPlayer)";

pub struct LrcLibClient {
    http: FallbackHttp,
    base_url: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LrcLibResult {
    /// 记录缺少 id 时为 0
    pub id: u64,
    pub track_name: String,
    pub artist_name: String,
    /// 秒，一定是正数
    pub duration: f64,
    /// 空白歌词当作没有
    pub synced_lyrics: Option<String>,
    pub plain_lyrics: Option<String>,
}

impl LrcLibResult {
    /// 逐条宽松解析（对齐 Android parseLrcLibRecord）：时长不是正数的记录不要，
    /// 其余字段缺失或为 null 时取空值，一条坏记录不影响同一次搜索的其它结果
    fn from_json(value: &Value) -> Option<Self> {
        let duration = value.get("duration").and_then(|duration| {
            duration
                .as_f64()
                .or_else(|| duration.as_str()?.trim().parse().ok())
        })?;
        if !duration.is_finite() || duration <= 0.0 {
            return None;
        }
        let text = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        let lyrics = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .filter(|lyrics| !lyrics.trim().is_empty())
                .map(str::to_owned)
        };
        Some(Self {
            id: value.get("id").and_then(Value::as_u64).unwrap_or(0),
            track_name: text("trackName"),
            artist_name: text("artistName"),
            duration,
            synced_lyrics: lyrics("syncedLyrics"),
            plain_lyrics: lyrics("plainLyrics"),
        })
    }
}

impl LrcLibClient {
    pub fn with_transport(http: FallbackHttp) -> Self {
        Self {
            http,
            base_url: BASE_URL.to_owned(),
        }
    }

    pub fn new(http: &Client) -> Self {
        Self::with_transport(FallbackHttp::new(http, "lrclib"))
    }

    /// 换成其它 LRCLIB 实例（自建镜像或本地测试服务）
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// 精确匹配歌词；没有这首歌（404）或记录不完整时为 None
    pub async fn get_lyrics(
        &self,
        track: &str,
        artist: &str,
        duration_secs: u64,
    ) -> AppResult<Option<LrcLibResult>> {
        let duration_text = duration_secs.to_string();
        let resp = self
            .http
            .send(|client| {
                client
                    .get(format!("{}/get", self.base_url))
                    .query(&[
                        ("track_name", track),
                        ("artist_name", artist),
                        ("duration", duration_text.as_str()),
                    ])
                    .header("User-Agent", USER_AGENT)
            })
            .await?;

        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }

        let value: Value = parse_json_response(resp, "LRCLIB get").await?;
        Ok(LrcLibResult::from_json(&value))
    }

    /// 模糊搜索歌词
    pub async fn search(&self, query: &str) -> AppResult<Vec<LrcLibResult>> {
        let resp = self.send_search(query).await?;
        search_records(parse_json_response(resp, "LRCLIB search").await?)
    }

    /// 自动取词用（对齐 Android LrcLibClient.executeString）：HTTP 非 2xx 只当这个查询词没有结果，
    /// 调用方接着试下一个；网络失败、响应不是 JSON 数组仍返回错误
    pub async fn search_skipping_http_errors(&self, query: &str) -> AppResult<Vec<LrcLibResult>> {
        let resp = self.send_search(query).await?;
        if !resp.status().is_success() {
            log::info!(target: "lrclib", "LRCLIB search returned HTTP {}", resp.status());
            return Ok(Vec::new());
        }
        search_records(parse_json_response(resp, "LRCLIB search").await?)
    }

    async fn send_search(&self, query: &str) -> AppResult<reqwest::Response> {
        Ok(self
            .http
            .send(|client| {
                client
                    .get(format!("{}/search", self.base_url))
                    .query(&[("q", query)])
                    .header("User-Agent", USER_AGENT)
            })
            .await?)
    }
}

fn search_records(value: Value) -> AppResult<Vec<LrcLibResult>> {
    let records = value
        .as_array()
        .ok_or_else(|| AppError::Api("LRCLIB search: expected a JSON array".into()))?;
    Ok(records.iter().filter_map(LrcLibResult::from_json).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// 只回一次固定的状态码和响应体，并记下请求头
    async fn fixture_server(status: u16, body: &str) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = Arc::clone(&requests);
        let body = body.to_owned();
        tokio::spawn(async move {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut head = Vec::new();
            let mut buffer = [0_u8; 4096];
            while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                match socket.read(&mut buffer).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => head.extend_from_slice(&buffer[..read]),
                }
            }
            captured
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&head).into_owned());
            let response = format!(
                "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
        });
        (base, requests)
    }

    fn fixture_client(base: &str) -> LrcLibClient {
        let http = Client::builder().no_proxy().build().unwrap();
        LrcLibClient::new(&http).with_base_url(base)
    }

    #[tokio::test]
    async fn get_keeps_collapsed_timeline_and_unrelated_metadata_for_the_caller() {
        let body = r#"{"trackName":"Other song","artistName":"Other artist","duration":180,"syncedLyrics":"[00:00.00]one\n[00:00.00]two\n[00:00.00]three"}"#;
        let (base, requests) = fixture_server(200, body).await;

        let result = fixture_client(&base)
            .get_lyrics("Signal", "Artist", 180)
            .await
            .unwrap()
            .unwrap();

        assert_eq!(result.track_name, "Other song");
        assert_eq!(
            result.synced_lyrics.as_deref(),
            Some("[00:00.00]one\n[00:00.00]two\n[00:00.00]three")
        );
        assert_eq!(result.plain_lyrics, None);
        let request = requests.lock().unwrap()[0].clone();
        assert!(request.starts_with("GET /get?track_name=Signal&artist_name=Artist&duration=180 "));
        assert!(request
            .to_ascii_lowercase()
            .contains("user-agent: neriplayer/1.0 (https://github.com/cwuom/neriplayer)"));
    }

    #[tokio::test]
    async fn search_skips_malformed_records_instead_of_failing() {
        let body = r#"[
            {"id":1,"trackName":"invalid","duration":0},
            {"id":null,"trackName":null,"artistName":"Artist","duration":null},
            {"trackName":"no duration"},
            "not a record",
            {"trackName":"valid","artistName":"Artist","duration":"180.5","syncedLyrics":null,"plainLyrics":"  "}
        ]"#;
        let (base, _) = fixture_server(200, body).await;

        let results = fixture_client(&base).search("Signal").await.unwrap();

        assert_eq!(
            results,
            vec![LrcLibResult {
                id: 0,
                track_name: "valid".into(),
                artist_name: "Artist".into(),
                duration: 180.5,
                synced_lyrics: None,
                plain_lyrics: None,
            }]
        );
    }

    #[tokio::test]
    async fn get_treats_404_as_missing_and_reports_other_errors() {
        let (base, _) = fixture_server(404, r#"{"code":404}"#).await;
        assert_eq!(
            fixture_client(&base)
                .get_lyrics("Signal", "Artist", 180)
                .await
                .unwrap(),
            None
        );

        let (base, _) = fixture_server(503, "<html>busy</html>").await;
        let error = fixture_client(&base)
            .get_lyrics("Signal", "Artist", 180)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("HTTP 503"), "{error}");

        let (base, _) = fixture_server(200, r#"{"message":"nope"}"#).await;
        assert!(fixture_client(&base).search("Signal").await.is_err());
    }

    #[tokio::test]
    async fn lookup_search_treats_http_errors_as_no_results_but_keeps_other_failures() {
        let (base, _) = fixture_server(503, "<html>busy</html>").await;
        assert!(fixture_client(&base).search("Signal").await.is_err());
        let (base, _) = fixture_server(503, "<html>busy</html>").await;
        assert_eq!(
            fixture_client(&base)
                .search_skipping_http_errors("Signal")
                .await
                .unwrap(),
            Vec::new()
        );

        let (base, _) = fixture_server(200, r#"{"message":"nope"}"#).await;
        assert!(fixture_client(&base)
            .search_skipping_http_errors("Signal")
            .await
            .is_err());
    }
}
