//! 歌词逐字对齐要听的声音：用播放同一套解码器把整首歌解一遍，混成单声道交给 `neri_neural`

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;

use neri_neural::align::{
    listen, same_length, AlignError, AlignFiles, Alignment, ReadableLyrics, SongAudio,
};

use crate::decoder::AudioDecoder;
use crate::insight::next_pair;
use crate::player::Downmix;

struct DecodedSong {
    decoder: Box<dyn AudioDecoder>,
    channels: usize,
    /// 多声道时用；人声多半在中置，不能只取前两个声道
    downmix: Option<Downmix>,
    /// 多声道的一帧
    frame: Vec<f32>,
    rate: u32,
    frames: u64,
    expected_ms: u64,
}

impl DecodedSong {
    fn open(path: &Path, expected_ms: u64) -> Result<Self, String> {
        Ok(Self::new(
            crate::player::open_file_decoder(path)?,
            expected_ms,
        ))
    }

    fn new(decoder: Box<dyn AudioDecoder>, expected_ms: u64) -> Self {
        let channels = usize::from(decoder.channels()).max(1);
        Self {
            channels,
            downmix: Downmix::new(channels, 1),
            frame: vec![0.0; channels],
            rate: decoder.sample_rate(),
            decoder,
            frames: 0,
            expected_ms,
        }
    }

    fn next_sample(&mut self) -> Option<f32> {
        let Some(downmix) = &self.downmix else {
            return next_pair(&mut self.decoder, self.channels)
                .map(|(left, right)| (left + right) * 0.5);
        };
        for sample in &mut self.frame {
            *sample = self.decoder.next()?;
        }
        Some(downmix.sample(&self.frame, 0))
    }
}

impl SongAudio for DecodedSong {
    fn sample_rate(&self) -> u32 {
        self.rate
    }

    fn expected_frames(&self) -> u64 {
        self.decoder.total_duration().map_or(0, |duration| {
            (duration.as_secs_f64() * f64::from(self.rate)) as u64
        })
    }

    fn read(&mut self, mono: &mut [f32]) -> Result<usize, String> {
        let mut count = 0;
        for sample in mono.iter_mut() {
            let Some(next) = self.next_sample() else {
                break;
            };
            *sample = next;
            count += 1;
        }
        self.frames += count as u64;
        let heard_ms = self.frames * 1_000 / u64::from(self.rate.max(1));
        if count == 0 && !same_length(heard_ms, self.expected_ms) {
            return Err(format!(
                "{heard_ms} ms long instead of {} ms",
                self.expected_ms
            ));
        }
        Ok(count)
    }
}

/// 在独立线程上听完一个本地文件并与歌词对齐，结束后把结果交给 `done`；对不上时是 `Ok(None)`。
///
/// `expected_ms` 不为 0 时，长度对不上的文件按读不了处理：那不是同一段录音，或者没有下完。
/// 删除或改写文件前会先停下它，与响度扫描相同；线程起不来时返回错误，`done` 不会被调用
pub fn spawn_file_alignment(
    path: &Path,
    expected_ms: u64,
    files: AlignFiles,
    lyrics: ReadableLyrics,
    cancel: Arc<AtomicBool>,
    mut progress: impl FnMut(f32) + Send + 'static,
    done: impl FnOnce(Result<Option<Alignment>, AlignError>) + Send + 'static,
) -> Result<(), String> {
    let source = path.to_path_buf();
    let stop = Arc::clone(&cancel);
    let handle = thread::Builder::new()
        .name("lyric-alignment".into())
        .spawn(move || {
            neri_neural::priority::lower_current_thread();
            // 整首只要一两秒的计算，放到能效核心上要慢两三倍，也省不了多少电
            neri_neural::priority::prefer_efficiency(false);
            let song = DecodedSong::open(&source, expected_ms);
            done(align_song(song, &files, lyrics, &stop, &mut progress));
        })
        .map_err(|error| error.to_string())?;
    crate::player::register_file_scan(&path.to_string_lossy(), cancel, handle);
    Ok(())
}

fn align_song(
    song: Result<DecodedSong, String>,
    files: &AlignFiles,
    lyrics: ReadableLyrics,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Result<Option<Alignment>, AlignError> {
    let mut song = song.map_err(|error| {
        log::warn!(target: "lyric-align", "song could not be opened: {error}");
        AlignError::Audio
    })?;
    let heard = listen(files, lyrics, &mut song, cancel, progress)?;
    Ok(heard.align().filter(Alignment::usable))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav<const N: usize>(path: &Path, channels: u16, frames: &[[i16; N]]) {
        let block = channels * 2;
        let data = frames.len() as u32 * u32::from(block);
        let mut bytes = Vec::new();
        bytes.extend(b"RIFF");
        bytes.extend((36 + data).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(channels.to_le_bytes());
        bytes.extend(8_000u32.to_le_bytes());
        bytes.extend((8_000 * u32::from(block)).to_le_bytes());
        bytes.extend(block.to_le_bytes());
        bytes.extend(16u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(data.to_le_bytes());
        for frame in frames {
            for sample in frame.iter().take(usize::from(channels)) {
                bytes.extend(sample.to_le_bytes());
            }
        }
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn a_song_is_read_once_as_mono() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("song.wav");
        wav(&path, 2, &[[8_192, 0]; 4_000]);
        let mut song = DecodedSong::open(&path, 500).unwrap();
        assert_eq!(song.sample_rate(), 8_000);
        assert_eq!(song.expected_frames(), 4_000);
        let mut mono = vec![0.0; 3_000];
        assert_eq!(song.read(&mut mono).unwrap(), 3_000);
        assert!(mono.iter().all(|sample| (sample - 0.125).abs() < 1e-3));
        assert_eq!(song.read(&mut mono).unwrap(), 1_000);
        assert_eq!(song.read(&mut mono).unwrap(), 0);
    }

    #[test]
    fn a_voice_in_the_center_channel_is_heard() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("song.wav");
        wav(&path, 6, &[[0, 0, 16_384, 0, 0, 0]; 4_000]);
        let mut song = DecodedSong::open(&path, 500).unwrap();
        let mut mono = vec![0.0; 5_000];
        assert_eq!(song.read(&mut mono).unwrap(), 4_000);
        assert!(mono[..4_000].iter().all(|sample| *sample > 0.1));
    }

    #[test]
    fn an_unreadable_song_is_reported() {
        assert!(DecodedSong::open(Path::new("/nowhere/song.flac"), 0).is_err());
    }

    #[test]
    fn a_file_of_another_length_is_another_recording() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("song.wav");
        wav(&path, 1, &[[0, 0]; 4_000]);
        let read_to_end = |expected_ms| {
            let mut song = DecodedSong::open(&path, expected_ms).unwrap();
            let mut mono = vec![0.0; 3_000];
            while song.read(&mut mono)? > 0 {}
            Ok::<_, String>(())
        };
        assert!(read_to_end(0).is_ok());
        assert!(read_to_end(2_400).is_ok());
        assert!(read_to_end(2_600).is_err());
    }
}
