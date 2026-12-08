//! 交出 googlevideo 直链之前的尾字节探测

use std::time::Duration;

use reqwest::Client;
use url::Url;

use tokio::time::Instant;

use super::hls_fallback::carries_rejected_token;
use super::redirect::is_googlevideo_direct_media;
use super::rejections::SessionRecords;
use super::{
    forget_rejected_token, now_ms, stream_user_agent_for_url, SharedYouTubeHost,
    TokenPendingStreams, YtAudioStream, AUDIO_STREAM_CACHE,
};

// 尾字节探测与 neri-playback 拉流用同一个 Referer 和 UA，否则探测结论与真实拉流对不上
const STREAM_REFERER: &str = "https://music.youtube.com";
// 探测只为判断 token 是否被认，超时按无结论放行，不能把起播拖得比真实拉流更久
const STREAM_TAIL_PROBE_TIMEOUT: Duration = Duration::from_secs(8);
// 调用方给整次解析限了时（下载每次解析 18 秒）：探测要给交回结果留出余量，剩得太少就不探，按无结论放行
const DEADLINE_RESERVE: Duration = Duration::from_millis(500);
const MIN_PROBE_BUDGET: Duration = Duration::from_secs(1);
// googlevideo 出口 IP 与签发时对不上会先 302 到别的节点，真实拉流跟着走，探测也得看最终节点的结论
const STREAM_TAIL_PROBE_MAX_REDIRECTS: usize = 3;
// 对齐 Android allowUnverifiedDirectFallback：令牌铸不出来时这两个客户端不带 pot 的直链还可能放得完整，
// WEB_REMIX 不带 pot 实测只放行开头约 1MB，不在其列
const TOKENLESS_DIRECT_FALLBACK_CLIENTS: [&str; 2] = ["TVHTML5", "WEB_CREATOR"];

/// 一次解析里各次探测共用的环境
#[derive(Clone, Copy)]
pub(super) struct ProbeScope<'a> {
    pub(super) client: &'a Client,
    pub(super) records: SessionRecords<'a>,
    pub(super) host: Option<&'a SharedYouTubeHost>,
    pub(super) video_id: &'a str,
    /// 调用方给整次解析定的截止时间
    pub(super) deadline: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TailProbe {
    Accepted,
    Rejected,
    Inconclusive,
}

/// 跳转目标仍是 googlevideo 媒体直链时才跟：探测带着 pot，不能交给别的主机或降级到明文
fn followable_redirect(url: &Url) -> bool {
    url.scheme() == "https" && is_googlevideo_direct_media(url)
}

/// googlevideo 对不认的 pot 仍放行开头约 1MB，0-0 乃至 1MB 处的探测照样 206，只有探最后一个字节才看得出来。
/// 长度未知或只有一个字节时没法探。取流客户端不自动跟随跳转，这里按 Android（OkHttp 默认跟随）只认最终状态码
async fn probe_stream_tail(
    client: &Client,
    stream: &YtAudioStream,
    may_follow: fn(&Url) -> bool,
    budget: Duration,
) -> Option<reqwest::StatusCode> {
    let offset = stream
        .content_length
        .checked_sub(1)
        .filter(|offset| *offset > 0)?;
    let mut url = Url::parse(&stream.url).ok()?;
    let probe = async {
        for _ in 0..=STREAM_TAIL_PROBE_MAX_REDIRECTS {
            let response = client
                .get(url.clone())
                .header(
                    reqwest::header::USER_AGENT,
                    stream_user_agent_for_url(&stream.url),
                )
                .header(reqwest::header::REFERER, STREAM_REFERER)
                .header(reqwest::header::RANGE, format!("bytes={offset}-{offset}"))
                .send()
                .await
                .ok()?;
            let status = response.status();
            let next = status
                .is_redirection()
                .then(|| response.headers().get(reqwest::header::LOCATION))
                .flatten()
                .and_then(|location| location.to_str().ok())
                .and_then(|location| url.join(location).ok())
                .filter(may_follow);
            match next {
                Some(next) => url = next,
                None => return Some(status),
            }
        }
        None
    };
    tokio::time::timeout(budget, probe).await.ok().flatten()
}

/// 这次探测能用多久；None 表示剩下的时间不够探
fn probe_budget(deadline: Option<Instant>, now: Instant) -> Option<Duration> {
    let Some(deadline) = deadline else {
        return Some(STREAM_TAIL_PROBE_TIMEOUT);
    };
    let remaining = deadline
        .saturating_duration_since(now)
        .checked_sub(DEADLINE_RESERVE)?;
    (remaining >= MIN_PROBE_BUDGET).then(|| remaining.min(STREAM_TAIL_PROBE_TIMEOUT))
}

/// 直链交出前校验一次：被拒就作废它带的令牌并记下拒绝，免得播放到一分钟左右开始卡、下载第一个分片就 403。
/// 只认明确的 403；超时或断网说明不了链接不好
pub(super) async fn verify_stream_tail(
    scope: ProbeScope<'_>,
    client_name: &str,
    stream: &YtAudioStream,
) -> TailProbe {
    verify_tail(scope, client_name, stream, followable_redirect).await
}

