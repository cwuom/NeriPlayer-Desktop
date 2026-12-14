//! 声道下混与帧重采样

use super::*;

/// 采样率不同时用哪种插值
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ResampleQuality {
    /// 带限的 Kaiser 窗 sinc：播放用。线性插值没有抗混叠滤波，44.1↔48 kHz 时高频会折叠出
    /// 不和谐的杂音（-15 dB 左右），镲片、齿音听起来发毛（#111）
    BandLimited,
    /// 两点线性插值：只给响度扫描用，整首扫一遍要快（带限插值在 96 kHz 降到 48 kHz 时慢约 30 倍）。
    /// 降采样时先过 [`AntiAlias`] 低通，超出输出奈奎斯特频率的能量不会折叠进响度统计
    Linear,
}

pub(super) struct FrameResampler {
    source: Box<dyn PcmSource>,
    source_rate: u32,
    quality: ResampleQuality,
    current: Vec<f32>,
    next: Vec<f32>,
    phase: f64,
    initialized: bool,
    source_ended: bool,
    finished: bool,
    downmix: Option<Downmix>,
    /// 下混系数是按几路输出算的；0 表示还没算过
    downmix_output: usize,
    /// 带限插值的状态，按输出采样率与声道数建立；采样率相同时不用
    sinc: Option<SincState>,
    /// 读源帧用的缓冲，带限插值每次读一帧
    source_frame: Vec<f32>,
    /// 线性插值降采样时的抗混叠低通；按输出采样率建立，升采样或采样率相同时为 None
    antialias: Option<AntiAlias>,
    /// 抗混叠低通是按哪个输出采样率准备的；0 表示还没准备过
    antialias_output: u32,
}

/// 源声道多于输出时的下混系数（按 WAVE 标准声道顺序推断布局）
///
/// 旧做法只取前两个声道：5.1 的中置（对白）、环绕和低频全部丢失。
/// 这里按 ITU-R BS.775 取系数（低频不计入），再整体缩放到每路输出系数和不超过 1。
pub(super) struct Downmix {
    /// 按输出声道排列，每路一组源声道系数
    weights: Vec<f32>,
}

impl Downmix {
    pub(super) fn new(source_channels: usize, output_channels: usize) -> Option<Self> {
        if source_channels <= output_channels.max(2) || !(1..=2).contains(&output_channels) {
            return None;
        }
        const SIDE: f32 = std::f32::consts::FRAC_1_SQRT_2;
        // (左, 右) 系数；顺序与 WAVE/FLAC 的默认声道布局一致
        let roles: &[(f32, f32)] = match source_channels {
            3 => &[(1.0, 0.0), (0.0, 1.0), (SIDE, SIDE)],
            4 => &[(1.0, 0.0), (0.0, 1.0), (SIDE, 0.0), (0.0, SIDE)],
            5 => &[
                (1.0, 0.0),
                (0.0, 1.0),
                (SIDE, SIDE),
                (SIDE, 0.0),
                (0.0, SIDE),
            ],
            6 => &[
                (1.0, 0.0),
                (0.0, 1.0),
                (SIDE, SIDE),
                (0.0, 0.0),
                (SIDE, 0.0),
                (0.0, SIDE),
            ],
            7 => &[
                (1.0, 0.0),
                (0.0, 1.0),
                (SIDE, SIDE),
                (0.0, 0.0),
                (0.5, 0.5),
                (SIDE, 0.0),
                (0.0, SIDE),
            ],
            _ => &[
                (1.0, 0.0),
                (0.0, 1.0),
                (SIDE, SIDE),
                (0.0, 0.0),
                (SIDE, 0.0),
                (0.0, SIDE),
                (SIDE, 0.0),
                (0.0, SIDE),
            ],
        };
        let role = |channel: usize| roles.get(channel).copied().unwrap_or((0.5, 0.5));
        let mut weights = Vec::with_capacity(source_channels * output_channels);
        for output in 0..output_channels {
            for channel in 0..source_channels {
                let (left, right) = role(channel);
                // 单声道取立体声下混的平均，与立体声转单声道的处理一致
                weights.push(match (output_channels, output) {
                    (1, _) => (left + right) * 0.5,
                    (_, 0) => left,
                    _ => right,
                });
            }
        }
        let largest = weights
            .chunks(source_channels)
            .map(|row| row.iter().map(|weight| weight.abs()).sum::<f32>())
            .fold(0.0f32, f32::max);
        if largest > 1.0 {
            weights.iter_mut().for_each(|weight| *weight /= largest);
        }
        Some(Self { weights })
    }

