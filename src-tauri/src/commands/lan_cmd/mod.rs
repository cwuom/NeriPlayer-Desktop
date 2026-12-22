//! 局域网一起听命令：前端只发意图，房间协议和播放调度都在 `crate::lan`

use neri_lanltw::model::{LanPermissions, LanQueueEdit, LanTrack};
use tauri::{AppHandle, Manager, State};

use crate::lan::{LanHostRequest, LanService, LanUiState, PublishedSource, Start, UiCommand};
use neri_common::error::{AppError, AppResult};

fn lan_error(error: String) -> AppError {
    AppError::Other(error)
}

/// 前端的播放请求号从启动时刻起算，后端代际在冷启动时从 0 起算。
/// 入房前把后端抬到前端的基线，房间装载递增出的代际才会被前端认作当前请求
fn raise_generation_floor(app: &AppHandle, floor: Option<u64>) {
    if let Some(floor) = floor {
        app.state::<crate::state::AppState>()
            .playback_generation
            .fetch_max(floor, std::sync::atomic::Ordering::AcqRel);
    }
}

#[tauri::command]
pub fn lan_state(service: State<'_, LanService>) -> LanUiState {
    service.state()
}

#[tauri::command]
pub async fn lan_host(
    request: LanHostRequest,
    generation_floor: Option<u64>,
    app: AppHandle,
    service: State<'_, LanService>,
) -> AppResult<()> {
    raise_generation_floor(&app, generation_floor);
    service
        .start(&app, Start::Host(request))
        .await
        .map_err(lan_error)
}

#[tauri::command]
pub async fn lan_join(
    address: String,
    room_id: Option<String>,
    name: String,
    generation_floor: Option<u64>,
    app: AppHandle,
    service: State<'_, LanService>,
) -> AppResult<()> {
    raise_generation_floor(&app, generation_floor);
    service
        .start(
            &app,
            Start::Join {
                address,
                room_id,
                name,
            },
        )
        .await
        .map_err(lan_error)
}

#[tauri::command]
pub async fn lan_leave(app: AppHandle, service: State<'_, LanService>) -> AppResult<()> {
    service.leave(&app).await;
    Ok(())
}

#[tauri::command]
pub async fn lan_discovery(enabled: bool, app: AppHandle) -> AppResult<()> {
    // 停止浏览要等 mDNS 线程退出，不能占着主线程
    tokio::task::spawn_blocking(move || app.state::<LanService>().set_discovery(&app, enabled))
        .await
        .map_err(|error| AppError::Other(error.to_string()))?
        .map_err(lan_error)
}

#[tauri::command]
pub async fn lan_request_playback(
    intent: String,
    track: Option<LanTrack>,
    position_seconds: Option<f64>,
    service: State<'_, LanService>,
) -> AppResult<()> {
    let position = position_seconds
        .filter(|value| value.is_finite())
        .unwrap_or(0.0);
    service
        .send(UiCommand::Request {
            intent,
            track,
            position,
        })
        .await
        .map_err(lan_error)
}

#[tauri::command]
pub async fn lan_queue_edit(edit: LanQueueEdit, service: State<'_, LanService>) -> AppResult<()> {
    service
        .send(UiCommand::QueueEdit(edit))
        .await
        .map_err(lan_error)
}

#[tauri::command]
pub async fn lan_set_permissions(
    permissions: LanPermissions,
    service: State<'_, LanService>,
) -> AppResult<()> {
    service
        .send(UiCommand::Permissions(permissions))
        .await
        .map_err(lan_error)
}

#[tauri::command]
pub async fn lan_set_volume(
    value: f32,
    member: Option<String>,
    service: State<'_, LanService>,
) -> AppResult<()> {
    if !value.is_finite() {
        return Err(lan_error("INVALID".into()));
    }
    service
        .send(UiCommand::Volume { value, member })
        .await
        .map_err(lan_error)
}

#[tauri::command]
pub async fn lan_nudge(
    delta: i32,
    app: AppHandle,
    service: State<'_, LanService>,
) -> AppResult<()> {
    service.nudge(&app, delta).await;
    Ok(())
}

#[tauri::command]
pub async fn lan_sync(service: State<'_, LanService>) -> AppResult<()> {
    service.send(UiCommand::Sync).await.map_err(lan_error)
}

#[tauri::command]
pub async fn lan_suspend(service: State<'_, LanService>) -> AppResult<()> {
    service.send(UiCommand::Suspend).await.map_err(lan_error)
}

#[tauri::command]
pub async fn lan_publish_source(
    request: u64,
    source: PublishedSource,
    cover_url: Option<String>,
    service: State<'_, LanService>,
) -> AppResult<()> {
    service
        .send(UiCommand::PublishSource {
            request,
            source,
            cover_url,
        })
        .await
        .map_err(lan_error)
}

#[tauri::command]
pub async fn lan_source_failed(
    request: u64,
    code: Option<String>,
    service: State<'_, LanService>,
) -> AppResult<()> {
    let code = code.unwrap_or_else(|| "SOURCE".into());
    service
        .send(UiCommand::SourceFailed { request, code })
        .await
        .map_err(lan_error)
}
