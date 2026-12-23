//! 解码线程：把歌曲解码进输出缓冲
//!
//! 卡拉 OK 打开时另开一个线程往前多解码一段，经 [`VocalFeed`] 留一份给人声分离，
//! 本线程再按原来的顺序送进输出缓冲。分开以后，网络卡住时已经解码好的照样能放。
//! 声音本身不改动，两路响度由输出回调混合，所以调节立刻生效，关掉也不用重建会话。

use super::*;
use neri_neural::karaoke::VocalFeed;

/// 多解码的部分一次处理这么多帧
const AHEAD_BATCH_FRAMES: usize = 1_024;
/// 提前量攒满以后隔这么久补一次，不为几帧醒来一次
const AHEAD_REST: Duration = Duration::from_millis(200);

/// 解码线程退出时标记解码结束，解码器崩溃（panic）也不例外：
/// 漏标的话缓冲放完后会一直等数据，界面显示播放中却没有声音，也不会切到下一首
struct DecodeFinished(Arc<PlaybackShared>);

impl Drop for DecodeFinished {
    fn drop(&mut self) {
        if thread::panicking() {
            log::error!(target: "cpal-output", "decode worker panicked, ending the stream here");
        }
        self.0.finish();
    }
}

pub(super) fn spawn_decode_worker(
    source: Box<dyn PcmSource>,
    shared: Arc<PlaybackShared>,
    shared_level: Arc<Mutex<SharedAudioLevel>>,
    playback_generation: Arc<AtomicU64>,
    expected_generation: u64,
    read_cancellation: RemoteReadCancellation,
) -> Result<JoinHandle<()>, String> {
    thread::Builder::new()
        .name("audio-decode".into())
        .spawn(move || {
            let finished = DecodeFinished(Arc::clone(&shared));
            let stop_reason = || {
                if shared.cancelled.load(Ordering::Acquire) {
                    Some("cancelled")
                } else if playback_generation.load(Ordering::Acquire) != expected_generation {
                    Some("generation_changed")
                } else if read_cancellation.is_cancelled() {
                    Some("operation_superseded")
                } else {
                    None
                }
            };
            let mut worker = DecodeWorker::new(source, &shared, shared_level);
            let exit_reason = loop {
                if let Some(reason) = stop_reason() {
                    break reason;
                }
                match worker.step() {
                    Step::Busy => {}
                    Step::Wait => shared.wait_for_room(),
                    Step::Done => break stop_reason().unwrap_or("decoder_exhausted"),
                }
            };
            log::info!(
                target: "cpal-output",
                "decode worker exit reason={}, frames={}, generation={}",
                exit_reason,
                worker.frames_pushed,
                expected_generation,
            );
            drop(finished);
            worker.serve_tail(|| stop_reason().is_some());
        })
        .map_err(|error| format!("Could not start decoder worker: {error}"))
}

enum Step {
    Busy,
    /// 输出缓冲满了，或者在等别的线程
    Wait,
    /// 整首都交给了输出缓冲
    Done,
}

/// 解码器和它写到一半的一帧；提前解码时整个交给另一个线程
struct Decoder {
    converter: FrameResampler,
    exhausted: bool,
    frame: Vec<f32>,
    sample_rate: u32,
}

impl Decoder {
    fn next_frame(&mut self) -> bool {
        self.exhausted = !self.converter.next_frame(self.sample_rate, &mut self.frame);
        !self.exhausted
    }

    /// 一直往前解码，直到歌曲结束或者被叫停
    fn read_ahead(&mut self, feed: &VocalFeed, shared: &PlaybackShared, stop: &AtomicBool) {
        let mut batch = Vec::with_capacity(AHEAD_BATCH_FRAMES * self.frame.len());
        while !self.exhausted && !stop.load(Ordering::Acquire) {
            if feed.room() < AHEAD_BATCH_FRAMES {
                shared.rest_unless(stop, AHEAD_REST);
                continue;
            }
            batch.clear();
            for _ in 0..AHEAD_BATCH_FRAMES {
                if !self.next_frame() {
                    break;
                }
                batch.extend_from_slice(&self.frame);
            }
            feed.push(&batch);
        }
        if self.exhausted {
            feed.finish();
        }
    }
}

