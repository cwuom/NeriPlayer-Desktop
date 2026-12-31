use std::time::Duration;

use super::*;

const A: &str = "https://a.example/";
const B: &str = "https://b.example/gh/";

fn proxy(prefix: &str) -> GitHubProxy {
    GitHubProxy::parse(prefix).expect(prefix)
}

fn github() -> Url {
    Url::parse("https://github.com/o/r/releases/latest/download/x.json").unwrap()
}

fn access(prefixes: &[&str]) -> Arc<RouteAccess> {
    let access = Arc::<RouteAccess>::default();
    access.allow(prefixes.iter().map(|prefix| proxy(prefix)).collect());
    access
}

/// `direct` 或代理主机名；刚走通过的加 `+`，最后一条加 `*`
fn order(run: &RouteRun, url: &Url, purpose: Purpose) -> Vec<String> {
    run.legs(url, purpose)
        .map(|leg| {
            format!(
                "{}{}{}",
                leg.route.label(),
                if leg.proven { "+" } else { "" },
                if leg.last { "*" } else { "" }
            )
        })
        .collect()
}

fn leg(run: &RouteRun, label: &str) -> Leg {
    let mut legs = run.legs(&github(), Purpose::Files);
    let found = legs.find(|leg| leg.route.label() == label);
    found.expect(label)
}

fn conclude(prefixes: &[&str], failures: Vec<(&str, UpdateError)>, connected: bool) -> String {
    let access = access(prefixes);
    let run = access.start();
    let mut attempts = Attempts::new(&run);
    for (label, error) in failures {
        attempts.record(&leg(&run, label), error).unwrap();
    }
    attempts.conclude(|| connected).code().to_string()
}

fn network() -> UpdateError {
    UpdateError::Network("timed out".into())
}

#[test]
fn accepts_only_plain_https_prefixes_that_are_not_github() {
    for value in [A, B, "https://1.2.3.4:8443/"] {
        assert!(GitHubProxy::parse(value).is_some(), "{value}");
    }
    for value in [
        "",
        "a.example",
        "http://a.example/",
        "https://a.example/gh",
        "https://user@a.example/",
        "https://user:pass@a.example/",
        "https://a.example/?u=",
        "https://a.example/#x",
        "https://localhost/",
        "https://github.com/",
        "https://api.github.com/",
    ] {
        assert!(GitHubProxy::parse(value).is_none(), "{value}");
    }
}

#[test]
fn a_proxy_address_is_the_prefix_followed_by_the_whole_github_address() {
    let route = Route::Proxy(proxy(B));
    assert_eq!(
        route.address(&github()).unwrap().as_str(),
        "https://b.example/gh/https://github.com/o/r/releases/latest/download/x.json"
    );
    assert_eq!(Route::Direct.address(&github()).unwrap(), github());
}

#[test]
fn without_a_proxy_only_github_is_asked() {
    let run = access(&[]).start();
    assert_eq!(order(&run, &github(), Purpose::Manifest), ["direct*"]);
    assert_eq!(order(&run, &github(), Purpose::Files), ["direct*"]);
}

#[test]
fn github_is_asked_first_and_only_github_addresses_go_through_a_proxy() {
    let run = access(&[A, B]).start();
    let expected = ["direct", "a.example", "b.example*"];
    assert_eq!(order(&run, &github(), Purpose::Manifest), expected);
    assert_eq!(order(&run, &github(), Purpose::Files), expected);
    let elsewhere = Url::parse("https://example.com/x").unwrap();
    assert_eq!(order(&run, &elsewhere, Purpose::Files), ["direct*"]);
}

#[test]
fn the_route_that_worked_comes_first_until_it_fails() {
    let access = access(&[A, B]);
    let run = access.start();
    run.worked(&leg(&run, "b.example")).unwrap();
    let expected = ["b.example+", "direct", "a.example*"];
    assert_eq!(order(&run, &github(), Purpose::Files), expected);
    // 清单仍然先直连，代理里先试走通过的
    assert_eq!(
        order(&run, &github(), Purpose::Manifest),
        ["direct", "b.example+", "a.example*"]
    );
    // 下一次检查或下载接着用同一条线路
    assert_eq!(order(&access.start(), &github(), Purpose::Files), expected);

    let mut attempts = Attempts::new(&run);
    attempts.record(&leg(&run, "a.example"), network()).unwrap();
    assert_eq!(order(&run, &github(), Purpose::Files), expected);
    attempts.record(&leg(&run, "b.example"), network()).unwrap();
    assert_eq!(
        order(&run, &github(), Purpose::Files),
        ["direct", "a.example", "b.example*"]
    );
}

#[test]
fn a_direct_success_lets_files_start_directly() {
    let run = access(&[A]).start();
    run.worked(&leg(&run, "direct")).unwrap();
    assert_eq!(
        order(&run, &github(), Purpose::Files),
        ["direct+", "a.example*"]
    );
    // 清单不能因为上次直连通就一直干等
    assert_eq!(
        order(&run, &github(), Purpose::Manifest),
        ["direct", "a.example*"]
    );
}

