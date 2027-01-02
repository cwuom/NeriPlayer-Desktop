#[test]
fn playback_ratios_reject_non_finite_values() {
    for name in ["speed", "pitch"] {
        for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(super::require_finite_ratio(value, name).is_err());
        }
        assert!(super::require_finite_ratio(1.05, name).is_ok());
    }
}

use super::{
    balance_centi, claim_candidate, claim_generation, is_generation_current, media_route,
    playback_referer, playback_trace_field, queue::publish_metadata, store_complete_audio,
    stream_length_matches, CachedAudioPlaybackRequest, PlaybackUiTraceRequest, RemoteAudioCache,
};
use std::sync::atomic::AtomicU64;

#[test]
fn balance_is_rounded_to_hundredths_and_rejects_non_finite_values() {
    assert_eq!(balance_centi(0.0).unwrap(), 0);
    assert_eq!(balance_centi(0.354).unwrap(), 35);
    assert_eq!(balance_centi(-0.35).unwrap(), -35);
    assert_eq!(balance_centi(2.5).unwrap(), 100);
    assert_eq!(balance_centi(-7.0).unwrap(), -100);
    assert!(balance_centi(f32::NAN).is_err());
    assert!(balance_centi(f32::INFINITY).is_err());
}

#[test]
fn bilibili_edge_hosts_get_the_bilibili_referer() {
    for url in [
        "https://b-demo.edge.mountaintoys.cn/upgcxcode/demo.m4s",
        "https://upos-sz-mirrorcos.bilivideo.com/upgcxcode/a.m4s",
        "https://xy1x2x3x4xy.mcdn.bilivideo.cn:4483/upgcxcode/a.m4s",
    ] {
        assert_eq!(playback_referer(url), "https://www.bilibili.com", "{url}");
    }
    // 只看主机名：路径里出现 mountaintoys 的其他站点不算
    assert_eq!(
        playback_referer("https://m701.music.126.net/x.mountaintoys.cn.flac"),
        "https://music.163.com"
    );
    assert_eq!(
        playback_referer("https://rr1.googlevideo.com/videoplayback"),
        "https://music.youtube.com"
    );
}

#[test]
fn media_urls_follow_the_route_of_the_platform_that_resolved_them() {
    // 标签必须与各平台客户端 FallbackHttp 的 target 一致，否则取流读不到 API 记下的路由
    for (url, route) in [
        ("https://m701.music.126.net/a/b.flac", Some("netease")),
        ("https://m10.music.126.net/a.mp3", Some("netease")),
        (
            "https://rr1---sn-x.googlevideo.com/videoplayback",
            Some("youtube-playback"),
        ),
        (
            "https://upos-sz-mirrorcos.bilivideo.com/upgcxcode/a.m4s",
            Some("bilibili"),
        ),
        (
            "https://b-demo.edge.mountaintoys.cn/upgcxcode/a.m4s",
            Some("bilibili"),
        ),
        ("https://ws.stream.qqmusic.qq.com/C400a.m4a", Some("qq")),
        (
            "https://xy1x2x3x4xy.mcdn.bilivideo.cn:4483/upgcxcode/a.m4s",
            Some("bilibili"),
        ),
        ("https://Music.YouTube.com./watch", Some("youtube-playback")),
        ("https://example.com/music.126.net.mp3", None),
        ("http://192.168.1.2:8080/audio", None),
        ("not a url", None),
    ] {
        assert_eq!(media_route(url), route, "{url}");
    }
}

#[test]
fn platform_names_outside_the_host_do_not_pick_a_media_route() {
    // 局域网音频若被认成平台直链，会跟着该平台记下的兜底路由走代理，代理到不了局域网就播不了
    for url in [
        "http://192.168.1.10/track.mp3?source=y.qq.com",
        "http://192.168.1.10/track.mp3?from=bilibili.com",
        "http://nas.local/www.youtube.com/a.m4a",
        "http://nas.local/rr1.googlevideo.com.flac",
        "http://nas.local/a.mp3#qqmusic.qq.com",
        "https://notbilivideo.com/a.m4s",
        "https://fakeyoutube.com/watch",
    ] {
        assert_eq!(media_route(url), None, "{url}");
    }
}

#[test]
fn playback_generation_never_moves_backwards() {
    let generation = AtomicU64::new(10);

    assert!(!claim_generation(&generation, 9));
    assert!(is_generation_current(&generation, 10));
    assert!(claim_generation(&generation, 10));
    assert!(claim_generation(&generation, 11));
    assert!(is_generation_current(&generation, 11));
    assert!(!is_generation_current(&generation, 10));
}

#[test]
fn a_new_track_is_published_only_with_its_playback_request() {
    use crate::state::{MediaMetadataMirror, PublishedTracks};
    let track = |id: &str| MediaMetadataMirror {
        id: id.into(),
        ..MediaMetadataMirror::default()
    };
    let generation = AtomicU64::new(10);
    let mirror = parking_lot::Mutex::new(PublishedTracks::default());
    assert!(publish_metadata(&generation, &mirror, track("a"), Some(10)));
    let shown = || mirror.lock().latest().map(|track| track.id.clone());
    let audible = |loaded| mirror.lock().audible(loaded).map(|track| track.id.clone());

    // 元数据比播放请求先到，也要让装着的旧会话立刻算作过期
    assert!(publish_metadata(&generation, &mirror, track("b"), Some(11)));
    assert!(!is_generation_current(&generation, 10));
    assert_eq!(shown().as_deref(), Some("b"));
    assert_eq!(audible(10).as_deref(), Some("a"));

    assert!(!publish_metadata(
        &generation,
        &mirror,
        track("late"),
        Some(10)
    ));
    assert_eq!(shown().as_deref(), Some("b"));

    // 只改显示文字的推送不属于任何播放请求
    assert!(publish_metadata(&generation, &mirror, track("c"), None));
    assert!(is_generation_current(&generation, 11));
    assert_eq!(audible(11).as_deref(), Some("c"));
}