/// 正在提前解码的线程；丢弃时叫停并等它退出，解码器随后才算释放
struct ReadAhead {
    shared: Arc<PlaybackShared>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Box<Decoder>>>,
}

impl ReadAhead {
    /// 线程启动不了时把解码器还回来
    fn start(shared: &Arc<PlaybackShared>, decoder: Box<Decoder>) -> Result<Self, Box<Decoder>> {
        let stop = Arc::new(AtomicBool::new(false));
        // 启动失败时闭包会被丢掉，所以解码器等线程起来以后再交过去
        let (sender, receiver) = mpsc::channel::<Box<Decoder>>();
        let spawned = thread::Builder::new()
            .name("audio-read-ahead".into())
            .spawn({
                let (shared, stop) = (Arc::clone(shared), Arc::clone(&stop));
                move || {
                    let mut decoder = receiver.recv().expect("the decoder follows the thread");
                    let feed = shared.effects.karaoke.feed(&shared.vocals);
                    decoder.read_ahead(&feed, &shared, &stop);
                    decoder
                }
            });
        match spawned {
            Ok(thread) => {
                sender.send(decoder).map_err(|unsent| unsent.0)?;
                Ok(Self {
                    shared: Arc::clone(shared),
                    stop,
                    thread: Some(thread),
                })
            }
            Err(error) => {
                log::warn!(target: "cpal-output", "could not start the read-ahead thread: {error}");
                Err(decoder)
            }
        }
    }

    fn stop(&self) {
        if !self.stop.swap(true, Ordering::AcqRel) {
            self.shared.wake_waiters();
        }
    }

    /// 已经退出就把解码器拿回来；它崩溃时在本线程继续崩溃，照常标记解码结束
    fn reclaim(&mut self) -> Option<Box<Decoder>> {
        let thread = self.thread.take_if(|thread| thread.is_finished())?;
        match thread.join() {
            Ok(decoder) => Some(decoder),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }
}

impl Drop for ReadAhead {
    fn drop(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct DecodeWorker<'a> {
    shared: &'a Arc<PlaybackShared>,
    /// 提前解码期间是 None
    decoder: Option<Box<Decoder>>,
    ahead: Option<ReadAhead>,
    frames_pushed: u64,
    vocals: VocalFeed,
    batch: Vec<f32>,
    taps: PcmTaps,
}

impl<'a> DecodeWorker<'a> {
    fn new(
        source: Box<dyn PcmSource>,
        shared: &'a Arc<PlaybackShared>,
        shared_level: Arc<Mutex<SharedAudioLevel>>,
    ) -> Self {
        let converter = FrameResampler::new(source);
        Self {
            taps: PcmTaps::new(shared, shared_level, converter.source_channels()),
            decoder: Some(Box::new(Decoder {
                converter,
                exhausted: false,
                frame: vec![0.0; shared.channels],
                sample_rate: shared.sample_rate,
            })),
            ahead: None,
            frames_pushed: 0,
            vocals: shared.effects.karaoke.feed(&shared.vocals),
            batch: Vec::new(),
            shared,
        }
    }

    fn step(&mut self) -> Step {
        if !self.vocals.engaged() && self.vocals.wanted() {
            self.engage();
        }
        if self.vocals.engaged() {
            self.step_ahead()
        } else {
            self.step_direct()
        }
    }

    /// 放到一半才打开时，输出缓冲里还没播的也要算上，从当前位置就能分出人声
    fn engage(&mut self) {
        self.shared.ring.copy_unread(&mut self.batch);
        self.vocals.engage(self.frames_pushed, &self.batch);
    }

    /// 整首都进了输出缓冲、还没放完时（比如正好暂停在结尾）打开卡拉 OK，剩下的几秒也要分离
    fn serve_tail(&mut self, stopped: impl Fn() -> bool) {
        // 文件和网络连接不用再占着
        self.decoder = None;
        self.ahead = None;
        while !self.vocals.engaged() && self.shared.ring.readable_samples() > 0 && !stopped() {
            if self.vocals.wanted() {
                self.engage();
                self.vocals.finish();
            } else {
                self.shared.wait_for_room();
            }
        }
    }

