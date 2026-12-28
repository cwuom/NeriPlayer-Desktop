//! cpal 输出流构建与渲染回调

use super::*;

pub(super) fn wait_until_ready(
    shared: &PlaybackShared,
    playback_generation: &AtomicU64,
    expected_generation: u64,
    operation_generation: Option<&GenerationToken>,
    prepare_cancel: &AtomicBool,
) -> Result<(), String> {
    let started = Instant::now();
    let mut guard = shared
        .wake_lock
        .lock()
        .map_err(|_| "Playback ready lock poisoned".to_string())?;
    while shared.buffering.load(Ordering::Acquire) {
        ensure_preparation_current(
            playback_generation,
            expected_generation,
            operation_generation,
        )?;
        if shared.cancelled.load(Ordering::Acquire) || prepare_cancel.load(Ordering::Acquire) {
            return Err(if prepare_cancel.load(Ordering::Acquire) {
                "Timed out waiting for decoded audio".into()
            } else {
                PLAYBACK_SUPERSEDED.into()
            });
        }
        if started.elapsed() >= COMMAND_TIMEOUT {
            return Err("Timed out waiting for decoded audio".into());
        }
        guard = shared
            .wake
            .wait_timeout(guard, READY_POLL)
            .map_err(|_| "Playback ready lock poisoned".to_string())?
            .0;
    }
    ensure_preparation_current(
        playback_generation,
        expected_generation,
        operation_generation,
    )?;
    if prepare_cancel.load(Ordering::Acquire) {
        return Err("Timed out waiting for decoded audio".into());
    }
    Ok(())
}

/// 会话持有的输出流：cpal 共享流，或 Windows 上的 WASAPI 独占流
pub(super) enum OutputStream {
    Shared(SharedStream),
    #[cfg(target_os = "windows")]
    Exclusive(super::wasapi_exclusive::ExclusiveStream),
    /// 旧流已提前释放：同一设备上的新流要等它让出设备才打得开
    /// （独占流占着设备时谁都打不开；共享流还在时，端点关闭“独占优先”就初始化不了独占；
    /// 直连的 ALSA PCM 多半也只能打开一次）
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    Released,
}

pub(super) struct SharedStream {
    stream: Stream,
    /// 不经声音服务器、直接打开的 ALSA PCM 名
    #[cfg(target_os = "linux")]
    direct_pcm: Option<String>,
}

impl OutputStream {
    pub(super) fn play(&self) -> Result<(), String> {
        match self {
            Self::Shared(shared) => shared
                .stream
                .play()
                .map_err(|error| format!("Could not start audio output: {error}")),
            #[cfg(target_os = "windows")]
            Self::Exclusive(stream) => stream.play(),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Released => Err("Audio output was released".into()),
        }
    }

    pub(super) fn pause(&self) -> Result<(), String> {
        match self {
            Self::Shared(shared) => shared.stream.pause().map_err(|error| error.to_string()),
            #[cfg(target_os = "windows")]
            Self::Exclusive(stream) => stream.pause(),
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            Self::Released => Ok(()),
        }
    }

