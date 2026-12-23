//! 把暂存好的文件换进安装位置。任何一步失败都回滚到原样，不留下半新半旧的安装

use std::path::{Component, Path, PathBuf};

use crate::codec::sha256_file;
use crate::disk;
use crate::error::{IoContext, UpdateError, UpdateResult};
use crate::layout::{join_relative, InstallLayout};
use crate::plan::{staged_path, FileAction, Source, UpdatePlan};
use crate::stage::set_mode;

const ASIDE_SUFFIX: &str = ".neri-old";
const VERSION_MARKER: &str = ".version";
/// 记录更新器实际创建过的让位文件（相对安装根目录，一行一个）。清理只认这份记录，
/// 不按文件名猜，免得删掉用户自己恰好叫 `*.neri-old` 的文件；NSIS 卸载程序也读它
pub const ASIDE_JOURNAL: &str = ".neri-update-asides";
/// 换位期间才有的计划，每行 `目标<TAB>让位名`，新增的文件没有让位名。启动时它还在，说明上次
/// 换到一半断电或被结束，据此补完或还原，不带着半新半旧的文件往下运行
const PENDING_MARKER: &str = ".neri-update-pending";

/// 暂存目录只服务一个目标版本；版本变了就清空，避免旧版本的残留文件越积越多
pub fn prepare_staging(staging: &Path, version: &str) -> UpdateResult<()> {
    let marker = staging.join(VERSION_MARKER);
    if std::fs::read_to_string(&marker).ok().as_deref() != Some(version) {
        if staging.exists() {
            std::fs::remove_dir_all(staging).at(staging)?;
        }
        std::fs::create_dir_all(staging).at(staging)?;
        std::fs::write(&marker, version).at(&marker)?;
    }
    Ok(())
}

pub fn apply(layout: &InstallLayout, plan: &UpdatePlan, staging: &Path) -> UpdateResult<()> {
    match layout {
        InstallLayout::Directory { root } => apply_directory(root, plan, staging)?,
        InstallLayout::MacBundle { bundle } => apply_bundle(bundle, plan, staging)?,
        InstallLayout::SingleFile { path } => apply_single(path, plan, staging)?,
    }
    // 暂存文件已经全部移走，剩下的只是标记和空目录
    let _ = std::fs::remove_dir_all(staging);
    Ok(())
}

/// 启动时清理上次更新让位出来的旧文件；正在运行的旧进程已经退出，这时才删得掉
pub fn cleanup_leftovers(layout: &InstallLayout) {
    match layout {
        // 没能还原的更新还要用让位文件，不能清
        InstallLayout::Directory { root } if root.join(PENDING_MARKER).exists() => {}
        InstallLayout::Directory { root } => remove_journaled_asides(root),
        InstallLayout::MacBundle { bundle } => {
            for suffix in [".neri-old", ".neri-new"] {
                let dir = sibling(bundle, suffix);
                if dir.exists() {
                    if let Err(error) = std::fs::remove_dir_all(&dir) {
                        log::warn!(target: "update", "remove {}: {error}", dir.display());
                    }
                }
            }
        }
        InstallLayout::SingleFile { .. } => {}
    }
}

/// 删除记录里的让位文件；仍被占用删不掉的留在记录里，下次启动再试
fn remove_journaled_asides(root: &Path) {
    let journal = root.join(ASIDE_JOURNAL);
    let Ok(text) = std::fs::read_to_string(&journal) else {
        return;
    };
    let mut remaining = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        // 记录被改坏时也只在安装目录内动手
        let Some(aside) = inside(root, line) else {
            continue;
        };
        match std::fs::remove_file(aside) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                log::warn!(target: "update", "remove {line}: {error}");
                remaining.push(line);
            }
        }
    }
    let result = if remaining.is_empty() {
        std::fs::remove_file(&journal)
    } else {
        std::fs::write(&journal, remaining.join("\n") + "\n")
    };
    if let Err(error) = result {
        log::warn!(target: "update", "update {}: {error}", journal.display());
    }
}

fn record_asides(root: &Path, swaps: &[Swap]) -> UpdateResult<()> {
    use std::io::Write;
    let lines: String = swaps
        .iter()
        .filter_map(|swap| swap.aside.as_deref())
        .filter_map(|aside| aside.strip_prefix(root).ok())
        .map(|relative| format!("{}\n", relative.display()))
        .collect();
    if lines.is_empty() {
        return Ok(());
    }
    let journal = root.join(ASIDE_JOURNAL);
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&journal)
        .and_then(|mut file| file.write_all(lines.as_bytes()))
        .at(&journal)
}