    /// 没有打开卡拉 OK：解码一帧，直接写进输出缓冲
    fn step_direct(&mut self) -> Step {
        let Some(decoder) = self.decoder.as_mut().filter(|decoder| !decoder.exhausted) else {
            self.taps.finish();
            return Step::Done;
        };
        if self.shared.ring.writable_samples() < self.shared.channels {
            return Step::Wait;
        }
        if !decoder.next_frame() {
            return Step::Busy;
        }
        if self.shared.ring.try_push_frame(&decoder.frame) {
            self.frames_pushed += 1;
            self.taps.observe(&decoder.frame);
            self.shared.update_buffering_state();
        }
        Step::Busy
    }

    /// 打开了卡拉 OK：另一个线程往前解码，这里把排着的送进输出缓冲
    fn step_ahead(&mut self) -> Step {
        let handed = self.hand_over();
        let holding = self.vocals.holds_start();
        if !holding {
            self.shared.update_buffering_state();
        }
        let wanted = self.vocals.wanted();
        self.tend_reader(wanted);
        // 解码器回到手上以后不会再有新的声音排进来
        let drained = self.decoder.is_some() && self.vocals.queued_frames() == 0;
        if drained && !wanted {
            // 关掉了：已经多解码的都交出去了，回到直接写
            self.vocals.release();
            return Step::Busy;
        }
        if drained && !holding && self.decoder.as_ref().is_some_and(|it| it.exhausted) {
            self.taps.finish();
            return Step::Done;
        }
        if handed {
            Step::Busy
        } else {
            Step::Wait
        }
    }

    /// 按顺序把多解码的交给输出缓冲，缓冲有多少空位交多少
    fn hand_over(&mut self) -> bool {
        let channels = self.shared.channels.max(1);
        let room = self.shared.ring.writable_samples() / channels;
        let taken = self
            .vocals
            .take(&mut self.batch, room.min(AHEAD_BATCH_FRAMES));
        for frame in self.batch.chunks_exact(channels) {
            // 只有本线程写，刚才量过的空位只会变多
            let pushed = self.shared.ring.try_push_frame(frame);
            debug_assert!(pushed);
            self.frames_pushed += 1;
            self.taps.observe(frame);
        }
        taken > 0
    }

    /// 需要时让提前解码的线程跑起来，不需要时叫停；它退出后收回解码器
    fn tend_reader(&mut self, wanted: bool) {
        if let Some(ahead) = &mut self.ahead {
            if !wanted {
                ahead.stop();
            }
            self.decoder = ahead.reclaim();
            if self.decoder.is_some() {
                self.ahead = None;
            }
        }
        if !wanted {
            return;
        }
        if let Some(decoder) = self.decoder.take_if(|decoder| !decoder.exhausted) {
            match ReadAhead::start(self.shared, decoder) {
                Ok(ahead) => self.ahead = Some(ahead),
                Err(decoder) => {
                    self.decoder = Some(decoder);
                    self.vocals.give_up();
                }
            }
        }
    }
}

/// 送进输出缓冲的声音顺便给响度统计和界面的律动用
struct PcmTaps {
    loudness: LoudnessMeter,
    measured_channels: usize,
    analyzer: AudioAnalyzer,
    analysis: Vec<f32>,
    shared_level: Arc<Mutex<SharedAudioLevel>>,
}

impl PcmTaps {
    fn new(
        shared: &PlaybackShared,
        shared_level: Arc<Mutex<SharedAudioLevel>>,
        source_channels: usize,
    ) -> Self {
        let mut analyzer = AudioAnalyzer::new();
        analyzer.configure(shared.sample_rate, ANALYSIS_FRAME_SIZE);
        Self {
            loudness: LoudnessMeter::new(Arc::clone(&shared.loudness)),
            measured_channels: loudness_channels(source_channels, shared.channels),
            analyzer,
            analysis: Vec::with_capacity(ANALYSIS_FRAME_SIZE),
            shared_level,
        }
    }

    fn observe(&mut self, frame: &[f32]) {
        self.loudness.observe(&frame[..self.measured_channels]);
        self.analysis.push(frame[0]);
        if self.analysis.len() >= ANALYSIS_FRAME_SIZE {
            let result = self.analyzer.analyze_frame(&self.analysis);
            SharedAudioLevel::try_update(&self.shared_level, result.level, result.beat_impulse);
            self.analysis.clear();
        }
    }

