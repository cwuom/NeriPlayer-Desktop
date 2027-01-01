//! 慢链路上的拉流行为：单连接限速时的并发、边收边读、缺口优先级与取消后的落盘

use super::prefetch::{
    claim_next_prefetch_block, claim_prefetch_batch, first_gap, release_prefetch_start,
};
use super::tests::forbidden_test_inner;
use super::{
    published_entry_id, CachedRange, CachedSegment, PrefetchWindow, RemoteAccessMode,
    RemoteAudioCache, RemoteAudioInner, RemoteAudioSource, RemoteAudioView, RemoteSeekIndex,
    SeekIndexEntry,
};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

fn pattern(len: usize) -> Arc<Vec<u8>> {
    Arc::new((0..len).map(|index| (index % 251) as u8).collect())
}

fn read_range(stream: &mut TcpStream) -> Option<(u64, u64)> {
    let mut request = Vec::new();
    let mut chunk = [0u8; 2048];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(count) => request.extend_from_slice(&chunk[..count]),
        }
    }
    let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
    let range = text
        .lines()
        .find_map(|line| line.strip_prefix("range: bytes="))?;
    let (start, end) = range.trim().split_once('-')?;
    Some((start.parse().ok()?, end.parse().ok()?))
}

/// 每个请求各用一条连接，响应头发完后由 respond(起点, 正文, 连接) 决定怎么发正文
fn serve_ranges(
    body: Arc<Vec<u8>>,
    respond: impl Fn(u64, &[u8], &mut TcpStream) + Send + Sync + 'static,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/audio.flac", listener.local_addr().unwrap());
    let respond = Arc::new(respond);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let body = Arc::clone(&body);
            let respond = Arc::clone(&respond);
            thread::spawn(move || {
                let Some((start, end)) = read_range(&mut stream) else {
                    return;
                };
                let end = end.min(body.len() as u64 - 1);
                let slice = &body[start as usize..=end as usize];
                let header = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len(),
                    slice.len(),
                );
                if stream.write_all(header.as_bytes()).is_ok() {
                    respond(start, slice, &mut stream);
                }
            });
        }
    });
    url
}

fn test_inner(
    url: String,
    total_len: usize,
    customize: impl FnOnce(&mut RemoteAudioInner),
) -> Arc<RemoteAudioInner> {
    let mut inner = Arc::try_unwrap(forbidden_test_inner(url, total_len as u64))
        .ok()
        .unwrap();
    customize(&mut inner);
    Arc::new(inner)
}

fn source(inner: &Arc<RemoteAudioInner>) -> RemoteAudioSource {
    RemoteAudioSource {
        inner: RemoteAudioView::new(Arc::clone(inner), false),
        pos: 0,
        access_mode: RemoteAccessMode::StandardSeekable,
        read_cancellation: None,
    }
}

/// 回归：CDN 按连接限速、单连接低于码率时要多开连接凑够，而不是只剩一条
#[test]
fn slow_connections_are_combined_to_outpace_the_bitrate() {
    const PER_CONNECTION_BPS: usize = 128 * 1024;
    const BITRATE_BPS: u64 = 320 * 1024;
    let body = pattern(1536 * 1024);
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let (counter, highest) = (Arc::clone(&active), Arc::clone(&peak));
    let url = serve_ranges(Arc::clone(&body), move |_, slice, stream| {
        highest.fetch_max(counter.fetch_add(1, Ordering::AcqRel) + 1, Ordering::AcqRel);
        // 按时间点发，不按间隔睡：忙的机器每次都会睡过头，攒起来单连接就比写的慢得多
        let started = Instant::now();
        for (sent, piece) in slice.chunks(PER_CONNECTION_BPS / 50).enumerate() {
            let due = started + Duration::from_millis(20) * sent as u32;
            thread::sleep(due.saturating_duration_since(Instant::now()));
            if stream.write_all(piece).is_err() {
                break;
            }
        }
        counter.fetch_sub(1, Ordering::AcqRel);
    });
    let inner = test_inner(url, body.len(), |inner| {
        inner.bitrate_bps = BITRATE_BPS;
        inner.throughput_ewma_bps = AtomicU64::new(PER_CONNECTION_BPS as u64);
        inner.prefetch_window = PrefetchWindow {
            low_water_bytes: BITRATE_BPS * 20,
            target_bytes: BITRATE_BPS * 45,
        };
    });
    let started = Instant::now();
    let mut read_back = vec![0u8; body.len()];

    source(&inner).read_exact(&mut read_back).unwrap();

    let elapsed = started.elapsed();
    assert!(read_back == *body);
    assert!(peak.load(Ordering::Acquire) >= 4, "并发 {peak:?}");
    let single_connection = Duration::from_secs((body.len() / PER_CONNECTION_BPS) as u64);
    assert!(
        elapsed < single_connection * 2 / 3,
        "读完用了 {elapsed:?}，单连接要 {single_connection:?}"
    );
}

