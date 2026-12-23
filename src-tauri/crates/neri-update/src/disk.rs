//! 替换安装文件时用到的磁盘操作：被短暂占用时重试，改名之后确保落盘

use std::path::Path;
use std::time::Duration;

use crate::error::{UpdateError, UpdateResult};

/// 杀毒软件会打开刚写完的 exe 和 dll 扫描，几十 MB 的文件要扫一两秒，总共等到约 2.5 秒
const RETRY_DELAYS: [Duration; 6] = [
    Duration::from_millis(50),
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(400),
    Duration::from_millis(800),
    Duration::from_millis(1_000),
];

/// 拒绝访问、共享冲突、锁冲突：Windows 上文件被别的进程短暂打开时改名和删除会报这几个
fn briefly_held(error: &std::io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

fn retry_while<T, E>(
    transient: impl Fn(&E) -> bool,
    delays: &[Duration],
    mut operation: impl FnMut() -> Result<T, E>,
) -> Result<T, E> {
    for delay in delays {
        match operation() {
            Err(error) if transient(&error) => std::thread::sleep(*delay),
            result => return result,
        }
    }
    operation()
}

pub fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    retry_while(briefly_held, &RETRY_DELAYS, || std::fs::rename(from, to))
}

/// 几步要一起重来的操作：因为文件被短暂占用而失败时，整个再做一遍
pub fn retry_while_held(operation: impl FnMut() -> UpdateResult<()>) -> UpdateResult<()> {
    let held = |error: &UpdateError| matches!(error, UpdateError::Io { source, .. } if briefly_held(source));
    retry_while(held, &RETRY_DELAYS, operation)
}

/// 查不出来（拒绝访问、磁盘错误）时报错。当成不存在的话，旧文件会被记成新增的，回滚时就把它删了
pub fn exists(path: &Path) -> std::io::Result<bool> {
    retry_while(
        briefly_held,
        &RETRY_DELAYS,
        || match std::fs::symlink_metadata(path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        },
    )
}

/// 文件本来就不在也算删除成功
pub fn remove_file(path: &Path) -> std::io::Result<()> {
    retry_while(briefly_held, &RETRY_DELAYS, || {
        match std::fs::remove_file(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    })
}

/// 写完并刷到磁盘：后面的改名先于内容落盘时，断电会留下一个名字正确、内容为空的文件
pub fn write_synced(path: &Path, content: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = std::fs::File::create(path)?;
    file.write_all(content)?;
    file.sync_all()
}

/// 让目录里刚做的改名落盘；Windows 不支持也不需要对目录这样做，失败只影响断电时的耐久性
pub fn sync_directory(path: &Path) {
    #[cfg(unix)]
    if let Err(error) = std::fs::File::open(path).and_then(|directory| directory.sync_all()) {
        log::warn!(target: "update", "sync {}: {error}", path.display());
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// 清单校验通过的新应用包解除隔离标记（Sparkle 也这样做）。用户放行过的是旧包，旧包里没变的文件
/// 复制过来仍带着下载时的标记，与新的主程序放在一起时系统可能拒绝加载其中的动态库
#[cfg(target_os = "macos")]
pub fn release_from_quarantine(root: &Path) -> std::io::Result<()> {
    let metadata = std::fs::symlink_metadata(root)?;
    remove_quarantine_attribute(root)?;
    if metadata.is_dir() {
        for entry in std::fs::read_dir(root)? {
            release_from_quarantine(&entry?.path())?;
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn remove_quarantine_attribute(path: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;

    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: 路径和属性名都以 0 结尾，在调用期间有效
    let result =
        unsafe { libc::removexattr(path.as_ptr(), QUARANTINE.as_ptr(), libc::XATTR_NOFOLLOW) };
    let error = std::io::Error::last_os_error();
    if result == 0 || error.raw_os_error() == Some(libc::ENOATTR) {
        Ok(())
    } else {
        Err(error)
    }
}

#[cfg(target_os = "macos")]
const QUARANTINE: &std::ffi::CStr = c"com.apple.quarantine";

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn every_file_in_the_new_bundle_is_released_from_quarantine() {
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().unwrap();
        let frameworks = dir.path().join("Contents/Frameworks");
        std::fs::create_dir_all(&frameworks).unwrap();
        let library = frameworks.join("libavcodec.dylib");
        std::fs::write(&library, b"dylib").unwrap();
        std::os::unix::fs::symlink("libavcodec.dylib", frameworks.join("link.dylib")).unwrap();
        // 断开的链接也不该让更新失败
        std::os::unix::fs::symlink("missing", frameworks.join("broken")).unwrap();

        let raw = |path: &Path| std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        let quarantined = |path: &Path| {
            // SAFETY: 只问长度，不写缓冲区
            unsafe {
                libc::getxattr(
                    raw(path).as_ptr(),
                    QUARANTINE.as_ptr(),
                    std::ptr::null_mut(),
                    0,
                    0,
                    0,
                ) >= 0
            }
        };
        for path in [dir.path(), library.as_path()] {
            let value = b"0081;00000000;Test;";
            // SAFETY: 值与长度一致
            let set = unsafe {
                libc::setxattr(
                    raw(path).as_ptr(),
                    QUARANTINE.as_ptr(),
                    value.as_ptr().cast(),
                    value.len(),
                    0,
                    0,
                )
            };
            assert_eq!(set, 0);
            assert!(quarantined(path));
        }

        release_from_quarantine(dir.path()).unwrap();
        assert!(!quarantined(dir.path()));
        assert!(!quarantined(&library));
    }

    #[test]
    fn a_briefly_held_file_is_retried_and_other_errors_are_not() {
        let held = |error: &std::io::Error| error.raw_os_error() == Some(32);
        let delays = [Duration::ZERO; 3];

        let mut attempts = 0;
        let released = retry_while(held, &delays, || {
            attempts += 1;
            if attempts < 3 {
                Err(std::io::Error::from_raw_os_error(32))
            } else {
                Ok(())
            }
        });
        assert!(released.is_ok());
        assert_eq!(attempts, 3);

        let mut attempts = 0;
        let stuck: std::io::Result<()> = retry_while(held, &delays, || {
            attempts += 1;
            Err(std::io::Error::from_raw_os_error(32))
        });
        assert!(stuck.is_err());
        assert_eq!(attempts, 4, "one try per delay plus the last one");

        let mut attempts = 0;
        let denied: std::io::Result<()> = retry_while(held, &delays, || {
            attempts += 1;
            Err(std::io::ErrorKind::NotFound.into())
        });
        assert!(denied.is_err());
        assert_eq!(attempts, 1);
    }

    #[test]
    fn removing_a_missing_file_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        remove_file(&dir.path().join("missing")).unwrap();
    }
}
