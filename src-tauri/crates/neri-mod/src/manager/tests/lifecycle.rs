use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::json;

use super::World;
use crate::engine::Failure;
use crate::manifest::Permission;
use crate::pack::ModPackage;
use crate::runtime::json::json as raw;
use crate::runtime::RuntimeHost;
use crate::store::{bundled, ModHalt, LX_HOST};

const MENU: &str =
    "@id test.menu\n@name Test\n@version 1.0\n@permission ui.menu\n@permission storage";
const COUNTER: &str = r#"
neri.menu({ id: 'count', title: 'Count', async onClick() {
  const next = (await neri.storage.get('n') ?? 0) + 1
  await neri.storage.set('n', next)
  return next
} })"#;

fn script(header: &str, body: &str) -> ModPackage {
    ModPackage::of_script(&format!("/**\n@neri 1\n{header}\n*/\n{body}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mod_keeps_its_data_and_switch_across_restarts() {
    let mut world = World::new();
    world.mods.load("zh").await;
    let id = world.install(MENU, COUNTER).await;
    world.tap(&id, "count").await.unwrap();
    world.reopen().await;
    let known = world.mods.find(&id).unwrap();
    assert!(known.enabled);
    assert_eq!(known.contributions.menu[0].title, "Count");
    world.tap(&id, "count").await.unwrap();
    let stored = world.directory.path().join(&id).join("data.json");
    let stored = std::fs::read_to_string(stored).unwrap();
    assert_eq!(stored, r#"{"n":2}"#);
    assert_eq!(world.mods.storage_size(&id).await.unwrap(), stored.len());

    world.mods.uninstall(&id).await.unwrap();
    assert!(!world.directory.path().join(&id).exists());
    assert!(world.mods.find(&id).is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_likes_are_already_shared_is_kept_beside_the_mod() {
    let world = World::new();
    let id = world.install(MENU, COUNTER).await;
    assert_eq!(world.mods.likes(&id).await.unwrap(), None);
    let book = r#"{"account":"a","shared":["1"]}"#;
    let kept = world.mods.keep_likes(&id, raw(&json!({"shared": ["1"]})));
    kept.await.unwrap();
    assert_eq!(
        world.mods.likes(&id).await.unwrap().as_deref(),
        Some(r#"{"shared":["1"]}"#)
    );

    world.mods.uninstall(&id).await.unwrap();
    let late = serde_json::value::RawValue::from_string(book.to_owned()).unwrap();
    world.mods.keep_likes(&id, late).await.unwrap();
    assert!(!world.directory.path().join(&id).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn updates_keep_grants_and_only_ask_for_new_ones() {
    let world = World::new();
    let id = world.install(MENU, COUNTER).await;
    world.mods.set_granted(&id, Permission::Storage, false);

    let same = world
        .mods
        .inspect(&script(MENU, "neri.on('player.track', () => {})"));
    let same = same.unwrap();
    assert!(!same.needs_consent && !same.unchanged);
    assert_eq!(same.installed_version.as_deref(), Some("1.0"));

    let wider = format!("{MENU}\n@permission player.read\n@permission ui.toast");
    let package = script(&wider, COUNTER);
    let preview = world.mods.inspect(&package).unwrap();
    assert!(preview.needs_consent);
    assert_eq!(preview.new_permissions.len(), 2);
    // 用户收回过的不会因为更新又给回去，这次没勾选的也不给
    let grants = BTreeSet::from(["storage".to_owned(), "player.read".to_owned()]);
    let updated = world.mods.install(package, grants).await.unwrap();
    let granted: Vec<&str> = updated.grants.iter().map(String::as_str).collect();
    assert_eq!(granted, ["player.read", "ui.menu"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_that_fails_to_start_is_turned_off_and_can_be_replaced() {
    let world = World::new();
    let id = world.install(MENU, "neri.menu({ id: 'x' })\nnope()").await;
    let known = world.mods.find(&id).unwrap();
    assert_eq!(known.halt, Some(ModHalt::Faulty));
    assert!(!known.halt_news && !known.running());
    let error = world.tap(&id, "x").await.unwrap_err();
    assert!(!error.message.is_empty());

    world.install(MENU, COUNTER).await;
    let known = world.mods.find(&id).unwrap();
    assert!(known.running());
}

#[tokio::test(flavor = "multi_thread")]
async fn repeated_faults_halt_the_mod_and_turning_it_on_again_forgives() {
    let world = World::new();
    let id = world.install(MENU, COUNTER).await;
    for _ in 0..5 {
        world.mods.on_fault(&id, Failure::Script, "a plain mistake");
    }
    assert!(world.mods.find(&id).unwrap().running());
    for _ in 0..3 {
        world.mods.on_fault(&id, Failure::Interrupted, "too slow");
    }
    let known = world.mods.find(&id).unwrap();
    assert!(!known.running() && known.halt_news);
    world.mods.halts_seen();
    assert!(!world.mods.find(&id).unwrap().halt_news);
    world.mods.set_enabled(&id, true).await;
    assert!(world.mods.find(&id).unwrap().running());
    world.mods.disable_all().await;
    assert!(!world.mods.find(&id).unwrap().enabled);
}

#[tokio::test(flavor = "multi_thread")]
async fn outsiders_cannot_take_the_place_of_a_bundled_mod() {
    let world = World::new();
    world.mods.load("zh").await;
    let imposter = script("@id neri.lx\n@name LX", "");
    assert!(world.mods.inspect(&imposter).is_err());
    assert!(world.mods.uninstall(bundled::FESTIVAL).await.is_err());
    assert!(world.mods.find(bundled::FESTIVAL).unwrap().enabled);
    assert!(world.mods.find(LX_HOST).unwrap().enabled);
}

#[tokio::test(flavor = "multi_thread")]
async fn bundled_mods_follow_the_language_and_keep_the_users_choice() {
    let mut world = World::new();
    world.mods.load("zh").await;
    let chinese = world.mods.find(bundled::FESTIVAL).unwrap().manifest.name;
    world.mods.set_enabled(bundled::FESTIVAL, false).await;
    world.mods.set_language("en").await;
    let known = world.mods.find(bundled::FESTIVAL).unwrap();
    assert_ne!(known.manifest.name, chinese);
    world.reopen().await;
    let known = world.mods.find(bundled::FESTIVAL).unwrap();
    assert_eq!(known.manifest.name, chinese);
    assert!(!known.enabled);
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_reach_the_running_script() {
    let world = World::new();
    let header = "@id test.settings\n@name Test\n@permission ui.menu\n@setting {\"key\":\"loud\",\"type\":\"switch\",\"default\":false,\"title\":\"Loud\"}\n@setting {\"key\":\"go\",\"type\":\"button\",\"title\":\"Go\"}";
    let id = world
        .install(
            header,
            r#"
neri.settings.onChange(() => {})
neri.settings.onClick('go', () => console.log('pressed ' + neri.settings.get('loud')))
"#,
        )
        .await;
    let settings = world.mods.settings(&id).await.unwrap();
    assert_eq!(settings.get(), r#"{"loud":false}"#);
    world
        .mods
        .set_setting(&id, "loud", raw(&true))
        .await
        .unwrap();
    assert!(world.mods.set_setting(&id, "go", raw(&true)).await.is_err());
    world.mods.press_setting(&id, "go").await.unwrap();
    let logs = world.mods.logs(&id);
    assert_eq!(logs.last().unwrap().message, "pressed true");
    assert_eq!(world.mods.find(&id).unwrap().settings_revision, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn calls_need_the_matching_permission() {
    let world = World::new();
    let header = "@id test.hooks\n@name Test\n@permission ui.menu\n@permission search.modify";
    let body = "neri.hook('search.query', ({ query }) => ({ query: query + '!' }))\nneri.menu({ id: 'a', title: 'A', onClick: () => { throw new Error('boom') } })";
    let id = world.install(header, body).await;
    let asked = json!({ "query": "x" });
    let answer = world.call(&id, "search.query", asked.clone()).await;
    assert_eq!(answer.unwrap(), json!({ "query": "x!" }));
    world.mods.set_granted(&id, Permission::SearchModify, false);
    assert!(world.call(&id, "search.query", asked).await.is_err());
    assert!(world.call(&id, "whatever", json!(null)).await.is_err());
    // 出错的地方写进日志给作者看
    assert!(world.tap(&id, "a").await.is_err());
    let error = world.errors(&id).pop().unwrap();
    assert!(error.contains("menu.a failed: boom"), "{error}");
    assert!(error.contains("mod.js:"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn exported_mods_install_again() {
    let world = World::new();
    let id = world.install(MENU, COUNTER).await;
    let (name, bytes) = world.mods.export(&id).await.unwrap();
    assert_eq!(name, "test.menu-1.0.js");
    let preview = world.mods.inspect(&ModPackage::parse(&bytes).unwrap());
    assert!(preview.unwrap().unchanged);
}

#[tokio::test(flavor = "multi_thread")]
async fn syntax_can_be_checked_without_running() {
    let world = World::new();
    let good = world.mods.check_syntax(script(MENU, COUNTER)).await;
    assert_eq!(good, None);
    let bad = world.mods.check_syntax(script(MENU, "let = = 1")).await;
    assert!(bad.unwrap().contains("mod.js:"));
}

/// 排队等着启动的工夫里，它因为反复出错被停用了
#[tokio::test(flavor = "multi_thread")]
async fn whoever_was_queued_does_not_start_a_mod_that_was_turned_off_meanwhile() {
    let world = World::new();
    let id = world.install(MENU, COUNTER).await;
    world.mods.runtime.stop(&id, "idle").await;
    let (release, held) = std::sync::mpsc::channel::<()>();
    let (begin, begun) = tokio::sync::oneshot::channel();
    let runtime = world.mods.runtime.clone();
    let other = tokio::spawn(async move {
        let change = move || {
            let _ = begin.send(());
            Ok(held.recv().is_ok())
        };
        runtime.replace("test.other", change).await
    });
    begun.await.unwrap();
    let call = world.tap(&id, "count");
    tokio::pin!(call);
    let early = tokio::time::timeout(Duration::from_millis(50), &mut call).await;
    assert!(early.is_err());
    for _ in 0..3 {
        world.mods.on_fault(&id, Failure::Interrupted, "too slow");
    }
    release.send(()).unwrap();
    assert!(other.await.unwrap().unwrap());
    assert_eq!(call.await.unwrap_err().message, "mod is not running");
    assert!(!world.mods.is_active(&id));
}

/// 刚打开又马上关掉，不是脚本的错
#[tokio::test(flavor = "multi_thread")]
async fn turning_a_mod_off_before_it_started_is_not_a_fault() {
    let world = World::new();
    let id = world.install(MENU, COUNTER).await;
    world.mods.set_enabled(&id, false).await;
    world.mods.try_out(&id).await;
    let known = world.mods.find(&id).unwrap();
    assert_eq!((known.enabled, known.halt), (false, None));
    assert!(!world.mods.is_active(&id));
}
