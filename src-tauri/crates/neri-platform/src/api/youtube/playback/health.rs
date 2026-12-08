//! player 客户端的健康记录与限流退避，对齐 Android PlayerClientHealthTracker 和 YouTubePlaybackHttpPolicy
//!
//! 某个客户端版本在部分账号或出口上恒回 400，换 bootstrap 也没用，每次解析都白付一次往返：
//! 连续被拒到阈值后先停半小时，成功一次就恢复。
//! 脏 IP 下的 429/503 先退避再问下一个客户端，密集重试只会把限流等级推得更高。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use reqwest::header::{HeaderMap, RETRY_AFTER};
use reqwest::StatusCode;

use super::PlayerClientProfile;

const FAILURE_THRESHOLD: u32 = 3;
const SUPPRESSION_WINDOW_MS: u64 = 30 * 60 * 1000;
const RATE_LIMIT_BACKOFF_BASE: Duration = Duration::from_millis(500);
const RATE_LIMIT_BACKOFF_MAX: Duration = Duration::from_secs(5);
const RATE_LIMIT_BACKOFF_MAX_SHIFT: u32 = 3;

#[derive(Default)]
pub(super) struct ClientHealth {
    session: Option<String>,
    failures: HashMap<String, u32>,
    suppressed_until_ms: HashMap<String, u64>,
}

impl ClientHealth {
    /// 换了账号就不再沿用：400 往往跟着账号走
    pub(super) fn sync_session(&mut self, session: &str) {
        if self.session.as_deref() == Some(session) {
            return;
        }
        self.failures.clear();
        self.suppressed_until_ms.clear();
        self.session = Some(session.to_owned());
    }

    pub(super) fn is_suppressed(&mut self, client: &str, now_ms: u64) -> bool {
        let Some(&until) = self.suppressed_until_ms.get(client) else {
            return false;
        };
        if now_ms < until {
            return true;
        }
        self.suppressed_until_ms.remove(client);
        self.failures.remove(client);
        false
    }

    pub(super) fn record_rejection(&mut self, client: &str, now_ms: u64) {
        let hits = self.failures.entry(client.to_owned()).or_default();
        *hits += 1;
        if *hits >= FAILURE_THRESHOLD {
            self.suppressed_until_ms.insert(
                client.to_owned(),
                now_ms.saturating_add(SUPPRESSION_WINDOW_MS),
            );
        }
    }

    pub(super) fn record_success(&mut self, client: &str) {
        self.failures.remove(client);
        self.suppressed_until_ms.remove(client);
    }

    /// 一次 player 请求的结论：正常回包算这个客户端还能用，408、429 以外的 4xx 才算它被拒。
    /// 请求发出后换了账号，迟到的结论属于旧会话，不能压制或放行新会话的客户端
    pub(super) fn record_player_outcome(
        &mut self,
        session: &str,
        client: &str,
        accepted: bool,
        status: StatusCode,
        now_ms: u64,
    ) {
        if self.session.as_deref() != Some(session) {
            return;
        }
        if accepted {
            self.record_success(client);
        } else if is_non_retryable_client_error(status) {
            self.record_rejection(client, now_ms);
        }
    }
}

/// 去掉被压制的客户端；全部被压制时原样保留，否则解析直接无路可走
fn select_usable<T>(
    profiles: Vec<T>,
    client_name: impl Fn(&T) -> &str,
    mut is_suppressed: impl FnMut(&str) -> bool,
) -> Vec<T> {
    let suppressed = profiles
        .iter()
        .map(|profile| is_suppressed(client_name(profile)))
        .collect::<Vec<_>>();
    if suppressed.iter().all(|value| *value) {
        return profiles;
    }
    profiles
        .into_iter()
        .zip(suppressed)
        .filter_map(|(profile, suppressed)| (!suppressed).then_some(profile))
        .collect()
}

