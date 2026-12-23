//! 模型文件：清单写死在程序里，下载或导入后逐个核对 SHA-256
//!
//! 文件与移动端共用同一批 GitHub Release。更新模型要跟着应用一起发布，
//! 所以不另外下载清单，也就不会装上没有验证过的模型。

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const RELEASES: &str = "https://github.com/cwuom/NeriPlayer/releases/download";
const PARTIAL_EXTENSION: &str = "part";
/// 这么久没有收到数据就算断线
const STALL_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelFile {
    pub name: &'static str,
    release: &'static str,
    pub size: u64,
    sha256: &'static str,
}

impl ModelFile {
    pub fn url(&self) -> String {
        format!("{RELEASES}/{}/{}", self.release, self.name)
    }

    pub fn path_in(&self, directory: &Path) -> PathBuf {
        directory.join(self.name)
    }

    /// 只看大小：写进正式文件名之前已经核对过内容
    pub fn is_installed(&self, directory: &Path) -> bool {
        std::fs::metadata(self.path_in(directory))
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() == self.size)
    }

    /// 连内容一起核对：文件后来损坏时，重新安装要能换掉它
    fn is_intact(&self, directory: &Path) -> bool {
        self.is_installed(directory)
            && hash_file(&self.path_in(directory)).is_ok_and(|digest| digest == self.sha256)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VocalTier {
    Standard,
    /// 电脑的性能一般够用，默认用分离得最干净的
    #[default]
    Ultra,
}

/// 人声分离模型和它约定的频谱布局
#[derive(Debug)]
pub struct VocalModel {
    pub id: &'static str,
    pub tier: VocalTier,
    pub file: ModelFile,
    pub memory_mb: u32,
    pub(crate) fft: u32,
    pub(crate) hop: u32,
    pub(crate) bins: u32,
    pub(crate) frames: u32,
}

pub static VOCAL_MODELS: [VocalModel; 2] = [
    VocalModel {
        id: "nvs-m-v1",
        tier: VocalTier::Standard,
        file: ModelFile {
            name: "nvs-m-v1.pte",
            release: "vocal-separation-v4",
            size: 26_636_672,
            sha256: "ec4d847ff9dd4ec3f5d56d9dcb8f80bfca0de9ff04e52a5d8a39749a9a28e756",
        },
        memory_mb: 115,
        fft: 4_096,
        hop: 1_024,
        bins: 2_048,
        frames: 256,
    },
    VocalModel {
        id: "nvs-p-v5",
        tier: VocalTier::Ultra,
        file: ModelFile {
            name: "nvs-p-v5.pte",
            release: "vocal-separation-v4",
            size: 109_215_552,
            sha256: "a2237ef7d292945c6da89a76433feba6029e7d1e0f925a2eeb1472e68ae4dfa2",
        },
        memory_mb: 315,
        fft: 2_048,
        hop: 441,
        bins: 1_024,
        frames: 768,
    },
];

pub fn vocal_model(tier: VocalTier) -> &'static VocalModel {
    match tier {
        VocalTier::Standard => &VOCAL_MODELS[0],
        VocalTier::Ultra => &VOCAL_MODELS[1],
    }
}

const ALIGN_RELEASE: &str = "lyric-alignment-v3";

/// 歌词对齐的三个文件编号互相对应，总是一起安装。两个模型分开训练，各听一遍互相核对
pub static ALIGN_FILES: [ModelFile; 3] = [
    ModelFile {
        name: "nla-t-v3.pte",
        release: ALIGN_RELEASE,
        size: 2_335_712,
        sha256: "ff71e346ac6749751fc7dc18c086ee539607a072d0087f95481d139e54ee41b8",
    },
    ModelFile {
        name: "nla-c-v3.pte",
        release: ALIGN_RELEASE,
        size: 2_335_712,
        sha256: "e34ac3dc9b0362e92a8a64abd0c0177ca9998f1fc8bd5643eb527520b655029d",
    },
    ModelFile {
        name: "nla-pron-v3.bin",
        release: ALIGN_RELEASE,
        size: 3_989_904,
        sha256: "4dc5fb94d7d2d56cf6fe17abac1a05d048e936a04ee8e3ca57706a7baae10c56",
    },
];

/// 界面据此给出不同的说明
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum InstallFailure {
    Cancelled,
    Network,
    /// 发布页上没有这个文件
    NotPublished,
    Corrupted,
    Storage,
    /// 选中的文件不是需要的模型
    Unrecognized,
}

impl std::fmt::Display for InstallFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl From<io::Error> for InstallFailure {
    fn from(error: io::Error) -> Self {
        log::warn!(target: "neural", "model file could not be written: {error}");
        Self::Storage
    }
}

