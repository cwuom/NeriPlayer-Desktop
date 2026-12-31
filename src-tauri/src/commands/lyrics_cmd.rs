use crate::state::AppState;
use neri_common::error::AppResult;
use neri_library::lyrics::manager::LyricsManager;
use neri_library::lyrics::matcher::{LyricMatcher, MatchRequest, RankedMatch};
use neri_library::lyrics::parser::{self, LyricLine};
use neri_library::lyrics::sanitize;
use neri_library::lyrics::{FetchedLyrics, LyricSource, QqSongLyrics};
use std::time::Instant;
use tauri::ipc::Channel;
use tauri::State;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiliSubtitleTracks {
    bvid: String,
    cid: u64,
    subtitle: serde_json::Value,
    login_required: bool,
}

/// Resolve the current part and return its tracks, with an explicit unauthenticated state.
#[tauri::command]
pub async fn get_bili_subtitle_tracks(
    bvid: String,
    avid: Option<u64>,
    cid: Option<u64>,
    hints: Option<super::settings_cmd::BiliSongHints>,
    state: State<'_, AppState>,
) -> AppResult<BiliSubtitleTracks> {
    let client = state.bilibili();
    if !client.has_login_session() {
        return Ok(BiliSubtitleTracks {
            bvid,
            cid: cid.unwrap_or(0),
            subtitle: serde_json::Value::Null,
            login_required: true,
        });
    }
    let hints = hints.unwrap_or_default();
    let (bvid, cid) =
        super::settings_cmd::resolve_bili_subtitle_target(&client, bvid, avid, cid, &hints).await?;
    let subtitle = client.get_player_subtitles(&bvid, cid).await?;
    Ok(BiliSubtitleTracks {
        bvid,
        cid,
        subtitle,
        login_required: false,
    })
}

/// Fetch validated caption JSON using the subtitle transport that rejects redirects.
#[tauri::command]
pub async fn get_bili_subtitle_payload(
    url: String,
    bvid: String,
    state: State<'_, AppState>,
) -> AppResult<serde_json::Value> {
    state
        .bilibili()
        .get_subtitle_payload(state.subtitle_transport(), &url, &bvid)
        .await
}

/// Read local caption files on the blocking pool before attempting online CC subtitles.
#[tauri::command]
pub async fn load_local_lyrics(audio_path: String) -> AppResult<Vec<LyricLine>> {
    tokio::task::spawn_blocking(move || {
        neri_library::lyrics::manager::load_local_sidecar_lyrics(&audio_path).unwrap_or_default()
    })
    .await
    .map_err(|error| neri_common::error::AppError::Other(format!("Load local lyrics: {error}")))
}

/// 自动识别 LRC / YRC(逐字), 支持逐字歌词编辑往返
///
/// 传了歌名时按匹配歌词处理：同步来的歌词多是 Android 从平台匹配的，同样去掉制作信息和标题行
#[tauri::command]
pub async fn parse_lrc_content(
    content: String,
    title: Option<String>,
    artist: Option<String>,
) -> AppResult<Vec<LyricLine>> {
    let lines = parser::parse_auto(&content);
    Ok(match title {
        Some(title) => {
            sanitize::sanitize_matched_lines(lines, &title, artist.as_deref().unwrap_or(""), "")
        }
        None => lines,
    })
}

#[tauri::command]
pub async fn fetch_word_timed_lyrics(
    title: String,
    artist: String,
    duration_ms: u64,
    state: State<'_, AppState>,
) -> AppResult<FetchedLyrics> {
    let manager = LyricsManager::with_transport(
        state.transport("lyrics"),
        neri_platform::auth::cookie_jar::read_netease_csrf(&state.cookie_jar),
    );
    let fetched = manager
        .fetch_word_timed_lyrics(&title, &artist, duration_ms)
        .await?;
    Ok(sanitize_fetched(fetched, &title, &artist))
}

/// 「获取歌曲信息」选中 QQ 结果后再取它的歌词：QQ 搜索只给元数据（对齐 Android），
/// 开着逐词偏好时同时查 AMLL TTML，有逐字歌词就用它
#[tauri::command]
pub async fn fetch_qq_song_lyrics(
    song_mid: String,
    title: String,
    artist: String,
    duration_ms: u64,
    prefer_word_timed: bool,
    state: State<'_, AppState>,
) -> AppResult<QqSongLyrics> {
    // AMLL 歌词在后端选择前已经去掉制作信息和歌名行
    LyricsManager::with_transport(state.transport("lyrics"), String::new())
        .fetch_qq_song_lyrics(&song_mid, &title, &artist, duration_ms, prefer_word_timed)
        .await
}

