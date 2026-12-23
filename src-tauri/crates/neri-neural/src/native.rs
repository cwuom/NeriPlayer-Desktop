//! `native/bridge.cpp` 的安全封装：长度都在这里核对过，C++ 一侧不再检查

use std::os::raw::c_int;
use std::ptr::NonNull;

#[repr(C)]
struct RawCodec {
    _opaque: [u8; 0],
}

#[repr(C)]
struct RawTable {
    _opaque: [u8; 0],
}

#[repr(C)]
struct RawSong {
    _opaque: [u8; 0],
}

extern "C" {
    fn neri_vocal_codec_create(fft: i32, hop: i32, bins: i32, frames: i32) -> *mut RawCodec;
    fn neri_vocal_codec_destroy(codec: *mut RawCodec);
    fn neri_vocal_codec_window_frames(codec: *const RawCodec) -> i32;
    fn neri_vocal_codec_spectrum_len(codec: *const RawCodec) -> usize;
    fn neri_vocal_codec_analyze(
        codec: *mut RawCodec,
        stereo: *const f32,
        gain: f32,
        spectrum: *mut f32,
    );
    fn neri_vocal_codec_synthesize(
        codec: *mut RawCodec,
        spectrum: *const f32,
        scale: f32,
        stereo: *mut f32,
    );

    fn neri_pronunciation_open(data: *const u8, size: usize) -> *mut RawTable;
    fn neri_pronunciation_close(table: *mut RawTable);
    fn neri_pronunciation_read(
        table: *const RawTable,
        text: *const u16,
        text_len: usize,
        unit_ends: *const i32,
        units: usize,
        language: i32,
        out: *mut i32,
        capacity: usize,
    ) -> i64;

    fn neri_song_create(sample_rate: i32) -> *mut RawSong;
    fn neri_song_destroy(song: *mut RawSong);
    fn neri_song_push(song: *mut RawSong, mono: *const f32, count: usize) -> c_int;
    fn neri_song_finish_audio(song: *mut RawSong, listeners: i32) -> i32;
    fn neri_song_read_window(song: *const RawSong, index: i32, out: *mut f32) -> c_int;
    fn neri_song_store_scores(
        song: *mut RawSong,
        listener: i32,
        index: i32,
        values: *const f32,
        symbols: i32,
        voiced: i32,
    ) -> c_int;
    fn neri_song_align(
        song: *const RawSong,
        symbols: *const i32,
        symbol_count: usize,
        unit_ends: *const i32,
        units: usize,
        line_ends: *const i32,
        lines: usize,
        asides: *const u8,
        line_starts: *const i32,
        line_start_count: usize,
        starts: *mut i32,
        ends: *mut i32,
        confidence: *mut f32,
        trusted: *mut u8,
    ) -> i32;
}

/// 频谱布局：模型训练时定下的，换采样率时按比例改 `fft` 与 `hop`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StftLayout {
    pub fft: u32,
    pub hop: u32,
    pub bins: u32,
    pub frames: u32,
}

/// 一个推理窗口的立体声 PCM 与模型频谱互转
pub(crate) struct WindowCodec {
    raw: NonNull<RawCodec>,
    window_frames: usize,
    spectrum_len: usize,
}

// SAFETY: 对象自带工作区，没有线程亲和性；写操作都要 &mut
unsafe impl Send for WindowCodec {}

impl WindowCodec {
    pub(crate) fn new(layout: StftLayout) -> Option<Self> {
        let [fft, hop, bins, frames] = [layout.fft, layout.hop, layout.bins, layout.frames]
            .map(|value| i32::try_from(value).unwrap_or(0));
        // SAFETY: 参数不合法时返回空指针
        let raw = NonNull::new(unsafe { neri_vocal_codec_create(fft, hop, bins, frames) })?;
        // SAFETY: raw 刚建好
        let (window_frames, spectrum_len) = unsafe {
            (
                neri_vocal_codec_window_frames(raw.as_ptr()),
                neri_vocal_codec_spectrum_len(raw.as_ptr()),
            )
        };
        Some(Self {
            raw,
            window_frames: usize::try_from(window_frames).unwrap_or(0),
            spectrum_len,
        })
    }

    #[cfg(test)]
    pub(crate) fn window_frames(&self) -> usize {
        self.window_frames
    }

    pub(crate) fn spectrum_len(&self) -> usize {
        self.spectrum_len
    }

    pub(crate) fn analyze(&mut self, stereo: &[f32], gain: f32, spectrum: &mut [f32]) {
        assert_eq!(stereo.len(), self.window_frames * 2);
        assert_eq!(spectrum.len(), self.spectrum_len);
        // SAFETY: 长度已核对
        unsafe {
            neri_vocal_codec_analyze(
                self.raw.as_ptr(),
                stereo.as_ptr(),
                gain,
                spectrum.as_mut_ptr(),
            )
        }
    }

