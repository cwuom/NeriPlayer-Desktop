//! 原子落盘工具：所有持久化 JSON/二进制文件必须经由此模块写入，
//! 避免崩溃/断电/并发时留下半截文件（半截 JSON 解析失败会被上层
//! 误判为空数据并二次覆盖，造成永久数据丢失）

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value};

/// 生成同目录临时文件路径（rename 跨文件系统会失败，必须同目录）
fn temp_path_for(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("file"));
    name.push(".tmp-write");
    path.with_file_name(name)
}

const RENAME_RETRY_DELAYS: [Duration; 5] = [
    Duration::from_millis(10),
    Duration::from_millis(20),
    Duration::from_millis(40),
    Duration::from_millis(80),
    Duration::from_millis(160),
];

/// 给几十上百 MB 的成品文件用：杀毒软件整个扫完才放手，总共等到约 2.3 秒
const LARGE_FILE_RETRY_DELAYS: [Duration; 7] = [
    Duration::from_millis(20),
    Duration::from_millis(40),
    Duration::from_millis(80),
    Duration::from_millis(160),
    Duration::from_millis(320),
    Duration::from_millis(640),
    Duration::from_millis(1_000),
];

/// 杀毒、索引和同步盘会短暂打开刚写完的文件，Windows 上这时替换会报拒绝访问或共享冲突
fn is_file_briefly_held(error: &std::io::Error) -> bool {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    cfg!(windows)
        && matches!(
            error.raw_os_error(),
            Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
        )
}

/// 只在 `transient` 认定的错误上重试，其余错误立即返回
fn retry_while(
    transient: impl Fn(&std::io::Error) -> bool,
    delays: &[Duration],
    mut operation: impl FnMut() -> std::io::Result<()>,
) -> std::io::Result<()> {
    for delay in delays {
        match operation() {
            Err(error) if transient(&error) => std::thread::sleep(*delay),
            result => return result,
        }
    }
    operation()
}

/// 提交刚写好的大文件（改名、替换）：被别的程序短暂占用时等它放手再试。会睡眠，别在主线程上调用
pub fn retry_while_held(operation: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    retry_while(is_file_briefly_held, &LARGE_FILE_RETRY_DELAYS, operation)
}

fn write_temp_then_rename(path: &Path, contents: &[u8], mode: Option<u32>) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let tmp = temp_path_for(path);
    let result = (|| -> std::io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        if let Some(mode) = mode {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(mode);
        }
        #[cfg(not(unix))]
        let _ = mode;
        let mut file = opts.open(&tmp)?;
        file.write_all(contents)?;
        // fsync 确保 rename 之前数据已持久化，否则掉电可能出现"新文件名旧内容为空"
        file.sync_all()?;
        drop(file);
        retry_while(is_file_briefly_held, &RENAME_RETRY_DELAYS, || {
            std::fs::rename(&tmp, path)
        })
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// 原子写入（temp + fsync + rename）
pub fn atomic_write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    write_temp_then_rename(path.as_ref(), contents.as_ref(), None)
}

/// 原子写入且权限收敛为 0600（Unix；其余平台等同 atomic_write）
pub fn atomic_write_private(
    path: impl AsRef<Path>,
    contents: impl AsRef<[u8]>,
) -> std::io::Result<()> {
    write_temp_then_rename(path.as_ref(), contents.as_ref(), Some(0o600))
}

/// 把疑似损坏的文件移到旁边保留现场（`<name>.corrupt-<秒级时间戳>`），
/// 供用户/开发者恢复；移动失败不视为致命错误
pub fn quarantine_corrupt_file(path: impl AsRef<Path>) -> Option<PathBuf> {
    let path = path.as_ref();
    if !path.exists() {
        return None;
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("file"));
    name.push(format!(".corrupt-{ts}"));
    let dest = path.with_file_name(name);
    match std::fs::rename(path, &dest) {
        Ok(()) => Some(dest),
        Err(e) => {
            log::warn!("[fsutil] failed to quarantine corrupt file {path:?}: {e}");
            None
        }
    }
}

/// 把文件修改时间刷新为现在（缓存命中时标记最近使用）；失败不影响调用方
pub fn touch_modified(path: impl AsRef<Path>) {
    if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path.as_ref()) {
        let _ = file.set_modified(std::time::SystemTime::now());
    }
}

