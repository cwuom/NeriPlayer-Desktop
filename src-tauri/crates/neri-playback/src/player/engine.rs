//! PlayerEngine 对外接口：向音频控制线程投递命令并等待结果

use super::*;

impl PlayerEngine {
    pub fn new() -> Self {
        Self::with_playback_generation(Arc::new(AtomicU64::new(0)))
    }

    pub fn with_playback_generation(playback_generation: Arc<AtomicU64>) -> Self {
        // 先定下单调时钟原点，回调里就不会走到初始化分支
        metrics::monotonic_ns();
        let shared_audio_level = SharedAudioLevel::new();
        let effects = EffectsControl::new_shared();
        let seek_generation = Arc::new(AtomicU64::new(0));
        let transition_generation = Arc::new(AtomicU64::new(0));
        let output_removed = OutputRemovedSignal::default();
        let output_session_lost = OutputSessionLostSignal::default();
        let (cmd_tx, thread_alive) = spawn_audio_thread(
            Arc::clone(&shared_audio_level),
            Arc::clone(&effects),
            Arc::clone(&playback_generation),
            Arc::clone(&seek_generation),
            Arc::clone(&transition_generation),
            Arc::clone(&output_removed),
            Arc::clone(&output_session_lost),
        );
        Self {
            cmd_tx,
            thread_alive,
            is_playing: false,
            volume: 1.0,
            speed: 1.0,
            current_path: None,
            current_cache_entry: None,
            duration_ms: 0,
            shared_audio_level,
            effects,
            playback_generation,
            seek_generation,
            transition_generation,
            loaded_generation: None,
            ended_transition: None,
            clock: None,
            audio_info: None,
            output_removed,
            output_removed_transition: None,
            fade_resume_transition: None,
            fade_pause_transition: None,
            output_session_lost,
        }
    }

    fn ensure_alive(&mut self) {
        if self.thread_alive.load(Ordering::Acquire) {
            return;
        }
        log::warn!(target: "cpal-output", "audio thread stopped, restarting");
        let (cmd_tx, thread_alive) = spawn_audio_thread(
            Arc::clone(&self.shared_audio_level),
            Arc::clone(&self.effects),
            Arc::clone(&self.playback_generation),
            Arc::clone(&self.seek_generation),
            Arc::clone(&self.transition_generation),
            Arc::clone(&self.output_removed),
            Arc::clone(&self.output_session_lost),
        );
        self.cmd_tx = cmd_tx;
        self.thread_alive = thread_alive;
        let _ = self.cmd_tx.send(AudioCmd::SetVolume(self.volume));
        let _ = self.cmd_tx.send(AudioCmd::SetSpeed(self.speed));
    }

    fn ensure_request_current(&self, expected: u64) -> AppResult<()> {
        if self.playback_generation.load(Ordering::Acquire) == expected {
            Ok(())
        } else {
            Err(AppError::Audio(PLAYBACK_SUPERSEDED.into()))
        }
    }

    /// 发送播放命令到音频线程，不等待结果。返回 PlayRequest 供锁外等待。
    fn request_start_source(
        &mut self,
        source: AudioSource,
        start_position_ms: u64,
        transition: PlayTransition,
        expected_generation: u64,
        current_path: String,
    ) -> AppResult<PlayRequest> {
        self.ensure_alive();
        self.ensure_request_current(expected_generation)?;
        let transition_generation = self.transition_generation.fetch_add(1, Ordering::AcqRel) + 1;
        let prepare_cancel = Arc::new(AtomicBool::new(false));
        let is_remote = matches!(
            source,
            AudioSource::Remote(_, _) | AudioSource::Growing(_, _, _)
        );
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(AudioCmd::Play {
                source,
                start_position_ms,
                transition,
                playback_generation: expected_generation,
                transition_generation,
                prepare_cancel: Arc::clone(&prepare_cancel),
                issued_ns: metrics::monotonic_ns(),
                reply: reply_tx,
            })
            .map_err(|_| AppError::Audio("Audio thread disconnected".into()))?;

        let fade_ms = match transition {
            PlayTransition::Replace => 0,
            PlayTransition::Crossfade {
                fade_out_ms,
                fade_in_ms,
            } => fade_out_ms.max(fade_in_ms),
        };
        Ok(PlayRequest {
            reply_rx,
            expected_generation,
            current_path,
            fade_ms,
            prepare_cancel,
            is_remote,
        })
    }

