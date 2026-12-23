use neri_common::error::AppResult;
use neri_library::lyrics::manager::LyricsManager;
use neri_library::lyrics::FetchedLyrics;
use tauri::State;

use super::song_ref;
use crate::commands::lyrics_cmd::sanitize_fetched;
use crate::state::AppState;

/// 查歌词用的曲目信息
pub(crate) struct LyricsQuery<'a> {
    pub track_id: &'a str,
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    pub duration_ms: u64,
    pub prefer_word_timed: bool,
}

/// 先用服务器自己的歌词，没有才在线匹配；播放和下载共用
pub(crate) async fn server_lyrics(
    state: &AppState,
    query: LyricsQuery<'_>,
) -> AppResult<FetchedLyrics> {
    let song = song_ref(query.track_id)?;
    let manager = LyricsManager::with_transport(
        state.transport("lyrics"),
        neri_platform::auth::cookie_jar::read_netease_csrf(&state.cookie_jar),
    )
    .with_netease(state.netease())
    .with_match_preferences(query.album, query.prefer_word_timed);
    let fetched = manager
        .fetch_server_lyrics(
            state.subsonic(&song.profile_id),
            &song,
            query.title,
            query.artist,
            query.duration_ms,
        )
        .await?;
    Ok(sanitize_fetched(fetched, query.title, query.artist))
}

#[tauri::command]
pub async fn fetch_subsonic_lyrics(
    track_id: String,
    title: String,
    artist: String,
    album: Option<String>,
    duration_ms: u64,
    prefer_word_timed: bool,
    state: State<'_, AppState>,
) -> AppResult<FetchedLyrics> {
    server_lyrics(
        &state,
        LyricsQuery {
            track_id: &track_id,
            title: &title,
            artist: &artist,
            album: album.as_deref().unwrap_or_default(),
            duration_ms,
            prefer_word_timed,
        },
    )
    .await
}
