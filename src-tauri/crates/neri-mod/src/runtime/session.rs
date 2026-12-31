use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use tokio::sync::{oneshot, watch};

use super::json::{null, Json};
use super::{CallError, Caller, Place};
use crate::sandbox::Sandbox;

/// 一个模组同时最多有这么多请求，和 Android 端一致
const MAX_REQUESTS: usize = 32;

pub(super) type Answer = Result<Json, CallError>;

struct Call {
    answer: oneshot::Sender<Answer>,
    caller: Option<Arc<Caller>>,
}

/// 丢掉 `cancel` 就等于取消。`call` 是发出它的那次调用，0 表示不属于任何一次
struct Request {
    call: u32,
    online: bool,
    _cancel: oneshot::Sender<()>,
}

struct Work {
    calls: BTreeMap<u32, Call>,
    requests: BTreeMap<u64, Request>,
    next_call: u32,
    last_used: Instant,
    closed: bool,
}

/// 一个正在运行的模组
pub(super) struct Session {
    pub mod_id: String,
    pub number: u64,
    sandbox: Arc<Sandbox>,
    started: watch::Sender<Option<Result<(), CallError>>>,
    work: Mutex<Work>,
}

/// 发出一次调用以后等它的回答。等的人走了，这次调用就从表里去掉
pub(super) struct Waiting {
    session: Arc<Session>,
    id: u32,
    caller: Option<Arc<Caller>>,
    answer: Option<oneshot::Receiver<Answer>>,
}

impl Waiting {
    pub(super) async fn answer(mut self) -> Answer {
        let Some(answer) = self.answer.take() else {
            return Err(CallError::stopped());
        };
        let result = answer.await.unwrap_or_else(|_| Err(CallError::stopped()));
        self.caller = None;
        result
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        if let Some(caller) = &self.caller {
            caller.left.store(true, Ordering::Relaxed);
        }
        let mut work = self.session.work.lock();
        work.calls.remove(&self.id);
        work.last_used = Instant::now();
    }
}

impl Session {
    pub(super) fn new(mod_id: &str, number: u64, sandbox: Arc<Sandbox>) -> Arc<Self> {
        Arc::new(Self {
            mod_id: mod_id.to_owned(),
            number,
            sandbox,
            started: watch::Sender::new(None),
            work: Mutex::new(Work {
                calls: BTreeMap::new(),
                requests: BTreeMap::new(),
                next_call: 1,
                last_used: Instant::now(),
                closed: false,
            }),
        })
    }

    pub(super) fn touch(&self) {
        self.work.lock().last_used = Instant::now();
    }

    pub(super) fn is_started(&self) -> bool {
        matches!(&*self.started.borrow(), Some(Ok(())))
    }

    /// 只认第一次的结果
    pub(super) fn settle_start(&self, result: Result<(), CallError>) {
        self.started.send_if_modified(|state| {
            let first = state.is_none();
            if first {
                *state = Some(result);
            }
            first
        });
    }

    pub(super) async fn wait_started(&self) -> Result<(), CallError> {
        let mut state = self.started.subscribe();
        let settled = state.wait_for(Option::is_some).await;
        match settled {
            Ok(result) => result.clone().unwrap_or(Ok(())),
            Err(_) => Err(CallError::stopped()),
        }
    }

    pub(super) fn is_idle(&self, limit: Duration) -> bool {
        let work = self.work.lock();
        work.calls.is_empty() && work.requests.is_empty() && work.last_used.elapsed() >= limit
    }

    fn deliver(&self, kind: &str, payload: &impl Serialize) {
        if let Ok(text) = serde_json::to_string(payload) {
            self.sandbox.deliver(self.number, kind, text);
        }
    }

    pub(super) fn emit(&self, name: &str, value: &RawValue) {
        let mut work = self.work.lock();
        work.last_used = Instant::now();
        if !work.closed {
            self.deliver("event", &Event { name, value });
        }
    }

    pub(super) fn invoke(
        self: &Arc<Self>,
        name: &str,
        value: &RawValue,
        caller: Option<Arc<Caller>>,
    ) -> Result<Waiting, CallError> {
        let mut work = self.work.lock();
        if work.closed {
            return Err(CallError::stopped());
        }
        let id = work.next_call;
        work.next_call = id.wrapping_add(1).max(1);
        let (answer, receiver) = oneshot::channel();
        work.calls.insert(
            id,
            Call {
                answer,
                caller: caller.clone(),
            },
        );
        self.deliver("invoke", &Invocation { id, name, value });
        drop(work);
        Ok(Waiting {
            session: self.clone(),
            id,
            caller,
            answer: Some(receiver),
        })
    }

