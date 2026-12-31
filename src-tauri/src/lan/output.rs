//! 本机输出按房间计划播放（对齐 Android LanPlaybackScheduler）：成员从主控下载音源，
//! 装载时闸门关闭、输出只写静音；房间确认全员就绪后在约定时刻放行，第一个样本按出声延迟对齐

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use neri_lanltw::model::{
    LanFileResource, LanMessage, LanSharedPresentation, LanStreamResource, LanTrack,
};
use neri_lanltw::net::clock::now_ms;
use neri_playback::growing::GrowingAudioBuffer;
use neri_playback::player::start_gate;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};
use tokio::task::JoinHandle;

use super::session::{Input, Session, COVERS_DIR};
use super::source::{self, MediaEndpoint};
use crate::state::AppState;

/// 迟到超过这个时长就不再跳着追，让房间重新准备
const MAX_LATE_COMMIT_MS: f64 = 2_000.0;
const PROGRESS_INTERVAL_MS: f64 = 250.0;
const MAX_RECOVERY_ATTEMPTS: u32 = 3;

pub(crate) enum After {
    Ready { load_generation: Option<i64> },
    Arm(Box<LanMessage>),
    Paused,
}

pub(crate) enum OutputEvent {
    Prepared {
        revision: i64,
        media_id: String,
        position: f64,
        after: After,
        result: Result<u64, String>,
    },
    Transfer {
        media_id: String,
        received: i64,
        total: i64,
    },
    DownloadFailed {
        media_id: String,
        code: &'static str,
    },
    /// 整份下载完成并通过摘要校验
    Downloaded {
        media_id: String,
    },
    PauseDue {
        revision: i64,
        position: f64,
    },
    Retry {
        revision: i64,
        intent: Option<&'static str>,
    },
    Presentation {
        resource: LanFileResource,
        track_key: String,
        value: Option<Box<(LanSharedPresentation, Option<PathBuf>)>>,
    },
}

struct Download {
    media_id: String,
    buffer: GrowingAudioBuffer,
    task: JoinHandle<()>,
    /// 带长度和摘要的整份文件：校验通过前不报告就绪（对齐 Android 先下完再起播）
    complete_file: bool,
    done: bool,
}

struct Prepared {
    media_id: String,
    generation: u64,
    /// 闸门关着时时钟停在装载位置；放行或暂停过后位置未知，下次按需重新装载
    position: Option<f64>,
    paused: bool,
}

pub(crate) struct Output {
    /// 断线、离房各算一纪；旧纪元的异步结果即使版本号碰巧相同也一律丢弃
    epoch: u64,
    pub(crate) revision: i64,
    reprepare_revision: i64,
    pub(crate) media_id: Option<String>,
    track_key: Option<String>,
    bound: Option<(LanTrack, LanStreamResource)>,
    download: Option<Download>,
    prepared: Option<Prepared>,
    preparing: Option<JoinHandle<()>>,
    armed: Option<(i64, String)>,
    pub(crate) committed: bool,
    pending_ready: Option<(Option<i64>, String)>,
    timer: Option<JoinHandle<()>>,
    retry: Option<JoinHandle<()>>,
    recovery_attempts: u32,
    requested_presentation: Option<LanFileResource>,
    applied_presentation: Option<LanFileResource>,
    presentation_task: Option<JoinHandle<()>>,
    transfer: Option<(Option<i64>, Option<String>)>,
    last_progress: (f64, i64),
}

impl Default for Output {
    fn default() -> Self {
        Self {
            epoch: 0,
            revision: -1,
            reprepare_revision: -1,
            media_id: None,
            track_key: None,
            bound: None,
            download: None,
            prepared: None,
            preparing: None,
            armed: None,
            committed: false,
            pending_ready: None,
            timer: None,
            retry: None,
            recovery_attempts: 0,
            requested_presentation: None,
            applied_presentation: None,
            presentation_task: None,
            transfer: None,
            last_progress: (f64::NEG_INFINITY, -1),
        }
    }
}

fn abort(task: &mut Option<JoinHandle<()>>) {
    if let Some(task) = task.take() {
        task.abort();
    }
}

/// 让已经派给音频线程的房间播放请求过期，迟到的起播不会在离房后出声
fn supersede_engine(app: &AppHandle) {
    let state = app.state::<AppState>();
    let next = state.playback_generation.fetch_add(1, Ordering::AcqRel) + 1;
    let mut player = state.player.lock();
    player.silence_stale_sessions(next);
    player.pause();
}