    pub(super) fn sample(&self, frame: &[f32], output_channel: usize) -> f32 {
        let source_channels = frame.len();
        self.weights
            .chunks(source_channels)
            .nth(output_channel)
            .map_or(0.0, |row| {
                row.iter()
                    .zip(frame)
                    .map(|(weight, sample)| weight * sample)
                    .sum()
            })
    }
}

impl FrameResampler {
    /// 播放用：采样率不同时做带限插值，相同时逐位原样输出
    pub(super) fn new(source: Box<dyn PcmSource>) -> Self {
        Self::with_quality(source, ResampleQuality::BandLimited)
    }

    /// 响度扫描用：采样率不同时做线性插值
    pub(super) fn linear(source: Box<dyn PcmSource>) -> Self {
        Self::with_quality(source, ResampleQuality::Linear)
    }

    fn with_quality(source: Box<dyn PcmSource>, quality: ResampleQuality) -> Self {
        let source_channels = usize::from(source.channels().max(1));
        let source_rate = source.sample_rate().max(1);
        Self {
            source,
            source_rate,
            quality,
            current: vec![0.0; source_channels],
            next: vec![0.0; source_channels],
            phase: 0.0,
            initialized: false,
            source_ended: false,
            finished: false,
            downmix: None,
            downmix_output: 0,
            sinc: None,
            source_frame: vec![0.0; source_channels],
            antialias: None,
            antialias_output: 0,
        }
    }

    pub(super) fn source_channels(&self) -> usize {
        self.current.len()
    }

    pub(super) fn source_mut(&mut self) -> &mut dyn PcmSource {
        self.source.as_mut()
    }

    /// 源被 seek 之后丢掉插值状态，从新位置重新开始
    pub(super) fn restart(&mut self) {
        self.phase = 0.0;
        self.initialized = false;
        self.source_ended = false;
        self.finished = false;
        if let Some(sinc) = self.sinc.as_mut() {
            sinc.reset();
        }
        if let Some(filter) = self.antialias.as_mut() {
            filter.reset();
        }
    }

    fn mixed_sample(&self, frame: &[f32], channel: usize, output_channels: usize) -> f32 {
        match &self.downmix {
            Some(downmix) => downmix.sample(frame, channel),
            None => channel_sample(frame, channel, output_channels),
        }
    }

    fn read_source_frame(source: &mut dyn PcmSource, frame: &mut [f32]) -> bool {
        for sample in frame {
            let Some(value) = source.next() else {
                return false;
            };
            *sample = value;
        }
        true
    }

    /// 线性插值读源帧：降采样时先过抗混叠低通
    fn read_linear_frame(
        source: &mut dyn PcmSource,
        antialias: &mut Option<AntiAlias>,
        frame: &mut [f32],
    ) -> bool {
        if !Self::read_source_frame(source, frame) {
            return false;
        }
        if let Some(filter) = antialias {
            filter.process(frame);
        }
        true
    }

    fn prepare_antialias(&mut self, output_rate: u32) {
        if self.antialias_output != output_rate {
            self.antialias_output = output_rate;
            self.antialias = AntiAlias::new(self.source_rate, output_rate, self.current.len());
        }
    }

    fn initialize(&mut self) -> bool {
        if self.initialized {
            return !self.finished;
        }
        if !Self::read_linear_frame(self.source.as_mut(), &mut self.antialias, &mut self.current) {
            self.finished = true;
            return false;
        }
        if !Self::read_linear_frame(self.source.as_mut(), &mut self.antialias, &mut self.next) {
            self.next.copy_from_slice(&self.current);
            self.source_ended = true;
        }
        self.initialized = true;
        true
    }

    fn prepare_downmix(&mut self, output_channels: usize) {
        if self.downmix_output != output_channels {
            self.downmix_output = output_channels;
            self.downmix = Downmix::new(self.current.len(), output_channels);
        }
    }

