//! 推理线程：给正在播放的会话逐个窗口分离人声
//!
//! 一个进程一个线程，第一次需要时启动，闲下来一会儿就连同模型一起退出。
//! 调度只看手上有没有一个完整窗口的声音，没有就睡着等解码线程叫醒，不轮询。

use super::resample::{Decimator, Upsampler};
use super::separator::{window_frames, Separator};
use super::stream::{frames_in, RateLayout, VocalStream, LOOKAHEAD};
use super::tuner::{Tuner, Tuning, Verdict};
use super::{Blocked, Karaoke, Report, Setup};
use crate::assets::{VocalModel, VocalTier};
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// 暂停、停止播放这么久以后释放模型
const IDLE_UNLOAD: Duration = Duration::from_secs(45);
/// 关掉以后留一小会儿，来回开关不用反复载入
const DISABLED_UNLOAD: Duration = Duration::from_secs(5);
/// 换模型、断流后重新开始时，新旧人声之间的过渡
const TAKEOVER_FADE: Duration = Duration::from_millis(50);
/// 还不知道算一个窗口要多久时，按这个估计从播放位置往后让多少
const ASSUMED_COMPUTE: Duration = Duration::from_millis(300);
/// 重新挑窗口时，窗口结尾离提前解码的尽头至少留这么远
const LOOKAHEAD_MARGIN: Duration = Duration::from_secs(1);

/// 一个会话算到了哪里
struct Lane {
    stream: Weak<VocalStream>,
    epoch: u32,
    tier: VocalTier,
    layout: RateLayout,
    /// 下一个窗口、下一段人声从哪一帧开始，都是会话帧号
    next: u64,
    publish_at: u64,
    fade_frames: usize,
    /// 上一个窗口多算出来的尾巴，与下一个窗口的开头交叉淡化；模型采样率的立体声
    tail: Vec<f32>,
    upsampler: Upsampler,
    done: bool,
}

/// 可以动手算的一个窗口；长度按模型采样率计
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Window {
    from: u64,
    valid: usize,
    last: bool,
}

impl Lane {
    fn new(stream: &Arc<VocalStream>, tier: VocalTier, layout: RateLayout) -> Self {
        Self {
            stream: Arc::downgrade(stream),
            epoch: stream.epoch(),
            tier,
            layout,
            next: 0,
            publish_at: 0,
            fade_frames: 0,
            tail: Vec::new(),
            upsampler: Upsampler::new(layout.ratio),
            done: false,
        }
    }

    fn restart_at(&mut self, frame: u64, fade_frames: usize) {
        self.next = frame;
        self.publish_at = frame;
        self.fade_frames = fade_frames;
        self.tail.clear();
        self.upsampler = Upsampler::new(self.layout.ratio);
        self.done = false;
    }

    /// 有完整的窗口（或者歌曲的结尾）就返回，否则告诉解码线程要等到哪一帧
    fn plan(&mut self, stream: &VocalStream, size: WindowSize, lead: u64) -> Option<Window> {
        if self.done {
            return None;
        }
        let ratio = self.layout.ratio as u64;
        let (start, end, ended) = stream.input_range();
        let played = stream.played();
        // 播放前不用让；播放中从现在开始算的，要到算完那一刻之后才用得上
        let earliest = if played == 0 { 0 } else { played + lead };
        if self.next < start || self.next + size.step as u64 * ratio <= earliest {
            let fade = frames_in(TAKEOVER_FADE, stream.rate());
            self.restart_at(earliest.max(start), fade);
        }
        let span = size.window as u64 * ratio;
        let available = end.saturating_sub(self.next);
        if available >= span {
            return Some(Window {
                from: self.next,
                valid: size.window,
                last: ended && available == span,
            });
        }
        if !ended {
            stream.expect_input(self.next + span);
            return None;
        }
        if available == 0 {
            // 跟不上而跳过了结尾时，手上的人声到不了曲终
            self.done = true;
            stream.set_complete(stream.timeline.range().1 >= end);
            return None;
        }
        Some(Window {
            from: self.next,
            valid: available.div_ceil(ratio) as usize,
            last: true,
        })
    }

