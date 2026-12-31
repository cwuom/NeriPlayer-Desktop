use super::*;
use crate::codec::{compress_full, make_patch};
use crate::manifest::{FileEntry, PatchEntry, PatchSet};
use crate::plan::{build_plan, FsLocalState};
use std::collections::HashMap;

/// 内存里的 blob 表，按 URL 取数据
pub(crate) struct MemoryFetcher(pub HashMap<String, Vec<u8>>);

impl RangeFetcher for MemoryFetcher {
    async fn fetch(
        &self,
        blob: &BlobRef,
        range: Range<u64>,
        on_received: &mut (dyn FnMut(u64) + Send),
        accept: &Accept<'_>,
    ) -> UpdateResult<Vec<u8>> {
        let data = &self.0[&blob.url];
        on_received(range.end - range.start);
        accept(&data[range.start as usize..range.end as usize])
    }
}

pub(crate) fn block_on<T>(future: impl Future<Output = T>) -> T {
    // 测试里的 future 不会真正挂起，手动轮询一次即可，省得为单测引入运行时
    let waker = std::task::Waker::noop();
    let mut context = std::task::Context::from_waker(waker);
    let mut future = std::pin::pin!(future);
    match future.as_mut().poll(&mut context) {
        std::task::Poll::Ready(value) => value,
        std::task::Poll::Pending => panic!("test future unexpectedly pending"),
    }
}

fn entry(path: &str, content: &[u8], offset: u64, length: u64) -> FileEntry {
    FileEntry {
        path: path.into(),
        size: content.len() as u64,
        sha256: sha256_hex(content),
        mode: Some(0o755),
        link: None,
        offset,
        length,
    }
}

#[test]
fn stages_patched_and_full_files_and_resumes() {
    let install = tempfile::tempdir().unwrap();
    let old_exe = vec![7u8; 50_000];
    let mut new_exe = old_exe.clone();
    new_exe[100..110].copy_from_slice(b"new-binary");
    std::fs::write(install.path().join("app.exe"), &old_exe).unwrap();

    let new_dll = b"fresh dll".to_vec();
    let exe_full = compress_full(&new_exe).unwrap();
    let dll_full = compress_full(&new_dll).unwrap();
    let mut blob = exe_full.clone();
    blob.extend_from_slice(&dll_full);
    let patch = make_patch(&old_exe, &new_exe).unwrap();

    let release = PlatformRelease {
        blob: BlobRef {
            url: "full".into(),
            size: blob.len() as u64,
            sha256: sha256_hex(&blob),
        },
        files: vec![
            entry("app.exe", &new_exe, 0, exe_full.len() as u64),
            entry(
                "ffmpeg/new.dll",
                &new_dll,
                exe_full.len() as u64,
                dll_full.len() as u64,
            ),
        ],
        patches: vec![PatchSet {
            from_version: "1.0.0".into(),
            blob: BlobRef {
                url: "patch".into(),
                size: patch.len() as u64,
                sha256: sha256_hex(&patch),
            },
            entries: vec![PatchEntry {
                path: "app.exe".into(),
                base_sha256: sha256_hex(&old_exe),
                offset: 0,
                length: patch.len() as u64,
            }],
        }],
    };
    let layout = InstallLayout::Directory {
        root: install.path().to_path_buf(),
    };
    let plan = build_plan(&release, &FsLocalState { layout: &layout });
    let fetcher = MemoryFetcher(HashMap::from([
        ("full".into(), blob),
        ("patch".into(), patch),
    ]));
    let staging = layout.staging_dir();
    let cancel = AtomicBool::new(false);

    let mut seen = Vec::new();
    block_on(stage(
        &layout,
        &release,
        &plan,
        &staging,
        &fetcher,
        &cancel,
        &mut |p| seen.push(p),
    ))
    .unwrap();
    assert_eq!(std::fs::read(staging.join("app.exe")).unwrap(), new_exe);
    assert_eq!(
        std::fs::read(staging.join("ffmpeg").join("new.dll")).unwrap(),
        new_dll
    );
    let total = plan.summary().download_bytes;
    assert_eq!(
        seen.last(),
        Some(&Progress {
            downloaded: total,
            total
        })
    );

    // 再跑一次：暂存文件已校验通过，不再请求网络
    let empty = MemoryFetcher(HashMap::new());
    block_on(stage(
        &layout,
        &release,
        &plan,
        &staging,
        &empty,
        &cancel,
        &mut |_| {},
    ))
    .unwrap();

    cancel.store(true, Ordering::Relaxed);
    let result = block_on(stage(
        &layout,
        &release,
        &plan,
        &staging,
        &empty,
        &cancel,
        &mut |_| {},
    ));
    assert!(matches!(result, Err(UpdateError::Cancelled)));
}

#[test]
fn cancelling_during_the_last_download_is_not_reported_as_success() {
    let install = tempfile::tempdir().unwrap();
    let content = b"only file".to_vec();
    let frame = compress_full(&content).unwrap();
    let release = PlatformRelease {
        blob: BlobRef {
            url: "full".into(),
            size: frame.len() as u64,
            sha256: sha256_hex(&frame),
        },
        files: vec![entry("app.exe", &content, 0, frame.len() as u64)],
        patches: vec![],
    };
    let layout = InstallLayout::Directory {
        root: install.path().to_path_buf(),
    };
    let plan = build_plan(&release, &FsLocalState { layout: &layout });
    let fetcher = MemoryFetcher(HashMap::from([("full".into(), frame)]));
    let cancel = AtomicBool::new(false);
    // 用户在最后一块数据的进度回调期间按下取消
    let result = block_on(stage(
        &layout,
        &release,
        &plan,
        &layout.staging_dir(),
        &fetcher,
        &cancel,
        &mut |_| cancel.store(true, Ordering::Relaxed),
    ));
    assert!(matches!(result, Err(UpdateError::Cancelled)));
    assert!(!layout.staging_dir().join("app.exe").exists());
}

#[test]
fn rejects_content_that_does_not_match_the_manifest() {
    let install = tempfile::tempdir().unwrap();
    let frame = compress_full(b"tampered").unwrap();
    let mut file = entry("app.exe", b"expected", 0, frame.len() as u64);
    file.size = 8;
    let release = PlatformRelease {
        blob: BlobRef {
            url: "full".into(),
            size: frame.len() as u64,
            sha256: sha256_hex(&frame),
        },
        files: vec![file],
        patches: vec![],
    };
    let layout = InstallLayout::Directory {
        root: install.path().to_path_buf(),
    };
    let plan = build_plan(&release, &FsLocalState { layout: &layout });
    let fetcher = MemoryFetcher(HashMap::from([("full".into(), frame)]));
    let result = block_on(stage(
        &layout,
        &release,
        &plan,
        &layout.staging_dir(),
        &fetcher,
        &AtomicBool::new(false),
        &mut |_| {},
    ));
    assert!(matches!(result, Err(UpdateError::Corrupted { .. })));
    assert!(!layout.staging_dir().join("app.exe").exists());
}
