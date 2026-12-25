//! 读脚本开头的注释块。写了 `@neri` 的按 NeriPlayer 模组解析，否则按洛雪自定义源解析。
//! 清单和代码在同一个文件里，用户核对过的权限不会和实际运行的代码分家

use serde_json::Value;

use super::{
    mod_languages, ManifestError, ManifestProblem, ModKind, ModManifest, ModSetting,
    ModSettingType, NetworkRule, Permission, ANY_HOST,
};
use crate::pack::{sha256_hex, Words};

pub const API_LEVEL: u32 = 1;
pub const MAX_SCRIPT_CHARS: usize = 2 * 1024 * 1024;
const MAX_ID_CHARS: usize = 64;
const MAX_FIELD_CHARS: usize = 256;
const MAX_LX_NAME_CHARS: usize = 24;
const MAX_ICON_CHARS: usize = 4096;
const MAX_SETTINGS: usize = 64;
const MAX_SETTING_KEY_CHARS: usize = 64;
/// 应用自己记东西的文件和各个模组的目录放在一起，名字不能撞上
const OWN_FILES: [&str; 4] = [
    "index.json",
    "index.broken.json",
    "effects.json",
    "tasks.json",
];
const TRANSLATED: [&str; 4] = ["name", "description", "author", "homepage"];

type Tags = Vec<(String, String)>;

fn error(problem: ManifestProblem, detail: impl Into<String>) -> ManifestError {
    ManifestError::new(problem, detail)
}

/// 至少两段，用点分开，每段是小写字母、数字、`_` 和 `-`
pub fn is_valid_id(id: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    let segments: Vec<&str> = id.split('.').collect();
    id.len() <= MAX_ID_CHARS
        && segments.len() >= 2
        && id.bytes().next().is_some_and(plain)
        && segments.iter().all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|byte| plain(byte) || byte == b'_' || byte == b'-')
        })
        && !OWN_FILES.contains(&id)
}

/// `language` 是界面语言标签，`@name:en` 这类带语言的标签优先于不带的。
/// `known_name` 是已经装好的模组现在的名字，没写名字的洛雪脚本改动后仍然认作同一个。
/// `words` 是包里 `i18n` 的文字，清单里写成 `%键%` 就取它
pub fn parse_manifest(
    script: &str,
    language: &str,
    known_name: &str,
    words: &Words,
) -> Result<ModManifest, ManifestError> {
    if script.encode_utf16().count() > MAX_SCRIPT_CHARS {
        return Err(error(ManifestProblem::TooLarge, ""));
    }
    let text = script.trim_start_matches('\u{feff}').trim_start();
    let opening = text
        .starts_with("/*")
        .then(|| comments(text).next())
        .flatten()
        .ok_or_else(|| error(ManifestProblem::MissingHeader, ""))?;
    let tags = read_tags(opening, language);
    if let Some(api) = value(&tags, "neri") {
        let api = api.to_owned();
        return parse_neri(&fill_tags(tags, words), &api, language, words);
    }
    let named = find_named(text, read_tags(opening, ""));
    let default_name = if known_name.is_empty() {
        format!("user_api_{}", &sha256_hex(script.as_bytes())[..6])
    } else {
        known_name.to_owned()
    };
    Ok(parse_lx(named, &default_name, language))
}

/// 有人在脚本前面垫一段兼容代码，写着名字的那段注释就不在开头了
fn find_named(text: &str, opening: Tags) -> Tags {
    if value(&opening, "name").is_some() {
        return opening;
    }
    comments(text)
        .map(|comment| read_tags(comment, ""))
        .find(|tags| value(tags, "name").is_some())
        .unwrap_or(opening)
}

/// 逐段向后找，只扫一遍
fn comments(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let start = rest.find("/*")? + 2;
        let end = start + rest[start..].find("*/")?;
        let comment = &rest[start..end];
        rest = &rest[end + 2..];
        Some(comment)
    })
}

fn read_tags(comment: &str, language: &str) -> Tags {
    localize_tags(comment.lines().filter_map(read_tag).collect(), language)
}

/// `* @name 内容`，前面的星号和空白都可以没有
fn read_tag(line: &str) -> Option<(String, String)> {
    let text = line.trim_start();
    let text = text.strip_prefix('*').unwrap_or(text).trim_start();
    let text = text.strip_prefix('@')?;
    let end = text.find(char::is_whitespace).unwrap_or(text.len());
    let (name, content) = text.split_at(end);
    let known = |unit: char| unit.is_ascii_alphanumeric() || "_.:-".contains(unit);
    (!name.is_empty() && name.chars().all(known))
        .then(|| (name.to_owned(), content.trim().to_owned()))
}

