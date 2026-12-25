use std::sync::Arc;

use parking_lot::Mutex;
use tokio::runtime::Handle;
use tokio::sync::Notify;

use super::{InstalledMod, ModGroup, ModStore, LX_HOST};
use crate::runtime::CallError;

pub type ModList = Arc<Vec<InstalledMod>>;

/// 已安装模组的内存状态。改动合并后在后台写盘
pub(crate) struct Registry {
    store: Arc<ModStore>,
    mods: Mutex<ModList>,
    saving: Arc<Notify>,
    /// 一次写盘写的就是那一刻的全部，后来的不能被先来的盖掉
    writing: Mutex<()>,
    changed: Box<dyn Fn() + Send + Sync>,
}

impl Registry {
    pub(crate) fn new(
        store: Arc<ModStore>,
        handle: &Handle,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Arc<Self> {
        let registry = Arc::new(Self {
            store,
            mods: Mutex::default(),
            saving: Arc::new(Notify::new()),
            writing: Mutex::new(()),
            changed: Box::new(changed),
        });
        let (weak, saving) = (Arc::downgrade(&registry), registry.saving.clone());
        handle.spawn(async move {
            loop {
                saving.notified().await;
                let Some(registry) = weak.upgrade() else {
                    return;
                };
                let saved = tokio::task::spawn_blocking(move || registry.save()).await;
                if let Ok(Err(error)) = saved {
                    log::error!(target: "mods", "the mod index could not be saved: {error}");
                }
            }
        });
        registry
    }

    /// 只读一份索引，不启动任何模组
    pub(crate) fn load(&self) {
        let loaded = self.store.load_all();
        self.publish(|_| loaded);
    }

    pub(crate) fn all(&self) -> ModList {
        self.mods.lock().clone()
    }

    pub(crate) fn find(&self, id: &str) -> Option<InstalledMod> {
        self.mods
            .lock()
            .iter()
            .find(|known| known.id() == id)
            .cloned()
    }

    /// 没有这个模组，或者它没在运行时出错
    pub(crate) fn running(&self, id: &str) -> Result<InstalledMod, CallError> {
        self.find(id)
            .filter(InstalledMod::running)
            .ok_or_else(CallError::stopped)
    }

    pub(crate) fn put(&self, installed: InstalledMod) {
        self.edit(
            |mods| match mods.iter_mut().find(|old| old.id() == installed.id()) {
                Some(old) => *old = installed,
                None => mods.push(installed),
            },
        );
    }

    pub(crate) fn change(&self, id: &str, transform: impl FnOnce(&mut InstalledMod)) {
        self.edit(|mods| {
            if let Some(found) = mods.iter_mut().find(|known| known.id() == id) {
                transform(found);
            }
        });
    }

    pub(crate) fn remove(&self, id: &str) {
        self.edit(|mods| mods.retain(|known| known.id() != id));
    }

    /// 立即写盘，写不进去时出错。平时的改动合并后在后台写，只有安装需要等到这一步
    pub(crate) fn save(&self) -> Result<(), CallError> {
        let _turn = self.writing.lock();
        let mods = self.all();
        self.store.save_all(&mods)
    }

    fn edit(&self, transform: impl FnOnce(&mut Vec<InstalledMod>)) {
        self.publish(|mods| {
            let mut next = mods.to_vec();
            transform(&mut next);
            next
        });
        self.saving.notify_one();
    }

    fn publish(&self, transform: impl FnOnce(&[InstalledMod]) -> Vec<InstalledMod>) {
        {
            let mut mods = self.mods.lock();
            let mut next = transform(&mods);
            link(&mut next);
            *mods = Arc::new(next);
        }
        (self.changed)();
    }
}

/// 洛雪脚本跟着自带的总开关走
fn link(mods: &mut [InstalledMod]) {
    let Some(host) = mods.iter().find(|known| known.id() == LX_HOST) else {
        return;
    };
    let group = ModGroup {
        running: host.switched_on(),
        grants: host.grants.clone(),
    };
    let mode = host.lx_mode;
    for script in mods.iter_mut().filter(|known| known.is_script_host()) {
        script.group = Some(group.clone());
        script.lx_mode = mode;
    }
}
