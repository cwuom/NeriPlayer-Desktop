use reqwest::header::{CONTENT_RANGE, RANGE, REFERER, USER_AGENT};
use reqwest::StatusCode;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use symphonia::core::audio::{AudioBufferRef, SampleBuffer, SignalSpec};
use symphonia::core::codecs::{self, Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, SeekedTo};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::{self, Time, TimeBase};
use symphonia::default::{get_codecs, get_probe};

use crate::pcm::{PcmSeekError, PcmSource};
use neri_common::error::{AppError, AppResult};
use neri_platform::api::youtube::playback::redirect::{self, RedirectRoute};

// 按职责拆分的子模块，通过 `use super::*` 共享本模块的类型与常量
mod cache;
mod decoder;
mod fetch;
mod prefetch;
mod probe;
mod request;
mod seek_index;
mod source;
use cache::*;
pub use cache::{prune_remote_audio_cache, published_audio, published_entry_id};
pub use decoder::{SourceAudioInfo, SymphoniaAudioDecoder};
use fetch::*;
use prefetch::*;
pub use probe::prewarm;
use probe::*;
use request::*;
use seek_index::*;

const REMOTE_INITIAL_BLOCK_BYTES: u64 = 128 * 1024;
/// 超长媒体首包加大，尽量一次拿齐 moov + 起始音频
const REMOTE_LONG_INITIAL_BLOCK_BYTES: u64 = 512 * 1024;
const REMOTE_FETCH_BLOCK_BYTES: u64 = 256 * 1024;
/// 预取专用块：慢链路上每个请求的往返/慢启动开销占大头（实机 256KB 块耗时
/// 600-4000ms），顺序预取用大块摊薄开销；需求读与 seek 仍用 256KB 保低延迟
const REMOTE_PREFETCH_BLOCK_BYTES: u64 = 512 * 1024;
/// 预取流水线并发数：单流有效吞吐可低于码率（实机 65-430KB/s < 356KB/s），
/// 多条并发请求掩盖单请求延迟；受 prefetch_target 窗口约束不会过量拉取
const REMOTE_PREFETCH_CONCURRENCY: usize = 3;
/// 单连接比码率慢时最多加到这么多条（与浏览器对同一主机的上限一致）
const REMOTE_PREFETCH_MAX_CONCURRENCY: usize = 6;
const REMOTE_FRAGMENTED_SEEK_BLOCK_BYTES: u64 = 8 * 1024 * 1024;
const REMOTE_DECODER_BUFFER_BYTES: usize = 128 * 1024;
/// virtual-body 远程 demuxer 缓冲：需覆盖单段 moof+mdat 回跳
const REMOTE_VIRTUAL_DECODER_BUFFER_BYTES: usize = 2 * 1024 * 1024;
const REMOTE_MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
// 超长媒体按 bitrate 估算时 low/target 会落到 min；抬高下限保证首帧 moov+音频够解码
//
// 网速常在几十秒内大起大落：低水位要留够一次掉速，快的时候多存一些
const REMOTE_PREFETCH_LOW_WATER_MS: u64 = 20_000;
const REMOTE_PREFETCH_TARGET_MS: u64 = 45_000;
const REMOTE_PREFETCH_MIN_LOW_WATER_BYTES: u64 = 256 * 1024;
const REMOTE_PREFETCH_MAX_LOW_WATER_BYTES: u64 = 8 * 1024 * 1024;
const REMOTE_PREFETCH_MIN_TARGET_BYTES: u64 = 1024 * 1024;
const REMOTE_PREFETCH_MAX_TARGET_BYTES: u64 = 16 * 1024 * 1024;
const REMOTE_PREFETCH_FALLBACK_LOW_WATER_BYTES: u64 = 1024 * 1024;
const REMOTE_PREFETCH_FALLBACK_TARGET_BYTES: u64 = 4 * 1024 * 1024;
/// ≥45 分钟按「长内容」处理：初始不向 demuxer 暴露 seekable，避免扫文件尾找 moov
const REMOTE_LONG_FORM_DURATION_MS: u64 = 45 * 60 * 1000;
/// 长内容额外预取尾部（moov 常在文件尾），seek 时 demuxer 才能秒开索引
const REMOTE_LONG_FORM_TAIL_BYTES: u64 = 1024 * 1024;
const MAX_DECODE_RETRIES: usize = 3;
/// virtual-body 中段打开后跳过坏包直到关键帧的上限
const MAX_VIRTUAL_BODY_SKIP_PACKETS: usize = 256;
/// virtual-body 拼接 demux：最多吞掉的 moov 假样本数（stco 指向文件头 mdat）
const MAX_VIRTUAL_BODY_SKIP_MOOV_SAMPLES: usize = 4096;
// 首包探测含建连、TLS 与首段下载；经代理时单是 TLS 握手就要 2-3 秒，6 秒常常假超时
const REMOTE_PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// per-request 超时下限：15s 在实机上被 512KB 块贴脸打穿（成功请求已到
/// 12.4s），抬到 20s 并按块大小/吞吐向上缩放，避免"块越大越必超时"
const REMOTE_REQUEST_TIMEOUT_FLOOR: Duration = Duration::from_secs(20);
const REMOTE_REQUEST_TIMEOUT_CEILING: Duration = Duration::from_secs(60);
/// 自适应块下限/上限：慢网折半到 64KB 仍拉不动就该报错了；
/// 上限 1MB 防止快网把单请求撑到超时边缘
const REMOTE_MIN_BLOCK_BYTES: u64 = 64 * 1024;
const REMOTE_ADAPTIVE_MAX_BLOCK_BYTES: u64 = 1024 * 1024;
/// 416 缩块重试的下限（对齐 Android ResumableHttpRangeSupport 的 128KiB）
const REMOTE_RANGE_SHRINK_MIN_BYTES: u64 = 128 * 1024;
/// 自适应选块目标：按近期吞吐估计，块应能在 ~8s 内完成（远小于超时预算）
const REMOTE_BLOCK_FILL_TARGET_SECS: u64 = 8;
/// 马上要读到的部分用更小的块，几条 lane 交替推进，读头不用等一大块慢慢到
const REMOTE_URGENT_FILL_TARGET_SECS: u64 = 2;
/// 吞吐 EWMA 新样本权重（百分数）：0.3 兼顾收敛速度与抗单样本抖动
const THROUGHPUT_EWMA_NEW_WEIGHT_PERCENT: u64 = 30;
/// 单个请求每传这么久记一次吞吐样本：等整块下完才记，掉速要十几秒后才反应得过来
const THROUGHPUT_SAMPLE_WINDOW: Duration = Duration::from_secs(2);
/// 请求末尾不足一个采样窗口的零头短于此就不记，避免几毫秒的样本带偏估计
const THROUGHPUT_MIN_TAIL_SAMPLE: Duration = Duration::from_millis(500);
/// 失败样本至少跑满该时长才计入吞吐估计：瞬时连接错误会注入天价上界样本
const THROUGHPUT_FAILURE_MIN_ELAPSED_MS: u64 = 3_000;
/// 需求读连续失败上限：超时/传输中断类错误折半重试，
/// 连续失败到该次数才向解码层报 fatal（播放侧表现为 rebuffering 而非死亡）
const REMOTE_DEMAND_MAX_ATTEMPTS: usize = 5;
/// 需求读重试退避基数（按次数线性放大）
const REMOTE_DEMAND_RETRY_BACKOFF_MS: u64 = 150;
const CACHE_MARKER_VERSION: &str = "v2";
const CACHE_MIN_DURATION_GAP_MS: u64 = 5_000;
const CACHE_MIN_DURATION_RATIO_PERCENT: u64 = 85;
const STALE_CACHE_PART_AGE: Duration = Duration::from_secs(24 * 60 * 60);
const MAX_VALIDATED_CACHE_STAMPS: usize = 4_096;
const PLAYBACK_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