    /// 只做采样率转换；倍速在输出端由变速器完成，这样 ring 里的内容与倍速无关
    pub(super) fn next_frame(&mut self, output_rate: u32, output: &mut [f32]) -> bool {
        let output_rate = output_rate.max(1);
        if self.quality == ResampleQuality::BandLimited && output_rate != self.source_rate {
            return self.next_band_limited_frame(output_rate, output);
        }
        if self.finished {
            return false;
        }
        self.prepare_antialias(output_rate);
        if !self.initialize() {
            return false;
        }

        let phase = self.phase as f32;
        let output_channels = output.len();
        self.prepare_downmix(output_channels);
        for (channel, sample) in output.iter_mut().enumerate() {
            let current = self.mixed_sample(&self.current, channel, output_channels);
            let next = self.mixed_sample(&self.next, channel, output_channels);
            *sample = current + (next - current) * phase;
        }

        self.phase += f64::from(self.source_rate) / f64::from(output_rate);
        while self.phase >= 1.0 {
            self.phase -= 1.0;
            if self.source_ended {
                self.finished = true;
                break;
            }
            self.current.copy_from_slice(&self.next);
            if !Self::read_linear_frame(self.source.as_mut(), &mut self.antialias, &mut self.next) {
                self.next.copy_from_slice(&self.current);
                self.source_ended = true;
            }
        }
        true
    }

    fn next_band_limited_frame(&mut self, output_rate: u32, output: &mut [f32]) -> bool {
        if self.finished {
            return false;
        }
        let output_channels = output.len();
        self.prepare_downmix(output_channels);
        let rebuild = self
            .sinc
            .as_ref()
            .is_none_or(|sinc| sinc.output_rate != output_rate || sinc.channels != output_channels);
        if rebuild {
            // 调用方对同一个转换器始终用同一个输出格式；万一变了就从当前读到的位置重新开始
            self.sinc = Some(SincState::new(
                self.source_rate,
                output_rate,
                output_channels,
            ));
        }
        let Some(mut sinc) = self.sinc.take() else {
            return false;
        };
        let produced = sinc.next_frame(output, |mixed| self.pull_mixed_frame(mixed));
        self.sinc = Some(sinc);
        if !produced {
            self.finished = true;
        }
        produced
    }

    /// 读一帧源数据并下混到输出声道；源读完返回 false
    fn pull_mixed_frame(&mut self, mixed: &mut [f32]) -> bool {
        let mut frame = std::mem::take(&mut self.source_frame);
        let read = Self::read_source_frame(self.source.as_mut(), &mut frame);
        if read {
            let output_channels = mixed.len();
            for (channel, sample) in mixed.iter_mut().enumerate() {
                *sample = self.mixed_sample(&frame, channel, output_channels);
            }
        }
        self.source_frame = frame;
        read
    }
}

/// 抗混叠低通的二阶节数：四节串联成 8 阶巴特沃斯
const ANTIALIAS_SECTIONS: usize = 4;
/// 抗混叠低通的截止频率占输出奈奎斯特频率的比例
const ANTIALIAS_CUTOFF: f64 = 0.9;

/// 线性插值降采样前的抗混叠低通（8 阶巴特沃斯）
///
/// 不滤的话，高采样率母带里超出输出奈奎斯特频率的能量（超声噪声、DSD 转来的噪声整形）
/// 会折叠进可听频段，扫描得到的响度高于播放时经带限插值的信号，目标增益就偏小。
/// 输出 48 kHz 时截止在 21.6 kHz：16 kHz 处 -0.04 dB，30 kHz 压低约 23 dB，40 kHz 约 43 dB；
/// 每个源样本只多十几次乘加，远比带限插值便宜
struct AntiAlias {
    sections: [AntiAliasSection; ANTIALIAS_SECTIONS],
    /// 每声道每节的延迟线 [s1, s2]（直接 II 型转置）
    state: Vec<[f64; 2]>,
}

/// 低通二阶节的系数，已按 a0 归一化；低通的 b2 与 b0 相等
#[derive(Clone, Copy)]
struct AntiAliasSection {
    b0: f64,
    b1: f64,
    a1: f64,
    a2: f64,
}

