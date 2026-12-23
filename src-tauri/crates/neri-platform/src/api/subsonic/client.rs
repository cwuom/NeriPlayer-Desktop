use std::sync::Arc;
use std::time::Duration;

use md5::{Digest, Md5};
use rand::RngCore;
use reqwest::Response;
use serde_json::{Map, Value};
use url::Url;

use super::accounts::{AccountStore, Credentials};
use super::error::{FailureKind, SubsonicError, SubsonicResult};
use super::profile::ServerProfile;
use crate::api::transport::FallbackHttp;

const PROTOCOL_VERSION: &str = "1.16.1";
pub(super) const CLIENT_NAME: &str = "NeriPlayer";
/// 单次接口调用的总时限，含换代理重试和读完响应
const CALL_TIMEOUT: Duration = Duration::from_secs(15);
const RESPONSE_BYTES: usize = 4 * 1024 * 1024;
/// 歌单和收藏没有分页参数，每首歌约 1 KB，几千首就会超过普通上限
const UNPAGED_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const UNPAGED_METHODS: [&str; 2] = ["getPlaylist", "getStarred2"];

pub(super) type Object = Map<String, Value>;

/// 绑定到一个账号的接口客户端
#[derive(Clone)]
pub struct SubsonicClient {
    http: FallbackHttp,
    credentials: Credentials,
    /// 有它时，请求期间这份配置被修改或移除就丢弃结果
    guard: Option<(Arc<AccountStore>, ServerProfile)>,
    timeout: Duration,
}

impl SubsonicClient {
    pub fn new(http: FallbackHttp, credentials: Credentials) -> Self {
        Self {
            http,
            credentials,
            guard: None,
            timeout: CALL_TIMEOUT,
        }
    }

    pub fn with_store(self, store: Arc<AccountStore>) -> Self {
        let profile = self.credentials.profile.clone();
        self.with_guard(store, profile)
    }

    /// 修改账号时用新的信息验证，要盯住的却是还存着的那一份
    pub fn with_guard(mut self, store: Arc<AccountStore>, saved: ServerProfile) -> Self {
        self.guard = Some((store, saved));
        self
    }

    #[cfg(test)]
    pub(super) fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub(super) fn credentials(&self) -> &Credentials {
        &self.credentials
    }

    /// 验证地址、用户名和密码是否可用
    pub async fn ping(&self) -> SubsonicResult<()> {
        self.call("ping", &[]).await.map(drop)
    }

    /// 上报播放记录；写请求，读超时后不重发
    pub async fn scrobble(
        &self,
        song_id: &str,
        time_ms: Option<i64>,
        submission: bool,
    ) -> SubsonicResult<()> {
        let time = time_ms
            .filter(|time| *time > 0)
            .map(|time| time.to_string());
        let mut parameters = vec![
            ("id", song_id),
            ("submission", if submission { "true" } else { "false" }),
        ];
        if let Some(time) = &time {
            parameters.push(("time", time));
        }
        self.request("scrobble", &parameters, true).await.map(drop)
    }

    pub(super) async fn call(
        &self,
        method: &str,
        parameters: &[(&str, &str)],
    ) -> SubsonicResult<Object> {
        self.request(method, parameters, false).await
    }

    async fn request(
        &self,
        method: &str,
        parameters: &[(&str, &str)],
        write: bool,
    ) -> SubsonicResult<Object> {
        let result = tokio::time::timeout(self.timeout, self.exchange(method, parameters, write))
            .await
            .unwrap_or_else(|_| Err(FailureKind::Timeout.into()));
        if let Err(error) = &result {
            log::warn!(
                target: "subsonic",
                "{method} failed: {error}, code={:?}, status={:?}",
                error.code,
                error.http_status,
            );
        }
        if !self.is_current() {
            log::info!(target: "subsonic", "{method} discarded: the account changed while it was in flight");
            return Err(FailureKind::AccountUnavailable.into());
        }
        result
    }

