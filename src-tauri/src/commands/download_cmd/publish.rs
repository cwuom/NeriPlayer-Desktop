//! 下载先在下载目录的 `.tmp` 里备齐音频、标签、歌词和封面，全部完成才一次放到用户看得到的位置
//!
//! 重新下载也走这里：旧文件留到新文件放好、下载清单写完才删。中途失败时已经放好的撤掉，
//! 被换下的旧文件回到原处；进程中途没了，下次校验清单时按留下的记录撤销。
//! 不是这首下载自己写的同名文件一律不覆盖

use std::collections::HashSet;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use neri_common::error::{AppError, AppResult};
use neri_common::fsutil::{atomic_write, retry_while_held};
use neri_library::downloads::DownloadedTrack;
use serde::{Deserialize, Serialize};
use tempfile::TempDir;

use super::sidecars::own_sidecars;
use super::{metadata, path_exists_including_broken_symlink};

/// 备料目录的名字前缀，崩溃后留下的按它清扫
pub(super) const STAGING_PREFIX: &str = "neri-download-";

/// 被换下的旧文件暂存在这里。放不回去时它是唯一一份，清扫时不能碰
const BACKUP_PREFIX: &str = "neri-replaced-";
const JOURNAL: &str = "journal.json";

pub(super) fn staging_dir(downloads: &Path) -> AppResult<TempDir> {
    Ok(temporary_dir(downloads, STAGING_PREFIX)?)
}

fn temporary_dir(downloads: &Path, prefix: &str) -> io::Result<TempDir> {
    let temporary = downloads.join(".tmp");
    std::fs::create_dir_all(&temporary)?;
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(temporary)
}

/// 是不是磁盘上的同一个文件。目录的写法可以不同；Windows 和默认的 macOS 盘不分大小写，
/// `Song.lrc` 和 `song.lrc` 也是同一个
pub(super) fn is_same_entry(left: &Path, right: &Path) -> bool {
    let directory = |path: &Path| path.parent().and_then(|parent| parent.canonicalize().ok());
    // 已有的文件会解析成磁盘上真正的名字。链接会解析到别处，只按名字比较
    let on_disk = |path: &Path| {
        let metadata = std::fs::symlink_metadata(path).ok()?;
        (!metadata.is_symlink())
            .then(|| path.canonicalize().ok())
            .flatten()
    };
    left == right
        || (directory(left).is_some_and(|parent| Some(parent) == directory(right))
            && (left.file_name() == right.file_name()
                || on_disk(left).is_some_and(|file| Some(file) == on_disk(right))))
}

/// 用来认出文件在这期间有没有被改过或换掉；改名和硬链接都不会改变它
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Fingerprint {
    len: u64,
    modified: SystemTime,
}

impl Fingerprint {
    /// 不存在或不是文件时为空
    fn of(path: &Path) -> Option<Self> {
        let metadata = std::fs::symlink_metadata(path).ok()?;
        (!metadata.is_dir()).then_some(Self {
            len: metadata.len(),
            modified: metadata.modified().ok()?,
        })
    }
}

/// 动手之前写下要放哪些文件。被换下的旧文件以序号为名存在同一个目录里
#[derive(Serialize, Deserialize)]
struct Journal {
    id: String,
    /// 清单里已经是这个时间，说明那次下载已经完成
    downloaded_at: u64,
    /// （相对下载目录的位置，新文件）
    files: Vec<(String, Fingerprint)>,
}

/// 把备好的下载放进下载目录并写入清单，清单里的旧记录一起换掉；失败时文件和清单都和之前一样。
/// `staged` 是备好的音频，`track.file_path` 是它的最终位置，`metadata` 里的附属文件路径还指着备料目录。
/// 调用时要持有清单锁
pub(super) fn commit(
    manifest: &mut Vec<DownloadedTrack>,
    staged: &Path,
    track: &mut DownloadedTrack,
    metadata: &mut metadata::DownloadMetadata,
    save: impl FnOnce(&[DownloadedTrack]) -> AppResult<()>,
) -> AppResult<()> {
    let previous = manifest
        .iter()
        .find(|item| item.id == track.id)
        .map(|item| PathBuf::from(&item.file_path));
    let publication = publish(staged, track, metadata, previous.as_deref())?;
    // 标签会改变容器大小，清单必须记录最终音频而不是网络传输长度
    track.file_size = std::fs::metadata(&track.file_path)?.len();
    manifest.retain(|item| item.id != track.id);
    manifest.push(track.clone());
    save(manifest)?;
    publication.finish();
    Ok(())
}

