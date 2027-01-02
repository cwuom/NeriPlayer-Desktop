//! 模组系统对应用其余部分的唯一门面

mod accounts;
mod boot;
mod broker;
mod calls;
mod install;
mod logs;
mod settings;
mod tasks;
#[cfg(test)]
mod tests;
mod web_login;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Weak};
use std::time::Duration;

use parking_lot::{Mutex, RwLock};
use tokio::runtime::Handle;

pub use accounts::{QrCode, QrState, Vault};
use broker::Quotas;
pub use install::Preview;
pub use logs::LogLine;
use logs::{Faults, Logs};
use tasks::Tasks;
pub use web_login::WebLogin;

use crate::broker::{Attention, Questions};
use crate::engine::Failure;
use crate::isolate::IsolateBoot;
use crate::manifest::{ModContributions, Permission};
use crate::net::HttpClients;
use crate::runtime::json::Json;
use crate::runtime::{blocking, CallError, Caller, Pending, Runtime, RuntimeHost};
use crate::sandbox::{Launcher, ProcessLauncher};
use crate::store::{
    InstalledMod, LxMode, ModHalt, ModList, ModStore, ModUpdateNotice, Registry, LX_HOST,
};

const IDLE: Duration = Duration::from_secs(2 * 60);
const BUSY_IDLE: Duration = Duration::from_secs(10 * 60);

/// 模组交给界面做的一件事。权限、次数和用户是不是刚点过都已经核对过
pub struct HostRequest {
    pub mod_id: String,
    pub mod_name: String,
    pub operation: String,
    pub input: Json,
}

/// 应用的其余部分。返回的东西被丢掉时，还没做完的要停下来，窗口也要收走
pub trait ModHost: Send + Sync {
    fn request(&self, request: HostRequest) -> Pending<Result<Json, CallError>>;
    /// 模组的列表、状态或授权变了
    fn changed(&self);
}

pub struct Environment {
    pub directory: PathBuf,
    pub app_version: String,
    /// 界面语言标签
    pub language: String,
    /// 应用这次启动的时刻，毫秒。模组拿它和存下来的比，就知道应用是不是重新打开过
    pub started_at: i64,
    pub host: Arc<dyn ModHost>,
    pub clients: Arc<dyn HttpClients>,
    pub vault: Arc<dyn Vault>,
}

pub struct Mods {
    app_version: String,
    language: RwLock<String>,
    started_at: i64,
    /// 这次启动已经告诉过模组了
    start_told: AtomicBool,
    host: Arc<dyn ModHost>,
    clients: Arc<dyn HttpClients>,
    vault: Arc<dyn Vault>,
    handle: Handle,
    store: Arc<ModStore>,
    registry: Arc<Registry>,
    runtime: Arc<Runtime>,
    attention: Arc<Attention>,
    questions: Questions,
    quotas: Quotas,
    logs: Logs,
    faults: Faults,
    tasks: Tasks,
    /// 设置的读改写和随后的通知一次只做一件
    setting_writes: tokio::sync::Mutex<()>,
    /// 模组自己存的东西，读改写必须是一个整体
    data_writes: Mutex<()>,
    account_writes: tokio::sync::Mutex<()>,
    sign_ins: tokio::sync::Mutex<()>,
    /// 正在放的和接着要放的歌是谁的、正开着谁的页面，它们不能因为闲置被关掉
    busy: RwLock<HashSet<String>>,
    progress: broker::ProgressBoard,
    snackbars: Mutex<HashMap<String, u32>>,
    me: Weak<Mods>,
}

impl Mods {
    /// 用应用自己的可执行文件启动隔离进程
    pub fn new(environment: Environment, program: PathBuf, handle: Handle) -> Arc<Self> {
        Self::launched_by(environment, Arc::new(ProcessLauncher::new(program)), handle)
    }

