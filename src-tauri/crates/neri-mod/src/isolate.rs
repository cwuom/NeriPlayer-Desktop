//! 一个正在运行的模组：独立的 QuickJS 堆加一条专属线程。所有脚本代码只在这条线程上执行

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::engine::{Engine, Failure, ScriptError, ScriptHost};
use crate::pack::{self, MAX_TEXT_BYTES};
use crate::transforms;

/// 混淆过的脚本启动时要先还原字符串表，比平时的一轮慢得多
const START_BUDGET: Duration = Duration::from_secs(8);
const TURN_BUDGET: Duration = Duration::from_secs(4);
pub(crate) const MINIMUM_INTERVAL_MS: u64 = 250;
const MAX_TIMERS: usize = 256;
const MAX_TIMER_DELAY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;
const MEMORY_BYTES: usize = 48 * 1024 * 1024;
const ENGINE_STACK_BYTES: usize = 512 * 1024;
/// 解释器之外，字符串、JSON 和编解码也在这条线程上跑，比引擎自己的上限多留一些
const THREAD_STACK_BYTES: usize = 2 * 1024 * 1024;

/// 语法没有问题时的回答，有问题时是一次 fault
pub(crate) const CHECKED: &str = "checked";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IsolateScript {
    pub file: String,
    pub source: String,
}

/// 一次启动要用的全部内容，脚本依次是公共运行库、对应种类的接口、模组自己的代码
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct IsolateBoot {
    /// 空着时只检查语法。没装运行库，脚本就算执行也什么都做不了，何况这里不执行
    pub boot: String,
    pub scripts: Vec<IsolateScript>,
    /// 模组由几个文件组成时，能被引用的那些：路径和内容。单个脚本的模组为空
    pub files: Option<BTreeMap<String, String>>,
}

/// 隔离环境发出的消息，在脚本线程上调用
pub(crate) trait Outbox: Send + Sync {
    fn message(&self, method: &str, payload: Option<&str>);
    fn fault(&self, failure: Failure, message: &str);
    /// 开始或结束执行代码
    fn turn(&self, running: bool);
    /// 线程已经做完最后一件事
    fn gone(&self);
}

enum Task {
    Deliver(String, Option<String>),
    Stop,
}

pub(crate) struct Isolate {
    tasks: Sender<Task>,
    cancelled: Arc<AtomicBool>,
}

impl Isolate {
    pub(crate) fn start(boot: IsolateBoot, outbox: Arc<dyn Outbox>) -> std::io::Result<Self> {
        let (tasks, inbox) = channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        std::thread::Builder::new()
            .name("neri-mod".into())
            .stack_size(THREAD_STACK_BYTES)
            .spawn(move || {
                Worker::new(boot, outbox.clone(), flag).run(&inbox);
                outbox.gone();
            })?;
        Ok(Self { tasks, cancelled })
    }

    pub(crate) fn deliver(&self, kind: String, payload: Option<String>) {
        // 已经停下的收不到，晚到的消息直接丢掉
        let _ = self.tasks.send(Task::Deliver(kind, payload));
    }

    /// 不等它停下来就返回
    pub(crate) fn stop(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        let _ = self.tasks.send(Task::Stop);
    }
}

