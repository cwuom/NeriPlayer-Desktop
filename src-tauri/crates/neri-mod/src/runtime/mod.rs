//! 管理隔离进程里的脚本会话。会话按需启动、闲置后关闭；没有任何会话时连进程也一起结束，
//! 没装模组或者模组没被用到时，这里不持有线程、连接和定时任务

mod error;
pub mod json;
mod session;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::value::RawValue;
use tokio::runtime::Handle;
use tokio::sync::oneshot;

pub use error::{codes, CallError, Place};
pub use json::Json;
use session::{Reply, Session};

use crate::engine::Failure;
use crate::isolate::{IsolateBoot, CHECKED};
use crate::sandbox::{Launcher, Sandbox, SandboxEvents};

const START_TIMEOUT: Duration = Duration::from_secs(20);
const REAP_INTERVAL: Duration = Duration::from_secs(30);
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
const FETCH: &str = "http.fetch";

pub type Pending<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// 正等着结果的人。`tapped` 表示他刚刚点了一下，模组这时才能弹窗口
#[derive(Debug, Default)]
pub struct Caller {
    pub tapped: bool,
    /// 等不及已经走了。问题还开着时用户仍然可以答应，权限照样打开，只是那件事不再做
    pub left: AtomicBool,
    /// 这一次已经被拒绝过，不能换一项接着问
    pub refused: AtomicBool,
}

impl Caller {
    pub fn tapped() -> Arc<Self> {
        Arc::new(Self {
            tapped: true,
            ..Self::default()
        })
    }

    pub fn waiting() -> Arc<Self> {
        Arc::default()
    }

    pub(crate) fn has_left(&self) -> bool {
        self.left.load(Ordering::Relaxed)
    }

    pub(crate) fn has_refused(&self) -> bool {
        self.refused.load(Ordering::Relaxed)
    }
}

/// 运行时之外的一切：代码从哪里来，声明和日志交给谁，请求怎么做
pub(crate) trait RuntimeHost: Send + Sync {
    /// 会读磁盘，在后台线程上调用
    fn load_boot(&self, mod_id: &str) -> Result<IsolateBoot, CallError>;
    /// 闲置多久以后关掉，空着表示一直留着
    fn idle_limit(&self, mod_id: &str) -> Option<Duration>;
    fn on_contributions(&self, mod_id: &str, declared: &str);
    fn on_update_notice(&self, mod_id: &str, notice: &str);
    fn on_log(&self, mod_id: &str, level: char, message: &str);
    fn on_fault(&self, mod_id: &str, failure: Failure, message: &str);
    fn handle(
        &self,
        mod_id: String,
        operation: String,
        input: Json,
        caller: Option<Arc<Caller>>,
    ) -> Pending<Result<Json, CallError>>;
}

#[derive(Default)]
struct State {
    sessions: HashMap<String, Arc<Session>>,
    checks: HashMap<u64, oneshot::Sender<Option<String>>>,
    sandbox: Option<(u64, Arc<Sandbox>)>,
    next_number: u64,
    reaping: bool,
}

impl State {
    fn number(&mut self) -> u64 {
        self.next_number += 1;
        self.next_number
    }

    fn by_number(&self, number: u64) -> Option<Arc<Session>> {
        self.sessions
            .values()
            .find(|session| session.number == number)
            .cloned()
    }
}

pub(crate) struct Runtime {
    handle: Handle,
    launcher: Arc<dyn Launcher>,
    host: Weak<dyn RuntimeHost>,
    /// 启动、停止和更新一次只做一件
    lifecycle: tokio::sync::Mutex<()>,
    state: Mutex<State>,
    me: Weak<Runtime>,
}