impl AntiAlias {
    fn new(source_rate: u32, output_rate: u32, channels: usize) -> Option<Self> {
        if output_rate >= source_rate {
            return None;
        }
        let cutoff = ANTIALIAS_CUTOFF * f64::from(output_rate) / 2.0;
        let (sin, cos) = (std::f64::consts::TAU * cutoff / f64::from(source_rate)).sin_cos();
        let sections = std::array::from_fn(|index| {
            // 巴特沃斯各节的 Q = 1 / (2 cos((2k + 1)π / 2n))，n 为总阶数
            let angle =
                (2 * index + 1) as f64 * std::f64::consts::PI / (4 * ANTIALIAS_SECTIONS) as f64;
            let alpha = sin * angle.cos();
            let a0 = 1.0 + alpha;
            let b1 = (1.0 - cos) / a0;
            AntiAliasSection {
                b0: b1 / 2.0,
                b1,
                a1: -2.0 * cos / a0,
                a2: (1.0 - alpha) / a0,
            }
        });
        Some(Self {
            sections,
            state: vec![[0.0; 2]; channels.max(1) * ANTIALIAS_SECTIONS],
        })
    }

    fn process(&mut self, frame: &mut [f32]) {
        for (sample, states) in frame
            .iter_mut()
            .zip(self.state.chunks_exact_mut(ANTIALIAS_SECTIONS))
        {
            let mut value = f64::from(*sample);
            for (section, state) in self.sections.iter().zip(states) {
                let output = section.b0 * value + state[0];
                state[0] = section.b1 * value - section.a1 * output + state[1];
                state[1] = section.b0 * value - section.a2 * output;
                value = output;
            }
            *sample = value as f32;
        }
    }

    fn reset(&mut self) {
        self.state.fill([0.0; 2]);
    }
}

/// 带限插值核每侧覆盖的源帧数（不降采样时）。过渡带约为奈奎斯特频率的 9%：
/// 44.1→48 kHz 时 20 kHz 以下平直，22.05 kHz 以上的镜像压到 -90 dB 左右
const SINC_HALF_TAPS: usize = 64;
/// 截止频率占输入、输出中较低那个奈奎斯特频率的比例
const SINC_CUTOFF: f64 = 0.953;
/// Kaiser 窗参数，对应约 90 dB 阻带衰减
const SINC_KAISER_BETA: f64 = 8.96;
/// 小数位置分成这么多相位预先算好系数，相邻两相之间再线性插值
const SINC_PHASES: usize = 256;

/// Kaiser 窗 sinc 的多相系数表
struct SincKernel {
    /// 每侧抽头数；一行共 `2 * half_taps` 个系数
    half_taps: usize,
    /// `SINC_PHASES + 1` 行，第 p 行对应源帧之间的小数位置 p / SINC_PHASES
    table: Vec<f32>,
}

impl SincKernel {
    fn new(source_rate: u32, output_rate: u32) -> Self {
        // 降采样时把通带收窄到输出的奈奎斯特频率，核相应拉长
        let scale = (f64::from(output_rate) / f64::from(source_rate)).min(1.0);
        let half_taps = (SINC_HALF_TAPS as f64 / scale).ceil() as usize;
        let cutoff = SINC_CUTOFF * scale;
        let taps = half_taps * 2;
        let window_norm = bessel_i0(SINC_KAISER_BETA);
        let mut table = Vec::with_capacity((SINC_PHASES + 1) * taps);
        for phase in 0..=SINC_PHASES {
            let fraction = phase as f64 / SINC_PHASES as f64;
            let row_start = table.len();
            for tap in 0..taps {
                // 第 tap 个系数乘的源帧到插值点的距离（以源帧为单位）
                let distance = tap as f64 - (half_taps as f64 - 1.0) - fraction;
                let x = distance / half_taps as f64;
                let window = if x.abs() >= 1.0 {
                    0.0
                } else {
                    bessel_i0(SINC_KAISER_BETA * (1.0 - x * x).sqrt()) / window_norm
                };
                table.push((cutoff * sinc(cutoff * distance) * window) as f32);
            }
            // 每一相的系数和归一到 1：直流增益处处一致，不会因相位不同带出微小的调制
            let row = &mut table[row_start..];
            let sum: f32 = row.iter().sum();
            if sum.abs() > f32::EPSILON {
                row.iter_mut().for_each(|coefficient| *coefficient /= sum);
            }
        }
        Self { half_taps, table }
    }

    fn row(&self, phase: usize) -> &[f32] {
        let taps = self.half_taps * 2;
        &self.table[phase * taps..(phase + 1) * taps]
    }
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-12 {
        1.0
    } else {
        let px = std::f64::consts::PI * x;
        px.sin() / px
    }
}

