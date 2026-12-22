//! 歌词逐字对齐：等正在播放的歌整首可读，在后台听一遍，给只有整行时间的歌词补上逐字时间
//!
//! 同一时刻只处理正在播放的这一首，换歌、换歌词或关掉页面时停下

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::UNIX_EPOCH;

use neri_neural::align::{
    AlignError, AlignFiles, Alignment, AlignmentStore, LyricLine, RecalibratedLyrics,
    StoredAlignment,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};
use tokio::sync::Notify;

use super::{blocking, model_directory, NeuralState};
use crate::commands::player_cmd::{playing, wait_for_audio, CurrentAudio, MAX_SONG_MS};
use crate::state::AppState;
use neri_common::error::{AppError, AppResult};

/// 系统缓存目录下放对齐结果的子目录
pub(crate) const ALIGNMENT_CACHE_DIR: &str = "word_alignments";
/// 应用数据目录下记着用户给哪些歌词选了「重新校准」
pub(crate) const RECALIBRATED_FILE: &str = "recalibrated_lyrics.json";
const MAX_LINES: usize = 2_000;

#[derive(Default)]
struct AlignmentRun {
    cancelled: Arc<AtomicBool>,
    stopped: Notify,
}

impl AlignmentRun {
    fn stop(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.stopped.notify_one();
    }
}

#[derive(Default)]
pub(super) struct AlignmentState {
    current: Mutex<Option<Arc<AlignmentRun>>>,
    recalibrated: OnceLock<Arc<RecalibratedLyrics>>,
}

impl AlignmentState {
    /// 新的一次会停下上一次
    fn begin(&self) -> Arc<AlignmentRun> {
        let run = Arc::new(AlignmentRun::default());
        if let Some(previous) = self.current.lock().replace(Arc::clone(&run)) {
            previous.stop();
        }
        run
    }

    pub(super) fn stop(&self) {
        if let Some(run) = self.current.lock().take() {
            run.stop();
        }
    }

    fn recalibrated(&self, app: &AppHandle) -> AppResult<Arc<RecalibratedLyrics>> {
        let directory = app
            .path()
            .app_data_dir()
            .map_err(|error| AppError::Other(error.to_string()))?;
        let lyrics = self
            .recalibrated
            .get_or_init(|| Arc::new(RecalibratedLyrics::open(directory.join(RECALIBRATED_FILE))));
        Ok(Arc::clone(lyrics))
    }
}

fn alignment_store(app: &AppHandle) -> AppResult<AlignmentStore> {
    let directory = app
        .path()
        .app_cache_dir()
        .map_err(|error| AppError::Other(error.to_string()))?;
    Ok(AlignmentStore::new(directory.join(ALIGNMENT_CACHE_DIR)))
}

/// 同一段录音得到同样的值；本地文件改过内容就算另一段
fn recording_key(audio: &CurrentAudio) -> String {
    match audio {
        CurrentAudio::Entry(entry) => format!("cache:{entry}"),
        CurrentAudio::File(path) => format!("file:{}:{}", path.display(), file_stamp(path)),
    }
}

fn file_stamp(path: &Path) -> String {
    let Ok(metadata) = std::fs::metadata(path) else {
        return String::new();
    };
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |elapsed| elapsed.as_millis());
    format!("{}:{modified}", metadata.len())
}

fn has_word_times(lines: &[LyricLine]) -> bool {
    lines
        .iter()
        .flat_map(|line| &line.words)
        .any(|word| word.duration_ms > 0 && !word.text.trim().is_empty())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlignRequest {
    /// 界面上显示的歌词，制作信息已经去掉
    lines: Vec<LyricLine>,
    /// 这首歌的播放代际：取歌词期间可能已经换歌，不能拿别的音频来对
    generation: u64,
    /// 这首歌现在的歌词偏移，大于零表示歌词提前
    lyric_offset_ms: i64,
    /// 用户选了「按歌声重新校准」，自带逐字时间的歌词也换掉
    #[serde(default)]
    recalibrate: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "stage", content = "progress", rename_all = "camelCase")]
