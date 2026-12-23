//! 下载清单与磁盘核对，顺带清扫崩溃遗留的下载标记

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use neri_common::error::AppResult;
use neri_library::downloads::{has_download_size_mismatch, DownloadedTrack};
use tauri::AppHandle;

use super::publish::{recover_interrupted, STAGING_PREFIX};
use super::sidecars::remove_download_sidecars;
use super::{
    default_downloads_dir, manifest_lock, read_manifest, write_manifest, DownloadManifestValidation,
};

fn marker_is_stale(path: &Path, stale_after: Duration) -> bool {
    std::fs::metadata(path)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.elapsed().ok())
        .is_some_and(|age| age >= stale_after)
}

fn reserve_has_fresh_part(reserve_path: &Path, stale_after: Duration) -> bool {
    let Some(file_name) = reserve_path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let Some(audio_name) = file_name.strip_suffix(".reserve") else {
        return false;
    };
    let part_path = reserve_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(".tmp")
        .join(format!("{audio_name}.part"));
    part_path.is_file() && !marker_is_stale(&part_path, stale_after)
}

/// 清扫遗留的下载标记和半截下载文件
///
/// 只清理最后修改超过 1 小时的：活动下载的 .part 和 .reserve 由任务自身负责删除，
/// 且流有 30s 空闲超时，能活过 1 小时的标记通常是崩溃或断电遗留
pub(super) fn sweep_stale_download_markers(dirs: impl IntoIterator<Item = PathBuf>) -> usize {
    const STALE_AFTER: Duration = Duration::from_secs(3_600);
    let mut removed = 0_usize;
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for dir in dirs {
        if !seen.insert(dir.clone()) {
            continue;
        }
        // 半截文件只写在 .tmp 里；下载目录可能就是 ~/Downloads，
        // 那里的 .part 是浏览器、yt-dlp 等没下完的文件，不能碰
        for (folder, extension) in [(dir.join(".tmp"), "part"), (dir, "reserve")] {
            let Ok(entries) = std::fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    // 崩溃时没来得及放进下载目录的一整份备料
                    if extension == "part"
                        && entry
                            .file_name()
                            .to_string_lossy()
                            .starts_with(STAGING_PREFIX)
                        && marker_is_stale(&path, STALE_AFTER)
                        && std::fs::remove_dir_all(&path).is_ok()
                    {
                        removed += 1;
                    }
                    continue;
                }
                if path.extension().and_then(|ext| ext.to_str()) != Some(extension)
                    || !path.is_file()
                {
                    continue;
                }
                // reservation 只在任务启动时写入，长下载中自身会超过阈值。
                // 只要同名 part 仍在持续写入，就不能把 reservation 当成崩溃残留删掉
                if marker_is_stale(&path, STALE_AFTER)
                    && !reserve_has_fresh_part(&path, STALE_AFTER)
                    && std::fs::remove_file(&path).is_ok()
                {
                    removed += 1;
                }
            }
        }
    }
    removed
}

pub(super) fn validate_manifest_files(app: &AppHandle) -> AppResult<DownloadManifestValidation> {
    let _manifest_guard = manifest_lock();
    let manifest = read_manifest(app)?;

    // 顺带清扫崩溃或断电遗留的下载标记：默认下载目录加 manifest 涉及的自定义目录
    let mut sweep_dirs: Vec<PathBuf> = manifest
        .iter()
        .filter_map(|track| Path::new(&track.file_path).parent().map(Path::to_path_buf))
        .collect();
    if let Ok(default_dir) = default_downloads_dir(app) {
        sweep_dirs.push(default_dir);
    }
    sweep_dirs.sort();
    sweep_dirs.dedup();
    // 要赶在检查文件之前：旧文件可能正躺在备份里，当成被删掉就连记录也没了
    let waiting = sweep_dirs
        .iter()
        .flat_map(|directory| recover_interrupted(directory, &manifest))
        .collect();
    let swept = sweep_stale_download_markers(sweep_dirs);
    if swept > 0 {
        log::info!(target: "download", "swept {} stale download markers", swept);
    }

    let validation = check_tracks(manifest, &waiting);
    if validation.removed_count > 0 {
        write_manifest(app, &validation.tracks)?;
    }
    Ok(validation)
}

