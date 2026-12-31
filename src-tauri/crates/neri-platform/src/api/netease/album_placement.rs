//! 一首歌在网易云专辑里的位置，写下载文件的标签时用（对齐 Android NeteaseAlbumPlacement）
use super::client::json_i64;
use super::errors::{non_blank, require_success};
use neri_common::error::{AppError, AppResult};
use serde_json::Value;

/// `album_artist` 是专辑自己的艺术家，不是这首歌的歌手：合作曲的歌手会多出几位，合辑里每首歌的歌手都不同
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlbumPlacement {
    pub album: String,
    pub album_artist: Option<String>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
}

impl AlbumPlacement {
    /// 歌曲改过专辑名之后，原来那张专辑里的曲目号对它就没有意义了
    pub fn is_for(&self, album: &str) -> bool {
        !self.album.is_empty() && album.trim().to_lowercase() == self.album.to_lowercase()
    }
}

/// 解析 `/api/song/detail`；平台上没有这首歌时是 `None`，业务码失败或没有歌曲列表时报错
pub(super) fn parse_album_placement(
    body: &Value,
    song_id: u64,
) -> AppResult<Option<AlbumPlacement>> {
    require_success(body, "NetEase song detail")?;
    let songs = body["songs"]
        .as_array()
        .ok_or_else(|| AppError::Api("NetEase song detail has no songs".into()))?;
    let song = songs
        .iter()
        .find(|song| json_i64(&song["id"]).and_then(|id| u64::try_from(id).ok()) == Some(song_id))
        .filter(|song| song["album"].is_object());
    Ok(song.map(|song| AlbumPlacement {
        album: non_blank(&song["album"]["name"]).unwrap_or_default(),
        album_artist: album_artist(&song["album"]),
        track_number: json_i64(&song["no"]).and_then(positive),
        disc_number: disc_number(&song["disc"]),
    }))
}

/// 旁边的 `artist` 里名字总是空的，只有 `artists` 能用；署了几位的专辑每首歌写法一致，不会把它拆开
fn album_artist(album: &Value) -> Option<String> {
    let names: Vec<_> = album["artists"]
        .as_array()?
        .iter()
        .filter_map(|artist| non_blank(&artist["name"]))
        .collect();
    (!names.is_empty()).then(|| names.join(" / "))
}

/// 碟号有 `1`、`01` 和 `1/2` 几种写法，也有 `Chapter 3` 这样认不出来的
fn disc_number(disc: &Value) -> Option<u32> {
    if let Some(number) = disc.as_i64() {
        return positive(number);
    }
    let text = disc.as_str()?.trim();
    let digits = text
        .find(|c: char| !c.is_ascii_digit())
        .map_or(text, |end| &text[..end]);
    digits.parse().ok().and_then(positive)
}

fn positive(number: i64) -> Option<u32> {
    u32::try_from(number).ok().filter(|number| *number > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn placement(song: Value) -> Option<AlbumPlacement> {
        parse_album_placement(&json!({"code": 200, "songs": [song]}), 1).unwrap()
    }

    #[test]
    fn the_album_names_its_own_artist_and_the_position() {
        let answer = json!({"id":1,"no":3,"disc":"01","artists":[{"name":"Empty old City"},{"name":"水槽"}],
            "album":{"name":"Strings in Owl","artist":{"name":""},"artists":[{"name":"Empty old City"}]}});
        assert_eq!(
            placement(answer),
            Some(AlbumPlacement {
                album: "Strings in Owl".into(),
                album_artist: Some("Empty old City".into()),
                track_number: Some(3),
                disc_number: Some(1),
            })
        );
    }

    #[test]
    fn several_album_artists_stay_together_and_blank_ones_are_left_out() {
        let artist = |album: Value| {
            placement(json!({"id":1,"album":album}))
                .unwrap()
                .album_artist
        };
        let several = json!({"name":"合辑","artists":[{"name":"华语群星"},null,{"name":" "},{"name":"群星"}]});
        assert_eq!(artist(several).as_deref(), Some("华语群星 / 群星"));
        assert_eq!(
            artist(json!({"name":"合辑","artists":[{"name":null}]})),
            None
        );
        assert_eq!(artist(json!({"name":"合辑","artist":{"name":""}})), None);
    }

    #[test]
    fn unusable_positions_are_unknown() {
        let position = |no: Value, disc: Value| {
            let found =
                placement(json!({"id":1,"no":no,"disc":disc,"album":{"name":"A"}})).unwrap();
            (found.track_number, found.disc_number)
        };
        assert_eq!(position(json!(0), json!("Chapter 3")), (None, None));
        assert_eq!(position(json!(2), json!("2/3")), (Some(2), Some(2)));
        assert_eq!(position(json!(3), Value::Null), (Some(3), None));
        assert_eq!(position(json!(-1), json!("")), (None, None));
    }

    #[test]
    fn a_missing_song_is_not_an_error_but_a_refused_request_is() {
        assert_eq!(placement(json!({"id":5,"album":{"name":"A"}})), None);
        assert_eq!(placement(json!({"id":1})), None);
        assert!(parse_album_placement(&json!({"code":-460}), 1).is_err());
        assert!(parse_album_placement(&json!({"code":200}), 1).is_err());
    }

    #[test]
    fn a_placement_only_counts_for_its_own_album() {
        let night = AlbumPlacement {
            album: "Night".into(),
            ..AlbumPlacement::default()
        };
        assert!(night.is_for(" night "));
        assert!(!night.is_for("Day"));
        assert!(!AlbumPlacement::default().is_for(""));
    }
}
