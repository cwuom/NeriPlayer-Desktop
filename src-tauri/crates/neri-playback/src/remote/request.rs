//! 发出一个 Range 请求：自建服务器的占位地址在发送时签名，其它直链复用已知的跳转目标

use neri_platform::api::mod_media::{self, MediaError};
use neri_platform::api::subsonic::{resource, FailureKind, SubsonicError};

use super::*;

#[derive(Debug)]
pub(super) enum RequestFailure {
    Transport(reqwest::Error),
    /// 自建服务器给出了带类别的失败，类别要一路带到界面
    Server(SubsonicError),
    /// 模组给的地址跳到了它不能访问的地方，再试也一样
    Refused(String),
}

impl From<MediaError> for RequestFailure {
    fn from(error: MediaError) -> Self {
        match error {
            MediaError::Transport(error) => Self::Transport(error),
            MediaError::Refused(message) => Self::Refused(message),
        }
    }
}

impl From<reqwest::Error> for RequestFailure {
    fn from(error: reqwest::Error) -> Self {
        Self::Transport(error)
    }
}

impl std::fmt::Display for RequestFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(error) => error.fmt(formatter),
            Self::Server(error) => error.fmt(formatter),
            Self::Refused(message) => message.fmt(formatter),
        }
    }
}

impl RequestFailure {
    /// 决定读取端是否重试：连不上和服务器暂时不可用可以重试，登录失效和文件不存在不行
    pub(super) fn io_kind(&self) -> io::ErrorKind {
        match self {
            Self::Transport(error) => classify_reqwest_error(error),
            Self::Refused(_) => io::ErrorKind::PermissionDenied,
            Self::Server(error) => match error.kind {
                FailureKind::Timeout => io::ErrorKind::TimedOut,
                FailureKind::Network | FailureKind::Server | FailureKind::RateLimited => {
                    io::ErrorKind::ConnectionAborted
                }
                _ => io::ErrorKind::PermissionDenied,
            },
        }
    }

    /// 换条连接再试一次可能就通
    pub(super) fn is_connection_failure(&self) -> bool {
        match self {
            Self::Transport(error) => error.is_connect() || error.is_timeout(),
            Self::Refused(_) => false,
            Self::Server(error) => {
                matches!(error.kind, FailureKind::Network | FailureKind::Timeout)
            }
        }
    }

    pub(super) fn into_app_error(self) -> AppError {
        match self {
            Self::Transport(error) => AppError::Network(error),
            Self::Server(error) => error.into(),
            Self::Refused(message) => AppError::Api(message),
        }
    }
}

pub(super) async fn send_range(
    client: &reqwest::Client,
    url: &str,
    referer: &str,
    (start, end): (u64, u64),
    timeout: Duration,
) -> Result<reqwest::Response, RequestFailure> {
    let decorate = |request: reqwest::RequestBuilder| {
        request
            .header(REFERER, referer)
            .header(USER_AGENT, playback_user_agent(url))
            .header(RANGE, format!("bytes={start}-{end}"))
            .timeout(timeout)
    };
    if mod_media::owner(url).is_some() {
        return Ok(mod_media::get(url, decorate).await?);
    }
    if resource::is_server_resource(url) {
        return resource::get_server(client, url, decorate)
            .await
            .map_err(RequestFailure::Server);
    }
    Ok(redirect::shared()
        .send(url, RedirectRoute::Reuse, |target| {
            decorate(client.get(target))
        })
        .await?)
}
