//! 模组请求进入应用的唯一入口。
//!
//! 每次都重新读取当前授权，不缓存结论：用户关掉一项权限后，下一次请求立即被拒绝。
//! 隔离进程发来的任何内容都不可信，包括它声称的权限

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::Notify;

use super::{HostRequest, Mods};
use crate::broker::{Burst, Consent, Count, Gate, Questions, Quota, Rule, Wish};
use crate::manifest::Permission;
use crate::net::{fetch, NetworkScope};
use crate::pack::{clean, extension};
use crate::runtime::json::{is_null, json, null, read, Fields};
use crate::runtime::{codes, CallError, Caller, Json};
use crate::store::InstalledMod;
use crate::transforms::encode_base64;

const MAX_STORAGE_CHARS: usize = 1024 * 1024;
/// 送进隔离进程的一条消息最多 8 MB，汉字和 base64 都要留出余量
const MAX_ASSET_BYTES: usize = 4 * 1024 * 1024;
const MAX_SOUND_BYTES: usize = 1024 * 1024;
const SOUNDS: [&str; 7] = ["ogg", "opus", "mp3", "m4a", "aac", "wav", "flac"];
const MAX_SNACKBARS: u32 = 4;
/// 太久没有更新的进度窗口自己收走
const PROGRESS_QUIET: Duration = Duration::from_secs(60);
const PROGRESS_CHECK: Duration = Duration::from_millis(500);
/// 隔一会儿才回答。脚本等到回答才发下一次，这期间改了很多次也只送最后一次
const PROGRESS_PACE: Duration = Duration::from_millis(80);

/// 每个模组各算各的，一个停不下来的脚本不会连累别的模组，也不会让平台把用户的账号当成机器人
pub(super) struct Quotas {
    snackbars: Quota,
    lookups: Quota,
    changes: Quota,
    platform: Quota,
    history: Quota,
    sounds: Burst,
}

impl Default for Quotas {
    fn default() -> Self {
        Self {
            snackbars: Quota::new(120, "snackbars"),
            lookups: Quota::new(6_000, "lookups"),
            changes: Quota::new(4_000, "changes"),
            platform: Quota::new(600, "platform reads"),
            history: Quota::new(1_200, "history reads"),
            sounds: Burst::new(Duration::from_secs(10), 10),
        }
    }
}

impl Quotas {
    fn take(&self, mod_id: &str, count: Count) -> Result<(), CallError> {
        match count {
            Count::Snackbars => self.snackbars.take(mod_id, 1),
            Count::Lookups(cost) => self.lookups.take(mod_id, cost),
            Count::Changes(cost) => self.changes.take(mod_id, cost),
            Count::PlatformReads => self.platform.take(mod_id, 1),
            Count::HistoryReads => self.history.take(mod_id, 1),
        }
    }
}

/// 开着的进度窗口，一个模组只有一个，再开一个就换掉前一个
#[derive(Default)]
pub(super) struct ProgressBoard(pub(super) Mutex<HashMap<String, Arc<Shown>>>);

pub(super) struct Shown {
    /// 脚本给这一次起的编号，旧的那次晚到的更新不能写进新的窗口
    handle: Value,
    touched: Mutex<Instant>,
    replaced: Notify,
}

#[derive(Deserialize)]
struct KeyInput {
    key: String,
    #[serde(default)]
    value: Option<Json>,
}

#[derive(Deserialize)]
struct PathInput {
    path: String,
    #[serde(default)]
    volume: Option<f64>,
}

#[derive(Deserialize)]
struct PortInput {
    port: u16,
}

#[derive(Deserialize)]
struct WishInput {
    #[serde(default, alias = "key")]
    id: String,
    #[serde(default)]
    reason: Option<String>,
}

type Answer = Result<Json, CallError>;