/// 零阶第一类修正贝塞尔函数，Kaiser 窗用；级数在 β ≤ 20 时几十项内收敛
fn bessel_i0(x: f64) -> f64 {
    let half = x / 2.0;
    let mut term = 1.0;
    let mut sum = 1.0;
    for k in 1..64 {
        term *= half / k as f64;
        let squared = term * term;
        sum += squared;
        if squared < sum * 1e-17 {
            break;
        }
    }
    sum
}

/// 带限插值的运行状态。窗口里放已下混到输出声道的源帧：第 j 帧是源帧
/// `base - half_taps + 1 + j`，`base` 是下一个输出帧所在位置的整数部分
struct SincState {
    output_rate: u32,
    channels: usize,
    kernel: SincKernel,
    source_rate: u64,
    /// 本轮开始（起播或 seek）后已输出的帧数。第 k 帧在源里的位置是 k * source_rate / output_rate，
    /// 用整数算，几个小时也不会像浮点累加那样漂移
    emitted: u64,
    /// 窗口第一帧的源帧序号
    window_start: i64,
    /// 环形窗口，每帧写两份（j 与 j + taps），任何时候都能取出连续的 taps 帧
    window: Vec<f32>,
    /// 下一帧写到环形窗口的哪一格
    cursor: usize,
    /// 已经放进窗口的源帧序号上界（不含）；读完以后补零
    filled_until: i64,
    /// 源一共有多少帧，读到结尾才知道
    source_frames: Option<i64>,
    primed: bool,
    mixed: Vec<f32>,
    accumulators: Vec<f32>,
}

impl SincState {
    fn new(source_rate: u32, output_rate: u32, channels: usize) -> Self {
        let kernel = SincKernel::new(source_rate, output_rate);
        let taps = kernel.half_taps * 2;
        let channels = channels.max(1);
        Self {
            output_rate,
            channels,
            source_rate: u64::from(source_rate),
            emitted: 0,
            window_start: 0,
            window: vec![0.0; taps * 2 * channels],
            cursor: 0,
            filled_until: 0,
            source_frames: None,
            primed: false,
            mixed: vec![0.0; channels],
            accumulators: vec![0.0; channels * 2],
            kernel,
        }
    }

    fn reset(&mut self) {
        self.emitted = 0;
        self.window_start = 0;
        self.window.fill(0.0);
        self.cursor = 0;
        self.filled_until = 0;
        self.source_frames = None;
        self.primed = false;
    }

    fn taps(&self) -> usize {
        self.kernel.half_taps * 2
    }

    /// 把下一个源帧（读完后为零）放进窗口末尾，最老的一帧移出
    fn push_source(&mut self, pull: &mut impl FnMut(&mut [f32]) -> bool) {
        if self.source_frames.is_none() && !pull(&mut self.mixed) {
            self.source_frames = Some(self.filled_until);
        }
        if self.source_frames.is_some() {
            self.mixed.fill(0.0);
        }
        self.write_mixed();
    }

    /// 起点之前的位置当作静音
    fn push_silence(&mut self) {
        self.mixed.fill(0.0);
        self.write_mixed();
    }

    fn write_mixed(&mut self) {
        let taps = self.taps();
        let channels = self.channels;
        let first = self.cursor * channels;
        let second = (self.cursor + taps) * channels;
        self.window[first..first + channels].copy_from_slice(&self.mixed);
        self.window[second..second + channels].copy_from_slice(&self.mixed);
        self.cursor = (self.cursor + 1) % taps;
        self.filled_until += 1;
    }

