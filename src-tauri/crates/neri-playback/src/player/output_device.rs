//! 输出设备枚举、命名与默认设备变化监听

use super::*;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioOutputDevice {
    /// Device identifier sent back when switching; opaque to the frontend
    pub name: String,
    /// Fallback display name: the alsa-lib description, or the PCM name
    pub label: String,
    /// `sink` for a sound server output, `device` for a cpal/ALSA device
    pub kind: String,
    /// Card display name matching KDE (e.g. `Example USB Audio`); None off Linux
    pub card: Option<String>,
    /// Role key (`analog_stereo`, `hdmi`, ...) resolved to text by the frontend
    pub role: Option<String>,
    /// Role detail (surround layout, HDMI index)
    pub detail: Option<String>,
    pub is_default: bool,
}

/// Splits a PCM name such as `front:CARD=USB0,DEV=0` into (prefix, card id, device)
#[cfg(target_os = "linux")]
pub(super) fn split_pcm_name(name: &str) -> (&str, Option<&str>, Option<&str>) {
    let mut parts = name.splitn(2, ':');
    let prefix = parts.next().unwrap_or(name);
    let mut card = None;
    let mut device = None;
    if let Some(rest) = parts.next() {
        for field in rest.split(',') {
            if let Some(value) = field.strip_prefix("CARD=") {
                card = Some(value);
            } else if let Some(value) = field.strip_prefix("DEV=") {
                device = Some(value);
            }
        }
    }
    (prefix, card, device)
}

/// Maps a PCM prefix to (role key, role detail)
///
/// The role drives the label shown in the UI (`Example USB Audio 模拟立体声`), matching how
/// KDE/Plasma names a card together with its profile.
#[cfg(target_os = "linux")]
pub(super) fn pcm_role(
    prefix: &str,
    device: Option<&str>,
) -> Option<(&'static str, Option<String>)> {
    let surround = |layout: &str| Some(("surround", Some(layout.to_string())));
    let numbered = |role: &'static str| Some((role, device.map(str::to_string)));
    match prefix {
        "sysdefault" => Some(("system_default", None)),
        "front" | "analog" => Some(("analog_stereo", None)),
        "surround21" => surround("2.1"),
        "surround40" => surround("4.0"),
        "surround41" => surround("4.1"),
        "surround50" => surround("5.0"),
        "surround51" => surround("5.1"),
        "surround71" => surround("7.1"),
        "hdmi" => numbered("hdmi"),
        "iec958" => numbered("spdif"),
        "hw" => Some(("hardware", None)),
        "plughw" => Some(("hardware_converted", None)),
        "dmix" => Some(("software_mix", None)),
        "usbstream" => Some(("usb_stream", None)),
        "lavrate" | "samplerate" | "speexrate" | "speex" | "upmix" | "vdownmix" => {
            Some(("converter", None))
        }
        _ => None,
    }
}

/// Card id from `/proc/asound/cards` to the name the driver reports, e.g.
/// ` 1 [USB0          ]: USB-Audio - Example USB Audio` → `USB0` → `Example USB Audio`
#[cfg(target_os = "linux")]
fn alsa_card_names() -> std::collections::HashMap<String, String> {
    std::fs::read_to_string("/proc/asound/cards")
        .map(|text| parse_alsa_cards(&text))
        .unwrap_or_default()
}

#[cfg(not(target_os = "linux"))]
fn alsa_card_names() -> std::collections::HashMap<String, String> {
    std::collections::HashMap::new()
}

#[cfg(target_os = "linux")]
pub(super) fn parse_alsa_cards(text: &str) -> std::collections::HashMap<String, String> {
    let mut cards = std::collections::HashMap::new();
    for line in text.lines() {
        // Only the "index [id]: driver - name" line counts; indented continuation
        // lines (the device path and irq) are skipped
        let Some((head, tail)) = line.split_once("]: ") else {
            continue;
        };
        let Some(id) = head.split_once('[').map(|(_, id)| id.trim()) else {
            continue;
        };
        let Some(name) = tail.split_once(" - ").map(|(_, name)| name.trim()) else {
            continue;
        };
        if !id.is_empty() && !name.is_empty() {
            cards.insert(id.to_string(), name.to_string());
        }
    }
    cards
}

