//! 下载附属文件的归属与删除
//!
//! `Lyrics/`、`Covers/` 和音频旁边都可能有用户自己的同名文件。只有能确认是这首下载写的才归它，
//! 拿不准的一律当成用户的留下

use std::path::{Path, PathBuf};

use neri_common::error::{AppError, AppResult};

use super::{download_sidecar_path, metadata, path_exists_including_broken_symlink};

/// 旁边的这些文件不算另一首歌
const DOWNLOAD_SIDECAR_SUFFIXES: [&str; 10] = [
    "lrc",
    "tlrc",
    "txt",
    "translated.lrc",
    "translation.lrc",
    "jpg",
    "jpeg",
    "png",
    "webp",
    "gif",
];

/// 旁边还有主文件名相同的别的文件，按主文件名命名的歌词分不清是谁的。`ignored` 是即将被换掉的旧音频
pub(super) fn has_ambiguous_legacy_sidecar(audio_path: &Path, ignored: Option<&Path>) -> bool {
    let Some(parent) = audio_path.parent() else {
        return false;
    };
    let Some(stem) = audio_path.file_stem() else {
        return false;
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        path != audio_path
            && path.file_stem() == Some(stem)
            && path.is_file()
            && !ignored.is_some_and(|ignored| super::publish::is_same_entry(ignored, &path))
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    let lower = ext.to_ascii_lowercase();
                    !DOWNLOAD_SIDECAR_SUFFIXES
                        .iter()
                        .any(|suffix| *suffix == lower)
                })
    })
}

/// 还没有元数据文件的旧版本把歌词和封面写在音频旁边，名字是完整音频名加这些后缀（`Song.flac.lrc`）
const LEGACY_SIDECAR_SUFFIXES: [&str; 7] = ["lrc", "tlrc", "jpg", "jpeg", "png", "webp", "gif"];

/// 能确认是这首下载自己写的附属文件，包括元数据文件
pub(super) fn own_sidecars(audio_path: &Path) -> Vec<PathBuf> {
    let Some(metadata_path) = metadata::metadata_path(audio_path) else {
        return Vec::new();
    };
    if !path_exists_including_broken_symlink(&metadata_path) {
        // 更早还有直接叫 Song.lrc、Song.jpg 的，和用户自己放的分不清，不列出来
        return LEGACY_SIDECAR_SUFFIXES
            .iter()
            .filter_map(|suffix| download_sidecar_path(audio_path, suffix))
            .collect();
    }
    let mut files = vec![metadata_path];
    if let Some(record) = metadata::read_metadata(audio_path) {
        files.extend(recorded_lyrics(audio_path, &record));
        files.extend(recorded_cover(audio_path, &record));
    }
    files
}

/// 元数据里记着写过哪个歌词文件和写下的原文，两样都对得上才是下载的那份；用户改过或换掉的不算
fn recorded_lyrics(audio_path: &Path, record: &metadata::DownloadMetadata) -> Vec<PathBuf> {
    // 旧版本允许同名的两个容器共用一份歌词
    if has_ambiguous_legacy_sidecar(audio_path, None) {
        return Vec::new();
    }
    [
        (&record.lyric_path, &record.original_lyric),
        (
            &record.translated_lyric_path,
            &record.original_translated_lyric,
        ),
        (
            &record.romanized_lyric_path,
            &record.original_romanized_lyric,
        ),
    ]
    .into_iter()
    .filter_map(|(reference, written)| {
        let path = managed_path(audio_path, reference.as_deref()?, "Lyrics")?;
        let unchanged = std::fs::symlink_metadata(&path).ok()?.is_file()
            && std::fs::read(&path).ok()? == written.as_deref()?.as_bytes();
        unchanged.then_some(path)
    })
    .collect()
}