    /// 用音频线程返回的结果更新播放器状态
    pub fn complete_start(
        &mut self,
        result: PlaybackStarted,
        expected_generation: u64,
        current_path: String,
    ) -> AppResult<u64> {
        self.ensure_request_current(expected_generation)?;
        self.is_playing = true;
        self.current_path = Some(current_path);
        self.current_cache_entry = result.cache_entry;
        self.duration_ms = result.duration_ms;
        self.loaded_generation = Some(expected_generation);
        self.ended_transition = None;
        self.clock = Some(result.clock);
        self.audio_info = Some(result.audio_info);
        Ok(result.duration_ms)
    }

    /// 放的是没有整首文件、也不写进缓存条目的流
    pub fn plays_growing_stream(&self) -> bool {
        self.current_path.as_deref() == Some(GROWING_PATH)
    }

    pub fn playback_audio_info(&self, request_generation: u64) -> Option<SourceAudioInfo> {
        if self.loaded_generation == Some(request_generation)
            && self.playback_generation.load(Ordering::Acquire) == request_generation
        {
            self.audio_info.clone()
        } else {
            None
        }
    }

    /// 便捷方法：发送命令并阻塞等待（持锁整个过程，仅限内部无并发要求场景）
    fn start_source(
        &mut self,
        source: AudioSource,
        start_position_ms: u64,
        transition: PlayTransition,
        expected_generation: u64,
        current_path: String,
    ) -> AppResult<u64> {
        let request = self.request_start_source(
            source,
            start_position_ms,
            transition,
            expected_generation,
            current_path,
        )?;
        let started = wait_for_play_result(&request)?;
        self.complete_start(started, request.expected_generation, request.current_path)
    }

    pub fn play_file(&mut self, path: &str, generation: u64) -> AppResult<u64> {
        self.play_file_at_with_hint(path, 0, 0, generation)
    }

    pub fn play_file_with_hint(
        &mut self,
        path: &str,
        duration_hint_ms: u64,
        generation: u64,
    ) -> AppResult<u64> {
        self.play_file_at_with_hint(path, duration_hint_ms, 0, generation)
    }

    pub fn play_file_at(
        &mut self,
        path: &str,
        start_position_ms: u64,
        generation: u64,
    ) -> AppResult<u64> {
        self.play_file_at_with_hint(path, 0, start_position_ms, generation)
    }

    pub fn play_file_at_with_hint(
        &mut self,
        path: &str,
        duration_hint_ms: u64,
        start_position_ms: u64,
        generation: u64,
    ) -> AppResult<u64> {
        self.start_source(
            AudioSource::File(path.into(), duration_hint_ms),
            start_position_ms,
            PlayTransition::Replace,
            generation,
            path.into(),
        )
    }

    pub fn play_bytes(
        &mut self,
        data: Vec<u8>,
        duration_hint_ms: u64,
        generation: u64,
    ) -> AppResult<u64> {
        self.play_bytes_at(data, duration_hint_ms, 0, generation)
    }

    pub fn play_bytes_at(
        &mut self,
        data: Vec<u8>,
        duration_hint_ms: u64,
        start_position_ms: u64,
        generation: u64,
    ) -> AppResult<u64> {
        self.start_source(
            AudioSource::Bytes(Arc::<[u8]>::from(data), duration_hint_ms),
            start_position_ms,
            PlayTransition::Replace,
            generation,
            "__bytes__".into(),
        )
    }

    pub fn play_stream(
        &mut self,
        reader: GrowingAudioReader,
        duration_hint_ms: u64,
        generation: u64,
    ) -> AppResult<u64> {
        self.play_stream_at(reader, duration_hint_ms, 0, generation)
    }

    pub fn play_stream_at(
        &mut self,
        reader: GrowingAudioReader,
        duration_hint_ms: u64,
        start_position_ms: u64,
        generation: u64,
    ) -> AppResult<u64> {
        self.start_source(
            AudioSource::growing(reader, duration_hint_ms),
            start_position_ms,
            PlayTransition::Replace,
            generation,
            GROWING_PATH.into(),
        )
    }

