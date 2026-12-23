//! 下载期间占住文件名的 `.reserve` 标记
//!
//! 标记一直开着并加锁，进程一结束锁就由系统放开。所以加得上锁的标记没有主人：
//! 是下载途中退出或崩溃留下的，不能再当成碰撞，否则续传的文件会被挤成 "(2)"

use std::fs::{File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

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
        let reservation = Self { path, marker };
        reservation.marker.sync_all()?;
        // 有的网络盘不支持加锁：标记照样有效，只是退出后要等定期清扫
        if let Err(error) = reservation.marker.try_lock() {
            log::debug!(target: "download", "reservation marker is not locked: {error}");
        }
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

/// 标记的主人已经不在时，把它和半截文件一起清掉。半截文件不清掉，新下载会因为它已存在而失败
pub(super) fn clear_abandoned(marker: &Path) -> bool {
    // 标记总是空的，别的程序恰好同名的文件不动
    let is_marker = std::fs::symlink_metadata(marker)
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() == 0);
    if !is_marker {
        return false;
    }
    let Ok(file) = OpenOptions::new().write(true).open(marker) else {
        return false;
    };
    // 锁拿到清完为止，不让别的进程同时来清
    if file.try_lock().is_err() {
        return false;
    }
    let part_cleared = part_path_of(marker).is_none_or(|part| removed(&part));
    part_cleared && removed(marker)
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

    #[test]
    fn a_marker_in_use_is_kept_and_released_with_its_owner() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("Song.flac.reserve");
        let reservation = Reservation::create(path.clone()).unwrap();
        assert!(!clear_abandoned(&path));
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
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join("Song.flac.reserve");
        let part = root.path().join(".tmp").join("Song.flac.part");
        let other = root.path().join(".tmp").join("Other.flac.part");
        std::fs::create_dir(part.parent().unwrap()).unwrap();
        for path in [&marker, &part, &other] {
            std::fs::write(path, b"").unwrap();
        }
        assert!(clear_abandoned(&marker));
        assert!(!marker.exists() && !part.exists() && other.exists());
    }

    #[test]
    fn a_file_that_is_not_a_marker_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let mine = root.path().join("Song.flac.reserve");
        std::fs::write(&mine, b"mine").unwrap();
        assert!(!clear_abandoned(&mine));
        assert_eq!(std::fs::read(&mine).unwrap(), b"mine");
    }
}
