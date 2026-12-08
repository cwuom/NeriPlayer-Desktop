//! 解析开始时绑定的会话：解析不随换账号取消，迟到的探测、铸造和 player 结论只记给发起它的会话

use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Mutex;

use crate::api::youtube::client::YtAudioStream;
use crate::auth::state::YouTubeAuth;

use super::rejections::SessionRecords;
use super::{
    now_ms, PoTokenAcquisition, PoTokenUnavailable, SharedYouTubeHost, CLIENT_HEALTH,
    ISSUED_STREAMS, STREAM_REJECTIONS,
};

const MAX_ISSUED_STREAMS: usize = 1024;

/// 解析开始时同步好的会话。解析不随换账号取消，迟到的探测、铸造和 player 结论只记给它
pub(super) struct PlaybackSession {
    pub(super) fingerprint: String,
    rejection_generation: Option<u64>,
    pub(super) health_generation: Option<u64>,
}

impl PlaybackSession {
    pub(super) fn records(&self) -> SessionRecords<'static> {
        SessionRecords {
            rejections: &STREAM_REJECTIONS,
            generation: self.rejection_generation,
        }
    }

    pub(super) fn remember_issued(&self, streams: &[YtAudioStream]) {
        if let Ok(mut issued) = ISSUED_STREAMS.lock() {
            issued.remember(streams, &self.fingerprint);
        }
    }

    pub(super) fn issued(&self, url: &str) -> bool {
        ISSUED_STREAMS
            .lock()
            .is_ok_and(|issued| issued.issued_by(url, &self.fingerprint))
    }
}

/// 交出过的链接出自哪个会话。403 可能在换账号之后才报上来（下载回调读的是那时的账号），
/// 只有确认出自当前会话的才能改当前会话的拒绝计数和客户端顺序
#[derive(Default)]
pub(super) struct IssuedStreams {
    entries: VecDeque<(u64, String)>,
}

fn url_key(url: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    hasher.finish()
}

impl IssuedStreams {
    pub(super) fn remember(&mut self, streams: &[YtAudioStream], session: &str) {
        for stream in streams {
            let key = url_key(&stream.url);
            self.entries.retain(|(known, _)| *known != key);
            self.entries.push_back((key, session.to_owned()));
        }
        while self.entries.len() > MAX_ISSUED_STREAMS {
            self.entries.pop_front();
        }
    }

    /// 出处不明（早已挤出记录、重启前交出的）同样不算：认不出是谁的，就只作废令牌
    pub(super) fn issued_by(&self, url: &str, session: &str) -> bool {
        let key = url_key(url);
        self.entries
            .iter()
            .rev()
            .find(|(known, _)| *known == key)
            .is_some_and(|(_, owner)| owner == session)
    }
}

/// 拒绝记录和客户端健康表都只代表当前会话
pub(super) fn sync_playback_session(auth: Option<&YouTubeAuth>) -> PlaybackSession {
    let fingerprint = crate::api::youtube::bootstrap::auth_fingerprint(auth);
    let rejection_generation = STREAM_REJECTIONS.lock().ok().map(|mut rejections| {
        rejections.sync_session(&fingerprint);
        rejections.generation()
    });
    let health_generation = CLIENT_HEALTH.lock().ok().map(|mut health| {
        health.sync_session(&fingerprint);
        health.generation()
    });
    PlaybackSession {
        fingerprint,
        rejection_generation,
        health_generation,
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

#[cfg(test)]
mod tests {
    use super::IssuedStreams;
    use crate::api::youtube::client::{YtAudioStream, YtStreamType};

    fn stream(url: &str) -> YtAudioStream {
        YtAudioStream {
            url: url.into(),
            stream_type: YtStreamType::Direct,
            bitrate: 128_000,
            mime_type: "audio/mp4".into(),
            content_length: 1000,
        }
    }

    #[test]
    fn issued_streams_remember_which_session_handed_them_out() {
        let mut issued = IssuedStreams::default();
        let from_a = "https://rr1.googlevideo.com/videoplayback?id=a&pot=token-a";
        let from_b = "https://rr1.googlevideo.com/videoplayback?id=b&pot=token-b";
        issued.remember(&[stream(from_a)], "account-a");
        issued.remember(&[stream(from_b)], "account-b");
        assert!(issued.issued_by(from_a, "account-a"));
        assert!(!issued.issued_by(from_a, "account-b"));
        assert!(issued.issued_by(from_b, "account-b"));
        assert!(!issued.issued_by(
            "https://rr1.googlevideo.com/videoplayback?id=unknown",
            "account-b"
        ));
        // 同一条链接后来又从缓存交给了别的会话：以最近一次为准
        issued.remember(&[stream(from_a)], "account-b");
        assert!(issued.issued_by(from_a, "account-b"));
        for index in 0..super::MAX_ISSUED_STREAMS {
            issued.remember(
                &[stream(&format!(
                    "https://rr1.googlevideo.com/videoplayback?id={index}"
                ))],
                "account-b",
            );
        }
        assert!(!issued.issued_by(from_b, "account-b"));
    }
}
