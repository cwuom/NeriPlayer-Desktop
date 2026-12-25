//! 包里 `i18n/<语言>.json` 的文字。里面可以分组，`{"login": {"title": "登录"}}` 的键是 `login.title`

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::paths::{extension, WORDS};
use crate::manifest::{mod_languages, ManifestError, ManifestProblem};

pub type Words = BTreeMap<String, String>;

fn is_words(path: &str) -> bool {
    path.starts_with(WORDS) && extension(path) == "json"
}

fn language_of(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(language, _)| language)
}

/// 缺哪一句，就从排在后面的语言里补哪一句
pub(crate) fn read_words<'a>(
    paths: impl Iterator<Item = &'a String>,
    language: &str,
    text: impl Fn(&str) -> Option<String>,
) -> Result<Words, ManifestError> {
    let mut wanted = mod_languages(language);
    wanted.push("en".into());
    let rank = |path: &str| {
        wanted
            .iter()
            .position(|known| known.eq_ignore_ascii_case(language_of(path)))
            .unwrap_or(wanted.len())
    };
    let mut files: Vec<&String> = paths.filter(|path| is_words(path)).collect();
    // 排在前面的语言最后写入，盖住后面的
    files.sort_by_key(|path| std::cmp::Reverse(rank(path)));
    let mut words = Words::new();
    for path in files {
        let content = text(path).unwrap_or_default();
        let wrong = |reason: String| {
            ManifestError::new(ManifestProblem::InvalidWords, format!("{path}: {reason}"))
        };
        match serde_json::from_str::<Value>(&content) {
            Ok(Value::Object(root)) => collect("", &root, &mut words).map_err(wrong)?,
            Ok(_) => return Err(wrong("expected { \"key\": \"text\" }".into())),
            Err(error) => return Err(wrong(error.to_string())),
        }
    }
    Ok(words)
}

fn collect(prefix: &str, group: &Map<String, Value>, words: &mut Words) -> Result<(), String> {
    for (name, value) in group {
        let key = format!("{prefix}{name}");
        match value {
            Value::Object(inner) => collect(&format!("{key}."), inner, words)?,
            Value::Array(_) => return Err(format!("{key} is not a text")),
            Value::String(text) => {
                words.insert(key, text.clone());
            }
            other => {
                words.insert(key, other.to_string());
            }
        }
    }
    Ok(())
}
