//! 曲库浏览：接口、分页与到应用模型的映射（对齐 Android SubsonicRepository）

use std::collections::{BTreeMap, HashSet};

use neri_model::{ServerSongRef, TrackInfo, TrackSource};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use super::audio::{AudioDetails, AUDIO_CACHE};
use super::client::{Object, SubsonicClient};
use super::cover::CoverReference;
use super::error::{FailureKind, SubsonicResult};
use super::profile::ServerProfile;

/// 协议规定的单页上限
pub const MAX_PAGE_SIZE: u32 = 500;
pub(super) const MAX_DURATION_SECS: u64 = 7 * 24 * 60 * 60;

/// 图片地址里出现这些参数说明它带着凭据，不能存进曲库缓存
const CREDENTIAL_PARAMETERS: [&str; 18] = [
    "u",
    "p",
    "t",
    "s",
    "user",
    "username",
    "password",
    "passwd",
    "token",
    "access_token",
    "apikey",
    "api_key",
    "authorization",
    "auth",
    "credentials",
    "secret",
    "salt",
    "signature",
];

/// 专辑，或服务器上的歌单（此时 `artist` 是歌单的主人）
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerAlbum {
    pub profile_id: String,
    pub id: String,
    pub name: String,
    pub artist: String,
    pub cover_url: Option<String>,
    pub song_count: u64,
    pub playlist: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerArtist {
    pub profile_id: String,
    pub id: String,
    pub name: String,
    pub cover_url: Option<String>,
    pub album_count: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerPage {
    pub albums: Vec<ServerAlbum>,
    pub artists: Vec<ServerArtist>,
    pub songs: Vec<TrackInfo>,
    pub has_more: bool,
    /// 歌手 ID 到他最后一首带封面歌曲的封面；服务器没给歌手图时顶替
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist_artwork: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AlbumOrder {
    Name,
    Newest,
    Recent,
    Frequent,
}

impl AlbumOrder {
    fn api_type(self) -> &'static str {
        match self {
            Self::Name => "alphabeticalByName",
            Self::Newest => "newest",
            Self::Recent => "recent",
            Self::Frequent => "frequent",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum BrowseRequest {
    Albums {
        order: AlbumOrder,
        offset: u32,
        size: u32,
    },
    /// 空关键词列出整个曲库
    Songs {
        query: String,
        offset: u32,
        size: u32,
    },
    SearchAlbums {
        query: String,
        offset: u32,
        size: u32,
    },
    SearchArtists {
        query: String,
        offset: u32,
        size: u32,
    },
    Artists,
    Playlists,
    Favorites,
    Random {
        size: u32,
    },
    Album {
        id: String,
    },
    Playlist {
        id: String,
    },
    /// 一位歌手及其全部专辑
    Artist {
        id: String,
    },
}

impl SubsonicClient {
    pub async fn browse(&self, request: &BrowseRequest) -> SubsonicResult<ServerPage> {
        match request {
            BrowseRequest::Albums {
                order,
                offset,
                size,
            } => self.albums(*order, *offset, *size).await,
            BrowseRequest::Songs {
                query,
                offset,
                size,
            } => self.search_songs(query, *offset, *size).await,
            BrowseRequest::SearchAlbums {
                query,
                offset,
                size,
            } => {
                let rows = self.search(query, "album", *offset, *size).await?;
                Ok(ServerPage {
                    has_more: rows.len() >= page_size(*size) as usize,
                    albums: self.map(&rows, album),
                    ..Default::default()
                })
            }
            BrowseRequest::SearchArtists {
                query,
                offset,
                size,
            } => {
                let rows = self.search(query, "artist", *offset, *size).await?;
                Ok(ServerPage {
                    has_more: rows.len() >= page_size(*size) as usize,
                    artists: self.map(&rows, artist),
                    ..Default::default()
                })
            }
            BrowseRequest::Artists => self.artists().await,
            BrowseRequest::Playlists => {
                let response = self.call("getPlaylists", &[]).await?;
                let rows = rows(required_object(&response, "playlists")?, "playlist", true)?;
                Ok(ServerPage {
                    albums: self.map(&first_of_each(rows), playlist),
                    ..Default::default()
                })
            }
            BrowseRequest::Favorites => {
                let response = self.call("getStarred2", &[]).await?;
                let rows = rows(required_object(&response, "starred2")?, "song", true)?;
                Ok(self.song_page(&first_of_each(rows)))
            }
            BrowseRequest::Random { size } => {
                let size = page_size(*size).to_string();
                let response = self.call("getRandomSongs", &[("size", &size)]).await?;
                let rows = rows(required_object(&response, "randomSongs")?, "song", true)?;
                Ok(self.song_page(&rows))
            }
            BrowseRequest::Album { id } => {
                let response = self.call("getAlbum", &[("id", id)]).await?;
                let entity = required_entity(&response, "album", id)?;
                Ok(ServerPage {
                    albums: vec![album(&self.credentials().profile, entity)],
                    ..self.song_page(&rows(entity, "song", true)?)
                })
            }
            BrowseRequest::Playlist { id } => {
                let response = self.call("getPlaylist", &[("id", id)]).await?;
                let entity = required_entity(&response, "playlist", id)?;
                // 歌单里同一首歌可以出现多次，和其它平台歌单一样只留第一次
                Ok(ServerPage {
                    albums: vec![playlist(&self.credentials().profile, entity)],
                    ..self.song_page(&first_of_each(rows(entity, "entry", true)?))
                })
            }
            BrowseRequest::Artist { id } => {
                let response = self.call("getArtist", &[("id", id)]).await?;
                let entity = required_entity(&response, "artist", id)?;
                Ok(ServerPage {
                    artists: vec![artist(&self.credentials().profile, entity)],
                    albums: self.map(&rows(entity, "album", true)?, album),
                    ..Default::default()
                })
            }
        }
    }

    async fn albums(
        &self,
        order: AlbumOrder,
        offset: u32,
        size: u32,
    ) -> SubsonicResult<ServerPage> {
        let size = page_size(size);
        let response = self
            .call(
                "getAlbumList2",
                &[
                    ("type", order.api_type()),
                    ("offset", &offset.to_string()),
                    ("size", &size.to_string()),
                ],
            )
            .await?;
        let rows = rows(required_object(&response, "albumList2")?, "album", true)?;
        Ok(ServerPage {
            has_more: rows.len() >= size as usize,
            albums: self.map(&rows, album),
            ..Default::default()
        })
    }

    async fn artists(&self) -> SubsonicResult<ServerPage> {
        let response = self.call("getArtists", &[]).await?;
        let mut found = Vec::new();
        for index in rows(required_object(&response, "artists")?, "index", false)? {
            found.extend(rows(index, "artist", true)?);
        }
        Ok(ServerPage {
            artists: self.map(&first_of_each(found), artist),
            ..Default::default()
        })
    }

    async fn search_songs(
        &self,
        query: &str,
        offset: u32,
        size: u32,
    ) -> SubsonicResult<ServerPage> {
        let rows = self.search(query, "song", offset, size).await?;
        Ok(ServerPage {
            has_more: rows.len() >= page_size(size) as usize,
            artist_artwork: Some(artist_artwork(&self.credentials().profile, &rows)),
            ..self.song_page(&rows)
        })
    }

    /// 一次只查一类：`search3` 三类结果各有各的偏移，混在一起没法翻页
    async fn search(
        &self,
        query: &str,
        category: &str,
        offset: u32,
        size: u32,
    ) -> SubsonicResult<Vec<Object>> {
        let (offset, size) = (offset.to_string(), page_size(size).to_string());
        let count = |name: &str| if name == category { size.as_str() } else { "0" };
        let offset_key = format!("{category}Offset");
        let mut response = self
            .call(
                "search3",
                &[
                    ("query", query.trim()),
                    ("songCount", count("song")),
                    ("albumCount", count("album")),
                    ("artistCount", count("artist")),
                    (&offset_key, &offset),
                ],
            )
            .await?;
        rows(required_object(&response, "searchResult3")?, category, true)?;
        Ok(
            match response
                .get_mut("searchResult3")
                .and_then(|result| result.get_mut(category))
                .map(Value::take)
            {
                Some(Value::Array(rows)) => rows
                    .into_iter()
                    .filter_map(|row| match row {
                        Value::Object(row) => Some(row),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            },
        )
    }

    fn map<R, T>(&self, rows: &[R], convert: fn(&ServerProfile, &Object) -> T) -> Vec<T>
    where
        R: std::borrow::Borrow<Object>,
    {
        rows.iter()
            .map(|row| convert(&self.credentials().profile, row.borrow()))
            .collect()
    }

    fn song_page<R: std::borrow::Borrow<Object>>(&self, rows: &[R]) -> ServerPage {
        ServerPage {
            songs: self.map(rows, song),
            ..Default::default()
        }
    }
}

fn page_size(size: u32) -> u32 {
    size.clamp(1, MAX_PAGE_SIZE)
}

pub(super) fn required_object<'a>(parent: &'a Object, name: &str) -> SubsonicResult<&'a Object> {
    parent
        .get(name)
        .and_then(Value::as_object)
        .ok_or_else(|| FailureKind::InvalidResponse.into())
}

/// 返回的编号必须就是请求的编号：有的反向代理会把别的响应缓存给这个地址
pub(super) fn required_entity<'a>(
    parent: &'a Object,
    name: &str,
    id: &str,
) -> SubsonicResult<&'a Object> {
    let entity = required_object(parent, name)?;
    if entity.get("id").and_then(Value::as_str) != Some(id) {
        return Err(FailureKind::InvalidResponse.into());
    }
    Ok(entity)
}

/// 列表缺失或为 null 就是空列表；有内容但形状不对说明响应不完整，不能当成空曲库
pub(super) fn rows<'a>(
    parent: &'a Object,
    name: &str,
    require_id: bool,
) -> SubsonicResult<Vec<&'a Object>> {
    let list = match parent.get(name) {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(list)) => list,
        Some(_) => return Err(FailureKind::InvalidResponse.into()),
    };
    list.iter()
        .map(|row| {
            row.as_object()
                .filter(|row| !require_id || !row_id(row).is_empty())
                .ok_or_else(|| FailureKind::InvalidResponse.into())
        })
        .collect()
}

