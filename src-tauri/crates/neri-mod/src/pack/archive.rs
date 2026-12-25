//! 读写 ZIP。读进来的是陌生人给的文件：大小以真正解出来的为准，不信目录里写的；
//! 解到上限就停。装进应用的那一份由 [`write`] 重新写成，原来的文件怎么拼凑的都不会带进来

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, Write};

use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use super::paths::{is_clutter, is_known, ENTRY};
use super::{MAX_FILE_BYTES, MAX_TOTAL_BYTES};
use crate::manifest::{ManifestError, ManifestProblem};

/// 应用自己存的那份的第一项，写着每个文件的摘要。点开头的名字读的时候一律跳过，模组写不出这一项
pub(crate) const INDEX: &str = ".index";
/// 目录也算，多到离谱的不往下看
const MAX_ENTRIES: usize = 4096;

pub(crate) fn is_archive(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

pub(crate) struct Unpacked {
    pub files: BTreeMap<String, Vec<u8>>,
    /// 种类不认识、留在外面的
    pub skipped: Vec<String>,
}

pub(crate) fn read(bytes: &[u8]) -> Result<Unpacked, ManifestError> {
    let mut zip = open(Cursor::new(bytes))?;
    if zip.len() > MAX_ENTRIES {
        return Err(too_large());
    }
    let mut files = BTreeMap::new();
    let mut skipped = Vec::new();
    let mut room = MAX_TOTAL_BYTES;
    for index in 0..zip.len() {
        let entry = zip.by_index(index).map_err(broken)?;
        let path = entry.name().replace('\\', "/");
        let path = path.strip_prefix("./").unwrap_or(&path).to_owned();
        if entry.is_dir() || is_clutter(&path) {
            continue;
        }
        if !is_known(&path) {
            skipped.push(path);
            continue;
        }
        let content = read_up_to(entry, room.min(MAX_FILE_BYTES))?;
        room -= content.len() as u64;
        if files.contains_key(&path) {
            let detail = format!("{path} is there twice");
            return Err(ManifestError::new(ManifestProblem::InvalidPath, detail));
        }
        files.insert(path, content);
    }
    let folder = folder_of(&files);
    let strip = |path: String| {
        path.strip_prefix(&folder)
            .map(str::to_owned)
            .unwrap_or(path)
    };
    Ok(Unpacked {
        files: files
            .into_iter()
            .map(|(path, content)| (strip(path), content))
            .collect(),
        skipped: skipped.into_iter().map(strip).collect(),
    })
}

/// 从 GitHub 下载的，或者在电脑上右键压缩文件夹得到的，外面都多套着一层文件夹
fn folder_of(files: &BTreeMap<String, Vec<u8>>) -> String {
    if files.contains_key(ENTRY) {
        return String::new();
    }
    let folder = files
        .keys()
        .next()
        .and_then(|path| path.split_once('/'))
        .map(|(folder, _)| format!("{folder}/"))
        .unwrap_or_default();
    let wraps = !folder.is_empty()
        && files.contains_key(&format!("{folder}{ENTRY}"))
        && files.keys().all(|path| path.starts_with(&folder));
    if wraps {
        folder
    } else {
        String::new()
    }
}

/// 取出一个文件。[`read`] 过的包由应用自己写成，里面的名字都是确切的
pub(crate) fn entry(source: impl Read + Seek, path: &str) -> std::io::Result<Option<Vec<u8>>> {
    let mut zip = ZipArchive::new(source)?;
    let entry = match zip.by_name(path) {
        Ok(entry) => entry,
        Err(ZipError::FileNotFound) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let content = read_up_to(entry, MAX_TOTAL_BYTES).map_err(std::io::Error::other)?;
    Ok(Some(content))
}

pub(crate) fn write(
    index: Option<&str>,
    files: &BTreeMap<String, Vec<u8>>,
) -> std::io::Result<Vec<u8>> {
    // 时间固定下来，同样的内容打出来的包一模一样
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default());
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let first = index.map(|text| (INDEX, text.as_bytes()));
    let rest = files
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_slice()));
    for (path, content) in first.into_iter().chain(rest) {
        zip.start_file(path, options)?;
        zip.write_all(content)?;
    }
    Ok(zip.finish()?.into_inner())
}

fn open<R: Read + Seek>(source: R) -> Result<ZipArchive<R>, ManifestError> {
    ZipArchive::new(source).map_err(broken)
}

fn read_up_to(entry: impl Read, limit: u64) -> Result<Vec<u8>, ManifestError> {
    let mut content = Vec::new();
    entry
        .take(limit + 1)
        .read_to_end(&mut content)
        .map_err(|error| ManifestError::new(ManifestProblem::InvalidArchive, error.to_string()))?;
    if content.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(content)
}

fn too_large() -> ManifestError {
    ManifestError::new(ManifestProblem::PackageTooLarge, "")
}

fn broken(error: ZipError) -> ManifestError {
    ManifestError::new(ManifestProblem::InvalidArchive, error.to_string())
}
