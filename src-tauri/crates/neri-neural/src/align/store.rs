//! 对齐过的结果，以及用户选了「重新校准」的歌词

use super::{Alignment, LyricLine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::SystemTime;

/// 对齐的规则或模型改了就加一，以前存的结果不再使用
const REVISION: u32 = 1;
const EXTENSION: &str = "json";
const MAX_SONGS: usize = 2_000;
const MAX_RECALIBRATED: usize = 2_000;

/// 一次对齐的结果
///
/// `lyric_offset_ms` 是第一次换上它时这首歌的歌词偏移。对齐已经把歌词放到了唱的那一刻，
/// 当时的偏移不用再算；用户以后再调，就在它的基础上整体移动
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredAlignment {
    pub alignment: Alignment,
    pub lyric_offset_ms: i64,
    /// 对齐时放的那份音频有多长，0 表示不知道
    pub duration_ms: u64,
}

/// 放在缓存目录里，一首歌几 KB；太多时先删最久没用过的
pub struct AlignmentStore {
    directory: PathBuf,
    limit: usize,
}

impl AlignmentStore {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            limit: MAX_SONGS,
        }
    }

    /// 同一段录音配同一份歌词才能用同一个结果；文件名里看不出是哪首歌
    fn path_of(&self, recording: &str, fingerprint: &str) -> PathBuf {
        let mut digest = Sha256::new();
        for part in [recording, fingerprint, &REVISION.to_string()] {
            digest.update(part.as_bytes());
            digest.update([0]);
        }
        let key = hex::encode(&digest.finalize()[..20]);
        self.directory.join(key).with_extension(EXTENSION)
    }

    /// 平台可能给同一首歌换了一份音频，长度变了就不再用
    pub fn read(
        &self,
        recording: &str,
        lines: &[LyricLine],
        duration_ms: u64,
    ) -> Option<StoredAlignment> {
        let path = self.path_of(recording, &super::lyric_fingerprint(lines));
        let stored: StoredAlignment = serde_json::from_slice(&std::fs::read(&path).ok()?)
            .ok()
            .filter(|stored: &StoredAlignment| stored.alignment.fits(lines))
            .or_else(|| {
                log::warn!(target: "lyric-align", "stored alignment is damaged");
                let _ = std::fs::remove_file(&path);
                None
            })?;
        if !super::same_length(stored.duration_ms, duration_ms) {
            return None;
        }
        // 按最近使用的时间清理
        let _ = std::fs::File::options()
            .append(true)
            .open(&path)
            .and_then(|file| file.set_modified(SystemTime::now()));
        Some(stored)
    }

    /// 存不下只影响下次的速度
    pub fn write(&self, recording: &str, lines: &[LyricLine], stored: &StoredAlignment) {
        let path = self.path_of(recording, &super::lyric_fingerprint(lines));
        let written = serde_json::to_vec(stored)
            .map_err(std::io::Error::from)
            .and_then(|json| write_atomically(&path, &json));
        match written {
            Ok(()) => self.trim(),
            Err(error) => {
                log::warn!(target: "lyric-align", "alignment was not stored: {error}");
            }
        }
    }

    /// 丢掉一首歌的结果，下次重新对齐
    pub fn forget(&self, recording: &str, lines: &[LyricLine]) {
        let _ = std::fs::remove_file(self.path_of(recording, &super::lyric_fingerprint(lines)));
    }

    pub fn clear(&self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }

    fn trim(&self) {
        let Ok(entries) = std::fs::read_dir(&self.directory) else {
            return;
        };
        let mut files: Vec<(SystemTime, PathBuf)> = entries
            .flatten()
            .filter_map(|entry| {
                let modified = entry.metadata().ok()?.modified().ok()?;
                Some((modified, entry.path()))
            })
            .collect();
        if files.len() <= self.limit {
            return;
        }
        files.sort();
        // 多删一成，不用每存一首都来排一次
        let excess = files.len() - self.limit + self.limit / 10;
        for (_, path) in files.into_iter().take(excess) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// 文字和行时间一样、自带的逐字时间或分词不同的，是另一份歌词
fn timed_words_fingerprint(lines: &[LyricLine]) -> String {
    let mut digest = Sha256::new();
    digest.update(super::lyric_fingerprint(lines));
    for word in lines.iter().flat_map(|line| &line.words) {
        digest.update(word.start_ms.to_le_bytes());
        digest.update(word.duration_ms.to_le_bytes());
        digest.update((word.text.len() as u64).to_le_bytes());
    }
    hex::encode(&digest.finalize()[..16])
}

/// 用户选了「按歌声重新校准」的歌词，按内容记，认不出是哪首歌
///
/// 是用户的选择，不能放在缓存里。太多时先忘掉最早的
pub struct RecalibratedLyrics {
    path: PathBuf,
    /// 最近选的在最后
    fingerprints: Mutex<Vec<String>>,
}

impl RecalibratedLyrics {
    pub fn open(path: PathBuf) -> Self {
        let fingerprints = std::fs::read(&path)
            .ok()
            .and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default();
        Self {
            path,
            fingerprints: Mutex::new(fingerprints),
        }
    }

    pub fn contains(&self, lines: &[LyricLine]) -> bool {
        let fingerprint = timed_words_fingerprint(lines);
        self.fingerprints
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&fingerprint)
    }

    pub fn set(&self, lines: &[LyricLine], recalibrated: bool) -> std::io::Result<()> {
        let fingerprint = timed_words_fingerprint(lines);
        let mut fingerprints = self
            .fingerprints
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        fingerprints.retain(|known| *known != fingerprint);
        if recalibrated {
            fingerprints.push(fingerprint);
        }
        let excess = fingerprints.len().saturating_sub(MAX_RECALIBRATED);
        fingerprints.drain(..excess);
        write_atomically(&self.path, &serde_json::to_vec(&*fingerprints)?)
    }
}

