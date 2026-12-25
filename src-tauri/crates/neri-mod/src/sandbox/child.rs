//! 隔离进程这一头。应用用同一个可执行文件加一个参数启动它，它只读写管道，不创建窗口

use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};

use super::lockdown;
use super::protocol::{read_frame, write_frame, ToChild, ToHost};
use crate::engine::Failure;
use crate::isolate::{Isolate, IsolateBoot, Outbox};

/// QuickJS 只在字节码的检查点上响应中断，个别内建函数可以长时间不经过检查点。
/// 超过硬上限时唯一可靠的办法是结束整个进程
const HARD_LIMIT: Duration = Duration::from_secs(12);
const EXIT_STUCK: i32 = 86;

type Output = Arc<Mutex<Box<dyn Write + Send>>>;

/// 一直运行到应用关掉管道。返回后进程应当立即结束
pub fn run_sandbox() {
    let input = std::io::stdin();
    let output: Output = Arc::new(Mutex::new(Box::new(std::io::stdout())));
    lockdown::apply();
    let watchdog = Watchdog::start(output.clone(), HARD_LIMIT, |_| {
        std::process::exit(EXIT_STUCK)
    });
    let _ = serve(&mut input.lock(), &output, &watchdog);
}

pub(super) fn serve(
    input: &mut impl Read,
    output: &Output,
    watchdog: &Arc<Watchdog>,
) -> std::io::Result<()> {
    write_frame(&mut *output.lock(), &ToHost::Ready, "")?;
    let mut isolates: HashMap<u64, Isolate> = HashMap::new();
    while let Some((head, body)) = read_frame::<ToChild>(input)? {
        match head {
            ToChild::Start { session } => {
                let outbox = Arc::new(Pipe {
                    session,
                    output: output.clone(),
                    watchdog: watchdog.clone(),
                });
                let started = serde_json::from_str::<IsolateBoot>(&body)
                    .map_err(std::io::Error::from)
                    .and_then(|boot| Isolate::start(boot, outbox.clone()));
                match started {
                    Ok(isolate) => drop(isolates.insert(session, isolate)),
                    Err(error) => outbox.fault(Failure::Crashed, &error.to_string()),
                }
            }
            ToChild::Deliver { session, kind } => {
                if let Some(isolate) = isolates.get(&session) {
                    isolate.deliver(kind, (!body.is_empty()).then_some(body));
                }
            }
            ToChild::Stop { session } => drop(isolates.remove(&session)),
        }
    }
    Ok(())
}

struct Pipe {
    session: u64,
    output: Output,
    watchdog: Arc<Watchdog>,
}

impl Pipe {
    fn send(&self, head: &ToHost, body: &str) {
        // 应用已经不在了，主循环随后也会读到管道关闭
        let _ = write_frame(&mut *self.output.lock(), head, body);
    }
}

impl Outbox for Pipe {
    fn message(&self, method: &str, payload: Option<&str>) {
        let head = ToHost::Message {
            session: self.session,
            method: method.into(),
            empty: payload.is_none(),
        };
        self.send(&head, payload.unwrap_or_default());
    }

    fn fault(&self, failure: Failure, message: &str) {
        let session = self.session;
        self.send(&ToHost::Fault { session, failure }, message);
    }

    fn turn(&self, running: bool) {
        let session = self.session;
        // 先告诉对面再开始，崩掉的时候才查得到是谁
        self.send(&ToHost::Turn { session, running }, "");
        self.watchdog.mark(session, running);
    }

    fn gone(&self) {
        let session = self.session;
        self.send(&ToHost::Gone { session }, "");
    }
}

/// 只有脚本正在执行时才醒着，空闲时没有任何周期唤醒
pub(super) struct Watchdog {
    running: Mutex<HashMap<u64, Instant>>,
    changed: Condvar,
}

impl Watchdog {
    pub(super) fn start(
        output: Output,
        limit: Duration,
        on_stuck: impl Fn(u64) + Send + 'static,
    ) -> Arc<Self> {
        let watchdog = Arc::new(Self {
            running: Mutex::new(HashMap::new()),
            changed: Condvar::new(),
        });
        let weak = Arc::downgrade(&watchdog);
        let _ = std::thread::Builder::new()
            .name("neri-mod-watchdog".into())
            .spawn(move || Self::watch(&weak, &output, limit, on_stuck));
        watchdog
    }

    fn mark(&self, session: u64, running: bool) {
        let mut turns = self.running.lock();
        if running {
            let idle = turns.is_empty();
            turns.insert(session, Instant::now());
            if idle {
                self.changed.notify_one();
            }
        } else {
            turns.remove(&session);
        }
    }

    fn watch(watchdog: &Weak<Self>, output: &Output, limit: Duration, on_stuck: impl Fn(u64)) {
        while let Some(watchdog) = watchdog.upgrade() {
            let mut turns = watchdog.running.lock();
            let oldest = turns.iter().map(|(id, at)| (*at, *id)).min();
            match oldest {
                Some((at, session)) if at.elapsed() >= limit => {
                    turns.remove(&session);
                    drop(turns);
                    let _ = write_frame(&mut *output.lock(), &ToHost::Stuck { session }, "");
                    on_stuck(session);
                }
                Some((at, _)) => {
                    let left = limit.saturating_sub(at.elapsed());
                    watchdog.changed.wait_for(&mut turns, left);
                }
                None => watchdog.changed.wait(&mut turns),
            }
        }
    }
}
