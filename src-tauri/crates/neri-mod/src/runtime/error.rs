use std::fmt;

use serde::Serialize;

use crate::manifest::Permission;

pub mod codes {
    //! 脚本里 `error.code` 的值，和 Android 端一致
    pub const DENIED: &str = "denied:";
    pub const DECLINED: &str = "declined";
    /// 没有连上对方的服务器，过一会儿可能就好了
    pub const NETWORK: &str = "network";
    /// 对方太久没有回答。再试很可能还是要等这么久
    pub const TIMEOUT: &str = "timeout";
    pub const EXPIRED: &str = "account-expired";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Place {
    pub file: String,
    pub line: u32,
}

/// 一次调用或请求没有做成。`message` 可能来自脚本，只能当普通文本展示
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CallError {
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// 出错的是哪个文件的第几行
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<Place>,
}

impl CallError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: None,
            at: None,
        }
    }

    pub fn coded(message: impl Into<String>, code: impl Into<String>) -> Self {
        Self {
            code: Some(code.into()),
            ..Self::new(message)
        }
    }

    pub fn denied(permission: Permission) -> Self {
        let message = format!("permission {} is not granted", permission.id());
        Self::denied_because(permission, message)
    }

    pub fn denied_because(permission: Permission, message: impl Into<String>) -> Self {
        Self::coded(message, format!("{}{}", codes::DENIED, permission.id()))
    }

    /// 问过用户，用户没有同意。脚本据此分得出是用户不想做，不是出了错
    pub fn declined() -> Self {
        Self::coded("the user did not agree", codes::DECLINED)
    }

    pub fn stopped() -> Self {
        Self::new("mod is not running")
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self::coded(message, codes::TIMEOUT)
    }

    pub fn is(&self, code: &str) -> bool {
        self.code.as_deref() == Some(code)
    }

    /// 写进日志时跟在说明后面
    pub(crate) fn place(&self) -> String {
        match &self.at {
            Some(at) => format!("\n    at {}:{}", at.file, at.line),
            None => String::new(),
        }
    }
}

impl fmt::Display for CallError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str(&self.message)
    }
}

impl std::error::Error for CallError {}

impl From<std::io::Error> for CallError {
    fn from(error: std::io::Error) -> Self {
        Self::new(error.to_string())
    }
}

impl From<String> for CallError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for CallError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}