#[test]
fn removing_a_proxy_stops_only_the_work_that_may_use_it() {
    let access = access(&[]);
    let direct_only = access.start();
    access.allow(vec![proxy(A)]);
    let first = access.start();
    assert!(!direct_only.cancel_flag().load(Ordering::Acquire));

    // 多允许一个不影响正在进行的
    access.allow(vec![proxy(A), proxy(B)]);
    let second = access.start();
    assert!(first.ensure_wanted().is_ok());

    first.worked(&leg(&first, "a.example")).unwrap();
    access.allow(vec![proxy(B)]);
    assert!(matches!(first.ensure_wanted(), Err(UpdateError::Cancelled)));
    assert!(matches!(
        second.ensure_wanted(),
        Err(UpdateError::Cancelled)
    ));
    assert!(direct_only.ensure_wanted().is_ok());

    // 被去掉的代理不再排在前面；停下的那次就算刚好取完，结果也作废，不能把它记回来
    let third = access.start();
    let expected = ["direct", "b.example*"];
    assert_eq!(order(&third, &github(), Purpose::Files), expected);
    let late = Leg {
        route: Route::Proxy(proxy(A)),
        proven: false,
        patient: false,
        last: false,
    };
    assert!(matches!(first.worked(&late), Err(UpdateError::Cancelled)));
    assert_eq!(order(&third, &github(), Purpose::Files), expected);
}

#[test]
fn work_that_was_stopped_reports_a_cancellation_instead_of_a_dead_route() {
    let access = access(&[A]);
    let run = access.start();
    let leg = leg(&run, "a.example");
    access.allow(Vec::new());
    let result = Attempts::new(&run).record(&leg, network());
    assert!(matches!(result, Err(UpdateError::Cancelled)));
}

#[test]
fn a_local_failure_is_not_retried_on_another_route() {
    let run = access(&[A]).start();
    let full = UpdateError::io("x", std::io::Error::from(std::io::ErrorKind::StorageFull));
    let result = Attempts::new(&run).record(&leg(&run, "direct"), full);
    assert_eq!(result.unwrap_err().code(), "diskFull");
}

#[test]
fn unreachable_routes_are_told_apart() {
    assert_eq!(conclude(&[], vec![("direct", network())], true), "network");
    assert_eq!(conclude(&[], vec![("direct", network())], false), "offline");
    let both = || vec![("direct", network()), ("a.example", network())];
    assert_eq!(conclude(&[A], both(), true), "proxyUnreachable");
    assert_eq!(conclude(&[A], both(), false), "offline");
    let clock = vec![
        ("direct", network()),
        ("a.example", UpdateError::Clock("expired".into())),
    ];
    assert_eq!(conclude(&[A], clock, true), "clock");
}

#[test]
fn what_github_answered_wins_over_routes_that_were_down() {
    let limited = || UpdateError::RateLimited("429".into());
    let missing = || UpdateError::Unavailable("404".into());
    for (answer, code) in [
        (limited(), "rateLimited"),
        (missing(), "unavailable"),
        (UpdateError::BadSignature, "signature"),
    ] {
        let failures = vec![("a.example", limited()), ("direct", answer)];
        assert_eq!(conclude(&[A], failures, true), code);
    }
    // 有答复就说明联网了，不看本机路由
    assert_eq!(
        conclude(&[], vec![("direct", missing())], false),
        "unavailable"
    );
}

#[test]
fn an_answer_from_a_proxy_counts_only_when_it_says_something_about_the_update() {
    let failures = |answer| vec![("direct", network()), ("a.example", answer)];
    let missing = UpdateError::Unavailable("404".into());
    assert_eq!(conclude(&[A], failures(missing), true), "proxyUnreachable");
    assert_eq!(
        conclude(&[A], failures(UpdateError::BadSignature), true),
        "signature"
    );
    let mixed = vec![
        ("direct", network()),
        ("a.example", UpdateError::BadSignature),
        ("b.example", UpdateError::RateLimited("429".into())),
    ];
    assert_eq!(conclude(&[A, B], mixed, true), "rateLimited");
}

#[test]
fn routes_given_up_too_early_come_back_and_the_fastest_slow_one_comes_first() {
    let slow = |seconds| UpdateError::TooSlow {
        reason: String::new(),
        needs: Some(Duration::from_secs(seconds)),
    };
    let silent = || UpdateError::TooSlow {
        reason: String::new(),
        needs: None,
    };
    let run = access(&[A, B]).start();
    let mut legs = run.legs(&github(), Purpose::Files);
    let mut seen = Vec::new();
    let mut failures = vec![slow(50), silent(), slow(90), slow(70)].into_iter();
    while let Some(leg) = legs.next() {
        seen.push((leg.route.label().to_string(), leg.patient, leg.last));
        let error = failures.next().unwrap_or_else(network);
        legs.come_back(&leg, &error);
    }
    let expected = [
        ("direct", false, false),
        ("a.example", false, false),
        ("b.example", false, false),
        // 没有回应的先再试一次，慢的还等着，所以仍然看速度
        ("a.example", true, false),
        ("direct", false, true),
        ("a.example", true, true),
        ("b.example", false, true),
    ];
    assert_eq!(
        seen,
        expected.map(|(label, patient, last)| (label.to_string(), patient, last))
    );
}
