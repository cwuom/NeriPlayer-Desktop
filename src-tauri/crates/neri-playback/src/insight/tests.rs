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
pub(super) struct Section {
    bars: usize,
    chords: [i32; 4],
    melody: [i32; 8],
    energy: f32,
    drums: bool,
    minor: bool,
}

pub(super) const VERSE: Section = Section {
    bars: 8,
    chords: [0, 9, 5, 7],
    melody: [0, 2, 4, 2, 5, 4, 2, 0],
    energy: 0.45,
    drums: true,
    minor: false,
};
pub(super) const CHORUS: Section = Section {
    bars: 8,
    chords: [5, 7, 4, 9],
    melody: [12, 11, 9, 7, 9, 11, 12, 14],
    energy: 0.95,
    drums: true,
    minor: false,
};

/// 合成有段落结构的歌曲，只依赖正弦与噪声，结果逐次一致（对齐 Android `SyntheticSong`）
pub(super) fn song(bpm: f32, sections: &[&Section]) -> Vec<f32> {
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
    run_with_lyrics(values, channels, rate, &[])
}

fn run_with_lyrics(
    values: Vec<f32>,
    channels: u16,
    rate: u32,
    lyrics: &[&str],
) -> Result<LocalMood, String> {
    let decoder = Samples {
        values: values.into_iter(),
        channels,
        rate,
    };
    let lyrics: Vec<String> = lyrics.iter().map(|line| line.to_string()).collect();
    analyze(Box::new(decoder), "", &lyrics, &AtomicBool::new(false))
}

/// 单声道样本直接提取特征，供测试改写其中的测量值
pub(super) fn features_of(samples: &[f32], rate: u32) -> TrackFeatures {
    let mut extractor = FeatureExtractor::new(rate);
    for chunk in samples.chunks(BLOCK_FRAMES) {
        extractor.push(&mut chunk.to_vec(), &mut vec![0.0; chunk.len()]);
    }
    extractor.finish()
}