/// `{ 键: 值 }` 形式的配置文件，路径和格式沿用 tauri-plugin-store，旧文件直接可读。
/// 不用那个插件落盘：它原地截断重写，中途断电留下半截文件，下次又把读不懂的文件当成空的覆盖掉
pub struct JsonStore {
    path: PathBuf,
    /// 读成功后常驻内存；读不出来时保持 None，下次再读
    values: Mutex<Option<Map<String, Value>>>,
}

impl JsonStore {
    /// 同一路径全进程共用一份，否则两份内存各写各的会互相覆盖
    pub fn open(path: PathBuf) -> Arc<Self> {
        static STORES: Mutex<BTreeMap<PathBuf, Arc<JsonStore>>> = Mutex::new(BTreeMap::new());
        let mut stores = STORES.lock().unwrap_or_else(PoisonError::into_inner);
        let store = stores.entry(path.clone()).or_insert_with(|| {
            Arc::new(Self {
                path,
                values: Mutex::new(None),
            })
        });
        Arc::clone(store)
    }

    pub fn get(&self, key: &str) -> std::io::Result<Option<Value>> {
        self.with_values(|values| Ok(values.get(key).cloned()))
    }

    /// 改完立即落盘。写盘失败时内存里仍是新值，随下一次写入补上
    pub fn set(&self, key: &str, value: Value) -> std::io::Result<()> {
        self.with_values(|values| {
            values.insert(key.to_owned(), value);
            self.write(values)
        })
    }

    pub fn remove(&self, key: &str) -> std::io::Result<()> {
        self.with_values(|values| {
            values.remove(key);
            self.write(values)
        })
    }

    fn with_values<R>(
        &self,
        operation: impl FnOnce(&mut Map<String, Value>) -> std::io::Result<R>,
    ) -> std::io::Result<R> {
        let mut values = self.values.lock().unwrap_or_else(PoisonError::into_inner);
        let values = match &mut *values {
            Some(values) => values,
            unread => unread.insert(self.read()?),
        };
        operation(values)
    }