/// 先发 head 字节，等放行后再发剩下的
fn serve_held_body(body: Arc<Vec<u8>>, head: usize, release: Receiver<()>) -> String {
    let release = Mutex::new(release);
    serve_ranges(body, move |_, slice, stream| {
        let head = head.min(slice.len());
        let _ = stream.write_all(&slice[..head]);
        let _ = stream.flush();
        let _ = release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(10));
        let _ = stream.write_all(&slice[head..]);
    })
}

/// 回归：整块下完才入缓存时，慢连接上一块要十几秒，这期间数据到了也放不出来
#[test]
fn received_bytes_are_readable_before_the_block_completes() {
    let body = pattern(512 * 1024);
    let (release, released) = channel();
    let url = serve_held_body(Arc::clone(&body), 32 * 1024, released);
    let inner = test_inner(url, body.len(), |inner| {
        inner.prefetch_window = PrefetchWindow {
            low_water_bytes: 0,
            target_bytes: 0,
        };
    });
    let mut reader = source(&inner);
    let mut head = vec![0u8; 32 * 1024];

    reader.read_exact(&mut head).unwrap();

    assert!(head[..] == body[..head.len()]);
    assert!(
        !inner.in_flight.lock().unwrap().is_empty(),
        "其余部分应当还在传"
    );
    release.send(()).unwrap();
    let mut next = vec![0u8; 32 * 1024];
    reader.read_exact(&mut next).unwrap();
    assert!(next[..] == body[head.len()..head.len() + next.len()]);
}

/// 预取在途的块同样边收边读，读的人不另发请求
#[test]
fn a_reader_follows_a_prefetch_that_is_still_receiving() {
    let body = pattern(256 * 1024);
    let (release, released) = channel();
    let url = serve_held_body(Arc::clone(&body), 48 * 1024, released);
    let inner = test_inner(url, body.len(), |inner| {
        inner.prefetch_window = PrefetchWindow {
            low_water_bytes: body.len() as u64,
            target_bytes: body.len() as u64,
        };
    });
    super::replenish_prefetch_window(&inner, 0);
    assert_eq!(inner.in_flight.lock().unwrap().len(), 1);
    let mut head = vec![0u8; 48 * 1024];

    source(&inner).read_exact(&mut head).unwrap();

    assert!(head[..] == body[..head.len()]);
    assert_eq!(inner.in_flight.lock().unwrap().len(), 1);
    release.send(()).unwrap();
}

#[test]
fn first_gap_skips_covered_ranges_and_respects_the_limit() {
    let covered = || {
        vec![
            CachedRange { start: 60, end: 80 },
            CachedRange { start: 0, end: 30 },
            CachedRange { start: 20, end: 40 },
        ]
    };
    assert_eq!(first_gap(covered(), 0, 100), Some((40, 60)));
    assert_eq!(first_gap(covered(), 50, 100), Some((50, 60)));
    assert_eq!(first_gap(covered(), 60, 100), Some((80, 100)));
    assert_eq!(first_gap(covered(), 0, 50), Some((40, 50)));
    assert_eq!(first_gap(covered(), 0, 40), None);
    assert_eq!(first_gap(Vec::new(), 5, 10), Some((5, 10)));
}