/// The first line of an alsa-lib description is "card name, chip name"; this is the
/// fallback when `/proc/asound/cards` has no entry
#[cfg(target_os = "linux")]
pub(super) fn card_name_from_hint(description: &str) -> Option<String> {
    let first = description.lines().next()?.trim();
    let name = first.split(',').next().unwrap_or(first).trim();
    (!name.is_empty()).then(|| name.to_string())
}

/// Linux: reads alsa-lib PCM hints for (name, human readable description) without ever
/// opening a device
///
/// Returns an empty list when the hints are unavailable; callers then fall back to the
/// cpal enumeration.
#[cfg(target_os = "linux")]
fn alsa_pcm_hints() -> Vec<(String, Option<String>)> {
    use alsa::device_name::HintIter;
    use alsa::Direction;
    let Ok(hints) = HintIter::new_str(None, "pcm") else {
        return Vec::new();
    };
    hints
        .filter_map(|hint| {
            let alsa::device_name::Hint {
                name,
                desc,
                direction,
            } = hint;
            // A PCM whose IOID is Input can only record (alsa-lib does not filter hints
            // by direction)
            if direction == Some(Direction::Capture) {
                return None;
            }
            name.map(|name| (name, desc))
        })
        .collect()
}

/// On Linux cpal only knows the PCM name (`sysdefault:CARD=ONBOARD`, `dmix:CARD=ONBOARD,DEV=0`),
/// while the alsa-lib hint carries a human readable description (`Example Onboard Audio, ALC000
/// Analog`)
#[cfg(target_os = "linux")]
fn device_labels() -> std::collections::HashMap<String, String> {
    let mut labels = std::collections::HashMap::new();
    for (name, description) in alsa_pcm_hints() {
        let Some(description) = description else {
            continue;
        };
        // The description may span lines (device name plus purpose); squash it into one
        // before handing it to the UI
        let label = description.split_whitespace().collect::<Vec<_>>().join(" ");
        if !label.is_empty() {
            labels.entry(name).or_insert(label);
        }
    }
    labels
}

#[cfg(not(target_os = "linux"))]
fn device_labels() -> std::collections::HashMap<String, String> {
    std::collections::HashMap::new()
}

pub struct OutputDeviceChangeRequest {
    pub(super) receiver: mpsc::Receiver<Result<(), String>>,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) completed: bool,
}

impl OutputDeviceChangeRequest {
    pub fn wait(mut self) -> AppResult<()> {
        let result = self.receiver.recv_timeout(COMMAND_TIMEOUT);
        self.completed = result.is_ok();
        result
            .map_err(|error| AppError::Audio(error.to_string()))?
            .map_err(AppError::Audio)
    }
}

impl Drop for OutputDeviceChangeRequest {
    fn drop(&mut self) {
        if !self.completed {
            self.cancel.store(true, Ordering::Release);
        }
    }
}

/// 能输出的设备，按默认混音格式判断
///
/// 不用 cpal 的 `output_devices()`：它对每个设备试探几十种格式，cpal 0.15 在 WASAPI 上
/// 不释放 `IsFormatSupported` 返回的近似格式，每次枚举泄漏约 23 KB（7 个设备实测）。
/// 设备监视每 2 秒枚举一次，一小时就是三十多 MB。
pub(super) fn render_devices(
    host: &cpal::Host,
) -> Result<impl Iterator<Item = Device>, cpal::DevicesError> {
    Ok(host
        .devices()?
        .filter(|device| device.default_output_config().is_ok()))
}