/// 在这里就能做完的请求要什么权限
fn own_permission(operation: &str) -> Option<Option<Permission>> {
    Some(match operation {
        "http.fetch" => Some(Permission::Network),
        "storage.get" | "storage.set" | "storage.remove" | "storage.keys" => {
            Some(Permission::Storage)
        }
        "account.session" | "account.state" | "account.save" | "account.update"
        | "account.expire" => Some(Permission::Account),
        "ui.sound" => Some(Permission::Sound),
        "ui.vibrate" => Some(Permission::Vibrate),
        "ui.progress" | "ui.progress.update" => Some(Permission::Dialog),
        "audio.set" => Some(Permission::AudioEffects),
        "server.address" | "server.push" => Some(Permission::Server),
        "assets.text"
        | "assets.bytes"
        | "permissions.state"
        | "permissions.request"
        | "settings.request"
        | "ui.haptics"
        | "audio.state" => None,
        _ => return None,
    })
}

impl Mods {
    pub(super) async fn serve(
        &self,
        mod_id: &str,
        operation: &str,
        input: Json,
        caller: Option<Arc<Caller>>,
    ) -> Answer {
        let caller = caller.as_deref();
        if let Some(permission) = own_permission(operation) {
            let installed = self.permitted(mod_id, permission, caller).await?;
            return self.serve_here(&installed, operation, input, caller).await;
        }
        let seen: Value = serde_json::from_str(input.get()).unwrap_or_default();
        let rule = crate::broker::rule(operation, &seen)
            .ok_or_else(|| CallError::new(format!("unknown operation: {operation}")))?;
        let installed = self.permitted(mod_id, rule.permission, caller).await?;
        self.serve_in_app(&installed, operation, input, &rule, caller)
            .await
    }

    /// 有这项权限的模组。用户答应以后要重新读一次，等他回答的工夫里模组可能更新过或停用了
    async fn permitted(
        &self,
        mod_id: &str,
        permission: Option<Permission>,
        caller: Option<&Caller>,
    ) -> Result<InstalledMod, CallError> {
        let mut installed = self.registry.running(mod_id)?;
        let Some(permission) = permission else {
            return Ok(installed);
        };
        if !installed.is_granted(permission) {
            let wish = Wish::Permission(permission);
            if self.agree(mod_id, &wish, "", caller).await {
                if caller.is_some_and(Caller::has_left) {
                    return Err("nobody is waiting for this any more".into());
                }
                installed = self.registry.running(mod_id)?;
            }
        }
        if installed.is_granted(permission) {
            Ok(installed)
        } else {
            Err(CallError::denied(permission))
        }
    }

    async fn is_on(&self, mod_id: &str, wish: &Wish) -> bool {
        let Some(installed) = self.registry.find(mod_id) else {
            return false;
        };
        match wish {
            Wish::Permission(permission) => installed.is_granted(*permission),
            Wish::Option(key) => {
                self.setting_values(&installed).get(key).map(|v| v.get()) == Some("true")
            }
        }
    }

    /// 返回这一项现在是不是开着。不该问的时候不问，直接是 false
    async fn agree(
        &self,
        mod_id: &str,
        wish: &Wish,
        reason: &str,
        caller: Option<&Caller>,
    ) -> bool {
        let Some(caller) = caller else {
            return self.is_on(mod_id, wish).await;
        };
        let _turn = self.questions.turn().await;
        // 排队的工夫里，前一个回答可能已经把它打开了，也可能让用户不耐烦了
        if self.is_on(mod_id, wish).await {
            return true;
        }
        let Some(installed) = self.registry.find(mod_id) else {
            return false;
        };
        if !self.questions.may_ask(&installed, wish, caller) {
            return false;
        }
        let question = Questions::describe(&installed, wish, reason);
        let answer = self.ask_app(&installed, "app.consent", question).await;
        let consent = answer.ok().as_ref().and_then(Consent::read);
        let Some(consent) = consent else {
            self.questions.forget(mod_id, wish);
            return false;
        };
        let message = format!("asked for {}: {consent:?}", wish.key()).to_lowercase();
        self.logs.append(mod_id, 'i', &message);
        if consent != Consent::Allow {
            self.registry.change(mod_id, |known| {
                Questions::refuse(known, wish, consent, caller);
            });
            return false;
        }
        match wish {
            Wish::Permission(permission) => self.set_granted(mod_id, *permission, true),
            Wish::Option(key) => {
                if let Err(error) = self.set_setting(mod_id, key, json(&true)).await {
                    self.logs.append(mod_id, 'e', &error.message);
                }
            }
        }
        self.is_on(mod_id, wish).await
    }

