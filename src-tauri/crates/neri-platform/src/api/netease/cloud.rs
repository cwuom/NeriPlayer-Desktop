//! 网易云云盘分页（对齐 Android `NeteaseCloudRequest` 与 `NeteaseCloudMapping`）。
//!
//! 只负责单页请求参数与响应解析；顺序翻页、重复页识别在前端，每页拿到就先上屏。

use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::client::json_i64;
use super::errors::{non_blank, require_success};
use neri_common::error::{AppError, AppResult};

pub const CLOUD_PAGE_PATH: &str = "/weapi/v1/cloud/get";
pub const CLOUD_PAGE_SIZE: u32 = 200;
const CLOUD_PAGE_LIMIT_MAX: u32 = 1000;
/// 前端按这个错误串切到「请先登录」状态（src/modules/netease/cloudSongs.ts），两边要一起改
pub const CLOUD_LOGIN_REQUIRED: &str = "NETEASE_CLOUD_LOGIN_REQUIRED";
const CODE_REQUIRES_LOGIN: i64 = 301;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NeteaseCloudSong {
    pub id: u64,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub album_id: u64,
    pub duration_ms: u64,
    /// 已升级为 https 的原图地址，尺寸参数由前端按列表或详情补
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NeteaseCloudPage {
    pub songs: Vec<NeteaseCloudSong>,
    /// 本页原始条目数（含解析不出的条目），用来推进 offset
    pub consumed: u32,
    pub total_count: u32,
    pub used_bytes: u64,
    pub max_bytes: u64,
    pub has_more: bool,
    /// 原始响应的摘要：服务端忽略 offset 时会原样重复同一页，前端据此停止翻页
    pub fingerprint: String,
}

pub fn cloud_login_required() -> AppError {
    AppError::Api(CLOUD_LOGIN_REQUIRED.into())
}

pub fn cloud_page_params(offset: u32, limit: u32) -> AppResult<Value> {
    if !(1..=CLOUD_PAGE_LIMIT_MAX).contains(&limit) {
        return Err(AppError::Api(format!(
            "NetEase cloud limit must be in 1..={CLOUD_PAGE_LIMIT_MAX}"
        )));
    }
    Ok(json!({"offset": offset.to_string(), "limit": limit.to_string()}))
}

/// 301 是登录态失效（如 MUSIC_U 过期），其余非 200 按业务码分类报错
pub fn parse_cloud_page(body: &Value, offset: u32) -> AppResult<NeteaseCloudPage> {
    if json_i64(&body["code"]) == Some(CODE_REQUIRES_LOGIN) {
        return Err(cloud_login_required());
    }
    require_success(body, "NetEase cloud")?;
    let items = body["data"].as_array();
    let consumed = items.map_or(0, Vec::len) as u32;
    let total_count = non_negative(&body["count"]) as u32;
    Ok(NeteaseCloudPage {
        songs: items
            .into_iter()
            .flatten()
            .filter_map(parse_cloud_song)
            .collect(),
        consumed,
        total_count,
        used_bytes: non_negative(&body["size"]),
        max_bytes: non_negative(&body["maxSize"]),
        has_more: resolve_has_more(body, offset, consumed, total_count),
        fingerprint: hex::encode(Sha256::digest(body.to_string().as_bytes())),
    })
}

/// 服务端给了 hasMore 就以它为准；count 只在缺字段时用来推算
fn resolve_has_more(body: &Value, offset: u32, consumed: u32, total_count: u32) -> bool {
    match body.get("hasMore") {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(flag)) => flag.eq_ignore_ascii_case("true"),
        Some(_) => false,
        None => consumed > 0 && u64::from(offset) + u64::from(consumed) < u64::from(total_count),
    }
}

/// simpleSong 缺失或字段为 null 时回退到条目自身的元数据（纯本地上传的歌没有 simpleSong）
fn parse_cloud_song(item: &Value) -> Option<NeteaseCloudSong> {
    let simple = item.get("simpleSong").filter(|song| song.is_object());
    let field = |key: &str| simple.map_or(&Value::Null, |song| &song[key]);
    let id = positive(field("id")).or_else(|| positive(&item["songId"]))?;
    let name = non_blank(field("name"))
        .or_else(|| non_blank(&item["songName"]))
        .or_else(|| file_stem(&item["fileName"]))?;
    let album = [field("al"), field("album")]
        .into_iter()
        .find(|album| album.is_object())
        .unwrap_or(&Value::Null);
    let artists = song_artists(simple);
    Some(NeteaseCloudSong {
        id,
        name,
        artist: if artists.is_empty() {
            non_blank(&item["artist"]).unwrap_or_default()
        } else {
            artists.join(" / ")
        },
        album: non_blank(&album["name"])
            .or_else(|| non_blank(&item["album"]))
            .unwrap_or_default(),
        album_id: positive(&album["id"]).unwrap_or(0),
        duration_ms: positive(field("dt"))
            .or_else(|| positive(&item["duration"]))
            .unwrap_or(0),
        cover_url: non_blank(&album["picUrl"])
            .or_else(|| non_blank(&item["cover"]))
            .and_then(https_cover),
    })
}

