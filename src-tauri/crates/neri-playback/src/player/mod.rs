use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use std::collections::VecDeque;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{fence, AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::analyzer::{AudioAnalyzer, SharedAudioLevel};
use crate::buffered::PcmRing;
use crate::decoder::{self, AudioDecoder};
use crate::dsp::{AudioEffectsStats, DspProcessor};
use crate::dsp_settings::AudioEffectsSettings;
use crate::effects::{
    gain_to_millibels, EffectsControl, EffectsProcessor, LoudnessMeter, LoudnessScanner,
    LoudnessStats, TrackLoudness, NORMALIZE_WARMUP,
};
use crate::ffmpeg::ByteInput;
use crate::growing::GrowingAudioReader;
use crate::metrics::{
    self, CommandStamps, FirstFrameProbe, MetricsReporter, OutputMetrics, StartKind,
};
use crate::pcm::PcmSource;
use crate::processing::live_audio::{LiveAudioAnalyzer, LiveAudioFrame, LiveAudioTap};
use crate::processing::safety_limiter::SafetyLimiter;
use crate::remote::{
    RemoteAudioSource, RemoteReadCancellation, SourceAudioInfo, SymphoniaAudioDecoder,
};
use crate::stretch::PitchShifter;
use neri_common::error::{AppError, AppResult};
use neri_neural::karaoke::{VocalMixer, VocalStream};

// 按职责拆分的子模块，通过 `use super::*` 共享本模块的类型与常量
mod control_loop;
mod decode_worker;
mod device_changes;
mod engine;
mod exclusive_format;
mod loudness;
mod output;
mod output_device;
mod pipeline;
#[cfg(any(target_os = "windows", target_os = "linux"))]
mod render_priority;
mod resample;
pub mod start_gate;
mod transition;
#[cfg(target_os = "windows")]
mod wasapi_exclusive;
use control_loop::*;
use decode_worker::*;
use device_changes::OutputDeviceWatch;
pub use exclusive_format::{
    exclusive_output_requested, set_exclusive_output, EXCLUSIVE_OUTPUT_SUPPORTED,
};
pub(crate) use loudness::register_file_scan;
use loudness::*;
use output::*;
pub use output::{active_output_format, OutputFormatInfo};
use output_device::*;
pub use output_device::{list_audio_output_devices, AudioOutputDevice, OutputDeviceChangeRequest};
use pipeline::*;
pub(crate) use resample::Downmix;
use resample::*;
use transition::*;
pub use transition::{receive_fade_result, wait_for_play_result, wait_for_seek_result};

const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);
// 远程/超长媒体首帧准备超时：超时必须取消读，否则音频线程卡死会堵住后续 fallback
const REMOTE_PREPARE_TIMEOUT: Duration = Duration::from_secs(12);
// 超长远程 seek 重建 demuxer 可能需要拉尾部 moov，单独放宽
const REMOTE_SEEK_TIMEOUT: Duration = Duration::from_secs(45);
// 取消之后留给音频线程回包的时间
const CANCEL_REPLY_GRACE: Duration = Duration::from_millis(500);
/// 增长缓冲没有路径，`current_path` 记成这个
const GROWING_PATH: &str = "__growing__";
const LOCAL_PREBUFFER: Duration = Duration::from_millis(80);
const GROWING_PREBUFFER: Duration = Duration::from_millis(800);
const REMOTE_PREBUFFER: Duration = Duration::from_millis(400);
const REBUFFER_TARGET: Duration = Duration::from_millis(1_500);
// 音效/倍速切换后的短恢复目标：避免 underrun 后卡 1.5s
const EFFECTS_RECOVER_TARGET: Duration = Duration::from_millis(120);
const PCM_CAPACITY: Duration = Duration::from_secs(4);
/// 新会话不再等人声以后，到真正接过声音要用的时间
const HANDOVER: Duration = Duration::from_millis(300);
const DECODE_IDLE_SLEEP: Duration = Duration::from_millis(2);
const DECODE_FULL_WAIT: Duration = Duration::from_millis(10);
const DECODE_PAUSED_WAIT: Duration = Duration::from_millis(20);
const READY_POLL: Duration = Duration::from_millis(20);
const FADE_STEP: Duration = Duration::from_millis(10);
/// 流出错后每次错误回调歇这么久再返回
const STREAM_ERROR_BACKOFF: Duration = Duration::from_millis(20);
const ANALYSIS_FRAME_SIZE: usize = 2_048;
const PLAYBACK_SUPERSEDED: &str = "Playback request superseded";
const SEEK_SUPERSEDED: &str = "Seek request superseded";
// 旧 seek 被更新 seek 的代际递增打断时，等待新 Seek 命令入队的宽限：
// request_seek 里递增代际与发送命令之间只隔几条语句，正常几微秒内可达；
// 宽限只兜发送线程被调度延迟的极端情况，超时则回滚旧位置，绝不悬空
const SEEK_ADOPT_GRACE: Duration = Duration::from_millis(200);
/// 没有命令时控制线程多久醒一次
const CONTROL_IDLE_WAIT: Duration = Duration::from_secs(2);
/// 回调一次最多经变速器处理的帧数；更大的设备缓冲按这个大小分块
const RENDER_CHUNK_FRAMES: usize = 4096;
/// 字节跳转后最多丢掉这么长的分片开头；超过说明落点不对，宁可不丢
const MAX_VIRTUAL_BODY_LEAD_MS: u64 = 20_000;