    async fn ask_app(&self, installed: &InstalledMod, operation: &str, input: Json) -> Answer {
        self.host
            .request(HostRequest {
                mod_id: installed.id().to_owned(),
                mod_name: installed.manifest.name.clone(),
                operation: operation.to_owned(),
                input,
            })
            .await
    }

    /// 要用到界面、播放器和歌单的，交给应用做
    async fn serve_in_app(
        &self,
        installed: &InstalledMod,
        operation: &str,
        input: Json,
        rule: &Rule,
        caller: Option<&Caller>,
    ) -> Answer {
        let id = installed.id();
        if operation == "library.save" && !installed.is_granted(Permission::PlatformRead) {
            // 收藏歌单要连歌一起记下来，等于读了一遍平台上的内容
            let seen: Value = serde_json::from_str(input.get()).unwrap_or_default();
            if seen["kind"] != "artist" {
                let message =
                    "saving playlists and albums reads their songs and also needs platform.read";
                return Err(CallError::denied_because(Permission::PlatformRead, message));
            }
        }
        if rule.gate == Gate::Tapped {
            self.attention.require(id)?;
        }
        if let Some(count) = rule.count {
            self.quotas.take(id, count)?;
        }
        let answer = match rule.gate {
            Gate::Asks { holds } => {
                let question = async {
                    let answer = self.ask_app(installed, operation, input).await?;
                    // 用户关掉了窗口，或者看了网址以后没有打开
                    let refused = is_null(&answer) && operation == "ui.dialog"
                        || operation == "ui.open" && answer.get() == "false";
                    Ok((!refused).then_some(answer))
                };
                let answered = self.attention.ask(id, caller, holds, question).await?;
                Ok(answered.unwrap_or_else(|| {
                    if operation == "ui.open" {
                        json(&false)
                    } else {
                        null()
                    }
                }))
            }
            _ if operation == "ui.snackbar" => self.snackbar(installed, input).await,
            _ => self.ask_app(installed, operation, input).await,
        };
        if answer
            .as_ref()
            .is_err_and(|error| error.is(codes::DECLINED))
        {
            self.attention.stop(id, caller);
        }
        answer
    }

