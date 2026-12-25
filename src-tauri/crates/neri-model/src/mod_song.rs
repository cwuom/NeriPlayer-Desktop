//! 模组音源里一首歌的可逆引用，与 Android `ModSongRef` 逐字节一致
//!
//! 歌曲编号由模组自己定义，应用只负责原样保存和交还，歌单、历史和同步都不需要理解它。
//! 卸载再装回同一个模组后，原来存下的歌仍然认得出

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use sha2::{Digest, Sha256};

const MEDIA_PREFIX: &str = "neri-mod://";
const AUDIO_PREFIX: &str = "v1:";
const MAX_ID_BYTES: usize = 6 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ModSongRef {
    pub mod_id: String,
    pub song_id: String,
}

impl ModSongRef {
    pub const CHANNEL: &'static str = "mod";

    pub fn audio_id(&self) -> String {
        format!("{AUDIO_PREFIX}{}:{}", self.mod_id, encode(&self.song_id))
    }

    pub fn media_uri(&self) -> String {
        let encoded = encode(&self.song_id);
        format!("{MEDIA_PREFIX}{}/song/{encoded}", self.mod_id)
    }

    /// 桌面端曲目 ID：`mod:v1:<模组编号>:<歌曲编号的 base64url>`
    pub fn track_id(&self) -> String {
        format!("{}:{}", Self::CHANNEL, self.audio_id())
    }

    /// Android 的歌曲编号是 Long，这里只用来兼容；去重和请求一律用完整引用
    pub fn numeric_id(&self) -> i64 {
        let digest = Sha256::digest(self.audio_id().as_bytes());
        let mut head = [0u8; 8];
        head.copy_from_slice(&digest[..8]);
        i64::from_be_bytes(head) | i64::MIN
    }

    pub fn from_track_id(raw: &str) -> Option<Self> {
        Self::from_audio_id(raw.strip_prefix(Self::CHANNEL)?.strip_prefix(':')?)
    }

    pub fn from_audio_id(raw: &str) -> Option<Self> {
        let (mod_id, encoded) = raw.strip_prefix(AUDIO_PREFIX)?.split_once(':')?;
        Self::from_encoded(mod_id, encoded)
    }

    pub fn from_media_uri(raw: &str) -> Option<Self> {
        let (mod_id, encoded) = raw.strip_prefix(MEDIA_PREFIX)?.split_once("/song/")?;
        Self::from_encoded(mod_id, encoded)
    }

    /// 只接受规范写法：同一首歌的引用必须逐字节相同，否则去重和缓存会各算各的
    fn from_encoded(mod_id: &str, encoded: &str) -> Option<Self> {
        if !is_mod_id(mod_id) || encoded.is_empty() || encoded.len() > MAX_ID_BYTES / 3 * 4 {
            return None;
        }
        let song_id = String::from_utf8(URL_SAFE_NO_PAD.decode(encoded).ok()?).ok()?;
        (encode(&song_id) == encoded).then(|| Self {
            mod_id: mod_id.to_owned(),
            song_id,
        })
    }
}

fn is_mod_id(raw: &str) -> bool {
    let allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    raw.bytes().next().is_some_and(allowed)
        && raw.contains('.')
        && raw.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| allowed(byte) || matches!(byte, b'_' | b'-'))
        })
}

fn encode(raw: &str) -> String {
    URL_SAFE_NO_PAD.encode(raw.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::models::SyncSong;

    fn song() -> ModSongRef {
        ModSongRef {
            mod_id: "com.example.my_mod".into(),
            song_id: "歌 / 1?&:{}".into(),
        }
    }

    #[test]
    fn every_representation_round_trips() {
        let song = song();
        let track_id = song.track_id();
        assert!(track_id.starts_with("mod:v1:com.example.my_mod:"));
        assert_eq!(ModSongRef::from_track_id(&track_id), Some(song.clone()));
        assert_eq!(
            ModSongRef::from_audio_id(&song.audio_id()),
            Some(song.clone())
        );
        assert_eq!(
            ModSongRef::from_media_uri(&song.media_uri()),
            Some(song.clone())
        );
        assert!(song.numeric_id() < 0);
    }

    #[test]
    fn malformed_references_are_refused() {
        for raw in [
            "v1:com.example:",
            "v1:com.example:YQ==",
            "v1:Com.Example:YQ",
            "v1:single:YQ",
            "v1:com..x:YQ",
            "v2:com.example:YQ",
            "com.example:YQ",
        ] {
            assert_eq!(ModSongRef::from_audio_id(raw), None, "{raw}");
        }
        assert_eq!(ModSongRef::from_track_id("subsonic:v1:a.b:YQ"), None);
        assert_eq!(ModSongRef::from_media_uri("neri-mod://a.b/list/YQ"), None);
    }

    #[test]
    fn synced_songs_are_recognised_by_either_field() {
        let song = song();
        let by_uri = SyncSong {
            media_uri: song.media_uri(),
            ..SyncSong::default()
        };
        let by_audio_id = SyncSong {
            channel_id: Some("mod".into()),
            audio_id: Some(song.audio_id()),
            ..SyncSong::default()
        };
        assert_eq!(by_uri.mod_song(), Some(song.clone()));
        let identity = by_audio_id.identity();
        assert_eq!(identity.album, "mod");
        assert_eq!(identity.id, song.numeric_id().to_string());
        assert_eq!(identity.stable_key(), by_uri.identity().stable_key());
    }
}
