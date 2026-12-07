//! 交出 googlevideo 直链之前的尾字节探测

use std::sync::Mutex;
use std::time::Duration;

use reqwest::Client;
use url::Url;

use super::redirect::is_googlevideo_direct_media;
use super::rejections::StreamRejections;
use super::{
    now_ms, stream_user_agent_for_url, SharedYouTubeHost, TokenPendingStreams, YtAudioStream,
};

// 尾字节探测与 neri-playback 拉流用同一个 Referer 和 UA，否则探测结论与真实拉流对不上
const STREAM_REFERER: &str = "https://music.youtube.com";
// 探测只为判断 token 是否被认，超时按无结论放行，不能把起播拖得比真实拉流更久
const STREAM_TAIL_PROBE_TIMEOUT: Duration = Duration::from_secs(8);
// googlevideo 出口 IP 与签发时对不上会先 302 到别的节点，真实拉流跟着走，探测也得看最终节点的结论
const STREAM_TAIL_PROBE_MAX_REDIRECTS: usize = 3;
// 对齐 Android allowUnverifiedDirectFallback：令牌铸不出来时这两个客户端不带 pot 的直链还可能放得完整，
// WEB_REMIX 不带 pot 实测只放行开头约 1MB，不在其列
const TOKENLESS_DIRECT_FALLBACK_CLIENTS: [&str; 2] = ["TVHTML5", "WEB_CREATOR"];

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
    tokio::time::timeout(STREAM_TAIL_PROBE_TIMEOUT, probe)
        .await
        .ok()
        .flatten()
}

/// 直链交出前校验一次：被拒就作废它带的令牌并记下拒绝，免得播放到一分钟左右开始卡、下载第一个分片就 403。
/// 只认明确的 403；超时或断网说明不了链接不好
pub(super) async fn verify_stream_tail(
    client: &Client,
    rejections: &Mutex<StreamRejections>,
    host: Option<&SharedYouTubeHost>,
    video_id: &str,
    client_name: &str,
    stream: &YtAudioStream,
) -> TailProbe {
    verify_tail(
        client,
        rejections,
        host,
        video_id,
        client_name,
        stream,
        followable_redirect,
    )
    .await
}

pub(super) async fn verify_tail(
    client: &Client,
    rejections: &Mutex<StreamRejections>,
    host: Option<&SharedYouTubeHost>,
    video_id: &str,
    client_name: &str,
    stream: &YtAudioStream,
    may_follow: fn(&Url) -> bool,
) -> TailProbe {
    // 探测期间可能换了账号，旧会话的结论不能写进新会话的记录
    let generation = rejections
        .lock()
        .ok()
        .map(|rejections| rejections.generation());
    let started = std::time::Instant::now();
    let token = crate::api::youtube::hls::manifest_token(&stream.url);
    match probe_stream_tail(client, stream, may_follow).await {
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
            if let (Some(host), Some(token)) = (host, token.as_deref()) {
                host.invalidate_po_token(token);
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
    client: &Client,
    rejections: &Mutex<StreamRejections>,
    host: Option<&SharedYouTubeHost>,
    video_id: &str,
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
        let verdict = verify_stream_tail(
            client,
            rejections,
            host,
            video_id,
            pending.client_name,
            stream,
        )
        .await;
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

#[cfg(test)]
mod tests {
    use super::followable_redirect;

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
