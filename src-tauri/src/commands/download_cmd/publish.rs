//! 下载先在下载目录的 `.tmp` 里备齐音频、标签、歌词和封面，全部完成才一次放到用户看得到的位置
//!
//! 重新下载也走这里：旧文件留到新文件放好、下载清单写完才删。中途失败时已经放好的撤掉，
//! 被换下的旧文件回到原处。不是这首下载自己写的同名文件一律不覆盖

use std::io;
use std::path::{Path, PathBuf};

use neri_common::error::{AppError, AppResult};
use neri_common::fsutil::retry_while_held;
use neri_library::downloads::DownloadedTrack;
use tempfile::TempDir;

use super::sidecars::own_sidecars;
use super::{metadata, path_exists_including_broken_symlink};

/// 备料目录的名字前缀，崩溃后留下的按它清扫
pub(super) const STAGING_PREFIX: &str = "neri-download-";

/// 被换下的旧文件暂存在这里。放不回去时它是唯一一份，清扫时不能碰
const BACKUP_PREFIX: &str = "neri-replaced-";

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

/// 同一个目录下的同一个文件名；目录的写法可以不同
pub(super) fn is_same_entry(left: &Path, right: &Path) -> bool {
    let directory = |path: &Path| path.parent().and_then(|parent| parent.canonicalize().ok());
    left == right
        || (left.file_name() == right.file_name()
            && directory(left).is_some_and(|parent| Some(parent) == directory(right)))
}

/// 把备好的下载放进下载目录并写入清单，清单里的旧记录一起换掉；失败时文件和清单都和之前一样。
/// `staged` 是备好的音频，`track.file_path` 是它的最终位置，`metadata` 里的附属文件路径还指着备料目录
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
    let publication = publish(
        staged,
        Path::new(&track.file_path),
        metadata,
        previous.as_deref(),
    )?;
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
    target: &Path,
    metadata: &mut metadata::DownloadMetadata,
    previous: Option<&Path>,
) -> AppResult<Publication> {
    let invalid_name = || AppError::Metadata("下载文件名无效".into());
    let root = target.parent().ok_or_else(invalid_name)?;
    let target_metadata = metadata::metadata_path(target).ok_or_else(invalid_name)?;
    let staged_metadata = metadata::metadata_path(staged).ok_or_else(invalid_name)?;

    let mut own = Vec::new();
    if let Some(previous) = previous {
        own.push(previous.to_path_buf());
        own.extend(own_sidecars(previous));
    }
    // 音频已经不在、只剩元数据文件的旧下载，它写过的附属文件也可以换掉
    if is_file_or_link(&target_metadata) {
        own.extend(own_sidecars(target));
    }
    let mut publication = Publication::new(root, own);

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
        match publication.place(&sidecar, &destination) {
            Ok(()) => *reference = Some(destination.to_string_lossy().into_owned()),
            // 用户自己的同名文件留着，也不记到这首下载名下；下载到的歌词仍在元数据和标签里
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                log::info!(
                    target: "download",
                    "kept an existing file instead of the downloaded sidecar: {}",
                    destination.display()
                );
            }
            Err(error) => return Err(error.into()),
        }
    }
    metadata.write(staged)?;
    publication.place(&staged_metadata, &target_metadata)?;
    publication
        .place(staged, target)
        .map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => AppError::Other("下载文件名在传输期间发生冲突".into()),
            _ => AppError::Io(error),
        })?;
    Ok(publication)
}

/// 正在放置的一批文件。没走到 `finish` 就被丢弃时全部撤销
struct Publication {
    root: PathBuf,
    /// 旧下载自己的、还没被换掉的文件
    outdated: Vec<PathBuf>,
    placed: Vec<PathBuf>,
    /// （位置，旧文件的备份）
    replaced: Vec<(PathBuf, PathBuf)>,
    backup: Option<TempDir>,
}

impl Publication {
    fn new(root: &Path, previous: Vec<PathBuf>) -> Self {
        let mut outdated: Vec<PathBuf> = Vec::new();
        for path in previous {
            if is_file_or_link(&path) && !outdated.iter().any(|known| is_same_entry(known, &path)) {
                outdated.push(path);
            }
        }
        Self {
            root: root.to_path_buf(),
            outdated,
            placed: Vec::new(),
            replaced: Vec::new(),
            backup: None,
        }
    }