/// 下载缺的文件，`progress` 收到（已完成，总共）的字节数。中断后留下的部分下次接着下
pub async fn download(
    client: &reqwest::Client,
    files: &[ModelFile],
    directory: &Path,
    cancelled: &AtomicBool,
    progress: impl Fn(u64, u64),
) -> Result<(), InstallFailure> {
    std::fs::create_dir_all(directory)?;
    let missing: Vec<_> = files
        .iter()
        .filter(|file| !file.is_intact(directory))
        .collect();
    let total = missing.iter().map(|file| file.size).sum();
    let mut done = 0;
    progress(done, total);
    for file in missing {
        download_one(client, file, directory, cancelled, |bytes| {
            progress(done + bytes, total);
        })
        .await?;
        done += file.size;
    }
    Ok(())
}

async fn download_one(
    client: &reqwest::Client,
    file: &ModelFile,
    directory: &Path,
    cancelled: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<(), InstallFailure> {
    let partial = partial_path(file, directory);
    let mut written = Partial::resume(&partial, file.size)?;
    if written.len < file.size {
        let mut request = client.get(file.url());
        if written.len > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={}-", written.len));
        }
        let mut response = until_cancelled(cancelled, request.send()).await?;
        match response.status() {
            reqwest::StatusCode::PARTIAL_CONTENT => {}
            // 服务器不支持续传，从头来
            status if status.is_success() => written = Partial::create(&partial)?,
            reqwest::StatusCode::NOT_FOUND => return Err(InstallFailure::NotPublished),
            status => {
                log::warn!(target: "neural", "{} answered {status}", file.name);
                return Err(InstallFailure::Network);
            }
        }
        progress(written.len);
        while let Some(chunk) = until_cancelled(cancelled, response.chunk()).await? {
            if written.len + chunk.len() as u64 > file.size {
                break;
            }
            written.append(&chunk)?;
            progress(written.len);
        }
        if written.len < file.size {
            return Err(InstallFailure::Network);
        }
    }
    written.commit(file, &partial, directory)
}

/// 等网络的同时留意取消；太久没有动静算断线
async fn until_cancelled<T>(
    cancelled: &AtomicBool,
    work: impl std::future::Future<Output = reqwest::Result<T>>,
) -> Result<T, InstallFailure> {
    const POLL: Duration = Duration::from_millis(100);
    let mut work = std::pin::pin!(work);
    let started = std::time::Instant::now();
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Err(InstallFailure::Cancelled);
        }
        match tokio::time::timeout(POLL, &mut work).await {
            Ok(result) => {
                return result.map_err(|error| {
                    log::warn!(target: "neural", "model download failed: {}", error.without_url());
                    InstallFailure::Network
                })
            }
            Err(_) if started.elapsed() > STALL_TIMEOUT => return Err(InstallFailure::Network),
            Err(_) => {}
        }
    }
}

fn partial_path(file: &ModelFile, directory: &Path) -> PathBuf {
    directory.join(format!("{}.{PARTIAL_EXTENSION}", file.name))
}

/// 写了一半的文件，边写边算哈希
struct Partial {
    output: File,
    digest: Sha256,
    len: u64,
}

impl Partial {
    fn create(path: &Path) -> io::Result<Self> {
        Ok(Self {
            output: File::create(path)?,
            digest: Sha256::new(),
            len: 0,
        })
    }

    /// 接着上次的写；比完整文件还大的不可能对，重新开始
    fn resume(path: &Path, limit: u64) -> io::Result<Self> {
        let mut digest = Sha256::new();
        let len = match File::open(path) {
            Ok(mut existing) => io::copy(&mut existing, &mut digest)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error),
        };
        if len == 0 || len > limit {
            return Self::create(path);
        }
        Ok(Self {
            output: OpenOptions::new().append(true).open(path)?,
            digest,
            len,
        })
    }

    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.output.write_all(bytes)?;
        self.digest.update(bytes);
        self.len += bytes.len() as u64;
        Ok(())
    }

    fn commit(
        self,
        file: &ModelFile,
        partial: &Path,
        directory: &Path,
    ) -> Result<(), InstallFailure> {
        let matches = self.len == file.size && hex::encode(self.digest.finalize()) == file.sha256;
        if !matches {
            drop(self.output);
            let _ = std::fs::remove_file(partial);
            return Err(InstallFailure::Corrupted);
        }
        self.output.sync_all()?;
        drop(self.output);
        std::fs::rename(partial, file.path_in(directory))?;
        Ok(())
    }
}

