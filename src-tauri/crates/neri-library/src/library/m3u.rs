//! M3U / M3U8 播放列表的读写（#101）。
//!
//! 老牌本地播放器（foobar2000、Winamp、MusicBee、VLC、Poweramp……）之间迁移歌单最常用的就是 M3U：
//! 一行一个文件路径，`#EXTINF` 行带时长和「歌手 - 标题」。这里只做纯文本解析与生成，
//! 读文件、查标签、建歌单在命令层完成；路径是否存在、解析到哪个真实文件由调用方传入的闭包判断，便于测试。

use std::path::{Component, Path, PathBuf, MAIN_SEPARATOR_STR};

/// 超过这个大小的文件不当作播放列表读（正常的万首歌单也只有几 MB）
pub const MAX_M3U_BYTES: u64 = 8 * 1024 * 1024;
/// 单个播放列表最多导入的条目数，和本地扫描的规模同量级
pub const MAX_M3U_ENTRIES: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum M3uLocation {
    File(PathBuf),
    /// 网络流或其它非文件地址，本地歌单放不下，导入时只计数
    Url(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M3uEntry {
    pub location: M3uLocation,
    pub title: Option<String>,
    pub duration_secs: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct M3uPlaylist {
    /// `#PLAYLIST:` 指定的名字
    pub name: Option<String>,
    pub entries: Vec<M3uEntry>,
    /// 超过 [`MAX_M3U_ENTRIES`] 没有读入的条目数，由界面告诉用户导入不完整
    pub omitted: usize,
}

impl M3uPlaylist {
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.entries
            .iter()
            .filter_map(|entry| match &entry.location {
                M3uLocation::File(path) => Some(path.as_path()),
                M3uLocation::Url(_) => None,
            })
    }
}

/// 解码并解析播放列表。
///
/// 带 BOM 或本身是合法 UTF-8 时直接用；否则是旧式 `.m3u` 的系统代码页，猜不出是哪一种
/// （GBK 能把大多数 Latin-1 文本也「解」成汉字），所以每种候选都解析一遍，
/// 选能找到最多本地文件的那个。
pub fn parse_m3u_bytes(
    bytes: &[u8],
    base_dir: &Path,
    exists: impl Fn(&Path) -> bool,
) -> M3uPlaylist {
    if let Some((encoding, bom_length)) = encoding_rs::Encoding::for_bom(bytes) {
        let (text, _) = encoding.decode_without_bom_handling(&bytes[bom_length..]);
        return parse_m3u_text(&text, base_dir);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return parse_m3u_text(text, base_dir);
    }
    let mut best: Option<(usize, M3uPlaylist)> = None;
    for encoding in [
        encoding_rs::GBK,
        encoding_rs::BIG5,
        encoding_rs::SHIFT_JIS,
        encoding_rs::WINDOWS_1252,
    ] {
        let (text, _, had_errors) = encoding.decode(bytes);
        if had_errors && encoding != encoding_rs::WINDOWS_1252 {
            continue;
        }
        let playlist = parse_m3u_text(&text, base_dir);
        let found = playlist.files().filter(|path| exists(path)).count();
        if best
            .as_ref()
            .is_none_or(|(best_found, _)| found > *best_found)
        {
            best = Some((found, playlist));
        }
    }
    best.map(|(_, playlist)| playlist).unwrap_or_default()
}

pub fn parse_m3u_text(text: &str, base_dir: &Path) -> M3uPlaylist {
    let mut playlist = M3uPlaylist::default();
    let mut pending_title = None;
    let mut pending_duration = None;
    for raw in text.lines() {
        let line = raw.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
        if line.is_empty() {
            continue;
        }
        if let Some(info) = strip_prefix_ignore_case(line, "#EXTINF:") {
            let (duration, title) = parse_extinf(info);
            pending_duration = duration;
            pending_title = title;
            continue;
        }
        if let Some(name) = strip_prefix_ignore_case(line, "#PLAYLIST:") {
            let name = name.trim();
            if !name.is_empty() {
                playlist.name = Some(name.to_string());
            }
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if playlist.entries.len() >= MAX_M3U_ENTRIES {
            playlist.omitted += 1;
            continue;
        }
        playlist.entries.push(M3uEntry {
            location: resolve_location(line, base_dir),
            title: pending_title.take(),
            duration_secs: pending_duration.take(),
        });
    }
    playlist
}

fn strip_prefix_ignore_case<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    line.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &line[prefix.len()..])
}

/// `#EXTINF:<时长>[ 属性...],<标题>`；属性值可以带引号，引号里的逗号不算分隔
fn parse_extinf(info: &str) -> (Option<i64>, Option<String>) {
    let mut in_quotes = false;
    let mut comma = None;
    for (index, character) in info.char_indices() {
        match character {
            '"' => in_quotes = !in_quotes,
            ',' if !in_quotes => {
                comma = Some(index);
                break;
            }
            _ => {}
        }
    }
    let (head, title) = match comma {
        Some(index) => (&info[..index], Some(info[index + 1..].trim())),
        None => (info, None),
    };
    let duration = head
        .split_whitespace()
        .next()
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value.round() as i64);
    (
        duration,
        title.filter(|title| !title.is_empty()).map(str::to_string),
    )
}