/// 断流留下的缺口离读头最近，要先补它，而不是接着往窗口末尾下
#[test]
fn the_gap_closest_to_the_reader_is_claimed_first() {
    const BLOCK: u64 = 512 * 1024;
    let inner = test_inner(
        "http://127.0.0.1:9/unused".into(),
        8 * 1024 * 1024,
        |inner| {
            inner.prefetch_window = PrefetchWindow {
                low_water_bytes: BLOCK,
                target_bytes: 4 * BLOCK,
            };
            inner.last_read_pos = Mutex::new(1_000);
            inner.cache = Mutex::new(vec![
                CachedSegment {
                    start: 0,
                    data: vec![0; 100_000],
                },
                CachedSegment {
                    start: 150_000,
                    data: vec![0; 200_000],
                },
            ]);
        },
    );

    let gap = claim_next_prefetch_block(&inner).unwrap();
    assert_eq!((gap.start, gap.end), (100_000, 149_999));
    let tail = claim_next_prefetch_block(&inner).unwrap();
    assert_eq!((tail.start, tail.end), (350_000, 350_000 + BLOCK - 1));
    // 缺口没补上就释放：下一次仍先领它
    release_prefetch_start(&inner, gap.start, &gap.entry);
    assert_eq!(claim_next_prefetch_block(&inner).unwrap().start, 100_000);

    // 最后一块可以越过窗口末尾，之后窗口就满了
    let mut last_end = tail.end;
    while let Some(block) = claim_next_prefetch_block(&inner) {
        assert_eq!(block.start, last_end + 1);
        assert_eq!(block.end - block.start + 1, BLOCK);
        last_end = block.end;
    }
    assert!((1_000 + 4 * BLOCK..1_000 + 5 * BLOCK).contains(&last_end));
}

/// 远端不可用时每次读最多触发一批请求，不会每条 lane 各自无限重试
#[test]
fn failed_prefetch_lanes_stop_until_the_next_read() {
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&requests);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/down.flac", listener.local_addr().unwrap());
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            if read_range(&mut stream).is_some() {
                seen.fetch_add(1, Ordering::AcqRel);
                let _ = stream.write_all(
                    b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        }
    });
    let inner = test_inner(url, 16 * 1024 * 1024, |inner| {
        inner.prefetch_window = PrefetchWindow {
            low_water_bytes: 4 * 1024 * 1024,
            target_bytes: 8 * 1024 * 1024,
        };
    });

    for round in 1..=2 {
        super::replenish_prefetch_window(&inner, 0);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !inner.in_flight.lock().unwrap().is_empty() {
            assert!(Instant::now() < deadline, "失败的 lane 没有退出");
            thread::sleep(Duration::from_millis(5));
        }
        thread::sleep(Duration::from_millis(100));
        let count = requests.load(Ordering::Acquire);
        assert!(
            (round..=round * super::REMOTE_PREFETCH_CONCURRENCY).contains(&count),
            "第 {round} 轮后共 {count} 个请求"
        );
    }
}

/// 一批领齐之后才启动，批里有 lane 失败时不再补新的；全部退出后由下一次读重新发起
#[test]
fn a_failed_lane_blocks_new_ones_until_its_whole_batch_is_gone() {
    let inner = test_inner(
        "http://127.0.0.1:9/unused".into(),
        16 * 1024 * 1024,
        |inner| {
            inner.prefetch_window = PrefetchWindow {
                low_water_bytes: 4 * 1024 * 1024,
                target_bytes: 8 * 1024 * 1024,
            };
        },
    );
    let mut batch = claim_prefetch_batch(&inner);
    assert_eq!(batch.len(), super::REMOTE_PREFETCH_CONCURRENCY);
    let (failed, _) = batch.remove(0);
    failed.halt();
    drop(failed);
    assert!(claim_prefetch_batch(&inner).is_empty());
    drop(batch);
    assert_eq!(
        claim_prefetch_batch(&inner).len(),
        super::REMOTE_PREFETCH_CONCURRENCY
    );
}

