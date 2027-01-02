//! 应用叫模组做事：音源的方法、钩子、菜单、按钮、页面和事件

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use serde_json::value::RawValue;

use super::Mods;
use crate::manifest::{hook_permission, Permission};
use crate::runtime::json::json;
use crate::runtime::{codes, CallError, Caller, Json};
use crate::store::InstalledMod;

/// 模组可能要等用户在弹窗里选，所以给足时间
const ACTION_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const MAX_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// 叫模组做这件事要它有什么权限。外层为空表示没有这种事，内层为空表示不需要权限
fn permission_of(method: &str) -> Option<Option<Permission>> {
    if let Some(permission) = hook_permission(method) {
        return Some(Some(permission));
    }
    let (area, _) = method.split_once('.')?;
    Some(match area {
        "source" if method.starts_with("source.log") => Some(Permission::Account),
        "source" | "lx" => Some(Permission::Source),
        "menu" => Some(Permission::Menu),
        "page" => Some(Permission::Page),
        "bar" => Some(Permission::Bar),
        "gesture" => Some(Permission::Gesture),
        "audio" => Some(Permission::AudioRead),
        "server" => Some(Permission::Server),
        "button" | "task" => None,
        _ => return None,
    })
}

fn subscribes(installed: &InstalledMod, hook: &str, permission: Permission) -> bool {
    let declared = &installed.contributions;
    let mut named = declared.events.iter().chain(&declared.hooks);
    installed.running() && installed.is_granted(permission) && named.any(|name| name == hook)
}

impl Mods {
    fn allowed(&self, mod_id: &str, method: &str) -> Result<InstalledMod, CallError> {
        let installed = self.registry.running(mod_id)?;
        let permission = permission_of(method)
            .ok_or_else(|| CallError::new(format!("unknown method: {method}")))?;
        match permission.filter(|permission| !installed.is_granted(*permission)) {
            Some(permission) => Err(CallError::denied(permission)),
            None => Ok(installed),
        }
    }

    /// 界面上有人在等结果时 `waiting` 为真，这时缺的权限可以问他。取播放地址、钩子这类后台的事不是
    pub async fn call(
        &self,
        mod_id: &str,
        method: &str,
        value: &RawValue,
        timeout: Duration,
        waiting: bool,
    ) -> Result<Json, CallError> {
        self.allowed(mod_id, method)?;
        let caller = waiting.then(Caller::waiting);
        self.answer(mod_id, method, value, timeout.min(MAX_TIMEOUT), caller)
            .await
    }

    /// 用户点了模组的菜单项、按钮，或者它页面里的东西
    pub async fn tapped(
        &self,
        mod_id: &str,
        method: &str,
        value: &RawValue,
    ) -> Result<Json, CallError> {
        self.allowed(mod_id, method)?;
        let _tap = self.attention.tap(mod_id);
        let caller = Some(Caller::tapped());
        self.answer(mod_id, method, value, ACTION_TIMEOUT, caller)
            .await
    }

    /// 用户在等的事没做成时，界面上只有一句话，原因和出错的行数写进日志给作者看。
    /// 后台的事由各处自己记
    pub(super) async fn answer(
        &self,
        mod_id: &str,
        method: &str,
        value: &RawValue,
        timeout: Duration,
        caller: Option<Arc<Caller>>,
    ) -> Result<Json, CallError> {
        let waited = caller.is_some();
        let result = self
            .runtime
            .invoke(mod_id, method, value, timeout, caller)
            .await;
        if let Err(error) = &result {
            if waited && !error.is(codes::DECLINED) {
                let message = format!("{method} failed: {error}{}", error.place());
                self.logs.append(mod_id, 'e', &message);
            }
        }
        result
    }

    /// 通知订阅了的模组，不等它们处理
    pub fn emit(&self, hook: &str, value: Json) {
        let Some(permission) = hook_permission(hook) else {
            return;
        };
        for known in self.registry.all().iter() {
            if !subscribes(known, hook, permission) {
                continue;
            }
            let Ok(mods) = self.me() else { return };
            let (id, hook, value) = (known.id().to_owned(), hook.to_owned(), value.clone());
            self.handle.spawn(async move {
                if let Err(error) = mods.runtime.emit(&id, &hook, &value).await {
                    let message = format!("{hook} failed: {error}{}", error.place());
                    mods.logs.append(&id, 'w', &message);
                }
            });
        }
    }

    /// 应用用起来了。每次启动只说一回，这以后才装上或打开的模组不算赶上了这次启动
    pub fn report_start(&self) {
        if !self.start_told.swap(true, Ordering::Relaxed) {
            let started = serde_json::json!({ "startedAt": self.started_at });
            self.emit("app.started", json(&started));
        }
    }

    /// 只告诉一个模组，它没在运行就算了
    pub fn tell(&self, mod_id: &str, name: &str, value: &RawValue) {
        if self.allowed(mod_id, name).is_ok() {
            self.runtime.emit_if_running(mod_id, name, value);
        }
    }

    /// 界面关掉了这个模组开着的窗口或页面，它还没做完的请求一起收走
    pub fn abandon(&self, mod_id: &str) {
        self.attention.stop(mod_id, None);
        self.runtime.cancel_requests(mod_id);
    }
}
