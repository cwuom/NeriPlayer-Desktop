use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock};
use tauri::AppHandle;

use super::home_layout::{lenient_home_layout, HomeLayout};
use neri_common::error::{AppError, AppResult};
use neri_common::fsutil::JsonStore;
use neri_platform::api::network::{parse_doh_endpoint, ProxyEndpoint};
use neri_platform::api::youtube::content;
use neri_playback::dsp_settings::{AudioEffectsSettings, ParametricEqBand};

pub const SETTINGS_FORMAT_VERSION: u32 = 1;
pub const SETTINGS_STORE_FILE: &str = "settings.json";
pub const DEFAULT_DOWNLOAD_NAME_TEMPLATE: &str = "%title% - %artist% - %album% - %source%";
pub const MIN_DOWNLOAD_PARALLELISM: i32 = 1;
pub const MAX_DOWNLOAD_PARALLELISM: i32 = 8;
pub const DEFAULT_DOWNLOAD_PARALLELISM: i32 = 6;
pub const MIN_MEDIA_CACHE_SIZE_MB: i32 = 256;
pub const MAX_MEDIA_CACHE_SIZE_MB: i32 = 512 * 1024;

const SETTINGS_STORE_KEY: &str = "appSettings";
const EQUALIZER_BAND_COUNT: usize = 5;
const MAX_FONT_FAMILY_CHARS: usize = 64;
const UI_SCALE_DEFAULT: i32 = 100;
const UI_SCALE_MIN: i32 = 25;
const UI_SCALE_MAX: i32 = 1000;
const UI_SCALE_STEP: i32 = 5;
const TEXT_SCALE_DEFAULT: i32 = 100;
const TEXT_SCALE_MIN: i32 = 85;
const TEXT_SCALE_MAX: i32 = 150;
const TEXT_SCALE_STEP: i32 = 5;
const BACKGROUND_TINT_DEFAULT: &str = "accent";
const BACKGROUND_TINT_STRENGTH_DEFAULT: i32 = 12;
/// 媒体库标签的持久化标识，与前端 src/modules/library/libraryTabOrder.ts 的 LIBRARY_TAB_KEYS 一致
const LIBRARY_TAB_KEYS: [&str; 7] = [
    "local",
    "favorite",
    "my_music",
    "downloads",
    "netease",
    "bilibili",
    "youtube_music",
];

#[cfg(test)]
mod bili_subtitle_settings_tests {
    use super::AppSettings;

    #[test]
    fn subtitle_preferences_round_trip_and_normalize_independently() {
        let defaults: AppSettings = serde_json::from_str("{}").unwrap();
        assert!(defaults.bili_cc_subtitle_enabled);
        assert!(defaults.bili_cc_subtitle_ai_fallback);
        assert_eq!(defaults.bili_cc_subtitle_offset, 0);
        let mut settings: AppSettings = serde_json::from_value(serde_json::json!({
            "biliCcSubtitleEnabled": false, "biliCcSubtitleAiFallback": false,
            "biliCcSubtitleLanguage": " ai-zh ", "biliCcSubtitleOffset": -75
        }))
        .unwrap();
        settings.normalize();
        assert_eq!(settings.bili_cc_subtitle_language, "ai-zh");
        assert_eq!(settings.bili_cc_subtitle_offset, -50);
        assert_eq!(settings.cloud_music_offset, defaults.cloud_music_offset);
        let restored: AppSettings =
            serde_json::from_value(serde_json::to_value(&settings).unwrap()).unwrap();
        assert_eq!(restored, settings);
        settings.bili_cc_subtitle_language = "invalid language".into();
        settings.bili_cc_subtitle_offset = 9000;
        settings.normalize();
        assert!(settings.bili_cc_subtitle_language.is_empty());
        assert_eq!(settings.bili_cc_subtitle_offset, 5000);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsLoadResult {
    pub settings: AppSettings,
    pub persisted: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub format_version: u32,
    pub dark_mode: String,
    pub theme_color: String,
    #[serde(deserialize_with = "deserialize_ui_scale")]
    pub ui_scale: i32,
    /// 只缩放文字的百分比（85–150，步长 5），与 ui_scale 的整体缩放独立
    #[serde(deserialize_with = "deserialize_text_scale")]
    pub text_scale: i32,
    /// 背景偏色来源：accent / neutral / #rrggbb
    pub background_tint: String,
    /// 背景偏色强度 0–100
    #[serde(deserialize_with = "deserialize_tint_strength")]
    pub background_tint_strength: i32,
    pub app_font_family: String,
    pub lyric_font_family: String,
    pub locale: String,
    pub default_screen: String,
    /// 应用图标，见 app_icon
    pub app_icon: String,
    /// 媒体库顶部标签的自定义顺序，空数组表示跟随默认顺序（对齐 Android library_tab_order）
    #[serde(deserialize_with = "lenient_string_vec")]
    pub library_tab_order: Vec<String>,
    /// 首页栏目的顺序与隐藏；栏目有哪些由前端定，这里只负责原样存取
    #[serde(deserialize_with = "lenient_home_layout")]
    pub home_layout: HomeLayout,
    /// 关闭主窗口时收进托盘继续播放；关掉后关闭即退出
    pub close_to_tray: bool,
    /// 收进托盘后释放主窗口的 WebView
    pub lightweight_mode: bool,
    /// 开机自启拉起时不弹出主窗口，留在托盘；手动打开照常显示
    pub autostart_to_tray: bool,
    pub show_cover_badge: bool,
    pub show_now_playing_title: bool,
    pub show_toolbar_dock: bool,
    pub show_quality_switch: bool,
    pub show_audio_codec: bool,
    pub show_audio_spec: bool,
    pub show_audio_bitrate: bool,
    pub show_audio_format: bool,
    pub show_audio_channels: bool,
    pub show_audio_sample_rate: bool,
    pub show_audio_bit_depth: bool,
    pub lyric_font_scale: f32,
    #[serde(deserialize_with = "deserialize_lyric_translation_scale")]
    pub lyric_translation_scale: f32,
    /// 旧版「无缝切换」，已并入 crossfade_next；保留字段兼容旧配置，规整后恒为 false
    pub crossfade: bool,
    pub normalize_volume: bool,
    /// 多声道（AC-3/E-AC-3）音轨保留码流自带的动态范围压缩；默认关闭，保留完整动态
    pub multichannel_drc: bool,
    /// 声道平衡，-1（只剩左声道）～1（只剩右声道），按 0.01 取整（对齐 Android）
    pub volume_balance: f32,
    pub fade_in: bool,
    #[serde(deserialize_with = "lenient_i32")]
    pub fade_in_duration: i32,
    #[serde(deserialize_with = "lenient_i32")]
    pub fade_out_duration: i32,
    pub crossfade_next: bool,
    #[serde(deserialize_with = "lenient_i32")]
    pub crossfade_in_duration: i32,
    #[serde(deserialize_with = "lenient_i32")]
    pub crossfade_out_duration: i32,
    pub keep_progress: bool,
    /// 15 分钟以上内容记住播放位置并随同步续播（对齐 Android remember_long_form_playback_progress）
    pub remember_long_form_progress: bool,
    /// 音乐情绪识别（对齐 Android track_mood_enabled）；关闭后不再识别，已有结论保留
    pub track_mood_enabled: bool,
    /// 情绪以谁为准：netease（平台标签，本地分析补充）/ local（只用本地分析，不联网）
    pub track_insight_source: String,
    /// 查询 BilibiliSponsorBlock 社区片段并自动跳过（对齐 Android bili_sponsor_block_enabled）；
    /// 会把 BV 号哈希前缀发给第三方，默认关
    pub bili_sponsor_block_enabled: bool,
    pub keep_playback_mode: bool,
    /// 播放超过 3 秒时「上一首」先回到本曲开头；旧配置没有该字段时保持这一行为
    pub prev_restarts_track: bool,
    /// 播放时跳过「不喜欢」名单里的歌（对齐 Android dislike_list_in_playback_enabled）
    pub dislike_list_in_playback_enabled: bool,
    pub double_click_play: bool,
    pub local_library_sort_by: String,
    pub local_library_sort_descending: bool,
    pub show_translation: bool,
    /// 罗马音等音译；与 Android 一样默认不显示
    pub show_romanization: bool,
    pub lyric_blur: bool,
    pub lyric_blur_amount: f32,
    #[serde(deserialize_with = "lenient_i32")]
    pub lyric_emphasis_threshold_ms: i32,
    #[serde(deserialize_with = "lenient_i32")]
    pub cloud_music_offset: i32,
    #[serde(deserialize_with = "lenient_i32")]
    pub qq_music_offset: i32,
    /// 酷狗、LRCLIB、AMLL TTML 歌词的默认偏移（毫秒），与 Android 一样默认 0
    #[serde(deserialize_with = "lenient_i32")]
    pub kugou_offset: i32,
    #[serde(deserialize_with = "lenient_i32")]
    pub lrclib_offset: i32,
    #[serde(deserialize_with = "lenient_i32")]
    pub amll_ttml_offset: i32,
    #[serde(deserialize_with = "lenient_i32")]
    pub bili_cc_subtitle_offset: i32,
    pub bili_cc_subtitle_enabled: bool,
    pub bili_cc_subtitle_language: String,
    pub bili_cc_subtitle_ai_fallback: bool,
    pub cover_style: String,
    pub advanced_lyrics: bool,
    /// 有逐字结果时优先用；关闭后不再用 AMLL/酷狗补逐字（对齐 Android prefer_word_timed_lyrics）
    pub prefer_word_timed_lyrics: bool,
    /// 播放时优先尝试的歌词源，找不到时回退自动（对齐 Android default_lyric_source）
    pub default_lyric_source: String,
    /// 取色方式：system=跟随系统取色 / default=默认主题色 / cover=跟随封面动态取色
    pub color_mode: String,
    /// 旧版字段（封面取色开关），仅用于迁移，导出配置时不序列化
    #[serde(default, skip_serializing)]
    pub dynamic_color: bool,
    pub dynamic_background: bool,
    pub audio_reactive: bool,
    /// Low performance mode. Defaults stay visual-first; when enabled it caps the frame
    /// rate and pauses background animation while a full-screen overlay is open.
    pub low_performance_mode: bool,
    pub cover_blur_bg: bool,
    pub cover_blur_amount: f32,
    pub cover_blur_darken: f32,
    pub netease_quality: String,
    pub qq_music_quality: String,
    pub youtube_quality: String,
    pub bili_quality: String,
    pub youtube_playback_source: String,
    /// YouTube 内容语言，空串为按界面语言推导（对齐 Android youtube_content_language）
    pub youtube_content_language: String,
    /// YouTube 内容地区，空串为按界面语言推导（对齐 Android youtube_content_country）
    pub youtube_content_country: String,
    /// 目录里隐藏带露骨标记的内容（对齐 Android youtube_hide_explicit）
    pub youtube_hide_explicit: bool,
    /// 目录里隐藏 MV，视频搜索不再返回结果（对齐 Android youtube_hide_music_videos）
    pub youtube_hide_music_videos: bool,
    pub netease_auto_source_switch: bool,
    pub netease_local_source_fallback: bool,
    /// 收听计入网易云听歌记录（对齐 Android netease_play_history_sync_enabled）；会把收听发给平台，默认关
    pub netease_play_history_sync_enabled: bool,
    /// 播放进度计入 B 站观看历史（对齐 Android bili_play_history_sync_enabled），默认关
    pub bili_play_history_sync_enabled: bool,
    /// 收听计入自建音乐服务器的播放记录，默认关
    pub server_play_history_sync_enabled: bool,
    pub bypass_proxy: bool,
    /// 自定义代理（`http://` 或 `socks5://` 加主机和端口），空串为关闭（Android network_proxy_endpoint）
    pub network_proxy_endpoint: String,
    /// DNS over HTTPS 地址，空串为系统 DNS（Android network_doh_endpoint）
    pub network_doh_endpoint: String,
    pub internationalization_enabled: bool,
    /// 探索页显示并记录搜索关键词（对齐 Android explore_search_history_enabled）
    pub explore_search_history_enabled: bool,
    pub background_image_uri: String,
    pub background_image_blur: f32,
    pub background_image_alpha: f32,
    /// 背景图压暗程度 0–0.8
    pub background_image_dim: f32,
    /// 背景图模式下卡片、搜索框等控件的实时玻璃模糊（对齐 Android enhanced_advanced_blur_enabled，PC 默认开）
    pub enhanced_advanced_blur: bool,
    /// 玻璃模糊半径（px），12–64 按 4 对齐（Android enhanced_advanced_blur_radius_dp）
    pub enhanced_advanced_blur_radius: f32,
    pub dev_mode_enabled: bool,
    pub log_to_file: bool,
    pub log_level: String,
    #[serde(deserialize_with = "lenient_i32")]
    pub max_cache_size: i32,
    pub download_name_template: String,
    pub download_dir: String,
    /// 音频与封面缓存的自定义根目录，空串为系统默认缓存目录。
    /// 只由 set_media_cache_dir 修改（需要搬移旧缓存），普通保存与配置导入都沿用本机现值
    pub media_cache_dir: String,
    #[serde(deserialize_with = "lenient_i32")]
    pub download_parallelism: i32,
    pub download_auto_fill_metadata: bool,
    pub download_embed_lyrics: bool,
    pub download_follow_playback_quality: bool,
    pub download_netease_quality: String,
    pub download_qq_music_quality: String,
    pub download_youtube_quality: String,
    pub download_bili_quality: String,
    pub lt_server_url: String,
    pub lt_nickname: String,
    pub lt_allow_member_control: bool,
    pub lt_auto_pause_on_member_change: bool,
    pub lt_share_audio_links: bool,
    pub volume: f32,
    pub audio_output_device: String,
    /// Windows WASAPI 独占输出；其它平台忽略
    pub audio_exclusive_mode: bool,
    pub playback_speed: f32,
    pub playback_pitch: f32,
    pub vinyl_effect_enabled: bool,
    #[serde(default = "legacy_audio_effects_settings")]
    pub audio_effects: AudioEffectsSettings,
    #[serde(deserialize_with = "lenient_i32")]
    pub loudness_gain_mb: i32,
    pub equalizer_enabled: bool,
    pub equalizer_preset_id: String,
    #[serde(deserialize_with = "lenient_i32_vec")]
    pub equalizer_bands: Vec<i32>,
    /// 桌面歌词外观（字体、颜色、布局、锁定、窗口位置……），逐项规整在前端
    /// normalizeDesktopLyricsStyle；这里只保证是对象且不过大
    pub desktop_lyrics: serde_json::Value,
    /// 卡拉 OK 的响度、模型和性能模式，逐项规整在前端 normalizeKaraokeSettings
    pub karaoke: serde_json::Value,
    /// 自动对齐逐字歌词（对齐 Android lyric_word_alignment），首次要下载模型，默认关
    pub lyric_word_alignment_enabled: bool,
    /// macOS 菜单栏歌词独立于桌面歌词窗口，默认关闭以免占用菜单栏空间
    pub show_menu_bar_lyrics: bool,
    /// 允许其他软件经本机接口读取当前歌词；会开一个本地端口，默认关闭
    pub local_lyrics_api_enabled: bool,
    #[serde(deserialize_with = "lenient_i32")]
    pub local_lyrics_api_port: i32,
    /// 快捷键改键：{ local: {动作: 组合键}, global: {...} }，只存与默认不同的项，
    /// 逐项规整在前端 normalizeShortcutBindings；这里只保证是对象且不过大
    pub shortcut_bindings: serde_json::Value,
    /// 系统级全局快捷键（窗口不在前台也生效）总开关，默认关闭以免抢占其它程序的热键
    pub global_shortcuts_enabled: bool,
}

const MAX_DESKTOP_LYRICS_STYLE_BYTES: usize = 16 * 1024;
const MAX_KARAOKE_BYTES: usize = 4 * 1024;
const MAX_SHORTCUT_BINDINGS_BYTES: usize = 8 * 1024;

fn legacy_audio_effects_settings() -> AudioEffectsSettings {
    AudioEffectsSettings {
        version: 0,
        ..AudioEffectsSettings::default()
    }
}

/// 与前端 normalizeBackgroundTint 一致：只接受 accent、neutral 或 #rrggbb，其余回到默认
fn normalize_background_tint(value: &str) -> String {
    let value = value.trim();
    if value == "accent" || value == "neutral" {
        return value.into();
    }
    let is_hex = value.len() == 7
        && value.starts_with('#')
        && value[1..].chars().all(|c| c.is_ascii_hexdigit());
    if is_hex {
        value.to_ascii_lowercase()
    } else {
        BACKGROUND_TINT_DEFAULT.into()
    }
}

fn normalize_text_scale(value: f64) -> i32 {
    if !value.is_finite() {
        return TEXT_SCALE_DEFAULT;
    }
    let clamped = value.clamp(f64::from(TEXT_SCALE_MIN), f64::from(TEXT_SCALE_MAX));
    (clamped / f64::from(TEXT_SCALE_STEP)).round() as i32 * TEXT_SCALE_STEP
}

// 数值类外观设置容忍小数和错误类型，坏值只回到该项默认，不连带丢弃整份设置
fn deserialize_text_scale<'de, D>(deserializer: D) -> Result<i32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(normalize_text_scale(
        value.as_f64().unwrap_or(f64::from(TEXT_SCALE_DEFAULT)),
    ))
}