#[derive(Clone)]
struct GenerationToken {
    generation: Arc<AtomicU64>,
    expected: u64,
}

impl GenerationToken {
    fn is_current(&self) -> bool {
        self.generation.load(Ordering::Acquire) == self.expected
    }

    /// 作废这一代；已经有更新的请求时不动它
    fn invalidate(&self) {
        let _ = self.generation.compare_exchange(
            self.expected,
            self.expected.wrapping_add(1),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
}

struct GrowingSourceLifetime(GrowingAudioReader);

impl GrowingSourceLifetime {
    fn new(reader: GrowingAudioReader) -> Self {
        reader.attach_source();
        Self(reader)
    }
}

impl Drop for GrowingSourceLifetime {
    fn drop(&mut self) {
        // 换源时新源可能沿用同一块缓冲：只有最后一个源释放才中止
        if self.0.detach_source() {
            self.0.abort();
        }
    }
}

#[derive(Clone)]
enum AudioSource {
    Bytes(Arc<[u8]>, u64),
    File(String, u64),
    Growing(GrowingAudioReader, u64, Arc<GrowingSourceLifetime>),
    Remote(RemoteAudioSource, u64),
}

impl AudioSource {
    fn growing(reader: GrowingAudioReader, hint: u64) -> Self {
        // seek 重建会共享下载缓冲，只有最后一个源释放时才停止生产者
        let lifetime = Arc::new(GrowingSourceLifetime::new(reader.clone()));
        Self::Growing(reader, hint, lifetime)
    }

    /// 边播边读写、或者放完一遍就写好的磁盘缓存条目：换缓存目录时不能搬走或删掉它的文件
    fn cache_entry_id(&self) -> Option<String> {
        match self {
            Self::Remote(reader, _) => reader.cache_entry_id(),
            Self::Growing(reader, ..) => reader.cache_entry_id(),
            Self::Bytes(..) | Self::File(..) => None,
        }
    }

    fn duration_hint_ms(&self) -> u64 {
        match self {
            Self::Bytes(_, hint)
            | Self::File(_, hint)
            | Self::Growing(_, hint, _)
            | Self::Remote(_, hint) => *hint,
        }
    }

    fn encoded_byte_length(&self) -> Option<u64> {
        match self {
            Self::Bytes(bytes, _) => u64::try_from(bytes.len()).ok(),
            Self::File(path, _) => std::fs::metadata(path).ok().map(|metadata| metadata.len()),
            Self::Growing(reader, _, _) => symphonia::core::io::MediaSource::byte_len(reader),
            Self::Remote(source, _) => Some(source.byte_len()),
        }
    }

    fn prebuffer_duration(&self) -> Duration {
        match self {
            Self::Growing(_, _, _) => GROWING_PREBUFFER,
            Self::Remote(_, _) => REMOTE_PREBUFFER,
            Self::Bytes(_, _) | Self::File(_, _) => LOCAL_PREBUFFER,
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::Bytes(_, _) => "bytes",
            Self::File(_, _) => "file",
            Self::Growing(_, _, _) => "growing",
            Self::Remote(_, _) => "remote",
        }
    }

    fn decoder_source_for_position(
        &self,
        position_ms: u64,
        read_cancellation: RemoteReadCancellation,
    ) -> Self {
        match self {
            Self::Growing(reader, hint, lifetime) => {
                let mut reader = reader.clone();
                reader.set_read_cancellation(read_cancellation);
                Self::Growing(reader, *hint, Arc::clone(lifetime))
            }
            Self::Remote(reader, hint) => {
                let reader = if position_ms == 0 {
                    reader.clone()
                } else {
                    reader.seekable_clone()
                };
                Self::Remote(reader.with_read_cancellation(read_cancellation), *hint)
            }
            _ => self.clone(),
        }
    }

    /// 虚拟 body 只能交给 symphonia 解；需要 FFmpeg 的流（如 B 站 E-AC-3）改用 FFmpeg 按 sidx 定位
    fn prefers_remote_virtual_body_seek(&self) -> bool {
        matches!(self, Self::Remote(reader, _) if reader.prefers_virtual_body_seek())
            && !self.decodes_with_ffmpeg()
    }

    fn decodes_with_ffmpeg(&self) -> bool {
        let Self::Remote(reader, _) = self else {
            return false;
        };
        reader
            .header_bytes()
            .and_then(|header| decoder::sniff(&header))
            .is_some()
            && crate::ffmpeg::runtime().is_ok()
    }
}

/// 读本地文件开头一段用于嗅探编码；读不了时交给后续的打开流程报告错误
/// 从头打开一个本地文件的解码器，与播放走同一套嗅探和 FFmpeg 兜底
pub fn open_file_decoder(path: &Path) -> Result<Box<dyn AudioDecoder>, String> {
    let source = AudioSource::File(path.to_string_lossy().into_owned(), 0);
    make_decoder_for_position(&source, 0, false)
}

fn sniff_file(path: &Path) -> Option<decoder::SniffedCodec> {
    let mut header = Vec::with_capacity(decoder::SNIFF_BYTES);
    std::fs::File::open(path)
        .ok()?
        .take(decoder::SNIFF_BYTES as u64)
        .read_to_end(&mut header)
        .ok()?;
    decoder::sniff(&header)
}

#[derive(Clone, Copy)]
enum PlayTransition {
    Replace,
    Crossfade { fade_out_ms: u32, fade_in_ms: u32 },
}

impl PlayTransition {
    /// 上一首还在淡出，两首会同时出声；只淡入新歌时上一首已经停了
    fn overlaps_previous(&self) -> bool {
        matches!(self, Self::Crossfade { fade_out_ms, .. } if *fade_out_ms > 0)
    }

    /// 新会话最迟多久以后出声，`left` 是上一个会话还能放多久；它已经没有声音时不急，为空。
    /// 交叉淡化要用上一首剩下的声音淡出，一刻也不能等
    fn sounds_within(&self, left: Duration) -> Option<Duration> {
        (!left.is_zero()).then(|| {
            if self.overlaps_previous() {
                Duration::ZERO
            } else {
                left.saturating_sub(HANDOVER)
            }
        })
    }
}

enum AudioCmd {
    Play {
        source: AudioSource,
        start_position_ms: u64,
        transition: PlayTransition,
        playback_generation: u64,
        transition_generation: u64,
        /// 外部等待超时后置位，打断 remote make_decoder / prebuffer
        prepare_cancel: Arc<AtomicBool>,
        /// 命令入队时刻（`metrics::monotonic_ns`），首帧耗时从这里算起
        issued_ns: u64,
        reply: mpsc::Sender<Result<PlaybackStarted, String>>,
    },
    Pause,
    Resume,
    Stop,
    /// 切歌时立刻静音上一首：只暂停代际早于 `before_generation` 的会话，不推进任何代际，
    /// 晚于新会话到达也不会误伤它，也不会作废排在后面的 Play
    SilenceStale {
        before_generation: u64,
    },
    ReleaseFile {
        path: String,
        reply: mpsc::Sender<Option<u64>>,
    },
    SetVolume(f32),
    SetOutputDevice {
        name: Option<String>,
        /// User-visible sink name, kept as the DSP profile key when the ALSA profile is default.
        display_name: Option<String>,
        force: bool,
        cancel: Arc<AtomicBool>,
        reply: mpsc::Sender<Result<(), String>>,
    },
    SetSpeed(f32),
    Seek {
        position_ms: u64,
        playback_generation: u64,
        seek_generation: u64,
        issued_ns: u64,
        reply: mpsc::Sender<Result<(), String>>,
    },
    QueryEmpty {
        reply: mpsc::Sender<bool>,
    },
    FadeOutPause {
        duration_ms: u32,
        transition_generation: u64,
        reply: mpsc::Sender<Result<(), String>>,
    },
    FadeInResume {
        duration_ms: u32,
        transition_generation: u64,
        reply: mpsc::Sender<Result<(), String>>,
    },
    /// 设备监视线程每轮枚举的结果；控制线程只比较名字，需要时才切换设备
    OutputDevicesListed {
        available: Vec<String>,
        default: Option<String>,
        /// Linux 声音服务器下播放中在用的默认 sink 已消失（ALSA 枚举看不出来）
        sound_server_sink_removed: bool,
        /// 这轮观察开始时的共享播放代际，用来排除已被新播放请求取代的观察
        observed_playback_generation: u64,
    },
    /// 输出设备失效（拔掉耳机/蓝牙断连等，由 cpal 流错误回调上报）。
    /// 控制线程收到后丢弃缓存的设备档案并以当前默认设备原地重建会话
    DeviceLost {
        playback_generation: u64,
        session_cancelled: Arc<AtomicBool>,
        /// 设备本身没了（而不是流出了别的错）：正在播放就先暂停，不能改从外放出声
        device_removed: bool,
    },
}

/// 控制线程因输出设备被拔出而自行暂停的那一刻；引擎据此把 `is_playing` 对齐为暂停
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OutputRemovedPause {
    playback_generation: u64,
    transition_generation: u64,
}

type OutputRemovedSignal = Arc<Mutex<Option<OutputRemovedPause>>>;

/// 输出会话重建失败、会话已被丢弃的那次播放代际
type OutputSessionLostSignal = Arc<Mutex<Option<u64>>>;

#[derive(Clone)]
pub struct PlaybackStarted {
    pub duration_ms: u64,
    pub clock: Arc<PlaybackClock>,
    pub audio_info: SourceAudioInfo,
    pub cache_entry: Option<String>,
}

pub struct PlaybackClock {
    position_us: AtomicU64,
    live_audio: LiveAudioTap,
}

impl PlaybackClock {
    fn new(position_ms: u64) -> Self {
        Self {
            position_us: AtomicU64::new(position_ms.saturating_mul(1_000)),
            live_audio: LiveAudioTap::new(),
        }
    }

    /// Globally ordered generation of the current output ownership epoch.
    pub fn live_audio_generation(&self) -> u64 {
        self.live_audio.generation()
    }

    /// Fetch the current rendered audio window, renewing visualization demand.
    /// Invoke from a consumer thread, outside the player state lock.
    pub fn live_audio_snapshot(&self, analyzer: &mut LiveAudioAnalyzer) -> Option<LiveAudioFrame> {
        self.live_audio.snapshot(analyzer)
    }

    fn position_ms(&self) -> u64 {
        self.position_us.load(Ordering::Acquire) / 1_000
    }

    fn store_ms(&self, position_ms: u64) {
        self.live_audio.invalidate_current();
        self.position_us
            .store(position_ms.saturating_mul(1_000), Ordering::Release);
    }
}

struct AtomicF32(AtomicU32);

impl AtomicF32 {
    fn new(value: f32) -> Self {
        Self(AtomicU32::new(value.to_bits()))
    }

    fn load(&self) -> f32 {
        f32::from_bits(self.0.load(Ordering::Acquire))
    }

    fn store(&self, value: f32) {
        self.0.store(value.to_bits(), Ordering::Release);
    }
}

struct PlaybackShared {
    live_audio_session: u32,
    ring: Arc<PcmRing>,
    channels: usize,
    sample_rate: u32,
    paused: AtomicBool,
    buffering: AtomicBool,
    finished: AtomicBool,
    cancelled: Arc<AtomicBool>,
    volume: AtomicF32,
    fade_gain: AtomicF32,
    speed: AtomicF32,
    buffer_target_frames: AtomicUsize,
    clock: Arc<PlaybackClock>,
    wake_lock: Mutex<()>,
    wake: Condvar,
    /// 设备失效只上报一次：cpal 错误回调可能连续触发多次
    device_lost: AtomicBool,
    /// 首帧交给设备的时刻（`metrics::monotonic_ns`），0 表示还没出过帧
    first_frame_ns: Arc<AtomicU64>,
    /// 变速和音调采样已从 ring 取出、还没送到设备的帧数，判断播完时要算上
    stretch_buffered: AtomicUsize,
    effects: Arc<EffectsControl>,
    /// 这个会话分离出来的人声
    vocals: Arc<VocalStream>,
    /// 这首歌的响度统计：解码线程写，输出回调读；同一首歌重建会话时沿用
    loudness: Arc<TrackLoudness>,
    /// 从暂停恢复后，输出回调要丢掉暂停前记下的增益：暂停时设备不再回调，
    /// 回调里来不及清掉它，否则恢复淡入的第一段会从暂停前的音量往下走
    gain_reset: AtomicBool,
}

impl PlaybackShared {
    /// 解除暂停；之前确实暂停过时让输出回调从当前目标增益起步
    fn resume(&self) {
        if self.paused.load(Ordering::Acquire) {
            self.gain_reset.store(true, Ordering::Release);
        }
        self.paused.store(false, Ordering::Release);
    }

    /// 不带淡入的继续：淡出暂停停在 0 增益，不恢复的话整首歌都没有声音
    fn resume_at_full_gain(&self) {
        self.fade_gain.store(1.0);
        self.resume();
    }

    fn buffered_frames(&self) -> usize {
        self.ring.readable_samples() / self.channels.max(1)
    }

    /// 不再解码的话还能放多久；暂停着或者已经放完时为零
    fn audible_left(&self) -> Duration {
        if self.paused.load(Ordering::Acquire) {
            return Duration::ZERO;
        }
        let seconds = self.buffered_frames() as f32 / self.sample_rate.max(1) as f32;
        Duration::from_secs_f32(seconds / self.speed.load().max(0.1))
    }

    fn rebuffer_frames(&self) -> usize {
        duration_to_frames(REBUFFER_TARGET, self.sample_rate)
    }

    fn soft_recover_frames(&self) -> usize {
        duration_to_frames(EFFECTS_RECOVER_TARGET, self.sample_rate).max(1)
    }

    /// 解码线程没事可做时等一会儿：暂停时输出回调不消费，播放时每 10ms 只腾出 10ms 的空间，
    /// 2ms 忙眠一秒唤醒 500 次纯耗电。condvar 有界等待，resume/stop 会 notify 立即唤醒；
    /// ring 有 4 秒容量，这点解码延迟不可能造成欠载
    fn wait_for_room(&self) {
        let wait = if self.paused.load(Ordering::Acquire) {
            DECODE_PAUSED_WAIT
        } else {
            DECODE_FULL_WAIT
        };
        if let Ok(guard) = self.wake_lock.lock() {
            let _ = self.wake.wait_timeout(guard, wait);
        } else {
            thread::sleep(DECODE_IDLE_SLEEP);
        }
    }

    /// 等一会儿，`stop` 立起来就马上返回；叫停的一方随后要调用 [`Self::wake_waiters`]
    fn rest_unless(&self, stop: &AtomicBool, limit: Duration) {
        match self.wake_lock.lock() {
            Ok(guard) if !stop.load(Ordering::Acquire) => {
                let _ = self.wake.wait_timeout(guard, limit);
            }
            Ok(_) => {}
            Err(_) => thread::sleep(DECODE_IDLE_SLEEP),
        }
    }

    /// 拿到锁再叫醒：对方要么还没查标志，要么已经睡着，不会错过
    fn wake_waiters(&self) {
        drop(self.wake_lock.lock());
        self.wake.notify_all();
    }

    fn update_buffering_state(&self) {
        if !self.buffering.load(Ordering::Acquire) {
            return;
        }
        let target = self.buffer_target_frames.load(Ordering::Acquire);
        if self.buffered_frames() >= target || self.finished.load(Ordering::Acquire) {
            self.buffering.store(false, Ordering::Release);
            // 软恢复结束后恢复正常 underrun 目标，避免后续网络卡顿只缓冲 120ms
            let soft = self.soft_recover_frames();
            if target > 0 && target <= soft.saturating_mul(3) {
                self.buffer_target_frames
                    .store(self.rebuffer_frames(), Ordering::Release);
            }
            self.wake.notify_all();
        }
    }

    fn begin_rebuffering(&self) {
        if self.finished.load(Ordering::Acquire) {
            return;
        }
        // 音效/倍速刚切过（目标已是软恢复量级）时，underrun 不要拉回 1.5s
        let soft = self.soft_recover_frames();
        let current = self.buffer_target_frames.load(Ordering::Acquire);
        let target = if current > 0 && current <= soft.saturating_mul(3) {
            soft
        } else {
            self.rebuffer_frames()
        };
        self.buffer_target_frames.store(target, Ordering::Release);
        self.enter_buffering();
    }

    /// 解码线程可能在上面检查 `finished` 之后才结束，它那次更新看不到这里刚置的 `buffering`；
    /// 两边都在写完自己的标志后再看对方的，至少有一边能发现，不会永远停在缓冲里
    fn enter_buffering(&self) {
        self.buffering.store(true, Ordering::Release);
        fence(Ordering::SeqCst);
        if self.finished.load(Ordering::Acquire) {
            self.update_buffering_state();
        }
        self.wake.notify_all();
    }

    /// 解码结束：剩下多少放多少，不再等缓冲攒够
    fn finish(&self) {
        self.finished.store(true, Ordering::Release);
        fence(Ordering::SeqCst);
        self.update_buffering_state();
        self.wake.notify_all();
    }
}

struct PlaybackSession {
    source: AudioSource,
    stream: OutputStream,
    /// 本会话发布输出格式用的编号，见 [`OutputFormatSlot`]
    output_id: u64,
    output_format: OutputFormatInfo,
    shared: Arc<PlaybackShared>,
    worker: Option<JoinHandle<()>>,
    duration_ms: u64,
    audio_info: SourceAudioInfo,
    playback_generation: u64,
}

struct OutputDeviceProfile {
    device: Device,
    config: StreamConfig,
    sample_format: SampleFormat,
    name: String,
    /// 跟随系统默认设备打开，不是用户点名选的。只有独占输出按它在同名设备里挑，其他平台用不到
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    follows_default: bool,
    /// 打开时是否请求了独占输出，切换开关后通过强制重建生效
    exclusive: bool,
    /// 声音服务器（PipeWire / PulseAudio）的 ALSA PCM 按当前声道与格式接受的采样率范围；
    /// 其他设备和平台为空。打开设备时查一次，换歌时不再探测
    server_rates: Vec<(u32, u32)>,
    /// 经正在运行的 PipeWire / PulseAudio 输出（只有 Linux 会为 true），共享流按它选设备缓冲
    via_sound_server: bool,
}

impl OutputDeviceProfile {
    fn open_default() -> Result<Self, String> {
        super::quiet::silence_library_diagnostics();
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| "No default audio output device".to_string())?;
        Self::from_device(device, true)
    }

    fn open_named(name: &str) -> Result<Self, String> {
        super::quiet::silence_library_diagnostics();
        let device = render_devices(&cpal::default_host())
            .map_err(|error| format!("Could not list audio output devices: {error}"))?
            .find(|device| device.name().is_ok_and(|candidate| candidate == name))
            .ok_or_else(|| "Selected audio output device is unavailable".to_string())?;
        Self::from_device(device, false)
    }

    /// AirPods 切进通话模式、用户在「音频 MIDI 设置」里改采样率后，设备还是同一个，格式已经变了。
    /// 每次开流前重新问一次，免得之后一直按旧格式输出。Windows 改了格式会让流失效，走设备重建
    #[cfg(target_os = "macos")]
    fn refresh_format(&mut self) {
        if let Ok(supported) = self.device.default_output_config() {
            self.sample_format = supported.sample_format();
            self.config = supported.into();
        }
    }

    fn from_device(device: Device, follows_default: bool) -> Result<Self, String> {
        let name = device
            .name()
            .unwrap_or_else(|_| "default output".to_string());
        let supported = device
            .default_output_config()
            .map_err(|error| format!("Could not query output format: {error}"))?;
        let sample_format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let server_rates = sound_server_rates(&device, &name, &config, sample_format);
        let via_sound_server = served_by_running_sound_server(&name);
        Ok(Self {
            device,
            config,
            sample_format,
            name,
            follows_default,
            exclusive: EXCLUSIVE_OUTPUT_SUPPORTED && exclusive_output_requested(),
            server_rates,
            via_sound_server,
        })
    }
}

pub struct FileReleaseRequest {
    receiver: mpsc::Receiver<Option<u64>>,
}

impl FileReleaseRequest {
    pub fn wait(self) -> AppResult<Option<u64>> {
        self.receiver
            .recv_timeout(COMMAND_TIMEOUT)
            .map_err(|error| AppError::Audio(format!("File release timeout: {error}")))
    }
}

impl PlaybackSession {
    fn play(&self) -> Result<(), String> {
        self.start_without_live_audio()?;
        self.activate_live_audio();
        Ok(())
    }

