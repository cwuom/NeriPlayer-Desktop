//! 线路慢、迟迟不回应、不认 Range 时，什么时候换、什么时候回来再等

use super::*;

#[tokio::test]
async fn a_route_that_hardly_moves_is_left_unless_it_is_the_last_one() {
    let blob = bytes(60);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Drip(content.clone(), 10),
        _ => Reply::Serve(content.clone()),
    })
    .await;
    let slow = |fetcher: &mut HttpFetcher| {
        fetcher.limits.pace_window = Duration::from_millis(100);
        fetcher.limits.pace_bytes = 1000;
    };
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    slow(&mut fetcher);
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..60).await;
    assert_eq!(result.unwrap(), blob);
    assert_eq!(net.asked().len(), 2);

    // 刚取过清单的线路也一样：小文件给得快，不代表大文件下得动
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    slow(&mut fetcher);
    let github = parse_url(&net.url("blob")).unwrap();
    let direct = &fetcher.run.legs(&github, Purpose::Files).next().unwrap();
    fetcher.run.worked(direct).unwrap();
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..60).await;
    assert_eq!(result.unwrap(), blob);
    assert_eq!(net.hosts()[2..], ["github.com", "a.test"]);

    // 没有别的线路时，再慢也等它下完
    let mut fetcher = net.fetcher(&net.access(&[]));
    slow(&mut fetcher);
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..60).await;
    assert_eq!(result.unwrap(), blob);
}

#[tokio::test]
async fn a_route_that_worked_before_is_left_when_it_goes_silent() {
    let blob = bytes(60);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Silent,
        _ => Reply::Serve(content.clone()),
    })
    .await;
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    fetcher.limits.pace_window = Duration::from_millis(100);
    let github = parse_url(&net.url("blob")).unwrap();
    let direct = &fetcher.run.legs(&github, Purpose::Files).next().unwrap();
    fetcher.run.worked(direct).unwrap();
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..60).await;
    assert_eq!(result.unwrap(), blob);
    assert_eq!(net.hosts(), ["github.com", "a.test"]);
}

#[tokio::test]
async fn a_slow_route_is_used_after_all_when_the_others_do_not_work() {
    let blob = bytes(60);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Drip(content.clone(), 10),
        _ => Reply::Refuse("502 Bad Gateway", "", ""),
    })
    .await;
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    fetcher.limits.pace_window = Duration::from_millis(100);
    fetcher.limits.pace_bytes = 1000;
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..60).await;
    assert_eq!(result.unwrap(), blob);
    assert_eq!(net.hosts(), ["github.com", "a.test", "github.com"]);
}

#[tokio::test]
async fn a_proxy_that_stalls_does_not_keep_a_slower_but_working_route_waiting() {
    let blob = bytes(60);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Drip(content.clone(), 10),
        // 比直连还慢，等它下完要一分多钟
        _ => Reply::Drip(content.clone(), 1500),
    })
    .await;
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    fetcher.limits.pace_window = Duration::from_millis(100);
    fetcher.limits.pace_bytes = 1000;
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..60).await;
    assert_eq!(result.unwrap(), blob);
    assert_eq!(net.hosts(), ["github.com", "a.test", "github.com"]);
}

#[tokio::test]
async fn a_manifest_that_is_already_arriving_is_not_given_up_for_a_proxy() {
    let release = Arc::new(signed("2.0.0"));
    let served = release.clone();
    let net = FakeNet::start(move |asked| match served.reply(asked) {
        // 回应头和正文各等一会儿，单看都没超时
        Reply::Serve(content) => Reply::Late(content, Duration::from_millis(300)),
        other => other,
    })
    .await;
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    fetcher.limits.direct_response = Duration::from_millis(500);
    let url = net.url("m.json");
    fetcher.fetch_manifest(&url, &release.key, 0).await.unwrap();
    assert_eq!(net.hosts(), ["github.com", "github.com"]);
}

/// 一个时间窗缩到十分之一秒，收不到 1000 字节就算太慢
fn impatient(fetcher: &mut HttpFetcher) {
    fetcher.limits.pace_window = Duration::from_millis(100);
    fetcher.limits.pace_bytes = 1000;
}

/// 选错线路时要等几分钟，直接判失败
async fn soon<T>(work: impl Future<Output = T>) -> T {
    let result = tokio::time::timeout(Duration::from_secs(8), work).await;
    result.expect("picked a route that takes minutes")
}

#[tokio::test]
async fn the_fastest_of_several_slow_routes_finishes_the_file() {
    let blob = bytes(60);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Drip(content.clone(), 1500),
        "a.test" => Reply::Drip(content.clone(), 10),
        _ => Reply::Drip(content.clone(), 1500),
    })
    .await;
    let mut fetcher = net.fetcher(&net.access(&["a.test", "b.test"]));
    impatient(&mut fetcher);
    let (result, _) = soon(download(&fetcher, net.url("blob"), &blob, 0..60)).await;
    assert_eq!(result.unwrap(), blob);
    assert_eq!(net.hosts(), ["github.com", "a.test", "b.test", "a.test"]);
}

