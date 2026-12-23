//! 歌词逐字对齐：在后台听一遍正在播放的歌，给只有整行时间的歌词补上逐字时间
//!
//! 整首已经可读就直接听；还在边下边播时，听界面另外给的低音质地址，取不到再等缓存完整。
//! 电脑在省流时不另取，只等缓存。
//! 同一时刻只处理正在播放的这一首，换歌、换歌词或关掉页面时停下

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

use neri_neural::align::{
    AlignError, AlignFiles, Alignment, AlignmentStore, LyricLine, RecalibratedLyrics,
    StoredAlignment,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};
use tempfile::TempPath;
use tokio::sync::{watch, Notify};

use super::{audio_copy, blocking, metered, model_directory, NeuralState};
use crate::commands::player_cmd::{
    media_client, playing, wait_for_audio, CurrentAudio, MAX_SONG_MS,
};
use crate::state::AppState;
use neri_common::error::{AppError, AppResult};

/// 系统缓存目录下放对齐结果的子目录
pub(crate) const ALIGNMENT_CACHE_DIR: &str = "word_alignments";
/// 应用数据目录下记着用户给哪些歌词选了「重新校准」
pub(crate) const RECALIBRATED_FILE: &str = "recalibrated_lyrics.json";
const MAX_LINES: usize = 2_000;
/// 另取一份时最多试几个地址
const MAX_COPY_URLS: usize = 4;
/// 省流时隔这么久再看一次，换回普通网络就接着另取
const METERED_RECHECK: Duration = Duration::from_secs(15);

#[derive(Default)]
struct AlignmentRun {
    /// 这首歌的播放代际
    generation: u64,
    cancelled: Arc<AtomicBool>,
    /// 用户中途调了偏移，按旧偏移算的结果不能存
    outdated: AtomicBool,
    stopped: Notify,
    /// 界面给的低音质地址，按顺序试
    copy_urls: watch::Sender<Vec<String>>,
}

impl AlignmentRun {
    fn stop(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.stopped.notify_one();
    }

    /// 结果还能用。文件要被改写或删除时，播放器也会直接设 `cancelled`
    fn is_wanted(&self) -> bool {
        !self.cancelled.load(Ordering::Acquire) && !self.outdated.load(Ordering::Acquire)
    }

    /// 另取的那份音频。界面没给地址或者都取不到时一直等下去，由播放缓存那边先完成
    async fn copy(&self, client: impl Fn(&str) -> reqwest::Client) -> TempPath {
        let mut offered = self.copy_urls.subscribe();
        loop {
            let urls = offered.borrow_and_update().clone();
            for url in &urls {
                match audio_copy::fetch(&client(url), url).await {
                    Ok(path) => return path,
                    Err(error) => {
                        log::info!(target: "lyric-align", "low quality copy not fetched: {error}");
                    }
                }
            }
            if offered.changed().await.is_err() {
                std::future::pending::<()>().await;
            }
        }
    }
}

#[derive(Default)]
pub(super) struct AlignmentState {
    current: Arc<Mutex<Option<Arc<AlignmentRun>>>>,
    recalibrated: OnceLock<Arc<RecalibratedLyrics>>,
}

