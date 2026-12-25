use serde_json::value::RawValue;

use super::Mods;
use crate::manifest::ModSettingType;
use crate::runtime::json::{json, null, Fields};
use crate::runtime::{CallError, Json};
use crate::store::{InstalledMod, ModFile};

const CHANGED: &str = "settings.changed";

impl Mods {
    /// 声明过的每一项现在的值，没改过的是默认值
    pub(super) fn setting_values(&self, installed: &InstalledMod) -> Fields {
        let stored: Fields = self.store.read_data(installed.id(), ModFile::Settings);
        let mut values = Fields::default();
        for setting in &installed.manifest.settings {
            let known = stored.get(&setting.key).map(ToOwned::to_owned);
            let value = known.or_else(|| setting.default.as_ref().map(json));
            if let Some(value) = value {
                values.set(setting.key.clone(), value);
            }
        }
        values
    }

    pub async fn settings(&self, mod_id: &str) -> Result<Json, CallError> {
        let installed = self.installed(mod_id)?;
        self.offload(move |mods| Ok(json(&mods.setting_values(&installed))))
            .await
    }

    pub async fn set_setting(&self, mod_id: &str, key: &str, value: Json) -> Result<(), CallError> {
        // 接连改两项时两次读改写会同时进行，不排队就会丢掉其中一项。
        // 通知也排在里面，模组才会按顺序收到新值
        let _turn = self.setting_writes.lock().await;
        let installed = self.installed(mod_id)?;
        let declared = installed.manifest.settings.iter();
        let known = declared.filter(|setting| setting.kind != ModSettingType::Button);
        if known.clone().all(|setting| setting.key != key) {
            return Err(CallError::new(format!("there is no setting {key}")));
        }
        let turned_on = value.get() == "true";
        let owned = key.to_owned();
        let writer = installed.clone();
        let values = self
            .offload(move |mods| {
                let mut values = mods.setting_values(&writer);
                values.set(owned, value);
                mods.store
                    .write_data(writer.id(), ModFile::Settings, &values)?;
                Ok(json(&values))
            })
            .await?;
        if turned_on {
            let asked = format!("setting:{key}");
            self.registry
                .change(mod_id, |known| known.forget_question(&asked));
        }
        if !installed.running() {
            return Ok(());
        }
        // 设置可能影响背景、文字这类静态内容，订阅了变化的模组需要跑一次才能重新声明
        let follows = &installed.contributions.events;
        if follows.iter().any(|event| event == CHANGED) {
            if let Err(error) = self.runtime.emit(mod_id, CHANGED, &values).await {
                self.logs.append(mod_id, 'e', &error.message);
            }
        } else {
            self.runtime.emit_if_running(mod_id, CHANGED, &values);
        }
        // 模组知道新的设置以后再说它变了，马上重新来问的才不会拿到旧答案
        self.registry
            .change(mod_id, |known| known.settings_revision += 1);
        Ok(())
    }

    /// 用户点了设置里的按钮
    pub async fn press_setting(&self, mod_id: &str, key: &str) -> Result<(), CallError> {
        let installed = self.registry.running(mod_id)?;
        let mut declared = installed.manifest.settings.iter();
        if !declared.any(|setting| setting.key == key && setting.kind == ModSettingType::Button) {
            return Err(CallError::new(format!("there is no button {key}")));
        }
        // 刚改的设置先存好，按钮里读到的才是新值
        drop(self.setting_writes.lock().await);
        self.tapped(mod_id, &format!("button.{key}"), &null())
            .await?;
        Ok(())
    }

    /// 界面记下的收藏同步账本，内容只有界面看得懂
    pub async fn likes(&self, mod_id: &str) -> Result<Option<String>, CallError> {
        let id = mod_id.to_owned();
        self.offload(move |mods| mods.store.read_text(&id, ModFile::Likes))
            .await
    }

    pub async fn keep_likes(&self, mod_id: &str, book: Box<RawValue>) -> Result<(), CallError> {
        let id = mod_id.to_owned();
        self.offload(move |mods| {
            // 刚卸载的不能再留下文件夹
            match mods.registry.find(&id) {
                Some(_) => mods.store.write_data(&id, ModFile::Likes, &book),
                None => Ok(()),
            }
        })
        .await
    }

    /// 模组用 `neri.storage` 存下的内容，占多大
    pub async fn storage_size(&self, mod_id: &str) -> Result<usize, CallError> {
        let id = mod_id.to_owned();
        self.offload(move |mods| {
            let stored: Fields = mods.store.read_data(&id, ModFile::Data);
            let empty = stored.0.is_empty();
            Ok(if empty { 0 } else { json(&stored).get().len() })
        })
        .await
    }

    pub async fn clear_storage(&self, mod_id: &str) -> Result<(), CallError> {
        let id = mod_id.to_owned();
        self.change_data(id, |stored| {
            stored.0.clear();
            Ok(())
        })
        .await
    }

    pub(super) async fn change_data(
        &self,
        mod_id: String,
        change: impl FnOnce(&mut Fields) -> Result<(), CallError> + Send + 'static,
    ) -> Result<(), CallError> {
        self.offload(move |mods| {
            let _turn = mods.data_writes.lock();
            let mut stored: Fields = mods.store.read_data(&mod_id, ModFile::Data);
            change(&mut stored)?;
            mods.store.write_data(&mod_id, ModFile::Data, &stored)
        })
        .await
    }

    pub(super) async fn read_data(
        &self,
        mod_id: String,
        read: impl FnOnce(&Fields) -> Option<&RawValue> + Send + 'static,
    ) -> Result<Json, CallError> {
        self.offload(move |mods| {
            let _turn = mods.data_writes.lock();
            let stored: Fields = mods.store.read_data(&mod_id, ModFile::Data);
            Ok(read(&stored).map_or_else(null, ToOwned::to_owned))
        })
        .await
    }
}
