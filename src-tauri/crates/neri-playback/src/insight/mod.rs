//! 本地音乐情绪分析（对齐 Android `core/player/audio/analysis`）：整首解码一遍，
//! 由曲内动态、音色、和声、起音与歌词词义得出情绪和速度。全程离线，不碰数据库和网络

mod decimate;
mod features;
mod lexicon;
mod mood;
mod network;
mod tempo;
mod tonality;
mod weights;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;

use neri_model::insight::MoodShare;

use crate::decoder::AudioDecoder;
use features::{FeatureExtractor, TrackFeatures};

pub const CANCELLED: &str = "mood analysis cancelled";

/// 再长就不是一首歌，而是播客、有声书或串烧
const MAX_SECONDS: u64 = 900;
/// 约 18 秒；太短的片段（试听、提示音）谈不上情绪
const MIN_CELLS: usize = 48;
/// 每解出这么多帧交给特征提取一次，并检查一次取消
const BLOCK_FRAMES: usize = 4_096;
const TITLE_WEIGHT: f32 = 0.5;

#[derive(Debug, Clone, PartialEq)]
pub struct LocalMood {
    /// 为空表示听完整首也判断不出来（太短、太长、没有声音，或只是恒定的音调与噪声）
    pub moods: Vec<MoodShare>,
    pub bpm: Option<u32>,
    /// 实际解出的时长
    pub audio_ms: u64,
}

/// 在独立线程上分析一个本地文件，结束后把结论交给 `done`。
///
/// 删除或改写文件前会先停下它，与响度扫描相同；线程起不来时返回错误，`done` 不会被调用
pub fn spawn_file_analysis(
    path: &Path,
    title: String,
    lyrics: Vec<String>,
    cancel: Arc<AtomicBool>,
    done: impl FnOnce(Result<LocalMood, String>) + Send + 'static,
) -> Result<(), String> {
    let source = path.to_path_buf();
    let stop = Arc::clone(&cancel);
    let handle = thread::Builder::new()
        .name("mood-analysis".into())
        .spawn(move || {
            neri_neural::priority::lower_current_thread();
            done(analyze_file(&source, &title, &lyrics, &stop));
        })
        .map_err(|error| error.to_string())?;
    crate::player::register_file_scan(&path.to_string_lossy(), cancel, handle);
    Ok(())
}

/// 整首解码并分析；`lyrics` 是逐行歌词原文，没有歌词时传空
pub fn analyze_file(
    path: &Path,
    title: &str,
    lyrics: &[String],
    cancel: &AtomicBool,
) -> Result<LocalMood, String> {
    analyze(
        crate::player::open_file_decoder(path)?,
        title,
        lyrics,
        cancel,
    )
}

fn analyze(
    mut decoder: Box<dyn AudioDecoder>,
    title: &str,
    lyrics: &[String],
    cancel: &AtomicBool,
) -> Result<LocalMood, String> {
    let channels = usize::from(decoder.channels()).max(1);
    let rate = decoder.sample_rate();
    if rate == 0 {
        return Err("audio has no sample rate".into());
    }
    let mut extractor = FeatureExtractor::new(rate);
    let mut mid = Vec::with_capacity(BLOCK_FRAMES);
    let mut side = Vec::with_capacity(BLOCK_FRAMES);
    let mut frames = 0u64;
    let mut ended = false;
    while !ended {
        if cancel.load(Ordering::Acquire) {
            return Err(CANCELLED.into());
        }
        mid.clear();
        side.clear();
        while mid.len() < BLOCK_FRAMES {
            let Some((left, right)) = next_pair(&mut decoder, channels) else {
                ended = true;
                break;
            };
            mid.push((left + right) * 0.5);
            side.push((left - right) * 0.5);
        }
        frames += mid.len() as u64;
        if frames > MAX_SECONDS * u64::from(rate) {
            return Ok(LocalMood {
                moods: Vec::new(),
                bpm: None,
                audio_ms: frames * 1_000 / u64::from(rate),
            });
        }
        extractor.push(&mut mid, &mut side);
    }
    if frames == 0 {
        return Err("audio could not be decoded".into());
    }
    let (moods, bpm) = conclude(&extractor.finish(), title, lyrics);
    Ok(LocalMood {
        moods,
        bpm,
        audio_ms: frames * 1_000 / u64::from(rate),
    })
}

/// 取前两个声道；单声道复制成两份
pub(crate) fn next_pair(
    samples: &mut dyn Iterator<Item = f32>,
    channels: usize,
) -> Option<(f32, f32)> {
    let left = samples.next()?;
    if channels == 1 {
        return Some((left, left));
    }
    let right = samples.next()?;
    for _ in 2..channels {
        samples.next()?;
    }
    Some((left, right))
}

fn conclude(
    features: &TrackFeatures,
    title: &str,
    lyrics: &[String],
) -> (Vec<MoodShare>, Option<u32>) {
    if features.cells() < MIN_CELLS {
        return (Vec::new(), None);
    }
    let Some(cues) = network::read_cues(features) else {
        return (Vec::new(), None);
    };
    // 只有歌词缺失时才借用歌名，括号里的版本说明不参与判断
    let evidence = if lyrics.iter().any(|line| !line.trim().is_empty()) {
        lexicon::evidence(lyrics)
    } else {
        let mut fallback = lexicon::evidence(&[without_title_notes(title)]);
        for weight in fallback.values_mut() {
            *weight *= TITLE_WEIGHT;
        }
        fallback
    };
    (mood::classify(&cues, &evidence), cues.bpm)
}

// 闭合时才删掉配对的备注，嵌套版本名和缺右括号的歌名都能保留正文
fn without_title_notes(title: &str) -> String {
    let mut name = String::with_capacity(title.len());
    let mut notes = Vec::<(char, usize)>::new();
    for ch in title.chars() {
        if let Some((_, start)) = notes.pop_if(|(end, _)| *end == ch) {
            name.truncate(start);
            name.push(' ');
            continue;
        }
        match ch {
            '(' => notes.push((')', name.len())),
            '（' => notes.push(('）', name.len())),
            '[' => notes.push((']', name.len())),
            '【' => notes.push(('】', name.len())),
            _ => {}
        }
        name.push(ch);
    }
    name
}

#[cfg(test)]
mod tests;