/// 把当前语言的写法提到最前面，后面按名字取值时自然先取到它。
/// 权限和主机不分语言，不然换个语言就多出没问过用户的权限
fn localize_tags(tags: Tags, language: &str) -> Tags {
    let mut translated = Tags::new();
    for suffix in suffixes(language) {
        for (name, content) in &tags {
            let base = name.strip_suffix(&suffix);
            if let Some(base) = base.filter(|base| TRANSLATED.contains(base)) {
                translated.push((base.to_owned(), content.clone()));
            }
        }
    }
    translated.extend(tags);
    translated
}

fn suffixes(language: &str) -> Vec<String> {
    mod_languages(language)
        .into_iter()
        .map(|language| format!(":{language}"))
        .collect()
}

/// 整个值就是 `%键%` 才换，找不到时原样留着，一眼就能看出漏了哪一句
fn fill(words: &Words, text: &str) -> String {
    let key = text
        .strip_prefix('%')
        .and_then(|rest| rest.strip_suffix('%'))
        .filter(|key| {
            let known = |unit: char| unit.is_ascii_alphanumeric() || "_.-".contains(unit);
            !key.is_empty() && key.chars().all(known)
        });
    key.and_then(|key| words.get(key))
        .cloned()
        .unwrap_or_else(|| text.to_owned())
}

fn fill_tags(tags: Tags, words: &Words) -> Tags {
    tags.into_iter()
        .map(|(name, content)| {
            let filled = if TRANSLATED.contains(&name.as_str()) {
                fill(words, &content)
            } else {
                content
            };
            (name, filled)
        })
        .collect()
}

fn value<'a>(tags: &'a Tags, name: &str) -> Option<&'a str> {
    tags.iter()
        .find(|(known, content)| known == name && !content.is_empty())
        .map(|(_, content)| content.as_str())
}

