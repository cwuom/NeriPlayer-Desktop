//! BilibiliSponsorBlock 社区片段（对齐 Android BiliSponsorBlockClient / BiliSponsorBlockRepository）
//!
//! 只把 BV 号 SHA-256 的前 2 字节发给第三方，同前缀的视频一起返回，再在本地按分 P 和时长筛选

use std::time::Duration;

use reqwest::StatusCode;
use serde::Serialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::api::transport::FallbackHttp;
use neri_common::error::{AppError, AppResult};

pub const API_URL: &str = "https://bsbsb.top/api/skipSegments/";
const CLIENT_ORIGIN: &str = "https://github.com/cwuom/NeriPlayer";
const CLIENT_VERSION: &str = "NeriPlayer-Desktop";
const USER_AGENT: &str = "NeriPlayer Desktop";
const CALL_TIMEOUT: Duration = Duration::from_secs(3);
const RESPONSE_MAX_BYTES: usize = 512 * 1024;
const DURATION_TOLERANCE_MS: u64 = 2_000;
const AUTO_SKIP_CATEGORIES: [&str; 6] = [
    "sponsor",
    "intro",
    "outro",
    "music_offtopic",
    "filler",
    "padding",
];

/// 要查询的分 P；duration_ms 为 0 时不核对提交时长
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BiliSponsorBlockTarget {
    pub bvid: String,
    pub cid: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiliSponsorBlockSegment {
    pub uuid: String,
    pub category: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

pub struct BiliSponsorBlockClient {
    http: FallbackHttp,
    api_url: String,
    call_timeout: Duration,
}

impl BiliSponsorBlockClient {
    pub fn new(http: FallbackHttp) -> Self {
        Self::with_api_url(http, API_URL)
    }

    pub fn with_api_url(http: FallbackHttp, api_url: impl Into<String>) -> Self {
        Self {
            http,
            api_url: api_url.into(),
            call_timeout: CALL_TIMEOUT,
        }
    }

    /// 社区片段只是锦上添花：查询失败一律当作没有片段，不影响播放
    pub async fn load_auto_skip_segments(
        &self,
        target: &BiliSponsorBlockTarget,
    ) -> Vec<BiliSponsorBlockSegment> {
        let bvid = target.bvid.trim();
        if !is_bvid(bvid) || target.cid == 0 {
            return Vec::new();
        }
        let target = BiliSponsorBlockTarget {
            bvid: bvid.to_string(),
            ..target.clone()
        };
        // 整次查询最多 3 秒（对齐 Android callTimeout）：超时不交给代理兜底重发，
        // 否则要等两轮超时，第三方也会收到两次请求；连不上这类快速失败仍可在剩余时间里换代理
        match tokio::time::timeout(self.call_timeout, self.load_segments(bvid)).await {
            Ok(Ok(Some(body))) => parse_segments(&body, &target),
            Ok(Ok(None)) => Vec::new(),
            Ok(Err(error)) => {
                log::warn!(target: "bilibili", "sponsor block query failed: {error}");
                Vec::new()
            }
            Err(_) => {
                log::warn!(target: "bilibili", "sponsor block query timed out");
                Vec::new()
            }
        }
    }

    async fn load_segments(&self, bvid: &str) -> AppResult<Option<Vec<u8>>> {
        let url = format!("{}{}", self.api_url, hash_prefix(bvid));
        let response = self
            .http
            .send(|client| {
                client
                    .get(&url)
                    .header("Origin", CLIENT_ORIGIN)
                    .header("X-Ext-Version", CLIENT_VERSION)
                    .header(reqwest::header::USER_AGENT, USER_AGENT)
            })
            .await?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            log::warn!(target: "bilibili", "sponsor block query returned HTTP {status}");
            return Ok(None);
        }
        read_body_with_limit(response, RESPONSE_MAX_BYTES)
            .await
            .map(Some)
    }
}

/// sha256(bvid) 前 2 字节的十六进制
pub fn hash_prefix(bvid: &str) -> String {
    hex::encode(&Sha256::digest(bvid.as_bytes())[..2])
}

fn is_bvid(bvid: &str) -> bool {
    bvid.len() == 12
        && bvid.starts_with("BV")
        && bvid[2..].chars().all(|c| c.is_ascii_alphanumeric())
}

/// 声明长度和实际读到的字节都不能超过上限，防止第三方返回超大响应占满内存
async fn read_body_with_limit(
    mut response: reqwest::Response,
    max_bytes: usize,
) -> AppResult<Vec<u8>> {
    let too_large = || {
        AppError::Api(format!(
            "BilibiliSponsorBlock response exceeds {max_bytes} bytes"
        ))
    };
    if response
        .content_length()
        .is_some_and(|length| length > max_bytes as u64)
    {
        return Err(too_large());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(reqwest::Error::without_url)?
    {
        if body.len() + chunk.len() > max_bytes {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// 只保留这一分 P、可自动跳过、时长对得上的片段；终点截到视频时长，按起点、终点、UUID 排序
pub fn parse_segments(
    body: &[u8],
    target: &BiliSponsorBlockTarget,
) -> Vec<BiliSponsorBlockSegment> {
    let Ok(Value::Array(videos)) = serde_json::from_slice::<Value>(body) else {
        return Vec::new();
    };
    let mut segments: Vec<_> = videos
        .iter()
        .filter_map(Value::as_object)
        .filter(|video| primitive_text(video.get("videoID")).as_deref() == Some(&target.bvid))
        .filter_map(|video| video.get("segments").and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_object)
        .filter_map(|segment| auto_skip_segment(segment, target))
        .collect();
    segments.sort_by(|a, b| (a.start_ms, a.end_ms, &a.uuid).cmp(&(b.start_ms, b.end_ms, &b.uuid)));
    segments
}

fn auto_skip_segment(
    segment: &Map<String, Value>,
    target: &BiliSponsorBlockTarget,
) -> Option<BiliSponsorBlockSegment> {
    let cid = primitive_text(segment.get("cid"))?.parse::<u64>().ok()?;
    if cid != target.cid {
        return None;
    }
    let category = primitive_text(segment.get("category"))?.to_lowercase();
    if !AUTO_SKIP_CATEGORIES.contains(&category.as_str()) {
        return None;
    }
    if primitive_text(segment.get("actionType")).as_deref() != Some("skip") {
        return None;
    }
    let range = segment.get("segment")?.as_array()?;
    let [start, end] = range.as_slice() else {
        return None;
    };
    let start_ms = seconds_to_ms(&primitive_text(Some(start))?)?;
    let end_ms = seconds_to_ms(&primitive_text(Some(end))?)?;
    let end_ms = if target.duration_ms > 0 {
        end_ms.min(target.duration_ms)
    } else {
        end_ms
    };
    if end_ms <= start_ms {
        return None;
    }
    let submitted_duration = primitive_text(segment.get("videoDuration"));
    if !is_duration_compatible(submitted_duration.as_deref(), target.duration_ms) {
        return None;
    }
    let uuid = primitive_text(segment.get("UUID")).filter(|uuid| !uuid.trim().is_empty())?;
    Some(BiliSponsorBlockSegment {
        uuid,
        category,
        start_ms,
        end_ms,
    })
}

/// 提交时的视频时长和当前分 P 相差超过 2 秒，说明视频换过版本；时长未知时不否决
pub fn is_duration_compatible(submitted_seconds: Option<&str>, target_duration_ms: u64) -> bool {
    if target_duration_ms == 0 {
        return true;
    }
    let Some(submitted_ms) = submitted_seconds.and_then(seconds_to_ms) else {
        return true;
    };
    submitted_ms == 0 || submitted_ms.abs_diff(target_duration_ms) <= DURATION_TOLERANCE_MS
}

/// 社区接口的数字可能是 JSON 数字，也可能是字符串；对象、数组和 null 都不算
fn primitive_text(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn seconds_to_ms(text: &str) -> Option<u64> {
    let seconds = text.parse::<f64>().ok()?;
    if !seconds.is_finite() || seconds < 0.0 || seconds > i64::MAX as f64 / 1_000.0 {
        return None;
    }
    Some((seconds * 1_000.0).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn target() -> BiliSponsorBlockTarget {
        BiliSponsorBlockTarget {
            bvid: "BV14741127BN".into(),
            cid: 42,
            duration_ms: 100_000,
        }
    }

    fn segment(uuid: &str, category: &str, start_ms: u64, end_ms: u64) -> BiliSponsorBlockSegment {
        BiliSponsorBlockSegment {
            uuid: uuid.into(),
            category: category.into(),
            start_ms,
            end_ms,
        }
    }

    /// 依次用预置的原始响应回复每个连接，记录收到的请求头；None 表示直接断开
    struct MockServer {
        url: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    async fn mock_server(replies: Vec<Option<Vec<u8>>>) -> MockServer {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/api/skipSegments/",
            listener.local_addr().unwrap()
        );
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = requests.clone();
        tokio::spawn(async move {
            for reply in replies {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut head = Vec::new();
                let mut buffer = [0_u8; 1024];
                while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                    match socket.read(&mut buffer).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => head.extend_from_slice(&buffer[..read]),
                    }
                }
                recorded
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&head).into_owned());
                if let Some(reply) = reply {
                    let _ = socket.write_all(&reply).await;
                }
                let _ = socket.shutdown().await;
            }
        });
        MockServer { url, requests }
    }

    fn reply(status: &str, body: &str) -> Option<Vec<u8>> {
        Some(
            format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .into_bytes(),
        )
    }

    fn client(server: &MockServer) -> BiliSponsorBlockClient {
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        BiliSponsorBlockClient::with_api_url(FallbackHttp::new(&http, "test"), server.url.clone())
    }

    #[test]
    fn hash_prefix_matches_the_documented_test_video() {
        assert_eq!(hash_prefix("BV14741127BN"), "5759");
    }

    #[test]
    fn parser_keeps_compatible_automatic_skip_segments_including_video_boundaries() {
        let body = br#"[{"videoID":"BV14741127BN","segments":[
            {"cid":"42","category":"sponsor","actionType":"skip","segment":[1.5,4.0],"UUID":"accepted-sponsor","videoDuration":100},
            {"cid":"42","category":"music_offtopic","actionType":"skip","segment":[20.0,24.0],"UUID":"stale-duration","videoDuration":90},
            {"cid":"43","category":"filler","actionType":"skip","segment":[30.0,35.0],"UUID":"other-page","videoDuration":100},
            {"cid":"42","category":"intro","actionType":"skip","segment":[40.0,45.0],"UUID":"accepted-intro","videoDuration":100},
            {"cid":"42","category":"outro","actionType":"skip","segment":[80.0,85.0],"UUID":"accepted-outro","videoDuration":100},
            {"cid":"42","category":"selfpromo","actionType":"skip","segment":[86.0,90.0],"UUID":"manual-category","videoDuration":100},
            {"cid":"42","category":"filler","actionType":"poi","segment":[50.0,50.0],"UUID":"non-skip-action","videoDuration":100},
            {"cid":"42","category":"filler","actionType":"skip","segment":[99.5,102.0],"UUID":"accepted-clamped","videoDuration":100}
        ]}]"#;

        let segments = parse_segments(body, &target());

        assert_eq!(
            segments,
            [
                segment("accepted-sponsor", "sponsor", 1_500, 4_000),
                segment("accepted-intro", "intro", 40_000, 45_000),
                segment("accepted-outro", "outro", 80_000, 85_000),
                segment("accepted-clamped", "filler", 99_500, 100_000),
            ]
        );
        assert!(is_duration_compatible(Some("101.5"), 100_000));
    }

    #[test]
    fn parser_ignores_malformed_or_unrelated_responses() {
        assert!(parse_segments(b"not-json", &target()).is_empty());
        assert!(parse_segments(br#"{"videoID":"BV14741127BN"}"#, &target()).is_empty());
        assert!(
            parse_segments(br#"[{"videoID":"BV1xx411c7mD","segments":[]}]"#, &target()).is_empty()
        );
    }

    #[test]
    fn parser_applies_a_multi_part_submission_only_to_its_matching_page() {
        let body = br#"[{"videoID":"BV1Ha1cBJExg","segments":[
            {"cid":"33638122342","category":"music_offtopic","actionType":"skip","segment":[150,725],"UUID":"part-one-only","videoDuration":725}
        ]}]"#;
        let part = |cid, duration_ms| BiliSponsorBlockTarget {
            bvid: "BV1Ha1cBJExg".into(),
            cid,
            duration_ms,
        };

        let first = parse_segments(body, &part(33_638_122_342, 725_000));
        let second = parse_segments(body, &part(33_717_159_668, 57_000));

        assert_eq!(
            first.iter().map(|s| s.uuid.as_str()).collect::<Vec<_>>(),
            ["part-one-only"]
        );
        assert!(second.is_empty());
    }

    #[test]
    fn parser_rejects_malformed_fields_and_sorts_by_range_then_uuid() {
        let body = br#"[{"videoID":"BV14741127BN","segments":[
            {"cid":"42","category":"Sponsor","actionType":"skip","segment":[1.5,4],"UUID":"kept-b","videoDuration":"100.4"},
            {"cid":42,"category":"intro","actionType":"skip","segment":[1.5,4],"UUID":"kept-a"},
            {"cid":"42","category":"intro","actionType":"skip","segment":[2,3],"UUID":"   "},
            {"cid":"42","category":"intro","actionType":"skip","segment":[{"start":2},3],"UUID":"object-start"},
            {"cid":["42"],"category":"intro","actionType":"skip","segment":[2,3],"UUID":"array-cid"},
            {"cid":"42","category":"intro","actionType":"skip","segment":[-1,3],"UUID":"negative-start"},
            {"cid":"42","category":"intro","actionType":"skip","segment":[1e300,3],"UUID":"huge-start"},
            {"cid":"42","category":"intro","actionType":"skip","segment":[1,2,3],"UUID":"three-points"},
            {"cid":"42","category":"intro","actionType":"skip","segment":[5,5],"UUID":"empty-range"}
        ]}]"#;

        assert_eq!(
            parse_segments(body, &target()),
            [
                segment("kept-a", "intro", 1_500, 4_000),
                segment("kept-b", "sponsor", 1_500, 4_000),
            ]
        );
    }

    #[test]
    fn submitted_durations_only_veto_segments_when_clearly_different() {
        assert!(is_duration_compatible(Some("50"), 0));
        assert!(is_duration_compatible(None, 100_000));
        for unknown in ["unknown", "NaN", "Infinity", "-5", "1e300", "0", "98"] {
            assert!(is_duration_compatible(Some(unknown), 100_000), "{unknown}");
        }
        assert!(!is_duration_compatible(Some("97.9"), 100_000));
    }

    #[tokio::test]
    async fn segments_are_fetched_by_hash_prefix_and_filtered_for_the_target_page() {
        let body = r#"[{"videoID":"BV14741127BN","segments":[
            {"cid":"42","category":"Sponsor","actionType":"skip","segment":[1.5,4],"UUID":"kept","videoDuration":"100.4"},
            {"cid":"43","category":"intro","actionType":"skip","segment":[2,3],"UUID":"other-page"}
        ]}]"#;
        let server = mock_server(vec![reply("200 OK", body)]).await;
        let target = BiliSponsorBlockTarget {
            bvid: " BV14741127BN ".into(),
            ..target()
        };

        let segments = client(&server).load_auto_skip_segments(&target).await;

        assert_eq!(segments, [segment("kept", "sponsor", 1_500, 4_000)]);
        let requests = server.requests.lock().unwrap().clone();
        assert_eq!(requests.len(), 1);
        let head = requests[0].to_ascii_lowercase();
        assert!(
            head.starts_with("get /api/skipsegments/5759 http/1.1"),
            "{head}"
        );
        assert!(head.contains("origin: https://github.com/cwuom/neriplayer\r\n"));
        assert!(head.contains("x-ext-version: neriplayer-desktop\r\n"));
        assert!(head.contains("user-agent: neriplayer desktop\r\n"));
        assert!(!head.contains("cookie:"));
    }

    #[tokio::test]
    async fn a_hanging_query_gives_up_within_the_call_timeout_without_a_proxy_retry() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/api/skipSegments/",
            listener.local_addr().unwrap()
        );
        let accepted = Arc::new(Mutex::new(0));
        let counter = accepted.clone();
        tokio::spawn(async move {
            // 收下请求但一直不回复，连接也不关
            let mut open = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                *counter.lock().unwrap() += 1;
                open.push(socket);
            }
        });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut client = BiliSponsorBlockClient::with_api_url(
            FallbackHttp::with_fallback(&http, &http, "test"),
            url,
        );
        client.call_timeout = Duration::from_millis(200);

        let started = std::time::Instant::now();
        assert!(client.load_auto_skip_segments(&target()).await.is_empty());
        let elapsed = started.elapsed();
        tokio::time::sleep(Duration::from_millis(300)).await;

        assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
        assert_eq!(
            *accepted.lock().unwrap(),
            1,
            "a timed-out query is not sent again"
        );
    }

    #[tokio::test]
    async fn invalid_targets_never_reach_the_network() {
        let server = mock_server(vec![reply("200 OK", "[]")]).await;
        let client = client(&server);

        for target in [
            BiliSponsorBlockTarget {
                bvid: "BV123".into(),
                ..target()
            },
            BiliSponsorBlockTarget { cid: 0, ..target() },
        ] {
            assert!(client.load_auto_skip_segments(&target).await.is_empty());
        }

        assert!(server.requests.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn missing_failed_or_broken_responses_yield_no_segments() {
        let server = mock_server(vec![
            reply("404 Not Found", "[]"),
            reply(
                "500 Internal Server Error",
                r#"[{"videoID":"BV14741127BN"}]"#,
            ),
            None,
        ])
        .await;
        let client = client(&server);

        for _ in 0..3 {
            assert!(client.load_auto_skip_segments(&target()).await.is_empty());
        }

        assert_eq!(server.requests.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn oversized_bodies_are_rejected_whether_declared_or_streamed() {
        let oversized = "x".repeat(RESPONSE_MAX_BYTES + 10);
        let declared = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            RESPONSE_MAX_BYTES + 1
        );
        let streamed = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{oversized}\r\n0\r\n\r\n",
            oversized.len()
        );
        let server = mock_server(vec![
            Some(declared.into_bytes()),
            Some(streamed.into_bytes()),
        ])
        .await;
        let client = client(&server);

        for _ in 0..2 {
            let error = client.load_segments("BV14741127BN").await.unwrap_err();
            assert_eq!(
                error.to_string(),
                format!(
                    "API error: BilibiliSponsorBlock response exceeds {RESPONSE_MAX_BYTES} bytes"
                )
            );
        }
    }

    #[tokio::test]
    async fn bodies_within_the_limit_are_read_completely() {
        let body = format!(r#"["{}"]"#, "片段".repeat(1_000));
        let server = mock_server(vec![reply("200 OK", &body)]).await;

        let loaded = client(&server).load_segments("BV14741127BN").await.unwrap();

        assert_eq!(loaded.as_deref(), Some(body.as_bytes()));
    }
}
