use std::f32::consts::PI;
use std::time::Duration;

use neri_model::insight::MusicMood;
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use super::*;
use crate::decoder::DecoderBackend;
use crate::pcm::{PcmSeekError, PcmSource};
use crate::remote::SourceAudioInfo;

/// 一个乐段：和弦根音、旋律、编配厚度都由参数给定
struct Section {
    bars: usize,
    chords: [i32; 4],
    melody: [i32; 8],
    energy: f32,
    drums: bool,
    minor: bool,
}

const VERSE: Section = Section {
    bars: 8,
    chords: [0, 9, 5, 7],
    melody: [0, 2, 4, 2, 5, 4, 2, 0],
    energy: 0.45,
    drums: true,
    minor: false,
};
const CHORUS: Section = Section {
    bars: 8,
    chords: [5, 7, 4, 9],
    melody: [12, 11, 9, 7, 9, 11, 12, 14],
    energy: 0.95,
    drums: true,
    minor: false,
};

/// 合成有段落结构的歌曲，只依赖正弦与噪声，结果逐次一致（对齐 Android `SyntheticSong`）
fn song(bpm: f32, sections: &[&Section]) -> Vec<f32> {
    let rate = 22_050.0;
    let beat = 60.0 / bpm;
    let mut noise = StdRng::seed_from_u64(7);
    let mut samples = Vec::new();
    for section in sections {
        let total = (section.bars as f32 * 4.0 * beat * rate) as usize;
        samples.extend((0..total).map(|index| {
            let time = index as f32 / rate;
            let beats = (time / beat) as usize;
            let in_beat = time - beats as f32 * beat;
            let root = section.chords[beats / 4 % 4];
            let third = if section.minor { 3 } else { 4 };
            let pad = tone(root, time) + tone(root + third, time) + tone(root + 7, time);
            let lead = tone(section.melody[beats % 8] + 12, time) * (-in_beat * 2.5).exp();
            let mut value = 0.10 * pad + 0.22 * lead;
            if section.drums {
                value += 0.75 * (2.0 * PI * 58.0 * in_beat).sin() * (-in_beat * 16.0).exp();
                let half = in_beat % (beat / 2.0);
                value += 0.36 * noise.gen_range(-1.0..1.0f32) * (-half * 55.0).exp();
            }
            (value * section.energy).clamp(-1.0, 1.0)
        }));
    }
    samples
}

fn tone(semitone: i32, time: f32) -> f32 {
    let frequency = 220.0 * 2f32.powf(semitone as f32 / 12.0);
    (2.0 * PI * frequency * time).sin() + 0.4 * (4.0 * PI * frequency * time).sin()
}

struct Samples {
    values: std::vec::IntoIter<f32>,
    channels: u16,
    rate: u32,
}

impl Iterator for Samples {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        self.values.next()
    }
}

impl PcmSource for Samples {
    fn channels(&self) -> u16 {
        self.channels
    }

    fn sample_rate(&self) -> u32 {
        self.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }

    fn try_seek(&mut self, _: Duration) -> Result<(), PcmSeekError> {
        unreachable!("分析只从头顺着读")
    }
}

impl AudioDecoder for Samples {
    fn source_audio_info(&self) -> SourceAudioInfo {
        unreachable!("分析不关心封装信息")
    }

    fn backend(&self) -> DecoderBackend {
        DecoderBackend::Symphonia
    }
}

fn run(values: Vec<f32>, channels: u16, rate: u32) -> Result<LocalMood, String> {
    let decoder = Samples {
        values: values.into_iter(),
        channels,
        rate,
    };
    analyze(Box::new(decoder), &[], &AtomicBool::new(false))
}

#[test]
fn fast_bright_songs_and_slow_dark_songs_get_opposite_moods() {
    let lively = [
        MusicMood::Happy,
        MusicMood::Energetic,
        MusicMood::Euphoric,
        MusicMood::Confident,
        MusicMood::Passionate,
    ];
    let bright = run(song(128.0, &[&VERSE, &CHORUS, &VERSE, &CHORUS]), 1, 22_050).unwrap();
    assert!(lively.contains(&bright.moods[0].mood), "{bright:?}");
    let quiet = Section {
        chords: [0, 8, 5, 7],
        melody: [0, 3, 2, 0, 7, 5, 3, 2],
        energy: 0.18,
        drums: false,
        minor: true,
        ..VERSE
    };
    let dark = run(song(62.0, &[&quiet, &quiet]), 1, 22_050).unwrap();
    assert!(!dark.moods.is_empty());
    assert!(
        dark.moods.iter().all(|share| !lively.contains(&share.mood)),
        "{dark:?}"
    );
}

