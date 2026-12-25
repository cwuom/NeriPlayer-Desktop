//! 和主窗口之间的一问一答。弹窗、播放器、歌单都在界面那边，模组要用时把请求送过去，由命令带回答案。
//! 窗口不在时马上说做不到，不会让脚本一直等着

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use neri_mod::{CallError, HostRequest, Json, ModHost, Pending};
use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;

const MAIN_WINDOW: &str = "main";
const REQUEST_EVENT: &str = "mod-request";
const CANCEL_EVENT: &str = "mod-cancel";
const CHANGED_EVENT: &str = "mod-changed";

type Answer = Result<Json, CallError>;
type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Answer>>>>;

pub struct Bridge {
    app: AppHandle,
    waiting: Waiting,
    next: AtomicU64,
    ready: AtomicBool,
}

/// `input` 是 JSON 文字，不拆开重排，数字和键的顺序都和模组写的一样
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    id: u64,
    mod_id: String,
    mod_name: String,
    operation: String,
    input: String,
}

fn closed() -> CallError {
    CallError::new("the app window is not open")
}

/// 模组不再等了就告诉界面，把窗口收走
struct Asked {
    id: u64,
    app: AppHandle,
    waiting: Waiting,
}

impl Drop for Asked {
    fn drop(&mut self) {
        if self.waiting.lock().remove(&self.id).is_some() {
            let _ = self.app.emit_to(MAIN_WINDOW, CANCEL_EVENT, self.id);
        }
    }
}

impl Bridge {
    pub(super) fn new(app: AppHandle) -> Self {
        Self {
            app,
            waiting: Arc::default(),
            next: AtomicU64::new(1),
            ready: AtomicBool::new(false),
        }
    }

    /// 界面装好了监听。重新加载过的页面不知道以前的请求，那些到此为止
    pub fn connect(&self) {
        self.disconnect();
        self.ready.store(true, Ordering::Release);
    }

    /// 主窗口没了
    pub fn disconnect(&self) {
        self.ready.store(false, Ordering::Release);
        let waiting: Vec<_> = self.waiting.lock().drain().collect();
        for (_, sender) in waiting {
            let _ = sender.send(Err(closed()));
        }
    }

    pub fn answer(&self, id: u64, answer: Answer) {
        if let Some(sender) = self.waiting.lock().remove(&id) {
            let _ = sender.send(answer);
        }
    }
}

impl ModHost for Bridge {
    fn request(&self, request: HostRequest) -> Pending<Answer> {
        if !self.ready.load(Ordering::Acquire) {
            return Box::pin(async { Err(closed()) });
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = oneshot::channel();
        self.waiting.lock().insert(id, sender);
        let asked = Asked {
            id,
            app: self.app.clone(),
            waiting: self.waiting.clone(),
        };
        let message = Request {
            id,
            mod_id: request.mod_id,
            mod_name: request.mod_name,
            operation: request.operation,
            input: request.input.get().to_owned(),
        };
        let sent = self.app.emit_to(MAIN_WINDOW, REQUEST_EVENT, message);
        Box::pin(async move {
            let _asked = asked;
            sent.map_err(|_| closed())?;
            receiver.await.unwrap_or_else(|_| Err(closed()))
        })
    }

    fn changed(&self) {
        let _ = self.app.emit_to(MAIN_WINDOW, CHANGED_EVENT, ());
    }
}
