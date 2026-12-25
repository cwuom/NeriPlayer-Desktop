//! 模组目录：`index.json` 记录全部模组的状态，每个模组一个子目录存代码、设置和私有数据。
//! 所有方法都会读写磁盘，只能在后台线程调用

pub(crate) mod bundled;
mod installed;
mod registry;

use std::io;
use std::path::{Path, PathBuf};

use neri_common::fsutil::{atomic_write, atomic_write_private};
use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

pub use bundled::LX_HOST;
pub use installed::*;
pub(crate) use registry::{ModList, Registry};

use crate::pack::{ModCode, ModPackage, StoredCode};
use crate::runtime::CallError;

const INDEX: &str = "index.json";

/// 每个模组目录里除了代码以外的文件
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModFile {
    Settings,
    /// 模组用 `neri.storage` 存下的内容
    Data,
    /// 应用的收藏和平台账号已经对上了哪些
    Likes,
}

impl ModFile {
    fn name(self) -> &'static str {
        match self {
            Self::Settings => "settings.json",
            Self::Data => "data.json",
            Self::Likes => "likes.json",
        }
    }
}

#[derive(Default)]
struct Kept {
    /// 更新的版本写下、这一版读不懂的模组。不能运行，但要原样留着，换回新版本以后还在
    foreign: Vec<Value>,
    /// 索引就在那里，却没读出来。这时写回去会把所有模组都弄丢
    unread: bool,
}

pub(crate) struct ModStore {
    root: PathBuf,
    kept: Mutex<Kept>,
}

impl ModStore {
    pub(crate) fn new(root: PathBuf) -> Self {
        Self {
            root,
            kept: Mutex::default(),
        }
    }

    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    /// 一条一条地读，看不懂其中一个不影响其余的
    pub(crate) fn load_all(&self) -> Vec<InstalledMod> {
        let path = self.file(INDEX);
        let mut kept = self.kept.lock();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
            Err(error) => {
                log::error!(target: "mods", "the mod index could not be read: {error}");
                kept.unread = true;
                return Vec::new();
            }
        };
        kept.unread = false;
        let records = match serde_json::from_str::<Vec<Value>>(&text) {
            Ok(records) => records,
            Err(error) => {
                log::error!(target: "mods", "the mod index is damaged, starting empty: {error}");
                neri_common::fsutil::quarantine_corrupt_file(&path);
                return Vec::new();
            }
        };
        let mut mods = Vec::with_capacity(records.len());
        for record in records {
            match serde_json::from_value::<InstalledMod>(record.clone()) {
                Ok(known) if !known.id().is_empty() => mods.push(known),
                _ => kept.foreign.push(record),
            }
        }
        mods
    }

    /// 索引没读出来时，不知道已经装着什么，什么都不能改。下次打开应用会重新读
    pub(crate) fn require_index(&self) -> Result<(), CallError> {
        if self.kept.lock().unread {
            return Err("the mod index could not be read, so it is left alone".into());
        }
        Ok(())
    }

    pub(crate) fn save_all(&self, mods: &[InstalledMod]) -> Result<(), CallError> {
        self.require_index()?;
        let mut kept = self.kept.lock();
        kept.foreign.retain(|record| {
            let id = record["manifest"]["id"].as_str();
            !mods.iter().any(|known| Some(known.id()) == id)
        });
        let mut records: Vec<Value> = Vec::with_capacity(mods.len() + kept.foreign.len());
        for known in mods {
            records.push(serde_json::to_value(known).map_err(io::Error::from)?);
        }
        records.extend(kept.foreign.iter().cloned());
        std::fs::create_dir_all(&self.root)?;
        let text = serde_json::to_vec(&records).map_err(io::Error::from)?;
        Ok(atomic_write(self.file(INDEX), text)?)
    }

    /// 读不懂的也一起关掉，换回新版本以后不会自己又跑起来
    pub(crate) fn disable_foreign(&self) {
        for record in &mut self.kept.lock().foreign {
            if let Some(fields) = record.as_object_mut() {
                fields.insert("enabled".into(), Value::Bool(false));
            }
        }
    }

    /// 标识核对过才会走到这里，不含分隔符
    fn folder(&self, id: &str) -> PathBuf {
        self.root.join(id)
    }

    fn code_file(&self, id: &str, sha256: &str, package: bool) -> PathBuf {
        let kind = if package { "zip" } else { "js" };
        self.folder(id).join(format!("{sha256}.{kind}"))
    }

    /// 文件名就是内容的摘要，新旧两份可以同时在。索引写好以后再调用 [`Self::keep_only`]
    pub(crate) fn write_code(&self, id: &str, code: &ModPackage) -> Result<(), CallError> {
        self.require_index()?;
        std::fs::create_dir_all(self.folder(id))?;
        let file = self.code_file(id, &code.sha256(), code.is_package());
        Ok(atomic_write(file, code.stored()?)?)
    }

    pub(crate) fn read_code(&self, installed: &InstalledMod) -> Result<StoredCode, CallError> {
        let package = !installed.files.is_empty();
        let file = self.code_file(installed.id(), &installed.sha256, package);
        let code = StoredCode::open(&file)?;
        if code.sha256() != installed.sha256 {
            return Err("the code does not match its installed digest".into());
        }
        Ok(code)
    }

    /// 删掉别的版本。`sha256` 为空时全部删掉
    pub(crate) fn keep_only(&self, id: &str, sha256: &str) {
        let Ok(files) = std::fs::read_dir(self.folder(id)) else {
            return;
        };
        for file in files.flatten().map(|entry| entry.path()) {
            let is_code = file
                .extension()
                .is_some_and(|kind| kind == "js" || kind == "zip");
            if is_code && file.file_stem().is_none_or(|name| name != sha256) {
                let _ = std::fs::remove_file(file);
            }
        }
    }

    pub(crate) fn delete(&self, id: &str) -> Result<(), CallError> {
        match std::fs::remove_dir_all(self.folder(id)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    /// 没有这个文件或者内容坏了时是默认值
    pub(crate) fn read_data<T: DeserializeOwned + Default>(&self, id: &str, file: ModFile) -> T {
        read_json(&self.folder(id).join(file.name()))
    }

    /// 没有这个文件时是 `None`，读不出来是失败：两种情况不能混在一起
    pub(crate) fn read_text(&self, id: &str, file: ModFile) -> Result<Option<String>, CallError> {
        match std::fs::read_to_string(self.folder(id).join(file.name())) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn write_data(
        &self,
        id: &str,
        file: ModFile,
        value: &impl Serialize,
    ) -> Result<(), CallError> {
        std::fs::create_dir_all(self.folder(id))?;
        let text = serde_json::to_vec(value).map_err(io::Error::from)?;
        // 里面可能有模组自己存的令牌
        Ok(atomic_write_private(
            self.folder(id).join(file.name()),
            text,
        )?)
    }
}

pub(crate) fn read_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    let Ok(text) = std::fs::read(path) else {
        return T::default();
    };
    serde_json::from_slice(&text).unwrap_or_else(|error| {
        log::warn!(target: "mods", "{} is damaged: {error}", path.display());
        T::default()
    })
}
