//! 自建音乐服务器（Navidrome / OpenSubsonic）歌曲的可逆引用，与 Android `ServerSongRef` 逐字节一致
//!
//! 引用只含本机配置编号和服务器的歌曲 ID，不含地址、用户名和任何认证信息，可以放心写进歌单、
//! 播放历史、缓存键和同步数据。请求需要的签名只在发送那一刻补上

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use sha2::{Digest, Sha256};

const MEDIA_PREFIX: &str = "neri-server://";
const MAX_ENCODED_ID: usize = 8192;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ServerSongRef {
    pub profile_id: String,
    pub song_id: String,
}

/// 占位地址指向的资源
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServerResourceKind {
    Stream,
    Download,
    Cover,
}

impl ServerResourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stream => "stream",
            Self::Download => "download",
            Self::Cover => "cover",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "stream" => Some(Self::Stream),
            "download" => Some(Self::Download),
            "cover" => Some(Self::Cover),
            _ => None,
        }
    }
}

impl ServerSongRef {
    pub const CHANNEL: &'static str = "subsonic";
    /// `.invalid` 按 RFC 2606 永远解析不到：没经过签名的占位地址发出去只会失败，不会连到别人的主机
    pub const RESOURCE_HOST: &'static str = "neri-server.invalid";

    pub fn new(profile_id: impl Into<String>, song_id: impl Into<String>) -> Self {
        Self {
            profile_id: profile_id.into(),
            song_id: song_id.into(),
        }
    }

    pub fn audio_id(&self) -> String {
        format!("v1:{}:{}", self.profile_id, encode_id(&self.song_id))
    }

    pub fn media_uri(&self) -> String {
        format!(
            "{MEDIA_PREFIX}{}/song/{}",
            self.profile_id,
            encode_id(&self.song_id)
        )
    }

    /// Android 的歌曲编号是 Long，这里只用来兼容；去重和请求一律用完整引用
    pub fn numeric_id(&self) -> i64 {
        surrogate_id(&format!("song:{}", self.audio_id()))
    }

    /// 桌面端曲目 ID：`subsonic:v1:<配置编号>:<歌曲 ID 的 base64url>`
    pub fn track_id(&self) -> String {
        format!("{}:{}", Self::CHANNEL, self.audio_id())
    }

    pub fn resource_url(&self, kind: ServerResourceKind) -> String {
        format!(
            "https://{}/v1/{}/{}/{}",
            Self::RESOURCE_HOST,
            self.profile_id,
            kind.as_str(),
            encode_id(&self.song_id)
        )
    }

    pub fn from_track_id(raw: &str) -> Option<Self> {
        Self::from_audio_id(raw.strip_prefix(Self::CHANNEL)?.strip_prefix(':')?)
    }

    pub fn from_audio_id(raw: &str) -> Option<Self> {
        let mut parts = raw.splitn(3, ':');
        if parts.next()? != "v1" {
            return None;
        }
        Self::from_encoded(parts.next()?, parts.next()?)
    }

    pub fn from_media_uri(raw: &str) -> Option<Self> {
        let mut parts = raw.strip_prefix(MEDIA_PREFIX)?.split('/');
        let profile = parts.next()?;
        if parts.next()? != "song" {
            return None;
        }
        let encoded = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        Self::from_encoded(profile, encoded)
    }

    /// 占位资源地址，形状不完全吻合的一律不认
    pub fn from_resource_url(raw: &str) -> Option<(Self, ServerResourceKind)> {
        let rest = raw
            .strip_prefix("https://")?
            .strip_prefix(Self::RESOURCE_HOST)?
            .strip_prefix("/v1/")?;
        let mut parts = rest.split('/');
        let profile = parts.next()?;
        let kind = ServerResourceKind::parse(parts.next()?)?;
        let encoded = parts.next()?;
        if parts.next().is_some() {
            return None;
        }
        Some((Self::from_encoded(profile, encoded)?, kind))
    }

    /// 占位主机的地址，不管后面的部分是否有效；这类地址绝不能原样发出去
    pub fn is_resource_url(raw: &str) -> bool {
        raw.strip_prefix("https://")
            .and_then(|rest| rest.strip_prefix(Self::RESOURCE_HOST))
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#', ':']))
    }

    /// 只接受规范写法：同一首歌的引用必须逐字节相同，否则去重和缓存会各算各的
    fn from_encoded(profile: &str, encoded: &str) -> Option<Self> {
        let canonical =
            uuid::Uuid::parse_str(profile).is_ok_and(|id| id.hyphenated().to_string() == profile);
        if !canonical || encoded.is_empty() || encoded.len() > MAX_ENCODED_ID {
            return None;
        }
        let song_id = String::from_utf8(URL_SAFE_NO_PAD.decode(encoded).ok()?).ok()?;
        if song_id.is_empty() || encode_id(&song_id) != encoded {
            return None;
        }
        Some(Self::new(profile, song_id))
    }
}

