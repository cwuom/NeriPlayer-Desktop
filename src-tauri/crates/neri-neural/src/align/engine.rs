//! 把整首歌听一遍，再与歌词对齐

use super::plan::Plan;
use super::{Alignment, LyricLine};
use crate::assets::{ModelFile, ALIGN_FILES};
use crate::native::{PronunciationTable, SongSession, MEL_WINDOW_LEN, SCORE_FRAMES};
use crate::runtime::Model;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// 模型每一刻输出的读音符号数（包括空白），后面还有一个数说的是有没有人在唱
const SYMBOLS: usize = 127;
/// 再长多半不是一首歌
const MAX_SECONDS: usize = 15 * 60;
const CHUNK_FRAMES: usize = 16_384;
/// 解码大约占全部时间的多少，用来估计进度
const DECODING_SHARE: f32 = 0.6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignError {
    Cancelled,
    /// 音频读不了，或者太长
    Audio,
    /// 没有模型读得出来的歌词
    UnsupportedLyrics,
    /// 模型文件或运行库有问题
    Model,
}

/// 从头到尾读一遍的歌曲声音，单声道
pub trait SongAudio {
    fn sample_rate(&self) -> u32;
    /// 大约有多少帧，只用来估计进度；不知道时为 0
    fn expected_frames(&self) -> u64;
    /// 返回写入的帧数，0 表示放完了
    fn read(&mut self, mono: &mut [f32]) -> Result<usize, String>;
}

/// 装好的对齐模型和读音表
#[derive(Clone, Debug)]
pub struct AlignFiles {
    models: [PathBuf; 2],
    pronunciation: PathBuf,
}

impl AlignFiles {
    pub fn installed(directory: &Path) -> Option<Self> {
        let [first, second, pronunciation] = &ALIGN_FILES;
        let ready = |file: &ModelFile| file.is_installed(directory);
        ALIGN_FILES.iter().all(ready).then(|| Self {
            models: [first.path_in(directory), second.path_in(directory)],
            pronunciation: pronunciation.path_in(directory),
        })
    }

    fn pronunciation(&self) -> Result<PronunciationTable, AlignError> {
        std::fs::read(&self.pronunciation)
            .ok()
            .and_then(PronunciationTable::new)
            .ok_or_else(|| {
                log::warn!(target: "lyric-align", "pronunciation table is damaged");
                AlignError::Model
            })
    }
}

/// 读得出来的歌词。先确认这一步，读不出来就不必去找音频
#[derive(Clone)]
pub struct ReadableLyrics(Arc<Plan>);

impl ReadableLyrics {
    pub fn new(files: &AlignFiles, lines: &[LyricLine]) -> Result<Self, AlignError> {
        Plan::new(lines, &files.pronunciation()?)
            .map(|plan| Self(Arc::new(plan)))
            .ok_or(AlignError::UnsupportedLyrics)
    }
}

/// 听完的一首歌，只剩下每一刻在唱什么音
pub struct HeardSong {
    session: SongSession,
    lyrics: ReadableLyrics,
}

