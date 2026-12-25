//! 取回、检查和安装模组。只取内容，不执行，装不装由用户看过权限以后决定

use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use neri_mod::manifest::ManifestError;
use neri_mod::pack::{ModPackage, MAX_TOTAL_BYTES};
use neri_mod::{CallError, Preview};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::State;
use url::Url;

use super::{mods, permissions, ModResult, ModView};
use crate::state::AppState;

const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_REDIRECTS: usize = 5;

/// 用户正在看的那一份。装的必须就是他看过的，所以留在这里，不让界面再交一遍
static STAGED: Mutex<Option<(String, ModPackage)>> = Mutex::new(None);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", tag = "type", content = "value")]
pub enum Origin {
    Path(PathBuf),
    Url(String),
    Text(String),
}

/// 清单写错了的，`problem` 说明是哪一种，界面据此给出说法
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum LoadError {
    Rejected(ManifestError),
    Failed(CallError),
}

impl From<ManifestError> for LoadError {
    fn from(error: ManifestError) -> Self {
        Self::Rejected(error)
    }
}

impl From<CallError> for LoadError {
    fn from(error: CallError) -> Self {
        Self::Failed(error)
    }
}

fn failed(error: impl std::fmt::Display) -> LoadError {
    LoadError::Failed(CallError::new(error.to_string()))
}

fn too_large() -> LoadError {
    LoadError::Rejected(ManifestError {
        problem: neri_mod::manifest::ManifestProblem::PackageTooLarge,
        detail: String::new(),
    })
}

fn read_file(path: PathBuf) -> Result<Vec<u8>, LoadError> {
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).map_err(failed)?;
    file.take(MAX_TOTAL_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    if bytes.len() as u64 > MAX_TOTAL_BYTES {
        return Err(too_large());
    }
    Ok(bytes)
}

/// 跳转到明文地址时宁可失败，脚本在路上被换掉用户是看不出来的
async fn download(address: &str, state: &AppState) -> Result<Vec<u8>, LoadError> {
    let secure = |url: &Url| url.scheme() == "https";
    let url = Url::parse(address.trim()).ok().filter(secure);
    let url = url.ok_or_else(|| {
        let mut error = CallError::new("only https addresses are accepted");
        error.code = Some("insecure".into());
        LoadError::Failed(error)
    })?;
    let follow = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() > MAX_REDIRECTS {
            attempt.error("too many redirects")
        } else if attempt.url().scheme() == "https" {
            attempt.follow()
        } else {
            attempt.error("redirected to an address without https")
        }
    });
    let builder = reqwest::Client::builder()
        .user_agent(concat!("NeriPlayer-Desktop/", env!("CARGO_PKG_VERSION")))
        .timeout(TIMEOUT)
        .redirect(follow);
    let direct = state.network_route().prefers_direct();
    let client = neri_platform::api::network::configure(builder, direct).build();
    let request = client.map_err(failed)?.get(url).send().await;
    let mut response = request
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| failed(error.without_url()))?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        if (bytes.len() + chunk.len()) as u64 > MAX_TOTAL_BYTES {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// 读出来给用户看。留着等 `mod_install`，再读一份或者 `mod_discard` 时换掉
#[tauri::command]
pub async fn mod_inspect(origin: Origin, state: State<'_, AppState>) -> Result<Preview, LoadError> {
    let bytes = match origin {
        Origin::Path(path) => tokio::task::spawn_blocking(move || read_file(path))
            .await
            .map_err(failed)??,
        Origin::Url(address) => download(&address, &state).await?,
        Origin::Text(text) => text.into_bytes(),
    };
    let package = tokio::task::spawn_blocking(move || ModPackage::parse(&bytes))
        .await
        .map_err(failed)??;
    let preview = mods()?.inspect(&package)?;
    *STAGED.lock() = Some((preview.sha256.clone(), package));
    Ok(preview)
}

#[tauri::command]
pub fn mod_discard() {
    STAGED.lock().take();
}

/// 装上用户刚看过的那一份，`sha256` 用来确认界面上显示的就是它
#[tauri::command]
pub async fn mod_install(sha256: String, granted: Vec<String>) -> ModResult<ModView> {
    let staged = STAGED.lock().take_if(|(shown, _)| *shown == sha256);
    let (_, package) = staged.ok_or_else(|| CallError::new("nothing to install"))?;
    let installed = mods()?.install(package, permissions(granted)).await?;
    Ok(ModView::of(&installed))
}

/// 把装着的模组存成文件，扩展名由内容决定
#[tauri::command]
pub async fn mod_export_name(mod_id: String) -> ModResult<String> {
    Ok(mods()?.export(&mod_id).await?.0)
}

#[tauri::command]
pub async fn mod_export(mod_id: String, path: PathBuf) -> ModResult<()> {
    let (_, bytes) = mods()?.export(&mod_id).await?;
    let written = tokio::task::spawn_blocking(move || std::fs::write(path, bytes)).await;
    written
        .map_err(|error| CallError::new(error.to_string()))?
        .map_err(CallError::from)
}

#[tauri::command]
pub async fn mod_source(mod_id: String) -> ModResult<String> {
    mods()?.source(&mod_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_front_end_can_tell_a_wrong_header_from_a_failed_download() {
        let rejected = LoadError::Rejected(ModPackage::parse(b"PK\x03\x04").unwrap_err());
        let rejected = serde_json::to_value(rejected).unwrap();
        assert_eq!(rejected["problem"], "invalidArchive");
        let failed = serde_json::to_value(failed("HTTP 404")).unwrap();
        assert_eq!(failed, serde_json::json!({ "message": "HTTP 404" }));
    }

    #[test]
    fn a_file_that_is_too_large_is_not_read_to_the_end() {
        let file = tempfile::NamedTempFile::new().unwrap();
        file.as_file().set_len(MAX_TOTAL_BYTES + 10).unwrap();
        let error = read_file(file.path().to_owned()).unwrap_err();
        assert!(matches!(error, LoadError::Rejected(_)));
    }
}