    pub(crate) fn launched_by(
        environment: Environment,
        launcher: Arc<dyn Launcher>,
        handle: Handle,
    ) -> Arc<Self> {
        let store = Arc::new(ModStore::new(environment.directory));
        let host = environment.host.clone();
        let registry = Registry::new(store.clone(), &handle, move || host.changed());
        Arc::new_cyclic(|me: &Weak<Mods>| {
            let runtime_host: Weak<dyn RuntimeHost> = me.clone();
            Self {
                app_version: environment.app_version,
                language: RwLock::new(environment.language),
                started_at: environment.started_at,
                start_told: AtomicBool::new(false),
                host: environment.host,
                clients: environment.clients,
                vault: environment.vault,
                runtime: Runtime::new(handle.clone(), launcher, runtime_host),
                handle,
                store,
                registry,
                attention: Arc::default(),
                questions: Questions::default(),
                quotas: Quotas::default(),
                logs: Logs::default(),
                faults: Faults::default(),
                tasks: Tasks::default(),
                setting_writes: tokio::sync::Mutex::default(),
                data_writes: Mutex::default(),
                account_writes: tokio::sync::Mutex::default(),
                sign_ins: tokio::sync::Mutex::default(),
                busy: RwLock::default(),
                progress: broker::ProgressBoard::default(),
                snackbars: Mutex::default(),
                me: me.clone(),
            }
        })
    }

    pub fn all(&self) -> ModList {
        self.registry.all()
    }

    pub fn find(&self, mod_id: &str) -> Option<InstalledMod> {
        self.registry.find(mod_id)
    }

    pub fn logs(&self, mod_id: &str) -> Vec<LogLine> {
        self.logs.of(mod_id)
    }

    pub fn clear_logs(&self, mod_id: &str) {
        self.logs.clear(mod_id);
    }

    /// 界面上才看得出来的问题，例如着色器编译不过，写进这个模组的日志给作者看
    pub fn report(&self, mod_id: &str, level: char, message: &str) {
        if self.registry.find(mod_id).is_some() {
            self.logs.append(mod_id, level, message);
        }
    }

    pub fn is_active(&self, mod_id: &str) -> bool {
        self.runtime.is_running(mod_id)
    }

    /// 正在放的和接着要放的歌是谁的、正开着谁的页面
    pub fn set_busy(&self, mod_ids: HashSet<String>) {
        *self.busy.write() = mod_ids;
    }

    pub fn language(&self) -> String {
        self.language.read().clone()
    }

    fn me(&self) -> Result<Arc<Mods>, CallError> {
        self.me.upgrade().ok_or_else(CallError::stopped)
    }

    /// 刚装上或刚打开时运行一次。脚本一启动就报错的话直接停用，界面上能看到原因
    async fn try_out(&self, mod_id: &str) {
        if mod_id == LX_HOST {
            return;
        }
        if let Err(error) = self.runtime.start(mod_id).await {
            let failed_here = error.code.is_none();
            if failed_here {
                self.registry.change(mod_id, |known| {
                    // 试启动的工夫用户又把它关了，没启动成不是它的错
                    if known.enabled {
                        *known =
                            std::mem::take(known).halted(ModHalt::Faulty, &error.message, false);
                    }
                });
            } else {
                self.logs.append(mod_id, 'e', &error.message);
            }
        }
    }

    async fn activate(&self, mod_id: &str) {
        // 它只是洛雪脚本的总开关，没有需要运行的内容
        if mod_id == LX_HOST {
            return;
        }
        if let Err(error) = self.runtime.start(mod_id).await {
            self.logs.append(mod_id, 'e', &error.message);
        }
    }

    /// 洛雪音源自己不运行脚本，对它的操作要落到导入的每一个脚本上
    fn managed_by(&self, mod_id: &str) -> Vec<String> {
        if mod_id != LX_HOST {
            return vec![mod_id.to_owned()];
        }
        let mods = self.registry.all();
        let scripts = mods.iter().filter(|known| known.is_script_host());
        scripts.map(|known| known.id().to_owned()).collect()
    }
}

