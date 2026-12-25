//! 安装、更新、开关、授权和卸载，还有自带模组随应用更新

use std::collections::BTreeSet;
use std::sync::Arc;

use serde::Serialize;

use super::{now_ms, seat, Mods};
use crate::broker::Wish;
use crate::isolate::{IsolateBoot, IsolateScript};
use crate::manifest::{
    parse_manifest, ManifestError, ManifestProblem, ModKind, ModManifest, Permission,
};
use crate::pack::{ModCode, ModPackage, ENTRY};
use crate::runtime::CallError;
use crate::store::{bundled, InstalledMod, LxMode, LX_HOST};

/// 记着自带模组是哪个版本的应用、用哪种语言写进来的
const BUNDLE_STAMP: &str = "bundled";

/// 安装以前给用户核对的内容
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub manifest: ModManifest,
    pub sha256: String,
    pub files: Vec<String>,
    pub size_bytes: u64,
    /// 种类不认识、装的时候留在外面的文件
    pub skipped: Vec<String>,
    pub installed_version: Option<String>,
    pub unchanged: bool,
    /// 改自己的模组时，只要没有要新的权限和主机，就不必再走一遍确认
    pub needs_consent: bool,
    /// 更新时只有这些需要用户重新确认，已经同意过的沿用原来的选择
    pub new_permissions: Vec<String>,
    pub new_hosts: Vec<String>,
    /// 用户已经同意过、更新以后仍然有效的
    pub granted: BTreeSet<String>,
}

fn extra(wanted: &[String], known: Option<&Vec<String>>) -> Vec<String> {
    let fresh = |item: &&String| known.is_none_or(|known| !known.contains(item));
    wanted.iter().filter(fresh).cloned().collect()
}

impl Mods {
    pub(super) fn installed(&self, mod_id: &str) -> Result<InstalledMod, CallError> {
        self.registry
            .find(mod_id)
            .ok_or_else(|| CallError::new("mod is not installed"))
    }

    /// 自带模组用的是安装包里的那一份，不在磁盘上
    pub(super) fn with_code<T>(
        &self,
        installed: &InstalledMod,
        read: impl FnOnce(&dyn ModCode) -> Result<T, CallError>,
    ) -> Result<T, CallError> {
        if !installed.bundled {
            return read(&self.store.read_code(installed)?);
        }
        let script = bundled::script(installed.id()).unwrap_or_default();
        read(&ModPackage::of_script(script))
    }

    /// 只读一份索引，自带模组换成这个版本的，再启动刚换过内容、还没说自己有什么的。
    /// `language` 是界面语言标签，上次也是它时清单不用重读
    pub async fn load(self: &Arc<Self>, language: &str) {
        language.clone_into(&mut self.language.write());
        let loaded = self
            .offload(|mods| {
                mods.registry.load();
                Ok(())
            })
            .await;
        if let Err(error) = loaded {
            log::error!(target: "mods", "mods could not be loaded: {error}");
        }
        self.sync_scripts(false).await;
        self.keep_tasks();
    }

    /// 名称、说明和设置项的文字跟着界面语言走。语言没变时只比较一次字符串
    pub async fn set_language(&self, language: &str) {
        if *self.language.read() == language {
            return;
        }
        language.clone_into(&mut self.language.write());
        self.sync_scripts(true).await;
    }

    async fn sync_scripts(&self, relocalized: bool) {
        let before = self.registry.all();
        if let Err(error) = self.offload(|mods| mods.read_scripts()).await {
            // 写不进去多半是空间满了。自带模组下次再同步，已经装好的照样能用
            log::error!(target: "mods", "bundled mods could not be synced: {error}");
        }
        let after = self.registry.all();
        for known in after.iter().filter(|known| known.running()) {
            let old = before.iter().find(|old| old.id() == known.id());
            // 菜单标题这类内容由脚本自己按语言给出，清单没变也要重新运行
            let changed = relocalized && known.id() != LX_HOST
                || known.awaits_start()
                || old.is_none_or(|old| old.sha256 != known.sha256);
            if changed {
                self.runtime.stop(known.id(), "reloading").await;
                self.activate(known.id()).await;
            }
        }
    }

