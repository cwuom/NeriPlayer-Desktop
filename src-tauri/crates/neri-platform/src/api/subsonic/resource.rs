//! 媒体与封面请求的签名边界（对齐 Android SubsonicResourceInterceptor）
//!
//! 播放器、下载和局域网共享各自拼请求，但地址都从这里过一遍：占位地址换成签名地址，去掉来源头，
//! 再确认服务器回的确实是媒体。调用方手里始终是不含凭据的地址，缓存键、事件和日志因此不会泄漏签名

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use neri_common::error::{AppError, AppResult};
use neri_model::server_song::ServerResourceKind;
use neri_model::ServerSongRef;
use parking_lot::Mutex;
use regex::Regex;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, ORIGIN, RANGE, REFERER};
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use serde_json::Value;
use url::Url;

use super::accounts::{AccountStore, Credentials};
use super::client::{error_code, read_limited, signed_url, CLIENT_NAME};
use super::cover::{CoverReference, COVER_SIZE};
use super::error::{parse_message, FailureKind, SubsonicError, SubsonicResult};
use super::profile::ServerProfile;

const ERROR_BODY_BYTES: usize = 64 * 1024;
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// 用户名、令牌和盐；每次请求都不同，也不能留在任何记录里
const SIGNATURE_PARAMETERS: [&str; 3] = ["u", "t", "s"];

/// 选客户端用的信息：每台服务器各记各的通路，局域网里的那台不会影响公网上的那台
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerRoute {
    pub key: &'static str,
    pub local_network: bool,
}

impl ServerRoute {
    pub fn of(profile: &ServerProfile) -> Self {
        Self {
            key: route_key(&profile.id),
            local_network: profile.is_local_network(),
        }
    }
}

/// 路由记忆的键要求 'static；每个配置只登记一次，数量等于用户添加过的服务器数
fn route_key(profile_id: &str) -> &'static str {
    static KEYS: LazyLock<Mutex<HashMap<String, &'static str>>> = LazyLock::new(Mutex::default);
    KEYS.lock()
        .entry(profile_id.to_owned())
        .or_insert_with(|| Box::leak(format!("subsonic:{profile_id}").into_boxed_str()))
}

/// 自建服务器的占位媒体地址或带标记的封面，不管引用是否还有效
pub fn is_server_resource(url: &str) -> bool {
    ServerSongRef::is_resource_url(url) || CoverReference::is_marked(url)
}

/// 发送该资源要用的通路；账号已移除时返回 None，随后的签名会给出准确错误
pub fn route(url: &str) -> Option<ServerRoute> {
    if !is_server_resource(url) {
        return None;
    }
    let (credentials, ..) = resolve(AccountStore::shared(), url).ok()?;
    Some(ServerRoute::of(&credentials.profile))
}

/// 确认服务器真的给得出这份媒体：资料查得到，不代表有下载权限，文件也可能已经移走
pub async fn probe(client: &Client, url: &str) -> AppResult<()> {
    Ok(probe_from(AccountStore::shared(), client, url).await?)
}

pub(super) async fn probe_from(
    store: &AccountStore,
    client: &Client,
    url: &str,
) -> SubsonicResult<()> {
    let first_byte = async {
        let mut response = get_from(store, client, url, |request| {
            request.header(RANGE, "bytes=0-0")
        })
        .await?;
        let chunk = response.chunk().await;
        let chunk = chunk.map_err(|error| SubsonicError::transport(&error))?;
        match chunk {
            Some(bytes) if response.status().is_success() && !bytes.is_empty() => Ok(()),
            _ => Err(FailureKind::NotFound.into()),
        }
    };
    tokio::time::timeout(PROBE_TIMEOUT, first_byte)
        .await
        .unwrap_or_else(|_| Err(FailureKind::Timeout.into()))
}

type Signature = (Credentials, &'static str, Vec<(&'static str, String)>);

fn resolve(store: &AccountStore, url: &str) -> SubsonicResult<Signature> {
    if CoverReference::is_marked(url) {
        let cover = CoverReference::parse(url).ok_or(FailureKind::InvalidInput)?;
        return Ok((
            store.cover_credentials(&cover)?,
            "getCoverArt",
            cover_parameters(cover.cover_art_id),
        ));
    }
    let (song, kind) = ServerSongRef::from_resource_url(url).ok_or(FailureKind::InvalidInput)?;
    let credentials = store.credentials(&song.profile_id)?;
    let raw = |id: String| vec![("id", id), ("format", "raw".to_owned())];
    Ok(match kind {
        ServerResourceKind::Stream => (credentials, "stream", raw(song.song_id)),
        ServerResourceKind::Download => (credentials, "download", raw(song.song_id)),
        ServerResourceKind::Cover => (credentials, "getCoverArt", cover_parameters(song.song_id)),
    })
}

fn cover_parameters(id: String) -> Vec<(&'static str, String)> {
    vec![("id", id), ("size", COVER_SIZE.to_owned())]
}