    pub fn play_remote_at(
        &mut self,
        reader: RemoteAudioSource,
        duration_hint_ms: u64,
        start_position_ms: u64,
        generation: u64,
    ) -> AppResult<u64> {
        self.start_source(
            AudioSource::Remote(reader, duration_hint_ms),
            start_position_ms,
            PlayTransition::Replace,
            generation,
            "__remote__".into(),
        )
    }

    /// Audio visualization follows the currently committed playback clock.
    pub fn live_audio_clock(&self) -> Option<Arc<PlaybackClock>> {
        if self.is_playing
            && self.loaded_generation == Some(self.playback_generation.load(Ordering::Acquire))
        {
            self.clock.clone()
        } else {
            None
        }
    }

    pub fn position_ms(&self) -> u64 {
        let pos = self
            .clock
            .as_ref()
            .map(|clock| clock.position_ms())
            .unwrap_or(0);
        // duration 未知(=0)时不钳制：否则位置被永久钉在 1ms，进度条冻结、
        // near_end / begin_finished_query 永不满足导致曲目播完不推进队列（PB-04）
        if self.duration_ms > 0 {
            pos.min(self.duration_ms)
        } else {
            pos
        }
    }

    pub fn pause(&mut self) {
        // 淡入继续还没提交时 is_playing 仍为 false，但声音已经在放，同样要停
        let fading_in = self.fade_resume_transition == Some(self.transition_generation());
        if self.is_playing || fading_in || self.ended_transition().is_some() {
            self.transition_generation.fetch_add(1, Ordering::AcqRel);
            let _ = self.cmd_tx.send(AudioCmd::Pause);
            self.is_playing = false;
            if let Some(clock) = &self.clock {
                clock.live_audio.invalidate_current();
            }
        }
    }

    /// 输出设备被拔出后音频线程已经自行暂停，这里把引擎状态对齐成暂停
    ///
    /// 返回 true 表示刚因拔出而暂停，调用方应通知前端。期间换过歌或用户
    /// 操作过暂停/继续（代际变了）时信号作废，不覆盖用户之后的意图。
    pub fn take_output_removed_pause(&mut self) -> bool {
        let mut pending = self
            .output_removed
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(signal) = *pending else {
            return false;
        };
        let shared_generation = self.playback_generation.load(Ordering::Acquire);
        // 音频线程已开始新会话、complete_start 还没提交：信号属于当前请求，留到提交后再对齐
        if signal.playback_generation == shared_generation
            && self.loaded_generation != Some(signal.playback_generation)
        {
            return false;
        }
        // 淡入继续已在音频线程完成、finish_fade_resume 还没提交（引擎仍是暂停态）：留到提交后再对齐
        if !self.is_playing
            && self.fade_resume_transition == Some(signal.transition_generation)
            && self.transition_generation() == signal.transition_generation
        {
            return false;
        }
        *pending = None;
        drop(pending);
        // 新的播放请求已入队但尚未装载时，共享播放代际已经前进；旧会话迟到的信号
        // 若在此推进切换代际，会让那次请求在音频线程被当成过期而丢弃
        if !self.is_playing
            || self.loaded_generation != Some(signal.playback_generation)
            || shared_generation != signal.playback_generation
            || self.transition_generation() != signal.transition_generation
        {
            return false;
        }
        let paused_at = self.transition_generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.output_removed_transition = Some(paused_at);
        self.is_playing = false;
        true
    }

    /// 输出会话重建失败被丢弃、而引擎处于暂停时取出该次播放代际
    ///
    /// ticker 的卡死恢复只在播放中检查，暂停态下丢了会话没人发现；调用方据此通知前端
    /// 下次继续时重新装载，不自动开始播放。播放中交给卡死恢复，换过歌则丢弃
    pub fn take_lost_output_session(&mut self) -> Option<u64> {
        let mut lost = self
            .output_session_lost
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let generation = (*lost)?;
        if self.loaded_generation != Some(generation) {
            // 新会话已在音频线程开始、complete_start 还没提交：信号属于当前请求，留到提交后
            if self.playback_generation.load(Ordering::Acquire) != generation {
                *lost = None;
            }
            return None;
        }
        if self.is_playing {
            return None;
        }
        *lost = None;
        Some(generation)
    }

