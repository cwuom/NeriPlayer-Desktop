//! 应用的启动怎么说给模组听，以及不列在详情里的页面

use std::time::Duration;

use serde_json::json;

use super::{World, REOPENED_AT, STARTED_AT};
use crate::manifest::ModContributions;

const HEADER: &str = "@id test.start\n@name Test\n@permission device.state\n@permission ui.menu";
const LISTENER: &str = r#"
neri.on('app.started', ({ startedAt }) => console.log(`started ${startedAt} ${startedAt === neri.app.startedAt}`))
neri.on('app.visible', () => console.log('visible'))
neri.menu({ id: 'at', title: 'At', onClick: () => neri.app.startedAt })"#;

impl World {
    fn said(&self, mod_id: &str) -> Vec<String> {
        let logs = self.mods.logs(mod_id).into_iter();
        logs.map(|line| line.message).collect()
    }

    /// 另发一个事件，等它到了再多留一会儿，不该来的也有时间露面
    async fn heard(&self, mod_id: &str) -> Vec<String> {
        self.mods
            .emit("app.visible", super::raw(&json!({ "visible": true })));
        for _ in 0..250 {
            let said = self.said(mod_id);
            if said.iter().any(|line| line == "visible") {
                tokio::time::sleep(Duration::from_millis(100)).await;
                return self.said(mod_id);
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the mod heard nothing: {:?}", self.said(mod_id));
    }
}

/// 脚本闲下来关掉又重新运行，时刻不变；应用重新打开才变
#[tokio::test(flavor = "multi_thread")]
async fn a_script_knows_when_the_app_was_started() {
    let mut world = World::new();
    let id = world.install(HEADER, LISTENER).await;
    assert_eq!(world.tap(&id, "at").await.unwrap(), json!(STARTED_AT));
    world.mods.runtime.stop(&id, "idle").await;
    assert!(!world.mods.is_active(&id));
    assert_eq!(world.tap(&id, "at").await.unwrap(), json!(STARTED_AT));
    world.reopen().await;
    assert_eq!(world.tap(&id, "at").await.unwrap(), json!(REOPENED_AT));
}

/// 页面收进托盘再打开会重建，那时会再报一遍
#[tokio::test(flavor = "multi_thread")]
async fn a_start_is_told_once() {
    let mut world = World::new();
    let id = world.install(HEADER, LISTENER).await;
    world.reopen().await;
    world.mods.report_start();
    let told = format!("started {REOPENED_AT} true");
    for _ in 0..250 {
        if world.said(&id).contains(&told) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    world.mods.report_start();
    assert_eq!(world.heard(&id).await, [told, "visible".to_owned()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn whoever_came_after_the_start_does_not_hear_of_it() {
    let mut world = World::new();
    let id = world.install(HEADER, LISTENER).await;
    world.mods.set_enabled(&id, false).await;
    world.reopen().await;
    world.mods.report_start();
    world.mods.set_enabled(&id, true).await;
    world.mods.report_start();
    assert_eq!(world.heard(&id).await, ["visible"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hidden_page_is_marked_and_still_opens() {
    let mut world = World::new();
    let body = r#"
neri.ui.page({ id: 'main', title: 'Main', load: () => [] })
neri.ui.page({ id: 'card', title: 'Card', hidden: true, load: () => ['inside'] })
neri.ui.page({ id: 'odd', title: 'Odd', hidden: 'yes', load: () => [] })"#;
    let header = "@id test.pages\n@name Test\n@permission ui.page";
    let id = world.install(header, body).await;
    world.reopen().await;
    let declared = world.mods.find(&id).unwrap().contributions.pages;
    let marks: Vec<(&str, bool)> = declared
        .iter()
        .map(|page| (page.id.as_str(), page.hidden))
        .collect();
    assert_eq!(marks, [("main", false), ("card", true), ("odd", false)]);
    let asked = json!({ "view": "1", "page": "card", "params": {}, "revision": 0 });
    let shown = world.call(&id, "page.load", asked).await.unwrap();
    assert!(shown.to_string().contains("inside"), "{shown}");
}

#[test]
fn a_page_stored_by_an_older_version_is_listed() {
    let stored = json!({ "pages": [{ "id": "main", "title": "Main" }] });
    let read: ModContributions = serde_json::from_value(stored).unwrap();
    assert!(!read.pages[0].hidden);
}
