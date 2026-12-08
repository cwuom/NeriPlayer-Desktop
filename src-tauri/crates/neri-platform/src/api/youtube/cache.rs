use std::collections::VecDeque;

use super::client::YtAudioStream;

const CACHE_TTL_MS: u64 = 8 * 60 * 1000;
const EXPIRY_SAFETY_MARGIN_MS: u64 = 90 * 1000;
const CACHE_MAX_ENTRIES: usize = 64;
const MAX_REJECTED_TOKENS: usize = 64;

struct Entry {
    key: String,
    inserted_at_ms: u64,
    streams: Vec<YtAudioStream>,
}

#[derive(Default)]
pub(super) struct AudioStreamCache {
    entries: VecDeque<Entry>,
    /// 已作废的令牌：解析在等探测时别处作废了它，探测无结论回来也不能再把它放回缓存
    rejected_tokens: VecDeque<String>,
}

fn stream_expires_at_ms(url: &str, cached_at_ms: u64) -> u64 {
    let default_expiry = cached_at_ms.saturating_add(CACHE_TTL_MS);
    let stream_expiry = url::Url::parse(url)
        .ok()
        .and_then(|url| {
            let query_expiry = url
                .query_pairs()
                .filter(|(key, _)| key == "expire")
                .filter_map(|(_, value)| value.parse::<u64>().ok())
                .filter(|expiry| *expiry > 0)
                .min();
            let segments = url.path_segments()?.collect::<Vec<_>>();
            let path_expiry = segments
                .windows(2)
                .filter(|pair| pair[0] == "expire")
                .filter_map(|pair| pair[1].parse::<u64>().ok())
                .filter(|expiry| *expiry > 0)
                .min();
            query_expiry.into_iter().chain(path_expiry).min()
        })
        .filter(|expiry| *expiry > 0)
        .map(|expiry| {
            expiry
                .saturating_mul(1000)
                .saturating_sub(EXPIRY_SAFETY_MARGIN_MS)
                .max(cached_at_ms)
        });
    default_expiry.min(stream_expiry.unwrap_or(default_expiry))
}

impl AudioStreamCache {
    pub(super) fn get(&mut self, key: &str, now_ms: u64) -> Option<Vec<YtAudioStream>> {
        let index = self.entries.iter().position(|entry| entry.key == key)?;
        let entry = &mut self.entries[index];
        entry.streams.retain(|stream| {
            now_ms >= entry.inserted_at_ms
                && now_ms < stream_expires_at_ms(&stream.url, entry.inserted_at_ms)
        });
        if entry.streams.is_empty() {
            self.entries.remove(index);
            None
        } else {
            Some(entry.streams.clone())
        }
    }

    /// 返回实际收下的候选：挂着已作废令牌的不缓存，也不该交出去
    pub(super) fn put(
        &mut self,
        key: String,
        mut streams: Vec<YtAudioStream>,
        now_ms: u64,
    ) -> Vec<YtAudioStream> {
        self.entries.retain(|entry| entry.key != key);
        streams.retain(|stream| {
            super::hls::manifest_token(&stream.url)
                .is_none_or(|token| !self.rejected_tokens.contains(&token))
        });
        if streams.is_empty() {
            return streams;
        }
        self.entries.push_back(Entry {
            key,
            inserted_at_ms: now_ms,
            streams: streams.clone(),
        });
        while self.entries.len() > CACHE_MAX_ENTRIES {
            self.entries.pop_front();
        }
        streams
    }

    pub(super) fn remove(&mut self, key: &str) {
        self.entries.retain(|entry| entry.key != key);
    }

    /// 这首歌在各种音质、来源与 HLS 策略下的缓存都带着同一批被拒的直链或令牌
    pub(super) fn remove_video(&mut self, video_id: &str) {
        let prefix = format!("{video_id}|");
        self.entries.retain(|entry| !entry.key.starts_with(&prefix));
    }

