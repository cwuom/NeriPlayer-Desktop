//! QQ 音乐响应解析与搜索后端回退，对齐 Android QQMusicSearchParsing
//!
//! 响应读得到但内容不可用（运营商劫持页、业务码非 0、缺歌曲列表）一律算失败，
//! 只有接口真的回了空列表才算“没有结果”，否则网络问题会被显示成搜不到。

use super::client::QqSearchResult;
use neri_common::error::AppError;
use regex::Regex;
use serde_json::{Map, Value};
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::OnceLock;

const THROTTLED: u16 = 429;

#[derive(Debug)]
pub(super) enum QqFailure {
    /// 连接、超时、读响应体等网络层失败
    Transport(reqwest::Error),
    /// 非 2xx 状态码
    Http(u16),
    /// 响应能读到但内容不可用
    Response(String),
}

impl QqFailure {
    /// 只有网络抖动和 5xx 值得退避重试；429 说明已被限流，马上重试只会延长限制。
    /// 超时已经等满连接/读取时限，FallbackHttp 也换过代理重发，再叠加重试会把一次搜索拖到几分钟
    pub(super) fn is_retryable(&self) -> bool {
        match self {
            Self::Transport(error) => !error.is_timeout(),
            Self::Http(status) => (500..600).contains(status),
            Self::Response(_) => false,
        }
    }

    fn is_throttled(&self) -> bool {
        matches!(self, Self::Http(THROTTLED))
    }
}

impl fmt::Display for QqFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(error) => {
                write!(f, "{}", crate::api::transport::describe_error(error))
            }
            Self::Http(status) => write!(f, "QQ Music HTTP {status}"),
            Self::Response(message) => f.write_str(message),
        }
    }
}

impl From<QqFailure> for AppError {
    fn from(failure: QqFailure) -> Self {
        match failure {
            QqFailure::Transport(error) => AppError::Network(error),
            other => AppError::Api(other.to_string()),
        }
    }
}

fn failure(message: impl Into<String>) -> QqFailure {
    QqFailure::Response(message.into())
}

/// 兼容 BOM 与 JSONP 包装；其他非 JSON 内容视为网络被拦截，不当成“没有结果”
pub(super) fn parse_qq_json(text: &str) -> Result<Map<String, Value>, QqFailure> {
    static JSONP: OnceLock<Regex> = OnceLock::new();
    let jsonp = JSONP
        .get_or_init(|| Regex::new(r"^[\w.$]+\s*\(([\s\S]*)\)\s*;?$").expect("qq jsonp pattern"));
    let trimmed = text.trim().trim_start_matches('\u{feff}').trim();
    let payload = if trimmed.starts_with('{') {
        trimmed
    } else {
        jsonp
            .captures(trimmed)
            .and_then(|captures| captures.get(1))
            .map(|body| body.as_str().trim())
            .ok_or_else(|| {
                failure("QQ Music returned non-JSON content (blocked by the network or a captive portal?)")
            })?
    };
    serde_json::from_str(payload)
        .map_err(|error| failure(format!("QQ Music returned unparseable JSON: {error}")))
}

pub(super) fn parse_musicu_songs(
    root: &Map<String, Value>,
) -> Result<Vec<QqSearchResult>, QqFailure> {
    require_success(root, "musicu")?;
    let request = root
        .get("req")
        .and_then(Value::as_object)
        .ok_or_else(|| failure("QQ Music search response has no req"))?;
    require_success(request, "musicu.req")?;
    let body = request
        .get("data")
        .and_then(Value::as_object)
        .and_then(|data| data.get("body"))
        .and_then(Value::as_object)
        .ok_or_else(|| failure("QQ Music search response has no body"))?;
    // 真没结果时接口也会给空数组；连列表都没有说明响应不完整
    let items = match song_array(body, "item_song")? {
        Some(items) => items,
        None => body
            .get("song")
            .and_then(Value::as_object)
            .map(|song| song_array(song, "list"))
            .transpose()?
            .flatten()
            .ok_or_else(|| failure("QQ Music search response has no song list"))?,
    };
    require_songs(items, "musicu", |item| {
        let album = item.get("album").and_then(Value::as_object);
        song(
            clean_string(item, "mid"),
            clean_string(item, "name").or_else(|| clean_string(item, "title")),
            item.get("singer"),
            album.and_then(|album| clean_string(album, "mid")),
            album.and_then(|album| clean_string(album, "name")),
            item.get("interval"),
        )
        .map(|song| QqSearchResult {
            song_id: item.get("id").and_then(Value::as_u64).filter(|id| *id > 0),
            media_mid: item
                .get("file")
                .and_then(Value::as_object)
                .and_then(|file| clean_string(file, "media_mid")),
            ..song
        })
    })
}