/// 封面文件名带着这首歌身份的摘要，用户自己的图片不会碰巧同名
fn recorded_cover(audio_path: &Path, record: &metadata::DownloadMetadata) -> Option<PathBuf> {
    let path = managed_path(audio_path, record.cover_path.as_deref()?, "Covers")?;
    let expected = format!(
        "{}-{}",
        audio_path.file_stem()?.to_str()?,
        metadata::cover_suffix(record.stable_key.as_deref()?)
    );
    (path.file_stem()?.to_str()? == expected).then_some(path)
}

/// 记录的路径只取文件名，在音频现在所在的目录下找：整个下载目录搬走后仍然认得，也不会指到目录外面
fn managed_path(audio_path: &Path, reference: &str, directory: &str) -> Option<PathBuf> {
    let name = Path::new(reference).file_name()?;
    Some(audio_path.parent()?.join(directory).join(name))
}

/// 忽略错误，避免手动删除/占用时影响 manifest 清理
pub(super) fn remove_download_sidecars(audio_path: &Path) {
    for path in own_sidecars(audio_path) {
        if path.is_file() {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub(super) struct StagedDownloadDeletion {
    directory: Option<tempfile::TempDir>,
    moved: Vec<(PathBuf, PathBuf)>,
}

impl StagedDownloadDeletion {
    fn restore(&mut self) -> AppResult<()> {
        while let Some((original, staged)) = self.moved.last() {
            if path_exists_including_broken_symlink(original) {
                return Err(AppError::Other(format!(
                    "删除回滚时文件名已被占用: {}",
                    original.display()
                )));
            }
            std::fs::rename(staged, original)?;
            self.moved.pop();
        }
        Ok(())
    }

    pub(super) fn rollback(mut self) -> AppResult<()> {
        self.restore()
    }

    pub(super) fn commit(mut self) -> AppResult<()> {
        self.moved.clear();
        if let Some(directory) = self.directory.take() {
            let path = directory.path().to_path_buf();
            directory.close().map_err(|error| {
                AppError::Other(format!(
                    "下载文件已移除，临时文件清理失败: {}: {error}",
                    path.display()
                ))
            })?;
        }
        Ok(())
    }
}

impl Drop for StagedDownloadDeletion {
    fn drop(&mut self) {
        if let Err(error) = self.restore() {
            if let Some(directory) = self.directory.take() {
                let path = directory.keep();
                log::error!(target: "download", "{}; staged files retained at {}", error, path.display());
            }
        }
    }
}

/// 把一首下载的音频和它自己的附属文件移走，清单写好后再真正删除
pub(super) fn remove_download_artifacts_strict(audio: &Path) -> AppResult<StagedDownloadDeletion> {
    let mut files = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for path in std::iter::once(audio.to_path_buf()).chain(own_sidecars(audio)) {
        if !seen.insert(path.clone()) {
            continue;
        }
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() || metadata.file_type().is_symlink() => {
                files.push(path)
            }
            Ok(_) => {
                return Err(AppError::Io(std::io::Error::other(format!(
                    "下载资产不是文件: {}",
                    path.display()
                ))))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(AppError::Io(error)),
        }
    }
    let mut transaction = StagedDownloadDeletion {
        directory: None,
        moved: Vec::new(),
    };
    if files.is_empty() {
        return Ok(transaction);
    }
    let temporary = audio
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(".tmp");
    std::fs::create_dir_all(&temporary)?;
    let directory = tempfile::Builder::new()
        .prefix("delete-")
        .tempdir_in(temporary)?;
    let stage_root = directory.path().to_path_buf();
    transaction.directory = Some(directory);
    for (index, path) in files.into_iter().enumerate() {
        let staged = stage_root.join(index.to_string());
        if let Err(error) = std::fs::rename(&path, &staged) {
            transaction
                .restore()
                .map_err(|restore| AppError::Other(format!("{error}; {restore}")))?;
            return Err(AppError::Io(error));
        }
        transaction.moved.push((path, staged));
    }
    Ok(transaction)
}