/// 在线取到的歌词去掉制作信息、歌名歌手标题行；用户自己的歌词文件（本地或自建服务器上）原样保留
pub(crate) fn sanitize_fetched(fetched: FetchedLyrics, title: &str, artist: &str) -> FetchedLyrics {
    if matches!(
        fetched.source,
        Some(LyricSource::Local | LyricSource::Subsonic)
    ) {
        return fetched;
    }
    FetchedLyrics {
        source: fetched.source,
        lines: sanitize::sanitize_matched_lines(fetched.lines, title, artist, ""),
    }
}

/// 网易云音译轨原文（romalrc）；同步来的歌词缺音译时补上，对齐 Android loadNeteaseRomanizedFallback
#[tauri::command]
pub async fn fetch_netease_romanized_lyric(
    song_id: u64,
    state: State<'_, AppState>,
) -> AppResult<Option<String>> {
    let lyrics = state.netease().get_lyrics(song_id).await?;
    Ok(lyrics.romalrc.filter(|text| !text.trim().is_empty()))
}

/// 歌词编辑器「匹配」：按所选平台搜索并排序候选，每个候选带完整歌词行
#[tauri::command]
pub async fn match_lyrics(
    request: MatchRequest,
    on_results: Channel<Vec<RankedMatch>>,
    state: State<'_, AppState>,
) -> AppResult<Vec<RankedMatch>> {
    let started = Instant::now();
    let sources = request.sources.clone();
    let matcher = LyricMatcher::new(state.transport("lyrics"), state.netease());
    let results = matcher
        .find(request, |results| {
            let _ = on_results.send(results.to_vec());
        })
        .await;
    log::info!(
        target: "lyrics-command",
        "match sources={sources:?} results={} top={:?} elapsed_ms={}",
        results.len(),
        results.first().map(|result| (result.source, result.confidence, result.score)),
        started.elapsed().as_millis(),
    );
    Ok(results)
}

#[tauri::command]
pub async fn load_lyrics_file(path: String) -> AppResult<Vec<LyricLine>> {
    let content = tokio::fs::read_to_string(&path)
        .await
        .map_err(|e| neri_common::error::AppError::Other(format!("Read lyrics: {}", e)))?;
    // 本地歌词文件可能是 LRC 或 YRC, 统一自动解析
    Ok(parser::parse_auto(&content))
}

/// 把整首歌词按播放时的偏移写成逐字 LRC；写不成时原来的同名文件不变
#[tauri::command]
pub async fn export_lyrics_lrc(
    path: String,
    lines: Vec<LyricLine>,
    offset_ms: i64,
) -> AppResult<()> {
    tokio::task::spawn_blocking(move || {
        neri_library::lyrics::lrc_export::save_enhanced_lrc(path.as_ref(), &lines, offset_ms)
    })
    .await
    .map_err(|error| neri_common::error::AppError::Other(format!("Export lyrics: {error}")))?
    .map_err(|error| neri_common::error::AppError::Other(format!("Export lyrics: {error}")))
}

/// 多源歌词获取
// Tauri 命令签名由 IPC 契约决定：参数必须平铺，改成结构体会同时改掉前端调用点
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn fetch_lyrics(
    title: String,
    artist: String,
    duration_secs: u64,
    audio_path: Option<String>,
    netease_id: Option<u64>,
    qq_song_mid: Option<String>,
    youtube_video_id: Option<String>,
    album: Option<String>,
    prefer_word_timed: Option<bool>,
    state: State<'_, AppState>,
) -> AppResult<FetchedLyrics> {
    let started = Instant::now();
    log::info!(
        target: "lyrics-command",
        "begin netease_id={:?}, qq_mid={}, yt={}, duration_secs={}, local_audio={}",
        netease_id,
        qq_song_mid.is_some(),
        youtube_video_id.is_some(),
        duration_secs,
        audio_path.is_some(),
    );
    let manager = LyricsManager::with_transport(
        state.transport("lyrics"),
        neri_platform::auth::cookie_jar::read_netease_csrf(&state.cookie_jar),
    )
    .with_netease(state.netease())
    .with_match_preferences(
        album.as_deref().unwrap_or_default(),
        prefer_word_timed.unwrap_or(true),
    );
    let result = manager
        .fetch_lyrics(
            &title,
            &artist,
            duration_secs,
            audio_path.as_deref(),
            netease_id,
            qq_song_mid.as_deref(),
            youtube_video_id.as_deref(),
        )
        .await;
    log::info!(
        target: "lyrics-command",
        "end ok={}, source={:?}, lines={}, elapsed_ms={}",
        result.is_ok(),
        result.as_ref().ok().and_then(|fetched| fetched.source),
        result.as_ref().map_or(0, |fetched| fetched.lines.len()),
        started.elapsed().as_millis(),
    );
    result.map(|fetched| sanitize_fetched(fetched, &title, &artist))
}