fn publish(
    staged: &Path,
    track: &DownloadedTrack,
    metadata: &mut metadata::DownloadMetadata,
    previous: Option<&Path>,
) -> AppResult<Publication> {
    let invalid_name = || AppError::Metadata("下载文件名无效".into());
    let target = Path::new(&track.file_path);
    let root = target.parent().ok_or_else(invalid_name)?;
    let target_metadata = metadata::metadata_path(target).ok_or_else(invalid_name)?;
    let staged_metadata = metadata::metadata_path(staged).ok_or_else(invalid_name)?;

    let mut own = Vec::new();
    if let Some(previous) = previous {
        own.push(previous.to_path_buf());
        own.extend(own_sidecars(previous));
    }
    // 音频已经不在、只剩元数据文件的旧下载：是同一首歌，它写过的附属文件也可以换掉；
    // 是另一首同名的歌，只有这份没有音频可配的元数据让出位置
    let leftover = metadata::read_metadata(target).and_then(|record| record.stable_key);
    if leftover.is_some() && leftover == metadata.stable_key {
        own.extend(own_sidecars(target));
    }
    own.push(target_metadata.clone());
    let mut publication = Publication::new(root, own)?;

    let mut files = Vec::new();
    for (reference, directory) in [
        (&mut metadata.lyric_path, "Lyrics"),
        (&mut metadata.translated_lyric_path, "Lyrics"),
        (&mut metadata.romanized_lyric_path, "Lyrics"),
        (&mut metadata.cover_path, "Covers"),
    ] {
        let Some(sidecar) = reference.take().map(PathBuf::from) else {
            continue;
        };
        let folder = root.join(directory);
        std::fs::create_dir_all(&folder)?;
        let destination = folder.join(sidecar.file_name().ok_or_else(invalid_name)?);
        // 用户自己的同名文件留着，也不记到这首下载名下；下载到的歌词仍在元数据和标签里
        if publication.is_taken(&destination) {
            log_kept(&destination);
            continue;
        }
        *reference = Some(destination.to_string_lossy().into_owned());
        files.push((sidecar, destination));
    }
    metadata.write(staged)?;
    let sidecars = files.len();
    files.push((staged_metadata, target_metadata));
    files.push((staged.to_path_buf(), target.to_path_buf()));

    publication.write_journal(track, &files)?;
    for (index, (from, to)) in files.iter().enumerate() {
        match publication.place(index, from, to) {
            Ok(()) => {}
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error.into()),
            // 刚刚才出现的同名文件。元数据里记了它也不要紧，内容对不上就不会当成下载的
            Err(_) if index < sidecars => log_kept(to),
            Err(_) => return Err(AppError::Other("下载文件名在传输期间发生冲突".into())),
        }
    }
    Ok(publication)
}

fn log_kept(path: &Path) {
    log::info!(
        target: "download",
        "kept an existing file instead of the downloaded sidecar: {}",
        path.display()
    );
}

/// 正在放置的一批文件。没走到 `finish` 就被丢弃时全部撤销
struct Publication {
    root: PathBuf,
    /// 旧下载自己的、还没被换掉的文件
    outdated: Vec<(PathBuf, Fingerprint)>,
    /// 原来没有文件的位置，和刚放上去的文件
    placed: Vec<(PathBuf, Option<Fingerprint>)>,
    /// （位置，刚换上去的文件，旧文件的备份）
    replaced: Vec<(PathBuf, Option<Fingerprint>, PathBuf)>,
    backup: Option<TempDir>,
}

impl Publication {
    fn new(root: &Path, previous: Vec<PathBuf>) -> io::Result<Self> {
        let mut outdated: Vec<(PathBuf, Fingerprint)> = Vec::new();
        for path in previous {
            if outdated
                .iter()
                .any(|(known, _)| is_same_entry(known, &path))
            {
                continue;
            }
            if let Some(fingerprint) = Fingerprint::of(&path) {
                outdated.push((path, fingerprint));
            }
        }
        Ok(Self {
            root: root.to_path_buf(),
            outdated,
            placed: Vec::new(),
            replaced: Vec::new(),
            backup: Some(temporary_dir(root, BACKUP_PREFIX)?),
        })
    }

    /// 旧下载自己的文件在 `outdated` 里的位置；确认归属之后又被改过或换掉的不算
    fn own(&self, target: &Path) -> Option<usize> {
        self.outdated.iter().position(|(path, fingerprint)| {
            is_same_entry(path, target) && Fingerprint::of(path) == Some(*fingerprint)
        })
    }

    fn is_taken(&self, target: &Path) -> bool {
        path_exists_including_broken_symlink(target) && self.own(target).is_none()
    }