impl Runtime {
    pub(crate) fn new(
        handle: Handle,
        launcher: Arc<dyn Launcher>,
        host: Weak<dyn RuntimeHost>,
    ) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            handle,
            launcher,
            host,
            lifecycle: tokio::sync::Mutex::default(),
            state: Mutex::default(),
            me: me.clone(),
        })
    }

    pub(crate) async fn start(&self, mod_id: &str) -> Result<(), CallError> {
        self.ready(mod_id).await.map(drop)
    }

    /// `caller` 是正等着结果的人，没有人等时为空，这次调用引出的请求就不会弹出询问
    pub(crate) async fn invoke(
        &self,
        mod_id: &str,
        name: &str,
        value: &RawValue,
        timeout: Duration,
        caller: Option<Arc<Caller>>,
    ) -> Result<Json, CallError> {
        let answer = async {
            let session = self.ready(mod_id).await?;
            session.invoke(name, value, caller)?.answer().await
        };
        tokio::time::timeout(timeout, answer)
            .await
            .unwrap_or_else(|_| {
                let seconds = timeout.as_secs();
                Err(CallError::timeout(format!("no answer within {seconds} s")))
            })
    }

    pub(crate) async fn emit(
        &self,
        mod_id: &str,
        name: &str,
        value: &RawValue,
    ) -> Result<(), CallError> {
        self.ready(mod_id).await?.emit(name, value);
        Ok(())
    }

    /// 只通知已经在运行的会话；没在运行的下次启动时自然会读到新值
    pub(crate) fn emit_if_running(&self, mod_id: &str, name: &str, value: &RawValue) {
        let session = self.state.lock().sessions.get(mod_id).cloned();
        if let Some(session) = session.filter(|session| session.is_started()) {
            session.emit(name, value);
        }
    }

    pub(crate) fn is_running(&self, mod_id: &str) -> bool {
        self.state.lock().sessions.contains_key(mod_id)
    }

    pub(crate) async fn stop(&self, mod_id: &str, reason: &str) {
        let _turn = self.lifecycle.lock().await;
        self.retire(mod_id, reason);
        self.release_if_unused();
    }

    /// 停掉旧代码并完成 `change`，期间没有人能再启动这个模组，新的授权不会落到旧代码手里
    pub(crate) async fn replace<T>(
        &self,
        mod_id: &str,
        change: impl FnOnce() -> Result<T, CallError> + Send + 'static,
    ) -> Result<T, CallError>
    where
        T: Send + 'static,
    {
        let _turn = self.lifecycle.lock().await;
        self.retire(mod_id, "updating");
        blocking(change).await
    }

    /// 权限被收回时，已经发出去的请求也要停下
    pub(crate) fn cancel_requests(&self, mod_id: &str) {
        let session = self.state.lock().sessions.get(mod_id).cloned();
        if let Some(session) = session {
            session.cancel_requests();
        }
    }

    /// 只看语法，不执行。返回引擎给出的说明，里面带着 `文件:行号`；没有错误或者没查成时为空
    pub(crate) async fn check(&self, boot: IsolateBoot) -> Option<String> {
        let (answer, waiting) = oneshot::channel();
        let number = {
            let _turn = self.lifecycle.lock().await;
            let sandbox = self.connected().await.ok()?;
            let mut state = self.state.lock();
            let number = state.number();
            state.checks.insert(number, answer);
            sandbox.start(number, &boot).ok()?;
            number
        };
        let result = tokio::time::timeout(CHECK_TIMEOUT, waiting).await;
        let sandbox = self.state.lock().sandbox.clone();
        if let Some((_, sandbox)) = sandbox {
            sandbox.stop(number);
        }
        self.watch_idle();
        result.ok()?.ok()?
    }

    async fn ready(&self, mod_id: &str) -> Result<Arc<Session>, CallError> {
        let known = self.state.lock().sessions.get(mod_id).cloned();
        let session = match known {
            Some(session) => session,
            None => self.launch(mod_id).await?,
        };
        session.touch();
        tokio::time::timeout(START_TIMEOUT, session.wait_started())
            .await
            .map_err(|_| CallError::timeout("mod did not finish starting"))??;
        Ok(session)
    }

    async fn launch(&self, mod_id: &str) -> Result<Arc<Session>, CallError> {
        let _turn = self.lifecycle.lock().await;
        if let Some(session) = self.state.lock().sessions.get(mod_id) {
            return Ok(session.clone());
        }
        let host = self.host.upgrade().ok_or_else(CallError::stopped)?;
        let id = mod_id.to_owned();
        let boot = blocking(move || host.load_boot(&id)).await?;
        let sandbox = self.connected().await?;
        let session = {
            let mut state = self.state.lock();
            let session = Session::new(mod_id, state.number(), sandbox.clone());
            state.sessions.insert(mod_id.to_owned(), session.clone());
            session
        };
        sandbox.start(session.number, &boot)?;
        self.watch_idle();
        Ok(session)
    }

    /// 只在持有 `lifecycle` 时调用
    async fn connected(&self) -> Result<Arc<Sandbox>, CallError> {
        let generation = {
            let mut state = self.state.lock();
            if let Some((_, sandbox)) = &state.sandbox {
                return Ok(sandbox.clone());
            }
            state.number()
        };
        let launcher = self.launcher.clone();
        let events = Arc::new(Events {
            generation,
            runtime: self.me.clone(),
        });
        let sandbox = blocking(move || Ok(Arc::new(Sandbox::connect(&*launcher, events)?))).await?;
        self.state.lock().sandbox = Some((generation, sandbox.clone()));
        Ok(sandbox)
    }

    fn retire(&self, mod_id: &str, reason: &str) {
        let session = self.state.lock().sessions.remove(mod_id);
        if let Some(session) = session {
            session.close(&CallError::new(format!("mod was stopped: {reason}")));
            session.stop();
        }
    }

    fn release_if_unused(&self) -> bool {
        let mut state = self.state.lock();
        let unused = state.sessions.is_empty() && state.checks.is_empty();
        if unused {
            let sandbox = state.sandbox.take();
            drop(state);
            drop(sandbox);
        }
        unused
    }

    fn watch_idle(&self) {
        if std::mem::replace(&mut self.state.lock().reaping, true) {
            return;
        }
        let runtime = self.me.clone();
        self.handle.spawn(async move {
            loop {
                tokio::time::sleep(REAP_INTERVAL).await;
                let Some(runtime) = runtime.upgrade() else {
                    return;
                };
                if runtime.reap().await {
                    return;
                }
            }
        });
    }

    /// 关掉闲置的会话。返回 true 表示已经没有东西要看着了
    async fn reap(&self) -> bool {
        let _turn = self.lifecycle.lock().await;
        let Some(host) = self.host.upgrade() else {
            return true;
        };
        let sessions: Vec<Arc<Session>> = self.state.lock().sessions.values().cloned().collect();
        for session in sessions {
            let limit = host.idle_limit(&session.mod_id);
            if limit.is_some_and(|limit| session.is_idle(limit)) {
                self.retire(&session.mod_id, "idle");
            }
        }
        let finished = self.release_if_unused();
        if finished {
            self.state.lock().reaping = false;
        }
        finished
    }

    fn message(&self, number: u64, method: &str, payload: Option<&str>) {
        if method == CHECKED {
            if let Some(answer) = self.state.lock().checks.remove(&number) {
                let _ = answer.send(None);
            }
            return;
        }
        // 已经结束的会话迟到的声明和回答不能算到后来启动的那一个头上
        let session = self.state.lock().by_number(number);
        let (Some(session), Some(host)) = (session, self.host.upgrade()) else {
            return;
        };
        session.touch();
        if let Err(error) = self.receive(&host, &session, method, payload) {
            let text = format!("malformed {method} message: {error}");
            host.on_log(&session.mod_id, 'e', &text);
        }
    }

    /// 内容完全不可信，解析失败只记日志
    fn receive(
        &self,
        host: &Arc<dyn RuntimeHost>,
        session: &Arc<Session>,
        method: &str,
        payload: Option<&str>,
    ) -> serde_json::Result<()> {
        let id = session.mod_id.as_str();
        let text = payload.unwrap_or_default();
        match method {
            "ready" | "contribute" => {
                host.on_contributions(id, text);
                session.settle_start(Ok(()));
            }
            "reply" => session.reply(serde_json::from_str::<Reply>(text)?),
            "request" => self.request(host.clone(), session.clone(), serde_json::from_str(text)?),
            "abort" => session.abort_request(text.parse().unwrap_or_default()),
            "log" => {
                let mut chars = text.chars();
                if let Some(level) = chars.next() {
                    host.on_log(id, level, chars.as_str());
                }
            }
            "rejection" => host.on_log(id, 'e', &format!("unhandled rejection: {text}")),
            "update" => host.on_update_notice(id, text),
            _ => {
                let name: String = method.chars().take(64).collect();
                host.on_log(id, 'e', &format!("unknown message: {name}"));
            }
        }
        Ok(())
    }

    fn request(&self, host: Arc<dyn RuntimeHost>, session: Arc<Session>, request: Request) {
        let id = request.id;
        let online = request.operation == FETCH;
        let (caller, cancelled) = match session.begin_request(id, request.call, online) {
            Ok(begun) => begun,
            Err(error) => return session.settle_request(id, Err(error)),
        };
        let input = request.value.unwrap_or_else(json::null);
        let work = host.handle(session.mod_id.clone(), request.operation, input, caller);
        self.handle.spawn(async move {
            let result = tokio::select! {
                result = work => result,
                _ = cancelled => Err(CallError::new("cancelled")),
            };
            session.settle_request(id, result);
        });
    }

    fn fault(&self, number: u64, failure: Failure, message: &str) {
        if let Some(answer) = self.state.lock().checks.remove(&number) {
            let _ = answer.send(Some(message.to_owned()));
            return;
        }
        let session = self.state.lock().by_number(number);
        let (Some(session), Some(host)) = (session, self.host.upgrade()) else {
            return;
        };
        // 先记日志再告诉等它启动的人，他们收到以后马上就会去看原因
        host.on_fault(&session.mod_id, failure, message);
        let cause = CallError::new(message);
        if failure == Failure::Script {
            session.settle_start(Err(cause));
            return;
        }
        // 超时或内存耗尽后脚本内部状态已不可信。先摘掉再清理，下一次调用才不会落到它上面
        self.state.lock().sessions.remove(&session.mod_id);
        session.close(&cause);
        session.stop();
    }

    fn died(&self, generation: u64, suspects: &[u64]) {
        let (sessions, checks) = {
            let mut state = self.state.lock();
            if state.sandbox.as_ref().map(|(current, _)| *current) != Some(generation) {
                return;
            }
            state.sandbox = None;
            (
                std::mem::take(&mut state.sessions),
                std::mem::take(&mut state.checks),
            )
        };
        drop(checks);
        // 只记正在执行代码的。几个同时在运行时说不清是谁，这次就都不记
        let culprit = match suspects {
            [suspect] => sessions.values().find(|session| session.number == *suspect),
            _ => None,
        };
        // 先记账再告诉等着的人：谁一收到失败就再调用它，也得先看到它已经被停用
        if let (Some(culprit), Some(host)) = (culprit, self.host.upgrade()) {
            let message = "the script process crashed while this mod was running";
            host.on_fault(&culprit.mod_id, Failure::Crashed, message);
        }
        for session in sessions.values() {
            session.close(&CallError::new("mod sandbox died"));
        }
    }
}

#[derive(Deserialize)]
struct Request {
    id: u64,
    operation: String,
    #[serde(default)]
    value: Option<Json>,
    /// 发起它的那次调用，0 表示不属于任何一次
    #[serde(default)]
    call: u32,
}

struct Events {
    generation: u64,
    runtime: Weak<Runtime>,
}

impl SandboxEvents for Events {
    fn message(&self, session: u64, method: &str, payload: Option<&str>) {
        if let Some(runtime) = self.runtime.upgrade() {
            runtime.message(session, method, payload);
        }
    }

    fn fault(&self, session: u64, failure: Failure, message: &str) {
        if let Some(runtime) = self.runtime.upgrade() {
            runtime.fault(session, failure, message);
        }
    }

    fn died(&self, suspects: Vec<u64>) {
        if let Some(runtime) = self.runtime.upgrade() {
            runtime.died(self.generation, &suspects);
        }
    }
}

/// 读写磁盘和启动进程放在后台线程上
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, CallError> + Send + 'static,
) -> Result<T, CallError> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| Err(CallError::new(error.to_string())))
}
