//! 歌词逐字对齐要听的声音：用播放同一套解码器把整首歌解一遍，混成单声道交给 `neri_neural`

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread;

use neri_neural::align::{listen, AlignError, AlignFiles, Alignment, LyricLine, SongAudio};

use crate::decoder::AudioDecoder;

struct DecodedSong {
    decoder: Box<dyn AudioDecoder>,
    channels: usize,
    rate: u32,
}

impl DecodedSong {
    fn open(path: &Path) -> Result<Self, String> {
        let decoder = crate::player::open_file_decoder(path)?;
        Ok(Self {
            channels: usize::from(decoder.channels()).max(1),
            rate: decoder.sample_rate(),
            decoder,
        })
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
            let Some((left, right)) = crate::insight::next_pair(&mut self.decoder, self.channels)
            else {
                break;
            };
            *sample = (left + right) * 0.5;
            count += 1;
        }
        Ok(count)
    }
}

/// 在独立线程上听完一个本地文件并与歌词对齐，结束后把结果交给 `done`；对不上时是 `Ok(None)`。
///
/// 删除或改写文件前会先停下它，与响度扫描相同；线程起不来时返回错误，`done` 不会被调用
pub fn spawn_file_alignment(
    path: &Path,
    files: AlignFiles,
    lines: Vec<LyricLine>,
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
            done(align_file(&source, &files, &lines, &stop, &mut progress));
        })
        .map_err(|error| error.to_string())?;
    crate::player::register_file_scan(&path.to_string_lossy(), cancel, handle);
    Ok(())
}

fn align_file(
    path: &Path,
    files: &AlignFiles,
    lines: &[LyricLine],
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Result<Option<Alignment>, AlignError> {
    let mut song = DecodedSong::open(path).map_err(|error| {
        log::warn!(target: "lyric-align", "song could not be opened: {error}");
        AlignError::Audio
    })?;
    let heard = listen(files, lines, &mut song, cancel, progress)?;
    Ok(heard.align().filter(Alignment::usable))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(path: &Path, channels: u16, frames: &[[i16; 2]]) {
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
        let mut song = DecodedSong::open(&path).unwrap();
        assert_eq!(song.sample_rate(), 8_000);
        assert_eq!(song.expected_frames(), 4_000);
        let mut mono = vec![0.0; 3_000];
        assert_eq!(song.read(&mut mono).unwrap(), 3_000);
        assert!(mono.iter().all(|sample| (sample - 0.125).abs() < 1e-3));
        assert_eq!(song.read(&mut mono).unwrap(), 1_000);
        assert_eq!(song.read(&mut mono).unwrap(), 0);
    }

    #[test]
    fn an_unreadable_song_is_reported() {
        assert!(DecodedSong::open(Path::new("/nowhere/song.flac")).is_err());
    }
}
