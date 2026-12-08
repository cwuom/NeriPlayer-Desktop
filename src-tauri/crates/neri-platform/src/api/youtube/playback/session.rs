//! 解析开始时绑定的会话：解析不随换账号取消，迟到的探测、铸造和 player 结论只记给发起它的会话

use std::sync::Mutex;

use crate::auth::state::YouTubeAuth;

use super::rejections::SessionRecords;
use super::{
    now_ms, PoTokenAcquisition, PoTokenUnavailable, SharedYouTubeHost, CLIENT_HEALTH,
    STREAM_REJECTIONS,
};

/// 解析开始时同步好的会话。解析不随换账号取消，迟到的探测、铸造和 player 结论只记给它
pub(super) struct PlaybackSession {
    pub(super) fingerprint: String,
    rejection_generation: Option<u64>,
}

impl PlaybackSession {
    pub(super) fn records(&self) -> SessionRecords<'static> {
        SessionRecords {
            rejections: &STREAM_REJECTIONS,
            generation: self.rejection_generation,
        }
    }
}

/// 拒绝记录和客户端健康表都只代表当前会话
pub(super) fn sync_playback_session(auth: Option<&YouTubeAuth>) -> PlaybackSession {
    let fingerprint = crate::api::youtube::bootstrap::auth_fingerprint(auth);
    let rejection_generation = STREAM_REJECTIONS.lock().ok().map(|mut rejections| {
        rejections.sync_session(&fingerprint);
        rejections.generation()
    });
    if let Ok(mut health) = CLIENT_HEALTH.lock() {
        health.sync_session(&fingerprint);
    }
    PlaybackSession {
        fingerprint,
        rejection_generation,
    }
}

/// 被 googlevideo 拒绝的令牌：宿主缓存里作废，各首歌缓存里挂着它的流一并丢掉，免得命中缓存又撞一次 403
pub(super) fn forget_rejected_token(
    cache: &Mutex<crate::api::youtube::cache::AudioStreamCache>,
    host: Option<&SharedYouTubeHost>,
    token: &str,
) {
    if let Some(host) = host {
        host.invalidate_po_token(token);
    }
    if let Ok(mut cache) = cache.lock() {
        cache.remove_token(token);
    }
}

/// 其余来源都失败后等令牌铸完。肯等还是落空才说明会话铸不出来，快路径没等到说明不了什么；
/// 结论只记给开始解析时的会话，等待期间换了账号就丢弃
pub(super) async fn finish_pending_token(
    acquisition: &mut PoTokenAcquisition,
    records: SessionRecords<'_>,
) -> Result<String, PoTokenUnavailable> {
    let token = acquisition.finish().await;
    if acquisition.unavailable {
        if let Ok(mut rejections) = records.rejections.lock() {
            rejections.record_gvs_token_unavailable(now_ms(), records.generation);
        }
        log::warn!(target: "youtube-playback", "gvs po token unavailable, prefer tokenless clients for a while");
    }
    token.ok_or(if acquisition.unavailable {
        PoTokenUnavailable::Empty
    } else {
        PoTokenUnavailable::Timeout
    })
}