fn deserialize_tint_strength<'de, D>(deserializer: D) -> Result<i32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value
        .as_f64()
        .and_then(round_to_i32)
        .unwrap_or(BACKGROUND_TINT_STRENGTH_DEFAULT)
        .clamp(0, 100))
}

fn deserialize_ui_scale<'de, D>(deserializer: D) -> Result<i32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(normalize_ui_scale(
        value.as_f64().unwrap_or(f64::from(UI_SCALE_DEFAULT)),
    ))
}

fn normalize_ui_scale(value: f64) -> i32 {
    if !value.is_finite() {
        return UI_SCALE_DEFAULT;
    }
    let clamped = value.clamp(f64::from(UI_SCALE_MIN), f64::from(UI_SCALE_MAX));
    (clamped / f64::from(UI_SCALE_STEP)).round() as i32 * UI_SCALE_STEP
}

fn deserialize_lyric_translation_scale<'de, D>(deserializer: D) -> Result<f32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let scale = value.as_f64().unwrap_or(1.0);
    Ok(if scale.is_finite() {
        scale.clamp(0.5, 2.0) as f32
    } else {
        1.0
    })
}

/// 前端数字输入可能带小数：整数字段四舍五入接收，单个字段不能让整份设置被拒绝
fn lenient_i32<'de, D>(deserializer: D) -> Result<i32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    round_to_i32(f64::deserialize(deserializer)?)
        .ok_or_else(|| serde::de::Error::custom("expected a finite number"))
}

fn lenient_i32_vec<'de, D>(deserializer: D) -> Result<Vec<i32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Vec::<f64>::deserialize(deserializer)?
        .into_iter()
        .map(|value| {
            round_to_i32(value).ok_or_else(|| serde::de::Error::custom("expected a finite number"))
        })
        .collect()
}

/// 类型不对时当作没设置，不能因为这一项让整份设置回退默认值
fn lenient_string_vec<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let serde_json::Value::Array(items) = value else {
        return Ok(Vec::new());
    };
    Ok(items
        .into_iter()
        .filter_map(|item| match item {
            serde_json::Value::String(text) => Some(text),
            _ => None,
        })
        .collect())
}