impl RuntimeHost for Mods {
    fn load_boot(&self, mod_id: &str) -> Result<IsolateBoot, CallError> {
        let installed = self.installed(mod_id)?;
        // 调用前看过一次，排队的工夫它可能刚被停用。洛雪脚本的总开关关着时照样可以试一下，所以只看它自己的开关
        if !installed.switched_on() {
            return Err(CallError::stopped());
        }
        let settings = self.setting_values(&installed);
        let language = self.language();
        self.with_code(&installed, |code| {
            boot::boot(
                &installed,
                code,
                settings,
                &self.app_version,
                &language,
                self.started_at,
            )
        })
    }

    /// 正在放的和下一首是谁的，谁就一直留着，地址失效和切歌时才不用等它重新启动
    fn idle_limit(&self, mod_id: &str) -> Option<Duration> {
        if self.busy.read().contains(mod_id) {
            return None;
        }
        let Some(installed) = self.registry.find(mod_id) else {
            return Some(IDLE);
        };
        // 每首歌都要先问的洛雪脚本也留久一点，一首歌往往比两分钟长
        let asked = installed.is_script_host() && installed.lx_mode == LxMode::Always;
        let declared = &installed.contributions;
        let follows = !declared.events.is_empty() || declared.live.is_some();
        Some(if asked || follows { BUSY_IDLE } else { IDLE })
    }

    fn on_contributions(&self, mod_id: &str, declared: &str) {
        let declared = serde_json::from_str(declared).and_then(ModContributions::read);
        let declared = match declared {
            Ok(declared) => declared,
            Err(error) => {
                let message = format!("invalid declaration: {error}");
                return self.logs.append(mod_id, 'e', &message);
            }
        };
        let known = self.registry.find(mod_id);
        if known.is_some_and(|known| known.contributions != declared) {
            for problem in declared.problems() {
                self.logs.append(mod_id, 'w', &problem);
            }
        }
        self.registry.change(mod_id, |known| {
            known.contributions = declared;
            known.declared_by.clone_from(&known.sha256);
            seat(known);
        });
        self.tasks.changed();
    }

    fn on_update_notice(&self, mod_id: &str, notice: &str) {
        match serde_json::from_str::<ModUpdateNotice>(notice) {
            Ok(notice) => self
                .registry
                .change(mod_id, |known| known.update_notice = Some(notice)),
            Err(error) => {
                let message = format!("invalid update notice: {error}");
                self.logs.append(mod_id, 'e', &message);
            }
        }
    }

    fn on_log(&self, mod_id: &str, level: char, message: &str) {
        self.logs.append(mod_id, level, message);
    }

    fn on_fault(&self, mod_id: &str, failure: Failure, message: &str) {
        self.logs.append(mod_id, 'e', message);
        if failure == Failure::Script || !self.faults.record(mod_id) {
            return;
        }
        self.registry.change(mod_id, |known| {
            *known = std::mem::take(known).halted(ModHalt::Faulty, message, true);
        });
    }

    fn handle(
        &self,
        mod_id: String,
        operation: String,
        input: Json,
        caller: Option<Arc<Caller>>,
    ) -> Pending<Result<Json, CallError>> {
        let mods = self.me();
        Box::pin(async move { mods?.serve(&mod_id, &operation, input, caller).await })
    }
}

/// 第一次想要首页时排到队尾。得到许可和声明的先后不一定，两处都要看
fn seat(installed: &mut InstalledMod) {
    let wants = installed.home_turn == 0
        && installed.contributions.home.is_some()
        && installed.is_granted(Permission::Home);
    if wants {
        installed.home_turn = now_ms();
    }
}

pub(crate) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 读写磁盘的事放到后台线程上，做完再回来
impl Mods {
    async fn offload<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Mods) -> Result<T, CallError> + Send + 'static,
    ) -> Result<T, CallError> {
        let mods = self.me()?;
        blocking(move || work(&mods)).await
    }
}
