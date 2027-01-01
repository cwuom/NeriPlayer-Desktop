//! 本机文件不参与同步：路径里有用户名和目录结构，对别的设备也没有用（对齐 Android SyncDataSanitizer）

use serde_json::Value;

use super::models::{
    is_shareable_cover_url, trimmed_text, SyncData, SyncPlaylistSongDeletion,
    SyncRecentPlayDeletion, SyncSong,
};

const LOCAL_SCHEMES: [&str; 4] = ["local:", "file:", "content:", "android.resource:"];

/// 只在本机打得开的媒体地址，包括桌面端本地歌曲的曲目 id（`local:` 加文件路径）
pub fn is_local_media_uri(value: &str) -> bool {
    let value = value.trim();
    let has_scheme = |scheme: &str| {
        value
            .get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    };
    value.starts_with(['/', '\\'])
        || matches!(value.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
        || LOCAL_SCHEMES.into_iter().any(has_scheme)
}

fn is_local(media_uri: &Option<String>) -> bool {
    media_uri.as_deref().is_some_and(is_local_media_uri)
}

/// 本地歌曲的统计把路径也写在身份键里
fn describes_local_file(identity_key: &str, media_uri: &Option<String>) -> bool {
    is_local(media_uri) || identity_key.contains("|local:")
}

/// 在线歌曲只去掉本机地址，本机文件整条不要，返回要不要留下
fn keep_online_song(song: &mut SyncSong) -> bool {
    if !is_local_media_uri(&song.media_uri) {
        return true;
    }
    song.media_uri.clear();
    is_online(
        song.channel_id.as_deref(),
        &song.album,
        has_number(&song.id) || trimmed_text(song.audio_id.as_deref()).is_some(),
    )
}

/// 很早的版本没有记来源，专辑名以平台名开头、又有歌曲编号或音频编号的是在线歌曲（与 `normalized_channel_id` 一致）
fn is_online(channel: Option<&str>, album: &str, is_known: bool) -> bool {
    if let Some(channel) = trimmed_text(channel) {
        return !channel.eq_ignore_ascii_case("local");
    }
    let album = album.to_ascii_lowercase();
    is_known && (album.starts_with("netease") || album.starts_with("bilibili"))
}

/// 本机文件的编号是 0
fn has_number(id: &str) -> bool {
    !matches!(id.trim(), "" | "0")
}

/// 有编号的是在线歌曲，旧版把它在本机的缓存文件也写进了记录：去掉路径留下记录，
/// 整条丢掉的话删过的歌会从云端回来
fn keep_online_deletion(deletion: &mut SyncPlaylistSongDeletion) -> bool {
    if !is_local(&deletion.media_uri) {
        return true;
    }
    deletion.media_uri = None;
    has_number(&deletion.song_id)
}

/// 播放记录的删除也一样
fn keep_online_play_deletion(deletion: &mut SyncRecentPlayDeletion) -> bool {
    if !is_local_media_uri(&deletion.media_uri) {
        return true;
    }
    deletion.media_uri.clear();
    has_number(&deletion.song_id)
}

/// 扩展段里按歌曲存的记录（歌词覆盖、旧歌词候选），字段名与 `SyncSong` 相同
fn keep_online_record(record: &mut Value) -> bool {
    if !record["mediaUri"].as_str().is_some_and(is_local_media_uri) {
        return true;
    }
    record["mediaUri"] = Value::String(String::new());
    is_online(
        record["channelId"].as_str(),
        record["album"].as_str().unwrap_or_default(),
        record_has_number(record) || trimmed_text(record["audioId"].as_str()).is_some(),
    )
}

fn record_has_number(record: &Value) -> bool {
    match &record["id"] {
        Value::String(id) => has_number(id),
        id => id.as_i64().is_some_and(|id| id != 0),
    }
}

/// 旧版给扫描到的本地歌曲存过歌词，却没写是哪一首，几首这样的歌会互相盖掉
fn names_a_song(record: &Value) -> bool {
    let has_text = |name: &str| trimmed_text(record[name].as_str()).is_some();
    record_has_number(record) || has_text("mediaUri") || has_text("audioId")
}

fn keep_shareable_cover(cover: &mut Option<String>) {
    cover.take_if(|url| !is_shareable_cover_url(url));
}

impl SyncData {
    /// 归档里有没有写着本机文件的地址。发布会沿用旧归档里没改过的内容，有的话要整份重写
    pub fn mentions_local_files(&self) -> bool {
        self.songs_mention_local_files() || self.records_mention_local_files()
    }

    fn records_mention_local_files(&self) -> bool {
        let deletions = self.playlist_song_deletions.iter();
        let recent = self.recent_play_deletions.iter();
        let stats = self.playback_stats.iter();
        let buckets = self.playback_stat_buckets.iter();
        self.favorite_playlists
            .iter()
            .any(|playlist| is_local_media_uri(&playlist.cover_url))
            || deletions.map(|it| &it.media_uri).any(is_local)
            || recent
                .map(|it| &it.media_uri)
                .any(|uri| is_local_media_uri(uri))
            || stats
                .map(|it| (&it.identity_key, &it.media_uri, &it.cover_url))
                .chain(buckets.map(|it| (&it.identity_key, &it.media_uri, &it.cover_url)))
                .any(|(key, uri, cover)| describes_local_file(key, uri) || is_local(cover))
    }

    fn songs_mention_local_files(&self) -> bool {
        let songs = self.playlists.iter().flat_map(|playlist| &playlist.songs);
        let favorites = self.favorite_playlists.iter();
        let mut songs = songs
            .chain(favorites.flat_map(|playlist| &playlist.songs))
            .chain(self.recent_plays.iter().map(|play| &play.song));
        let records = self.extensions.values().filter_map(Value::as_array);
        let names_file = |song: &SyncSong| {
            is_local_media_uri(&song.media_uri)
                || is_local_media_uri(&song.cover_url)
                || is_local(&song.custom_cover_url)
                || is_local(&song.original_cover_url)
        };
        songs.any(names_file)
            || records
                .flatten()
                .any(|record| record["mediaUri"].as_str().is_some_and(is_local_media_uri))
    }

    /// 去掉只说明本机文件的记录。读到的归档也要这样处理：旧版写进去的路径不算改动，
    /// 不会让两个版本轮流上传，等下次真的有改动时就不再写回去
    pub fn without_local_files(mut self) -> Self {
        for playlist in &mut self.playlists {
            playlist.songs.retain_mut(keep_online_song);
        }
        for playlist in &mut self.favorite_playlists {
            playlist.songs.retain_mut(keep_online_song);
        }
        self.recent_plays
            .retain_mut(|play| keep_online_song(&mut play.song));
        self.recent_play_deletions
            .retain_mut(keep_online_play_deletion);
        self.playlist_song_deletions
            .retain_mut(keep_online_deletion);
        self.playback_stats.retain_mut(|stat| {
            keep_shareable_cover(&mut stat.cover_url);
            !describes_local_file(&stat.identity_key, &stat.media_uri)
        });
        self.playback_stat_buckets.retain_mut(|bucket| {
            keep_shareable_cover(&mut bucket.cover_url);
            !describes_local_file(&bucket.identity_key, &bucket.media_uri)
        });
        for (name, section) in &mut self.extensions {
            if let Some(records) = section.as_array_mut() {
                records.retain_mut(keep_online_record);
                if name == "lyricOverrides" {
                    records.retain(names_a_song);
                }
            }
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 很早的歌编号是 0，只有音频编号，去掉缓存路径以后不能都算成同一首
    #[test]
    fn online_songs_without_a_number_stay_apart_after_their_paths_are_gone() {
        let song = |audio: &str| SyncSong {
            id: "0".into(),
            album: "NetEase".into(),
            audio_id: Some(audio.into()),
            media_uri: format!("/cache/{audio}.mp3"),
            ..Default::default()
        };
        let mut songs = [song("11"), song("22")];
        assert!(songs.iter_mut().all(keep_online_song));
        let [one, other] = songs.map(|song| song.identity_keys());
        assert!(!one.iter().any(|key| other.contains(key)));
    }

    #[test]
    fn paths_and_local_track_ids_are_recognized_on_every_platform() {
        for local in [
            "local:/Users/me/Music/a.flac",
            "local:D:\\Music\\a.flac",
            "/home/me/a.flac",
            "D:\\Music\\a.flac",
            "d:/Music/a.flac",
            "\\\\nas\\music\\a.flac",
            "File:///home/me/a.flac",
            "content://media/external/audio/1",
        ] {
            assert!(is_local_media_uri(local), "{local}");
        }
        for shared in [
            "",
            "12345",
            "ytmusic://video/abc",
            "neri-subsonic://server/song",
            "https://example.com/a.mp3",
            "歌",
        ] {
            assert!(!is_local_media_uri(shared), "{shared}");
        }
    }

    /// 两个平台的路径都不能出现在要上传的任何一段里，在线歌曲的记录原样留着
    #[test]
    fn nothing_that_is_synced_mentions_a_local_file() {
        for path in ["/Users/me/Music/secret.flac", "D:\\Music\\secret.flac"] {
            let id = format!("local:{path}");
            let song = |id: &str, channel: Value, media_uri: &str| {
                json!({
                    "id": id, "name": "", "artist": "", "album": "Album", "albumId": 0,
                    "durationMs": 1, "coverUrl": "", "mediaUri": media_uri, "addedAt": 1,
                    "channelId": channel, "audioId": id,
                })
            };
            let songs = json!([
                song("0", Value::Null, &id),
                song("1", json!("netease"), ""),
                song("2", json!("netease"), path),
            ]);
            let deletions = json!([
                {"playlistId": 1, "songId": 0, "album": "Album", "mediaUri": id, "deletedAt": 5},
                {"playlistId": 1, "songId": 1, "album": "Album", "deletedAt": 5},
            ]);
            let stats = json!([
                {"identityKey": format!("0|Album|{id}"), "mediaUri": path, "id": 0},
                {"identityKey": format!("0|Album|{id}"), "id": 0},
                {"identityKey": "1|Album|", "id": 1, "coverUrl": path},
                {"identityKey": "2|Album|", "id": 2, "coverUrl": "https://example.com/a.jpg"},
            ]);
            let data: SyncData = serde_json::from_value(json!({
                "playlists": [{"id": 1, "name": "Mix", "songs": songs}],
                "favoritePlaylists": [{"id": 2, "songs": songs}],
                "recentPlays": [
                    {"songId": 0, "song": songs[0], "playedAt": 3},
                    {"songId": 1, "song": songs[1], "playedAt": 3},
                ],
                "recentPlayDeletions": deletions,
                "playlistSongDeletions": deletions,
                "playbackStats": stats,
                "playbackStatBuckets": stats,
                "lyricOverrides": songs,
            }))
            .unwrap();

            let shared = data.without_local_files();
            let text = serde_json::to_string(&shared).unwrap();
            assert!(!text.contains("secret"), "{text}");
            let ids = |songs: &[SyncSong]| -> Vec<String> {
                songs.iter().map(|song| song.id.clone()).collect()
            };
            assert_eq!(ids(&shared.playlists[0].songs), ["1", "2"]);
            assert_eq!(ids(&shared.favorite_playlists[0].songs), ["1", "2"]);
            assert_eq!(shared.recent_plays.len(), 1);
            assert_eq!(shared.recent_play_deletions.len(), 1);
            assert_eq!(shared.playlist_song_deletions.len(), 1);
            assert_eq!(shared.playback_stats.len(), 2);
            assert_eq!(shared.playback_stat_buckets.len(), 2);
            assert!(shared.playback_stats[1].cover_url.is_some());
            assert_eq!(
                shared.extensions["lyricOverrides"]
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
        }
    }

    /// 旧格式的在线歌曲没有记来源，旧版又把本机的缓存文件写进了记录：只去掉路径，不能当成本地文件删掉
    #[test]
    fn online_songs_of_older_versions_only_lose_their_path() {
        let path = "content://media/external/audio/1";
        let song = |id: i64, album: &str| {
            json!({
                "id": id, "name": "", "artist": "", "album": album, "albumId": 0, "durationMs": 1,
                "coverUrl": "", "mediaUri": path, "addedAt": 1,
            })
        };
        let mut unnumbered = song(0, "Bilibili|44");
        unnumbered["audioId"] = json!("44");
        let songs = json!([
            song(1, "netease"),
            song(2, "Bilibili|33"),
            song(3, "Mix"),
            song(0, "NetEase Hits"),
            unnumbered,
        ]);
        let deletion = |id: i64| json!({"playlistId": 1, "songId": id, "album": "Mix", "mediaUri": path, "deletedAt": 5});
        let data: SyncData = serde_json::from_value(json!({
            "playlists": [{"id": 1, "name": "Mix", "songs": songs}],
            "favoritePlaylists": [{"id": 2, "songs": [], "coverUrl": "/Users/me/cover.jpg"}],
            "playlistSongDeletions": [deletion(0), deletion(7)],
            "recentPlayDeletions": [deletion(0), deletion(7)],
            "lyricOverrides": songs,
        }))
        .unwrap();
        assert!(data.mentions_local_files());
        let shared = data.without_local_files();
        assert!(!shared.songs_mention_local_files());
        let kept: Vec<_> = shared.playlists[0]
            .songs
            .iter()
            .map(|song| &song.id)
            .collect();
        assert_eq!(kept, ["1", "2", "0"]);
        let deleted = &shared.recent_play_deletions;
        let deleted: Vec<_> = deleted
            .iter()
            .map(|it| (&*it.song_id, &*it.media_uri))
            .collect();
        assert_eq!(deleted, [("7", "")]);
        assert_eq!(
            shared.extensions["lyricOverrides"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(shared.playlist_song_deletions.len(), 1);
        assert_eq!(shared.playlist_song_deletions[0].media_uri, None);
        // 收藏歌单的封面本机还要用，只在上传的那份里去掉
        let uploaded = shared.with_shareable_covers();
        assert_eq!(uploaded.favorite_playlists[0].cover_url, "");
        assert!(!uploaded.mentions_local_files());
    }

    #[test]
    fn only_lyrics_without_a_song_are_dropped() {
        let nameless =
            json!({"id": 0, "mediaUri": "", "matchedLyric": "la", "lyricSyncRevision": 3});
        let named = json!({"id": 5, "matchedLyric": "la", "lyricSyncRevision": 3});
        let data: SyncData = serde_json::from_value(json!({
            "lyricOverrides": [nameless, named], "dislikedSongs": [{"key": "netease:1"}],
        }))
        .unwrap();
        let shared = data.without_local_files();
        assert_eq!(shared.extensions["lyricOverrides"], json!([named]));
        assert_eq!(
            shared.extensions["dislikedSongs"],
            json!([{"key": "netease:1"}])
        );
    }
}
