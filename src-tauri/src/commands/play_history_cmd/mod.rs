// 听歌记录同步到平台账号（对齐 Android PlatformPlayHistoryPort）
//
// 何时上报由前端按开关和收听时长决定；这里只负责发请求，未登录时直接返回 false、不碰网络
use tauri::State;

use crate::state::AppState;
use neri_common::error::AppResult;
use neri_platform::api::bilibili::history::{BiliHistoryApi, BiliPlayHistoryTarget};
use neri_platform::api::netease::scrobble::NeteaseScrobble;

fn bili_history(state: &AppState) -> BiliHistoryApi {
    BiliHistoryApi::new(state.transport("bilibili"), state.cookie_jar.clone())
}

/// 网易云播放记录里按它显示设备；取不到时由平台层退回应用名
fn device_name() -> String {
    whoami::fallible::devicename().unwrap_or_default()
}

/// 一次完整收听计入网易云的最近播放与听歌排行；返回 false 表示未登录、没有发送
#[tauri::command]
pub async fn scrobble_netease_play(
    song_id: u64,
    listened_sec: u64,
    duration_sec: u64,
    completed: bool,
    state: State<'_, AppState>,
) -> AppResult<bool> {
    let listen = NeteaseScrobble::new(song_id, listened_sec, duration_sec, completed)?;
    let bypass_proxy = state.bypasses_system_proxy();
    state
        .netease()
        .scrobble(&listen, &device_name(), bypass_proxy)
        .await
}

/// 观看历史记到具体分 P 上，用播放时同一套解析确认真实视频；未登录时不解析、返回 null
#[tauri::command]
pub async fn resolve_bili_play_history_target(
    bvid: String,
    avid: Option<u64>,
    cid: Option<u64>,
    state: State<'_, AppState>,
) -> AppResult<Option<BiliPlayHistoryTarget>> {
    if !bili_history(&state).has_login() {
        return Ok(None);
    }
    let (bvid, cid) =
        super::settings_cmd::resolve_bili_playback_target(&state.bilibili(), bvid, avid, cid)
            .await?;
    Ok(Some(BiliPlayHistoryTarget {
        aid: None,
        bvid: Some(bvid),
        cid,
    }))
}

/// 上报观看进度，played_sec 为 -1 表示已看完；返回 false 表示未登录或账号暂停了历史记录
#[tauri::command]
pub async fn report_bili_play_heartbeat(
    target: BiliPlayHistoryTarget,
    played_sec: i64,
    state: State<'_, AppState>,
) -> AppResult<bool> {
    bili_history(&state)
        .report_heartbeat(&target, played_sec)
        .await
}