pub(super) fn parse_legacy_songs(
    root: &Map<String, Value>,
) -> Result<Vec<QqSearchResult>, QqFailure> {
    require_success(root, "client_search_cp")?;
    let items = root
        .get("data")
        .and_then(Value::as_object)
        .and_then(|data| data.get("song"))
        .and_then(Value::as_object)
        .map(|song| song_array(song, "list"))
        .transpose()?
        .flatten()
        .ok_or_else(|| failure("QQ Music legacy search response has no song list"))?;
    require_songs(items, "client_search_cp", |item| {
        song(
            clean_string(item, "songmid"),
            clean_string(item, "songname"),
            item.get("singer"),
            clean_string(item, "albummid"),
            clean_string(item, "albumname"),
            item.get("interval"),
        )
        .map(|song| QqSearchResult {
            song_id: item
                .get("songid")
                .and_then(Value::as_u64)
                .filter(|id| *id > 0),
            media_mid: clean_string(item, "strMediaMid"),
            ..song
        })
    })
}

pub(super) type SearchBackend<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<QqSearchResult>, QqFailure>> + Send + 'a>>;

/// 依次尝试各个后端：有结果立即返回；有后端真的回了空列表就返回空；
/// 全部失败才返回第一个错误。遇到 429 立即停止，换后端继续请求只会让限流更久
pub(super) async fn search_with_fallback(
    backends: Vec<SearchBackend<'_>>,
) -> Result<Vec<QqSearchResult>, QqFailure> {
    let mut first_failure = None;
    let mut answered = false;
    for (index, backend) in backends.into_iter().enumerate() {
        match backend.await {
            Ok(songs) if !songs.is_empty() => return Ok(songs),
            Ok(_) => answered = true,
            Err(error) => {
                log::warn!(target: "qq", "QQ search backend {index} failed: {error}");
                let throttled = error.is_throttled();
                first_failure.get_or_insert(error);
                if throttled {
                    break;
                }
            }
        }
    }
    if answered {
        return Ok(Vec::new());
    }
    Err(first_failure.unwrap_or_else(|| failure("No QQ Music search backend available")))
}

