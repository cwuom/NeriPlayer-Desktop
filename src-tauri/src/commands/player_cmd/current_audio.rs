//! 正在播放的整首音频：情绪识别和歌词对齐都要等它完整可读

use super::*;
use crate::settings::media_cache;
use std::path::Path;

/// 再长就不是一首歌，而是播客、有声书或串烧，不必等它缓存完
pub(crate) const MAX_SONG_MS: u64 = 900_000;
/// 在线歌曲要等整首缓存完，隔这么久看一次
const CACHE_POLL: Duration = Duration::from_secs(4);

/// 正在播放的音频来自哪里
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CurrentAudio {
    File(PathBuf),
    /// 边播边写的缓存条目
    Entry(String),
    /// 分段流，或者不支持分段请求、从头边下边播的地址：放完也没有整首可读的文件。
    /// 值是播放代际，长度未知的（直播）不算
    Stream(u64),
}

pub(crate) struct Playing {
    pub(crate) audio: CurrentAudio,
    /// 这份音频属于哪一次播放请求
    pub(crate) generation: u64,
    pub(crate) duration_ms: u64,
}

pub(crate) async fn playing(state: &AppState) -> AppResult<Option<Playing>> {
    let player = Arc::clone(&state.player);
    let generation = Arc::clone(&state.playback_generation);
    tokio::task::spawn_blocking(move || {
        let player = player.lock();
        let file = player.current_path.as_deref().map(Path::new);
        // 换歌先登记代际再装载音频，所以持锁读到的代际不会比音频旧；
        // 离开一起听的房间也会登记，引擎里留着的还是房间那首
        let generation = generation.load(Ordering::Acquire);
        if player.loaded_generation() != Some(generation) {
            return None;
        }
        let audio = match (&player.current_cache_entry, file) {
            (Some(entry), _) => CurrentAudio::Entry(entry.clone()),
            (None, Some(path)) if path.is_file() => CurrentAudio::File(path.to_path_buf()),
            _ if player.plays_growing_stream() && player.duration_ms > 0 => {
                CurrentAudio::Stream(generation)
            }
            _ => return None,
        };
        Some(Playing {
            audio,
            generation,
            duration_ms: player.duration_ms,
        })
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))
}

/// 等正在播放的音频整首可读。切歌或停止后再看最后一眼：播到结尾时缓存往往刚好写完。
/// 分段流等不到，只会等到不放它了
pub(crate) async fn wait_for_audio(
    audio: CurrentAudio,
    app: &AppHandle,
    state: &AppState,
) -> AppResult<Option<PathBuf>> {
    let entry = match &audio {
        CurrentAudio::File(path) => return Ok(Some(path.clone())),
        CurrentAudio::Entry(entry) => Some(entry.clone()),
        CurrentAudio::Stream(_) => None,
    };
    let Some(root) =
        media_cache::media_cache_root(app).map(|root| root.join(media_cache::PLAYBACK_AUDIO_DIR))
    else {
        return Ok(None);
    };
    loop {
        let replaced = playing(state)
            .await?
            .is_none_or(|playing| playing.audio != audio);
        let (root, entry) = (root.clone(), entry.clone());
        let published = tokio::task::spawn_blocking(move || {
            neri_playback::remote::published_audio(&root, &entry?)
        })
        .await
        .map_err(|error| AppError::Other(error.to_string()))?;
        if published.is_some() || replaced {
            return Ok(published);
        }
        tokio::time::sleep(CACHE_POLL).await;
    }
}
