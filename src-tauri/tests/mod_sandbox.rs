//! 用真的可执行文件起隔离进程，跑通一个模组：装上、启动、调用、向应用要东西、收走

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use neri_mod::json::json;
use neri_mod::pack::ModPackage;
use neri_mod::{CallError, Environment, HostRequest, HttpClients, Json, ModHost, Mods};
use neri_mod::{Pending, Vault};
use serde_json::{json as value, value::RawValue};

const SCRIPT: &str = r#"/**
 * @neri 1
 * @id com.example.sandbox
 * @name Sandbox
 * @permission ui.menu
 * @permission ui.toast
 */
neri.menu({
  id: 'hello',
  title: 'Hello',
  async onClick(song) {
    await neri.ui.toast(`${typeof process} ${typeof require} ${song.title}`)
  }
})
"#;

#[derive(Default)]
struct App(parking_lot::Mutex<Vec<(String, String)>>);

impl ModHost for App {
    fn request(&self, request: HostRequest) -> Pending<Result<Json, CallError>> {
        let input = request.input.get().to_owned();
        self.0.lock().push((request.operation, input));
        Box::pin(async { Ok(RawValue::NULL.to_owned()) })
    }

    fn changed(&self) {}
}

struct Nothing;

impl HttpClients for Nothing {
    fn client(&self, _local_allowed: bool) -> Result<reqwest::Client, String> {
        Err("offline".into())
    }
}

impl Vault for Nothing {
    fn read(&self, _mod_id: &str) -> Result<Option<String>, CallError> {
        Ok(None)
    }

    fn write(&self, _mod_id: &str, _value: Option<&str>) -> Result<(), CallError> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mod_runs_in_a_process_of_its_own() {
    let directory = tempfile::tempdir().unwrap();
    let app = Arc::new(App::default());
    let environment = Environment {
        directory: directory.path().to_owned(),
        app_version: "1.0.0".into(),
        language: "zh".into(),
        started_at: 1,
        host: app.clone(),
        clients: Arc::new(Nothing),
        vault: Arc::new(Nothing),
    };
    let program = PathBuf::from(env!("CARGO_BIN_EXE_neri-player-desktop"));
    let handle = tokio::runtime::Handle::current();
    let mods = Mods::new(environment, program, handle);
    let package = ModPackage::of_script(SCRIPT);
    let granted = BTreeSet::from(["ui.menu".to_owned(), "ui.toast".to_owned()]);
    let installed = mods.install(package, granted).await.unwrap();
    assert_eq!(installed.halt, None, "{}", installed.halt_message);
    assert_eq!(installed.contributions.menu[0].title, "Hello");

    let song = value!({ "id": "1", "source": "netease", "title": "歌" });
    let input = json(&value!({ "target": "song", "song": song }));
    let started = std::time::Instant::now();
    mods.tapped("com.example.sandbox", "menu.hello", &input)
        .await
        .unwrap();
    assert!(started.elapsed() < Duration::from_secs(20));
    let asked = app.0.lock().clone();
    let toast = asked.iter().find(|(operation, _)| operation == "ui.toast");
    let (_, message) = toast.expect("the mod asked for a toast");
    assert!(message.contains("undefined undefined 歌"), "{message}");
}