/// 对齐 Android parseNeteaseArtistsFromSongJson：ar 里没有有效歌手时再看 artists
fn song_artists(simple: Option<&Value>) -> Vec<String> {
    let names = |key: &str| -> Vec<String> {
        simple
            .and_then(|song| song[key].as_array())
            .into_iter()
            .flatten()
            .filter(|artist| positive(&artist["id"]).is_some())
            .filter_map(|artist| non_blank(&artist["name"]))
            .collect()
    };
    let primary = names("ar");
    if primary.is_empty() {
        names("artists")
    } else {
        primary
    }
}

fn file_stem(value: &Value) -> Option<String> {
    let file_name = non_blank(value)?;
    let stem = file_name
        .rsplit_once('.')
        .map_or(file_name.as_str(), |(stem, _)| stem);
    (!stem.trim().is_empty()).then(|| stem.to_string())
}

fn https_cover(raw: String) -> Option<String> {
    let url = match raw.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => raw,
    };
    url.starts_with("https://").then_some(url)
}

fn positive(value: &Value) -> Option<u64> {
    json_i64(value).filter(|id| *id > 0).map(|id| id as u64)
}

fn non_negative(value: &Value) -> u64 {
    json_i64(value).unwrap_or(0).max(0) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(body: Value, offset: u32) -> NeteaseCloudPage {
        parse_cloud_page(&body, offset).unwrap()
    }

    #[test]
    fn request_params_match_android_bounds() {
        assert_eq!(
            cloud_page_params(400, CLOUD_PAGE_SIZE).unwrap(),
            json!({"offset":"400","limit":"200"})
        );
        assert!(cloud_page_params(0, 1000).is_ok());
        assert!(cloud_page_params(0, 0).is_err());
        assert!(cloud_page_params(0, 1001).is_err());
        assert_eq!(CLOUD_PAGE_PATH, "/weapi/v1/cloud/get");
    }

    #[test]
    fn simple_songs_become_playable_tracks_and_fall_back_to_item_metadata() {
        let page = page(
            json!({
                "code": 200, "count": 3, "size": 1024, "maxSize": 2048, "hasMore": true,
                "data": [
                    {
                        "songId": 11, "fileName": "upload.mp3", "fileSize": 100,
                        "cover": "http://cover.test/item.jpg",
                        "simpleSong": {
                            "id": 11, "name": "Cloud Song", "dt": 1234,
                            "ar": [{"id": 7, "name": "Singer"}],
                            "al": {"id": 99, "name": "Cloud Album", "picUrl": "http://cover.test/album.jpg"}
                        }
                    },
                    {
                        "songId": 12, "fileName": "fallback.flac", "songName": "Fallback Song",
                        "artist": "Fallback Artist", "album": "Fallback Album", "duration": 4321,
                        "cover": "http://cover.test/fallback.jpg"
                    }
                ]
            }),
            0,
        );

        assert_eq!(
            (
                page.total_count,
                page.consumed,
                page.used_bytes,
                page.max_bytes
            ),
            (3, 2, 1024, 2048)
        );
        assert!(page.has_more);
        assert_eq!(
            page.songs,
            vec![
                NeteaseCloudSong {
                    id: 11,
                    name: "Cloud Song".into(),
                    artist: "Singer".into(),
                    album: "Cloud Album".into(),
                    album_id: 99,
                    duration_ms: 1234,
                    cover_url: Some("https://cover.test/album.jpg".into()),
                },
                NeteaseCloudSong {
                    id: 12,
                    name: "Fallback Song".into(),
                    artist: "Fallback Artist".into(),
                    album: "Fallback Album".into(),
                    album_id: 0,
                    duration_ms: 4321,
                    cover_url: Some("https://cover.test/fallback.jpg".into()),
                },
            ]
        );
    }

    #[test]
    fn null_and_non_string_metadata_is_ignored_instead_of_becoming_text() {
        let page = page(
            json!({
                "code": 200, "count": 4,
                "data": [
                    {"songId": 21, "fileName": null, "songName": null, "artist": null, "album": null,
                     "cover": 0, "simpleSong": {"id": 21, "name": null}},
                    {"songId": 22, "fileName": "plain.mp3", "songName": null, "artist": null,
                     "album": null, "cover": "https://cover.test/plain.jpg?v=1"},
                    {"songId": 23, "fileName": null, "songName": null},
                    {"songId": 24, "fileName": "no-cover.mp3", "artist": null, "album": null, "cover": 0}
                ]
            }),
            0,
        );

        assert_eq!(page.consumed, 4);
        let ids: Vec<_> = page.songs.iter().map(|song| song.id).collect();
        assert_eq!(ids, [22, 24]);
        assert_eq!(page.songs[0].name, "plain");
        assert_eq!(page.songs[0].artist, "");
        assert_eq!(page.songs[0].album, "");
        assert_eq!(
            page.songs[0].cover_url.as_deref(),
            Some("https://cover.test/plain.jpg?v=1")
        );
        assert_eq!(page.songs[1].name, "no-cover");
        assert_eq!(page.songs[1].cover_url, None);
    }

    #[test]
    fn file_name_is_the_last_title_fallback_and_unusable_items_are_skipped() {
        let page = page(
            json!({
                "code": 200, "count": 4, "hasMore": false,
                "data": [
                    null, 7,
                    {"songId": 0, "fileName": "invalid.mp3"},
                    {"songId": 13, "fileName": "  Untitled.mp3  "},
                    {"songId": 14, "fileName": "no name.mp3", "simpleSong": null},
                    {"songId": 15, "fileName": ".mp3"}
                ]
            }),
            0,
        );

        assert_eq!(page.consumed, 6);
        let names: Vec<_> = page
            .songs
            .iter()
            .map(|song| (song.id, song.name.as_str()))
            .collect();
        assert_eq!(names, [(13, "Untitled"), (14, "no name")]);
        assert!(page.songs.iter().all(|song| song.cover_url.is_none()));
        assert!(page.songs.iter().all(|song| song.artist.is_empty()));
    }

    #[test]
    fn artists_need_a_valid_id_and_fall_back_to_the_legacy_array() {
        let page = page(
            json!({
                "code": 200,
                "data": [
                    {"songId": 1, "artist": "Uploader", "simpleSong": {
                        "id": 1, "name": "A", "ar": [{"id": 0, "name": "Local"}]}},
                    {"songId": 2, "simpleSong": {
                        "id": "2", "name": "B", "ar": [], "artists": [{"id": 3, "name": " Legacy "}],
                        "album": {"id": 5, "name": "Old Album", "picUrl": "ftp://cover.test/x.jpg"}}}
                ]
            }),
            0,
        );

        assert_eq!(page.songs[0].artist, "Uploader");
        assert_eq!(page.songs[1].id, 2);
        assert_eq!(page.songs[1].artist, "Legacy");
        assert_eq!(page.songs[1].album, "Old Album");
        assert_eq!(page.songs[1].album_id, 5);
        assert_eq!(page.songs[1].cover_url, None);
    }

    #[test]
    fn has_more_is_derived_from_count_only_when_the_server_omits_it() {
        let first = json!({"code":200,"count":5,"data":[{"songId":1,"fileName":"a.mp3"},{"songId":2,"fileName":"b.mp3"}]});
        assert!(page(first, 0).has_more);
        let last = json!({"code":200,"count":5,"data":[{"songId":5,"fileName":"e.mp3"}]});
        assert!(!page(last, 4).has_more);
        let explicit = json!({"code":200,"count":100,"hasMore":false,"data":[{"songId":1,"fileName":"a.mp3"}]});
        assert!(!page(explicit, 0).has_more);
        let textual = json!({"code":200,"hasMore":"true","data":[]});
        assert!(page(textual, 0).has_more);
        let empty = page(json!({"code":200,"count":100,"data":[]}), 200);
        assert!(!empty.has_more);
        assert!(empty.songs.is_empty());
        assert_eq!(empty.consumed, 0);
    }

    #[test]
    fn negative_counters_are_clamped() {
        let page = page(
            json!({"code":200,"count":-3,"size":-1,"maxSize":"2048","data":[]}),
            0,
        );
        assert_eq!(
            (page.total_count, page.used_bytes, page.max_bytes),
            (0, 0, 2048)
        );
    }

    #[test]
    fn login_failures_and_business_errors_are_rejected() {
        let login = parse_cloud_page(&json!({"code":301,"message":"need login"}), 0).unwrap_err();
        assert_eq!(
            login.to_string(),
            format!("API error: {CLOUD_LOGIN_REQUIRED}")
        );
        let risk = parse_cloud_page(&json!({"code":-462,"message":"blocked"}), 0).unwrap_err();
        assert!(risk.to_string().contains("NETEASE_RISK_CONTROL code=-462"));
        assert!(parse_cloud_page(&json!({}), 0).is_err());
    }

    #[test]
    fn fingerprint_only_changes_with_the_response() {
        let body = json!({"code":200,"count":1,"data":[{"songId":1,"fileName":"a.mp3"}]});
        let same = page(body.clone(), 0).fingerprint;
        assert_eq!(page(body.clone(), 200).fingerprint, same);
        let other = json!({"code":200,"count":1,"data":[{"songId":2,"fileName":"a.mp3"}]});
        assert_ne!(page(other, 0).fingerprint, same);
    }
}
