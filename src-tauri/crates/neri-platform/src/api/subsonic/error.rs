use std::time::Duration;

use neri_common::error::AppError;
use reqwest::header::{HeaderMap, RETRY_AFTER};
use reqwest::StatusCode;

use crate::api::transport::describe_error;

const MAX_RETRY_AFTER_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    Authentication,
    /// 服务器不接受令牌认证（错误码 41～43）
    AuthMethod,
    /// 协议版本不兼容（错误码 20、30）
    Protocol,
    Forbidden,
    NotFound,
    RateLimited,
    Server,
    Network,
    Timeout,
    Tls,
    InvalidResponse,
    AccountUnavailable,
    ConfigChanged,
    InvalidInput,
    /// 本机的加密凭据读写失败
    Storage,
}

impl FailureKind {
    /// 前端按这个词选本地化文案，见 src/modules/server/errors.ts
    pub fn code(self) -> &'static str {
        match self {
            Self::Authentication => "auth",
            Self::AuthMethod => "auth_method",
            Self::Protocol => "protocol",
            Self::Forbidden => "forbidden",
            Self::NotFound => "missing",
            Self::RateLimited => "rate_limit",
            Self::Server => "service",
            Self::Network => "network",
            Self::Timeout => "timeout",
            Self::Tls => "tls",
            Self::InvalidResponse => "response",
            Self::AccountUnavailable => "unavailable",
            Self::ConfigChanged => "config_changed",
            Self::InvalidInput => "input",
            Self::Storage => "storage",
        }
    }
}

/// 服务器请求失败
///
/// 不保留服务器返回的错误原文：有的实现会把请求地址写进去，里面带着签名
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubsonicError {
    pub kind: FailureKind,
    /// 协议错误码
    pub code: Option<i64>,
    pub http_status: Option<u16>,
    pub retry_after_ms: Option<u64>,
}

pub type SubsonicResult<T> = Result<T, SubsonicError>;

impl From<FailureKind> for SubsonicError {
    fn from(kind: FailureKind) -> Self {
        Self {
            kind,
            code: None,
            http_status: None,
            retry_after_ms: None,
        }
    }
}

impl SubsonicError {
    pub fn protocol(code: i64) -> Self {
        let kind = match code {
            40 | 44 => FailureKind::Authentication,
            41..=43 => FailureKind::AuthMethod,
            50 => FailureKind::Forbidden,
            70 => FailureKind::NotFound,
            20 | 30 => FailureKind::Protocol,
            _ => FailureKind::InvalidResponse,
        };
        Self {
            code: Some(code),
            ..kind.into()
        }
    }

    pub fn http(status: StatusCode, headers: &HeaderMap) -> Self {
        let kind = match status.as_u16() {
            401 => FailureKind::Authentication,
            403 => FailureKind::Forbidden,
            404 => FailureKind::NotFound,
            429 => FailureKind::RateLimited,
            500..=599 => FailureKind::Server,
            _ => FailureKind::InvalidResponse,
        };
        Self {
            http_status: Some(status.as_u16()),
            retry_after_ms: headers
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| retry_after_ms(value, chrono::Utc::now().timestamp_millis())),
            ..kind.into()
        }
    }

    pub fn transport(error: &reqwest::Error) -> Self {
        let kind = if error.is_timeout() {
            FailureKind::Timeout
        } else if is_tls_failure(error) {
            FailureKind::Tls
        } else {
            FailureKind::Network
        };
        kind.into()
    }

    /// 服务器没有这个可选接口，或明确说没有数据
    pub fn is_optional_miss(&self) -> bool {
        match self.http_status {
            Some(status) => matches!(status, 404 | 501),
            None => matches!(self.code, Some(0 | 70)),
        }
    }
}

impl std::fmt::Display for SubsonicError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "subsonic:{}", self.kind.code())
    }
}

impl std::error::Error for SubsonicError {}

const RETRY_AFTER_FIELD: &str = " retry_after_ms=";

impl From<SubsonicError> for AppError {
    fn from(error: SubsonicError) -> Self {
        AppError::Api(match error.retry_after_ms {
            Some(wait) => format!("{error}{RETRY_AFTER_FIELD}{wait}"),
            None => error.to_string(),
        })
    }
}