impl AlignmentState {
    /// 新的一次会停下上一次
    fn begin(&self, generation: u64) -> Arc<AlignmentRun> {
        let run = Arc::new(AlignmentRun {
            generation,
            ..AlignmentRun::default()
        });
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

    /// 这一次还作数时执行 `save`。停下、换新的一次、偏移作废都要拿同一把锁，
    /// 所以它们返回以后不会再有旧结果写进来
    async fn save_if_current(
        &self,
        run: &Arc<AlignmentRun>,
        save: impl FnOnce() + Send + 'static,
    ) -> AppResult<()> {
        let (current, run) = (Arc::clone(&self.current), Arc::clone(run));
        blocking(move || {
            let current = current.lock();
            let is_current = current
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &run));
            if is_current && run.is_wanted() {
                save();
            }
        })
        .await
    }

    /// 只有等着听 `generation` 这首歌的那一次才收
    fn offer(&self, generation: u64, mut urls: Vec<String>) {
        urls.truncate(MAX_COPY_URLS);
        if let Some(run) = self.current.lock().as_ref() {
            if run.generation == generation {
                run.copy_urls.send_replace(urls);
            }
        }
    }

    /// 正在算的结果不要再存
    fn outdate(&self) {
        if let Some(run) = self.current.lock().as_ref() {
            run.outdated.store(true, Ordering::Release);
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

/// 同一段录音得到同样的值；本地文件改过内容就算另一段。
/// 在线歌曲第一次边下边播，以后放缓存好的文件，两种情况要对得上
fn recording_key(audio: &CurrentAudio) -> String {
    let path = match audio {
        CurrentAudio::Entry(entry) => return format!("cache:{entry}"),
        CurrentAudio::File(path) => path,
    };
    match neri_playback::remote::published_entry_id(path) {
        Some(entry) => format!("cache:{entry}"),
        None => format!("file:{}:{}", path.display(), file_stamp(path)),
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
    /// 还没有整首可读的音频；界面此时可以给出低音质地址
    WaitingForAudio,
    /// 同上，但电脑在省流，只等播放缓存
    WaitingForCache,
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
    let run = neural.alignment.begin(request.generation);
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
            let listening = Listening {
                files,
                lines: &lines,
                run: &run,
                on_progress,
            };
            let ready = wait_for_audio(current.audio, &app, &state);
            let copy = run.copy(|url| media_client(&state, url));
            let alignment = match listening.hear(ready, copy).await? {
                Ok(Some(alignment)) => alignment,
                Ok(None) => return Ok(AlignOutcome::NoMatch),
                Err(error) => return Ok(error.into()),
            };
            let stored = StoredAlignment {
                alignment,
                lyric_offset_ms: request.lyric_offset_ms,
            };
            let (store, lines, saved) = (Arc::clone(&store), Arc::clone(&lines), stored.clone());
            neural
                .alignment
                .save_if_current(&run, move || store.write(&key, &lines, &saved))
                .await?;
            stored
        }
    };
    if native && request.recalibrate {
        let lines = Arc::clone(&lines);
        neural
            .alignment
            .save_if_current(&run, move || {
                if let Err(error) = recalibrated.set(&lines, true) {
                    log::warn!(target: "lyric-align", "recalibration was not remembered: {error}");
                }
            })
            .await?;
    }
    if !run.is_wanted() {
        return Ok(AlignOutcome::Stopped);
    }
    Ok(aligned(&stored, &lines))
}

type Heard = Result<Option<Alignment>, AlignError>;

/// 不省流时才返回，返回前请界面给出低音质地址
async fn ask_for_copy(
    is_metered: impl AsyncFn() -> bool,
    recheck: Duration,
    on_progress: &Channel<AlignProgress>,
) {
    let mut told = false;
    while is_metered().await {
        if !told {
            told = true;
            log::info!(target: "lyric-align", "metered network, waiting for the playback cache");
            let _ = on_progress.send(AlignProgress::WaitingForCache);
        }
        tokio::time::sleep(recheck).await;
    }
    let _ = on_progress.send(AlignProgress::WaitingForAudio);
}

struct Listening<'a> {
    files: AlignFiles,
    lines: &'a [LyricLine],
    run: &'a AlignmentRun,
    on_progress: Channel<AlignProgress>,
}

