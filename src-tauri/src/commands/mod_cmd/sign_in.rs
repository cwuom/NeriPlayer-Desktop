//! 登录模组的音源。填的账号密码只从这里经过，交给模组自己去换会话

use std::collections::BTreeMap;

use neri_mod::{CallError, QrCode, QrState};
use tauri::AppHandle;

use super::{mods, parsed, ModResult};
use crate::mods::web_login;

/// `server_hosts` 是用户在表单里亲手填的服务器，填写就是允许这个模组访问它
#[tauri::command]
pub async fn mod_login(
    mod_id: String,
    values: BTreeMap<String, String>,
    server_hosts: Vec<String>,
) -> ModResult<String> {
    mods()?.login(&mod_id, &values, server_hosts).await
}

#[tauri::command]
pub async fn mod_login_qr(mod_id: String) -> ModResult<QrCode> {
    mods()?.start_qr(&mod_id).await
}

#[tauri::command]
pub async fn mod_login_check(mod_id: String, ticket: String) -> ModResult<QrState> {
    let ticket = parsed(ticket)?;
    mods()?.check_qr(&mod_id, &ticket).await
}

/// 打开登录网页一直等到登录好了。用户自己关掉窗口时返回空
#[tauri::command]
pub async fn mod_login_web(mod_id: String, app: AppHandle) -> ModResult<Option<String>> {
    let page = mods()?.web_login(&mod_id).ok_or_else(|| {
        let mut error = CallError::new("this mod may not open its sign-in page");
        error.code = Some("denied".into());
        error
    })?;
    let Some(answer) = web_login::open(&app, page).await? else {
        return Ok(None);
    };
    let name = mods()?
        .finish_web(&mod_id, &answer.cookies, &answer.url, answer.user_agent)
        .await?;
    Ok(Some(name))
}

/// 登录页没写登录好了是什么样的，由用户自己说
#[tauri::command]
pub fn mod_login_web_confirm() {
    web_login::confirm();
}

#[tauri::command]
pub async fn mod_logout(mod_id: String) -> ModResult<()> {
    mods()?.logout(&mod_id).await
}