/// 去掉连续拒绝 player 请求的客户端（对齐 Android selectUsablePlayerClients）；用户指定的播放源照问不误
pub(super) fn usable_profiles(
    profiles: Vec<&'static PlayerClientProfile>,
    preferred: Option<&str>,
    records: &Mutex<ClientHealth>,
    now: u64,
) -> Vec<&'static PlayerClientProfile> {
    let Ok(mut records) = records.lock() else {
        return profiles;
    };
    let usable = select_usable(
        profiles.clone(),
        |profile| profile.client_name,
        |client| Some(client) != preferred && records.is_suppressed(client, now),
    );
    if usable.len() < profiles.len() {
        let mut skipped = profiles
            .iter()
            .filter(|profile| !usable.iter().any(|kept| std::ptr::eq(*kept, **profile)))
            .map(|profile| profile.client_name)
            .collect::<Vec<_>>();
        skipped.sort_unstable();
        skipped.dedup();
        log::info!(
            target: "youtube-playback",
            "skip clients that keep rejecting player requests: {}",
            skipped.join(","),
        );
    }
    usable
}

/// 408、429 以外的 4xx：请求本身不被这个客户端接受
pub(super) fn is_non_retryable_client_error(status: StatusCode) -> bool {
    status.is_client_error()
        && status != StatusCode::REQUEST_TIMEOUT
        && status != StatusCode::TOO_MANY_REQUESTS
}

/// 只认整数秒；HTTP-date 形式交给指数退避
pub(super) fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    headers
        .get(RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
        .map(Duration::from_secs)
}