impl Drop for Isolate {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Timer {
    due: Instant,
    repeat: Option<Duration>,
    /// 同时到点的按登记的先后来
    order: u64,
}

struct Host {
    boot: IsolateBoot,
    outbox: Arc<dyn Outbox>,
    timers: RefCell<HashMap<u64, Timer>>,
    next_order: Cell<u64>,
    imported: RefCell<HashSet<String>>,
}

impl ScriptHost for Host {
    fn call(&self, method: &str, payload: Option<&str>) -> Result<Option<String>, String> {
        let text = payload.unwrap_or_default();
        match method {
            "boot" => return Ok(Some(self.boot.boot.clone())),
            "module" => return self.module(text).map(Some),
            "utf8.decode" => return Ok(Some(transforms::decode_utf8(text))),
            "timer.set" => self.schedule(text)?,
            "timer.clear" => {
                if let Ok(id) = text.parse() {
                    self.timers.borrow_mut().remove(&id);
                }
            }
            _ => self.outbox.message(method, payload),
        }
        Ok(None)
    }
}

impl Host {
    /// 引用不到时说清楚原因，写代码的人直接就能改对
    fn module(&self, path: &str) -> Result<String, String> {
        let Some(files) = &self.boot.files else {
            return Err(format!(
                "this mod is a single file. Pack it as a ZIP to import '{path}'"
            ));
        };
        if let Some(source) = files.get(path) {
            self.imported.borrow_mut().insert(path.to_owned());
            return Ok(source.clone());
        }
        let similar = files.keys().find(|name| name.eq_ignore_ascii_case(path));
        let hint = if files.contains_key(&format!("{path}.js")) {
            format!(". Did you mean '{path}.js'?")
        } else if !pack::is_importable(path) {
            let kinds = pack::IMPORTABLE.join(", ");
            format!(". Only {kinds} files can be imported, read others with neri.assets")
        } else if let Some(similar) = similar {
            format!(". Did you mean '{similar}'?")
        } else if pack::is_script(path) {
            String::new()
        } else {
            let limit = MAX_TEXT_BYTES / 1024;
            format!(". Texts over {limit} KB are read with neri.assets")
        };
        Err(format!(
            "there is no file '{path}' to import in this mod{hint}"
        ))
    }

    /// 格式为 "id,延迟毫秒,是否重复"，由 core.js 拼出
    fn schedule(&self, specification: &str) -> Result<(), String> {
        let mut parts = specification.split(',');
        let id = parts.next().and_then(|id| id.parse::<u64>().ok());
        let delay = parts.next().and_then(|delay| delay.parse::<f64>().ok());
        let (Some(id), Some(delay)) = (id, delay) else {
            return Err("malformed timer".into());
        };
        let mut timers = self.timers.borrow_mut();
        if timers.len() >= MAX_TIMERS {
            return Err("too many active timers".into());
        }
        let delay = delay.clamp(0.0, MAX_TIMER_DELAY_MS) as u64;
        let repeat = (parts.next() == Some("1"))
            .then(|| Duration::from_millis(delay.max(MINIMUM_INTERVAL_MS)));
        let order = self.next_order.replace(self.next_order.get() + 1);
        let due = Instant::now() + Duration::from_millis(delay);
        timers.insert(id, Timer { due, repeat, order });
        Ok(())
    }

    fn next_due(&self) -> Option<Instant> {
        self.timers.borrow().values().map(|timer| timer.due).min()
    }

    /// 取出一个到点的定时器，只响一次的顺便拿掉
    fn take_due(&self, now: Instant) -> Option<u64> {
        let mut timers = self.timers.borrow_mut();
        let (&id, _) = timers
            .iter()
            .filter(|(_, timer)| timer.due <= now)
            .min_by_key(|(_, timer)| (timer.due, timer.order))?;
        if timers.get(&id).is_some_and(|timer| timer.repeat.is_none()) {
            timers.remove(&id);
        }
        Some(id)
    }

    /// 重复的从这一次做完开始重新计时，脚本慢的时候不会越攒越多
    fn rearm(&self, id: u64) {
        if let Some(timer) = self.timers.borrow_mut().get_mut(&id) {
            if let Some(interval) = timer.repeat {
                timer.due = Instant::now() + interval;
            }
        }
    }
}

struct Worker {
    host: Rc<Host>,
    outbox: Arc<dyn Outbox>,
    cancelled: Arc<AtomicBool>,
    engine: Option<Engine>,
}

impl Worker {
    fn new(boot: IsolateBoot, outbox: Arc<dyn Outbox>, cancelled: Arc<AtomicBool>) -> Self {
        let host = Rc::new(Host {
            boot,
            outbox: outbox.clone(),
            timers: RefCell::default(),
            next_order: Cell::new(0),
            imported: RefCell::default(),
        });
        Self {
            host,
            outbox,
            cancelled,
            engine: None,
        }
    }

