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
    marker: Option<File>,
}

impl Reservation {
    /// 标记已经存在时报 `AlreadyExists`
    pub fn create(path: PathBuf) -> io::Result<Self> {
        let marker = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        // 从这里起出错也会随丢弃删掉标记
        let reservation = Self {
            path,
            marker: Some(marker),
        };
        if let Some(marker) = &reservation.marker {
            marker.sync_all()?;
            // 有的网络盘不支持加锁：标记照样有效，只是退出后要等定期清扫
            if let Err(error) = marker.try_lock() {
                log::debug!(target: "download", "reservation marker is not locked: {error}");
            }
        }
        Ok(reservation)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        // Windows 上文件还开着时，删掉后名字仍会占用到关闭为止
        self.marker = None;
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
    let unowned = OpenOptions::new()
        .write(true)
        .open(marker)
        .is_ok_and(|file| file.try_lock().is_ok());
    if !unowned {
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