    /// 接上一个窗口算好的人声
    fn accept(
        &mut self,
        stream: &VocalStream,
        window: Window,
        step: usize,
        vocals: &mut [f32],
        out: &mut Vec<f32>,
    ) {
        let fade = self.tail.len() / 2;
        for (frame, (new, old)) in vocals
            .chunks_exact_mut(2)
            .zip(self.tail.chunks_exact(2))
            .enumerate()
        {
            let rising = (frame + 1) as f32 / (fade + 1) as f32;
            for (new, old) in new.iter_mut().zip(old) {
                *new = old + (*new - old) * rising;
            }
        }
        let settled = if window.last { window.valid } else { step } * 2;
        self.tail.clear();
        if !window.last {
            self.tail.extend_from_slice(&vocals[settled..]);
        }
        out.clear();
        self.upsampler.push(&vocals[..settled], window.last, out);
        stream
            .timeline
            .publish(self.publish_at, out, self.fade_frames, stream.played());
        self.fade_frames = 0;
        self.publish_at += (out.len() / 2) as u64;
        self.next += (step * self.layout.ratio) as u64;
        if window.last {
            self.done = true;
            stream.set_complete(true);
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct WindowSize {
    window: usize,
    step: usize,
}

impl WindowSize {
    fn new(window: usize, overlap: f32) -> Self {
        let step = (window as f32 * (1.0 - overlap)).round() as usize;
        Self {
            window,
            step: step.clamp(window.div_ceil(2), window),
        }
    }
}

struct Loaded {
    tier: VocalTier,
    threads: usize,
    model_rate: u32,
    separator: Separator,
}

struct Job {
    stream: Arc<VocalStream>,
    layout: RateLayout,
    model: &'static VocalModel,
    path: PathBuf,
    tuning: Tuning,
    size: WindowSize,
    window: Window,
    /// 跟不上时还有更轻的模型可换
    can_go_lighter: bool,
    revision: u64,
}

pub(super) struct Engine {
    karaoke: Arc<Karaoke>,
    cores: usize,
    tuner: Tuner,
    /// 设置变过几次；变了就重新从用户选的模型和参数开始
    revision: Option<u64>,
    /// 播放到这个倍速时选中的模型跟不上，暂时用较轻的；倍速降下来再试一次
    too_slow_at: Option<f32>,
    loaded: Option<Loaded>,
    lanes: Vec<Lane>,
    source: Vec<f32>,
    window: Vec<f32>,
    published: Vec<f32>,
}

impl Engine {
    pub(super) fn new(karaoke: Arc<Karaoke>) -> Self {
        let cores = std::thread::available_parallelism().map_or(2, usize::from);
        Self {
            karaoke,
            cores,
            tuner: Tuner::new(super::PerformanceMode::Auto, cores, false),
            revision: None,
            too_slow_at: None,
            loaded: None,
            lanes: Vec::new(),
            source: Vec::new(),
            window: Vec::new(),
            published: Vec::new(),
        }
    }

    pub(super) fn karaoke(&self) -> &Arc<Karaoke> {
        &self.karaoke
    }

    pub(super) fn run(mut self) {
        crate::priority::lower_current_thread();
        while let Some(job) = self.next_job() {
            if let Err(error) = self.work(&job) {
                log::warn!(target: "karaoke", "vocal separation failed: {error}");
                self.loaded = None;
                self.karaoke.block(Blocked::LoadFailed, job.revision);
            }
        }
        log::debug!(target: "karaoke", "inference thread is idle, releasing the model");
    }

    /// 睡到有窗口可算；闲够久了返回 None，线程随后退出
    fn next_job(&mut self) -> Option<Job> {
        let karaoke = Arc::clone(&self.karaoke);
        let mut state = karaoke.lock();
        let mut idle_since = Instant::now();
        loop {
            // 模型文件被删掉时马上放开，Windows 上占用着的文件删不掉
            if self
                .loaded
                .as_ref()
                .is_some_and(|loaded| !state.is_installed(loaded.tier))
            {
                self.loaded = None;
            }
            let setup = state.setup();
            let limit = if setup.is_some() {
                IDLE_UNLOAD
            } else {
                DISABLED_UNLOAD
            };
            if let Some(setup) = setup {
                let streams = state.live_streams();
                if let Some(job) = self.plan(&setup, &streams) {
                    return Some(job);
                }
            } else {
                // 关掉又马上打开时不能把关着的时间也算进去
                idle_since = idle_since.max(state.changed_at);
            }
            let Some(left) = limit
                .checked_sub(idle_since.elapsed())
                .filter(|left| !left.is_zero())
            else {
                state.worker_exited();
                return None;
            };
            state = karaoke.wait(state, left);
        }
    }

    fn plan(&mut self, setup: &Setup, streams: &[Arc<VocalStream>]) -> Option<Job> {
        let playback_speed = self.karaoke.playback_speed();
        let eased = self.too_slow_at.is_some_and(|speed| playback_speed < speed);
        if eased || self.revision != Some(setup.revision) {
            self.revision = Some(setup.revision);
            self.too_slow_at = None;
            let heavy = setup
                .model(false)
                .is_some_and(|(model, _)| model.tier == VocalTier::Ultra);
            self.tuner = Tuner::new(setup.mode, self.cores, heavy);
        }
        self.lanes.retain(|lane| lane.stream.strong_count() > 0);
        let lighter = self.too_slow_at.is_some();
        let (model, path) = setup.model(lighter)?;
        let can_go_lighter = !lighter && setup.has_lighter_than(model);
        let tuning = self.tuner.tuning();
        // 最近建立的会话优先：换歌时新歌等着起播，旧歌手上还有几秒现成的
        for stream in streams.iter().rev().filter(|stream| stream.is_engaged()) {
            let Some(layout) = stream.layout() else {
                continue;
            };
            let size = WindowSize::new(window_frames(model, layout.model_rate), tuning.overlap);
            // 偶尔一次特别慢（比如电脑睡眠）也不能让太多：窗口会落到提前解码的范围以外，再也等不到
            let longest = frames_in(LOOKAHEAD.saturating_sub(LOOKAHEAD_MARGIN), stream.rate())
                .saturating_sub(size.window * layout.ratio);
            let compute = self.karaoke.expected_compute().unwrap_or(ASSUMED_COMPUTE);
            let lead = frames_in(compute.mul_f32(playback_speed), stream.rate()).min(longest);
            let lane = self.lane(stream, model.tier, layout);
            if let Some(window) = lane.plan(stream, size, lead as u64) {
                return Some(Job {
                    stream: Arc::clone(stream),
                    layout,
                    model,
                    path: path.clone(),
                    tuning,
                    size,
                    window,
                    can_go_lighter,
                    revision: setup.revision,
                });
            }
        }
        None
    }

    fn lane(
        &mut self,
        stream: &Arc<VocalStream>,
        tier: VocalTier,
        layout: RateLayout,
    ) -> &mut Lane {
        let found = self
            .lanes
            .iter()
            .position(|lane| lane.stream.as_ptr() == Arc::as_ptr(stream));
        let index = match found {
            Some(index) => index,
            None => {
                self.lanes.push(Lane::new(stream, tier, layout));
                self.lanes.len() - 1
            }
        };
        let lane = &mut self.lanes[index];
        if lane.epoch != stream.epoch() || lane.tier != tier {
            // 从播放位置重新开始；已经公布的旧人声留着，算到哪里接替到哪里
            *lane = Lane::new(stream, tier, layout);
            stream.set_complete(false);
        }
        lane
    }

    fn work(&mut self, job: &Job) -> Result<(), String> {
        crate::priority::prefer_efficiency(job.tuning.background);
        self.load(job)?;
        let started = Instant::now();
        if !self.fill_window(job) {
            // 载入模型期间播放越过了窗口开头，重新挑一个
            return Ok(());
        }
        let Some(loaded) = self.loaded.as_mut() else {
            return Err("the model was not loaded".into());
        };
        loaded
            .separator
            .separate(&mut self.window, job.window.valid)?;
        let lane = self
            .lanes
            .iter_mut()
            .find(|lane| lane.stream.as_ptr() == Arc::as_ptr(&job.stream));
        // 算的时候会话重新开始过，这份结果的位置已经对不上
        if let Some(lane) = lane.filter(|lane| lane.epoch == job.stream.epoch()) {
            lane.accept(
                &job.stream,
                job.window,
                job.size.step,
                &mut self.window,
                &mut self.published,
            );
        }
        self.measure(job, started.elapsed());
        Ok(())
    }

    fn load(&mut self, job: &Job) -> Result<(), String> {
        let fits = self.loaded.as_ref().is_some_and(|loaded| {
            loaded.tier == job.model.tier
                && loaded.threads == job.tuning.threads
                && loaded.model_rate == job.layout.model_rate
        });
        if fits {
            return Ok(());
        }
        // 先释放旧的，两个模型不同时占着内存
        self.loaded = None;
        let started = Instant::now();
        let separator = Separator::open(job.model, &job.path, job.layout, job.tuning.threads)?;
        log::info!(
            target: "karaoke",
            "{} loaded in {} ms, {} thread(s), {} Hz",
            job.model.id,
            started.elapsed().as_millis(),
            job.tuning.threads,
            job.layout.model_rate,
        );
        self.loaded = Some(Loaded {
            tier: job.model.tier,
            threads: job.tuning.threads,
            model_rate: job.layout.model_rate,
            separator,
        });
        Ok(())
    }

    /// 返回 false 表示窗口开头的声音已经丢掉了
    fn fill_window(&mut self, job: &Job) -> bool {
        let ratio = job.layout.ratio;
        self.window.resize(job.size.window * 2, 0.0);
        if ratio == 1 {
            return job
                .stream
                .copy_window(job.window.from, &mut self.window)
                .is_some();
        }
        self.source.resize(self.window.len() * ratio, 0.0);
        let copied = job.stream.copy_window(job.window.from, &mut self.source);
        if copied.is_some() {
            Decimator::new(ratio).process(&self.source, &mut self.window);
        }
        copied.is_some()
    }

    fn measure(&mut self, job: &Job, elapsed: Duration) {
        let audio = job.size.step as f32 / job.layout.model_rate as f32;
        let speed = audio / elapsed.as_secs_f32().max(1e-6);
        self.karaoke.report(
            Report {
                tier: job.model.tier,
                threads: job.tuning.threads,
                speed,
                lighter: self.too_slow_at.is_some(),
            },
            elapsed,
        );
        if job.window.last {
            // 结尾的窗口大半是静音，快慢不作数
            return;
        }
        let playback_speed = self.karaoke.playback_speed();
        match self.tuner.observe(speed / playback_speed) {
            Verdict::Keep => {}
            Verdict::Changed => log::info!(
                target: "karaoke",
                "separation runs at {speed:.1}x, switching to {:?}",
                self.tuner.tuning()
            ),
            Verdict::TooSlow if job.can_go_lighter => {
                log::info!(target: "karaoke", "separation runs at {speed:.1}x, using a lighter model");
                self.too_slow_at = Some(playback_speed);
                self.tuner = Tuner::new(super::PerformanceMode::Auto, self.cores, false);
            }
            Verdict::TooSlow => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::karaoke::VocalFeed;
    use std::sync::atomic::Ordering;

    const SIZE: WindowSize = WindowSize {
        window: 100,
        step: 80,
    };

    fn lane_for(rate: u32) -> (Arc<VocalStream>, VocalFeed, Lane) {
        let karaoke = Karaoke::new_shared();
        let stream = Arc::new(VocalStream::new(rate, 2, 2));
        let mut feed = VocalFeed::new(karaoke, Arc::clone(&stream));
        feed.engage(0, &[]);
        let layout = RateLayout::of(rate).unwrap();
        let lane = Lane::new(&stream, VocalTier::Standard, layout);
        (stream, feed, lane)
    }

    /// 假装模型原样返回输入：时间线应当与输入完全一致
    fn separate_all(stream: &VocalStream, lane: &mut Lane) -> usize {
        let mut windows = 0;
        while let Some(window) = lane.plan(stream, SIZE, 0) {
            let mut vocals = vec![0.0; SIZE.window * 2];
            stream.copy_window(window.from, &mut vocals);
            lane.accept(stream, window, SIZE.step, &mut vocals, &mut Vec::new());
            windows += 1;
        }
        windows
    }

    #[test]
    fn overlapping_windows_join_without_a_seam() {
        let (stream, feed, mut lane) = lane_for(48_000);
        let audio: Vec<f32> = (0..1_000).map(|value| (value as f32 * 0.1).sin()).collect();
        for part in audio.chunks(130) {
            feed.push(part);
            separate_all(&stream, &mut lane);
        }
        assert!(!stream.is_complete());
        feed.finish();
        separate_all(&stream, &mut lane);
        assert!(stream.is_complete());
        assert_eq!(stream.timeline.range(), (0, 500));
        let reader = stream.timeline.reader().unwrap();
        for (frame, pair) in audio.chunks_exact(2).enumerate() {
            let read = reader.get(frame as u64).unwrap();
            assert!((read[0] - pair[0]).abs() < 1e-6 && (read[1] - pair[1]).abs() < 1e-6);
        }
    }

    #[test]
    fn a_song_that_ends_on_a_window_edge_is_finished_once() {
        let (stream, feed, mut lane) = lane_for(48_000);
        feed.push(&[0.5; 200]);
        feed.finish();
        assert_eq!(separate_all(&stream, &mut lane), 1);
        assert!(stream.is_complete());
        assert_eq!(stream.timeline.range(), (0, 100));
    }

    #[test]
    fn it_waits_for_a_whole_window_and_asks_for_the_right_frame() {
        let (stream, feed, mut lane) = lane_for(48_000);
        feed.push(&[0.0; 198]);
        assert_eq!(lane.plan(&stream, SIZE, 0), None);
        feed.push(&[0.0; 2]);
        let expected = Window {
            from: 0,
            valid: 100,
            last: false,
        };
        assert_eq!(lane.plan(&stream, SIZE, 0), Some(expected));
    }

    #[test]
    fn falling_behind_skips_ahead_of_the_play_position() {
        let (stream, feed, mut lane) = lane_for(48_000);
        feed.push(&[0.0; 2_000]);
        stream.set_played(300);
        let window = lane.plan(&stream, SIZE, 50).unwrap();
        assert_eq!(window.from, 350);
        stream.set_played(310);
        assert_eq!(
            lane.plan(&stream, SIZE, 50).unwrap().from,
            350,
            "还赶得上就不动"
        );
    }

    #[test]
    fn skipping_the_ending_is_not_reported_as_finished() {
        let (stream, feed, mut lane) = lane_for(48_000);
        feed.push(&[0.1; 150 * 2]);
        let window = lane.plan(&stream, SIZE, 0).unwrap();
        let mut vocals = vec![0.1; SIZE.window * 2];
        lane.accept(&stream, window, SIZE.step, &mut vocals, &mut Vec::new());
        feed.finish();
        // 剩下的 70 帧来不及算了
        stream.set_played(60);
        assert_eq!(lane.plan(&stream, SIZE, 100), None);
        assert!(!stream.is_complete());
        assert_eq!(lane.plan(&stream, SIZE, 0), None, "不会再回头");
    }

    #[test]
    fn one_very_slow_window_does_not_stop_the_rest() {
        let karaoke = Karaoke::new_shared();
        for tier in [VocalTier::Standard, VocalTier::Ultra] {
            let stream = karaoke.open_stream(48_000, 2, 2);
            let mut feed = karaoke.feed(&stream);
            feed.engage(0, &[]);
            feed.push(&vec![0.1; feed.room() * 2]);
            let mut taken = Vec::new();
            feed.take(&mut taken, 48_000);
            stream.set_played(48_000);
            feed.push(&vec![0.1; feed.room() * 2]);
            karaoke
                .compute_us
                .store(3_600_000_000, std::sync::atomic::Ordering::Relaxed);
            let setup = Setup {
                revision: 1,
                tier,
                mode: crate::karaoke::PerformanceMode::Auto,
                installed: vec![(tier, PathBuf::new())],
            };
            let job = Engine::new(Arc::clone(&karaoke)).plan(&setup, &[stream]);
            assert!(job.is_some_and(|job| job.window.from > 48_000), "{tier:?}");
        }
    }

    #[test]
    fn faster_playback_needs_a_faster_model_and_a_longer_lead() {
        let karaoke = Karaoke::new_shared();
        let stream = karaoke.open_stream(48_000, 2, 2);
        let mut feed = karaoke.feed(&stream);
        feed.engage(0, &[]);
        feed.push(&vec![0.1; feed.room() * 2]);
        let setup = Setup {
            revision: 1,
            tier: VocalTier::Ultra,
            mode: crate::karaoke::PerformanceMode::Auto,
            installed: [VocalTier::Standard, VocalTier::Ultra]
                .map(|tier| (tier, PathBuf::new()))
                .to_vec(),
        };
        let mut engine = Engine::new(Arc::clone(&karaoke));
        // 每个窗口都是 2.5 倍实时
        let mut separate_two = |playback_speed| {
            karaoke.set_playback_speed(playback_speed);
            let streams = [Arc::clone(&stream)];
            let job = engine.plan(&setup, &streams).unwrap();
            let audio = job.size.step as f32 / job.layout.model_rate as f32;
            for _ in 0..2 {
                engine.measure(&job, Duration::from_secs_f32(audio / 2.5));
            }
            job.model.tier
        };
        assert_eq!(separate_two(1.0), VocalTier::Ultra);
        assert_eq!(separate_two(2.0), VocalTier::Ultra, "从这里开始跟不上");
        assert_eq!(separate_two(2.0), VocalTier::Standard);
        assert_eq!(separate_two(1.0), VocalTier::Ultra, "倍速降下来再试一次");

        let mut start_of = |playback_speed| {
            karaoke.compute_us.store(500_000, Ordering::Relaxed);
            karaoke.set_playback_speed(playback_speed);
            engine.lanes.clear();
            let streams = [Arc::clone(&stream)];
            engine.plan(&setup, &streams).unwrap().window.from
        };
        const PLAYED: u64 = 480_000;
        feed.take(&mut Vec::new(), PLAYED as usize);
        stream.set_played(PLAYED);
        feed.push(&vec![0.1; feed.room() * 2]);
        assert_eq!(start_of(1.0), PLAYED + 24_000);
        assert_eq!(start_of(2.0), PLAYED + 48_000);
    }

    #[test]
    fn a_window_played_while_the_model_loaded_is_dropped() {
        let (stream, feed, mut lane) = lane_for(48_000);
        feed.push(&[0.1; 300 * 2]);
        let window = lane.plan(&stream, SIZE, 0).unwrap();
        let mut engine = Engine::new(Karaoke::new_shared());
        let job = Job {
            stream: Arc::clone(&stream),
            layout: lane.layout,
            model: crate::assets::vocal_model(VocalTier::Standard),
            path: PathBuf::new(),
            tuning: engine.tuner.tuning(),
            size: SIZE,
            window,
            can_go_lighter: false,
            revision: 0,
        };
        assert!(engine.fill_window(&job));
        let mut taken = Vec::new();
        feed.take(&mut taken, 100);
        stream.set_played(50);
        feed.take(&mut taken, 100);
        assert!(!engine.fill_window(&job));
        // 下一次从还没播的地方重新开始
        assert_eq!(lane.plan(&stream, SIZE, 20).unwrap().from, 70);
    }

    #[test]
    fn high_rates_are_published_at_the_output_rate() {
        let (stream, feed, mut lane) = lane_for(96_000);
        let layout = lane.layout;
        feed.push(&[0.25; 1_000 * 2]);
        feed.finish();
        while let Some(window) = lane.plan(&stream, SIZE, 0) {
            let mut vocals = vec![0.25; SIZE.window * 2];
            lane.accept(&stream, window, SIZE.step, &mut vocals, &mut Vec::new());
        }
        assert_eq!(layout.ratio, 2);
        assert_eq!(stream.timeline.range(), (0, 1_000));
        let reader = stream.timeline.reader().unwrap();
        for frame in 100..900 {
            assert!((reader.get(frame).unwrap()[0] - 0.25).abs() < 1e-3);
        }
    }

    #[test]
    fn the_step_never_drops_below_half_a_window() {
        assert_eq!(WindowSize::new(101, 0.9).step, 51);
        assert_eq!(WindowSize::new(100, 0.12).step, 88);
        assert_eq!(WindowSize::new(100, 0.0).step, 100);
    }
}