    fn backup_dir(&self) -> io::Result<&Path> {
        self.backup
            .as_ref()
            .map(TempDir::path)
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    fn write_journal(
        &self,
        track: &DownloadedTrack,
        files: &[(PathBuf, PathBuf)],
    ) -> AppResult<()> {
        let files = files
            .iter()
            .map(|(staged, target)| {
                let name = target.strip_prefix(&self.root).ok()?.to_str()?;
                Some((name.to_owned(), Fingerprint::of(staged)?))
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| AppError::Metadata("下载文件名无效".into()))?;
        let journal = Journal {
            id: track.id.clone(),
            downloaded_at: track.downloaded_at,
            files,
        };
        atomic_write(
            self.backup_dir()?.join(JOURNAL),
            &serde_json::to_vec(&journal)?,
        )?;
        Ok(())
    }

    /// 只有旧下载自己的文件会被换掉，其余已经存在的报 `AlreadyExists`
    fn place(&mut self, index: usize, staged: &Path, target: &Path) -> io::Result<()> {
        let Some(own) = self.own(target) else {
            move_without_overwriting(staged, target)?;
            self.placed
                .push((target.to_path_buf(), Fingerprint::of(target)));
            return Ok(());
        };
        let held = |error: io::Error| {
            // 不能沿用 AlreadyExists，那表示这个文件不归这首下载
            io::Error::other(format!(
                "旧文件暂时不能替换，已保留: {}: {error}",
                target.display()
            ))
        };
        let backup = self.backup_dir()?.join(index.to_string());
        back_up(target, &backup).map_err(held)?;
        let (original, _) = self.outdated.swap_remove(own);
        let placed = relocate(staged, target);
        // 没换成而旧文件还在原处就不用还原，它被占用时也还原不了
        if placed.is_ok() || !path_exists_including_broken_symlink(target) {
            self.replaced
                .push((original, Fingerprint::of(target), backup));
        }
        placed.map_err(held)
    }

    /// 清单已经写好，删掉旧下载剩下的文件。这时失败只会多留下旧文件，新下载不受影响
    fn finish(mut self) {
        self.placed.clear();
        self.replaced.clear();
        for (path, fingerprint) in std::mem::take(&mut self.outdated) {
            // 写清单期间用户又改了这个文件，它就不再是下载的那份
            if Fingerprint::of(&path) != Some(fingerprint) {
                continue;
            }
            if let Err(error) = retry_while_held(|| std::fs::remove_file(&path)) {
                log::warn!(target: "download", "could not remove the replaced download {}: {error}", path.display());
            }
        }
    }
}

impl Drop for Publication {
    fn drop(&mut self) {
        // 清单可能等了一会儿才写失败，这期间被用户改过的文件不再是下载放的那份，留着
        let edited = |path: &Path, placed: Option<Fingerprint>| {
            let current = Fingerprint::of(path);
            current.is_some() && current != placed
        };
        let mut stranded = false;
        for (path, placed) in self.placed.drain(..) {
            if edited(&path, placed) {
                log_kept(&path);
                continue;
            }
            if let Err(error) = retry_while_held(|| std::fs::remove_file(&path)) {
                stranded = true;
                log::error!(target: "download", "could not withdraw {}: {error}", path.display());
            }
        }
        for (target, placed, backup) in self.replaced.drain(..) {
            if edited(&target, placed) {
                stranded = true;
                log_kept(&target);
                continue;
            }
            if let Err(error) = relocate(&backup, &target) {
                stranded = true;
                log::error!(target: "download", "could not restore {}: {error}", target.display());
            }
        }
        // 备份和记录都留着，下次校验清单时接着撤销
        if let Some(directory) = self.backup.take().filter(|_| stranded) {
            // 不能写进日志的参数里：日志关掉时参数不会求值，备份就跟着删了
            let directory = directory.keep();
            log::error!(target: "download", "replaced files retained at {}", directory.display());
        }
    }
}

/// 上次放到一半进程就没了的下载：清单还没写就撤销并放回旧文件，写完了只清理备份。
/// 调用时要持有清单锁，这样本进程不会有正在放置的下载。
/// 返回旧音频还在备份里、这次没能放回去的曲目，它们的记录不能当成文件已删除清掉
pub(super) fn recover_interrupted(root: &Path, manifest: &[DownloadedTrack]) -> HashSet<String> {
    let mut waiting = HashSet::new();
    let Ok(entries) = std::fs::read_dir(root.join(".tmp")) else {
        return waiting;
    };
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with(BACKUP_PREFIX)
        {
            continue;
        }
        let directory = entry.path();
        let journal = std::fs::read(directory.join(JOURNAL))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Journal>(&bytes).ok());
        let Some(journal) = journal else {
            // 还没写记录就中断，里面是空的；万一不空就删不掉，正好留着
            let _ = std::fs::remove_dir(&directory);
            continue;
        };
        let finished = manifest
            .iter()
            .any(|track| track.id == journal.id && track.downloaded_at == journal.downloaded_at);
        if finished || withdraw(root, &directory, &journal) {
            log::info!(target: "download", "recovered an interrupted download: finished={finished}");
            let _ = std::fs::remove_dir_all(&directory);
            continue;
        }
        // 音频总是最后一个放
        let audio = journal.files.len().saturating_sub(1).to_string();
        if Fingerprint::of(&directory.join(audio)).is_some() {
            waiting.insert(journal.id);
        }
    }
    waiting
}

/// 撤销一次中断的放置，全部处理完返回 true。中断之后又被用户改过的文件不动，它的备份也留着
fn withdraw(root: &Path, directory: &Path, journal: &Journal) -> bool {
    let mut complete = true;
    for (index, (name, placed)) in journal.files.iter().enumerate() {
        let name = Path::new(name);
        // 记录在下载目录里，别的程序也能写；只认目录里面的位置
        if !name
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
        {
            return false;
        }
        let target = root.join(name);
        // 目录外面的不碰：下载目录可能和别人共用，`Lyrics` 能被换成指向别处的链接
        if leads_outside(root, &target) {
            complete = false;
            log::warn!(target: "download", "not undoing an interrupted download through a link: {}", target.display());
            continue;
        }
        let backup = directory.join(index.to_string());
        let current = Fingerprint::of(&target);
        let result = match Fingerprint::of(&backup) {
            Some(old) if current == Some(old) => Ok(()),
            Some(_) if current.is_none() || current == Some(*placed) => relocate(&backup, &target),
            Some(_) => Err(io::Error::other("changed after the interruption")),
            // 动手之前这里没有文件，空的就是刚占住名字、还没换成真正内容的那个
            None if current.is_some_and(|file| file == *placed || file.len == 0) => {
                retry_while_held(|| std::fs::remove_file(&target))
            }
            None => Ok(()),
        };
        if let Err(error) = result {
            complete = false;
            log::warn!(target: "download", "could not undo an interrupted download at {}: {error}", target.display());
        }
    }
    complete
}

/// 所在的目录是链接，实际在 `root` 外面
fn leads_outside(root: &Path, target: &Path) -> bool {
    let resolve = |path: &Path| path.canonicalize().ok();
    match (resolve(root), target.parent().and_then(resolve)) {
        (Some(root), Some(folder)) => !folder.starts_with(root),
        // 目录不存在，后面的操作自己会失败
        _ => false,
    }
}

