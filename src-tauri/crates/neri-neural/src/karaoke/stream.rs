//! 一个播放会话交给人声分离的声音，以及分离好的人声
//!
//! 解码线程经 [`VocalFeed`] 送声音，推理线程取窗口、写时间线，输出回调经 `VocalMixer` 混音。
//! `input` 这把锁只有解码的两个线程（提前解码、送进输出缓冲）与推理线程会碰，输出回调不碰。

use super::timeline::Timeline;
use super::Karaoke;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// 开着卡拉 OK 时提前解码到离播放位置这么远：要装得下一个完整窗口（最长 7.7 秒），
/// 窗口算完前手上还得有几秒现成的人声
pub(super) const LOOKAHEAD: Duration = Duration::from_secs(16);
/// 人声时间线的容量，比 [`LOOKAHEAD`] 多留一些余量
const TIMELINE: Duration = Duration::from_secs(20);
/// 起播前最多等这么久；还没有人声就先放原声，算好后再接上
const LONGEST_HOLD: Duration = Duration::from_millis(2_600);
/// 起播前要攒够的人声
const START_RESERVE: Duration = Duration::from_millis(500);

/// 输出采样率对应的模型采样率和整数倍数
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RateLayout {
    pub model_rate: u32,
    pub ratio: usize,
}

impl RateLayout {
    /// 模型只在 44.1 / 48 kHz 的频谱布局下成立，其他采样率按整数倍换算；换算不了的返回 None
    pub(super) fn of(rate: u32) -> Option<Self> {
        let (model_rate, ratio) = match rate {
            44_100 | 48_000 => (rate, 1),
            88_200 | 96_000 => (rate / 2, 2),
            176_400 | 192_000 => (rate / 4, 4),
            _ => return None,
        };
        Some(Self { model_rate, ratio })
    }
}

/// 解码好、还可能用得到的声音；帧号从会话开头算起
struct Input {
    samples: VecDeque<f32>,
    start: u64,
    /// 下一个要交给输出缓冲的帧
    queued: u64,
    ended: bool,
}

pub struct VocalStream {
    rate: u32,
    channels: usize,
    layout: Option<RateLayout>,
    /// 单声道的歌：输出的每个声道都是同一份声音
    mono_source: bool,
    input: Mutex<Input>,
    pub(super) timeline: Timeline,
    /// 输出回调已经取走的帧数
    played: AtomicU64,
    /// 每次重新开始送声音就加一；0 表示还没送过
    epoch: AtomicU32,
    engaged: AtomicBool,
    /// 推理线程在等输入到达的帧号
    needed: AtomicU64,
    /// 人声一直算到了歌曲结尾
    complete: AtomicBool,
    /// 最迟这时候起播，不管有没有人声
    start_by: OnceLock<Instant>,
}

impl VocalStream {
    /// 只建状态，不分配缓冲；`source_channels` 多于两个而输出也放得下时，人声不在前两个声道里，不处理
    pub(super) fn new(rate: u32, channels: usize, source_channels: usize) -> Self {
        let layout = RateLayout::of(rate).filter(|_| channels <= 2 || source_channels <= 2);
        Self {
            rate,
            channels: channels.max(1),
            layout,
            mono_source: source_channels == 1,
            input: Mutex::new(Input {
                samples: VecDeque::new(),
                start: 0,
                queued: 0,
                ended: false,
            }),
            timeline: Timeline::new(frames_in(TIMELINE, rate)),
            played: AtomicU64::new(0),
            epoch: AtomicU32::new(0),
            engaged: AtomicBool::new(false),
            needed: AtomicU64::new(u64::MAX),
            complete: AtomicBool::new(false),
            start_by: OnceLock::new(),
        }
    }

    /// 上一个会话还在出声时用：等人声不能等到它的声音放完，否则中间会断一下
    pub fn start_by(&self, deadline: Instant) {
        let _ = self.start_by.set(deadline);
    }

    pub(super) fn layout(&self) -> Option<RateLayout> {
        self.layout
    }

