/// 模组写给界面语言 `tag` 的文字按这个顺序找，越靠前越优先：完整标签、繁体中文的其他写法、主语言，
/// 都没有时中文以外的语言用英文。模组多半只写中文和英文
pub(crate) fn mod_languages(tag: &str) -> Vec<String> {
    if tag.is_empty() {
        return Vec::new();
    }
    let parts: Vec<&str> = tag.split('-').collect();
    let main = parts[0];
    let traditional = main == "zh"
        && parts[1..]
            .iter()
            .any(|part| matches!(*part, "Hant" | "TW" | "HK" | "MO"));
    let mut languages = vec![tag];
    if traditional {
        languages.extend(["zh-Hant", "zh-TW", "zh-HK"]);
    }
    languages.push(main);
    if main != "zh" {
        languages.push("en");
    }
    let mut unique: Vec<String> = Vec::new();
    for language in languages {
        if !unique.iter().any(|known| known == language) {
            unique.push(language.to_owned());
        }
    }
    unique
}