/// 房间时钟换算到本机单调时钟；起播闸门用纳秒
fn local_ns(local_ms: f64) -> u64 {
    let now_ns = neri_playback::metrics::monotonic_ns() as f64;
    (now_ns + (local_ms - now_ms()) * 1_000_000.0).max(1.0) as u64
}

impl Output {
    /// 整份文件还没下完或没校验时，边下边解码的预缓冲不算就绪：
    /// 慢速连接下提前起播会欠载，内容损坏也会先放出来
    fn awaiting_complete_file(&self) -> bool {
        let Some((_, media_id)) = self.pending_ready.as_ref() else {
            return false;
        };
        let download = self
            .download
            .as_ref()
            .filter(|download| download.media_id == *media_id);
        // 下载记录被移走（失败或换源）时以绑定的资源为准：整份文件必须有校验通过的记录
        let complete_file = download.map_or_else(
            || {
                self.bound.as_ref().is_some_and(|(_, resource)| {
                    resource.media_id == *media_id && resource.complete_file().is_some()
                })
            },
            |download| download.complete_file,
        );
        complete_file && !download.is_some_and(|download| download.done)
    }

    fn mark_downloaded(&mut self, media_id: &str) -> bool {
        let Some(download) = self
            .download
            .as_mut()
            .filter(|download| download.media_id == media_id)
        else {
            return false;
        };
        download.done = true;
        true
    }

    pub(crate) fn current_epoch(&self, epoch: u64) -> bool {
        self.epoch == epoch
    }

    pub(crate) fn engine_generation(&self) -> Option<u64> {
        self.prepared.as_ref().map(|prepared| prepared.generation)
    }

    pub(crate) fn play_scheduled(&self) -> bool {
        self.armed.is_some()
    }

    pub(crate) fn reset_recovery(&mut self) {
        self.recovery_attempts = 0;
    }

    pub(crate) fn begin_transfer(&mut self, generation: Option<i64>, media_id: Option<String>) {
        self.transfer = Some((generation, media_id));
        self.last_progress = (f64::NEG_INFINITY, -1);
    }

    pub(crate) fn clear_transfer(&mut self) {
        self.transfer = None;
        self.last_progress = (f64::NEG_INFINITY, -1);
    }

    /// 输出静音：闸门关上并暂停引擎。入房前的本机播放和房间保持都走这里
    pub(crate) fn silence_local(&mut self, app: &AppHandle) {
        start_gate::hold();
        app.state::<AppState>().player.lock().pause();
        if let Some(prepared) = self.prepared.as_mut() {
            prepared.paused = true;
            prepared.position = None;
        }
        self.committed = false;
    }

    fn cancel_actions(&mut self) {
        abort(&mut self.timer);
        abort(&mut self.retry);
    }

    pub(crate) fn close(&mut self, app: &AppHandle) {
        self.epoch += 1;
        abort(&mut self.preparing);
        // 旧连接的令牌会被撤销，重连后重新下载；已派出的起播请求作废
        if let Some(download) = self.download.take() {
            download.task.abort();
            download.buffer.abort();
        }
        supersede_engine(app);
        abort(&mut self.presentation_task);
        self.cancel_actions();
        self.requested_presentation = None;
        self.applied_presentation = None;
        self.pending_ready = None;
        self.armed = None;
        self.reprepare_revision = -1;
        self.recovery_attempts = 0;
        self.silence_local(app);
    }

    /// 离开房间：取消下载、打开闸门，本机播放器交还给前端
    pub(crate) fn end(&mut self, app: &AppHandle) {
        self.close(app);
        self.prepared = None;
        start_gate::open();
    }

    /// 本会话驱动的那一代自然播完
    pub(crate) fn finished(&mut self, generation: u64) -> bool {
        let Some(prepared) = self
            .prepared
            .as_mut()
            .filter(|prepared| prepared.generation == generation)
        else {
            return false;
        };
        if !self.committed {
            return false;
        }
        self.committed = false;
        prepared.position = None;
        true
    }
}

/// 中继在上游 30 秒没有数据时才断开，成员多留一些余量
const CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(45);
/// 与主控发布整份文件的上限一致
const MAX_MEDIA_BYTES: i64 = 1024 * 1024 * 1024;