    pub(super) fn is_mono_source(&self) -> bool {
        self.mono_source
    }

    pub(super) fn rate(&self) -> u32 {
        self.rate
    }

    pub(super) fn epoch(&self) -> u32 {
        self.epoch.load(Ordering::Acquire)
    }

    pub(super) fn is_engaged(&self) -> bool {
        self.engaged.load(Ordering::Acquire)
    }

    pub(super) fn played(&self) -> u64 {
        self.played.load(Ordering::Acquire)
    }

    pub(super) fn set_played(&self, frame: u64) {
        self.played.store(frame, Ordering::Release);
    }

    pub(super) fn is_complete(&self) -> bool {
        self.complete.load(Ordering::Acquire)
    }

    pub(super) fn set_complete(&self, complete: bool) {
        self.complete.store(complete, Ordering::Release);
    }

    /// 离播放位置还有多少秒现成的人声
    pub(super) fn reserve_seconds(&self) -> f32 {
        self.timeline.reserve_from(self.played()) as f32 / self.rate.max(1) as f32
    }

    pub(super) fn expect_input(&self, end: u64) {
        self.needed.store(end, Ordering::SeqCst);
    }

    fn input(&self) -> MutexGuard<'_, Input> {
        self.input.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 手上的声音范围，以及后面还有没有
    pub(super) fn input_range(&self) -> (u64, u64, bool) {
        let input = self.input();
        let end = input.start + (input.samples.len() / self.channels) as u64;
        (input.start, end, input.ended)
    }

    /// 从 `from` 起取一个窗口的立体声填满 `out`，后面不够的部分是静音；返回有声音的帧数。
    /// 开头已经播过、丢掉了的返回 None
    pub(super) fn copy_window(&self, from: u64, out: &mut [f32]) -> Option<usize> {
        out.fill(0.0);
        let input = self.input();
        let available = input.samples.len() / self.channels;
        let skip = usize::try_from(from.checked_sub(input.start)?).ok()?;
        let frames = available.saturating_sub(skip).min(out.len() / 2);
        let from_sample = skip.min(available) * self.channels;
        let mut source = input
            .samples
            .range(from_sample..from_sample + frames * self.channels);
        for pair in out.chunks_exact_mut(2).take(frames) {
            let left = source.next().copied().unwrap_or(0.0);
            let right = if self.channels == 1 {
                left
            } else {
                source.next().copied().unwrap_or(0.0)
            };
            pair.copy_from_slice(&[left, right]);
            for _ in 2..self.channels {
                source.next();
            }
        }
        Some(frames)
    }
}

pub(super) fn frames_in(duration: Duration, rate: u32) -> usize {
    (duration.as_secs_f64() * f64::from(rate)) as usize
}

/// 解码线程这一端：需要人声时，解码出来的声音先排在这里，一份给推理线程，一份按顺序交给输出缓冲。
/// 同一个会话可以有两个：一个只管往里送，另一个只管接管、取出和放开
pub struct VocalFeed {
    karaoke: Arc<Karaoke>,
    stream: Arc<VocalStream>,
    held_since: Option<Instant>,
}

impl VocalFeed {
    pub(super) fn new(karaoke: Arc<Karaoke>, stream: Arc<VocalStream>) -> Self {
        Self {
            karaoke,
            stream,
            held_since: None,
        }
    }

    /// 正在经由这里转交声音
    pub fn engaged(&self) -> bool {
        self.stream.is_engaged()
    }

    /// 该开始了：已经打开，模型可用，这个会话的格式也支持
    pub fn wanted(&self) -> bool {
        self.stream.layout.is_some() && self.karaoke.is_running()
    }

