//! 一轮和整次解析的结论：失败后值不值得换首页配置再问一轮，最后报什么错

use crate::api::youtube::client::YtAudioStream;
use neri_common::error::AppError;

use super::{health, PoTokenUnavailable};

// 对齐 Android PLAYER_REQUEST_MAX_ATTEMPTS
const PLAYER_REQUEST_MAX_ATTEMPTS: usize = 2;

/// 整次解析失败：两轮的全部错误，以及是不是只差 GVS PO token
#[derive(Debug, Default)]
pub(super) struct ResolveFailure {
    pub(super) errors: Vec<String>,
    pub(super) po_token_unavailable: Option<PoTokenUnavailable>,
}

impl ResolveFailure {
    /// 只差令牌时单独报出来（对齐 Android YouTubePoTokenUnavailableException），
    /// 前端据此给出专门的提示，否则用户只看到泛泛的取流失败，会误以为是网络或歌曲的问题
    pub(super) fn into_error(self) -> AppError {
        let details = self.errors.join(" | ");
        match self.po_token_unavailable {
            Some(reason) => {
                log::warn!(
                    target: "youtube-playback",
                    "resolve failed for missing gvs po token reason={}: {details}",
                    reason.code(),
                );
                AppError::Api(format!(
                    "YouTube GVS PO token unavailable: {}",
                    reason.code()
                ))
            }
            // 前端认这句话不再重试，文案与 playbackFailure.ts 的 YOUTUBE_VIDEO_UNAVAILABLE 一致
            None if every_client_reported_error(&self.errors) => {
                AppError::Api(format!("YouTube video unavailable: {details}"))
            }
            None => AppError::Api(format!("YouTube playback failed: {details}")),
        }
    }
}

/// 所有客户端都答 ERROR：视频已删或不存在，换首页配置、重新解析都不会有不同结果。
/// 只要有一个答了别的（要登录、区域不给放）或请求没发成，就不能下这个结论
fn every_client_reported_error(errors: &[String]) -> bool {
    !errors.is_empty() && errors.iter().all(|error| error.ends_with(":ERROR"))
}

/// 跑一轮解析，不行再视结论换一份首页配置跑第二轮；失败时带回两轮的全部错误
pub(super) async fn retry_with_fresh_bootstrap<F, Fut>(
    mut round: F,
) -> Result<Vec<YtAudioStream>, ResolveFailure>
where
    F: FnMut(bool) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<YtAudioStream>, RoundOutcome>>,
{
    let mut failure = ResolveFailure::default();
    for attempt in 0..PLAYER_REQUEST_MAX_ATTEMPTS {
        let outcome = match round(attempt > 0).await {
            Ok(streams) => return Ok(streams),
            Err(outcome) => outcome,
        };
        failure.errors.extend(outcome.errors.iter().cloned());
        // 后一轮没再问到要令牌的客户端时，不能抹掉前一轮缺令牌的结论
        failure.po_token_unavailable = outcome
            .po_token_unavailable
            .or(failure.po_token_unavailable);
        if attempt + 1 == PLAYER_REQUEST_MAX_ATTEMPTS || !outcome.should_refresh_bootstrap() {
            break;
        }
        log::info!(
            target: "youtube-playback",
            "no client answered OK, refresh bootstrap before player retry: {}",
            outcome.errors.join(" | "),
        );
    }
    Err(failure)
}

/// 一轮解析没拿到可播的流时，判断要不要换一份首页配置再问一轮
#[derive(Default)]
pub(super) struct RoundOutcome {
    pub(super) errors: Vec<String>,
    /// 有客户端回了 OK：bootstrap 与账号上下文能用，问题出在签名、令牌或选流
    pub(super) saw_ok: bool,
    /// 发出过 player 请求却没拿到 OK（非 OK 状态或请求失败）
    pub(super) saw_player_failure: bool,
    /// 最后一次失败是 408、429 以外的 4xx：请求本身不被接受
    pub(super) last_failure_non_retryable: bool,
    /// 要令牌的客户端回了 OK、其余来源都没拿到流，最后等令牌也没等到
    pub(super) po_token_unavailable: Option<PoTokenUnavailable>,
}

impl RoundOutcome {
    /// 对齐 Android shouldRefreshBootstrapBeforePlayerRetry：见过 OK 时重拉首页换不来不同结果，
    /// 4xx 换新 bootstrap 也改变不了；只在 player 都没给出 OK 时怀疑 visitor 或配置被风控。
    /// 一次 player 请求都没发出（首页本身拿不到）时立刻重拉也没用
    pub(super) fn should_refresh_bootstrap(&self) -> bool {
        !self.saw_ok
            && self.saw_player_failure
            && !self.last_failure_non_retryable
            && !every_client_reported_error(&self.errors)
    }

    pub(super) fn record_status(&mut self, status: &str) {
        if status == "OK" {
            self.saw_ok = true;
        } else {
            self.saw_player_failure = true;
            self.last_failure_non_retryable = false;
        }
    }

    pub(super) fn record_request_failure(&mut self, status: Option<reqwest::StatusCode>) {
        self.saw_player_failure = true;
        self.last_failure_non_retryable = status.is_some_and(health::is_non_retryable_client_error);
    }
}
