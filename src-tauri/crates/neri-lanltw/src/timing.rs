use std::collections::HashMap;

#[derive(Debug, Default)]
pub struct LanPeerTiming {
    rtt: f64,
    compensation: f64,
}

impl LanPeerTiming {
    pub fn rtt(&self) -> f64 {
        self.rtt
    }

    pub fn compensation(&self) -> f64 {
        self.compensation
    }

    pub fn report_rtt(&mut self, value: Option<f64>) {
        if let Some(value) = value.filter(|value| (0.0..=10_000.0).contains(value)) {
            self.rtt = if self.rtt == 0.0 {
                value
            } else {
                self.rtt * 0.8 + value * 0.2
            };
        }
    }

    pub fn report_compensation(&mut self, value: Option<f64>) {
        if let Some(value) = value.filter(|value| value.is_finite()) {
            self.compensation = value.clamp(0.0, 5000.0);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LanPeerStatus {
    Healthy,
    Probe,
    Expired,
}

pub struct LanPeerLiveness {
    silence_ms: f64,
    probe_at: Option<f64>,
    checked_at: f64,
}

impl LanPeerLiveness {
    pub fn new(silence_ms: f64) -> Self {
        Self {
            silence_ms,
            probe_at: None,
            checked_at: f64::NEG_INFINITY,
        }
    }

    pub fn check(&mut self, now: f64, last_received_at: f64) -> LanPeerStatus {
        const RESPONSE_WINDOW_MS: f64 = 5000.0;
        let missed_checks = now - self.checked_at > RESPONSE_WINDOW_MS;
        self.checked_at = now;
        if now - last_received_at <= self.silence_ms {
            self.probe_at = None;
            return LanPeerStatus::Healthy;
        }
        match self.probe_at {
            Some(sent) if !missed_checks => {
                if now - sent >= RESPONSE_WINDOW_MS {
                    LanPeerStatus::Expired
                } else {
                    LanPeerStatus::Healthy
                }
            }
            _ => {
                // 本机恢复调度后，给对端一次完整的响应机会
                self.probe_at = Some(now);
                LanPeerStatus::Probe
            }
        }
    }
}

#[derive(Debug)]
struct Progress {
    bytes: i64,
    at: f64,
}

#[derive(Debug)]
pub struct LanAudioTransferBudget {
    started_at: f64,
    progress: HashMap<String, Progress>,
}

impl LanAudioTransferBudget {
    pub fn new(started_at: f64, peers: impl IntoIterator<Item = String>) -> Self {
        let progress = peers
            .into_iter()
            .map(|peer| {
                (
                    peer,
                    Progress {
                        bytes: 0,
                        at: started_at,
                    },
                )
            })
            .collect();
        Self {
            started_at,
            progress,
        }
    }

    pub fn report(&mut self, peer: &str, bytes: i64, total: i64, now: f64) -> bool {
        if now >= self.deadline() {
            return false;
        }
        let Some(previous) = self.progress.get_mut(peer) else {
            return false;
        };
        if bytes < 0 || total < 0 || (total != 0 && bytes > total) || bytes <= previous.bytes {
            return false;
        }
        *previous = Progress { bytes, at: now };
        true
    }

    pub fn ready(&mut self, peer: &str) {
        self.progress.remove(peer);
    }

    pub fn deadline(&self) -> f64 {
        const IDLE_TIMEOUT_MS: f64 = 30_000.0;
        const TOTAL_TIMEOUT_MS: f64 = 300_000.0;
        let total_deadline = self.started_at + TOTAL_TIMEOUT_MS;
        self.progress
            .values()
            .fold(total_deadline, |deadline, progress| {
                if deadline.is_nan() || progress.at.is_nan() {
                    f64::NAN
                } else {
                    deadline.min(progress.at + IDLE_TIMEOUT_MS)
                }
            })
    }
}

pub struct LanAudioDuration;

impl LanAudioDuration {
    pub fn matches(expected_ms: i64, actual_ms: i64) -> bool {
        actual_ms > 0
            && (expected_ms <= 0
                || (actual_ms as f64 - expected_ms as f64).abs()
                    <= 1000.0_f64.max(expected_ms as f64 * 0.01))
    }
}