/// seek 打断正在下的块时，已收到的前缀也要落盘：内存里有就不会再拉，
/// 磁盘上缺这一段的话，整首歌永远凑不齐、缓存不会生效
#[test]
fn a_prefix_kept_by_an_interrupted_prefetch_reaches_the_disk_cache() {
    const HEAD: usize = 40 * 1024;
    let body = pattern(256 * 1024);
    let (_release, released) = channel();
    let url = serve_held_body(Arc::clone(&body), HEAD, released);
    let root = tempfile::tempdir().unwrap();
    let cache =
        RemoteAudioCache::new(root.path().to_path_buf(), "streaming-prefix", 0, None, 0).unwrap();
    cache.prepare(body.len() as u64).unwrap();
    let inner = test_inner(url, body.len(), |inner| {
        inner.disk_cache = Some(cache);
        inner.prefetch_window = PrefetchWindow {
            low_water_bytes: body.len() as u64,
            target_bytes: body.len() as u64,
        };
    });
    super::replenish_prefetch_window(&inner, 0);
    let mut head = vec![0u8; HEAD];
    source(&inner).read_exact(&mut head).unwrap();
    assert!(inner.disk_ranges.lock().unwrap().is_empty());

    super::invalidate_prefetch_epoch(&inner);

    let deadline = Instant::now() + Duration::from_secs(5);
    while inner.disk_ranges.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "前缀没有落盘");
        thread::sleep(Duration::from_millis(5));
    }
    let ranges: Vec<_> = inner
        .disk_ranges
        .lock()
        .unwrap()
        .iter()
        .map(|range| (range.start, range.end))
        .collect();
    assert_eq!(ranges, vec![(0, HEAD as u64)]);
}

/// 回归：先置 done 后摘登记时，停在块尾的读线程会看到「已结束却仍被占用」的登记，
/// 几轮等待都落空后把瞬时状态当成错误抛给解码器
#[test]
fn a_request_is_marked_done_only_together_with_its_removal() {
    let inner = test_inner("http://127.0.0.1:9/unused".into(), 1024, |_| {});
    let entry = super::claim_prefetch_start(&inner, 0, 255).unwrap();
    let registry = inner.in_flight.lock().unwrap();
    let (worker_inner, worker_entry) = (Arc::clone(&inner), Arc::clone(&entry));
    let worker = thread::spawn(move || release_prefetch_start(&worker_inner, 0, &worker_entry));

    // 登记还摘不掉的时候，不能先宣布结束
    thread::sleep(Duration::from_millis(50));
    assert!(!entry.done.load(Ordering::Acquire));

    drop(registry);
    worker.join().unwrap();
    assert!(entry.done.load(Ordering::Acquire));
    assert!(super::claim_prefetch_start(&inner, 128, 255).is_some());
}

const MIB: usize = 1024 * 1024;

fn cached_total(inner: &RemoteAudioInner) -> usize {
    let cache = inner.cache.lock().unwrap();
    cache.iter().map(|segment| segment.data.len()).sum()
}

/// 回归：排序方向反了，受保护的首块总是最先被取出，淘汰一步也走不动，长内容整首留在内存里
#[test]
fn memory_cache_drops_the_segments_farthest_from_the_reader() {
    const SEGMENT: usize = 8 * MIB;
    let total_len = 16 * SEGMENT;
    let inner = test_inner("http://127.0.0.1:9/unused".into(), total_len, |inner| {
        inner.protected_ranges = Mutex::new(vec![CachedRange {
            start: 0,
            end: 1024,
        }]);
        inner.last_read_pos = Mutex::new((total_len - 1) as u64);
    });
    for index in 0..16 {
        let mut segment = None;
        super::append_to_cache(
            &inner,
            &mut segment,
            (index * SEGMENT) as u64,
            &vec![0; SEGMENT],
            SEGMENT,
        );
    }

    assert!(cached_total(&inner) <= super::REMOTE_MAX_CACHE_BYTES);
    let cache = inner.cache.lock().unwrap();
    let kept: Vec<usize> = cache
        .iter()
        .map(|segment| segment.start as usize / SEGMENT)
        .collect();
    assert_eq!(kept, vec![0, 9, 10, 11, 12, 13, 14, 15]);
}