    /// 账号没有被移除或改过；还没保存的账号没有这个问题
    fn is_current(&self) -> bool {
        self.guard
            .as_ref()
            .is_none_or(|(store, profile)| store.is_current(profile))
    }

    async fn exchange(
        &self,
        method: &str,
        parameters: &[(&str, &str)],
        write: bool,
    ) -> SubsonicResult<Object> {
        let url = signed_url(&self.credentials, method, parameters)?;
        let build = |client: &reqwest::Client| client.get(url.clone());
        // 等第一条通道失败的这段时间里账号可能已经移除，不能再用旧凭据补发
        let response = if write {
            self.http.send_once_if(build, || self.is_current()).await
        } else {
            self.http.send_if(build, || self.is_current()).await
        }
        .map_err(|error| SubsonicError::transport(&error))?;
        if !response.status().is_success() {
            return Err(SubsonicError::http(response.status(), response.headers()));
        }
        let limit = if UNPAGED_METHODS.contains(&method) {
            UNPAGED_RESPONSE_BYTES
        } else {
            RESPONSE_BYTES
        };
        let body = read_limited(response, limit)
            .await?
            .ok_or(FailureKind::InvalidResponse)?;
        parse_envelope(&body)
    }
}

/// 读出响应体；超过上限返回 None，不会先把整个响应收进内存
pub(super) async fn read_limited(
    mut response: Response,
    limit: usize,
) -> SubsonicResult<Option<Vec<u8>>> {
    let declared = response.content_length().unwrap_or(0);
    if declared > limit as u64 {
        return Ok(None);
    }
    let mut body = Vec::with_capacity(declared as usize);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| SubsonicError::transport(&error))?
    {
        if body.len() + chunk.len() > limit {
            return Ok(None);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Some(body))
}

fn parse_envelope(body: &[u8]) -> SubsonicResult<Object> {
    let mut document: Value =
        serde_json::from_slice(body).map_err(|_| FailureKind::InvalidResponse)?;
    let Some(Value::Object(root)) = document.get_mut("subsonic-response").map(Value::take) else {
        return Err(FailureKind::InvalidResponse.into());
    };
    if root.get("status").and_then(Value::as_str) == Some("ok") {
        return Ok(root);
    }
    Err(match error_code(&root) {
        Some(code) => SubsonicError::protocol(code),
        None => FailureKind::InvalidResponse.into(),
    })
}

pub(super) fn error_code(root: &Object) -> Option<i64> {
    root.get("error")?.get("code")?.as_i64()
}

/// 带一次性盐和令牌的真实地址；密码本身从不出现在请求里
pub(super) fn signed_url(
    credentials: &Credentials,
    method: &str,
    parameters: &[(&str, &str)],
) -> SubsonicResult<Url> {
    let mut salt = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut salt);
    signed_url_with_salt(credentials, method, parameters, &hex::encode(salt))
}

pub(super) fn signed_url_with_salt(
    credentials: &Credentials,
    method: &str,
    parameters: &[(&str, &str)],
    salt: &str,
) -> SubsonicResult<Url> {
    debug_assert!(method.bytes().all(|byte| byte.is_ascii_alphanumeric()));
    let mut url = Url::parse(&credentials.profile.base_url)
        .and_then(|base| base.join(&format!("rest/{method}.view")))
        .map_err(|_| FailureKind::InvalidInput)?;
    let token = hex::encode(Md5::digest(
        format!("{}{salt}", credentials.password).as_bytes(),
    ));
    url.query_pairs_mut()
        .append_pair("u", &credentials.profile.username)
        .append_pair("t", &token)
        .append_pair("s", salt)
        .append_pair("v", PROTOCOL_VERSION)
        .append_pair("c", CLIENT_NAME)
        .append_pair("f", "json")
        .extend_pairs(parameters);
    Ok(url)
}
