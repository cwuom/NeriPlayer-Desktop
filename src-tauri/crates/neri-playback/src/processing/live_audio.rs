//! Live visualization of rendered PCM, independent of the decode-ahead buffer.
//!
//! The output callback only copies samples into a fixed-size history, while FFT
//! and texture preparation run on the consumer thread. The history is opt-in:
//! polling renews a short lease; when polling stops, audio capture stops too.

use crate::metrics;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use symphonia::core::dsp::complex::Complex;
use symphonia::core::dsp::fft::Fft;

pub const SPECTRUM_BANDS: usize = 64;
pub const WAVEFORM_POINTS: usize = 128;
const MAX_WINDOW: usize = 32_768;
const LEASE_NS: u64 = 500_000_000;
const STALE_NS: u64 = 200_000_000;
const MIN_FREQUENCY: f32 = 40.0;
const MAX_FREQUENCY: f32 = 16_000.0;
const MIN_DB: f32 = -66.0;
const MAX_DB: f32 = -6.0;
static NEXT_TAP_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug)]
pub struct LiveAudioFrame {
    /// Logarithmic frequency bands, low to high, normalized to 0..1.
    pub spectrum: [f32; SPECTRUM_BANDS],
    /// Signed, normalized PCM waveform points, chronological order.
    pub waveform: [f32; WAVEFORM_POINTS],
}

struct History {
    samples: Box<[f32]>,
    cursor: usize,
    count: usize,
    sample_rate: u32,
    session: u64,
    revision: u64,
    updated_ns: u64,
}

impl History {
    fn reset(&mut self, sample_rate: u32, session: u64, revision: u64) {
        self.cursor = 0;
        self.count = 0;
        self.sample_rate = sample_rate;
        self.session = session;
        self.revision = revision;
    }

    fn push(&mut self, value: f32) {
        self.samples[self.cursor] = value;
        self.cursor = (self.cursor + 1) % MAX_WINDOW;
        self.count = (self.count + 1).min(MAX_WINDOW);
    }

    fn copy_window(&self, target: &mut [f32]) {
        let start = (self.cursor + MAX_WINDOW - target.len()) % MAX_WINDOW;
        let first = target.len().min(MAX_WINDOW - start);
        target[..first].copy_from_slice(&self.samples[start..start + first]);
        let remaining = target.len() - first;
        target[first..].copy_from_slice(&self.samples[..remaining]);
    }
}

pub(crate) struct LiveAudioTap {
    id: u64,
    demand_until_ns: AtomicU64,
    session: AtomicU64,
    revision: AtomicU64,
    history: Mutex<History>,
}

impl LiveAudioTap {
    pub(crate) fn new() -> Self {
        Self {
            id: NEXT_TAP_ID.fetch_add(1, Ordering::Relaxed) + 1,
            demand_until_ns: AtomicU64::new(0),
            session: AtomicU64::new(0),
            revision: AtomicU64::new(0),
            history: Mutex::new(History {
                samples: vec![0.0; MAX_WINDOW].into_boxed_slice(),
                cursor: 0,
                count: 0,
                sample_rate: 0,
                session: 0,
                revision: 0,
                updated_ns: 0,
            }),
        }
    }

