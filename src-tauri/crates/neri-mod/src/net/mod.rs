//! 模组唯一的联网出口。
//!
//! 客户端由宿主单独建：没有 Cookie、不跟随跳转，应用自己的登录信息不会被带出去。
//! 跳转由这里逐跳核对，防止白名单里的主机把请求转去别处

mod address;
mod body;

use std::collections::BTreeMap;
use std::error::Error as _;
use std::time::Duration;

use reqwest::header::{self, HeaderMap, HeaderName, HeaderValue};
use reqwest::{Client, Method, Response, StatusCode};
use serde::{Deserialize, Serialize};
use url::Url;

pub(crate) use address::is_local_host;
pub use address::{refuse_local, LocalAddressRefused};

use crate::manager::Mods;
use crate::manifest::{NetworkRule, Permission};
use crate::runtime::json::{json, read};
use crate::runtime::{codes, CallError, Json};
use crate::store::InstalledMod;
use crate::transforms;

const DEFAULT_TIMEOUT_MS: f64 = 15_000.0;
const MAX_TIMEOUT_MS: f64 = 60_000.0;
const MAX_REDIRECTS: usize = 5;
const MAX_REQUEST_BYTES: usize = 2 * 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

/// 宿主给的客户端。`local_allowed` 为假时，解析器要用 [`refuse_local`] 核对每个地址
pub trait HttpClients: Send + Sync {
    fn client(&self, local_allowed: bool) -> Result<Client, String>;
}

#[derive(Deserialize)]
struct FetchRequest {
    url: String,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default, rename = "bodyBase64")]
    body_base64: Option<String>,
    #[serde(default)]
    multipart: Option<Vec<(String, String)>>,
    #[serde(default)]
    timeout: Option<f64>,
    #[serde(default)]
    binary: bool,
    /// `manual` 时不跟随跳转，脚本自己读 location
    #[serde(default)]
    redirect: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FetchResponse {
    status: u16,
    status_text: &'static str,
    headers: BTreeMap<String, String>,
    url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body_base64: Option<String>,
}

/// 一次请求允许到达的范围，从用户授权算出
pub(crate) struct NetworkScope {
    rules: Vec<NetworkRule>,
    local_allowed: bool,
}

impl NetworkScope {
    pub(crate) fn of(installed: &InstalledMod) -> Self {
        let hosts = installed.allowed_hosts();
        Self {
            rules: hosts.into_iter().filter_map(NetworkRule::parse).collect(),
            local_allowed: installed.is_granted(Permission::LocalNetwork),
        }
    }

    pub(crate) fn require(&self, url: &Url) -> Result<(), CallError> {
        let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']);
        let port = url.port_or_known_default().unwrap_or_default();
        if !self.rules.iter().any(|rule| rule.matches(host, port)) {
            let message = format!("{host} is not in the allowed hosts of this mod");
            return Err(CallError::denied_because(Permission::Network, message));
        }
        if !self.local_allowed && url.host().is_some_and(|host| is_local_host(&host)) {
            return Err(local_denied(host));
        }
        Ok(())
    }
}

impl Mods {
    /// 应用替模组去取歌曲文件和封面以前核对一次，返回它能不能访问局域网。
    /// 模组给的地址在收下时核对过，这里只看跳转（`moved`）过去的主机；
    /// 模组已经卸载时，存下来的封面仍然可以从公网取
    pub fn admits(&self, mod_id: &str, url: &Url, moved: bool) -> Result<bool, CallError> {
        let scope = self.find(mod_id).map(|known| NetworkScope::of(&known));
        let local_allowed = scope.as_ref().is_some_and(|scope| scope.local_allowed);
        let checked = match &scope {
            Some(scope) if moved => scope.require(url),
            _ if !local_allowed && url.host().is_some_and(|host| is_local_host(&host)) => {
                Err(local_denied(url.host_str().unwrap_or_default()))
            }
            _ => Ok(()),
        };
        if let Err(error) = &checked {
            self.report(mod_id, 'w', &format!("media was not loaded: {error}"));
        }
        checked.map(|()| local_allowed)
    }
}

fn local_denied(host: &str) -> CallError {
    let message = format!("{host} is on this device or the local network");
    CallError::denied_because(Permission::LocalNetwork, message)
}