/// 首块 206，之后一律 403：直链起播成功，读到首块之后被拒
fn spawn_rejected_after_first_block_server(first_block: usize) -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/videoplayback", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = Vec::new();
            let mut chunk = [0u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => request.extend_from_slice(&chunk[..count]),
                }
            }
            let first = String::from_utf8_lossy(&request)
                .to_ascii_lowercase()
                .contains(&format!("range: bytes=0-{}", first_block - 1));
            let response = if first {
                let mut response = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-{}/{}\r\nContent-Length: {first_block}\r\nConnection: close\r\n\r\n",
                    first_block - 1,
                    first_block * 4,
                )
                .into_bytes();
                response.resize(response.len() + first_block, 0);
                response
            } else {
                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
            };
            let _ = stream.write_all(&response);
        }
    });
    url
}

/// 同一次播放请求里直链候选被 403 后换上 HLS 或播放缓存：起播登记要清掉前一条的拒绝，
/// 否则断流恢复会把 HLS 清单当成被拒直链交回解析端；已被取代的请求不能改登记
#[test]
fn a_candidate_started_after_a_rejected_one_is_not_reported_as_rejected() {
    use neri_playback::remote::{forbidden_in_generation, RemoteAudioSource};
    use std::io::Read;
    use std::sync::Arc;
    const FIRST_BLOCK: usize = 128 * 1024;
    let url = spawn_rejected_after_first_block_server(FIRST_BLOCK);
    let generation = (1u64 << 41) + 1;
    let playback_generation = Arc::new(AtomicU64::new(0));
    assert!(claim_candidate(&playback_generation, generation, &url));
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut source = runtime
        .block_on(RemoteAudioSource::open(
            reqwest::Client::builder().no_proxy().build().unwrap(),
            url.clone(),
            String::new(),
            None,
            0,
            Arc::clone(&playback_generation),
            generation,
        ))
        .expect("first block is served");
    assert!(source.read_exact(&mut vec![0u8; FIRST_BLOCK + 1]).is_err());
    assert!(forbidden_in_generation(generation));

    let manifest = "https://manifest.googlevideo.com/api/manifest/hls_playlist/id/a";
    assert!(!claim_candidate(
        &playback_generation,
        generation - 1,
        manifest
    ));
    assert!(forbidden_in_generation(generation));
    assert!(claim_candidate(&playback_generation, generation, manifest));
    assert!(!forbidden_in_generation(generation));
}

#[test]
fn sequential_stream_length_guard_rejects_truncated_content() {
    assert!(stream_length_matches(Some(128), 128));
    assert!(!stream_length_matches(Some(128), 127));
    assert!(stream_length_matches(None, 127));
}

/// 整曲已经下完：缓存目录写不了就从临时文件播；长度对不上的内容仍要拒绝
#[test]
fn complete_audio_falls_back_to_a_temporary_file_when_the_cache_is_unwritable() {
    let data =
        include_bytes!("../../../crates/neri-playback/src/fixtures/ffmpeg/pcm-s16-stereo-0.5s.wav");
    let root = tempfile::tempdir().unwrap();
    let blocked = root.path().join("not-a-directory");
    std::fs::write(&blocked, b"file").unwrap();
    let cache =
        |root, length| RemoteAudioCache::new(root, "complete-audio", 0, Some(length), 0).unwrap();

    let path = store_complete_audio(&cache(blocked, data.len() as u64), data).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), data);
    std::fs::remove_file(path).unwrap();

    assert!(store_complete_audio(&cache(root.path().join("audio"), 1), data).is_err());
}

#[test]
fn cached_audio_request_accepts_frontend_camel_case_fields() {
    let request: CachedAudioPlaybackRequest = serde_json::from_value(serde_json::json!({
        "cacheKey": "bili-BV1-high",
        "durationHintMs": 272_000,
        "startPositionMs": 22_720,
        "useCrossfade": false,
        "fadeOutMs": 0,
        "fadeInMs": 0,
        "cacheLimitBytes": 1024_u64 * 1024 * 1024,
        "requestGeneration": 42,
    }))
    .expect("cached playback request");

    assert_eq!(request.cache_key, "bili-BV1-high");
    assert_eq!(request.start_position_ms, Some(22_720));
    assert_eq!(request.request_generation, 42);
}

#[test]
fn playback_ui_trace_accepts_camel_case_and_sanitizes_lines() {
    let request: PlaybackUiTraceRequest = serde_json::from_value(serde_json::json!({
        "stage": "store_play_enter",
        "trackId": "netease:42",
        "source": "netease",
        "detail": "first\nsecond",
        "requestGeneration": 9,
    }))
    .expect("playback UI trace request");

    assert_eq!(request.track_id.as_deref(), Some("netease:42"));
    assert_eq!(request.request_generation, Some(9));
    assert_eq!(
        playback_trace_field(request.detail.as_deref()),
        "first second"
    );
    assert_eq!(
        playback_trace_field(Some("failed https://media.example/audio?id=secret")),
        "failed [url]",
    );
}
