// 听歌记录同步到平台账号（对齐 Android PlatformPlayHistoryPort）
//
// 何时上报由前端按开关和收听时长决定；这里只负责发请求，未登录时直接返回 false、不碰网络
use std::future::Future;

use tauri::State;
use tokio::sync::Notify;

use crate::state::AppState;
use neri_common::error::AppResult;
use neri_platform::api::bilibili::history::{BiliHistoryApi, BiliPlayHistoryTarget};
use neri_platform::api::netease::scrobble::NeteaseScrobble;

/// 关闭同步时唤醒全部在途上报（对齐 Android close 取消消费者协程）
static CANCEL_REPORTS: Notify = Notify::const_new();

/// 取消时整个 future 连同在途请求一起丢弃，网易云还没发出的 _plv、_pld 不再上传
async fn unless_cancelled<T>(
    signal: &Notify,
    report: impl Future<Output = AppResult<T>>,
    cancelled: T,
) -> AppResult<T> {
    let notified = signal.notified();
    tokio::pin!(notified);
    // 先登记再发请求，取消信号不会落在两者之间被漏掉
    notified.as_mut().enable();
    tokio::select! {
        result = report => result,
        () = notified => Ok(cancelled),
    }
}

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
    let netease = state.netease();
    let device = device_name();
    unless_cancelled(
        &CANCEL_REPORTS,
        netease.scrobble(&listen, &device, bypass_proxy),
        false,
    )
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
    let history = bili_history(&state);
    unless_cancelled(
        &CANCEL_REPORTS,
        history.report_heartbeat(&target, played_sec),
        false,
    )
    .await
}

/// 用户关闭听歌记录同步：放弃已经发出、还没完成的上报
#[tauri::command]
pub fn cancel_play_history_reports() {
    CANCEL_REPORTS.notify_waiters();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::oneshot;

    #[tokio::test]
    async fn reports_pass_their_result_through_and_earlier_cancels_do_not_linger() {
        let signal = Notify::new();
        assert!(unless_cancelled(&signal, async { Ok(true) }, false)
            .await
            .unwrap());
        signal.notify_waiters();
        assert!(unless_cancelled(&signal, async { Ok(true) }, false)
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn cancelling_abandons_the_remaining_uploads_of_an_in_flight_report() {
        let signal = Notify::new();
        let first_response = Notify::new();
        let second_upload_sent = AtomicBool::new(false);
        let (first_sent, first_sent_rx) = oneshot::channel();
        let report = unless_cancelled(
            &signal,
            async {
                first_sent.send(()).ok();
                first_response.notified().await;
                second_upload_sent.store(true, Ordering::SeqCst);
                Ok(true)
            },
            false,
        );
        let cancel = async {
            first_sent_rx.await.ok();
            signal.notify_waiters();
        };

        let (sent, ()) = tokio::join!(report, cancel);
        first_response.notify_one();
        tokio::task::yield_now().await;

        assert!(!sent.unwrap());
        assert!(!second_upload_sent.load(Ordering::SeqCst));
    }
}
