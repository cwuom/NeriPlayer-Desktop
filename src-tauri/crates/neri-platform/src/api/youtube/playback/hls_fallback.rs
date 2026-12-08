//! HLS 兜底候选：本次解析已被拒的令牌挂在清单或候选上就不交出

use crate::api::transport::FallbackHttp;
use crate::api::youtube::client::YtAudioStream;

pub(super) fn carries_rejected_token(url: &str, rejected_tokens: &[String]) -> bool {
    !rejected_tokens.is_empty()
        && crate::api::youtube::hls::manifest_token(url)
            .is_some_and(|token| rejected_tokens.contains(&token))
}

/// 清单里的音频候选并进 HLS 兜底，去重并去掉挂着本次已被拒令牌的
pub(super) fn merge_hls_candidates(
    hls_fallback: &mut Vec<YtAudioStream>,
    candidates: Vec<YtAudioStream>,
    rejected_tokens: &[String],
) {
    for candidate in candidates {
        if !carries_rejected_token(&candidate.url, rejected_tokens)
            && !hls_fallback
                .iter()
                .any(|stream| stream.url == candidate.url)
        {
            hls_fallback.push(candidate);
        }
    }
}

/// 清单本身挂着已被拒的令牌就不去拉：拉回来的候选同样会被拒
pub(super) async fn collect_hls_candidates(
    http: &FallbackHttp,
    manifest: &str,
    duration_ms: u64,
    rejected_tokens: &[String],
    hls_fallback: &mut Vec<YtAudioStream>,
) {
    if carries_rejected_token(manifest, rejected_tokens) {
        return;
    }
    if let Ok(candidates) =
        crate::api::youtube::hls::fetch_audio_playlists(http, manifest, duration_ms).await
    {
        merge_hls_candidates(hls_fallback, candidates, rejected_tokens);
    }
}