/// 听一遍歌；随时可以取消。`progress` 收到 0 到 1 的进度
pub fn listen(
    files: &AlignFiles,
    lyrics: ReadableLyrics,
    audio: &mut dyn SongAudio,
    cancelled: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Result<HeardSong, AlignError> {
    let mut session = SongSession::new(audio.sample_rate()).ok_or(AlignError::Audio)?;
    let stopped = || cancelled.load(Ordering::Acquire);
    let limit = MAX_SECONDS * audio.sample_rate() as usize;
    let expected = audio.expected_frames().max(1) as f32;
    let mut buffer = vec![0.0; CHUNK_FRAMES];
    let mut heard = 0;
    loop {
        if stopped() {
            return Err(AlignError::Cancelled);
        }
        let count = audio.read(&mut buffer).map_err(|error| {
            log::warn!(target: "lyric-align", "song could not be read: {error}");
            AlignError::Audio
        })?;
        if count == 0 {
            break;
        }
        heard += count;
        if heard > limit || !session.push(&buffer[..count]) {
            return Err(AlignError::Audio);
        }
        progress(DECODING_SHARE * (heard as f32 / expected).min(1.0));
    }
    let windows = session.finish_audio(files.models.len());
    if windows == 0 {
        return Err(AlignError::Audio);
    }
    let total = (windows * files.models.len()) as f32;
    for (listener, path) in files.models.iter().enumerate() {
        // 每个窗口只要几十毫秒，多开线程省不了多少时间
        let mut model = open_model(path)?;
        for window in 0..windows {
            if stopped() {
                return Err(AlignError::Cancelled);
            }
            hear_window(&mut session, &mut model, listener, window)?;
            let done = (listener * windows + window + 1) as f32;
            progress(DECODING_SHARE + (1.0 - DECODING_SHARE) * done / total);
        }
    }
    Ok(HeardSong { session, lyrics })
}

fn open_model(path: &Path) -> Result<Model, AlignError> {
    let model = Model::open(path, 1).map_err(model_error)?;
    if model.input_len() == MEL_WINDOW_LEN && model.output_len() == SCORE_FRAMES * (SYMBOLS + 1) {
        Ok(model)
    } else {
        Err(model_error("unexpected tensor sizes".into()))
    }
}

fn hear_window(
    session: &mut SongSession,
    model: &mut Model,
    listener: usize,
    window: usize,
) -> Result<(), AlignError> {
    if !session.read_window(window, model.input()) {
        return Err(AlignError::Audio);
    }
    let scores = model.run().map_err(model_error)?;
    if session.store_scores(listener, window, scores, SYMBOLS, true) {
        Ok(())
    } else {
        Err(model_error("scores were not accepted".into()))
    }
}

fn model_error(reason: String) -> AlignError {
    log::warn!(target: "lyric-align", "lyric alignment model failed: {reason}");
    AlignError::Model
}

impl HeardSong {
    /// 歌词比声音还长之类无法对齐的情况返回 None
    ///
    /// 普通话和粤语的歌词写法一样，两种读法都试，取更像的
    pub fn align(&self) -> Option<Alignment> {
        let read = |plan: &Plan| {
            let timing = self.session.align(&plan.lyrics())?;
            Some((plan.to_alignment(&timing), likelihood(&timing.confidence)))
        };
        let plan = &self.lyrics.0;
        let mandarin = read(plan);
        let cantonese = plan.cantonese.as_deref().and_then(read);
        likelier(mandarin, cantonese)
    }
}

/// 每行的可信度取对数再平均，越大越像。个别听不清的行不能左右结果，所以有下限
fn likelihood(confidence: &[f32]) -> f64 {
    const FAINTEST_LINE: f64 = 1e-3;
    let sum: f64 = confidence
        .iter()
        .map(|value| f64::from(*value).max(FAINTEST_LINE).ln())
        .sum();
    sum / confidence.len().max(1) as f64
}

/// 分不出时用前一种
fn likelier<T>(first: Option<(T, f64)>, second: Option<(T, f64)>) -> Option<T> {
    match (first, second) {
        (Some(first), Some(second)) if second.1 > first.1 => Some(second.0),
        (Some(first), _) => Some(first.0),
        (None, second) => second.map(|(value, _)| value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_likelier_reading_wins_and_ties_keep_the_first() {
        assert_eq!(likelier(Some(("a", 0.2)), Some(("b", 0.3))), Some("b"));
        assert_eq!(likelier(Some(("a", 0.3)), Some(("b", 0.3))), Some("a"));
        assert_eq!(likelier(None, Some(("b", 0.3))), Some("b"));
        assert_eq!(likelier::<&str>(None, None), None);
    }

    #[test]
    fn one_silent_line_does_not_decide_the_language() {
        assert!(likelihood(&[0.9, 0.9, 0.0]) > likelihood(&[0.05, 0.05, 0.05]));
    }

    #[test]
    fn all_files_are_needed() {
        let directory = tempfile::tempdir().unwrap();
        assert!(AlignFiles::installed(directory.path()).is_none());
    }
}