/// 候选流出自解析开始时的会话，`records` 带着那时的代次：期间换了账号，旧会话的结论不能写进新会话
pub(super) async fn verify_tail(
    scope: ProbeScope<'_>,
    client_name: &str,
    stream: &YtAudioStream,
    may_follow: fn(&Url) -> bool,
) -> TailProbe {
    let ProbeScope {
        client,
        records: SessionRecords {
            rejections,
            generation,
        },
        host,
        video_id,
        deadline,
    } = scope;
    let Some(budget) = probe_budget(deadline, Instant::now()) else {
        return TailProbe::Inconclusive;
    };
    let started = std::time::Instant::now();
    let token = crate::api::youtube::hls::manifest_token(&stream.url);
    match probe_stream_tail(client, stream, may_follow, budget).await {
        Some(reqwest::StatusCode::PARTIAL_CONTENT) => {
            // 不带 pot 的流被放行说明不了令牌好不好，不能清掉连续被拒的计数
            if token.is_some() {
                if let Ok(mut rejections) = rejections.lock() {
                    rejections.record_gvs_accepted(now_ms(), generation);
                }
            }
            TailProbe::Accepted
        }
        Some(reqwest::StatusCode::FORBIDDEN) => {
            if let Some(token) = token.as_deref() {
                forget_rejected_token(&AUDIO_STREAM_CACHE, host, token);
            }
            let now = now_ms();
            let cooling_down = rejections
                .lock()
                .map(|mut rejections| {
                    rejections.record(
                        video_id,
                        client_name,
                        token.is_some(),
                        &stream.url,
                        now,
                        generation,
                    );
                    rejections.is_gvs_cooling_down(now)
                })
                .unwrap_or(false);
            log::warn!(
                target: "youtube-playback",
                "stream rejected by tail probe client={client_name} had_po_token={} elapsed_ms={} gvs_cooling_down={cooling_down}",
                token.is_some(),
                started.elapsed().as_millis(),
            );
            TailProbe::Rejected
        }
        _ => TailProbe::Inconclusive,
    }
}

/// 令牌指望不上时的最后一条路（对齐 Android allowUnverifiedDirectFallback）：TV、WEB_CREATOR 不带 pot 的直链，
/// 只在尾字节探测明确放行时交出。Android 把 TV 的直接交出去，但不带 pot 的流同样可能只放行开头约 1MB，
/// 超时或断网说明不了它放得完整，这里不交
pub(super) async fn verified_tokenless_streams(
    scope: ProbeScope<'_>,
    pending: &[TokenPendingStreams],
) -> Option<Vec<YtAudioStream>> {
    for pending in pending
        .iter()
        .filter(|pending| TOKENLESS_DIRECT_FALLBACK_CLIENTS.contains(&pending.client_name))
    {
        // 同一客户端的候选受同一套限制，探排在最前的一条就够
        let Some(stream) = pending.streams.first() else {
            continue;
        };
        let verdict = verify_stream_tail(scope, pending.client_name, stream).await;
        log::info!(
            target: "youtube-playback",
            "tokenless direct fallback client={} verdict={verdict:?}",
            pending.client_name,
        );
        if verdict == TailProbe::Accepted {
            return Some(pending.streams.clone());
        }
    }
    None
}

/// 同一令牌的候选结论相同，每组令牌只探排在最前的一条。被拒只去掉挂着这个令牌的候选，再探下一组；
/// URL 自带的令牌之前已被拒的不探也不交出。被拒的令牌追加进 `rejected_tokens`
pub(super) async fn drop_rejected_token_groups(
    scope: ProbeScope<'_>,
    client_name: &str,
    streams: &mut Vec<YtAudioStream>,
    rejected_tokens: &mut Vec<String>,
) {
    streams.retain(|stream| !carries_rejected_token(&stream.url, rejected_tokens));
    while let Some(stream) = streams.first() {
        if verify_stream_tail(scope, client_name, stream).await != TailProbe::Rejected {
            return;
        }
        match crate::api::youtube::hls::manifest_token(&stream.url) {
            Some(token) => {
                rejected_tokens.push(token);
                streams.retain(|stream| !carries_rejected_token(&stream.url, rejected_tokens));
            }
            None => {
                streams.remove(0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{followable_redirect, probe_budget, Duration, Instant, STREAM_TAIL_PROBE_TIMEOUT};

    #[test]
    fn probe_budget_leaves_room_for_the_caller_deadline() {
        let now = Instant::now();
        assert_eq!(probe_budget(None, now), Some(STREAM_TAIL_PROBE_TIMEOUT));
        assert_eq!(
            probe_budget(Some(now + Duration::from_secs(60)), now),
            Some(STREAM_TAIL_PROBE_TIMEOUT)
        );
        // 下载解析第 12 秒才拿到直链：只剩 6 秒，探测要在截止前收尾
        assert_eq!(
            probe_budget(Some(now + Duration::from_secs(6)), now),
            Some(Duration::from_millis(5500))
        );
        assert_eq!(
            probe_budget(Some(now + Duration::from_millis(1400)), now),
            None
        );
        assert_eq!(probe_budget(Some(now), now), None);
        assert_eq!(probe_budget(Some(now), now + Duration::from_secs(1)), None);
    }

    #[test]
    fn only_https_googlevideo_media_redirects_are_followed() {
        let follows = |raw: &str| followable_redirect(&raw.parse().unwrap());
        assert!(follows(
            "https://rr5---sn-x.googlevideo.com/videoplayback?itag=140&pot=token"
        ));
        assert!(!follows(
            "http://rr5---sn-x.googlevideo.com/videoplayback?itag=140&pot=token"
        ));
        assert!(!follows("https://evil.example/videoplayback?pot=token"));
        assert!(!follows(
            "https://manifest.googlevideo.com/api/manifest/hls_playlist/id/x"
        ));
    }
}
