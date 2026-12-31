use std::path::PathBuf;
use std::time::Duration;

/// 更新流程的错误。`code()` 给前端做本地化，`Display` 只用于日志
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("no internet connection")]
    Offline,
    /// 连不上 GitHub
    #[error("network error: {0}")]
    Network(String),
    /// 没有断，只是等不及：几乎下不动时 `needs` 是照当时的速度还要多久，
    /// 迟迟没有回应、不认 Range 时说不准，是 `None`
    #[error("too slow: {reason}")]
    TooSlow {
        reason: String,
        needs: Option<Duration>,
    },
    /// GitHub 和开启的代理都没能取到
    #[error("neither GitHub nor a proxy could be used: {0}")]
    ProxyUnreachable(String),
    /// 对方有答复，但没有给出文件（已下架、服务器出错）
    #[error("not available: {0}")]
    Unavailable(String),
    #[error("too many requests: {0}")]
    RateLimited(String),
    /// 证书不在有效期内，多半是电脑的日期或时间不对
    #[error("certificate is outside its validity period: {0}")]
    Clock(String),
    #[error("update manifest is invalid: {0}")]
    InvalidManifest(String),
    #[error("update signature does not match")]
    BadSignature,
    #[error("update signing key is invalid: {0}")]
    BadKey(String),
    #[error("{path} failed verification")]
    Corrupted { path: String },
    #[error("no update package for platform {0}")]
    NoPackageForPlatform(String),
    #[error("update was cancelled")]
    Cancelled,
    #[error("{0}")]
    Other(String),
}

impl UpdateError {
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    /// 稳定的错误码，前端据此选择提示文案
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io { source, .. } if source.kind() == std::io::ErrorKind::PermissionDenied => {
                "permission"
            }
            Self::Io { source, .. } if is_disk_full(source) => "diskFull",
            Self::Io { .. } => "io",
            Self::Offline => "offline",
            Self::Network(_) | Self::TooSlow { .. } => "network",
            Self::ProxyUnreachable(_) => "proxyUnreachable",
            Self::Unavailable(_) => "unavailable",
            Self::RateLimited(_) => "rateLimited",
            Self::Clock(_) => "clock",
            Self::InvalidManifest(_) | Self::NoPackageForPlatform(_) => "manifest",
            Self::BadSignature | Self::BadKey(_) => "signature",
            Self::Corrupted { .. } => "corrupted",
            Self::Cancelled => "cancelled",
            Self::Other(_) => "unknown",
        }
    }

    /// 没得到完整的答复：换一条线路也许就通了
    #[cfg(feature = "client")]
    pub(crate) fn is_unreachable(&self) -> bool {
        matches!(
            self,
            Self::Network(_) | Self::TooSlow { .. } | Self::Clock(_)
        )
    }

    /// 对方有答复，但给的不是我们要的文件
    #[cfg(feature = "client")]
    pub(crate) fn is_answer(&self) -> bool {
        matches!(
            self,
            Self::RateLimited(_)
                | Self::Unavailable(_)
                | Self::InvalidManifest(_)
                | Self::BadSignature
                | Self::Corrupted { .. }
        )
    }
}

pub(crate) fn is_disk_full(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{QuotaExceeded, StorageFull};
    matches!(error.kind(), StorageFull | QuotaExceeded)
}

pub type UpdateResult<T> = Result<T, UpdateError>;

/// 给 std::io::Result 附上出错路径
pub(crate) trait IoContext<T> {
    fn at(self, path: impl Into<PathBuf>) -> UpdateResult<T>;
}

impl<T> IoContext<T> for std::io::Result<T> {
    fn at(self, path: impl Into<PathBuf>) -> UpdateResult<T> {
        self.map_err(|source| UpdateError::io(path, source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    #[test]
    fn storage_failures_say_what_to_do_about_them() {
        let code = |kind: ErrorKind| UpdateError::io("x", kind.into()).code();
        assert_eq!(code(ErrorKind::StorageFull), "diskFull");
        assert_eq!(code(ErrorKind::QuotaExceeded), "diskFull");
        assert_eq!(code(ErrorKind::PermissionDenied), "permission");
        assert_eq!(code(ErrorKind::UnexpectedEof), "io");
        // 系统报的原始错误码也要认得
        let raw = if cfg!(windows) { 112 } else { 28 };
        let error = UpdateError::io("x", std::io::Error::from_raw_os_error(raw));
        assert_eq!(error.code(), "diskFull");
    }
}
