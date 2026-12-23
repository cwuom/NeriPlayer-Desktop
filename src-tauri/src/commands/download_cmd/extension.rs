//! 下载文件的扩展名：先看内容，再看服务器登记的，最后才信 Content-Type

use std::path::Path;

/// 自建服务器上可能有的音频扩展名；不在这里的不采用，免得服务器让客户端存出别的类型的文件
const REGISTERED_EXTENSIONS: [&str; 28] = [
    "mp3", "mp2", "flac", "m4a", "m4b", "aac", "ogg", "oga", "opus", "wav", "w64", "aif", "aiff",
    "caf", "ape", "wv", "dsf", "dff", "mka", "webm", "wma", "ac3", "eac3", "ec3", "dts", "mpc",
    "tta", "tak",
];

/// `registered` 是自建服务器登记的原文件扩展名，内容认不出时用它
pub(super) fn audio_extension(path: &Path, registered: Option<&str>) -> Option<&'static str> {
    let registered = registered.and_then(|suffix| {
        REGISTERED_EXTENSIONS
            .into_iter()
            .find(|known| known.eq_ignore_ascii_case(suffix))
    });
    match detected_extension(path) {
        // 容器相同，文件头分不出来
        Some("webm") if registered == Some("mka") => registered,
        Some("m4a") if registered == Some("m4b") => registered,
        Some(detected) => Some(detected),
        None => registered,
    }
}

/// 按文件头认出下载下来的音频容器，返回对应扩展名；认不出返回 None
///
/// CDN 的 Content-Type 不可靠：网易云把 FLAC 标成 audio/mpeg，按它命名会把 FLAC 存成 .mp3。
fn detected_extension(path: &Path) -> Option<&'static str> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 64];
    let read = file.read(&mut head).ok()?;
    let mut head = &head[..read];
    let mut skipped = [0u8; 64];
    // ID3v2 标签后面才是真正的音频：MP3 常见，FLAC 前面偶尔也带
    if head.len() >= 10 && &head[..3] == b"ID3" {
        let size = head[6..10]
            .iter()
            .fold(0u64, |size, byte| (size << 7) | u64::from(byte & 0x7f));
        let footer = if head[5] & 0x10 != 0 { 10 } else { 0 };
        file.seek(SeekFrom::Start(10 + size + footer)).ok()?;
        let read = file.read(&mut skipped).ok()?;
        head = &skipped[..read];
        if head.len() >= 4 && &head[..4] == b"fLaC" {
            return Some("flac");
        }
        // HLS 抽出的 AAC 前面也带 ID3（时间戳）；ADTS 同步字也满足 MP3 的掩码，要先判
        if head.len() >= 2 && head[0] == 0xff && head[1] & 0xf6 == 0xf0 {
            return Some("aac");
        }
        return (head.len() >= 2 && head[0] == 0xff && head[1] & 0xe0 == 0xe0).then_some("mp3");
    }
    let starts = |magic: &[u8]| head.len() >= magic.len() && &head[..magic.len()] == magic;
    let at = |offset: usize, magic: &[u8]| {
        head.len() >= offset + magic.len() && &head[offset..offset + magic.len()] == magic
    };
    if starts(b"fLaC") {
        Some("flac")
    } else if at(4, b"ftyp") {
        Some("m4a")
    } else if starts(b"OggS") {
        Some(if head.windows(8).any(|window| window == b"OpusHead") {
            "opus"
        } else {
            "ogg"
        })
    } else if starts(b"RIFF") && at(8, b"WAVE") {
        Some("wav")
    } else if starts(b"FORM") && (at(8, b"AIFF") || at(8, b"AIFC")) {
        Some("aiff")
    } else if starts(&[0x1a, 0x45, 0xdf, 0xa3]) {
        Some("webm")
    } else if starts(b"MAC ") {
        Some("ape")
    } else if starts(b"wvpk") {
        Some("wv")
    } else if starts(b"DSD ") {
        Some("dsf")
    } else if starts(b"FRM8") {
        Some("dff")
    } else if head.len() >= 2 && head[0] == 0xff && head[1] & 0xf6 == 0xf0 {
        // ADTS（AAC）：12 位同步字、layer 固定为 0
        Some("aac")
    } else if head.len() >= 2 && head[0] == 0xff && head[1] & 0xe0 == 0xe0 {
        Some("mp3")
    } else {
        None
    }
}