    /// 从 `next_frame`（下一个要交给输出缓冲的帧）开始接管；`unplayed` 是输出缓冲里还没播的声音，
    /// 有了它，歌曲放到一半才打开时也能从当前位置开始算
    pub fn engage(&mut self, next_frame: u64, unplayed: &[f32]) {
        let stream = &self.stream;
        {
            let mut input = stream.input();
            input.samples.clear();
            input.samples.reserve(self.lookahead() * stream.channels);
            input.samples.extend(unplayed);
            input.start = next_frame - (unplayed.len() / stream.channels) as u64;
            input.queued = next_frame;
            input.ended = false;
        }
        stream.set_complete(false);
        stream.epoch.fetch_add(1, Ordering::AcqRel);
        stream.engaged.store(true, Ordering::Release);
        self.held_since.get_or_insert_with(Instant::now);
        self.karaoke.wake_engine();
    }

    /// 排着的声音都交出去以后，回到直接写输出缓冲
    pub fn release(&mut self) {
        self.stream.engaged.store(false, Ordering::Release);
        let mut input = self.stream.input();
        input.samples = VecDeque::new();
        input.start = input.queued;
    }

    fn lookahead(&self) -> usize {
        frames_in(LOOKAHEAD, self.stream.rate)
    }

    /// 还应该往前解码多少帧
    pub fn room(&self) -> usize {
        let (_, end, ended) = self.stream.input_range();
        if ended {
            return 0;
        }
        let ahead = usize::try_from(end.saturating_sub(self.stream.played())).unwrap_or(usize::MAX);
        self.lookahead().saturating_sub(ahead)
    }

    /// 送入解码好的交错样本，按整帧
    pub fn push(&self, samples: &[f32]) {
        let end = {
            let mut input = self.stream.input();
            input.samples.extend(samples);
            input.start + (input.samples.len() / self.stream.channels) as u64
        };
        if end >= self.stream.needed.load(Ordering::SeqCst) {
            self.karaoke.wake_engine();
        }
    }

    /// 歌曲解码完了
    pub fn finish(&self) {
        self.stream.input().ended = true;
        self.karaoke.wake_engine();
    }

    /// 按顺序取出最多 `max_frames` 帧交给输出缓冲；返回取出的样本数
    pub fn take(&self, out: &mut Vec<f32>, max_frames: usize) -> usize {
        out.clear();
        let stream = &self.stream;
        let mut input = stream.input();
        let skip = usize::try_from(input.queued - input.start).unwrap_or(0) * stream.channels;
        let count = (input.samples.len() - skip).min(max_frames * stream.channels);
        out.extend(input.samples.range(skip..skip + count));
        input.queued += (count / stream.channels) as u64;
        // 已经播过的推理线程也用不到了；没播的留着，换模型时可以从播放位置重算
        let keep_from = stream.played().min(input.queued);
        let stale = usize::try_from(keep_from.saturating_sub(input.start)).unwrap_or(0);
        input.samples.drain(..stale * stream.channels);
        input.start += stale as u64;
        count
    }

    /// 提前解码不了，这次就不分离了
    pub fn give_up(&self) {
        self.karaoke.give_up();
    }

    /// 还没交给输出缓冲的帧数
    pub fn queued_frames(&self) -> usize {
        let input = self.stream.input();
        let end = input.start + (input.samples.len() / self.stream.channels) as u64;
        usize::try_from(end - input.queued).unwrap_or(0)
    }

    /// 还没出声的会话先等第一段人声，免得开头放出原唱；等太久就先放原声
    pub fn holds_start(&self) -> bool {
        let stream = &self.stream;
        let Some(since) = self.held_since.filter(|_| stream.is_engaged()) else {
            return false;
        };
        stream.played() == 0
            && stream.start_by.get().is_none_or(|by| Instant::now() < *by)
            && !stream.is_complete()
            && self.wanted()
            && stream.reserve_seconds() < START_RESERVE.as_secs_f32()
            && since.elapsed() < self.longest_hold()
    }

    fn longest_hold(&self) -> Duration {
        self.karaoke
            .expected_compute()
            .map_or(LONGEST_HOLD, |compute| {
                (compute * 2 + Duration::from_millis(500)).min(LONGEST_HOLD)
            })
    }
}