/// 按 URL 选择拉流 User-Agent.
/// YouTube googlevideo CDN 校验拉流 UA 与直链 `c=` 客户端一致, 不一致直接 403;
/// 因此 googlevideo 直链按铸造它的客户端选择匹配 UA (对齐 Android), 其它平台用桌面 Chrome UA.
fn playback_user_agent(url: &str) -> &'static str {
    if url.contains("googlevideo.com") || url.contains("youtube.com") {
        neri_platform::api::youtube::playback::stream_user_agent_for_url(url)
    } else {
        PLAYBACK_USER_AGENT
    }
}

/// 每个播放代际最近起播的候选和被远端 403 拒绝的直链。断流时据此告诉前端正在放的直链被拒，
/// 前端才会把它交回解析端作废令牌，而不只是原样重新解析。
/// 同一代际会依次试多个候选（直链、HLS、播放缓存、本地文件）：前一条被拒，不代表后来正在放的那条也被拒
struct GenerationMark {
    generation: u64,
    opened: Option<String>,
    forbidden: Option<String>,
}

const MAX_MARKED_GENERATIONS: usize = 16;
static REMOTE_MARKS: Mutex<VecDeque<GenerationMark>> = Mutex::new(VecDeque::new());

fn update_mark(generation: u64, update: impl FnOnce(&mut GenerationMark)) {
    if generation == 0 {
        return;
    }
    let Ok(mut marks) = REMOTE_MARKS.lock() else {
        return;
    };
    let index = match marks.iter().position(|mark| mark.generation == generation) {
        Some(index) => index,
        None => {
            marks.push_back(GenerationMark {
                generation,
                opened: None,
                forbidden: None,
            });
            while marks.len() > MAX_MARKED_GENERATIONS {
                marks.pop_front();
            }
            marks.len() - 1
        }
    };
    update(&mut marks[index]);
}

