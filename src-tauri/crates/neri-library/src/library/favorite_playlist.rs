// 收藏平台歌单（对齐 Android FavoritePlaylistRepository.addFavorite / removeFavorite / updateFavoriteMeta）
//
// 每个来源的 id 与 browseId 必须与 Android 一致，否则同步后两端会各存一份同一个歌单
use serde::Deserialize;
use std::collections::HashSet;

use crate::library::playlist_usage::stable_youtube_music_id;
use crate::sync::models::{SyncFavoritePlaylist, SyncSong};
use neri_common::error::{AppError, AppResult};

pub const SOURCE_NETEASE: &str = "netease";
pub const SOURCE_NETEASE_ALBUM: &str = "neteaseAlbum";
pub const SOURCE_BILI: &str = "bili";
pub const SOURCE_YOUTUBE_MUSIC: &str = "youtubeMusic";

const BILI_REFERENCE_PREFIX: &str = "bili-playlist/v1/";
const BILI_KINDS: [&str; 4] = [
    "CREATED_FAVORITE",
    "COLLECTED_FAVORITE",
    "COLLECTION",
    "SERIES",
];

/// 详情页上报的歌单信息
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistFavoriteInput {
    pub source: String,
    /// 网易歌单 / 专辑、B 站收藏夹 / 合集的数字 id；YouTube Music 由 playlistId 推导
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub cover_url: String,
    #[serde(default)]
    pub track_count: i32,
    #[serde(default)]
    pub browse_id: Option<String>,
    #[serde(default)]
    pub playlist_id: Option<String>,
    #[serde(default)]
    pub subtitle: Option<String>,
    /// 仅 B 站：COLLECTION / SERIES 由路由给出；收藏夹不传时按归属判断自建或订阅
    #[serde(default)]
    pub bili_kind: Option<String>,
    #[serde(default)]
    pub fid: Option<String>,
    #[serde(default)]
    pub mid: Option<String>,
}

/// 规整后的收藏键与元数据
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPlaylistFavorite {
    pub id: String,
    pub source: String,
    pub name: String,
    pub cover_url: String,
    pub track_count: i32,
    pub browse_id: Option<String>,
    pub playlist_id: Option<String>,
    pub subtitle: Option<String>,
}

fn non_blank(value: &Option<String>) -> Option<&str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn positive_id(value: &Option<String>) -> Option<i64> {
    non_blank(value)?.parse::<i64>().ok().filter(|id| *id > 0)
}

impl PlaylistFavoriteInput {
    /// `own_bili_mid` 用来区分 B 站自建与订阅的收藏夹（Android BiliPlaylistKind）
    pub fn resolve(&self, own_bili_mid: Option<u64>) -> AppResult<ResolvedPlaylistFavorite> {
        let source = self.source.trim();
        let mut browse_id = non_blank(&self.browse_id).map(str::to_string);
        let mut playlist_id = non_blank(&self.playlist_id).map(str::to_string);
        let id = match source {
            SOURCE_NETEASE | SOURCE_NETEASE_ALBUM => positive_id(&self.id)
                .ok_or_else(|| AppError::Other("Playlist id must be positive".into()))?,
            SOURCE_BILI => {
                let id = positive_id(&self.id)
                    .ok_or_else(|| AppError::Other("Playlist id must be positive".into()))?;
                let mid = positive_id(&self.mid).unwrap_or(0);
                let kind = match non_blank(&self.bili_kind) {
                    Some(kind) if BILI_KINDS.contains(&kind) => kind,
                    Some(_) => {
                        return Err(AppError::Other("Unknown bilibili playlist kind".into()))
                    }
                    None if mid > 0 && own_bili_mid == Some(mid as u64) => "CREATED_FAVORITE",
                    None => "COLLECTED_FAVORITE",
                };
                // 合集 / 视频列表的 fid 就是归档 id，详情页靠 mid + fid 分页拉取
                let fid = positive_id(&self.fid).unwrap_or(match kind {
                    "COLLECTION" | "SERIES" => id,
                    _ => 0,
                });
                browse_id = Some(format!("{BILI_REFERENCE_PREFIX}{kind}/{fid}/{mid}"));
                playlist_id = None;
                id
            }
            SOURCE_YOUTUBE_MUSIC => {
                let browse = browse_id
                    .clone()
                    .or_else(|| playlist_id.as_ref().map(|id| format!("VL{id}")))
                    .ok_or_else(|| {
                        AppError::Other("YouTube playlist browseId is required".into())
                    })?;
                let list = playlist_id
                    .clone()
                    .unwrap_or_else(|| browse.strip_prefix("VL").unwrap_or(&browse).to_string());
                // Android YouTubeMusicPlaylist.favoriteId()：stableYouTubeMusicId(playlistId.ifBlank { browseId })
                let id = stable_youtube_music_id(&list);
                browse_id = Some(browse);
                playlist_id = Some(list);
                id
            }
            _ => return Err(AppError::Other("Unsupported playlist source".into())),
        };
        let name = self.name.trim().to_string();
        if name.is_empty() {
            return Err(AppError::Other("Playlist name must not be empty".into()));
        }
        Ok(ResolvedPlaylistFavorite {
            id: id.to_string(),
            source: source.to_string(),
            name,
            cover_url: self.cover_url.trim().to_string(),
            track_count: self.track_count.max(0),
            browse_id,
            playlist_id,
            subtitle: non_blank(&self.subtitle).map(str::to_string),
        })
    }
}

