//! 房间使用的单调时钟（毫秒，进程内起点）。校时、计划时刻和存活判断都用它，不受系统改时间影响

use std::sync::OnceLock;
use std::time::Instant;

static EPOCH: OnceLock<Instant> = OnceLock::new();

pub fn now_ms() -> f64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_secs_f64() * 1_000.0
}