/// `.../NeriPlayer.app` + `.neri-old` → `.../.NeriPlayer.app.neri-old`
fn sibling(bundle: &Path, suffix: &str) -> PathBuf {
    let name = bundle.file_name().unwrap_or_default().to_string_lossy();
    bundle.with_file_name(format!(".{name}{suffix}"))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// 让位文件的名字：只用空闲的名字，已存在的一律跳过、绝不删除（可能是上次仍被占用的
/// 让位文件，也可能是用户的文件）；没有空闲名字时在动任何安装文件之前报错
fn aside_path(target: &Path) -> UpdateResult<PathBuf> {
    for index in 0..16 {
        let candidate = if index == 0 {
            with_suffix(target, ASIDE_SUFFIX)
        } else {
            with_suffix(target, &format!("{ASIDE_SUFFIX}.{index}"))
        };
        if !disk::exists(&candidate).at(&candidate)? {
            return Ok(candidate);
        }
    }
    Err(UpdateError::Other(format!(
        "no free aside name for {}",
        target.display()
    )))
}

/// 一个要换的文件，路径都在安装目录内
struct Swap {
    target: PathBuf,
    /// 旧文件让位后的名字；原来没有这个文件时为 None
    aside: Option<PathBuf>,
}

impl Swap {
    fn placed(&self) -> std::io::Result<bool> {
        Ok(disk::exists(&self.target)?
            && match &self.aside {
                Some(aside) => disk::exists(aside)?,
                None => true,
            })
    }
}

/// Windows 不能覆盖正在运行的 exe 和已加载的 dll，但允许改名：旧文件先改名让位，
/// 新文件再改名到正式位置，两步都是同盘 rename
fn apply_directory(root: &Path, plan: &UpdatePlan, staging: &Path) -> UpdateResult<()> {
    if !recover_interrupted(root) {
        return Err(UpdateError::Other(
            "a previous update could not be rolled back".into(),
        ));
    }
    // 可执行文件放在最后换：中途断电时留下的仍是旧程序，它还能启动并把其余文件还原
    let mut actions: Vec<&FileAction> = plan.changed().collect();
    actions.sort_by_key(|action| is_executable(&action.entry.path));
    let swaps = actions
        .iter()
        .map(|action| {
            let target = join_relative(root, &action.entry.path);
            // 有一个查不出来就整个放弃，这时还什么都没动
            let aside = if disk::exists(&target).at(&target)? {
                Some(aside_path(&target)?)
            } else {
                None
            };
            Ok(Swap { target, aside })
        })
        .collect::<UpdateResult<Vec<_>>>()?;

    let marker = root.join(PENDING_MARKER);
    disk::write_synced(&marker, pending_lines(root, &swaps).as_bytes()).at(&marker)?;
    for (swap, action) in swaps.iter().zip(actions) {
        if let Err(error) = swap_in(swap, action, staging) {
            // 没还原干净就留着计划，下次启动接着还原
            if roll_back(&swaps) {
                remove_marker(&marker);
            }
            return Err(error);
        }
    }
    finish(root, &swaps);
    Ok(())
}

fn is_executable(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

fn pending_lines(root: &Path, swaps: &[Swap]) -> String {
    let relative = |path: &Path| {
        path.strip_prefix(root)
            .unwrap_or(path)
            .display()
            .to_string()
    };
    swaps
        .iter()
        .map(|swap| {
            let aside = swap.aside.as_deref().map(relative).unwrap_or_default();
            format!("{}\t{aside}\n", relative(&swap.target))
        })
        .collect()
}

/// 计划被改坏、指向安装目录外时整份作废
fn parse_pending(root: &Path, text: &str) -> Option<Vec<Swap>> {
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            let (target, aside) = line.split_once('\t')?;
            let aside = match aside {
                "" => None,
                aside => Some(inside(root, aside)?),
            };
            Some(Swap {
                target: inside(root, target)?,
                aside,
            })
        })
        .collect()
}

fn inside(root: &Path, relative: &str) -> Option<PathBuf> {
    let relative = Path::new(relative);
    let valid = !relative.as_os_str().is_empty()
        && relative
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
    valid.then(|| root.join(relative))
}