pub enum AlignProgress {
    /// 等整首歌缓存完
    WaitingForAudio,
    /// 0 到 1
    Listening(f32),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AlignOutcome {
    Aligned {
        lines: Vec<LyricLine>,
        trusted_lines: usize,
        total_lines: usize,
    },
    /// 歌词自带逐字时间，保持原样
    NativeTimes,
    /// 歌词和声音对不上
    NoMatch,
    /// 没有认得出读音的歌词
    UnsupportedLyrics,
    /// 音频读不了，或者长得不像一首歌
    AudioFailed,
    NotInstalled,
    ModelFailed,
    /// 换歌、换歌词或关掉页面，没有做完
    Stopped,
}

impl From<AlignError> for AlignOutcome {
    fn from(error: AlignError) -> Self {
        match error {
            AlignError::Cancelled => Self::Stopped,
            AlignError::Audio => Self::AudioFailed,
            AlignError::UnsupportedLyrics => Self::UnsupportedLyrics,
            AlignError::Model => Self::ModelFailed,
        }
    }
}

fn aligned(stored: &StoredAlignment, lines: &[LyricLine]) -> AlignOutcome {
    AlignOutcome::Aligned {
        lines: stored.alignment.apply(lines, stored.lyric_offset_ms),
        trusted_lines: stored.alignment.trusted_lines(),
        total_lines: stored.alignment.total_lines(),
    }
}

/// 给正在播放的歌对齐歌词；做过的直接用存下的结果
#[tauri::command]
pub async fn align_lyrics(
    request: AlignRequest,
    on_progress: Channel<AlignProgress>,
    app: AppHandle,
    state: State<'_, AppState>,
    neural: State<'_, NeuralState>,
) -> AppResult<AlignOutcome> {
    let run = neural.alignment.begin();
    let recalibrated = neural.alignment.recalibrated(&app)?;
    let lines = Arc::new(request.lines);
    if lines.is_empty() || lines.len() > MAX_LINES {
        return Ok(AlignOutcome::UnsupportedLyrics);
    }
    let native = has_word_times(&lines);
    if native && !request.recalibrate && !recalibrated.contains(&lines) {
        return Ok(AlignOutcome::NativeTimes);
    }
    let Some(current) = playing(&state)
        .await?
        .filter(|current| current.generation == request.generation)
    else {
        return Ok(AlignOutcome::Stopped);
    };
    if current.duration_ms > MAX_SONG_MS {
        return Ok(AlignOutcome::AudioFailed);
    }

    let store = Arc::new(alignment_store(&app)?);
    let audio = current.audio.clone();
    let directory = model_directory(&app)?;
    let (key, known, files) = blocking({
        let (store, lines) = (Arc::clone(&store), Arc::clone(&lines));
        move || {
            let key = recording_key(&audio);
            let known = store.read(&key, &lines);
            (key, known, AlignFiles::installed(&directory))
        }
    })
    .await?;
    let stored = match known {
        Some(stored) => stored,
        None => {
            let Some(files) = files else {
                return Ok(AlignOutcome::NotInstalled);
            };
            let _ = on_progress.send(AlignProgress::WaitingForAudio);
            let path = tokio::select! {
                path = wait_for_audio(current.audio, &app, &state) => path?,
                () = run.stopped.notified() => return Ok(AlignOutcome::Stopped),
            };
            let Some(path) = path else {
                return Ok(AlignOutcome::Stopped);
            };
            let alignment = match listen_to(&path, files, &lines, &run, on_progress).await? {
                Ok(Some(alignment)) => alignment,
                Ok(None) => return Ok(AlignOutcome::NoMatch),
                Err(error) => return Ok(error.into()),
            };
            let stored = StoredAlignment {
                alignment,
                lyric_offset_ms: request.lyric_offset_ms,
            };
            let (store, lines, saved) = (Arc::clone(&store), Arc::clone(&lines), stored.clone());
            blocking(move || store.write(&key, &lines, &saved)).await?;
            stored
        }
    };
    if native && request.recalibrate {
        remember(recalibrated, &lines, true).await?;
    }
    Ok(aligned(&stored, &lines))
}

async fn listen_to(
    path: &Path,
    files: AlignFiles,
    lines: &[LyricLine],
    run: &AlignmentRun,
    on_progress: Channel<AlignProgress>,
) -> AppResult<Result<Option<Alignment>, AlignError>> {
    let started = std::time::Instant::now();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let mut reported = 0;
    neri_playback::lyric_alignment::spawn_file_alignment(
        path,
        files,
        lines.to_vec(),
        Arc::clone(&run.cancelled),
        move |progress| {
            // 一首歌只要一两秒，百分之五报一次就够了
            let step = (progress * 20.0) as u32;
            if step > reported {
                reported = step;
                let _ = on_progress.send(AlignProgress::Listening(progress));
            }
        },
        move |result| {
            let _ = sender.send(result);
        },
    )
    .map_err(AppError::Audio)?;
    let result = receiver
        .await
        .map_err(|error| AppError::Audio(error.to_string()))?;
    match &result {
        Ok(alignment) => log::info!(
            target: "lyric-align",
            "song aligned trusted={} of {} elapsed_ms={}",
            alignment.as_ref().map_or(0, Alignment::trusted_lines),
            alignment.as_ref().map_or(0, Alignment::total_lines),
            started.elapsed().as_millis(),
        ),
        Err(error) => log::info!(target: "lyric-align", "song not aligned: {error:?}"),
    }
    Ok(result)
}

async fn remember(
    recalibrated: Arc<RecalibratedLyrics>,
    lines: &Arc<Vec<LyricLine>>,
    enabled: bool,
) -> AppResult<()> {
    let lines = Arc::clone(lines);
    blocking(move || recalibrated.set(&lines, enabled))
        .await?
        .map_err(|error| AppError::Other(error.to_string()))
}

/// 换歌、换歌词、关掉页面或关掉功能时调用
#[tauri::command]
pub fn stop_lyric_alignment(neural: State<'_, NeuralState>) {
    neural.alignment.stop();
}

/// 把「重新校准」过的歌词换回自带的逐字时间
#[tauri::command]
pub async fn restore_lyric_times(
    lines: Vec<LyricLine>,
    app: AppHandle,
    neural: State<'_, NeuralState>,
) -> AppResult<()> {
    neural.alignment.stop();
    remember(
        neural.alignment.recalibrated(&app)?,
        &Arc::new(lines),
        false,
    )
    .await
}

/// 显示原来的歌词时用户调了偏移，存下的结果是按旧偏移换上的，不能再用
#[tauri::command]
pub async fn forget_lyric_alignment(
    lines: Vec<LyricLine>,
    generation: u64,
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<()> {
    let Some(current) = playing(&state)
        .await?
        .filter(|current| current.generation == generation)
    else {
        return Ok(());
    };
    let store = alignment_store(&app)?;
    blocking(move || store.forget(&recording_key(&current.audio), &lines)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_run_stops_the_previous_one() {
        let state = AlignmentState::default();
        let first = state.begin();
        let second = state.begin();
        assert!(first.cancelled.load(Ordering::Acquire));
        assert!(!second.cancelled.load(Ordering::Acquire));
        state.stop();
        assert!(second.cancelled.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn stopping_before_the_wait_begins_is_not_missed() {
        let run = AlignmentRun::default();
        run.stop();
        tokio::time::timeout(std::time::Duration::from_secs(1), run.stopped.notified())
            .await
            .expect("the stop was remembered");
    }

    #[test]
    fn an_edited_file_is_another_recording() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("song.flac");
        std::fs::write(&path, b"one").unwrap();
        let before = recording_key(&CurrentAudio::File(path.clone()));
        assert_eq!(before, recording_key(&CurrentAudio::File(path.clone())));
        std::fs::write(&path, b"longer").unwrap();
        assert_ne!(before, recording_key(&CurrentAudio::File(path)));
        assert_ne!(
            recording_key(&CurrentAudio::Entry("a".into())),
            recording_key(&CurrentAudio::Entry("b".into()))
        );
    }

    #[test]
    fn messages_use_the_shape_the_interface_reads() {
        let json = |value: AlignOutcome| serde_json::to_value(value).unwrap();
        assert_eq!(
            json(AlignError::Audio.into()),
            serde_json::json!({ "status": "audioFailed" })
        );
        assert_eq!(
            json(AlignOutcome::Aligned {
                lines: Vec::new(),
                trusted_lines: 3,
                total_lines: 4
            }),
            serde_json::json!({ "status": "aligned", "lines": [], "trustedLines": 3, "totalLines": 4 })
        );
        assert_eq!(
            serde_json::to_value(AlignProgress::Listening(0.5)).unwrap(),
            serde_json::json!({ "stage": "listening", "progress": 0.5 })
        );
        assert_eq!(
            serde_json::to_value(AlignProgress::WaitingForAudio).unwrap(),
            serde_json::json!({ "stage": "waitingForAudio" })
        );
    }
}
