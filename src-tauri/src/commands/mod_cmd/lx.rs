//! 洛雪脚本只会按编号给地址，歌由应用已有的搜索来找。缩写是脚本里用的那几个

use std::collections::BTreeMap;

use neri_common::error::{AppError, AppResult};
use neri_platform::api::kugou::{self, KugouSong};
use neri_platform::api::netease::client::NeteaseSearchResult;
use neri_platform::api::qq::client::QqSearchResult;
use serde::Serialize;
use tauri::State;

use crate::state::AppState;

const NETEASE_PAGE: u32 = 30;
const QQ_PAGE: u32 = 20;

/// 一首歌在平台上的编号，字段的含义与洛雪脚本收到的一致
#[derive(Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LxSongId {
    songmid: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    album_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    song_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_mid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    album_mid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hash: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    hashes: BTreeMap<&'static str, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    album_audio_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LxSong {
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
    cover_url: Option<String>,
    id: LxSongId,
}

impl From<QqSearchResult> for LxSong {
    fn from(song: QqSearchResult) -> Self {
        // 没有数字编号时别的编号也不给，和手机端存下的才是同一个编号
        let album_mid = song.song_id.and_then(|_| song.album_mid.clone());
        Self {
            cover_url: song.cover_url(),
            artist: song.artists.join(" / "),
            title: song.song_name,
            album: song.album_name,
            duration_ms: song.duration_ms,
            id: LxSongId {
                songmid: song.song_mid,
                album_id: album_mid.clone().unwrap_or_default(),
                media_mid: song.song_id.and(song.media_mid),
                song_id: song.song_id.map(|id| id.to_string()),
                album_mid,
                ..LxSongId::default()
            },
        }
    }
}

impl From<KugouSong> for LxSong {
    fn from(song: KugouSong) -> Self {
        let files = [
            ("320k", song.high_quality_hash),
            ("flac", song.lossless_hash),
        ];
        Self {
            title: song.title,
            artist: song.artist,
            album: song.album,
            duration_ms: song.duration_ms,
            cover_url: song.cover_url,
            id: LxSongId {
                songmid: song.audio_id.unwrap_or_else(|| song.album_audio_id.clone()),
                album_id: song.album_id.unwrap_or_default(),
                hash: Some(song.hash),
                hashes: files
                    .into_iter()
                    .filter_map(|(quality, hash)| Some((quality, hash?)))
                    .collect(),
                album_audio_id: Some(song.album_audio_id),
                ..LxSongId::default()
            },
        }
    }
}

impl From<NeteaseSearchResult> for LxSong {
    fn from(song: NeteaseSearchResult) -> Self {
        Self {
            title: song.name,
            artist: song.artists.join(" / "),
            album: song.album,
            duration_ms: song.duration_ms,
            cover_url: song.cover_url,
            id: LxSongId {
                songmid: song.id.to_string(),
                ..LxSongId::default()
            },
        }
    }
}

fn listed<T>(songs: Vec<T>) -> Vec<LxSong>
where
    LxSong: From<T>,
{
    songs.into_iter().map(LxSong::from).collect()
}

/// `page` 从 1 开始，翻到头是空的
#[tauri::command]
pub async fn lx_search(
    platform: String,
    query: String,
    page: u32,
    state: State<'_, AppState>,
) -> AppResult<Vec<LxSong>> {
    let page = page.max(1);
    match platform.as_str() {
        "tx" => Ok(listed(state.qq().search(&query, page, QQ_PAGE).await?)),
        "kg" => Ok(listed(
            kugou::search(&state.transport("kugou"), &query, page).await?,
        )),
        "wy" => {
            let client = state.netease();
            let found = client.search_page(&query, NETEASE_PAGE, (page - 1) * NETEASE_PAGE);
            Ok(listed(found.await?.unwrap_or_default()))
        }
        _ => Err(AppError::Api(format!("unknown platform: {platform}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn id_of(song: impl Into<LxSong>) -> serde_json::Value {
        serde_json::to_value(song.into().id).unwrap()
    }

    fn qq(song_id: Option<u64>) -> QqSearchResult {
        QqSearchResult {
            song_mid: "mid".into(),
            song_name: "歌".into(),
            artists: vec!["甲".into(), "乙".into()],
            album_name: "专辑".into(),
            album_mid: Some("alb".into()),
            singer_mid: None,
            duration_ms: 1000,
            song_id,
            media_mid: Some("file".into()),
        }
    }

    #[test]
    fn qq_music_songs_carry_the_same_numbers_as_on_the_phone() {
        assert_eq!(
            id_of(qq(Some(7))),
            json!({"songmid": "mid", "albumId": "alb", "songId": "7", "mediaMid": "file", "albumMid": "alb"})
        );
        assert_eq!(id_of(qq(None)), json!({"songmid": "mid"}));
        let song = LxSong::from(qq(None));
        assert_eq!(song.artist, "甲 / 乙");
        assert!(song.cover_url.unwrap().contains("alb"));
    }

    #[test]
    fn kugou_songs_carry_one_file_per_quality() {
        let song = KugouSong {
            title: "歌".into(),
            artist: "甲".into(),
            album: String::new(),
            duration_ms: 1000,
            cover_url: None,
            hash: "A".into(),
            high_quality_hash: Some("B".into()),
            lossless_hash: None,
            audio_id: None,
            album_id: Some("9".into()),
            album_audio_id: "32".into(),
        };
        assert_eq!(
            id_of(song),
            json!({"songmid": "32", "albumId": "9", "hash": "A", "hashes": {"320k": "B"}, "albumAudioId": "32"})
        );
    }
}