fn round_to_i32(value: f64) -> Option<i32> {
    value
        .is_finite()
        .then(|| value.round().clamp(i32::MIN as f64, i32::MAX as f64) as i32)
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            format_version: SETTINGS_FORMAT_VERSION,
            dark_mode: "dark".into(),
            theme_color: "purple".into(),
            ui_scale: UI_SCALE_DEFAULT,
            text_scale: TEXT_SCALE_DEFAULT,
            background_tint: BACKGROUND_TINT_DEFAULT.into(),
            background_tint_strength: BACKGROUND_TINT_STRENGTH_DEFAULT,
            app_font_family: String::new(),
            lyric_font_family: String::new(),
            locale: "zh-CN".into(),
            default_screen: "home".into(),
            app_icon: crate::app_icon::CLASSIC.into(),
            library_tab_order: Vec::new(),
            home_layout: HomeLayout::default(),
            close_to_tray: true,
            lightweight_mode: true,
            autostart_to_tray: true,
            show_cover_badge: true,
            show_now_playing_title: true,
            show_toolbar_dock: true,
            show_quality_switch: false,
            show_audio_codec: true,
            show_audio_spec: true,
            show_audio_bitrate: true,
            show_audio_format: true,
            show_audio_channels: false,
            show_audio_sample_rate: false,
            show_audio_bit_depth: false,
            lyric_font_scale: 1.0,
            lyric_translation_scale: 1.0,
            crossfade: false,
            normalize_volume: false,
            multichannel_drc: false,
            volume_balance: 0.0,
            fade_in: false,
            fade_in_duration: 500,
            fade_out_duration: 500,
            crossfade_next: false,
            crossfade_in_duration: 500,
            crossfade_out_duration: 500,
            keep_progress: true,
            remember_long_form_progress: true,
            track_mood_enabled: true,
            track_insight_source: "netease".into(),
            bili_sponsor_block_enabled: false,
            keep_playback_mode: true,
            prev_restarts_track: true,
            dislike_list_in_playback_enabled: true,
            double_click_play: false,
            local_library_sort_by: "default".into(),
            local_library_sort_descending: false,
            show_translation: true,
            show_romanization: false,
            lyric_blur: true,
            lyric_blur_amount: 1.5,
            lyric_emphasis_threshold_ms: 700,
            cloud_music_offset: 1000,
            qq_music_offset: 500,
            kugou_offset: 0,
            lrclib_offset: 0,
            amll_ttml_offset: 0,
            bili_cc_subtitle_offset: 0,
            bili_cc_subtitle_enabled: true,
            bili_cc_subtitle_language: String::new(),
            bili_cc_subtitle_ai_fallback: true,
            cover_style: "card".into(),
            advanced_lyrics: true,
            prefer_word_timed_lyrics: true,
            default_lyric_source: "automatic".into(),
            color_mode: "cover".into(),
            dynamic_color: false,
            dynamic_background: true,
            audio_reactive: true,
            low_performance_mode: false,
            cover_blur_bg: false,
            cover_blur_amount: 1.5,
            cover_blur_darken: 0.2,
            netease_quality: "exhigh".into(),
            qq_music_quality: "high".into(),
            youtube_quality: "very_high".into(),
            bili_quality: "high".into(),
            youtube_playback_source: "automatic".into(),
            youtube_content_language: String::new(),
            youtube_content_country: String::new(),
            youtube_hide_explicit: false,
            youtube_hide_music_videos: false,
            netease_auto_source_switch: false,
            netease_local_source_fallback: false,
            netease_play_history_sync_enabled: false,
            bili_play_history_sync_enabled: false,
            server_play_history_sync_enabled: false,
            bypass_proxy: true,
            network_proxy_endpoint: String::new(),
            network_doh_endpoint: String::new(),
            internationalization_enabled: false,
            explore_search_history_enabled: true,
            background_image_uri: String::new(),
            background_image_blur: 20.0,
            background_image_alpha: 0.3,
            background_image_dim: 0.0,
            enhanced_advanced_blur: true,
            enhanced_advanced_blur_radius: 36.0,
            dev_mode_enabled: false,
            log_to_file: false,
            log_level: "info".into(),
            max_cache_size: 1024,
            download_name_template: DEFAULT_DOWNLOAD_NAME_TEMPLATE.into(),
            download_dir: String::new(),
            media_cache_dir: String::new(),
            download_parallelism: DEFAULT_DOWNLOAD_PARALLELISM,
            download_auto_fill_metadata: true,
            download_embed_lyrics: false,
            download_follow_playback_quality: true,
            download_netease_quality: "exhigh".into(),
            download_qq_music_quality: "high".into(),
            download_youtube_quality: "high".into(),
            download_bili_quality: "high".into(),
            lt_server_url: "https://neriplayer.hancat.work".into(),
            lt_nickname: String::new(),
            lt_allow_member_control: true,
            lt_auto_pause_on_member_change: true,
            lt_share_audio_links: true,
            volume: 1.0,
            audio_output_device: String::new(),
            audio_exclusive_mode: false,
            playback_speed: 1.0,
            playback_pitch: 1.0,
            vinyl_effect_enabled: false,
            audio_effects: AudioEffectsSettings::default(),
            loudness_gain_mb: 0,
            equalizer_enabled: false,
            equalizer_preset_id: "flat".into(),
            equalizer_bands: vec![0; EQUALIZER_BAND_COUNT],
            desktop_lyrics: serde_json::Value::Object(serde_json::Map::new()),
            karaoke: serde_json::Value::Object(serde_json::Map::new()),
            lyric_word_alignment_enabled: false,
            show_menu_bar_lyrics: false,
            local_lyrics_api_enabled: false,
            local_lyrics_api_port: i32::from(neri_lyrics_api::DEFAULT_PORT),
            shortcut_bindings: serde_json::Value::Object(serde_json::Map::new()),
            global_shortcuts_enabled: false,
        }
    }
}

impl AppSettings {
    /// Normalize persisted preferences to the current format, supported choices and numeric bounds.
    pub fn normalize(&mut self) {
        self.format_version = SETTINGS_FORMAT_VERSION;
        self.dark_mode = normalize_choice(&self.dark_mode, &["system", "dark", "light"], "dark");
        self.theme_color = normalize_theme_color(&self.theme_color);
        self.ui_scale = normalize_ui_scale(f64::from(self.ui_scale));
        self.text_scale = normalize_text_scale(f64::from(self.text_scale));
        self.background_tint = normalize_background_tint(&self.background_tint);
        self.background_tint_strength = self.background_tint_strength.clamp(0, 100);
        self.app_font_family = normalize_font_family(&self.app_font_family);
        self.lyric_font_family = normalize_font_family(&self.lyric_font_family);
        self.locale = normalize_choice(&self.locale, &["zh-CN", "zh-TW", "en", "ja"], "zh-CN");
        self.default_screen = normalize_choice(
            &self.default_screen,
            &["home", "explore", "library"],
            "home",
        );
        self.app_icon = crate::app_icon::known(&self.app_icon).into();
        // 夹到边界会得到用户没填过的端口，超出范围时直接用默认值
        if !(i32::from(neri_lyrics_api::MIN_PORT)..=i32::from(u16::MAX))
            .contains(&self.local_lyrics_api_port)
        {
            self.local_lyrics_api_port = i32::from(neri_lyrics_api::DEFAULT_PORT);
        }
        self.library_tab_order = normalize_library_tab_order(&self.library_tab_order);
        self.track_insight_source =
            normalize_choice(&self.track_insight_source, &["netease", "local"], "netease");
        self.cover_style = normalize_choice(&self.cover_style, &["disc", "card"], "card");
        self.local_library_sort_by = normalize_choice(
            &self.local_library_sort_by,
            &[
                "default", "modified", "title", "artist", "album", "duration",
            ],
            "default",
        );
        self.default_lyric_source = normalize_choice(
            &self.default_lyric_source,
            &[
                "automatic",
                "cloud_music",
                "kugou",
                "qq_music",
                "lrclib",
                "amll_ttml",
            ],
            "automatic",
        );

        if self.crossfade {
            if !self.crossfade_next {
                self.crossfade_next = true;
                self.crossfade_in_duration = self.fade_in_duration;
                self.crossfade_out_duration = self.fade_out_duration;
            }
            self.crossfade = false;
        }

        self.lyric_font_scale = clamp_f32(self.lyric_font_scale, 0.5, 1.6, 1.0);
        self.lyric_translation_scale = clamp_f32(self.lyric_translation_scale, 0.5, 2.0, 1.0);
        self.fade_in_duration = self.fade_in_duration.clamp(0, 10_000);
        self.fade_out_duration = self.fade_out_duration.clamp(0, 10_000);
        self.crossfade_in_duration = self.crossfade_in_duration.clamp(0, 10_000);
        self.crossfade_out_duration = self.crossfade_out_duration.clamp(0, 10_000);
        self.lyric_blur_amount = clamp_f32(self.lyric_blur_amount, 0.0, 8.0, 1.5);
        self.lyric_emphasis_threshold_ms =
            ((self.lyric_emphasis_threshold_ms.clamp(300, 2000) + 25) / 50) * 50;
        for offset in [
            &mut self.cloud_music_offset,
            &mut self.qq_music_offset,
            &mut self.kugou_offset,
            &mut self.lrclib_offset,
            &mut self.amll_ttml_offset,
            &mut self.bili_cc_subtitle_offset,
        ] {
            *offset = normalize_lyric_default_offset(*offset);
        }
        let language = self.bili_cc_subtitle_language.trim();
        self.bili_cc_subtitle_language = if language.len() <= 32
            && language
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            language.to_owned()
        } else {
            String::new()
        };
        self.cover_blur_amount = clamp_f32(self.cover_blur_amount, 0.0, 8.0, 1.5);
        self.cover_blur_darken = clamp_f32(self.cover_blur_darken, 0.0, 1.0, 0.2);
        self.background_image_blur = clamp_f32(self.background_image_blur, 0.0, 100.0, 20.0);
        self.background_image_alpha = clamp_f32(self.background_image_alpha, 0.0, 1.0, 0.3);
        self.background_image_dim = clamp_f32(self.background_image_dim, 0.0, 0.8, 0.0);
        self.enhanced_advanced_blur_radius =
            (clamp_f32(self.enhanced_advanced_blur_radius, 12.0, 64.0, 36.0) / 4.0).round() * 4.0;
        self.max_cache_size = self
            .max_cache_size
            .clamp(MIN_MEDIA_CACHE_SIZE_MB, MAX_MEDIA_CACHE_SIZE_MB);
        self.download_parallelism = self
            .download_parallelism
            .clamp(MIN_DOWNLOAD_PARALLELISM, MAX_DOWNLOAD_PARALLELISM);
        self.volume = clamp_f32(self.volume, 0.0, 1.0, 1.0);
        self.playback_speed = (clamp_f32(self.playback_speed, 0.1, 4.0, 1.0) * 20.0).round() / 20.0;
        self.playback_pitch =
            (clamp_f32(self.playback_pitch, 0.25, 2.0, 1.0) * 20.0).round() / 20.0;
        self.loudness_gain_mb = self.loudness_gain_mb.clamp(0, 1_500);
        self.volume_balance =
            (clamp_f32(self.volume_balance, -1.0, 1.0, 0.0) * 100.0).round() / 100.0;
        let style_bytes =
            serde_json::to_vec(&self.desktop_lyrics).map_or(usize::MAX, |bytes| bytes.len());
        if !self.desktop_lyrics.is_object() || style_bytes > MAX_DESKTOP_LYRICS_STYLE_BYTES {
            self.desktop_lyrics = serde_json::Value::Object(serde_json::Map::new());
        }
        let karaoke_bytes =
            serde_json::to_vec(&self.karaoke).map_or(usize::MAX, |bytes| bytes.len());
        if !self.karaoke.is_object() || karaoke_bytes > MAX_KARAOKE_BYTES {
            self.karaoke = serde_json::Value::Object(serde_json::Map::new());
        }
        let bindings_bytes =
            serde_json::to_vec(&self.shortcut_bindings).map_or(usize::MAX, |bytes| bytes.len());
        if !self.shortcut_bindings.is_object() || bindings_bytes > MAX_SHORTCUT_BINDINGS_BYTES {
            self.shortcut_bindings = serde_json::Value::Object(serde_json::Map::new());
        }