struct Outgoing {
    url: Url,
    method: Method,
    headers: HeaderMap,
    body: Option<Vec<u8>>,
}

pub(crate) async fn fetch(
    clients: &dyn HttpClients,
    scope: &NetworkScope,
    input: &Json,
) -> Result<Json, CallError> {
    let message: FetchRequest = read(input)?;
    let timeout = message.timeout.unwrap_or(DEFAULT_TIMEOUT_MS);
    let timeout = Duration::from_millis(timeout.clamp(1.0, MAX_TIMEOUT_MS) as u64);
    let follow = message.redirect.as_deref() != Some("manual");
    let client = clients.client(scope.local_allowed)?;
    let mut outgoing = Outgoing::new(&message)?;
    for hop in 0..=MAX_REDIRECTS {
        scope.require(&outgoing.url)?;
        let exchange = async {
            let response = outgoing.send(&client).await?;
            let next = if follow {
                outgoing.follow(&response)?
            } else {
                None
            };
            match next {
                Some(next) => Ok(Err(next)),
                None => describe(response, hop > 0, message.binary).await.map(Ok),
            }
        };
        let step: Result<_, CallError> = tokio::time::timeout(timeout, exchange)
            .await
            .unwrap_or_else(|_| Err(CallError::timeout("the server did not answer in time")));
        match step? {
            Ok(response) => return Ok(json(&response)),
            Err(next) => outgoing = next,
        }
    }
    Err("too many redirects".into())
}

impl Outgoing {
    fn new(message: &FetchRequest) -> Result<Self, CallError> {
        let url = Url::parse(&message.url)
            .ok()
            .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
            .ok_or_else(|| {
                let shown: String = message.url.chars().take(200).collect();
                CallError::new(format!("invalid url: {shown}"))
            })?;
        let method = message
            .method
            .as_deref()
            .unwrap_or("GET")
            .to_ascii_uppercase();
        let method = Method::from_bytes(method.as_bytes())
            .map_err(|_| CallError::new(format!("invalid method: {method}")))?;
        let mut headers = HeaderMap::new();
        for (name, value) in &message.headers {
            let wrong = || CallError::new(format!("invalid header: {name}"));
            let key = HeaderName::from_bytes(name.as_bytes()).map_err(|_| wrong())?;
            let value = HeaderValue::from_bytes(value.as_bytes()).map_err(|_| wrong())?;
            headers.insert(key, value);
        }
        // 只要自己解得开的压缩方式，不听脚本的。长度和目标由客户端按实际内容写
        for name in [
            header::CONTENT_LENGTH,
            header::HOST,
            header::TRANSFER_ENCODING,
        ] {
            headers.remove(name);
        }
        headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        let mut outgoing = Self {
            url,
            method,
            headers,
            body: None,
        };
        outgoing.fill(message)?;
        Ok(outgoing)
    }

    fn fill(&mut self, message: &FetchRequest) -> Result<(), CallError> {
        if self.method == Method::GET || self.method == Method::HEAD {
            return Ok(());
        }
        let bytes = if let Some(parts) = &message.multipart {
            let (kind, bytes) = body::form(parts);
            if let Ok(kind) = HeaderValue::from_str(&kind) {
                self.headers.insert(header::CONTENT_TYPE, kind);
            }
            bytes
        } else if let Some(encoded) = &message.body_base64 {
            transforms::decode_base64(encoded)?
        } else {
            message.body.clone().unwrap_or_default().into_bytes()
        };
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err("request body is too large".into());
        }
        self.body = Some(bytes);
        Ok(())
    }

    async fn send(&self, client: &Client) -> Result<Response, CallError> {
        let mut request = client
            .request(self.method.clone(), self.url.clone())
            .headers(self.headers.clone());
        if let Some(body) = &self.body {
            request = request.body(body.clone());
        }
        request
            .send()
            .await
            .map_err(|error| explain(&error, &self.url))
    }

    /// 要转去的下一个请求，不是跳转时为空
    fn follow(&self, response: &Response) -> Result<Option<Self>, CallError> {
        let keeps_body = match response.status() {
            StatusCode::MOVED_PERMANENTLY | StatusCode::FOUND | StatusCode::SEE_OTHER => false,
            StatusCode::TEMPORARY_REDIRECT | StatusCode::PERMANENT_REDIRECT => true,
            _ => return Ok(None),
        };
        let target = response
            .headers()
            .get(header::LOCATION)
            .and_then(|value| {
                self.url
                    .join(&String::from_utf8_lossy(value.as_bytes()))
                    .ok()
            })
            .filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host());
        let Some(target) = target else {
            return Ok(None);
        };
        let mut next = Self {
            url: target,
            method: self.method.clone(),
            headers: self.headers.clone(),
            body: self.body.clone(),
        };
        if !keeps_body {
            if next.method != Method::HEAD {
                next.method = Method::GET;
            }
            next.body = None;
            next.headers.remove(header::CONTENT_TYPE);
        } else if next.body.is_some() && self.url.scheme() == "https" && next.url.scheme() == "http"
        {
            // 加密发出去的登录表单，不能因为一次跳转就明文再发一遍
            return Err("redirect would resend the body without encryption".into());
        }
        // 换了主机就不再带上原来的凭据，和浏览器一致
        if next.url.origin() != self.url.origin() {
            next.headers.remove(header::AUTHORIZATION);
            next.headers.remove(header::COOKIE);
        }
        Ok(Some(next))
    }
}

