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

/// 取不到补丁包，只取得到完整文件；记下依次要了哪个包
struct NoPatches {
    full: MemoryFetcher,
    failure: fn() -> UpdateError,
    asked: std::sync::Mutex<Vec<String>>,
}

impl RangeFetcher for NoPatches {
    async fn fetch(
        &self,
        blob: &BlobRef,
        range: Range<u64>,
        on_received: &mut (dyn FnMut(u64) + Send),
        accept: &Accept<'_>,
    ) -> UpdateResult<Vec<u8>> {
        self.asked.lock().unwrap().push(blob.url.clone());
        if blob.url == "patch" {
            on_received(1);
            return Err((self.failure)());
        }
        self.full.fetch(blob, range, on_received, accept).await
    }
}

/// 两个文件都有补丁可用，补丁却因为 `failure` 取不到；返回暂存结果、依次要了哪个包、各次进度
fn stage_without_patches(
    failure: fn() -> UpdateError,
) -> (UpdateResult<()>, Vec<String>, Vec<Progress>) {
    let install = tempfile::tempdir().unwrap();
    let (mut blob, mut patch) = (Vec::new(), Vec::new());
    let (mut files, mut entries, mut contents) = (Vec::new(), Vec::new(), Vec::new());
    for (path, seed) in [("app.exe", 7_usize), ("core.dll", 11)] {
        let old: Vec<u8> = (0..20_000).map(|i| (i * i / seed) as u8).collect();
        let mut new = old.clone();
        new[100..110].copy_from_slice(b"new-binary");
        std::fs::write(install.path().join(path), &old).unwrap();
        let full = compress_full(&new).unwrap();
        let delta = make_patch(&old, &new).unwrap();
        assert!(delta.len() < full.len());
        files.push(entry(path, &new, blob.len() as u64, full.len() as u64));
        entries.push(PatchEntry {
            path: path.into(),
            base_sha256: sha256_hex(&old),
            offset: patch.len() as u64,
            length: delta.len() as u64,
        });
        blob.extend(full);
        patch.extend(delta);
        contents.push((path, new));
    }
    let blob_ref = |url: &str, data: &[u8]| BlobRef {
        url: url.into(),
        size: data.len() as u64,
        sha256: sha256_hex(data),
    };
    let release = PlatformRelease {
        blob: blob_ref("full", &blob),
        files,
        patches: vec![PatchSet {
            from_version: "1.0.0".into(),
            blob: blob_ref("patch", &patch),
            entries,
        }],
    };
    let layout = InstallLayout::Directory {
        root: install.path().to_path_buf(),
    };
    let plan = build_plan(&release, &FsLocalState { layout: &layout });
    let fetcher = NoPatches {
        full: MemoryFetcher(HashMap::from([("full".into(), blob)])),
        failure,
        asked: std::sync::Mutex::default(),
    };
    let staging = layout.staging_dir();
    let mut seen = Vec::new();
    let result = block_on(stage(
        &layout,
        &release,
        &plan,
        &staging,
        &fetcher,
        &AtomicBool::new(false),
        &mut |progress| seen.push(progress),
    ));
    if result.is_ok() {
        for (path, content) in contents {
            assert_eq!(std::fs::read(staging.join(path)).unwrap(), content);
        }
    }
    (result, fetcher.asked.into_inner().unwrap(), seen)
}

#[test]
fn a_patch_that_cannot_be_had_is_replaced_by_the_full_file() {
    let failures: [fn() -> UpdateError; 4] = [
        || UpdateError::Unavailable("404".into()),
        || UpdateError::ProxyUnreachable("404".into()),
        || UpdateError::RateLimited("429".into()),
        || UpdateError::Corrupted { path: "x".into() },
    ];
    for failure in failures {
        let (result, asked, seen) = stage_without_patches(failure);
        assert!(result.is_ok(), "{:?}: {result:?}", failure());
        // 同一个补丁包里的下一个文件不再白等一遍
        assert_eq!(asked, ["patch", "full", "full"]);
        let last = seen.last().unwrap();
        assert_eq!(last.downloaded, last.total);
        assert!(seen.iter().all(|p| p.downloaded <= p.total), "{seen:?}");
    }
}

#[test]
fn the_full_file_is_not_tried_when_it_would_not_help() {
    let failures: [fn() -> UpdateError; 5] = [
        || UpdateError::Cancelled,
        || UpdateError::Offline,
        || UpdateError::Network("reset".into()),
        || UpdateError::Clock("expired".into()),
        || UpdateError::io("x", std::io::ErrorKind::StorageFull.into()),
    ];
    for failure in failures {
        let (result, asked, _) = stage_without_patches(failure);
        assert_eq!(result.unwrap_err().code(), failure().code());
        assert_eq!(asked, ["patch"]);
    }
}