    pub(crate) fn synthesize(&mut self, spectrum: &[f32], scale: f32, stereo: &mut [f32]) {
        assert_eq!(stereo.len(), self.window_frames * 2);
        assert_eq!(spectrum.len(), self.spectrum_len);
        // SAFETY: 长度已核对
        unsafe {
            neri_vocal_codec_synthesize(
                self.raw.as_ptr(),
                spectrum.as_ptr(),
                scale,
                stereo.as_mut_ptr(),
            )
        }
    }
}

impl Drop for WindowCodec {
    fn drop(&mut self) {
        // SAFETY: 只在这里释放一次
        unsafe { neri_vocal_codec_destroy(self.raw.as_ptr()) }
    }
}

/// 读音表：普通话、粤语、英语和日语。文件 4 MB，不用时整个释放
pub(crate) struct PronunciationTable {
    raw: NonNull<RawTable>,
    /// C++ 一侧直接读这块内存，必须比 raw 活得久
    _data: Box<[u8]>,
}

// SAFETY: 建好以后只读
unsafe impl Send for PronunciationTable {}

impl PronunciationTable {
    pub(crate) fn new(data: Vec<u8>) -> Option<Self> {
        let data = data.into_boxed_slice();
        // SAFETY: data 的堆地址不随 Self 移动，长度如实传入；内容损坏时返回空指针
        let raw = NonNull::new(unsafe { neri_pronunciation_open(data.as_ptr(), data.len()) })?;
        Some(Self { raw, _data: data })
    }

    /// 每个单位一组符号编号，读不出的是空的；`unit_ends` 递增，最后一个不超过 `text` 的长度
    pub(crate) fn read(&self, text: &[u16], unit_ends: &[i32], language: i32) -> Vec<Vec<i32>> {
        let ordered = unit_ends.windows(2).all(|pair| pair[0] <= pair[1]);
        let within = unit_ends
            .last()
            .is_none_or(|end| *end as usize <= text.len());
        if unit_ends.first().is_some_and(|end| *end < 0) || !ordered || !within {
            return Vec::new();
        }
        // 一个字的读音很少超过七个符号
        let mut flat = vec![0; unit_ends.len() * 8];
        let mut needed = self.read_into(text, unit_ends, language, &mut flat);
        if needed > flat.len() {
            flat.resize(needed, 0);
            needed = self.read_into(text, unit_ends, language, &mut flat);
        }
        flat.truncate(needed);
        split_units(&flat)
    }

    fn read_into(&self, text: &[u16], ends: &[i32], language: i32, out: &mut [i32]) -> usize {
        // SAFETY: 长度如实传入；写入不超过 capacity
        let needed = unsafe {
            neri_pronunciation_read(
                self.raw.as_ptr(),
                text.as_ptr(),
                text.len(),
                ends.as_ptr(),
                ends.len(),
                language,
                out.as_mut_ptr(),
                out.len(),
            )
        };
        usize::try_from(needed).unwrap_or(0)
    }
}

impl Drop for PronunciationTable {
    fn drop(&mut self) {
        // SAFETY: 只在这里释放一次，先于 _data
        unsafe { neri_pronunciation_close(self.raw.as_ptr()) }
    }
}

/// `flat` 依次是每个单位的符号个数和符号编号
fn split_units(flat: &[i32]) -> Vec<Vec<i32>> {
    let mut units = Vec::new();
    let mut rest = flat;
    while let Some((&count, tail)) = rest.split_first() {
        let count = usize::try_from(count).unwrap_or(0).min(tail.len());
        let (symbols, next) = tail.split_at(count);
        units.push(symbols.to_vec());
        rest = next;
    }
    units
}

pub(crate) const MEL_WINDOW_LEN: usize = 80 * 2_000;
pub(crate) const SCORE_FRAMES: usize = 1_000;
const NO_OFFSET: i32 = i32::MIN;
const FAILED: i32 = i32::MAX;

/// 交给对齐器的歌词：读音符号按顺序平铺，`unit_ends` 与 `line_ends` 是字和行的终点
pub(crate) struct SongLyrics<'a> {
    pub symbols: &'a [i32],
    pub unit_ends: &'a [i32],
    pub line_ends: &'a [i32],
    pub asides: &'a [bool],
    pub line_start_ms: &'a [i32],
}

pub(crate) struct SongTiming {
    pub start_ms: Vec<i32>,
    pub end_ms: Vec<i32>,
    pub confidence: Vec<f32>,
    pub trusted: Vec<bool>,
    pub offset_ms: Option<i32>,
}

/// 一首歌从声音到「每一刻在唱什么音」的全过程
pub(crate) struct SongSession {
    raw: NonNull<RawSong>,
}

// SAFETY: 没有线程亲和性；写操作都要 &mut
unsafe impl Send for SongSession {}

impl SongSession {
    pub(crate) fn new(sample_rate: u32) -> Option<Self> {
        let rate = i32::try_from(sample_rate).ok()?;
        // SAFETY: 采样率不支持时返回空指针
        NonNull::new(unsafe { neri_song_create(rate) }).map(|raw| Self { raw })
    }