/// 上次更新换到一半就断电或被结束时收尾：全部换完的补上记录，否则还原成旧版本。
/// 要在加载安装目录里的动态库之前、并且确认没有另一个实例时调用。返回是否已经没有未收尾的更新
pub fn recover_interrupted(root: &Path) -> bool {
    let marker = root.join(PENDING_MARKER);
    let text = match std::fs::read_to_string(&marker) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
        Err(error) => {
            log::error!(target: "update", "read {}: {error}", marker.display());
            return false;
        }
    };
    let Some(swaps) = parse_pending(root, &text) else {
        log::error!(target: "update", "interrupted update has an unreadable plan, leaving files as they are");
        remove_marker(&marker);
        return true;
    };
    let all_placed = swaps
        .iter()
        .try_fold(true, |placed, swap| Ok(placed && swap.placed()?));
    match all_placed {
        Ok(true) => {
            log::warn!(target: "update", "the last update was interrupted after all files were in place");
            finish(root, &swaps);
            return true;
        }
        Ok(false) => {}
        // 说不准换到了哪一步就先不动，下次启动再看
        Err::<bool, std::io::Error>(error) => {
            log::error!(target: "update", "could not tell how far the last update got: {error}");
            return false;
        }
    }
    log::warn!(target: "update", "the last update was interrupted, restoring the previous version");
    let restored = roll_back(&swaps);
    if restored {
        remove_marker(&marker);
    }
    restored
}

/// 新文件已全部就位；记录写不进去只影响以后清理旧文件，不能为此回滚
fn finish(root: &Path, swaps: &[Swap]) {
    if let Err(error) = record_asides(root, swaps) {
        log::warn!(target: "update", "record set-aside files: {error}");
    }
    remove_marker(&root.join(PENDING_MARKER));
}

fn remove_marker(marker: &Path) {
    if let Err(error) = disk::remove_file(marker) {
        log::warn!(target: "update", "remove {}: {error}", marker.display());
    }
}

/// 旧文件让位到新文件就位之间，正式位置是空的；换的是主程序时断在这里，就没有程序能来收尾了。
/// 所以两次改名紧挨着做：新文件被占用时先把旧文件放回去再等，空档不会跟着重试变长
fn swap_in(swap: &Swap, action: &FileAction, staging: &Path) -> UpdateResult<()> {
    if let Some(parent) = swap.target.parent() {
        std::fs::create_dir_all(parent).at(parent)?;
    }
    disk::retry_while_held(|| {
        let Some(aside) = &swap.aside else {
            return place(&swap.target, action, staging);
        };
        std::fs::rename(&swap.target, aside).at(&swap.target)?;
        place(&swap.target, action, staging).inspect_err(|_| {
            // 放不回去时由整体回滚再试
            let _ = std::fs::rename(aside, &swap.target);
        })
    })
}

/// 按磁盘上的现状还原：让位文件还在就换回去，新增的文件删掉，没动过的不碰。
/// 返回是否全部还原
fn roll_back(swaps: &[Swap]) -> bool {
    let mut restored = true;
    for swap in swaps.iter().rev() {
        let result = match &swap.aside {
            Some(aside) => match disk::exists(aside) {
                Ok(true) => {
                    disk::remove_file(&swap.target).and_then(|()| disk::rename(aside, &swap.target))
                }
                Ok(false) => Ok(()),
                Err(error) => Err(error),
            },
            None => disk::remove_file(&swap.target),
        };
        if let Err(error) = result {
            log::error!(target: "update", "rollback {}: {error}", swap.target.display());
            restored = false;
        }
    }
    restored
}

/// 把一个变化的文件放到 `dest`：暂存文件改名过去，或按清单建符号链接
fn place(dest: &Path, action: &FileAction, staging: &Path) -> UpdateResult<()> {
    match action.source {
        Source::Link => make_link(action.entry.link.as_deref().unwrap_or_default(), dest),
        Source::Patch { .. } | Source::Full => {
            let staged = staged_path(staging, &action.entry.path);
            std::fs::rename(&staged, dest).at(&staged)?;
            // 可执行位决定 macOS/Linux 能否启动，不依赖暂存时是否设对
            set_mode(dest, action.entry.mode)
        }
        Source::Unchanged => Ok(()),
    }
}

#[cfg(unix)]
fn make_link(target: &str, dest: &Path) -> UpdateResult<()> {
    std::os::unix::fs::symlink(target, dest).at(dest)
}