impl Listening<'_> {
    /// 播放的那份和另取的那份，哪份先整首可读就听哪份
    ///
    /// `ready` 给出 `None` 表示已经不放这首歌了
    async fn hear(
        &self,
        ready: impl Future<Output = AppResult<Option<PathBuf>>>,
        copy: impl Future<Output = TempPath>,
    ) -> AppResult<Heard> {
        let mut ready = pin!(ready);
        let copy = async {
            ask_for_copy(metered::is_metered, METERED_RECHECK, &self.on_progress).await;
            copy.await
        };
        let copy = tokio::select! {
            biased;
            () = self.run.stopped.notified() => return Ok(Err(AlignError::Cancelled)),
            path = &mut ready => return self.hear_playing(path?).await,
            copy = copy => copy,
        };
        match self.hear_file(&copy).await? {
            // 另取的这份读不了，正在播放的那份完整以后也许能读
            Err(AlignError::Audio) => drop(copy),
            heard => return Ok(heard),
        }
        let _ = self.on_progress.send(AlignProgress::WaitingForAudio);
        tokio::select! {
            () = self.run.stopped.notified() => Ok(Err(AlignError::Cancelled)),
            path = ready => self.hear_playing(path?).await,
        }
    }

    async fn hear_playing(&self, path: Option<PathBuf>) -> AppResult<Heard> {
        match path {
            Some(path) => self.hear_file(&path).await,
            None => Ok(Err(AlignError::Cancelled)),
        }
    }

    async fn hear_file(&self, path: &Path) -> AppResult<Heard> {
        let started = std::time::Instant::now();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let on_progress = self.on_progress.clone();
        let mut reported = 0;
        neri_playback::lyric_alignment::spawn_file_alignment(
            path,
            self.files.clone(),
            self.lines.to_vec(),
            Arc::clone(&self.run.cancelled),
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
}

/// 歌还没缓存完时，界面另外解析出同一份录音的低音质地址交过来
#[tauri::command]
pub fn offer_alignment_audio(generation: u64, urls: Vec<String>, neural: State<'_, NeuralState>) {
    neural.alignment.offer(generation, urls);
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
    let recalibrated = neural.alignment.recalibrated(&app)?;
    blocking(move || recalibrated.set(&lines, false))
        .await?
        .map_err(|error| AppError::Other(error.to_string()))
}

/// 显示原来的歌词时用户调了偏移，存下的结果是按旧偏移换上的，不能再用
#[tauri::command]
pub async fn forget_lyric_alignment(
    lines: Vec<LyricLine>,
    generation: u64,
    app: AppHandle,
    state: State<'_, AppState>,
    neural: State<'_, NeuralState>,
) -> AppResult<()> {
    neural.alignment.outdate();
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
    use std::sync::atomic::AtomicU64;

    #[test]
    fn a_new_run_stops_the_previous_one() {
        let state = AlignmentState::default();
        let first = state.begin(1);
        let second = state.begin(1);
        assert!(first.cancelled.load(Ordering::Acquire));
        assert!(!second.cancelled.load(Ordering::Acquire));
        state.stop();
        assert!(second.cancelled.load(Ordering::Acquire));
    }

    #[tokio::test]
    async fn stopping_before_the_wait_begins_is_not_missed() {
        let run = AlignmentRun::default();
        run.stop();
        tokio::time::timeout(Duration::from_secs(1), run.stopped.notified())
            .await
            .expect("the stop was remembered");
    }

    #[tokio::test]
    async fn only_the_current_run_may_save_its_result() {
        let state = AlignmentState::default();
        let saved = Arc::new(Mutex::new(Vec::new()));
        let save = |name: &'static str| {
            let saved = Arc::clone(&saved);
            move || saved.lock().push(name)
        };
        let first = state.begin(1);
        state.save_if_current(&first, save("first")).await.unwrap();
        let second = state.begin(1);
        state
            .save_if_current(&first, save("replaced"))
            .await
            .unwrap();
        state.outdate();
        state
            .save_if_current(&second, save("outdated"))
            .await
            .unwrap();
        let third = state.begin(1);
        state.stop();
        state
            .save_if_current(&third, save("stopped"))
            .await
            .unwrap();
        assert_eq!(*saved.lock(), ["first"]);
    }

    #[tokio::test]
    async fn only_addresses_for_the_same_song_are_tried() {
        let state = AlignmentState::default();
        let run = state.begin(7);
        state.offer(6, vec!["http://another.invalid/".into()]);
        assert!(run.copy_urls.borrow().is_empty());
        state.offer(7, vec!["http://a.invalid/".into(); MAX_COPY_URLS + 3]);
        assert_eq!(run.copy_urls.borrow().len(), MAX_COPY_URLS);
    }

    #[tokio::test]
    async fn addresses_that_fail_leave_the_wait_to_the_playback_cache() {
        let state = AlignmentState::default();
        let run = state.begin(7);
        let tried = AtomicU64::new(0);
        let copy = run.copy(|_| {
            tried.fetch_add(1, Ordering::Relaxed);
            reqwest::Client::builder().no_proxy().build().unwrap()
        });
        // 端口 0 连不上，立刻失败
        state.offer(7, vec!["http://127.0.0.1:0/".into(); 2]);
        let waited = tokio::time::timeout(Duration::from_millis(500), copy).await;
        assert!(waited.is_err());
        assert_eq!(tried.load(Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn a_copy_is_only_asked_for_off_metered_networks() {
        let stages = Arc::new(Mutex::new(Vec::new()));
        let channel = Channel::new({
            let stages = Arc::clone(&stages);
            move |body| {
                stages.lock().push(body.deserialize::<serde_json::Value>()?);
                Ok(())
            }
        });
        let checks = AtomicU64::new(0);
        // 前两次在省流，第三次换回了普通网络
        let is_metered = async || checks.fetch_add(1, Ordering::Relaxed) < 2;
        ask_for_copy(is_metered, Duration::from_millis(1), &channel).await;
        assert_eq!(checks.load(Ordering::Relaxed), 3);
        assert_eq!(
            *stages.lock(),
            [
                serde_json::json!({ "stage": "waitingForCache" }),
                serde_json::json!({ "stage": "waitingForAudio" }),
            ]
        );
    }

    #[test]
    fn a_streamed_song_and_its_cached_file_are_the_same_recording() {
        let (entry, content) = ("ab".repeat(32), "cd".repeat(32));
        let cached = std::path::PathBuf::from(format!("/cache/ab/{entry}.Xy12.{content}.audio"));
        assert_eq!(
            recording_key(&CurrentAudio::File(cached)),
            recording_key(&CurrentAudio::Entry(entry))
        );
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