    /// 流已经让出设备（之后的重建失败了也会停在这个状态）
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    pub(super) fn is_released(&self) -> bool {
        matches!(self, Self::Released)
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    pub(super) fn is_released(&self) -> bool {
        false
    }

    /// 是否独占着输出设备：Windows 独占流，或 Linux 上直接打开、别人再打不开的 ALSA PCM
    #[cfg(target_os = "windows")]
    pub(super) fn holds_device_exclusively(&self) -> bool {
        matches!(self, Self::Exclusive(_))
    }

    /// dmix 之类能同时打开多次的 PCM 不算独占，经声音服务器的流不做探测
    #[cfg(target_os = "linux")]
    pub(super) fn holds_device_exclusively(&self) -> bool {
        matches!(self, Self::Shared(shared)
            if shared.direct_pcm.as_deref().is_some_and(playback_pcm_busy))
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    pub(super) fn holds_device_exclusively(&self) -> bool {
        false
    }

    /// 释放独占流占着的设备（drop 会停掉渲染线程并归还端点）；共享流不受影响。
    /// 返回是否真的释放了
    pub(super) fn release_exclusive(&mut self) -> bool {
        self.release_before_reopen(false)
    }

    /// 为即将打开的新流让出设备。新流要独占时共享流也得先关：
    /// WASAPI 在端点关闭“独占优先”时，只要还有共享流就初始化不了独占，会静默回退共享。
    /// 返回是否真的释放了
    pub(super) fn release_before_reopen(&mut self, next_exclusive: bool) -> bool {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        if !matches!(self, Self::Released)
            && release_needed(self.holds_device_exclusively(), next_exclusive)
        {
            self.close();
            return true;
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        let _ = next_exclusive;
        false
    }

    /// 关掉流并归还设备
    #[cfg(target_os = "windows")]
    pub(super) fn close(&mut self) {
        *self = Self::Released;
    }

    /// 关掉流并归还设备
    ///
    /// ALSA 流坏在写入途中时，cpal 的渲染线程一直重试写入、不再理会停止信号，直接 drop 会让
    /// 控制线程永远等它退出。所以放到独立线程里关；正常的流立刻就能关完，等它关完再返回，
    /// 接下来才能重新打开同一个设备
    #[cfg(target_os = "linux")]
    pub(super) fn close(&mut self) {
        // 只为把流带进关流线程，在那里 drop
        struct AlsaStream(#[allow(dead_code)] Stream);
        // SAFETY: cpal 为了照顾其他平台把 Stream 一律标成 !Send；ALSA 的流只有渲染线程句柄、
        // PCM 句柄和唤醒管道，都允许跨线程使用，交出去之后本线程不再持有它
        unsafe impl Send for AlsaStream {}

        if let Self::Shared(shared) = std::mem::replace(self, Self::Released) {
            if !drop_within(AlsaStream(shared.stream), STREAM_CLOSE_WAIT) {
                log::warn!(target: "cpal-output", "output stream did not close in time, leaving it to a background thread");
            }
        }
    }

    /// 其他平台上流随会话一起 drop
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    pub(super) fn close(&mut self) {}
}

#[cfg(target_os = "linux")]
const STREAM_CLOSE_WAIT: Duration = Duration::from_millis(500);

/// 在独立线程里 drop，最多等 `limit`；返回是否已经 drop 完，没完的留给那个线程继续
#[cfg(any(target_os = "linux", test))]
pub(super) fn drop_within<T: Send + 'static>(value: T, limit: Duration) -> bool {
    let (done, dropped) = mpsc::channel::<()>();
    let spawned = thread::Builder::new()
        .name("audio-close".into())
        .spawn(move || {
            drop(value);
            drop(done);
        });
    // 线程起不来时闭包连同 value 已经在本线程 drop
    spawned.is_err() || dropped.recv_timeout(limit) != Err(mpsc::RecvTimeoutError::Timeout)
}

#[cfg(any(target_os = "windows", target_os = "linux", test))]
fn release_needed(holds_exclusive: bool, next_exclusive: bool) -> bool {
    holds_exclusive || next_exclusive
}

/// 输出流实际用的格式；设置页据此显示独占是否生效、采样率有没有跟着歌曲变
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputFormatInfo {
    /// 建流时请求了独占
    pub exclusive_requested: bool,
    /// 实际独占着设备；请求了却是 false，说明回退到了共享模式
    pub exclusive: bool,
    pub sample_rate_hz: u32,
    pub channels: u16,
    /// 每个样本的有效位数
    pub bit_depth: u16,
    pub float: bool,
}

impl OutputFormatInfo {
    /// 共享模式按系统混音格式输出
    pub(super) fn shared(
        sample_rate_hz: u32,
        channels: u16,
        sample_format: SampleFormat,
        exclusive_requested: bool,
    ) -> Self {
        Self {
            exclusive_requested,
            exclusive: false,
            sample_rate_hz,
            channels,
            bit_depth: u16::try_from(sample_format.sample_size() * 8).unwrap_or(0),
            float: sample_format.is_float(),
        }
    }

    #[cfg(any(target_os = "windows", test))]
    pub(super) fn exclusive(
        format: super::exclusive_format::ExclusiveFormat,
        sample_rate_hz: u32,
        channels: u16,
    ) -> Self {
        Self {
            exclusive_requested: true,
            exclusive: true,
            sample_rate_hz,
            channels,
            bit_depth: format.valid_bits,
            float: format.kind == super::exclusive_format::ExclusiveSampleKind::F32,
        }
    }
}

/// 正在出声的会话发布的输出格式，带会话的输出编号
///
/// 控制线程在会话提交、换设备后发布；会话停止或让出设备时立即撤下自己那份。
/// 编号用来区分会话：交叉淡化时旧会话在新会话提交之后才停，不能撤掉新会话的格式
pub(super) struct OutputFormatSlot(Mutex<Option<(u64, OutputFormatInfo)>>);

impl OutputFormatSlot {
    pub(super) const fn new() -> Self {
        Self(Mutex::new(None))
    }

    fn current(&self) -> Option<OutputFormatInfo> {
        self.lock().as_ref().map(|(_, format)| format.clone())
    }

    /// 与当前会话对齐；没有会话或输出流已经让出设备时传 None
    fn publish(&self, active: Option<(u64, &OutputFormatInfo)>) {
        let mut slot = self.lock();
        let unchanged = match (slot.as_ref(), active) {
            (Some((id, format)), Some((next_id, next))) => *id == next_id && format == next,
            (None, None) => true,
            _ => false,
        };
        if !unchanged {
            *slot = active.map(|(id, format)| (id, format.clone()));
        }
    }

    fn withdraw(&self, id: u64) {
        let mut slot = self.lock();
        if slot.as_ref().is_some_and(|(published, _)| *published == id) {
            *slot = None;
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<(u64, OutputFormatInfo)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

static ACTIVE_OUTPUT_FORMAT: OutputFormatSlot = OutputFormatSlot::new();
static NEXT_OUTPUT_ID: AtomicU64 = AtomicU64::new(1);

/// 正在用的输出格式；没有会话（还没播放、已停止、重建失败）时为 None
pub fn active_output_format() -> Option<OutputFormatInfo> {
    ACTIVE_OUTPUT_FORMAT.current()
}

pub(super) fn next_output_id() -> u64 {
    NEXT_OUTPUT_ID.fetch_add(1, Ordering::Relaxed)
}

pub(super) fn publish_output_format(active: Option<(u64, &OutputFormatInfo)>) {
    ACTIVE_OUTPUT_FORMAT.publish(active);
}

pub(super) fn withdraw_output_format(id: u64) {
    ACTIVE_OUTPUT_FORMAT.withdraw(id);
}

/// 建流前先定下的会话采样率；ring、时钟、重采样和音效都按它建
pub(super) struct OutputPlan {
    pub(super) sample_rate: u32,
    pub(super) format: OutputFormatInfo,
    /// 已协商好、占着设备的独占流，等会话状态建好后再交回调
    #[cfg(target_os = "windows")]
    exclusive: Option<super::wasapi_exclusive::PendingExclusiveStream>,
}

/// 请求了独占就先按音源采样率协商独占流，设备不支持该采样率时用混音格式；
/// 独占打不开（设备被占用、格式都不支持）回退共享流，采样率跟着回到混音格式
pub(super) fn plan_output(profile: &OutputDeviceProfile, source_rate: u32) -> OutputPlan {
    let mix_rate = profile.config.sample_rate.0;
    #[cfg(target_os = "windows")]
    if profile.exclusive {
        use super::exclusive_format::exclusive_sample_rates;
        use super::wasapi_exclusive::PendingExclusiveStream;
        // 默认设备也按名字找：名字就是 cpal 取的端点友好名称，与当前默认端点一致
        match PendingExclusiveStream::open(
            Some(profile.name.clone()),
            profile.follows_default,
            exclusive_sample_rates(source_rate, mix_rate),
            profile.config.channels,
        ) {
            Ok(pending) => {
                return OutputPlan {
                    sample_rate: pending.sample_rate,
                    format: OutputFormatInfo::exclusive(
                        pending.format,
                        pending.sample_rate,
                        profile.config.channels,
                    ),
                    exclusive: Some(pending),
                };
            }
            Err(error) => log::warn!(
                target: "cpal-output",
                "exclusive output unavailable on {}, falling back to shared mode: {error}",
                profile.name
            ),
        }
    }
    let sample_rate = shared_output_rate(&profile.server_rates, source_rate, mix_rate);
    OutputPlan {
        sample_rate,
        format: OutputFormatInfo::shared(
            sample_rate,
            profile.config.channels,
            profile.sample_format,
            profile.exclusive,
        ),
        #[cfg(target_os = "windows")]
        exclusive: None,
    }
}

/// 按 plan 建流：已协商好的独占流交上回调，否则建共享流（采样率即混音格式）
pub(super) fn open_output_stream(
    plan: OutputPlan,
    profile: &OutputDeviceProfile,
    shared: Arc<PlaybackShared>,
    loopback_tx: mpsc::Sender<AudioCmd>,
    playback_generation: u64,
) -> Result<OutputStream, String> {
    #[cfg(target_os = "windows")]
    if let Some(pending) = plan.exclusive {
        return attach_exclusive_stream(pending, shared, loopback_tx, playback_generation)
            .map(OutputStream::Exclusive);
    }
    let config = shared_stream_config(&profile.config, plan.sample_rate, profile.via_sound_server);
    let built = build_output_stream(
        &profile.device,
        &config,
        profile.sample_format,
        Arc::clone(&shared),
        loopback_tx.clone(),
        playback_generation,
    );
    // 个别驱动不接受指定的缓冲时长：退回系统默认，至少还能出声
    let built = match built {
        Err(error) if config.buffer_size != cpal::BufferSize::Default => {
            log::warn!(
                target: "cpal-output",
                "output with a {:?} frame buffer failed, retrying with the default buffer: {error}",
                config.buffer_size
            );
            let fallback = StreamConfig {
                buffer_size: cpal::BufferSize::Default,
                ..config
            };
            build_output_stream(
                &profile.device,
                &fallback,
                profile.sample_format,
                shared,
                loopback_tx,
                playback_generation,
            )
        }
        other => other,
    };
    built.map(|stream| {
        OutputStream::Shared(SharedStream {
            stream,
            #[cfg(target_os = "linux")]
            direct_pcm: (!profile.via_sound_server).then(|| profile.name.clone()),
        })
    })
}

/// 共享模式设备缓冲的时长。WASAPI 默认只给一个引擎周期（约 10ms），CPU 一忙渲染线程晚醒一次就断音；
/// 放宽到 50ms，偶尔晚醒也有余量。延迟由回调时间戳实测补偿，进度显示不受影响
const WINDOWS_SHARED_BUFFER_MS: u32 = 50;

/// 经 PipeWire / PulseAudio 输出时的设备缓冲时长。cpal 在 ALSA 上默认 25 ms 周期、100 ms 缓冲，
/// 经声音服务器的 ALSA 插件时中间还隔着一层客户端线程：线程晚醒几十毫秒，插件就整个周期补静音。
/// 同样的 25/100 ms 参数下 aplay 也会这样断续，200 ms 时不再出现。取 200 ms（GStreamer
/// pulsesink 的默认值），周期 50 ms；延迟同样由回调时间戳补偿
const SOUND_SERVER_BUFFER_MS: u32 = 200;

/// 共享流要的设备缓冲时长，None 表示用 cpal 的默认值。直连的 ALSA 设备（含 dmix）保持默认：
/// 它们的缓冲由驱动或 dmix 配置决定，不一定接受指定的大小
pub(super) fn shared_buffer_ms(via_sound_server: bool) -> Option<u32> {
    if cfg!(target_os = "windows") {
        Some(WINDOWS_SHARED_BUFFER_MS)
    } else if cfg!(target_os = "linux") && via_sound_server {
        Some(SOUND_SERVER_BUFFER_MS)
    } else {
        None
    }
}

/// cpal 在 ALSA 上给固定大小的缓冲划分的周期数
const ALSA_PERIODS_PER_BUFFER: u32 = 4;

/// 指定缓冲时长对应的帧数。cpal 在 ALSA 上把周期设为缓冲的 1/4（向下取整），再要求缓冲正好等于
/// 请求值；声音服务器的 ALSA 插件只接受整数个周期，除不尽就报 EINVAL。22050 Hz 的 200 ms 是
/// 4410 帧，每次开流都先失败一次再退回默认缓冲（#175），所以 Linux 上取成 4 的倍数
fn shared_buffer_frames(sample_rate: u32, ms: u32) -> u32 {
    let frames = sample_rate.max(1) * ms / 1_000;
    if cfg!(target_os = "linux") {
        frames - frames % ALSA_PERIODS_PER_BUFFER
    } else {
        frames
    }
}

/// 共享流的实际参数：会话采样率，按平台和输出路径再要一块更大的设备缓冲
pub(super) fn shared_stream_config(
    base: &StreamConfig,
    sample_rate: u32,
    via_sound_server: bool,
) -> StreamConfig {
    let buffer_size = match shared_buffer_ms(via_sound_server) {
        Some(ms) => cpal::BufferSize::Fixed(shared_buffer_frames(sample_rate, ms)),
        None => base.buffer_size,
    };
    StreamConfig {
        channels: base.channels,
        sample_rate: cpal::SampleRate(sample_rate),
        buffer_size,
    }
}

/// 设备失效时与 cpal 错误回调一致：进入重缓冲，并向控制线程报告一次 DeviceLost。
/// 返回这次是不是第一次报告
fn report_device_lost(
    shared: &Arc<PlaybackShared>,
    loopback_tx: &mpsc::Sender<AudioCmd>,
    playback_generation: u64,
    device_removed: bool,
) -> bool {
    shared.begin_rebuffering();
    let first = !shared.device_lost.swap(true, Ordering::AcqRel);
    if first {
        let _ = loopback_tx.send(AudioCmd::DeviceLost {
            playback_generation,
            session_cancelled: Arc::clone(&shared.cancelled),
            device_removed,
        });
    }
    first
}

/// cpal 报告流出错（拔耳机、蓝牙断连等）：向控制线程上报一次 DeviceLost，由它以默认设备
/// 原地重建会话。运行在渲染线程，上报是无界通道的 send，不会等待
///
/// ALSA 上设备没了以后，cpal 的渲染线程会不停重试并每次都回调到这里：日志只写第一次，
/// 每次都歇一下，免得实时线程占满 CPU、超过 RLIMIT_RTTIME 后整个进程被内核结束
pub(super) fn handle_stream_error(
    shared: &Arc<PlaybackShared>,
    loopback_tx: &mpsc::Sender<AudioCmd>,
    playback_generation: u64,
    error: &cpal::StreamError,
) {
    let device_removed = matches!(error, cpal::StreamError::DeviceNotAvailable);
    if report_device_lost(shared, loopback_tx, playback_generation, device_removed) {
        log::error!(target: "cpal-output", "stream error: {error}");
    }
    thread::sleep(STREAM_ERROR_BACKOFF);
}

#[cfg(target_os = "windows")]
fn attach_exclusive_stream(
    pending: super::wasapi_exclusive::PendingExclusiveStream,
    shared: Arc<PlaybackShared>,
    loopback_tx: mpsc::Sender<AudioCmd>,
    playback_generation: u64,
) -> Result<super::wasapi_exclusive::ExclusiveStream, String> {
    use super::wasapi_exclusive::ExclusiveBuffer;
    let callback_shared = Arc::clone(&shared);
    let mut chain = OutputChain::new(&shared);
    pending.attach(
        move |buffer| match buffer {
            ExclusiveBuffer::F32(output) => render_output(
                &callback_shared,
                output,
                &mut chain,
                &metrics::OUTPUT_METRICS,
            ),
            ExclusiveBuffer::I32(output) => render_output(
                &callback_shared,
                output,
                &mut chain,
                &metrics::OUTPUT_METRICS,
            ),
            ExclusiveBuffer::I16(output) => render_output(
                &callback_shared,
                output,
                &mut chain,
                &metrics::OUTPUT_METRICS,
            ),
        },
        move |error: super::wasapi_exclusive::ExclusiveStreamError| {
            log::error!(target: "cpal-output", "exclusive stream error: {}", error.message);
            report_device_lost(
                &shared,
                &loopback_tx,
                playback_generation,
                error.device_removed,
            );
        },
    )
}

pub(super) fn build_output_stream(
    device: &cpal::Device,
    config: &StreamConfig,
    sample_format: SampleFormat,
    shared: Arc<PlaybackShared>,
    loopback_tx: mpsc::Sender<AudioCmd>,
    playback_generation: u64,
) -> Result<Stream, String> {
    match sample_format {
        SampleFormat::I8 => {
            build_typed_stream::<i8>(device, config, shared, loopback_tx, playback_generation)
        }
        SampleFormat::I16 => {
            build_typed_stream::<i16>(device, config, shared, loopback_tx, playback_generation)
        }
        SampleFormat::I32 => {
            build_typed_stream::<i32>(device, config, shared, loopback_tx, playback_generation)
        }
        SampleFormat::I64 => {
            build_typed_stream::<i64>(device, config, shared, loopback_tx, playback_generation)
        }
        SampleFormat::U8 => {
            build_typed_stream::<u8>(device, config, shared, loopback_tx, playback_generation)
        }
        SampleFormat::U16 => {
            build_typed_stream::<u16>(device, config, shared, loopback_tx, playback_generation)
        }
        SampleFormat::U32 => {
            build_typed_stream::<u32>(device, config, shared, loopback_tx, playback_generation)
        }
        SampleFormat::U64 => {
            build_typed_stream::<u64>(device, config, shared, loopback_tx, playback_generation)
        }
        SampleFormat::F32 => {
            build_typed_stream::<f32>(device, config, shared, loopback_tx, playback_generation)
        }
        SampleFormat::F64 => {
            build_typed_stream::<f64>(device, config, shared, loopback_tx, playback_generation)
        }
        other => Err(format!("Unsupported output sample format: {other}")),
    }
}

fn build_typed_stream<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    shared: Arc<PlaybackShared>,
    loopback_tx: mpsc::Sender<AudioCmd>,
    playback_generation: u64,
) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let callback_shared = Arc::clone(&shared);
    let mut chain = OutputChain::new(&shared);
    // 第一次回调时在渲染线程上提升优先级，随回调一起在该线程上释放
    #[cfg(target_os = "windows")]
    let mut priority: Option<super::render_priority::RenderPriority> = None;
    #[cfg(target_os = "linux")]
    let mut priority_requested = false;
    device
        .build_output_stream(
            config,
            move |output: &mut [T], info: &cpal::OutputCallbackInfo| {
                #[cfg(target_os = "windows")]
                if priority.is_none() {
                    let raised = super::render_priority::RenderPriority::raise("shared");
                    log::info!(target: "cpal-output", "shared render thread priority={}", raised.label());
                    priority = Some(raised);
                }
                // Linux 由后台线程代为申请实时调度，回调里只交出线程号
                #[cfg(target_os = "linux")]
                if !priority_requested {
                    priority_requested = true;
                    super::render_priority::request_realtime("shared");
                }
                let stamp = info.timestamp();
                start_gate::record_callback(
                    stamp
                        .playback
                        .duration_since(&stamp.callback)
                        .and_then(|latency| u64::try_from(latency.as_nanos()).ok()),
                );
                render_output(
                    &callback_shared,
                    output,
                    &mut chain,
                    &metrics::OUTPUT_METRICS,
                );
            },
            move |error| handle_stream_error(&shared, &loopback_tx, playback_generation, &error),
            None,
        )
        .map_err(|error| format!("Could not build audio output: {error}"))
}

/// 输出回调独占的处理状态，建流时一次分配，回调里只复用
pub(super) struct OutputChain {
    vocals: VocalMixer,
    stretcher: PitchShifter,
    effects: EffectsProcessor,
    dsp: DspProcessor,
    scratch: Vec<f32>,
    /// 时钟按整微秒推进，余下的零头留到下一次回调，长时间播放不累积偏差
    clock_remainder_us: f64,
    /// 上一次回调结束时实际用到的增益；音量和淡入淡出在回调内逐帧过渡过去，
    /// 不在回调边界上整段跳变（跳变会听到"拉链声"）
    applied_gain: Option<f32>,
    /// 写进设备前的最后一道：超出满幅的部分平滑压下，代替硬削波
    limiter: SafetyLimiter,
    live_audio_session: u64,
}

impl OutputChain {
    pub(super) fn new(shared: &PlaybackShared) -> Self {
        let channels = shared.channels.max(1);
        Self {
            vocals: shared.effects.karaoke.mixer(&shared.vocals),
            stretcher: PitchShifter::new(
                channels,
                shared.sample_rate,
                shared
                    .effects
                    .snapshot()
                    .effective_pitch(shared.speed.load()),
            ),
            dsp: DspProcessor::new(
                channels,
                shared.sample_rate,
                Arc::clone(&shared.effects.dsp),
            ),
            effects: EffectsProcessor::new(
                channels,
                shared.sample_rate,
                Arc::clone(&shared.effects),
                Arc::clone(&shared.loudness),
                RENDER_CHUNK_FRAMES,
            ),
            scratch: vec![0.0; RENDER_CHUNK_FRAMES * channels],
            clock_remainder_us: 0.0,
            applied_gain: None,
            limiter: SafetyLimiter::new(channels, shared.sample_rate, RENDER_CHUNK_FRAMES),
            live_audio_session: shared.clock.live_audio.new_session(),
        }
    }
}

/// 输出回调主体：经变速器从 ring 取帧，过音效后写入设备缓冲，推进时钟并记录指标
///
/// 运行在设备回调线程：只用原子操作和预分配的状态，不加锁、不分配。
/// 倍速、独立音调和音效参数都在这里实时生效，改它们不需要重建解码会话
/// 播放中途取空 ring 记一次欠载；解码已结束后自然排空不算。
pub(super) fn render_output<T>(
    shared: &PlaybackShared,
    output: &mut [T],
    chain: &mut OutputChain,
    counters: &OutputMetrics,
) where
    T: SizedSample + FromSample<f32>,
{
    let channels = shared.channels.max(1);
    start_gate::record_buffer(
        shared.buffered_frames(),
        shared.sample_rate,
        shared.finished.load(Ordering::Acquire),
    );
    let silence = T::from_sample(0.0);
    // 直接写静音，不交给 render_music：它会再读一次 paused，恰好在两次之间放行的话会绕过下面的起播闸门
    if shared.paused.load(Ordering::Acquire) {
        output.fill(silence);
        chain.applied_gain = None;
        shared.clock.live_audio.invalidate(chain.live_audio_session);
        counters.record_callback(0, 0, false, 0);
        return;
    }
    let frames = output.len() / channels;
    // 定时起播：闸门放行前只写静音，时钟不走，首个音乐样本落在计划的那一帧
    let prefix =
        start_gate::silent_prefix_frames(metrics::monotonic_ns(), frames, shared.sample_rate);
    if prefix >= frames {
        shared.clock.live_audio.invalidate(chain.live_audio_session);
        output.fill(silence);
        counters.record_callback(0, 0, false, 0);
        return;
    }
    output[..prefix * channels].fill(silence);
    let mut rest = &mut output[prefix * channels..];
    let shift = start_gate::take_shift(rest.len() / channels);
    if prefix > 0 || shift != 0 {
        shared.clock.live_audio.invalidate(chain.live_audio_session);
    }
    if shift > 0 {
        let inserted = usize::try_from(shift).unwrap_or(0) * channels;
        rest[..inserted].fill(silence);
        rest = &mut rest[inserted..];
    } else if shift < 0 {
        let wanted = usize::try_from(-shift).unwrap_or(0);
        let skipped = skip_frames(shared, chain, wanted);
        start_gate::defer_skip(wanted - skipped);
    }
    render_music(shared, rest, chain, counters);
}

/// 提前播放时直接丢掉 ring 里的样本，时钟随之前进，保持与房间时间轴一致
fn skip_frames(shared: &PlaybackShared, chain: &mut OutputChain, frames: usize) -> usize {
    let channels = shared.channels.max(1);
    let chunk_frames = (chain.scratch.len() / channels).max(1);
    let mut left = frames;
    let mut skipped = 0usize;
    while left > 0 {
        let take = left.min(chunk_frames);
        let popped = shared
            .ring
            .pop_frames(&mut chain.scratch[..take * channels], channels);
        if popped == 0 {
            break;
        }
        chain.vocals.skip(popped);
        skipped += popped;
        left -= popped.min(left);
    }
    let skipped_us = skipped as u64 * 1_000_000 / u64::from(shared.sample_rate.max(1));
    shared
        .clock
        .position_us
        .fetch_add(skipped_us, Ordering::AcqRel);
    skipped
}

/// 一次回调内从上次增益线性走到这次的目标增益，最后一帧正好落在目标上
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct GainRamp {
    start: f32,
    step: f32,
}

impl GainRamp {
    pub(super) fn new(start: f32, target: f32, frames: usize) -> Self {
        let step = if frames == 0 || !start.is_finite() || !target.is_finite() {
            0.0
        } else {
            (target - start) / frames as f32
        };
        Self {
            start: if step == 0.0 { target } else { start },
            step,
        }
    }

    pub(super) fn at(self, frame: usize) -> f32 {
        self.start + self.step * (frame + 1) as f32
    }
}

fn render_music<T>(
    shared: &PlaybackShared,
    output: &mut [T],
    chain: &mut OutputChain,
    counters: &OutputMetrics,
) where
    T: SizedSample + FromSample<f32>,
{
    let OutputChain {
        vocals,
        stretcher,
        effects,
        dsp,
        scratch,
        clock_remainder_us,
        applied_gain,
        limiter,
        live_audio_session,
    } = chain;
    let started_ns = metrics::monotonic_ns();
    let silence = T::from_sample(0.0);
    if shared.paused.load(Ordering::Acquire) || shared.buffering.load(Ordering::Acquire) {
        output.fill(silence);
        // 静音期间没有在用的增益，重新出声时从当时的目标增益起步
        *applied_gain = None;
        shared.clock.live_audio.invalidate(*live_audio_session);
        counters.record_callback(
            0,
            0,
            false,
            metrics::monotonic_ns().saturating_sub(started_ns),
        );
        return;
    }

    let channels = shared.channels.max(1);
    let speed = shared.speed.load();
    let pitch = shared.effects.snapshot().effective_pitch(speed);
    let draining = shared.finished.load(Ordering::Acquire);
    let target_gain = shared.volume.load() * shared.fade_gain.load();
    // 暂停时设备不回调，上面的静音分支清不到；恢复时由 resume 标记
    if shared.gain_reset.swap(false, Ordering::AcqRel) {
        *applied_gain = None;
    }
    let ramp = GainRamp::new(
        applied_gain.unwrap_or(target_gain),
        target_gain,
        output.len() / channels,
    );
    *applied_gain = Some(target_gain);
    let mut frame_offset = 0usize;
    let mut pull = |target: &mut [f32]| {
        let frames = shared.ring.pop_frames(target, channels);
        vocals.process(&mut target[..frames * channels], channels);
        frames
    };
    let mut rendered_frames = 0usize;
    let mut media_frames = 0.0f64;
    let mut silent_frames = 0usize;
    let chunk_samples = (scratch.len() / channels * channels).max(channels);
    for chunk in output.chunks_mut(chunk_samples) {
        let frames = chunk.len() / channels;
        let chunk_start = frame_offset;
        frame_offset += frames;
        if silent_frames > 0 {
            chunk.fill(silence);
            silent_frames += frames;
            continue;
        }
        let rendered = stretcher.render(
            &mut scratch[..frames * channels],
            speed,
            pitch,
            draining,
            &mut pull,
        );
        let filled = rendered.frames * channels;
        effects.process(&mut scratch[..filled]);
        dsp.process(&mut scratch[..filled]);
        for (frame, samples) in scratch[..filled].chunks_exact_mut(channels).enumerate() {
            let gain = ramp.at(chunk_start + frame);
            for sample in samples {
                *sample *= gain;
            }
        }
        limiter.process(&mut scratch[..filled]);
        shared.clock.live_audio.capture(
            *live_audio_session,
            &scratch[..filled],
            channels,
            shared.sample_rate,
        );
        for (target, value) in chunk[..filled]
            .iter_mut()
            .zip(scratch[..filled].iter().copied())
        {
            // 音效全关、没有超出满幅时样本原样直通；限幅后浮点误差可能略超 ±1，
            // clamp 兜底；NaN 的 clamp 还是 NaN，不能交给设备
            *target = T::from_sample(if value.is_finite() {
                value.clamp(-1.0, 1.0)
            } else {
                0.0
            });
        }
        chunk[filled..].fill(silence);
        rendered_frames += rendered.frames;
        media_frames += rendered.media_frames;
        if rendered.frames < frames {
            // 欠载只是数据晚到，同一条流里 ring 的数据始终连续（seek、换歌都会重建流）：
            // 变速器里已经取出的帧和叠加状态照常保留，恢复后接着放
            silent_frames = frames - rendered.frames;
            shared.clock.live_audio.invalidate(*live_audio_session);
            shared.begin_rebuffering();
            if !draining {
                start_gate::record_underrun();
            }
        }
    }
    shared
        .stretch_buffered
        .store(stretcher.buffered_frames(), Ordering::Release);
    if rendered_frames > 0 {
        let _ = shared.first_frame_ns.compare_exchange(
            0,
            started_ns.max(1),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }
    // 变速退出时的位置校正可能是负的，先并进零头，攒够正的整微秒再推进时钟
    let elapsed_us =
        media_frames * 1_000_000.0 / f64::from(shared.sample_rate) + *clock_remainder_us;
    let whole_us = elapsed_us.floor().max(0.0);
    *clock_remainder_us = elapsed_us - whole_us;
    if whole_us > 0.0 {
        shared
            .clock
            .position_us
            .fetch_add(whole_us as u64, Ordering::AcqRel);
    }
    // 交叉淡化时两个会话都在出声，增益读数只取声音占主导的那个
    let dominant = shared.fade_gain.load() >= 0.5;
    counters.record_effects(
        dominant.then(|| gain_to_millibels(effects.normalization_gain())),
        effects.take_limited_frames() + limiter.take_limited_frames(),
    );
    let underrun = silent_frames > 0 && !draining;
    counters.record_callback(
        rendered_frames,
        silent_frames,
        underrun,
        metrics::monotonic_ns().saturating_sub(started_ns),
    );
}

#[cfg(test)]
mod tests {
    use super::super::exclusive_format::EXCLUSIVE_FORMAT_CANDIDATES;
    use super::{release_needed, OutputFormatInfo, OutputFormatSlot};
    use cpal::SampleFormat;

    #[test]
    fn stopping_a_session_withdraws_only_its_own_format() {
        let slot = OutputFormatSlot::new();
        let exclusive = OutputFormatInfo::exclusive(EXCLUSIVE_FORMAT_CANDIDATES[0], 44_100, 2);
        let shared = OutputFormatInfo::shared(48_000, 2, SampleFormat::F32, true);

        // 换歌时旧会话先停：设备已经让出，不能还报着 44.1k 独占
        slot.publish(Some((1, &exclusive)));
        slot.withdraw(1);
        assert_eq!(slot.current(), None);

        // 交叉淡化时新会话先提交，旧会话随后才停，不能把新会话的格式撤掉
        slot.publish(Some((3, &shared)));
        slot.withdraw(2);
        assert_eq!(slot.current(), Some(shared.clone()));

        // 换设备失败、流停在已释放状态：控制线程按 None 发布
        slot.publish(None);
        assert_eq!(slot.current(), None);
    }

    #[test]
    fn republishing_the_same_session_keeps_its_format() {
        let slot = OutputFormatSlot::new();
        let format = OutputFormatInfo::shared(48_000, 2, SampleFormat::F32, false);
        slot.publish(Some((5, &format)));
        slot.publish(Some((5, &format)));
        assert_eq!(slot.current(), Some(format.clone()));
        // 同样的格式换了会话也要记下新编号，旧会话停止时才不会误撤
        slot.publish(Some((6, &format)));
        slot.withdraw(5);
        assert_eq!(slot.current(), Some(format));
    }

    #[test]
    fn shared_output_reports_mix_format_and_whether_exclusive_was_wanted() {
        // #96：开了独占却打不开时，设置页要能看出已回退共享模式
        let fallback = OutputFormatInfo::shared(48_000, 2, SampleFormat::F32, true);
        assert!(fallback.exclusive_requested);
        assert!(!fallback.exclusive);
        assert_eq!((fallback.sample_rate_hz, fallback.channels), (48_000, 2));
        assert_eq!((fallback.bit_depth, fallback.float), (32, true));

        let shared = OutputFormatInfo::shared(44_100, 2, SampleFormat::I16, false);
        assert!(!shared.exclusive_requested);
        assert_eq!((shared.bit_depth, shared.float), (16, false));
    }

    #[test]
    fn exclusive_output_reports_negotiated_rate_and_valid_bits() {
        let [int32, int24, float32, int16] = EXCLUSIVE_FORMAT_CANDIDATES;
        let info = OutputFormatInfo::exclusive(int24, 44_100, 2);
        assert!(info.exclusive_requested && info.exclusive);
        assert_eq!(info.sample_rate_hz, 44_100);
        assert_eq!((info.bit_depth, info.float), (24, false));
        assert_eq!(OutputFormatInfo::exclusive(int32, 96_000, 2).bit_depth, 32);
        assert!(OutputFormatInfo::exclusive(float32, 96_000, 2).float);
        assert_eq!(OutputFormatInfo::exclusive(int16, 48_000, 2).bit_depth, 16);
    }

    #[test]
    fn integer_samples_reach_an_integer_device_buffer_unchanged() {
        // #96：整数格式排在浮点前面的前提——16/24 位样本经 f32 流水线写进整数缓冲是逐位的
        use cpal::Sample;
        for sample in [i16::MIN, -12_345, -1, 0, 1, 12_345, i16::MAX] {
            let value = f32::from(sample) / 32_768.0;
            assert_eq!(i32::from_sample(value), i32::from(sample) << 16);
            assert_eq!(i16::from_sample(value), sample);
        }
        for sample in [-(1 << 23), -1_234_567, -1, 0, 1, 1_234_567, (1 << 23) - 1] {
            let value = sample as f32 / 8_388_608.0;
            assert_eq!(i32::from_sample(value), sample << 8);
        }
    }

    #[test]
    fn output_format_serializes_for_the_settings_page() {
        let info = OutputFormatInfo::shared(48_000, 2, SampleFormat::F32, true);
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "exclusiveRequested": true,
                "exclusive": false,
                "sampleRateHz": 48_000,
                "channels": 2,
                "bitDepth": 32,
                "float": true,
            })
        );
    }

    #[test]
    fn shared_output_is_released_before_opening_an_exclusive_stream() {
        // 回归：只释放独占流时，共享播放中打开独占会被还开着的共享流挡住，静默回退共享
        assert!(release_needed(false, true));
        assert!(release_needed(true, false), "独占流总要先让出设备");
        assert!(release_needed(true, true));
        assert!(!release_needed(false, false), "共享到共享不必中断旧流");
    }
}