fn write_atomically(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)?;
    }
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, contents)?;
    std::fs::rename(&temporary, path)
}

#[cfg(test)]
mod tests {
    use super::super::testing::timed;
    use super::super::{AlignedLine, LyricWord};
    use super::*;

    fn stored(offset: i64) -> StoredAlignment {
        StoredAlignment {
            alignment: Alignment {
                lines: vec![AlignedLine {
                    index: 0,
                    unit_ends: vec![1, 2],
                    start_ms: vec![100, 200],
                    end_ms: vec![200, 300],
                    trusted: true,
                }],
                offset_ms: Some(5),
                timed: true,
            },
            lyric_offset_ms: offset,
            duration_ms: 200_000,
        }
    }

    #[test]
    fn results_are_found_again_only_for_the_same_song_and_lyrics() {
        let directory = tempfile::tempdir().unwrap();
        let store = AlignmentStore::new(directory.path().join("alignments"));
        let lines = timed(&[(0, "你好"), (3_100, "再见")]);
        assert_eq!(store.read("song", &lines, 200_000), None);
        store.write("song", &lines, &stored(1_000));
        assert_eq!(store.read("song", &lines, 200_000), Some(stored(1_000)));
        assert_eq!(store.read("other", &lines, 200_000), None);
        assert_eq!(
            store.read("song", &timed(&[(0, "你好"), (3_200, "再见")]), 200_000),
            None
        );
        assert_eq!(store.read("song", &lines, 205_000), None, "换了一份音频");
        assert_eq!(store.read("song", &lines, 0), Some(stored(1_000)));
        store.forget("song", &lines);
        assert_eq!(store.read("song", &lines, 200_000), None);
    }

    #[test]
    fn damaged_results_are_deleted() {
        let directory = tempfile::tempdir().unwrap();
        let store = AlignmentStore::new(directory.path().to_path_buf());
        let lines = timed(&[(0, "你好"), (3_100, "再见")]);
        let mut broken = stored(0);
        broken.alignment.lines[0].unit_ends = vec![1, 9];
        store.write("song", &lines, &broken);
        assert_eq!(store.read("song", &lines, 200_000), None);
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_oldest_results_make_room() {
        let directory = tempfile::tempdir().unwrap();
        let store = AlignmentStore {
            directory: directory.path().to_path_buf(),
            limit: 10,
        };
        let lines = timed(&[(0, "你好"), (3_100, "再见")]);
        for song in 0..11 {
            store.write(&song.to_string(), &lines, &stored(song));
            let path = store.path_of(&song.to_string(), &super::super::lyric_fingerprint(&lines));
            if let Ok(file) = std::fs::File::options().append(true).open(path) {
                let age = std::time::Duration::from_secs(1_000 - song as u64);
                file.set_modified(SystemTime::now() - age).unwrap();
            }
        }
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 9);
        assert!(
            store.read("0", &lines, 200_000).is_none()
                && store.read("1", &lines, 200_000).is_none()
        );
        assert!(store.read("9", &lines, 200_000).is_some());
    }

    #[test]
    fn recalibrated_lyrics_survive_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("recalibrated.json");
        let lines = timed(&[(0, "你好")]);
        let lyrics = RecalibratedLyrics::open(path.clone());
        assert!(!lyrics.contains(&lines));
        lyrics.set(&lines, true).unwrap();
        assert!(RecalibratedLyrics::open(path.clone()).contains(&lines));
        lyrics.set(&lines, false).unwrap();
        assert!(!RecalibratedLyrics::open(path).contains(&lines));
    }

    #[test]
    fn recalibrating_one_set_of_word_times_leaves_another_alone() {
        let directory = tempfile::tempdir().unwrap();
        let lyrics = RecalibratedLyrics::open(directory.path().join("recalibrated.json"));
        let with_word_at = |start_ms| {
            let mut lines = timed(&[(0, "你好")]);
            lines[0].words = vec![LyricWord {
                start_ms,
                duration_ms: 500,
                text: "你好".into(),
            }];
            lines
        };
        lyrics.set(&with_word_at(0), true).unwrap();
        assert!(lyrics.contains(&with_word_at(0)));
        assert!(!lyrics.contains(&with_word_at(300)));

        let split_as = |first: &str, second: &str| {
            let mut lines = timed(&[(0, "你好吗")]);
            lines[0].words = [(0, first), (500, second)]
                .map(|(start_ms, text)| LyricWord {
                    start_ms,
                    duration_ms: 500,
                    text: text.into(),
                })
                .into();
            lines
        };
        lyrics.set(&split_as("你", "好吗"), true).unwrap();
        assert!(!lyrics.contains(&split_as("你好", "吗")));
    }
}
