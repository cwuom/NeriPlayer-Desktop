//! 一个模组的全部内容：单个脚本，或者一个 ZIP 包

mod archive;
mod paths;
mod words;

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use sha2::{Digest, Sha256};

use crate::manifest::{ManifestError, ManifestProblem, MAX_SCRIPT_CHARS};
pub use paths::ENTRY;
pub(crate) use paths::{clean, extension, is_importable, is_script, IMPORTABLE};
pub use words::Words;

const MAX_FILES: usize = 512;
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// 全部解开以后
pub const MAX_TOTAL_BYTES: u64 = 32 * 1024 * 1024;
/// 能直接 import 的数据和文字最多这么大，再大的用 `neri.assets` 读
pub(crate) const MAX_TEXT_BYTES: u64 = 256 * 1024;
/// 一个汉字三个字节
const BYTES_PER_CHAR: u64 = 3;

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// 读文件可能要读磁盘，应在后台线程调用
pub(crate) trait ModCode {
    /// 由几个文件组成，存成 ZIP。单个脚本时为 false，那时只有入口这一个文件
    fn is_package(&self) -> bool;
    fn sizes(&self) -> BTreeMap<String, u64>;
    /// 安装时记下、运行前核对的那个值
    fn sha256(&self) -> String;
    /// 内容和表里记的摘要对不上时报错，没有这个文件时为空
    fn read(&self, path: &str) -> std::io::Result<Option<Vec<u8>>>;

    fn text(&self, path: &str) -> std::io::Result<Option<String>> {
        let bytes = self.read(path)?;
        Ok(bytes.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
    }

    /// 入口脚本，清单在它开头
    fn script(&self) -> std::io::Result<String> {
        self.text(ENTRY)?
            .ok_or_else(|| std::io::Error::other("there is no mod.js"))
    }

    /// 启动时要交给引擎的文件，不含入口。脚本全部交出去；别的文字太大的不在里面，用到时才读
    fn importable(&self) -> std::io::Result<Option<BTreeMap<String, String>>> {
        if !self.is_package() {
            return Ok(None);
        }
        let mut files = BTreeMap::new();
        for (path, size) in self.sizes() {
            let small =
                is_importable(&path) && !path.starts_with(paths::WORDS) && size <= MAX_TEXT_BYTES;
            if path != ENTRY && (is_script(&path) || small) {
                if let Some(text) = self.text(&path)? {
                    files.insert(path, text);
                }
            }
        }
        Ok(Some(files))
    }

    fn words(&self, language: &str) -> Result<Words, ManifestError> {
        let sizes = self.sizes();
        words::read_words(sizes.keys(), language, |path| {
            self.text(path).ok().flatten()
        })
    }
}

/// 全部放在内存里的一份，安装和导出时用
#[derive(Debug, Clone)]
pub struct ModPackage {
    files: BTreeMap<String, Vec<u8>>,
    is_package: bool,
    /// 种类不认识、装的时候留在外面的文件
    pub skipped: Vec<String>,
}

impl ModPackage {
    pub fn of_script(script: &str) -> Self {
        Self {
            files: BTreeMap::from([(ENTRY.to_owned(), script.as_bytes().to_vec())]),
            is_package: false,
            skipped: Vec::new(),
        }
    }

    /// 看内容就知道是 ZIP 还是脚本，和文件叫什么名字无关
    pub fn parse(bytes: &[u8]) -> Result<Self, ManifestError> {
        if !archive::is_archive(bytes) {
            return Ok(Self::of_script(&String::from_utf8_lossy(bytes)));
        }
        let unpacked = archive::read(bytes)?;
        check(&unpacked.files)?;
        Ok(Self {
            files: unpacked.files,
            is_package: true,
            skipped: unpacked.skipped,
        })
    }

    /// 能直接交给别人安装的一份：单个脚本，或者 ZIP
    pub fn to_bytes(&self) -> std::io::Result<Vec<u8>> {
        if self.is_package {
            archive::write(None, &self.files)
        } else {
            Ok(self.files[ENTRY].clone())
        }
    }

    fn index(&self) -> PackIndex {
        PackIndex(
            self.files
                .iter()
                .map(|(path, bytes)| (path.clone(), (bytes.len() as u64, sha256_hex(bytes))))
                .collect(),
        )
    }

    /// 写进磁盘的那一份
    pub(crate) fn stored(&self) -> std::io::Result<Vec<u8>> {
        if self.is_package {
            archive::write(Some(&self.index().text()), &self.files)
        } else {
            self.to_bytes()
        }
    }
}

impl ModCode for ModPackage {
    fn is_package(&self) -> bool {
        self.is_package
    }

    fn sizes(&self) -> BTreeMap<String, u64> {
        self.files
            .iter()
            .map(|(path, bytes)| (path.clone(), bytes.len() as u64))
            .collect()
    }

    fn sha256(&self) -> String {
        if self.is_package {
            self.index().sha256()
        } else {
            sha256_hex(&self.files[ENTRY])
        }
    }

