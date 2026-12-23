use super::neural_cmd::{ALIGNMENT_CACHE_DIR, MODEL_DIR};
use crate::settings::media_cache::{
    self, ExistingCacheAction, MediaCacheLocation, RelocationReport,
};
use crate::settings::store;
use neri_common::error::{AppError, AppResult};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Copy, Default)]
struct FileStats {
    size_bytes: u64,
    file_count: u64,
}

impl std::ops::AddAssign for FileStats {
    fn add_assign(&mut self, rhs: Self) {
        self.size_bytes = self.size_bytes.saturating_add(rhs.size_bytes);
        self.file_count = self.file_count.saturating_add(rhs.file_count);
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsageItem {
    pub id: String,
    pub size_bytes: u64,
    pub file_count: u64,
    pub path: Option<String>,
    pub cache_kind: Option<String>,
    /// 存在用户数据库里的条目按记录数展示（对齐 Android databaseRecordCount）
    pub record_count: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsageSection {
    pub id: String,
    pub items: Vec<StorageUsageItem>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsageSummary {
    pub sections: Vec<StorageUsageSection>,
    pub total_size_bytes: u64,
    pub total_file_count: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StorageCacheClearOptions {
    pub audio_cache: bool,
    pub image_cache: bool,
    pub download_staging: bool,
    pub shared_media: bool,
    pub platform_list: bool,
    pub server_browse: bool,
    pub lyrics_cache: bool,
}

impl Default for StorageCacheClearOptions {
    fn default() -> Self {
        Self {
            audio_cache: true,
            image_cache: true,
            download_staging: false,
            shared_media: false,
            platform_list: false,
            server_browse: false,
            lyrics_cache: false,
        }
    }
}

/// WebView2 配置目录（localStorage、IndexedDB、Cookie）与调试版凭据库都放在缓存目录里，
/// 它们是应用数据而不是可清理缓存
fn webview_data_paths(app_cache_dir: Option<&Path>) -> Vec<PathBuf> {
    let Some(root) = app_cache_dir else {
        return Vec::new();
    };
    let mut paths = vec![root.join("EBWebView")];
    if let Ok(entries) = fs::read_dir(root) {
        paths.extend(entries.flatten().map(|entry| entry.path()).filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("debug-"))
        }));
    }
    paths
}

/// 下载目录里没下完的文件：`.tmp` 里的 `.part`，以及根目录里的 `.reserve` 占位。
/// 只认这两处，用户可能把 ~/Downloads 设成下载目录，别处的 `.part` 是其它程序的
fn download_staging_files(root: &Path) -> Vec<PathBuf> {
    [(root.join(".tmp"), "part"), (root.to_path_buf(), "reserve")]
        .into_iter()
        .filter_map(|(folder, extension)| Some((fs::read_dir(folder).ok()?, extension)))
        .flat_map(|(entries, extension)| {
            entries.flatten().filter_map(move |entry| {
                let path = entry.path();
                (entry.file_type().is_ok_and(|kind| kind.is_file())
                    && path.extension().and_then(|value| value.to_str()) == Some(extension))
                .then_some(path)
            })
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageClearResult {
    pub cleared_bytes: u64,
    pub deleted_files: u64,
    pub failed_count: u64,
}

#[tauri::command]
pub async fn get_storage_usage(
    app: AppHandle,
    download_dir: Option<String>,
) -> AppResult<StorageUsageSummary> {
    let app_data_dir = app.path().app_data_dir().ok();
    let app_cache_dir = app.path().app_cache_dir().ok();
    let download_roots = download_roots(default_download_dirs(&app), download_dir.as_deref());
    let media_root = media_cache::media_cache_root(&app);

    let playback_cache = media_root
        .as_ref()
        .map(|dir| dir.join(media_cache::PLAYBACK_AUDIO_DIR));
    let image_cache = child_paths(app_data_dir.as_deref(), &["covers", "thumbnails"]);
    let image_cache = append_child_path(
        image_cache,
        media_root.as_deref(),
        media_cache::IMAGE_CACHE_DIR,
    );
    let download_staging = child_paths(app_data_dir.as_deref(), &["temp"]);
    let download_staging = append_child_path(
        download_staging,
        app_cache_dir.as_deref(),
        "download_staging",
    );
    let shared_media = child_paths(app_data_dir.as_deref(), &["shared_media"]);
    let shared_media = append_child_path(
        shared_media,
        app_cache_dir.as_deref(),
        "shared_media_exports",
    );
    let platform_list = child_paths(
        app_data_dir.as_deref(),
        &[
            "netease_playlist_cache",
            "bili_favorite_cache",
            "youtube_music_playlist_cache",
        ],
    );
    let webview_data = webview_data_paths(app_cache_dir.as_deref());
    let mut classified_cache_paths = image_cache.clone();
    classified_cache_paths.extend(download_staging.iter().cloned());
    classified_cache_paths.extend(shared_media.iter().cloned());
    classified_cache_paths.extend(platform_list.iter().cloned());
    classified_cache_paths.extend(webview_data.iter().cloned());
    if let Some(path) = playback_cache.as_ref() {
        classified_cache_paths.push(path.clone());
    }
    // 逐字对齐的结果和歌词缓存一起显示、一起清
    let alignments = app_cache_dir
        .as_ref()
        .map(|dir| dir.join(ALIGNMENT_CACHE_DIR));
    let alignment_files = alignments
        .as_deref()
        .map(|path| stats_for_path(path, &[]))
        .unwrap_or_default();
    classified_cache_paths.extend(alignments);

    // 数据库内的缓存与下载索引按估算字节归属到各自条目，剩余部分才计入用户数据库
    let user_database = neri_library::db::database_files(
        &neri_library::db::user_data_dir().join(neri_library::db::DATABASE_FILE),
    );
    let database_stats = user_database
        .iter()
        .fold(FileStats::default(), |mut total, path| {
            total += stats_for_path(path, &[]);
            total
        });
    let mut unattributed = database_stats.size_bytes;
    let mut attribute = |(bytes, records): (u64, u64)| {
        let bytes = bytes.min(unattributed);
        unattributed -= bytes;
        (bytes, records)
    };
    let (detail_bytes, detail_records) = attribute(database_usage(|connection| {
        neri_library::db::cache::usage(connection, neri_library::db::cache::PLATFORM_DETAIL_BUCKET)
    }));
    let (server_bytes, server_records) = attribute(database_usage(|connection| {
        neri_library::db::cache::usage(connection, neri_library::db::cache::SERVER_BROWSE_BUCKET)
    }));
    let (lyrics_bytes, lyrics_records) = attribute(database_usage(|connection| {
        neri_library::db::cache::usage(connection, neri_library::db::cache::LYRICS_BUCKET)
    }));
    let (index_bytes, index_records) =
        attribute(database_usage(super::download_cmd::catalog::usage));

    let downloads = scan_download_roots(&download_roots);
    let platform_list_files =
        aggregate_item("platform_list_cache", &platform_list, Some("platform_list"));
    let staging_files = aggregate_item(
        "download_staging",
        &download_staging,
        Some("download_staging"),
    );
    let other_cache = other_cache_item(app_cache_dir.as_deref(), &classified_cache_paths);
    let mut sections = vec![StorageUsageSection {
        id: "cleanable_cache".into(),
        items: vec![
            usage_item("audio_cache", playback_cache.as_deref(), Some("audio")),
            aggregate_item("image_cache", &image_cache, Some("image")),
            StorageUsageItem {
                size_bytes: staging_files
                    .size_bytes
                    .saturating_add(downloads.staging.size_bytes),
                file_count: staging_files
                    .file_count
                    .saturating_add(downloads.staging.file_count),
                ..staging_files
            },
            aggregate_item("shared_media", &shared_media, Some("shared_media")),
            StorageUsageItem {
                size_bytes: platform_list_files.size_bytes.saturating_add(detail_bytes),
                record_count: Some(detail_records),
                ..platform_list_files
            },
            StorageUsageItem {
                cache_kind: Some("server_browse".into()),
                ..database_item("server_browse_cache", server_bytes, server_records)
            },
            StorageUsageItem {
                size_bytes: lyrics_bytes.saturating_add(alignment_files.size_bytes),
                record_count: Some(lyrics_records),
                ..stats_item("lyrics_cache", alignment_files, None, Some("lyrics"))
            },
            other_cache,
        ],
    }];

    sections.push(StorageUsageSection {
        id: "downloads".into(),
        items: vec![
            stats_item("downloaded_music", downloads.music, None, None),
            stats_item("downloaded_lyrics", downloads.lyrics, None, None),
            database_item("download_index", index_bytes, index_records),
        ],
    });

    let diagnostics = child_paths(
        app_data_dir.as_deref(),
        &["logs", "crashes", "error_logs", "crash-reports"],
    );
    sections.push(StorageUsageSection {
        id: "diagnostics".into(),
        items: vec![
            aggregate_item("logs", &diagnostics[..2.min(diagnostics.len())], None),
            aggregate_item("crash_logs", &diagnostics[2.min(diagnostics.len())..], None),
        ],
    });

    let local_covers = app_data_dir.as_ref().map(|dir| dir.join("local-covers"));
    let custom_background = app_data_dir.as_ref().map(|dir| dir.join("background"));
    let neural_models = app_data_dir.as_ref().map(|dir| dir.join(MODEL_DIR));
    let mut known_data = known_data_paths(
        &image_cache,
        &download_staging,
        &shared_media,
        &platform_list,
        &download_roots,
        local_covers.as_deref(),
        custom_background.as_deref(),
        &user_database,
    );
    known_data.extend(neural_models.clone());
    sections.push(StorageUsageSection {
        id: "app_data".into(),
        items: vec![
            usage_item("local_covers", local_covers.as_deref(), None),
            usage_item("custom_background", custom_background.as_deref(), None),
            usage_item("neural_models", neural_models.as_deref(), None),
            aggregate_item("webview_data", &webview_data, None),
            // 已归属到缓存与下载索引的页面不再重复计入用户数据库，合计才不会双算
            StorageUsageItem {
                size_bytes: unattributed,
                ..stats_item(
                    "playlist_data",
                    database_stats,
                    Some(user_database[0].to_string_lossy().into_owned()),
                    None,
                )
            },
            other_app_data_item(app_data_dir.as_deref(), &known_data),
        ],
    });

    let total_size_bytes = sections
        .iter()
        .flat_map(|section| section.items.iter())
        .map(|item| item.size_bytes)
        .sum();
    let total_file_count = sections
        .iter()
        .flat_map(|section| section.items.iter())
        .map(|item| item.file_count)
        .sum();

    Ok(StorageUsageSummary {
        sections,
        total_size_bytes,
        total_file_count,
    })
}

#[tauri::command]
pub async fn clear_storage_cache(
    app: AppHandle,
    options: StorageCacheClearOptions,
    download_dir: Option<String>,
) -> AppResult<StorageClearResult> {
    let app_data_dir = app.path().app_data_dir().ok();
    let app_cache_dir = app.path().app_cache_dir().ok();
    let media_root = media_cache::media_cache_root(&app);
    let playback_cache = media_root
        .as_ref()
        .map(|dir| dir.join(media_cache::PLAYBACK_AUDIO_DIR));
    let image_cache = append_child_path(
        child_paths(app_data_dir.as_deref(), &["covers", "thumbnails"]),
        media_root.as_deref(),
        media_cache::IMAGE_CACHE_DIR,
    );
    let download_staging = append_child_path(
        child_paths(app_data_dir.as_deref(), &["temp"]),
        app_cache_dir.as_deref(),
        "download_staging",
    );
    let shared_media = append_child_path(
        child_paths(app_data_dir.as_deref(), &["shared_media"]),
        app_cache_dir.as_deref(),
        "shared_media_exports",
    );
    let platform_list = child_paths(
        app_data_dir.as_deref(),
        &[
            "netease_playlist_cache",
            "bili_favorite_cache",
            "youtube_music_playlist_cache",
        ],
    );

    let mut targets = Vec::new();
    if options.audio_cache {
        targets.extend(playback_cache.clone());
    }
    if options.image_cache {
        targets.extend(image_cache);
    }
    if options.download_staging {
        targets.extend(download_staging);
    }
    if options.shared_media {
        targets.extend(shared_media);
    }
    if options.platform_list {
        targets.extend(platform_list);
    }
    if options.lyrics_cache {
        targets.extend(
            app_cache_dir
                .as_ref()
                .map(|dir| dir.join(ALIGNMENT_CACHE_DIR)),
        );
    }

    let mut result = StorageClearResult {
        cleared_bytes: 0,
        deleted_files: 0,
        failed_count: 0,
    };
    let mut seen = HashSet::new();
    for target in targets {
        let key = canonical_key(&target);
        if !seen.insert(key) {
            continue;
        }
        let before = stats_for_path(&target, &[]);
        if before.file_count == 0 && before.size_bytes == 0 {
            continue;
        }
        // 删不掉的条目（被占用、无权限）跳过继续，按实际释放的字节统计
        let failed = clear_cache_target(&target, media_root.as_deref(), &cache_in_use(&app));
        let after = stats_for_path(&target, &[]);
        result.cleared_bytes = result
            .cleared_bytes
            .saturating_add(before.size_bytes.saturating_sub(after.size_bytes));
        result.deleted_files = result
            .deleted_files
            .saturating_add(before.file_count.saturating_sub(after.file_count));
        result.failed_count = result.failed_count.saturating_add(failed);
    }

    if options.download_staging {
        for root in download_roots(default_download_dirs(&app), download_dir.as_deref()) {
            remove_download_staging_files(&root, &mut result);
        }
    }

    let mut buckets = Vec::new();
    if options.platform_list {
        buckets.push(neri_library::db::cache::PLATFORM_DETAIL_BUCKET);
    }
    if options.server_browse {
        buckets.push(neri_library::db::cache::SERVER_BROWSE_BUCKET);
    }
    if options.lyrics_cache {
        buckets.push(neri_library::db::cache::LYRICS_BUCKET);
    }
    for bucket in buckets {
        let cleared = neri_library::db::user_db().and_then(|database| {
            database.write(|transaction| neri_library::db::cache::clear(transaction, bucket))
        });
        match cleared {
            Ok((bytes, records)) => {
                result.cleared_bytes = result.cleared_bytes.saturating_add(bytes);
                result.deleted_files = result.deleted_files.saturating_add(records);
            }
            Err(error) => {
                log::warn!(target: "storage", "清除数据库缓存 {bucket} 失败: {error}");
                result.failed_count = result.failed_count.saturating_add(1);
            }
        }
    }

    Ok(result)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaCacheRelocation {
    pub location: MediaCacheLocation,
    #[serde(flatten)]
    pub report: RelocationReport,
}

/// 音频与封面缓存当前所在目录
#[tauri::command]
pub async fn get_media_cache_dir(app: AppHandle) -> AppResult<MediaCacheLocation> {
    Ok(media_cache::location(&app))
}

/// 把音频与封面缓存改到 path，旧缓存按 existing 搬过去或丢弃
#[tauri::command]
pub async fn set_media_cache_dir(
    app: AppHandle,
    path: String,
    existing: ExistingCacheAction,
) -> AppResult<MediaCacheRelocation> {
    let path = path.trim();
    if path.is_empty() {
        return Err(AppError::Other("CACHE_DIR_NOT_ABSOLUTE".into()));
    }
    change_media_cache_dir(app, Some(PathBuf::from(path)), existing).await
}

/// 缓存目录恢复默认位置
#[tauri::command]
pub async fn reset_media_cache_dir(
    app: AppHandle,
    existing: ExistingCacheAction,
) -> AppResult<MediaCacheRelocation> {
    change_media_cache_dir(app, None, existing).await
}

/// 在文件管理器里打开当前缓存目录
#[tauri::command]
pub async fn open_media_cache_dir(app: AppHandle) -> AppResult<()> {
    let root = media_cache::media_cache_root(&app)
        .ok_or_else(|| AppError::Other("cache directory unavailable".into()))?;
    fs::create_dir_all(&root)?;
    super::external_cmd::open_directory(&root)
}

async fn change_media_cache_dir(
    app: AppHandle,
    target: Option<PathBuf>,
    existing: ExistingCacheAction,
) -> AppResult<MediaCacheRelocation> {
    tauri::async_runtime::spawn_blocking(move || {
        let _relocating = media_cache::RelocationGuard::acquire()?;
        let default_root = media_cache::default_root(&app)
            .ok_or_else(|| AppError::Other("cache directory unavailable".into()))?;
        let old_root = media_cache::media_cache_root(&app).unwrap_or_else(|| default_root.clone());
        let new_root = media_cache::prepare_root(target.as_deref().unwrap_or(&default_root))?;
        if !media_cache::same_root(&old_root, &new_root) {
            media_cache::ensure_no_overlap(&old_root, &new_root)?;
        }
        // 选中默认目录本身也按默认保存，界面上才能显示为默认位置
        let stored = if media_cache::same_root(&new_root, &default_root) {
            String::new()
        } else {
            new_root.to_string_lossy().into_owned()
        };
        {
            let _write = media_cache::settings_write_lock();
            let mut settings = store::load_settings(&app)?.settings;
            settings.media_cache_dir = stored;
            let saved = store::save_settings(&app, settings)?;
            // 先切换再搬：搬移期间新缓存直接写进新目录
            media_cache::set_custom_root(&saved.media_cache_dir);
        }
        let report = media_cache::relocate(&old_root, &new_root, existing, &cache_in_use(&app));
        crate::commands::image_cmd::forget_cover_cache_usage();
        log::info!(
            target: "storage",
            "缓存目录已切换 moved={} bytes={} removed={} failed={}",
            report.moved_files,
            report.moved_bytes,
            report.removed_files,
            report.failed_count,
        );
        Ok(MediaCacheRelocation {
            location: media_cache::location(&app),
            report,
        })
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))?
}

/// 正在播放的缓存不能搬走或删掉：本地会话 seek 时按原路径重开，远程流按原路径读写它的缓存条目
fn cache_in_use(app: &AppHandle) -> media_cache::CacheInUse {
    let state = app.state::<crate::state::AppState>();
    let player = state.player.lock();
    media_cache::CacheInUse {
        files: player.current_path.iter().map(PathBuf::from).collect(),
        entries: player.current_cache_entry.iter().cloned().collect(),
    }
}

fn remove_download_staging_files(root: &Path, result: &mut StorageClearResult) {
    for path in download_staging_files(root) {
        let size = fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        if fs::remove_file(&path).is_ok() {
            result.cleared_bytes = result.cleared_bytes.saturating_add(size);
            result.deleted_files = result.deleted_files.saturating_add(1);
        } else {
            result.failed_count = result.failed_count.saturating_add(1);
        }
    }
}

fn usage_item(id: &str, path: Option<&Path>, cache_kind: Option<&str>) -> StorageUsageItem {
    let stats = path
        .map(|value| stats_for_path(value, &[]))
        .unwrap_or_default();
    stats_item(
        id,
        stats,
        path.map(|value| value.to_string_lossy().to_string()),
        cache_kind,
    )
}

fn aggregate_item(id: &str, paths: &[PathBuf], cache_kind: Option<&str>) -> StorageUsageItem {
    let stats = paths.iter().fold(FileStats::default(), |mut total, path| {
        total += stats_for_path(path, &[]);
        total
    });
    let path = (!paths.is_empty()).then(|| {
        paths
            .iter()
            .map(|value| value.to_string_lossy())
            .collect::<Vec<_>>()
            .join("\n")
    });
    stats_item(id, stats, path, cache_kind)
}

fn stats_item(
    id: &str,
    stats: FileStats,
    path: Option<String>,
    cache_kind: Option<&str>,
) -> StorageUsageItem {
    StorageUsageItem {
        id: id.into(),
        size_bytes: stats.size_bytes,
        file_count: stats.file_count,
        path,
        cache_kind: cache_kind.map(str::to_string),
        record_count: None,
    }
}

fn database_item(id: &str, size_bytes: u64, record_count: u64) -> StorageUsageItem {
    StorageUsageItem {
        record_count: Some(record_count),
        ..stats_item(
            id,
            FileStats {
                size_bytes,
                file_count: 0,
            },
            None,
            None,
        )
    }
}

/// 用户数据库内某类数据的估算占用与记录数；数据库不可用时按空计
fn database_usage(
    measure: impl FnOnce(&rusqlite::Connection) -> AppResult<(u64, u64)>,
) -> (u64, u64) {
    neri_library::db::user_db()
        .and_then(|database| database.read(measure))
        .unwrap_or_else(|error| {
            log::warn!(target: "storage", "数据库占用统计失败: {error}");
            (0, 0)
        })
}

fn other_cache_item(app_cache_dir: Option<&Path>, excluded: &[PathBuf]) -> StorageUsageItem {
    let stats = app_cache_dir
        .map(|path| stats_for_path(path, excluded))
        .unwrap_or_default();
    stats_item(
        "other_cache",
        stats,
        app_cache_dir.map(|path| path.to_string_lossy().to_string()),
        None,
    )
}

fn other_app_data_item(app_data_dir: Option<&Path>, excluded: &[PathBuf]) -> StorageUsageItem {
    let stats = app_data_dir
        .map(|path| stats_for_path(path, excluded))
        .unwrap_or_default();
    stats_item(
        "app_data",
        stats,
        app_data_dir.map(|path| path.to_string_lossy().to_string()),
        None,
    )
}

fn child_paths(root: Option<&Path>, names: &[&str]) -> Vec<PathBuf> {
    root.into_iter()
        .flat_map(|path| names.iter().map(move |name| path.join(name)))
        .collect()
}

fn append_child_path(mut paths: Vec<PathBuf>, root: Option<&Path>, name: &str) -> Vec<PathBuf> {
    if let Some(path) = root {
        paths.push(path.join(name));
    }
    paths
}

fn stats_for_path(path: &Path, excluded: &[PathBuf]) -> FileStats {
    if !path.exists() || is_excluded(path, excluded) {
        return FileStats::default();
    }
    if path.is_file() {
        return FileStats {
            size_bytes: fs::metadata(path).map(|meta| meta.len()).unwrap_or(0),
            file_count: 1,
        };
    }

    let mut stats = FileStats::default();
    let Ok(entries) = fs::read_dir(path) else {
        return stats;
    };
    for entry in entries.flatten() {
        let child = entry.path();
        if links_to_directory(&entry) || is_excluded(&child, excluded) {
            continue;
        }
        stats += stats_for_path(&child, excluded);
    }
    stats
}

/// 指向目录的链接不往里走：它可能指回上层，几个这样的链接就能让遍历次数指数增长；
/// 指向别处的内容也不占这个目录的空间
fn links_to_directory(entry: &fs::DirEntry) -> bool {
    entry
        .file_type()
        .is_ok_and(|kind| kind.is_symlink() && entry.path().is_dir())
}

fn is_excluded(path: &Path, excluded: &[PathBuf]) -> bool {
    let path_key = canonical_key(path);
    excluded.iter().any(|root| {
        let root_key = canonical_key(root);
        path_key == root_key
            || path_key.starts_with(&format!("{}{}", root_key, std::path::MAIN_SEPARATOR))
    })
}

fn canonical_key(path: &Path) -> String {
    fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_string()
}

/// 媒体缓存的根目录可以是用户自己选的，封面和音频目录里可能有用户的文件，只删认得出的缓存；
/// 其余目录由应用独占，整个清空（默认根目录就是应用缓存目录，下载暂存等也在它下面）
fn clear_cache_target(
    target: &Path,
    media_root: Option<&Path>,
    in_use: &media_cache::CacheInUse,
) -> u64 {
    let is_media_cache = media_root.is_some_and(|root| {
        [
            media_cache::PLAYBACK_AUDIO_DIR,
            media_cache::IMAGE_CACHE_DIR,
        ]
        .iter()
        .any(|dir| target == root.join(dir))
    });
    if is_media_cache {
        media_cache::clear_cache_files(target, in_use)
    } else {
        clear_directory_contents(target)
    }
}

/// 清空目录内容，遇到删不掉的条目继续处理其余条目；返回失败条目数
fn clear_directory_contents(path: &Path) -> u64 {
    if !path.exists() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return 1;
    };
    let mut failed = 0;
    for entry in entries {
        let Ok(entry) = entry else {
            failed += 1;
            continue;
        };
        let child = entry.path();
        let removed = if child.is_dir() {
            fs::remove_dir_all(&child)
        } else {
            fs::remove_file(&child)
        };
        if removed.is_err() {
            failed += 1;
        }
    }
    failed
}

/// 默认下载目录，以及旧版本用过的应用数据目录
fn default_download_dirs(app: &AppHandle) -> Vec<PathBuf> {
    use super::download_cmd::{default_downloads_dir, legacy_downloads_dir};
    [default_downloads_dir(app), legacy_downloads_dir(app)]
        .into_iter()
        .flatten()
        .collect()
}

fn download_roots(default_roots: Vec<PathBuf>, custom_root: Option<&str>) -> Vec<PathBuf> {
    let custom = custom_root
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let mut seen = HashSet::new();
    default_roots
        .into_iter()
        .chain(custom)
        .filter(|root| seen.insert(canonical_key(root)))
        .collect()
}

#[derive(Default)]
struct DownloadStats {
    music: FileStats,
    lyrics: FileStats,
    staging: FileStats,
}

fn scan_download_roots(roots: &[PathBuf]) -> DownloadStats {
    let mut total = DownloadStats::default();
    let staging: HashSet<PathBuf> = roots
        .iter()
        .flat_map(|root| download_staging_files(root))
        .collect();
    for path in &staging {
        total.staging += stats_for_path(path, &[]);
    }
    for root in roots {
        // 默认目录可能就在自定义目录里（~/Music/NeriPlayer 与 ~/Music），只从外层数一遍
        let nested = roots
            .iter()
            .any(|other| other != root && is_excluded(root, std::slice::from_ref(other)));
        if !nested {
            scan_download_path(root, &staging, &mut total);
        }
    }
    total
}

fn scan_download_path(path: &Path, staging: &HashSet<PathBuf>, stats: &mut DownloadStats) {
    if !path.exists() {
        return;
    }
    if path.is_file() {
        if staging.contains(path) {
            return;
        }
        let file_stats = FileStats {
            size_bytes: fs::metadata(path).map(|meta| meta.len()).unwrap_or(0),
            file_count: 1,
        };
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if matches!(extension.to_ascii_lowercase().as_str(), "lrc" | "tlrc") {
            stats.lyrics += file_stats;
        } else if path.file_name().and_then(|value| value.to_str()) != Some("manifest.json") {
            stats.music += file_stats;
        }
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        if !links_to_directory(&entry) {
            scan_download_path(&entry.path(), staging, stats);
        }
    }
}

// 播放/下载编排函数的参数都是相互独立的运行时上下文，聚成结构体只是换个地方堆字段
#[allow(clippy::too_many_arguments)]
fn known_data_paths(
    image_cache: &[PathBuf],
    download_staging: &[PathBuf],
    shared_media: &[PathBuf],
    platform_list: &[PathBuf],
    download_roots: &[PathBuf],
    local_covers: Option<&Path>,
    custom_background: Option<&Path>,
    user_database: &[PathBuf],
) -> Vec<PathBuf> {
    image_cache
        .iter()
        .chain(download_staging)
        .chain(shared_media)
        .chain(platform_list)
        .chain(download_roots)
        .chain(user_database)
        .cloned()
        .chain(local_covers.map(Path::to_path_buf))
        .chain(custom_background.map(Path::to_path_buf))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearing_continues_past_entries_that_cannot_be_removed() {
        let root = tempfile::tempdir().unwrap();
        for name in ["a.audio", "b.audio"] {
            fs::write(root.path().join(name), b"1234").unwrap();
        }
        let locked = root.path().join("locked");
        fs::create_dir_all(&locked).unwrap();
        fs::write(locked.join("held.audio"), b"1234").unwrap();
        #[cfg(windows)]
        let guard = {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(locked.join("held.audio"))
                .unwrap()
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
            // root（例如 Linux 容器里跑测试）会绕过目录权限，这时造不出「删不掉」的条目，
            // 场景本身不成立，恢复权限后直接结束；普通用户与 CI 上照常断言
            if fs::write(locked.join("probe"), b"").is_ok() {
                fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
                return;
            }
        }

        assert_eq!(clear_directory_contents(root.path()), 1);
        assert!(!root.path().join("a.audio").exists());
        assert!(!root.path().join("b.audio").exists());

        #[cfg(windows)]
        drop(guard);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        }
        assert_eq!(clear_directory_contents(&root.path().join("missing")), 0);
    }

    /// 回归：缓存目录可以选到用户已有的文件夹，清图片缓存时把里面的照片也删了
    #[test]
    fn clearing_covers_in_a_user_chosen_folder_leaves_the_users_files() {
        let root = tempfile::tempdir().unwrap();
        let images = root.path().join(media_cache::IMAGE_CACHE_DIR);
        fs::create_dir_all(images.join("ab")).unwrap();
        fs::create_dir_all(images.join("photos")).unwrap();
        let cached =
            ["ab/ab12.x.image", "ab/ab12.ready", "ab/ab34.part"].map(|name| images.join(name));
        let owned = ["notes.txt", "photos/trip.jpg"].map(|name| images.join(name));
        for path in cached.iter().chain(&owned) {
            fs::write(path, b"1234").unwrap();
        }

        let in_use = media_cache::CacheInUse::default();
        assert_eq!(clear_cache_target(&images, Some(root.path()), &in_use), 0);
        assert!(cached.iter().all(|path| !path.exists()));
        assert!(owned.iter().all(|path| path.is_file()));

        let app_covers = tempfile::tempdir().unwrap();
        fs::write(app_covers.path().join("legacy.jpg"), b"1234").unwrap();
        clear_cache_target(app_covers.path(), Some(root.path()), &in_use);
        assert!(!app_covers.path().join("legacy.jpg").exists());

        // 默认的根目录就是应用缓存目录，同在里面的下载暂存、分享导出不是媒体缓存，要清干净
        let shared = root.path().join("shared_media_exports");
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join("song.flac"), b"1234").unwrap();
        clear_cache_target(&shared, Some(root.path()), &in_use);
        assert!(!shared.join("song.flac").exists());
    }

    /// 回归：目录里有指回自身的链接时，统计空间的遍历次数指数增长，存储管理一直转圈
    #[cfg(unix)]
    #[test]
    fn links_back_to_a_parent_folder_do_not_multiply_the_scan() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("song.flac"), vec![0; 300]).unwrap();
        for name in ["a", "b", "c"] {
            std::os::unix::fs::symlink(root.path(), root.path().join(name)).unwrap();
        }
        let stats = scan_download_roots(&[root.path().to_path_buf()]);
        assert_eq!((stats.music.size_bytes, stats.music.file_count), (300, 1));
        let stats = stats_for_path(root.path(), &[]);
        assert_eq!((stats.size_bytes, stats.file_count), (300, 1));
    }

    #[test]
    fn webview_profile_and_debug_stores_are_not_cache() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("EBWebView/Default/Local Storage")).unwrap();
        fs::write(
            root.path()
                .join("EBWebView/Default/Local Storage/leveldb.ldb"),
            vec![0; 4096],
        )
        .unwrap();
        fs::create_dir_all(root.path().join("debug-credentials")).unwrap();
        fs::write(
            root.path().join("debug-credentials/store.bin"),
            vec![0; 512],
        )
        .unwrap();
        fs::create_dir_all(root.path().join("playback-audio/ab")).unwrap();
        fs::write(root.path().join("playback-audio/ab/x.audio"), vec![0; 100]).unwrap();
        fs::write(root.path().join("stray.tmp"), vec![0; 10]).unwrap();

