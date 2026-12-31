//! 在界面上改了歌名、歌手和封面，或者还原以后，歌单里那一行该变成什么样
//!
//! 同一首歌从不同来源加入，各歌单里原来的歌名可以不一样。改之前的样子以歌单里那一行自己的为准，
//! 正在播放的那一份记着的不算
use super::manager::track_to_sync_song;
use neri_model::TrackInfo;
use serde_json::{Map, Value};

const NAME: (&str, &str) = ("customName", "originalName");
const ARTIST: (&str, &str) = ("customArtist", "originalArtist");
const COVER: (&str, &str) = ("customCoverUrl", "originalCoverUrl");

fn text(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}

fn is_null(edited: &Map<String, Value>, field: &str) -> bool {
    edited.get(field).is_some_and(Value::is_null)
}

/// 还原时自定义的和原来的一起写成 null
fn is_restored(edited: &Map<String, Value>, (custom, original): (&str, &str)) -> bool {
    is_null(edited, custom) && is_null(edited, original)
}

const LYRICS: [(&str, &str); 3] = [
    ("matchedLyric", "originalLyric"),
    ("matchedTranslatedLyric", "originalTranslatedLyric"),
    ("matchedRomanizedLyric", "originalRomanizedLyric"),
];

/// 换了歌词以后，`merged` 里原来的歌词也以歌单里那一行自己的为准；它没有时才用正在播放的那一份记着的
/// （对齐 Android withUpdatedLyricsPreservingOriginal）
pub(super) fn keep_own_original_lyrics(
    before: &Value,
    edited: &Map<String, Value>,
    merged: &mut Value,
) {
    let edited_before = before["lyricSyncEdited"] == true;
    for (matched, original) in LYRICS {
        if !edited.contains_key(matched) {
            continue;
        }
        let first = text(before.get(matched)).filter(|_| !edited_before);
        if let Some(own) = text(before.get(original)).or(first) {
            merged[original] = own.into();
        }
    }
}

/// `merged` 是合并了 `edited` 的载荷，把里面原来的歌名、歌手和封面换成 `stored` 自己的
pub(super) fn keep_own_originals(
    stored: &TrackInfo,
    before: &Value,
    edited: &Map<String, Value>,
    merged: &mut Value,
) {
    let cover = stored.cover_url.as_deref().unwrap_or_default();
    for (field, own, shown) in [
        (NAME, "name", stored.title.as_str()),
        (ARTIST, "artist", stored.artist.as_str()),
        (COVER, "coverUrl", cover),
    ] {
        let (custom, original) = field;
        if is_restored(edited, field)
            || !(edited.contains_key(custom) || edited.contains_key(original))
        {
            continue;
        }
        // 清空的封面两样都没有，不记：显示封面时会拿原来的来补
        let changed = text(edited.get(custom))
            .or(text(edited.get(original)))
            .is_some();
        // 已经有自定义值却没有原来的，说明原来就是空的
        let first = text(before.get(custom)).is_none() && !shown.trim().is_empty();
        merged[original] = match text(before.get(original)) {
            Some(own) => own.into(),
            None if changed && first => shown.into(),
            // 清空以后自定义值没了，不记的话就还原不回去
            None if changed && text(edited.get(custom)).is_none() => {
                text(before.get(own)).map_or(Value::Null, Value::from)
            }
            None => Value::Null,
        };
    }
}

/// 只带着改动的载荷写进 `stored` 以后显示的歌名、歌手和封面。没提到的不变，还原的用它自己原来的
pub fn shown_after_edit(
    stored: &TrackInfo,
    edited: &Map<String, Value>,
    playing: &TrackInfo,
) -> (String, String, Option<String>) {
    let song = track_to_sync_song(stored);
    let shown = |field: (&str, &str), labels: [&str; 2], custom, original, own: &str| {
        let [stored, playing] = labels;
        let label = if !edited.contains_key(field.0) {
            stored
        } else if !is_restored(edited, field) {
            playing
        } else if let Some(before) = filled(original) {
            before
        } else if filled(custom).is_some() {
            own
        } else {
            stored
        };
        label.to_string()
    };
    let title = shown(
        NAME,
        [&stored.title, &playing.title],
        &song.custom_name,
        &song.original_name,
        &song.name,
    );
    let artist = shown(
        ARTIST,
        [&stored.artist, &playing.artist],
        &song.custom_artist,
        &song.original_artist,
        &song.artist,
    );
    let covers = [stored, playing].map(|track| track.cover_url.as_deref().unwrap_or_default());
    let cover = shown(
        COVER,
        covers,
        &song.custom_cover_url,
        &song.original_cover_url,
        &song.cover_url,
    );
    (title, artist, Some(cover).filter(|cover| !cover.is_empty()))
}