#[tokio::test]
async fn a_route_that_ignores_ranges_gives_way_to_one_that_does_not() {
    let blob = bytes(5000);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Hangup,
        "a.test" => Reply::Whole(content.clone()),
        _ => Reply::Serve(content.clone()),
    })
    .await;
    let mut fetcher = net.fetcher(&net.access(&["a.test", "b.test"]));
    fetcher.limits.pace_bytes = 1000;
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 4000..4500).await;
    assert_eq!(result.unwrap(), blob[4000..4500]);
    assert_eq!(net.hosts(), ["github.com", "a.test", "b.test"]);
    // 后面的文件也不再从头下一遍
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 4500..5000).await;
    assert_eq!(result.unwrap(), blob[4500..]);
    assert_eq!(net.hosts()[3..], ["b.test"]);
}

#[tokio::test]
async fn a_route_that_ignores_ranges_is_used_when_nothing_else_works() {
    let blob = bytes(5000);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "a.test" => Reply::Whole(content.clone()),
        _ => Reply::Hangup,
    })
    .await;
    let mut fetcher = net.fetcher(&net.access(&["a.test", "b.test"]));
    fetcher.limits.pace_bytes = 1000;
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 4000..4500).await;
    assert_eq!(result.unwrap(), blob[4000..4500]);
    assert_eq!(net.hosts(), ["github.com", "a.test", "b.test", "a.test"]);
    // 已经知道只能靠它，下一个文件不必再把别的问一遍
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 4500..5000).await;
    assert_eq!(result.unwrap(), blob[4500..]);
    assert_eq!(net.hosts()[4..], ["a.test"]);
}

#[tokio::test]
async fn bytes_that_are_only_skipped_do_not_make_a_route_look_fast() {
    let blob = bytes(100_000);
    let content = blob.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Drip(content.clone(), 5),
        // 收得比直连快得多，但几乎全是要跳过的
        _ => Reply::WholeSlowly(content.clone(), 300),
    })
    .await;
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    impatient(&mut fetcher);
    let range = 99_900..100_000;
    let (result, _) = soon(download(&fetcher, net.url("blob"), &blob, range)).await;
    assert_eq!(result.unwrap(), blob[99_900..]);
    let expected = ["github.com", "a.test", "a.test", "github.com"];
    assert_eq!(net.hosts(), expected);
}

#[tokio::test]
async fn github_gets_the_usual_time_once_the_proxies_have_failed() {
    let release = Arc::new(signed("2.0.0"));
    let served = release.clone();
    let blob = bytes(3000);
    let content = blob.clone();
    let late = Duration::from_millis(300);
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" if asked.path.ends_with("blob") => Reply::Late(content.clone(), late),
        "github.com" => match served.reply(asked) {
            Reply::Serve(content) => Reply::Late(content, late),
            other => other,
        },
        _ => Reply::Refuse("502 Bad Gateway", "", ""),
    })
    .await;
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    fetcher.limits.direct_response = Duration::from_millis(100);
    let (result, _) = download(&fetcher, net.url("blob"), &blob, 0..3000).await;
    assert_eq!(result.unwrap(), blob);
    assert_eq!(net.hosts(), ["github.com", "a.test", "github.com"]);

    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    fetcher.limits.direct_response = Duration::from_millis(100);
    let url = net.url("m.json");
    let manifest = fetcher.fetch_manifest(&url, &release.key, 0).await.unwrap();
    assert_eq!(manifest.version, "2.0.0");
    let expected = [
        "github.com m.json",
        "a.test m.json",
        "github.com m.json",
        "github.com m.json.sig",
    ];
    assert_eq!(net.asked()[3..], expected);
}

#[tokio::test]
async fn routes_that_never_answer_are_waited_for_only_once_more() {
    let net = FakeNet::start(|_| Reply::Silent).await;
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    fetcher.limits.direct_response = Duration::from_millis(50);
    fetcher.limits.proxy_response = Duration::from_millis(50);
    fetcher.limits.small_file = Duration::from_millis(100);
    let error = fetcher.fetch_manifest(&net.url("m.json"), "", 0).await;
    assert_eq!(error.unwrap_err().code(), "proxyUnreachable");
    assert_eq!(
        net.hosts(),
        ["github.com", "a.test", "github.com", "a.test"]
    );
}

#[tokio::test]
async fn cancelling_stops_the_second_wait_at_once() {
    let net = FakeNet::start(|_| Reply::Silent).await;
    let mut fetcher = net.fetcher(&net.access(&["a.test"]));
    fetcher.limits.direct_response = Duration::from_millis(50);
    fetcher.limits.proxy_response = Duration::from_millis(50);
    let cancel = fetcher.run.cancel_flag();
    let blob = bytes(60);
    let (result, ()) = soon(async {
        tokio::join!(download(&fetcher, net.url("blob"), &blob, 0..60), async {
            while net.asked().len() < 3 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            cancel.store(true, Ordering::Release);
        })
    })
    .await;
    assert_eq!(result.0.unwrap_err().code(), "cancelled");
    assert_eq!(net.asked().len(), 3);
}
