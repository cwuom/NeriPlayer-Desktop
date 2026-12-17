//! 从起音包络估计速度

const MIN_BPM: f32 = 55.0;
const MAX_BPM: f32 = 200.0;
const PREFERRED_BPM: f32 = 102.0;
const BPM_SPREAD: f32 = 0.8;
/// 一拍里通常有两三个起音；明显偏少说明把拍子数快了一倍
const PREFERRED_ONSETS_PER_BEAT: f32 = 2.2;
const DENSITY_SPREAD: f32 = 0.9;
const MIN_SECONDS: f32 = 12.0;

#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(super) struct Tempo {
    /// 0 表示没有可辨认的节拍
    pub bpm: f32,
    /// 节拍清晰度，0..1
    pub clarity: f32,
}

pub(super) fn estimate(onset: &[f32], rate: f32) -> Tempo {
    let total: f64 = onset.iter().copied().map(f64::from).sum();
    let mean = (total / onset.len().max(1) as f64) as f32;
    if (onset.len() as f32) < rate * MIN_SECONDS || mean < 1e-4 {
        return Tempo::default();
    }
    let density = onset_density(onset, rate, mean);
    let shortest = ((rate * 60.0 / MAX_BPM) as usize).max(1);
    let longest = ((rate * 60.0 / MIN_BPM) as usize).max(shortest);
    let correlation = autocorrelation(onset, (longest + 1) * 8 + 4, mean);
    let mut best = (shortest, f32::MIN);
    for lag in shortest..=longest {
        let score = beat_score(&correlation, lag, rate, density);
        if score > best.1 {
            best = (lag, score);
        }
    }
    let lag = best.0;
    if correlation[lag] <= 0.0 {
        return Tempo::default();
    }
    Tempo {
        bpm: rate * 60.0 / (lag as f32 + parabolic_offset(&correlation, lag)),
        clarity: correlation[lag].min(1.0),
    }
}

/// 某个拍长的可信度：流行音乐几乎都是二分的，真正的拍长从半拍到两小节都应该自相似。
/// 附点节奏会造出四分之三拍长的假拍，它在一拍处很像，半拍处却落在没有音符的缝里
fn beat_score(correlation: &[f32], lag: usize, rate: f32, density: f32) -> f32 {
    let bpm = rate * 60.0 / lag as f32;
    let metrical = peak_near(correlation, lag / 2, 1)
        + correlation[lag]
        + peak_near(correlation, lag * 2, 2)
        + peak_near(correlation, lag * 4, 2)
        + peak_near(correlation, lag * 8, 3);
    let populated = if density > 0.0 {
        closeness(
            density * 60.0 / bpm,
            PREFERRED_ONSETS_PER_BEAT,
            DENSITY_SPREAD,
        )
    } else {
        1.0
    };
    metrical.max(0.0) * closeness(bpm, PREFERRED_BPM, BPM_SPREAD) * populated
}

/// 拍长取整后乘倍数会偏离真正的峰，容许前后 `slack` 帧
fn peak_near(values: &[f32], lag: usize, slack: usize) -> f32 {
    let end = (lag + slack + 1).min(values.len());
    values[lag.saturating_sub(slack)..end]
        .iter()
        .copied()
        .fold(f32::MIN, f32::max)
}

/// 两个量相差几个八度，按高斯衰减
fn closeness(value: f32, preferred: f32, spread: f32) -> f32 {
    let octaves = (value / preferred).log2() / spread;
    (-0.5 * octaves * octaves).exp()
}

fn autocorrelation(onset: &[f32], lags: usize, mean: f32) -> Vec<f32> {
    let centered: Vec<f32> = onset.iter().map(|value| value - mean).collect();
    let product = |lag: usize| -> f64 {
        let later = centered.get(lag..).unwrap_or_default();
        centered
            .iter()
            .zip(later)
            .map(|(a, b)| f64::from(a * b))
            .sum()
    };
    let zero = product(0);
    let mut result = vec![0.0; lags];
    for (lag, slot) in result.iter_mut().enumerate().skip(1) {
        *slot = (product(lag) / zero) as f32;
    }
    result
}

fn parabolic_offset(values: &[f32], peak: usize) -> f32 {
    let (left, right) = (values[peak - 1], values[peak + 1]);
    let curve = left - 2.0 * values[peak] + right;
    if curve.abs() < 1e-9 {
        0.0
    } else {
        (0.5 * (left - right) / curve).clamp(-0.5, 0.5)
    }
}

/// 每秒明显起音的个数
fn onset_density(onset: &[f32], rate: f32, mean: f32) -> f32 {
    let gap = ((rate * 0.07).round() as usize).max(2);
    let mut count = 0;
    let mut last: Option<usize> = None;
    for index in 1..onset.len() - 1 {
        let value = onset[index];
        if value < mean * 2.2 || value < onset[index - 1] || value < onset[index + 1] {
            continue;
        }
        if last.is_some_and(|last| index - last < gap) {
            continue;
        }
        count += 1;
        last = Some(index);
    }
    count as f32 * rate / onset.len() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 43.066;

    /// 每拍一个重音、半拍一个轻音的起音包络
    fn pulses(bpm: f32, seconds: f32) -> Vec<f32> {
        let beat = RATE * 60.0 / bpm;
        let mut onset = vec![0.0; (RATE * seconds) as usize];
        for half in 0..((onset.len() as f32 / beat * 2.0) as usize) {
            let at = (half as f32 * beat / 2.0).round() as usize;
            if at < onset.len() {
                onset[at] = if half % 2 == 0 { 1.0 } else { 0.5 };
            }
        }
        onset
    }

    #[test]
    fn steady_pulses_give_their_tempo() {
        for bpm in [80.0, 100.0, 128.0] {
            let tempo = estimate(&pulses(bpm, 60.0), RATE);
            assert!((tempo.bpm - bpm).abs() < 2.0, "{bpm}: {tempo:?}");
            assert!(tempo.clarity > 0.3, "{bpm}: {tempo:?}");
        }
    }

    #[test]
    fn short_or_flat_envelopes_have_no_tempo() {
        assert_eq!(estimate(&pulses(100.0, 5.0), RATE), Tempo::default());
        assert_eq!(estimate(&[0.0; 4_000], RATE), Tempo::default());
        assert_eq!(estimate(&[], RATE), Tempo::default());
    }
}