/// 每个候选起播前登记，locator 是它的直链、文件路径或缓存键。HLS、播放缓存和本地文件不经
/// RemoteAudioSource，不登记的话前一个直链候选的 403 会被算到它们头上
pub fn note_playback_candidate(generation: u64, locator: &str) {
    update_mark(generation, |mark| {
        mark.opened = Some(locator.to_owned());
        mark.forbidden = None;
    });
}

/// 已经换成别的候选时，旧候选迟到的拒绝不再记
fn note_remote_forbidden(generation: u64, url: &str) {
    update_mark(generation, |mark| {
        if mark.opened.as_deref().is_none_or(|opened| opened == url) {
            mark.forbidden = Some(url.to_owned());
        }
    });
}

/// 这次播放请求正在拉的远程直链是否被远端明确 403 过
pub fn forbidden_in_generation(generation: u64) -> bool {
    REMOTE_MARKS.lock().is_ok_and(|marks| {
        marks.iter().any(|mark| {
            mark.generation == generation
                && mark.forbidden.as_deref().is_some_and(|forbidden| {
                    mark.opened
                        .as_deref()
                        .is_none_or(|opened| opened == forbidden)
                })
        })
    })
}

fn summarize_remote_error(error: &dyn std::fmt::Display) -> String {
    let mut message = error.to_string();
    for scheme in ["https://", "http://"] {
        while let Some(start) = message.find(scheme) {
            let tail = &message[start..];
            let end = tail
                .find(|value: char| value.is_whitespace() || matches!(value, ')' | ']' | '}'))
                .map(|offset| start + offset)
                .unwrap_or(message.len());
            message.replace_range(start..end, "[url]");
        }
    }
    message
}

#[derive(Clone)]
pub struct RemoteAudioCache {
    cache_root: PathBuf,
    cache_dir: PathBuf,
    digest: String,
    legacy_data_path: PathBuf,
    staging: Arc<Mutex<CacheStaging>>,
    ready_path: PathBuf,
    expected_content_length: Option<u64>,
    expected_content_md5: Option<String>,
    expected_duration_ms: Option<u64>,
    max_cache_bytes: u64,
    published_path: Arc<Mutex<Option<PathBuf>>>,
    bypass_ready: Arc<AtomicBool>,
}

struct CacheStaging {
    path: Option<PathBuf>,
}

