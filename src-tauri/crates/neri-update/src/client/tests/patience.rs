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
    let direct = &fetcher.run.legs(&github, Purpose::Files)[0];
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
    let direct = &fetcher.run.legs(&github, Purpose::Files)[0];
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
    fetcher.fetch_manifest(&url, &release.key).await.unwrap();
    assert_eq!(net.hosts(), ["github.com", "github.com"]);
}