    /// 权限、占用等读取失败原样返回，不能当成空文件，否则下一次写入会清空原有内容
    fn read(&self) -> std::io::Result<Map<String, Value>> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
            Err(error) => return Err(error),
        };
        Ok(serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            let kept = quarantine_corrupt_file(&self.path);
            log::error!(
                "[fsutil] {:?} is not valid JSON ({error}), starting empty; damaged file kept as {kept:?}",
                self.path
            );
            Map::new()
        }))
    }

    fn write(&self, values: &Map<String, Value>) -> std::io::Result<()> {
        atomic_write(&self.path, serde_json::to_vec_pretty(values)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 重新打开文件，相当于重启后再读
    fn reopened(path: &Path) -> JsonStore {
        JsonStore {
            path: path.to_path_buf(),
            values: Mutex::new(None),
        }
    }

    #[test]
    fn json_store_reads_plugin_files_and_keeps_other_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sync-config.json");
        // tauri-plugin-store 写出的样子
        std::fs::write(&path, "{\n  \"a\": {\n    \"x\": 1\n  },\n  \"b\": 2\n}").unwrap();
        let store = reopened(&path);
        assert_eq!(store.get("a").unwrap(), Some(serde_json::json!({ "x": 1 })));
        store.set("b", serde_json::json!(3)).unwrap();
        store.set("c", serde_json::json!("new")).unwrap();
        store.remove("missing").unwrap();
        let written: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            written,
            serde_json::json!({ "a": { "x": 1 }, "b": 3, "c": "new" })
        );
    }

    #[test]
    fn json_store_sets_a_damaged_file_aside_instead_of_overwriting_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, r#"{ "appSettings": { "vol"#).unwrap();
        let store = reopened(&path);
        assert_eq!(store.get("appSettings").unwrap(), None);
        store.set("appSettings", serde_json::json!({})).unwrap();
        let kept: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.to_string_lossy().contains(".corrupt-"))
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(
            std::fs::read_to_string(&kept[0]).unwrap(),
            r#"{ "appSettings": { "vol"#
        );
        assert!(reopened(&path).get("appSettings").unwrap().is_some());
    }

    #[test]
    fn json_store_never_writes_over_a_file_it_could_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        // 目录占住路径，读取必然失败且不是 NotFound
        std::fs::create_dir(&path).unwrap();
        let store = reopened(&path);
        assert!(store.get("a").is_err());
        assert!(store.set("a", serde_json::json!(1)).is_err());
        assert!(path.is_dir());
        // 恢复可读后不需要重启
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, r#"{"a":7}"#).unwrap();
        assert_eq!(store.get("a").unwrap(), Some(serde_json::json!(7)));
    }

    #[test]
    fn json_store_failed_write_leaves_the_file_and_is_retried() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sync-state.json");
        std::fs::write(&path, r#"{"counter":1}"#).unwrap();
        let blocker = temp_path_for(&path);
        std::fs::create_dir(&blocker).unwrap();
        let store = reopened(&path);
        assert!(store.set("counter", serde_json::json!(2)).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"counter":1}"#);
        assert_eq!(store.get("counter").unwrap(), Some(serde_json::json!(2)));
        std::fs::remove_dir(&blocker).unwrap();
        store.set("other", serde_json::json!(true)).unwrap();
        assert_eq!(
            reopened(&path).get("counter").unwrap(),
            Some(serde_json::json!(2))
        );
    }

    #[test]
    fn json_store_is_shared_per_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shared.json");
        let first = JsonStore::open(path.clone());
        let second = JsonStore::open(path);
        first.set("a", serde_json::json!(1)).unwrap();
        second.set("b", serde_json::json!(2)).unwrap();
        assert_eq!(first.get("b").unwrap(), Some(serde_json::json!(2)));
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn a_failed_atomic_write_keeps_the_existing_file() {
        let dir = std::env::temp_dir().join(format!("neri-fsutil-fail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let target = dir.join("list.m3u8");
        // 临时文件的位置被目录占住，写入必然失败
        std::fs::create_dir_all(temp_path_for(&target)).unwrap();
        std::fs::write(&target, "original").unwrap();
        let result = atomic_write(&target, "replacement");
        let kept = std::fs::read_to_string(&target);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(result.is_err());
        assert_eq!(kept.unwrap(), "original");
    }

    #[test]
    fn only_briefly_held_files_are_retried_and_the_attempts_are_bounded() {
        let busy = || std::io::Error::from_raw_os_error(32);
        let is_busy = |error: &std::io::Error| error.raw_os_error() == Some(32);
        let delays = [Duration::ZERO; 3];

        let mut attempts = 0;
        let recovered = retry_while(is_busy, &delays, || {
            attempts += 1;
            if attempts < 3 {
                Err(busy())
            } else {
                Ok(())
            }
        });
        assert!(recovered.is_ok());
        assert_eq!(attempts, 3);

        let mut attempts = 0;
        let held = retry_while(is_busy, &delays, || {
            attempts += 1;
            Err(busy())
        });
        assert_eq!(held.unwrap_err().raw_os_error(), Some(32));
        assert_eq!(attempts, 4);

        let mut attempts = 0;
        let failed = retry_while(is_busy, &delays, || {
            attempts += 1;
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        });
        assert_eq!(failed.unwrap_err().kind(), std::io::ErrorKind::NotFound);
        assert_eq!(attempts, 1);
    }

    /// 回归：杀毒软件扫描刚写好的文件时，替换失败会让这次设置保存直接丢掉
    #[cfg(windows)]
    #[test]
    fn atomic_write_waits_for_a_file_that_is_briefly_held() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(&path, b"old").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            drop(held);
        });
        atomic_write(&path, b"new").unwrap();
        release.join().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
    }

    #[test]
    fn atomic_write_creates_and_replaces() {
        let dir = std::env::temp_dir().join(format!("neri-fsutil-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data.json");
        atomic_write(&path, b"one").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"one");
        atomic_write(&path, b"two").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"two");
        // 目录中不应残留临时文件
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-write"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quarantine_moves_file_aside() {
        let dir = std::env::temp_dir().join(format!("neri-fsutil-q-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("broken.json");
        std::fs::write(&path, b"garbage").unwrap();
        let moved = quarantine_corrupt_file(&path).expect("should quarantine");
        assert!(!path.exists());
        assert!(moved.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn private_write_sets_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("neri-fsutil-p-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("secret.bin");
        atomic_write_private(&path, b"s").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
