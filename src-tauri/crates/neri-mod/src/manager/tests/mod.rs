//! 在真的引擎上跑模组。应用那一侧用 [`App`] 代替

mod accounts;
mod broker;
mod compatibility;
mod lifecycle;
mod start;

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::runtime::Handle;

use super::{Environment, HostRequest, ModHost, Mods, Vault};
use crate::net::HttpClients;
use crate::pack::ModPackage;
use crate::runtime::json::json as raw;
use crate::runtime::{CallError, Json, Pending};
use crate::sandbox::LocalLauncher;

/// 应用两次启动的时刻
pub(super) const STARTED_AT: i64 = 1_000_000;
pub(super) const REOPENED_AT: i64 = 2_000_000;

type Reply = Result<Value, CallError>;

/// 记下模组要应用做的每件事，按安排好的回答
#[derive(Default)]
pub(super) struct App {
    pub(super) asked: Mutex<Vec<(String, Value)>>,
    replies: Mutex<HashMap<String, VecDeque<Reply>>>,
    /// 这几件事一直不回答
    pub(super) silent: Mutex<BTreeSet<String>>,
}

impl App {
    pub(super) fn reply(&self, operation: &str, reply: Reply) {
        let mut replies = self.replies.lock();
        replies
            .entry(operation.to_owned())
            .or_default()
            .push_back(reply);
    }

    pub(super) fn asked(&self, operation: &str) -> Vec<Value> {
        let asked = self.asked.lock();
        let named = asked.iter().filter(|(known, _)| known == operation);
        named.map(|(_, input)| input.clone()).collect()
    }
}

impl ModHost for App {
    fn request(&self, request: HostRequest) -> Pending<Result<Json, CallError>> {
        let input = serde_json::from_str(request.input.get()).unwrap();
        self.asked.lock().push((request.operation.clone(), input));
        if self.silent.lock().contains(&request.operation) {
            return Box::pin(std::future::pending());
        }
        let mut replies = self.replies.lock();
        let planned = replies.get_mut(&request.operation);
        let reply = planned.and_then(VecDeque::pop_front);
        let reply = reply.unwrap_or(Ok(Value::Null)).map(|value| raw(&value));
        Box::pin(async move { reply })
    }

    fn changed(&self) {}
}

#[derive(Default)]
pub(super) struct Memory(pub(super) Mutex<HashMap<String, String>>);

impl Vault for Memory {
    fn read(&self, mod_id: &str) -> Result<Option<String>, CallError> {
        Ok(self.0.lock().get(mod_id).cloned())
    }

    fn write(&self, mod_id: &str, value: Option<&str>) -> Result<(), CallError> {
        match value {
            Some(value) => self.0.lock().insert(mod_id.to_owned(), value.to_owned()),
            None => self.0.lock().remove(mod_id),
        };
        Ok(())
    }
}

/// 不出这台机器，域名都解析不到
struct Offline;

impl HttpClients for Offline {
    fn client(&self, _local_allowed: bool) -> Result<reqwest::Client, String> {
        let builder = reqwest::Client::builder().no_proxy();
        builder
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| error.to_string())
    }
}

pub(super) struct World {
    pub(super) mods: Arc<Mods>,
    pub(super) app: Arc<App>,
    pub(super) vault: Arc<Memory>,
    pub(super) directory: TempDir,
}

fn open(directory: &Path, app: &Arc<App>, vault: &Arc<Memory>, started_at: i64) -> Arc<Mods> {
    let environment = Environment {
        directory: directory.to_owned(),
        app_version: "1.0.0".to_owned(),
        language: "zh".to_owned(),
        started_at,
        host: app.clone(),
        clients: Arc::new(Offline),
        vault: vault.clone(),
    };
    Mods::launched_by(environment, Arc::new(LocalLauncher), Handle::current())
}

impl World {
    pub(super) fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let (app, vault) = (Arc::<App>::default(), Arc::<Memory>::default());
        Self {
            mods: open(directory.path(), &app, &vault, STARTED_AT),
            app,
            vault,
            directory,
        }
    }

    /// 应用关掉以后重新打开
    pub(super) async fn reopen(&mut self) {
        self.mods.registry.save().unwrap();
        self.mods = open(self.directory.path(), &self.app, &self.vault, REOPENED_AT);
        self.mods.load("zh").await;
    }

    /// 装一个脚本，答应它要的全部权限
    pub(super) async fn install(&self, header: &str, body: &str) -> String {
        let script = format!("/**\n * @neri 1\n{header}\n */\n{body}");
        let lines: Vec<&str> = script.lines().map(str::trim).collect();
        self.install_package(ModPackage::of_script(&lines.join("\n")))
            .await
    }

    pub(super) async fn install_package(&self, package: ModPackage) -> String {
        let manifest = self.mods.inspect(&package).unwrap().manifest;
        let grants = manifest.permissions.iter().cloned().collect();
        let installed = self.mods.install(package, grants).await.unwrap();
        installed.id().to_owned()
    }

    pub(super) async fn call(&self, mod_id: &str, method: &str, value: Value) -> Reply {
        let limit = Duration::from_secs(10);
        let answer = self
            .mods
            .call(mod_id, method, &raw(&value), limit, true)
            .await?;
        Ok(serde_json::from_str(answer.get()).unwrap())
    }

    pub(super) async fn tap(&self, mod_id: &str, item: &str) -> Reply {
        let method = format!("menu.{item}");
        let song = json!({ "id": "1", "source": "netease", "title": "a", "artist": "b" });
        let input = raw(&json!({ "target": "song", "song": song }));
        let answer = self.mods.tapped(mod_id, &method, &input).await?;
        Ok(serde_json::from_str(answer.get()).unwrap())
    }

    pub(super) fn errors(&self, mod_id: &str) -> Vec<String> {
        let logs = self.mods.logs(mod_id).into_iter();
        let bad = logs.filter(|line| line.level == 'e' || line.level == 'w');
        bad.map(|line| line.message).collect()
    }
}