    /// 应用更新或界面语言变化后，重新读取自带模组和清单里的文字
    fn read_scripts(&self) -> Result<(), CallError> {
        let language = self.language();
        let stamp = format!("{}/{language}", self.app_version);
        let stamp_file = self.store.file(BUNDLE_STAMP);
        if std::fs::read_to_string(&stamp_file).is_ok_and(|known| known == stamp) {
            return Ok(());
        }
        self.store.require_index()?;
        for known in self.registry.all().iter() {
            if known.bundled {
                if bundled::script(known.id()).is_none() {
                    self.registry.remove(known.id());
                }
                continue;
            }
            let read = self.with_code(known, |code| {
                self.manifest_of(code, &known.manifest.name)
                    .map_err(|error| CallError::new(error.to_string()))
            });
            match read {
                Ok(manifest) => self
                    .registry
                    .change(known.id(), |known| known.manifest = manifest),
                Err(error) => {
                    let message = format!("script could not be read: {error}");
                    self.logs.append(known.id(), 'e', &message);
                }
            }
        }
        for id in bundled::ids() {
            self.sync_bundled(id);
        }
        // 先确定列表写好了。只有标记写了进去的话，以后就不会再同步，旧的列表和新的脚本对不上
        self.registry.save()?;
        Ok(neri_common::fsutil::atomic_write(stamp_file, stamp)?)
    }

    fn sync_bundled(&self, id: &str) {
        let Some(script) = bundled::script(id) else {
            return;
        };
        let code = ModPackage::of_script(script);
        let manifest = match self.manifest_of(&code, "") {
            Ok(manifest) => manifest,
            Err(error) => {
                let message = format!("script header is invalid: {error}");
                return self.logs.append(id, 'e', &message);
            }
        };
        let previous = self.registry.find(id);
        let turn_on = id == bundled::FESTIVAL && previous.as_ref().is_none_or(|old| !old.defaulted);
        let is_new = previous.is_none();
        let mut next = previous.unwrap_or_default();
        // 自带模组新增的权限不需要再问，用户自己关掉的保持关着
        let added = extra(&manifest.permissions, Some(&next.manifest.permissions));
        next.grants.extend(added);
        next.manifest = manifest;
        next.sha256 = code.sha256();
        next.bundled = true;
        if is_new {
            next.enabled = id == LX_HOST;
        }
        if turn_on {
            next.enabled = true;
            next.defaulted = true;
        }
        self.registry.put(next);
    }

    fn manifest_of(
        &self,
        code: &dyn ModCode,
        known_name: &str,
    ) -> Result<ModManifest, ManifestError> {
        let language = self.language();
        let script = code.script().map_err(|error| {
            ManifestError::new(ManifestProblem::MissingEntry, error.to_string())
        })?;
        parse_manifest(&script, &language, known_name, &code.words(&language)?)
    }

    /// 只读清单，不执行代码
    pub fn inspect(&self, code: &ModPackage) -> Result<Preview, ManifestError> {
        let manifest = self.manifest_of(code, "")?;
        // 自带模组有应用给的权限，不能让外来的文件顶替它
        if manifest.id.starts_with(bundled::RESERVED_PREFIX) {
            return Err(ManifestError::new(ManifestProblem::InvalidId, manifest.id));
        }
        let previous = self.registry.find(&manifest.id);
        let known = previous.as_ref().map(|known| &known.manifest);
        let new_permissions = extra(&manifest.permissions, known.map(|known| &known.permissions));
        let new_hosts = extra(
            &manifest.network_hosts,
            known.map(|known| &known.network_hosts),
        );
        let sha256 = code.sha256();
        let sizes = code.sizes();
        Ok(Preview {
            unchanged: previous
                .as_ref()
                .is_some_and(|known| known.sha256 == sha256),
            needs_consent: previous.is_none()
                || !new_permissions.is_empty()
                || !new_hosts.is_empty(),
            installed_version: known.map(|known| known.version.clone()),
            granted: previous.map_or_else(BTreeSet::new, |known| {
                let kept = known.grants.into_iter();
                kept.filter(|id| manifest.permissions.contains(id))
                    .collect()
            }),
            size_bytes: sizes.values().sum(),
            files: if code.is_package() {
                sizes.into_keys().collect()
            } else {
                Vec::new()
            },
            skipped: code.skipped.clone(),
            manifest,
            sha256,
            new_permissions,
            new_hosts,
        })
    }

    /// 不执行代码，只看语法。返回引擎给出的说明，里面带着 `文件:行号`
    pub async fn check_syntax(&self, code: ModPackage) -> Option<String> {
        let boot = self
            .offload(move |_| {
                Ok(IsolateBoot {
                    boot: String::new(),
                    scripts: vec![IsolateScript {
                        file: ENTRY.to_owned(),
                        source: code.script()?,
                    }],
                    files: code.importable()?,
                })
            })
            .await;
        self.runtime.check(boot.ok()?).await
    }

