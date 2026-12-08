// YouTube Music 内容偏好：内容语言/地区与露骨、MV 过滤（对齐 Android YouTubeContentSettings / YouTubeCatalogPolicy）

mod filter;

pub use filter::{content_label, filter_catalog_items, ContentLabel};

/// 可选的内容语言，取值与 Android youtubeContentLanguageTags 一致，便于配置互通
pub const CONTENT_LANGUAGE_TAGS: &[&str] = &[
    "ar", "bg", "cs", "da", "de", "el", "en", "en-GB", "en-NG", "es", "et", "fi", "fr", "he", "hi",
    "hr", "hu", "id", "it", "ja", "ko", "lt", "lv", "ms", "nl", "no", "pl", "pt", "pt-BR", "ro",
    "ru", "sk", "sr", "sv", "th", "tr", "uk", "vi", "zh", "zh-CN", "zh-TW",
];

/// 可选的内容地区，取自 Android YouTubeContentSettings.countryCodes 但不含 CN：
/// gl=CN 时 InnerTube 整个目录为空，兜底 locale 也会沿用用户选的地区，选了就救不回来
pub const CONTENT_COUNTRY_CODES: &[&str] = &[
    "AE", "AR", "AU", "BR", "CA", "CL", "CO", "DE", "EG", "ES", "FR", "GB", "HK", "ID", "IN", "IT",
    "JP", "KR", "MX", "MY", "NG", "NL", "PE", "PH", "PL", "RU", "SA", "SG", "TH", "TR", "TW", "US",
    "VN", "ZA",
];

/// 首选 locale 只回空壳时的兜底（对齐 Android YOUTUBE_MUSIC_SAFE_FALLBACK_*）
const SAFE_FALLBACK_HL: &str = "zh-CN";
const SAFE_FALLBACK_GL: &str = "JP";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContentPreferences {
    /// 空串为按界面语言推导
    pub language: String,
    /// 空串为按界面语言推导
    pub country: String,
    pub hide_explicit: bool,
    pub hide_music_videos: bool,
}

impl ContentPreferences {
    pub const fn new() -> Self {
        Self {
            language: String::new(),
            country: String::new(),
            hide_explicit: false,
            hide_music_videos: false,
        }
    }

    /// 不在可选列表里的语言、地区按「自动」处理
    pub fn sanitized(mut self) -> Self {
        self.language = normalize_language(&self.language);
        self.country = normalize_country(&self.country);
        self
    }

    pub fn filters_anything(&self) -> bool {
        self.hide_explicit || self.hide_music_videos
    }

    pub fn hides(&self, label: Option<ContentLabel>) -> bool {
        label.is_some_and(|label| {
            (self.hide_explicit && label.explicit())
                || (self.hide_music_videos && label.music_video())
        })
    }

    /// 用户选了就用用户的，没选按系统 locale 推导（对齐 Android YouTubeCatalogPolicy.resolveLocale）
    pub fn resolve_locale(&self, system: &str) -> (String, String) {
        let system = SystemLocale::parse(system);
        let hl = if self.language.is_empty() {
            system.default_language()
        } else {
            self.language.clone()
        };
        let gl = if self.country.is_empty() {
            system.default_country()
        } else {
            self.country.clone()
        };
        (hl, gl)
    }

    /// 首选 locale 只回空壳时的兜底：用户选过的字段保持不变（对齐 Android requestCandidates）
    pub fn fallback_locale(&self) -> (String, String) {
        let pick = |value: &str, fallback: &str| {
            if value.is_empty() {
                fallback.to_owned()
            } else {
                value.to_owned()
            }
        };
        (
            pick(&self.language, SAFE_FALLBACK_HL),
            pick(&self.country, SAFE_FALLBACK_GL),
        )
    }
}

pub fn normalize_language(value: &str) -> String {
    pick_choice(value, CONTENT_LANGUAGE_TAGS)
}

pub fn normalize_country(value: &str) -> String {
    pick_choice(value, CONTENT_COUNTRY_CODES)
}

fn pick_choice(value: &str, choices: &[&str]) -> String {
    let value = value.trim();
    if choices.contains(&value) {
        value.to_owned()
    } else {
        String::new()
    }
}

