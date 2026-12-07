//! macOS 上由系统 mDNSResponder 代为收发 mDNS：macOS 15 起本地网络隐私会拦截第三方进程
//! 自己收组播，自建 5353 套接字只能收到本机的包（TN3179 也建议改用系统 DNS-SD）。
//! 其他平台只编译 TXT 编解码

pub mod txt;

#[cfg(target_os = "macos")]
mod browse;
#[cfg(target_os = "macos")]
mod ffi;
#[cfg(target_os = "macos")]
mod register;

#[cfg(target_os = "macos")]
pub use browse::{BrowseEvent, Browser, ResolvedService};
#[cfg(target_os = "macos")]
pub use register::Registration;
