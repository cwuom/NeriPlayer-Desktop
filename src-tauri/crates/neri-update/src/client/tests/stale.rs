//! 代理可能缓存着旧清单：它说没有新版，不等于真的没有

use super::*;

const INSTALLED: u64 = 5;

/// 直连和各个代理各给一份清单；`None` 表示这条线路不通
async fn releases(github: Option<u64>, a: Option<u64>, b: Option<u64>) -> (FakeNet, String) {
    let keys = generate_keypair().unwrap();
    let key = keys.1.clone();
    let signed = |epoch| signed_at(&keys, &format!("1.0.{epoch}"), epoch);
    let [github, a, b] = [github, a, b].map(|epoch| epoch.map(signed));
    let net = FakeNet::start(move |asked| {
        let release = match asked.host.as_str() {
            "github.com" => &github,
            "a.test" => &a,
            _ => &b,
        };
        release
            .as_ref()
            .map_or(Reply::Hangup, |release| release.reply(asked))
    })
    .await;
    (net, key)
}

async fn latest(net: &FakeNet, key: &str) -> u64 {
    let fetcher = net.fetcher(&net.access(&["a.test", "b.test"]));
    let url = net.url("m.json");
    let manifest = fetcher.fetch_manifest(&url, key, INSTALLED);
    manifest.await.unwrap().build_epoch
}

#[tokio::test]
async fn an_old_manifest_from_one_proxy_does_not_hide_a_new_version() {
    for old in [INSTALLED, INSTALLED - 1] {
        let (net, key) = releases(None, Some(old), Some(9)).await;
        let access = net.access(&["a.test", "b.test"]);
        let fetcher = net.fetcher(&access);
        let url = net.url("m.json");
        let manifest = fetcher.fetch_manifest(&url, &key, INSTALLED);
        assert_eq!(manifest.await.unwrap().build_epoch, 9);
        // 接着下文件也从给出新版的那条开始
        let asked = net.asked().len();
        let _ = download(&fetcher, net.url("blob"), &bytes(10), 0..10).await;
        assert_eq!(net.hosts()[asked], "b.test");
    }
}

#[tokio::test]
async fn a_new_version_or_an_answer_from_github_ends_the_check() {
    let (net, key) = releases(None, Some(9), Some(10)).await;
    assert_eq!(latest(&net, &key).await, 9);
    assert!(!net.hosts().contains(&"b.test".into()));

    let (net, key) = releases(Some(INSTALLED), Some(9), Some(9)).await;
    assert_eq!(latest(&net, &key).await, INSTALLED);
    assert_eq!(net.hosts(), ["github.com", "github.com"]);
}

#[tokio::test]
async fn without_a_newer_one_the_newest_manifest_is_the_answer() {
    let (net, key) = releases(None, Some(3), Some(INSTALLED)).await;
    assert_eq!(latest(&net, &key).await, INSTALLED);
    let (net, key) = releases(None, Some(INSTALLED), None).await;
    assert_eq!(latest(&net, &key).await, INSTALLED);
}

/// GitHub 一直不回应时，各代理都给旧清单；返回依次问了谁
async fn asked_while_github_is_silent(b: Option<u64>) -> Vec<String> {
    let old = signed_at(&generate_keypair().unwrap(), "1.0.5", INSTALLED);
    let key = old.key.clone();
    let net = FakeNet::start(move |asked| match asked.host.as_str() {
        "github.com" => Reply::Silent,
        "b.test" if b.is_none() => Reply::Hangup,
        _ => old.reply(asked),
    })
    .await;
    let mut fetcher = net.fetcher(&net.access(&["a.test", "b.test"]));
    fetcher.limits.direct_response = Duration::from_millis(50);
    fetcher.limits.small_file = Duration::from_millis(100);
    let url = net.url("m.json");
    let manifest = fetcher.fetch_manifest(&url, &key, INSTALLED);
    assert_eq!(manifest.await.unwrap().build_epoch, INSTALLED);
    net.hosts()
}

#[tokio::test]
async fn github_is_waited_for_again_only_when_a_single_proxy_says_there_is_nothing_new() {
    let hosts = asked_while_github_is_silent(None).await;
    let expected = ["github.com", "a.test", "a.test", "b.test", "github.com"];
    assert_eq!(hosts, expected);
    let hosts = asked_while_github_is_silent(Some(INSTALLED)).await;
    let expected = ["github.com", "a.test", "a.test", "b.test", "b.test"];
    assert_eq!(hosts, expected);
}
