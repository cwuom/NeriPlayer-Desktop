//! 下载期间占住文件名的 `.reserve` 标记
//!
//! 标记一直开着并加锁，进程一结束锁就由系统放开。所以加得上锁的标记没有主人：
//! 是下载途中退出或崩溃留下的，不能再当成碰撞，否则续传的文件会被挤成 "(2)"。
//! 下载目录可能由几台电脑共用，所以占名字和清理都要先拿到整个目录的锁（`NameLock`）

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// 标记的内容，用来认出它是本应用写的
pub(super) const MARKER: &[u8] = b"NeriPlayer download\n";

/// 别的进程占名字只要几毫秒；等过这么久就不再清理，照旧避开已有的标记
const NAME_LOCK_TIMEOUT: Duration = Duration::from_secs(1);

/// 分配文件名期间占住整个下载目录，丢弃时放开。
/// 没有它，两个进程同时清理时，一方会把另一方刚占住的同名标记删掉
pub(super) struct NameLock(Option<File>);

impl NameLock {
    pub fn acquire(dir: &Path) -> Self {
        Self::acquire_within(dir, NAME_LOCK_TIMEOUT)
    }

    fn acquire_within(dir: &Path, timeout: Duration) -> Self {
        // 锁文件一直留着：删掉它，别的进程就可能锁着已经不在的那一份
        let opened = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(".tmp").join("names.lock"));
        let Ok(file) = opened else { return Self(None) };
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Self(Some(file)),
                Err(TryLockError::WouldBlock) if started.elapsed() < timeout => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                // 等不到，或者这个盘不支持加锁
                Err(_) => return Self(None),
            }
        }
    }

    /// 标记的主人已经不在时，把它和半截文件一起清掉。半截文件不清掉，新下载会因为它已存在而失败
    pub fn clear_abandoned(&self, marker: &Path) -> bool {
        if self.0.is_none() || !std::fs::symlink_metadata(marker).is_ok_and(|kind| kind.is_file()) {
            return false;
        }
        let Ok(mut file) = OpenOptions::new().read(true).write(true).open(marker) else {
            return false;
        };
        if file.try_lock().is_err() {
            return false;
        }
        // 恰好同名、不是本应用写的文件不动
        let mut content = Vec::new();
        let read = (&mut file)
            .take(MARKER.len() as u64 + 1)
            .read_to_end(&mut content);
        if read.is_err() || content != MARKER {
            return false;
        }
        part_path_of(marker).is_none_or(|part| removed(&part)) && removed(marker)
    }
}

/// 占住的文件名，丢弃时放开
#[derive(Debug)]
pub(super) struct Reservation {
    path: PathBuf,
    /// 关闭时放锁
    marker: File,
}

impl Reservation {
    /// 标记已经存在时报 `AlreadyExists`
    pub fn create(path: PathBuf) -> io::Result<Self> {
        let marker = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        // 从这里起出错也会随丢弃删掉标记
        let mut reservation = Self { path, marker };
        // 加锁之后才写内容：别的进程只清理有内容、又加得上锁的标记
        match reservation.marker.try_lock() {
            Ok(()) => {}
            // 别的进程正在看它，没有锁就守不住这个名字，让给它
            Err(TryLockError::WouldBlock) => return Err(io::ErrorKind::AlreadyExists.into()),
            // 有的网络盘不支持加锁：标记照样有效，只是退出后要等定期清扫
            Err(TryLockError::Error(error)) => {
                log::debug!(target: "download", "reservation marker is not locked: {error}");
            }
        }
        reservation.marker.write_all(MARKER)?;
        reservation.marker.sync_all()?;
        Ok(reservation)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        // 删掉之后 `marker` 才关闭。先放锁的话，别的下载会当它没有主人，占住同一个名字，
        // 新标记又在这里被删掉
        let _ = std::fs::remove_file(&self.path);
    }
}

/// `Song.flac.reserve` 对应的半截文件 `.tmp/Song.flac.part`
pub(super) fn part_path_of(marker: &Path) -> Option<PathBuf> {
    let audio_name = marker.file_name()?.to_str()?.strip_suffix(".reserve")?;
    let folder = marker.parent().unwrap_or_else(|| Path::new("."));
    Some(folder.join(".tmp").join(format!("{audio_name}.part")))
}