    fn next_frame(&mut self, output: &mut [f32], mut pull: impl FnMut(&mut [f32]) -> bool) -> bool {
        let half = self.kernel.half_taps as i64;
        let taps = self.taps();
        if !self.primed {
            // 窗口覆盖 [base - half + 1, base + half]：起点之前的 half - 1 帧是静音，再读 half + 1 帧源数据
            self.window_start = 1 - half;
            self.filled_until = self.window_start;
            while self.filled_until < 0 {
                self.push_silence();
            }
            while self.filled_until < self.window_start + taps as i64 {
                self.push_source(&mut pull);
            }
            self.primed = true;
        }
        let scaled = self.emitted * self.source_rate;
        let output_rate = u64::from(self.output_rate);
        let base = (scaled / output_rate) as i64;
        if self.source_frames.is_some_and(|frames| base >= frames) {
            return false;
        }
        while self.window_start < base - half + 1 {
            self.push_source(&mut pull);
            self.window_start += 1;
            if self.source_frames.is_some_and(|frames| base >= frames) {
                return false;
            }
        }

        let fraction = (scaled % output_rate) as f64 / output_rate as f64 * SINC_PHASES as f64;
        let phase = (fraction.floor() as usize).min(SINC_PHASES - 1);
        let blend = (fraction - phase as f64) as f32;
        let channels = self.channels;
        let (low, high) = self.accumulators.split_at_mut(channels);
        low.fill(0.0);
        high.fill(0.0);
        let frames = &self.window[self.cursor * channels..(self.cursor + taps) * channels];
        let row_low = self.kernel.row(phase);
        let row_high = self.kernel.row(phase + 1);
        for ((frame, &k_low), &k_high) in frames.chunks_exact(channels).zip(row_low).zip(row_high) {
            for ((sample, low), high) in frame.iter().zip(low.iter_mut()).zip(high.iter_mut()) {
                *low += sample * k_low;
                *high += sample * k_high;
            }
        }
        for (channel, sample) in output.iter_mut().enumerate() {
            *sample = match (low.get(channel), high.get(channel)) {
                (Some(&low), Some(&high)) => low + (high - low) * blend,
                _ => 0.0,
            };
        }
        self.emitted += 1;
        true
    }
}

/// 输出帧里承载节目内容的前几个声道，响度只按它们统计
///
/// 声道少的源接到声道多的设备上（立体声接 7.1），多出来的声道补的是零；
/// 把它们算进去会把 RMS 拉低，音量均衡就会把每首歌都多抬几 dB。
/// 单声道源复制到了每个声道，统计其中一个就够。
pub(super) fn loudness_channels(source_channels: usize, output_channels: usize) -> usize {
    source_channels.clamp(1, output_channels.max(1))
}

pub(super) fn channel_sample(frame: &[f32], output_channel: usize, output_channels: usize) -> f32 {
    match (frame.len(), output_channels) {
        (1, _) => frame[0],
        (_, 1) => frame.iter().copied().sum::<f32>() / frame.len() as f32,
        _ => frame.get(output_channel).copied().unwrap_or(0.0),
    }
}

#[cfg(test)]
mod resample_tests {
    use super::*;
    use crate::pcm::PcmSeekError;
    use std::f64::consts::TAU;

    /// 交错 PCM 的测试源
    struct VecSource {
        samples: Vec<f32>,
        channels: u16,
        rate: u32,
        cursor: usize,
    }

    impl VecSource {
        fn boxed(samples: Vec<f32>, channels: u16, rate: u32) -> Box<dyn PcmSource> {
            Box::new(Self {
                samples,
                channels,
                rate,
                cursor: 0,
            })
        }
    }

    impl Iterator for VecSource {
        type Item = f32;

        fn next(&mut self) -> Option<f32> {
            let sample = self.samples.get(self.cursor).copied();
            self.cursor += 1;
            sample
        }
    }

    impl PcmSource for VecSource {
        fn channels(&self) -> u16 {
            self.channels
        }

        fn sample_rate(&self) -> u32 {
            self.rate
        }

        fn total_duration(&self) -> Option<Duration> {
            None
        }

        fn try_seek(&mut self, position: Duration) -> Result<(), PcmSeekError> {
            let frame = (position.as_secs_f64() * f64::from(self.rate)).round() as usize;
            self.cursor = frame * usize::from(self.channels);
            Ok(())
        }
    }