fn song(
    mid: Option<String>,
    name: Option<String>,
    singers: Option<&Value>,
    album_mid: Option<String>,
    album_name: Option<String>,
    interval: Option<&Value>,
) -> Option<QqSearchResult> {
    let (song_mid, song_name) = (mid?, name?);
    let singers: Vec<&Map<String, Value>> = singers
        .and_then(Value::as_array)
        .map(|singers| singers.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default();
    Some(QqSearchResult {
        song_mid,
        song_name,
        artists: singers
            .iter()
            .filter_map(|singer| clean_string(singer, "name"))
            .collect(),
        album_name: album_name.unwrap_or_default(),
        album_mid,
        singer_mid: singers
            .iter()
            .find_map(|singer| clean_string(singer, "mid")),
        duration_ms: interval_seconds(interval).saturating_mul(1000),
        song_id: None,
        media_mid: None,
    })
}

fn interval_seconds(value: Option<&Value>) -> u64 {
    match value {
        Some(Value::Number(number)) => number
            .as_u64()
            .or_else(|| number.as_f64().map(|seconds| seconds.max(0.0) as u64))
            .unwrap_or(0),
        Some(Value::String(text)) => text.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

// 缺业务码说明响应不是搜索接口的（比如被替换成 {}），不能当作“没有结果”
fn require_success(object: &Map<String, Value>, at: &str) -> Result<(), QqFailure> {
    if is_null(object, "code") {
        return Err(failure(format!("QQ Music {at} response has no code")));
    }
    let code = require_integer(object, "code", at)?;
    let subcode = if is_null(object, "subcode") {
        0
    } else {
        require_integer(object, "subcode", at)?
    };
    if code != 0 || subcode != 0 {
        let message = clean_string(object, "message").or_else(|| clean_string(object, "msg"));
        return Err(failure(format!(
            "QQ Music {at} returned code={code} subcode={subcode}{}",
            message
                .map(|message| format!(": {message}"))
                .unwrap_or_default()
        )));
    }
    Ok(())
}

// "denied" 这类非整数不能按 0 读成成功
fn require_integer(object: &Map<String, Value>, name: &str, at: &str) -> Result<i64, QqFailure> {
    object
        .get(name)
        .and_then(Value::as_i64)
        .ok_or_else(|| failure(format!("QQ Music {at} {name} is not an integer")))
}

/// 列表非空却一首都解析不出来，说明字段结构变了；混合列表保留能用的
fn require_songs(
    items: &[Value],
    at: &str,
    parse: impl Fn(&Map<String, Value>) -> Option<QqSearchResult>,
) -> Result<Vec<QqSearchResult>, QqFailure> {
    let songs: Vec<_> = items
        .iter()
        .filter_map(Value::as_object)
        .filter_map(parse)
        .collect();
    if songs.is_empty() && !items.is_empty() {
        return Err(failure(format!(
            "QQ Music {at} returned {} items but no usable song",
            items.len()
        )));
    }
    Ok(songs)
}

/// 字段缺失返回 None 由调用方决定；存在却不是数组说明接口结构变了
fn song_array<'a>(
    object: &'a Map<String, Value>,
    name: &str,
) -> Result<Option<&'a [Value]>, QqFailure> {
    if is_null(object, name) {
        return Ok(None);
    }
    object
        .get(name)
        .and_then(Value::as_array)
        .map(|items| Some(items.as_slice()))
        .ok_or_else(|| failure(format!("QQ Music search response {name} is not an array")))
}

fn is_null(object: &Map<String, Value>, name: &str) -> bool {
    object.get(name).is_none_or(Value::is_null)
}

// 搜索结果里带 <em> 高亮和 HTML 实体
fn clean_string(object: &Map<String, Value>, name: &str) -> Option<String> {
    static TAG: OnceLock<Regex> = OnceLock::new();
    let tag = TAG.get_or_init(|| Regex::new(r"<[^>]*>").expect("qq highlight tag"));
    let raw = match object.get(name)? {
        Value::Null => return None,
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let cleaned = tag
        .replace_all(&raw, "")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn object(raw: &str) -> Map<String, Value> {
        serde_json::from_str(raw).unwrap()
    }

    fn ids(songs: &[QqSearchResult]) -> Vec<&str> {
        songs.iter().map(|song| song.song_mid.as_str()).collect()
    }

    #[test]
    fn json_parser_accepts_bom_and_jsonp_wrappers() {
        assert_eq!(parse_qq_json("\u{feff} {\"code\":0}").unwrap()["code"], 0);
        assert_eq!(
            parse_qq_json("MusicJsonCallback({\"code\":1});").unwrap()["code"],
            1
        );
        assert_eq!(
            parse_qq_json("callback ( {\"code\":2} )").unwrap()["code"],
            2
        );
    }

    #[test]
    fn json_parser_rejects_portal_pages_and_broken_payloads() {
        for text in [
            "<html>login</html>",
            "",
            "{\"code\":",
            "callback(<b>)",
            "callback([1])",
        ] {
            assert!(
                matches!(parse_qq_json(text), Err(QqFailure::Response(_))),
                "{text:?}"
            );
        }
        let portal = parse_qq_json("<html>{\"code\":0}</html>").unwrap_err();
        assert!(portal.to_string().contains("non-JSON"), "{portal}");
    }

    #[test]
    fn legacy_parser_reports_business_errors_instead_of_empty_results() {
        let error = parse_legacy_songs(&object(
            r#"{"code":0,"subcode":4000,"msg":"check privacy error!"}"#,
        ))
        .unwrap_err()
        .to_string();

        assert!(error.contains("subcode=4000"), "{error}");
        assert!(error.contains("check privacy error!"), "{error}");
        assert!(
            parse_legacy_songs(&object(r#"{"code":0,"data":{"song":{"list":[]}}}"#))
                .unwrap()
                .is_empty()
        );
        for raw in [
            r#"{}"#,
            r#"{"code":null}"#,
            r#"{"code":0,"data":null}"#,
            r#"{"code":0,"data":{"song":{}}}"#,
            r#"{"code":0,"data":{"song":{"list":{}}}}"#,
        ] {
            assert!(parse_legacy_songs(&object(raw)).is_err(), "{raw}");
        }
    }

    #[test]
    fn musicu_parser_accepts_the_nested_song_list_and_requires_a_body() {
        let nested = parse_musicu_songs(&object(
            r#"{"code":0,"req":{"code":0,"data":{"body":{"song":{"list":[{"mid":"m","name":"N &lt;Live&gt;"}]}}}}}"#,
        ))
        .unwrap();

        assert_eq!(ids(&nested), ["m"]);
        assert_eq!(nested[0].song_name, "N <Live>");
        assert!(nested[0].artists.is_empty());
        assert_eq!(nested[0].album_mid, None);
        assert_eq!(nested[0].duration_ms, 0);
        assert!(parse_musicu_songs(&object(
            r#"{"code":0,"req":{"code":0,"data":{"body":{"item_song":[]}}}}"#
        ))
        .unwrap()
        .is_empty());
        for raw in [
            r#"{"code":2000}"#,
            r#"{"code":0}"#,
            r#"{"code":0,"req":{"code":0,"data":{}}}"#,
            r#"{"code":0,"req":{"code":0,"data":{"body":{}}}}"#,
            r#"{"code":0,"req":{"code":0,"data":{"body":{"song":{}}}}}"#,
            r#"{"code":0,"req":{"code":0,"data":{"body":{"item_song":{}}}}}"#,
        ] {
            assert!(parse_musicu_songs(&object(raw)).is_err(), "{raw}");
        }
    }

    #[test]
    fn lists_without_usable_songs_and_non_integer_codes_are_failures() {
        for raw in [
            r#"{"code":0,"req":{"code":0,"data":{"body":{"item_song":[{"mid":"","name":"N"}]}}}}"#,
            r#"{"code":"denied","req":{"code":0,"data":{"body":{"item_song":[]}}}}"#,
            r#"{"code":0,"req":{"code":0,"subcode":"denied","data":{"body":{"item_song":[]}}}}"#,
            r#"{"code":0.0,"req":{"code":0,"data":{"body":{"item_song":[]}}}}"#,
        ] {
            assert!(parse_musicu_songs(&object(raw)).is_err(), "{raw}");
        }
        for raw in [
            r#"{"code":0,"data":{"song":{"list":[{"songmid":"","songname":"N"}]}}}"#,
            r#"{"code":"denied","data":{"song":{"list":[]}}}"#,
            r#"{"code":0,"subcode":"denied","data":{"song":{"list":[]}}}"#,
        ] {
            assert!(parse_legacy_songs(&object(raw)).is_err(), "{raw}");
        }

        // 混合列表只丢掉不完整的条目
        let mixed = parse_legacy_songs(&object(
            r#"{"code":0,"subcode":0,"data":{"song":{"list":[{"songmid":"","songname":"N"},{"songmid":"m","songname":"Song"}]}}}"#,
        ))
        .unwrap();
        assert_eq!(ids(&mixed), ["m"]);
    }

    #[test]
    fn songs_strip_highlight_markup_and_keep_album_and_singer_identity() {
        let songs = parse_musicu_songs(&object(
            r#"{"code":0,"req":{"code":0,"data":{"body":{"item_song":[
                {"mid":"mid-1","name":"<em>Signal</em>","singer":[{"name":"A","mid":""},{"name":"B &amp; C","mid":"singer-b"}],
                 "album":{"mid":"alb","name":"Album"},"interval":185,"id":97773,"file":{"media_mid":"file-1"}},
                {"mid":"mid-2","title":"Title Only","singer":null,"album":null,"interval":-5}
            ]}}}}"#,
        ))
        .unwrap();

        assert_eq!(ids(&songs), ["mid-1", "mid-2"]);
        assert_eq!(songs[0].song_name, "Signal");
        assert_eq!(songs[0].artists, ["A", "B & C"]);
        assert_eq!(songs[0].singer_mid.as_deref(), Some("singer-b"));
        assert_eq!(songs[0].album_mid.as_deref(), Some("alb"));
        assert_eq!(songs[0].album_name, "Album");
        assert_eq!(songs[0].duration_ms, 185_000);
        assert_eq!(songs[1].song_name, "Title Only");
        assert!(songs[1].artists.is_empty());
        assert_eq!(songs[1].duration_ms, 0);
        assert_eq!(songs[0].song_id, Some(97773));
        assert_eq!(songs[0].media_mid.as_deref(), Some("file-1"));
        assert_eq!(
            (songs[1].song_id, songs[1].media_mid.as_deref()),
            (None, None)
        );

        let legacy = parse_legacy_songs(&object(
            r#"{"code":0,"data":{"song":{"list":[{"songmid":"mid-1","songname":"Signal","singer":[{"name":"A","mid":"sa"}],"albummid":"alb","albumname":"Album","interval":"59","songid":5,"strMediaMid":"file-5"}]}}}"#,
        ))
        .unwrap();
        assert_eq!(legacy[0].artists, ["A"]);
        assert_eq!(legacy[0].singer_mid.as_deref(), Some("sa"));
        assert_eq!(legacy[0].album_name, "Album");
        assert_eq!(legacy[0].duration_ms, 59_000);
        assert_eq!(legacy[0].song_id, Some(5));
        assert_eq!(legacy[0].media_mid.as_deref(), Some("file-5"));
    }

    fn answer(songs: Vec<QqSearchResult>) -> SearchBackend<'static> {
        Box::pin(async move { Ok(songs) })
    }

    fn fail(error: QqFailure) -> SearchBackend<'static> {
        Box::pin(async move { Err(error) })
    }

    /// 被调用到就记下来，用来断言回退在该停的地方停住
    fn record_reach(reached: &AtomicBool) -> SearchBackend<'_> {
        Box::pin(async move {
            reached.store(true, Ordering::SeqCst);
            Ok(Vec::new())
        })
    }

    fn signal() -> QqSearchResult {
        QqSearchResult {
            song_mid: "mid".into(),
            song_name: "Signal".into(),
            artists: Vec::new(),
            album_name: String::new(),
            album_mid: None,
            singer_mid: None,
            duration_ms: 0,
            song_id: None,
            media_mid: None,
        }
    }

    #[tokio::test]
    async fn fallback_returns_the_first_backend_with_results() {
        let reached = AtomicBool::new(false);
        let songs = search_with_fallback(vec![
            fail(QqFailure::Http(503)),
            answer(vec![signal()]),
            record_reach(&reached),
        ])
        .await
        .unwrap();

        assert_eq!(ids(&songs), ["mid"]);
        assert!(!reached.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn fallback_stops_at_throttling_but_keeps_an_earlier_empty_answer() {
        let reached = AtomicBool::new(false);
        let songs = search_with_fallback(vec![
            answer(Vec::new()),
            fail(QqFailure::Http(429)),
            record_reach(&reached),
        ])
        .await
        .unwrap();

        assert!(songs.is_empty());
        assert!(!reached.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn fallback_reports_the_first_failure_when_every_backend_fails() {
        let error = search_with_fallback(vec![fail(failure("first")), fail(QqFailure::Http(503))])
            .await
            .unwrap_err();

        assert_eq!(error.to_string(), "first");
        assert!(QqFailure::Http(503).is_retryable());
        assert!(!QqFailure::Http(429).is_retryable());
        assert!(!QqFailure::Http(404).is_retryable());
        assert!(!failure("bad body").is_retryable());
    }
}
