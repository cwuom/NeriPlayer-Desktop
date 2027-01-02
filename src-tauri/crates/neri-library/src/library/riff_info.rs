//! 读取 RIFF INFO 标签不是 UTF-8 的 WAV。
//!
//! RIFF INFO 没有规定编码，旧工具直接写系统代码页（Shift-JIS、GBK 等），lofty 只认 UTF-8，
//! 一个值解不出来就让整个文件读失败。这里自己解出 INFO，再让 lofty 跳过它读时长、ID3v2 和封面
use encoding_rs::Encoding;
use lofty::error::Result;
use lofty::file::{FileType, TaggedFile, TaggedFileExt};
use lofty::iff::wav::RiffInfoList;
use lofty::probe::Probe;
use lofty::tag::{Tag, TagExt};
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use unicode_normalization::UnicodeNormalization;

const CHUNK_HEADER_LEN: usize = 8;
/// INFO 只放几条短文本，长度字段损坏时不能跟着读进整个文件
const MAX_INFO_BYTES: u64 = 1024 * 1024;
/// Windows-1252 能解开任何字节，别的代码页至少一半是常用字才排在它前面
const WINDOWS_1252_SCORE: usize = 500;

/// 文件不是 WAV 或没有 INFO 块时返回 `None`，由调用方报原来的错误
pub(super) fn read_wav_with_legacy_info(path: &Path) -> Result<Option<TaggedFile>> {
    let mut file = BufReader::new(File::open(path)?);
    let lists = find_info_lists(&mut file)?;
    if lists.is_empty() {
        return Ok(None);
    }
    file.rewind()?;
    let reader = HiddenChunks {
        inner: file,
        offsets: lists.iter().map(|list| list.offset).collect(),
    };
    let mut tagged = Probe::with_file_type(reader, FileType::Wav).read()?;
    let info = Tag::from(decode_info(&lists, path));
    if !info.is_empty() {
        tagged.insert_tag(info);
    }
    Ok(Some(tagged))
}

struct InfoList {
    /// `LIST` 标识在文件里的位置
    offset: u64,
    items: Vec<u8>,
}

fn find_info_lists(file: &mut BufReader<File>) -> io::Result<Vec<InfoList>> {
    let mut lists = Vec::new();
    let mut form = [0; 12];
    file.read_exact(&mut form)?;
    if &form[..4] != b"RIFF" || &form[8..] != b"WAVE" {
        return Ok(lists);
    }
    let mut offset = form.len() as u64;
    let mut header = [0; CHUNK_HEADER_LEN];
    loop {
        match file.read_exact(&mut header) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(lists),
            Err(error) => return Err(error),
        }
        let size = u64::from(chunk_size(&header));
        let mut body = Vec::new();
        if header.starts_with(b"LIST") {
            file.by_ref()
                .take(size.min(MAX_INFO_BYTES))
                .read_to_end(&mut body)?;
            if let Some(items) = body.strip_prefix(b"INFO") {
                lists.push(InfoList {
                    offset,
                    items: items.to_vec(),
                });
            }
        }
        let padded = size + size % 2;
        file.seek_relative((padded - body.len() as u64) as i64)?;
        offset += CHUNK_HEADER_LEN as u64 + padded;
    }
}

fn chunk_size(header: &[u8; CHUNK_HEADER_LEN]) -> u32 {
    let [.., a, b, c, d] = *header;
    u32::from_le_bytes([a, b, c, d])
}

/// 拆出各项的标识和去掉结尾 NUL 的值；遇到长度越界的项就停下，保留前面读到的
fn info_items(mut body: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut items = Vec::new();
    while let Some((header, rest)) = body.split_first_chunk::<CHUNK_HEADER_LEN>() {
        let size = chunk_size(header) as usize;
        let Some(value) = rest.get(..size) else {
            break;
        };
        let value = value.split(|byte| *byte == 0).next().unwrap_or_default();
        if !value.is_empty() {
            items.push((&body[..4], value));
        }
        body = rest.get(size + size % 2..).unwrap_or_default();
    }
    items
}

fn decode_info(lists: &[InfoList], path: &Path) -> RiffInfoList {
    let items: Vec<_> = lists
        .iter()
        .flat_map(|list| info_items(&list.items))
        .collect();
    // 同一个文件的标签由同一个工具写入，合在一起判断比单看一个短歌名可靠
    let legacy = items
        .iter()
        .map(|(_, value)| *value)
        .filter(|value| std::str::from_utf8(value).is_err())
        .collect::<Vec<_>>()
        .join(&b'\n');
    let encoding = guess_encoding(&legacy, path);
    let mut info = RiffInfoList::new();
    for (key, value) in items {
        let value = match std::str::from_utf8(value) {
            Ok(text) => text.to_string(),
            Err(_) => encoding.decode_without_bom_handling(value).0.into_owned(),
        };
        // 不合规的标识由 insert 忽略
        info.insert(String::from_utf8_lossy(key).into_owned(), value);
    }
    info
}

