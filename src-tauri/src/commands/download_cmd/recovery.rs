use std::future::Future;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use neri_common::error::{AppError, AppResult};
use neri_platform::api::subsonic::resource;
use neri_platform::api::youtube::client::{YtAudioStream, YtStreamType};

#[derive(Clone, Debug)]
pub(super) struct Source {
    pub url: String,
    pub stream_type: YtStreamType,
    pub content_length: Option<u64>,
    pub content_md5: Option<String>,
}

/// 分块传输中断：已落盘的前缀留给下一次接着下
pub(super) const RANGE_INTERRUPTED: &str = "Download range interrupted:";
/// 分块响应和直链对不上：前缀作废，刷新直链后从头下
pub(super) const RANGE_INTEGRITY: &str = "Download range integrity:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Retry {
    Stop,
    Refresh,
    Playable,
}

pub(super) fn retry(error: &AppError) -> Retry {
    let status = match error {
        AppError::Api(message) => message.strip_prefix("HTTP ").and_then(http_status),
        AppError::Audio(message) => {
            if message.starts_with("HLS: request failed:")
                || message.starts_with("HLS: response interrupted:")
            {
                return Retry::Refresh;
            }
            message
                .strip_prefix("HLS: request returned HTTP ")
                .and_then(http_status)
        }
        AppError::Network(error)
            if error.is_connect()
                || error.is_timeout()
                || error.is_body()
                || error.is_request() =>
        {
            return Retry::Refresh
        }
        AppError::Other(message)
            if message.starts_with("Download stalled:")
                || message.starts_with(RANGE_INTERRUPTED)
                || message.starts_with(RANGE_INTEGRITY) =>
        {
            return Retry::Refresh
        }
        _ => None,
    };
    match status {
        Some(403) => Retry::Playable,
        Some(401 | 408 | 409 | 410 | 416 | 425 | 429 | 500..=599) => Retry::Refresh,
        _ => Retry::Stop,
    }
}

/// 传输中途断开、没拿到 HTTP 状态：直链本身没被拒。对齐 Android 只在拿到可刷新的状态码时才强刷 YouTube 来源，
/// 重新解析出的直链换了节点、ei、mt 等参数，已下载的前缀就接不上了
fn interrupted(error: &AppError) -> bool {
    match error {
        AppError::Network(_) => true,
        AppError::Audio(message) => {
            message.starts_with("HLS: request failed:")
                || message.starts_with("HLS: response interrupted:")
        }
        AppError::Other(message) => {
            message.starts_with("Download stalled:") || message.starts_with(RANGE_INTERRUPTED)
        }
        _ => false,
    }
}

fn http_status(message: &str) -> Option<u16> {
    let code = message.split_ascii_whitespace().next()?;
    if code.len() != 3 {
        return None;
    }
    code.parse().ok()
}

pub(super) async fn request(
    client: &reqwest::Client,
    url: &str,
    referer: &str,
    user_agent: &str,
) -> AppResult<reqwest::Response> {
    let response = resource::get(client, url, |request| {
        request
            .header("Referer", referer)
            .header("User-Agent", user_agent)
    })
    .await?;
    if !response.status().is_success() {
        return Err(AppError::Api(format!("HTTP {}", response.status())));
    }
    Ok(response)
}

pub(super) async fn cancellable<T>(
    cancel: &Arc<AtomicBool>,
    future: impl Future<Output = AppResult<T>>,
) -> AppResult<T> {
    if cancel.load(Ordering::Acquire) {
        return Err(AppError::Other("Download cancelled".into()));
    }
    tokio::pin!(future);
    loop {
        tokio::select! {
            result = &mut future => return result,
            _ = tokio::time::sleep(Duration::from_millis(50)) => {
                if cancel.load(Ordering::Acquire) {
                    return Err(AppError::Other("Download cancelled".into()));
                }
            }
        }
    }
}

/// 403 之后要不要放弃所有直链改走 HLS（对齐 Android shouldAvoidYouTubeDirectAfterForbidden）。
/// 被拒的流已交回解析端时只是那个客户端往后排，其余直链还能用；
/// 交不回去或同一次下载已经被拒过一次，才整体退到 HLS
fn avoid_direct_after_forbidden(rejection_reported: bool, rejected_before: bool) -> bool {
    !rejection_reported || rejected_before
}

