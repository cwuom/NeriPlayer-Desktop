//! 每隔几小时做一次的事。只在应用开着的时候计时，关着的时候错过的，下次打开后补做一次

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use tokio::sync::Notify;

use super::{now_ms, Mods};
use crate::manifest::TASK_HOURS;
use crate::runtime::json::null;
use crate::store::read_json;

const FILE: &str = "tasks.json";
const HOUR_MS: f64 = 3_600_000.0;
/// 刚打开应用时先让界面和播放准备好
const SETTLE: Duration = Duration::from_secs(20);
const CHECK_MS: i64 = 60_000;
const LONGEST_WAIT_MS: i64 = 3_600_000;
const TIMEOUT: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
pub(super) struct Tasks {
    changed: Notify,
    /// 到了时间上一次还没做完的，这一次就不做了
    unfinished: Mutex<HashSet<String>>,
}

impl Tasks {
    pub(super) fn changed(&self) {
        self.changed.notify_one();
    }
}

struct Due {
    mod_id: String,
    task: String,
    key: String,
    interval_ms: i64,
}

impl Mods {
    /// 一直运行到模组系统不在了。没有模组登记时只是等着，不占定时器
    pub(super) fn keep_tasks(self: &Arc<Self>) {
        let mods = Arc::downgrade(self);
        self.handle.spawn(async move {
            tokio::time::sleep(SETTLE).await;
            loop {
                let Some(current) = mods.upgrade() else {
                    return;
                };
                let wait = current.start_due().await;
                let changed = current.tasks.changed.notified();
                match wait {
                    Some(wait) => {
                        let _ = tokio::time::timeout(wait, changed).await;
                    }
                    None => changed.await,
                }
            }
        });
    }

    fn registered(&self) -> Vec<Due> {
        let mods = self.registry.all();
        let running = mods.iter().filter(|known| known.running());
        running
            .flat_map(|known| {
                known.contributions.kept_tasks().map(|task| {
                    let hours = task.hours.clamp(*TASK_HOURS.start(), *TASK_HOURS.end());
                    Due {
                        mod_id: known.id().to_owned(),
                        task: task.id.clone(),
                        key: format!("{}/{}", known.id(), task.id),
                        interval_ms: (hours * HOUR_MS) as i64,
                    }
                })
            })
            .collect()
    }

    /// 做掉到了时间的，返回多久以后再看。没有登记的任务时为空
    async fn start_due(self: &Arc<Self>) -> Option<Duration> {
        let registered = self.registered();
        if registered.is_empty() {
            return None;
        }
        let file = self.store.file(FILE);
        let mut done: HashMap<String, i64> = read_json(&file);
        let before = done.clone();
        let now = now_ms();
        let mut wait = LONGEST_WAIT_MS;
        for due in &registered {
            // 第一次见到的从现在算起。时钟往回拨过的也重新算，不然要等很久
            let last = done.get(&due.key).copied().filter(|last| *last <= now);
            let last = last.unwrap_or(now);
            let late = now - last >= due.interval_ms;
            // 先记下来再做，做到一半应用被关掉也不会每次打开都重来
            let last = if late { now } else { last };
            done.insert(due.key.clone(), last);
            wait = wait.min(last + due.interval_ms - now);
            if late {
                self.start(due);
            }
        }
        done.retain(|key, _| registered.iter().any(|due| due.key == *key));
        if done != before {
            let text = serde_json::to_vec(&done).unwrap_or_default();
            if let Err(error) = neri_common::fsutil::atomic_write(&file, text) {
                log::warn!(target: "mods", "task times could not be saved: {error}");
            }
        }
        let wait = wait.clamp(CHECK_MS, LONGEST_WAIT_MS);
        Some(Duration::from_millis(wait.unsigned_abs()))
    }

    fn start(self: &Arc<Self>, due: &Due) {
        if !self.tasks.unfinished.lock().insert(due.key.clone()) {
            return;
        }
        let (mods, key) = (self.clone(), due.key.clone());
        let (mod_id, task) = (due.mod_id.clone(), due.task.clone());
        self.handle.spawn(async move {
            mods.logs
                .append(&mod_id, 'i', &format!("task {task} started"));
            let method = format!("task.{task}");
            let result = mods.call(&mod_id, &method, &null(), TIMEOUT, false).await;
            if let Err(error) = result {
                let message = format!("task {task} failed: {error}{}", error.place());
                mods.logs.append(&mod_id, 'e', &message);
            }
            mods.tasks.unfinished.lock().remove(&key);
        });
    }
}