impl Drop for VocalFeed {
    fn drop(&mut self) {
        self.karaoke.wake_engine();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(channels: usize) -> VocalFeed {
        let karaoke = Karaoke::new_shared();
        let stream = Arc::new(VocalStream::new(48_000, channels, 2));
        VocalFeed::new(karaoke, stream)
    }

    #[test]
    fn supported_rates_map_to_a_model_rate() {
        assert_eq!(RateLayout::of(44_100).unwrap().ratio, 1);
        let high = RateLayout::of(192_000).unwrap();
        assert_eq!((high.model_rate, high.ratio), (48_000, 4));
        assert!(RateLayout::of(32_000).is_none());
    }

    #[test]
    fn surround_that_reaches_a_surround_device_is_left_alone() {
        assert!(VocalStream::new(48_000, 6, 6).layout().is_none());
        assert!(VocalStream::new(48_000, 6, 2).layout().is_some());
        assert!(
            VocalStream::new(48_000, 2, 6).layout().is_some(),
            "已经下混"
        );
    }

    #[test]
    fn audio_passes_through_in_order_and_stays_until_played() {
        let mut feed = feed(2);
        feed.engage(10, &[1.0, -1.0, 2.0, -2.0]);
        feed.push(&[3.0, -3.0, 4.0, -4.0]);
        assert_eq!(feed.queued_frames(), 2);
        let mut out = Vec::new();
        assert_eq!(feed.take(&mut out, 1), 2);
        assert_eq!(out, [3.0, -3.0]);
        assert_eq!(feed.stream.input_range(), (8, 12, false));
        feed.stream.set_played(9);
        feed.take(&mut out, 8);
        assert_eq!(out, [4.0, -4.0]);
        assert_eq!(feed.stream.input_range(), (9, 12, false));
        let mut window = [0.5; 8];
        assert_eq!(feed.stream.copy_window(10, &mut window), Some(2));
        assert_eq!(window, [3.0, -3.0, 4.0, -4.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(
            feed.stream.copy_window(3, &mut window),
            None,
            "已经丢掉的取不到"
        );
    }

    #[test]
    fn mono_and_multichannel_frames_become_stereo() {
        let mut mono = feed(1);
        mono.engage(2, &[0.25, 0.5]);
        let mut window = [0.0; 4];
        assert_eq!(mono.stream.copy_window(0, &mut window), Some(2));
        assert_eq!(window, [0.25, 0.25, 0.5, 0.5]);
        let mut wide = feed(4);
        wide.engage(1, &[0.1, 0.2, 9.0, 9.0]);
        assert_eq!(wide.stream.copy_window(0, &mut window), Some(1));
        assert_eq!(window, [0.1, 0.2, 0.0, 0.0]);
    }

    #[test]
    fn decoding_stops_once_enough_is_ahead() {
        let mut feed = feed(2);
        feed.engage(0, &[]);
        let full = feed.room();
        assert_eq!(full, 48_000 * 16);
        feed.push(&vec![0.0; full * 2]);
        assert_eq!(feed.room(), 0);
        feed.stream.set_played(4_800);
        assert_eq!(feed.room(), 4_800);
        feed.finish();
        assert_eq!(feed.room(), 0);
    }

    #[test]
    fn releasing_frees_the_buffer() {
        let mut feed = feed(2);
        feed.engage(4, &[0.0; 8]);
        feed.release();
        assert!(!feed.engaged());
        assert_eq!(feed.stream.input_range(), (4, 4, false));
        assert_eq!(feed.stream.input().samples.capacity(), 0);
    }

    #[test]
    fn nothing_is_held_when_karaoke_is_off() {
        let mut feed = feed(2);
        feed.engage(0, &[]);
        assert!(!feed.holds_start());
    }

    #[test]
    fn the_vocals_are_not_waited_for_past_the_deadline() {
        let mut feed = feed(2);
        feed.karaoke.pretend_running();
        feed.engage(0, &[]);
        assert!(feed.holds_start());
        let deadline = Instant::now() + Duration::from_millis(300);
        feed.stream.start_by(deadline);
        assert!(feed.holds_start());
        std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        assert!(!feed.holds_start());
    }
}