    /// Distinct output chains may briefly share a clock during a rebuild.
    /// Only the most recently created chain may publish to this history.
    pub(crate) fn new_session(&self) -> u64 {
        self.session.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub(crate) fn invalidate(&self, session: u64) {
        if self.session.load(Ordering::Acquire) == session {
            self.revision.fetch_add(1, Ordering::AcqRel);
        }
    }

    pub(crate) fn invalidate_current(&self) {
        self.revision.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn capture(
        &self,
        session: u64,
        interleaved: &[f32],
        channels: usize,
        sample_rate: u32,
    ) {
        if interleaved.is_empty()
            || channels == 0
            || sample_rate == 0
            || self.session.load(Ordering::Acquire) != session
        {
            return;
        }
        if self.demand_until_ns.load(Ordering::Relaxed) == 0 {
            return;
        }
        let now = metrics::monotonic_ns();
        if now > self.demand_until_ns.load(Ordering::Relaxed) {
            return;
        }
        let Ok(mut history) = self.history.try_lock() else {
            // Never wait on the visualization consumer in the render callback.
            // Treat a missed block as a discontinuity, not contiguous PCM.
            self.invalidate(session);
            return;
        };
        if self.session.load(Ordering::Acquire) != session {
            return;
        }
        let revision = self.revision.load(Ordering::Acquire);
        if history.session != session
            || history.revision != revision
            || history.sample_rate != sample_rate
            || now.saturating_sub(history.updated_ns) > STALE_NS
        {
            history.reset(sample_rate, session, revision);
        }
        // Match Android's mono tap. Use sanitized PCM (including volume/mixing).
        for frame in interleaved.chunks_exact(channels) {
            let sum = frame
                .iter()
                .map(|&sample| {
                    if sample.is_finite() {
                        sample.clamp(-1.0, 1.0)
                    } else {
                        0.0
                    }
                })
                .sum::<f32>();
            history.push(sum / channels as f32);
        }
        history.updated_ns = now;
    }

    pub(crate) fn snapshot(&self, analyzer: &mut LiveAudioAnalyzer) -> Option<LiveAudioFrame> {
        let now = metrics::monotonic_ns();
        self.demand_until_ns
            .store(now.saturating_add(LEASE_NS), Ordering::Relaxed);
        let session = self.session.load(Ordering::Acquire);
        let revision = self.revision.load(Ordering::Acquire);

        let (sample_rate, updated_ns) = {
            let history = self.history.try_lock().ok()?;
            if history.session != session
                || history.revision != revision
                || history.sample_rate == 0
                || now.saturating_sub(history.updated_ns) > STALE_NS
            {
                return None;
            }
            let size = window_size(history.sample_rate);
            if history.count < size {
                return None;
            }
            // Copy only: FFT setup/analysis happens after releasing the mutex.
            history.copy_window(&mut analyzer.samples[..size]);
            (history.sample_rate, history.updated_ns)
        };

        let frame = analyzer.analyze(sample_rate);
        if session != self.session.load(Ordering::Acquire)
            || revision != self.revision.load(Ordering::Acquire)
        {
            return None;
        }
        Some(analyzer.smooth(frame, (self.id, session, revision), updated_ns))
    }
}

/// Approx. 60–120ms of PCM; 4096 samples at 44.1/48kHz.
fn window_size(sample_rate: u32) -> usize {
    ((sample_rate as f64 * 0.060).ceil() as usize)
        .next_power_of_two()
        .clamp(256, MAX_WINDOW)
}

/// Consumer-owned reusable FFT workspace. No FFT or allocations in the output callback.
pub struct LiveAudioAnalyzer {
    fft: Option<Fft>,
    window: Vec<f32>,
    buffer: Vec<Complex>,
    samples: Box<[f32]>,
    last_frame: Option<LiveAudioFrame>,
    last_source: Option<(u64, u64, u64)>,
    last_ns: u64,
}

impl Default for LiveAudioAnalyzer {
    fn default() -> Self {
        Self {
            fft: None,
            window: Vec::new(),
            buffer: Vec::new(),
            samples: vec![0.0; MAX_WINDOW].into_boxed_slice(),
            last_frame: None,
            last_source: None,
            last_ns: 0,
        }
    }
}

impl LiveAudioAnalyzer {
    fn smooth(
        &mut self,
        mut frame: LiveAudioFrame,
        source: (u64, u64, u64),
        at_ns: u64,
    ) -> LiveAudioFrame {
        let dt = at_ns.saturating_sub(self.last_ns);
        if let (Some(previous), true) = (
            &self.last_frame,
            self.last_source == Some(source) && dt <= STALE_NS,
        ) {
            if dt == 0 {
                return previous.clone();
            }
            // Silence and source changes must not retain old peaks.
            if frame.spectrum.iter().any(|&value| value > 0.0) {
                let seconds = dt as f32 / 1e9;
                for (value, &last) in frame.spectrum.iter_mut().zip(previous.spectrum.iter()) {
                    let tau = if *value > last { 0.020 } else { 0.160 };
                    let alpha = 1.0 - (-seconds / tau).exp();
                    *value = last + (*value - last) * alpha;
                }
            }
        }
        self.last_source = Some(source);
        self.last_ns = at_ns;
        self.last_frame = Some(frame.clone());
        frame
    }

    fn configure(&mut self, size: usize) {
        if self.window.len() == size {
            return;
        }
        self.fft = Some(Fft::new(size));
        self.window = (0..size)
            .map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / size as f32).cos())
            .collect();
        self.buffer = vec![Complex::new(0.0, 0.0); size];
    }

