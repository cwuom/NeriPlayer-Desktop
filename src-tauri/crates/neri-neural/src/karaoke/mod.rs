//! 卡拉 OK：播放时把人声从歌曲里分离出来，人声和伴奏分别调响度
//!
//! 几个线程各管一段：解码线程经 [`VocalFeed`] 提前送入声音，推理线程算出人声，
//! 输出回调经 [`VocalMixer`] 按当前响度重新混合。混音放在最后一步，拖动响度立刻听得到，
//! 不用等几秒的输出缓冲放完；人声没算好时放原声，不会断。

mod engine;
mod mixer;
mod resample;
mod separator;
mod stream;
mod timeline;
mod tuner;

pub use mixer::VocalMixer;
pub use stream::{VocalFeed, VocalStream};
pub use tuner::PerformanceMode;

use crate::assets::{vocal_model, VocalModel, VocalTier};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

pub const MAX_GAIN: f32 = 1.5;

/// 用户的选择加上这台机器上装好的模型
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KaraokeSetup {
    pub enabled: bool,
    pub tier: VocalTier,
    pub mode: PerformanceMode,
    pub installed: Vec<(VocalTier, PathBuf)>,
}

/// 打开了却用不了的原因
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Blocked {
    NotInstalled,
    /// 正在播放的歌或输出设备的采样率、声道数不支持
    Format,
    LoadFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum KaraokePhase {
    Off,
    /// 打开了，还没有在播放
    Idle,
    /// 正在算第一段，先放原声
    Preparing,
    Active,
    /// 算得比播得慢，先放原声
    CatchingUp,
    Blocked,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KaraokeStatus {
    pub phase: KaraokePhase,
    pub blocked: Option<Blocked>,
    /// 正在用的模型；和选中的不同时，`lighter` 说明是因为跟不上
    pub tier: Option<VocalTier>,
    pub lighter: bool,
    pub threads: Option<usize>,
    /// 几倍实时
    pub speed: Option<f32>,
    pub buffered_seconds: f32,
    pub memory_mb: Option<u32>,
}

/// 推理线程最近一个窗口的情况
#[derive(Clone, Copy, Debug, PartialEq)]
struct Report {
    tier: VocalTier,
    threads: usize,
    speed: f32,
    lighter: bool,
}

/// 推理线程看到的设置；只在能工作时才有
struct Setup {
    revision: u64,
    tier: VocalTier,
    mode: PerformanceMode,
    installed: Vec<(VocalTier, PathBuf)>,
}

impl Setup {
    /// 选中的模型没装时用另一个；`lighter` 时用最轻的
    fn model(&self, lighter: bool) -> Option<(&'static VocalModel, &PathBuf)> {
        let wanted = if lighter {
            VocalTier::Standard
        } else {
            self.tier
        };
        let find = |tier| {
            self.installed
                .iter()
                .find(|(installed, _)| *installed == tier)
        };
        let (tier, path) = find(wanted)
            .or_else(|| find(self.tier))
            .or_else(|| self.installed.first())?;
        Some((vocal_model(*tier), path))
    }

    /// 装着比 `model` 更轻的模型
    fn has_lighter_than(&self, model: &VocalModel) -> bool {
        self.model(true)
            .is_some_and(|(lighter, _)| lighter.memory_mb < model.memory_mb)
    }
}

struct State {
    setup: KaraokeSetup,
    revision: u64,
    changed_at: Instant,
    streams: Vec<Weak<VocalStream>>,
    worker_alive: bool,
    blocked: Option<Blocked>,
    report: Option<Report>,
}

impl State {
    fn usable(&self) -> bool {
        self.setup.enabled && self.blocked.is_none() && !self.setup.installed.is_empty()
    }

    fn setup(&self) -> Option<Setup> {
        self.usable().then(|| Setup {
            revision: self.revision,
            tier: self.setup.tier,
            mode: self.setup.mode,
            installed: self.setup.installed.clone(),
        })
    }

    fn is_installed(&self, tier: VocalTier) -> bool {
        self.setup
            .installed
            .iter()
            .any(|(installed, _)| *installed == tier)
    }

    /// 按建立的先后排列
    fn live_streams(&mut self) -> Vec<Arc<VocalStream>> {
        self.streams.retain(|stream| stream.strong_count() > 0);
        self.streams.iter().filter_map(Weak::upgrade).collect()
    }

    fn worker_exited(&mut self) {
        self.worker_alive = false;
        self.report = None;
    }
}

/// 整个进程共用一份：播放会话、推理线程和界面命令都通过它
pub struct Karaoke {
    /// 输出回调只看这几个原子量
    running: AtomicBool,
    vocal_gain: AtomicU32,
    accompaniment_gain: AtomicU32,
    /// 算一个窗口要多久，微秒；0 表示还没算过
    compute_us: AtomicU64,
    /// 倍速播放时，同样的时间里要用掉更多人声
    playback_speed: AtomicU32,
    state: Mutex<State>,
    wake: Condvar,
}

impl Karaoke {
    pub fn new_shared() -> Arc<Self> {
        Arc::new(Self {
            running: AtomicBool::new(false),
            vocal_gain: AtomicU32::new(0.0f32.to_bits()),
            accompaniment_gain: AtomicU32::new(1.0f32.to_bits()),
            compute_us: AtomicU64::new(0),
            playback_speed: AtomicU32::new(1.0f32.to_bits()),
            state: Mutex::new(State {
                setup: KaraokeSetup::default(),
                revision: 0,
                changed_at: Instant::now(),
                streams: Vec::new(),
                worker_alive: false,
                blocked: None,
                report: None,
            }),
            wake: Condvar::new(),
        })
    }

    /// 给一个新的播放会话接上；没开时几乎没有代价，播放途中打开也能接着用
    pub fn open_stream(
        self: &Arc<Self>,
        rate: u32,
        channels: usize,
        source_channels: usize,
    ) -> Arc<VocalStream> {
        let stream = Arc::new(VocalStream::new(rate, channels, source_channels));
        let mut state = self.lock();
        state.live_streams();
        state.streams.push(Arc::downgrade(&stream));
        stream
    }

    pub fn feed(self: &Arc<Self>, stream: &Arc<VocalStream>) -> VocalFeed {
        VocalFeed::new(Arc::clone(self), Arc::clone(stream))
    }

    pub fn mixer(self: &Arc<Self>, stream: &Arc<VocalStream>) -> VocalMixer {
        VocalMixer::new(Arc::clone(self), Arc::clone(stream))
    }

    pub fn setup(&self) -> KaraokeSetup {
        self.lock().setup.clone()
    }

    /// 改设置。载入失败过的，改动设置（重新打开、换模型、重新下载）就再试一次
    pub fn configure(self: &Arc<Self>, change: impl FnOnce(&mut KaraokeSetup)) {
        {
            let mut state = self.lock();
            let before = state.setup.clone();
            change(&mut state.setup);
            if state.setup == before {
                return;
            }
            state.revision += 1;
            state.changed_at = Instant::now();
            state.blocked = None;
            if before.tier != state.setup.tier || before.mode != state.setup.mode {
                self.compute_us.store(0, Ordering::Relaxed);
            }
            self.running.store(state.usable(), Ordering::Release);
        }
        self.wake_engine();
    }

    /// 响度 0 到 [`MAX_GAIN`]，1 是原始响度；立刻生效，不影响推理
    pub fn set_gains(&self, vocals: f32, accompaniment: f32) {
        for (slot, value) in [
            (&self.vocal_gain, vocals),
            (&self.accompaniment_gain, accompaniment),
        ] {
            if value.is_finite() {
                slot.store(value.clamp(0.0, MAX_GAIN).to_bits(), Ordering::Release);
            }
        }
    }

    /// 播放倍速；提前量和够不够快都按它算
    pub fn set_playback_speed(&self, speed: f32) {
        if speed.is_finite() && speed > 0.0 {
            self.playback_speed
                .store(speed.to_bits(), Ordering::Release);
        }
    }

    fn playback_speed(&self) -> f32 {
        f32::from_bits(self.playback_speed.load(Ordering::Acquire))
    }

    pub fn gains(&self) -> (f32, f32) {
        let load = |slot: &AtomicU32| f32::from_bits(slot.load(Ordering::Acquire));
        (load(&self.vocal_gain), load(&self.accompaniment_gain))
    }

    pub fn status(&self) -> KaraokeStatus {
        let mut state = self.lock();
        let stream = state.live_streams().pop();
        let report = state.report;
        let blocked = if !state.setup.enabled {
            None
        } else if state.setup.installed.is_empty() {
            Some(Blocked::NotInstalled)
        } else if state.blocked.is_some() {
            state.blocked
        } else {
            stream
                .as_ref()
                .filter(|stream| stream.layout().is_none())
                .map(|_| Blocked::Format)
        };
        let buffered_seconds = stream
            .as_ref()
            .filter(|stream| stream.is_engaged())
            .map_or(0.0, |stream| stream.reserve_seconds());
        let phase = if !state.setup.enabled {
            KaraokePhase::Off
        } else if blocked.is_some() {
            KaraokePhase::Blocked
        } else if stream.is_none() {
            KaraokePhase::Idle
        } else if buffered_seconds > 0.0 {
            KaraokePhase::Active
        } else if report.is_some_and(|report| report.speed < self.playback_speed()) {
            KaraokePhase::CatchingUp
        } else {
            KaraokePhase::Preparing
        };
        let report = report.filter(|_| state.usable());
        KaraokeStatus {
            phase,
            blocked,
            tier: report.map(|report| report.tier),
            lighter: report.is_some_and(|report| report.lighter),
            threads: report.map(|report| report.threads),
            speed: report.map(|report| report.speed),
            buffered_seconds,
            memory_mb: report.map(|report| vocal_model(report.tier).memory_mb),
        }
    }

    /// 打开着，并且有模型可用
    pub(crate) fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    fn expected_compute(&self) -> Option<Duration> {
        match self.compute_us.load(Ordering::Relaxed) {
            0 => None,
            micros => Some(Duration::from_micros(micros)),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>, limit: Duration) -> MutexGuard<'a, State> {
        self.wake
            .wait_timeout(state, limit)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    /// 有新的声音或设置；需要而推理线程不在时启动它
    fn wake_engine(self: &Arc<Self>) {
        let mut state = self.lock();
        if state.worker_alive {
            self.wake.notify_all();
            return;
        }
        let needed = state.usable()
            && state
                .live_streams()
                .iter()
                .any(|stream| stream.is_engaged());
        if !needed {
            return;
        }
        let engine = engine::Engine::new(Arc::clone(self));
        let spawned = std::thread::Builder::new()
            .name("karaoke".into())
            .spawn(move || {
                let exit = WorkerExit(Arc::clone(engine.karaoke()));
                engine.run();
                drop(exit);
            });
        match spawned {
            Ok(_) => state.worker_alive = true,
            Err(error) => {
                log::warn!(target: "karaoke", "could not start the inference thread: {error}");
                self.fail(&mut state, Blocked::LoadFailed);
            }
        }
    }

    /// 没法继续工作，回到原声；改动设置后再试
    fn give_up(&self) {
        self.fail(&mut self.lock(), Blocked::LoadFailed);
    }

    fn block(&self, reason: Blocked, revision: u64) {
        let mut state = self.lock();
        // 失败的是改设置之前的那次，新的设置还没试过
        if state.revision == revision {
            self.fail(&mut state, reason);
        }
    }

    fn fail(&self, state: &mut State, reason: Blocked) {
        state.blocked = Some(reason);
        state.report = None;
        self.running.store(false, Ordering::Release);
    }

    fn report(&self, report: Report, compute: Duration) {
        let micros = u64::try_from(compute.as_micros()).unwrap_or(u64::MAX);
        self.compute_us.store(micros.max(1), Ordering::Relaxed);
        self.lock().report = Some(report);
    }

    #[cfg(test)]
    fn pretend_running(&self) {
        self.running.store(true, Ordering::Release);
    }
}

/// 推理线程崩溃时也要让出位置，否则以后再也不会启动
struct WorkerExit(Arc<Karaoke>);

impl Drop for WorkerExit {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let mut state = self.0.lock();
            state.worker_exited();
            self.0.fail(&mut state, Blocked::LoadFailed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gains_are_clamped_and_ignore_invalid_values() {
        let karaoke = Karaoke::new_shared();
        assert_eq!(karaoke.gains(), (0.0, 1.0));
        karaoke.set_gains(9.0, -1.0);
        assert_eq!(karaoke.gains(), (MAX_GAIN, 0.0));
        karaoke.set_gains(f32::NAN, 0.5);
        assert_eq!(karaoke.gains(), (MAX_GAIN, 0.5));
    }

    #[test]
    fn a_lighter_model_exists_only_when_it_is_installed() {
        let setup = |tiers: &[VocalTier]| Setup {
            revision: 0,
            tier: VocalTier::Ultra,
            mode: PerformanceMode::Auto,
            installed: tiers.iter().map(|tier| (*tier, PathBuf::new())).collect(),
        };
        let [standard, ultra] = [VocalTier::Standard, VocalTier::Ultra].map(vocal_model);
        let both = setup(&[VocalTier::Standard, VocalTier::Ultra]);
        assert!(both.has_lighter_than(ultra));
        assert!(!both.has_lighter_than(standard));
        assert!(!setup(&[VocalTier::Ultra]).has_lighter_than(ultra));
    }

    #[test]
    fn it_only_runs_with_a_model() {
        let karaoke = Karaoke::new_shared();
        karaoke.configure(|setup| setup.enabled = true);
        assert!(!karaoke.is_running());
        assert_eq!(karaoke.status().blocked, Some(Blocked::NotInstalled));
        karaoke.configure(|setup| {
            setup.installed = vec![(VocalTier::Standard, PathBuf::from("missing.pte"))];
        });
        assert!(karaoke.is_running());
        assert_eq!(karaoke.status().phase, KaraokePhase::Idle);
        assert!(!karaoke.lock().worker_alive, "没有会话时不启动推理线程");
        karaoke.configure(|setup| setup.enabled = false);
        assert_eq!(karaoke.status().phase, KaraokePhase::Off);
    }

    #[test]
    fn a_model_that_cannot_be_loaded_blocks_until_something_changes() {
        let karaoke = Karaoke::new_shared();
        karaoke.configure(|setup| {
            setup.enabled = true;
            setup.installed = vec![(VocalTier::Standard, PathBuf::from("missing.pte"))];
        });
        let stream = karaoke.open_stream(48_000, 2, 2);
        let mut feed = karaoke.feed(&stream);
        feed.engage(0, &[]);
        feed.push(&vec![0.1; 48_000 * 2 * 8]);
        let deadline = Instant::now() + Duration::from_secs(5);
        while karaoke.is_running() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(karaoke.status().blocked, Some(Blocked::LoadFailed));
        assert!(!feed.holds_start(), "用不了就不能拖住起播");
        // 没有会话可算，改了设置也不会马上再试、再失败一次
        drop((feed, stream));
        karaoke.configure(|setup| setup.mode = PerformanceMode::Balanced);
        assert!(karaoke.is_running());
    }

    #[test]
    fn unsupported_formats_are_reported() {
        let karaoke = Karaoke::new_shared();
        karaoke.configure(|setup| {
            setup.enabled = true;
            setup.installed = vec![(VocalTier::Standard, PathBuf::from("missing.pte"))];
        });
        let stream = karaoke.open_stream(32_000, 2, 2);
        assert!(!karaoke.feed(&stream).wanted());
        assert_eq!(karaoke.status().blocked, Some(Blocked::Format));
        drop(stream);
        assert_eq!(karaoke.status().phase, KaraokePhase::Idle);
    }

    #[test]
    fn the_chosen_model_falls_back_to_what_is_installed() {
        let path = PathBuf::from("m");
        let mut setup = Setup {
            revision: 0,
            tier: VocalTier::Ultra,
            mode: PerformanceMode::Auto,
            installed: vec![(VocalTier::Standard, path.clone())],
        };
        assert_eq!(setup.model(false).unwrap().0.tier, VocalTier::Standard);
        setup.installed.push((VocalTier::Ultra, path));
        assert_eq!(setup.model(false).unwrap().0.tier, VocalTier::Ultra);
        assert_eq!(setup.model(true).unwrap().0.tier, VocalTier::Standard);
        setup.installed.remove(0);
        assert_eq!(setup.model(true).unwrap().0.tier, VocalTier::Ultra);
    }
}
