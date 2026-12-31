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
use crate::manifest::{BlobRef, FileEntry, PlatformRelease};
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
    std::fs::create_dir_all(staging).at(staging)?;
    let mut download = Download {
        layout,
        release,
        fetcher,
        cancel,
        on_progress,
        downloaded: 0,
        total: plan.summary().download_bytes,
        missing_patches: Vec::new(),
    };
    for action in plan.changed() {
        if cancel.load(Ordering::Relaxed) {
            return Err(UpdateError::Cancelled);
        }
        let entry = &action.entry;
        let planned = match action.source {
            Source::Unchanged | Source::Link => continue,
            Source::Full => entry.length,
            Source::Patch { length, .. } => length,
        };
        let target = staged_path(staging, &entry.path);
        if staged_matches(&target, &entry.sha256) {
            download.finish(planned);
            continue;
        }
        let (content, length) = download.fetch(action, planned).await?;
        write_staged(&target, &content, entry.mode)?;
        download.finish(length);
    }
    // 已写好的暂存文件保留给下次复用，但取消了就不能报告暂存完成
    if cancel.load(Ordering::Relaxed) {
        return Err(UpdateError::Cancelled);
    }
    Ok(())
}

struct Download<'a, F> {
    layout: &'a InstallLayout,
    release: &'a PlatformRelease,
    fetcher: &'a F,
    cancel: &'a AtomicBool,
    on_progress: &'a mut (dyn FnMut(Progress) + Send),
    downloaded: u64,
    total: u64,
    /// 取不到的补丁包（`PlatformRelease::patches` 的下标），里面别的补丁也不再去要
    missing_patches: Vec<usize>,
}

impl<F: RangeFetcher + Sync> Download<'_, F> {
    /// 取一个文件，返回内容和下载的字节数。补丁哪条线路都给不了时，改用同一份清单里的完整文件
    async fn fetch(&mut self, action: &FileAction, planned: u64) -> UpdateResult<(Vec<u8>, u64)> {
        let entry = &action.entry;
        if let Source::Patch { set, offset, .. } = action.source {
            if !self.missing_patches.contains(&set) {
                let blob = &self.release.patches[set].blob;
                let patched = self.fetch_part(action, blob, offset..offset + planned, true);
                match patched.await {
                    Err(error) if full_file_may_help(&error) => {
                        log::warn!(target: "update", "no patch for {}, using the full file: {error}", entry.path);
                        self.missing_patches.push(set);
                    }
                    patched => return Ok((patched?, planned)),
                }
            }
            self.total += entry.length - planned;
        }
        let range = entry.offset..entry.offset + entry.length;
        let blob = &self.release.blob;
        let content = self.fetch_part(action, blob, range, false).await?;
        Ok((content, entry.length))
    }

    async fn fetch_part(
        &mut self,
        action: &FileAction,
        blob: &BlobRef,
        range: Range<u64>,
        patch: bool,
    ) -> UpdateResult<Vec<u8>> {
        let length = range.end - range.start;
        let (before, total) = (self.downloaded, self.total);
        let mut report = |received: u64| {
            let downloaded = before + received.min(length);
            (self.on_progress)(Progress { downloaded, total });
        };
        let (layout, cancel) = (self.layout, self.cancel);
        let accept = |encoded: &[u8]| {
            // 下载途中（包括最后一块的进度回调里）按了取消：这个文件不再解码写入
            if cancel.load(Ordering::Relaxed) {
                return Err(UpdateError::Cancelled);
            }
            decode(layout, &action.entry, encoded, length, patch)
        };
        (self.fetcher)
            .fetch(blob, range, &mut report, &accept)
            .await
    }

    fn finish(&mut self, length: u64) {
        self.downloaded += length;
        let (downloaded, total) = (self.downloaded, self.total);
        (self.on_progress)(Progress { downloaded, total });
    }
}

/// 换成完整文件有没有用：没联网、时钟不对、被取消、磁盘写不了时没用；
/// 只有直连又断了线，说明不是补丁的问题
fn full_file_may_help(error: &UpdateError) -> bool {
    matches!(
        error,
        UpdateError::Unavailable(_)
            | UpdateError::RateLimited(_)
            | UpdateError::ProxyUnreachable(_)
            | UpdateError::Corrupted { .. }
    )
}

/// 解出文件内容并核对 SHA-256；取回来的字节可能经过第三方代理，核对通过之前都不可信
fn decode(
    layout: &InstallLayout,
    entry: &FileEntry,
    encoded: &[u8],
    length: u64,
    patch: bool,
) -> UpdateResult<Vec<u8>> {
    let corrupted = || UpdateError::Corrupted {
        path: entry.path.clone(),
    };
    if encoded.len() as u64 != length {
        return Err(corrupted());
    }
    let content = if patch {
        let base_path = layout.local_path(&entry.path);
        let base = std::fs::read(&base_path).at(&base_path)?;
        apply_patch(&base, encoded, entry.size)
    } else {
        decompress_full(encoded, entry.size)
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
