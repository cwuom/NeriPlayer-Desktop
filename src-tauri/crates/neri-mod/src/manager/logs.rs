use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::Serialize;

use super::now_ms;

const MAX_LINES: usize = 300;
const MAX_CHARS: usize = 4096;

#[derive(Debug, Clone, Serialize)]
pub struct LogLine {
    pub sequence: u64,
    pub at: i64,
    pub level: char,
    pub message: String,
}

#[derive(Default)]
struct Buffers {
    lines: HashMap<String, VecDeque<LogLine>>,
    sequence: u64,
}

/// 每个模组最近的日志，只留在内存里，供详情页查看
#[derive(Default)]
pub(crate) struct Logs(Mutex<Buffers>);

impl Logs {
    pub(crate) fn of(&self, mod_id: &str) -> Vec<LogLine> {
        let buffers = self.0.lock();
        let lines = buffers.lines.get(mod_id);
        lines.map_or_else(Vec::new, |lines| lines.iter().cloned().collect())
    }

    pub(crate) fn clear(&self, mod_id: &str) {
        self.0.lock().lines.remove(mod_id);
    }

    pub(crate) fn append(&self, mod_id: &str, level: char, message: &str) {
        let mut buffers = self.0.lock();
        buffers.sequence += 1;
        let line = LogLine {
            sequence: buffers.sequence,
            at: now_ms(),
            level,
            message: message.chars().take(MAX_CHARS).collect(),
        };
        let lines = buffers.lines.entry(mod_id.to_owned()).or_default();
        if lines.len() >= MAX_LINES {
            lines.pop_front();
        }
        lines.push_back(line);
    }
}

const FAULT_WINDOW: Duration = Duration::from_secs(10 * 60);
const FAULT_LIMIT: usize = 3;

/// 短时间内反复超时或占满内存的模组会被停用，偶尔一次只重启会话
#[derive(Default)]
pub(crate) struct Faults(Mutex<HashMap<String, VecDeque<Instant>>>);

impl Faults {
    /// 返回 true 表示应该停用
    pub(crate) fn record(&self, mod_id: &str) -> bool {
        let mut all = self.0.lock();
        let history = all.entry(mod_id.to_owned()).or_default();
        history.retain(|at| at.elapsed() <= FAULT_WINDOW);
        history.push_back(Instant::now());
        history.len() >= FAULT_LIMIT
    }

    pub(crate) fn reset(&self, mod_id: &str) {
        self.0.lock().remove(mod_id);
    }
}