/// 去掉文件已被删除的记录，其余原样保留。`waiting` 里的曲目还有备份等着放回去，不算删除
fn check_tracks(
    manifest: Vec<DownloadedTrack>,
    waiting: &HashSet<String>,
) -> DownloadManifestValidation {
    let mut deleted = deleted_tracks(&manifest);
    deleted.retain(|index| !waiting.contains(&manifest[*index].id));
    let mut tracks = Vec::with_capacity(manifest.len());
    let mut removed_count = 0_usize;
    let mut integrity_mismatch_count = 0_usize;
    let mut unavailable_count = 0_usize;

    for (index, track) in manifest.into_iter().enumerate() {
        let path = Path::new(&track.file_path);
        if deleted.contains(&index) {
            // 主音频已丢失时，也顺手清理它自己写的歌词/封面 sidecar，避免残留。
            // 音频路径本身不删：确认之后它若又出现，就是用户的文件
            remove_download_sidecars(path);
            removed_count += 1;
            continue;
        }
        match std::fs::metadata(path) {
            Ok(meta) if meta.is_file() => {
                let actual_size = meta.len();
                // 大小不一致是检测截断/外部篡改的唯一信号, 不再静默自愈改写 manifest
                // （会销毁完整性证据, DL-2）; 仅告警, 保留清单记录的期望大小
                if has_download_size_mismatch(track.file_size, actual_size) {
                    integrity_mismatch_count += 1;
                    log::warn!(
                        target: "download",
                        "下载文件大小与清单不一致(疑似截断/篡改): path={}, manifest={}, actual={}",
                        track.file_path, track.file_size, actual_size
                    );
                }
            }
            _ => unavailable_count += 1,
        }
        tracks.push(track);
    }
    if unavailable_count > 0 {
        log::info!(
            target: "download",
            "kept {} download records whose files are currently unavailable",
            unavailable_count
        );
    }

    DownloadManifestValidation {
        tracks,
        removed_count,
        integrity_mismatch_count,
    }
}

/// 确实被删掉的曲目在清单里的下标
///
/// 外置盘没挂载、网络盘断开时文件同样读作不存在，而挂载点往往还是个空目录。
/// 所以要同目录里另有曲目还在才算数，整个目录的曲目都不见时一条也不判为删除
fn deleted_tracks(manifest: &[DownloadedTrack]) -> HashSet<usize> {
    let mut present: HashMap<&Path, &Path> = HashMap::new();
    for track in manifest {
        let path = Path::new(&track.file_path);
        if let Some(parent) = path.parent() {
            if !present.contains_key(parent) && path.is_file() {
                present.insert(parent, path);
            }
        }
    }
    manifest
        .iter()
        .enumerate()
        .filter(|(_, track)| {
            let path = Path::new(&track.file_path);
            is_missing(path)
                // 缺失之后再确认一次：盘可能就在扫描途中被拔掉
                && path
                    .parent()
                    .and_then(|parent| present.get(parent))
                    .is_some_and(|sibling| sibling.is_file())
        })
        .map(|(index, _)| index)
        .collect()
}