impl Drop for CacheStaging {
    fn drop(&mut self) {
        if let Some(path) = &self.path {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[derive(Clone)]
pub struct RemoteAudioSource {
    inner: Arc<RemoteAudioView>,
    pos: u64,
    access_mode: RemoteAccessMode,
    read_cancellation: Option<RemoteReadCancellation>,
}

#[derive(Clone)]
pub struct RemoteReadCancellation {
    session_cancelled: Arc<AtomicBool>,
    operation_generation: Option<(Arc<AtomicU64>, u64)>,
    /// prepare 期取消通道（代际检查 + 外部超时旗标）是否仍生效
    ///
    /// 两条通道的正当职责都只在 prepare 阶段：代际检查打断「输给更新
    /// seek 的 prepare」（seek 代际在发送命令的瞬间就递增，不解除的话
    /// 用户下一次 seek 会先把还在正常播放的会话的按需读杀死——实机日志
    /// seek 后 6 秒 next_packet fatal: remote read superseded）；外部超时
    /// 旗标解卡「等不到回包的 prepare」（回包超时与提交存在竞态窗口，
    /// 迟到的置位会无声杀死已提交的会话）。会话提交后一并解除，
    /// 生命周期只归 session_cancelled（previous.stop）管。
    operation_armed: Arc<AtomicBool>,
    /// 外部 prepare 超时取消（不改 generation，仅打断当前 prepare）
    external_cancel: Option<Arc<AtomicBool>>,
}

impl RemoteReadCancellation {
    pub fn new(
        session_cancelled: Arc<AtomicBool>,
        operation_generation: Option<(Arc<AtomicU64>, u64)>,
    ) -> Self {
        Self {
            session_cancelled,
            operation_generation,
            operation_armed: Arc::new(AtomicBool::new(true)),
            external_cancel: None,
        }
    }

    /// prepare 成功、会话即将提交时调用：
    /// 此后代际递增与迟到的 prepare 超时都不再影响本会话的读
    pub fn disarm_operation_guard(&self) {
        self.operation_armed.store(false, Ordering::Release);
    }

    pub fn with_external_cancel(mut self, flag: Arc<AtomicBool>) -> Self {
        self.external_cancel = Some(flag);
        self
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.is_cancelled_with(|| {})
    }

    /// `between_reads` 在两次读取之间执行，测试用它固定会话恰好在这时提交
    fn is_cancelled_with(&self, between_reads: impl FnOnce()) -> bool {
        if self.session_cancelled.load(Ordering::Acquire) {
            return true;
        }
        // prepare 期专属的两条取消通道，提交后一并失效
        let interrupted = self
            .external_cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
            || self
                .operation_generation
                .as_ref()
                .is_some_and(|(generation, expected)| {
                    generation.load(Ordering::Acquire) != *expected
                });
        between_reads();
        // 守卫放在最后读：先读的话，两次读取之间会话提交、用户又跳转，就会误停正在播放的会话
        interrupted && self.operation_armed.load(Ordering::Acquire)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RemoteAccessMode {
    StandardSeekable,
    /// 长内容首播：顺序读，不向 demuxer 暴露长度/可 seek，避免扫尾部 moov
    LongFormProgressive,
    FragmentedProgressive,
    FragmentedSeekable,
}

impl RemoteAccessMode {
    fn for_url(url: &str, duration_hint_ms: u64) -> Self {
        if is_fragmented_mp4_url(url) {
            Self::FragmentedProgressive
        } else if duration_hint_ms >= REMOTE_LONG_FORM_DURATION_MS {
            Self::LongFormProgressive
        } else {
            Self::StandardSeekable
        }
    }

    fn is_seekable(self) -> bool {
        matches!(self, Self::StandardSeekable | Self::FragmentedSeekable)
    }

    fn demand_fetch_block_bytes(self) -> u64 {
        if matches!(self, Self::FragmentedSeekable) {
            REMOTE_FRAGMENTED_SEEK_BLOCK_BYTES
        } else {
            REMOTE_FETCH_BLOCK_BYTES
        }
    }

    /// 虚拟 body 生效时的按需块
    ///
    /// 虚拟 body 已经把起点对准目标 moof，不需要靠大块去「兜住」整段；
    /// 继续用 8MB 只会让一次 seek 卡在整块下完之前，与秒 seek 直接冲突。
    fn seek_fetch_block_bytes(self) -> u64 {
        REMOTE_FETCH_BLOCK_BYTES
    }
}

/// 一个解码器看到的流：下载与缓存在 `shared` 里共用，逻辑↔物理地址的映射各自一份。
///
/// 换输出设备时旧解码器还开着，新会话没建成要由它接着读：映射若也共用，
/// 新会话改过的落点会让它读到别处的字节。
struct RemoteAudioView {
    shared: Arc<RemoteAudioInner>,
    /// demuxer 打开阶段：对 isomp4 隐藏 seekable，避免扫完整 mdat
    demuxer_open_sequential: AtomicBool,
    /// 虚拟 body：逻辑 header_end 对应的远端 moof 起点；0 表示关闭
    virtual_body_origin: AtomicU64,
}

impl RemoteAudioView {
    fn new(shared: Arc<RemoteAudioInner>, demuxer_open_sequential: bool) -> Arc<Self> {
        Arc::new(Self {
            shared,
            demuxer_open_sequential: AtomicBool::new(demuxer_open_sequential),
            virtual_body_origin: AtomicU64::new(0),
        })
    }
}

impl std::ops::Deref for RemoteAudioView {
    type Target = RemoteAudioInner;

    fn deref(&self) -> &RemoteAudioInner {
        &self.shared
    }
}

struct RemoteAudioInner {
    client: reqwest::Client,
    url: String,
    referer: String,
    total_len: u64,
    /// 首个 mdat/moof 起点；长内容虚拟 seek 时逻辑头长度
    header_end: AtomicU64,
    prefetch_window: PrefetchWindow,
    cache: Mutex<Vec<CachedSegment>>,
    disk_ranges: Mutex<Vec<CachedRange>>,
    /// 在途 range 请求注册表（key=起始物理偏移）：需求读与预取共享，
    /// 同一块只允许一个请求在途，后来者等待并共享缓存结果
    in_flight: Mutex<HashMap<u64, Arc<InflightFetch>>>,
    range_available: Condvar,
    /// 需求读在网计数：预取 lane 看到非零时暂缓发起新请求（需求读优先）
    demand_fetches: AtomicUsize,
    last_read_pos: Mutex<u64>,
    /// 保护尾部 moov/sidx：seek 重开 demuxer 时不可被 trim 掉
    protected_ranges: Mutex<Vec<CachedRange>>,
    disk_cache: Option<RemoteAudioCache>,
    cache_finalize_started: AtomicBool,
    /// 预取世代：seek 时 +1，旧预取任务看到后立刻停
    prefetch_epoch: AtomicU64,
    prefetch_lanes: Mutex<PrefetchLanes>,
    /// 远端已明确拒绝访问（HTTP 403/401，直链过期/风控）：
    /// 该状态对本直链是永久的，置位后停止一切新预取，
    /// 避免每次读都重新孵化注定 403 的后台请求
    remote_forbidden: AtomicBool,
    /// 粗粒度时间→字节映射（来自 sidx 或线性估算），长内容 seek 用
    seek_index: Mutex<Option<RemoteSeekIndex>>,
    /// 近期实测下行吞吐 EWMA（bytes/s）；0 表示尚无样本。
    /// 成功请求按 bytes/elapsed 混入；超时失败只允许向下修正（上界样本）
    throughput_ewma_bps: AtomicU64,
    /// 媒体码率估算（bytes/s，total_len/duration_hint）；0 表示未知。
    /// 与单连接吞吐相比，决定要开几条预取连接
    bitrate_bps: u64,
    /// 远端（代理）只接受的最大区间；0 表示没有限制。416 缩块成功后记下，本次播放后续的块不再先撞一次 416
    range_block_cap: AtomicU64,
    playback_generation: Arc<AtomicU64>,
    expected_generation: u64,
}

/// 粗粒度 seek 索引：用 sidx 或线性比例估算目标字节
#[derive(Clone, Debug)]
struct RemoteSeekIndex {
    duration_ms: u64,
    entries: Vec<SeekIndexEntry>,
    /// 条目时间是 sidx 给的分片真实起点；线性估算只是大致落点
    exact_times: bool,
}

#[derive(Clone, Copy, Debug)]
struct SeekIndexEntry {
    time_ms: u64,
    byte_offset: u64,
}

impl RemoteAudioInner {
    fn throughput_bps(&self) -> u64 {
        self.throughput_ewma_bps.load(Ordering::Acquire)
    }

    /// 成功请求样本混入 EWMA。读-改-写竞态最多丢一个样本，无碍估计收敛
    fn record_fetch_success(&self, bytes: u64, elapsed_ms: u64) {
        let sample = throughput_sample_bps(bytes, elapsed_ms);
        let old = self.throughput_ewma_bps.load(Ordering::Acquire);
        self.throughput_ewma_bps
            .store(ewma_bps_after_success(old, sample), Ordering::Release);
    }

    /// 超时/中断失败：requested/elapsed 是真实吞吐的上界，只向下修正估计
    fn record_fetch_failure(&self, requested_bytes: u64, elapsed_ms: u64) {
        let old = self.throughput_ewma_bps.load(Ordering::Acquire);
        self.throughput_ewma_bps.store(
            ewma_bps_after_failure(old, requested_bytes, elapsed_ms),
            Ordering::Release,
        );
    }

    fn limit_range_block(&self, accepted_len: u64) {
        let _ = self
            .range_block_cap
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |cap| {
                (cap == 0 || accepted_len < cap).then_some(accepted_len)
            });
    }

    fn capped_block_bytes(&self, len: u64) -> u64 {
        match self.range_block_cap.load(Ordering::Acquire) {
            0 => len,
            cap => len.min(cap),
        }
    }

    fn playback_cancelled(&self) -> bool {
        self.playback_generation.load(Ordering::Acquire) != self.expected_generation
    }

    fn ensure_playback_current(&self) -> io::Result<()> {
        if self.playback_cancelled() {
            Err(io::Error::other("playback request superseded"))
        } else {
            Ok(())
        }
    }
}

struct CachedSegment {
    start: u64,
    data: Vec<u8>,
}

/// 单个在途 range 请求的登记项。
///
/// 为什么需要它：此前需求读与预取互不知道对方在途——需求读 claim 失败只等
/// 800ms 就强抢重发，同一 range 被拉两次，慢链路上带宽直接减半（实机日志
/// 同 range 两个响应）。登记后后来者改为等待首个请求完成并共享缓存结果。
struct InflightFetch {
    /// 请求覆盖的物理区间尾（含端点）：判断任意偏移是否已被在途请求覆盖。
    /// 原子化：需求读折半重试时收缩该边界，让 (新末尾, 旧末尾] 上的等待方
    /// 立即退出等待、自行 claim，不悬挂在别人的重试循环上
    end: AtomicU64,
    /// 请求结束（成功数据已入缓存 / 失败 / 被代际作废）后置位，
    /// 配合 range_available 唤醒共享等待方
    done: AtomicBool,
}

/// 需求读在网计数守卫：用 Drop 保证错误路径也能归零计数
struct DemandFetchGuard<'a> {
    inner: &'a RemoteAudioInner,
}

impl<'a> DemandFetchGuard<'a> {
    fn new(inner: &'a RemoteAudioInner) -> Self {
        inner.demand_fetches.fetch_add(1, Ordering::AcqRel);
        Self { inner }
    }
}

impl Drop for DemandFetchGuard<'_> {
    fn drop(&mut self) {
        self.inner.demand_fetches.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone, Copy)]
struct CachedRange {
    start: u64,
    end: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PrefetchWindow {
    low_water_bytes: u64,
    target_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CacheMarker {
    Legacy {
        content_length: u64,
    },
    Validated {
        content_length: u64,
        sha256: String,
        file_name: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HttpByteRange {
    start: u64,
    end: u64,
    total: u64,
}

#[derive(Clone)]
struct ValidatedCacheFile {
    content_length: u64,
    sha256: String,
}

#[derive(Clone)]
struct ValidatedCacheStamp {
    content_length: u64,
    modified: SystemTime,
    sha256: String,
}

#[cfg(test)]
mod streaming_tests;
#[cfg(test)]
mod tests;
