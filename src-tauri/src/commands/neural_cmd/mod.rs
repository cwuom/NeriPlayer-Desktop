//! 设备端推理的命令：模型的下载、导入与删除，以及卡拉 OK、歌词逐字对齐
//!
//! 模型放在应用数据目录，由用户主动下载；推理运行库随安装包分发

mod audio_copy;
mod karaoke;
mod metered;
mod word_alignment;
pub use karaoke::*;
pub use word_alignment::*;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use neri_neural::assets::{
    self, vocal_model, InstallFailure, ModelFile, VocalTier, ALIGN_FILES, VOCAL_MODELS,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};

use crate::state::AppState;
use neri_common::error::{AppError, AppResult};

/// 应用数据目录下放模型的子目录
pub(crate) const MODEL_DIR: &str = "models";
/// 进度最多这么久报一次
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);
/// 删除时等推理线程放开文件，最多等这么久
const RELEASE_TIMEOUT: Duration = Duration::from_secs(4);

/// 一起下载、一起删除的一组模型文件
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ModelPackage {
    VocalStandard,
    VocalUltra,
    LyricAlignment,
}

impl ModelPackage {
    const ALL: [Self; 3] = [Self::VocalStandard, Self::VocalUltra, Self::LyricAlignment];

    fn files(self) -> &'static [ModelFile] {
        match self {
            Self::VocalStandard => std::slice::from_ref(&vocal_model(VocalTier::Standard).file),
            Self::VocalUltra => std::slice::from_ref(&vocal_model(VocalTier::Ultra).file),
            Self::LyricAlignment => &ALIGN_FILES,
        }
    }

    fn is_installed(self, directory: &Path) -> bool {
        self.files().iter().all(|file| file.is_installed(directory))
    }

    fn size(self) -> u64 {
        self.files().iter().map(|file| file.size).sum()
    }

    fn memory_mb(self) -> Option<u32> {
        match self {
            Self::VocalStandard => Some(vocal_model(VocalTier::Standard).memory_mb),
            Self::VocalUltra => Some(vocal_model(VocalTier::Ultra).memory_mb),
            Self::LyricAlignment => None,
        }
    }
}

#[derive(Default)]
pub struct NeuralState {
    /// 正在下载、导入或删除的模型，值是取消标志
    installs: Mutex<HashMap<ModelPackage, Arc<AtomicBool>>>,
    alignment: AlignmentState,
}

/// 下载、导入、删除期间占住位置，结束或中途丢弃时放开
struct InstallSlot<'a> {
    state: &'a NeuralState,
    package: ModelPackage,
    cancelled: Arc<AtomicBool>,
}

impl NeuralState {
    fn begin_install(&self, package: ModelPackage) -> Option<InstallSlot<'_>> {
        let mut installs = self.installs.lock();
        if installs.contains_key(&package) {
            return None;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        installs.insert(package, Arc::clone(&cancelled));
        Some(InstallSlot {
            state: self,
            package,
            cancelled,
        })
    }
}

impl Drop for InstallSlot<'_> {
    fn drop(&mut self) {
        self.state.installs.lock().remove(&self.package);
    }
}

pub(crate) fn model_directory(app: &AppHandle) -> AppResult<PathBuf> {
    app.path()
        .app_data_dir()
        .map(|directory| directory.join(MODEL_DIR))
        .map_err(|error| AppError::Other(error.to_string()))
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> AppResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| AppError::Other(error.to_string()))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    package: ModelPackage,
    installed: bool,
    downloading: bool,
    size_bytes: u64,
    /// 已经占用的空间；没装好时是上次没下完的部分
    stored_bytes: u64,
    /// 运行时大约占用的内存
    memory_mb: Option<u32>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NeuralSupport {
    /// 这个安装包带着推理运行库
    available: bool,
    models: Vec<ModelInfo>,
}