/// 只认「不存在」；没权限、IO 错误、软链接指向的盘不在都不算
fn is_missing(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(path: &Path) -> DownloadedTrack {
        DownloadedTrack {
            id: path.to_string_lossy().into_owned(),
            title: "Song".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_ms: 1_000,
            cover_url: None,
            source: "netease".into(),
            file_path: path.to_string_lossy().into_owned(),
            file_size: 5,
            downloaded_at: 1,
        }
    }

    fn kept(validation: &DownloadManifestValidation) -> Vec<PathBuf> {
        validation
            .tracks
            .iter()
            .map(|track| PathBuf::from(&track.file_path))
            .collect()
    }

    fn age(path: &Path) {
        let old = std::time::SystemTime::now() - Duration::from_secs(7_200);
        let mut options = std::fs::OpenOptions::new();
        // Unix 只能以只读方式打开目录；Windows 打开目录要带 FILE_FLAG_BACKUP_SEMANTICS
        if cfg!(unix) && path.is_dir() {
            options.read(true);
        } else {
            options.write(true);
        }
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, 0x0200_0000);
        options.open(path).unwrap().set_modified(old).unwrap();
    }

    /// 回归：下载盘没挂载时整张下载列表被清空，重新挂载也找不回来
    #[test]
    fn records_survive_while_their_folder_is_unavailable() {
        let root = tempfile::tempdir().unwrap();
        let unmounted = root.path().join("usb");
        let empty_mount_point = root.path().join("nas");
        std::fs::create_dir(&empty_mount_point).unwrap();
        let present = root.path().join("local.mp3");
        std::fs::write(&present, b"audio").unwrap();
        let paths = [
            unmounted.join("a.mp3"),
            unmounted.join("b.mp3"),
            empty_mount_point.join("c.mp3"),
            empty_mount_point.join("d.mp3"),
            present,
        ];

        let validation = check_tracks(
            paths.iter().map(|path| track(path)).collect(),
            &HashSet::new(),
        );

        assert_eq!(validation.removed_count, 0);
        assert_eq!(kept(&validation), paths);
        assert_eq!(validation.integrity_mismatch_count, 0);
    }

    #[test]
    fn a_deleted_file_is_forgotten_with_its_sidecars_while_the_folder_is_there() {
        let root = tempfile::tempdir().unwrap();
        let deleted = root.path().join("Gone.mp3");
        let present = root.path().join("Here.mp3");
        std::fs::write(&present, b"audio").unwrap();
        let gone_lyrics = root.path().join("Gone.mp3.lrc");
        let kept_lyrics = root.path().join("Here.mp3.lrc");
        // 和用户自己放的分不清，留着
        let unclear_lyrics = root.path().join("Gone.lrc");
        for path in [&gone_lyrics, &kept_lyrics, &unclear_lyrics] {
            std::fs::write(path, b"lyrics").unwrap();
        }

        // 旧音频还在备份里等着放回去的不算删除
        let waiting = HashSet::from([track(&deleted).id]);
        let validation = check_tracks(vec![track(&deleted), track(&present)], &waiting);
        assert_eq!(validation.removed_count, 0);
        assert_eq!(kept(&validation), [deleted.clone(), present.clone()]);
        assert!(gone_lyrics.exists());

        let validation = check_tracks(vec![track(&deleted), track(&present)], &HashSet::new());

        assert_eq!(validation.removed_count, 1);
        assert_eq!(kept(&validation), [present]);
        assert!(!gone_lyrics.exists());
        assert!(kept_lyrics.exists());
        assert!(unclear_lyrics.exists());
    }

    /// 读不到不等于不存在：软链接指向的盘不在、没有权限时记录都要留着
    #[cfg(unix)]
    #[test]
    fn unreadable_files_are_not_treated_as_deleted() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let root = tempfile::tempdir().unwrap();
        let present = root.path().join("Here.mp3");
        std::fs::write(&present, b"audio").unwrap();
        let linked = root.path().join("Linked.mp3");
        symlink(root.path().join("unmounted/Linked.mp3"), &linked).unwrap();
        let locked = root.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        let hidden = locked.join("Hidden.mp3");
        std::fs::write(&hidden, b"audio").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

        let validation = check_tracks(
            vec![track(&present), track(&linked), track(&hidden)],
            &HashSet::new(),
        );
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();

        assert_eq!(validation.removed_count, 0);
        assert_eq!(validation.tracks.len(), 3);
        assert!(hidden.is_file());
        assert!(std::fs::symlink_metadata(&linked).is_ok());
    }

    /// 超 1 小时的下载标记会被清扫，新鲜标记与正常文件保留
    #[test]
    fn stale_download_markers_are_swept_but_fresh_ones_kept() {
        let root = tempfile::tempdir().unwrap();
        let temporary = root.path().join(".tmp");
        std::fs::create_dir(&temporary).unwrap();
        let stale = temporary.join("old.mp3.part");
        let stale_reserve = root.path().join("old.flac.reserve");
        let fresh = temporary.join("new.mp3.part");
        let fresh_reserve = root.path().join("new.flac.reserve");
        let active_reserve = root.path().join("active.m4a.reserve");
        let active_part = temporary.join("active.m4a.part");
        let audio = root.path().join("keep.mp3");
        for path in [
            &stale,
            &stale_reserve,
            &fresh,
            &fresh_reserve,
            &active_reserve,
            &active_part,
            &audio,
        ] {
            std::fs::write(path, b"x").unwrap();
        }
        for path in [&stale, &stale_reserve, &active_reserve, &audio] {
            age(path);
        }

        assert_eq!(sweep_stale_download_markers([root.path().to_path_buf()]), 2);

        assert!(!stale.exists());
        assert!(!stale_reserve.exists());
        assert!(fresh.exists());
        assert!(fresh_reserve.exists());
        assert!(active_reserve.exists());
        assert!(active_part.exists());
        assert!(audio.exists());
    }

    /// 崩溃留下的备料整份清掉；正在备的和放不回去的旧文件不能碰
    #[test]
    fn stale_staging_folders_are_swept_but_active_ones_and_replaced_files_are_kept() {
        let root = tempfile::tempdir().unwrap();
        let temporary = root.path().join(".tmp");
        let [stale, active, replaced] = [
            format!("{STAGING_PREFIX}old"),
            format!("{STAGING_PREFIX}new"),
            "neri-replaced-old".to_owned(),
        ]
        .map(|name| temporary.join(name));
        for folder in [&stale, &active, &replaced] {
            std::fs::create_dir_all(folder.join("Lyrics")).unwrap();
            std::fs::write(folder.join("Song.mp3"), b"audio").unwrap();
        }
        for folder in [&stale, &replaced] {
            age(folder);
        }

        assert_eq!(sweep_stale_download_markers([root.path().to_path_buf()]), 1);

        assert!(!stale.exists());
        assert!(active.join("Song.mp3").is_file());
        assert!(replaced.join("Song.mp3").is_file());
    }

    /// 回归：下载目录设成 ~/Downloads 时，浏览器暂停的下载会被当成自己的残留删掉
    #[test]
    fn partial_files_of_other_programs_are_never_swept() {
        let root = tempfile::tempdir().unwrap();
        let firefox = root.path().join("distro.iso.part");
        std::fs::write(&firefox, b"paused").unwrap();
        age(&firefox);

        assert_eq!(sweep_stale_download_markers([root.path().to_path_buf()]), 0);
        assert!(firefox.is_file());
    }

    #[test]
    fn download_size_mismatch_requires_a_known_expected_size() {
        assert!(!has_download_size_mismatch(0, 0));
        assert!(!has_download_size_mismatch(0, 12));
        assert!(!has_download_size_mismatch(12, 12));
        assert!(has_download_size_mismatch(12, 11));
        assert!(has_download_size_mismatch(12, 0));
    }
}