/// 从转成 [`AppError`] 的失败里取回类别词和服务器要求的等待时间；不是服务器失败时返回 None
pub(super) fn parse_message(message: &str) -> Option<(&str, Option<Duration>)> {
    let rest = message.strip_prefix("subsonic:")?;
    Some(match rest.split_once(RETRY_AFTER_FIELD) {
        Some((code, wait)) => (code, wait.parse().ok().map(Duration::from_millis)),
        None => (rest, None),
    })
}

/// reqwest 不公开 TLS 错误类型，只能看原因链里的文字
fn is_tls_failure(error: &reqwest::Error) -> bool {
    if !error.is_connect() {
        return false;
    }
    let text = describe_error(error).to_ascii_lowercase();
    ["certificate", "handshake", "ssl", "tls"]
        .iter()
        .any(|word| text.contains(word))
}

fn retry_after_ms(value: &str, now_ms: i64) -> Option<u64> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(seconds.saturating_mul(1000).min(MAX_RETRY_AFTER_MS));
    }
    let at = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    let wait = at.timestamp_millis().saturating_sub(now_ms).max(0);
    Some((wait as u64).min(MAX_RETRY_AFTER_MS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_codes_map_to_android_kinds() {
        for (code, kind) in [
            (40, FailureKind::Authentication),
            (44, FailureKind::Authentication),
            (41, FailureKind::AuthMethod),
            (43, FailureKind::AuthMethod),
            (50, FailureKind::Forbidden),
            (70, FailureKind::NotFound),
            (20, FailureKind::Protocol),
            (30, FailureKind::Protocol),
            (0, FailureKind::InvalidResponse),
        ] {
            assert_eq!(SubsonicError::protocol(code).kind, kind, "{code}");
        }
    }

    #[test]
    fn retry_after_accepts_both_forms_and_is_capped() {
        assert_eq!(retry_after_ms(" 3 ", 0), Some(3_000));
        assert_eq!(retry_after_ms("999999999", 0), Some(MAX_RETRY_AFTER_MS));
        assert_eq!(
            retry_after_ms("Thu, 01 Jan 1970 00:00:10 GMT", 4_000),
            Some(6_000)
        );
        assert_eq!(
            retry_after_ms("Thu, 01 Jan 1970 00:00:10 GMT", 60_000),
            Some(0)
        );
        assert_eq!(retry_after_ms("soon", 0), None);
    }

    #[test]
    fn the_requested_wait_survives_the_conversion_to_an_app_error() {
        use super::super::resource::{is_failure, is_transient_failure, requested_wait};
        let headers = HeaderMap::from_iter([(RETRY_AFTER, "5".parse().unwrap())]);
        let limited: AppError = SubsonicError::http(StatusCode::TOO_MANY_REQUESTS, &headers).into();
        assert_eq!(
            limited.to_string(),
            "API error: subsonic:rate_limit retry_after_ms=5000"
        );
        assert!(is_failure(&limited) && is_transient_failure(&limited));
        assert_eq!(requested_wait(&limited), Some(Duration::from_secs(5)));

        let refused: AppError = SubsonicError::from(FailureKind::Forbidden).into();
        assert_eq!(refused.to_string(), "API error: subsonic:forbidden");
        assert!(!is_transient_failure(&refused));
        assert_eq!(requested_wait(&refused), None);
        assert_eq!(requested_wait(&AppError::Api("HTTP 429".into())), None);
    }

    #[test]
    fn only_a_missing_endpoint_or_empty_data_counts_as_optional() {
        let http = |status: u16| {
            SubsonicError::http(StatusCode::from_u16(status).unwrap(), &HeaderMap::new())
        };
        assert!(http(404).is_optional_miss());
        assert!(http(501).is_optional_miss());
        assert!(!http(500).is_optional_miss());
        assert!(SubsonicError::protocol(0).is_optional_miss());
        assert!(SubsonicError::protocol(70).is_optional_miss());
        assert!(!SubsonicError::protocol(40).is_optional_miss());
    }
}
