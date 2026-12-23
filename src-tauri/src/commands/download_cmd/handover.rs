//! 重新下载换文件前先和界面碰头
//!
//! 旧文件可能正在播放，Windows 上被打开的文件换不掉。新文件备好后通知界面：界面停下播放、放开旧文件，
//! 再调用 `replace_download`；换完命令才返回，界面从新文件接着播

use std::collections::HashMap;
use std::time::Duration;

use neri_common::error::AppResult;
use parking_lot::Mutex;
use tokio::sync::oneshot;

/// 界面没有回应（页面刚重新加载、正忙）时最多等这么久，然后直接换：
/// 文件没被占用就能成功，被占用则换不掉，旧文件不变
const RELEASE_TIMEOUT: Duration = Duration::from_secs(15);

/// 换完后把新文件的位置回给界面，丢弃它就是没换成
pub(super) type Released = oneshot::Sender<String>;

static WAITING: Mutex<Option<HashMap<String, oneshot::Sender<Released>>>> = Mutex::new(None);

/// 任务取消或等到之后注销，界面迟来的请求不会找到它
struct Registration<'a>(&'a str);

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        if let Some(waiting) = WAITING.lock().as_mut() {
            waiting.remove(self.0);
        }
    }
}

/// 登记后调用 `announce` 通知界面，等它放开旧文件；没等到返回 None
pub(super) async fn wait_for_release(track_id: &str, announce: impl FnOnce()) -> Option<Released> {
    wait_within(track_id, RELEASE_TIMEOUT, announce).await
}

async fn wait_within(
    track_id: &str,
    timeout: Duration,
    announce: impl FnOnce(),
) -> Option<Released> {
    let (sender, receiver) = oneshot::channel();
    WAITING
        .lock()
        .get_or_insert_default()
        .insert(track_id.to_owned(), sender);
    let _registration = Registration(track_id);
    announce();
    tokio::time::timeout(timeout, receiver).await.ok()?.ok()
}

/// 界面已经放开旧文件，可以换了；等换完才返回新文件的位置，没换成返回空。失败原因走下载进度事件
#[tauri::command]
pub async fn replace_download(track_id: String) -> AppResult<Option<String>> {
    let waiting = WAITING
        .lock()
        .as_mut()
        .and_then(|waiting| waiting.remove(&track_id));
    let Some(waiting) = waiting else {
        return Ok(None);
    };
    let (released, replaced) = oneshot::channel();
    if waiting.send(released).is_err() {
        return Ok(None);
    }
    Ok(replaced.await.ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_page_is_answered_only_after_the_files_were_swapped() {
        let (announced, ready) = oneshot::channel();
        let swapped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let swap = {
            let swapped = swapped.clone();
            tokio::spawn(async move {
                let released = wait_within("handover:done", Duration::from_secs(60), || {
                    announced.send(()).unwrap();
                })
                .await
                .unwrap();
                tokio::task::yield_now().await;
                swapped.store(true, std::sync::atomic::Ordering::Release);
                released.send("/dl/Song.flac".into()).unwrap();
            })
        };
        ready.await.unwrap();
        let path = replace_download("handover:done".into()).await.unwrap();
        assert_eq!(path.as_deref(), Some("/dl/Song.flac"));
        assert!(swapped.load(std::sync::atomic::Ordering::Acquire));
        swap.await.unwrap();
    }

    #[tokio::test]
    async fn a_failed_swap_is_reported_as_not_replaced() {
        let (announced, ready) = oneshot::channel();
        let swap = tokio::spawn(async move {
            let released = wait_within("handover:failed", Duration::from_secs(60), || {
                announced.send(()).unwrap();
            })
            .await;
            drop(released);
        });
        ready.await.unwrap();
        let path = replace_download("handover:failed".into()).await.unwrap();
        assert_eq!(path, None);
        swap.await.unwrap();
    }

    /// 页面没有回应时不能一直占着下载名额；之后迟来的请求也不能卡住
    #[tokio::test]
    async fn a_silent_page_does_not_hold_the_download_and_a_late_answer_is_ignored() {
        let released = wait_within("handover:silent", Duration::from_millis(10), || {}).await;
        assert!(released.is_none());
        let path = replace_download("handover:silent".into()).await.unwrap();
        assert_eq!(path, None);
    }

    #[tokio::test]
    async fn cancelling_while_waiting_forgets_the_request() {
        let waiting = wait_within("handover:cancelled", Duration::from_secs(60), || {});
        assert!(tokio::time::timeout(Duration::from_millis(10), waiting)
            .await
            .is_err());
        let path = replace_download("handover:cancelled".into()).await.unwrap();
        assert_eq!(path, None);
    }
}