/// 写进本机缓冲之前限制字节数：超出声明长度的不是这份文件，没有声明长度的也不能无限写盘
fn admit_chunk(received: i64, len: usize, declared: Option<i64>) -> Result<(), &'static str> {
    let next = received.saturating_add(i64::try_from(len).unwrap_or(i64::MAX));
    if declared.is_some_and(|length| next > length) {
        return Err("AUDIO_CONTENT");
    }
    if next > MAX_MEDIA_BYTES {
        return Err("MEMORY_LIMIT");
    }
    Ok(())
}

async fn download(
    client: reqwest::Client,
    endpoint: MediaEndpoint,
    resource: LanStreamResource,
    buffer: GrowingAudioBuffer,
    tx: tokio::sync::mpsc::UnboundedSender<Input>,
    epoch: u64,
) {
    let media_id = resource.media_id.clone();
    let report = |received: i64, total: i64| {
        let _ = tx.send(Input::Output(
            epoch,
            OutputEvent::Transfer {
                media_id: media_id.clone(),
                received,
                total,
            },
        ));
    };
    let fail = |code: &'static str| {
        buffer.fail(code.to_string());
        let _ = tx.send(Input::Output(
            epoch,
            OutputEvent::DownloadFailed {
                media_id: media_id.clone(),
                code,
            },
        ));
    };
    let response = match client
        .get(endpoint.url(&resource.media_id))
        .bearer_auth(&endpoint.token)
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => response,
        _ => return fail("SOURCE"),
    };
    let total = resource
        .byte_length
        .and_then(|len| u64::try_from(len).ok())
        .or(response.content_length());
    buffer.set_total_len(total);
    let total = total.map_or(0, |len| len as i64);
    let mut hasher = resource.sha256.as_ref().map(|_| Sha256::new());
    let mut received = 0i64;
    let mut reported_at = f64::NEG_INFINITY;
    let mut body = response.bytes_stream();
    loop {
        // 起播后准备期限不再生效：连接不再来数据时必须让缓冲失败，房间才能走装载失败的恢复
        let Ok(next) = tokio::time::timeout(CHUNK_IDLE_TIMEOUT, body.next()).await else {
            return fail("SOURCE");
        };
        let Some(chunk) = next else {
            break;
        };
        let Ok(chunk) = chunk else {
            return fail("SOURCE");
        };
        if let Err(code) = admit_chunk(received, chunk.len(), resource.byte_length) {
            return fail(code);
        }
        if let Some(hasher) = hasher.as_mut() {
            hasher.update(&chunk);
        }
        buffer.append(&chunk);
        received += chunk.len() as i64;
        let now = now_ms();
        if now - reported_at >= 100.0 {
            reported_at = now;
            report(received, total);
        }
    }
    if let (Some(hasher), Some(expected)) = (hasher, resource.sha256.as_ref()) {
        let digest: String = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if &digest != expected {
            return fail("AUDIO_CONTENT");
        }
    }
    if received == 0 {
        return fail("SOURCE");
    }
    // 摘要只说明收到的字节没被改过，短了的响应体同样不是完整文件
    if resource
        .byte_length
        .is_some_and(|length| length != received)
    {
        return fail("AUDIO_CONTENT");
    }
    buffer.finish();
    report(received, received.max(total));
    let _ = tx.send(Input::Output(
        epoch,
        OutputEvent::Downloaded {
            media_id: media_id.clone(),
        },
    ));
}

impl Session {
    fn accept(&mut self, message: &LanMessage) -> bool {
        let Some(incoming) = message.revision else {
            return false;
        };
        let output = &mut self.output;
        // 新准备到达前仍可能收到旧提交，不能让它把补偿请求变成装载失败
        if incoming < output.revision || incoming <= output.reprepare_revision {
            return false;
        }
        if incoming > output.revision {
            output.recovery_attempts = 0;
            output.reprepare_revision = -1;
        }
        output.revision = incoming;
        true
    }

    fn valid_resource(&mut self, message: &LanMessage) -> Option<LanStreamResource> {
        let resource = message
            .stream_resource
            .clone()
            .filter(LanStreamResource::valid);
        if resource.is_none() {
            self.report_error("SOURCE");
        }
        resource
    }

    fn bind_stream(&mut self, track: &LanTrack, resource: &LanStreamResource) {
        let output = &mut self.output;
        if output.media_id.as_deref() != Some(&resource.media_id)
            || output.track_key.as_deref() != Some(&track.stable_key)
        {
            abort(&mut output.presentation_task);
            output.requested_presentation = None;
            output.applied_presentation = None;
        }
        output.media_id = Some(resource.media_id.clone());
        output.track_key = Some(track.stable_key.clone());
        output.bound = Some((track.clone(), resource.clone()));
    }

