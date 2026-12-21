//! 同步引擎的设备 ID 与因果计数器存在应用数据目录的 sync-state.json

use neri_common::error::AppResult;
use neri_library::sync::state_store::SyncStateStore;
use serde_json::Value;
use tauri::AppHandle;

use crate::settings::store::json_store;

const STORE_FILE: &str = "sync-state.json";

pub struct TauriSyncState<'a>(pub &'a AppHandle);

impl SyncStateStore for TauriSyncState<'_> {
    fn get(&self, key: &str) -> AppResult<Option<Value>> {
        Ok(json_store(self.0, STORE_FILE)?.get(key)?)
    }

    /// 写入即落盘，`save` 不用再做什么
    fn set(&self, key: &str, value: Value) -> AppResult<()> {
        Ok(json_store(self.0, STORE_FILE)?.set(key, value)?)
    }

    fn save(&self) -> AppResult<()> {
        Ok(())
    }
}