    /// 写入脚本并试运行一次，拿到它声明的接入点。`grants` 是用户在确认页勾选的权限。
    /// 试运行失败时模组仍会留下但保持关闭，用户可以到日志里看原因
    pub async fn install(
        &self,
        code: ModPackage,
        grants: BTreeSet<String>,
    ) -> Result<InstalledMod, CallError> {
        let preview = self
            .inspect(&code)
            .map_err(|error| CallError::new(error.to_string()))?;
        let mods = self.me()?;
        let id = preview.manifest.id.clone();
        let commit = move || mods.commit(preview, &code, &grants);
        let installed = self.runtime.replace(&id, commit).await?;
        self.faults.reset(&id);
        // 导入洛雪脚本就是想用它，总开关关着的话一起打开
        if installed.manifest.kind == ModKind::Lx
            && self
                .registry
                .find(LX_HOST)
                .is_some_and(|host| !host.enabled)
        {
            self.set_enabled(LX_HOST, true).await;
        }
        if installed.enabled {
            self.try_out(&id).await;
        }
        self.installed(&id)
    }

    /// 代码和索引都写进磁盘才算数，写不进去时恢复成原来的样子
    fn commit(
        &self,
        preview: Preview,
        code: &ModPackage,
        grants: &BTreeSet<String>,
    ) -> Result<InstalledMod, CallError> {
        let id = preview.manifest.id.clone();
        let previous = self.registry.find(&id);
        let is_new = previous.is_none();
        // 确认页上只列出新增的，别的沿用原来的授权。以写入这一刻为准，
        // 预览之后用户收回的权限不能又给回去
        let kept = previous.as_ref().map(|known| known.grants.clone());
        let allowed = |permission: &&String| {
            let asked_now = preview.new_permissions.contains(permission);
            let kept = || kept.as_ref().is_some_and(|kept| kept.contains(*permission));
            asked_now && grants.contains(*permission) || kept()
        };
        let granted: BTreeSet<String> = preview
            .manifest
            .permissions
            .iter()
            .filter(allowed)
            .cloned()
            .collect();
        self.store.write_code(&id, code)?;
        let now = now_ms();
        let mut next = previous.clone().unwrap_or_default();
        for permission in &granted {
            next.forget_question(permission);
        }
        next.manifest = preview.manifest;
        next.sha256 = preview.sha256;
        next.files = preview.files;
        next.size_bytes = preview.size_bytes;
        next.grants = granted;
        next.contributions = Default::default();
        next.declared_by.clear();
        next.update_notice = None;
        next.clear_halt();
        next.installed_at = now;
        if is_new {
            // 更新一个关着的模组不应该顺手把它打开
            next.enabled = true;
            next.activated_at = now;
        }
        self.registry.put(next.clone());
        if let Err(error) = self.registry.save() {
            match previous {
                Some(previous) => {
                    let sha256 = previous.sha256.clone();
                    self.registry.put(previous);
                    self.store.keep_only(&id, &sha256);
                }
                None => {
                    self.registry.remove(&id);
                    self.store.keep_only(&id, "");
                }
            }
            return Err(error);
        }
        self.store.keep_only(&id, &next.sha256);
        Ok(next)
    }

    pub async fn set_enabled(&self, mod_id: &str, enabled: bool) {
        self.faults.reset(mod_id);
        self.registry.change(mod_id, |known| {
            known.clear_halt();
            known.enabled = enabled;
            if enabled {
                known.activated_at = now_ms();
            }
        });
        self.tasks.changed();
        if enabled {
            self.try_out(mod_id).await;
            return;
        }
        for id in self.managed_by(mod_id) {
            self.runtime.stop(&id, "disabled").await;
        }
    }

    /// 出问题时一次关掉全部模组
    pub async fn disable_all(&self) {
        for known in self.registry.all().iter().filter(|known| known.enabled) {
            self.set_enabled(known.id(), false).await;
        }
        self.store.disable_foreign();
        let _ = self.offload(|mods| mods.registry.save()).await;
    }

    pub fn set_granted(&self, mod_id: &str, permission: Permission, granted: bool) {
        self.registry.change(mod_id, |known| {
            if granted {
                known.grants.insert(permission.id().to_owned());
                known.forget_question(permission.id());
                seat(known);
            } else {
                known.grants.remove(permission.id());
                if permission == Permission::Home {
                    known.home_turn = 0;
                }
            }
        });
        if !granted {
            for id in self.managed_by(mod_id) {
                self.runtime.cancel_requests(&id);
            }
        }
    }

