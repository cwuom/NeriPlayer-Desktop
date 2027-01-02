//! 供其他软件读取当前歌词的本机接口，兼容 SPW Lyrics 的 Local Lyrics API v1。
//! 只绑 127.0.0.1、只读、每个请求都要带令牌；协议说明见 docs/local-lyrics-api.md

mod hub;
mod protocol;
mod request;
mod server;
mod service;

pub use hub::{Hub, LyricsState, LyricsUpdate, PlaybackSample, Track};
pub use service::{LyricsApi, Status, StatusError};

/// 避开 SPW Lyrics 默认的 47831，两个软件可以同时开着
pub const DEFAULT_PORT: u16 = 47832;
/// 更小的端口在 Linux 和 macOS 上需要管理员权限
pub const MIN_PORT: u16 = 1024;
/// 整首歌带逐字时间的歌词通常不到 100 KB
pub const MAX_LYRICS_BYTES: usize = 1024 * 1024;

/// 生成访问令牌：32 字节随机数，只含请求头里不用转义的字符
pub fn generate_token() -> String {
    use base64::Engine as _;
    use rand::RngCore as _;

    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// 凭据存储里的令牌可能被改坏，放进请求头比较前先确认能用
pub fn is_valid_token(token: &str) -> bool {
    (32..=256).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

#[cfg(test)]
mod tests {
    use super::{generate_token, is_valid_token};

    #[test]
    fn generated_tokens_are_valid_and_differ() {
        let token = generate_token();
        assert!(is_valid_token(&token));
        assert_ne!(token, generate_token());
    }

    #[test]
    fn rejects_tokens_that_cannot_be_a_credential() {
        for token in [
            "",
            "short",
            &"a".repeat(257),
            &format!("{}\r\n", "a".repeat(40)),
        ] {
            assert!(!is_valid_token(token), "{token:?}");
        }
    }
}