fn removed(path: &Path) -> bool {
    match std::fs::remove_file(path) {
        Ok(()) => true,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn download_folder() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".tmp")).unwrap();
        root
    }

    #[test]
    fn a_marker_in_use_is_kept_and_released_with_its_owner() {
        let root = download_folder();
        let path = root.path().join("Song.flac.reserve");
        let reservation = Reservation::create(path.clone()).unwrap();
        assert!(!NameLock::acquire(root.path()).clear_abandoned(&path));
        assert!(path.exists());
        assert_eq!(
            Reservation::create(path.clone()).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(path.exists(), "没占到的一方不能删掉别人的标记");
        drop(reservation);
        assert!(!path.exists());
    }

    /// 回归：先放锁再删的话，中间别的下载会把标记当成没人要的，占住同一个名字后又被这里删掉
    #[test]
    fn a_marker_is_never_left_unlocked_while_it_is_released() {
        let root = tempfile::tempdir().unwrap();
        for index in 0..100 {
            let path = root.path().join(format!("{index}.flac.reserve"));
            let reservation = Reservation::create(path.clone()).unwrap();
            std::thread::scope(|scope| {
                let watcher = scope.spawn(|| {
                    while let Ok(file) = OpenOptions::new().write(true).open(&path) {
                        if file.try_lock().is_ok() {
                            return std::fs::symlink_metadata(&path).is_ok();
                        }
                    }
                    false
                });
                std::thread::sleep(std::time::Duration::from_micros(200));
                drop(reservation);
                assert!(!watcher.join().unwrap(), "unlocked but still there");
            });
        }
    }

    #[test]
    fn an_abandoned_marker_goes_together_with_its_part_file() {
        let root = download_folder();
        let marker = root.path().join("Song.flac.reserve");
        let part = root.path().join(".tmp").join("Song.flac.part");
        let other = root.path().join(".tmp").join("Other.flac.part");
        std::fs::write(&marker, MARKER).unwrap();
        std::fs::write(&part, b"half").unwrap();
        std::fs::write(&other, b"half").unwrap();
        assert!(NameLock::acquire(root.path()).clear_abandoned(&marker));
        assert!(!marker.exists() && !part.exists() && other.exists());
    }

    #[test]
    fn a_file_this_app_did_not_write_is_left_alone() {
        let root = download_folder();
        let mine = root.path().join("Song.flac.reserve");
        let part = root.path().join(".tmp").join("Song.flac.part");
        std::fs::write(&part, b"mine").unwrap();
        for content in [&b""[..], b"mine", b"NeriPlayer download\nand more"] {
            std::fs::write(&mine, content).unwrap();
            assert!(!NameLock::acquire(root.path()).clear_abandoned(&mine));
            assert_eq!(std::fs::read(&mine).unwrap(), content);
            assert!(part.exists());
        }
    }

    /// 回归：没锁上也照样占用的话，别的进程随后会把它当成没人要的清掉
    #[test]
    fn a_name_is_given_up_when_its_marker_cannot_be_locked() {
        let root = download_folder();
        for index in 0..100 {
            let path = root.path().join(format!("{index}.flac.reserve"));
            std::thread::scope(|scope| {
                // 标记一出现就锁住它
                let other = scope.spawn(|| loop {
                    if let Ok(file) = OpenOptions::new().write(true).open(&path) {
                        return file.try_lock().is_ok().then_some(file);
                    }
                });
                let reservation = Reservation::create(path.clone());
                let taken_by_other = other.join().unwrap().is_some();
                assert_ne!(reservation.is_ok(), taken_by_other, "both hold the name");
            });
        }
    }

    #[test]
    fn nothing_is_cleared_while_another_process_is_allocating_names() {
        let root = download_folder();
        let marker = root.path().join("Song.flac.reserve");
        std::fs::write(&marker, MARKER).unwrap();
        let other = NameLock::acquire(root.path());
        assert!(!NameLock::acquire_within(root.path(), Duration::ZERO).clear_abandoned(&marker));
        assert!(marker.exists());
        drop(other);
        assert!(NameLock::acquire(root.path()).clear_abandoned(&marker));
    }
}