        if self.netease_quality.trim() == "high" {
            self.netease_quality = "higher".into();
        }
        self.netease_quality = normalize_choice(
            &self.netease_quality,
            &[
                "standard", "higher", "exhigh", "lossless", "hires", "jyeffect", "sky", "jymaster",
            ],
            "exhigh",
        );
        self.qq_music_quality = normalize_choice(
            &self.qq_music_quality,
            &["standard", "high", "lossless"],
            "high",
        );
        self.youtube_quality = normalize_choice(
            &self.youtube_quality,
            &["low", "medium", "high", "very_high"],
            "very_high",
        );
        self.bili_quality = normalize_choice(
            &self.bili_quality,
            &["low", "medium", "high", "dolby", "lossless", "hires"],
            "high",
        );
        self.youtube_playback_source =
            normalize_youtube_playback_source(&self.youtube_playback_source);
        self.youtube_content_language = content::normalize_language(&self.youtube_content_language);
        self.youtube_content_country = content::normalize_country(&self.youtube_content_country);
        if self.download_netease_quality.trim() == "high" {
            self.download_netease_quality = "higher".into();
        }
        self.download_netease_quality = normalize_choice(
            &self.download_netease_quality,
            &[
                "standard", "higher", "exhigh", "lossless", "hires", "jyeffect", "sky", "jymaster",
            ],
            "exhigh",
        );
        self.download_qq_music_quality = normalize_choice(
            &self.download_qq_music_quality,
            &["standard", "high", "lossless"],
            "high",
        );
        self.download_youtube_quality = normalize_choice(
            &self.download_youtube_quality,
            &["low", "medium", "high", "very_high"],
            "high",
        );
        self.download_bili_quality = normalize_choice(
            &self.download_bili_quality,
            &["low", "medium", "high", "dolby", "lossless", "hires"],
            "high",
        );
        self.equalizer_preset_id = normalize_equalizer_preset(&self.equalizer_preset_id);
        self.log_level = normalize_choice(
            &self.log_level,
            &["off", "error", "warn", "info", "debug", "trace"],
            "info",
        );

        // 取色方式：旧版 dynamic_color（封面取色开关）迁移到 color_mode；
        // Android 导入语义不同（dynamic_color=true=跟随系统），由导入路径直接写 color_mode
        if self.dynamic_color && (self.color_mode.is_empty() || self.color_mode == "default") {
            self.color_mode = "cover".into();
        }
        self.color_mode =
            normalize_choice(&self.color_mode, &["system", "default", "cover"], "cover");
        self.dynamic_color = false;

        self.background_image_uri = self.background_image_uri.trim().into();
        self.download_name_template =
            non_empty_or_default(&self.download_name_template, DEFAULT_DOWNLOAD_NAME_TEMPLATE);
        self.download_dir = self.download_dir.trim().into();
        self.media_cache_dir = self.media_cache_dir.trim().into();
        self.audio_output_device = self.audio_output_device.trim().into();
        self.lt_server_url = self.lt_server_url.trim().trim_end_matches('/').into();
        self.network_proxy_endpoint = ProxyEndpoint::parse(&self.network_proxy_endpoint)
            .map(|endpoint| endpoint.uri())
            .unwrap_or_default();
        self.network_doh_endpoint = parse_doh_endpoint(&self.network_doh_endpoint)
            .map(String::from)
            .unwrap_or_default();
        self.lt_nickname = self.lt_nickname.trim().into();

        self.equalizer_bands = self
            .equalizer_bands
            .iter()
            .take(EQUALIZER_BAND_COUNT)
            .map(|value| (*value).clamp(-1_500, 1_500))
            .collect();
        self.equalizer_bands.resize(EQUALIZER_BAND_COUNT, 0);
        if self.audio_effects.version == 0 && self.equalizer_enabled {
            let headroom = self.equalizer_bands.iter().copied().fold(0, i32::max);
            self.audio_effects.main.enabled = true;
            self.audio_effects.main.preset_id = "custom".into();
            self.audio_effects.main.sound.parametric_enabled = true;
            self.audio_effects.main.sound.parametric_bands = [60.0, 230.0, 910.0, 3600.0, 14000.0]
                .into_iter()
                .zip(&self.equalizer_bands)
                .map(|(frequency_hz, level)| ParametricEqBand {
                    frequency_hz,
                    gain_db: (*level - headroom) as f32 / 100.0,
                    q: 1.0,
                    ..ParametricEqBand::default()
                })
                .collect();
            self.audio_effects.auto_headroom = false;
        }
        self.equalizer_enabled = false;
        self.audio_effects = self.audio_effects.clone().normalized();
    }

    pub fn normalized(mut self) -> Self {
        self.normalize();
        self
    }
}

fn migrate_audio_display_settings(value: &mut serde_json::Value) -> bool {
    let Some(settings) = value.as_object_mut() else {
        return false;
    };
    let mut migrated = false;
    for (key, legacy_key) in [
        ("showAudioFormat", "showAudioCodec"),
        ("showAudioChannels", "showAudioSpec"),
        ("showAudioSampleRate", "showAudioSpec"),
        ("showAudioBitDepth", "showAudioSpec"),
    ] {
        if !settings.contains_key(key) {
            if let Some(enabled) = settings
                .get(legacy_key)
                .and_then(serde_json::Value::as_bool)
            {
                settings.insert(key.into(), serde_json::Value::Bool(enabled));
                migrated = true;
            }
        }
    }
    migrated
}

pub fn deserialize_app_settings<'de, D>(deserializer: D) -> Result<AppSettings, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut value = serde_json::Value::deserialize(deserializer)?;
    migrate_audio_display_settings(&mut value);
    serde_json::from_value(value).map_err(serde::de::Error::custom)
}

/// 应用数据目录下的键值文件，路径与 tauri-plugin-store 相同。
/// 同一个文件不要再经插件打开：插件退出时会用自己的内存副本覆盖一遍
pub(crate) fn json_store(app: &AppHandle, file: &str) -> AppResult<Arc<JsonStore>> {
    let path = tauri_plugin_store::resolve_store_path(app, file)
        .map_err(|error| AppError::Other(error.to_string()))?;
    Ok(JsonStore::open(path))
}

pub fn load_settings(app: &AppHandle) -> AppResult<SettingsLoadResult> {
    load_settings_from(json_store(app, SETTINGS_STORE_FILE)?.as_ref())
}

fn load_settings_from(store: &JsonStore) -> AppResult<SettingsLoadResult> {
    let Some(mut value) = store.get(SETTINGS_STORE_KEY)? else {
        return Ok(SettingsLoadResult {
            settings: AppSettings::default(),
            persisted: false,
        });
    };

    let migrated = migrate_audio_display_settings(&mut value);
    let mut settings = match serde_json::from_value::<AppSettings>(value) {
        Ok(settings) => settings,
        Err(error) => {
            log::warn!(target: "settings", "普通设置格式无效，回退到默认值: {}", error);
            return Ok(SettingsLoadResult {
                settings: AppSettings::default(),
                persisted: false,
            });
        }
    };
    let before_normalize = settings.clone();
    settings.normalize();
    if migrated || settings != before_normalize {
        persist_settings(store, &settings)?;
    }
    Ok(SettingsLoadResult {
        settings,
        persisted: true,
    })
}

pub fn save_settings(app: &AppHandle, settings: AppSettings) -> AppResult<AppSettings> {
    let normalized = settings.normalized();
    persist_settings(json_store(app, SETTINGS_STORE_FILE)?.as_ref(), &normalized)?;
    // 日志级别可运行时即时调整；文件开关受插件限制需重启生效
    crate::logging::set_runtime_level(crate::logging::parse_level(&normalized.log_level));
    Ok(normalized)
}

/// 页面不在时只改音量这一项
pub fn save_volume(app: &AppHandle, volume: f32) -> AppResult<()> {
    let settings = AppSettings {
        volume,
        ..load_settings(app)?.settings
    };
    save_settings(app, settings).map(drop)
}

fn persist_settings(store: &JsonStore, settings: &AppSettings) -> AppResult<()> {
    store.set(SETTINGS_STORE_KEY, serde_json::to_value(settings)?)?;
    Ok(())
}

/// 歌词来源的默认偏移：按 50ms 对齐并夹到 ±5000ms（Android normalizeLyricDefaultOffsetMs）
///
/// 半步向正无穷取整，与 Kotlin roundToLong、前端 Math.round 一致（-75 → -50）。
fn normalize_lyric_default_offset(value: i32) -> i32 {
    const STEP: f64 = 50.0;
    const RANGE: i32 = 5_000;
    let aligned = (f64::from(value) / STEP + 0.5).floor() * STEP;
    aligned.clamp(f64::from(-RANGE), f64::from(RANGE)) as i32
}

fn clamp_f32(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

fn normalize_font_family(value: &str) -> String {
    static INVALID_CHARACTERS: OnceLock<regex::Regex> = OnceLock::new();
    let invalid = INVALID_CHARACTERS.get_or_init(|| {
        regex::Regex::new(r"[^\p{L}\p{N} ._-]").expect("valid font family character pattern")
    });
    invalid
        .replace_all(value, "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_FONT_FAMILY_CHARS)
        .collect()
}

/// 只留认得的标签并去重；不认得的（别的版本新增的）丢掉，前端按默认顺序补齐其余标签
fn normalize_library_tab_order(order: &[String]) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for key in order.iter().map(|key| key.trim()) {
        if LIBRARY_TAB_KEYS.contains(&key) && !keys.iter().any(|known| known == key) {
            keys.push(key.into());
        }
    }
    keys
}

fn normalize_choice(value: &str, allowed: &[&str], fallback: &str) -> String {
    let normalized = value.trim();
    if allowed.contains(&normalized) {
        normalized.into()
    } else {
        fallback.into()
    }
}

fn normalize_theme_color(value: &str) -> String {
    let normalized = value.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "purple" | "teal" | "blue" | "rose" | "olive" | "brown" | "orange" | "green"
        | "graphite" => normalized,
        "#6750a4" => "purple".into(),
        _ => "purple".into(),
    }
}

fn normalize_equalizer_preset(value: &str) -> String {
    normalize_choice(
        value,
        &[
            "flat",
            "acoustic",
            "bass_boost",
            "bass_reduce",
            "classical",
            "club",
            "dance",
            "deep",
            "electronic",
            "hip_hop",
            "folk",
            "jazz",
            "latin",
            "loudness",
            "lounge",
            "piano",
            "pop",
            "rnb",
            "rock",
            "small_speakers",
            "spoken_word",
            "treble_boost",
            "treble_reduce",
            "vocal_boost",
            "custom",
        ],
        "flat",
    )
}

fn normalize_youtube_playback_source(value: &str) -> String {
    let normalized = value.trim().to_ascii_lowercase();
    let canonical = match normalized.as_str() {
        "vision_os" => "visionos",
        "androidvr" => "android_vr",
        "creator" => "web_creator",
        value => value,
    };
    normalize_choice(
        canonical,
        &[
            "automatic",
            "visionos",
            "android_vr",
            "web_remix",
            "tv_html5",
            "web_creator",
        ],
        "automatic",
    )
}

