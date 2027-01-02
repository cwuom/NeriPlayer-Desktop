//! 模组系统接到桌面应用上：存放位置、联网、加密的登录信息，以及和主窗口之间的一问一答。
//! 规则都在 `neri-mod` 里，这里只提供它需要的东西

mod bridge;
mod network;
pub mod pictures;
mod vault;
pub mod web_login;

use std::sync::{Arc, OnceLock};

use neri_mod::{Environment, Mods};
use tauri::{AppHandle, Manager};

pub use bridge::Bridge;

const DIRECTORY: &str = "mods";
/// 界面还没说用哪种语言之前先按中文读，和上次写进来的一样时什么都不用做
const FALLBACK_LANGUAGE: &str = "zh";

pub struct ModService {
    pub mods: Arc<Mods>,
    pub bridge: Arc<Bridge>,
    language: tokio::sync::Mutex<bool>,
}

static SERVICE: OnceLock<ModService> = OnceLock::new();

/// 模组的目录找不到、起不来时为空，应用其余部分照常用
pub fn service() -> Option<&'static ModService> {
    SERVICE.get()
}

/// 启动时调用一次。没有装模组时只读一份索引，不会起隔离进程
pub fn start(app: &AppHandle) {
    let directory = match app.path().app_data_dir() {
        Ok(directory) => directory.join(DIRECTORY),
        Err(error) => {
            log::error!(target: "mods", "no place to keep mods: {error}");
            return;
        }
    };
    let program = match std::env::current_exe() {
        Ok(program) => program,
        Err(error) => {
            log::error!(target: "mods", "the app does not know where it is: {error}");
            return;
        }
    };
    let bridge = Arc::new(Bridge::new(app.clone()));
    let clients = Arc::new(network::Clients::new(app.clone()));
    let environment = Environment {
        directory,
        app_version: env!("CARGO_PKG_VERSION").to_owned(),
        language: FALLBACK_LANGUAGE.to_owned(),
        started_at: chrono::Utc::now().timestamp_millis(),
        host: bridge.clone(),
        clients: clients.clone(),
        vault: Arc::new(vault::SecretVault),
    };
    let handle = tauri::async_runtime::handle().inner().clone();
    let mods = Mods::new(environment, program, handle);
    clients.guard_media(&mods);
    let _ = SERVICE.set(ModService {
        mods,
        bridge,
        language: tokio::sync::Mutex::new(false),
    });
}

impl ModService {
    /// 界面说了语言以后才读取，自带模组和清单里的文字只需要按这种语言读一遍。
    /// 之后每次换语言都走这里
    pub async fn speak(&self, language: &str) {
        let mut loaded = self.language.lock().await;
        if !*loaded {
            self.mods.load(language).await;
            *loaded = true;
            return;
        }
        self.mods.set_language(language).await;
    }
}