/// 受保护的块已经占满上限时，读头所在的块仍要留下，否则正在等它的读会落空
#[test]
fn the_segment_under_the_reader_survives_a_full_protected_cache() {
    let limit = super::REMOTE_MAX_CACHE_BYTES;
    let inner = test_inner("http://127.0.0.1:9/unused".into(), 2 * limit, |inner| {
        inner.protected_ranges = Mutex::new(vec![CachedRange { start: 0, end: 1 }]);
        inner.last_read_pos = Mutex::new(limit as u64);
        inner.cache = Mutex::new(vec![CachedSegment {
            start: 0,
            data: vec![0; limit],
        }]);
    });

    super::append_to_cache(&inner, &mut None, limit as u64, &[7; 64], 64);

    let mut reader = source(&inner);
    reader.pos = limit as u64;
    let mut read_back = [0u8; 64];
    reader.read_exact(&mut read_back).unwrap();
    assert_eq!(read_back, [7; 64]);
}

/// 磁盘副本被清掉（清理缓存、盘被拔走）后，内存里又已淘汰的部分要重新下载，而不是让解码报错
#[test]
fn data_missing_from_the_disk_cache_is_downloaded_again() {
    let body = pattern(256 * 1024);
    let url = serve_ranges(Arc::clone(&body), |_, slice, stream| {
        let _ = stream.write_all(slice);
    });
    let root = tempfile::tempdir().unwrap();
    let cache =
        RemoteAudioCache::new(root.path().to_path_buf(), "lost-disk-copy", 0, None, 0).unwrap();
    cache.prepare(body.len() as u64).unwrap();
    let staging = cache.staging_path().unwrap();
    let inner = test_inner(url, body.len(), |inner| {
        inner.disk_cache = Some(cache);
        inner.prefetch_window = PrefetchWindow {
            low_water_bytes: 0,
            target_bytes: 0,
        };
    });
    super::write_disk_range(&inner, 0, &body);
    let mut reader = source(&inner);
    let mut head = vec![0u8; 1024];
    reader.read_exact(&mut head).unwrap();
    assert!(head[..] == body[..head.len()]);
    assert_eq!(cached_total(&inner), 0, "磁盘上有就不该再下载");

    std::fs::remove_file(staging).unwrap();

    let mut rest = vec![0u8; body.len() - head.len()];
    reader.read_exact(&mut rest).unwrap();
    assert!(rest[..] == body[head.len()..]);
}

/// 发布时暂存文件会改名，正在播放的读必须始终找得到数据
#[test]
fn disk_reads_keep_working_while_the_cache_is_published() {
    let mp3 = include_bytes!("../fixtures/ffmpeg/mp3-stereo-1s.mp3").as_slice();
    for round in 0..20 {
        let root = tempfile::tempdir().unwrap();
        let key = format!("publish-race-{round}");
        let cache = RemoteAudioCache::new(root.path().to_path_buf(), &key, 0, None, 0).unwrap();
        cache.prepare(mp3.len() as u64).unwrap();
        cache.write_range(0, mp3).unwrap();
        let publisher = cache.clone();
        let publishing = thread::spawn(move || publisher.mark_ready());
        let mut out = [0u8; 16];
        while !publishing.is_finished() {
            assert_eq!(cache.read_cached(0, &mut out).unwrap(), out.len());
        }
        publishing.join().unwrap().unwrap();
        assert_eq!(out[..], mp3[..out.len()]);
    }
}

/// 回归：校验缓存只用内置解码器，Opus、E-AC-3 下完也不会发布，每次播放都重新下载
#[test]
fn audio_only_ffmpeg_can_decode_is_published_to_the_cache() {
    if let Err(error) = crate::ffmpeg::runtime() {
        if std::env::var("NERI_REQUIRE_FFMPEG").is_ok_and(|value| value == "1") {
            panic!("FFmpeg is required for this test run: {error}");
        }
        eprintln!("skipping FFmpeg test: {error}");
        return;
    }
    for bytes in [
        include_bytes!("../fixtures/ffmpeg/opus-stereo-1s.webm").as_slice(),
        include_bytes!("../fixtures/ffmpeg/eac3-5.1-center.mp4").as_slice(),
    ] {
        let root = tempfile::tempdir().unwrap();
        let cache = RemoteAudioCache::new(
            root.path().to_path_buf(),
            "ffmpeg-only",
            MIB as u64,
            Some(bytes.len() as u64),
            0,
        )
        .unwrap();
        let published = cache.publish_complete_bytes(bytes).unwrap();
        assert_eq!(std::fs::read(published).unwrap(), bytes);
        assert!(cache.has_published_entry());
    }
}