fn row_id(row: &Object) -> &str {
    text(row, "id")
}

fn first_of_each(rows: Vec<&Object>) -> Vec<&Object> {
    let mut seen = HashSet::new();
    rows.into_iter()
        .filter(|row| seen.insert(row_id(row)))
        .collect()
}

fn text<'a>(row: &'a Object, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn count(row: &Object, key: &str) -> u64 {
    row.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// 名称缺失时显示编号，总好过一行空白
fn name_or_id(row: &Object, key: &str) -> String {
    match text(row, key) {
        name if name.trim().is_empty() => row_id(row).to_owned(),
        name => name.to_owned(),
    }
}

fn cover(profile: &ServerProfile, row: &Object) -> Option<String> {
    let id = text(row, "coverArt");
    if id == "null" {
        return None;
    }
    CoverReference::create(profile, id)
}

fn song(profile: &ServerProfile, row: &Object) -> TrackInfo {
    let reference = ServerSongRef::new(&profile.id, row_id(row));
    AUDIO_CACHE.remember(
        reference.clone(),
        profile.revision,
        AudioDetails::from_song(row),
    );
    TrackInfo {
        id: reference.track_id(),
        title: name_or_id(row, "title"),
        artist: text(row, "artist").to_owned(),
        album: text(row, "album").to_owned(),
        duration_ms: count(row, "duration").min(MAX_DURATION_SECS) * 1000,
        source: TrackSource::Subsonic,
        url: String::new(),
        cover_url: cover(profile, row),
        added_at: 0,
        sync_payload: None,
        playlist_key: None,
    }
}

fn album(profile: &ServerProfile, row: &Object) -> ServerAlbum {
    ServerAlbum {
        profile_id: profile.id.clone(),
        id: row_id(row).to_owned(),
        name: name_or_id(row, "name"),
        artist: text(row, "artist").to_owned(),
        cover_url: cover(profile, row),
        song_count: count(row, "songCount"),
        playlist: false,
    }
}

fn playlist(profile: &ServerProfile, row: &Object) -> ServerAlbum {
    ServerAlbum {
        artist: text(row, "owner").to_owned(),
        playlist: true,
        ..album(profile, row)
    }
}

fn artist(profile: &ServerProfile, row: &Object) -> ServerArtist {
    ServerArtist {
        profile_id: profile.id.clone(),
        id: row_id(row).to_owned(),
        name: name_or_id(row, "name"),
        cover_url: cover(profile, row).or_else(|| public_image(text(row, "artistImageUrl"))),
        album_count: count(row, "albumCount"),
    }
}

/// 服务器转来的公开歌手图；带账号、片段或凭据参数的一律不要。
/// 界面的安全策略不放行 http 图片，留空才能换成这位歌手的歌曲封面
fn public_image(raw: &str) -> Option<String> {
    let url = Url::parse(raw.trim()).ok()?;
    let safe = url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.host_str() != Some(ServerSongRef::RESOURCE_HOST)
        && !url
            .query_pairs()
            .any(|(key, _)| CREDENTIAL_PARAMETERS.contains(&key.to_ascii_lowercase().as_str()));
    safe.then(|| url.into())
}

/// 按编号而不是名字对应歌手，同名歌手不会串图
fn artist_artwork(profile: &ServerProfile, songs: &[Object]) -> BTreeMap<String, String> {
    let mut artwork = BTreeMap::new();
    for song in songs {
        let Some(cover) = cover(profile, song) else {
            continue;
        };
        let direct = ["artistId", "albumArtistId"].map(|key| text(song, key));
        let listed = ["artists", "albumArtists"]
            .into_iter()
            .filter_map(|key| song.get(key)?.as_array())
            .flatten()
            .filter_map(|artist| artist.get("id")?.as_str());
        for id in direct.into_iter().chain(listed) {
            if !id.is_empty() {
                artwork.insert(id.to_owned(), cover.clone());
            }
        }
    }
    artwork
}