    /// 这次播放的会话已因设备打不开被丢弃。此时没有会话不等于播完
    pub fn lost_output_session(&self, generation: Option<u64>) -> bool {
        let lost = self
            .output_session_lost
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        lost.is_some() && *lost == generation
    }

    /// 前端收到拔出通知时确认：这次播放仍停在拔出造成的暂停上才需要同步暂停。
    /// 之后的继续（含淡入，淡入完成前 is_playing 仍为 false）、暂停、换歌都会推进代际，
    /// 只有 seek 会把记录带到新代际
    pub fn output_removed_pause_applies(&self, request_generation: u64) -> bool {
        self.loaded_generation == Some(request_generation)
            && !self.is_playing
            && self.output_removed_transition == Some(self.transition_generation())
    }

    /// seek 不改变暂停与否：推进代际时让拔出信号、拔出暂停记录和未提交的淡入淡出标记一起跟上，
    /// 否则会被误判为用户操作过而作废。持信号锁推进，音频线程写信号时在同一把锁里读代际，两者不会交错
    fn advance_transition_for_seek(&mut self) {
        let mut signal = self
            .output_removed
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let previous = self.transition_generation.fetch_add(1, Ordering::AcqRel);
        if let Some(pending) = signal
            .as_mut()
            .filter(|pending| pending.transition_generation == previous)
        {
            pending.transition_generation = previous + 1;
        }
        let carry = |marker: &mut Option<u64>| {
            if *marker == Some(previous) {
                *marker = Some(previous + 1);
            }
        };
        carry(&mut self.output_removed_transition);
        carry(&mut self.fade_resume_transition);
        carry(&mut self.fade_pause_transition);
    }

    pub fn resume(&mut self) {
        // 设备刚被拔出、状态还没对齐时 is_playing 仍为 true，先对齐，否则这次继续会被吞掉
        self.take_output_removed_pause();
        // 淡出暂停还没提交时 is_playing 仍为 true，这时继续要取消它
        let fading_out = self.fade_pause_transition == Some(self.transition_generation());
        if (!self.is_playing || fading_out) && self.current_path.is_some() {
            self.transition_generation.fetch_add(1, Ordering::AcqRel);
            if let Some(clock) = &self.clock {
                clock.live_audio.invalidate_current();
            }
            let _ = self.cmd_tx.send(AudioCmd::Resume);
            self.is_playing = true;
        }
    }

    pub fn stop(&mut self) {
        self.transition_generation.fetch_add(1, Ordering::AcqRel);
        let _ = self.cmd_tx.send(AudioCmd::Stop);
        self.clear_playback_state();
    }

    /// 新播放请求一开始就静音上一首（交叉淡化除外），不必等新音源解析、缓冲完
    pub fn silence_stale_sessions(&self, before_generation: u64) {
        let _ = self
            .cmd_tx
            .send(AudioCmd::SilenceStale { before_generation });
    }

    fn clear_playback_state(&mut self) {
        self.is_playing = false;
        self.current_path = None;
        self.current_cache_entry = None;
        self.duration_ms = 0;
        self.loaded_generation = None;
        self.ended_transition = None;
        self.clock = None;
        self.audio_info = None;
        SharedAudioLevel::reset(&self.shared_audio_level);
    }

    pub fn request_file_release(&mut self, path: String) -> AppResult<FileReleaseRequest> {
        self.ensure_alive();
        let (reply, receiver) = mpsc::channel();
        self.cmd_tx
            .send(AudioCmd::ReleaseFile { path, reply })
            .map_err(|error| AppError::Audio(error.to_string()))?;
        Ok(FileReleaseRequest { receiver })
    }

    pub fn complete_file_release(&mut self, released_generation: Option<u64>) -> bool {
        if released_generation.is_some() && self.loaded_generation == released_generation {
            self.clear_playback_state();
        }
        released_generation.is_some()
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        let _ = self.cmd_tx.send(AudioCmd::SetVolume(self.volume));
        self.effects.dsp.set_volume(self.volume);
    }

    pub fn request_output_device(
        &self,
        name: Option<String>,
    ) -> AppResult<OutputDeviceChangeRequest> {
        self.request_output_device_inner(name, None, false)
    }

