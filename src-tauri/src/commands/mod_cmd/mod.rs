//! 模组的管理和调用
//!
//! 和模组来回的内容一律是 JSON 文字，中间不拆开重写：对象里键的先后和很大的数字都不会变

mod calls;
mod lx;
mod scripts;
mod sign_in;

use std::collections::BTreeSet;

use neri_mod::manifest::Permission;
use neri_mod::{CallError, InstalledMod, LogLine, LxMode, Mods};
use serde::Serialize;
use serde_json::value::RawValue;

pub use calls::*;
pub use lx::*;
pub use scripts::*;
pub use sign_in::*;

use crate::mods::{service, ModService};

type ModResult<T> = Result<T, CallError>;

fn system() -> ModResult<&'static ModService> {
    service().ok_or_else(|| CallError::new("mods are not available"))
}

fn mods() -> ModResult<&'static Mods> {
    Ok(&system()?.mods)
}

fn parsed(text: String) -> ModResult<Box<RawValue>> {
    RawValue::from_string(text).map_err(|error| CallError::new(format!("invalid json: {error}")))
}

/// 界面看到的一个模组。`running`、`allowed` 已经算上它所属的总开关
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModView {
    #[serde(flatten)]
    installed: InstalledMod,
    running: bool,
    allowed: Vec<&'static str>,
    settings_revision: u32,
}

impl ModView {
    fn of(installed: &InstalledMod) -> Self {
        let granted = |permission: &&Permission| installed.is_granted(**permission);
        Self {
            running: installed.running(),
            allowed: Permission::ALL
                .iter()
                .filter(granted)
                .map(|permission| permission.id())
                .collect(),
            settings_revision: installed.settings_revision,
            installed: installed.clone(),
        }
    }
}

fn views(mods: &Mods) -> Vec<ModView> {
    mods.all().iter().map(ModView::of).collect()
}

/// 界面装好监听以后先调用它，返回全部模组。`language` 是界面语言标签
#[tauri::command]
pub async fn mod_connect(language: String) -> ModResult<Vec<ModView>> {
    let system = system()?;
    system.speak(&language).await;
    system.bridge.connect();
    Ok(views(&system.mods))
}

#[tauri::command]
pub async fn mod_set_language(language: String) -> ModResult<()> {
    system()?.speak(&language).await;
    Ok(())
}

#[tauri::command]
pub fn mod_list() -> ModResult<Vec<ModView>> {
    Ok(views(mods()?))
}

#[tauri::command]
pub async fn mod_set_enabled(mod_id: String, enabled: bool) -> ModResult<()> {
    mods()?.set_enabled(&mod_id, enabled).await;
    Ok(())
}

/// 界面起不来时的退路：全部关掉
#[tauri::command]
pub async fn mod_disable_all() -> ModResult<()> {
    mods()?.disable_all().await;
    Ok(())
}

#[tauri::command]
pub fn mod_set_granted(mod_id: String, permission: String, granted: bool) -> ModResult<()> {
    let permission = Permission::find(&permission)
        .ok_or_else(|| CallError::new(format!("unknown permission: {permission}")))?;
    mods()?.set_granted(&mod_id, permission, granted);
    Ok(())
}

/// 撤销“不再提示”
#[tauri::command]
pub fn mod_ask_again(mod_id: String, key: String) -> ModResult<()> {
    mods()?.ask_again(&mod_id, &key);
    Ok(())
}

#[tauri::command]
pub fn mod_set_lx_mode(mode: LxMode) -> ModResult<()> {
    mods()?.set_lx_mode(mode);
    Ok(())
}

#[tauri::command]
pub fn mod_set_quality(mod_id: String, download: bool, level: Option<String>) -> ModResult<()> {
    mods()?.set_quality(&mod_id, download, level);
    Ok(())
}

/// 收藏（`likes`）和播放记录（`plays`）要不要告诉这个平台
#[tauri::command]
pub fn mod_set_synced(mod_id: String, sync: String, on: bool) -> ModResult<()> {
    mods()?.set_synced(&mod_id, &sync, on);
    Ok(())
}

/// 收藏同步到哪里了，还没有同步过时是 null
#[tauri::command]
pub async fn mod_likes(mod_id: String) -> ModResult<Option<String>> {
    mods()?.likes(&mod_id).await
}

#[tauri::command]
pub async fn mod_keep_likes(mod_id: String, book: String) -> ModResult<()> {
    mods()?.keep_likes(&mod_id, parsed(book)?).await
}

/// 首页交给哪个模组，空着是要回应用自己的首页
#[tauri::command]
pub fn mod_choose_home(mod_id: Option<String>) -> ModResult<()> {
    mods()?.choose_home(mod_id.as_deref());
    Ok(())
}

/// 用户看过“模组被停用”的说明了
#[tauri::command]
pub fn mod_halts_seen() -> ModResult<()> {
    mods()?.halts_seen();
    Ok(())
}

#[tauri::command]
pub async fn mod_uninstall(mod_id: String) -> ModResult<()> {
    mods()?.uninstall(&mod_id).await
}

#[tauri::command]
pub async fn mod_settings(mod_id: String) -> ModResult<String> {
    let settings = mods()?.settings(&mod_id).await?;
    Ok(settings.get().to_owned())
}

#[tauri::command]
pub async fn mod_set_setting(mod_id: String, key: String, value: String) -> ModResult<()> {
    let value = parsed(value)?;
    mods()?.set_setting(&mod_id, &key, value).await
}

#[tauri::command]
pub async fn mod_press_setting(mod_id: String, key: String) -> ModResult<()> {
    mods()?.press_setting(&mod_id, &key).await
}

#[tauri::command]
pub async fn mod_storage_size(mod_id: String) -> ModResult<usize> {
    mods()?.storage_size(&mod_id).await
}

#[tauri::command]
pub async fn mod_clear_storage(mod_id: String) -> ModResult<()> {
    mods()?.clear_storage(&mod_id).await
}

#[tauri::command]
pub fn mod_logs(mod_id: String) -> ModResult<Vec<LogLine>> {
    Ok(mods()?.logs(&mod_id))
}

#[tauri::command]
pub fn mod_clear_logs(mod_id: String) -> ModResult<()> {
    mods()?.clear_logs(&mod_id);
    Ok(())
}

/// 界面替模组做的事出了错，写进它自己的日志，作者看得到
#[tauri::command]
pub fn mod_report(mod_id: String, level: char, message: String) -> ModResult<()> {
    mods()?.report(&mod_id, level, &message);
    Ok(())
}

fn permissions(ids: Vec<String>) -> BTreeSet<String> {
    let known = |id: &String| Permission::find(id).is_some();
    ids.into_iter().filter(known).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_permissions_are_kept() {
        let ids = vec!["network".into(), "files".into()];
        assert_eq!(permissions(ids), BTreeSet::from(["network".to_owned()]));
    }

    #[test]
    fn a_mod_is_described_in_the_words_of_the_front_end() {
        let mut installed = InstalledMod::default();
        installed.manifest.id = "a.b".into();
        installed.enabled = true;
        installed.manifest.permissions = vec!["storage".into()];
        installed.grants.insert("storage".into());
        installed.grants.insert("network".into());
        let view = serde_json::to_value(ModView::of(&installed)).unwrap();
        assert_eq!(view["manifest"]["id"], "a.b");
        assert_eq!(view["running"], true);
        assert_eq!(view["allowed"], serde_json::json!(["storage"]));
        assert_eq!(view["settingsRevision"], 0);
    }
}