#[cfg(not(unix))]
fn make_link(_target: &str, dest: &Path) -> UpdateResult<()> {
    Err(UpdateError::Other(format!(
        "symlinks are not supported here: {}",
        dest.display()
    )))
}

/// macOS：在 .app 旁边拼出完整的新包（未变化的文件从旧包复制并复验），再整体换位。
/// 新包与发布包逐字节一致，ad-hoc 签名的封印保持有效；旧包里多余的文件随旧包一起丢弃
fn apply_bundle(bundle: &Path, plan: &UpdatePlan, staging: &Path) -> UpdateResult<()> {
    let fresh = sibling(bundle, ".neri-new");
    if fresh.exists() {
        std::fs::remove_dir_all(&fresh).at(&fresh)?;
    }
    std::fs::create_dir_all(&fresh).at(&fresh)?;
    let built = build_bundle(bundle, &fresh, plan, staging);
    if let Err(error) = built {
        let _ = std::fs::remove_dir_all(&fresh);
        return Err(error);
    }

    let old = sibling(bundle, ".neri-old");
    if old.exists() {
        std::fs::remove_dir_all(&old).at(&old)?;
    }
    // 原子交换：原路径在任何时刻都是一个完整的包，进程中途退出也不会让应用消失
    match exchange_paths(&fresh, bundle) {
        Ok(()) => {
            // 交换后 fresh 指向旧包；改名失败也无妨，启动清理会删掉 .neri-new
            let _ = std::fs::rename(&fresh, &old);
            return Ok(());
        }
        Err(error) if !exchange_unsupported(&error) => {
            let _ = std::fs::remove_dir_all(&fresh);
            return Err(UpdateError::io(bundle, error));
        }
        Err(_) => {}
    }
    // 文件系统不支持交换时退回两次改名，失败则还原
    std::fs::rename(bundle, &old).at(bundle)?;
    if let Err(error) = std::fs::rename(&fresh, bundle) {
        let _ = std::fs::rename(&old, bundle);
        return Err(UpdateError::io(bundle, error));
    }
    Ok(())
}

/// 用 renamex_np(RENAME_SWAP) 原子交换两个目录项
#[cfg(target_os = "macos")]
fn exchange_paths(a: &Path, b: &Path) -> std::io::Result<()> {
    use std::ffi::{c_char, c_int, c_uint, CString};
    use std::os::unix::ffi::OsStrExt;

    const RENAME_SWAP: c_uint = 0x0000_0002;
    extern "C" {
        fn renamex_np(from: *const c_char, to: *const c_char, flags: c_uint) -> c_int;
    }
    let a = CString::new(a.as_os_str().as_bytes())?;
    let b = CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: 两个参数都是有效的、以 NUL 结尾的路径字符串，调用期间一直存活
    let result = unsafe { renamex_np(a.as_ptr(), b.as_ptr(), RENAME_SWAP) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "macos"))]
fn exchange_paths(_a: &Path, _b: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// 不支持交换（老文件系统、网络卷）时返回 ENOTSUP 或 EINVAL，此时可以退回两次改名
fn exchange_unsupported(error: &std::io::Error) -> bool {
    const EINVAL: i32 = 22;
    error.kind() == std::io::ErrorKind::Unsupported || error.raw_os_error() == Some(EINVAL)
}

fn build_bundle(
    bundle: &Path,
    fresh: &Path,
    plan: &UpdatePlan,
    staging: &Path,
) -> UpdateResult<()> {
    for action in &plan.actions {
        let dest = join_relative(fresh, &action.entry.path);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).at(parent)?;
        }
        match (&action.source, &action.entry.link) {
            (Source::Unchanged, Some(target)) => make_link(target, &dest)?,
            (Source::Unchanged, None) => {
                let source = join_relative(bundle, &action.entry.path);
                std::fs::copy(&source, &dest).at(&source)?;
                // 规划之后旧包里的文件可能又被改过；复制品必须仍与清单一致，否则新包签名会失效
                if sha256_file(&dest)? != action.entry.sha256 {
                    return Err(UpdateError::Corrupted {
                        path: action.entry.path.clone(),
                    });
                }
                set_mode(&dest, action.entry.mode)?;
            }
            _ => place(&dest, action, staging)?,
        }
    }
    // 不影响新包本身的内容，做不到就照旧交给系统判断
    #[cfg(target_os = "macos")]
    if let Err(error) = disk::release_from_quarantine(fresh) {
        log::warn!(target: "update", "could not release the new bundle from quarantine: {error}");
    }
    Ok(())
}

