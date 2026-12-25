use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

use crate::runtime::CallError;

const HOUR_SECS: f64 = 3600.0;

struct Left {
    amount: f64,
    counted_at: Instant,
}

/// 每小时能做多少次，每个模组各算各的。用掉的随时间慢慢补回来，补满以后不再增加
pub(crate) struct Quota {
    per_hour: f64,
    what: &'static str,
    left: Mutex<HashMap<String, Left>>,
}

impl Quota {
    pub(crate) fn new(per_hour: u32, what: &'static str) -> Self {
        Self {
            per_hour: f64::from(per_hour),
            what,
            left: Mutex::default(),
        }
    }

    /// 不够时什么都不扣，告诉脚本过多久再来
    pub(crate) fn take(&self, mod_id: &str, count: u32) -> Result<(), CallError> {
        let (now, count) = (Instant::now(), f64::from(count));
        let mut all = self.left.lock();
        let left = all.entry(mod_id.to_owned()).or_insert(Left {
            amount: self.per_hour,
            counted_at: now,
        });
        let grown = now.duration_since(left.counted_at).as_secs_f64() * self.per_hour / HOUR_SECS;
        left.amount = (left.amount + grown).min(self.per_hour);
        left.counted_at = now;
        if left.amount < count {
            let minutes = ((count - left.amount) / self.per_hour * 60.0)
                .ceil()
                .max(1.0);
            return Err(CallError::new(format!(
                "too many {} within an hour, try again in {minutes} min",
                self.what
            )));
        }
        left.amount -= count;
        Ok(())
    }
}

/// 一小段时间里最多几次，超过的直接不做
pub(crate) struct Burst {
    window: Duration,
    limit: usize,
    spent: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl Burst {
    pub(crate) fn new(window: Duration, limit: usize) -> Self {
        Self {
            window,
            limit,
            spent: Mutex::default(),
        }
    }

    pub(crate) fn spend(&self, mod_id: &str) -> bool {
        let mut all = self.spent.lock();
        let spent = all.entry(mod_id.to_owned()).or_default();
        spent.retain(|at| at.elapsed() < self.window);
        let allowed = spent.len() < self.limit;
        if allowed {
            spent.push_back(Instant::now());
        }
        allowed
    }
}