        let webview = webview_data_paths(Some(root.path()));
        let mut excluded = webview.clone();
        excluded.push(root.path().join("playback-audio"));
        let other = other_cache_item(Some(root.path()), &excluded);
        assert_eq!(other.size_bytes, 10, "only the stray file is other cache");
        assert_eq!(
            aggregate_item("webview_data", &webview, None).size_bytes,
            4096 + 512
        );
    }

    #[test]
    fn unfinished_download_files_count_as_staging() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("song.flac"), vec![0; 300]).unwrap();
        fs::create_dir(root.path().join(".tmp")).unwrap();
        fs::write(root.path().join(".tmp/song.flac.part"), vec![0; 200]).unwrap();
        fs::write(root.path().join("next.mp3.reserve"), vec![0; 50]).unwrap();
        fs::write(root.path().join("song.lrc"), vec![0; 7]).unwrap();
        let stats = scan_download_roots(&[root.path().to_path_buf()]);
        assert_eq!(stats.music.size_bytes, 300);
        assert_eq!(stats.lyrics.size_bytes, 7);
        assert_eq!(stats.staging.size_bytes, 250);
        assert_eq!(stats.staging.file_count, 2);

        let mut result = StorageClearResult {
            cleared_bytes: 0,
            deleted_files: 0,
            failed_count: 0,
        };
        remove_download_staging_files(root.path(), &mut result);
        assert_eq!(result.cleared_bytes, 250);
        assert!(root.path().join("song.flac").exists());
        assert!(!root.path().join(".tmp/song.flac.part").exists());
        assert!(!root.path().join("next.mp3.reserve").exists());
    }

    /// 回归：下载目录设成 ~/Downloads 时，清理下载暂存会删掉浏览器没下完的文件，
    /// 还会顺着软链接删到下载目录外面
    #[test]
    fn clearing_staging_leaves_partial_files_of_other_programs() {
        let root = tempfile::tempdir().unwrap();
        let firefox = root.path().join("distro.iso.part");
        let nested = root.path().join("videos/clip.mp4.part");
        fs::create_dir(root.path().join("videos")).unwrap();
        fs::write(&firefox, b"paused").unwrap();
        fs::write(&nested, b"paused").unwrap();
        #[cfg(unix)]
        let (_outside, linked) = {
            let outside = tempfile::tempdir().unwrap();
            let linked = outside.path().join("other.part");
            fs::write(&linked, b"other").unwrap();
            std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();
            (outside, linked)
        };

        let mut result = StorageClearResult {
            cleared_bytes: 0,
            deleted_files: 0,
            failed_count: 0,
        };
        remove_download_staging_files(root.path(), &mut result);

        assert_eq!(result.deleted_files, 0);
        assert!(firefox.is_file() && nested.is_file());
        #[cfg(unix)]
        assert!(linked.is_file());
        let stats = scan_download_roots(&[root.path().to_path_buf()]);
        assert_eq!(stats.staging.file_count, 0);
    }

    #[test]
    fn nested_and_repeated_download_folders_are_counted_once() {
        let music = tempfile::tempdir().unwrap();
        let default = music.path().join("NeriPlayer");
        fs::create_dir_all(default.join(".tmp")).unwrap();
        fs::write(default.join("song.flac"), vec![0; 300]).unwrap();
        fs::write(default.join(".tmp/next.flac.part"), vec![0; 20]).unwrap();

        let roots = download_roots(
            vec![default.clone(), default.clone()],
            music.path().to_str(),
        );
        assert_eq!(roots, [default, music.path().to_path_buf()]);
        let stats = scan_download_roots(&roots);
        assert_eq!(stats.music.size_bytes, 300);
        assert_eq!(stats.staging.size_bytes, 20);
    }
}