pub(super) fn ext_from_content_type(content_type: &str) -> &'static str {
    if content_type.contains("mp4") || content_type.contains("m4a") || content_type.contains("aac")
    {
        "m4a"
    } else if content_type.contains("ogg") || content_type.contains("opus") {
        "ogg"
    } else if content_type.contains("webm") {
        "webm"
    } else if content_type.contains("flac") {
        "flac"
    } else if content_type.contains("wav") {
        "wav"
    } else {
        "mp3"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 回归：网易云把 FLAC 标成 audio/mpeg，按 Content-Type 命名会把 FLAC 存成 .mp3
    #[test]
    fn downloads_are_named_by_their_content_not_the_content_type() {
        let root = tempfile::tempdir().unwrap();
        let flac: &[u8] = include_bytes!(
            "../../../crates/neri-playback/src/fixtures/ffmpeg/flac-s16-stereo-0.5s.flac"
        );
        let mut tagged_flac = b"ID3\x04\x00\x00\x00\x00\x00\x0a".to_vec();
        tagged_flac.extend([0u8; 10]);
        tagged_flac.extend_from_slice(flac);
        let adts: &[u8] =
            include_bytes!("../../../crates/neri-playback/src/fixtures/hls-silence.aac");
        let mut tagged_adts = b"ID3\x04\x00\x00\x00\x00\x00\x0a".to_vec();
        tagged_adts.extend([0u8; 10]);
        tagged_adts.extend_from_slice(adts);
        let mut ogg_opus = b"OggS\x00\x02".to_vec();
        ogg_opus.extend([0u8; 22]);
        ogg_opus.extend_from_slice(b"OpusHead\x01\x02");
        let cases: [(&str, &[u8], Option<&str>); 10] = [
            ("flac", flac, Some("flac")),
            ("id3-flac", &tagged_flac, Some("flac")),
            ("id3-adts", &tagged_adts, Some("aac")),
            (
                "mp3",
                include_bytes!(
                    "../../../crates/neri-playback/src/fixtures/ffmpeg/mp3-stereo-1s.mp3"
                ),
                Some("mp3"),
            ),
            (
                "m4a",
                include_bytes!(
                    "../../../crates/neri-playback/src/fixtures/ffmpeg/aac-stereo-1s.m4a"
                ),
                Some("m4a"),
            ),
            (
                "webm",
                include_bytes!(
                    "../../../crates/neri-playback/src/fixtures/ffmpeg/opus-stereo-1s.webm"
                ),
                Some("webm"),
            ),
            (
                "wav",
                include_bytes!(
                    "../../../crates/neri-playback/src/fixtures/ffmpeg/pcm-s16-stereo-0.5s.wav"
                ),
                Some("wav"),
            ),
            ("adts", adts, Some("aac")),
            ("ogg-opus", &ogg_opus, Some("opus")),
            ("html", b"<html>Access denied</html>", None),
        ];
        for (name, bytes, expected) in cases {
            let path = root.path().join(format!("{name}.mp3.part"));
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(detected_extension(&path), expected, "{name}");
        }
    }

    /// 下载时保留的扩展名，加进本地音乐库时也要认得
    #[test]
    fn an_audiobook_kept_as_m4b_is_still_found_by_the_library() {
        for name in ["Book.m4b", "Book.M4B", "Song.m4a"] {
            assert!(neri_library::library::scanner::is_audio_path(Path::new(
                name
            )));
        }
    }

    #[test]
    fn original_files_keep_the_registered_extension_when_the_content_does_not_tell() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("song.part");
        let asf = b"\x30\x26\xb2\x75\x8e\x66\xcf\x11".as_slice();
        let matroska = b"\x1a\x45\xdf\xa3".as_slice();
        for (bytes, registered, expected) in [
            (asf, Some("wma"), Some("wma")),
            (b"caff\0\x01".as_slice(), Some("CAF"), Some("caf")),
            (b"\x7f\xfe\x80\x01".as_slice(), Some("dts"), Some("dts")),
            (matroska, Some("mka"), Some("mka")),
            (matroska, Some("webm"), Some("webm")),
            (b"\0\0\0\x1cftypM4B ".as_slice(), Some("m4b"), Some("m4b")),
            (b"\0\0\0\x1cftypM4A ".as_slice(), Some("mp3"), Some("m4a")),
            // 登记错了以内容为准
            (b"fLaC".as_slice(), Some("mp3"), Some("flac")),
            // 其他平台没有登记的扩展名；不是音频的一律不采用
            (asf, None, None),
            (asf, Some("exe"), None),
        ] {
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(
                audio_extension(&path, registered),
                expected,
                "{registered:?}"
            );
        }
    }
}
