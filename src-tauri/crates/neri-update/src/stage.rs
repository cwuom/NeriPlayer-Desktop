//! 暂存：把需要变化的文件下载、解码、校验后写进暂存目录。全部成功之前不动安装目录，
//! 中途失败或取消时已校验的暂存文件保留，下次继续时直接复用

use std::future::Future;
use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;

use crate::codec::{apply_patch, decompress_full, sha256_file, sha256_hex};
use crate::disk;
use crate::error::{IoContext, UpdateError, UpdateResult};
use crate::layout::InstallLayout;
use crate::manifest::{BlobRef, PlatformRelease};
use crate::plan::{staged_path, FileAction, Source, UpdatePlan};

/// 把下载到的字节解码并核对，返回文件内容
pub type Accept<'a> = dyn Fn(&[u8]) -> UpdateResult<Vec<u8>> + Sync + 'a;

/// 从 blob 里取一段字节，交给 `accept` 解码核对后返回文件内容；同一段可以从别处取时，
/// 没通过核对就换一处再取。`on_received` 回报这一段已收到多少字节，从头重取时会变小
pub trait RangeFetcher {
    fn fetch(
        &self,
        blob: &BlobRef,
        range: Range<u64>,
        on_received: &mut (dyn FnMut(u64) + Send),
        accept: &Accept<'_>,
    ) -> impl Future<Output = UpdateResult<Vec<u8>>> + Send;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub downloaded: u64,
    pub total: u64,
}

pub async fn stage<F: RangeFetcher + Sync>(
    layout: &InstallLayout,
    release: &PlatformRelease,
    plan: &UpdatePlan,
    staging: &Path,
    fetcher: &F,
    cancel: &AtomicBool,
    on_progress: &mut (dyn FnMut(Progress) + Send),
) -> UpdateResult<()> {
    let total = plan.summary().download_bytes;
    let mut downloaded = 0u64;
    std::fs::create_dir_all(staging).at(staging)?;

    for action in plan.changed() {
        if cancel.load(Ordering::Relaxed) {
            return Err(UpdateError::Cancelled);
        }
        let entry = &action.entry;
        let (blob, offset, length) = match action.source {
            Source::Unchanged | Source::Link => continue,
            Source::Full => (&release.blob, entry.offset, entry.length),
            Source::Patch {
                set,
                offset,
                length,
            } => (&release.patches[set].blob, offset, length),
        };
        let target = staged_path(staging, &entry.path);
        if staged_matches(&target, &entry.sha256) {
            downloaded += length;
            on_progress(Progress { downloaded, total });
            continue;
        }

        let mut report = |received: u64| {
            let downloaded = downloaded + received.min(length);
            on_progress(Progress { downloaded, total });
        };
        let accept = |encoded: &[u8]| {
            // 下载途中（包括最后一块的进度回调里）按了取消：这个文件不再解码写入
            if cancel.load(Ordering::Relaxed) {
                return Err(UpdateError::Cancelled);
            }
            decode(layout, action, encoded, length)
        };
        let range = offset..offset + length;
        let content = fetcher.fetch(blob, range, &mut report, &accept).await?;
        write_staged(&target, &content, entry.mode)?;
        downloaded += length;
        on_progress(Progress { downloaded, total });
    }
    // 已写好的暂存文件保留给下次复用，但取消了就不能报告暂存完成
    if cancel.load(Ordering::Relaxed) {
        return Err(UpdateError::Cancelled);
    }
    Ok(())
}

/// 解出文件内容并核对 SHA-256；取回来的字节可能经过第三方代理，核对通过之前都不可信
fn decode(
    layout: &InstallLayout,
    action: &FileAction,
    encoded: &[u8],
    length: u64,
) -> UpdateResult<Vec<u8>> {
    let entry = &action.entry;
    let corrupted = || UpdateError::Corrupted {
        path: entry.path.clone(),
    };
    if encoded.len() as u64 != length {
        return Err(corrupted());
    }
    let content = match action.source {
        Source::Patch { .. } => {
            let base_path = layout.local_path(&entry.path);
            let base = std::fs::read(&base_path).at(&base_path)?;
            apply_patch(&base, encoded, entry.size)
        }
        _ => decompress_full(encoded, entry.size),
    }
    .map_err(|error| {
        log::warn!(target: "update", "decode {}: {error}", entry.path);
        corrupted()
    })?;
    if sha256_hex(&content) != entry.sha256 {
        return Err(corrupted());
    }
    Ok(content)
}

fn staged_matches(path: &Path, sha256: &str) -> bool {
    path.is_file() && sha256_file(path).is_ok_and(|hash| hash == sha256)
}

fn write_staged(path: &Path, content: &[u8], mode: Option<u32>) -> UpdateResult<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).at(parent)?;
    }
    // 先写临时名再改名，断电或崩溃不会留下一个哈希对不上却叫正式名字的文件
    let mut partial = path.as_os_str().to_owned();
    partial.push(".neri-partial");
    let partial = std::path::PathBuf::from(partial);
    disk::write_synced(&partial, content).at(&partial)?;
    set_mode(&partial, mode)?;
    disk::rename(&partial, path).at(path)
}

#[cfg(unix)]
pub(crate) fn set_mode(path: &Path, mode: Option<u32>) -> UpdateResult<()> {
    use std::os::unix::fs::PermissionsExt;
    if let Some(mode) = mode {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o7777)).at(path)?;
    }
    Ok(())
}

#[cfg(not(unix))]
pub(crate) fn set_mode(_path: &Path, _mode: Option<u32>) -> UpdateResult<()> {
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