fn filled(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|text| !text.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::manager::edited_sync_payload;
    use serde_json::json;

    fn track(title: &str, artist: &str, payload: Value) -> TrackInfo {
        serde_json::from_value(json!({
            "id": "netease:1", "title": title, "artist": artist, "album": "", "duration_ms": 1,
            "url": "", "source": "netease", "cover_url": null, "added_at": 0, "sync_payload": payload,
        }))
        .unwrap()
    }

    /// 写进歌单以后的那一行
    fn edit(stored: &TrackInfo, playing: &TrackInfo, payload: Value) -> TrackInfo {
        let payload = payload.as_object().unwrap();
        let (title, artist, cover_url) = shown_after_edit(stored, payload, playing);
        TrackInfo {
            title,
            artist,
            cover_url,
            sync_payload: Some(edited_sync_payload(stored, payload).unwrap()),
            ..stored.clone()
        }
    }

    fn original_name(track: &TrackInfo) -> Option<&str> {
        track.sync_payload.as_ref()?.original_name.as_deref()
    }

    #[test]
    fn each_playlist_goes_back_to_its_own_name() {
        let stored = track("In the playlist", "A", Value::Null);
        let rename = json!({ "customName": "Mine", "originalName": "Download" });
        let renamed = edit(&stored, &track("Mine", "B", Value::Null), rename);
        assert_eq!(
            (renamed.title.as_str(), renamed.artist.as_str()),
            ("Mine", "A")
        );
        assert_eq!(original_name(&renamed), Some("In the playlist"));

        let again = json!({ "customName": "Mine 2", "originalName": "Download" });
        let renamed = edit(&renamed, &track("Mine 2", "B", Value::Null), again);
        assert_eq!(original_name(&renamed), Some("In the playlist"));

        let undo = json!({ "customName": null, "originalName": null });
        let playing = track("Download", "B", Value::Null);
        let restored = edit(&renamed, &playing, undo.clone());
        assert_eq!(
            (restored.title.as_str(), restored.artist.as_str()),
            ("In the playlist", "A")
        );
        assert_eq!(original_name(&restored), None);
        // 没改过的那一行，再还原一次也不变
        assert_eq!(edit(&restored, &playing, undo).title, "In the playlist");
    }

    #[test]
    fn a_cleared_name_stays_empty_until_it_is_restored() {
        let stored = track("Song", "A", Value::Null);
        let renamed = edit(
            &stored,
            &track("Mine", "A", Value::Null),
            json!({ "customName": "Mine", "originalName": "Song" }),
        );
        let playing = track("", "A", Value::Null);
        let cleared = edit(
            &renamed,
            &playing,
            json!({ "customName": "Mine", "originalName": "Song" }),
        );
        assert_eq!(cleared.title, "");
        // 接着只改歌手，歌名仍是空的
        let artist = edit(
            &cleared,
            &track("", "Me", Value::Null),
            json!({ "customArtist": "Me", "originalArtist": "A" }),
        );
        assert_eq!((artist.title.as_str(), artist.artist.as_str()), ("", "Me"));
        let restored = edit(
            &artist,
            &playing,
            json!({ "customName": null, "originalName": null }),
        );
        assert_eq!(
            (restored.title.as_str(), restored.artist.as_str()),
            ("Song", "Me")
        );

        let cleared = edit(
            &stored,
            &playing,
            json!({ "customName": null, "originalName": "Download" }),
        );
        assert_eq!(
            (cleared.title.as_str(), original_name(&cleared)),
            ("", Some("Song"))
        );
    }

    #[test]
    fn each_playlist_remembers_the_lyrics_it_had_first() {
        let new = json!({
            "matchedLyric": "new", "matchedTranslatedLyric": "", "matchedLyricSource": "QQ_MUSIC",
            "originalLyric": "of the playing copy", "lyricSyncEdited": true, "lyricSyncRevision": 9,
        });
        let edited = |payload: Value| {
            let stored = track("Mine", "A", payload);
            let updated = edit(&stored, &track("Old", "B", Value::Null), new.clone());
            assert_eq!(updated.title, "Mine");
            updated.sync_payload.unwrap()
        };
        let song = edited(json!({
            "id": 1, "name": "Song", "customName": "Mine", "userLyricOffsetMs": 300,
            "matchedLyric": "first", "matchedRomanizedLyric": "roman",
        }));
        assert_eq!(song.matched_lyric.as_deref(), Some("new"));
        assert_eq!(song.matched_translated_lyric.as_deref(), Some(""));
        assert_eq!(song.original_lyric.as_deref(), Some("first"));
        assert_eq!(song.matched_romanized_lyric.as_deref(), Some("roman"));
        assert_eq!(song.custom_name.as_deref(), Some("Mine"));
        assert_eq!(
            (song.user_lyric_offset_ms, song.lyric_sync_revision),
            (300, 9)
        );

        let song = edited(json!({ "matchedLyric": "second", "originalLyric": "first" }));
        assert_eq!(song.original_lyric.as_deref(), Some("first"));
        // 已经改过又没记下原来的，存着的也不是原来的，和 Android 一样用正在播放的那一份记着的
        for payload in [
            Value::Null,
            json!({ "matchedLyric": "mine", "lyricSyncEdited": true }),
        ] {
            assert_eq!(
                edited(payload).original_lyric.as_deref(),
                Some("of the playing copy")
            );
        }
    }

    #[test]
    fn an_empty_artist_is_restored_and_a_cleared_cover_is_not_remembered() {
        let mut stored = track("Song", "", Value::Null);
        stored.cover_url = Some("cover".into());
        let mut playing = track("Song", "Me", Value::Null);
        let edited = edit(
            &stored,
            &playing,
            json!({ "customArtist": "Me", "customCoverUrl": null }),
        );
        assert_eq!(
            (edited.artist.as_str(), edited.cover_url.as_deref()),
            ("Me", None)
        );
        let song = edited.sync_payload.as_ref().unwrap();
        assert_eq!(
            (&song.original_artist, &song.original_cover_url),
            (&None, &None)
        );
        playing.artist = "Download".into();
        let undo = json!({ "customArtist": null, "originalArtist": null });
        assert_eq!(edit(&edited, &playing, undo).artist, "");
    }

    /// 手机上改过名的歌可能没记着原来的，清空以后要还原得回去
    #[test]
    fn a_cleared_name_is_gone_and_can_still_be_restored() {
        let payload = json!({ "id": 1, "name": "Own", "customName": "Mine" });
        let stored = track("Mine", "Artist", payload);
        let playing = track("", "Artist", Value::Null);
        let clear = json!({ "customName": null, "originalName": "of the playing copy" });
        let cleared = edit(&stored, &playing, clear);
        let song = cleared.sync_payload.as_ref().unwrap();
        assert_eq!(song.custom_name, None);
        assert_eq!(song.original_name.as_deref(), Some("Own"));
        let undo = json!({ "customName": null, "originalName": null });
        assert_eq!(edit(&cleared, &playing, undo).title, "Own");
    }

    /// B 站稍后再看里的视频可能没有 UP 主和封面，载荷里缺的显示信息会从外层补
    #[test]
    fn a_video_without_artist_and_cover_gets_them_empty_again() {
        let video = |artist: &str, cover: Option<&str>| TrackInfo {
            id: "bilibili:BV1xx411c7mD".into(),
            source: neri_model::TrackSource::Bilibili,
            cover_url: cover.map(str::to_string),
            ..track("Video", artist, Value::Null)
        };
        let edited = edit(
            &video("", None),
            &video("Me", Some("mine")),
            json!({ "customArtist": "Me", "customCoverUrl": "mine" }),
        );
        assert_eq!(
            (edited.artist.as_str(), edited.cover_url.as_deref()),
            ("Me", Some("mine"))
        );
        let undo = json!({
            "customArtist": null, "originalArtist": null,
            "customCoverUrl": null, "originalCoverUrl": null,
        });
        let restored = edit(&edited, &video("", None), undo);
        assert_eq!((restored.artist.as_str(), &restored.cover_url), ("", &None));
        // 载荷里的也不能是用户改过的，否则同步以后又会显示出来
        let song = restored.sync_payload.unwrap();
        assert_eq!((song.name.as_str(), song.artist.as_str()), ("Video", ""));
        assert_eq!(song.cover_url, "");
    }
}
