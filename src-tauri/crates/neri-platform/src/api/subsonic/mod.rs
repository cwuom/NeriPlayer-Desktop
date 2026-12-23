//! Navidrome 与其它 OpenSubsonic 兼容服务器（对齐 Android platform/subsonic）
//!
//! 签名只在真正发请求时补上：模型、缓存、日志、错误和同步数据里只有不含凭据的引用。
//! 播放与下载地址是 `neri-server.invalid` 下的占位地址，封面是带账号指纹的普通地址，
//! 二者都经 [`resource`] 换成签名地址再发出去

pub mod accounts;
pub mod audio;
pub mod client;
pub mod cover;
mod error;
pub mod library;
pub mod lyrics;
mod profile;
pub mod resource;

pub use accounts::{AccountStore, Credentials};
pub use client::SubsonicClient;
pub use error::{FailureKind, SubsonicError, SubsonicResult};
pub use profile::ServerProfile;

#[cfg(test)]
mod tests;
