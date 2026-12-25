//! 包里的路径怎么写：一律从包的根目录算起，用 `/` 分隔，开头没有斜杠。
//! 这些文件从不按自己的路径写到磁盘上，路径只是名字

/// 清单写在它开头的注释里，应用从它开始执行
pub const ENTRY: &str = "mod.js";
/// 翻译放在这里，每种语言一个文件，例如 `i18n/zh.json`
pub(crate) const WORDS: &str = "i18n/";
const MAX_CHARS: usize = 160;
const MAX_DEPTH: usize = 8;

/// 能用 import 引用的种类。js 之外的得到的是内容本身
pub(crate) const IMPORTABLE: [&str; 8] =
    ["js", "json", "agsl", "glsl", "svg", "html", "css", "txt"];
const MATERIAL: [&str; 21] = [
    "png", "jpg", "jpeg", "webp", "gif", "avif", "mp3", "ogg", "opus", "m4a", "aac", "wav", "flac",
    "ttf", "otf", "md", "csv", "lrc", "xml", "bin", "dat",
];
/// 电脑上的工具顺手放进来的，不值得告诉谁
const CLUTTER: [&str; 4] = ["__macosx", "node_modules", "thumbs.db", "desktop.ini"];
const EDITOR_FILES: [&str; 3] = ["jsconfig.json", "package.json", "package-lock.json"];

pub(crate) fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default()
}

pub(crate) fn is_script(path: &str) -> bool {
    extension(path) == "js"
}

pub(crate) fn is_importable(path: &str) -> bool {
    IMPORTABLE.contains(&extension(path).as_str())
}

/// 装得进来的种类。其余的留在外面，写进日志，不影响安装
pub(crate) fn is_known(path: &str) -> bool {
    let extension = extension(path);
    IMPORTABLE.contains(&extension.as_str()) || MATERIAL.contains(&extension.as_str())
}

pub(crate) fn is_clutter(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let hidden = |segment: &str| {
        let mut chars = segment.chars();
        chars.next() == Some('.') && chars.next().is_some_and(|next| next != '.')
    };
    path.split('/').any(|segment| {
        let lower = segment.to_ascii_lowercase();
        hidden(segment) || CLUTTER.iter().any(|known| lower.starts_with(known))
    }) || path.to_ascii_lowercase().ends_with(".d.ts")
        || EDITOR_FILES.contains(&name)
}

/// 脚本里写的路径，开头的 `./` 和 `/` 都可以不写
pub(crate) fn clean(path: &str) -> &str {
    let mut rest = path;
    while let Some(next) = rest.strip_prefix("./").or_else(|| rest.strip_prefix('/')) {
        rest = next;
    }
    rest
}

/// 路径哪里不对，没有问题时为空。文字写给开发者看
pub(crate) fn problem_of(path: &str) -> Option<String> {
    let segments: Vec<&str> = path.split('/').collect();
    let chars = path.chars().count();
    let reserved = |unit: char| unit < ' ' || "\\:*?\"<>|\u{7f}".contains(unit);
    if chars == 0 || chars > MAX_CHARS {
        return Some(format!("a path has 1 to {MAX_CHARS} characters"));
    }
    if segments.len() > MAX_DEPTH {
        return Some(format!("at most {MAX_DEPTH} folders deep"));
    }
    if segments.iter().any(|name| matches!(*name, "" | "." | "..")) {
        return Some("no empty folders, . or ..".into());
    }
    if path.contains(reserved) {
        return Some("no \\ : * ? \" < > |".into());
    }
    if segments
        .iter()
        .any(|name| name.trim() != *name || name.ends_with('.'))
    {
        return Some("no spaces at the ends of a name and no dot at the end".into());
    }
    if is_script(path) && !segments.iter().all(|name| is_plain(name)) {
        return Some("only letters, digits, _ . - in the path of a script".into());
    }
    None
}

/// 脚本的路径会出现在报错和引用里，只用这几种字符，两头才认得出彼此
fn is_plain(name: &str) -> bool {
    let letter = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    name.bytes().next().is_some_and(letter)
        && name
            .bytes()
            .all(|byte| letter(byte) || byte == b'.' || byte == b'-')
}