/// 把界面语言当作 Android 的系统 locale：界面语言不带地区时补上该语言的主要市场，
/// 与之前桌面端的推导结果保持一致（日语仍是 JP，英语仍是 US）
pub fn system_locale_for_ui(ui_locale: &str) -> &'static str {
    match ui_locale {
        "zh-TW" => "zh-TW",
        "ja" => "ja-JP",
        "en" => "en-US",
        _ => "zh-CN",
    }
}

/// 按当前内容偏好就地过滤目录响应。搜索、首页、歌手页、资料库在解析前过滤；
/// 歌单详情保留全量曲目，交给前端按偏好展示，缓存和收藏才不会缺歌（对齐 Android filterCatalog）
pub fn apply_catalog_filter(root: &mut serde_json::Value) -> usize {
    filter_catalog_items(root, &super::content_preferences())
}

/// hl 加上去掉地区后的基础语言（对齐 Android YouTubeMusicRequestLocale.acceptLanguage）
pub fn accept_language(hl: &str) -> String {
    let base = hl
        .split(['-', '_'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if base.is_empty() || base == hl {
        hl.to_owned()
    } else {
        format!("{hl},{base};q=0.9")
    }
}

/// 本机时区相对 UTC 的分钟数（对齐 Android utcOffsetMinutes）
pub fn utc_offset_minutes() -> i32 {
    chrono::Local::now().offset().local_minus_utc() / 60
}

struct SystemLocale {
    language: String,
    script: String,
    country: String,
}

impl SystemLocale {
    fn parse(tag: &str) -> Self {
        let mut parts = tag.split(['-', '_']).filter(|part| !part.is_empty());
        let language = parts.next().unwrap_or_default().to_ascii_lowercase();
        let mut script = String::new();
        let mut country = String::new();
        for part in parts {
            if part.len() == 4 && script.is_empty() && country.is_empty() {
                script = part.to_owned();
            } else if part.len() == 2 && country.is_empty() {
                country = part.to_ascii_uppercase();
            }
        }
        Self {
            language,
            script,
            country,
        }
    }

    fn tag(&self) -> String {
        [
            self.language.as_str(),
            self.script.as_str(),
            self.country.as_str(),
        ]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
    }

    fn default_language(&self) -> String {
        if self.country == "CN" {
            return "zh-CN".into();
        }
        if self.language == "zh" {
            let traditional = self.script.eq_ignore_ascii_case("Hant")
                || ["TW", "HK", "MO"].contains(&self.country.as_str());
            return if traditional { "zh-TW" } else { "zh-CN" }.into();
        }
        if self.language == "en" && self.country == "US" {
            return "en-US".into();
        }
        let tag = self.tag();
        if CONTENT_LANGUAGE_TAGS.contains(&tag.as_str()) {
            return tag;
        }
        if CONTENT_LANGUAGE_TAGS.contains(&self.language.as_str()) {
            return self.language.clone();
        }
        "en".into()
    }

    fn default_country(&self) -> String {
        match self.country.as_str() {
            // YouTube Music 不在大陆提供服务，gl=CN 只会拿到空目录
            "CN" => "JP".into(),
            country if is_iso_country(country) => country.into(),
            _ => "US".into(),
        }
    }
}

/// 两位字母且不在 ISO 3166 保留给用户自定义的区段（AA、QM–QZ、XA–XZ、ZZ）
fn is_iso_country(code: &str) -> bool {
    let bytes = code.as_bytes();
    if bytes.len() != 2 || !bytes.iter().all(u8::is_ascii_uppercase) {
        return false;
    }
    !matches!(bytes, b"AA" | b"ZZ" | [b'X', _] | [b'Q', b'M'..=b'Z'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locale(hl: &str, gl: &str) -> (String, String) {
        (hl.to_owned(), gl.to_owned())
    }

    /// 移植 Android YouTubeContentPreferencesTest.mainlandDefaultsDependOnSystemCountryEvenForAnEnglishDevice
    #[test]
    fn defaults_follow_the_system_country_even_for_an_english_device() {
        let prefs = ContentPreferences::new();
        assert_eq!(prefs.resolve_locale("en-CN"), locale("zh-CN", "JP"));
        assert_eq!(prefs.resolve_locale("zh-TW"), locale("zh-TW", "TW"));
        assert_eq!(prefs.resolve_locale("zh-Hant-HK"), locale("zh-TW", "HK"));
        assert_eq!(prefs.resolve_locale("zh-Hans-SG"), locale("zh-CN", "SG"));
        assert_eq!(prefs.resolve_locale("en-US"), locale("en-US", "US"));
        assert_eq!(prefs.resolve_locale("sv-SE"), locale("sv", "SE"));
        assert_eq!(prefs.resolve_locale("en-GB"), locale("en-GB", "GB"));
        assert_eq!(prefs.resolve_locale(""), locale("en", "US"));
        assert_eq!(prefs.resolve_locale("fr"), locale("fr", "US"));
        assert_eq!(prefs.resolve_locale("xx-XX"), locale("en", "US"));
    }

    /// 移植 Android usersCanOverrideEitherFieldIndependently
    #[test]
    fn users_can_override_either_field_independently() {
        let prefs = ContentPreferences::new();
        let language = ContentPreferences {
            language: "ja".into(),
            ..ContentPreferences::new()
        };
        let country = ContentPreferences {
            country: "CA".into(),
            ..ContentPreferences::new()
        };
        assert_eq!(language.resolve_locale("en-CN"), locale("ja", "JP"));
        assert_eq!(country.resolve_locale("en-CN"), locale("zh-CN", "CA"));
        assert_eq!(
            accept_language(&prefs.resolve_locale("en-CN").0),
            "zh-CN,zh;q=0.9"
        );
        assert_eq!(accept_language("en-US"), "en-US,en;q=0.9");
        assert_eq!(accept_language("ja"), "ja");
    }

    #[test]
    fn fallback_keeps_the_fields_the_user_picked() {
        assert_eq!(
            ContentPreferences::new().fallback_locale(),
            locale("zh-CN", "JP")
        );
        let picked = ContentPreferences {
            language: "fr".into(),
            country: "CA".into(),
            ..ContentPreferences::new()
        };
        assert_eq!(picked.fallback_locale(), locale("fr", "CA"));
    }

    /// 界面语言只有四种，推导结果与之前桌面端的固定映射一致
    #[test]
    fn ui_languages_keep_their_previous_markets() {
        let prefs = ContentPreferences::new();
        let resolve = |ui: &str| prefs.resolve_locale(system_locale_for_ui(ui));
        assert_eq!(resolve("zh-CN"), locale("zh-CN", "JP"));
        assert_eq!(resolve("zh-TW"), locale("zh-TW", "TW"));
        assert_eq!(resolve("ja"), locale("ja", "JP"));
        assert_eq!(resolve("en"), locale("en-US", "US"));
        assert_eq!(resolve(""), locale("zh-CN", "JP"));
    }

    #[test]
    fn unknown_choices_fall_back_to_automatic() {
        let prefs = ContentPreferences {
            language: " pt-BR ".into(),
            country: "CN".into(),
            ..ContentPreferences::new()
        }
        .sanitized();
        assert_eq!(prefs.language, "pt-BR");
        assert_eq!(prefs.country, "");
        assert_eq!(normalize_language("klingon"), "");
        assert_eq!(normalize_country("us"), "");
        assert_eq!(CONTENT_LANGUAGE_TAGS.len(), 41);
        assert_eq!(CONTENT_COUNTRY_CODES.len(), 34);
    }

    #[test]
    fn hides_only_the_selected_kinds() {
        let explicit = ContentPreferences {
            hide_explicit: true,
            ..ContentPreferences::new()
        };
        let videos = ContentPreferences {
            hide_music_videos: true,
            ..ContentPreferences::new()
        };
        assert!(explicit.hides(Some(ContentLabel::Explicit)));
        assert!(explicit.hides(Some(ContentLabel::ExplicitMusicVideo)));
        assert!(!explicit.hides(Some(ContentLabel::MusicVideo)));
        assert!(videos.hides(Some(ContentLabel::MusicVideo)));
        assert!(!videos.hides(Some(ContentLabel::Explicit)));
        assert!(!videos.hides(None));
        assert!(!ContentPreferences::new().hides(Some(ContentLabel::ExplicitMusicVideo)));
    }
}