    /// 会话令牌挂在多首歌的直链和清单上：被拒后别的歌命中缓存还会再撞一次 403，不带它的候选照常保留
    pub(super) fn remove_token(&mut self, token: &str) {
        if !self.rejected_tokens.iter().any(|known| known == token) {
            self.rejected_tokens.push_back(token.to_owned());
            while self.rejected_tokens.len() > MAX_REJECTED_TOKENS {
                self.rejected_tokens.pop_front();
            }
        }
        for entry in &mut self.entries {
            entry
                .streams
                .retain(|stream| super::hls::manifest_token(&stream.url).as_deref() != Some(token));
        }
        self.entries.retain(|entry| !entry.streams.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(url: &str) -> YtAudioStream {
        YtAudioStream {
            url: url.into(),
            bitrate: 128000,
            mime_type: "audio/mp4".into(),
            content_length: 100,
            stream_type: super::super::client::YtStreamType::Direct,
        }
    }

    #[test]
    fn expires_ninety_seconds_before_url_expiry() {
        let mut cache = AudioStreamCache::default();
        cache.put(
            "video".into(),
            vec![stream("https://rr.googlevideo.com/v?expire=200")],
            100000,
        );
        assert!(cache.get("video", 109999).is_some());
        assert!(cache.get("video", 110000).is_none());
    }

    #[test]
    fn no_expiry_uses_eight_minutes_and_rejects_clock_rollback() {
        let mut cache = AudioStreamCache::default();
        cache.put(
            "video".into(),
            vec![stream("https://rr.googlevideo.com/v")],
            1000,
        );
        assert!(cache.get("video", 480999).is_some());
        assert!(cache.get("video", 481000).is_none());
        cache.put(
            "video".into(),
            vec![stream("https://rr.googlevideo.com/v")],
            1000,
        );
        assert!(cache.get("video", 999).is_none());
    }

    #[test]
    fn hls_path_expiry_uses_earliest_valid_path_or_query_deadline() {
        for url in [
            "https://manifest.googlevideo.com/api/manifest/hls/expire/200/itag/234",
            "https://manifest.googlevideo.com/api/manifest/hls/expire/200/itag/234?expire=400",
            "https://manifest.googlevideo.com/api/manifest/hls/expire/400/itag/234?expire=200",
            "https://manifest.googlevideo.com/api/manifest/hls/expire/bad/expire/200?expire=0&expire=400",
        ] {
            let mut cache = AudioStreamCache::default();
            let mut candidate = stream(url);
            candidate.stream_type = super::super::client::YtStreamType::Hls;
            cache.put("video|hls=true".into(), vec![candidate], 100000);
            assert!(cache.get("video|hls=true", 109999).is_some(), "{url}");
            assert!(cache.get("video|hls=true", 110000).is_none(), "{url}");
        }
    }

    #[test]
    fn expired_candidate_does_not_hide_remaining_valid_candidates() {
        let mut cache = AudioStreamCache::default();
        cache.put(
            "video".into(),
            vec![
                stream("https://rr.googlevideo.com/v?expire=200"),
                stream("https://rr.googlevideo.com/v?expire=400"),
            ],
            100000,
        );
        assert_eq!(cache.get("video", 110000).unwrap().len(), 1);
    }

    #[test]
    fn fifo_capacity_is_bounded_and_replacement_is_newest() {
        let mut cache = AudioStreamCache::default();
        for index in 0..CACHE_MAX_ENTRIES {
            cache.put(
                index.to_string(),
                vec![stream("https://rr.googlevideo.com/v")],
                1000,
            );
        }
        cache.put(
            "0".into(),
            vec![stream("https://rr.googlevideo.com/new")],
            1000,
        );
        cache.put(
            "extra".into(),
            vec![stream("https://rr.googlevideo.com/v")],
            1000,
        );
        assert!(cache.get("1", 1000).is_none());
        assert_eq!(
            cache.get("0", 1000).unwrap()[0].url,
            "https://rr.googlevideo.com/new"
        );
        cache.remove("0");
        assert!(cache.get("0", 1000).is_none());
        assert_eq!(cache.entries.len(), CACHE_MAX_ENTRIES - 1);
    }

    #[test]
    fn removing_a_video_drops_every_variant_but_keeps_prefix_lookalikes() {
        let mut cache = AudioStreamCache::default();
        for key in [
            "video|fp|en|US|hls=false|source=automatic",
            "video|fp|en|US|hls=true|source=web_remix",
            "video2|fp|en|US|hls=false|source=automatic",
        ] {
            cache.put(
                key.into(),
                vec![stream("https://rr.googlevideo.com/v")],
                1000,
            );
        }
        cache.remove_video("video");
        assert!(cache
            .get("video|fp|en|US|hls=false|source=automatic", 1000)
            .is_none());
        assert!(cache
            .get("video|fp|en|US|hls=true|source=web_remix", 1000)
            .is_none());
        assert!(cache
            .get("video2|fp|en|US|hls=false|source=automatic", 1000)
            .is_some());
    }

    #[test]
    fn removing_a_token_drops_its_streams_from_every_video_but_keeps_other_candidates() {
        let mut cache = AudioStreamCache::default();
        let hls_with_bad = "https://manifest.googlevideo.com/api/manifest/hls_playlist/id/x/pot/bad/file/index.m3u8";
        cache.put(
            "video-a|fp".into(),
            vec![stream("https://rr.googlevideo.com/v?id=a&pot=bad")],
            1000,
        );
        cache.put(
            "video-b|fp".into(),
            vec![
                stream("https://rr.googlevideo.com/v?id=b&pot=bad"),
                stream("https://rr.googlevideo.com/v?id=b&pot=good"),
                stream("https://rr.googlevideo.com/v?id=b"),
                stream(hls_with_bad),
            ],
            1000,
        );
        cache.put(
            "video-c|fp".into(),
            vec![stream("https://rr.googlevideo.com/v?id=c&pot=good")],
            1000,
        );
        cache.remove_token("bad");
        assert!(cache.get("video-a|fp", 1000).is_none());
        let kept = cache
            .get("video-b|fp", 1000)
            .unwrap()
            .into_iter()
            .map(|stream| stream.url)
            .collect::<Vec<_>>();
        assert_eq!(
            kept,
            [
                "https://rr.googlevideo.com/v?id=b&pot=good",
                "https://rr.googlevideo.com/v?id=b"
            ]
        );
        assert!(cache.get("video-c|fp", 1000).is_some());
    }

    #[test]
    fn a_token_invalidated_while_a_resolve_waits_is_not_cached_again() {
        let mut cache = AudioStreamCache::default();
        // 解析拿着 bad 等尾字节探测时，另一个下载报告了它的 403
        cache.remove_token("bad");
        let admitted = cache.put(
            "video|fp".into(),
            vec![
                stream("https://rr.googlevideo.com/v?itag=140&pot=bad"),
                stream("https://rr.googlevideo.com/v?itag=251&pot=good"),
            ],
            1000,
        );
        assert_eq!(admitted.len(), 1);
        assert!(admitted[0].url.ends_with("pot=good"));
        assert_eq!(cache.get("video|fp", 1000).unwrap().len(), 1);
        // 只剩被作废的候选时什么都不缓存，也不交出
        assert!(cache
            .put(
                "other|fp".into(),
                vec![stream("https://rr.googlevideo.com/v?pot=bad")],
                1000
            )
            .is_empty());
        assert!(cache.get("other|fp", 1000).is_none());
        // 没有并发作废时照常收下
        assert_eq!(
            cache
                .put(
                    "fresh|fp".into(),
                    vec![stream("https://rr.googlevideo.com/v?pot=fresh")],
                    1000
                )
                .len(),
            1
        );
    }
}