    fn ensure_download(
        &mut self,
        endpoint: &MediaEndpoint,
        resource: &LanStreamResource,
    ) -> GrowingAudioBuffer {
        if let Some(download) = &self.output.download {
            if download.media_id == resource.media_id && !download.buffer.is_aborted() {
                return download.buffer.clone();
            }
        }
        if let Some(old) = self.output.download.take() {
            old.task.abort();
            old.buffer.abort();
        }
        let buffer = GrowingAudioBuffer::new();
        let task = tokio::spawn(download(
            self.lan_http.clone(),
            endpoint.clone(),
            resource.clone(),
            buffer.clone(),
            self.tx.clone(),
            self.output.epoch,
        ));
        self.output.download = Some(Download {
            media_id: resource.media_id.clone(),
            buffer: buffer.clone(),
            task,
            complete_file: resource.complete_file().is_some(),
            done: false,
        });
        buffer
    }

    fn prepare(
        &mut self,
        track: &LanTrack,
        resource: &LanStreamResource,
        position: f64,
        after: After,
    ) {
        let Some(endpoint) = self.media.clone() else {
            self.report_error("SOURCE");
            return;
        };
        let buffer = self.ensure_download(&endpoint, resource);
        abort(&mut self.output.preparing);
        start_gate::hold();
        if let Some(prepared) = self.output.prepared.as_mut() {
            prepared.position = None;
        }
        let revision = self.output.revision;
        let media_id = resource.media_id.clone();
        let duration_hint = u64::try_from(track.duration_ms).unwrap_or(0);
        let position = position.max(0.0);
        let app = self.app.clone();
        let tx = self.tx.clone();
        let epoch = self.output.epoch;
        self.output.preparing = Some(tokio::spawn(async move {
            let state = app.state::<AppState>();
            let generation = state.playback_generation.fetch_add(1, Ordering::AcqRel) + 1;
            let reader = buffer.reader().counted_from_recording_start();
            let start_ms = (position * 1_000.0).round() as u64;
            let result = crate::commands::player_cmd::run_player_play(
                Arc::clone(&state.player),
                move |player| {
                    player.request_play_stream_at(reader, duration_hint, start_ms, generation)
                },
            )
            .await
            .map(|_| generation)
            .map_err(|error| error.to_string());
            let _ = tx.send(Input::Output(
                epoch,
                OutputEvent::Prepared {
                    revision,
                    media_id,
                    position,
                    after,
                    result,
                },
            ));
        }));
    }

    pub(super) fn load(&mut self, message: LanMessage) {
        let Some(track) = message.track.clone() else {
            return;
        };
        let Some(resource) = self.valid_resource(&message) else {
            return;
        };
        if message.revision == Some(self.output.revision) && self.output.preparing.is_some() {
            return;
        }
        if !self.accept(&message) {
            return;
        }
        self.output.armed = None;
        self.output.cancel_actions();
        self.output.silence_local(&self.app);
        self.bind_stream(&track, &resource);
        self.refresh_presentation(
            &track,
            message
                .presentation_resource
                .clone()
                .or(resource.presentation.clone()),
        );
        let position = message.track_time_seconds.unwrap_or(0.0);
        self.prepare(
            &track,
            &resource,
            position,
            After::Ready {
                load_generation: message.load_generation,
            },
        );
    }

    pub(super) fn arm(&mut self, message: LanMessage) {
        let Some(action) = message.scheduled_action.clone() else {
            return;
        };
        let Some(track) = action.track.clone() else {
            return;
        };
        let Some(resource) = self.valid_resource(&message) else {
            return;
        };
        if action.r#type != "PLAY"
            || message.load_generation != message.revision
            || !self.accept(&message)
        {
            return;
        }
        self.output.cancel_actions();
        self.output.armed = None;
        self.bind_stream(&track, &resource);
        self.refresh_presentation(
            &track,
            message
                .presentation_resource
                .clone()
                .or(resource.presentation.clone()),
        );
        let in_place = self.output.preparing.is_none()
            && self.output.prepared.as_ref().is_some_and(|prepared| {
                prepared.media_id == resource.media_id
                    && prepared
                        .position
                        .is_some_and(|position| (position - action.track_time_seconds).abs() < 0.05)
            });
        if in_place {
            self.finish_arm(message);
        } else {
            self.prepare(
                &track,
                &resource,
                action.track_time_seconds,
                After::Arm(Box::new(message)),
            );
        }
    }