fn clip(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn field(tags: &Tags, name: &str) -> String {
    clip(value(tags, name).unwrap_or_default(), MAX_FIELD_CHARS)
}

fn http_url(tags: &Tags, name: &str) -> String {
    value(tags, name)
        .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
        .unwrap_or_default()
        .to_owned()
}

fn parse_neri(
    tags: &Tags,
    api: &str,
    language: &str,
    words: &Words,
) -> Result<ModManifest, ManifestError> {
    let level = api
        .parse()
        .ok()
        .filter(|level| (1..=API_LEVEL).contains(level))
        .ok_or_else(|| error(ManifestProblem::UnsupportedApi, api))?;
    let id = value(tags, "id").unwrap_or_default();
    if !is_valid_id(id) {
        return Err(error(ManifestProblem::InvalidId, id));
    }
    let (permissions, network_hosts) = read_permissions(tags)?;
    let name = value(tags, "name").ok_or_else(|| error(ManifestProblem::MissingName, ""))?;
    let icon = value(tags, "icon").unwrap_or_default();
    Ok(ModManifest {
        id: id.to_owned(),
        kind: ModKind::Neri,
        name: clip(name, MAX_FIELD_CHARS),
        version: field(tags, "version"),
        author: field(tags, "author"),
        description: field(tags, "description"),
        homepage: http_url(tags, "homepage"),
        update_url: update_url(tags)?,
        api: level,
        permissions,
        network_hosts,
        settings: parse_settings(tags, language, words)?,
        // 图标只影响好不好看，写错了不拦着安装
        icon: if icon.chars().count() <= MAX_ICON_CHARS {
            icon.to_owned()
        } else {
            String::new()
        },
        color: field(tags, "color"),
    })
}

/// 要联网就得写明网站。只有带登录的模组可以不写，它的地址由用户在登录表单里填
fn read_permissions(tags: &Tags) -> Result<(Vec<String>, Vec<String>), ManifestError> {
    let mut permissions: Vec<String> = Vec::new();
    let mut hosts: Vec<String> = Vec::new();
    for (_, content) in tags.iter().filter(|(name, _)| name == "permission") {
        let mut words = content.split_whitespace();
        let id = words.next().unwrap_or_default();
        let permission =
            Permission::find(id).ok_or_else(|| error(ManifestProblem::UnknownPermission, id))?;
        if !permissions.iter().any(|known| known == id) {
            permissions.push(id.to_owned());
        }
        if permission == Permission::Network {
            for host in words {
                if NetworkRule::parse(host).is_none() {
                    return Err(error(ManifestProblem::InvalidHost, host));
                }
                if !hosts.iter().any(|known| known == host) {
                    hosts.push(host.to_owned());
                }
            }
        }
    }
    let has = |permission: Permission| permissions.iter().any(|id| id == permission.id());
    if hosts.is_empty() && has(Permission::Network) && !has(Permission::Account) {
        let detail = Permission::Network.id();
        return Err(error(ManifestProblem::InvalidHost, detail));
    }
    Ok((permissions, hosts))
}

/// 洛雪脚本没有权限声明，按协议它必须能访问任意地址，安装时如实告诉用户
fn parse_lx(original: Tags, default_name: &str, language: &str) -> ModManifest {
    // 标识由原本的名字和作者算出，不能随界面语言变化
    let name = clip(
        value(&original, "name").unwrap_or(default_name),
        MAX_LX_NAME_CHARS,
    );
    let author = field(&original, "author");
    let tags = localize_tags(original, language);
    let digest = sha256_hex(format!("{name}\n{author}").as_bytes());
    ModManifest {
        id: format!("lx.{}", &digest[..16]),
        kind: ModKind::Lx,
        name: value(&tags, "name").map_or(name, |name| clip(name, MAX_LX_NAME_CHARS)),
        version: field(&tags, "version"),
        author: field(&tags, "author"),
        description: field(&tags, "description"),
        homepage: http_url(&tags, "homepage"),
        api: API_LEVEL,
        permissions: vec![
            Permission::Network.id().into(),
            Permission::Source.id().into(),
        ],
        network_hosts: vec![ANY_HOST.into()],
        ..ModManifest::default()
    }
}

fn update_url(tags: &Tags) -> Result<String, ManifestError> {
    let url = value(tags, "update").unwrap_or_default();
    // 更新会替换将要执行的代码，明文地址会让同一网络里的人有机会掉包
    if !url.is_empty() && !url.starts_with("https://") {
        return Err(error(ManifestProblem::InvalidUpdateUrl, url));
    }
    Ok(url.to_owned())
}

fn parse_settings(
    tags: &Tags,
    language: &str,
    words: &Words,
) -> Result<Vec<ModSetting>, ManifestError> {
    let invalid = |detail: String| error(ManifestProblem::InvalidSetting, detail);
    let languages = suffixes(language);
    let mut settings: Vec<ModSetting> = Vec::new();
    for (_, text) in tags.iter().filter(|(name, _)| name == "setting") {
        let parsed = serde_json::from_str::<Value>(text)
            .map(|value| localize(value, &languages, words))
            .and_then(serde_json::from_value::<ModSetting>);
        // 整行都不是 JSON 时解析器说的位置没有意义，直接指出是哪一行
        let setting = parsed.map_err(|error| {
            invalid(if text.starts_with('{') {
                error.to_string()
            } else {
                text.clone()
            })
        })?;
        if !is_valid(&setting) {
            return Err(invalid(setting.key));
        }
        settings.push(setting);
    }
    let repeated = settings.iter().enumerate().any(|(index, setting)| {
        settings[..index]
            .iter()
            .any(|known| known.key == setting.key)
    });
    if settings.len() > MAX_SETTINGS || repeated {
        return Err(invalid(format!(
            "duplicate key or more than {MAX_SETTINGS} settings"
        )));
    }
    Ok(settings)
}

/// `title:en` 这类写法换成当前语言的那一句，再把 `%键%` 换成文字
fn localize(value: Value, languages: &[String], words: &Words) -> Value {
    match value {
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| localize(item, languages, words))
                .collect(),
        ),
        Value::Object(fields) => {
            let picked = fields
                .iter()
                .map(|(name, content)| {
                    let written = languages
                        .iter()
                        .find_map(|suffix| fields.get(&format!("{name}{suffix}")))
                        .unwrap_or(content);
                    (name.clone(), localize(written.clone(), languages, words))
                })
                .collect();
            Value::Object(picked)
        }
        Value::String(text) => Value::String(fill(words, &text)),
        other => other,
    }
}

fn is_valid(setting: &ModSetting) -> bool {
    let key = &setting.key;
    let named = key.len() <= MAX_SETTING_KEY_CHARS
        && key.starts_with(|first: char| first.is_ascii_alphabetic())
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
    let sound = match setting.kind {
        ModSettingType::Select => !setting.options.is_empty(),
        ModSettingType::Slider => {
            // 和手机上一样按单精度比较，两端要仍然是两个不同的有限数
            let (min, max) = (setting.min as f32, setting.max as f32);
            min.is_finite()
                && max.is_finite()
                && (setting.step as f32).is_finite()
                && min < max
                && setting.step >= 0.0
        }
        ModSettingType::Switch | ModSettingType::Text | ModSettingType::Button => true,
    };
    named && !setting.title.trim().is_empty() && sound
}