    fn sine(frequency: f64, rate: u32, frames: usize, channels: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|frame| {
                let value = (TAU * frequency * frame as f64 / f64::from(rate)).sin() as f32 * 0.5;
                std::iter::repeat_n(value, channels)
            })
            .collect()
    }

    fn render(mut converter: FrameResampler, output_rate: u32, channels: usize) -> Vec<f32> {
        let mut frame = vec![0.0; channels];
        let mut output = Vec::new();
        while converter.next_frame(output_rate, &mut frame) {
            output.extend_from_slice(&frame);
        }
        output
    }

    /// 单个频率的幅度（Goertzel），只看中段，避开首尾补零的影响
    fn magnitude(samples: &[f32], frequency: f64, rate: u32) -> f64 {
        let middle = &samples[samples.len() / 4..samples.len() * 3 / 4];
        let coefficient = 2.0 * (TAU * frequency / f64::from(rate)).cos();
        let (mut previous, mut before) = (0.0f64, 0.0f64);
        let window = middle.len() as f64;
        for (index, &sample) in middle.iter().enumerate() {
            // Hann 窗压住频谱泄漏
            let weight = 0.5 - 0.5 * (TAU * index as f64 / window).cos();
            let current = f64::from(sample) * weight + coefficient * previous - before;
            before = previous;
            previous = current;
        }
        let power = previous * previous + before * before - coefficient * previous * before;
        power.sqrt() / (window / 4.0)
    }

    fn decibels(ratio: f64) -> f64 {
        20.0 * ratio.max(1e-12).log10()
    }

    #[test]
    fn linear_downsampling_keeps_ultrasonic_content_out_of_the_audible_band() {
        // 96 kHz 里的 30 kHz 不滤就会折叠到 48 - 30 = 18 kHz
        let ultrasonic = render(
            FrameResampler::linear(VecSource::boxed(
                sine(30_000.0, 96_000, 96_000, 1),
                1,
                96_000,
            )),
            48_000,
            1,
        );
        let alias = decibels(magnitude(&ultrasonic, 18_000.0, 48_000) / 0.5);
        assert!(alias < -20.0, "aliased 30 kHz at {alias:.1} dB");

        let audible = render(
            FrameResampler::linear(VecSource::boxed(
                sine(1_000.0, 96_000, 96_000, 1),
                1,
                96_000,
            )),
            48_000,
            1,
        );
        let passband = decibels(magnitude(&audible, 1_000.0, 48_000) / 0.5);
        assert!(passband.abs() < 0.1, "1 kHz changed by {passband:.2} dB");
    }

    #[test]
    fn loudness_scan_matches_playback_for_hi_res_sources_with_ultrasonic_energy() {
        let tone = sine(1_000.0, 96_000, 192_000, 2);
        let noise = sine(30_000.0, 96_000, 192_000, 2);
        let input: Vec<f32> = tone.iter().zip(&noise).map(|(a, b)| a + b).collect();
        let loudness = |converter: FrameResampler| {
            let mut scanner = crate::effects::LoudnessScanner::default();
            scanner.observe(&render(converter, 48_000, 2));
            scanner.finish().rms_dbfs()
        };
        let playback = loudness(FrameResampler::new(VecSource::boxed(
            input.clone(),
            2,
            96_000,
        )));
        let scan = loudness(FrameResampler::linear(VecSource::boxed(input, 2, 96_000)));
        assert!(
            (scan - playback).abs() < 0.1,
            "scan {scan:.2} dBFS vs playback {playback:.2} dBFS"
        );
    }

    #[test]
    fn matching_rates_pass_samples_through_unchanged() {
        let input = sine(997.0, 48_000, 4_800, 2);
        for converter in [
            FrameResampler::new(VecSource::boxed(input.clone(), 2, 48_000)),
            FrameResampler::linear(VecSource::boxed(input.clone(), 2, 48_000)),
        ] {
            assert_eq!(render(converter, 48_000, 2), input);
        }
    }

    #[test]
    fn band_limited_resampling_emits_every_frame_that_starts_inside_the_source() {
        for (source_rate, output_rate, frames) in [
            (44_100u32, 48_000u32, 44_100usize),
            (48_000, 44_100, 48_000),
            (96_000, 44_100, 9_601),
            (22_050, 48_000, 1),
            (44_100, 48_000, 0),
        ] {
            let input = sine(440.0, source_rate, frames, 1);
            let band_limited = render(
                FrameResampler::new(VecSource::boxed(input.clone(), 1, source_rate)),
                output_rate,
                1,
            );
            // 第 k 帧位于源的 k * source_rate / output_rate，落在 [0, frames) 内的都要输出
            let expected =
                (frames as u64 * u64::from(output_rate)).div_ceil(u64::from(source_rate));
            assert_eq!(
                band_limited.len() as u64,
                expected,
                "{source_rate} -> {output_rate}, {frames} frames"
            );
            // 线性插值用浮点累加相位，最多差一帧
            let linear = render(
                FrameResampler::linear(VecSource::boxed(input, 1, source_rate)),
                output_rate,
                1,
            );
            assert!(linear.len().abs_diff(band_limited.len()) <= 1);
        }
    }

    #[test]
    fn a_constant_signal_stays_constant_away_from_the_edges() {
        let input = vec![0.5f32; 44_100];
        let output = render(
            FrameResampler::new(VecSource::boxed(input, 1, 44_100)),
            48_000,
            1,
        );
        for &sample in &output[1_000..output.len() - 1_000] {
            assert!((sample - 0.5).abs() < 1e-5, "{sample}");
        }
    }

    #[test]
    fn audible_tones_keep_their_level_through_resampling() {
        for (source_rate, output_rate) in [(44_100, 48_000), (48_000, 44_100)] {
            for frequency in [100.0, 1_000.0, 10_000.0, 18_000.0] {
                let input = sine(frequency, source_rate, source_rate as usize, 1);
                let output = render(
                    FrameResampler::new(VecSource::boxed(input, 1, source_rate)),
                    output_rate,
                    1,
                );
                let level = decibels(magnitude(&output, frequency, output_rate) / 0.5);
                assert!(
                    level.abs() < 0.1,
                    "{frequency} Hz {source_rate} -> {output_rate}: {level:.3} dB"
                );
            }
        }
    }

    /// #111：44.1 kHz 的 15 kHz 音调升到 48 kHz，线性插值的镜像折回 18.9 kHz 只低 15 dB 左右
    #[test]
    fn upsampling_suppresses_the_images_linear_interpolation_leaves() {
        let input = sine(15_000.0, 44_100, 44_100, 1);
        let image = 48_000.0 - (44_100.0 - 15_000.0);
        let band_limited = render(
            FrameResampler::new(VecSource::boxed(input.clone(), 1, 44_100)),
            48_000,
            1,
        );
        let linear = render(
            FrameResampler::linear(VecSource::boxed(input, 1, 44_100)),
            48_000,
            1,
        );
        let band_limited_image = decibels(magnitude(&band_limited, image, 48_000) / 0.5);
        let linear_image = decibels(magnitude(&linear, image, 48_000) / 0.5);
        assert!(linear_image > -30.0, "linear image {linear_image:.1} dB");
        assert!(
            band_limited_image < -80.0,
            "band-limited image {band_limited_image:.1} dB"
        );
    }

    /// 48 kHz 里高于 22.05 kHz 的内容降到 44.1 kHz 时必须滤掉，否则折回成可闻的杂音
    #[test]
    fn downsampling_removes_content_above_the_new_nyquist_frequency() {
        let input = sine(23_000.0, 48_000, 48_000, 1);
        let alias = 44_100.0 - 23_000.0;
        let output = render(
            FrameResampler::new(VecSource::boxed(input, 1, 48_000)),
            44_100,
            1,
        );
        let level = decibels(magnitude(&output, alias, 44_100) / 0.5);
        assert!(level < -80.0, "alias {level:.1} dB");
    }

    #[test]
    fn restarting_after_a_seek_starts_from_the_new_position() {
        let input: Vec<f32> = (0..44_100).map(|frame| frame as f32 / 44_100.0).collect();
        let mut converter = FrameResampler::new(VecSource::boxed(input, 1, 44_100));
        let mut frame = [0.0f32];
        for _ in 0..1_000 {
            assert!(converter.next_frame(48_000, &mut frame));
        }
        converter
            .source_mut()
            .try_seek(Duration::from_millis(500))
            .unwrap();
        converter.restart();
        // 新位置之前补的是静音，跳过核的半宽后就是 0.5 附近的斜坡
        for _ in 0..200 {
            assert!(converter.next_frame(48_000, &mut frame));
        }
        assert!((frame[0] - 0.5).abs() < 0.01, "{}", frame[0]);
        let remaining =
            std::iter::from_fn(|| converter.next_frame(48_000, &mut frame).then_some(())).count();
        assert_eq!(remaining + 200, 24_000);
    }

    #[test]
    fn surround_sources_are_still_downmixed_when_resampled() {
        // 5.1：只有中置声道有内容，应平均分到左右两路
        let input: Vec<f32> = (0..4_410)
            .flat_map(|_| [0.0, 0.0, 0.5, 0.0, 0.0, 0.0])
            .collect();
        let output = render(
            FrameResampler::new(VecSource::boxed(input, 6, 44_100)),
            48_000,
            2,
        );
        let middle = &output[output.len() / 2..output.len() / 2 + 2];
        assert!(
            middle[0] > 0.1 && (middle[0] - middle[1]).abs() < 1e-6,
            "{middle:?}"
        );
    }
}