    /// Device switching starts the output before it knows the transaction will
    /// commit. Do not let that provisional output publish visualization.
    fn start_without_live_audio(&self) -> Result<(), String> {
        self.shared.resume();
        self.shared.wake.notify_all();
        self.stream.play()
    }

    fn activate_live_audio(&self) {
        self.shared
            .clock
            .live_audio
            .activate(self.shared.live_audio_session);
    }

    fn pause(&self) {
        self.shared.paused.store(true, Ordering::Release);
        self.shared
            .clock
            .live_audio
            .deactivate(self.shared.live_audio_session);
        if let Err(error) = self.stream.pause() {
            log::warn!(target: "cpal-output", "pause failed: {error}");
        }
    }

    fn stop(&mut self) {
        self.shared.cancelled.store(true, Ordering::Release);
        self.shared
            .clock
            .live_audio
            .deactivate(self.shared.live_audio_session);
        self.shared.wake.notify_all();
        let _ = self.stream.pause();
        // stop 是会话终态，此后只会读它的 source 重建新会话（seek 回滚也是）。
        // 独占流不能等会话 drop 才归还设备，否则同一设备上的新会话打不开
        self.stream.release_exclusive();
        // 新会话可能要等远程数据好几秒才提交，这期间不能还报着已经停掉的格式
        withdraw_output_format(self.output_id);
        if let Some(worker) = self.worker.take() {
            finish_decode_worker(&self.source, &self.shared, worker);
        }
    }

