// 听歌记录同步到平台账号（对齐 Android PlatformPlayHistoryPort）
//
// 何时上报由前端按开关和收听时长决定；这里只负责发请求，未登录时直接返回 false、不碰网络。
// 前端每开始一段计时就开一个上报会话，会话记下此刻登录的账号：
// 关闭同步或换号时会话作废，作废前派发但还没执行、或执行到一半的上报都不再发出；
// 凭据已经换成别的账号时，旧会话的上报也不会借用新账号的身份发出
use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::LazyLock;

use parking_lot::Mutex;
use serde::Deserialize;
use tauri::State;
use tokio::sync::Notify;

use crate::state::AppState;
use neri_common::error::AppResult;
use neri_platform::api::bilibili::history::{BiliHistoryApi, BiliPlayHistoryTarget};
use neri_platform::api::netease::scrobble::NeteaseScrobble;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportPlatform {
    Netease,
    Bili,
}

#[derive(Debug, Clone)]
struct ReportSession {
    id: u64,
    account: String,
}

/// 每个平台同时只有一个有效会话；新会话开出或旧会话结束时唤醒在途上报去核对自己是否作废
#[derive(Default)]
struct ReportSessions {
    active: Mutex<HashMap<ReportPlatform, ReportSession>>,
    last_id: AtomicU64,
    changed: Notify,
}

impl ReportSessions {
    /// 开新会话并顶替该平台之前的会话；未登录时只作废旧会话、不开新会话
    fn begin(&self, platform: ReportPlatform, account: Option<String>) -> Option<u64> {
        let session = account.map(|account| ReportSession {
            id: self.last_id.fetch_add(1, Ordering::Relaxed) + 1,
            account,
        });
        let id = session.as_ref().map(|session| session.id);
        {
            let mut active = self.active.lock();
            match session {
                Some(session) => active.insert(platform, session),
                None => active.remove(&platform),
            };
        }
        self.changed.notify_waiters();
        id
    }

    /// 只结束仍然有效的那个会话；已被新会话顶替时什么也不做
    fn end(&self, platform: ReportPlatform, id: u64) {
        let mut active = self.active.lock();
        if active
            .get(&platform)
            .is_some_and(|session| session.id == id)
        {
            active.remove(&platform);
            drop(active);
            self.changed.notify_waiters();
        }
    }

    /// 会话仍有效时返回开会话时登录的账号
    fn account(&self, platform: ReportPlatform, id: u64) -> Option<String> {
        self.active
            .lock()
            .get(&platform)
            .filter(|session| session.id == id)
            .map(|session| session.account.clone())
    }

    /// 会话作废时连同在途请求一起丢弃，网易云还没发出的 _plv、_pld 不再上传；
    /// 每轮先登记唤醒再核对会话，作废不会落在两者之间被漏掉
    async fn run(
        &self,
        platform: ReportPlatform,
        id: u64,
        report: impl Future<Output = AppResult<bool>>,
    ) -> AppResult<bool> {
        tokio::pin!(report);
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.account(platform, id).is_none() {
                return Ok(false);
            }
            // 先看作废通知：与响应同时就绪时不能再推进上报，否则会接着发出下一个写请求
            tokio::select! {
                biased;
                () = changed => {}
                result = &mut report => return result,
            }
        }
    }
}

static SESSIONS: LazyLock<ReportSessions> = LazyLock::new(ReportSessions::default);

fn bili_history(state: &AppState) -> BiliHistoryApi {
    BiliHistoryApi::new(state.transport("bilibili"), state.cookie_jar.clone())
}

/// 网易云播放记录里按它显示设备；取不到时由平台层退回应用名
fn device_name() -> String {
    whoami::fallible::devicename().unwrap_or_default()
}

/// 开始一段计时：记下此刻登录的账号，返回会话号；未登录时返回 null，之后的上报都不会发出
#[tauri::command]
pub fn begin_play_history_session(
    platform: ReportPlatform,
    state: State<'_, AppState>,
) -> Option<u64> {
    let account = match platform {
        ReportPlatform::Netease => state.netease().comment_account(),
        ReportPlatform::Bili => bili_history(&state).account(),
    };
    SESSIONS.begin(platform, account)
}