fn find<'a>(
    favorites: &'a mut [SyncFavoritePlaylist],
    source: &str,
    id: &str,
) -> Option<&'a mut SyncFavoritePlaylist> {
    favorites
        .iter_mut()
        .find(|favorite| favorite.source == source && favorite.id == id)
}

fn dedupe_songs(songs: impl IntoIterator<Item = SyncSong>) -> Vec<SyncSong> {
    let mut seen = HashSet::new();
    songs
        .into_iter()
        .filter(|song| seen.insert(song.identity().stable_key()))
        .collect()
}

/// 修改时间单调递增：同一毫秒内连点收藏 / 取消，同步时后一次也要胜出
fn next_modified(existing: i64, now: i64) -> i64 {
    now.max(existing.saturating_add(1))
}

pub fn is_favorite(favorites: &[SyncFavoritePlaylist], source: &str, id: &str) -> bool {
    favorites
        .iter()
        .any(|favorite| favorite.source == source && favorite.id == id && !favorite.is_deleted)
}

/// 收藏：曲目与已有快照合并去重，墓碑复活时重新计入收藏时间
pub fn add(
    favorites: &mut Vec<SyncFavoritePlaylist>,
    playlist: ResolvedPlaylistFavorite,
    songs: Vec<SyncSong>,
    now: i64,
) {
    if let Some(existing) = find(favorites, &playlist.source, &playlist.id) {
        let alive = !existing.is_deleted;
        let previous = if alive {
            std::mem::take(&mut existing.songs)
        } else {
            Vec::new()
        };
        let merged = dedupe_songs(previous.into_iter().chain(songs));
        existing.modified_at = next_modified(existing.modified_at, now);
        if !alive {
            existing.added_time = existing.modified_at;
            existing.sort_order = existing.modified_at;
        }
        existing.name = playlist.name;
        if !playlist.cover_url.is_empty() {
            existing.cover_url = playlist.cover_url;
        }
        existing.track_count = playlist
            .track_count
            .max(if alive { existing.track_count } else { 0 })
            .max(merged.len() as i32);
        existing.songs = merged;
        existing.browse_id = playlist.browse_id.or(existing.browse_id.take());
        existing.playlist_id = playlist.playlist_id.or(existing.playlist_id.take());
        existing.subtitle = playlist.subtitle.or(existing.subtitle.take());
        existing.is_deleted = false;
        return;
    }
    let songs = dedupe_songs(songs);
    favorites.push(SyncFavoritePlaylist {
        id: playlist.id,
        name: playlist.name,
        source: playlist.source,
        cover_url: playlist.cover_url,
        track_count: playlist.track_count.max(songs.len() as i32),
        songs,
        added_time: now,
        modified_at: now,
        sort_order: now,
        is_deleted: false,
        browse_id: playlist.browse_id,
        playlist_id: playlist.playlist_id,
        subtitle: playlist.subtitle,
    });
}

/// 取消收藏：留墓碑并清空曲目快照；返回是否有变化
pub fn remove(favorites: &mut [SyncFavoritePlaylist], source: &str, id: &str, now: i64) -> bool {
    let Some(existing) = find(favorites, source, id).filter(|existing| !existing.is_deleted) else {
        return false;
    };
    existing.is_deleted = true;
    existing.songs.clear();
    existing.track_count = 0;
    existing.modified_at = next_modified(existing.modified_at, now);
    true
}