#[test]
fn tempo_does_not_double_or_halve() {
    for bpm in [76.0, 100.0, 128.0] {
        let samples = song(bpm, &[&VERSE, &CHORUS, &VERSE, &CHORUS]);
        let found = run(samples, 1, 22_050).unwrap().bpm.unwrap();
        assert!((found as f32 - bpm).abs() <= 2.5, "{bpm}: {found}");
    }
}

/// 同一段声音写成单声道或双声道，结论应当一致；多出来的声道被跳过
#[test]
fn channel_layout_does_not_change_the_result() {
    let mono = song(100.0, &[&VERSE, &CHORUS]);
    let expected = run(mono.clone(), 1, 22_050).unwrap();
    for channels in [2u16, 6] {
        let interleaved = mono
            .iter()
            .flat_map(|value| (0..channels).map(move |index| if index < 2 { *value } else { 0.9 }))
            .collect();
        assert_eq!(run(interleaved, channels, 22_050).unwrap(), expected);
    }
}

#[test]
fn clips_silence_and_hour_long_audio_have_no_mood() {
    let clip = run(song(100.0, &[&VERSE])[..22_050 * 10].to_vec(), 1, 22_050).unwrap();
    assert_eq!((clip.moods.len(), clip.audio_ms), (0, 10_000));
    assert!(run(vec![0.0; 22_050 * 60], 1, 22_050)
        .unwrap()
        .moods
        .is_empty());
    let long = run(vec![0.1; 1_000 * 901], 1, 1_000).unwrap();
    assert!(long.moods.is_empty() && long.audio_ms > MAX_SECONDS * 1_000);
    assert!(run(Vec::new(), 2, 44_100).is_err());
}

/// 采样率很低的录音频谱够不着人声频带的上沿，一格也可能长达数秒
#[test]
fn very_low_sample_rates_stay_within_the_spectrum() {
    for rate in [1_000u32, 4_000, 8_000] {
        let seconds = if rate == 1_000 { 480 } else { 120 };
        let samples = (0..rate * seconds)
            .map(|index| 0.4 * (index as f32 * 0.12).sin())
            .collect();
        assert!(!run(samples, 1, rate).unwrap().moods.is_empty(), "{rate}");
    }
}

#[test]
fn cancelling_stops_before_the_next_block() {
    let decoder = Samples {
        values: vec![0.1; 44_100].into_iter(),
        channels: 1,
        rate: 44_100,
    };
    assert_eq!(
        analyze(Box::new(decoder), &[], &AtomicBool::new(true)),
        Err(CANCELLED.to_string())
    );
}

#[test]
fn a_file_is_analysed_on_its_own_thread() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("song.wav");
    let samples = song(100.0, &[&VERSE, &CHORUS]);
    let mut bytes = Vec::with_capacity(44 + samples.len() * 2);
    let data = samples.len() as u32 * 2;
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&[1, 0, 1, 0]);
    bytes.extend_from_slice(&22_050u32.to_le_bytes());
    bytes.extend_from_slice(&44_100u32.to_le_bytes());
    bytes.extend_from_slice(&[2, 0, 16, 0]);
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&((sample * 32_767.0) as i16).to_le_bytes());
    }
    std::fs::write(&path, bytes).unwrap();
    let (sender, receiver) = std::sync::mpsc::channel();
    spawn_file_analysis(
        &path,
        Vec::new(),
        Arc::new(AtomicBool::new(false)),
        move |result| sender.send(result).unwrap(),
    )
    .unwrap();
    let found = receiver
        .recv_timeout(Duration::from_secs(60))
        .unwrap()
        .unwrap();
    assert_eq!(found.audio_ms, 38_400);
    assert!(!found.moods.is_empty());
}