/// `report_rejected` 把撞上 403 的链接交回解析端，返回是否已记录
pub(super) async fn run<T, R, RF, D, DF, P>(
    initial: Source,
    cancel: Arc<AtomicBool>,
    delay_unit: Duration,
    mut resolve: R,
    mut download: D,
    mut report_rejected: P,
) -> AppResult<T>
where
    R: FnMut(bool) -> RF,
    RF: Future<Output = AppResult<Source>>,
    D: FnMut(Source) -> DF,
    DF: Future<Output = AppResult<T>>,
    P: FnMut(&str) -> bool,
{
    let mut source = initial;
    let mut avoid_direct = false;
    let mut rejected_before = false;
    // 原样重试过的直链，再断一次就刷新
    let mut retried_as_is: Option<String> = None;
    for attempt in 0..4 {
        let current = source.clone();
        let error = match cancellable(&cancel, download(source)).await {
            Ok(result) => return Ok(result),
            Err(error) => error,
        };
        let policy = retry(&error);
        if policy == Retry::Stop || attempt == 3 {
            return Err(error);
        }
        if policy == Retry::Playable {
            avoid_direct |=
                avoid_direct_after_forbidden(report_rejected(&current.url), rejected_before);
            rejected_before = true;
        }
        // 同一后台任务保留取消标志，刷新前释放旧 transfer 的临时文件
        cancellable(&cancel, async {
            tokio::time::sleep(delay_unit.saturating_mul(1 << attempt)).await;
            Ok(())
        })
        .await?;
        source = if interrupted(&error) && retried_as_is.as_deref() != Some(current.url.as_str()) {
            retried_as_is = Some(current.url.clone());
            current
        } else {
            cancellable(&cancel, resolve(avoid_direct)).await?
        };
    }
    unreachable!("the fourth attempt returns its result")
}

pub(super) fn resolve_plan(force_refresh: bool, avoid_direct: bool) -> Vec<(bool, bool)> {
    let mut plan = Vec::with_capacity(4);
    if !avoid_direct {
        if !force_refresh {
            plan.push((false, true));
        }
        plan.push((true, true));
    }
    if !force_refresh {
        plan.push((false, false));
    }
    plan.push((true, false));
    plan
}

pub(super) fn select_stream(
    streams: Vec<YtAudioStream>,
    quality: &str,
    require_direct: bool,
) -> Option<Source> {
    let minimum = match quality.trim().to_ascii_lowercase().as_str() {
        "medium" => 96_000,
        "high" | "higher" => 128_000,
        "low" | "standard" => 0,
        _ => 160_000,
    };
    streams
        .into_iter()
        .filter(|stream| !require_direct || stream.stream_type == YtStreamType::Direct)
        .filter(|stream| neri_platform::api::youtube::hls::is_trusted_hls_url(&stream.url))
        .filter(|stream| {
            let mime = stream.mime_type.to_ascii_lowercase();
            !["opus", "webm", "ec-3", "eac3", "ac-3", "ac3"]
                .iter()
                .any(|codec| mime.contains(codec))
                && (stream.stream_type == YtStreamType::Hls || m4a(&mime))
        })
        .max_by_key(|stream| {
            (
                m4a(&stream.mime_type.to_ascii_lowercase()),
                stream.bitrate >= minimum,
                stream.stream_type == YtStreamType::Direct,
                stream.bitrate,
                stream.content_length,
            )
        })
        .map(|stream| Source {
            url: stream.url,
            stream_type: stream.stream_type,
            content_length: (stream.stream_type == YtStreamType::Direct
                && stream.content_length > 0)
                .then_some(stream.content_length),
            content_md5: None,
        })
}

