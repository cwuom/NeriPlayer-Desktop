//! 通过本机 mDNSResponder 注册后再浏览到自己：验证 FFI 签名、TXT 与地址解析整条链路
#![cfg(target_os = "macos")]

use std::sync::mpsc;
use std::time::Duration;

use neri_dnssd::{BrowseEvent, Browser, Registration};

#[test]
fn browses_a_service_registered_through_the_system_daemon() {
    let regtype = "_neritest._tcp";
    let instance = format!("neri-dnssd-test-{}", std::process::id());
    let registration = Registration::new(
        &instance,
        regtype,
        45_678,
        &[("room", "r-1"), ("version", "9")],
    )
    .expect("register");
    let (tx, rx) = mpsc::channel();
    let browser = Browser::start(regtype, move |event| {
        let _ = tx.send(event);
    })
    .expect("browse");

    let resolved = loop {
        match rx
            .recv_timeout(Duration::from_secs(10))
            .expect("service resolved in time")
        {
            BrowseEvent::Resolved(service) if service.instance == instance => break service,
            _ => continue,
        }
    };
    assert_eq!(resolved.port, 45_678);
    assert_eq!(resolved.txt.get("room").map(String::as_str), Some("r-1"));
    assert_eq!(resolved.txt.get("version").map(String::as_str), Some("9"));
    assert!(resolved.addresses.iter().all(|ip| ip.is_ipv4()));
    assert!(!resolved.addresses.is_empty());

    drop(registration);
    let removed = loop {
        match rx
            .recv_timeout(Duration::from_secs(10))
            .expect("service removed in time")
        {
            BrowseEvent::Removed(name) if name == instance => break name,
            _ => continue,
        }
    };
    assert_eq!(removed, instance);
    drop(browser);
}
