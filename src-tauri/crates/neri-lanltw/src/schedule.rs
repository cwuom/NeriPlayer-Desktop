#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    pub delay_ms: i64,
    pub position_seconds: f64,
}

pub struct LanSchedule;

impl LanSchedule {
    pub const START_BUFFER_MS: i32 = 600;

    pub fn execution_delay(rtt: f64, compensation: f64, extra: f64) -> f64 {
        let network = (rtt * 1.5 + 200.0).clamp(400.0, 3000.0);
        // Kotlin 的 maxOf 会传播无效时钟值
        if network.is_nan() || compensation.is_nan() {
            return f64::NAN;
        }
        network.max(compensation + 200.0) + extra
    }

    pub fn position(anchor: f64, at: f64, now: f64) -> f64 {
        at_least_zero(anchor + (now - at) / 1000.0)
    }

    pub fn play(now: f64, offset: f64, nudge: i32, lead: f64, target: f64, position: f64) -> Plan {
        let server_now = now + offset;
        let raw = at_least_zero(target - server_now);
        let wait = at_least_zero(at_least_zero(target - server_now - f64::from(nudge)) - lead);
        if wait >= 50.0 {
            return Plan {
                delay_ms: wait as i64,
                position_seconds: position,
            };
        }
        if raw >= 50.0 {
            return Plan {
                delay_ms: 0,
                position_seconds: position,
            };
        }
        let retry = 50.0 - raw + 200.0;
        let retry = if retry > 2000.0 { 2000.0 } else { retry };
        Plan {
            delay_ms: retry as i64,
            position_seconds: at_least_zero(position + (server_now - target + retry) / 1000.0),
        }
    }

    pub fn pause_delay(now: f64, offset: f64, nudge: i32, lead: f64, target: f64) -> i64 {
        at_least_zero(at_least_zero(target - now - offset - f64::from(nudge)) - lead) as i64
    }
}

fn at_least_zero(value: f64) -> f64 {
    if value < 0.0 {
        0.0
    } else {
        value
    }
}