fn resolve_location(line: &str, base_dir: &Path) -> M3uLocation {
    if strip_prefix_ignore_case(line, "file://").is_some() {
        if let Some(path) = url::Url::parse(line)
            .ok()
            .and_then(|url| url.to_file_path().ok())
        {
            return M3uLocation::File(path);
        }
    }
    if has_url_scheme(line) {
        return M3uLocation::Url(line.to_string());
    }
    let path = native_separators(line);
    let path = Path::new(&path);
    // `..` 原样保留：它前面若是符号链接，字面上去掉会指向另一个文件，由 local_file_identity 结合文件系统处理
    M3uLocation::File(if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    })
}

/// 播放列表里的文件路径换成用作曲目 id 的路径（曲目 id 就是文件路径）
///
/// 没有 `..` 时只去掉 `.`。有 `..` 时，字面上去掉它们的结果才和扫描到的路径一致
/// （`lists/../a.flac` 与 `a.flac` 否则会被当成两首歌，导出时也会原样写出绕路的路径），
/// 但只有它和原路径在文件系统上是同一个文件时才能用：`..` 前面是符号链接时，
/// `/lists/link/../a.flac` 实际在链接目标的上一级，字面结果会变成另一首歌或找不到，这时用解析后的真实路径。
/// 原路径本身不存在时原样返回，导入时计为找不到。
pub fn local_file_identity(
    path: &Path,
    canonicalize: impl Fn(&Path) -> Option<PathBuf>,
) -> PathBuf {
    if !path
        .components()
        .any(|component| component == Component::ParentDir)
    {
        return path.components().collect();
    }
    let Some(real) = canonicalize(path) else {
        return path.to_path_buf();
    };
    let lexical = normalize_lexically(path);
    if canonicalize(&lexical).as_ref() == Some(&real) {
        lexical
    } else {
        PathBuf::from(super::local_index::strip_verbatim(&real))
    }
}

/// 只在字面上去掉 `.` 和 `..`，不访问文件系统、不展开符号链接
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match normalized.components().next_back() {
                Some(Component::Normal(_)) => {
                    normalized.pop();
                }
                // 根目录之上还是根目录
                Some(Component::RootDir | Component::Prefix(_)) => {}
                // 相对路径开头的 `..` 无处可退，原样保留
                _ => normalized.push(".."),
            },
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// `http://`、`rtsp://` 之类；Windows 盘符 `C:\` 只有一个字母，不算 scheme
fn has_url_scheme(line: &str) -> bool {
    line.split_once("://").is_some_and(|(scheme, _)| {
        scheme.len() > 1
            && scheme
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    })
}

/// Windows 上生成的歌单在 Linux / macOS 打开时，相对路径里是反斜杠
fn native_separators(line: &str) -> String {
    if cfg!(windows) || is_windows_absolute(line) {
        line.to_string()
    } else {
        line.replace('\\', "/")
    }
}

fn is_windows_absolute(line: &str) -> bool {
    let bytes = line.as_bytes();
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/'))
        || line.starts_with("\\\\")
}

pub struct M3uWriteEntry<'a> {
    pub path: &'a Path,
    pub duration_ms: u64,
    pub artist: &'a str,
    pub title: &'a str,
}

