// 本地音乐库：用户添加的音乐文件夹 + 持久化曲目索引 + 文件系统监视
//
// - 启动时直接读索引出列表，不再每次整夹重扫读标签
// - 扫描按「大小 + 修改时间」指纹增量复用，只解析新增或改动过的文件
// - 监视走系统原生事件（Windows ReadDirectoryChangesW / macOS FSEvents / Linux inotify），
//   没有轮询；事件静默一段时间后才合并重扫，下载、批量拷贝时不会反复折腾
// - 网络盘等收不到事件的位置靠启动时的一次增量扫描兜底

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use neri_common::events::SharedEventSink;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::scanner::{self, IndexedTrack, ScanSkipped};
use neri_common::error::{AppError, AppResult};
use neri_model::TrackInfo;

const INDEX_FILE: &str = "local-library.json";
const INDEX_VERSION: u32 = 1;
/// 最后一个文件事件之后静默这么久才重扫：拷贝一整张专辑只触发一次
const WATCH_SETTLE: Duration = Duration::from_millis(1500);
/// notify 在 Linux 上靠遍历目录实现递归监视，会跟着符号链接走出音乐文件夹（指到 `/` 时要走遍
/// 整个系统）。那里改为按扫描的同一范围逐个目录监视，其它平台由系统原生递归
const WATCH_EACH_DIRECTORY: bool = cfg!(target_os = "linux");
pub const CHANGED_EVENT: &str = "local-library-changed";
pub const PROGRESS_EVENT: &str = "local-library-progress";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalFolder {
    pub path: String,
    pub added_at: i64,
    /// 上次扫描成功时它是不是挂载点，用来认出没挂载时留下的空目录
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mount_point: Option<bool>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct IndexFile {
    version: u32,
    folders: Vec<LocalFolder>,
    /// 文件夹路径 -> 该文件夹下的曲目
    entries: HashMap<String, Vec<IndexedTrack>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderSummary {
    pub path: String,
    pub added_at: i64,
    pub track_count: usize,
    pub available: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct LocalLibraryTrack {
    #[serde(flatten)]
    track: TrackInfo,
    file_modified_ms: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalLibrarySnapshot {
    pub folders: Vec<FolderSummary>,
    pub tracks: Vec<LocalLibraryTrack>,
    pub scanning: bool,
    pub skipped: Vec<ScanSkipped>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ScanProgress {
    folder: String,
    visited_entries: usize,
    tracks: usize,
    skipped: usize,
    current_path: String,
}

struct LocalLibrary {
    index: IndexFile,
    skipped: Vec<ScanSkipped>,
    /// 最近一次扫描读不了的文件夹，索引沿用之前的
    unavailable: HashSet<String>,
    name_template: Option<String>,
}

struct Runtime {
    library: Mutex<LocalLibrary>,
    /// 串行化索引写盘，写的时候不占用曲库锁
    index_file: Mutex<()>,
    scanning: AtomicBool,
    /// 扫描进行中又来了新的请求：结束后补一轮，保证最后一次改动一定被看到
    rescan_requested: AtomicBool,
    cancelled: AtomicBool,
    watcher: Mutex<Option<RecommendedWatcher>>,
    pending: Mutex<PendingChanges>,
    events: Mutex<Option<SharedEventSink>>,
}

#[derive(Default)]
struct PendingChanges {
    folders: HashSet<String>,
    /// 封面图片变了：这些目录下的曲目要丢掉缓存重新解析（指纹没变也要重新找封面）
    dirty_dirs: HashSet<PathBuf>,
    /// 新出现、还没有监视的目录（见 WATCH_EACH_DIRECTORY）
    new_dirs: HashSet<PathBuf>,
    last_event: Option<Instant>,
}

impl Runtime {
    fn new(index: IndexFile) -> Self {
        Self {
            library: Mutex::new(LocalLibrary {
                index,
                skipped: Vec::new(),
                unavailable: HashSet::new(),
                name_template: None,
            }),
            index_file: Mutex::new(()),
            scanning: AtomicBool::new(false),
            rescan_requested: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            watcher: Mutex::new(None),
            pending: Mutex::new(PendingChanges::default()),
            events: Mutex::new(None),
        }
    }
}

fn runtime() -> &'static Arc<Runtime> {
    static RUNTIME: OnceLock<Arc<Runtime>> = OnceLock::new();
    RUNTIME.get_or_init(|| Arc::new(Runtime::new(load_index())))
}

fn index_path() -> PathBuf {
    crate::db::user_data_dir().join(INDEX_FILE)
}

fn load_index() -> IndexFile {
    let path = index_path();
    let Ok(bytes) = std::fs::read(&path) else {
        return IndexFile {
            version: INDEX_VERSION,
            ..Default::default()
        };
    };
    match serde_json::from_slice::<IndexFile>(&bytes) {
        Ok(index) if index.version == INDEX_VERSION => index,
        Ok(_) => IndexFile {
            version: INDEX_VERSION,
            ..Default::default()
        },
        Err(error) => {
            // 索引只是缓存，坏了就重建；文件夹列表丢了用户还能再加，但先留现场
            let quarantined = neri_common::fsutil::quarantine_corrupt_file(&path);
            log::warn!(target: "local-library", "local library index unreadable ({error}), moved to {quarantined:?}");
            IndexFile {
                version: INDEX_VERSION,
                ..Default::default()
            }
        }
    }
}

/// 调用前要先放开曲库锁。先占住写盘再取内容，最后落盘的一定是最新状态
fn save_index(runtime: &Runtime) {
    let _writing = runtime.index_file.lock();
    let serialized = serde_json::to_vec(&runtime.library.lock().index);
    match serialized {
        Ok(bytes) => {
            if let Err(error) = neri_common::fsutil::atomic_write(index_path(), bytes) {
                log::warn!(target: "local-library", "save local library index failed: {error}");
            }
        }
        Err(error) => {
            log::warn!(target: "local-library", "serialize local library index failed: {error}")
        }
    }
}

fn normalize_folder(path: &str) -> AppResult<String> {
    let canonical = std::fs::canonicalize(path)
        .map_err(|error| AppError::Other(format!("文件夹不可访问: {path}: {error}")))?;
    if !canonical.is_dir() {
        return Err(AppError::Other(format!("不是文件夹: {path}")));
    }
    Ok(strip_verbatim(&canonical))
}

/// Windows canonicalize 会带 `\\?\` 前缀，展示和与播放路径比较时都去掉
pub(crate) fn strip_verbatim(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    text.strip_prefix(r"\\?\")
        .map(str::to_string)
        .unwrap_or_else(|| text.to_string())
}

fn snapshot_of(runtime: &Runtime) -> LocalLibrarySnapshot {
    let mut seen = HashSet::new();
    let mut tracks = Vec::new();
    let mut folders = Vec::new();
    let library = runtime.library.lock();
    for folder in &library.index.folders {
        let entries = library.index.entries.get(&folder.path);
        folders.push(FolderSummary {
            path: folder.path.clone(),
            added_at: folder.added_at,
            track_count: entries.map_or(0, Vec::len),
            available: !library.unavailable.contains(&folder.path),
        });
        // 嵌套添加的文件夹（父子都加了）同一文件只出现一次
        for entry in entries.into_iter().flatten() {
            if seen.insert(entry.track.url.clone()) {
                tracks.push(LocalLibraryTrack {
                    track: entry.track.clone(),
                    file_modified_ms: entry.stamp.modified_ms,
                });
            }
        }
    }
    let skipped = library.skipped.clone();
    // 网络盘失联时访问它可能卡很久，不能占着曲库锁
    drop(library);
    for folder in &mut folders {
        folder.available = folder.available && Path::new(&folder.path).is_dir();
    }
    LocalLibrarySnapshot {
        folders,
        tracks,
        scanning: runtime.scanning.load(Ordering::Acquire),
        skipped,
    }
}

fn emit_changed(runtime: &Runtime) {
    if let Some(app) = runtime.events.lock().clone() {
        let _ = app.emit(CHANGED_EVENT, ());
    }
}

/// 在后台线程上增量扫描指定文件夹（None = 全部），扫描期间新的请求合并为结束后补一轮
fn spawn_scan(runtime: Arc<Runtime>, only: Option<HashSet<String>>, dirty_dirs: HashSet<PathBuf>) {
    if runtime.scanning.swap(true, Ordering::AcqRel) {
        runtime.rescan_requested.store(true, Ordering::Release);
        if !dirty_dirs.is_empty() || only.is_some() {
            let mut pending = runtime.pending.lock();
            pending.dirty_dirs.extend(dirty_dirs);
            pending.folders.extend(only.unwrap_or_default());
        }
        return;
    }
    runtime.cancelled.store(false, Ordering::Release);
    emit_changed(&runtime);
    let worker = Arc::clone(&runtime);
    let spawned = std::thread::Builder::new()
        .name("local-library-scan".into())
        .spawn(move || {
            let runtime = worker;
            run_scan_contained(&runtime, only, dirty_dirs);
            loop {
                runtime.scanning.store(false, Ordering::Release);
                emit_changed(&runtime);
                if !runtime.rescan_requested.swap(false, Ordering::AcqRel) {
                    break;
                }
                if runtime.scanning.swap(true, Ordering::AcqRel) {
                    break;
                }
                let (folders, dirty) = {
                    let mut pending = runtime.pending.lock();
                    (
                        std::mem::take(&mut pending.folders),
                        std::mem::take(&mut pending.dirty_dirs),
                    )
                };
                run_scan_contained(&runtime, (!folders.is_empty()).then_some(folders), dirty);
            }
        });
    if let Err(error) = spawned {
        log::error!(target: "local-library", "could not start the scan thread: {error}");
        runtime.scanning.store(false, Ordering::Release);
        emit_changed(&runtime);
    }
}

/// 扫描线程 panic 后仍要走到收尾：scanning 一直为 true 的话，重启前都不会再扫描
fn run_scan_contained(
    runtime: &Runtime,
    only: Option<HashSet<String>>,
    dirty_dirs: HashSet<PathBuf>,
) {
    let scan = std::panic::AssertUnwindSafe(|| run_scan(runtime, only, dirty_dirs));
    if std::panic::catch_unwind(scan).is_err() {
        log::error!(target: "local-library", "library scan panicked; keeping the previous index");
    }
}

fn run_scan(runtime: &Runtime, only: Option<HashSet<String>>, dirty_dirs: HashSet<PathBuf>) {
    let (targets, template) = {
        let library = runtime.library.lock();
        let targets: Vec<String> = library
            .index
            .folders
            .iter()
            .map(|folder| folder.path.clone())
            .filter(|path| only.as_ref().is_none_or(|set| set.contains(path)))
            .collect();
        (targets, library.name_template.clone())
    };
    let app = runtime.events.lock().clone();
    let dirty_dirs: HashSet<String> = dirty_dirs.iter().map(|dir| comparable_path(dir)).collect();
    let mut skipped_all = Vec::new();
    for folder in targets {
        if runtime.cancelled.load(Ordering::Acquire) {
            break;
        }
        let (indexed, was_mount_point) = {
            let library = runtime.library.lock();
            (
                library
                    .index
                    .entries
                    .get(&folder)
                    .cloned()
                    .unwrap_or_default(),
                library
                    .index
                    .folders
                    .iter()
                    .find(|item| item.path == folder)
                    .and_then(|item| item.mount_point),
            )
        };
        let previous: HashMap<String, IndexedTrack> = indexed
            .into_iter()
            .map(|mut entry| {
                let parent = Path::new(&entry.track.url).parent();
                if parent.is_some_and(|parent| dirty_dirs.contains(&comparable_path(parent))) {
                    entry.stamp.modified_ms = -1;
                }
                (canonical_key(&entry.track.url), entry)
            })
            .collect();
        let folder_for_progress = folder.clone();
        let result = scanner::scan_directory_indexed(
            &folder,
            template.as_deref(),
            &runtime.cancelled,
            &previous,
            |visited, tracks, skipped, path| {
                if let Some(app) = &app {
                    let _ = app.emit(
                        PROGRESS_EVENT,
                        ScanProgress {
                            folder: folder_for_progress.clone(),
                            visited_entries: visited,
                            tracks,
                            skipped,
                            current_path: path.display().to_string(),
                        },
                    );
                }
            },
        );
        let mount_point = scanner::is_mount_point(Path::new(&folder));
        let result = result.and_then(|scan| {
            let emptied = scan.entries.is_empty() && !previous.is_empty();
            if emptied && looks_unmounted(was_mount_point, mount_point) {
                return Err(AppError::Other(format!(
                    "文件夹所在的磁盘没有挂载: {folder}"
                )));
            }
            Ok(scan)
        });
        match result {
            Ok(scan) => {
                let mut library = runtime.library.lock();
                library.unavailable.remove(&folder);
                // 扫描期间文件夹被移除了就丢弃结果
                let indexed = library
                    .index
                    .folders
                    .iter_mut()
                    .find(|item| item.path == folder);
                if let Some(indexed) = indexed {
                    indexed.mount_point = mount_point;
                    let entries = scan
                        .entries
                        .into_iter()
                        .map(|mut entry| {
                            entry.track.url = strip_verbatim(Path::new(&entry.track.url));
                            entry.track.id = format!("local:{}", entry.track.url);
                            entry
                        })
                        .collect();
                    library.index.entries.insert(folder.clone(), entries);
                    drop(library);
                    save_index(runtime);
                }
                if scan.parsed > 0 {
                    log::info!(target: "local-library", "rescanned {folder}: {} file(s) parsed", scan.parsed);
                }
                skipped_all.extend(scan.skipped);
            }
            Err(error) => {
                // 文件夹暂时不可用（移动硬盘没插、网络盘断开）：保留上次索引，不清空
                log::warn!(target: "local-library", "scan {folder} failed: {error}");
                if !runtime.cancelled.load(Ordering::Acquire) {
                    runtime.library.lock().unavailable.insert(folder.clone());
                }
                skipped_all.push(ScanSkipped {
                    path: folder.clone(),
                    reason: error.to_string(),
                });
            }
        }
    }
    runtime.library.lock().skipped = skipped_all;
}

/// 挂载点没挂载时是一个读得到的空目录。不知道它以前是不是挂载点时按没挂载处理，宁可留着旧索引
fn looks_unmounted(was_mount_point: Option<bool>, is_mount_point: Option<bool>) -> bool {
    is_mount_point == Some(false) && was_mount_point != Some(false)
}

fn canonical_key(path: &str) -> String {
    std::fs::canonicalize(path)
        .map(|canonical| canonical.to_string_lossy().to_string())
        .unwrap_or_else(|_| path.to_string())
}

/// Windows、macOS 默认文件系统不分大小写，Linux 分：/Music/A.flac 与 /Music/a.flac 是两首歌
const CASE_INSENSITIVE_PATHS: bool = cfg!(any(windows, target_os = "macos"));

fn comparable_path(path: &Path) -> String {
    let path = strip_verbatim(path);
    if CASE_INSENSITIVE_PATHS {
        path.to_lowercase()
    } else {
        path
    }
}

/// 父子文件夹都加进曲库时各自存了一份条目，文件变化要让每一份都重扫
fn folders_containing(runtime: &Runtime, path: &Path) -> Vec<String> {
    let text = strip_verbatim(path);
    let library = runtime.library.lock();
    library
        .index
        .folders
        .iter()
        .filter(|folder| starts_with_folder(&text, &folder.path))
        .map(|folder| folder.path.clone())
        .collect()
}

fn starts_with_folder(path: &str, folder: &str) -> bool {
    let (path, folder) = if CASE_INSENSITIVE_PATHS {
        (path.to_lowercase(), folder.to_lowercase())
    } else {
        (path.to_string(), folder.to_string())
    };
    // 去掉根目录和目录末尾的分隔符，Unix 文件名里的反斜杠仍需保留
    let folder = folder.trim_end_matches(std::path::is_separator);
    path == folder
        || path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with(std::path::is_separator))
}

fn on_fs_event(result: notify::Result<notify::Event>) {
    let Ok(event) = result else { return };
    if matches!(event.kind, notify::EventKind::Access(_)) {
        return;
    }
    let runtime = runtime();
    let mut touched = false;
    for path in &event.paths {
        let new_directory = WATCH_EACH_DIRECTORY && is_new_directory(&event.kind, path);
        let relevant = new_directory
            || scanner::is_audio_path(path)
            || scanner::is_image_path(path)
            // 目录增删改名没有扩展名
            || path.extension().is_none();
        if !relevant || path.components().any(|part| part.as_os_str() == ".tmp") {
            continue;
        }
        let folders = folders_containing(runtime, path);
        if folders.is_empty() {
            continue;
        }
        let mut pending = runtime.pending.lock();
        pending.folders.extend(folders);
        if new_directory {
            pending.new_dirs.insert(path.clone());
        }
        if scanner::is_image_path(path) {
            if let Some(parent) = path.parent() {
                pending.dirty_dirs.insert(parent.to_path_buf());
                // 封面子目录（Covers/）变了影响的是上一级目录的曲目
                if let Some(grand) = parent.parent() {
                    pending.dirty_dirs.insert(grand.to_path_buf());
                }
            }
        }
        pending.last_event = Some(Instant::now());
        touched = true;
    }
    if touched {
        ensure_settle_thread();
    }
}

fn is_new_directory(kind: &notify::EventKind, path: &Path) -> bool {
    use notify::event::{CreateKind, ModifyKind, RenameMode};
    match kind {
        notify::EventKind::Create(CreateKind::Folder) => true,
        // 移进来的可能是文件，也可能是指向别处的链接
        notify::EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
            std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
        }
        _ => false,
    }
}

/// 事件静默 WATCH_SETTLE 后把累计的变化交给一次扫描
fn ensure_settle_thread() {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::Builder::new()
        .name("local-library-settle".into())
        .spawn(|| {
            let runtime = runtime();
            loop {
                std::thread::sleep(WATCH_SETTLE / 3);
                let ready = {
                    let mut pending = runtime.pending.lock();
                    match pending.last_event {
                        Some(at) if at.elapsed() >= WATCH_SETTLE => {
                            pending.last_event = None;
                            Some((
                                std::mem::take(&mut pending.folders),
                                std::mem::take(&mut pending.dirty_dirs),
                                std::mem::take(&mut pending.new_dirs),
                            ))
                        }
                        Some(_) => None,
                        None => {
                            RUNNING.store(false, Ordering::Release);
                            return;
                        }
                    }
                };
                if let Some((folders, dirty, new_dirs)) = ready {
                    // 先监视再扫描，期间放进新目录的文件两边至少有一边看得到
                    for directory in &new_dirs {
                        watch_each_directory(runtime, directory);
                    }
                    if !folders.is_empty() {
                        spawn_scan(Arc::clone(runtime), Some(folders), dirty);
                    }
                }
            }
        })
        .ok();
}

fn rebuild_watcher(runtime: &Runtime) {
    let mut slot = runtime.watcher.lock();
    *slot = None;
    let folders: Vec<String> = runtime
        .library
        .lock()
        .index
        .folders
        .iter()
        .map(|folder| folder.path.clone())
        .collect();
    if folders.is_empty() {
        return;
    }
    let mut watcher = match notify::recommended_watcher(on_fs_event) {
        Ok(watcher) => watcher,
        Err(error) => {
            log::warn!(target: "local-library", "file watcher unavailable: {error}");
            return;
        }
    };
    if !WATCH_EACH_DIRECTORY {
        for folder in &folders {
            if let Err(error) = watcher.watch(Path::new(folder), RecursiveMode::Recursive) {
                log::warn!(target: "local-library", "watch {folder} failed: {error}");
            }
        }
    }
    *slot = Some(watcher);
    drop(slot);
    if WATCH_EACH_DIRECTORY {
        for folder in &folders {
            watch_each_directory(runtime, Path::new(folder));
        }
    }
}

/// 遍历可能很久（大目录、网络盘），期间不占着监视器，移除文件夹等操作才不会跟着等
fn watch_each_directory(runtime: &Runtime, root: &Path) {
    for directory in scanner::library_directories(root) {
        let result = match runtime.watcher.lock().as_mut() {
            Some(watcher) => watcher.watch(&directory, RecursiveMode::NonRecursive),
            None => return,
        };
        if let Err(error) = result {
            log::warn!(target: "local-library", "watch {} failed: {error}", directory.display());
            // 到了系统的监视数量上限，后面的目录也加不上，靠启动时的扫描兜底
            if matches!(error.kind, notify::ErrorKind::MaxFilesWatch) {
                return;
            }
        }
    }
}

/// 应用启动时调用：接上事件出口、开始监视，并在后台做一次增量校对。
/// 读索引、建立监视都要访问磁盘，慢盘或失联的网络盘不能拖住启动，所以全部放到后台线程
pub fn start(events: SharedEventSink) {
    let spawned = std::thread::Builder::new()
        .name("local-library-start".into())
        .spawn(move || {
            let runtime = runtime();
            *runtime.events.lock() = Some(events);
            rebuild_watcher(runtime);
            if !runtime.library.lock().index.folders.is_empty() {
                spawn_scan(Arc::clone(runtime), None, HashSet::new());
            }
        });
    if let Err(error) = spawned {
        log::error!(target: "local-library", "could not start the local library: {error}");
    }
}

pub fn snapshot() -> LocalLibrarySnapshot {
    snapshot_of(runtime())
}

pub fn folder_paths() -> Vec<String> {
    let library = runtime().library.lock();
    let folders = library.index.folders.iter();
    folders.map(|folder| folder.path.clone()).collect()
}

pub fn set_name_template(template: Option<String>) {
    runtime().library.lock().name_template = template.filter(|value| !value.trim().is_empty());
}

pub fn add_folder(path: &str) -> AppResult<LocalLibrarySnapshot> {
    let normalized = normalize_folder(path)?;
    let mount_point = scanner::is_mount_point(Path::new(&normalized));
    let runtime = runtime();
    {
        let mut library = runtime.library.lock();
        if library
            .index
            .folders
            .iter()
            .any(|folder| folder.path == normalized)
        {
            drop(library);
            return Ok(snapshot_of(runtime));
        }
        library.index.folders.push(LocalFolder {
            path: normalized.clone(),
            added_at: chrono::Utc::now().timestamp_millis(),
            mount_point,
        });
    }
    save_index(runtime);
    rebuild_watcher(runtime);
    spawn_scan(
        Arc::clone(runtime),
        Some(HashSet::from([normalized])),
        HashSet::new(),
    );
    Ok(snapshot_of(runtime))
}

pub fn remove_folder(path: &str) -> LocalLibrarySnapshot {
    let runtime = runtime();
    {
        let mut library = runtime.library.lock();
        library.index.folders.retain(|folder| folder.path != path);
        library.index.entries.remove(path);
        library.unavailable.remove(path);
    }
    save_index(runtime);
    rebuild_watcher(runtime);
    emit_changed(runtime);
    snapshot_of(runtime)
}

/// `full`：作废全部指纹强制重读标签，给外部批量改了标签却没改修改时间的情况用
pub fn rescan(full: bool) -> LocalLibrarySnapshot {
    let runtime = runtime();
    if full {
        let mut library = runtime.library.lock();
        for entries in library.index.entries.values_mut() {
            for entry in entries.iter_mut() {
                entry.stamp.modified_ms = -1;
            }
        }
    }
    spawn_scan(Arc::clone(runtime), None, HashSet::new());
    snapshot_of(runtime)
}

pub fn cancel() {
    runtime().cancelled.store(true, Ordering::Release);
}

/// 标签编辑后同步更新索引里的那一条，不必等监视器回调
pub fn update_track_tags(file_path: &str, title: &str, artist: &str, album: &str) {
    let runtime = runtime();
    let stamp = std::fs::metadata(file_path)
        .ok()
        .map(|metadata| scanner::FileStamp::of(&metadata));
    let edited = comparable_path(Path::new(file_path));
    let mut library = runtime.library.lock();
    let mut changed = false;
    for entries in library.index.entries.values_mut() {
        for entry in entries
            .iter_mut()
            .filter(|entry| comparable_path(Path::new(&entry.track.url)) == edited)
        {
            entry.track.title = title.to_string();
            entry.track.artist = artist.to_string();
            entry.track.album = album.to_string();
            if let Some(stamp) = stamp {
                entry.stamp = stamp;
            }
            changed = true;
        }
    }
    drop(library);
    if changed {
        save_index(runtime);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 回归：只重扫最内层文件夹时，外层那份旧条目会让删掉的歌继续留在曲库里
    #[test]
    fn a_change_inside_nested_folders_marks_every_registered_ancestor() {
        let folder = |path: &str| LocalFolder {
            path: path.into(),
            added_at: 1,
            mount_point: None,
        };
        let runtime = Runtime::new(IndexFile {
            version: INDEX_VERSION,
            folders: vec![
                folder("/music"),
                folder("/music/live"),
                folder("/music/live2"),
                folder("/other"),
            ],
            entries: Default::default(),
        });
        assert_eq!(
            folders_containing(&runtime, Path::new("/music/live/a.flac")),
            ["/music", "/music/live"]
        );
        assert!(folders_containing(&runtime, Path::new("/elsewhere/a.flac")).is_empty());
    }

    #[test]
    fn snapshot_exposes_each_files_modification_time_without_changing_track_metadata() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().to_string_lossy().to_string();
        let track = |name: &str| TrackInfo {
            id: format!("local:{name}"),
            title: name.into(),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_ms: 1000,
            source: neri_model::TrackSource::Local,
            url: root.path().join(name).to_string_lossy().to_string(),
            cover_url: None,
            added_at: 7,
            sync_payload: None,
            playlist_key: None,
        };
        let runtime = Runtime::new(IndexFile {
            version: INDEX_VERSION,
            folders: vec![LocalFolder {
                path: folder.clone(),
                added_at: 1,
                mount_point: None,
            }],
            entries: HashMap::from([(
                folder,
                vec![
                    IndexedTrack {
                        track: track("a.flac"),
                        stamp: scanner::FileStamp {
                            size: 10,
                            modified_ms: 1234,
                        },
                    },
                    IndexedTrack {
                        track: track("b.flac"),
                        stamp: scanner::FileStamp {
                            size: 20,
                            modified_ms: 5678,
                        },
                    },
                ],
            )]),
        });

        let snapshot = serde_json::to_value(snapshot_of(&runtime)).unwrap();
        assert_eq!(snapshot["tracks"][0]["id"], "local:a.flac");
        assert_eq!(snapshot["tracks"][0]["file_modified_ms"], 1234);
        assert_eq!(snapshot["tracks"][1]["id"], "local:b.flac");
        assert_eq!(snapshot["tracks"][1]["file_modified_ms"], 5678);
        assert_eq!(snapshot["tracks"][0]["duration_ms"], 1000);
        assert_eq!(snapshot["tracks"][0]["added_at"], 7);
        assert!(
            snapshot["tracks"][0].get("track").is_none(),
            "track metadata stays flattened for existing clients"
        );
    }

    fn index_with(folder: &str, mount_point: Option<bool>, names: &[&str]) -> IndexFile {
        let entry = |name: &&str| IndexedTrack {
            track: TrackInfo {
                id: format!("local:{folder}/{name}"),
                title: name.to_string(),
                artist: String::new(),
                album: String::new(),
                duration_ms: 1,
                source: neri_model::TrackSource::Local,
                url: format!("{folder}/{name}"),
                cover_url: None,
                added_at: 1,
                sync_payload: None,
                playlist_key: None,
            },
            stamp: scanner::FileStamp {
                size: 1,
                modified_ms: 1,
            },
        };
        IndexFile {
            version: INDEX_VERSION,
            folders: vec![LocalFolder {
                path: folder.to_string(),
                added_at: 1,
                mount_point,
            }],
            entries: HashMap::from([(folder.to_string(), names.iter().map(entry).collect())]),
        }
    }

    /// 没挂载的挂载点是一个读得到的空目录，不能和「用户清空了文件夹」混为一谈
    #[cfg(unix)]
    #[test]
    fn an_empty_mount_point_keeps_the_index_but_an_emptied_folder_does_not() {
        let root = tempfile::tempdir().unwrap();
        let folder = normalize_folder(root.path().to_str().unwrap()).unwrap();
        for (was_mount_point, kept) in [(Some(true), 2), (None, 2), (Some(false), 0)] {
            let runtime = Runtime::new(index_with(&folder, was_mount_point, &["a.aac", "b.aac"]));
            run_scan(&runtime, None, HashSet::new());
            let snapshot = snapshot_of(&runtime);
            assert_eq!(snapshot.tracks.len(), kept, "{was_mount_point:?}");
            assert_eq!(snapshot.folders[0].available, kept == 0);
            assert_eq!(snapshot.skipped.len(), usize::from(kept > 0));
        }

        // 磁盘重新挂上、内容读得到之后恢复正常
        std::fs::write(
            root.path().join("a.aac"),
            include_bytes!("../../../neri-playback/src/fixtures/hls-silence.aac"),
        )
        .unwrap();
        let runtime = Runtime::new(index_with(&folder, Some(true), &["a.aac", "b.aac"]));
        runtime.library.lock().unavailable.insert(folder.clone());
        run_scan(&runtime, None, HashSet::new());
        let snapshot = snapshot_of(&runtime);
        assert_eq!(snapshot.tracks.len(), 1);
        assert!(snapshot.folders[0].available);
    }

    #[cfg(unix)]
    #[test]
    fn mount_points_are_told_apart_from_ordinary_directories() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(scanner::is_mount_point(root.path()), Some(false));
        assert_eq!(scanner::is_mount_point(Path::new("/")), Some(true));
        assert_eq!(scanner::is_mount_point(Path::new("/dev")), Some(true));
        assert_eq!(scanner::is_mount_point(&root.path().join("missing")), None);
    }

    #[test]
    fn a_changed_cover_makes_only_its_directory_reparse() {
        let root = tempfile::tempdir().unwrap();
        for album in ["one", "two"] {
            std::fs::create_dir(root.path().join(album)).unwrap();
            std::fs::write(
                root.path().join(album).join("a.aac"),
                include_bytes!("../../../neri-playback/src/fixtures/hls-silence.aac"),
            )
            .unwrap();
        }
        let folder = normalize_folder(root.path().to_str().unwrap()).unwrap();
        let runtime = Runtime::new(index_with(&folder, None, &[]));
        run_scan(&runtime, None, HashSet::new());
        for entry in runtime
            .library
            .lock()
            .index
            .entries
            .get_mut(&folder)
            .unwrap()
        {
            entry.track.title = "Cached".into();
        }
        let dirty = HashSet::from([Path::new(&folder).join("one")]);
        run_scan(&runtime, None, dirty);
        let tracks = snapshot_of(&runtime).tracks;
        assert_eq!(tracks.len(), 2);
        for item in tracks {
            let reparsed = item.track.url.contains("one");
            assert_eq!(item.track.title != "Cached", reparsed);
        }
    }

    /// 逐个目录监视时：子目录和后来新建的目录都看得到，符号链接指向的外部目录不监视
    #[cfg(target_os = "linux")]
    #[test]
    fn watching_covers_nested_and_new_directories_but_not_link_targets() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("Artist/Album")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();

        let (sender, events) = std::sync::mpsc::channel();
        let runtime = Runtime::new(IndexFile::default());
        *runtime.watcher.lock() = notify::recommended_watcher(sender).ok();
        watch_each_directory(&runtime, root.path());
        // 列目录本身会报告「打开」，与 on_fs_event 一样不算变化
        let next_change = |deadline: Instant| loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let event: notify::Event = events.recv_timeout(left).ok()?.unwrap();
            if !matches!(event.kind, notify::EventKind::Access(_)) {
                return Some(event);
            }
        };
        let wait_for = |name: &str| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while let Some(event) = next_change(deadline) {
                if let Some(path) = event.paths.iter().find(|path| path.ends_with(name)) {
                    return Some((is_new_directory(&event.kind, path), path.clone()));
                }
            }
            None
        };

        std::fs::write(outside.path().join("outside.mp3"), b"x").unwrap();
        std::fs::write(root.path().join("Artist/Album/a.mp3"), b"x").unwrap();
        let first = next_change(Instant::now() + Duration::from_secs(5)).unwrap();
        assert!(
            first.paths[0].ends_with("Artist/Album/a.mp3"),
            "the file behind the link was written first and must not be reported: {first:?}"
        );

        let created = root.path().join("Vol. 2");
        std::fs::create_dir(&created).unwrap();
        assert_eq!(wait_for("Vol. 2"), Some((true, created.clone())));
        watch_each_directory(&runtime, &created);
        std::fs::write(created.join("b.mp3"), b"x").unwrap();
        assert!(wait_for("Vol. 2/b.mp3").is_some());

        // 移动目录报告的是改名，同样要补上监视；移进来的文件和链接不算目录
        let moved = root.path().join("Moved.Dir");
        std::fs::rename(&created, &moved).unwrap();
        let renamed = std::iter::from_fn(|| wait_for("Moved.Dir")).find(|(new, _)| *new);
        assert_eq!(renamed, Some((true, moved)));
    }

    #[test]
    fn folder_prefix_requires_a_separator_boundary() {
        assert!(starts_with_folder("/music/a/song.mp3", "/music/a"));
        assert!(starts_with_folder("/music/a", "/music/a"));
        assert!(!starts_with_folder("/music/ab/song.mp3", "/music/a"));
    }

    #[test]
    fn folder_prefix_matches_root_and_trailing_separators() {
        assert!(starts_with_folder("/music/song.mp3", "/"));
        assert!(starts_with_folder("/", "/"));
        assert!(starts_with_folder("/music/song.mp3", "/music/"));
        assert!(!starts_with_folder("/music-other/song.mp3", "/music/"));
    }

    #[cfg(windows)]
    #[test]
    fn folder_prefix_matches_windows_drive_and_unc_roots() {
        assert!(starts_with_folder(r"D:\Music\song.mp3", r"D:\"));
        assert!(starts_with_folder(r"d:\music\song.mp3", r"D:\Music\"));
        assert!(starts_with_folder(r"\\nas\music\song.mp3", r"\\nas\music\"));
        assert!(!starts_with_folder(r"D:\Musical\song.mp3", r"D:\Music\"));
    }

    #[cfg(not(windows))]
    #[test]
    fn folder_prefix_preserves_literal_backslashes_in_unix_names() {
        assert!(starts_with_folder(r"/music\/song.mp3", r"/music\"));
        assert!(!starts_with_folder("/music/song.mp3", r"/music\"));
        assert!(!starts_with_folder(r"/music\other/song.mp3", "/music"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_path_comparisons_preserve_case() {
        assert_ne!(
            comparable_path(Path::new("/Music/A.flac")),
            comparable_path(Path::new("/Music/a.flac"))
        );
        assert!(!starts_with_folder("/Music/song.mp3", "/music"));
    }

    #[test]
    fn verbatim_prefix_is_removed_for_display() {
        assert_eq!(strip_verbatim(Path::new(r"\\?\D:\Music")), r"D:\Music");
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\UNC\nas\music")),
            r"\\nas\music"
        );
        assert_eq!(
            strip_verbatim(Path::new("/Users/me/Music")),
            "/Users/me/Music"
        );
    }

    #[test]
    fn incremental_scan_reuses_unchanged_files_and_drops_removed_ones() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("a.aac");
        let second = root.path().join("b.aac");
        std::fs::write(
            &first,
            include_bytes!("../../../neri-playback/src/fixtures/hls-silence.aac"),
        )
        .unwrap();
        std::fs::write(
            &second,
            include_bytes!("../../../neri-playback/src/fixtures/hls-silence.aac"),
        )
        .unwrap();
        let dir = root.path().to_str().unwrap();
        let never = AtomicBool::new(false);

        let initial =
            scanner::scan_directory_indexed(dir, None, &never, &HashMap::new(), |_, _, _, _| {})
                .unwrap();
        assert_eq!(initial.entries.len(), 2);
        assert_eq!(initial.parsed, 2);

        let previous: HashMap<String, IndexedTrack> = initial
            .entries
            .iter()
            .map(|entry| (entry.track.url.clone(), entry.clone()))
            .collect();
        let again =
            scanner::scan_directory_indexed(dir, None, &never, &previous, |_, _, _, _| {}).unwrap();
        assert_eq!(again.entries.len(), 2);
        assert_eq!(again.parsed, 0, "指纹没变的文件不应重新解析");

        std::fs::remove_file(&second).unwrap();
        let after_delete =
            scanner::scan_directory_indexed(dir, None, &never, &previous, |_, _, _, _| {}).unwrap();
        assert_eq!(after_delete.entries.len(), 1);
        assert_eq!(after_delete.parsed, 0);
    }
}
