//! Windows WASAPI 独占模式输出（cpal 0.15 只实现了共享模式）
//!
//! 所有 COM 对象都在专用渲染线程里创建和使用，避免跨线程传递非 Send 的接口；
//! 外部只通过命令通道控制播放/暂停/停止，初始化结果经同步通道回报。
//! 采用事件驱动：设备每消耗完一个周期就触发事件，线程整块填满一个周期的缓冲。
//! 打开分两步：先协商格式和采样率（[`PendingExclusiveStream::open`]），调用方按协商出的
//! 采样率建好会话状态，再把渲染回调交给渲染线程（[`PendingExclusiveStream::attach`]）。

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::core::PCSTR;
use windows::Win32::Devices::Properties::DEVPKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    eConsole, eRender, IAudioClient, IAudioRenderClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED,
    AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_SHAREMODE_EXCLUSIVE, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    DEVICE_STATE_ACTIVE, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE_0,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows::Win32::System::Com::StructuredStorage::PropVariantClear;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{CreateEventA, WaitForSingleObject};
use windows::Win32::System::Variant::VT_LPWSTR;

use super::exclusive_format::{
    channel_mask, frames_to_hns, ExclusiveFormat, ExclusiveSampleKind, ExclusiveWakeStats,
    EXCLUSIVE_FORMAT_CANDIDATES,
};
use super::render_priority::RenderPriority;