/// 生成 UTF-8 的扩展 M3U。歌曲在播放列表所在目录之下时写相对路径，整个文件夹搬走后仍然可用
pub fn write_m3u8(
    name: &str,
    entries: &[M3uWriteEntry<'_>],
    playlist_dir: Option<&Path>,
) -> String {
    let mut out = String::from("#EXTM3U\n");
    let name = single_line(name);
    if !name.is_empty() {
        out.push_str("#PLAYLIST:");
        out.push_str(&name);
        out.push('\n');
    }
    for entry in entries {
        let duration = if entry.duration_ms == 0 {
            -1
        } else {
            ((entry.duration_ms + 500) / 1000).min(i64::MAX as u64) as i64
        };
        let title = single_line(entry.title);
        let artist = single_line(entry.artist);
        let label = if artist.is_empty() {
            title
        } else {
            format!("{artist} - {title}")
        };
        out.push_str(&format!("#EXTINF:{duration},{label}\n"));
        out.push_str(&path_line(entry.path, playlist_dir));
        out.push('\n');
    }
    out
}

/// 歌曲路径写成播放列表里的一行，读回来必须还是同一个文件，所以不能像标题那样整理空白
fn path_line(path: &Path, playlist_dir: Option<&Path>) -> String {
    let relative = playlist_dir.and_then(|dir| path.strip_prefix(dir).ok());
    let line = relative.unwrap_or(path).to_string_lossy();
    // 文件名里的换行会把一行拆成两行；Windows 以外反斜杠是合法字符，读取时却当作目录分隔符。
    // 这两种只能写成百分号编码的 file:// 地址
    if line.contains(['\r', '\n']) || (cfg!(not(windows)) && line.contains('\\')) {
        if let Ok(url) = url::Url::from_file_path(path) {
            return url.into();
        }
    }
    // 读取时会去掉行首空白，`#` 开头的行是注释：` 01.flac`、`#41.flac` 前面加上 `./`
    if line.starts_with(|c: char| c == '#' || c == '\u{feff}' || c.is_whitespace()) {
        return format!(".{MAIN_SEPARATOR_STR}{line}");
    }
    line.into_owned()
}

fn single_line(value: &str) -> String {
    value
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from("C:\\Music\\Lists")
        } else {
            PathBuf::from("/music/lists")
        }
    }

    #[test]
    fn reads_extended_m3u_with_titles_durations_and_relative_paths() {
        let text = "\u{feff}#EXTM3U\n#PLAYLIST:Road trip\n#EXTINF:215,Artist - Song\n../a/song.flac\n\n#EXTINF:-1 tvg-name=\"x, y\",Radio\nhttps://radio.example/stream\nplain.mp3\n";
        let playlist = parse_m3u_text(text, &base());
        assert_eq!(playlist.name.as_deref(), Some("Road trip"));
        assert_eq!(playlist.entries.len(), 3);
        assert_eq!(
            playlist.entries[0].location,
            M3uLocation::File(base().join("..").join("a").join("song.flac")),
            "`..` is kept until the filesystem says where it leads"
        );
        assert_eq!(playlist.entries[0].title.as_deref(), Some("Artist - Song"));
        assert_eq!(playlist.entries[0].duration_secs, Some(215));
        assert_eq!(
            playlist.entries[1].location,
            M3uLocation::Url("https://radio.example/stream".into())
        );
        assert_eq!(
            playlist.entries[1].title.as_deref(),
            Some("Radio"),
            "commas inside quoted attributes are skipped"
        );
        assert_eq!(playlist.entries[1].duration_secs, None, "-1 means unknown");
        assert_eq!(
            playlist.entries[2].title, None,
            "a plain entry does not inherit the previous #EXTINF"
        );
    }

    #[test]
    fn normalizes_dot_segments_without_touching_the_disk() {
        let cases = [
            ("a/./b/../c.flac", "a/c.flac"),
            ("../../x.flac", "../../x.flac"),
            ("a/../../x.flac", "../x.flac"),
            ("/../x.flac", "/x.flac"),
            ("/m/lists/../a.flac", "/m/a.flac"),
        ];
        for (input, expected) in cases {
            assert_eq!(
                normalize_lexically(Path::new(input)),
                PathBuf::from(expected),
                "{input}"
            );
        }
    }

    /// 假的文件系统：`real` 里列出每个存在的路径解析到的真实文件
    fn fake_canonical<'a>(
        real: &'a [(&'a str, &'a str)],
    ) -> impl Fn(&Path) -> Option<PathBuf> + 'a {
        move |path| {
            real.iter()
                .find(|(from, _)| Path::new(from) == path)
                .map(|(_, to)| PathBuf::from(to))
        }
    }

    #[test]
    fn parent_segments_collapse_only_when_they_name_the_same_file() {
        // 普通目录：字面结果与扫描路径一致
        let plain = [
            ("/music/lists/../a/song.flac", "/music/a/song.flac"),
            ("/music/a/song.flac", "/music/a/song.flac"),
        ];
        assert_eq!(
            local_file_identity(
                Path::new("/music/lists/../a/song.flac"),
                fake_canonical(&plain)
            ),
            PathBuf::from("/music/a/song.flac")
        );
        // `link` 指向 /other/album：`..` 回到 /other，字面上的 /lists/song.flac 是另一首歌
        let symlinked = [
            ("/lists/link/../song.flac", "/other/song.flac"),
            ("/lists/song.flac", "/lists/song.flac"),
        ];
        assert_eq!(
            local_file_identity(
                Path::new("/lists/link/../song.flac"),
                fake_canonical(&symlinked)
            ),
            PathBuf::from("/other/song.flac")
        );
        // 字面结果不存在时同样用真实路径
        let only_real = [("/lists/link/../song.flac", "/other/song.flac")];
        assert_eq!(
            local_file_identity(
                Path::new("/lists/link/../song.flac"),
                fake_canonical(&only_real)
            ),
            PathBuf::from("/other/song.flac")
        );
        // 原路径不存在：不能换成碰巧存在的字面路径
        let lexical_only = [("/lists/song.flac", "/lists/song.flac")];
        assert_eq!(
            local_file_identity(
                Path::new("/lists/link/../song.flac"),
                fake_canonical(&lexical_only)
            ),
            PathBuf::from("/lists/link/../song.flac")
        );
        // 没有 `..`：不碰文件系统，只去掉 `.`
        assert_eq!(
            local_file_identity(Path::new("/music/./a/b.flac"), |_| panic!("no lookup")),
            PathBuf::from("/music/a/b.flac")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_before_a_parent_segment_keeps_its_target() {
        let root = std::env::temp_dir().join(format!("neri-m3u-symlink-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("other/album")).unwrap();
        std::fs::create_dir_all(root.join("lists")).unwrap();
        std::fs::write(root.join("other/song.flac"), b"real").unwrap();
        std::fs::write(root.join("lists/song.flac"), b"different").unwrap();
        std::os::unix::fs::symlink(root.join("other/album"), root.join("lists/link")).unwrap();
        let canonical = |path: &Path| std::fs::canonicalize(path).ok();
        let resolved = local_file_identity(&root.join("lists/link/../song.flac"), canonical);
        let result = std::fs::read(&resolved);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(result.unwrap(), b"real");
    }

    #[test]
    fn understands_absolute_paths_and_file_urls() {
        let (absolute, url) = if cfg!(windows) {
            ("D:\\Songs\\x.mp3", "file:///D:/Songs/%E6%AD%8C.mp3")
        } else {
            ("/srv/songs/x.mp3", "file:///srv/songs/%E6%AD%8C.mp3")
        };
        let playlist = parse_m3u_text(&format!("{absolute}\n{url}\n"), &base());
        assert_eq!(
            playlist.entries[0].location,
            M3uLocation::File(PathBuf::from(absolute))
        );
        let expected = if cfg!(windows) {
            PathBuf::from("D:\\Songs\\歌.mp3")
        } else {
            PathBuf::from("/srv/songs/歌.mp3")
        };
        assert_eq!(playlist.entries[1].location, M3uLocation::File(expected));
    }

    #[test]
    fn windows_relative_paths_open_on_other_systems() {
        let playlist = parse_m3u_text("Album\\01 Intro.flac\n", &base());
        let M3uLocation::File(path) = &playlist.entries[0].location else {
            panic!("expected a file")
        };
        assert!(path.ends_with(Path::new("Album").join("01 Intro.flac")));
        assert!(!has_url_scheme("C:\\Music\\a.mp3"));
        assert!(has_url_scheme("rtsp://example/live"));
    }

    #[test]
    fn picks_the_code_page_that_finds_the_files() {
        let gbk = encoding_rs::GBK
            .encode("周杰伦 - 稻香.mp3\n")
            .0
            .into_owned();
        assert!(std::str::from_utf8(&gbk).is_err());
        let wanted = base().join("周杰伦 - 稻香.mp3");
        let playlist = parse_m3u_bytes(&gbk, &base(), |path| path == wanted);
        assert_eq!(playlist.files().next(), Some(wanted.as_path()));

        let latin = encoding_rs::WINDOWS_1252
            .encode("Beyoncé - Halo.mp3\n")
            .0
            .into_owned();
        let wanted = base().join("Beyoncé - Halo.mp3");
        let playlist = parse_m3u_bytes(&latin, &base(), |path| path == wanted);
        assert_eq!(
            playlist.files().next(),
            Some(wanted.as_path()),
            "GBK would decode this too, but finds nothing"
        );
    }

    #[test]
    fn utf16_with_bom_is_decoded() {
        let mut bytes = vec![0xff, 0xfe];
        for unit in "#EXTM3U\n歌.flac\n".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        let playlist = parse_m3u_bytes(&bytes, &base(), |_| false);
        assert_eq!(
            playlist.entries[0].location,
            M3uLocation::File(base().join("歌.flac"))
        );
    }

    #[test]
    fn awkward_file_names_survive_an_export() {
        let dir = base();
        let mut names = vec![
            "#41.flac",
            " 01 Intro.flac",
            "\u{3000}前奏.flac",
            "a  b.flac",
        ];
        if cfg!(not(windows)) {
            names.extend(["two\nlines.flac", "back\\slash.flac", " 100% #1\r.flac"]);
        }
        let paths: Vec<PathBuf> = names.iter().map(|name| dir.join(name)).collect();
        let entries: Vec<_> = paths
            .iter()
            .map(|path| M3uWriteEntry {
                path,
                duration_ms: 1000,
                artist: "",
                title: "T",
            })
            .collect();
        for playlist_dir in [Some(dir.as_path()), None] {
            let back = parse_m3u_text(&write_m3u8("Mix", &entries, playlist_dir), &dir);
            let read: Vec<PathBuf> = back
                .files()
                .map(|path| local_file_identity(path, |_| None))
                .collect();
            assert_eq!(read, paths);
        }
    }

    #[test]
    fn caps_the_number_of_entries() {
        let playlist = parse_m3u_text(&"a.mp3\n".repeat(MAX_M3U_ENTRIES), &base());
        assert_eq!(
            (playlist.entries.len(), playlist.omitted),
            (MAX_M3U_ENTRIES, 0)
        );
        let text = "#EXTINF:1,T\na.mp3\n".repeat(MAX_M3U_ENTRIES + 5);
        let playlist = parse_m3u_text(&text, &base());
        assert_eq!(
            (playlist.entries.len(), playlist.omitted),
            (MAX_M3U_ENTRIES, 5),
            "entries past the cap are counted, not silently dropped"
        );
    }

    #[test]
    fn writes_extended_m3u8_that_reads_back() {
        let dir = base();
        let inside = dir.join("Album").join("01.flac");
        let hashed = dir.join("#41.flac");
        let outside = if cfg!(windows) {
            PathBuf::from("E:\\Other\\02.mp3")
        } else {
            PathBuf::from("/other/02.mp3")
        };
        let text = write_m3u8(
            "Mix\nTape",
            &[
                M3uWriteEntry {
                    path: &inside,
                    duration_ms: 214_600,
                    artist: "A",
                    title: "One",
                },
                M3uWriteEntry {
                    path: &outside,
                    duration_ms: 0,
                    artist: "",
                    title: "Two\r\nlines",
                },
                M3uWriteEntry {
                    path: &hashed,
                    duration_ms: 1000,
                    artist: "",
                    title: "Forty-one",
                },
            ],
            Some(&dir),
        );
        assert!(text.starts_with("#EXTM3U\n#PLAYLIST:Mix Tape\n#EXTINF:215,A - One\n"));
        assert!(text.contains("#EXTINF:-1,Two lines\n"));
        let back = parse_m3u_text(&text, &dir);
        assert_eq!(back.name.as_deref(), Some("Mix Tape"));
        assert_eq!(
            back.files().collect::<Vec<_>>(),
            vec![inside.as_path(), outside.as_path(), hashed.as_path()],
            "a file name starting with # is not read back as a comment"
        );
        assert!(text.contains(&format!(".{MAIN_SEPARATOR_STR}#41.flac\n")));
        assert!(
            !text.contains(&dir.to_string_lossy().to_string()),
            "songs under the playlist folder are written relative"
        );
    }
}