    pub(crate) fn push(&mut self, mono: &[f32]) -> bool {
        // SAFETY: 长度如实传入
        unsafe { neri_song_push(self.raw.as_ptr(), mono.as_ptr(), mono.len()) != 0 }
    }

    /// 声音送完，返回每个模型要算几个窗口；0 表示没有声音
    pub(crate) fn finish_audio(&mut self, listeners: usize) -> usize {
        // SAFETY: listeners 至少一个
        let windows = unsafe { neri_song_finish_audio(self.raw.as_ptr(), listeners.max(1) as i32) };
        usize::try_from(windows).unwrap_or(0)
    }

    pub(crate) fn read_window(&self, index: usize, out: &mut [f32]) -> bool {
        assert_eq!(out.len(), MEL_WINDOW_LEN);
        // SAFETY: 长度已核对，编号越界时返回 0
        unsafe { neri_song_read_window(self.raw.as_ptr(), index as i32, out.as_mut_ptr()) != 0 }
    }

    /// 一个模型听完整首再换下一个；`voiced` 时每一刻的得分后面还有一个数，说的是有没有人在唱
    pub(crate) fn store_scores(
        &mut self,
        listener: usize,
        index: usize,
        values: &[f32],
        symbols: usize,
        voiced: bool,
    ) -> bool {
        assert_eq!(values.len(), SCORE_FRAMES * (symbols + usize::from(voiced)));
        // SAFETY: 长度已核对，顺序不对时返回 0
        unsafe {
            neri_song_store_scores(
                self.raw.as_ptr(),
                listener as i32,
                index as i32,
                values.as_ptr(),
                symbols as i32,
                i32::from(voiced),
            ) != 0
        }
    }

    /// 歌词比声音还长之类无法对齐的情况返回 None
    pub(crate) fn align(&self, lyrics: &SongLyrics<'_>) -> Option<SongTiming> {
        let units = lyrics.unit_ends.len();
        let lines = lyrics.line_ends.len();
        let timed_ok = lyrics.line_start_ms.is_empty() || lyrics.line_start_ms.len() == lines;
        if units == 0 || lines == 0 || lyrics.asides.len() != units || !timed_ok {
            return None;
        }
        let asides: Vec<u8> = lyrics.asides.iter().map(|aside| u8::from(*aside)).collect();
        let mut timing = SongTiming {
            start_ms: vec![-1; units],
            end_ms: vec![-1; units],
            confidence: vec![0.0; lines],
            trusted: Vec::new(),
            offset_ms: None,
        };
        let mut trusted = vec![0u8; lines];
        // SAFETY: 每个数组的长度如实传入，输出各有 units / lines 个位置；内容由 C++ 的 Lyrics::valid 核对
        let offset = unsafe {
            neri_song_align(
                self.raw.as_ptr(),
                lyrics.symbols.as_ptr(),
                lyrics.symbols.len(),
                lyrics.unit_ends.as_ptr(),
                units,
                lyrics.line_ends.as_ptr(),
                lines,
                asides.as_ptr(),
                lyrics.line_start_ms.as_ptr(),
                lyrics.line_start_ms.len(),
                timing.start_ms.as_mut_ptr(),
                timing.end_ms.as_mut_ptr(),
                timing.confidence.as_mut_ptr(),
                trusted.as_mut_ptr(),
            )
        };
        if offset == FAILED {
            return None;
        }
        timing.trusted = trusted.into_iter().map(|value| value != 0).collect();
        timing.offset_ms = (offset != NO_OFFSET).then_some(offset);
        Some(timing)
    }
}

impl Drop for SongSession {
    fn drop(&mut self) {
        // SAFETY: 只在这里释放一次
        unsafe { neri_song_destroy(self.raw.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" {
        fn neri_neural_run_vocalsep_tests() -> c_int;
        fn neri_neural_run_lyricalign_tests() -> c_int;
    }

    /// 与移动端同一份原生测试，含参考实现给出的频谱样本
    #[test]
    fn vocal_separation_host_tests_pass() {
        assert_eq!(unsafe { neri_neural_run_vocalsep_tests() }, 0);
    }

    #[test]
    fn lyric_alignment_host_tests_pass() {
        assert_eq!(unsafe { neri_neural_run_lyricalign_tests() }, 0);
    }

    #[test]
    fn invalid_layouts_and_tables_are_rejected() {
        assert!(WindowCodec::new(StftLayout {
            fft: 0,
            hop: 0,
            bins: 0,
            frames: 0
        })
        .is_none());
        assert!(PronunciationTable::new(vec![1, 2, 3]).is_none());
        assert!(SongSession::new(10).is_none());
    }

    #[test]
    fn units_are_split_by_their_counts() {
        assert_eq!(
            split_units(&[2, 7, 8, 0, 1, 9]),
            vec![vec![7, 8], vec![], vec![9]]
        );
        assert_eq!(split_units(&[3, 1]), vec![vec![1]]);
    }
}