/// 先给旧文件留一份硬链接再原位替换，这样任何时刻断电，原来的位置上都有一份完整的文件；
/// 不支持硬链接的盘（exFAT、部分网络盘）只能先把它移开
fn back_up(path: &Path, backup: &Path) -> io::Result<()> {
    std::fs::hard_link(path, backup).or_else(|_| relocate(path, backup))
}

/// 硬链接遇到同名文件会直接失败，不会像改名那样覆盖它。备料目录里剩下的那个名字随目录一起删
fn move_without_overwriting(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::hard_link(from, to).or_else(|_| claim_and_move(from, to))
}

/// 不支持硬链接的盘先独占创建一个空文件占住名字，名字已经有人用时这一步就会失败，再把它换成真正的内容
fn claim_and_move(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    relocate(from, to).inspect_err(|_| {
        let _ = std::fs::remove_file(to);
    })
}

/// 改名，目标已存在就换掉它；失败时目标不变。`Lyrics/`、`Covers/` 可能是指向别的盘的链接，
/// 改不了名时先在目标旁边写好一份再换上
fn relocate(from: &Path, to: &Path) -> io::Result<()> {
    retry_while_held(|| match std::fs::rename(from, to) {
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => copy_across(from, to),
        result => result,
    })
}

fn copy_across(from: &Path, to: &Path) -> io::Result<()> {
    let copied = tempfile::NamedTempFile::new_in(to.parent().unwrap_or(Path::new(".")))?;
    std::fs::copy(from, copied.path())?;
    // 中断后靠修改时间认出这是下载放的文件
    copied
        .as_file()
        .set_modified(std::fs::metadata(from)?.modified()?)?;
    copied.persist(to)?;
    // 剩下的这份在临时目录里，随目录一起删；是旧文件的话马上会被换掉
    let _ = std::fs::remove_file(from);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    const KEY: &str = "42|album|";

    /// 下载目录里的全部文件与内容，`.tmp` 里不该留下东西
    fn contents(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut files = BTreeMap::new();
        let mut folders = vec![root.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let name = path.strip_prefix(root).unwrap().to_path_buf();
                    files.insert(name, std::fs::read(&path).unwrap());
                }
            }
        }
        files
    }

    fn cover_name(ext: &str) -> String {
        format!("Song-{}.{ext}", metadata::cover_suffix(KEY))
    }

    fn track(root: &Path, name: &str) -> DownloadedTrack {
        DownloadedTrack {
            id: "netease:42".into(),
            title: "Song".into(),
            artist: "Artist".into(),
            album: "album".into(),
            duration_ms: 1_000,
            cover_url: None,
            source: "netease".into(),
            file_path: root.join(name).to_string_lossy().into_owned(),
            file_size: 0,
            downloaded_at: 1,
        }
    }

    /// 备好一次下载：音频、歌词、翻译和封面，内容都带上 `version`
    struct Prepared {
        staging: TempDir,
        track: DownloadedTrack,
        metadata: metadata::DownloadMetadata,
    }

    impl Prepared {
        fn new(root: &Path, name: &str, version: &str, cover: &str) -> Self {
            let staging = staging_dir(root).unwrap();
            let stem = Path::new(name).file_stem().unwrap().to_str().unwrap();
            let write = |path: PathBuf, text: String| {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, text).unwrap();
                Some(path.to_string_lossy().into_owned())
            };
            write(staging.path().join(name), format!("{version} audio"));
            let lyrics = staging.path().join("Lyrics");
            let metadata = metadata::DownloadMetadata {
                stable_key: Some(KEY.into()),
                lyric_path: write(
                    lyrics.join(format!("{stem}.lrc")),
                    format!("{version} lyrics"),
                ),
                original_lyric: Some(format!("{version} lyrics")),
                translated_lyric_path: write(
                    lyrics.join(format!("{stem}_trans.lrc")),
                    format!("{version} translation"),
                ),
                original_translated_lyric: Some(format!("{version} translation")),
                cover_path: write(
                    staging
                        .path()
                        .join("Covers")
                        .join(cover_name(cover).replacen("Song", stem, 1)),
                    format!("{version} cover"),
                ),
                ..Default::default()
            };
            Self {
                staging,
                track: track(root, name),
                metadata,
            }
        }

        fn commit(
            mut self,
            manifest: &mut Vec<DownloadedTrack>,
            save: impl FnOnce(&[DownloadedTrack]) -> AppResult<()>,
        ) -> AppResult<()> {
            let staged = self
                .staging
                .path()
                .join(Path::new(&self.track.file_path).file_name().unwrap());
            commit(manifest, &staged, &mut self.track, &mut self.metadata, save)
        }
    }

    /// 让 `file` 暂时删不掉也移不进 `folder`，放开后恢复：Windows 上占住文件，其余系统锁住文件夹
    #[cfg(windows)]
    fn stick(file: &Path, _folder: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        let mut options = std::fs::OpenOptions::new();
        options.read(true).share_mode(1).open(file).unwrap()
    }

    #[cfg(unix)]
    fn stick(_file: &Path, folder: &Path) -> impl Drop {
        use std::os::unix::fs::PermissionsExt;
        struct Locked(PathBuf);
        impl Drop for Locked {
            fn drop(&mut self) {
                let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
            }
        }
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        Locked(folder.to_path_buf())
    }

    fn downloaded(root: &Path, name: &str) -> Vec<DownloadedTrack> {
        let mut manifest = Vec::new();
        Prepared::new(root, name, "old", "jpg")
            .commit(&mut manifest, |_| Ok(()))
            .unwrap();
        manifest
    }

    #[test]
    fn a_redownload_replaces_every_file_of_the_old_one() {
        for name in ["Song.flac", "Song.mp3"] {
            let root = tempfile::tempdir().unwrap();
            let mut manifest = downloaded(root.path(), "Song.mp3");
            Prepared::new(root.path(), name, "new", "png")
                .commit(&mut manifest, |_| Ok(()))
                .unwrap();

            let mut files = contents(root.path());
            let metadata = files
                .remove(Path::new(&format!("{name}.npmeta.json")))
                .unwrap();
            let expected = [
                (PathBuf::from(name), "new audio"),
                (Path::new("Lyrics").join("Song.lrc"), "new lyrics"),
                (
                    Path::new("Lyrics").join("Song_trans.lrc"),
                    "new translation",
                ),
                (Path::new("Covers").join(cover_name("png")), "new cover"),
            ];
            let expected: BTreeMap<_, _> = expected
                .map(|(path, text)| (path, text.as_bytes().to_vec()))
                .into();
            assert_eq!(files, expected);
            let metadata: metadata::DownloadMetadata = serde_json::from_slice(&metadata).unwrap();
            assert_eq!(
                metadata.lyric_path.map(PathBuf::from),
                Some(root.path().join("Lyrics").join("Song.lrc"))
            );
            assert_eq!(manifest.len(), 1);
            assert_eq!(Path::new(&manifest[0].file_path), root.path().join(name));
            assert_eq!(manifest[0].file_size, "new audio".len() as u64);
        }
    }

    /// 回归：重新下载先删旧文件，之后失败就没有离线文件了
    #[test]
    fn a_redownload_that_fails_at_the_last_step_restores_every_old_file() {
        for name in ["Song.flac", "Song.mp3"] {
            let root = tempfile::tempdir().unwrap();
            let mut manifest = downloaded(root.path(), "Song.mp3");
            let before = contents(root.path());
            let error = Prepared::new(root.path(), name, "new", "png")
                .commit(&mut manifest, |_| {
                    assert_eq!(std::fs::read(root.path().join(name)).unwrap(), b"new audio");
                    Err(AppError::Other("database is locked".into()))
                })
                .unwrap_err();
            assert!(error.to_string().contains("database is locked"));
            assert_eq!(contents(root.path()), before);
        }
    }

    /// 回归：清单可能要等一会儿才写得进去，这期间用户改过的文件在撤销时被删掉或盖掉
    #[test]
    fn files_edited_before_the_manifest_failed_are_kept() {
        let root = tempfile::tempdir().unwrap();
        let mut manifest = downloaded(root.path(), "Song.mp3");
        let mut expected = contents(root.path());
        let lyrics = Path::new("Lyrics").join("Song.lrc");
        let cover = Path::new("Covers").join(cover_name("png"));
        Prepared::new(root.path(), "Song.mp3", "new", "png")
            .commit(&mut manifest, |_| {
                for path in [&lyrics, &cover] {
                    std::fs::write(root.path().join(path), b"edited by the user").unwrap();
                }
                Err(AppError::Other("database is locked".into()))
            })
            .unwrap_err();

        let mut files = contents(root.path());
        files.retain(|path, _| !path.starts_with(".tmp"));
        for path in [lyrics, cover] {
            expected.insert(path, b"edited by the user".to_vec());
        }
        assert_eq!(files, expected);
        assert!(contents(&root.path().join(".tmp"))
            .values()
            .any(|content| content == b"old lyrics"));
    }

    /// 回归：撤销时新文件暂时删不掉，恢复记录却跟着清掉了，它就一直占着名字
    #[test]
    fn a_file_that_could_not_be_withdrawn_is_removed_later() {
        let root = tempfile::tempdir().unwrap();
        let mut manifest = downloaded(root.path(), "Song.mp3");
        let before = contents(root.path());
        let cover = root.path().join("Covers").join(cover_name("png"));
        let mut stuck = None;
        Prepared::new(root.path(), "Song.mp3", "new", "png")
            .commit(&mut manifest.clone(), |_| {
                stuck = Some(stick(&cover, cover.parent().unwrap()));
                Err(AppError::Other("database is locked".into()))
            })
            .unwrap_err();
        drop(stuck);
        assert!(cover.exists());

        manifest[0].downloaded_at = 2;
        assert!(recover_interrupted(root.path(), &manifest).is_empty());
        assert_eq!(contents(root.path()), before);
    }

    /// 回归：不分大小写的盘上，标题只改了大小写又换了格式时，新歌词因为“已存在”被跳过，
    /// 随后旧歌词又被清掉，两份都没了
    #[test]
    fn a_title_that_only_changed_its_case_is_still_the_same_file() {
        for name in ["song.flac", "song.mp3"] {
            let root = tempfile::tempdir().unwrap();
            let mut manifest = downloaded(root.path(), "Song.mp3");
            let before = contents(root.path());
            Prepared::new(root.path(), name, "new", "jpg")
                .commit(&mut manifest.clone(), |_| {
                    Err(AppError::Other("database is locked".into()))
                })
                .unwrap_err();
            assert_eq!(contents(root.path()), before);

            Prepared::new(root.path(), name, "new", "jpg")
                .commit(&mut manifest, |_| Ok(()))
                .unwrap();
            let read = |path: PathBuf| std::fs::read(root.path().join(path)).unwrap();
            assert_eq!(read(name.into()), b"new audio");
            assert_eq!(read(Path::new("Lyrics").join("song.lrc")), b"new lyrics");
            assert_eq!(
                read(Path::new("Lyrics").join("song_trans.lrc")),
                b"new translation"
            );
            let record = metadata::read_metadata(&root.path().join(name)).unwrap();
            assert_eq!(
                std::fs::read(record.cover_path.unwrap()).unwrap(),
                b"new cover"
            );
            assert_eq!(contents(root.path()).len(), 5);
        }
    }

    /// 回归：下载会覆盖用户在 Lyrics/ 里放的同名歌词，删除下载时又把它删掉
    #[test]
    fn a_download_never_overwrites_or_owns_the_users_lyrics() {
        let root = tempfile::tempdir().unwrap();
        let lyrics = root.path().join("Lyrics").join("Song.lrc");
        std::fs::create_dir(lyrics.parent().unwrap()).unwrap();
        std::fs::write(&lyrics, b"mine").unwrap();

        let mut manifest = downloaded(root.path(), "Song.mp3");
        assert_eq!(std::fs::read(&lyrics).unwrap(), b"mine");
        let audio = root.path().join("Song.mp3");
        let metadata = metadata::read_metadata(&audio).unwrap();
        assert_eq!(metadata.lyric_path, None);
        assert_eq!(metadata.original_lyric.as_deref(), Some("old lyrics"));
        assert!(metadata.translated_lyric_path.is_some());

        Prepared::new(root.path(), "Song.mp3", "new", "jpg")
            .commit(&mut manifest, |_| Ok(()))
            .unwrap();
        assert_eq!(std::fs::read(&lyrics).unwrap(), b"mine");

        super::super::remove_download_artifacts_strict(&audio)
            .unwrap()
            .commit()
            .unwrap();
        assert_eq!(
            contents(root.path()),
            BTreeMap::from([(Path::new("Lyrics").join("Song.lrc"), b"mine".to_vec())])
        );
    }

    #[test]
    fn a_redownload_keeps_the_lyrics_the_user_edited() {
        let root = tempfile::tempdir().unwrap();
        let mut manifest = downloaded(root.path(), "Song.mp3");
        let lyrics = root.path().join("Lyrics").join("Song.lrc");
        std::fs::write(&lyrics, b"corrected by hand").unwrap();
        Prepared::new(root.path(), "Song.flac", "new", "jpg")
            .commit(&mut manifest, |_| Ok(()))
            .unwrap();
        assert_eq!(std::fs::read(&lyrics).unwrap(), b"corrected by hand");
        assert!(!root.path().join("Song.mp3").exists());
    }

    /// 传输期间用户放进来一个同名音频：不覆盖它，已经放好的歌词和封面撤掉
    #[test]
    fn a_name_taken_during_the_transfer_leaves_the_folder_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("Song.mp3"), b"mine").unwrap();
        let before = contents(root.path());
        let mut manifest = Vec::new();
        let error = Prepared::new(root.path(), "Song.mp3", "new", "jpg")
            .commit(&mut manifest, |_| panic!("the manifest must not change"))
            .unwrap_err();
        assert!(error.to_string().contains("冲突"));
        assert_eq!(contents(root.path()), before);
    }

    /// 旧文件被手动删掉、只剩附属文件时，重新下载照常完成，也不留下没人管的旧附属文件
    #[test]
    fn leftovers_of_a_download_whose_audio_is_gone_are_replaced() {
        let root = tempfile::tempdir().unwrap();
        downloaded(root.path(), "Song.mp3");
        std::fs::remove_file(root.path().join("Song.mp3")).unwrap();
        Prepared::new(root.path(), "Song.mp3", "new", "png")
            .commit(&mut Vec::new(), |_| Ok(()))
            .unwrap();
        let files = contents(root.path());
        assert_eq!(files.len(), 5, "{:?}", files.keys());
        assert_eq!(files[&Path::new("Lyrics").join("Song.lrc")], b"new lyrics");
    }

    /// 回归：另一首同名的歌只剩元数据和附属文件时，新下载会把它的歌词和封面当成自己的旧文件清掉
    #[test]
    fn leftovers_of_another_song_with_the_same_name_are_kept() {
        let root = tempfile::tempdir().unwrap();
        let mut other = Prepared::new(root.path(), "Song.mp3", "other", "jpg");
        other.metadata.stable_key = Some("7|album|".into());
        other.track.id = "netease:7".into();
        other.commit(&mut Vec::new(), |_| Ok(())).unwrap();
        std::fs::remove_file(root.path().join("Song.mp3")).unwrap();

        // 封面名带着身份摘要，这里按另一首歌的身份放
        let cover = root.path().join("Covers").join(cover_name("jpg"));
        let foreign_cover =
            cover.with_file_name(format!("Song-{}.jpg", metadata::cover_suffix("7|album|")));
        std::fs::rename(&cover, &foreign_cover).unwrap();
        let record = root.path().join("Song.mp3.npmeta.json");
        let mut left: metadata::DownloadMetadata =
            serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
        left.cover_path = Some(foreign_cover.to_string_lossy().into_owned());
        std::fs::write(&record, serde_json::to_vec(&left).unwrap()).unwrap();

        Prepared::new(root.path(), "Song.mp3", "new", "png")
            .commit(&mut Vec::new(), |_| Ok(()))
            .unwrap();
        let files = contents(root.path());
        assert_eq!(files[Path::new("Song.mp3")], b"new audio");
        assert_eq!(std::fs::read(foreign_cover).unwrap(), b"other cover");
        assert_eq!(
            files[&Path::new("Lyrics").join("Song.lrc")],
            b"other lyrics"
        );
        let metadata = metadata::read_metadata(&root.path().join("Song.mp3")).unwrap();
        assert_eq!(metadata.stable_key.as_deref(), Some(KEY));
        assert_eq!(metadata.lyric_path, None);
    }

    /// 放到一半进程就没了：清单还是旧的，下次校验时整份退回旧下载
    #[test]
    fn an_interrupted_redownload_is_undone_before_the_manifest_is_checked() {
        for name in ["Song.flac", "Song.mp3"] {
            let root = tempfile::tempdir().unwrap();
            let manifest = downloaded(root.path(), "Song.mp3");
            let before = contents(root.path());
            let interrupt = || {
                let mut prepared = Prepared::new(root.path(), name, "new", "png");
                prepared.track.downloaded_at = 2;
                let publication = publish(
                    &prepared.staging.path().join(name),
                    &prepared.track,
                    &mut prepared.metadata,
                    Some(&root.path().join("Song.mp3")),
                )
                .unwrap();
                let backup = publication.backup_dir().unwrap().to_path_buf();
                std::mem::forget(publication);
                backup
            };

            interrupt();
            assert_eq!(std::fs::read(root.path().join(name)).unwrap(), b"new audio");
            recover_interrupted(root.path(), &manifest);
            assert_eq!(contents(root.path()), before);

            // 不支持硬链接的盘上，旧文件移开了、新文件还没放上
            interrupt();
            std::fs::remove_file(root.path().join(name)).unwrap();
            recover_interrupted(root.path(), &manifest);
            assert_eq!(contents(root.path()), before);

            // 中断之后用户改了歌词：保留他的，旧歌词的备份也留着
            let backup = interrupt();
            let lyrics = root.path().join("Lyrics").join("Song.lrc");
            std::fs::write(&lyrics, b"edited after the crash").unwrap();
            recover_interrupted(root.path(), &manifest);
            assert_eq!(std::fs::read(&lyrics).unwrap(), b"edited after the crash");
            assert_eq!(std::fs::read(backup.join("0")).unwrap(), b"old lyrics");
            assert_eq!(
                std::fs::read(root.path().join("Song.mp3")).unwrap(),
                b"old audio"
            );
        }
    }

    /// 回归：不支持硬链接的盘上，刚占住名字就中断会留下空文件，之后的下载会被它挤成 "(2)"，
    /// 歌词则一直被当成用户的而写不进去
    #[test]
    fn names_claimed_right_before_an_interruption_are_released() {
        let root = tempfile::tempdir().unwrap();
        let mut prepared = Prepared::new(root.path(), "Song.mp3", "new", "jpg");
        let publication = publish(
            &prepared.staging.path().join("Song.mp3"),
            &prepared.track,
            &mut prepared.metadata,
            None,
        )
        .unwrap();
        std::mem::forget(publication);
        drop(prepared.staging);
        for name in [Path::new("Song.mp3"), &Path::new("Lyrics").join("Song.lrc")] {
            let claimed = root.path().join(name);
            std::fs::remove_file(&claimed).unwrap();
            std::fs::File::create_new(&claimed).unwrap();
        }

        recover_interrupted(root.path(), &[]);
        assert!(contents(root.path()).is_empty());
    }

    /// 回归：旧音频暂时放不回去时，它的记录被当成文件已删除清掉，之后放回来也不在列表里
    #[test]
    fn a_track_whose_audio_could_not_be_put_back_yet_is_reported() {
        let root = tempfile::tempdir().unwrap();
        let manifest = downloaded(root.path(), "Song.mp3");
        let before = contents(root.path());
        let mut prepared = Prepared::new(root.path(), "Song.mp3", "new", "png");
        prepared.track.downloaded_at = 2;
        let audio = root.path().join("Song.mp3");
        let publication = publish(
            &prepared.staging.path().join("Song.mp3"),
            &prepared.track,
            &mut prepared.metadata,
            Some(&audio),
        )
        .unwrap();
        let (_, _, backup) = publication.replaced.last().unwrap().clone();
        assert_eq!(std::fs::read(&backup).unwrap(), b"old audio");
        std::mem::forget(publication);
        drop(prepared);
        std::fs::remove_file(&audio).unwrap();

        let stuck = stick(&backup, root.path());
        let waiting = recover_interrupted(root.path(), &manifest);
        drop(stuck);
        assert_eq!(waiting, HashSet::from([manifest[0].id.clone()]));
        assert!(!audio.exists() && backup.exists());

        assert!(recover_interrupted(root.path(), &manifest).is_empty());
        assert_eq!(contents(root.path()), before);
    }

    /// 清单已经写好才中断：新下载是完整的，只清理备份
    #[test]
    fn an_interruption_after_the_manifest_was_saved_keeps_the_new_files() {
        let root = tempfile::tempdir().unwrap();
        downloaded(root.path(), "Song.mp3");
        let mut prepared = Prepared::new(root.path(), "Song.mp3", "new", "png");
        prepared.track.downloaded_at = 2;
        let publication = publish(
            &prepared.staging.path().join("Song.mp3"),
            &prepared.track,
            &mut prepared.metadata,
            Some(&root.path().join("Song.mp3")),
        )
        .unwrap();
        std::mem::forget(publication);
        drop(prepared.staging);

        recover_interrupted(root.path(), &[prepared.track]);
        assert_eq!(
            std::fs::read(root.path().join("Song.mp3")).unwrap(),
            b"new audio"
        );
        assert_eq!(
            std::fs::read_dir(root.path().join(".tmp")).unwrap().count(),
            0
        );
    }

    /// 记录放在下载目录里，别的程序也能写，不能让它指到目录外面去
    #[test]
    fn a_journal_cannot_reach_outside_the_download_folder() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("Music");
        let outside = outer.path().join("private.txt");
        std::fs::write(&outside, b"mine").unwrap();
        let backup = root.join(".tmp").join(format!("{BACKUP_PREFIX}forged"));
        std::fs::create_dir_all(&backup).unwrap();
        for name in ["../private.txt", outside.to_str().unwrap()] {
            let journal = Journal {
                id: "netease:42".into(),
                downloaded_at: 1,
                files: vec![(name.into(), Fingerprint::of(&outside).unwrap())],
            };
            std::fs::write(backup.join(JOURNAL), serde_json::to_vec(&journal).unwrap()).unwrap();
            recover_interrupted(&root, &[]);
            assert_eq!(std::fs::read(&outside).unwrap(), b"mine");
        }
    }

    /// 回归：共用下载目录的人能把 `Lyrics` 换成指向别处的链接，恢复时就会删改到目录外面
    #[cfg(unix)]
    #[test]
    fn a_journal_cannot_follow_links_out_of_the_download_folder() {
        let (root, private) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mine = private.path().join("mine.txt");
        std::fs::write(&mine, b"mine").unwrap();
        std::os::unix::fs::symlink(private.path(), root.path().join("Lyrics")).unwrap();
        let backup = root
            .path()
            .join(".tmp")
            .join(format!("{BACKUP_PREFIX}forged"));
        std::fs::create_dir_all(&backup).unwrap();
        std::fs::write(backup.join("1"), b"planted").unwrap();
        let placed = Fingerprint::of(&mine).unwrap();
        let journal = Journal {
            id: "netease:42".into(),
            downloaded_at: 1,
            files: vec![
                ("Lyrics/mine.txt".into(), placed),
                ("Lyrics/planted.txt".into(), placed),
            ],
        };
        std::fs::write(backup.join(JOURNAL), serde_json::to_vec(&journal).unwrap()).unwrap();
        recover_interrupted(root.path(), &[]);
        assert_eq!(
            contents(private.path()),
            BTreeMap::from([(PathBuf::from("mine.txt"), b"mine".to_vec())])
        );
    }

    /// 重新下载换了目录：旧目录里的文件在新文件写好后删掉，期间用户改过的留下
    #[test]
    fn a_redownload_into_another_folder_cleans_up_the_old_one() {
        let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut manifest = downloaded(old.path(), "Song.mp3");
        Prepared::new(new.path(), "Song.mp3", "new", "jpg")
            .commit(&mut manifest, |_| Ok(()))
            .unwrap();
        assert!(contents(old.path()).is_empty());
        assert_eq!(contents(new.path()).len(), 5);

        let lyrics = new.path().join("Lyrics").join("Song.lrc");
        Prepared::new(old.path(), "Song.mp3", "newer", "jpg")
            .commit(&mut manifest, |_| {
                std::fs::write(&lyrics, b"edited while saving").unwrap();
                Ok(())
            })
            .unwrap();
        assert_eq!(
            contents(new.path()).into_values().collect::<Vec<_>>(),
            [b"edited while saving"]
        );
    }

    /// 不支持硬链接的盘上也不能覆盖同名文件，包括检查之后才出现的
    #[test]
    fn a_disk_without_hard_links_never_overwrites_either() {
        let root = tempfile::tempdir().unwrap();
        let [from, to] = ["from", "to"].map(|name| root.path().join(name));
        std::fs::write(&from, b"new").unwrap();
        std::fs::write(&to, b"mine").unwrap();
        let error = claim_and_move(&from, &to).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&to).unwrap(), b"mine");

        std::fs::remove_file(&to).unwrap();
        claim_and_move(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        assert!(!from.exists());
        claim_and_move(&from, &root.path().join("other")).unwrap_err();
        assert_eq!(contents(root.path()).len(), 1);
    }

    /// 旧文件正被别的程序占用时换不掉：报错，但旧下载原样可用，放开后能换成
    #[cfg(windows)]
    #[test]
    fn a_file_held_by_another_program_is_kept_until_it_can_be_replaced() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("Song.mp3");
        let mut manifest = downloaded(root.path(), "Song.mp3");
        let before = contents(root.path());
        let hold = || {
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&old)
                .unwrap()
        };
        let held = hold();
        let error = Prepared::new(root.path(), "Song.mp3", "new", "png")
            .commit(&mut manifest, |_| panic!("the manifest must not change"))
            .unwrap_err();
        assert!(error.to_string().contains("已保留"), "{error}");
        assert_eq!(contents(root.path()), before);

        drop(held);
        Prepared::new(root.path(), "Song.mp3", "new", "png")
            .commit(&mut manifest, |_| Ok(()))
            .unwrap();
        assert_eq!(std::fs::read(&old).unwrap(), b"new audio");

        // 换了格式就不用覆盖旧文件：新下载照样完成，删不掉的旧音频多留一份
        let _held = hold();
        Prepared::new(root.path(), "Song.flac", "new", "png")
            .commit(&mut manifest, |_| Ok(()))
            .unwrap();
        assert!(root.path().join("Song.flac").is_file() && old.is_file());
    }

    /// `Lyrics/` 是指向别的盘的链接时改不了名，复制过去，失败时目标不变
    #[test]
    fn moving_to_another_disk_copies_and_never_leaves_a_partial_file() {
        let root = tempfile::tempdir().unwrap();
        let [from, to] = ["from", "to"].map(|name| root.path().join(name));
        std::fs::write(&from, b"new").unwrap();
        std::fs::write(&to, b"old").unwrap();
        copy_across(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        assert!(!from.exists());
        copy_across(&from, &to).unwrap_err();
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        assert_eq!(contents(root.path()).len(), 1);
    }
}