/// 429/503 的退避时长：优先 Retry-After，否则按本次解析累计的命中次数指数退避，统一封顶
pub(super) fn rate_limit_backoff(
    status: StatusCode,
    retry_after: Option<Duration>,
    prior_hits: u32,
) -> Option<Duration> {
    if status != StatusCode::TOO_MANY_REQUESTS && status != StatusCode::SERVICE_UNAVAILABLE {
        return None;
    }
    Some(
        retry_after
            .unwrap_or(
                RATE_LIMIT_BACKOFF_BASE * (1_u32 << prior_hits.min(RATE_LIMIT_BACKOFF_MAX_SHIFT)),
            )
            .min(RATE_LIMIT_BACKOFF_MAX),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_700_000_000_000;
    const MINUTE: u64 = 60_000;

    #[test]
    fn three_consecutive_rejections_suppress_the_client_until_it_succeeds_or_expires() {
        let mut health = ClientHealth::default();
        for _ in 0..2 {
            health.record_rejection("WEB_CREATOR", NOW);
        }
        assert!(!health.is_suppressed("WEB_CREATOR", NOW));
        health.record_rejection("WEB_CREATOR", NOW);
        assert!(health.is_suppressed("WEB_CREATOR", NOW + 29 * MINUTE));
        assert!(!health.is_suppressed("TVHTML5", NOW));
        // 窗口到期后计数清零，再被拒一次不会立刻又压制半小时
        assert!(!health.is_suppressed("WEB_CREATOR", NOW + 30 * MINUTE));
        health.record_rejection("WEB_CREATOR", NOW + 31 * MINUTE);
        assert!(!health.is_suppressed("WEB_CREATOR", NOW + 31 * MINUTE));

        for _ in 0..3 {
            health.record_rejection("TVHTML5", NOW);
        }
        health.record_success("TVHTML5");
        assert!(!health.is_suppressed("TVHTML5", NOW));
        // 成功一次计数也从头算
        health.record_rejection("TVHTML5", NOW);
        health.record_rejection("TVHTML5", NOW);
        assert!(!health.is_suppressed("TVHTML5", NOW));
    }

    #[test]
    fn switching_accounts_forgets_suppressed_clients() {
        let mut health = ClientHealth::default();
        health.sync_session("account-a");
        for _ in 0..3 {
            health.record_rejection("WEB_REMIX", NOW);
        }
        health.sync_session("account-a");
        assert!(health.is_suppressed("WEB_REMIX", NOW));
        health.sync_session("account-b");
        assert!(!health.is_suppressed("WEB_REMIX", NOW));
    }

    #[test]
    fn late_player_outcomes_of_a_previous_account_are_dropped() {
        let mut health = ClientHealth::default();
        health.sync_session("account-b");
        // 账号 A 的请求在换号之后才回 400：不能累计成 B 的压制
        for _ in 0..3 {
            health.record_player_outcome(
                "account-a",
                "WEB_REMIX",
                false,
                StatusCode::BAD_REQUEST,
                NOW,
            );
        }
        assert!(!health.is_suppressed("WEB_REMIX", NOW));
        for _ in 0..3 {
            health.record_player_outcome(
                "account-b",
                "TVHTML5",
                false,
                StatusCode::BAD_REQUEST,
                NOW,
            );
        }
        assert!(health.is_suppressed("TVHTML5", NOW));
        // A 迟到的成功同样不能放行 B 已压制的客户端
        health.record_player_outcome("account-a", "TVHTML5", true, StatusCode::OK, NOW);
        assert!(health.is_suppressed("TVHTML5", NOW));
        health.record_player_outcome("account-b", "TVHTML5", true, StatusCode::OK, NOW);
        assert!(!health.is_suppressed("TVHTML5", NOW));
        // 408、429 不算被拒
        for _ in 0..3 {
            health.record_player_outcome(
                "account-b",
                "VISIONOS",
                false,
                StatusCode::TOO_MANY_REQUESTS,
                NOW,
            );
        }
        assert!(!health.is_suppressed("VISIONOS", NOW));
    }

    #[test]
    fn suppressed_clients_are_skipped_but_never_all_of_them() {
        let profiles = vec!["VISIONOS", "ANDROID_VR", "WEB_REMIX"];
        assert_eq!(
            select_usable(profiles.clone(), |name| name, |name| name == "ANDROID_VR"),
            ["VISIONOS", "WEB_REMIX"]
        );
        assert_eq!(
            select_usable(profiles.clone(), |name| name, |_| true),
            profiles
        );
        assert!(select_usable(Vec::<&str>::new(), |name| name, |_| true).is_empty());
    }

    #[test]
    fn only_client_errors_other_than_timeout_and_rate_limit_count_as_rejections() {
        for status in [400, 401, 403, 404] {
            assert!(is_non_retryable_client_error(
                StatusCode::from_u16(status).unwrap()
            ));
        }
        for status in [200, 408, 429, 500, 503] {
            assert!(!is_non_retryable_client_error(
                StatusCode::from_u16(status).unwrap()
            ));
        }
    }

    /// 用例移植自 Android YouTubePlaybackHttpPolicyTest
    #[test]
    fn rate_limit_backoff_follows_retry_after_or_doubles_up_to_the_cap() {
        let ms = Duration::from_millis;
        let too_many = StatusCode::TOO_MANY_REQUESTS;
        let unavailable = StatusCode::SERVICE_UNAVAILABLE;
        assert_eq!(rate_limit_backoff(StatusCode::FORBIDDEN, None, 0), None);
        assert_eq!(
            rate_limit_backoff(StatusCode::INTERNAL_SERVER_ERROR, None, 0),
            None
        );
        assert_eq!(rate_limit_backoff(too_many, None, 0), Some(ms(500)));
        assert_eq!(rate_limit_backoff(too_many, None, 1), Some(ms(1000)));
        assert_eq!(rate_limit_backoff(unavailable, None, 2), Some(ms(2000)));
        assert_eq!(rate_limit_backoff(unavailable, None, 3), Some(ms(4000)));
        assert_eq!(rate_limit_backoff(too_many, None, 9), Some(ms(4000)));
        assert_eq!(
            rate_limit_backoff(too_many, Some(ms(3000)), 2),
            Some(ms(3000))
        );
        assert_eq!(
            rate_limit_backoff(unavailable, Some(Duration::from_secs(60)), 0),
            Some(ms(5000))
        );
    }

    #[test]
    fn retry_after_accepts_whole_seconds_only() {
        let parse = |value: Option<&str>| {
            let mut headers = HeaderMap::new();
            if let Some(value) = value {
                headers.insert(RETRY_AFTER, value.parse().unwrap());
            }
            retry_after(&headers)
        };
        assert_eq!(parse(Some("2")), Some(Duration::from_secs(2)));
        assert_eq!(parse(Some("0")), Some(Duration::ZERO));
        assert_eq!(parse(None), None);
        assert_eq!(parse(Some("")), None);
        assert_eq!(parse(Some("   ")), None);
        assert_eq!(parse(Some("-5")), None);
        assert_eq!(parse(Some("Wed, 21 Oct 2015 07:28:00 GMT")), None);
    }
}
