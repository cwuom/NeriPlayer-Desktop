use std::time::Duration;

use futures_util::{Stream, StreamExt};
use tokio::time::Instant;

use super::{network, Limits};
use crate::error::{UpdateError, UpdateResult};
use crate::route::Leg;

/// 后面还有别的线路时，盯着这条线路是不是几乎不动
pub(super) struct Pace {
    window: Option<(Duration, u64)>,
    ends: Instant,
    received: u64,
}

impl Pace {
    pub fn new(limits: &Limits, leg: &Leg) -> Self {
        Self {
            window: (!leg.last).then_some((limits.pace_window, limits.pace_bytes)),
            ends: Instant::now() + limits.pace_window,
            received: 0,
        }
    }

    /// 等下一块数据；一个时间窗里收到的太少就放弃这条线路。`skip` 是接下来要跳过的字节数，
    /// `missing` 是还缺的；要跳过的不算进展，收到的按两者的比例折算
    pub async fn next<T: AsRef<[u8]>>(
        &mut self,
        stream: &mut (impl Stream<Item = reqwest::Result<T>> + Unpin),
        skip: u64,
        missing: u64,
    ) -> UpdateResult<Option<T>> {
        loop {
            let Some((window, minimum)) = self.window else {
                return stream.next().await.transpose().map_err(network);
            };
            tokio::select! {
                chunk = stream.next() => {
                    let chunk = chunk.transpose().map_err(network)?;
                    self.received += chunk.as_ref().map_or(0, |chunk| chunk.as_ref().len() as u64);
                    return Ok(chunk);
                }
                () = tokio::time::sleep_until(self.ends) => {}
            }
            let ahead = u128::from(skip) + u128::from(missing);
            let useful = u128::from(self.received) * u128::from(missing);
            if useful < u128::from(minimum) * ahead {
                let seconds = window.as_secs_f64() * ahead as f64 / self.received as f64;
                return Err(UpdateError::TooSlow {
                    reason: format!("{} of {ahead} bytes in {window:?}", self.received),
                    // 一点都没收到时除出来是无穷大
                    needs: Some(Duration::try_from_secs_f64(seconds).unwrap_or(Duration::MAX)),
                });
            }
            self.received = 0;
            self.ends = Instant::now() + window;
        }
    }
}