    fn finish(&mut self) {
        self.loudness.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::render_test_shared;
    use super::*;
    use crate::pcm::PcmSeekError;
    use neri_neural::assets::{vocal_model, VocalTier};
    use neri_neural::karaoke::Blocked;

    const RATE: u32 = 48_000;

    struct Tone {
        samples: std::vec::IntoIter<f32>,
        /// 放开之前，读到最后就一直等着，像断了的网络
        connected: Arc<AtomicBool>,
    }

    impl Tone {
        fn boxed(samples: Vec<f32>, connected: bool) -> (Box<dyn PcmSource>, Arc<AtomicBool>) {
            let connected = Arc::new(AtomicBool::new(connected));
            let source = Self {
                samples: samples.into_iter(),
                connected: Arc::clone(&connected),
            };
            (Box::new(source), connected)
        }
    }

    impl Iterator for Tone {
        type Item = f32;

        fn next(&mut self) -> Option<f32> {
            self.samples.next().or_else(|| {
                while !self.connected.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(1));
                }
                None
            })
        }
    }

    impl PcmSource for Tone {
        fn channels(&self) -> u16 {
            2
        }

        fn sample_rate(&self) -> u32 {
            RATE
        }

        fn total_duration(&self) -> Option<Duration> {
            None
        }

        fn try_seek(&mut self, _position: Duration) -> Result<(), PcmSeekError> {
            Err(PcmSeekError::new("not seekable"))
        }
    }

    struct Playback {
        shared: Arc<PlaybackShared>,
        mixer: VocalMixer,
        worker: JoinHandle<()>,
    }

    impl Playback {
        fn of(song: Vec<f32>, prepare: impl FnOnce(&PlaybackShared)) -> Self {
            Self::from_source(Tone::boxed(song, true).0, prepare)
        }

        fn from_source(source: Box<dyn PcmSource>, prepare: impl FnOnce(&PlaybackShared)) -> Self {
            let shared = render_test_shared(2, RATE as usize);
            shared.buffering.store(true, Ordering::Release);
            prepare(&shared);
            let worker = spawn_decode_worker(
                source,
                Arc::clone(&shared),
                SharedAudioLevel::new(),
                Arc::new(AtomicU64::new(1)),
                1,
                RemoteReadCancellation::new(Arc::clone(&shared.cancelled), None),
            )
            .unwrap();
            Self {
                mixer: shared.effects.karaoke.mixer(&shared.vocals),
                worker,
                shared,
            }
        }

        /// 一直放到结尾，`before_each` 在每次取声音之前调用，返回 false 就先等一等
        fn run(mut self, mut before_each: impl FnMut(&PlaybackShared, usize) -> bool) -> Vec<f32> {
            let mut played = Vec::new();
            let mut block = [0.0; 960];
            let started = Instant::now();
            loop {
                assert!(started.elapsed() < Duration::from_secs(60), "播放停住了");
                let finished = self.shared.finished.load(Ordering::Acquire);
                let buffering = self.shared.buffering.load(Ordering::Acquire);
                if buffering || !before_each(&self.shared, played.len() / 2) {
                    thread::sleep(Duration::from_millis(1));
                    continue;
                }
                let frames = self.shared.ring.pop_frames(&mut block, 2);
                self.mixer.process(&mut block[..frames * 2], 2);
                played.extend_from_slice(&block[..frames * 2]);
                if frames == 0 {
                    if finished {
                        break;
                    }
                    thread::sleep(Duration::from_micros(200));
                }
            }
            self.worker.join().unwrap();
            played
        }
    }

    fn ramp(frames: usize) -> Vec<f32> {
        (0..frames * 2).map(|at| at as f32 / 1e6).collect()
    }

    fn enable(shared: &PlaybackShared, enabled: bool, model: &Path) {
        shared.effects.karaoke.configure(|setup| {
            setup.enabled = enabled;
            setup.installed = vec![(VocalTier::Standard, model.to_path_buf())];
        });
    }

    #[test]
    fn a_broken_model_leaves_the_song_untouched() {
        let song = ramp(RATE as usize * 3);
        let playback = Playback::of(song.clone(), |shared| {
            enable(shared, true, Path::new("missing.pte"));
        });
        assert!(playback.run(|_, _| true) == song);
    }

