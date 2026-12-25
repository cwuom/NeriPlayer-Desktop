use rand::Rng;
use reqwest::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

use super::lyric::lyrics_from_play_lyric_info;
use super::parsing::{
    parse_legacy_songs, parse_musicu_songs, parse_qq_json, search_with_fallback, QqFailure,
    SearchBackend,
};
use crate::api::transport::FallbackHttp;
use neri_common::error::AppResult;

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36";
const WEB_ORIGIN: &str = "https://y.qq.com";
const WEB_REFERER: &str = "https://y.qq.com/";
const MUSICU_URL: &str = "https://u.y.qq.com/cgi-bin/musicu.fcg";
const LEGACY_SEARCH_URL: &str = "https://c.y.qq.com/soso/fcgi-bin/client_search_cp";
// 网页端身份：安卓 App 的 cv 会让搜索返回 code=0 的空列表
const WEB_CT: u32 = 11;
const WEB_CV: &str = "1003006";
const MAX_RETRIES: u32 = 2;
const RETRY_BACKOFF: Duration = Duration::from_millis(500);

pub struct QqMusicClient {
    http: FallbackHttp,
    musicu_url: String,
    legacy_search_url: String,
    retry_backoff: Duration,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QqSongUrl {
    pub url: Option<String>,
    pub bitrate: u64,
    pub format: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QqSearchResult {
    pub song_mid: String,
    pub song_name: String,
    pub artists: Vec<String>,
    pub album_name: String,
    pub album_mid: Option<String>,
    pub singer_mid: Option<String>,
    pub duration_ms: u64,
    /// 数字编号和文件编号，洛雪音源的脚本要用
    #[serde(default)]
    pub song_id: Option<u64>,
    #[serde(default)]
    pub media_mid: Option<String>,
}

impl QqSearchResult {
    /// 专辑封面，地址规格与 Android QQMusicSearchParsing 一致
    pub fn cover_url(&self) -> Option<String> {
        self.album_mid
            .as_deref()
            .map(str::trim)
            .filter(|mid| !mid.is_empty())
            .map(|mid| format!("https://y.qq.com/music/photo_new/T002R800x800M000{mid}.jpg"))
    }
}

#[derive(Debug, Deserialize)]
struct QqVkeyEnvelope {
    req_0: Option<QqVkeyResponse>,
}

#[derive(Debug, Deserialize)]
struct QqVkeyResponse {
    data: Option<QqVkeyData>,
}

#[derive(Debug, Deserialize)]
struct QqVkeyData {
    sip: Option<Vec<String>>,
    midurlinfo: Option<Vec<QqMidUrlInfo>>,
}

#[derive(Debug, Deserialize)]
struct QqMidUrlInfo {
    purl: Option<String>,
    #[serde(default)]
    songmid: String,
    #[serde(default)]
    filename: String,
}

impl QqMusicClient {
    pub fn with_transport(http: FallbackHttp) -> Self {
        Self {
            http,
            musicu_url: MUSICU_URL.to_owned(),
            legacy_search_url: LEGACY_SEARCH_URL.to_owned(),
            retry_backoff: RETRY_BACKOFF,
        }
    }

    pub fn new(http: &Client) -> Self {
        Self::with_transport(FallbackHttp::new(http, "qq"))
    }

    /// 先走 musicu 网页身份，失败或为空再回退旧版 CGI（对齐 Android QQMusicSearchApi）
    ///
    /// 网络被拦截、限流、业务码非 0 都返回错误，只有接口真的回了空列表才是“没有结果”
    pub async fn search(
        &self,
        keyword: &str,
        page: u32,
        limit: u32,
    ) -> AppResult<Vec<QqSearchResult>> {
        let query = keyword.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let page = page.max(1);
        let backends: Vec<SearchBackend<'_>> = vec![
            Box::pin(self.search_musicu(query, page, limit)),
            Box::pin(self.search_legacy(query, page, limit)),
        ];
        Ok(search_with_fallback(backends).await?)
    }

    async fn search_musicu(
        &self,
        query: &str,
        page: u32,
        limit: u32,
    ) -> Result<Vec<QqSearchResult>, QqFailure> {
        let data = musicu_payload(
            "req",
            "music.search.SearchCgiService",
            "DoSearchForQQMusicMobile",
            json!({
                "query": query,
                "search_type": 0,
                "num_per_page": limit,
                "page_num": page,
            }),
        );
        let text = self
            .execute_text(|client| {
                client
                    .get(&self.musicu_url)
                    .query(&[("format", "json"), ("data", data.as_str())])
            })
            .await?;
        parse_musicu_songs(&parse_qq_json(&text)?)
    }

    async fn search_legacy(
        &self,
        query: &str,
        page: u32,
        limit: u32,
    ) -> Result<Vec<QqSearchResult>, QqFailure> {
        let limit_text = limit.to_string();
        let page_text = page.to_string();
        let text = self
            .execute_text(|client| {
                client.get(&self.legacy_search_url).query(&[
                    ("format", "json"),
                    ("n", limit_text.as_str()),
                    ("p", page_text.as_str()),
                    ("w", query),
                    ("cr", "1"),
                    ("g_tk", "5381"),
                ])
            })
            .await?;
        parse_legacy_songs(&parse_qq_json(&text)?)
    }

    /// 走 musicu GetPlayLyricInfo：旧版 fcg_query_lyric_new 的 trans 对所有歌曲都只回空串
    ///
    /// 业务码非 0 视为没有歌词；网络、HTTP 与非 JSON 响应返回错误，由调用方记日志
    pub async fn get_lyrics(&self, song_mid: &str) -> AppResult<(Option<String>, Option<String>)> {
        let data = musicu_payload(
            "req",
            "music.musichallSong.PlayLyricInfo",
            "GetPlayLyricInfo",
            // 不显式要翻译，接口只回一个空的 trans
            json!({"songMID": song_mid, "trans": 1, "qrc": 0, "crypt": 0}),
        );
        let text = self
            .execute_text(|client| {
                client
                    .get(&self.musicu_url)
                    .query(&[("format", "json"), ("data", data.as_str())])
            })
            .await?;
        Ok(
            lyrics_from_play_lyric_info(&parse_qq_json(&text)?).unwrap_or_else(|code| {
                log::warn!(
                    target: "qq",
                    "QQ lyric request rejected: song_mid={song_mid} code={code}"
                );
                (None, None)
            }),
        )
    }

    /// 网络抖动与 5xx 退避重试；429、其他 4xx 重试也不会变好
    ///
    /// 换代理重试由 FallbackHttp 负责，这里包在它外层
    async fn execute_text(
        &self,
        build: impl Fn(&Client) -> RequestBuilder,
    ) -> Result<String, QqFailure> {
        let mut attempt = 0;
        loop {
            match self.fetch_text(&build).await {
                Err(error) if error.is_retryable() && attempt < MAX_RETRIES => {
                    attempt += 1;
                    tokio::time::sleep(retry_delay(self.retry_backoff, attempt)).await;
                }
                result => return result,
            }
        }
    }

    async fn fetch_text(
        &self,
        build: &impl Fn(&Client) -> RequestBuilder,
    ) -> Result<String, QqFailure> {
        let response = self
            .http
            .send(|client| with_web_identity(build(client)))
            .await
            .map_err(QqFailure::Transport)?;
        let status = response.status();
        if !status.is_success() {
            return Err(QqFailure::Http(status.as_u16()));
        }
        response
            .text()
            .await
            .map_err(|error| QqFailure::Transport(error.without_url()))
    }

    pub async fn get_song_url(&self, song_mid: &str, quality: &str) -> AppResult<QqSongUrl> {
        let candidates = qq_filename_candidates(song_mid, quality);

        for (filename, bitrate, format) in candidates {
            let data = serde_json::json!({
                "comm": {
                    "uin": "0",
                    "format": "json",
                    "ct": 24,
                    "cv": 0
                },
                "req_0": {
                    "module": "vkey.GetVkeyServer",
                    "method": "CgiGetVkey",
                    "param": {
                        "guid": "10000",
                        "songmid": [song_mid],
                        "songtype": [0],
                        "filename": [filename],
                        "uin": "0",
                        "loginflag": 1,
                        "platform": "20"
                    }
                }
            });

            let data_text = data.to_string();
            let response_text = self
                .http
                .send(|client| {
                    client
                        .get(&self.musicu_url)
                        .query(&[("data", data_text.as_str())])
                        .header("User-Agent", USER_AGENT)
                        .header("Referer", "https://y.qq.com")
                })
                .await?
                .text()
                .await?;

            let response: QqVkeyEnvelope =
                serde_json::from_value(Value::Object(parse_qq_json(&response_text)?))?;
            let Some(data) = response.req_0.and_then(|r| r.data) else {
                continue;
            };
            let Some(info) = data
                .midurlinfo
                .unwrap_or_default()
                .into_iter()
                .find(|info| info.songmid.is_empty() || info.songmid == song_mid)
            else {
                continue;
            };
            let Some(purl) = info.purl.filter(|v| !v.trim().is_empty()) else {
                continue;
            };

            let base = data
                .sip
                .unwrap_or_default()
                .into_iter()
                .find(|s| s.starts_with("http"))
                .unwrap_or_else(|| "https://dl.stream.qqmusic.qq.com/".to_string());
            let url = if purl.starts_with("http") {
                purl
            } else {
                format!(
                    "{}{}",
                    base.trim_end_matches('/'),
                    ensure_leading_slash(&purl)
                )
            };

            let resolved_format = if !info.filename.is_empty() {
                format_from_filename(&info.filename).unwrap_or(format)
            } else {
                format
            };

            return Ok(QqSongUrl {
                url: Some(url),
                bitrate,
                format: resolved_format,
            });
        }

        Ok(QqSongUrl {
            url: None,
            bitrate: 0,
            format: String::new(),
        })
    }
}

/// musicu.fcg 的请求体，带网页端身份（ct=11、cv=1003006）；取流的 vkey 请求用另一套身份，不共用
fn musicu_payload(key: &str, module: &str, method: &str, param: Value) -> String {
    let mut payload = json!({"comm": {"ct": WEB_CT, "cv": WEB_CV}});
    payload[key] = json!({"module": module, "method": method, "param": param});
    payload.to_string()
}

/// 搜索与歌词统一以 y.qq.com 网页身份请求
fn with_web_identity(builder: RequestBuilder) -> RequestBuilder {
    builder
        .header("User-Agent", USER_AGENT)
        .header("Referer", WEB_REFERER)
        .header("Origin", WEB_ORIGIN)
        .header("Accept", "application/json, text/plain, */*")
        .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
}

/// 第 n 次重试等 base×2^(n-1)，再乘 [0.5, 1.5) 的抖动，避免多个请求同时撞回去
fn retry_delay(base: Duration, attempt: u32) -> Duration {
    let scaled = base.saturating_mul(1 << attempt.saturating_sub(1).min(16));
    scaled.mul_f64(rand::thread_rng().gen_range(0.5..1.5))
}

fn qq_filename_candidates(song_mid: &str, quality: &str) -> Vec<(String, u64, String)> {
    let ordered = match quality {
        "lossless" | "flac" => vec![
            ("F000", "flac", 999_000),
            ("M800", "mp3", 320_000),
            ("M500", "mp3", 128_000),
            ("C400", "m4a", 96_000),
        ],
        "high" | "exhigh" | "320k" => vec![
            ("M800", "mp3", 320_000),
            ("M500", "mp3", 128_000),
            ("C400", "m4a", 96_000),
        ],
        _ => vec![
            ("M500", "mp3", 128_000),
            ("C400", "m4a", 96_000),
            ("M800", "mp3", 320_000),
        ],
    };

    ordered
        .into_iter()
        .map(|(prefix, ext, bitrate)| {
            (
                format!("{}{}.{}", prefix, song_mid, ext),
                bitrate,
                ext.to_string(),
            )
        })
        .collect()
}

fn ensure_leading_slash(value: &str) -> String {
    if value.starts_with('/') {
        value.to_string()
    } else {
        format!("/{}", value)
    }
}

fn format_from_filename(filename: &str) -> Option<String> {
    filename.rsplit_once('.').map(|(_, ext)| ext.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    type Requests = Arc<Mutex<Vec<String>>>;

    /// 按顺序回放固定的 (状态码, 响应体)，并记下每个请求头
    async fn fixture_server(replies: Vec<(u16, String)>) -> (String, Requests) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests = Requests::default();
        let captured = Arc::clone(&requests);
        let mut replies = VecDeque::from(replies);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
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
                // 多出来的请求回 418，靠请求计数断言暴露出来
                let (status, body) = replies
                    .pop_front()
                    .unwrap_or_else(|| (418, "unexpected".to_owned()));
                // 状态码 0 表示不回应直接断开，模拟网络抖动
                if status == 0 {
                    continue;
                }
                let response = format!(
                    "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        (base, requests)
    }

    /// 收下连接后一直不回应，只数连了几次
    async fn hanging_server() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&accepted);
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                held.push(socket);
            }
        });
        (base, accepted)
    }

    fn fixture_client(base: &str) -> QqMusicClient {
        let http = Client::builder().no_proxy().build().unwrap();
        client_with_transport(base, FallbackHttp::new(&http, "qq-test"))
    }

    fn client_with_transport(base: &str, http: FallbackHttp) -> QqMusicClient {
        QqMusicClient {
            http,
            musicu_url: format!("{base}/cgi-bin/musicu.fcg"),
            legacy_search_url: format!("{base}/soso/fcgi-bin/client_search_cp"),
            retry_backoff: Duration::ZERO,
        }
    }

    fn request_url(request: &str) -> url::Url {
        let target = request.split_whitespace().nth(1).unwrap();
        url::Url::parse(&format!("http://fixture{target}")).unwrap()
    }

    fn query(request: &str, name: &str) -> Option<String> {
        request_url(request)
            .query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    }

    fn header(request: &str, name: &str) -> Option<String> {
        request.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name)
                .then(|| value.trim().to_owned())
        })
    }

    fn musicu(items: &str) -> String {
        format!(
            r#"{{"code":0,"req":{{"code":0,"data":{{"meta":{{"sum":2}},"body":{{"item_song":[{items}]}}}}}}}}"#
        )
    }

    fn legacy(items: &str) -> String {
        format!(r#"{{"code":0,"data":{{"song":{{"list":[{items}]}}}}}}"#)
    }

    #[tokio::test]
    async fn search_uses_the_web_musicu_identity_and_strips_highlight_markup() {
        let (base, requests) = fixture_server(vec![(
            200,
            musicu(
                r#"{"mid":"mid-1","name":"<em>Signal</em>","singer":[{"name":"A"},{"name":"B &amp; C"}],"album":{"mid":"alb","name":"Album"},"interval":185},{"mid":"","name":"dropped"},{"mid":"mid-2","title":"Title Only","singer":null,"album":null}"#,
            ),
        )])
        .await;

        let songs = fixture_client(&base)
            .search("  Signal  ", 2, 20)
            .await
            .unwrap();

        let summary: Vec<_> = songs
            .iter()
            .map(|song| {
                (
                    song.song_mid.as_str(),
                    song.song_name.as_str(),
                    song.artists.join("/"),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("mid-1", "Signal", "A/B & C".to_owned()),
                ("mid-2", "Title Only", String::new())
            ]
        );
        assert_eq!(songs[0].album_mid.as_deref(), Some("alb"));
        assert_eq!(
            songs[0].cover_url().as_deref(),
            Some("https://y.qq.com/music/photo_new/T002R800x800M000alb.jpg")
        );
        assert_eq!(songs[1].cover_url(), None, "没有专辑 mid 时不拼封面");
        assert_eq!(songs[0].duration_ms, 185_000);
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request_url(request).path(), "/cgi-bin/musicu.fcg");
        assert_eq!(
            header(request, "Referer").as_deref(),
            Some("https://y.qq.com/")
        );
        assert_eq!(
            header(request, "Origin").as_deref(),
            Some("https://y.qq.com")
        );
        assert!(header(request, "User-Agent")
            .unwrap()
            .starts_with("Mozilla/5.0"));
        assert_eq!(query(request, "format").as_deref(), Some("json"));
        let data: Value = serde_json::from_str(&query(request, "data").unwrap()).unwrap();
        assert_eq!(data["comm"], json!({"ct": 11, "cv": "1003006"}));
        assert_eq!(data["req"]["module"], "music.search.SearchCgiService");
        assert_eq!(data["req"]["method"], "DoSearchForQQMusicMobile");
        assert_eq!(
            data["req"]["param"],
            json!({"query": "Signal", "search_type": 0, "num_per_page": 20, "page_num": 2})
        );
    }

    #[tokio::test]
    async fn search_falls_back_to_the_legacy_endpoint_when_musicu_is_empty_or_rejected() {
        let (base, requests) = fixture_server(vec![
            (200, musicu("")),
            (
                200,
                legacy(
                    r#"{"songmid":"mid-1","songname":"Signal","singer":[{"name":"A"}],"albummid":"alb","albumname":"Album","interval":59}"#,
                ),
            ),
            (200, r#"{"code":0,"req":{"code":500003,"message":"denied"}}"#.into()),
            (200, legacy(r#"{"songmid":"mid-3","songname":"Fallback"}"#)),
        ])
        .await;
        let client = fixture_client(&base);

        let first = client.search("Signal", 0, 20).await.unwrap();
        let second = client.search("Signal", 1, 20).await.unwrap();

        assert_eq!(
            first
                .iter()
                .map(|song| song.song_mid.as_str())
                .collect::<Vec<_>>(),
            ["mid-1"]
        );
        assert_eq!(second[0].song_name, "Fallback");
        assert!(second[0].artists.is_empty());
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 4);
        let legacy_request = &requests[1];
        assert_eq!(
            request_url(legacy_request).path(),
            "/soso/fcgi-bin/client_search_cp"
        );
        let params: Vec<_> = ["format", "n", "p", "w", "cr", "g_tk"]
            .iter()
            .map(|name| query(legacy_request, name).unwrap())
            .collect();
        assert_eq!(params, ["json", "20", "1", "Signal", "1", "5381"]);
        assert_eq!(
            header(legacy_request, "Referer").as_deref(),
            Some("https://y.qq.com/")
        );
    }

    #[tokio::test]
    async fn search_reports_no_results_only_when_a_backend_actually_answered() {
        let (base, requests) = fixture_server(vec![
            (200, "<html>portal</html>".into()),
            (200, r#"{"code":0,"data":{"song":{"list":[]}}}"#.into()),
        ])
        .await;
        let client = fixture_client(&base);

        assert!(client.search("Signal", 1, 20).await.unwrap().is_empty());
        assert!(client.search("   ", 1, 20).await.unwrap().is_empty());
        assert_eq!(requests.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn responses_without_a_song_list_or_business_code_are_failures() {
        for second in [r#"{"code":0,"data":null}"#, "{}"] {
            let (base, requests) = fixture_server(vec![
                (
                    200,
                    r#"{"code":0,"req":{"code":0,"data":{"body":{}}}}"#.into(),
                ),
                (200, second.to_owned()),
            ])
            .await;

            assert!(
                fixture_client(&base).search("Signal", 1, 20).await.is_err(),
                "{second}"
            );
            assert_eq!(requests.lock().unwrap().len(), 2);
        }
    }

    #[tokio::test]
    async fn search_surfaces_a_hijacked_network_instead_of_an_empty_list() {
        let (base, requests) = fixture_server(vec![
            (200, "<html>portal</html>".into()),
            (403, "forbidden".into()),
        ])
        .await;

        let error = fixture_client(&base)
            .search("Signal", 1, 20)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("non-JSON"), "{error}");
        assert_eq!(requests.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn transient_failures_are_retried_before_falling_back() {
        let (base, requests) = fixture_server(vec![
            (503, "busy".into()),
            (200, musicu(r#"{"mid":"mid-1","name":"Signal"}"#)),
        ])
        .await;

        let songs = fixture_client(&base).search("Signal", 1, 20).await.unwrap();

        assert_eq!(songs[0].song_mid, "mid-1");
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests
            .iter()
            .all(|request| request_url(request).path() == "/cgi-bin/musicu.fcg"));
    }

    #[tokio::test]
    async fn dropped_connections_are_retried() {
        let (base, requests) = fixture_server(vec![
            (0, String::new()),
            (200, musicu(r#"{"mid":"mid-1","name":"Signal"}"#)),
        ])
        .await;

        let songs = fixture_client(&base).search("Signal", 1, 20).await.unwrap();

        assert_eq!(songs[0].song_mid, "mid-1");
        assert_eq!(requests.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn timeouts_are_not_retried_on_top_of_the_proxy_fallback() {
        let (base, accepted) = hanging_server().await;
        let http = Client::builder()
            .no_proxy()
            .read_timeout(Duration::from_millis(200))
            .build()
            .unwrap();
        let client =
            client_with_transport(&base, FallbackHttp::with_fallback(&http, &http, "qq-test"));

        assert!(client.search("Signal", 1, 20).await.is_err());
        assert!(client.get_lyrics("mid-1").await.is_err());

        // 搜索两个后端、取词一个，各自只有主通道加换代理的一次，不再叠加退避重试
        assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), 6);
    }

    #[tokio::test]
    async fn throttling_stops_the_whole_search() {
        let (base, requests) = fixture_server(vec![(429, "slow down".into())]).await;

        let error = fixture_client(&base)
            .search("Signal", 1, 20)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("HTTP 429"), "{error}");
        assert_eq!(requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn retries_stop_after_the_limit() {
        let (base, requests) = fixture_server(vec![(502, "bad gateway".into()); 6]).await;

        let error = fixture_client(&base)
            .search("Signal", 1, 20)
            .await
            .unwrap_err();

        assert!(error.to_string().contains("HTTP 502"), "{error}");
        assert_eq!(requests.lock().unwrap().len(), 6);
    }

    #[tokio::test]
    async fn lyrics_ask_for_the_translation_and_decode_both_tracks() {
        let (base, requests) = fixture_server(vec![(
            200,
            r#"{"code":0,"req":{"code":0,"data":{"lyric":"WzAwOjAxLjAwXWhlbGxv","trans":"[00:01.00]你好\n[00:02.00]//"}}}"#
                .to_owned(),
        )])
        .await;

        let lyrics = fixture_client(&base)
            .get_lyrics("003WFMXk4O5ywc")
            .await
            .unwrap();

        assert_eq!(
            lyrics,
            (
                Some("[00:01.00]hello".to_owned()),
                Some("[00:01.00]你好\n[00:02.00]//".to_owned())
            )
        );
        let requests = requests.lock().unwrap();
        let request = &requests[0];
        assert_eq!(request_url(request).path(), "/cgi-bin/musicu.fcg");
        assert_eq!(query(request, "format").as_deref(), Some("json"));
        assert_eq!(
            header(request, "Referer").as_deref(),
            Some("https://y.qq.com/")
        );
        let data: Value = serde_json::from_str(&query(request, "data").unwrap()).unwrap();
        assert_eq!(data["comm"], json!({"ct": 11, "cv": "1003006"}));
        assert_eq!(data["req"]["module"], "music.musichallSong.PlayLyricInfo");
        assert_eq!(data["req"]["method"], "GetPlayLyricInfo");
        assert_eq!(
            data["req"]["param"],
            json!({"songMID": "003WFMXk4O5ywc", "trans": 1, "qrc": 0, "crypt": 0})
        );
    }

    #[tokio::test]
    async fn lyric_rejections_are_empty_and_unreadable_responses_are_errors() {
        let (base, requests) = fixture_server(vec![
            (200, r#"{"req":{"code":0}}"#.into()),
            (200, r#"{"req":{"code":-1}}"#.into()),
            (200, "{}".into()),
            (200, "<html>portal</html>".into()),
            (404, "missing".into()),
        ])
        .await;
        let client = fixture_client(&base);

        for _ in 0..3 {
            assert_eq!(client.get_lyrics("mid-1").await.unwrap(), (None, None));
        }
        assert!(client.get_lyrics("mid-1").await.is_err());
        let missing = client.get_lyrics("mid-1").await.unwrap_err();
        assert!(missing.to_string().contains("HTTP 404"), "{missing}");
        assert_eq!(requests.lock().unwrap().len(), 5, "404 must not be retried");
    }
}