    /// Rebuild the output stream even when the selected profile name is unchanged.
    /// Used after switching the sound server's default sink, where the ALSA profile
    /// (`default`) stays the same but the actual route moved.
    /// Rebuild even when the profile name matches, for a switched server default.
    pub fn request_output_device_force(
        &self,
        name: Option<String>,
        display_name: Option<String>,
    ) -> AppResult<OutputDeviceChangeRequest> {
        self.request_output_device_inner(name, display_name, true)
    }

    fn request_output_device_inner(
        &self,
        name: Option<String>,
        display_name: Option<String>,
        force: bool,
    ) -> AppResult<OutputDeviceChangeRequest> {
        let (reply, receiver) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cmd_tx
            .send(AudioCmd::SetOutputDevice {
                name,
                display_name,
                force,
                cancel: Arc::clone(&cancel),
                reply,
            })
            .map_err(|error| AppError::Audio(error.to_string()))?;
        Ok(OutputDeviceChangeRequest {
            receiver,
            cancel,
            completed: false,
        })
    }

    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed.clamp(0.1, 4.0);
        // 倍速在输出端实时生效，不需要重建会话
        let _ = self.cmd_tx.send(AudioCmd::SetSpeed(self.speed));
    }

    /// 卡拉 OK 的总控，整个进程只有一份
    pub fn karaoke(&self) -> Arc<neri_neural::karaoke::Karaoke> {
        Arc::clone(&self.effects.karaoke)
    }

    pub fn set_pitch(&self, pitch: f32) {
        self.effects.update(|settings| {
            settings.pitch_centi = (pitch.clamp(0.25, 2.0) * 100.0).round() as i32;
        });
    }

    pub fn set_vinyl_effect(&self, enabled: bool) {
        self.effects
            .update(|settings| settings.vinyl_effect_enabled = enabled);
    }

    pub fn set_audio_effects(
        &self,
        settings: AudioEffectsSettings,
        output_device: &str,
    ) -> AudioEffectsSettings {
        self.effects.update(|legacy| legacy.eq_enabled = false);
        self.effects.dsp.set_settings(settings, output_device)
    }

    pub fn audio_effects_stats(&self) -> AudioEffectsStats {
        self.effects.dsp.stats()
    }

    // 音效参数直接写进原子量，正在播放的回调下一块（约 10 ms）就平滑切过去，
    // 不用停下会话重新解码
    pub fn set_loudness_gain(&self, millibels: i32) {
        self.effects
            .update(|settings| settings.loudness_gain_mb = millibels);
    }

    pub fn set_normalize_volume(&self, enabled: bool) {
        self.effects
            .update(|settings| settings.normalize_volume = enabled);
    }

    /// 声道平衡，-100（只剩左声道）～100（只剩右声道）
    pub fn set_balance(&self, balance_centi: i32) {
        self.effects
            .update(|settings| settings.balance_centi = balance_centi);
    }

    pub fn set_equalizer(&self, enabled: bool, bands: &[i32]) {
        self.effects.update(|settings| {
            settings.eq_enabled = enabled;
            for (level, value) in settings.eq_band_levels_mb.iter_mut().zip(bands) {
                *level = *value;
            }
        });
    }

    pub fn reset_effects(&self) {
        self.effects
            .update(|settings| *settings = settings.reset_panel());
        self.effects.dsp.reset_preserving_user_presets();
    }

    pub fn request_seek(
        &mut self,
        position_ms: u64,
        request_generation: u64,
    ) -> AppResult<SeekRequest> {
        self.ensure_alive();
        self.ensure_request_current(request_generation)?;
        if self.loaded_generation != Some(request_generation) {
            return Err(AppError::Audio(PLAYBACK_SUPERSEDED.into()));
        }
        let seeking_after_end = self.ended_transition().is_some();
        let position_ms = clamp_position(position_ms, self.duration_ms);
        self.advance_transition_for_seek();
        if let Some(clock) = &self.clock {
            clock.live_audio.invalidate_current();
        }
        // 推进代际会打断正在进行的淡出，但暂停仍要生效：先暂停，seek 重建时会沿用暂停态
        if self.fade_pause_transition == Some(self.transition_generation()) {
            let _ = self.cmd_tx.send(AudioCmd::Pause);
        }
        let seek_generation = self.seek_generation.fetch_add(1, Ordering::AcqRel) + 1;
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(AudioCmd::Seek {
                position_ms,
                playback_generation: request_generation,
                seek_generation,
                issued_ns: metrics::monotonic_ns(),
                reply: reply_tx,
            })
            .map_err(|_| AppError::Audio("Audio thread disconnected".into()))?;
        // 自然结束只更新引擎状态，未暂停音频会话，seek 后输出会继续
        if seeking_after_end {
            self.is_playing = true;
        }
        Ok(SeekRequest {
            reply_rx,
            token: GenerationToken {
                generation: Arc::clone(&self.seek_generation),
                expected: seek_generation,
            },
        })
    }

    pub fn loaded_generation(&self) -> Option<u64> {
        self.loaded_generation
    }

    pub fn is_finished(&self) -> bool {
        if !self.is_playing {
            return false;
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(AudioCmd::QueryEmpty { reply: reply_tx })
            .is_err()
        {
            return true;
        }
        reply_rx
            .recv_timeout(Duration::from_millis(100))
            .unwrap_or(false)
    }

    /// 结束查询的非阻塞变体：发送 QueryEmpty 后立即返回接收端，供 ticker
    /// 在释放 `player` 锁之后再等待结果（避免持锁做 100ms 阻塞 recv）。
    ///
    /// - 返回 `None`：当前明确未结束（未在播放），无需等待；
    /// - 返回 `Some(rx)`：调用方应在锁外 `recv_timeout` 等待，超时按未结束处理。
    ///   音频线程已断开时接收端会立刻给出 `true`，与 `is_finished` 语义一致。
    pub fn begin_finished_query(&self) -> Option<mpsc::Receiver<bool>> {
        // 不按位置判断：解码结束且缓冲放完才算结束，不足半秒的音频也要能播完
        if !self.is_playing {
            return None;
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        if self
            .cmd_tx
            .send(AudioCmd::QueryEmpty { reply: reply_tx })
            .is_err()
        {
            // 音频线程断开视为已结束：预填充一个结果通道保持返回类型统一
            let (tx, rx) = mpsc::channel();
            let _ = tx.send(true);
            return Some(rx);
        }
        Some(reply_rx)
    }

    pub fn transition_generation(&self) -> u64 {
        self.transition_generation.load(Ordering::Acquire)
    }

    pub fn ended_transition(&self) -> Option<u64> {
        self.ended_transition.filter(|&ended| {
            self.loaded_generation == Some(self.playback_generation.load(Ordering::Acquire))
                && ended == self.transition_generation()
        })
    }

    pub fn mark_ended(&mut self, transition: u64) {
        self.is_playing = false;
        self.ended_transition = Some(transition);
    }

    /// 两段式淡出暂停第一段：仅发送命令并返回结果接收端，不阻塞等待。
    /// 调用方应在释放 `player` 锁后用 [`receive_fade_result`] 等待完成
    pub fn request_pause_with_fade(
        &mut self,
        duration_ms: u32,
    ) -> AppResult<mpsc::Receiver<Result<(), String>>> {
        self.ensure_alive();
        let transition_generation = self.transition_generation.fetch_add(1, Ordering::AcqRel) + 1;
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(AudioCmd::FadeOutPause {
                duration_ms,
                transition_generation,
                reply: reply_tx,
            })
            .map_err(|_| AppError::Audio("Audio thread disconnected".into()))?;
        self.fade_pause_transition = Some(transition_generation);
        Ok(reply_rx)
    }

    /// 两段式淡入恢复第一段：仅发送命令并返回结果接收端，不阻塞等待
    pub fn request_resume_with_fade(
        &mut self,
        duration_ms: u32,
    ) -> AppResult<mpsc::Receiver<Result<(), String>>> {
        self.ensure_alive();
        let transition_generation = self.transition_generation.fetch_add(1, Ordering::AcqRel) + 1;
        let (reply_tx, reply_rx) = mpsc::channel();
        self.cmd_tx
            .send(AudioCmd::FadeInResume {
                duration_ms,
                transition_generation,
                reply: reply_tx,
            })
            .map_err(|_| AppError::Audio("Audio thread disconnected".into()))?;
        self.fade_resume_transition = Some(transition_generation);
        Ok(reply_rx)
    }

    /// 按淡出结果提交暂停（两段式第二段收尾，短锁内调用）
    pub fn finish_fade_pause(&mut self, result: AppResult<()>) -> AppResult<()> {
        let marker = self.fade_pause_transition.take();
        if self.fade_still_applies(marker, result)? {
            self.is_playing = false;
        }
        Ok(())
    }

    /// 按淡入结果提交继续（两段式第二段收尾，短锁内调用）
    pub fn finish_fade_resume(&mut self, result: AppResult<()>) -> AppResult<()> {
        let marker = self.fade_resume_transition.take();
        if self.fade_still_applies(marker, result)? {
            self.is_playing = true;
        }
        Ok(())
    }

    /// 淡化收尾时暂停或继续是否仍然有效
    ///
    /// 只有 seek 会带着标记前进，标记等于当前代际就说明之后没有过别的操作。seek 会打断淡化、
    /// 让它以“已被取代”收场，但不改变暂停与否，状态照样要提交
    fn fade_still_applies(&self, marker: Option<u64>, result: AppResult<()>) -> AppResult<bool> {
        let current = marker == Some(self.transition_generation());
        match result {
            Ok(()) => Ok(current),
            Err(AppError::Audio(reason))
                if current
                    && reason == PLAYBACK_SUPERSEDED
                    && self.loaded_generation
                        == Some(self.playback_generation.load(Ordering::Acquire)) =>
            {
                Ok(true)
            }
            Err(error) => Err(error),
        }
    }

    pub fn pause_with_fade(&mut self, duration_ms: u32) -> AppResult<()> {
        let reply_rx = self.request_pause_with_fade(duration_ms)?;
        self.finish_fade_pause(receive_fade_result(reply_rx, duration_ms))
    }

    pub fn resume_with_fade(&mut self, duration_ms: u32) -> AppResult<()> {
        let reply_rx = self.request_resume_with_fade(duration_ms)?;
        self.finish_fade_resume(receive_fade_result(reply_rx, duration_ms))
    }

    pub fn crossfade_bytes(
        &mut self,
        data: Vec<u8>,
        duration_hint_ms: u64,
        fade_out_ms: u32,
        fade_in_ms: u32,
        generation: u64,
    ) -> AppResult<u64> {
        self.start_source(
            AudioSource::Bytes(Arc::<[u8]>::from(data), duration_hint_ms),
            0,
            PlayTransition::Crossfade {
                fade_out_ms,
                fade_in_ms,
            },
            generation,
            "__bytes__".into(),
        )
    }

    pub fn crossfade_file(
        &mut self,
        path: &str,
        fade_out_ms: u32,
        fade_in_ms: u32,
        generation: u64,
    ) -> AppResult<u64> {
        self.crossfade_file_with_hint(path, 0, fade_out_ms, fade_in_ms, generation)
    }

    pub fn crossfade_file_with_hint(
        &mut self,
        path: &str,
        duration_hint_ms: u64,
        fade_out_ms: u32,
        fade_in_ms: u32,
        generation: u64,
    ) -> AppResult<u64> {
        self.start_source(
            AudioSource::File(path.into(), duration_hint_ms),
            0,
            PlayTransition::Crossfade {
                fade_out_ms,
                fade_in_ms,
            },
            generation,
            path.into(),
        )
    }

    pub fn crossfade_stream(
        &mut self,
        reader: GrowingAudioReader,
        duration_hint_ms: u64,
        fade_out_ms: u32,
        fade_in_ms: u32,
        generation: u64,
    ) -> AppResult<u64> {
        self.start_source(
            AudioSource::growing(reader, duration_hint_ms),
            0,
            PlayTransition::Crossfade {
                fade_out_ms,
                fade_in_ms,
            },
            generation,
            GROWING_PATH.into(),
        )
    }

    pub fn crossfade_remote(
        &mut self,
        reader: RemoteAudioSource,
        duration_hint_ms: u64,
        fade_out_ms: u32,
        fade_in_ms: u32,
        generation: u64,
    ) -> AppResult<u64> {
        self.start_source(
            AudioSource::Remote(reader, duration_hint_ms),
            0,
            PlayTransition::Crossfade {
                fade_out_ms,
                fade_in_ms,
            },
            generation,
            "__remote__".into(),
        )
    }

    // request_* 变体：只发命令不等待，供 cmd 层锁外等待
    pub fn request_play_file_at_with_hint(
        &mut self,
        path: &str,
        duration_hint_ms: u64,
        start_position_ms: u64,
        generation: u64,
    ) -> AppResult<PlayRequest> {
        self.request_start_source(
            AudioSource::File(path.into(), duration_hint_ms),
            start_position_ms,
            PlayTransition::Replace,
            generation,
            path.into(),
        )
    }

    pub fn request_play_file_with_hint(
        &mut self,
        path: &str,
        duration_hint_ms: u64,
        generation: u64,
    ) -> AppResult<PlayRequest> {
        self.request_play_file_at_with_hint(path, duration_hint_ms, 0, generation)
    }

    pub fn request_play_bytes_at(
        &mut self,
        data: Vec<u8>,
        duration_hint_ms: u64,
        start_position_ms: u64,
        generation: u64,
    ) -> AppResult<PlayRequest> {
        self.request_start_source(
            AudioSource::Bytes(Arc::<[u8]>::from(data), duration_hint_ms),
            start_position_ms,
            PlayTransition::Replace,
            generation,
            "__bytes__".into(),
        )
    }

    pub fn request_play_stream_at(
        &mut self,
        reader: GrowingAudioReader,
        duration_hint_ms: u64,
        start_position_ms: u64,
        generation: u64,
    ) -> AppResult<PlayRequest> {
        self.request_start_source(
            AudioSource::growing(reader, duration_hint_ms),
            start_position_ms,
            PlayTransition::Replace,
            generation,
            GROWING_PATH.into(),
        )
    }

    pub fn request_play_remote_at(
        &mut self,
        reader: RemoteAudioSource,
        duration_hint_ms: u64,
        start_position_ms: u64,
        generation: u64,
    ) -> AppResult<PlayRequest> {
        self.request_start_source(
            AudioSource::Remote(reader, duration_hint_ms),
            start_position_ms,
            PlayTransition::Replace,
            generation,
            "__remote__".into(),
        )
    }

    pub fn request_crossfade_file_with_hint(
        &mut self,
        path: &str,
        duration_hint_ms: u64,
        fade_out_ms: u32,
        fade_in_ms: u32,
        generation: u64,
    ) -> AppResult<PlayRequest> {
        self.request_start_source(
            AudioSource::File(path.into(), duration_hint_ms),
            0,
            PlayTransition::Crossfade {
                fade_out_ms,
                fade_in_ms,
            },
            generation,
            path.into(),
        )
    }

    pub fn request_crossfade_bytes(
        &mut self,
        data: Vec<u8>,
        duration_hint_ms: u64,
        fade_out_ms: u32,
        fade_in_ms: u32,
        generation: u64,
    ) -> AppResult<PlayRequest> {
        self.request_start_source(
            AudioSource::Bytes(Arc::<[u8]>::from(data), duration_hint_ms),
            0,
            PlayTransition::Crossfade {
                fade_out_ms,
                fade_in_ms,
            },
            generation,
            "__bytes__".into(),
        )
    }

    pub fn request_crossfade_stream(
        &mut self,
        reader: GrowingAudioReader,
        duration_hint_ms: u64,
        fade_out_ms: u32,
        fade_in_ms: u32,
        generation: u64,
    ) -> AppResult<PlayRequest> {
        self.request_start_source(
            AudioSource::growing(reader, duration_hint_ms),
            0,
            PlayTransition::Crossfade {
                fade_out_ms,
                fade_in_ms,
            },
            generation,
            GROWING_PATH.into(),
        )
    }

    pub fn request_crossfade_remote(
        &mut self,
        reader: RemoteAudioSource,
        duration_hint_ms: u64,
        fade_out_ms: u32,
        fade_in_ms: u32,
        generation: u64,
    ) -> AppResult<PlayRequest> {
        self.request_start_source(
            AudioSource::Remote(reader, duration_hint_ms),
            0,
            PlayTransition::Crossfade {
                fade_out_ms,
                fade_in_ms,
            },
            generation,
            "__remote__".into(),
        )
    }
}