async fn describe(
    response: Response,
    redirected: bool,
    binary: bool,
) -> Result<FetchResponse, CallError> {
    let url = response.url().clone();
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in response.headers() {
        let text = String::from_utf8_lossy(value.as_bytes());
        headers
            .entry(name.as_str().to_owned())
            .and_modify(|known| {
                known.push_str(", ");
                known.push_str(&text);
            })
            .or_insert_with(|| text.into_owned());
    }
    // 洛雪桌面版不跟随跳转，脚本会自己读 location；这里已经跟到底了，把最后一次的地址留给它
    if redirected {
        headers
            .entry("location".into())
            .or_insert_with(|| url.to_string());
    }
    let status = response.status();
    let kind = headers.get("content-type").cloned().unwrap_or_default();
    let mut described = FetchResponse {
        status: status.as_u16(),
        status_text: status.canonical_reason().unwrap_or_default(),
        headers,
        url: url.to_string(),
        body: None,
        body_base64: None,
    };
    // 有的接口直接跳转到歌曲文件，脚本要的只是最后的地址，整首歌不用下载
    let kind_lower = kind.to_ascii_lowercase();
    let is_media = kind_lower.starts_with("audio/") || kind_lower.starts_with("video/");
    if redirected && !binary && is_media {
        described.body = Some(String::new());
        return Ok(described);
    }
    let zipped = described
        .headers
        .get("content-encoding")
        .map(String::as_str)
        == Some("gzip");
    let mut bytes = receive(response, &url).await?;
    if zipped {
        bytes = body::unzip(&bytes, MAX_RESPONSE_BYTES)?;
        described.headers.remove("content-encoding");
        described.headers.remove("content-length");
    }
    if binary {
        described.body_base64 = Some(transforms::encode_base64(&bytes));
        return Ok(described);
    }
    let (text, lossless) = body::decode(&bytes, &kind);
    described.body = Some(text);
    // 当文字读会丢内容时，把原始字节一起带上
    if !lossless {
        described.body_base64 = Some(transforms::encode_base64(&bytes));
    }
    Ok(described)
}

async fn receive(mut response: Response, url: &Url) -> Result<Vec<u8>, CallError> {
    let too_large = || CallError::new("response body is too large");
    if response
        .content_length()
        .is_some_and(|size| size > MAX_RESPONSE_BYTES as u64)
    {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| explain(&error, url))?
    {
        if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// 没连上、连上又断了，和对方太久不答要分开：前一种马上再试多半就好了
fn explain(error: &reqwest::Error, url: &Url) -> CallError {
    let mut cause = error.source();
    let mut reason = None;
    while let Some(inner) = cause {
        if inner.is::<LocalAddressRefused>() {
            return local_denied(url.host_str().unwrap_or_default());
        }
        reason = Some(inner.to_string());
        cause = inner.source();
    }
    let reason = reason.unwrap_or_else(|| "the connection failed".into());
    let message = format!("{}: {reason}", url.host_str().unwrap_or_default());
    if error.is_timeout() {
        CallError::timeout(message)
    } else {
        CallError::coded(message, codes::NETWORK)
    }
}