    fn holds_output_exclusively(&self) -> bool {
        self.stream.holds_device_exclusively()
    }

    /// 为新流让出设备、保留会话本身（源、时钟、响度），失败时仍能据此重建
    fn release_output_before_reopen(&mut self, next_exclusive: bool) -> bool {
        let released = self.stream.release_before_reopen(next_exclusive);
        if released {
            withdraw_output_format(self.output_id);
        }
        released
    }

    /// 正在用的输出格式；会话已停止或输出流已让出设备时没有
    fn live_output_format(&self) -> Option<(u64, &OutputFormatInfo)> {
        let live = !self.stream.is_released() && !self.shared.cancelled.load(Ordering::Acquire);
        live.then_some((self.output_id, &self.output_format))
    }

    fn is_empty(&self) -> bool {
        self.shared.finished.load(Ordering::Acquire)
            && self.shared.ring.readable_samples() < self.shared.channels
            && self.shared.stretch_buffered.load(Ordering::Acquire) == 0
    }
}

impl Drop for PlaybackSession {
    fn drop(&mut self) {
        self.stop();
        self.stream.close();
    }
}

/// seek 请求的中间状态，在锁外等待结果
pub struct SeekRequest {
    reply_rx: mpsc::Receiver<Result<(), String>>,
    token: GenerationToken,
}

/// 播放请求的中间状态，持有 reply 接收端，可在锁外等待
pub struct PlayRequest {
    reply_rx: mpsc::Receiver<Result<PlaybackStarted, String>>,
    pub expected_generation: u64,
    pub current_path: String,
    fade_ms: u32,
    /// 与音频线程 prepare 共享；等待超时后置位以释放音频线程
    prepare_cancel: Arc<AtomicBool>,
    is_remote: bool,
}

pub struct PlayerEngine {
    cmd_tx: mpsc::Sender<AudioCmd>,
    thread_alive: Arc<AtomicBool>,
    pub is_playing: bool,
    pub volume: f32,
    pub speed: f32,
    pub current_path: Option<String>,
    /// 当前远程流使用的磁盘缓存条目，见 [`AudioSource::cache_entry_id`]
    pub current_cache_entry: Option<String>,
    pub duration_ms: u64,
    pub shared_audio_level: Arc<Mutex<SharedAudioLevel>>,
    effects: Arc<EffectsControl>,
    playback_generation: Arc<AtomicU64>,
    seek_generation: Arc<AtomicU64>,
    transition_generation: Arc<AtomicU64>,
    loaded_generation: Option<u64>,
    ended_transition: Option<u64>,
    clock: Option<Arc<PlaybackClock>>,
    audio_info: Option<SourceAudioInfo>,
    output_removed: OutputRemovedSignal,
    /// 因拔出而暂停后的切换代际；seek 会带着它前进，其余控制推进代际即失效
    output_removed_transition: Option<u64>,
    /// 两段式淡入继续已发出、尚未 finish_fade_resume 时的切换代际
    fade_resume_transition: Option<u64>,
    /// 两段式淡出暂停已发出、尚未 finish_fade_pause 时的切换代际
    fade_pause_transition: Option<u64>,
    output_session_lost: OutputSessionLostSignal,
}

impl Default for PlayerEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests;
