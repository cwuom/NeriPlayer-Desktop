//! 卡拉 OK：开关、模型、性能模式和两路响度

use super::{installed_vocal_models, model_directory};
use crate::state::AppState;
use neri_common::error::{AppError, AppResult};
use neri_neural::assets::VocalTier;
use neri_neural::karaoke::{KaraokeStatus, PerformanceMode};
use serde::Deserialize;
use tauri::{AppHandle, State};

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KaraokeOptions {
    enabled: bool,
    tier: VocalTier,
    mode: PerformanceMode,
}

/// 播放途中也能随时打开或关掉，不需要重新起播
#[tauri::command]
pub async fn configure_karaoke(
    options: KaraokeOptions,
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<KaraokeStatus> {
    let directory = model_directory(&app)?;
    let installed = tokio::task::spawn_blocking(move || installed_vocal_models(&directory))
        .await
        .map_err(|error| AppError::Other(error.to_string()))?;
    state.karaoke.configure(|setup| {
        setup.enabled = options.enabled;
        setup.tier = options.tier;
        setup.mode = options.mode;
        setup.installed = installed;
    });
    Ok(state.karaoke.status())
}

/// 响度 0 到 1.5，1 是原始响度；拖动时逐次调用，立刻听得到
#[tauri::command]
pub fn set_karaoke_levels(vocals: f32, accompaniment: f32, state: State<'_, AppState>) {
    state.karaoke.set_gains(vocals, accompaniment);
}

#[tauri::command]
pub fn get_karaoke_status(state: State<'_, AppState>) -> KaraokeStatus {
    state.karaoke.status()
}