/// 两个功能能不能用、各个模型装好没有
#[tauri::command]
pub async fn get_neural_support(
    app: AppHandle,
    neural: State<'_, NeuralState>,
) -> AppResult<NeuralSupport> {
    let directory = model_directory(&app)?;
    let (available, installed) = blocking(move || {
        let installed = ModelPackage::ALL.map(|package| {
            let stored = assets::stored_bytes(package.files(), &directory);
            (package.is_installed(&directory), stored)
        });
        (neri_neural::runtime::is_bundled(), installed)
    })
    .await?;
    let installs = neural.installs.lock();
    let models = ModelPackage::ALL
        .into_iter()
        .zip(installed)
        .map(|(package, (installed, stored_bytes))| ModelInfo {
            package,
            installed,
            downloading: installs.contains_key(&package),
            size_bytes: package.size(),
            stored_bytes,
            memory_mb: package.memory_mb(),
        })
        .collect();
    Ok(NeuralSupport { available, models })
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallProgress {
    done_bytes: u64,
    total_bytes: u64,
}

/// 不带任何平台 Cookie；`direct` 为真时不走代理
fn download_client(direct: bool) -> Result<reqwest::Client, InstallFailure> {
    let builder = reqwest::Client::builder()
        .user_agent(concat!("NeriPlayer-Desktop/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15));
    neri_platform::api::network::configure(builder, direct)
        .build()
        .map_err(|error| {
            log::warn!(target: "neural", "download client unavailable: {error}");
            InstallFailure::Network
        })
}

/// 先按当前代理设置下载，连不上再直连一次；已经下好的部分接着用
async fn download_package(
    package: ModelPackage,
    directory: &Path,
    cancelled: &AtomicBool,
    progress: impl Fn(u64, u64),
) -> Result<(), InstallFailure> {
    let mut result = Ok(());
    for direct in [false, true] {
        let client = download_client(direct)?;
        result = assets::download(&client, package.files(), directory, cancelled, &progress).await;
        if result != Err(InstallFailure::Network) {
            break;
        }
    }
    result
}

#[derive(Debug, Serialize)]
#[serde(tag = "status", content = "reason", rename_all = "camelCase")]
pub enum InstallOutcome {
    Installed,
    Failed(InstallFailure),
    /// 同一组已经在下载
    Busy,
}

impl From<Result<(), InstallFailure>> for InstallOutcome {
    fn from(result: Result<(), InstallFailure>) -> Self {
        match result {
            Ok(()) => Self::Installed,
            Err(reason) => Self::Failed(reason),
        }
    }
}

#[tauri::command]
pub async fn install_neural_model(
    package: ModelPackage,
    on_progress: Channel<InstallProgress>,
    app: AppHandle,
    state: State<'_, AppState>,
    neural: State<'_, NeuralState>,
) -> AppResult<InstallOutcome> {
    let Some(slot) = neural.begin_install(package) else {
        return Ok(InstallOutcome::Busy);
    };
    let directory = model_directory(&app)?;
    let reported = Mutex::new(None::<std::time::Instant>);
    let result = download_package(package, &directory, &slot.cancelled, |done, total| {
        let mut reported = reported.lock();
        if done == total || reported.is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL) {
            *reported = Some(std::time::Instant::now());
            let _ = on_progress.send(InstallProgress {
                done_bytes: done,
                total_bytes: total,
            });
        }
    })
    .await;
    refresh_vocal_models(&state, directory).await?;
    if let Err(reason) = result {
        log::warn!(target: "neural", "{package:?} not installed: {reason}");
    }
    Ok(result.into())
}

#[tauri::command]
pub fn cancel_neural_install(package: ModelPackage, neural: State<'_, NeuralState>) {
    if let Some(cancelled) = neural.installs.lock().get(&package) {
        cancelled.store(true, Ordering::Release);
    }
}

/// 从用户选的文件安装，连不上 GitHub 时用；认内容不认文件名，一次可以选多个
#[tauri::command]
pub async fn import_neural_models(
    paths: Vec<PathBuf>,
    app: AppHandle,
    state: State<'_, AppState>,
    neural: State<'_, NeuralState>,
) -> AppResult<InstallOutcome> {
    // 正在下载的那一组也在写同名的临时文件，不能同时导入
    let slots: Vec<_> = ModelPackage::ALL
        .into_iter()
        .filter_map(|package| neural.begin_install(package))
        .collect();
    let known: Vec<ModelFile> = slots
        .iter()
        .flat_map(|slot| slot.package.files().iter().copied())
        .collect();
    let directory = model_directory(&app)?;
    let target = directory.clone();
    let result = blocking(move || assets::import(&paths, &known, &target).map(|_| ())).await?;
    refresh_vocal_models(&state, directory).await?;
    if result == Err(InstallFailure::Unrecognized) && slots.len() < ModelPackage::ALL.len() {
        return Ok(InstallOutcome::Busy);
    }
    Ok(result.into())
}

#[tauri::command]
pub async fn remove_neural_model(
    package: ModelPackage,
    app: AppHandle,
    state: State<'_, AppState>,
    neural: State<'_, NeuralState>,
) -> AppResult<()> {
    let Some(_slot) = neural.begin_install(package) else {
        return Err(AppError::Other("the model is being installed".into()));
    };
    if package == ModelPackage::LyricAlignment {
        neural.alignment.stop();
    } else {
        state.karaoke.configure(|setup| {
            setup
                .installed
                .retain(|(tier, _)| vocal_model(*tier).file.name != package.files()[0].name);
        });
    }
    let directory = model_directory(&app)?;
    let removed = blocking({
        let directory = directory.clone();
        move || remove_when_released(package.files(), &directory)
    })
    .await?;
    // 没删掉的文件还能用，推理线程那边也要接着能用
    refresh_vocal_models(&state, directory).await?;
    removed.map_err(|error| AppError::Other(error.to_string()))
}

/// 推理线程可能还占着文件，Windows 上要等它放开才删得掉
fn remove_when_released(files: &[ModelFile], directory: &Path) -> std::io::Result<()> {
    const RETRY: Duration = Duration::from_millis(100);
    let started = std::time::Instant::now();
    loop {
        match assets::remove(files, directory) {
            Err(_) if started.elapsed() < RELEASE_TIMEOUT => std::thread::sleep(RETRY),
            result => return result,
        }
    }
}

/// 装好的人声分离模型变了，告诉推理线程
async fn refresh_vocal_models(state: &AppState, directory: PathBuf) -> AppResult<()> {
    let installed = blocking(move || installed_vocal_models(&directory)).await?;
    state.karaoke.configure(|setup| setup.installed = installed);
    Ok(())
}

fn installed_vocal_models(directory: &Path) -> Vec<(VocalTier, PathBuf)> {
    VOCAL_MODELS
        .iter()
        .filter(|model| model.file.is_installed(directory))
        .map(|model| (model.tier, model.file.path_in(directory)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_is_installed_once_at_a_time() {
        let state = NeuralState::default();
        let slot = state.begin_install(ModelPackage::VocalStandard).unwrap();
        assert!(state.begin_install(ModelPackage::VocalStandard).is_none());
        assert!(state.begin_install(ModelPackage::LyricAlignment).is_some());
        drop(slot);
        assert!(state.begin_install(ModelPackage::VocalStandard).is_some());
    }

    #[test]
    fn packages_need_every_file() {
        let directory = tempfile::tempdir().unwrap();
        for package in ModelPackage::ALL {
            assert!(!package.is_installed(directory.path()));
        }
        assert!(installed_vocal_models(directory.path()).is_empty());
        let file = &vocal_model(VocalTier::Standard).file;
        std::fs::File::create(file.path_in(directory.path()))
            .unwrap()
            .set_len(file.size)
            .unwrap();
        assert!(ModelPackage::VocalStandard.is_installed(directory.path()));
        assert!(!ModelPackage::VocalUltra.is_installed(directory.path()));
        let installed = installed_vocal_models(directory.path());
        assert_eq!(installed.len(), 1);
        assert_eq!(installed[0].0, VocalTier::Standard);
        remove_when_released(ModelPackage::VocalStandard.files(), directory.path()).unwrap();
        assert!(!ModelPackage::VocalStandard.is_installed(directory.path()));
    }

    #[test]
    fn outcomes_reach_the_interface_with_a_reason() {
        let json = |outcome: InstallOutcome| serde_json::to_value(outcome).unwrap();
        assert_eq!(
            json(Err(InstallFailure::NotPublished).into()),
            serde_json::json!({ "status": "failed", "reason": "notPublished" })
        );
        assert_eq!(
            json(Ok(()).into()),
            serde_json::json!({ "status": "installed" })
        );
        assert_eq!(
            serde_json::to_value(ModelPackage::LyricAlignment).unwrap(),
            "lyricAlignment"
        );
    }
}