/// 旧版键下的整首音频换到新键下仍能直接播放，旧键不再有内容；新键已有内容时不覆盖
#[test]
fn a_complete_entry_moves_to_its_new_key() {
    let root = tempfile::tempdir().unwrap();
    let entry = |key: &str| {
        RemoteAudioCache::new(root.path().to_path_buf(), key, MIB as u64, None, 0).unwrap()
    };
    let mp3 = include_bytes!("../fixtures/ffmpeg/mp3-stereo-1s.mp3").as_slice();
    let flac = include_bytes!("../fixtures/ffmpeg/flac-s16-stereo-0.5s.flac").as_slice();

    assert!(!entry("new").adopt_entry(&entry("shared")).unwrap());
    entry("shared").publish_complete_bytes(mp3).unwrap();
    assert!(entry("new").adopt_entry(&entry("shared")).unwrap());
    assert!(!entry("shared").has_published_entry());
    let moved = entry("new").ready_path().unwrap();
    assert_eq!(published_entry_id(&moved), Some(entry("new").entry_id()));
    assert_eq!(std::fs::read(moved).unwrap(), mp3);

    entry("shared").publish_complete_bytes(flac).unwrap();
    assert!(!entry("new").adopt_entry(&entry("shared")).unwrap());
    let kept = entry("new").ready_path().unwrap();
    assert_eq!(std::fs::read(kept).unwrap(), mp3);
}

fn open_with_cache(url: String, cache: RemoteAudioCache) -> Result<RemoteAudioSource, String> {
    // 与后续拉流用同一个运行时：换成用完就丢的，池里的连接会失去驱动，读取一直等到超时
    crate::runtime::block_on(RemoteAudioSource::open(
        reqwest::Client::builder().no_proxy().build().unwrap(),
        url,
        String::new(),
        Some(cache),
        0,
        Arc::new(AtomicU64::new(1)),
        1,
    ))
    .map_err(|error| error.to_string())
}

/// 磁盘满或缓存目录不可写时照样能边下边播，只是不留缓存；长度对不上仍要拒绝
#[test]
fn an_unusable_disk_cache_does_not_stop_streaming() {
    let body = pattern(64 * 1024);
    let url = serve_ranges(Arc::clone(&body), |_, slice, stream| {
        let _ = stream.write_all(slice);
    });
    let root = tempfile::tempdir().unwrap();
    let blocked = root.path().join("not-a-directory");
    std::fs::write(&blocked, b"file").unwrap();
    let cache = RemoteAudioCache::new(blocked, "unusable", 0, None, 0).unwrap();

    let mut source = open_with_cache(url.clone(), cache).unwrap();

    assert_eq!(source.cache_entry_id(), None);
    let mut read_back = vec![0u8; body.len()];
    source.read_exact(&mut read_back).unwrap();
    assert!(read_back == *body);

    let wrong_length =
        RemoteAudioCache::new(root.path().join("audio"), "wrong", 0, Some(1), 0).unwrap();
    assert!(open_with_cache(url, wrong_length).is_err());
}

/// 每个请求按 statuses 依次回复状态码，用完后正常给数据
fn serve_after_statuses(
    body: Arc<Vec<u8>>,
    statuses: &'static [&'static str],
) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/audio.flac", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&requests);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let Some((start, end)) = read_range(&mut stream) else {
                continue;
            };
            let served = seen.fetch_add(1, Ordering::AcqRel);
            if let Some(status) = statuses.get(served) {
                let _ = stream.write_all(
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .as_bytes(),
                );
                continue;
            }
            let end = end.min(body.len() as u64 - 1);
            let slice = &body[start as usize..=end as usize];
            let header = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len(),
                slice.len(),
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(slice);
        }
    });
    (url, requests)
}

fn demand_read(statuses: &'static [&'static str]) -> (std::io::Result<()>, usize) {
    let body = pattern(256 * 1024);
    let (url, requests) = serve_after_statuses(Arc::clone(&body), statuses);
    let inner = test_inner(url, body.len(), |inner| {
        inner.prefetch_window = PrefetchWindow {
            low_water_bytes: 0,
            target_bytes: 0,
        };
    });
    let mut head = vec![0u8; 1024];
    let result = source(&inner).read_exact(&mut head);
    if result.is_ok() {
        assert!(head[..] == body[..head.len()]);
    }
    (result, requests.load(Ordering::Acquire))
}