/// 几种代码页常常都能解开同一段字节。歌名、歌手和专辑多半也写在路径里，先看哪种解出来的字
/// 在路径里出现得最多，再看哪种解出来的常用字比例最高
fn guess_encoding(bytes: &[u8], path: &Path) -> &'static Encoding {
    // macOS 的路径可能把假名的浊点拆成单独的字符
    let path_chars: HashSet<char> = path
        .to_string_lossy()
        .nfc()
        .filter(|c| !c.is_ascii())
        .collect();
    let path_hits = |text: &str| text.chars().filter(|c| path_chars.contains(c)).count();

    let (latin, _) = encoding_rs::WINDOWS_1252.decode_without_bom_handling(bytes);
    let mut best = encoding_rs::WINDOWS_1252;
    let mut best_score = (path_hits(&latin), WINDOWS_1252_SCORE);
    for encoding in [encoding_rs::GBK, encoding_rs::BIG5, encoding_rs::SHIFT_JIS] {
        let Some(text) = encoding.decode_without_bom_handling_and_without_replacement(bytes) else {
            continue;
        };
        let score = (path_hits(&text), common_char_permille(encoding, &text));
        if score > best_score {
            best = encoding;
            best_score = score;
        }
    }
    best
}

/// 非 ASCII 字符里常用字的千分比：各代码页都把常用汉字和假名集中放在固定的首字节区间
fn common_char_permille(encoding: &'static Encoding, text: &str) -> usize {
    let mut total = 0;
    let mut common = 0;
    for c in text.chars().filter(|c| !c.is_ascii()) {
        total += 1;
        let mut buffer = [0; 4];
        let (bytes, _, _) = encoding.encode(c.encode_utf8(&mut buffer));
        let &[lead, trail] = bytes.as_ref() else {
            continue;
        };
        let is_common = if encoding == encoding_rs::GBK {
            matches!(lead, 0xA1..=0xA5 | 0xB0..=0xD7) && trail >= 0xA1
        } else if encoding == encoding_rs::BIG5 {
            matches!(lead, 0xA1..=0xC6)
        } else {
            matches!(lead, 0x81..=0x83 | 0x88..=0x97)
        };
        common += usize::from(is_common);
    }
    common * 1000 / total.max(1)
}

/// 把指定位置的块标识读成 `JUNK`，解析器会按长度跳过这些块；不用把整个文件读进内存
struct HiddenChunks {
    inner: BufReader<File>,
    offsets: Vec<u64>,
}

impl Read for HiddenChunks {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let start = self.inner.stream_position()?;
        let read = self.inner.read(buffer)?;
        for offset in &self.offsets {
            for (position, byte) in (*offset..).zip(b"JUNK") {
                let index = position
                    .checked_sub(start)
                    .and_then(|index| usize::try_from(index).ok());
                if let Some(target) = index.and_then(|index| buffer[..read].get_mut(index)) {
                    *target = *byte;
                }
            }
        }
        Ok(read)
    }
}

impl Seek for HiddenChunks {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.inner.seek(position)
    }
}

#[cfg(test)]
mod tests {
    use crate::library::scanner::scan_directory;
    use encoding_rs::{Encoding, BIG5, GBK, SHIFT_JIS, WINDOWS_1252};
    use lofty::prelude::*;
    use lofty::tag::{Tag, TagType};
    use neri_model::TrackInfo;
    use std::path::Path;

    const WAV: &[u8] =
        include_bytes!("../../../neri-playback/src/fixtures/ffmpeg/pcm-s16-stereo-0.5s.wav");

