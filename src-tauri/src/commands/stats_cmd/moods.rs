//! 音乐情绪命令：播放时向网易云询问并分析正在播放的音频，统计页读取合成后的结论。
//! 结论跟着收听统计同步，请求失败不落库，下次播放再问

use std::collections::{btree_map::Entry, BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use rusqlite::{Connection, Transaction};
use tauri::{AppHandle, State};

use crate::commands::player_cmd::{playing, wait_for_audio, CurrentAudio, MAX_SONG_MS};
use crate::state::{AppState, TrackInfo};
use neri_common::error::{AppError, AppResult};
use neri_library::db::user_db;
use neri_library::insight::{self, InsightRecord, PlatformSubject};
use neri_library::sync::manager::playback_stats_identity_key_pub;
use neri_model::insight::{InsightSource, MoodShare, TrackMood};
use neri_platform::api::netease::client::NeteaseClient;
use neri_platform::api::netease::encyclopedia::SongDuration;

/// 补查旧歌时两次请求之间的间隔
const BACKFILL_INTERVAL: Duration = Duration::from_millis(350);
const MAX_BACKFILL_BATCH: usize = 20;
/// 连续失败这么多次多半是断网或被限流，这一批就此停下
const MAX_BACKFILL_FAILURES: usize = 3;
const MAX_LYRIC_LINES: usize = 2_000;

/// 正在等待或分析的歌和叫停它的标志，同一首不重复开工
static ANALYSING: Mutex<BTreeMap<String, Arc<AtomicBool>>> = Mutex::new(BTreeMap::new());
/// 连着切歌时一首一首来，不同时解码好几首
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct AnalysisSlot {
    identity_key: String,
    cancel: Arc<AtomicBool>,
}

impl AnalysisSlot {
    fn claim(identity_key: &str) -> Option<Self> {
        let mut analysing = ANALYSING.lock();
        let Entry::Vacant(free) = analysing.entry(identity_key.to_string()) else {
            return None;
        };
        let cancel = Arc::clone(free.insert(Arc::default()));
        Some(Self {
            identity_key: identity_key.to_string(),
            cancel,
        })
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}

impl Drop for AnalysisSlot {
    fn drop(&mut self) {
        ANALYSING.lock().remove(&self.identity_key);
    }
}

/// 关掉识别时停下所有等待中和分析到一半的歌
#[tauri::command]
pub fn stop_mood_analysis() {
    for cancel in ANALYSING.lock().values() {
        cancel.store(true, Ordering::Release);
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

async fn read_db<T: Send + 'static>(
    operation: impl FnOnce(&Connection) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tokio::task::spawn_blocking(move || user_db()?.read(operation))
        .await
        .map_err(|error| AppError::Other(error.to_string()))?
}

async fn find(identity_key: &str, source: InsightSource) -> AppResult<Option<InsightRecord>> {
    let key = identity_key.to_string();
    read_db(move |connection| insight::find(connection, &key, source)).await
}

fn save_mood(
    transaction: &Transaction<'_>,
    identity_key: &str,
    source: InsightSource,
    record: &InsightRecord,
) -> AppResult<bool> {
    // 播放和补查可能同时返回，空答案覆盖了什么要以写入时的记录为准
    let refresh = record.has_content()
        || insight::find(transaction, identity_key, source)?
            .as_ref()
            .is_some_and(InsightRecord::has_content);
    insight::save(transaction, identity_key, source, record)?;
    Ok(refresh)
}

/// 新增内容或清空旧结论时通知前端刷新统计
async fn store(
    identity_key: String,
    source: InsightSource,
    record: InsightRecord,
) -> AppResult<bool> {
    tokio::task::spawn_blocking(move || {
        user_db()?.write(|transaction| save_mood(transaction, &identity_key, source, &record))
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))?
}

/// 只靠歌词关联时，两边时长都有效才能判断是否同一录音
fn recording_matches(
    subject: PlatformSubject,
    duration: Option<u64>,
    platform: SongDuration,
) -> Option<bool> {
    if subject.direct {
        return Some(true);
    }
    let playing_ms = duration.filter(|ms| *ms > 0)?;
    let platform_ms = match platform {
        SongDuration::MissingSong => return Some(false),
        SongDuration::Unknown | SongDuration::Millis(0) => return None,
        SongDuration::Millis(ms) => ms,
    };
    Some(InsightSource::Netease.covers_audio(Some(platform_ms), Some(playing_ms)))
}

/// 向平台询问一次；返回 None 表示时长未知、无从核对录音版本，不能记成平台没有
async fn ask_platform(
    client: &NeteaseClient,
    subject: PlatformSubject,
    duration_ms: u64,
) -> AppResult<Option<InsightRecord>> {
    let duration = Some(duration_ms).filter(|value| *value > 0);
    let platform = if !subject.direct && duration.is_some() {
        client.get_song_duration_ms(subject.song_id).await?
    } else {
        SongDuration::Unknown
    };
    let Some(same_recording) = recording_matches(subject, duration, platform) else {
        return Ok(None);
    };
    let info = if same_recording {
        client.get_song_music_info(subject.song_id).await?
    } else {
        None
    }
    .unwrap_or_default();
    let mood = insight::mood_of(&info.tags, &info.genres, info.bpm);
    Ok(Some(InsightRecord {
        moods: mood.moods,
        tags: mood.tags,
        bpm: mood.bpm,
        subject: Some(subject.song_id.to_string()),
        audio_ms: duration,
        revision: insight::revision(InsightSource::Netease),
        updated_at: now_ms(),
    }))
}

/// 向网易云询问这首歌的情绪标签；没有对应曲目、或已经有答案时不发请求
#[tauri::command]
pub async fn lookup_track_mood(track: TrackInfo, state: State<'_, AppState>) -> AppResult<bool> {
    let Some(subject) = insight::platform_subject(&track) else {
        return Ok(false);
    };
    let identity_key = playback_stats_identity_key_pub(&track);
    let known = find(&identity_key, InsightSource::Netease).await?;
    if !insight::needs_platform_lookup(known.as_ref(), &subject, track.duration_ms, now_ms()) {
        return Ok(false);
    }
    let answer = ask_platform(&state.netease(), subject, track.duration_ms).await?;
    if subject.direct {
        return match answer {
            Some(record) => store(identity_key, InsightSource::Netease, record).await,
            None => Ok(false),
        };
    }
    if answer.is_none() && known.is_none() {
        return Ok(false);
    }
    tokio::task::spawn_blocking(move || {
        user_db()?.write(|transaction| {
            insight::save_matched_lookup(
                transaction,
                &identity_key,
                &subject,
                track.duration_ms,
                known.as_ref(),
                answer.as_ref(),
            )
        })
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))?
}

/// 分析正在播放的这首歌；`lyrics` 是逐行歌词原文。在线歌曲会一直等到整首缓存完成。
/// `request_generation` 是这首歌的播放代际：等歌词期间可能已经换歌，不能把别的音频记到它名下
#[tauri::command]
pub async fn analyze_track_mood(
    track: TrackInfo,
    mut lyrics: Vec<String>,
    request_generation: u64,
    app: AppHandle,
    state: State<'_, AppState>,
) -> AppResult<bool> {
    let identity_key = playback_stats_identity_key_pub(&track);
    let Some(slot) = AnalysisSlot::claim(&identity_key) else {
        return Ok(false);
    };
    let Some(current) = playing(&state)
        .await?
        .filter(|current| current.generation == request_generation)
    else {
        return Ok(false);
    };
    if matches!(current.audio, CurrentAudio::Stream(_)) {
        return Ok(false);
    }
    let playing_ms = if current.duration_ms > 0 {
        current.duration_ms
    } else {
        track.duration_ms
    };
    if playing_ms > MAX_SONG_MS {
        return Ok(false);
    }
    let known = find(&identity_key, InsightSource::Local).await?;
    if !insight::needs_local_analysis(known.as_ref(), playing_ms) {
        return Ok(false);
    }
    let Some(path) = wait_for_audio(current.audio, &app, &state).await? else {
        return Ok(false);
    };

    let _turn = ONE_AT_A_TIME.lock().await;
    if slot.cancelled() {
        return Ok(false);
    }
    let started = std::time::Instant::now();
    lyrics.truncate(MAX_LYRIC_LINES);
    let (sender, receiver) = tokio::sync::oneshot::channel();
    neri_playback::insight::spawn_file_analysis(
        &path,
        track.title,
        lyrics,
        Arc::clone(&slot.cancel),
        move |result| {
            let _ = sender.send(result);
        },
    )
    .map_err(AppError::Audio)?;
    let found = receiver
        .await
        .map_err(|error| AppError::Audio(error.to_string()))?;
    if slot.cancelled() {
        return Ok(false);
    }
    let found = found.map_err(AppError::Audio)?;
    log::info!(
        target: "track-mood",
        "local analysis finished audio_ms={} moods={} elapsed_ms={}",
        found.audio_ms,
        found.moods.len(),
        started.elapsed().as_millis(),
    );
    // 缓存或下载的可能是另一版录音（试听片段、剪辑版），不能记到这首歌名下
    if !InsightSource::Local.covers_audio(Some(found.audio_ms), Some(playing_ms)) {
        return Ok(false);
    }
    let record = InsightRecord {
        moods: found.moods,
        tags: Vec::new(),
        bpm: found.bpm,
        subject: None,
        audio_ms: Some(found.audio_ms),
        revision: insight::revision(InsightSource::Local),
        updated_at: now_ms(),
    };
    store(identity_key, InsightSource::Local, record).await
}

/// 批量读取合成后的情绪，没有结论的歌不出现在结果里
#[tauri::command]
pub async fn get_track_moods(
    identity_keys: Vec<String>,
    source: InsightSource,
) -> AppResult<HashMap<String, TrackMood>> {
    read_db(move |connection| insight::read_moods(connection, &identity_keys, source)).await
}

/// 一种情绪在这首歌里的占比，以及它有多亢奋、多明快
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct MoodPart {
    pub name: &'static str,
    pub share: f32,
    pub energy: f32,
    pub brightness: f32,
}

/// 交给模组的分析结果，字段名是和 Android 端一致的公开约定
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct SongAnalysis {
    pub bpm: Option<u32>,
    pub moods: Vec<MoodPart>,
    pub tags: Vec<String>,
}

impl From<TrackMood> for SongAnalysis {
    fn from(mood: TrackMood) -> Self {
        let part = |share: &MoodShare| MoodPart {
            name: share.mood.key(),
            share: share.weight,
            energy: share.mood.arousal(),
            brightness: share.mood.valence(),
        };
        Self {
            bpm: mood.bpm,
            moods: mood.moods.iter().map(part).collect(),
            tags: mood.tags,
        }
    }
}

/// 一首歌的分析结果，还没有结论时为空
#[tauri::command]
pub async fn get_song_analysis(
    track: TrackInfo,
    source: InsightSource,
) -> AppResult<Option<SongAnalysis>> {
    let key = playback_stats_identity_key_pub(&track);
    let moods = read_db(move |connection| insight::read_moods(connection, &[key], source)).await?;
    Ok(moods.into_values().next().map(SongAnalysis::from))
}

#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoodBackfill {
    /// 这一批问了多少首
    pub asked: usize,
    /// 其中需要刷新情绪或标签的歌数
    pub updated: usize,
    /// 这一批之后还没问过的歌数
    pub remaining: usize,
    /// 请求失败的歌，这一轮补查里前端不再传来
    pub failed_keys: Vec<String>,
}

struct PendingLookup {
    identity_key: String,
    subject: PlatformSubject,
    duration_ms: u64,
}

/// 统计里还没问过平台的网易云歌曲，保持传入的先后
async fn pending_lookups(
    identity_keys: &[String],
    state: &AppState,
) -> AppResult<Vec<PendingLookup>> {
    let candidates: Vec<PendingLookup> = {
        let store = state.stats.lock();
        let by_key: HashMap<&str, _> = store
            .stats
            .iter()
            .map(|stat| (stat.identity_key.as_str(), stat))
            .collect();
        identity_keys
            .iter()
            .filter_map(|key| {
                let track = super::stat_to_track(by_key.get(key.as_str())?)?;
                Some(PendingLookup {
                    identity_key: key.clone(),
                    subject: insight::platform_subject(&track)?,
                    duration_ms: track.duration_ms,
                })
            })
            .collect()
    };
    let now = now_ms();
    read_db(move |connection| {
        let mut pending = Vec::new();
        for item in candidates {
            let known = insight::find(connection, &item.identity_key, InsightSource::Netease)?;
            if insight::needs_platform_lookup(known.as_ref(), &item.subject, item.duration_ms, now)
            {
                pending.push(item);
            }
        }
        Ok(pending)
    })
    .await
}

/// 给已经在统计里、但本机没识别过的网易云歌曲补查情绪（例如从 Android 同步来的收听记录）。
/// 逐首询问并留出间隔，每批最多 `limit` 首
#[tauri::command]
pub async fn backfill_track_moods(
    identity_keys: Vec<String>,
    limit: usize,
    state: State<'_, AppState>,
) -> AppResult<MoodBackfill> {
    let pending = pending_lookups(&identity_keys, &state).await?;
    let total = pending.len();
    let mut result = MoodBackfill::default();
    let mut failures = 0;
    let client = state.netease();
    for item in pending.into_iter().take(limit.min(MAX_BACKFILL_BATCH)) {
        if result.asked > 0 {
            tokio::time::sleep(BACKFILL_INTERVAL).await;
        }
        result.asked += 1;
        match ask_platform(&client, item.subject, item.duration_ms).await {
            Ok(record) => {
                failures = 0;
                if let Some(record) = record {
                    let refresh = store(item.identity_key, InsightSource::Netease, record).await?;
                    result.updated += usize::from(refresh);
                }
            }
            Err(error) => {
                log::warn!(target: "track-mood", "mood backfill request failed: {error}");
                result.failed_keys.push(item.identity_key);
                failures += 1;
                if failures >= MAX_BACKFILL_FAILURES {
                    break;
                }
            }
        }
    }
    result.remaining = total - result.asked;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mods_read_moods_under_the_names_android_uses() {
        let mood = TrackMood {
            moods: vec![MoodShare {
                mood: neri_model::insight::MusicMood::Happy,
                weight: 0.6,
            }],
            tags: vec!["民谣".into()],
            bpm: Some(92),
            source: InsightSource::Local,
            supplement: None,
        };
        // 和 Android 一样写成最短的小数，不带单精度转出来的尾巴
        assert_eq!(
            serde_json::to_string(&SongAnalysis::from(mood)).unwrap(),
            r#"{"bpm":92,"moods":[{"name":"happy","share":0.6,"energy":0.62,"brightness":0.8}],"tags":["民谣"]}"#
        );
    }

    #[test]
    fn empty_answers_refresh_stats_only_when_replacing_moods_or_tags() {
        use neri_model::insight::{MoodShare, MusicMood};

        let db = neri_library::db::UserDatabase::open_in_memory().unwrap();
        for source in [InsightSource::Local, InsightSource::Netease] {
            let empty = InsightRecord {
                moods: Vec::new(),
                tags: Vec::new(),
                bpm: None,
                subject: None,
                audio_ms: Some(180_000),
                revision: insight::revision(source),
                updated_at: 2,
            };
            let mut old = empty.clone();
            old.revision -= 1;
            match source {
                InsightSource::Local => old.moods.push(MoodShare {
                    mood: MusicMood::Sad,
                    weight: 1.0,
                }),
                InsightSource::Netease => old.tags.push("心碎".into()),
            }
            db.write(|transaction| {
                let save = |record| save_mood(transaction, "song", source, record);
                assert!(!save_mood(transaction, "new", source, &empty)?);
                assert!(save(&old)?);
                assert!(save(&empty)?);
                assert!(!save(&empty)?);
                assert_eq!(insight::find(transaction, "song", source)?, Some(empty));
                Ok(())
            })
            .unwrap();
        }
    }

    #[test]
    fn the_same_song_is_analysed_by_one_caller_at_a_time() {
        let slot = AnalysisSlot::claim("slot-test").expect("first caller");
        assert!(AnalysisSlot::claim("slot-test").is_none());
        assert!(AnalysisSlot::claim("slot-test-other").is_some());
        drop(slot);
        assert!(AnalysisSlot::claim("slot-test").is_some());
    }

    #[test]
    fn turning_recognition_off_reaches_every_waiting_song() {
        let slots = ["stop-test-a", "stop-test-b"].map(|key| AnalysisSlot::claim(key).unwrap());
        assert!(!slots.iter().any(AnalysisSlot::cancelled));

        stop_mood_analysis();

        assert!(slots.iter().all(AnalysisSlot::cancelled));
        drop(slots);
        assert!(!AnalysisSlot::claim("stop-test-a").unwrap().cancelled());
    }

    #[tokio::test]
    async fn a_matched_song_without_a_duration_is_not_recorded_as_missing() {
        let http = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
            .build()
            .unwrap();
        let client = NeteaseClient::with_transport(
            neri_platform::api::transport::FallbackHttp::new(&http, "test"),
        );
        let matched = PlatformSubject {
            song_id: 7,
            direct: false,
        };
        assert_eq!(ask_platform(&client, matched, 0).await.unwrap(), None);
        assert!(ask_platform(&client, matched, 1_000).await.is_err());
    }

    #[test]
    fn missing_platform_duration_is_not_a_recording_mismatch() {
        let matched = PlatformSubject {
            song_id: 7,
            direct: false,
        };
        let check = |platform| recording_matches(matched, Some(180_000), platform);
        assert_eq!(check(SongDuration::Unknown), None);
        assert_eq!(check(SongDuration::Millis(0)), None);
        assert_eq!(check(SongDuration::MissingSong), Some(false));
        assert_eq!(check(SongDuration::Millis(181_500)), Some(true));
        assert_eq!(check(SongDuration::Millis(181_501)), Some(false));
        let direct = PlatformSubject {
            direct: true,
            ..matched
        };
        assert_eq!(
            recording_matches(direct, None, SongDuration::Unknown),
            Some(true)
        );
    }
}