    pub(super) fn reply(&self, reply: Reply) {
        let Some(call) = self.work.lock().calls.remove(&reply.id) else {
            return;
        };
        let _ = call.answer.send(reply.answer());
    }

    /// 记下一个请求。返回发起它的人和取消的信号
    pub(super) fn begin_request(
        &self,
        id: u64,
        call: u32,
        online: bool,
    ) -> Result<(Option<Arc<Caller>>, oneshot::Receiver<()>), CallError> {
        let mut work = self.work.lock();
        let full = work.requests.len() >= MAX_REQUESTS;
        if work.closed || (full && !work.drop_abandoned()) {
            return Err(CallError::new("too many concurrent requests"));
        }
        let (cancel, cancelled) = oneshot::channel();
        // 编号由脚本带回来，它最多只能指向这个模组自己还没答完的调用
        let caller = work.calls.get(&call).and_then(|call| call.caller.clone());
        let request = Request {
            call,
            online,
            _cancel: cancel,
        };
        work.requests.insert(id, request);
        Ok((caller, cancelled))
    }

    pub(super) fn abort_request(&self, id: u64) {
        self.work.lock().requests.remove(&id);
    }

    pub(super) fn cancel_requests(&self) {
        self.work.lock().requests.clear();
    }

    pub(super) fn settle_request(&self, id: u64, result: Answer) {
        let mut work = self.work.lock();
        work.requests.remove(&id);
        work.last_used = Instant::now();
        if work.closed {
            return;
        }
        let (value, error, code) = match result {
            Ok(value) => (Some(value), None, None),
            Err(error) => (None, Some(error.message), error.code),
        };
        let ok = error.is_none();
        let settled = Settled {
            id,
            ok,
            value,
            error,
            code,
        };
        self.deliver("settle", &settled);
    }

    /// 关掉以后同一个模组可能马上又启动了，晚到的内容不能送进新的那一个
    pub(super) fn close(&self, cause: &CallError) {
        self.settle_start(Err(cause.clone()));
        let mut work = self.work.lock();
        work.closed = true;
        work.requests.clear();
        for (_, call) in std::mem::take(&mut work.calls) {
            let _ = call.answer.send(Err(cause.clone()));
        }
    }

    pub(super) fn stop(&self) {
        self.sandbox.stop(self.number);
    }
}

impl Work {
    /// 停掉最早一个没人等的联网请求：发起它的那次调用已经有别的来源答上了，或者用户切走了。
    /// 一个都没有时返回 false。
    ///
    /// 脚本常常让几次调用共用一个请求，这里看不出后面还有谁在等，所以还放得下时谁也不停。
    /// 读写存储、改页面、登录这些从来不停，停了会丢掉用户的改动
    fn drop_abandoned(&mut self) -> bool {
        let abandoned = |request: &Request| {
            request.online && request.call != 0 && !self.calls.contains_key(&request.call)
        };
        let mut requests = self.requests.iter();
        let oldest = requests.find(|(_, request)| abandoned(request));
        let Some(id) = oldest.map(|(id, _)| *id) else {
            return false;
        };
        self.requests.remove(&id).is_some()
    }
}

#[derive(Serialize)]
struct Event<'a> {
    name: &'a str,
    value: &'a RawValue,
}

#[derive(Serialize)]
struct Invocation<'a> {
    id: u32,
    name: &'a str,
    value: &'a RawValue,
}

#[derive(Serialize)]
struct Settled {
    id: u64,
    ok: bool,
    value: Option<Json>,
    error: Option<String>,
    code: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Reply {
    id: u32,
    ok: bool,
    value: Option<Json>,
    error: Option<String>,
    code: Option<String>,
    file: Option<String>,
    line: Option<u32>,
}

impl Reply {
    /// 脚本没有处理的错误会原样传回来，界面据此告诉用户该打开哪一项、登录哪个平台
    fn answer(self) -> Answer {
        if self.ok {
            return Ok(self.value.unwrap_or_else(null));
        }
        let file = self.file.unwrap_or_else(|| crate::pack::ENTRY.to_owned());
        let line = self.line.filter(|line| *line > 0);
        Err(CallError {
            message: self.error.unwrap_or_else(|| "failed".to_owned()),
            code: self.code.filter(|code| !code.is_empty()),
            at: line.map(|line| Place { file, line }),
        })
    }
}