/// 关闭同步：会话作废，之前派发、还没完成的上报都不再发出
#[tauri::command]
pub fn end_play_history_session(platform: ReportPlatform, session: u64) {
    SESSIONS.end(platform, session);
}

/// 一次完整收听计入网易云的最近播放与听歌排行；返回 false 表示会话已作废、未登录或已换号，没有发送
#[tauri::command]
pub async fn scrobble_netease_play(
    song_id: u64,
    listened_sec: u64,
    duration_sec: u64,
    completed: bool,
    session: u64,
    state: State<'_, AppState>,
) -> AppResult<bool> {
    let listen = NeteaseScrobble::new(song_id, listened_sec, duration_sec, completed)?;
    let Some(account) = SESSIONS.account(ReportPlatform::Netease, session) else {
        return Ok(false);
    };
    let bypass_proxy = state.bypasses_system_proxy();
    let netease = state.netease();
    let device = device_name();
    SESSIONS
        .run(
            ReportPlatform::Netease,
            session,
            netease.scrobble(&listen, &account, &device, bypass_proxy),
        )
        .await
}

/// 观看历史记到具体分 P 上，用播放时同一套解析确认真实视频；未登录时不解析、返回 null
#[tauri::command]
pub async fn resolve_bili_play_history_target(
    bvid: String,
    avid: Option<u64>,
    cid: Option<u64>,
    hints: Option<super::settings_cmd::BiliSongHints>,
    state: State<'_, AppState>,
) -> AppResult<Option<BiliPlayHistoryTarget>> {
    if !bili_history(&state).has_login() {
        return Ok(None);
    }
    // 与取流用同一组歌名提示，没存分 P 的歌才会记到正在播的那个分 P 上
    let (bvid, cid) = super::settings_cmd::resolve_bili_playback_target(
        &state.bilibili(),
        bvid,
        avid,
        cid,
        &hints.unwrap_or_default(),
    )
    .await?;
    Ok(Some(BiliPlayHistoryTarget {
        aid: None,
        bvid: Some(bvid),
        cid,
    }))
}

