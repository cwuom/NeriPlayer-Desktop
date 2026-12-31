//! 本机文件不参与同步：路径里有用户名和目录结构，对别的设备也没有用（对齐 Android SyncDataSanitizer）

use serde_json::Value;

use super::models::{is_shareable_cover_url, trimmed_text, SyncData, SyncSong};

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
    is_online_channel(song.channel_id.as_deref()) || song.album.starts_with("Bilibili")
}

fn is_online_channel(channel: Option<&str>) -> bool {
    trimmed_text(channel).is_some_and(|channel| !channel.eq_ignore_ascii_case("local"))
}

/// 扩展段里按歌曲存的记录（歌词覆盖、旧歌词候选），字段名与 `SyncSong` 相同
fn keep_online_record(record: &mut Value) -> bool {
    if !record["mediaUri"].as_str().is_some_and(is_local_media_uri) {
        return true;
    }
    record["mediaUri"] = Value::String(String::new());
    is_online_channel(record["channelId"].as_str())
}

fn keep_shareable_cover(cover: &mut Option<String>) {
    cover.take_if(|url| !is_shareable_cover_url(url));
}

impl SyncData {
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
            .retain(|deletion| !is_local_media_uri(&deletion.media_uri));
        self.playlist_song_deletions
            .retain(|deletion| !is_local(&deletion.media_uri));
        self.playback_stats.retain_mut(|stat| {
            keep_shareable_cover(&mut stat.cover_url);
            !describes_local_file(&stat.identity_key, &stat.media_uri)
        });
        self.playback_stat_buckets.retain_mut(|bucket| {
            keep_shareable_cover(&mut bucket.cover_url);
            !describes_local_file(&bucket.identity_key, &bucket.media_uri)
        });
        for section in self.extensions.values_mut() {
            if let Some(records) = section.as_array_mut() {
                records.retain_mut(keep_online_record);
            }
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
}