    fn read(&self, path: &str) -> std::io::Result<Option<Vec<u8>>> {
        Ok(self.files.get(path).cloned())
    }
}

fn check(files: &BTreeMap<String, Vec<u8>>) -> Result<(), ManifestError> {
    let wrong = |detail: String| Err(ManifestError::new(ManifestProblem::InvalidPath, detail));
    if !files.contains_key(ENTRY) {
        return Err(ManifestError::new(ManifestProblem::MissingEntry, ""));
    }
    let mut seen: BTreeMap<String, &String> = BTreeMap::new();
    for path in files.keys() {
        if let Some(problem) = paths::problem_of(path) {
            return wrong(format!("{path}: {problem}"));
        }
        // Windows 和 macOS 不分大小写，解开以后会互相覆盖
        if let Some(other) = seen.insert(path.to_lowercase(), path) {
            return wrong(format!("{other} = {path}"));
        }
        let folder = format!("{path}/");
        if files.keys().any(|other| other.starts_with(&folder)) {
            return wrong(format!("{path} is a file and a folder"));
        }
    }
    if files.len() > MAX_FILES {
        return Err(ManifestError::new(ManifestProblem::PackageTooLarge, ""));
    }
    // 代码启动时要全部交给引擎，上限和单个脚本一样
    let scripts: u64 = files
        .iter()
        .filter(|(path, _)| is_script(path))
        .map(|(_, bytes)| bytes.len() as u64)
        .sum();
    if scripts > MAX_SCRIPT_CHARS as u64 * BYTES_PER_CHAR {
        return Err(ManifestError::new(ManifestProblem::TooLarge, ""));
    }
    Ok(())
}

/// 包里有哪些文件，每个多大、摘要是什么。整个包的摘要由这张表算出来：
/// 之后读到哪个文件就核对哪个，不必每次启动都把图片和字体全读一遍
#[derive(Default)]
struct PackIndex(BTreeMap<String, (u64, String)>);

impl PackIndex {
    fn text(&self) -> String {
        let lines: Vec<String> = self
            .0
            .iter()
            .map(|(path, (size, digest))| format!("{digest} {size} {path}"))
            .collect();
        lines.join("\n")
    }

    fn sha256(&self) -> String {
        sha256_hex(self.text().as_bytes())
    }

    /// 读不懂的行丢掉，那样算出来的摘要对不上任何安装记录
    fn parse(text: &str) -> Self {
        Self(
            text.lines()
                .filter_map(|line| {
                    let mut parts = line.splitn(3, ' ');
                    let digest = parts.next()?.to_owned();
                    let size = parts.next()?.parse().ok()?;
                    Some((parts.next()?.to_owned(), (size, digest)))
                })
                .collect(),
        )
    }
}

/// 已经写进磁盘的一份。只在读的时候打开文件，读到哪个核对哪个
pub(crate) struct StoredCode {
    file: PathBuf,
    index: OnceLock<PackIndex>,
    content: OnceLock<Vec<u8>>,
}

impl StoredCode {
    pub(crate) fn open(file: &Path) -> std::io::Result<Self> {
        let stored = Self {
            file: file.to_owned(),
            index: OnceLock::new(),
            content: OnceLock::new(),
        };
        if stored.is_package() {
            let text = stored.entry(archive::INDEX)?.unwrap_or_default();
            let _ = stored
                .index
                .set(PackIndex::parse(&String::from_utf8_lossy(&text)));
        } else {
            let _ = stored.content.set(std::fs::read(file)?);
        }
        Ok(stored)
    }

    /// 整个读进内存，导出时用
    pub(crate) fn whole(&self) -> std::io::Result<ModPackage> {
        let mut files = BTreeMap::new();
        for path in self.sizes().into_keys() {
            files.insert(path.clone(), self.read(&path)?.unwrap_or_default());
        }
        Ok(ModPackage {
            files,
            is_package: self.is_package(),
            skipped: Vec::new(),
        })
    }

    fn entry(&self, path: &str) -> std::io::Result<Option<Vec<u8>>> {
        archive::entry(std::io::BufReader::new(File::open(&self.file)?), path)
    }

    fn index(&self) -> &PackIndex {
        self.index.get_or_init(PackIndex::default)
    }

    fn content(&self) -> &[u8] {
        self.content.get_or_init(Vec::new)
    }
}

impl ModCode for StoredCode {
    fn is_package(&self) -> bool {
        self.file.extension().is_some_and(|kind| kind == "zip")
    }

    fn sizes(&self) -> BTreeMap<String, u64> {
        if !self.is_package() {
            return BTreeMap::from([(ENTRY.to_owned(), self.content().len() as u64)]);
        }
        self.index()
            .0
            .iter()
            .map(|(path, (size, _))| (path.clone(), *size))
            .collect()
    }

    fn sha256(&self) -> String {
        if self.is_package() {
            self.index().sha256()
        } else {
            sha256_hex(self.content())
        }
    }

    fn read(&self, path: &str) -> std::io::Result<Option<Vec<u8>>> {
        if !self.is_package() {
            return Ok((path == ENTRY).then(|| self.content().to_vec()));
        }
        let Some((_, digest)) = self.index().0.get(path) else {
            return Ok(None);
        };
        match self.entry(path)? {
            Some(bytes) if sha256_hex(&bytes) == *digest => Ok(Some(bytes)),
            _ => Err(std::io::Error::other(format!(
                "{path} does not match its installed digest"
            ))),
        }
    }
}