/// 已收藏的歌单打开后刷新元数据与曲目（Android updateFavoriteMeta）；
/// 没变化时不改修改时间，免得每次打开都制造一次同步改动
pub fn refresh(
    favorites: &mut [SyncFavoritePlaylist],
    playlist: ResolvedPlaylistFavorite,
    songs: Vec<SyncSong>,
    now: i64,
) -> bool {
    let Some(existing) =
        find(favorites, &playlist.source, &playlist.id).filter(|existing| !existing.is_deleted)
    else {
        return false;
    };
    // 远端确认歌单已清空（数量为 0）时空列表也是完整快照；数量不为 0 却没带曲目说明这次没拿到，保留旧快照
    let full_snapshot = !songs.is_empty() || playlist.track_count == 0;
    let songs = if full_snapshot {
        dedupe_songs(songs)
    } else {
        existing.songs.clone()
    };
    let cover_url = if playlist.cover_url.is_empty() {
        existing.cover_url.clone()
    } else {
        playlist.cover_url
    };
    // 拿到完整曲目时以最新数量为准（远端删歌后要能变少），没带曲目时不让数量倒退
    let track_count = playlist.track_count.max(songs.len() as i32);
    let track_count = if full_snapshot {
        track_count
    } else {
        track_count.max(existing.track_count)
    };
    let browse_id = playlist.browse_id.or_else(|| existing.browse_id.clone());
    let playlist_id = playlist
        .playlist_id
        .or_else(|| existing.playlist_id.clone());
    let subtitle = playlist.subtitle.or_else(|| existing.subtitle.clone());
    // 同一首歌的标题、歌手、封面、时长也会变，只比身份会让快照一直停在旧数据
    let snapshot = |songs: &[SyncSong]| serde_json::to_value(songs).ok();
    let changed = existing.name != playlist.name
        || existing.cover_url != cover_url
        || existing.track_count != track_count
        || existing.browse_id != browse_id
        || existing.playlist_id != playlist_id
        || existing.subtitle != subtitle
        || snapshot(&existing.songs) != snapshot(&songs);
    if !changed {
        return false;
    }
    existing.name = playlist.name;
    existing.cover_url = cover_url;
    existing.track_count = track_count;
    existing.browse_id = browse_id;
    existing.playlist_id = playlist_id;
    existing.subtitle = subtitle;
    existing.songs = songs;
    existing.modified_at = next_modified(existing.modified_at, now);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(source: &str) -> PlaylistFavoriteInput {
        PlaylistFavoriteInput {
            source: source.into(),
            name: "歌单".into(),
            ..Default::default()
        }
    }

    fn song(id: &str) -> SyncSong {
        serde_json::from_value(serde_json::json!({ "id": id, "name": id, "album": "A" }))
            .expect("song fixture")
    }

    #[test]
    fn netease_and_album_need_a_positive_id() {
        let mut playlist = input(SOURCE_NETEASE);
        playlist.id = Some(" 123 ".into());
        assert_eq!(playlist.resolve(None).unwrap().id, "123");
        playlist.id = Some("0".into());
        assert!(playlist.resolve(None).is_err());
        let mut album = input(SOURCE_NETEASE_ALBUM);
        album.id = Some("9".into());
        assert_eq!(album.resolve(None).unwrap().source, SOURCE_NETEASE_ALBUM);
        assert!(input("qq").resolve(None).is_err());
    }

    #[test]
    fn only_remote_playlists_can_be_favorited() {
        // 对齐 Android：本地歌单、本地歌手不能收藏；关注歌手走 set_artist_favorite
        for source in [
            "local",
            "localArtist",
            "neteaseArtist",
            "biliArtist",
            "youtubeMusicArtist",
            "",
        ] {
            let mut playlist = input(source);
            playlist.id = Some("1".into());
            playlist.browse_id = Some("VLPLdemo".into());
            assert!(
                playlist.resolve(Some(1)).is_err(),
                "{source} must be rejected"
            );
        }
    }

    #[test]
    fn bili_browse_id_matches_android_reference() {
        let mut folder = input(SOURCE_BILI);
        folder.id = Some("100".into());
        folder.fid = Some("7".into());
        folder.mid = Some("42".into());
        assert_eq!(
            folder.resolve(Some(42)).unwrap().browse_id.as_deref(),
            Some("bili-playlist/v1/CREATED_FAVORITE/7/42")
        );
        assert_eq!(
            folder.resolve(Some(1)).unwrap().browse_id.as_deref(),
            Some("bili-playlist/v1/COLLECTED_FAVORITE/7/42")
        );

        let mut season = input(SOURCE_BILI);
        season.id = Some("300".into());
        season.mid = Some("88".into());
        season.bili_kind = Some("COLLECTION".into());
        assert_eq!(
            season.resolve(None).unwrap().browse_id.as_deref(),
            Some("bili-playlist/v1/COLLECTION/300/88"),
            "a collection's fid is its season id"
        );
        season.bili_kind = Some("SOMETHING".into());
        assert!(season.resolve(None).is_err());
    }

    #[test]
    fn youtube_id_is_derived_from_playlist_id() {
        let mut playlist = input(SOURCE_YOUTUBE_MUSIC);
        playlist.browse_id = Some("VLPLdemo".into());
        let resolved = playlist.resolve(None).unwrap();
        assert_eq!(resolved.id, stable_youtube_music_id("PLdemo").to_string());
        assert_eq!(resolved.playlist_id.as_deref(), Some("PLdemo"));
        assert!(input(SOURCE_YOUTUBE_MUSIC).resolve(None).is_err());
    }

    fn resolved(id: &str) -> ResolvedPlaylistFavorite {
        let mut playlist = input(SOURCE_NETEASE);
        playlist.id = Some(id.into());
        playlist.track_count = 2;
        playlist.resolve(None).unwrap()
    }

    #[test]
    fn add_merges_songs_and_remove_leaves_a_tombstone() {
        let mut favorites = Vec::new();
        add(
            &mut favorites,
            resolved("1"),
            vec![song("1"), song("2")],
            10,
        );
        add(
            &mut favorites,
            resolved("1"),
            vec![song("2"), song("3")],
            20,
        );
        assert_eq!(favorites.len(), 1);
        assert_eq!(favorites[0].songs.len(), 3);
        assert_eq!(favorites[0].track_count, 3);
        assert_eq!(
            favorites[0].added_time, 10,
            "re-adding keeps the original time"
        );
        assert!(is_favorite(&favorites, SOURCE_NETEASE, "1"));

        assert!(remove(&mut favorites, SOURCE_NETEASE, "1", 20));
        assert!(
            !remove(&mut favorites, SOURCE_NETEASE, "1", 30),
            "already removed"
        );
        assert!(favorites[0].is_deleted && favorites[0].songs.is_empty());
        assert_eq!(
            favorites[0].modified_at, 21,
            "same-millisecond edits stay ordered"
        );
        assert!(!is_favorite(&favorites, SOURCE_NETEASE, "1"));

        add(&mut favorites, resolved("1"), vec![song("9")], 40);
        assert_eq!(
            favorites[0].added_time, 40,
            "a revived tombstone counts as newly added"
        );
        assert_eq!(favorites[0].songs.len(), 1, "old songs do not come back");
    }

    #[test]
    fn refresh_only_touches_live_favorites_that_changed() {
        let mut favorites = Vec::new();
        assert!(!refresh(&mut favorites, resolved("1"), vec![song("1")], 5));
        add(
            &mut favorites,
            resolved("1"),
            vec![song("1"), song("2")],
            10,
        );
        assert!(!refresh(
            &mut favorites,
            resolved("1"),
            vec![song("1"), song("2")],
            20
        ));
        assert_eq!(favorites[0].modified_at, 10);
        assert!(
            !refresh(&mut favorites, resolved("1"), Vec::new(), 20),
            "an empty load keeps the snapshot"
        );

        let mut renamed = resolved("1");
        renamed.name = "新名字".into();
        assert!(refresh(&mut favorites, renamed, vec![song("2")], 30));
        assert_eq!(favorites[0].name, "新名字");
        assert_eq!(
            favorites[0].songs.len(),
            1,
            "refresh replaces the song snapshot"
        );
        assert_eq!(favorites[0].modified_at, 30);

        remove(&mut favorites, SOURCE_NETEASE, "1", 40);
        assert!(!refresh(&mut favorites, resolved("1"), vec![song("1")], 50));
    }

    #[test]
    fn refresh_saves_song_metadata_changes_with_the_same_ids() {
        let mut favorites = Vec::new();
        add(&mut favorites, resolved("1"), vec![song("1")], 10);
        let renamed: SyncSong = serde_json::from_value(
            serde_json::json!({ "id": "1", "name": "新歌名", "album": "A" }),
        )
        .expect("song fixture");
        assert!(refresh(&mut favorites, resolved("1"), vec![renamed], 20));
        assert_eq!(favorites[0].songs[0].name, "新歌名");
        assert_eq!(favorites[0].modified_at, 20);
    }

    #[test]
    fn refresh_clears_the_snapshot_when_the_remote_playlist_is_emptied() {
        let mut favorites = Vec::new();
        add(
            &mut favorites,
            resolved("1"),
            vec![song("1"), song("2")],
            10,
        );
        let mut emptied = resolved("1");
        emptied.track_count = 0;
        assert!(refresh(&mut favorites, emptied, Vec::new(), 20));
        assert!(favorites[0].songs.is_empty());
        assert_eq!(favorites[0].track_count, 0);
    }

    #[test]
    fn refresh_lets_the_track_count_shrink_after_a_full_load() {
        let mut favorites = Vec::new();
        add(
            &mut favorites,
            resolved("1"),
            vec![song("1"), song("2")],
            10,
        );
        assert_eq!(favorites[0].track_count, 2);
        assert!(!refresh(&mut favorites, resolved("1"), Vec::new(), 15));
        assert_eq!(favorites[0].track_count, 2, "no snapshot keeps the count");
        let mut shrunk = resolved("1");
        shrunk.track_count = 1;
        assert!(refresh(&mut favorites, shrunk, vec![song("1")], 20));
        assert_eq!(favorites[0].track_count, 1);
    }
}
