// YouTube Music 后端子系统
// client/account/playlist 负责 InnerTube 音乐库、分页和认证会话
// playback/bootstrap/cache/challenge/host 负责 Android 对齐的客户端选择、动态配置和取流
// 远端 player.js 在不暴露主机能力的 QuickJS 中解 sig/n，token 窗口不开放应用 IPC
// CDN 请求继续按直链客户端选择 UA，不携带账号 Cookie

pub mod account;
mod artist;
pub mod bootstrap;
mod cache;
mod challenge;
pub mod client;
pub mod content;
pub mod duration;
pub mod hls;
pub mod host;
pub mod playback;
pub mod playlist;
pub mod refresh;
mod search;
pub mod session;
#[cfg(test)]
mod test_http;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;
use std::time::Duration;

/// 后台预热（首页配置刷新、player 解析、令牌铸造）推迟到起播之后再开始，
/// 慢网络下它们和首段音频抢带宽会让当前这首起播更慢
pub const BACKGROUND_WARMUP_DELAY: Duration = Duration::from_secs(8);

/// YouTube 国际化模式：只决定首页等入口是否走 YouTube，不再改变 InnerTube 的 locale（对齐 Android）
static INTERNATIONAL_MODE: AtomicBool = AtomicBool::new(false);
static APP_LOCALE: RwLock<String> = RwLock::new(String::new());
static CONTENT_PREFERENCES: RwLock<content::ContentPreferences> =
    RwLock::new(content::ContentPreferences::new());

pub fn set_locale_preferences(international: bool, locale: &str) {
    INTERNATIONAL_MODE.store(international, Ordering::Release);
    if let Ok(mut slot) = APP_LOCALE.write() {
        *slot = locale.to_string();
    }
}

pub fn is_international_mode() -> bool {
    INTERNATIONAL_MODE.load(Ordering::Acquire)
}

/// 内容语言、地区与露骨/MV 过滤，设置保存后立即生效
pub fn set_content_preferences(preferences: content::ContentPreferences) {
    if let Ok(mut slot) = CONTENT_PREFERENCES.write() {
        *slot = preferences.sanitized();
    }
}

pub fn content_preferences() -> content::ContentPreferences {
    CONTENT_PREFERENCES
        .read()
        .map(|value| value.clone())
        .unwrap_or_default()
}

/// 返回 InnerTube 用的 (hl, gl)
///
/// 用户选了内容语言、地区就直接用；没选按界面语言推导（对齐 Android resolveLocale，
/// 界面语言充当 Android 的系统 locale）。推导出 CN 时地区改用 JP，YouTube Music 不服务大陆
pub fn innertube_locale() -> (String, String) {
    let locale = APP_LOCALE
        .read()
        .map(|value| value.clone())
        .unwrap_or_default();
    content_preferences().resolve_locale(content::system_locale_for_ui(&locale))
}

/// 首选 locale 只回空壳时改用的 (hl, gl)：用户选过的字段不变，其余用 zh-CN/JP
pub fn innertube_fallback_locale() -> (String, String) {
    content_preferences().fallback_locale()
}

#[cfg(test)]
mod locale_tests {
    use super::*;

    /// locale 偏好是进程级全局状态，必须在同一个测试里顺序断言，
    /// 拆成多个测试会因并行执行互相覆盖。其它测试依赖默认的 zh-CN/JP 兜底且不开过滤，
    /// 这里只设置不改变兜底结果的内容偏好；过滤和各种组合由 content、search 模块的纯函数测试覆盖
    #[test]
    fn locale_resolution_follows_the_ui_language_and_content_preferences() {
        for locale in ["zh-CN", "zh-TW", "ja", "en", "", "unknown"] {
            set_locale_preferences(false, locale);
            let (hl, gl) = innertube_locale();
            assert!(!hl.is_empty(), "locale {locale} resolved to an empty hl");
            assert_ne!(
                gl, "CN",
                "locale {locale} resolved to an unavailable market"
            );
        }

        // 国际化开关不再把目录强制成 en/US（对齐 Android：locale 只看系统语言和内容偏好）
        set_locale_preferences(true, "zh-CN");
        assert_eq!(innertube_locale(), ("zh-CN".to_string(), "JP".to_string()));
        set_locale_preferences(false, "ja");
        assert_eq!(innertube_locale(), ("ja".to_string(), "JP".to_string()));

        set_content_preferences(content::ContentPreferences {
            language: "zh-CN".into(),
            country: "JP".into(),
            ..content::ContentPreferences::new()
        });
        assert_eq!(innertube_locale(), ("zh-CN".to_string(), "JP".to_string()));
        assert_eq!(content_preferences().language, "zh-CN");
        assert_eq!(
            innertube_fallback_locale(),
            ("zh-CN".to_string(), "JP".to_string())
        );

        set_content_preferences(content::ContentPreferences {
            language: "klingon".into(),
            ..content::ContentPreferences::new()
        });
        assert_eq!(content_preferences(), content::ContentPreferences::new());
        set_locale_preferences(false, "zh-CN");
        assert_eq!(innertube_locale(), ("zh-CN".to_string(), "JP".to_string()));
    }
}