    fn run(mut self, inbox: &Receiver<Task>) {
        self.turn(Self::boot);
        while let Some(task) = self.next(inbox) {
            match task {
                Step::Stop => break,
                Step::Deliver(kind, payload) => {
                    self.turn(|worker| worker.dispatch(&kind, payload.as_deref(), TURN_BUDGET))
                }
                Step::Timer(id) => {
                    self.turn(|worker| {
                        worker.dispatch("timer", Some(&id.to_string()), TURN_BUDGET)
                    });
                    self.host.rearm(id);
                }
            }
        }
        // 释放引擎也是在执行原生代码，出了事同样要查得到
        self.outbox.turn(true);
        self.engine = None;
        self.outbox.turn(false);
    }

    fn next(&self, inbox: &Receiver<Task>) -> Option<Step> {
        // 先收消息再看定时器，密集的定时器不会把应用的回答一直压在后面
        let waited = match self.host.next_due() {
            Some(due) => inbox.recv_timeout(due.saturating_duration_since(Instant::now())),
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match waited {
            Ok(Task::Deliver(kind, payload)) => Some(Step::Deliver(kind, payload)),
            Ok(Task::Stop) | Err(RecvTimeoutError::Disconnected) => Some(Step::Stop),
            Err(RecvTimeoutError::Timeout) => match self.host.take_due(Instant::now()) {
                Some(id) => Some(Step::Timer(id)),
                None => self.next(inbox),
            },
        }
    }

    fn turn(&mut self, action: impl FnOnce(&mut Self) -> Result<(), ScriptError>) {
        if self.cancelled.load(Ordering::Relaxed) {
            return;
        }
        self.outbox.turn(true);
        let result = action(self);
        self.outbox.turn(false);
        if let Err(error) = result {
            if !self.cancelled.load(Ordering::Relaxed) {
                self.outbox.fault(error.failure, &error.message);
            }
        }
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: Option<&str>,
        budget: Duration,
    ) -> Result<(), ScriptError> {
        match &self.engine {
            Some(engine) => engine.dispatch(kind, payload, budget),
            None => Ok(()),
        }
    }

    fn boot(&mut self) -> Result<(), ScriptError> {
        let engine = Engine::new(
            self.host.clone(),
            self.cancelled.clone(),
            MEMORY_BYTES,
            ENGINE_STACK_BYTES,
        )?;
        let boot = &self.host.boot;
        let entry = boot.scripts.len().saturating_sub(1);
        if boot.boot.is_empty() {
            self.check(&engine, entry)?;
            self.outbox.message(CHECKED, None);
            return Ok(());
        }
        for (index, script) in boot.scripts.iter().enumerate() {
            let module = index == entry && boot.files.is_some();
            engine.evaluate(&script.source, &script.file, START_BUDGET, module)?;
        }
        engine.dispatch("started", None, START_BUDGET)?;
        // 解析源码会留下大量一次性对象，启动后回收一次，常驻内存能降到引擎基线附近
        engine.collect_garbage();
        self.engine = Some(engine);
        Ok(())
    }

    /// 从入口出发能走到的文件一次就都查了，剩下没有人引用的再一个一个查
    fn check(&self, engine: &Engine, entry: usize) -> Result<(), ScriptError> {
        let boot = &self.host.boot;
        let Some(entry) = boot.scripts.get(entry) else {
            return Ok(());
        };
        engine.check(
            &entry.source,
            &entry.file,
            START_BUDGET,
            boot.files.is_some(),
        )?;
        for (path, source) in boot.files.iter().flatten() {
            let seen = *path == entry.file || self.host.imported.borrow().contains(path);
            if !seen && pack::is_script(path) {
                engine.check(source, path, START_BUDGET, true)?;
            }
        }
        Ok(())
    }
}

enum Step {
    Deliver(String, Option<String>),
    Timer(u64),
    Stop,
}