/// `rate` 采样率下 `seconds` 秒的正弦，从 `sound_from` 秒起才有声音；
/// `vary_pitch` 时每 16 秒换一个音高，否则从头到尾是同一个音
fn steady_tone(rate: u32, seconds: u32, sound_from: u32, vary_pitch: bool) -> Vec<f32> {
    let block = rate / 10;
    (0..seconds * 10)
        .flat_map(|part| {
            let level = if part >= sound_from * 10 { 0.4 } else { 0.0 };
            let step = if vary_pitch && part / 160 % 2 == 0 {
                0.72
            } else {
                0.12
            };
            (0..block).map(move |index| level * ((part * block + index) as f32 * step).sin())
        })
        .collect()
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

/// 采样率很低的录音频谱够不着人声频带的上沿，曾经数组越界
#[test]
fn very_low_sample_rates_stay_within_the_spectrum() {
    for rate in [4_000u32, 6_000, 8_000] {
        let steady = run(steady_tone(rate, 120, 0, false), 1, rate).unwrap();
        assert!(steady.moods.is_empty(), "{rate}: {steady:?}");
        assert!(!run(steady_tone(rate, 120, 0, true), 1, rate)
            .unwrap()
            .moods
            .is_empty());
    }
}

/// 1 kHz 时一格长达 4 秒，测速只剩几格可用；恒定的音没有情绪，换音的才有
#[test]
fn one_cell_may_last_several_seconds() {
    for rate in [1_000u32, 2_000] {
        let seconds = 480_000 / rate;
        let steady = run(steady_tone(rate, seconds, 30, false), 1, rate).unwrap();
        assert!(steady.moods.is_empty(), "{rate}: {steady:?}");
        let notes = run(steady_tone(rate, seconds, 30, true), 1, rate).unwrap();
        assert!(!notes.moods.is_empty(), "{rate}: {notes:?}");
        let silent = run(steady_tone(rate, seconds, seconds, true), 1, rate).unwrap();
        assert!(silent.moods.is_empty(), "{rate}");
    }
}

/// 16 位量化的恒定正弦与平稳噪声也有很强的周期性，不能因此得到情绪或速度，歌词也不能单独定调
#[test]
fn steady_pcm_tones_and_stationary_noise_do_not_acquire_mood_or_tempo() {
    for rate in [44_100u32, 48_000] {
        for hz in [0.0, 220.0, 440.0, 880.0] {
            let mut noise = StdRng::seed_from_u64(440);
            let samples = (0..rate * 32)
                .map(|index| {
                    let value = if hz == 0.0 {
                        noise.gen::<f64>() - 0.5
                    } else {
                        0.6 * (2.0 * std::f64::consts::PI * hz * f64::from(index) / f64::from(rate))
                            .sin()
                    };
                    ((32_768.0 * value).round() / 32_768.0) as f32
                })
                .collect();
            let found = run_with_lyrics(samples, 1, rate, &["happy"]).unwrap();
            assert!(found.moods.is_empty(), "rate={rate} hz={hz}: {found:?}");
            assert_eq!(found.bpm, None, "rate={rate} hz={hz}");
        }
    }
}

#[test]
fn a_short_sound_inside_a_silent_file_cannot_supply_enough_musical_evidence() {
    let found = run(steady_tone(22_050, 60, 58, true), 1, 22_050).unwrap();
    assert!(found.moods.is_empty(), "{found:?}");
}

#[test]
fn missing_or_invalid_acoustic_measurements_cannot_be_scored_from_lyrics_alone() {
    let mut features = features_of(&song(120.0, &[&VERSE, &CHORUS]), 22_050);
    let lyrics = vec!["happy".to_string()];
    assert!(!conclude(&features, "", &lyrics).0.is_empty());
    let index = features.cells() / 2;
    let fields: [fn(&mut TrackFeatures) -> &mut Vec<f32>; 2] = [
        |features| &mut features.centroid,
        |features| &mut features.loudness,
    ];
    for pick in fields {
        let saved = pick(&mut features)[index];
        for broken in [f32::NAN, f32::NEG_INFINITY] {
            pick(&mut features)[index] = broken;
            assert_eq!(
                conclude(&features, "", &lyrics),
                (Vec::new(), None),
                "{broken}"
            );
        }
        pick(&mut features)[index] = saved;
    }
    features.centroid.fill(0.0);
    assert_eq!(conclude(&features, "", &lyrics), (Vec::new(), None));
}

#[test]
fn invalid_harmonicity_or_chroma_cannot_emit_non_finite_mood_coordinates() {
    let mut features = features_of(&song(120.0, &[&VERSE, &CHORUS]), 22_050);
    assert!(mood::read_cues(&features).is_some());
    let saved = features.harmonicity.clone();
    features.harmonicity.fill(f32::NAN);
    assert_eq!(mood::read_cues(&features), None);
    features.harmonicity = saved;
    features.fine_chroma.fill(f32::NAN);
    assert_eq!(mood::read_cues(&features), None);
}

#[test]
fn quiet_instrumental_with_changing_notes_still_has_a_mood() {
    let quiet = Section {
        bars: 16,
        energy: 0.001,
        drums: false,
        ..VERSE
    };
    assert!(!run(song(120.0, &[&quiet]), 1, 22_050)
        .unwrap()
        .moods
        .is_empty());
}

#[test]
fn the_title_is_only_a_weak_fallback_when_lyrics_are_missing() {
    // 小调主歌接大调副歌：只凭声音时快乐不会占满，才看得出题目和歌词各推了多少
    let minor = Section {
        chords: [0, 8, 5, 7],
        melody: [0, 3, 2, 0, 0, 3, 2, 0],
        energy: 0.5,
        minor: true,
        ..VERSE
    };
    let bright = Section {
        energy: 0.7,
        ..CHORUS
    };
    let track = features_of(&song(108.0, &[&minor, &bright]), 22_050);
    let read = |title: &str, lyrics: &[String]| conclude(&track, title, lyrics).0;
    let happy = |moods: &[MoodShare]| {
        moods
            .iter()
            .find(|item| item.mood == MusicMood::Happy)
            .map_or(0.0, |item| item.weight)
    };
    let plain = read("", &[]);
    let title = read("【MV】喜悅 (Sad Remix)", &[]);
    let sung = read("", &["喜悅".into()]);
    assert!(
        happy(&plain) < happy(&title) && happy(&title) < happy(&sung),
        "{plain:?} {title:?} {sung:?}"
    );
    assert_eq!(title, read("喜悅", &["  ".into()]));
    assert_eq!(plain, read("Song [Happy Mix]", &[]));
    assert_eq!(plain, read("Song (Live (Acoustic) 喜悅)", &[]));
    assert_eq!(plain, read("Song【Live（[Acoustic] 喜悅）傷心】", &[]));
    assert_eq!(title, read("Song (Live [Sad Remix] 喜悅", &[]));
    assert_eq!(title, read("【傷心】喜悅 (Live (Sad))", &[]));
    assert_eq!(plain, read("不開心", &[]));
    assert_eq!(plain, read("喜悅", &["並不開心".into()]));
    assert_eq!(sung, read("喜悅", &["喜悅".into()]));
    let steady = features_of(&steady_tone(22_050, 32, 0, false), 22_050);
    assert_eq!(conclude(&steady, "喜悅", &[]), (Vec::new(), None));
}

#[test]
fn bright_dense_unaccented_onsets_raise_arousal_without_implying_joy() {
    let mut track = features_of(&song(120.0, &[&VERSE, &CHORUS]), 22_050);
    track.fine_chroma.fill(0.0);
    track.mood_onset.fill(0.0);
    let gaps = [5, 7, 4, 8, 6, 9, 5, 4, 7, 8, 5, 6, 4];
    let mut index = 0;
    for gap in gaps.into_iter().cycle() {
        if index >= track.mood_onset.len() {
            break;
        }
        track.mood_onset[index] = 0.25;
        index += gap;
    }
    let with_centroid = |track: &mut TrackFeatures, hz| {
        track.centroid.fill(hz);
        mood::read_cues(track).unwrap()
    };
    let neutral = with_centroid(&mut track, 1_800.0);
    let bright = with_centroid(&mut track, 3_000.0);
    assert!(bright.arousal > neutral.arousal);
    assert!(bright.valence < neutral.valence);
    track.mood_onset.fill(0.0);
    for value in track.mood_onset.iter_mut().step_by(6) {
        *value = 0.25;
    }
    assert!(
        with_centroid(&mut track, 3_000.0).valence > with_centroid(&mut track, 1_800.0).valence
    );
}

#[test]
fn faster_even_pulses_raise_arousal_without_making_the_same_harmony_happier() {
    let mut track = features_of(&song(120.0, &[&VERSE, &CHORUS]), 22_050);
    let mut with_pulse = |period| {
        track.mood_onset.fill(0.0);
        for value in track.mood_onset.iter_mut().step_by(period) {
            *value = 1.0;
        }
        mood::read_cues(&track).unwrap()
    };
    let slow = with_pulse(16);
    let fast = with_pulse(12);
    assert!(fast.bpm.unwrap() > slow.bpm.unwrap(), "{slow:?} {fast:?}");
    assert!(fast.arousal > slow.arousal);
    assert!((slow.valence - fast.valence).abs() < 1e-4);

    // 听不出拍子时不施加负向偏移，只移除清晰节拍的正向加分
    track.mood_onset.fill(0.0);
    let unmetered = mood::read_cues(&track).unwrap();
    assert_eq!(unmetered.bpm, None);
    assert!((slow.valence - unmetered.valence - 0.09).abs() < 1e-4);
}

/// 同一首歌整体调低音量，情绪的先后、占比和速度都不变
#[test]
fn input_gain_keeps_the_mood_ranking_weights_and_beat() {
    let samples = song(120.0, &[&VERSE, &CHORUS]);
    let at = |gain: f32| {
        run(
            samples.iter().map(|value| value * gain).collect(),
            1,
            22_050,
        )
        .unwrap()
    };
    let original = at(1.0);
    assert!(!original.moods.is_empty());
    for gain in [0.501_187_2, 0.251_188_6, 0.063_095_7] {
        let quieter = at(gain);
        assert_eq!(original.bpm, quieter.bpm, "{gain}");
        assert_eq!(original.moods.len(), quieter.moods.len(), "{gain}");
        for (expected, actual) in original.moods.iter().zip(&quieter.moods) {
            assert_eq!(expected.mood, actual.mood, "{gain}");
            assert!((expected.weight - actual.weight).abs() < 1e-3, "{gain}");
        }
    }
}

#[test]
fn a_slow_minor_progression_leads_with_loneliness_without_lyrics() {
    let quiet = Section {
        bars: 8,
        chords: [0, 8, 5, 7],
        melody: [0, 3, 2, 0, 0, 3, 2, 0],
        energy: 0.08,
        drums: false,
        minor: true,
    };
    let rising = Section {
        melody: [7, 5, 3, 2, 7, 5, 3, 2],
        energy: 0.40,
        ..quiet
    };
    let found = run(song(62.0, &[&quiet, &rising]), 1, 22_050).unwrap();
    assert_eq!(found.moods[0].mood, MusicMood::Lonely, "{found:?}");
    assert!(found
        .moods
        .iter()
        .all(|share| share.weight.is_finite() && share.weight > 0.0));
}

#[test]
fn cancelling_stops_before_the_next_block() {
    let decoder = Samples {
        values: vec![0.1; 44_100].into_iter(),
        channels: 1,
        rate: 44_100,
    };
    assert_eq!(
        analyze(Box::new(decoder), "", &[], &AtomicBool::new(true)),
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
        String::new(),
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