    fn finish_arm(&mut self, message: LanMessage) {
        let media_id = message
            .stream_resource
            .as_ref()
            .map(|resource| resource.media_id.clone())
            .unwrap_or_default();
        if !self.ui.synced || self.output.media_id.as_deref() != Some(media_id.as_str()) {
            self.reject_barrier(&message, &media_id);
            return;
        }
        start_gate::hold();
        if let Some(prepared) = self
            .output
            .prepared
            .as_mut()
            .filter(|prepared| prepared.paused)
        {
            prepared.paused = false;
            self.app.state::<AppState>().player.lock().resume();
        }
        let Some(revision) = message.revision else {
            return;
        };
        self.output.armed = Some((revision, media_id.clone()));
        let nudge = f64::from(self.ui.nudge_ms);
        self.send(LanMessage {
            revision: Some(revision),
            load_generation: message.load_generation,
            media_id: Some(media_id),
            client_nudge_ms: Some(nudge),
            client_compensation_ms: Some((start_gate::output_latency_ms() + nudge).max(0.0)),
            ..LanMessage::new("LAN_OUTPUT_READY")
        });
    }

    pub(super) fn schedule(&mut self, message: LanMessage) {
        let Some(action) = message.scheduled_action.clone() else {
            return;
        };
        let Some(track) = action.track.clone() else {
            return;
        };
        let Some(at) = message.server_time_to_execute else {
            return;
        };
        let Some(resource) = self.valid_resource(&message) else {
            return;
        };
        if !self.accept(&message) {
            return;
        }
        self.output.cancel_actions();
        self.bind_stream(&track, &resource);
        self.refresh_presentation(
            &track,
            message
                .presentation_resource
                .clone()
                .or(resource.presentation.clone()),
        );
        let barrier = action.r#type == "PLAY" && message.load_generation.is_some();
        if !self.ui.synced {
            if barrier {
                self.reject_barrier(&message, &resource.media_id);
            } else {
                self.recover();
            }
            return;
        }
        if barrier {
            self.commit(&message, at, &resource.media_id);
        } else if action.r#type == "PAUSE" {
            let delay = (at - self.offset - f64::from(self.ui.nudge_ms) - now_ms()).max(0.0);
            let revision = self.output.revision;
            let position = action.track_time_seconds;
            let tx = self.tx.clone();
            let epoch = self.output.epoch;
            self.output.timer = Some(tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(delay as u64)).await;
                let _ = tx.send(Input::Output(
                    epoch,
                    OutputEvent::PauseDue { revision, position },
                ));
            }));
        } else {
            // 未经全员屏障的播放计划只出现在旧版本主控，交给房间重新准备
            self.recover();
        }
    }

    fn commit(&mut self, message: &LanMessage, at: f64, media_id: &str) {
        let armed = self
            .output
            .armed
            .as_ref()
            .is_some_and(|(revision, armed_media)| {
                Some(*revision) == message.revision
                    && armed_media == media_id
                    && message.load_generation == message.revision
            });
        if !armed {
            self.reject_barrier(message, media_id);
            return;
        }
        if self.ui.audio_suspended {
            // 本机挂起期间照常参与房间的准备与屏障，只是不出声
            self.output.armed = None;
            return;
        }
        let target = at - self.offset - f64::from(self.ui.nudge_ms);
        let late = now_ms() - target;
        if late > MAX_LATE_COMMIT_MS {
            self.reject_barrier(message, media_id);
            return;
        }
        if late > 0.0 {
            // 计划时刻已过：立即放行并跳过迟到的部分，仍与其他人对齐
            start_gate::release_at(local_ns(now_ms()));
            start_gate::shift_ms(late.round() as i64);
        } else {
            start_gate::release_at(local_ns(target));
        }
        self.output.armed = None;
        self.output.committed = true;
        if let Some(prepared) = self.output.prepared.as_mut() {
            prepared.position = None;
        }
        self.playback_ready();
    }

    pub(super) fn hold(&mut self, message: LanMessage) {
        let Some(revision) = message.revision else {
            return;
        };
        if revision < self.output.revision || !self.accept(&message) {
            return;
        }
        if self.ui.hosting {
            // 主控随后会为新计划重新请求音源，正在解析的旧请求作废
            self.cancel_source();
        }
        abort(&mut self.output.preparing);
        self.output.cancel_actions();
        self.output.armed = None;
        self.output.pending_ready = None;
        self.output.silence_local(&self.app);
    }

    pub(super) fn paused(&mut self, message: LanMessage) {
        let Some(track) = message.track.clone() else {
            return;
        };
        let Some(resource) = self.valid_resource(&message) else {
            return;
        };
        if !self.accept(&message) {
            return;
        }
        self.output.cancel_actions();
        self.output.armed = None;
        abort(&mut self.output.preparing);
        self.output.silence_local(&self.app);
        self.bind_stream(&track, &resource);
        self.refresh_presentation(
            &track,
            message
                .presentation_resource
                .clone()
                .or(resource.presentation.clone()),
        );
        self.prepare(
            &track,
            &resource,
            message.track_time_seconds.unwrap_or(0.0),
            After::Paused,
        );
    }

    fn reject_barrier(&mut self, message: &LanMessage, media_id: &str) {
        self.output.armed = None;
        self.output.silence_local(&self.app);
        self.report_error("LOAD_TIMEOUT");
        self.send(LanMessage {
            revision: message.revision,
            load_generation: message.load_generation,
            media_id: Some(media_id.to_string()),
            code: Some("LOAD_TIMEOUT".into()),
            ..LanMessage::new("LAN_LOAD_FAILED")
        });
    }

    /// 起播后本机欠载会一直落后于房间：重新进入房间的准备与屏障
    pub(super) fn check_underrun(&mut self) {
        let underruns = start_gate::take_underruns();
        if underruns > 0 && self.output.committed && self.connected && !self.ui.audio_suspended {
            self.recover();
        }
    }

    fn recover(&mut self) {
        if self
            .output
            .retry
            .as_ref()
            .is_some_and(|task| !task.is_finished())
        {
            return;
        }
        self.output.silence_local(&self.app);
        self.output.recovery_attempts += 1;
        if self.output.recovery_attempts > MAX_RECOVERY_ATTEMPTS {
            self.report_error("LOAD_TIMEOUT");
            return;
        }
        self.report_error("LOADING");
        self.schedule_retry(Duration::from_secs(1), None);
    }

    fn schedule_retry(&mut self, delay: Duration, intent: Option<&'static str>) {
        abort(&mut self.output.retry);
        let revision = self.output.revision;
        let tx = self.tx.clone();
        let epoch = self.output.epoch;
        self.output.retry = Some(tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let _ = tx.send(Input::Output(
                epoch,
                OutputEvent::Retry { revision, intent },
            ));
        }));
    }

    fn playback_ready(&mut self) {
        self.output.recovery_attempts = 0;
        self.clear_error();
    }

    /// 校时完成前不报告就绪，否则房间会按错误的时钟安排起播
    pub(super) fn flush_ready(&mut self) {
        if !self.ui.synced || !self.connected || self.output.awaiting_complete_file() {
            return;
        }
        if let Some((load_generation, media_id)) = self.output.pending_ready.take() {
            self.send(LanMessage {
                load_generation,
                media_id: Some(media_id),
                ..LanMessage::new("AUDIO_SOURCE_READY")
            });
        }
    }

    pub(super) fn nudge_changed(&mut self, delta: i32) {
        if delta == 0 {
            return;
        }
        let output = &self.output;
        if output.committed && output.armed.is_none() && output.preparing.is_none() {
            // 稳定播放中直接在输出端插入静音或跳过样本，不打断播放
            start_gate::shift_ms(i64::from(delta));
            return;
        }
        if output.reprepare_revision >= 0
            || output.armed.is_some()
            || output.pending_ready.is_some()
        {
            self.output.reprepare_revision = self.output.revision;
            self.output.cancel_actions();
            self.output.armed = None;
            self.output.silence_local(&self.app);
            self.report_error("LOADING");
            self.schedule_retry(Duration::from_millis(150), Some("REPREPARE"));
        }
    }

    pub(super) fn presentation(&mut self, message: &LanMessage) {
        if message.media_id.is_none() || message.media_id != self.output.media_id {
            return;
        }
        let Some(track) = message.track.as_ref() else {
            return;
        };
        if Some(&track.stable_key) != self.output.track_key.as_ref() {
            return;
        }
        let track = track.clone();
        self.refresh_presentation(&track, message.presentation_resource.clone());
    }

    fn refresh_presentation(&mut self, track: &LanTrack, resource: Option<LanFileResource>) {
        let Some(resource) = resource else { return };
        let output = &mut self.output;
        if output.applied_presentation.as_ref() == Some(&resource) {
            return;
        }
        if output.requested_presentation.as_ref() == Some(&resource)
            && output
                .presentation_task
                .as_ref()
                .is_some_and(|task| !task.is_finished())
        {
            return;
        }
        let Some(endpoint) = self.media.clone() else {
            return;
        };
        output.requested_presentation = Some(resource.clone());
        abort(&mut output.presentation_task);
        let client = self.lan_http.clone();
        let cache = self.cache_dir.join(COVERS_DIR);
        let tx = self.tx.clone();
        let epoch = output.epoch;
        let track_key = track.stable_key.clone();
        output.presentation_task = Some(tokio::spawn(async move {
            // 主控刚发布时可能还在写封面，稍后重试一次
            let mut value = None;
            for attempt in 0..3 {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                value = source::resolve_presentation(
                    client.clone(),
                    endpoint.clone(),
                    resource.clone(),
                    cache.clone(),
                )
                .await;
                if value.is_some() {
                    break;
                }
            }
            let _ = tx.send(Input::Output(
                epoch,
                OutputEvent::Presentation {
                    resource,
                    track_key,
                    value: value.map(Box::new),
                },
            ));
        }));
    }

    pub(super) fn output_event(&mut self, event: OutputEvent) {
        match event {
            OutputEvent::Prepared {
                revision,
                media_id,
                position,
                after,
                result,
            } => {
                self.prepared(revision, media_id, position, after, result);
            }
            OutputEvent::Transfer {
                media_id,
                received,
                total,
            } => self.transfer_progress(&media_id, received, total),
            OutputEvent::DownloadFailed { media_id, code } => {
                if self.output.media_id.as_deref() != Some(media_id.as_str()) {
                    return;
                }
                self.output.download = None;
                // 校验失败的资源不能再按预缓冲报告就绪
                if self
                    .output
                    .pending_ready
                    .as_ref()
                    .is_some_and(|(_, pending)| *pending == media_id)
                {
                    self.output.pending_ready = None;
                }
                self.report_error(code);
                let revision = self.output.revision;
                self.send(LanMessage {
                    revision: Some(revision),
                    load_generation: Some(revision),
                    media_id: Some(media_id),
                    code: Some(code.into()),
                    ..LanMessage::new("LAN_LOAD_FAILED")
                });
            }
            OutputEvent::Downloaded { media_id } => {
                if self.output.mark_downloaded(&media_id) {
                    self.flush_ready();
                }
            }
            OutputEvent::PauseDue { revision, position } => {
                if revision != self.output.revision {
                    return;
                }
                self.output.silence_local(&self.app);
                if let Some((track, resource)) = self.output.bound.clone() {
                    self.prepare(&track, &resource, position, After::Paused);
                }
            }
            OutputEvent::Retry { revision, intent } => {
                if revision == self.output.revision && self.connected {
                    self.send(LanMessage {
                        intent: intent.map(str::to_string),
                        ..LanMessage::new("SYNC")
                    });
                }
            }
            OutputEvent::Presentation {
                resource,
                track_key,
                value,
            } => {
                if self.output.requested_presentation.as_ref() != Some(&resource)
                    || self.output.track_key.as_deref() != Some(track_key.as_str())
                {
                    return;
                }
                let Some(resolved) = value else {
                    return;
                };
                let (presentation, cover) = *resolved;
                self.output.applied_presentation = Some(resource);
                let _ = self.app.emit(
                    super::EVENT_PRESENTATION,
                    serde_json::json!({
                        "trackKey": track_key,
                        "name": presentation.name,
                        "artist": presentation.artist,
                        "album": presentation.album,
                        "lyricOffsetMs": presentation.lyric_offset_ms,
                        "lyrics": presentation.lyrics,
                        "translations": presentation.translations,
                        "romanized": presentation.romanized,
                        "coverPath": cover.map(|path| path.to_string_lossy().into_owned()),
                    }),
                );
            }
        }
    }

    fn prepared(
        &mut self,
        revision: i64,
        media_id: String,
        position: f64,
        after: After,
        result: Result<u64, String>,
    ) {
        if revision != self.output.revision
            || self.output.media_id.as_deref() != Some(media_id.as_str())
        {
            return;
        }
        self.output.preparing = None;
        let generation = match result {
            Ok(generation) => generation,
            Err(_) => {
                let code = "SOURCE";
                match after {
                    After::Arm(message) => self.reject_barrier(&message, &media_id),
                    After::Ready { load_generation } => {
                        self.report_error(code);
                        self.send(LanMessage {
                            load_generation,
                            media_id: Some(media_id),
                            code: Some(code.into()),
                            ..LanMessage::new("LAN_LOAD_FAILED")
                        });
                    }
                    After::Paused => self.report_error(code),
                }
                return;
            }
        };
        self.output.prepared = Some(Prepared {
            media_id: media_id.clone(),
            generation,
            position: Some(position),
            paused: false,
        });
        match after {
            After::Ready { load_generation } => {
                self.output.pending_ready = Some((load_generation, media_id));
                self.flush_ready();
            }
            After::Arm(message) => self.finish_arm(*message),
            After::Paused => {
                self.app.state::<AppState>().player.lock().pause();
                if let Some(prepared) = self.output.prepared.as_mut() {
                    prepared.paused = true;
                }
                self.playback_ready();
            }
        }
    }

    fn transfer_progress(&mut self, media_id: &str, received: i64, total: i64) {
        if self.output.media_id.as_deref() != Some(media_id) {
            return;
        }
        self.ui.received_bytes = received;
        self.ui.total_bytes = total;
        let Some((generation, transfer_media)) = self.output.transfer.clone() else {
            return;
        };
        if transfer_media.as_deref().is_some_and(|id| id != media_id) || !self.connected {
            return;
        }
        let now = now_ms();
        let (last_at, last_bytes) = self.output.last_progress;
        let complete = total > 0 && received == total;
        if received <= last_bytes || (!complete && now - last_at < PROGRESS_INTERVAL_MS) {
            return;
        }
        self.output.last_progress = (now, received);
        self.send(LanMessage {
            load_generation: generation,
            media_id: transfer_media,
            received_bytes: Some(received),
            total_bytes: Some(total),
            ..LanMessage::new("LAN_TRANSFER_PROGRESS")
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{local_ns, Download, Output};
    use neri_lanltw::net::clock::now_ms;
    use neri_playback::growing::GrowingAudioBuffer;

    fn downloading(complete_file: bool) -> Output {
        Output {
            download: Some(Download {
                media_id: "m".into(),
                buffer: GrowingAudioBuffer::new(),
                task: tokio::spawn(async {}),
                complete_file,
                done: false,
            }),
            pending_ready: Some((Some(3), "m".into())),
            ..Output::default()
        }
    }

    #[tokio::test]
    async fn complete_files_report_ready_only_after_verification() {
        let mut output = downloading(true);
        assert!(output.awaiting_complete_file());
        assert!(!output.mark_downloaded("other"));
        assert!(output.awaiting_complete_file());
        assert!(output.mark_downloaded("m"));
        assert!(!output.awaiting_complete_file());
    }

    #[tokio::test]
    async fn complete_files_without_a_verified_download_stay_pending() {
        let resource = neri_lanltw::model::LanStreamResource {
            media_id: "00000000-0000-4000-8000-000000000001".into(),
            mime_type: "audio/flac".into(),
            byte_length: Some(10),
            sha256: Some("a".repeat(64)),
            ..Default::default()
        };
        let output = Output {
            bound: Some((neri_lanltw::model::LanTrack::default(), resource.clone())),
            pending_ready: Some((Some(3), resource.media_id.clone())),
            ..Output::default()
        };
        assert!(output.awaiting_complete_file());
    }

    #[test]
    fn media_chunks_are_bounded_before_they_reach_the_spool() {
        use super::{admit_chunk, MAX_MEDIA_BYTES};
        assert_eq!(admit_chunk(90, 10, Some(100)), Ok(()));
        assert_eq!(admit_chunk(95, 10, Some(100)), Err("AUDIO_CONTENT"));
        assert_eq!(admit_chunk(MAX_MEDIA_BYTES - 10, 10, None), Ok(()));
        assert_eq!(
            admit_chunk(MAX_MEDIA_BYTES - 10, 11, None),
            Err("MEMORY_LIMIT")
        );
    }

    #[tokio::test]
    async fn streamed_sources_report_ready_after_prebuffer() {
        assert!(!downloading(false).awaiting_complete_file());
        let mut idle = downloading(true);
        idle.pending_ready = None;
        assert!(!idle.awaiting_complete_file());
    }

    #[test]
    fn room_deadlines_map_onto_monotonic_nanoseconds() {
        let now = neri_playback::metrics::monotonic_ns();
        let target = local_ns(now_ms() + 250.0);
        let ahead = target.saturating_sub(now);
        assert!(
            (240_000_000..=270_000_000).contains(&ahead),
            "ahead={ahead}"
        );
        assert_eq!(local_ns(-1.0e12), 1);
    }
}
