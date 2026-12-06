//! 主控中继的上游音频：边下载边写入会话私有的临时文件，成员读到尚未到达的位置时等待。
//! 没有强校验的上游只发起一次响应，避免拼接出不同版本的数据（对齐 Android LanRelaySpool）

use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::{watch, Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpoolState {
    Filling,
    Complete,
    Failed,
}

pub struct Spool {
    path: PathBuf,
    written: AtomicU64,
    total: Mutex<Option<u64>>,
    total_known: watch::Sender<bool>,
    state: watch::Sender<(u64, SpoolState)>,
    aborted: AtomicBool,
}

impl Spool {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            written: AtomicU64::new(0),
            total: Mutex::new(None),
            total_known: watch::channel(false).0,
            state: watch::channel((0, SpoolState::Filling)).0,
            aborted: AtomicBool::new(false),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub async fn set_total(&self, total: Option<u64>) {
        *self.total.lock().await = total;
        self.total_known.send_replace(true);
    }

    /// 写入方每追加一段就推进可读长度并唤醒等待的读者
    /// 结束后的状态不可回退：已取消的中继再推进也不会重新变成可读
    pub fn advance(&self, written: u64) {
        self.state.send_if_modified(|state| {
            if state.1 != SpoolState::Filling {
                return false;
            }
            self.written.store(written, Ordering::Release);
            *state = (written, SpoolState::Filling);
            true
        });
    }

    pub fn finish(&self, ok: bool) {
        let finished = self.state.send_if_modified(|state| {
            if state.1 != SpoolState::Filling {
                return false;
            }
            let written = self.written.load(Ordering::Acquire);
            *state = (
                written,
                if ok {
                    SpoolState::Complete
                } else {
                    SpoolState::Failed
                },
            );
            true
        });
        if finished {
            self.total_known.send_replace(true);
        }
    }

    pub fn abort(&self) {
        self.aborted.store(true, Ordering::Release);
        self.finish(false);
    }

    pub fn written(&self) -> u64 {
        self.written.load(Ordering::Acquire)
    }

    pub fn state(&self) -> SpoolState {
        self.state.borrow().1
    }

    /// 已知总长；上游没给长度时在下载结束后才确定
    pub async fn total_len(&self) -> Option<u64> {
        let mut known = self.total_known.subscribe();
        let _ = known.wait_for(|known| *known).await;
        if let Some(total) = *self.total.lock().await {
            return Some(total);
        }
        match self.state() {
            SpoolState::Complete => Some(self.written()),
            _ => None,
        }
    }

    /// 从 `offset` 读最多 `buffer.len()` 字节；数据未到时等待。正常结束返回 0，
    /// 上游失败或被取消返回错误，让响应异常中断而不是被读者当成完整文件
    pub async fn read_at(&self, offset: u64, buffer: &mut [u8]) -> std::io::Result<usize> {
        let interrupted =
            || std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "relay interrupted");
        let mut state = self.state.subscribe();
        loop {
            if self.aborted.load(Ordering::Acquire) {
                return Err(interrupted());
            }
            let (written, status) = *state.borrow_and_update();
            if offset < written {
                let mut file = tokio::fs::File::open(&self.path).await?;
                file.seek(SeekFrom::Start(offset)).await?;
                let want = buffer.len().min((written - offset) as usize);
                return file.read(&mut buffer[..want]).await;
            }
            match status {
                SpoolState::Complete => return Ok(0),
                SpoolState::Failed => return Err(interrupted()),
                SpoolState::Filling => {}
            }
            if state.changed().await.is_err() {
                return Err(interrupted());
            }
        }
    }
}

impl Drop for Spool {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::{Spool, SpoolState};

    fn spool(name: &str) -> Spool {
        Spool::new(
            std::env::temp_dir().join(format!("neri-spool-test-{name}-{}", std::process::id())),
        )
    }

    #[tokio::test]
    async fn cancelled_relay_cannot_become_readable_again() {
        let spool = spool("cancel");
        spool.abort();
        spool.advance(1024);
        assert_eq!(spool.state(), SpoolState::Failed);
        assert_eq!(spool.written(), 0);
    }

    #[tokio::test]
    async fn failed_relay_reads_as_error_not_end_of_file() {
        let spool = spool("fail");
        tokio::fs::write(spool.path(), b"abcd").await.unwrap();
        spool.advance(4);
        spool.finish(false);
        let mut buffer = [0u8; 8];
        assert_eq!(spool.read_at(0, &mut buffer).await.unwrap(), 4);
        assert!(spool.read_at(4, &mut buffer).await.is_err());
        assert_eq!(spool.total_len().await, None);
    }

    #[tokio::test]
    async fn completed_relay_ends_cleanly() {
        let spool = spool("done");
        tokio::fs::write(spool.path(), b"ab").await.unwrap();
        spool.advance(2);
        spool.finish(true);
        spool.finish(false);
        let mut buffer = [0u8; 4];
        assert_eq!(spool.read_at(2, &mut buffer).await.unwrap(), 0);
        assert_eq!(spool.total_len().await, Some(2));
    }
}