/// 真正要连接的地址；普通地址原样返回
pub(super) fn outgoing<'a>(store: &AccountStore, url: &'a str) -> SubsonicResult<Cow<'a, str>> {
    if !is_server_resource(url) {
        return Ok(Cow::Borrowed(url));
    }
    let (credentials, method, parameters) = resolve(store, url)?;
    let parameters: Vec<(&str, &str)> = parameters
        .iter()
        .map(|(key, value)| (*key, value.as_str()))
        .collect();
    Ok(Cow::Owned(
        signed_url(&credentials, method, &parameters)?.into(),
    ))
}

/// 发一个媒体或封面 GET。`decorate` 照常加请求头，其它平台的地址原样发送；
/// 自建服务器的请求去掉来源与登录头，拿不到媒体时返回带类别的错误
pub async fn get(
    client: &Client,
    url: &str,
    decorate: impl FnOnce(RequestBuilder) -> RequestBuilder,
) -> AppResult<Response> {
    if !is_server_resource(url) {
        return decorate(client.get(url))
            .send()
            .await
            .map_err(|error| AppError::Network(error.without_url()));
    }
    Ok(get_server(client, url, decorate).await?)
}

/// 只用于 [`is_server_resource`] 的地址，保留失败类别供播放器决定要不要重试
pub async fn get_server(
    client: &Client,
    url: &str,
    decorate: impl FnOnce(RequestBuilder) -> RequestBuilder,
) -> SubsonicResult<Response> {
    get_from(AccountStore::shared(), client, url, decorate).await
}

/// 自建服务器已经说明了失败原因；换一种取法重来只会得到同样的结果
pub fn is_failure(error: &AppError) -> bool {
    matches!(error, AppError::Api(message) if message.starts_with("subsonic:"))
}

/// 过一会儿再试可能就好的失败，下载据此重试
pub fn is_transient_failure(error: &AppError) -> bool {
    let AppError::Api(message) = error else {
        return false;
    };
    let Some((code, _)) = parse_message(message) else {
        return false;
    };
    [
        FailureKind::Network,
        FailureKind::Timeout,
        FailureKind::Server,
        FailureKind::RateLimited,
    ]
    .iter()
    .any(|kind| kind.code() == code)
}

/// 服务器要求多久之后再来（Retry-After）
pub fn requested_wait(error: &AppError) -> Option<Duration> {
    match error {
        AppError::Api(message) => parse_message(message)?.1,
        _ => None,
    }
}

/// 可以留到下次比对的响应地址：本应用签过名的去掉用户名、令牌和盐，其它平台的原样返回
pub fn public_location(url: &Url) -> String {
    let signed = url.path().contains("/rest/")
        && url
            .query_pairs()
            .any(|(key, value)| key == "c" && value == CLIENT_NAME);
    if !signed {
        return url.to_string();
    }
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .into_owned()
        .filter(|(key, _)| !SIGNATURE_PARAMETERS.contains(&key.as_str()))
        .collect();
    let mut public = url.clone();
    public.query_pairs_mut().clear().extend_pairs(kept);
    public.into()
}

pub(super) async fn get_from(
    store: &AccountStore,
    client: &Client,
    url: &str,
    decorate: impl FnOnce(RequestBuilder) -> RequestBuilder,
) -> SubsonicResult<Response> {
    let target = outgoing(store, url)?;
    let (client, request) = decorate(client.get(target.as_ref())).build_split();
    let mut request = request.map_err(|_| FailureKind::InvalidInput)?;
    for header in [AUTHORIZATION, COOKIE, ORIGIN, REFERER] {
        request.headers_mut().remove(header);
    }
    let response = client
        .execute(request)
        .await
        .map_err(|error| SubsonicError::transport(&error))?;
    ensure_media(response).await
}

/// 416 原样交还：调用方要靠 Content-Range 分清是读到末尾还是偏移无效
async fn ensure_media(response: Response) -> SubsonicResult<Response> {
    if response.status() == StatusCode::RANGE_NOT_SATISFIABLE {
        return Ok(response);
    }
    if !response.status().is_success() {
        let error = SubsonicError::http(response.status(), response.headers());
        log::warn!(target: "subsonic", "resource request failed: {error}, status={:?}", error.http_status);
        return Err(error);
    }
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let is_document = ["xml", "json", "html"]
        .iter()
        .any(|kind| content_type.contains(kind))
        && !content_type.starts_with("image/");
    if !is_document {
        return Ok(response);
    }
    // 协议错误藏在 HTTP 200 里；这样的响应存进缓存就会变成一首放不出来的歌
    let body = read_limited(response, ERROR_BODY_BYTES)
        .await?
        .unwrap_or_default();
    let code = document_error_code(&body);
    log::warn!(target: "subsonic", "resource request returned a document, code={code:?}");
    Err(match code {
        Some(code) => SubsonicError::protocol(code),
        None => FailureKind::InvalidResponse.into(),
    })
}

pub(super) fn document_error_code(body: &[u8]) -> Option<i64> {
    static XML_CODE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"<error\b[^>]*\bcode\s*=\s*["']([0-9]+)["']"#).expect("valid pattern")
    });
    if let Ok(Value::Object(document)) = serde_json::from_slice(body) {
        return error_code(document.get("subsonic-response")?.as_object()?);
    }
    XML_CODE
        .captures(&String::from_utf8_lossy(body))?
        .get(1)?
        .as_str()
        .parse()
        .ok()
}
