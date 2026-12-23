//! 不开播放器，用真模型检查人声分离和逐字对齐
//!
//! ```text
//! cargo run --release -p neri-neural --example offline -- separate <模型目录> <输入.f32> <采样率> <人声> <伴奏> <输出.f32>
//! cargo run --release -p neri-neural --example offline -- align <模型目录> <输入.f32> <采样率> <歌词.json>
//! ```
//!
//! 输入是立体声 32 位浮点，可以用 `ffmpeg -i 歌曲 -ac 2 -f f32le 输入.f32` 转换

use neri_neural::align::{listen, AlignFiles, LyricLine, ReadableLyrics, SongAudio};
use neri_neural::assets::{vocal_model, VocalTier};
use neri_neural::karaoke::Karaoke;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

const CHANNELS: usize = 2;
/// 与声卡回调一次取的量相近
const CALLBACK_FRAMES: usize = 512;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments[..] {
        ["separate", models, input, rate, vocals, accompaniment, output] => {
            let gains = (number(vocals), number(accompaniment));
            let mixed = separate(
                Path::new(models),
                read_samples(input),
                number(rate) as u32,
                gains,
            );
            let bytes: Vec<u8> = mixed.iter().flat_map(|s| s.to_le_bytes()).collect();
            std::fs::write(output, bytes).expect("the output is writable");
        }
        ["align", models, input, rate, lyrics] => {
            align(
                Path::new(models),
                read_samples(input),
                number(rate) as u32,
                lyrics,
            );
        }
        _ => panic!("see the top of examples/offline.rs for the arguments"),
    }
}

fn number(text: &str) -> f32 {
    text.parse().expect("a number")
}

fn read_samples(path: &str) -> Vec<f32> {
    let bytes = std::fs::read(path).expect("the input is readable");
    bytes
        .chunks_exact(4)
        .map(|sample| f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]))
        .collect()
}

fn separate(models: &Path, song: Vec<f32>, rate: u32, gains: (f32, f32)) -> Vec<f32> {
    let karaoke = Karaoke::new_shared();
    let tier = match std::env::var("NERI_VOCAL_TIER").as_deref() {
        Ok("ultra") => VocalTier::Ultra,
        _ => VocalTier::Standard,
    };
    karaoke.set_gains(gains.0, gains.1);
    karaoke.configure(|setup| {
        setup.enabled = true;
        setup.tier = tier;
        setup.installed = vec![(tier, vocal_model(tier).file.path_in(models))];
    });
    let stream = karaoke.open_stream(rate, CHANNELS, CHANNELS);
    let mut feed = karaoke.feed(&stream);
    let mut mixer = karaoke.mixer(&stream);
    feed.engage(0, &[]);
    let total = song.len() / CHANNELS;
    let started = Instant::now();
    let (mut pushed, mut played) = (0, 0);
    let mut output = Vec::with_capacity(song.len());
    let mut block = Vec::new();
    while played < total {
        let count = feed.room().min(total - pushed);
        feed.push(&song[pushed * CHANNELS..(pushed + count) * CHANNELS]);
        pushed += count;
        if pushed == total {
            feed.finish();
        }
        let status = karaoke.status();
        assert_eq!(status.blocked, None, "the vocals cannot be separated");
        // 结尾不到一秒时要全部算完；留一帧的余地给换算成秒时的误差
        let left = (total - played).saturating_sub(1) as f32 / rate as f32;
        if feed.holds_start() || status.buffered_seconds < left.min(1.0) - 1e-3 {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        played += feed.take(&mut block, CALLBACK_FRAMES) / CHANNELS;
        mixer.process(&mut block, CHANNELS);
        output.extend_from_slice(&block);
    }
    let seconds = total as f32 / rate as f32;
    eprintln!(
        "{seconds:.1} s of music in {:.2} s, {:?}",
        started.elapsed().as_secs_f32(),
        karaoke.status()
    );
    output
}

struct Mono {
    song: Vec<f32>,
    rate: u32,
    at: usize,
}

impl SongAudio for Mono {
    fn sample_rate(&self) -> u32 {
        self.rate
    }

    fn expected_frames(&self) -> u64 {
        (self.song.len() / CHANNELS) as u64
    }

    fn read(&mut self, mono: &mut [f32]) -> Result<usize, String> {
        let left = &self.song[self.at..];
        let count = mono.len().min(left.len() / CHANNELS);
        for (sample, frame) in mono.iter_mut().zip(left.chunks_exact(CHANNELS)) {
            *sample = (frame[0] + frame[1]) / 2.0;
        }
        self.at += count * CHANNELS;
        Ok(count)
    }
}

fn align(models: &Path, song: Vec<f32>, rate: u32, lyrics: &str) {
    let files = AlignFiles::installed(models).expect("the alignment models are installed");
    let lyrics = std::fs::read(lyrics).expect("the lyrics are readable");
    let lines: Vec<LyricLine> = serde_json::from_slice(&lyrics).expect("lyric lines");
    let started = Instant::now();
    let lyrics = ReadableLyrics::new(&files, &lines).expect("the lyrics can be read aloud");
    let mut audio = Mono { song, rate, at: 0 };
    let heard = listen(
        &files,
        lyrics,
        &mut audio,
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .expect("heard");
    let listened = started.elapsed();
    let alignment = heard.align();
    eprintln!(
        "listened in {:.2} s, aligned in {:.3} s",
        listened.as_secs_f32(),
        (started.elapsed() - listened).as_secs_f32()
    );
    let Some(alignment) = alignment else {
        eprintln!("no alignment");
        return;
    };
    eprintln!(
        "{} of {} lines, usable: {}",
        alignment.trusted_lines(),
        alignment.total_lines(),
        alignment.usable()
    );
    for line in alignment.apply(&lines, 0) {
        let words: Vec<String> = line
            .words
            .iter()
            .map(|word| format!("{}@{:.2}", word.text.trim(), word.start_ms as f32 / 1_000.0))
            .collect();
        println!(
            "{:>7.2}  {}  {}",
            line.start_ms as f32 / 1_000.0,
            line.text,
            words.join(" ")
        );
    }
}