pub fn list_audio_output_devices() -> AppResult<Vec<AudioOutputDevice>> {
    crate::quiet::silence_library_diagnostics();
    // Linux with a sound server: list its sinks instead of ALSA PCMs, because the
    // server holds the active card exclusively and that card is exactly the one
    // missing from the cpal list (see `audio::system_sinks`).
    #[cfg(target_os = "linux")]
    if let Some(sinks) = crate::system_sinks::list() {
        return Ok(sinks
            .into_iter()
            .map(|sink| AudioOutputDevice {
                is_default: sink.is_default,
                name: sink.name,
                label: sink.description,
                kind: "sink".to_string(),
                card: None,
                role: None,
                detail: None,
            })
            .collect());
    }
    let host = cpal::default_host();
    let default_name = host
        .default_output_device()
        .and_then(|device| device.name().ok());
    let devices = render_devices(&host).map_err(|error| AppError::Audio(error.to_string()))?;
    let labels = device_labels();
    let cards = alsa_card_names();
    let mut result = Vec::new();
    for device in devices {
        let Ok(name) = device.name() else { continue };
        if result
            .iter()
            .any(|item: &AudioOutputDevice| item.name == name)
        {
            continue;
        }
        let description = labels.get(&name);
        let label = description.cloned().unwrap_or_else(|| name.clone());
        let (card, role, detail) = describe_output_device(&name, description, &cards);
        result.push(AudioOutputDevice {
            is_default: default_name.as_deref() == Some(name.as_str()),
            name,
            label,
            kind: "device".to_string(),
            card,
            role,
            detail,
        });
    }
    Ok(result)
}

/// Splits out "card + role" so the UI can render KDE-style names such as
/// `Example USB Audio 模拟立体声`
///
/// The card name comes from `/proc/asound/cards` first (identical to what KDE shows),
/// then from the first line of the alsa-lib description. When neither is available the
/// card stays unset instead of being guessed, and the description is shown as-is.
#[cfg(target_os = "linux")]
pub(super) fn describe_output_device(
    name: &str,
    description: Option<&String>,
    cards: &std::collections::HashMap<String, String>,
) -> (Option<String>, Option<String>, Option<String>) {
    let (prefix, card_id, device) = split_pcm_name(name);
    let Some((role, detail)) = pcm_role(prefix, device) else {
        return (None, None, None);
    };
    let card = card_id.and_then(|id| {
        cards
            .get(id)
            .cloned()
            .or_else(|| description.and_then(|text| card_name_from_hint(text)))
    });
    (card, Some(role.to_string()), detail)
}

#[cfg(not(target_os = "linux"))]
pub(super) fn describe_output_device(
    _name: &str,
    _description: Option<&String>,
    _cards: &std::collections::HashMap<String, String>,
) -> (Option<String>, Option<String>, Option<String>) {
    (None, None, None)
}

pub(super) struct OutputDeviceState {
    pub(super) preferred_name: Option<String>,
    pub(super) profile: Option<OutputDeviceProfile>,
    /// Sound-server sink label to keep as the DSP profile key when the ALSA profile is default.
    pub(super) dsp_output_name: Option<String>,
}

/// `prepare_session` always selects the ALSA profile name; restore the sink label
/// afterwards so per-output DSP profiles survive seeks, rebuilds, and device loss.
pub(super) fn restore_dsp_output_identity(effects: &EffectsControl, output: &OutputDeviceState) {
    let name = output
        .dsp_output_name
        .as_deref()
        .or_else(|| output.profile.as_ref().map(|profile| profile.name.as_str()));
    if let Some(name) = name {
        effects.dsp.select_output(name);
    }
}

pub(super) fn effective_output_name<'a>(
    preferred: Option<&'a str>,
    available: &[&str],
    default: Option<&'a str>,
) -> Option<&'a str> {
    preferred
        .filter(|name| available.contains(name))
        .or(default)
}

/// 设备列表更新后要切到的输出设备；已经在用目标设备时返回 None
pub(super) fn output_device_to_switch(
    preferred: Option<&str>,
    available: &[String],
    default: Option<&str>,
    current: Option<&str>,
) -> Option<String> {
    let names: Vec<&str> = available.iter().map(String::as_str).collect();
    let target = effective_output_name(preferred, &names, default)?;
    (current != Some(target)).then(|| target.to_string())
}

/// 自己正占着的 ALSA PCM 轮询时打不开，不会出现在枚举结果里；它还在，补回去，免得当成已拔出而切走
pub(super) fn keep_held_output(
    mut available: Vec<String>,
    current: Option<&str>,
    held: impl FnOnce(&str) -> bool,
) -> Vec<String> {
    if let Some(name) = current {
        if output_device_removed(Some(name), &available) && held(name) {
            available.push(name.to_string());
        }
    }
    available
}

