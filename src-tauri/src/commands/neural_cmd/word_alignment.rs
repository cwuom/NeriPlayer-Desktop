//! 歌词逐字对齐：在后台听一遍正在播放的歌，给只有整行时间的歌词补上逐字时间
//!
//! 整首已经可读就直接听；还在边下边播时，听界面另外给的低音质地址，取不到再等缓存完整。
//! 电脑在省流时不另取，只等缓存。歌词读不出来的歌，在找音频之前就认出来。
//! 同一时刻只处理正在播放的这一首，换歌、换歌词或关掉页面时停下

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

use neri_neural::align::{
    AlignError, AlignFiles, Alignment, AlignmentStore, LyricLine, ReadableLyrics,
    RecalibratedLyrics, StoredAlignment,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};
use tempfile::TempPath;
use tokio::sync::{watch, Notify};

use super::metered::{self, Meter};
use super::{audio_copy, blocking, model_directory, NeuralState};
use crate::commands::player_cmd::{
    media_client, playing, wait_for_audio, CurrentAudio, Playing, MAX_SONG_MS,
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
/// 一首歌最多取几次。地址会过期，每次都请界面重新找
const COPY_ATTEMPTS: u32 = 3;

/// 另取一份时隔多久再试
#[derive(Clone, Copy)]
struct CopyPace {
    /// 省流时隔这么久再看一次，换回普通网络就接着取
    metered: Duration,
    /// 正在下载时隔这么久看一次是不是换到了计费网络
    fetching: Duration,
    /// 没取到，隔这么久再来一次
    failed: Duration,
}

const COPY_PACE: CopyPace = CopyPace {
    metered: Duration::from_secs(15),
    fetching: Duration::from_secs(2),
    failed: Duration::from_secs(30),
};

/// 界面找到的低音质地址，按顺序试。空的表示这首歌没有，`None` 表示这次没查到
type CopyUrls = Option<Vec<String>>;

#[derive(Default)]
struct AlignmentRun {
    /// 这首歌的播放代际
    generation: u64,
    cancelled: Arc<AtomicBool>,
    stopped: Notify,
    copy_urls: watch::Sender<CopyUrls>,
}

impl AlignmentRun {
    fn stop(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.stopped.notify_one();
    }

    /// 结果还能用。文件要被改写或删除时，播放器也会直接设 `cancelled`
    fn is_wanted(&self) -> bool {
        !self.cancelled.load(Ordering::Acquire)
    }

    /// 不省流时请界面找低音质地址，等它答复
    async fn ask_for_urls<F: AsyncFn() -> Option<bool>>(
        &self,
        meter: &mut Meter<F>,
        recheck: Duration,
        on_progress: &Channel<AlignProgress>,
    ) -> CopyUrls {
        let mut offered = self.copy_urls.subscribe();
        loop {
            if meter.is_metered().await {
                log::info!(target: "lyric-align", "metered network, waiting for the playback cache");
                let _ = on_progress.send(AlignProgress::Metered);
                loop {
                    tokio::time::sleep(recheck).await;
                    if !meter.is_metered().await {
                        break;
                    }
                }
            }
            offered.mark_unchanged();
            let _ = on_progress.send(AlignProgress::NeedsCopy);
            offered.changed().await.ok()?;
            let urls = offered.borrow_and_update().clone();
            // 找地址的工夫可能换了网络
            if !meter.is_metered().await {
                return urls;
            }
        }
    }

    /// 另取的那份音频；这首歌没有低音质，或者几次都取不到时为空
    async fn copy(
        &self,
        is_metered: impl AsyncFn() -> Option<bool>,
        pace: CopyPace,
        client: impl Fn(&str) -> reqwest::Client,
        on_progress: &Channel<AlignProgress>,
    ) -> Option<TempPath> {
        let mut meter = Meter::new(is_metered);
        let mut budget = audio_copy::MAX_BYTES;
        for attempt in 0..COPY_ATTEMPTS {
            if attempt > 0 {
                tokio::time::sleep(pace.failed).await;
            }
            let urls = self
                .ask_for_urls(&mut meter, pace.metered, on_progress)
                .await;
            if urls.as_ref().is_some_and(Vec::is_empty) {
                return None;
            }
            for (tried, url) in urls.iter().flatten().enumerate() {
                // 上一个可能就是换了网络才断的
                if tried > 0 && meter.is_metered().await {
                    break;
                }
                let client = client(url);
                let fetched = tokio::select! {
                    fetched = audio_copy::fetch(&client, url, &mut budget) => fetched,
                    () = meter.until_metered(pace.fetching) => break,
                };
                match fetched {
                    Ok(path) => return Some(path),
                    Err(error) => {
                        log::info!(target: "lyric-align", "low quality copy not fetched: {error}");
                    }
                }
            }
        }
        None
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

    /// 只停正在听 `generation` 这首歌的那一次
    fn stop_song(&self, generation: u64) {
        let mut current = self.current.lock();
        if let Some(run) = current.take_if(|run| run.generation == generation) {
            run.stop();
        }
    }

    /// 这一次还作数时执行 `save`。停下、换新的一次都要拿同一把锁，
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
    fn offer(&self, generation: u64, mut urls: CopyUrls) {
        if let Some(urls) = &mut urls {
            urls.truncate(MAX_COPY_URLS);
        }
        if let Some(run) = self.current.lock().as_ref() {
            if run.generation == generation {
                run.copy_urls.send_replace(urls);
            }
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

/// 界面知道的、用来认出以前结果的信息
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SongIdentity {
    /// 哪个平台的哪份录音，与音质无关；认不出时为空
    recording: Option<String>,
    /// 歌词偏移里，默认的那部分来自哪个歌词来源
    offset_source: Option<String>,
}

impl SongIdentity {
    /// 同一段录音得到同样的值；本地文件改过内容就算另一段，认不出时为空，不能存。
    /// 在线歌曲第一次边下边播，以后放缓存好的文件，还可能换音质，几种情况要对得上。
    /// 结果里记着第一次换上时的偏移，歌词换了来源，默认偏移也跟着变，要分开存
    fn key(&self, audio: &CurrentAudio) -> Option<String> {
        let entry = match audio {
            CurrentAudio::Entry(entry) => Some(entry.clone()),
            CurrentAudio::Stream(_) => None,
            CurrentAudio::File(path) => match neri_playback::remote::published_entry_id(path) {
                Some(entry) => Some(entry.to_owned()),
                None => return Some(self.with_offset(&file_key(path))),
            },
        };
        let recording = match &self.recording {
            Some(recording) => format!("song:{recording}"),
            None => format!("cache:{}", entry?),
        };
        Some(self.with_offset(&recording))
    }

    fn with_offset(&self, recording: &str) -> String {
        let source = self.offset_source.as_deref().unwrap_or_default();
        format!("{recording}\n{source}")
    }
}

fn file_key(path: &Path) -> String {
    format!("file:{}:{}", path.display(), file_stamp(path))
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
    song: SongIdentity,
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
    /// 还没有整首可读的音频，请界面找一次低音质地址
    NeedsCopy,
    /// 只能等播放的那份缓存完
    WaitingForCache,
    /// 同上，因为电脑在省流
    Metered,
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
    let (audio, duration_ms) = (current.audio.clone(), current.duration_ms);
    let directory = model_directory(&app)?;
    let (key, prepared) = blocking({
        let (store, lines) = (Arc::clone(&store), Arc::clone(&lines));
        move || {
            let key = request.song.key(&audio);
            let known = key
                .as_ref()
                .and_then(|key| store.read(key, &lines, duration_ms));
            let prepared = match known {
                Some(stored) => Ok(Prepared::Known(stored)),
                None => prepare(&directory, &lines),
            };
            (key, prepared)
        }
    })
    .await?;
    let stored = match prepared {
        Err(outcome) => return Ok(outcome),
        Ok(Prepared::Known(stored)) => stored,
        Ok(Prepared::Listen(files, lyrics)) => {
            let listening = Listening {
                files,
                lyrics,
                playing: &current,
                run: &run,
                on_progress: on_progress.clone(),
            };
            let ready = wait_for_audio(current.audio.clone(), &app, &state);
            let copy = run.copy(
                metered::is_metered,
                COPY_PACE,
                |url| media_client(&state, url),
                &on_progress,
            );
            let alignment = match listening.hear(ready, copy).await? {
                Ok(Some(alignment)) => alignment,
                Ok(None) => return Ok(AlignOutcome::NoMatch),
                Err(error) => return Ok(error.into()),
            };
            let stored = StoredAlignment {
                alignment,
                lyric_offset_ms: request.lyric_offset_ms,
                duration_ms,
            };
            if let Some(key) = key {
                let (lines, saved) = (Arc::clone(&lines), stored.clone());
                neural
                    .alignment
                    .save_if_current(&run, move || store.write(&key, &lines, &saved))
                    .await?;
            }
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

enum Prepared {
    Known(StoredAlignment),
    Listen(AlignFiles, ReadableLyrics),
}

/// 模型、运行库和歌词都没问题才值得去找音频
fn prepare(directory: &Path, lines: &[LyricLine]) -> Result<Prepared, AlignOutcome> {
    let files = AlignFiles::installed(directory).ok_or(AlignOutcome::NotInstalled)?;
    neri_neural::runtime::ensure_available().map_err(|_| AlignOutcome::ModelFailed)?;
    let lyrics = ReadableLyrics::new(&files, lines)?;
    Ok(Prepared::Listen(files, lyrics))
}

type Heard = Result<Option<Alignment>, AlignError>;

struct Listening<'a> {
    files: AlignFiles,
    lyrics: ReadableLyrics,
    playing: &'a Playing,
    run: &'a AlignmentRun,
    on_progress: Channel<AlignProgress>,
}

impl Listening<'_> {
    /// 播放的那份和另取的那份，哪份先整首可读就听哪份
    ///
    /// `ready` 给出 `None` 表示已经不放这首歌了，`copy` 给出 `None` 表示取不到
    async fn hear(
        &self,
        ready: impl Future<Output = AppResult<Option<PathBuf>>>,
        copy: impl Future<Output = Option<TempPath>>,
    ) -> AppResult<Heard> {
        let mut ready = pin!(ready);
        let copy = tokio::select! {
            biased;
            () = self.run.stopped.notified() => return Ok(Err(AlignError::Cancelled)),
            path = &mut ready => return self.hear_playing(path?).await,
            copy = copy => copy,
        };
        if let Some(copy) = copy {
            match self.hear_file(&copy, self.playing.duration_ms).await? {
                // 另取的这份读不了，或者不是同一段录音，正在播放的那份完整以后也许能读
                Err(AlignError::Audio) => {}
                heard => return Ok(heard),
            }
        }
        if matches!(self.playing.audio, CurrentAudio::Stream(_)) {
            return Ok(Err(AlignError::Audio));
        }
        let _ = self.on_progress.send(AlignProgress::WaitingForCache);
        tokio::select! {
            () = self.run.stopped.notified() => Ok(Err(AlignError::Cancelled)),
            path = ready => self.hear_playing(path?).await,
        }
    }

    async fn hear_playing(&self, path: Option<PathBuf>) -> AppResult<Heard> {
        match path {
            Some(path) => self.hear_file(&path, 0).await,
            None => Ok(Err(AlignError::Cancelled)),
        }
    }

    async fn hear_file(&self, path: &Path, expected_ms: u64) -> AppResult<Heard> {
        let started = std::time::Instant::now();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let on_progress = self.on_progress.clone();
        let mut reported = 0;
        neri_playback::lyric_alignment::spawn_file_alignment(
            path,
            expected_ms,
            self.files.clone(),
            self.lyrics.clone(),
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

/// 界面答复 [`AlignProgress::NeedsCopy`]：同一份录音的低音质地址
#[tauri::command]
pub fn offer_alignment_audio(generation: u64, urls: CopyUrls, neural: State<'_, NeuralState>) {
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

/// 主窗口释放后没有界面在等结果
pub(crate) fn stop_alignment(app: &AppHandle) {
    app.state::<NeuralState>().alignment.stop();
}

/// 显示原来的歌词时用户调了偏移，存下的和正在算的都是按旧偏移换上的，不能再用
#[tauri::command]
pub async fn forget_lyric_alignment(
    lines: Vec<LyricLine>,
    song: SongIdentity,
    generation: u64,
    app: AppHandle,
    state: State<'_, AppState>,
    neural: State<'_, NeuralState>,
) -> AppResult<()> {
    neural.alignment.stop_song(generation);
    let Some(current) = playing(&state)
        .await?
        .filter(|current| current.generation == generation)
    else {
        return Ok(());
    };
    let store = alignment_store(&app)?;
    blocking(move || {
        if let Some(key) = song.key(&current.audio) {
            store.forget(&key, &lines);
        }
    })
    .await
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

    #[test]
    fn forgetting_another_song_does_not_stop_this_one() {
        let state = AlignmentState::default();
        let run = state.begin(2);
        state.stop_song(1);
        assert!(!run.cancelled.load(Ordering::Acquire));
        state.stop_song(2);
        assert!(run.cancelled.load(Ordering::Acquire));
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
        let third = state.begin(1);
        state.stop();
        state
            .save_if_current(&second, save("replaced"))
            .await
            .unwrap();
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
        state.offer(6, Some(vec!["http://another.invalid/".into()]));
        assert!(run.copy_urls.borrow().is_none());
        state.offer(7, Some(vec!["http://a.invalid/".into(); MAX_COPY_URLS + 3]));
        let offered = run.copy_urls.borrow().clone();
        assert_eq!(offered.unwrap().len(), MAX_COPY_URLS);
    }

    /// 端口 0 连不上，立刻失败
    const UNREACHABLE: &str = "http://127.0.0.1:0/";
    const FAST: CopyPace = CopyPace {
        metered: Duration::from_millis(1),
        fetching: Duration::from_secs(5),
        failed: Duration::from_millis(1),
    };

    struct Copying {
        stages: Vec<serde_json::Value>,
        tried: u64,
        copy: Option<TempPath>,
    }

    /// 每次请界面找地址时用 `answers` 里的下一个答复
    async fn copy_with(
        answers: Vec<CopyUrls>,
        is_metered: impl AsyncFn() -> Option<bool>,
    ) -> Copying {
        copy_at(FAST, answers, is_metered).await
    }

    async fn copy_at(
        pace: CopyPace,
        answers: Vec<CopyUrls>,
        is_metered: impl AsyncFn() -> Option<bool>,
    ) -> Copying {
        let state = Arc::new(AlignmentState::default());
        let run = state.begin(7);
        let stages = Arc::new(Mutex::new(Vec::new()));
        let answers = Mutex::new(answers.into_iter());
        let channel = Channel::new({
            let stages = Arc::clone(&stages);
            move |body| {
                let stage = body.deserialize::<serde_json::Value>()?;
                if stage["stage"] == "needsCopy" {
                    state.offer(7, answers.lock().next().expect("asked too often"));
                }
                stages.lock().push(stage["stage"].clone());
                Ok(())
            }
        });
        let tried = AtomicU64::new(0);
        let client = |_: &str| {
            tried.fetch_add(1, Ordering::Relaxed);
            reqwest::Client::builder().no_proxy().build().unwrap()
        };
        let copy = run.copy(is_metered, pace, client, &channel);
        let copy = tokio::time::timeout(Duration::from_secs(20), copy)
            .await
            .expect("the copy gave up");
        let stages = stages.lock().clone();
        Copying {
            stages,
            tried: tried.into_inner(),
            copy,
        }
    }

    #[tokio::test]
    async fn addresses_that_fail_are_looked_up_again_a_few_times() {
        let two = || Some(vec![UNREACHABLE.to_owned(); 2]);
        let copying = copy_with(vec![two(), None, two()], async || Some(false)).await;
        assert!(copying.copy.is_none());
        assert_eq!(copying.stages, ["needsCopy"; 3]);
        assert_eq!(copying.tried, 4);
    }

    #[tokio::test]
    async fn a_song_without_a_low_quality_is_not_asked_for_again() {
        let copying = copy_with(vec![Some(Vec::new())], async || None).await;
        assert!(copying.copy.is_none());
        assert_eq!(copying.stages, ["needsCopy"]);
    }

    #[tokio::test]
    async fn nothing_is_fetched_on_metered_networks() {
        // 开始时在省流；换回普通网络后请界面找地址，找到时又在省流
        let answers = [true, true, false, true, false, false].map(Some);
        let answers = Mutex::new(answers.into_iter());
        let is_metered = async || answers.lock().next().unwrap();
        let addresses = Some(vec![UNREACHABLE.to_owned()]);
        let copying = copy_with(vec![addresses, Some(Vec::new())], is_metered).await;
        assert_eq!(
            copying.stages,
            ["metered", "needsCopy", "needsCopy"],
            "省流时拿到的地址不能用"
        );
        assert_eq!(copying.tried, 0);
    }

    #[tokio::test]
    async fn a_download_stops_when_the_network_becomes_metered() {
        // 连得上却一直不回话的服务器
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", silent.local_addr().unwrap());
        let answers = [false, false, false, true].map(Some);
        let answers = Mutex::new(answers.into_iter());
        let is_metered = async || answers.lock().next().unwrap_or(Some(false));
        let pace = CopyPace {
            fetching: Duration::from_millis(1),
            ..FAST
        };
        let addresses = Some(vec![address; 2]);
        let copying = copy_at(pace, vec![addresses, Some(Vec::new())], is_metered).await;
        assert!(copying.copy.is_none());
        assert_eq!(copying.tried, 1, "后面的地址也不试");
    }

    #[tokio::test]
    async fn a_connection_lost_to_a_metered_network_is_not_replaced() {
        let answers = Mutex::new([false, false, true].map(Some).into_iter());
        let is_metered = async || answers.lock().next().unwrap_or(Some(false));
        let addresses = Some(vec![UNREACHABLE.to_owned(); 3]);
        let copying = copy_with(vec![addresses, Some(Vec::new())], is_metered).await;
        assert!(copying.copy.is_none());
        assert_eq!(copying.tried, 1);
    }

    fn song(recording: Option<&str>, offset_source: &str) -> SongIdentity {
        SongIdentity {
            recording: recording.map(str::to_owned),
            offset_source: Some(offset_source.to_owned()),
        }
    }

    #[test]
    fn a_streamed_song_and_its_cached_file_are_the_same_recording() {
        let (entry, content) = ("ab".repeat(32), "cd".repeat(32));
        let cached = PathBuf::from(format!("/cache/ab/{entry}.Xy12.{content}.audio"));
        let unknown = song(None, "netease");
        assert_eq!(
            unknown.key(&CurrentAudio::File(cached.clone())),
            unknown.key(&CurrentAudio::Entry(entry.clone()))
        );
        assert_ne!(
            unknown.key(&CurrentAudio::Entry(entry.clone())),
            unknown.key(&CurrentAudio::Entry("other".into()))
        );
        assert_eq!(unknown.key(&CurrentAudio::Stream(1)), None);

        // 认得出是哪份录音时，换音质、放分段流都用同一个结果
        let known = song(Some("netease:1"), "netease");
        let key = known.key(&CurrentAudio::Entry(entry));
        for audio in [
            CurrentAudio::File(cached),
            CurrentAudio::Entry("another quality".into()),
            CurrentAudio::Stream(1),
        ] {
            assert_eq!(known.key(&audio), key);
        }
    }

    #[test]
    fn lyrics_with_another_default_offset_are_kept_apart() {
        let audio = CurrentAudio::Stream(1);
        assert_ne!(
            song(Some("netease:1"), "netease").key(&audio),
            song(Some("netease:1"), "lrclib").key(&audio)
        );
    }

    #[test]
    fn an_edited_file_is_another_recording() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("song.flac");
        let key = || song(Some("netease:1"), "").key(&CurrentAudio::File(path.clone()));
        std::fs::write(&path, b"one").unwrap();
        let before = key();
        assert_eq!(before, key());
        std::fs::write(&path, b"longer").unwrap();
        assert_ne!(before, key());
    }

    #[test]
    fn songs_that_cannot_be_heard_are_not_looked_for() {
        let directory = tempfile::tempdir().unwrap();
        let missing = prepare(directory.path(), &[LyricLine::default()]);
        assert_eq!(missing.err(), Some(AlignOutcome::NotInstalled));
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
            serde_json::to_value(AlignProgress::NeedsCopy).unwrap(),
            serde_json::json!({ "stage": "needsCopy" })
        );
    }
}