/// 从用户选的文件安装，用在连不上 GitHub 的时候。按内容认，文件名改过也没关系；
/// 返回认出了几个
pub fn import(
    sources: &[PathBuf],
    files: &[ModelFile],
    directory: &Path,
) -> Result<usize, InstallFailure> {
    std::fs::create_dir_all(directory)?;
    let mut imported = 0;
    for source in sources {
        let size = std::fs::metadata(source)?.len();
        let candidates: Vec<_> = files.iter().filter(|file| file.size == size).collect();
        if candidates.is_empty() {
            continue;
        }
        let digest = hash_file(source)?;
        let Some(file) = candidates.into_iter().find(|file| file.sha256 == digest) else {
            continue;
        };
        if !file.is_intact(directory) {
            let partial = partial_path(file, directory);
            let mut copy = Partial::create(&partial)?;
            let mut input = File::open(source)?;
            let mut buffer = vec![0u8; 256 * 1024];
            loop {
                let count = input.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                copy.append(&buffer[..count])?;
            }
            // 复制途中源文件被改过也能发现
            copy.commit(file, &partial, directory)?;
        }
        imported += 1;
    }
    if imported == 0 {
        return Err(InstallFailure::Unrecognized);
    }
    Ok(imported)
}

fn hash_file(path: &Path) -> io::Result<String> {
    let mut digest = Sha256::new();
    io::copy(&mut File::open(path)?, &mut digest)?;
    Ok(hex::encode(digest.finalize()))
}

/// 这些文件现在占多少空间，没下完的部分也算
pub fn stored_bytes(files: &[ModelFile], directory: &Path) -> u64 {
    files
        .iter()
        .flat_map(|file| [file.path_in(directory), partial_path(file, directory)])
        .filter_map(|path| std::fs::metadata(path).ok())
        .map(|metadata| metadata.len())
        .sum()
}

/// 连同没下完的部分一起删掉
pub fn remove(files: &[ModelFile], directory: &Path) -> io::Result<()> {
    for file in files {
        for path in [file.path_in(directory), partial_path(file, directory)] {
            match std::fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELLO: ModelFile = ModelFile {
        name: "hello.bin",
        release: "test",
        size: 5,
        sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
    };

    #[test]
    fn the_catalog_is_well_formed() {
        let files = VOCAL_MODELS
            .iter()
            .map(|model| &model.file)
            .chain(ALIGN_FILES.iter());
        for file in files {
            assert_eq!(file.sha256.len(), 64);
            assert!(file.url().ends_with(file.name));
        }
        for tier in [VocalTier::Standard, VocalTier::Ultra] {
            assert_eq!(vocal_model(tier).tier, tier);
        }
    }

    #[test]
    fn a_resumed_file_is_verified_as_a_whole() {
        let directory = tempfile::tempdir().unwrap();
        let partial = partial_path(&HELLO, directory.path());
        std::fs::write(&partial, b"hel").unwrap();
        let mut written = Partial::resume(&partial, HELLO.size).unwrap();
        assert_eq!(written.len, 3);
        written.append(b"lo").unwrap();
        written.commit(&HELLO, &partial, directory.path()).unwrap();
        assert!(HELLO.is_installed(directory.path()));
        assert!(!partial.exists());
    }

    #[test]
    fn damaged_downloads_are_discarded() {
        let directory = tempfile::tempdir().unwrap();
        let partial = partial_path(&HELLO, directory.path());
        let mut written = Partial::create(&partial).unwrap();
        written.append(b"jello").unwrap();
        assert_eq!(
            written.commit(&HELLO, &partial, directory.path()),
            Err(InstallFailure::Corrupted)
        );
        assert!(!partial.exists() && !HELLO.is_installed(directory.path()));
        std::fs::write(&partial, b"longer than expected").unwrap();
        assert_eq!(Partial::resume(&partial, HELLO.size).unwrap().len, 0);
    }

    #[test]
    fn importing_again_replaces_a_damaged_model_of_the_same_size() {
        let directory = tempfile::tempdir().unwrap();
        let picked = directory.path().join("picked.bin");
        std::fs::write(&picked, b"hello").unwrap();
        let target = directory.path().join("models");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(HELLO.path_in(&target), b"jello").unwrap();
        assert!(HELLO.is_installed(&target) && !HELLO.is_intact(&target));
        assert_eq!(import(&[picked], &[HELLO], &target), Ok(1));
        assert!(HELLO.is_intact(&target));
    }

    #[test]
    fn imports_recognise_files_by_content() {
        let directory = tempfile::tempdir().unwrap();
        let picked = directory.path().join("renamed (1).bin");
        let other = directory.path().join("other.bin");
        std::fs::write(&picked, b"hello").unwrap();
        std::fs::write(&other, b"jello").unwrap();
        let target = directory.path().join("models");
        assert_eq!(
            import(std::slice::from_ref(&other), &[HELLO], &target),
            Err(InstallFailure::Unrecognized)
        );
        assert_eq!(import(&[other, picked], &[HELLO], &target), Ok(1));
        assert!(HELLO.is_installed(&target));
        remove(&[HELLO], &target).unwrap();
        assert!(!HELLO.is_installed(&target));
        remove(&[HELLO], &target).unwrap();
    }
}