/// 正在用的设备不在最新的枚举结果里，即已被拔出或断开
pub(super) fn output_device_removed(current: Option<&str>, available: &[String]) -> bool {
    current.is_some_and(|name| !available.iter().any(|item| item == name))
}

/// 走声音服务器的 ALSA PCM：真正的输出设备是服务器的默认 sink，PCM 本身不会随设备消失
pub(super) fn routes_through_sound_server(pcm_name: &str) -> bool {
    matches!(pcm_name, "default" | "pipewire" | "pulse")
}

/// 声音服务器的 PCM 在当前声道数与样本格式下接受的采样率范围
///
/// cpal 的 ALSA 默认配置只要范围里有 44.1 kHz 就选它，经 PipeWire 输出时每首 48 kHz 的歌都先被
/// 应用转成 44.1k，再被 PipeWire 转回 48k（#111）。记下服务器接受的范围，开流时直接用音源的采样率，
/// 重采样交给声音服务器自己的高质量重采样器，或者在采样率一致时完全不用
#[cfg(target_os = "linux")]
pub(super) fn sound_server_rates(
    device: &cpal::Device,
    name: &str,
    config: &StreamConfig,
    sample_format: SampleFormat,
) -> Vec<(u32, u32)> {
    if !routes_through_sound_server(name) {
        return Vec::new();
    }
    match device.supported_output_configs() {
        Ok(configs) => configs
            .filter(|supported| {
                supported.channels() == config.channels
                    && supported.sample_format() == sample_format
            })
            .map(|supported| (supported.min_sample_rate().0, supported.max_sample_rate().0))
            .collect(),
        Err(error) => {
            log::warn!(
                target: "cpal-output",
                "could not list the sample rates of {name}, resampling to the default rate: {error}"
            );
            Vec::new()
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub(super) fn sound_server_rates(
    _device: &cpal::Device,
    _name: &str,
    _config: &StreamConfig,
    _sample_format: SampleFormat,
) -> Vec<(u32, u32)> {
    Vec::new()
}

/// 共享输出的会话采样率：声音服务器接受音源的采样率就直接用，否则用设备默认采样率
pub(super) fn shared_output_rate(
    server_rates: &[(u32, u32)],
    source_rate: u32,
    default_rate: u32,
) -> u32 {
    let accepted = source_rate > 0
        && server_rates
            .iter()
            .any(|&(min, max)| (min..=max).contains(&source_rate));
    if accepted {
        source_rate
    } else {
        default_rate
    }
}

/// sink 移除的观察要对应到当时那次播放：新的播放请求已取代它时不暂停新曲目；
/// 只对经由服务器输出的 PCM 生效，没档案时用的是默认 PCM
pub(super) fn sound_server_sink_removal_applies(
    removed: bool,
    observed_playback_generation: u64,
    session_playback_generation: Option<u64>,
    profile_name: Option<&str>,
) -> bool {
    removed
        && session_playback_generation == Some(observed_playback_generation)
        && profile_name.is_none_or(routes_through_sound_server)
}

/// 跟踪声音服务器（PipeWire / PulseAudio）的默认 sink
///
/// 蓝牙耳机断开时服务器移除它的 sink、把流改路由到剩下的 sink，ALSA 枚举和 cpal
/// 流错误都看不出来。只在播放中查询默认 sink（一次轻量 `pactl`），默认 sink 变了
/// 才列一次 sink，判断原来那个是不是已经没了。
#[cfg(any(target_os = "linux", test))]
#[derive(Default)]
pub(super) struct SoundServerSinkWatch {
    last_default: Option<String>,
}

#[cfg(any(target_os = "linux", test))]
impl SoundServerSinkWatch {
    pub(super) fn reset(&mut self) {
        self.last_default = None;
    }

    /// 返回 true 表示播放中在用的默认 sink 已从服务器消失。
    /// 空闲时清掉基线，免得恢复播放时把暂停期间的变化当成刚刚拔出
    pub(super) fn observe(
        &mut self,
        active: bool,
        current_default: impl FnOnce() -> Option<String>,
        sink_names: impl FnOnce() -> Option<Vec<String>>,
    ) -> bool {
        if !active {
            self.reset();
            return false;
        }
        let Some(current) = current_default() else {
            return false;
        };
        let Some(previous) = self
            .last_default
            .as_ref()
            .filter(|previous| **previous != current)
        else {
            self.last_default = Some(current);
            return false;
        };
        // 列不出 sink 时保留原基线，下一轮重新核实，不能就此丢掉这次移除
        let Some(names) = sink_names() else {
            return false;
        };
        // 默认 sink 变了但原来那个还在：插入了新设备或手动切换，照常播放
        let removed = !names.contains(previous);
        self.last_default = Some(current);
        removed
    }
}

/// Snapshot for the device watcher: ALSA device names plus the ALSA default.
///
/// Deliberately not `list_audio_output_devices()`: that one may list sound server
/// sinks through `pactl`, which must not be spawned on every poll. The engine also
/// matches its preferred ALSA device against these names, so sinks do not belong here.
///
/// Linux 上不走 cpal 枚举：cpal 0.15 每列一次设备，就把每个 PCM 按播放、录音各打开一次。
/// 经 PipeWire / PulseAudio 输出的 PCM 每打开一次都要连一次声音服务器，起一个数据线程并向 rtkit
/// 申请实时优先级。播放时每 2 秒一轮，几十秒就用完用户的 rtkit 配额（默认 20 秒 25 次），
/// 渲染线程和其他程序的申请随之被拒。声音服务器在运行时这些 PCM 一直能用，真正的设备移除由
/// `SoundServerSinkWatch` 判断，所以只确认服务器还在；其他 PCM 只按播放方向打开一次
#[cfg(target_os = "linux")]
fn poll_alsa_output_devices() -> AppResult<(Vec<String>, Option<String>)> {
    crate::quiet::silence_library_diagnostics();
    let hints = alsa_pcm_hints();
    if hints.is_empty() {
        return poll_cpal_output_devices();
    }
    let servers = RunningSoundServers::detect();
    let mut available: Vec<String> = Vec::new();
    for (name, description) in hints {
        if name == "null" || available.contains(&name) {
            continue;
        }
        let reachable = match sound_server_behind(&name, description.as_deref()) {
            Some(server) if servers.is_running(server) => true,
            _ => playback_pcm_opens(&name),
        };
        if reachable {
            available.push(name);
        }
    }
    let default = cpal::default_host()
        .default_output_device()
        .and_then(|device| device.name().ok());
    Ok((available, default))
}

#[cfg(not(target_os = "linux"))]
fn poll_alsa_output_devices() -> AppResult<(Vec<String>, Option<String>)> {
    crate::quiet::silence_library_diagnostics();
    poll_cpal_output_devices()
}

fn poll_cpal_output_devices() -> AppResult<(Vec<String>, Option<String>)> {
    let host = cpal::default_host();
    let default = host
        .default_output_device()
        .and_then(|device| device.name().ok());
    let available = render_devices(&host)
        .map_err(|error| AppError::Audio(error.to_string()))?
        .filter_map(|device| device.name().ok())
        .collect();
    Ok((available, default))
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SoundServer {
    PipeWire,
    PulseAudio,
}

#[cfg(target_os = "linux")]
/// 这个 PCM 背后的声音服务器。`default` 看 alsa-lib 的描述：pipewire-alsa、pulseaudio-alsa
/// 改写默认设备时会写上 “currently PipeWire Media Server / PulseAudio Sound Server”
pub(super) fn sound_server_behind(name: &str, description: Option<&str>) -> Option<SoundServer> {
    match name {
        "pipewire" => Some(SoundServer::PipeWire),
        "pulse" => Some(SoundServer::PulseAudio),
        "default" => {
            let description = description?;
            if description.contains("PipeWire") {
                Some(SoundServer::PipeWire)
            } else if description.contains("PulseAudio") {
                Some(SoundServer::PulseAudio)
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(target_os = "linux")]
/// 看套接字判断声音服务器是否在运行，不建立连接。socket 激活时套接字一直在，连上就会拉起服务
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct RunningSoundServers {
    pub(super) pipewire: bool,
    pub(super) pulse: bool,
}

#[cfg(target_os = "linux")]
impl RunningSoundServers {
    fn detect() -> Self {
        let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
        let pipewire_remote = std::env::var("PIPEWIRE_REMOTE").ok();
        let pulse_server = std::env::var("PULSE_SERVER").ok();
        Self::from_environment(
            runtime_dir.as_deref(),
            pipewire_remote.as_deref(),
            pulse_server.as_deref(),
        )
    }

    pub(super) fn from_environment(
        runtime_dir: Option<&std::path::Path>,
        pipewire_remote: Option<&str>,
        pulse_server: Option<&str>,
    ) -> Self {
        let remote = pipewire_remote
            .map(str::trim)
            .filter(|remote| !remote.is_empty())
            .unwrap_or("pipewire-0");
        let pipewire = if remote.starts_with('/') {
            std::path::Path::new(remote).exists()
        } else {
            runtime_dir.is_some_and(|dir| dir.join(remote).exists())
        };
        // PULSE_SERVER 可能指向远程服务器，无法本地核实，按设置了就算在运行
        let pulse = pulse_server.is_some_and(|server| !server.trim().is_empty())
            || runtime_dir.is_some_and(|dir| dir.join("pulse").join("native").exists());
        Self { pipewire, pulse }
    }

    pub(super) fn is_running(self, server: SoundServer) -> bool {
        match server {
            SoundServer::PipeWire => self.pipewire,
            SoundServer::PulseAudio => self.pulse,
        }
    }
}

/// 这个 PCM 是否经由正在运行的声音服务器输出：名字或 alsa-lib 描述指向 PipeWire / PulseAudio，
/// 且对应的服务器套接字在
#[cfg(target_os = "linux")]
pub(super) fn served_by_running_sound_server(name: &str) -> bool {
    if !routes_through_sound_server(name) {
        return false;
    }
    let description = alsa_pcm_hints()
        .into_iter()
        .find(|(hint, _)| hint == name)
        .and_then(|(_, description)| description);
    sound_server_behind(name, description.as_deref())
        .is_some_and(|server| RunningSoundServers::detect().is_running(server))
}

#[cfg(not(target_os = "linux"))]
pub(super) fn served_by_running_sound_server(_name: &str) -> bool {
    false
}

/// 只按播放方向打开一次并读一次硬件参数，对应 cpal 判断“能输出”的条件
#[cfg(target_os = "linux")]
fn playback_pcm_opens(name: &str) -> bool {
    probe_playback_pcm(name).is_ok()
}

/// 失败时返回 errno
#[cfg(target_os = "linux")]
fn probe_playback_pcm(name: &str) -> Result<(), i32> {
    alsa::pcm::PCM::new(name, alsa::Direction::Playback, true)
        .and_then(|pcm| alsa::pcm::HwParams::any(&pcm).map(|_| ()))
        .map_err(|error| error.errno())
}

/// PCM 在，但已被占用。没有 dmix 的设备同一时间只能打开一次，自己正在用时就是这个结果
#[cfg(target_os = "linux")]
pub(super) fn playback_pcm_busy(name: &str) -> bool {
    probe_playback_pcm(name) == Err(libc::EBUSY)
}

#[cfg(not(target_os = "linux"))]
pub(super) fn playback_pcm_busy(_name: &str) -> bool {
    false
}

/// 直连的 ALSA 设备已经没了
///
/// cpal 把 ALSA 流的各种错误都报成笼统的后端错误，分不出是拔出还是暂时故障，
/// 所以流出错时再打开一次看看。经声音服务器的设备由 `SoundServerSinkWatch` 判断
#[cfg(target_os = "linux")]
pub(super) fn direct_output_missing(profile: Option<&OutputDeviceProfile>) -> bool {
    profile.is_some_and(|profile| {
        !profile.via_sound_server
            && probe_playback_pcm(&profile.name).is_err_and(pcm_error_means_missing)
    })
}

#[cfg(not(target_os = "linux"))]
pub(super) fn direct_output_missing(_profile: Option<&OutputDeviceProfile>) -> bool {
    false
}

#[cfg(target_os = "linux")]
pub(super) fn pcm_error_means_missing(errno: i32) -> bool {
    matches!(errno, libc::ENODEV | libc::ENOENT | libc::ENXIO)
}

/// 在独立线程里定期枚举输出设备，把结果交给控制线程
///
/// Windows 上一次枚举要 250–300 ms。放在控制线程里时，这段时间到达的
/// 播放、seek、暂停命令都得排队等它。控制线程断开后，监视线程随之退出
pub(super) fn spawn_output_device_watch(
    commands: mpsc::Sender<AudioCmd>,
    playback_generation: Arc<AtomicU64>,
) -> Option<mpsc::Sender<bool>> {
    let (activity_tx, activity_rx) = mpsc::channel();
    let spawned = thread::Builder::new()
        .name("audio-device-watch".into())
        .spawn(move || {
            let mut last_error: Option<String> = None;
            let mut active = false;
            let mut went_inactive = false;
            #[cfg(target_os = "linux")]
            let mut sink_watch = SoundServerSinkWatch::default();
            while wait_for_output_device_poll(&activity_rx, &mut active, &mut went_inactive) {
                // 先于 pactl 查询读取：查询期间发起的新播放请求算作更新，观察结果不作用于它
                let observed_playback_generation = playback_generation.load(Ordering::Acquire);
                // 暂停过（哪怕很快又恢复）就丢掉基线，暂停期间拔掉的设备不算恢复后刚拔出
                #[cfg(target_os = "linux")]
                if std::mem::take(&mut went_inactive) {
                    sink_watch.reset();
                }
                #[cfg(target_os = "linux")]
                let sound_server_sink_removed = sink_watch.observe(
                    active,
                    crate::system_sinks::default_sink,
                    crate::system_sinks::sink_names,
                );
                #[cfg(not(target_os = "linux"))]
                let sound_server_sink_removed = false;
                let (available, default) = match poll_alsa_output_devices() {
                    Ok(snapshot) => {
                        if last_error.take().is_some() {
                            log::info!(target: "cpal-output", "output device enumeration recovered");
                        }
                        snapshot
                    }
                    Err(error) => {
                        let message = error.to_string();
                        if last_error.as_deref() != Some(message.as_str()) {
                            log::warn!(target: "cpal-output", "output device enumeration failed: {message}");
                        }
                        last_error = Some(message);
                        continue;
                    }
                };
                if commands
                    .send(AudioCmd::OutputDevicesListed {
                        available,
                        default,
                        sound_server_sink_removed,
                        observed_playback_generation,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
    match spawned {
        Ok(_) => Some(activity_tx),
        Err(error) => {
            log::error!(target: "cpal-output", "could not start the output device watcher: {error}");
            None
        }
    }
}

/// `went_inactive` 记下等待期间是否收到过“停止播放”，暂停后很快恢复时不会单独轮询一次
pub(super) fn wait_for_output_device_poll(
    receiver: &mpsc::Receiver<bool>,
    active: &mut bool,
    went_inactive: &mut bool,
) -> bool {
    loop {
        let interval = if *active {
            OUTPUT_DEVICE_POLL_INTERVAL
        } else {
            OUTPUT_DEVICE_IDLE_POLL_INTERVAL
        };
        match receiver.recv_timeout(interval) {
            Ok(next_active) => {
                *went_inactive |= !next_active;
                let started_playing = next_active && !*active;
                *active = next_active;
                // 状态变化直接唤醒，不需要另设空闲 tick；恢复播放时立即检查设备
                if started_playing {
                    return true;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => return true,
            Err(mpsc::RecvTimeoutError::Disconnected) => return false,
        }
    }
}

pub(super) fn matches_output_session(
    current_generation: u64,
    current_cancel: &Arc<AtomicBool>,
    reported_generation: u64,
    reported_cancel: &Arc<AtomicBool>,
) -> bool {
    current_generation == reported_generation && Arc::ptr_eq(current_cancel, reported_cancel)
}