fn m4a(mime: &str) -> bool {
    matches!(
        mime.split(';').next().unwrap_or("").trim(),
        "audio/mp4" | "audio/m4a" | "audio/aac"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn initial() -> Source {
        Source {
            url: "fixture:stale".into(),
            stream_type: YtStreamType::Direct,
            content_length: Some(100),
            content_md5: None,
        }
    }

    #[test]
    fn youtube_download_signed_and_transient_http_failures_refresh_but_forbidden_uses_playable() {
        for code in [401, 408, 409, 410, 416, 425, 429, 500, 502, 503, 504] {
            assert_eq!(
                retry(&AppError::Api(format!("HTTP {code}"))),
                Retry::Refresh
            );
        }
        assert_eq!(
            retry(&AppError::Api("HTTP 403 Forbidden".into())),
            Retry::Playable
        );
        assert_eq!(
            retry(&AppError::Audio(
                "HLS: request returned HTTP 403 Forbidden".into()
            )),
            Retry::Playable
        );
        assert_eq!(
            retry(&AppError::Audio(
                "HLS: response interrupted: connection reset".into()
            )),
            Retry::Refresh
        );
        for prefix in [RANGE_INTERRUPTED, RANGE_INTEGRITY] {
            assert_eq!(
                retry(&AppError::Other(format!("{prefix} slice"))),
                Retry::Refresh
            );
        }
        for error in [
            AppError::Api("HTTP 404".into()),
            AppError::Audio("Download MD5 mismatch".into()),
            AppError::Audio("Downloaded audio is unreadable: HTTP 403".into()),
            AppError::Other("Download cancelled".into()),
        ] {
            assert_eq!(retry(&error), Retry::Stop);
        }
    }

    #[test]
    fn youtube_download_resolve_order_matches_android_and_forbidden_never_revisits_direct() {
        assert_eq!(
            resolve_plan(false, false),
            [(false, true), (true, true), (false, false), (true, false)]
        );
        assert_eq!(resolve_plan(true, false), [(true, true), (true, false)]);
        assert_eq!(resolve_plan(true, true), [(true, false)]);
    }

    #[test]
    fn youtube_download_prefers_aac_and_actual_quality_instead_of_second_bitrate() {
        let stream = |bitrate, stream_type, mime: &str| YtAudioStream {
            url: format!("https://rr1.googlevideo.com/videoplayback?rate={bitrate}"),
            bitrate,
            stream_type,
            mime_type: mime.into(),
            content_length: bitrate,
        };
        let selected = select_stream(
            vec![
                stream(
                    128_000,
                    YtStreamType::Direct,
                    "audio/mp4; codecs=\"mp4a.40.2\"",
                ),
                stream(48_000, YtStreamType::Direct, "audio/mp4"),
            ],
            "high",
            true,
        )
        .unwrap();
        assert_eq!(selected.content_length, Some(128_000));
        let selected = select_stream(
            vec![
                stream(128_000, YtStreamType::Direct, "audio/mp4"),
                stream(160_000, YtStreamType::Hls, "audio/mp4"),
                stream(256_000, YtStreamType::Direct, "audio/webm; codecs=\"opus\""),
            ],
            "very_high",
            false,
        )
        .unwrap();
        assert_eq!(selected.stream_type, YtStreamType::Hls);
        assert_eq!(selected.content_length, None);
        assert!(select_stream(
            vec![stream(
                256_000,
                YtStreamType::Direct,
                "audio/webm; codecs=\"opus\""
            )],
            "high",
            false
        )
        .is_none());
    }

    #[tokio::test]
    async fn youtube_download_real_http_expired_link_refreshes_once_in_same_runner() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = server.local_addr().unwrap();
        let task = tokio::spawn(async move {
            for status in ["410 Gone", "200 OK"] {
                let (mut socket, _) = server.accept().await.unwrap();
                let mut request = [0u8; 1024];
                assert!(socket.read(&mut request).await.unwrap() > 0);
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: 3\r\nConnection: close\r\n\r\naac"
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut source = initial();
        source.url = format!("http://{address}/expired");
        let result = run(
            source,
            Arc::new(AtomicBool::new(false)),
            Duration::ZERO,
            move |_| async move {
                Ok(Source {
                    url: format!("http://{address}/fresh"),
                    content_length: Some(3),
                    ..initial()
                })
            },
            move |source| {
                let client = client.clone();
                async move {
                    let response = request(&client, &source.url, "fixture", "fixture").await?;
                    let body = response
                        .bytes()
                        .await
                        .map_err(|error| AppError::Network(error.without_url()))?;
                    assert_eq!(source.content_length, Some(3));
                    Ok(body)
                }
            },
            |_| panic!("an expired link is not a rejection"),
        )
        .await
        .unwrap();
        assert_eq!(result.as_ref(), b"aac");
        tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn youtube_download_same_operation_refreshes_source_metadata_before_retry() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let resolve_events = events.clone();
        let download_events = events.clone();
        let result = run(
            initial(),
            Arc::new(AtomicBool::new(false)),
            Duration::ZERO,
            move |avoid_direct| {
                let events = resolve_events.clone();
                async move {
                    assert!(!avoid_direct);
                    events.lock().unwrap().push("fresh".to_string());
                    Ok(Source {
                        url: "fixture:fresh".into(),
                        stream_type: YtStreamType::Direct,
                        content_length: Some(200),
                        content_md5: None,
                    })
                }
            },
            move |source| {
                let events = download_events.clone();
                async move {
                    events.lock().unwrap().push(source.url.clone());
                    if source.url == "fixture:stale" {
                        Err(AppError::Api("HTTP 410".into()))
                    } else {
                        assert_eq!(source.content_length, Some(200));
                        Ok(7)
                    }
                }
            },
            |_| panic!("an expired link is not a rejection"),
        )
        .await
        .unwrap();
        assert_eq!(result, 7);
        assert_eq!(
            *events.lock().unwrap(),
            ["fixture:stale", "fresh", "fixture:fresh"]
        );
    }

    #[tokio::test]
    async fn youtube_download_interruption_retries_the_same_link_once_before_refreshing() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let resolve_events = events.clone();
        let download_events = events.clone();
        let result = run(
            initial(),
            Arc::new(AtomicBool::new(false)),
            Duration::ZERO,
            move |avoid_direct| {
                let events = resolve_events.clone();
                async move {
                    assert!(!avoid_direct);
                    events.lock().unwrap().push("resolve".to_string());
                    Ok(Source {
                        url: "fixture:fresh".into(),
                        ..initial()
                    })
                }
            },
            move |source| {
                let events = download_events.clone();
                async move {
                    let mut events = events.lock().unwrap();
                    events.push(source.url.clone());
                    match events.len() {
                        // 断在半路：原样重试才接得上已下载的前缀
                        1 => Err(AppError::Other(format!("{RANGE_INTERRUPTED} slice"))),
                        // 同一条又断：换一条直链
                        2 => Err(AppError::Other(
                            "Download stalled: no data received for 30s".into(),
                        )),
                        _ => Ok(source.url),
                    }
                }
            },
            |_| panic!("an interruption is not a rejection"),
        )
        .await
        .unwrap();
        assert_eq!(result, "fixture:fresh");
        assert_eq!(
            *events.lock().unwrap(),
            ["fixture:stale", "fixture:stale", "resolve", "fixture:fresh"]
        );
        assert!(!interrupted(&AppError::Api("HTTP 503".into())));
        assert!(!interrupted(&AppError::Other(format!(
            "{RANGE_INTEGRITY} total mismatch"
        ))));
        assert!(interrupted(&AppError::Audio(
            "HLS: response interrupted: connection reset".into()
        )));
    }

    #[tokio::test]
    async fn youtube_download_unreported_forbidden_switches_to_hls_and_keeps_retry_budget_bounded()
    {
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let downloads = count.clone();
        let result: AppResult<()> = run(
            initial(),
            Arc::new(AtomicBool::new(false)),
            Duration::ZERO,
            |avoid_direct| async move {
                assert!(avoid_direct);
                Ok(Source {
                    url: "fixture:hls".into(),
                    stream_type: YtStreamType::Hls,
                    content_length: None,
                    content_md5: None,
                })
            },
            move |source| {
                let count = downloads.clone();
                async move {
                    let current = count.fetch_add(1, Ordering::SeqCst);
                    if current == 0 {
                        Err(AppError::Api("HTTP 403".into()))
                    } else {
                        assert_eq!(source.stream_type, YtStreamType::Hls);
                        Err(AppError::Api("HTTP 503".into()))
                    }
                }
            },
            |_| false,
        )
        .await;
        assert!(result.is_err());
        assert_eq!(count.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn youtube_download_reported_forbidden_keeps_direct_until_rejected_twice() {
        let reported = Arc::new(Mutex::new(Vec::new()));
        let resolves = Arc::new(Mutex::new(Vec::new()));
        let reports = reported.clone();
        let resolved = resolves.clone();
        let result: AppResult<()> = run(
            initial(),
            Arc::new(AtomicBool::new(false)),
            Duration::ZERO,
            move |avoid_direct| {
                let resolved = resolved.clone();
                async move {
                    let mut resolved = resolved.lock().unwrap();
                    resolved.push(avoid_direct);
                    Ok(Source {
                        url: format!("fixture:direct-{}", resolved.len()),
                        ..initial()
                    })
                }
            },
            |_| async { Err(AppError::Api("HTTP 403".into())) },
            move |url| {
                reports.lock().unwrap().push(url.to_string());
                true
            },
        )
        .await;
        assert!(result.is_err());
        // 第一次被拒只让那个客户端往后排，仍可换别的直链；再被拒才整体退到 HLS
        assert_eq!(*resolves.lock().unwrap(), [false, true, true]);
        assert_eq!(
            *reported.lock().unwrap(),
            ["fixture:stale", "fixture:direct-1", "fixture:direct-2"]
        );
        assert!(!avoid_direct_after_forbidden(true, false));
        assert!(avoid_direct_after_forbidden(true, true));
        assert!(avoid_direct_after_forbidden(false, false));
    }

    #[tokio::test]
    async fn youtube_download_integrity_and_cancellation_do_not_resolve_again() {
        let result: AppResult<()> = run(
            initial(),
            Arc::new(AtomicBool::new(false)),
            Duration::ZERO,
            |_| async { panic!("integrity failure must not resolve a new stream") },
            |_| async { Err(AppError::Audio("Download duration is too short".into())) },
            |_| panic!("integrity failure is not a rejection"),
        )
        .await;
        assert!(result.is_err());
        let cancel = Arc::new(AtomicBool::new(true));
        let result: AppResult<()> = run(
            initial(),
            cancel,
            Duration::ZERO,
            |_| async { panic!("cancelled operation must not resolve") },
            |_| async { panic!("cancelled operation must not start transfer") },
            |_| panic!("cancelled operation must not report"),
        )
        .await;
        assert!(result.is_err());
    }
}