pub fn encode_id(raw: &str) -> String {
    URL_SAFE_NO_PAD.encode(raw.as_bytes())
}

/// 稳定且恒为负数的替代编号，不会与网易云等平台的正整数编号相撞
pub fn surrogate_id(raw: &str) -> i64 {
    let digest = Sha256::digest(raw.as_bytes());
    let mut head = [0u8; 8];
    head.copy_from_slice(&digest[..8]);
    i64::from_be_bytes(head) | i64::MIN
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::models::SyncSong;

    const PROFILE: &str = "0f5a9f0e-3c52-4f0b-9a36-0b6c1b6f0c11";

    fn song() -> ServerSongRef {
        ServerSongRef::new(PROFILE, "歌 / 1?&")
    }

    #[test]
    fn every_representation_round_trips() {
        let song = song();
        assert_eq!(
            ServerSongRef::from_audio_id(&song.audio_id()),
            Some(song.clone())
        );
        assert_eq!(
            ServerSongRef::from_media_uri(&song.media_uri()),
            Some(song.clone())
        );
        assert_eq!(
            ServerSongRef::from_track_id(&song.track_id()),
            Some(song.clone())
        );
        for kind in [
            ServerResourceKind::Stream,
            ServerResourceKind::Download,
            ServerResourceKind::Cover,
        ] {
            assert_eq!(
                ServerSongRef::from_resource_url(&song.resource_url(kind)),
                Some((song.clone(), kind))
            );
        }
    }

    #[test]
    fn formats_match_android() {
        let song = ServerSongRef::new(PROFILE, "abc");
        assert_eq!(song.audio_id(), format!("v1:{PROFILE}:YWJj"));
        assert_eq!(
            song.media_uri(),
            format!("neri-server://{PROFILE}/song/YWJj")
        );
        assert_eq!(
            song.resource_url(ServerResourceKind::Stream),
            format!("https://neri-server.invalid/v1/{PROFILE}/stream/YWJj")
        );
        assert!(song.numeric_id() < 0);
    }

    #[test]
    fn malformed_references_are_rejected() {
        let upper = PROFILE.to_ascii_uppercase();
        for raw in [
            "",
            "v1",
            "v2:0f5a9f0e-3c52-4f0b-9a36-0b6c1b6f0c11:YWJj",
            "v1:not-a-uuid:YWJj",
            "v1:0f5a9f0e-3c52-4f0b-9a36-0b6c1b6f0c11:",
            "v1:0f5a9f0e-3c52-4f0b-9a36-0b6c1b6f0c11:YWJj=",
            "v1:0f5a9f0e-3c52-4f0b-9a36-0b6c1b6f0c11:YWJ!",
            "v1:0f5a9f0e-3c52-4f0b-9a36-0b6c1b6f0c11:_w",
            // 末尾多余的非零位解码得到同样的字节，但不是规范写法
            "v1:0f5a9f0e-3c52-4f0b-9a36-0b6c1b6f0c11:YR",
        ] {
            assert_eq!(ServerSongRef::from_audio_id(raw), None, "{raw}");
        }
        assert_eq!(
            ServerSongRef::from_audio_id(&format!("v1:{upper}:YWJj")),
            None
        );
        for raw in [
            format!("neri-server://{PROFILE}/song/YWJj/extra"),
            format!("neri-server://{PROFILE}/song/YWJj?x=1"),
            format!("neri-server://user@{PROFILE}/song/YWJj"),
            format!("neri-server://{PROFILE}/album/YWJj"),
        ] {
            assert_eq!(ServerSongRef::from_media_uri(&raw), None, "{raw}");
        }
        assert_eq!(
            ServerSongRef::from_resource_url(&format!(
                "https://neri-server.invalid.example.com/v1/{PROFILE}/stream/YWJj"
            )),
            None
        );
        assert!(ServerSongRef::is_resource_url(
            "https://neri-server.invalid/x"
        ));
        assert!(!ServerSongRef::is_resource_url(
            "https://neri-server.invalid.example.com/x"
        ));
    }

    #[test]
    fn sync_identity_uses_either_reference() {
        let song = song();
        let by_uri = SyncSong {
            id: "1".into(),
            album: "Album".into(),
            media_uri: song.media_uri(),
            ..Default::default()
        };
        let by_audio = SyncSong {
            id: "2".into(),
            channel_id: Some("subsonic".into()),
            audio_id: Some(song.audio_id()),
            ..Default::default()
        };
        assert_eq!(by_uri.identity(), by_audio.identity());
        let identity = by_uri.identity();
        assert_eq!(identity.id, song.numeric_id().to_string());
        assert_eq!(identity.album, "subsonic");
        assert_eq!(identity.media_uri, song.media_uri());

        let foreign = SyncSong {
            channel_id: Some("netease".into()),
            audio_id: Some(song.audio_id()),
            ..by_audio
        };
        assert_eq!(foreign.server_song(), None);
    }
}