    #[test]
    fn switching_while_playing_neither_drops_nor_repeats_samples() {
        let song = ramp(RATE as usize * 4);
        let playback = Playback::of(song.clone(), |_| {});
        let mut switches = 0;
        let played = playback.run(|shared, frame| {
            if frame >= switches * 6_000 {
                switches += 1;
                // 两路都是原始响度时，开着也应该和原曲一样
                shared.effects.karaoke.set_gains(1.0, 1.0);
                enable(shared, switches % 2 == 1, Path::new("missing.pte"));
            }
            true
        });
        assert!(played == song);
        assert!(switches > 20);
    }

    #[test]
    fn switching_on_after_the_whole_song_is_decoded_still_reaches_the_engine() {
        // 0.4 秒：装得进半秒的输出缓冲，解码早就结束了；又比计算要让出的 0.3 秒长
        let song = ramp(RATE as usize * 2 / 5);
        let playback = Playback::of(song.clone(), |_| {});
        let mut switched = false;
        let played = playback.run(|shared, frame| {
            if frame == 0 && !shared.finished.load(Ordering::Acquire) {
                return false;
            }
            if frame > 0 && !switched {
                switched = true;
                enable(shared, true, Path::new("missing.pte"));
            }
            // 推理线程拿到了剩下的声音，才会去载入这个不存在的模型
            !switched || shared.effects.karaoke.status().blocked == Some(Blocked::LoadFailed)
        });
        assert!(played == song);
    }

    #[test]
    fn decoded_audio_keeps_playing_while_the_network_is_stuck() {
        // 不够一个分离窗口，人声一直算不出来；远多于输出缓冲的一秒
        let song = ramp(RATE as usize * 3);
        let (source, connected) = Tone::boxed(song.clone(), false);
        let playback = Playback::from_source(source, |shared| {
            enable(shared, true, Path::new("missing.pte"));
        });
        let played = playback.run(|_, frame| {
            // 只剩卡在读取里的那一批时才重新连上
            if frame + AHEAD_BATCH_FRAMES > song.len() / 2 {
                connected.store(true, Ordering::Release);
            }
            true
        });
        assert!(played == song);
    }

    /// 真模型：纯伴奏应该原样留在伴奏里，人声一路几乎没有声音
    #[test]
    #[ignore = "needs NERI_NEURAL_MODELS pointing at a folder with the vocal separation model"]
    fn accompaniment_stays_in_the_accompaniment() {
        let models = PathBuf::from(std::env::var_os("NERI_NEURAL_MODELS").expect("model folder"));
        let model = vocal_model(VocalTier::Standard).file.path_in(&models);
        let song: Vec<f32> = (0..RATE as usize * 20)
            .flat_map(|frame| {
                let time = frame as f32 / RATE as f32;
                let chord: f32 = [110.0, 220.0, 277.18, 329.63]
                    .iter()
                    .map(|hz| (time * hz * std::f32::consts::TAU).sin() * 0.05)
                    .sum();
                let pluck = (-(time % 0.5) * 6.0).exp();
                [chord * pluck, chord * pluck * 0.8]
            })
            .collect();
        let level = |samples: &[f32]| {
            (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
        };
        let [accompaniment, vocals] = [(0.0, 1.0), (1.0, 0.0)].map(|(vocals, accompaniment)| {
            let started = Instant::now();
            let playback = Playback::of(song.clone(), |shared| {
                shared.effects.karaoke.set_gains(vocals, accompaniment);
                enable(shared, true, &model);
            });
            let played = playback.run(|shared, frame| {
                let status = shared.effects.karaoke.status();
                let near_end = frame + RATE as usize * 2 > song.len() / 2;
                near_end || status.buffered_seconds > 1.0
            });
            println!("played in {:?}", started.elapsed());
            assert_eq!(played.len(), song.len());
            played
        });
        let missing: Vec<f32> = song
            .iter()
            .zip(&accompaniment)
            .map(|(a, b)| a - b)
            .collect();
        println!(
            "song {:.4}, lost from the accompaniment {:.4}, heard as vocals {:.4}",
            level(&song),
            level(&missing),
            level(&vocals)
        );
        assert!(level(&missing) < level(&song) * 0.1);
        assert!(level(&vocals) < level(&song) * 0.1);
    }
}