    /// 一条一条地显示，排着队的也有上限
    async fn snackbar(&self, installed: &InstalledMod, input: Json) -> Answer {
        struct Place<'a>(&'a Mods, &'a str);
        impl Drop for Place<'_> {
            fn drop(&mut self) {
                if let Some(waiting) = self.0.snackbars.lock().get_mut(self.1) {
                    *waiting -= 1;
                }
            }
        }
        let id = installed.id();
        let waiting = {
            let mut all = self.snackbars.lock();
            let waiting = all.entry(id.to_owned()).or_default();
            *waiting += 1;
            *waiting
        };
        let _place = Place(self, id);
        if waiting > MAX_SNACKBARS {
            return Err(CallError::new(format!(
                "{MAX_SNACKBARS} snackbars of this mod are already waiting"
            )));
        }
        let end = self.ask_app(installed, "ui.snackbar", input).await?;
        // 点了按钮就算刚用过这个模组，接下来可以打开页面或者弹窗
        if end.get() == "\"action\"" {
            drop(self.attention.tap(id));
        }
        Ok(end)
    }

    async fn serve_here(
        &self,
        installed: &InstalledMod,
        operation: &str,
        input: Json,
        caller: Option<&Caller>,
    ) -> Answer {
        let id = installed.id().to_owned();
        match operation {
            "http.fetch" => fetch(&*self.clients, &NetworkScope::of(installed), &input).await,
            "storage.get" => {
                let wanted: KeyInput = read(&input)?;
                self.read_data(id, move |stored| stored.get(&wanted.key))
                    .await
            }
            "storage.set" => {
                let wanted: KeyInput = read(&input)?;
                self.change_data(id, move |stored| {
                    stored.set(wanted.key, wanted.value.unwrap_or_else(null));
                    let size = json(&*stored).get().chars().count();
                    if size > MAX_STORAGE_CHARS {
                        return Err("storage is full".into());
                    }
                    Ok(())
                })
                .await?;
                Ok(null())
            }
            "storage.remove" => {
                let wanted: KeyInput = read(&input)?;
                self.change_data(id, move |stored| {
                    stored.remove(&wanted.key);
                    Ok(())
                })
                .await?;
                Ok(null())
            }
            "storage.keys" => {
                self.offload(move |mods| {
                    let _turn = mods.data_writes.lock();
                    let stored: Fields = mods.store.read_data(&id, crate::store::ModFile::Data);
                    let keys: Vec<&String> = stored.0.iter().map(|(key, _)| key).collect();
                    Ok(json(&keys))
                })
                .await
            }
            "assets.text" => {
                let bytes = self.asset(&id, &read::<PathInput>(&input)?.path).await?;
                Ok(json(&String::from_utf8_lossy(&bytes)))
            }
            "assets.bytes" => {
                let bytes = self.asset(&id, &read::<PathInput>(&input)?.path).await?;
                Ok(json(&encode_base64(&bytes)))
            }
            "ui.sound" => self.sound(installed, read(&input)?).await,
            // 电脑不会震。脚本问得出来，真要震也不算出错
            "ui.vibrate" => Ok(json(&false)),
            "ui.haptics" => Ok(json(
                &json!({ "on": false, "strength": false, "curve": false, "tuned": [] }),
            )),
            "audio.set" => Ok(null()),
            "audio.state" => Ok(json(&json!({
                "active": false, "reason": "unavailable", "cpu": 0, "reduction": 0, "nodes": [],
            }))),
            // 电脑上不替模组开端口，没有人连着
            "server.address" => Ok(json(&json!({
                "port": read::<PortInput>(&input)?.port, "open": false, "local": null, "lan": null, "problem": "failed",
            }))),
            "server.push" => Ok(json(&0)),
            "ui.progress" => self.progress(installed, input, caller).await,
            "ui.progress.update" => self.update_progress(installed, input).await,
            "permissions.state" | "permissions.request" | "settings.request" => {
                self.wish(installed, operation, read(&input)?, caller).await
            }
            _ => self.account_operation(installed, operation, &input).await,
        }
    }

    /// 模组提前问一项权限或选项。只能问清单里写过的
    async fn wish(
        &self,
        installed: &InstalledMod,
        operation: &str,
        input: WishInput,
        caller: Option<&Caller>,
    ) -> Answer {
        let id = &input.id;
        let is_option = operation == "settings.request";
        let key = if is_option {
            format!("setting:{id}")
        } else {
            id.clone()
        };
        let wish = Wish::find(installed, &key)
            .filter(|wish| is_option == matches!(wish, Wish::Option(_)))
            .ok_or_else(|| {
                CallError::new(if is_option {
                    format!("there is no switch {id} in the header")
                } else {
                    format!("add @permission {id} to the header first")
                })
            })?;
        if operation == "permissions.state" {
            let state = if self.is_on(installed.id(), &wish).await {
                "granted"
            } else if installed.muted.contains(&key) {
                "blocked"
            } else {
                "denied"
            };
            return Ok(json(state));
        }
        let reason = input.reason.unwrap_or_default();
        let agreed = self.agree(installed.id(), &wish, &reason, caller).await;
        Ok(json(&agreed))
    }

    async fn asset(&self, mod_id: &str, given: &str) -> Result<Vec<u8>, CallError> {
        let path = clean(given).to_owned();
        let bytes = self
            .file(mod_id, &path)
            .await?
            .ok_or_else(|| CallError::new(format!("there is no file '{path}' in this mod")))?;
        if bytes.len() > MAX_ASSET_BYTES {
            let limit = MAX_ASSET_BYTES / 1024 / 1024;
            return Err(CallError::new(format!(
                "'{path}' is too large to read at once, at most {limit} MB"
            )));
        }
        Ok(bytes)
    }

    /// 播放包里的短提示音。只能放自己带来的文件，也不能一直响个不停
    async fn sound(&self, installed: &InstalledMod, input: PathInput) -> Answer {
        let path = clean(&input.path).to_owned();
        let volume = input.volume.unwrap_or(1.0);
        if !(0.0..=1.0).contains(&volume) {
            return Err("the volume must be between 0 and 1".into());
        }
        let kind = extension(&path);
        if !SOUNDS.contains(&kind.as_str()) {
            let known = SOUNDS.join(", ");
            return Err(CallError::new(format!(
                "'{path}' is not a sound, use {known}"
            )));
        }
        if !self.quotas.sounds.spend(installed.id()) {
            return Ok(json(&false));
        }
        let bytes = self.asset(installed.id(), &path).await?;
        if bytes.len() > MAX_SOUND_BYTES {
            let limit = MAX_SOUND_BYTES / 1024;
            return Err(CallError::new(format!(
                "'{path}' is too large for a short sound, at most {limit} KB"
            )));
        }
        let sound = json!({ "kind": kind, "data": encode_base64(&bytes), "volume": volume });
        self.ask_app(installed, "ui.sound", json(&sound)).await
    }

    /// 进度窗口。这个请求没有结束，窗口就一直在。脚本撤回请求、模组停下、用户点的那次动作做完，
    /// 或者太久没有更新，它都会自己收走，模组没法把窗口留在屏幕上
    async fn progress(
        &self,
        installed: &InstalledMod,
        input: Json,
        caller: Option<&Caller>,
    ) -> Answer {
        struct Open<'a>(&'a ProgressBoard, &'a str, Arc<Shown>);
        impl Drop for Open<'_> {
            fn drop(&mut self) {
                let mut open = self.0 .0.lock();
                if open
                    .get(self.1)
                    .is_some_and(|shown| Arc::ptr_eq(shown, &self.2))
                {
                    open.remove(self.1);
                }
            }
        }
        let id = installed.id();
        self.attention.require(id)?;
        if !self.attention.is_running(id) {
            return Err("a progress dialog only stays while a tapped action runs, so return or await the work in the function that was tapped".into());
        }
        let shown = Arc::new(Shown {
            handle: handle_of(&input),
            touched: Mutex::new(Instant::now()),
            replaced: Notify::new(),
        });
        let previous = self.progress.0.lock().insert(id.to_owned(), shown.clone());
        if let Some(previous) = previous {
            previous.replaced.notify_one();
        }
        let _open = Open(&self.progress, id, shown.clone());
        let ended = async {
            while self.attention.is_running(id) && shown.touched.lock().elapsed() < PROGRESS_QUIET {
                let replaced = shown.replaced.notified();
                if tokio::time::timeout(PROGRESS_CHECK, replaced).await.is_ok() {
                    return;
                }
            }
        };
        let cancelled = tokio::select! {
            answer = self.ask_app(installed, "ui.progress", input) => answer.map(|_| true)?,
            () = ended => false,
        };
        if cancelled {
            self.attention.stop(id, caller);
        }
        Ok(json(if cancelled { "cancelled" } else { "closed" }))
    }

    async fn update_progress(&self, installed: &InstalledMod, input: Json) -> Answer {
        let shown = self.progress.0.lock().get(installed.id()).cloned();
        let shown = shown.filter(|shown| shown.handle == handle_of(&input));
        if let Some(shown) = &shown {
            *shown.touched.lock() = Instant::now();
            self.ask_app(installed, "ui.progress.update", input).await?;
        }
        tokio::time::sleep(PROGRESS_PACE).await;
        Ok(json(&shown.is_some()))
    }
}

fn handle_of(input: &Json) -> Value {
    let input: Value = serde_json::from_str(input.get()).unwrap_or_default();
    input["handle"].clone()
}