fn apply_single(path: &Path, plan: &UpdatePlan, staging: &Path) -> UpdateResult<()> {
    let [action] = plan.actions.as_slice() else {
        return Err(UpdateError::InvalidManifest(
            "single-file package must contain one file".into(),
        ));
    };
    if action.source == Source::Unchanged {
        return Ok(());
    }
    let staged = staged_path(staging, &action.entry.path);
    set_mode(&staged, Some(action.entry.mode.unwrap_or(0o755)))?;
    // Linux 上 rename 覆盖正在运行的 AppImage 是安全的：旧进程持有的是旧 inode
    std::fs::rename(&staged, path).at(path)?;
    if let Some(parent) = path.parent() {
        disk::sync_directory(parent);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::sha256_hex;
    use crate::manifest::FileEntry;

    fn action(path: &str, content: &[u8], source: Source) -> FileAction {
        FileAction {
            entry: FileEntry {
                path: path.into(),
                size: content.len() as u64,
                sha256: sha256_hex(content),
                mode: Some(0o644),
                link: None,
                offset: 0,
                length: 1,
            },
            source,
        }
    }

    fn stage_file(staging: &Path, path: &str, content: &[u8]) {
        let dest = staged_path(staging, path);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(dest, content).unwrap();
    }

    #[test]
    fn directory_update_sets_old_files_aside_and_cleans_them_later() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("app.exe"), b"old").unwrap();
        std::fs::write(root.path().join("keep.dll"), b"same").unwrap();
        let layout = InstallLayout::Directory {
            root: root.path().to_path_buf(),
        };
        let staging = layout.staging_dir();
        prepare_staging(&staging, "1.1.0").unwrap();
        stage_file(&staging, "app.exe", b"new");
        stage_file(&staging, "ffmpeg/new.dll", b"dll");

        let plan = UpdatePlan {
            actions: vec![
                action("app.exe", b"new", Source::Full),
                action("keep.dll", b"same", Source::Unchanged),
                action("ffmpeg/new.dll", b"dll", Source::Full),
            ],
        };
        apply(&layout, &plan, &staging).unwrap();
        assert_eq!(std::fs::read(root.path().join("app.exe")).unwrap(), b"new");
        assert_eq!(
            std::fs::read(root.path().join("app.exe.neri-old")).unwrap(),
            b"old"
        );
        assert_eq!(
            std::fs::read(root.path().join("ffmpeg/new.dll")).unwrap(),
            b"dll"
        );
        assert!(!staging.exists());

        cleanup_leftovers(&layout);
        assert!(!root.path().join("app.exe.neri-old").exists());
        assert!(root.path().join("keep.dll").exists());
        assert!(!root.path().join(ASIDE_JOURNAL).exists());
    }

    #[test]
    fn cleanup_only_touches_files_the_updater_set_aside() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("app.exe"), b"old").unwrap();
        // 用户自己的文件恰好占用了让位名字，或者名字里带 .neri-old
        std::fs::write(root.path().join("app.exe.neri-old"), b"user").unwrap();
        std::fs::write(root.path().join("notes.neri-old.txt"), b"user").unwrap();
        let layout = InstallLayout::Directory {
            root: root.path().to_path_buf(),
        };
        let staging = layout.staging_dir();
        prepare_staging(&staging, "1.1.0").unwrap();
        stage_file(&staging, "app.exe", b"new");
        let plan = UpdatePlan {
            actions: vec![action("app.exe", b"new", Source::Full)],
        };
        apply(&layout, &plan, &staging).unwrap();
        assert_eq!(
            std::fs::read(root.path().join("app.exe.neri-old.1")).unwrap(),
            b"old",
            "an occupied aside name is skipped, never deleted"
        );

        // 记录被改坏指向安装目录外时不跟随
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("victim"), b"keep").unwrap();
        let journal = root.path().join(ASIDE_JOURNAL);
        let mut text = std::fs::read_to_string(&journal).unwrap();
        text.push_str(&format!("{}\n", outside.path().join("victim").display()));
        text.push_str("../victim\n");
        std::fs::write(&journal, text).unwrap();

        cleanup_leftovers(&layout);
        assert!(!root.path().join("app.exe.neri-old.1").exists());
        assert_eq!(
            std::fs::read(root.path().join("app.exe.neri-old")).unwrap(),
            b"user"
        );
        assert_eq!(
            std::fs::read(root.path().join("notes.neri-old.txt")).unwrap(),
            b"user"
        );
        assert!(outside.path().join("victim").exists());
    }

    #[test]
    fn directory_update_rolls_back_when_a_staged_file_is_missing() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("a.exe"), b"old-a").unwrap();
        std::fs::write(root.path().join("b.dll"), b"old-b").unwrap();
        let layout = InstallLayout::Directory {
            root: root.path().to_path_buf(),
        };
        let staging = layout.staging_dir();
        prepare_staging(&staging, "1.1.0").unwrap();
        stage_file(&staging, "a.exe", b"new-a");

        let plan = UpdatePlan {
            actions: vec![
                action("a.exe", b"new-a", Source::Full),
                action("b.dll", b"new-b", Source::Full),
            ],
        };
        assert!(apply(&layout, &plan, &staging).is_err());
        assert_eq!(std::fs::read(root.path().join("a.exe")).unwrap(), b"old-a");
        assert_eq!(std::fs::read(root.path().join("b.dll")).unwrap(), b"old-b");
        assert!(!root.path().join("a.exe.neri-old").exists());
    }

    /// 装着 app.exe、a.dll 的目录，和一份替换两者并新增 b.dll 的更新
    fn installed_with_staged_update(root: &Path) -> (InstallLayout, PathBuf, UpdatePlan) {
        std::fs::write(root.join("app.exe"), b"old-app").unwrap();
        std::fs::write(root.join("a.dll"), b"old-a").unwrap();
        let layout = InstallLayout::Directory {
            root: root.to_path_buf(),
        };
        let staging = layout.staging_dir();
        prepare_staging(&staging, "1.1.0").unwrap();
        stage_file(&staging, "app.exe", b"new-app");
        stage_file(&staging, "a.dll", b"new-a");
        stage_file(&staging, "b.dll", b"new-b");
        let plan = UpdatePlan {
            actions: vec![
                action("app.exe", b"new-app", Source::Full),
                action("a.dll", b"new-a", Source::Full),
                action("b.dll", b"new-b", Source::Full),
            ],
        };
        (layout, staging, plan)
    }

    fn read(root: &Path, name: &str) -> Option<String> {
        std::fs::read_to_string(root.join(name)).ok()
    }

    #[test]
    fn an_update_cut_off_before_the_executable_is_rolled_back_on_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (layout, staging, plan) = installed_with_staged_update(root);
        // 可执行文件的新内容缺失，换到最后一步才失败：说明它确实排在最后
        std::fs::remove_file(staged_path(&staging, "app.exe")).unwrap();
        assert!(apply(&layout, &plan, &staging).is_err());
        assert_eq!(read(root, "a.dll").as_deref(), Some("old-a"));
        assert!(!root.join("b.dll").exists());
        assert!(!root.join(PENDING_MARKER).exists());

        // 断电：a.dll 换好了，b.dll 换好了，app.exe 还没动
        std::fs::write(
            root.join(PENDING_MARKER),
            "a.dll\ta.dll.neri-old\nb.dll\t\napp.exe\tapp.exe.neri-old\n",
        )
        .unwrap();
        std::fs::rename(root.join("a.dll"), root.join("a.dll.neri-old")).unwrap();
        std::fs::write(root.join("a.dll"), b"new-a").unwrap();
        std::fs::write(root.join("b.dll"), b"new-b").unwrap();
        // 还没收尾时不能把旧文件当残留清掉
        cleanup_leftovers(&layout);
        assert!(root.join("a.dll.neri-old").exists());

        assert!(recover_interrupted(root));
        assert_eq!(read(root, "app.exe").as_deref(), Some("old-app"));
        assert_eq!(read(root, "a.dll").as_deref(), Some("old-a"));
        assert!(!root.join("b.dll").exists());
        assert!(!root.join("a.dll.neri-old").exists());
        assert!(!root.join(PENDING_MARKER).exists());
    }

    #[test]
    fn an_update_cut_off_while_a_file_was_moved_away_gets_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.dll.neri-old"), b"old-a").unwrap();
        std::fs::write(root.join(PENDING_MARKER), "a.dll\ta.dll.neri-old\n").unwrap();
        assert!(recover_interrupted(root));
        assert_eq!(read(root, "a.dll").as_deref(), Some("old-a"));
    }

    /// 杀毒软件正扫着新的主程序时，旧的主程序要留在原位：这时断电，下次才打得开
    #[cfg(windows)]
    #[test]
    fn the_old_executable_stays_in_place_while_the_new_one_is_held() {
        use std::os::windows::fs::OpenOptionsExt;

        const FILE_SHARE_READ: u32 = 1;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (layout, staging, plan) = installed_with_staged_update(root);
        let scanning = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(staged_path(&staging, "app.exe"))
            .unwrap();
        let executable = root.join("app.exe");
        let update = std::thread::spawn(move || apply(&layout, &plan, &staging));
        let samples = (0..60)
            .filter(|_| {
                std::thread::sleep(std::time::Duration::from_millis(10));
                executable.exists()
            })
            .count();
        assert!(samples > 45, "在原位的次数只有 {samples}/60");
        drop(scanning);
        update.join().unwrap().unwrap();
        assert_eq!(read(root, "app.exe").as_deref(), Some("new-app"));
        assert_eq!(read(root, "app.exe.neri-old").as_deref(), Some("old-app"));
    }

    /// 权限不足等原因查不出文件在不在：不能当成不存在，否则旧文件会在回滚时被删掉
    #[cfg(unix)]
    #[test]
    fn nothing_is_changed_when_an_installed_file_cannot_be_inspected() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (layout, staging, mut plan) = installed_with_staged_update(root);
        let locked = root.join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("c.dll"), b"old-c").unwrap();
        stage_file(&staging, "locked/c.dll", b"new-c");
        plan.actions
            .push(action("locked/c.dll", b"new-c", Source::Full));
        let permissions = |mode| std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&locked, permissions(0o000)).unwrap();
        // root 不受权限限制，测不出来
        let readable = std::fs::symlink_metadata(locked.join("c.dll")).is_ok();
        let result = apply(&layout, &plan, &staging);

        std::fs::write(
            root.join(PENDING_MARKER),
            "locked/c.dll\tlocked/c.dll.neri-old\n",
        )
        .unwrap();
        let recovered = recover_interrupted(root);
        std::fs::set_permissions(&locked, permissions(0o755)).unwrap();
        if readable {
            return;
        }
        assert!(result.is_err());
        assert!(!recovered, "没查清楚就不能当成已经还原");
        assert!(root.join(PENDING_MARKER).exists());
        assert_eq!(read(root, "app.exe").as_deref(), Some("old-app"));
        assert_eq!(read(root, "a.dll").as_deref(), Some("old-a"));
        assert_eq!(read(root, "locked/c.dll").as_deref(), Some("old-c"));
    }

    #[test]
    fn an_update_cut_off_after_every_file_was_placed_is_completed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (layout, staging, plan) = installed_with_staged_update(root);
        apply(&layout, &plan, &staging).unwrap();
        assert!(!root.join(PENDING_MARKER).exists());

        // 断电发生在写让位记录之前
        std::fs::remove_file(root.join(ASIDE_JOURNAL)).unwrap();
        std::fs::write(
            root.join(PENDING_MARKER),
            "a.dll\ta.dll.neri-old\nb.dll\t\napp.exe\tapp.exe.neri-old\n",
        )
        .unwrap();
        assert!(recover_interrupted(root));
        assert_eq!(read(root, "app.exe").as_deref(), Some("new-app"));
        assert_eq!(read(root, "b.dll").as_deref(), Some("new-b"));
        cleanup_leftovers(&layout);
        assert!(!root.join("app.exe.neri-old").exists());
        assert!(!root.join("a.dll.neri-old").exists());
        assert!(!root.join(PENDING_MARKER).exists());
    }

    #[test]
    fn a_damaged_plan_never_touches_files_outside_the_install() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("app");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(outer.path().join("victim"), b"keep").unwrap();
        for plan in ["../victim\t\n", "no separator\n", "\ta.dll\n"] {
            std::fs::write(root.join(PENDING_MARKER), plan).unwrap();
            assert!(recover_interrupted(&root));
            assert!(!root.join(PENDING_MARKER).exists());
        }
        assert!(outer.path().join("victim").exists());
        assert!(recover_interrupted(&root), "nothing pending is fine");
    }

    #[test]
    fn staging_is_wiped_when_the_target_version_changes() {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join(".neri-update");
        prepare_staging(&staging, "1.1.0").unwrap();
        std::fs::write(staging.join("leftover"), b"x").unwrap();
        prepare_staging(&staging, "1.1.0").unwrap();
        assert!(staging.join("leftover").exists());
        prepare_staging(&staging, "1.2.0").unwrap();
        assert!(!staging.join("leftover").exists());
    }

    #[cfg(unix)]
    #[test]
    fn bundle_update_swaps_in_an_exact_new_tree() {
        let parent = tempfile::tempdir().unwrap();
        let bundle = parent.path().join("NeriPlayer.app");
        std::fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        std::fs::write(bundle.join("Contents/MacOS/neri"), b"old-exe").unwrap();
        std::fs::write(bundle.join("Contents/Info.plist"), b"plist").unwrap();
        std::fs::write(bundle.join("Contents/obsolete"), b"gone").unwrap();
        let layout = InstallLayout::MacBundle {
            bundle: bundle.clone(),
        };
        let staging = layout.staging_dir();
        prepare_staging(&staging, "1.1.0").unwrap();
        stage_file(&staging, "Contents/MacOS/neri", b"new-exe");

        let mut link = action("Contents/Frameworks/libx.dylib", b"", Source::Link);
        link.entry.link = Some("libx.1.dylib".into());
        let mut exe = action(
            "Contents/MacOS/neri",
            b"new-exe",
            Source::Patch {
                set: 0,
                offset: 0,
                length: 1,
            },
        );
        exe.entry.mode = Some(0o755);
        let plan = UpdatePlan {
            actions: vec![
                exe,
                action("Contents/Info.plist", b"plist", Source::Unchanged),
                link,
            ],
        };
        apply(&layout, &plan, &staging).unwrap();

        assert_eq!(
            std::fs::read(bundle.join("Contents/MacOS/neri")).unwrap(),
            b"new-exe"
        );
        assert_eq!(
            std::fs::read(bundle.join("Contents/Info.plist")).unwrap(),
            b"plist"
        );
        assert!(!bundle.join("Contents/obsolete").exists());
        assert_eq!(
            std::fs::read_link(bundle.join("Contents/Frameworks/libx.dylib")).unwrap(),
            PathBuf::from("libx.1.dylib")
        );
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(bundle.join("Contents/MacOS/neri"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);

        assert!(sibling(&bundle, ".neri-old").exists());
        cleanup_leftovers(&layout);
        assert!(!sibling(&bundle, ".neri-old").exists());
    }

    #[cfg(unix)]
    #[test]
    fn single_file_update_replaces_the_appimage() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("NeriPlayer.AppImage");
        std::fs::write(&image, b"old").unwrap();
        let layout = InstallLayout::SingleFile {
            path: image.clone(),
        };
        let staging = layout.staging_dir();
        prepare_staging(&staging, "1.1.0").unwrap();
        stage_file(&staging, "NeriPlayer.AppImage", b"new");
        let mut file = action("NeriPlayer.AppImage", b"new", Source::Full);
        file.entry.mode = None;
        apply(
            &layout,
            &UpdatePlan {
                actions: vec![file],
            },
            &staging,
        )
        .unwrap();
        assert_eq!(std::fs::read(&image).unwrap(), b"new");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&image).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }

    #[cfg(unix)]
    #[test]
    fn bundle_update_stops_when_an_unchanged_file_was_modified_since_planning() {
        let parent = tempfile::tempdir().unwrap();
        let bundle = parent.path().join("NeriPlayer.app");
        std::fs::create_dir_all(bundle.join("Contents")).unwrap();
        std::fs::write(bundle.join("Contents/Info.plist"), b"edited after planning").unwrap();
        let layout = InstallLayout::MacBundle {
            bundle: bundle.clone(),
        };
        let staging = layout.staging_dir();
        prepare_staging(&staging, "1.1.0").unwrap();
        let plan = UpdatePlan {
            actions: vec![action("Contents/Info.plist", b"plist", Source::Unchanged)],
        };
        assert!(matches!(
            apply(&layout, &plan, &staging),
            Err(UpdateError::Corrupted { .. })
        ));
        assert_eq!(
            std::fs::read(bundle.join("Contents/Info.plist")).unwrap(),
            b"edited after planning"
        );
        assert!(!sibling(&bundle, ".neri-new").exists());
        assert!(!sibling(&bundle, ".neri-old").exists());
    }
}
