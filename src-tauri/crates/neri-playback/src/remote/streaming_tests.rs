//! 慢链路上的拉流行为：单连接限速时的并发、边收边读、缺口优先级与取消后的落盘

use super::prefetch::{
    claim_next_prefetch_block, claim_prefetch_batch, first_gap, release_prefetch_start,
};
use super::tests::forbidden_test_inner;
use super::{
    CachedRange, CachedSegment, PrefetchWindow, RemoteAccessMode, RemoteAudioCache,
    RemoteAudioInner, RemoteAudioSource,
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
        inner: Arc::clone(inner),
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
        for piece in slice.chunks(PER_CONNECTION_BPS / 50) {
            if stream.write_all(piece).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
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