    /// 只有旧下载自己的文件会被换掉，其余已经存在的报 `AlreadyExists`
    fn place(&mut self, staged: &Path, target: &Path) -> io::Result<()> {
        let Some(index) = self
            .outdated
            .iter()
            .position(|path| is_same_entry(path, target))
        else {
            move_without_overwriting(staged, target)?;
            self.placed.push(target.to_path_buf());
            return Ok(());
        };
        let held = |error: io::Error| {
            io::Error::new(
                error.kind(),
                format!("旧文件暂时不能替换，已保留: {}: {error}", target.display()),
            )
        };
        let backup = self.back_up(target).map_err(held)?;
        self.outdated.swap_remove(index);
        let placed = relocate(staged, target);
        // 没换成而旧文件还在原处就不用还原，它被占用时也还原不了
        if placed.is_ok() || !path_exists_including_broken_symlink(target) {
            self.replaced.push((target.to_path_buf(), backup));
        }
        placed.map_err(held)
    }

    /// 先给旧文件留一份硬链接再原位替换，这样任何时刻断电，原来的位置上都有一份完整的文件；
    /// 不支持硬链接的盘（exFAT、部分网络盘）只能先把它移开
    fn back_up(&mut self, path: &Path) -> io::Result<PathBuf> {
        let directory = match &mut self.backup {
            Some(directory) => directory,
            empty => empty.insert(temporary_dir(&self.root, BACKUP_PREFIX)?),
        };
        let backup = directory.path().join(self.replaced.len().to_string());
        if std::fs::hard_link(path, &backup).is_err() {
            relocate(path, &backup)?;
        }
        Ok(backup)
    }

    /// 清单已经写好，删掉旧下载剩下的文件。这时失败只会多留下旧文件，新下载不受影响
    fn finish(mut self) {
        self.placed.clear();
        self.replaced.clear();
        for path in std::mem::take(&mut self.outdated) {
            if let Err(error) = retry_while_held(|| std::fs::remove_file(&path)) {
                log::warn!(target: "download", "could not remove the replaced download {}: {error}", path.display());
            }
        }
    }
}

impl Drop for Publication {
    fn drop(&mut self) {
        for path in self.placed.drain(..) {
            if let Err(error) = retry_while_held(|| std::fs::remove_file(&path)) {
                log::error!(target: "download", "could not withdraw {}: {error}", path.display());
            }
        }
        let mut stranded = false;
        for (target, backup) in self.replaced.drain(..) {
            if let Err(error) = relocate(&backup, &target) {
                stranded = true;
                log::error!(target: "download", "could not restore {}: {error}", target.display());
            }
        }
        if let Some(directory) = self.backup.take().filter(|_| stranded) {
            log::error!(target: "download", "replaced files retained at {}", directory.keep().display());
        }
    }
}

/// 硬链接遇到同名文件会直接失败，不会像改名那样覆盖它；不支持硬链接的盘退回先检查再改名。
/// 备料目录里剩下的那个名字随目录一起删
fn move_without_overwriting(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::hard_link(from, to) {
        Ok(()) => Ok(()),
        Err(_) if path_exists_including_broken_symlink(to) => {
            Err(io::ErrorKind::AlreadyExists.into())
        }
        Err(_) => relocate(from, to),
    }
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
    copied.persist(to)?;
    // 剩下的这份在临时目录里，随目录一起删；是旧文件的话马上会被换掉
    let _ = std::fs::remove_file(from);
    Ok(())
}

fn is_file_or_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.is_dir())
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
            let write = |path: PathBuf, text: String| {
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, text).unwrap();
                Some(path.to_string_lossy().into_owned())
            };
            write(staging.path().join(name), format!("{version} audio"));
            let lyrics = staging.path().join("Lyrics");
            let metadata = metadata::DownloadMetadata {
                stable_key: Some(KEY.into()),
                lyric_path: write(lyrics.join("Song.lrc"), format!("{version} lyrics")),
                original_lyric: Some(format!("{version} lyrics")),
                translated_lyric_path: write(
                    lyrics.join("Song_trans.lrc"),
                    format!("{version} translation"),
                ),
                original_translated_lyric: Some(format!("{version} translation")),
                cover_path: write(
                    staging.path().join("Covers").join(cover_name(cover)),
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

    /// 重新下载换了目录：旧目录里的文件在新文件写好后删掉
    #[test]
    fn a_redownload_into_another_folder_cleans_up_the_old_one() {
        let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut manifest = downloaded(old.path(), "Song.mp3");
        Prepared::new(new.path(), "Song.mp3", "new", "jpg")
            .commit(&mut manifest, |_| Ok(()))
            .unwrap();
        assert!(contents(old.path()).is_empty());
        assert_eq!(contents(new.path()).len(), 5);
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