    fn encode(encoding: &'static Encoding, text: &str) -> Vec<u8> {
        let (bytes, _, had_errors) = encoding.encode(text);
        assert!(!had_errors, "{text}");
        bytes.into_owned()
    }

    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut chunk = id.to_vec();
        chunk.extend((body.len() as u32).to_le_bytes());
        chunk.extend(body);
        if body.len() % 2 == 1 {
            chunk.push(0);
        }
        chunk
    }

    fn info_list(items: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut body = b"INFO".to_vec();
        for (id, value) in items {
            body.extend(chunk(id, &[value, &[0][..]].concat()));
        }
        chunk(b"LIST", &body)
    }

    fn write_wav(path: &Path, before_audio: &[u8], after_audio: &[u8]) {
        let mut bytes = [&WAV[..12], before_audio, &WAV[12..], after_audio].concat();
        let size = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn scan_one(root: &Path) -> TrackInfo {
        let mut result = scan_directory(root.to_str().unwrap(), None).unwrap();
        let reasons: Vec<_> = result.skipped.iter().map(|s| &s.reason).collect();
        assert!(reasons.is_empty(), "{reasons:?}");
        assert_eq!(result.tracks.len(), 1);
        let track = result.tracks.remove(0);
        assert!(
            (450..=550).contains(&track.duration_ms),
            "{}",
            track.duration_ms
        );
        track
    }

    /// 回归：标签不是 UTF-8 的 WAV 整首被跳过，报 "Wav: Failed to read RIFF INFO item value"
    #[test]
    fn wav_tags_in_a_legacy_code_page_are_read() {
        for (encoding, file, title, artist, album) in [
            (
                SHIFT_JIS,
                "ゲーム「AIR」Original Sound Track/1.04.夏影.wav",
                "夏影",
                "折戸伸治",
                "ゲーム「AIR」Original Sound Track",
            ),
            // 文件名里没有线索时只能看哪种代码页解出来的是常用字
            (SHIFT_JIS, "04.wav", "夏影", "折戸伸治", "鳥の詩"),
            (GBK, "05.wav", "夏影", "周杰伦", "七里香"),
            (BIG5, "06.wav", "夜曲", "周杰倫", "葉惠美"),
            (
                WINDOWS_1252,
                "07.wav",
                "Jóga",
                "Björk",
                "Début für Motörhead",
            ),
        ] {
            let values = [title, artist, album].map(|text| encode(encoding, text));
            let list = info_list(&[
                (b"INAM", &values[0]),
                (b"IART", &values[1]),
                (b"IPRD", &values[2]),
            ]);
            // INFO 块写在音频前面和后面的工具都有
            for (before, after) in [(&list[..], &[][..]), (&[][..], &list[..])] {
                let root = tempfile::tempdir().unwrap();
                write_wav(&root.path().join(file), before, after);
                let track = scan_one(root.path());
                assert_eq!(
                    (&*track.title, &*track.artist, &*track.album),
                    (title, artist, album),
                    "{} {file}",
                    encoding.name()
                );
            }
        }
    }

    #[test]
    fn a_path_naming_the_song_settles_an_ambiguous_code_page() {
        // 这几个字节按 GBK 是常用字「北炒」，按 Shift-JIS 是半角片假名
        let title = encode(SHIFT_JIS, "ｱｲｳｴ");
        let root = tempfile::tempdir().unwrap();
        let list = info_list(&[(b"INAM", &title)]);
        write_wav(&root.path().join("01 ｱｲｳｴ.wav"), &list, &[]);
        assert_eq!(scan_one(root.path()).title, "ｱｲｳｴ");
    }

    #[test]
    fn utf8_values_survive_next_to_legacy_ones() {
        let artist = encode(SHIFT_JIS, "折戸伸治");
        let list = info_list(&[(b"INAM", "夏影".as_bytes()), (b"IART", &artist)]);
        let root = tempfile::tempdir().unwrap();
        write_wav(&root.path().join("04.wav"), &list, &[]);
        let track = scan_one(root.path());
        assert_eq!((&*track.title, &*track.artist), ("夏影", "折戸伸治"));
    }

    #[test]
    fn id3v2_tags_win_over_a_broken_info_list() {
        let root = tempfile::tempdir().unwrap();
        let audio = root.path().join("04.wav");
        write_wav(&audio, &[], &[]);
        let mut tag = Tag::new(TagType::Id3v2);
        tag.set_title("夏影".into());
        tag.save_to_path(&audio, lofty::config::WriteOptions::default())
            .unwrap();
        let tagged = std::fs::read(&audio).unwrap();
        let list = info_list(&[(b"INAM", &encode(GBK, "别的歌名"))]);
        let mut bytes = [&tagged[..12], &list, &tagged[12..]].concat();
        let size = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        std::fs::write(&audio, bytes).unwrap();
        assert_eq!(scan_one(root.path()).title, "夏影");
    }

    #[test]
    fn a_malformed_info_list_still_lists_the_song() {
        let mut oversized = b"INFOINAM".to_vec();
        oversized.extend(u32::MAX.to_le_bytes());
        oversized.extend(b"abcd");
        for list in [
            info_list(&[(b"INAM", b"Song"), (b"bad!", b"x")]),
            chunk(b"LIST", &oversized),
            chunk(b"LIST", b"INFOINAM"),
        ] {
            let root = tempfile::tempdir().unwrap();
            write_wav(&root.path().join("Song.wav"), &list, &[]);
            assert_eq!(scan_one(root.path()).title, "Song");
        }
    }
}