    fn analyze(&mut self, sample_rate: u32) -> LiveAudioFrame {
        let size = window_size(sample_rate);
        self.configure(size);
        for (i, slot) in self.buffer.iter_mut().enumerate() {
            *slot = Complex::new(self.samples[i] * self.window[i], 0.0);
        }
        if let Some(fft) = &mut self.fft {
            fft.fft_inplace(&mut self.buffer);
        }

        // Single-sided mean square power, corrected for Hann window energy.
        // Integrate fractional FFT bins across the logarithmic band boundaries.
        let hz_per_bin = sample_rate as f32 / size as f32;
        let limit = MAX_FREQUENCY.min(sample_rate as f32 * 0.45);
        let scale = 2.0 / (0.375 * size as f32 * size as f32);
        let spectrum = std::array::from_fn(|band| {
            if limit <= MIN_FREQUENCY {
                return 0.0;
            }
            let edge = |i: usize| {
                MIN_FREQUENCY * (limit / MIN_FREQUENCY).powf(i as f32 / SPECTRUM_BANDS as f32)
                    / hz_per_bin
            };
            let low = edge(band);
            let high = edge(band + 1);
            let start = (low - 0.5).ceil().max(1.0) as usize;
            let end = ((high + 0.5).floor() as usize).min(size / 2 - 1);
            let mut power = 0.0;
            for (bin, value) in self.buffer.iter().enumerate().take(end + 1).skip(start) {
                let overlap = (high.min(bin as f32 + 0.5) - low.max(bin as f32 - 0.5)).max(0.0);
                power += (value.re * value.re + value.im * value.im) * overlap * scale;
            }
            let db = 10.0 * power.max(1e-12).log10();
            ((db - MIN_DB) / (MAX_DB - MIN_DB)).clamp(0.0, 1.0)
        });

        // Short chronological waveform (about 10ms). Sample evenly rather than
        // averaging an entire FFT window, which cancels most audible frequencies.
        // Start at a recent rising zero crossing when possible, for readability.
        let length = ((sample_rate as usize / 100).max(WAVEFORM_POINTS)).min(size / 2);
        let latest = size - length;
        let start = ((latest.saturating_sub(length))..latest)
            .rev()
            .find(|&i| self.samples[i] <= 0.0 && self.samples[i + 1] > 0.0)
            .unwrap_or(latest);
        let waveform = std::array::from_fn(|i| {
            let at = start + i * (length - 1) / (WAVEFORM_POINTS - 1);
            self.samples[at].clamp(-1.0, 1.0)
        });
        LiveAudioFrame { spectrum, waveform }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, amplitude: f32, rate: u32) -> LiveAudioFrame {
        let mut analyzer = LiveAudioAnalyzer::default();
        for (i, sample) in analyzer.samples[..window_size(rate)].iter_mut().enumerate() {
            *sample = amplitude * (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin();
        }
        analyzer.analyze(rate)
    }

    fn peak_band(frame: &LiveAudioFrame) -> usize {
        frame
            .spectrum
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .unwrap()
            .0
    }

    #[test]
    fn frequency_order_is_low_to_high_at_common_rates() {
        for rate in [44_100, 48_000, 96_000] {
            let bass = tone(100.0, 0.15, rate);
            let mid = tone(1_000.0, 0.15, rate);
            let treble = tone(8_000.0, 0.15, rate);
            assert!(peak_band(&bass) < 15);
            assert!((30..40).contains(&peak_band(&mid)));
            assert!(peak_band(&treble) > 50);
            for frame in [&bass, &mid, &treble] {
                assert!(frame.spectrum[peak_band(frame)] > 0.5);
                assert!(frame.waveform.iter().all(|x| x.abs() <= 0.15));
            }
        }
    }

    #[test]
    fn silence_has_no_artificial_spectrum_or_waveform() {
        let silent = tone(1000.0, 0.0, 48_000);
        assert_eq!(silent.spectrum, [0.0; SPECTRUM_BANDS]);
        assert_eq!(silent.waveform, [0.0; WAVEFORM_POINTS]);
        let quiet = tone(1_000.0, 0.01, 48_000);
        let loud = tone(1_000.0, 0.15, 48_000);
        assert!(loud.spectrum[peak_band(&loud)] > quiet.spectrum[peak_band(&quiet)]);
    }

    #[test]
    fn smoothing_is_time_based_and_resets_on_source_change() {
        let mut analyzer = LiveAudioAnalyzer::default();
        let frame = |height| LiveAudioFrame {
            spectrum: [height; SPECTRUM_BANDS],
            waveform: [0.0; WAVEFORM_POINTS],
        };
        let source = (1, 2, 3);
        analyzer.smooth(frame(0.1), source, 0);
        let rise = analyzer.smooth(frame(0.9), source, 20_000_000);
        assert!((rise.spectrum[0] - 0.606).abs() < 0.005);
        let fall = analyzer.smooth(frame(0.1), source, 40_000_000);
        assert!(fall.spectrum[0] > 0.5);
        let repeated = analyzer.smooth(frame(0.1), source, 40_000_000);
        assert_eq!(fall.spectrum, repeated.spectrum);
        let silence = analyzer.smooth(frame(0.0), source, 60_000_000);
        assert_eq!(silence.spectrum, [0.0; SPECTRUM_BANDS]);
        let reset = analyzer.smooth(frame(0.9), (2, 2, 3), 80_000_000);
        assert_eq!(reset.spectrum, [0.9; SPECTRUM_BANDS]);
    }

    #[test]
    fn demand_session_change_and_contention_discard_stale_samples() {
        let tap = LiveAudioTap::new();
        let mut analyzer = LiveAudioAnalyzer::default();
        let rate = 48_000;
        let block = vec![0.1; window_size(rate) * 2];
        let session = tap.new_session();
        tap.capture(session, &block, 2, rate);
        assert!(tap.snapshot(&mut analyzer).is_none()); // no capture before demand
        tap.capture(session, &block, 2, rate);
        assert!(tap.snapshot(&mut analyzer).is_some());
        let locked = tap.history.lock().unwrap();
        tap.capture(session, &block, 2, rate); // must not wait
        drop(locked);
        assert!(tap.snapshot(&mut analyzer).is_none());
        tap.capture(session, &block, 2, rate);
        assert!(tap.snapshot(&mut analyzer).is_some());
        let next = tap.new_session();
        tap.capture(session, &block, 2, rate);
        assert!(tap.snapshot(&mut analyzer).is_none());
        tap.capture(next, &block, 2, rate);
        assert!(tap.snapshot(&mut analyzer).is_some());
    }
}