    /// 撤销“不再提示”，模组下次用到时重新从头问起
    pub fn ask_again(&self, mod_id: &str, key: &str) {
        let wish = self
            .registry
            .find(mod_id)
            .and_then(|known| Wish::find(&known, key));
        self.registry
            .change(mod_id, |known| known.forget_question(key));
        if let Some(wish) = wish {
            self.questions.forget(mod_id, &wish);
        }
    }

    pub fn set_lx_mode(&self, mode: LxMode) {
        self.registry.change(LX_HOST, |known| known.lx_mode = mode);
    }

    /// `level` 是档位的编号，空着表示跟着应用的音质设置走
    pub fn set_quality(&self, mod_id: &str, download: bool, level: Option<String>) {
        self.registry.change(mod_id, |known| {
            if download {
                known.download_quality = level;
            } else {
                known.quality = level;
            }
        });
    }

    /// 收藏和播放记录要不要告诉这个平台
    pub fn set_synced(&self, mod_id: &str, sync: &str, on: bool) {
        self.registry.change(mod_id, |known| {
            if on {
                known.synced.insert(sync.to_owned());
            } else {
                known.synced.remove(sync);
            }
        });
    }

    /// 首页给谁管，空着时要回来
    pub fn choose_home(&self, mod_id: Option<&str>) {
        let mods = self.registry.all();
        let first = mods
            .iter()
            .map(|known| known.home_turn)
            .filter(|turn| *turn > 0);
        let turn = (first.min().unwrap_or_else(now_ms) - 1).max(1);
        match mod_id {
            Some(id) => self.registry.change(id, |known| known.home_turn = turn),
            None => {
                let asking = mods
                    .iter()
                    .filter(|known| known.contributions.home.is_some());
                for known in asking {
                    self.registry
                        .change(known.id(), |known| known.home_turn = -1);
                }
            }
        }
    }

    /// 应用替用户停用的，用户已经看到了
    pub fn halts_seen(&self) {
        for known in self.registry.all().iter().filter(|known| known.halt_news) {
            self.registry
                .change(known.id(), |known| known.halt_news = false);
        }
    }

    pub async fn uninstall(&self, mod_id: &str) -> Result<(), CallError> {
        let installed = self.installed(mod_id)?;
        if installed.bundled {
            return Err("a bundled mod cannot be removed".into());
        }
        self.runtime.stop(mod_id, "uninstalled").await;
        {
            // 还没做完的登录和续期不会在后面又存一份。登录信息删不掉就不卸载，不然再也没有地方能清掉它
            let _turn = self.account_writes.lock().await;
            let id = mod_id.to_owned();
            self.offload(move |mods| mods.vault.write(&id, None))
                .await?;
            self.registry.remove(mod_id);
        }
        self.logs.clear(mod_id);
        self.tasks.changed();
        let id = mod_id.to_owned();
        self.offload(move |mods| mods.store.delete(&id)).await
    }

    /// 能直接交给别人安装的一份：文件名和内容
    pub async fn export(&self, mod_id: &str) -> Result<(String, Vec<u8>), CallError> {
        let installed = self.installed(mod_id)?;
        self.offload(move |mods| {
            let package = if installed.bundled {
                ModPackage::of_script(bundled::script(installed.id()).unwrap_or_default())
            } else {
                mods.store.read_code(&installed)?.whole()?
            };
            let kind = if package.is_package() { "zip" } else { "js" };
            let name = format!("{}-{}.{kind}", installed.id(), installed.manifest.version);
            Ok((name, package.to_bytes()?))
        })
        .await
    }

    /// 入口脚本，给想看代码的人
    pub async fn source(&self, mod_id: &str) -> Result<String, CallError> {
        let installed = self.installed(mod_id)?;
        self.offload(move |mods| mods.with_code(&installed, |code| Ok(code.script()?)))
            .await
    }

    /// 包里的一个文件，应用自己显示模组的图片时用。没有时为空
    pub async fn file(&self, mod_id: &str, path: &str) -> Result<Option<Vec<u8>>, CallError> {
        let installed = self.installed(mod_id)?;
        let path = path.to_owned();
        self.offload(move |mods| mods.with_code(&installed, |code| Ok(code.read(&path)?)))
            .await
    }
}
