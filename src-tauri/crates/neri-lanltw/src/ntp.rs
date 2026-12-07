use std::collections::VecDeque;

use crate::model::LanMessage;

const WINDOW_SIZE: usize = 16;
const GAP_TOLERANCE_MS: f64 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estimate {
    pub offset: f64,
    pub rtt: f64,
    pub synced: bool,
}

#[derive(Clone, Copy)]
struct Probe {
    group: i32,
    sent: f64,
    arrived: f64,
    rtt: f64,
    offset: f64,
}

impl Probe {
    fn measure(message: &LanMessage, received_at: f64) -> Option<Self> {
        let group = message.probe_group_id?;
        let (t0, t1, t2) = (message.t0?, message.t1?, message.t2?);
        if t2 < t1 {
            return None;
        }
        let rtt = (received_at - t0) - (t2 - t1);
        let offset = ((t1 - t0) + (t2 - received_at)) / 2.0;
        (rtt.is_finite() && offset.is_finite()).then_some(Self {
            group,
            sent: t0,
            arrived: t1,
            rtt,
            offset,
        })
    }
}

#[derive(Default)]
pub struct LanNtpEstimator {
    samples: VecDeque<Probe>,
    pending: Option<Probe>,
    closed: bool,
}

impl LanNtpEstimator {
    pub fn reset(&mut self) {
        self.pending = None;
        self.samples.clear();
    }

    pub fn close(&mut self) {
        self.closed = true;
        self.reset();
    }

    pub fn response(&mut self, message: &LanMessage, received_at: f64) -> Option<Estimate> {
        if self.closed {
            return None;
        }
        let probe = Probe::measure(message, received_at)?;
        match message.probe_group_index {
            Some(0) => {
                self.pending = Some(probe);
                None
            }
            Some(1) => self.finish_pair(probe),
            _ => None,
        }
    }

    fn finish_pair(&mut self, second: Probe) -> Option<Estimate> {
        let first = self.pending.filter(|first| first.group == second.group)?;
        self.pending = None;
        let gap = ((second.arrived - first.arrived) - (second.sent - first.sent)).abs();
        if !matches!(
            gap.partial_cmp(&GAP_TOLERANCE_MS),
            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
        ) {
            return None;
        }
        let best = if first.rtt <= second.rtt {
            first
        } else {
            second
        };
        if best.rtt < 0.0 {
            return None;
        }
        if self.samples.len() == WINDOW_SIZE {
            self.samples.pop_front();
        }
        self.samples.push_back(best);
        Some(Estimate {
            offset: self
                .samples
                .iter()
                .min_by(|a, b| a.rtt.total_cmp(&b.rtt))?
                .offset,
            rtt: self.mean_rtt(),
            synced: self.samples.len() == WINDOW_SIZE,
        })
    }

    fn mean_rtt(&self) -> f64 {
        let sum = self.samples.iter().fold(0.0, |sum, probe| sum + probe.rtt);
        if sum.is_finite() {
            return sum / self.samples.len() as f64;
        }
        // 样本和溢出时，增量均值仍在样本范围内
        self.samples
            .iter()
            .enumerate()
            .fold(0.0, |mean, (index, probe)| {
                mean + (probe.rtt - mean) / (index + 1) as f64
            })
    }
}