fn non_empty_or_default(value: &str, fallback: &str) -> String {
    let normalized = value.trim();
    if normalized.is_empty() {
        fallback.into()
    } else {
        normalized.into()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn library_tab_order_round_trips_and_drops_unknown_tabs() {
        let defaults: super::AppSettings = serde_json::from_str("{}").unwrap();
        assert!(defaults.library_tab_order.is_empty());

        let mut settings: super::AppSettings = serde_json::from_value(serde_json::json!({
            "libraryTabOrder": ["my_music", " favorite ", "unknown_tab", "bilibili", "favorite", 7, null],
            "defaultScreen": "library"
        }))
        .unwrap();
        settings.normalize();
        assert_eq!(
            settings.library_tab_order,
            vec!["my_music", "favorite", "bilibili"]
        );

        let serialized = serde_json::to_value(&settings).unwrap();
        assert_eq!(
            serialized["libraryTabOrder"],
            serde_json::json!(["my_music", "favorite", "bilibili"])
        );
        let reloaded: super::AppSettings = serde_json::from_value(serialized).unwrap();
        assert_eq!(reloaded, settings);
    }

    #[test]
    fn malformed_library_tab_order_keeps_other_settings() {
        // 这一项类型不对时只当没设置，不能让整份设置读失败、回退默认值
        for malformed in [
            serde_json::json!("favorite,local"),
            serde_json::json!({ "0": "favorite" }),
            serde_json::json!(42),
        ] {
            let mut settings: super::AppSettings = serde_json::from_value(serde_json::json!({
                "libraryTabOrder": malformed,
                "defaultScreen": "library",
                "closeToTray": false
            }))
            .unwrap();
            settings.normalize();
            assert!(settings.library_tab_order.is_empty());
            assert_eq!(settings.default_screen, "library");
            assert!(!settings.close_to_tray);
        }
    }

    #[test]
    fn every_frontend_theme_preset_survives_normalization() {
        // 回归：前端新增的 graphite 预设曾被后端规范化成 purple，保存后重启又变回紫色
        for key in [
            "purple", "blue", "teal", "green", "olive", "orange", "rose", "brown", "graphite",
        ] {
            assert_eq!(super::normalize_theme_color(key), key);
        }
        assert_eq!(super::normalize_theme_color("unknown"), "purple");
    }

    #[test]
    fn network_endpoints_are_canonicalized_and_invalid_values_turn_them_off() {
        let defaults: super::AppSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.network_proxy_endpoint, "");
        assert_eq!(defaults.network_doh_endpoint, "");

        let settings: super::AppSettings = serde_json::from_value(serde_json::json!({
            "networkProxyEndpoint": " SOCKS5://[2001:0db8::1]:1080 ",
            "networkDohEndpoint": " https://dns.google/dns-query ",
        }))
        .unwrap();
        let normalized = settings.normalized();
        assert_eq!(
            normalized.network_proxy_endpoint,
            "socks5://[2001:db8::1]:1080"
        );
        assert_eq!(
            normalized.network_doh_endpoint,
            "https://dns.google/dns-query"
        );

        let settings: super::AppSettings = serde_json::from_value(serde_json::json!({
            "networkProxyEndpoint": "http://user@proxy.example:8080",
            "networkDohEndpoint": "http://resolver.example/dns-query",
        }))
        .unwrap();
        let normalized = settings.normalized();
        assert_eq!(normalized.network_proxy_endpoint, "");
        assert_eq!(normalized.network_doh_endpoint, "");
    }

    #[test]
    fn lightweight_mode_is_on_unless_the_settings_say_otherwise() {
        let mut settings: AppSettings = serde_json::from_str(r#"{"closeToTray":true}"#).unwrap();
        assert!(settings.lightweight_mode);
        settings.lightweight_mode = false;
        let saved = serde_json::to_value(settings).unwrap();
        assert_eq!(saved["lightweightMode"], false);
        let loaded: AppSettings = serde_json::from_value(saved).unwrap();
        assert!(!loaded.normalized().lightweight_mode);
    }

    #[test]
    fn library_interaction_preferences_default_for_old_settings() {
        let settings: super::AppSettings = serde_json::from_str("{}").unwrap();
        assert!(!settings.double_click_play);
        assert_eq!(settings.local_library_sort_by, "default");
        assert!(!settings.local_library_sort_descending);
    }

    #[test]
    fn library_interaction_preferences_survive_json_round_trip() {
        for sort_by in [
            "default", "modified", "title", "artist", "album", "duration",
        ] {
            let settings: super::AppSettings = serde_json::from_value(serde_json::json!({
                "doubleClickPlay": true,
                "localLibrarySortBy": sort_by,
                "localLibrarySortDescending": true,
            }))
            .unwrap();
            let serialized = serde_json::to_value(settings.normalized()).unwrap();
            assert_eq!(serialized["doubleClickPlay"], true);
            assert_eq!(serialized["localLibrarySortBy"], sort_by);
            assert_eq!(serialized["localLibrarySortDescending"], true);
            let reloaded: super::AppSettings = serde_json::from_value(serialized).unwrap();
            assert!(reloaded.double_click_play);
            assert_eq!(reloaded.local_library_sort_by, sort_by);
            assert!(reloaded.local_library_sort_descending);
        }
    }

    #[test]
    fn invalid_local_library_sort_falls_back_without_resetting_other_preferences() {
        let settings: super::AppSettings = serde_json::from_value(serde_json::json!({
            "doubleClickPlay": true,
            "localLibrarySortBy": "unsupported",
            "localLibrarySortDescending": true,
        }))
        .unwrap();
        let normalized = settings.normalized();
        assert_eq!(normalized.local_library_sort_by, "default");
        assert!(normalized.double_click_play);
        assert!(normalized.local_library_sort_descending);
    }

    #[test]
    fn audio_effects_defaults_are_exported_as_typed_settings() {
        let value = serde_json::to_value(super::AppSettings::default()).unwrap();
        assert_eq!(value["audioEffects"]["version"], 2);
        assert_eq!(
            value["audioEffects"]["main"]["sound"]["equalizerBandsDb"]
                .as_array()
                .map(Vec::len),
            Some(10)
        );
        assert_eq!(value["vinylEffectEnabled"], false);
    }

    #[test]
    fn legacy_five_band_settings_migrate_once_without_double_equalization() {
        let mut settings: super::AppSettings = serde_json::from_value(serde_json::json!({
            "equalizerEnabled": true, "equalizerBands": [600, 0, -300, 300, 100],
        }))
        .unwrap();
        assert_eq!(settings.audio_effects.version, 0);
        settings.normalize();
        assert!(!settings.equalizer_enabled);
        assert!(settings.audio_effects.main.enabled);
        assert!(!settings.audio_effects.auto_headroom);
        let bands = &settings.audio_effects.main.sound.parametric_bands;
        assert_eq!(
            bands
                .iter()
                .map(|band| band.frequency_hz)
                .collect::<Vec<_>>(),
            vec![60.0, 230.0, 910.0, 3600.0, 14000.0]
        );
        assert_eq!(
            bands.iter().map(|band| band.gain_db).collect::<Vec<_>>(),
            vec![0.0, -6.0, -9.0, -3.0, -5.0]
        );
        settings.audio_effects.main.enabled = false;
        settings.equalizer_enabled = true;
        settings.normalize();
        assert!(
            !settings.audio_effects.main.enabled,
            "新版保存后不能因legacy字段重新开启"
        );
        assert!(
            !settings.equalizer_enabled,
            "新版配置必须禁用旧均衡器以避免叠加"
        );
    }

    #[test]
    fn legacy_extreme_bands_keep_the_full_thirty_db_attenuation() {
        let mut settings: super::AppSettings = serde_json::from_value(serde_json::json!({
            "equalizerEnabled": true, "equalizerBands": [1500, -1500, 0, 1500, -1500],
        }))
        .unwrap();
        settings.normalize();
        assert_eq!(
            settings
                .audio_effects
                .main
                .sound
                .parametric_bands
                .iter()
                .map(|band| band.gain_db)
                .collect::<Vec<_>>(),
            vec![0.0, -30.0, -15.0, 0.0, -30.0]
        );
        assert!(!settings.equalizer_enabled && !settings.audio_effects.auto_headroom);
    }
    #[test]
    fn audio_ratios_use_android_ranges_steps_and_legacy_defaults() {
        let settings: AppSettings = serde_json::from_str("{}").unwrap();
        let value = serde_json::to_value(settings.normalized()).unwrap();
        assert_eq!(value["playbackPitch"], serde_json::json!(1.0));
        for (speed, pitch, expected_speed, expected_pitch) in [
            (0.01, 0.1, 0.1, 0.25),
            (4.5, 2.5, 4.0, 2.0),
            (1.234, 0.876, 1.25, 0.9),
        ] {
            let settings: AppSettings = serde_json::from_value(serde_json::json!({
                "playbackSpeed": speed, "playbackPitch": pitch,
            }))
            .unwrap();
            let value = serde_json::to_value(settings.normalized()).unwrap();
            assert!((value["playbackSpeed"].as_f64().unwrap() - expected_speed).abs() < 1e-5);
            assert!((value["playbackPitch"].as_f64().unwrap() - expected_pitch).abs() < 1e-5);
        }
    }

    #[test]
    fn audio_display_settings_new_defaults_show_bitrate_and_format() {
        let settings: AppSettings = serde_json::from_str("{}").expect("new settings");
        assert!(settings.show_audio_bitrate);
        assert!(settings.show_audio_format);
        assert!(!settings.show_audio_channels);
        assert!(!settings.show_audio_sample_rate);
        assert!(!settings.show_audio_bit_depth);
        assert!(!settings.show_quality_switch);
    }

    #[test]
    fn audio_display_settings_preserve_legacy_groups_and_explicit_new_values() {
        for enabled in [false, true] {
            let mut value = serde_json::json!({
                "showAudioCodec": enabled,
                "showAudioSpec": enabled,
                "showQualitySwitch": enabled,
            });
            assert!(super::migrate_audio_display_settings(&mut value));
            let settings: AppSettings = serde_json::from_value(value).expect("legacy settings");
            assert!(settings.show_audio_bitrate);
            assert_eq!(settings.show_audio_format, enabled);
            assert_eq!(settings.show_audio_channels, enabled);
            assert_eq!(settings.show_audio_sample_rate, enabled);
            assert_eq!(settings.show_audio_bit_depth, enabled);
            assert_eq!(settings.show_quality_switch, enabled);
        }
        let mut value = serde_json::json!({
            "showAudioCodec": true, "showAudioSpec": true,
            "showAudioBitrate": false, "showAudioFormat": false,
            "showAudioChannels": false, "showAudioSampleRate": true,
            "showAudioBitDepth": false,
        });
        assert!(!super::migrate_audio_display_settings(&mut value));
        let settings: AppSettings = serde_json::from_value(value.clone()).expect("new settings");
        assert!(!settings.show_audio_bitrate);
        assert!(!settings.show_audio_format);
        assert!(!settings.show_audio_channels);
        assert!(settings.show_audio_sample_rate);
        assert!(!settings.show_audio_bit_depth);
        let serialized = serde_json::to_value(settings).expect("serialized settings");
        for key in [
            "showAudioBitrate",
            "showAudioFormat",
            "showAudioChannels",
            "showAudioSampleRate",
            "showAudioBitDepth",
        ] {
            assert_eq!(serialized[key], value[key]);
        }
    }

    #[test]
    fn audio_display_settings_config_deserialization_migrates_old_preferences() {
        #[derive(serde::Deserialize)]
        struct Config {
            #[serde(deserialize_with = "super::deserialize_app_settings")]
            settings: AppSettings,
        }
        let config: Config = serde_json::from_value(serde_json::json!({
            "settings": { "showAudioCodec": true, "showAudioSpec": false, "showQualitySwitch": true }
        })).expect("legacy config");
        assert!(config.settings.show_audio_format);
        assert!(!config.settings.show_audio_channels);
        assert!(!config.settings.show_audio_sample_rate);
        assert!(!config.settings.show_audio_bit_depth);
        assert!(config.settings.show_quality_switch);
    }

    #[test]
    fn download_settings_adopt_android_defaults_for_old_snapshots() {
        let settings: AppSettings = serde_json::from_str("{}").expect("old settings");
        assert_eq!(settings.download_parallelism, 6);
        assert!(settings.download_auto_fill_metadata);
        assert!(!settings.download_embed_lyrics);
        assert!(settings.download_follow_playback_quality);
        assert_eq!(settings.download_netease_quality, "exhigh");
        assert_eq!(settings.download_youtube_quality, "high");
        assert_eq!(settings.download_bili_quality, "high");
        assert_eq!(
            settings.download_name_template,
            "%title% - %artist% - %album% - %source%"
        );
    }

    #[test]
    fn download_settings_normalize_and_round_trip() {
        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "downloadParallelism": 99,
            "downloadAutoFillMetadata": false,
            "downloadEmbedLyrics": true,
            "downloadFollowPlaybackQuality": false,
            "downloadNeteaseQuality": " lossless ",
            "downloadYoutubeQuality": "invalid",
            "downloadBiliQuality": "hires",
            "downloadNameTemplate": " {artist} - {title} ",
            "downloadDir": " E:\\Music ",
        }))
        .expect("download settings");
        let json = serde_json::to_value(settings.normalized()).expect("settings");
        assert_eq!(json["downloadParallelism"], 8);
        assert_eq!(json["downloadAutoFillMetadata"], false);
        assert_eq!(json["downloadEmbedLyrics"], true);
        assert_eq!(json["downloadFollowPlaybackQuality"], false);
        assert_eq!(json["downloadNeteaseQuality"], "lossless");
        assert_eq!(json["downloadYoutubeQuality"], "high");
        assert_eq!(json["downloadBiliQuality"], "hires");
        assert_eq!(json["downloadNameTemplate"], "{artist} - {title}");
        assert_eq!(json["downloadDir"], "E:\\Music");
        let restored: AppSettings =
            serde_json::from_value(json.clone()).expect("restored settings");
        assert_eq!(serde_json::to_value(restored).expect("restored JSON"), json);
        let mut settings = AppSettings {
            download_parallelism: 0,
            ..AppSettings::default()
        };
        settings.normalize();
        assert_eq!(settings.download_parallelism, 1);
    }

    #[test]
    fn download_netease_quality_alias_normalizes_to_android_canonical_value() {
        for value in ["high", " high ", "higher", " higher "] {
            let mut settings = AppSettings {
                download_netease_quality: value.into(),
                ..AppSettings::default()
            };
            settings.normalize();
            assert_eq!(settings.download_netease_quality, "higher");
        }
    }

    #[test]
    fn android_alignment_output_device_settings_are_backward_compatible() {
        let mut settings: AppSettings = serde_json::from_str("{}").expect("old settings");
        assert_eq!(settings.audio_output_device, "");
        assert!(!settings.audio_exclusive_mode);
        settings.audio_output_device = "  Headphones  ".into();
        settings.normalize();
        assert_eq!(settings.audio_output_device, "Headphones");
        let json = serde_json::to_value(&settings).expect("settings");
        assert_eq!(json["audioOutputDevice"], "Headphones");
        assert_eq!(json["audioExclusiveMode"], false);
    }

    use super::{
        load_settings_from, persist_settings, AppSettings, JsonStore, MAX_MEDIA_CACHE_SIZE_MB,
        MIN_MEDIA_CACHE_SIZE_MB, SETTINGS_STORE_FILE, SETTINGS_STORE_KEY,
    };

    #[test]
    fn lyric_translation_scale_defaults_and_normalizes_independently() {
        let old: AppSettings = serde_json::from_str("{}").expect("old settings");
        assert_eq!(old.lyric_translation_scale, 1.0);
        for (value, expected) in [
            (-1.0, 0.5),
            (0.5, 0.5),
            (1.25, 1.25),
            (2.0, 2.0),
            (3.0, 2.0),
            (f32::NAN, 1.0),
            (f32::INFINITY, 1.0),
            (f32::NEG_INFINITY, 1.0),
        ] {
            let mut settings = AppSettings {
                lyric_translation_scale: value,
                lyric_font_scale: 1.25,
                show_romanization: true,
                ..AppSettings::default()
            };
            settings.normalize();
            assert_eq!(settings.lyric_translation_scale, expected, "{value}");
            assert_eq!(settings.lyric_font_scale, 1.25);
            assert!(settings.show_romanization);
        }
    }

    #[test]
    fn lyric_translation_scale_bad_types_keep_other_settings() {
        for value in [
            serde_json::json!("1.5"),
            serde_json::Value::Null,
            serde_json::json!(true),
            serde_json::json!([]),
            serde_json::json!({}),
        ] {
            let settings: AppSettings = serde_json::from_value(serde_json::json!({
                "lyricTranslationScale": value, "lyricFontScale": 1.25, "locale": "ja",
            }))
            .expect("invalid translation scale must not discard the settings payload");
            assert_eq!(settings.lyric_translation_scale, 1.0);
            assert_eq!(settings.lyric_font_scale, 1.25);
            assert_eq!(settings.locale, "ja");
        }
    }

    #[test]
    fn appearance_text_scale_and_background_tint_default_and_normalize() {
        let old: AppSettings = serde_json::from_value(serde_json::json!({ "locale": "ja" }))
            .expect("old snapshots without appearance fields must load");
        assert_eq!(old.text_scale, 100);
        assert_eq!(old.background_tint, "accent");
        assert_eq!(old.background_tint_strength, 12);

        let mut parsed: AppSettings = serde_json::from_value(serde_json::json!({
            "textScale": 127.4, "backgroundTint": " #A0B1C2 ", "backgroundTintStrength": 250.6,
            "locale": "ja",
        }))
        .expect("numeric appearance values must not discard the payload");
        parsed.normalize();
        assert_eq!(parsed.text_scale, 125);
        assert_eq!(parsed.background_tint, "#a0b1c2");
        assert_eq!(parsed.background_tint_strength, 100);
        assert_eq!(parsed.locale, "ja");

        let mut bad: AppSettings = serde_json::from_value(serde_json::json!({
            "textScale": "huge", "backgroundTint": "red", "backgroundTintStrength": [1],
        }))
        .expect("bad appearance types fall back per field");
        bad.normalize();
        assert_eq!(bad.text_scale, 100);
        assert_eq!(bad.background_tint, "accent");
        assert_eq!(bad.background_tint_strength, 12);
        assert_eq!(super::normalize_text_scale(10.0), 85);
        assert_eq!(super::normalize_text_scale(f64::NAN), 100);
    }

    #[test]
    fn lyric_translation_scale_survives_save_and_config_round_trip() {
        #[derive(serde::Deserialize, serde::Serialize)]
        struct Config {
            #[serde(deserialize_with = "super::deserialize_app_settings")]
            settings: AppSettings,
        }
        for (value, expected) in [
            (-1.0, 0.5),
            (0.5, 0.5),
            (1.25, 1.25),
            (2.0, 2.0),
            (3.0, 2.0),
        ] {
            let config: Config = serde_json::from_value(serde_json::json!({
                "settings": { "lyricTranslationScale": value, "lyricFontScale": 1.25 },
            }))
            .expect("translation scale config");
            let settings = config.settings.normalized();
            assert_eq!(settings.lyric_translation_scale, expected);
            let saved = serde_json::to_value(&settings).expect("saved settings");
            let restored: AppSettings =
                serde_json::from_value(saved.clone()).expect("restored settings");
            assert_eq!(
                serde_json::to_value(restored.normalized()).expect("restored JSON"),
                saved
            );
            let exported = serde_json::to_value(Config { settings }).expect("exported config");
            let imported: Config =
                serde_json::from_value(exported.clone()).expect("imported config");
            assert_eq!(
                serde_json::to_value(imported).expect("imported JSON"),
                exported
            );
        }
    }

    #[test]
    fn ui_scale_defaults_for_old_snapshots_and_normalizes_raw_numbers() {
        let old: AppSettings = serde_json::from_str("{}").expect("old settings");
        assert_eq!(old.ui_scale, 100);
        for (value, expected) in [
            (-f64::MAX, 25),
            (-1.0, 25),
            (0.0, 25),
            (24.9, 25),
            (25.0, 25),
            (27.49, 25),
            (27.5, 30),
            (74.9, 75),
            (75.0, 75),
            (77.49, 75),
            (77.5, 80),
            (100.0, 100),
            (122.49, 120),
            (122.5, 125),
            (127.4, 125),
            (127.5, 130),
            (197.49, 195),
            (197.5, 200),
            (200.0, 200),
            (200.1, 200),
            (202.5, 205),
            (997.49, 995),
            (997.5, 1000),
            (1000.0, 1000),
            (1000.1, 1000),
            (f64::MAX, 1000),
            (f64::NAN, 100),
            (f64::INFINITY, 100),
            (f64::NEG_INFINITY, 100),
        ] {
            assert_eq!(super::normalize_ui_scale(value), expected, "{value}");
        }
        for value in (25..=1000).step_by(5) {
            let mut settings = AppSettings {
                ui_scale: value,
                ..AppSettings::default()
            };
            settings.normalize();
            assert_eq!(settings.ui_scale, value);
        }
        let mut settings = AppSettings {
            ui_scale: 127,
            ..AppSettings::default()
        };
        settings.normalize();
        assert_eq!(settings.ui_scale, 125);
    }

    #[test]
    fn ui_scale_deserialization_recovers_bad_types_without_resetting_other_settings() {
        for value in [
            serde_json::json!("150"),
            serde_json::json!(""),
            serde_json::Value::Null,
            serde_json::json!(true),
            serde_json::json!(false),
            serde_json::json!([]),
            serde_json::json!([150]),
            serde_json::json!({ "value": 150 }),
        ] {
            let settings: AppSettings = serde_json::from_value(serde_json::json!({
                "uiScale": value, "locale": "ja", "lyricFontScale": 1.25,
            }))
            .expect("bad scale must not reject the whole settings payload");
            assert_eq!(settings.ui_scale, 100);
            assert_eq!(settings.locale, "ja");
            assert_eq!(settings.lyric_font_scale, 1.25);
        }
    }

    #[test]
    fn ui_scale_survives_settings_save_and_config_export_round_trip() {
        #[derive(serde::Deserialize, serde::Serialize)]
        struct Config {
            #[serde(deserialize_with = "super::deserialize_app_settings")]
            settings: AppSettings,
        }
        for (value, expected) in [
            (24.9, 25),
            (27.5, 30),
            (74.9, 75),
            (127.4, 125),
            (127.5, 130),
            (200.0, 200),
            (227.4, 225),
            (1001.0, 1000),
        ] {
            let config: Config = serde_json::from_value(serde_json::json!({
                "settings": { "uiScale": value, "lyricFontScale": 1.25 },
            }))
            .expect("UI scale config");
            let settings = config.settings.normalized();
            assert_eq!(settings.ui_scale, expected);
            let saved = serde_json::to_value(&settings).expect("saved settings");
            assert_eq!(saved["uiScale"], expected);
            let restored: AppSettings =
                serde_json::from_value(saved.clone()).expect("restored settings");
            assert_eq!(
                serde_json::to_value(restored.normalized()).expect("restored JSON"),
                saved
            );
            let exported = serde_json::to_value(Config { settings }).expect("exported config");
            let imported: Config =
                serde_json::from_value(exported.clone()).expect("imported config");
            assert_eq!(
                serde_json::to_value(imported).expect("imported JSON"),
                exported
            );
        }
    }

    #[test]
    fn font_settings_default_for_old_snapshots() {
        let old: AppSettings = serde_json::from_str("{}").expect("old settings");
        let settings = serde_json::to_value(old.normalized()).expect("default settings");
        assert_eq!(settings["appFontFamily"], "");
        assert_eq!(settings["lyricFontFamily"], "");
    }

    #[test]
    fn font_settings_sanitize_css_and_limit_unicode_characters() {
        for (value, expected) in [
            ("  Noto  Sans SC  ".to_string(), "Noto Sans SC".to_string()),
            (
                "思源黑体.1-_ Regular".to_string(),
                "思源黑体.1-_ Regular".to_string(),
            ),
            ("A\"; color:red/*x*/".to_string(), "A colorredx".to_string()),
            ("Noto\tSans\nSC".to_string(), "NotoSansSC".to_string()),
            ("x".repeat(80), "x".repeat(64)),
            ("𠮷".repeat(80), "𠮷".repeat(64)),
        ] {
            let settings: AppSettings = serde_json::from_value(serde_json::json!({
                "appFontFamily": value,
                "lyricFontFamily": value,
            }))
            .expect("font settings");
            let saved = serde_json::to_value(settings.normalized()).expect("saved font settings");
            assert_eq!(saved["appFontFamily"], expected);
            assert_eq!(saved["lyricFontFamily"], expected);
            let restored: AppSettings =
                serde_json::from_value(saved).expect("restored font settings");
            let restored = serde_json::to_value(restored.normalized()).expect("restored font JSON");
            assert_eq!(restored["appFontFamily"], expected);
            assert_eq!(restored["lyricFontFamily"], expected);
        }
    }

    #[test]
    fn font_settings_survive_config_import_and_export() {
        #[derive(serde::Deserialize, serde::Serialize)]
        struct Config {
            #[serde(deserialize_with = "super::deserialize_app_settings")]
            settings: AppSettings,
        }
        let config: Config = serde_json::from_value(serde_json::json!({
            "settings": {
                "appFontFamily": "思源黑体",
                "lyricFontFamily": "Noto Serif SC",
                "lyricFontScale": 1.25,
            }
        }))
        .expect("font config");
        let exported = serde_json::to_value(config).expect("exported config");
        assert_eq!(exported["settings"]["appFontFamily"], "思源黑体");
        assert_eq!(exported["settings"]["lyricFontFamily"], "Noto Serif SC");
        assert_eq!(exported["settings"]["lyricFontScale"], 1.25);
        let imported: Config = serde_json::from_value(exported.clone()).expect("imported config");
        assert_eq!(
            serde_json::to_value(imported).expect("imported JSON"),
            exported
        );
    }

    #[test]
    fn lyric_emphasis_threshold_defaults_and_normalizes_for_config_round_trip() {
        let old: AppSettings = serde_json::from_str("{}").expect("old settings");
        let defaults = serde_json::to_value(old.normalized()).expect("default settings");
        assert_eq!(defaults["lyricEmphasisThresholdMs"], 700);
        for (value, expected) in [
            (-1.0, 300),
            (299.0, 300),
            (300.0, 300),
            (324.6, 350),
            (325.0, 350),
            (724.4, 700),
            (724.6, 750),
            (725.0, 750),
            (2000.0, 2000),
            (2001.0, 2000),
        ] {
            let settings: AppSettings = serde_json::from_value(serde_json::json!({
                "lyricEmphasisThresholdMs": value,
            }))
            .expect("long-note settings");
            let saved = serde_json::to_value(settings.normalized()).expect("saved settings");
            assert_eq!(saved["lyricEmphasisThresholdMs"], expected);
            let restored: AppSettings = serde_json::from_value(saved).expect("restored settings");
            let restored = serde_json::to_value(restored.normalized()).expect("restored settings");
            assert_eq!(restored["lyricEmphasisThresholdMs"], expected);
        }
    }

    #[test]
    fn mood_recognition_is_on_by_default_and_unknown_sources_fall_back() {
        let old: AppSettings = serde_json::from_str("{}").expect("old settings");
        assert!(old.track_mood_enabled);
        for (value, expected) in [
            ("local", "local"),
            ("netease", "netease"),
            ("qq", "netease"),
        ] {
            let settings: AppSettings = serde_json::from_value(serde_json::json!({
                "trackMoodEnabled": false, "trackInsightSource": value
            }))
            .expect("mood settings");
            let json = serde_json::to_value(settings.normalized()).expect("settings");
            assert_eq!(json["trackMoodEnabled"], false);
            assert_eq!(json["trackInsightSource"], expected);
        }
    }

    #[test]
    fn bili_sponsor_block_is_opt_in_and_survives_a_round_trip() {
        let old: AppSettings = serde_json::from_str("{}").expect("old settings");
        assert!(!old.bili_sponsor_block_enabled);

        let settings: AppSettings =
            serde_json::from_value(serde_json::json!({ "biliSponsorBlockEnabled": true }))
                .expect("sponsor block settings");
        let json = serde_json::to_value(settings.normalized()).expect("settings");
        assert_eq!(json["biliSponsorBlockEnabled"], true);
    }

    #[test]
    fn playback_source_settings_are_backward_compatible() {
        let old: AppSettings = serde_json::from_str("{}").expect("old settings");
        assert_eq!(old.youtube_playback_source, "automatic");
        assert!(!old.netease_auto_source_switch);
        assert!(!old.netease_local_source_fallback);

        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "youtubePlaybackSource": " Web_Remix ",
            "neteaseAutoSourceSwitch": true,
            "neteaseLocalSourceFallback": true,
        }))
        .expect("playback source settings");
        let json = serde_json::to_value(settings.normalized()).expect("settings");
        assert_eq!(json["youtubePlaybackSource"], "web_remix");
        assert_eq!(json["neteaseAutoSourceSwitch"], true);
        assert_eq!(json["neteaseLocalSourceFallback"], true);
    }

    #[test]
    fn play_history_sync_is_off_until_the_user_turns_it_on() {
        let old: AppSettings = serde_json::from_str("{}").expect("old settings");
        assert!(!old.netease_play_history_sync_enabled);
        assert!(!old.bili_play_history_sync_enabled);
        assert!(!old.server_play_history_sync_enabled);

        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "neteasePlayHistorySyncEnabled": true,
            "biliPlayHistorySyncEnabled": true,
            "serverPlayHistorySyncEnabled": true,
        }))
        .expect("play history settings");
        let json = serde_json::to_value(settings.normalized()).expect("settings");
        assert_eq!(json["neteasePlayHistorySyncEnabled"], true);
        assert_eq!(json["biliPlayHistorySyncEnabled"], true);
        assert_eq!(json["serverPlayHistorySyncEnabled"], true);
    }

    #[test]
    fn youtube_content_preferences_keep_android_choices_and_drop_unknown_ones() {
        let old: AppSettings = serde_json::from_str("{}").expect("old settings");
        assert_eq!(old.youtube_content_language, "");
        assert_eq!(old.youtube_content_country, "");
        assert!(!old.youtube_hide_explicit);
        assert!(!old.youtube_hide_music_videos);

        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "youtubeContentLanguage": " pt-BR ",
            "youtubeContentCountry": "CA",
            "youtubeHideExplicit": true,
            "youtubeHideMusicVideos": true,
        }))
        .expect("content settings");
        let json = serde_json::to_value(settings.normalized()).expect("settings");
        assert_eq!(json["youtubeContentLanguage"], "pt-BR");
        assert_eq!(json["youtubeContentCountry"], "CA");
        assert_eq!(json["youtubeHideExplicit"], true);
        assert_eq!(json["youtubeHideMusicVideos"], true);

        // gl=CN 只会拿到空目录，导入的 CN 回到自动推导
        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "youtubeContentLanguage": "tlh",
            "youtubeContentCountry": "CN",
        }))
        .expect("content settings");
        let settings = settings.normalized();
        assert_eq!(settings.youtube_content_language, "");
        assert_eq!(settings.youtube_content_country, "");
    }

    #[test]
    fn youtube_playback_source_normalization_matches_android() {
        for (value, expected) in [
            ("automatic", "automatic"),
            (" VISION_OS ", "visionos"),
            ("visionos", "visionos"),
            ("AndroidVR", "android_vr"),
            ("android_vr", "android_vr"),
            ("web_remix", "web_remix"),
            ("tv_html5", "tv_html5"),
            ("Creator", "web_creator"),
            ("web_creator", "web_creator"),
            ("invalid", "automatic"),
            ("", "automatic"),
        ] {
            let mut settings = AppSettings {
                youtube_playback_source: value.into(),
                ..AppSettings::default()
            };
            settings.normalize();
            assert_eq!(settings.youtube_playback_source, expected, "{value}");
        }
    }

    #[test]
    fn fractional_integer_settings_are_rounded_instead_of_rejecting_the_save() {
        let settings: AppSettings = serde_json::from_value(serde_json::json!({
            "fadeInDuration": 500.5,
            "fadeOutDuration": 249.4,
            "crossfadeInDuration": 1200.6,
            "cloudMusicOffset": -12.5,
            "maxCacheSize": 1049.2,
            "loudnessGainMb": 10.7,
            "equalizerBands": [1.4, -2.6, 0, 3.5, 4],
            "lyricFontScale": 1.25,
        }))
        .expect("fractional numbers must not reject the whole settings payload");
        assert_eq!(settings.fade_in_duration, 501);
        assert_eq!(settings.fade_out_duration, 249);
        assert_eq!(settings.crossfade_in_duration, 1201);
        assert_eq!(settings.cloud_music_offset, -13);
        assert_eq!(settings.max_cache_size, 1049);
        assert_eq!(settings.loudness_gain_mb, 11);
        assert_eq!(settings.equalizer_bands, vec![1, -3, 0, 4, 4]);
        assert!(serde_json::from_value::<AppSettings>(
            serde_json::json!({ "fadeInDuration": "fast" })
        )
        .is_err());
    }

    #[test]
    fn lyric_default_offsets_follow_android_step_and_range() {
        let mut settings = AppSettings {
            cloud_music_offset: 1_024,
            qq_music_offset: -26,
            kugou_offset: 9_000,
            lrclib_offset: -7_500,
            amll_ttml_offset: -75,
            ..AppSettings::default()
        };
        settings.normalize();
        assert_eq!(settings.cloud_music_offset, 1_000);
        assert_eq!(settings.qq_music_offset, -50);
        assert_eq!(settings.kugou_offset, 5_000);
        assert_eq!(settings.lrclib_offset, -5_000);
        assert_eq!(
            settings.amll_ttml_offset, -50,
            "半步向正无穷取整，与 Android/前端一致"
        );
        let missing: AppSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(
            (
                missing.kugou_offset,
                missing.lrclib_offset,
                missing.amll_ttml_offset
            ),
            (0, 0, 0),
            "旧配置没有这些字段时按 Android 默认 0",
        );
    }

    #[test]
    fn volume_balance_is_clamped_and_rounded_like_android() {
        for (value, expected) in [
            (0.354f32, 0.35f32),
            (-0.35, -0.35),
            (1.7, 1.0),
            (-3.0, -1.0),
            (f32::NAN, 0.0),
        ] {
            let mut settings = AppSettings {
                volume_balance: value,
                ..AppSettings::default()
            };
            settings.normalize();
            assert_eq!(settings.volume_balance, expected, "{value}");
        }
        let missing: AppSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(missing.volume_balance, 0.0, "旧配置没有这个字段时居中");
    }

    #[test]
    fn desktop_lyrics_style_is_kept_as_an_object_and_bounded() {
        let missing: AppSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(
            missing.desktop_lyrics,
            serde_json::json!({}),
            "旧配置没有这个字段时为空对象，前端补默认值"
        );
        let mut kept: AppSettings = serde_json::from_value(serde_json::json!({
            "desktopLyrics": { "layout": "double", "fontSize": 40, "bounds": { "x": 10, "y": 20, "width": 900, "height": 180 } }
        }))
        .unwrap();
        kept.normalize();
        assert_eq!(kept.desktop_lyrics["layout"], "double");
        assert_eq!(kept.desktop_lyrics["bounds"]["width"], 900);
        for bad in [
            serde_json::json!("double"),
            serde_json::json!({ "fontFamily": "x".repeat(20_000) }),
        ] {
            let mut settings = AppSettings {
                desktop_lyrics: bad,
                ..AppSettings::default()
            };
            settings.normalize();
            assert_eq!(settings.desktop_lyrics, serde_json::json!({}));
        }
    }

    #[test]
    fn karaoke_settings_are_kept_as_an_object_and_bounded() {
        let missing: AppSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(missing.karaoke, serde_json::json!({}));
        assert!(!missing.lyric_word_alignment_enabled);
        let mut kept: AppSettings = serde_json::from_value(serde_json::json!({
            "karaoke": { "vocalLevel": 0.3, "tier": "ultra" },
            "lyricWordAlignmentEnabled": true,
        }))
        .unwrap();
        kept.normalize();
        assert_eq!(kept.karaoke["tier"], "ultra");
        assert!(kept.lyric_word_alignment_enabled);
        for bad in [
            serde_json::json!(1),
            serde_json::json!({ "tier": "x".repeat(5_000) }),
        ] {
            let mut settings = AppSettings {
                karaoke: bad,
                ..AppSettings::default()
            };
            settings.normalize();
            assert_eq!(settings.karaoke, serde_json::json!({}));
        }
    }

    #[test]
    fn menu_bar_lyrics_are_opt_in_and_survive_settings_round_trip() {
        let missing: AppSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(!missing.show_menu_bar_lyrics);
        let mut enabled: AppSettings = serde_json::from_value(serde_json::json!({
            "showMenuBarLyrics": true,
        }))
        .unwrap();
        enabled.normalize();
        assert!(enabled.show_menu_bar_lyrics);
        let saved = serde_json::to_value(enabled).unwrap();
        assert_eq!(saved["showMenuBarLyrics"], true);
        let restored: AppSettings = serde_json::from_value(saved).unwrap();
        assert!(restored.show_menu_bar_lyrics);
    }

    #[test]
    fn local_lyrics_api_is_opt_in_and_keeps_a_usable_port() {
        let port_of = |value: serde_json::Value| {
            serde_json::from_value::<AppSettings>(
                serde_json::json!({ "localLyricsApiPort": value }),
            )
            .unwrap()
            .normalized()
            .local_lyrics_api_port
        };
        let default_port = i32::from(neri_lyrics_api::DEFAULT_PORT);
        let missing: AppSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(!missing.local_lyrics_api_enabled);
        assert_eq!(missing.local_lyrics_api_port, default_port);

        assert_eq!(port_of(serde_json::json!(1024)), 1024);
        assert_eq!(port_of(serde_json::json!(65535)), 65535);
        for invalid in [0, 80, 65536, -1] {
            assert_eq!(port_of(serde_json::json!(invalid)), default_port);
        }

        let enabled = AppSettings {
            local_lyrics_api_enabled: true,
            local_lyrics_api_port: 50000,
            ..AppSettings::default()
        };
        let restored: AppSettings =
            serde_json::from_value(serde_json::to_value(enabled).unwrap()).unwrap();
        assert!(restored.local_lyrics_api_enabled);
        assert_eq!(restored.local_lyrics_api_port, 50000);
    }

    #[test]
    fn romanization_is_its_own_switch_and_off_by_default_like_android() {
        let missing: AppSettings =
            serde_json::from_value(serde_json::json!({ "showTranslation": true })).unwrap();
        assert!(missing.show_translation);
        assert!(!missing.show_romanization, "旧配置没有这个字段时不显示音译");
        let saved = serde_json::to_value(AppSettings {
            show_romanization: true,
            ..AppSettings::default()
        })
        .unwrap();
        assert_eq!(saved["showRomanization"], true);
    }

    #[test]
    fn legacy_crossfade_switch_merges_into_next_track_crossfade() {
        let mut settings = AppSettings {
            crossfade: true,
            crossfade_next: false,
            fade_in_duration: 800,
            fade_out_duration: 300,
            ..AppSettings::default()
        };
        settings.normalize();
        assert!(!settings.crossfade);
        assert!(settings.crossfade_next);
        assert_eq!(settings.crossfade_in_duration, 800);
        assert_eq!(settings.crossfade_out_duration, 300);

        let mut explicit = AppSettings {
            crossfade: true,
            crossfade_next: true,
            crossfade_in_duration: 1500,
            ..AppSettings::default()
        };
        explicit.normalize();
        assert!(!explicit.crossfade);
        assert_eq!(
            explicit.crossfade_in_duration, 1500,
            "existing crossfade durations win"
        );
    }

    #[test]
    fn playback_quality_and_display_ranges_match_android() {
        let mut settings = AppSettings {
            netease_quality: " high ".into(),
            lyric_font_scale: 1.6,
            cover_blur_amount: 500.0,
            ..AppSettings::default()
        };
        settings.normalize();
        assert_eq!(settings.netease_quality, "higher");
        assert_eq!(settings.lyric_font_scale, 1.6);
        assert_eq!(settings.cover_blur_amount, 8.0);
        assert_eq!(AppSettings::default().cloud_music_offset, 1000);
    }

    #[test]
    fn previous_restart_preference_defaults_on_and_survives_config_round_trip() {
        #[derive(serde::Deserialize, serde::Serialize)]
        struct Config {
            #[serde(deserialize_with = "super::deserialize_app_settings")]
            settings: AppSettings,
        }
        let old: AppSettings = serde_json::from_str("{}").expect("old settings");
        assert!(old.prev_restarts_track, "旧配置保持超过 3 秒回到开头");
        assert!(AppSettings::default().prev_restarts_track);
        assert!(old.dislike_list_in_playback_enabled, "旧配置也默认跳过");

        let config: Config = serde_json::from_value(serde_json::json!({
            "settings": { "prevRestartsTrack": false, "keepPlaybackMode": false, "dislikeListInPlaybackEnabled": false },
        }))
        .expect("config with previous preference");
        let settings = config.settings.normalized();
        assert!(!settings.prev_restarts_track);
        assert!(!settings.keep_playback_mode);
        let exported = serde_json::to_value(Config { settings }).expect("exported config");
        assert_eq!(exported["settings"]["prevRestartsTrack"], false);
        assert_eq!(exported["settings"]["dislikeListInPlaybackEnabled"], false);
        let imported: Config = serde_json::from_value(exported.clone()).expect("imported config");
        assert!(!imported.settings.prev_restarts_track);
        assert_eq!(
            serde_json::to_value(imported).expect("imported JSON"),
            exported
        );
    }

    #[test]
    fn media_cache_dir_defaults_to_system_cache_and_trims() {
        let old: AppSettings = serde_json::from_str("{}").expect("old settings");
        assert_eq!(old.media_cache_dir, "");
        let mut settings: AppSettings = serde_json::from_value(serde_json::json!({
            "mediaCacheDir": "  D:\\NeriCache  ",
        }))
        .expect("custom cache dir");
        settings.normalize();
        assert_eq!(settings.media_cache_dir, "D:\\NeriCache");
        let saved = serde_json::to_value(&settings).expect("saved settings");
        assert_eq!(saved["mediaCacheDir"], "D:\\NeriCache");
        let restored: AppSettings = serde_json::from_value(saved).expect("restored settings");
        assert_eq!(restored, settings);
    }

    #[test]
    fn media_cache_is_mandatory_and_capped_at_512_gib() {
        let mut disabled = AppSettings {
            max_cache_size: 0,
            ..AppSettings::default()
        };
        disabled.normalize();
        assert_eq!(disabled.max_cache_size, MIN_MEDIA_CACHE_SIZE_MB);

        let mut oversized = AppSettings {
            max_cache_size: i32::MAX,
            ..AppSettings::default()
        };
        oversized.normalize();
        assert_eq!(oversized.max_cache_size, MAX_MEDIA_CACHE_SIZE_MB);
    }

    #[test]
    fn settings_file_keeps_the_plugin_layout_and_a_damaged_one_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_STORE_FILE);
        std::fs::write(&path, r#"{ "appSettings": { "volume": 0.25 } }"#).unwrap();
        let store = JsonStore::open(path.clone());
        let loaded = load_settings_from(&store).unwrap();
        assert!(loaded.persisted);
        assert_eq!(loaded.settings.volume, 0.25);
        persist_settings(&store, &loaded.settings).unwrap();
        // 日志与 WebView 参数在建应用之前直接读这个文件
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written[SETTINGS_STORE_KEY]["volume"], 0.25);

        let damaged = dir.path().join("damaged.json");
        std::fs::write(&damaged, r#"{ "appSettings": { "volume": 0."#).unwrap();
        let store = JsonStore::open(damaged.clone());
        assert!(!load_settings_from(&store).unwrap().persisted);
        assert!(!damaged.exists());
    }
}
