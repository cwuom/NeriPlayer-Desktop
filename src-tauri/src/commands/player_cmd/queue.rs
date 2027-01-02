//! 播放器状态查询、媒体元数据与播放队列命令

use tauri::Manager;

use super::*;
use crate::commands::image_cmd;
use crate::state::{MediaMetadataMirror, PublishedTracks};

#[tauri::command]
pub async fn get_player_state(state: State<'_, AppState>) -> AppResult<PlayerStateDto> {
    let player = state.player.lock();
    let queue = state.queue.lock();
    Ok(PlayerStateDto {
        is_playing: player.is_playing,
        volume: player.volume,
        position_ms: player.position_ms(),
        duration_ms: player.duration_ms,
        current_track: queue.current().cloned(),
        repeat_mode: queue.repeat_mode,
        shuffle: queue.shuffle,
        loaded_generation: player
            .loaded_generation()
            .filter(|generation| is_generation_current(&state.playback_generation, *generation)),
        ended: player.ended_transition().is_some(),
        speed: player.speed,
    })
}

/// 换歌的元数据和播放请求是两次独立的调用，先到哪个都可能。先登记请求再换曲目，
/// 心跳就不会把新曲目当成正在放的那首；已被更新的请求取代的旧曲目不再写回去
pub(super) fn publish_metadata(
    generation: &AtomicU64,
    tracks: &parking_lot::Mutex<PublishedTracks>,
    metadata: MediaMetadataMirror,
    request_generation: Option<u64>,
) -> bool {
    let mut tracks = tracks.lock();
    let current = request_generation.is_none_or(|request| claim_generation(generation, request));
    if current {
        // 只改显示文字的推送不带请求号，改的就是最近请求的那首
        let request = request_generation.unwrap_or_else(|| generation.load(Ordering::Acquire));
        tracks.publish(request, metadata);
    }
    current
}

/// 前端切歌时推送当前曲目元数据到 AppState 镜像, 供 ticker 更新系统媒体会话（PB-01）
// Tauri 命令签名由 IPC 契约决定：参数必须平铺
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn update_media_metadata(
    app: AppHandle,
    id: String,
    title: String,
    artist: String,
    album: String,
    cover_url: Option<String>,
    duration_ms: u64,
    request_generation: Option<u64>,
) -> AppResult<()> {
    // 自建服务器和模组的封面要由应用取，系统读不了；先不带封面，取到本地后再补上
    let server_cover = cover_url
        .clone()
        .filter(|url| image_cmd::server_cover::is_reference(url));
    let metadata = MediaMetadataMirror {
        id,
        title,
        artist,
        album,
        cover_url: cover_url.filter(|_| server_cover.is_none()),
        duration_ms,
    };
    let state = app.state::<AppState>();
    if !publish_metadata(
        &state.playback_generation,
        &state.media_metadata,
        metadata.clone(),
        request_generation,
    ) {
        return Ok(());
    }
    if let Some(reference) = server_cover {
        tauri::async_runtime::spawn(async move {
            let Some(file) = image_cmd::server_cover::local_file(&app, &reference).await else {
                return;
            };
            let state = app.state::<AppState>();
            let mut tracks = state.media_metadata.lock();
            if let Some(track) = tracks.latest_mut().filter(|track| **track == metadata) {
                track.cover_url = Some(file.to_string_lossy().into_owned());
            }
        });
    }
    Ok(())
}

// 废弃/危险: next_track/prev_track/set_queue 以 request_play_file_with_hint 播放
// TrackInfo.url——远程曲目该字段是 https 直链, 会走 File 解码器打开失败。前端对这些命令
// 零调用（队列推进全在 player.ts）。改接媒体键前务必先改为按 source 解析直链, 否则所有
// 远程曲目播放失败（PB-07）
#[tauri::command]
pub async fn next_track(state: State<'_, AppState>) -> AppResult<Option<crate::state::TrackInfo>> {
    let request_generation = advance_playback_request(&state);
    let track = {
        let mut queue = state.queue.lock();
        queue.next().cloned()
    };
    if let Some(ref t) = track {
        let url = t.url.clone();
        let duration_ms = t.duration_ms;
        run_player_play(Arc::clone(&state.player), move |player| {
            player.request_play_file_with_hint(&url, duration_ms, request_generation)
        })
        .await?;
    }
    Ok(track)
}

#[tauri::command]
pub async fn prev_track(state: State<'_, AppState>) -> AppResult<Option<crate::state::TrackInfo>> {
    let request_generation = advance_playback_request(&state);
    let track = {
        let mut queue = state.queue.lock();
        queue.prev().cloned()
    };
    if let Some(ref t) = track {
        let url = t.url.clone();
        let duration_ms = t.duration_ms;
        run_player_play(Arc::clone(&state.player), move |player| {
            player.request_play_file_with_hint(&url, duration_ms, request_generation)
        })
        .await?;
    }
    Ok(track)
}

#[tauri::command]
pub async fn set_queue(
    tracks: Vec<crate::state::TrackInfo>,
    start_index: usize,
    state: State<'_, AppState>,
) -> AppResult<()> {
    let request_generation = advance_playback_request(&state);
    let track = {
        let mut queue = state.queue.lock();
        queue.set_tracks(tracks, start_index);
        queue.current().cloned()
    };
    if let Some(track) = track {
        let url = track.url.clone();
        let duration_ms = track.duration_ms;
        run_player_play(Arc::clone(&state.player), move |player| {
            player.request_play_file_with_hint(&url, duration_ms, request_generation)
        })
        .await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn toggle_shuffle(state: State<'_, AppState>) -> AppResult<bool> {
    let mut queue = state.queue.lock();
    queue.toggle_shuffle();
    Ok(queue.shuffle)
}

#[tauri::command]
pub async fn cycle_repeat(state: State<'_, AppState>) -> AppResult<crate::state::RepeatMode> {
    let mut queue = state.queue.lock();
    Ok(queue.cycle_repeat())
}