/// 渲染回调拿到的设备缓冲，按协商出的样本类型区分
pub enum ExclusiveBuffer<'a> {
    F32(&'a mut [f32]),
    I32(&'a mut [i32]),
    I16(&'a mut [i16]),
}

type RenderCallback = Box<dyn FnMut(ExclusiveBuffer<'_>) + Send>;
type ErrorCallback = Box<dyn FnMut(ExclusiveStreamError) + Send>;

enum Command {
    /// 交来渲染回调：协商出采样率之后会话状态才建得出来，所以不能在 open 时给
    Attach(RenderCallback, ErrorCallback),
    Play,
    Pause,
    Stop,
}

/// 事件等待超时：超时只是回头检查命令，不代表出错
const EVENT_WAIT_MS: u32 = 200;
/// 播放中接连这么多次等不到设备事件（约 1.2 秒，远超任何设备周期），就去问设备还在不在
const MISSED_EVENTS_BEFORE_CHECK: u32 = 6;
/// 设备说自己没事却一直不要数据，再等到这么多次（约 5 秒）按流已失效处理
const MISSED_EVENTS_BEFORE_GIVING_UP: u32 = 25;
const INIT_TIMEOUT: Duration = Duration::from_secs(5);

/// 已独占设备、协商好格式，但还没交来渲染回调的流；丢弃即归还设备
pub struct PendingExclusiveStream {
    commands: mpsc::Sender<Command>,
    worker: Option<JoinHandle<()>>,
    pub sample_rate: u32,
    pub format: ExclusiveFormat,
}

pub struct ExclusiveStream {
    commands: mpsc::Sender<Command>,
    worker: Option<JoinHandle<()>>,
}

pub struct ExclusiveStreamError {
    pub message: String,
    /// 端点失效（设备被拔出或禁用）
    pub device_removed: bool,
}

impl PendingExclusiveStream {
    /// 按 sample_rates 的顺序协商，用第一个设备接受的采样率；endpoint 为 None 时用
    /// 系统默认输出，名字与 cpal 的设备名（友好名称）一致；有几台同名时 prefer_default 决定先认默认那台
    pub fn open(
        endpoint: Option<String>,
        prefer_default: bool,
        sample_rates: Vec<u32>,
        channels: u16,
    ) -> Result<Self, String> {
        let (commands, command_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let worker = std::thread::Builder::new()
            .name("wasapi-exclusive".into())
            .spawn(move || {
                run(
                    endpoint,
                    prefer_default,
                    sample_rates,
                    channels,
                    command_rx,
                    ready_tx,
                )
            })
            .map_err(|error| format!("Could not start exclusive output thread: {error}"))?;
        match ready_rx.recv_timeout(INIT_TIMEOUT) {
            Ok(Ok((sample_rate, format))) => Ok(Self {
                commands,
                worker: Some(worker),
                sample_rate,
                format,
            }),
            Ok(Err(error)) => {
                let _ = worker.join();
                Err(error)
            }
            Err(_) => {
                // 初始化卡住（驱动无响应）：让线程自行收尾，不在这里阻塞 join
                let _ = commands.send(Command::Stop);
                Err("Timed out opening exclusive audio output".into())
            }
        }
    }

    pub fn attach<R, E>(mut self, render: R, on_error: E) -> Result<ExclusiveStream, String>
    where
        R: FnMut(ExclusiveBuffer<'_>) + Send + 'static,
        E: FnMut(ExclusiveStreamError) + Send + 'static,
    {
        // 线程句柄转给 ExclusiveStream，本对象 drop 时不再发 Stop
        let stream = ExclusiveStream {
            commands: self.commands.clone(),
            worker: self.worker.take(),
        };
        stream
            .commands
            .send(Command::Attach(Box::new(render), Box::new(on_error)))
            .map_err(|_| "Exclusive audio output thread has stopped".to_string())?;
        Ok(stream)
    }
}

impl Drop for PendingExclusiveStream {
    fn drop(&mut self) {
        shutdown(&self.commands, &mut self.worker);
    }
}

impl ExclusiveStream {
    pub fn play(&self) -> Result<(), String> {
        self.commands
            .send(Command::Play)
            .map_err(|_| "Exclusive audio output thread has stopped".to_string())
    }

    pub fn pause(&self) -> Result<(), String> {
        self.commands
            .send(Command::Pause)
            .map_err(|_| "Exclusive audio output thread has stopped".to_string())
    }
}

impl Drop for ExclusiveStream {
    fn drop(&mut self) {
        shutdown(&self.commands, &mut self.worker);
    }
}

fn shutdown(commands: &mpsc::Sender<Command>, worker: &mut Option<JoinHandle<()>>) {
    if let Some(worker) = worker.take() {
        let _ = commands.send(Command::Stop);
        let _ = worker.join();
    }
}

struct EventHandle(HANDLE);

impl Drop for EventHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct ComGuard;

impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

struct Opened {
    device: IMMDevice,
    client: IAudioClient,
    render_client: IAudioRenderClient,
    event: EventHandle,
    format: ExclusiveFormat,
    sample_rate: u32,
    buffer_frames: u32,
}

fn run(
    endpoint: Option<String>,
    prefer_default: bool,
    sample_rates: Vec<u32>,
    channels: u16,
    commands: mpsc::Receiver<Command>,
    ready: mpsc::SyncSender<Result<(u32, ExclusiveFormat), String>>,
) {
    if let Err(error) = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok() {
        let _ = ready.send(Err(format!("CoInitializeEx failed: {error}")));
        return;
    }
    let _com = ComGuard;
    let opened = match unsafe {
        open_client(endpoint.as_deref(), prefer_default, &sample_rates, channels)
    } {
        Ok(opened) => opened,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    // 启动前先填一整块静音，否则 Start 后第一个周期会播出未初始化的数据
    if let Err(error) = unsafe { prefill_silence(&opened) } {
        let _ = ready.send(Err(error));
        return;
    }
    let priority = RenderPriority::raise("exclusive");
    if ready.send(Ok((opened.sample_rate, opened.format))).is_err() {
        return;
    }
    log::info!(
        target: "cpal-output",
        "exclusive output ready: {} Hz, {} ch, {:?} {}/{} bit, buffer={} frames, priority={}",
        opened.sample_rate,
        channels,
        opened.format.kind,
        opened.format.valid_bits,
        opened.format.container_bits,
        opened.buffer_frames,
        priority.label()
    );
    // 调用方按协商出的采样率建好会话后才交来回调；在此之前被丢弃就直接归还设备
    let (mut render, mut on_error) = match commands.recv() {
        Ok(Command::Attach(render, on_error)) => (render, on_error),
        _ => return,
    };

    let samples = opened.buffer_frames as usize * usize::from(channels);
    let period_us = (frames_to_hns(opened.buffer_frames, opened.sample_rate) / 10).max(1) as u64;
    let mut wake_stats = ExclusiveWakeStats::default();
    let mut last_wake: Option<Instant> = None;
    let mut running = false;
    let mut missed_events = 0u32;
    loop {
        let command = if running {
            commands.try_recv().ok()
        } else {
            // 暂停时没有事件可等，直接阻塞在命令上
            match commands.recv() {
                Ok(command) => Some(command),
                Err(_) => Some(Command::Stop),
            }
        };
        match command {
            Some(Command::Play) if !running => {
                if let Err(error) = unsafe { opened.client.Start() } {
                    on_error(ExclusiveStreamError {
                        message: format!("exclusive Start failed: {error}"),
                        device_removed: error.code() == AUDCLNT_E_DEVICE_INVALIDATED,
                    });
                    break;
                }
                running = true;
                missed_events = 0;
                // 暂停期间没有事件，恢复后的第一次唤醒不和暂停前比
                last_wake = None;
            }
            Some(Command::Pause) if running => {
                let _ = unsafe { opened.client.Stop() };
                running = false;
                log_wake_stats("paused", &mut wake_stats, period_us);
                continue;
            }
            Some(Command::Stop) => break,
            _ => {}
        }
        if !running {
            continue;
        }
        if unsafe { WaitForSingleObject(opened.event.0, EVENT_WAIT_MS) } != WAIT_OBJECT_0 {
            missed_events += 1;
            // 有些驱动在设备拔掉以后不再发事件，也不会让任何调用报错：不主动问就会一直静音等下去
            if missed_events.is_multiple_of(MISSED_EVENTS_BEFORE_CHECK) {
                if let Err(error) = unsafe { opened.client.GetCurrentPadding() } {
                    report_stream_error(&mut on_error, "GetCurrentPadding", &error);
                    break;
                }
                // 按拔出处理：先暂停，不能换到扬声器上接着放
                if !still_active(&opened.device) {
                    on_error(ExclusiveStreamError {
                        message: "exclusive output device is no longer active".into(),
                        device_removed: true,
                    });
                    break;
                }
            }
            if missed_events >= MISSED_EVENTS_BEFORE_GIVING_UP {
                on_error(ExclusiveStreamError {
                    message: "exclusive output device stopped asking for audio".into(),
                    device_removed: false,
                });
                break;
            }
            continue;
        }
        missed_events = 0;
        let now = Instant::now();
        if let Some(previous) = last_wake.replace(now) {
            let gap_us = now.duration_since(previous).as_micros();
            wake_stats.observe(u64::try_from(gap_us).unwrap_or(u64::MAX), period_us);
        }
        let buffer = match unsafe { opened.render_client.GetBuffer(opened.buffer_frames) } {
            Ok(buffer) => buffer,
            Err(error) => {
                report_stream_error(&mut on_error, "GetBuffer", &error);
                break;
            }
        };
        // SAFETY: GetBuffer 返回的缓冲至少 buffer_frames * block_align 字节，
        // 且按样本大小对齐；在 ReleaseBuffer 之前只由本线程访问
        unsafe {
            match opened.format.kind {
                ExclusiveSampleKind::F32 => render(ExclusiveBuffer::F32(
                    std::slice::from_raw_parts_mut(buffer.cast::<f32>(), samples),
                )),
                ExclusiveSampleKind::I32 => render(ExclusiveBuffer::I32(
                    std::slice::from_raw_parts_mut(buffer.cast::<i32>(), samples),
                )),
                ExclusiveSampleKind::I16 => render(ExclusiveBuffer::I16(
                    std::slice::from_raw_parts_mut(buffer.cast::<i16>(), samples),
                )),
            }
        }
        if let Err(error) = unsafe { opened.render_client.ReleaseBuffer(opened.buffer_frames, 0) } {
            report_stream_error(&mut on_error, "ReleaseBuffer", &error);
            break;
        }
    }
    let _ = unsafe { opened.client.Stop() };
    log_wake_stats("stopped", &mut wake_stats, period_us);
}

fn log_wake_stats(reason: &str, stats: &mut ExclusiveWakeStats, period_us: u64) {
    let stats = std::mem::take(stats);
    if stats.wakeups == 0 {
        return;
    }
    log::info!(
        target: "cpal-output",
        "exclusive render {reason}: wakeups={}, late_wakeups={}, max_gap_us={}, period_us={}",
        stats.wakeups,
        stats.late_wakeups,
        stats.max_gap_us,
        period_us
    );
}

/// 问不出来时当作还在
fn still_active(device: &IMMDevice) -> bool {
    let mut state = DEVICE_STATE_ACTIVE.0;
    // SAFETY: 指针在调用期间有效。这一版绑定把 HRESULT 标成了 DEVICE_STATE，0 就是成功
    let result = unsafe { device.GetState(&mut state) };
    result.0 != 0 || state == DEVICE_STATE_ACTIVE.0
}

fn report_stream_error<E: FnMut(ExclusiveStreamError)>(
    on_error: &mut E,
    step: &str,
    error: &windows::core::Error,
) {
    let device_removed = error.code() == AUDCLNT_E_DEVICE_INVALIDATED;
    let message = if device_removed {
        format!("exclusive output device invalidated during {step}")
    } else {
        format!("exclusive {step} failed: {error}")
    };
    on_error(ExclusiveStreamError {
        message,
        device_removed,
    });
}

unsafe fn prefill_silence(opened: &Opened) -> Result<(), String> {
    opened
        .render_client
        .GetBuffer(opened.buffer_frames)
        .map_err(|error| format!("exclusive prefill GetBuffer failed: {error}"))?;
    opened
        .render_client
        .ReleaseBuffer(opened.buffer_frames, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)
        .map_err(|error| format!("exclusive prefill ReleaseBuffer failed: {error}"))
}

unsafe fn open_client(
    endpoint: Option<&str>,
    prefer_default: bool,
    sample_rates: &[u32],
    channels: u16,
) -> Result<Opened, String> {
    let device = find_device(endpoint, prefer_default)?;
    let mut last_error = String::from("No exclusive format accepted by the device");
    for (index, &sample_rate) in sample_rates.iter().enumerate() {
        match open_at_rate(&device, sample_rate, channels) {
            Ok(opened) => return Ok(opened),
            Err(error) => {
                if let Some(next) = sample_rates.get(index + 1) {
                    log::info!(
                        target: "cpal-output",
                        "exclusive output rejected {sample_rate} Hz ({error}), trying {next} Hz"
                    );
                }
                last_error = error;
            }
        }
    }
    Err(last_error)
}

unsafe fn open_at_rate(
    device: &IMMDevice,
    sample_rate: u32,
    channels: u16,
) -> Result<Opened, String> {
    let mut last_error = format!("No exclusive format accepted at {sample_rate} Hz");
    for format in EXCLUSIVE_FORMAT_CANDIDATES {
        let wave = wave_format(format, sample_rate, channels);
        let probe = activate(device)?;
        let supported = probe.IsFormatSupported(
            AUDCLNT_SHAREMODE_EXCLUSIVE,
            &wave.Format as *const WAVEFORMATEX,
            None,
        );
        if supported.is_err() {
            last_error = format!(
                "{:?} {}-bit rejected: {}",
                format.kind,
                format.valid_bits,
                windows::core::Error::from(supported)
            );
            continue;
        }
        match initialize(device, probe, &wave, format, sample_rate) {
            Ok(opened) => return Ok(opened),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

unsafe fn initialize(
    device: &IMMDevice,
    client: IAudioClient,
    wave: &WAVEFORMATEXTENSIBLE,
    format: ExclusiveFormat,
    sample_rate: u32,
) -> Result<Opened, String> {
    let mut default_period = 0i64;
    client
        .GetDevicePeriod(Some(&mut default_period), None)
        .map_err(|error| format!("GetDevicePeriod failed: {error}"))?;
    let mut client = client;
    let mut period = default_period;
    let mut result = init_exclusive(&client, period, wave);
    if let Err(error) = &result {
        if error.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED {
            // 按驱动给出的对齐帧数换算周期，换一个全新的 IAudioClient 重试（官方文档要求）
            let aligned = client
                .GetBufferSize()
                .map_err(|error| format!("GetBufferSize failed: {error}"))?;
            period = frames_to_hns(aligned, sample_rate);
            client = activate(device)?;
            result = init_exclusive(&client, period, wave);
        }
    }
    result.map_err(|error| {
        format!(
            "exclusive Initialize ({:?} {}-bit, period={}hns) failed: {error}",
            format.kind, format.valid_bits, period
        )
    })?;
    let event = CreateEventA(None, false, false, PCSTR::null())
        .map_err(|error| format!("CreateEvent failed: {error}"))?;
    let event = EventHandle(event);
    client
        .SetEventHandle(event.0)
        .map_err(|error| format!("SetEventHandle failed: {error}"))?;
    let buffer_frames = client
        .GetBufferSize()
        .map_err(|error| format!("GetBufferSize failed: {error}"))?;
    let render_client = client
        .GetService::<IAudioRenderClient>()
        .map_err(|error| format!("GetService(IAudioRenderClient) failed: {error}"))?;
    Ok(Opened {
        device: device.clone(),
        client,
        render_client,
        event,
        format,
        sample_rate,
        buffer_frames,
    })
}

unsafe fn init_exclusive(
    client: &IAudioClient,
    period: i64,
    wave: &WAVEFORMATEXTENSIBLE,
) -> windows::core::Result<()> {
    // 事件驱动的独占模式要求缓冲时长与周期相同
    client.Initialize(
        AUDCLNT_SHAREMODE_EXCLUSIVE,
        AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
        period,
        period,
        &wave.Format as *const WAVEFORMATEX,
        None,
    )
}

unsafe fn activate(device: &IMMDevice) -> Result<IAudioClient, String> {
    device
        .Activate::<IAudioClient>(CLSCTX_ALL, None)
        .map_err(|error| format!("Could not activate audio client: {error}"))
}

fn wave_format(format: ExclusiveFormat, sample_rate: u32, channels: u16) -> WAVEFORMATEXTENSIBLE {
    let block_align = format.block_align(channels);
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: channels,
            nSamplesPerSec: sample_rate,
            nAvgBytesPerSec: sample_rate * u32::from(block_align),
            nBlockAlign: block_align,
            wBitsPerSample: format.container_bits,
            cbSize: (std::mem::size_of::<WAVEFORMATEXTENSIBLE>()
                - std::mem::size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 {
            wValidBitsPerSample: format.valid_bits,
        },
        dwChannelMask: channel_mask(channels),
        SubFormat: match format.kind {
            ExclusiveSampleKind::F32 => KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
            ExclusiveSampleKind::I32 | ExclusiveSampleKind::I16 => KSDATAFORMAT_SUBTYPE_PCM,
        },
    }
}

unsafe fn find_device(endpoint: Option<&str>, prefer_default: bool) -> Result<IMMDevice, String> {
    let enumerator: IMMDeviceEnumerator =
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
            .map_err(|error| format!("Could not create device enumerator: {error}"))?;
    let default = enumerator
        .GetDefaultAudioEndpoint(eRender, eConsole)
        .map_err(|error| format!("No default audio output device: {error}"));
    let Some(name) = endpoint else {
        return default;
    };
    // 友好名称可以重复（同型号的两台设备、同一声卡的两个口）：跟随系统默认时先认默认端点，
    // 否则切到独占后会从另一台设备出声；用户点名选的和共享输出一样取同名的第一个
    if let Ok(device) = default {
        if prefer_default && friendly_name(&device).as_deref() == Some(name) {
            return Ok(device);
        }
    }
    let collection = enumerator
        .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
        .map_err(|error| format!("Could not list audio endpoints: {error}"))?;
    let count = collection
        .GetCount()
        .map_err(|error| format!("Could not count audio endpoints: {error}"))?;
    for index in 0..count {
        let Ok(device) = collection.Item(index) else {
            continue;
        };
        if friendly_name(&device).as_deref() == Some(name) {
            return Ok(device);
        }
    }
    Err("Selected audio output device is unavailable".into())
}

/// 与 cpal 的 Device::name 取同一个属性，保证设置里存的设备名能对上
unsafe fn friendly_name(device: &IMMDevice) -> Option<String> {
    let store = device.OpenPropertyStore(STGM_READ).ok()?;
    let mut value = store
        .GetValue(&DEVPKEY_Device_FriendlyName as *const _ as *const _)
        .ok()?;
    let raw = &value.as_raw().Anonymous.Anonymous;
    let name = if raw.vt == VT_LPWSTR.0 {
        let pointer = raw.Anonymous.pwszVal;
        if pointer.is_null() {
            None
        } else {
            let mut len = 0;
            while *pointer.add(len) != 0 {
                len += 1;
            }
            let wide = std::slice::from_raw_parts(pointer, len);
            Some(OsString::from_wide(wide).to_string_lossy().into_owned())
        }
    } else {
        None
    };
    let _ = PropVariantClear(&mut value);
    name
}