/// 上报观看进度，played_sec 为 -1 表示已看完；返回 false 表示会话已作废、未登录、已换号或账号暂停了历史记录
#[tauri::command]
pub async fn report_bili_play_heartbeat(
    target: BiliPlayHistoryTarget,
    played_sec: i64,
    session: u64,
    state: State<'_, AppState>,
) -> AppResult<bool> {
    let Some(account) = SESSIONS.account(ReportPlatform::Bili, session) else {
        return Ok(false);
    };
    let history = bili_history(&state);
    SESSIONS
        .run(
            ReportPlatform::Bili,
            session,
            history.report_heartbeat(&target, played_sec, &account),
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use tokio::sync::oneshot;

    const NETEASE: ReportPlatform = ReportPlatform::Netease;
    const BILI: ReportPlatform = ReportPlatform::Bili;

    #[test]
    fn sessions_remember_the_account_and_are_superseded_per_platform() {
        let sessions = ReportSessions::default();
        let first = sessions.begin(NETEASE, Some("account-a".into())).unwrap();
        let bili = sessions.begin(BILI, Some("bili-a".into())).unwrap();
        assert_eq!(
            sessions.account(NETEASE, first).as_deref(),
            Some("account-a")
        );

        let second = sessions.begin(NETEASE, Some("account-b".into())).unwrap();
        assert_ne!(first, second);
        assert_eq!(sessions.account(NETEASE, first), None);
        assert_eq!(
            sessions.account(NETEASE, second).as_deref(),
            Some("account-b")
        );
        assert_eq!(sessions.account(BILI, bili).as_deref(), Some("bili-a"));
        // 会话号只在自己的平台有效
        assert_eq!(sessions.account(BILI, second), None);

        // 晚到的结束旧会话不能误伤新会话
        sessions.end(NETEASE, first);
        assert!(sessions.account(NETEASE, second).is_some());
        sessions.end(NETEASE, second);
        assert_eq!(sessions.account(NETEASE, second), None);

        // 未登录时不开会话，并作废之前的会话
        assert_eq!(sessions.begin(BILI, None), None);
        assert_eq!(sessions.account(BILI, bili), None);
    }

    #[tokio::test]
    async fn a_report_dispatched_before_its_session_ended_never_runs() {
        let sessions = ReportSessions::default();
        let id = sessions.begin(NETEASE, Some("account-a".into())).unwrap();
        // 前端已经派发，但关闭同步的命令先执行
        sessions.end(NETEASE, id);
        let started = AtomicBool::new(false);
        let sent = sessions
            .run(NETEASE, id, async {
                started.store(true, Ordering::SeqCst);
                Ok(true)
            })
            .await;
        assert!(!sent.unwrap());
        assert!(!started.load(Ordering::SeqCst));

        // 重新开启后的新会话照常上报
        let renewed = sessions.begin(NETEASE, Some("account-a".into())).unwrap();
        assert!(sessions
            .run(NETEASE, renewed, async { Ok(true) })
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn ending_a_session_abandons_the_remaining_uploads_of_an_in_flight_report() {
        let sessions = ReportSessions::default();
        let id = sessions.begin(NETEASE, Some("account-a".into())).unwrap();
        let first_response = Notify::new();
        let second_upload_sent = AtomicBool::new(false);
        let (first_sent, first_sent_rx) = oneshot::channel();
        let report = sessions.run(NETEASE, id, async {
            first_sent.send(()).ok();
            first_response.notified().await;
            second_upload_sent.store(true, Ordering::SeqCst);
            Ok(true)
        });
        let end = async {
            first_sent_rx.await.ok();
            sessions.end(NETEASE, id);
        };

        let (sent, ()) = tokio::join!(report, end);
        first_response.notify_one();
        tokio::task::yield_now().await;

        assert!(!sent.unwrap());
        assert!(!second_upload_sent.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn an_ended_session_wins_over_a_response_that_became_ready_at_the_same_time() {
        // 默认 select! 随机挑分支，多跑几轮才能稳定暴露「先推进上报」的情况
        for _ in 0..64 {
            let sessions = ReportSessions::default();
            let id = sessions.begin(NETEASE, Some("account-a".into())).unwrap();
            let first_response = Notify::new();
            let second_upload_sent = AtomicBool::new(false);
            let (first_sent, first_sent_rx) = oneshot::channel();
            let report = sessions.run(NETEASE, id, async {
                first_sent.send(()).ok();
                first_response.notified().await;
                second_upload_sent.store(true, Ordering::SeqCst);
                Ok(true)
            });
            let end = async {
                first_sent_rx.await.ok();
                // 响应和作废在上报任务再次被轮询前都已就绪
                first_response.notify_one();
                sessions.end(NETEASE, id);
            };

            let (sent, ()) = tokio::join!(report, end);

            assert!(!sent.unwrap());
            assert!(!second_upload_sent.load(Ordering::SeqCst));
        }
    }

    #[tokio::test]
    async fn other_sessions_changing_do_not_abandon_a_live_report() {
        let sessions = ReportSessions::default();
        let id = sessions.begin(NETEASE, Some("account-a".into())).unwrap();
        let response = Notify::new();
        let (started, started_rx) = oneshot::channel();
        let report = sessions.run(NETEASE, id, async {
            started.send(()).ok();
            response.notified().await;
            Ok(true)
        });
        let others = async {
            started_rx.await.ok();
            let bili = sessions.begin(BILI, Some("bili-a".into())).unwrap();
            sessions.end(BILI, bili);
            response.notify_one();
        };

        let (sent, ()) = tokio::join!(report, others);
        assert!(sent.unwrap());
    }

    #[test]
    fn platforms_use_the_frontend_names() {
        assert_eq!(
            serde_json::from_str::<ReportPlatform>("\"netease\"").unwrap(),
            NETEASE
        );
        assert_eq!(
            serde_json::from_str::<ReportPlatform>("\"bili\"").unwrap(),
            BILI
        );
        assert!(serde_json::from_str::<ReportPlatform>("\"bilibili\"").is_err());
    }
}