/// CDN 偶发的 5xx/408/429 重试同一区间就能恢复，不能让解码线程直接断流
#[test]
fn a_temporary_rejection_is_retried_by_the_demand_read() {
    let (result, requests) = demand_read(&[
        "503 Service Unavailable",
        "429 Too Many Requests",
        "408 Request Timeout",
    ]);
    result.unwrap();
    assert_eq!(requests, 4);
}

/// 一直 5xx 时有限次后报永久错误（kind 不能是瞬时类，否则 demuxer 打开期会逐包重来）；
/// 其他 4xx 一次就停
#[test]
fn rejections_are_retried_only_while_they_can_recover() {
    let (result, requests) = demand_read(&["500 Internal Server Error"; 16]);
    let error = result.unwrap_err();
    assert!(!super::is_transient_fetch_error(&error));
    assert!(error.to_string().contains("500"), "{error}");
    assert_eq!(requests, super::REMOTE_DEMAND_MAX_ATTEMPTS);

    let (result, requests) = demand_read(&["404 Not Found"; 16]);
    assert!(result.is_err());
    assert_eq!(requests, 1);
}

/// 换输出设备时新会话会为自己选一个落点；它没建成时旧解码器还要按原来的映射继续读
#[test]
fn a_new_session_does_not_move_the_virtual_body_of_the_old_one() {
    const HEADER_END: u64 = 1_000;
    let total_len = 1_000_000usize;
    let inner = test_inner("http://127.0.0.1:9/unused".into(), total_len, |inner| {
        inner.header_end = AtomicU64::new(HEADER_END);
        inner.seek_index = Mutex::new(Some(RemoteSeekIndex {
            duration_ms: 20_000,
            entries: vec![
                SeekIndexEntry {
                    time_ms: 0,
                    byte_offset: 200_000,
                },
                SeekIndexEntry {
                    time_ms: 10_000,
                    byte_offset: 600_000,
                },
                SeekIndexEntry {
                    time_ms: 20_000,
                    byte_offset: total_len as u64,
                },
            ],
            exact_times: true,
        }));
        inner.cache = Mutex::new(vec![CachedSegment {
            start: 0,
            data: vec![0; total_len],
        }]);
    });
    let session = source(&inner);
    let playing = session.seekable_clone();
    playing.configure_virtual_body_for_time(1_000).unwrap();
    playing.finish_demuxer_open();
    assert_eq!(playing.map_logical_to_physical(HEADER_END), 200_000);

    let switching = session.seekable_clone();
    switching.configure_virtual_body_for_time(15_000).unwrap();

    assert_eq!(switching.map_logical_to_physical(HEADER_END), 600_000);
    assert_eq!(playing.map_logical_to_physical(HEADER_END), 200_000);
    assert_eq!(
        playing.logical_len(),
        HEADER_END + total_len as u64 - 200_000
    );
    assert!(
        symphonia::core::io::MediaSource::is_seekable(&playing),
        "新会话打开期间旧解码器仍要能 seek"
    );
}

#[test]
fn lowering_the_limit_keeps_what_is_playing() {
    let root = tempfile::tempdir().unwrap();
    let entry = |digit: &str| digit.repeat(64);
    let write = |digit: &str| {
        let path = root.path().join(format!("{}.audio", entry(digit)));
        std::fs::write(&path, [0; 1_024]).unwrap();
        path
    };
    let (streamed, local, idle) = (write("a"), write("b"), write("c"));

    // 远程流给出条目名，本地会话给出文件路径
    super::prune_remote_audio_cache(root.path(), 0, Some(std::path::Path::new(&entry("a"))));
    assert!(streamed.exists());
    assert!(!local.exists() && !idle.exists());

    let local = write("b");
    super::prune_remote_audio_cache(root.path(), 0, Some(&local));
    assert!(local.exists());
    assert!(!streamed.exists());

    super::prune_remote_audio_cache(root.path(), 0, None);
    assert!(!local.exists());
}
