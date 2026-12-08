// YouTube Music 播放客户端
// 客户端顺序、认证隔离与 challenge 处理参考 Android YouTubeMusicPlaybackRepository
// 匿名优先 VISIONOS/ANDROID_VR，登录优先 WEB_REMIX；CDN 拉流不携带登录 Cookie
// EJS 在受限 QuickJS 中处理 sig/n，WebPo 在独立匿名窗口中获取 GVS token
// 音频容器优先 AAC/mp4，保持与桌面解码器能力一致
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use reqwest::Client;
use serde_json::{json, Value};

use crate::api::transport::FallbackHttp;
use crate::auth::state::YouTubeAuth;
use neri_common::error::{AppError, AppResult};

use super::bootstrap::PlaybackBootstrap;
use super::client::YtAudioStream;
use super::host::{PoTokenMint, PoTokenRequest, SharedYouTubeHost};
use std::sync::LazyLock;

mod health;
mod hls_fallback;
pub mod redirect;
mod rejections;
mod session;
mod tail_probe;
use health::{usable_profiles, ClientHealth, ClientQueue};
use hls_fallback::{carries_rejected_token, collect_hls_candidates};
use rejections::StreamRejections;
use session::{
    finish_pending_token, forget_rejected_token, sync_playback_session, IssuedStreams,
    PlaybackSession,
};
use tail_probe::{
    drop_rejected_token_groups, verified_tokenless_streams, verify_stream_tail, ProbeScope,
    TailProbe,
};

static AUDIO_STREAM_CACHE: LazyLock<Mutex<super::cache::AudioStreamCache>> =
    LazyLock::new(|| Mutex::new(super::cache::AudioStreamCache::default()));
static STREAM_REJECTIONS: LazyLock<Mutex<StreamRejections>> =
    LazyLock::new(|| Mutex::new(StreamRejections::default()));
static CLIENT_HEALTH: LazyLock<Mutex<ClientHealth>> =
    LazyLock::new(|| Mutex::new(ClientHealth::default()));
static ISSUED_STREAMS: LazyLock<Mutex<IssuedStreams>> =
    LazyLock::new(|| Mutex::new(IssuedStreams::default()));

const PO_TOKEN_FAST_PATH_WAIT: Duration = Duration::from_millis(150);
// 其余客户端都失败后才会等到这里，铸造已在后台跑了一段；等不到就让它在后台铸完留给下一次解析，
// 铸不出时页面会直接回报，这个上限只兜住页面迟迟加载不完的情况
const PO_TOKEN_FINISH_WAIT: Duration = Duration::from_secs(15);
// 对齐 Android PLAYER_REQUEST_MAX_ATTEMPTS
const PLAYER_REQUEST_MAX_ATTEMPTS: usize = 2;
// 第一轮里已预热的签名求解只限时等待，超时同样挪到第二轮阻塞重试
const CHALLENGE_WARMUP_WAIT: Duration = Duration::from_millis(2500);
const CHALLENGE_WARMING: &str = "YouTube JS challenge is still warming up";

struct BootstrapAttempt<T> {
    value: Option<Result<T, ()>>,
}

impl<T> Default for BootstrapAttempt<T> {
    fn default() -> Self {
        Self { value: None }
    }
}

impl<T> BootstrapAttempt<T> {
    fn is_resolved(&self) -> bool {
        self.value.is_some()
    }

    fn set(&mut self, value: T) {
        self.value = Some(Ok(value));
    }

    async fn get_or_fetch<F, Fut>(&mut self, fetch: F) -> Option<&T>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = AppResult<T>>,
    {
        if self.value.is_none() {
            self.value = Some(fetch().await.map_err(|_| ()));
        }
        self.value.as_ref().and_then(|value| value.as_ref().ok())
    }
}

struct PoTokenAcquisition {
    handle: Option<tokio::task::JoinHandle<PoTokenMint>>,
    token: Option<String>,
    checked_fast_path: bool,
    /// 铸造已经结束却没有令牌：会话铸不出来，而不是还没铸好或让位给了前台登录
    unavailable: bool,
    /// 强制重铸不随这次解析取消（对齐 Android 在 owner scope 里铸造）：铸好后替换旧令牌，
    /// 被更快的客户端抢先时取消就只剩旧令牌，强制重铸等于没做
    detached: bool,
}

impl PoTokenAcquisition {
    fn new(
        future: impl std::future::Future<Output = PoTokenMint> + Send + 'static,
        detached: bool,
    ) -> Self {
        Self {
            handle: Some(tokio::spawn(future)),
            token: None,
            checked_fast_path: false,
            unavailable: false,
            detached,
        }
    }

    fn settle(&mut self, result: Result<PoTokenMint, tokio::task::JoinError>) {
        let minted = result.unwrap_or(PoTokenMint::Failed);
        self.unavailable = minted == PoTokenMint::Failed;
        self.token = match minted {
            PoTokenMint::Token(token) => Some(token),
            PoTokenMint::Yielded | PoTokenMint::Inconclusive | PoTokenMint::Failed => None,
        };
        self.handle = None;
    }

    async fn fast_token(&mut self) -> Option<String> {
        let Some(handle) = self.handle.as_mut() else {
            return self.token.clone();
        };
        if self.checked_fast_path && !handle.is_finished() {
            return None;
        }
        self.checked_fast_path = true;
        if let Ok(result) = tokio::time::timeout(PO_TOKEN_FAST_PATH_WAIT, handle).await {
            self.settle(result);
        }
        self.token.clone()
    }

    async fn finish(&mut self) -> Option<String> {
        self.finish_within(PO_TOKEN_FINISH_WAIT).await
    }

    async fn finish_within(&mut self, wait: Duration) -> Option<String> {
        if let Some(handle) = self.handle.as_mut() {
            match tokio::time::timeout(wait, &mut *handle).await {
                Ok(result) => self.settle(result),
                // 不取消：铸好的令牌进缓存，下一次解析直接命中
                Err(_) => self.handle = None,
            }
        }
        self.token.clone()
    }
}

impl Drop for PoTokenAcquisition {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.as_ref().filter(|_| !self.detached) {
            handle.abort();
        }
    }
}

struct TokenPendingStreams {
    client_name: &'static str,
    streams: Vec<YtAudioStream>,
    manifest: Option<String>,
    duration_ms: u64,
}

// 桌面播放端点: 非 WEB_REMIX 客户端统一走 www, 降低与 music 登录会话的关联
const PLAYER_URL_WWW: &str = "https://www.youtube.com/youtubei/v1/player";
const PLAYER_URL_MUSIC: &str = "https://music.youtube.com/youtubei/v1/player";
const ORIGIN_WWW: &str = "https://www.youtube.com";
const ORIGIN_MUSIC: &str = "https://music.youtube.com";

// googlevideo CDN 拉流 User-Agent (对齐 Android resolveYouTubeStreamUserAgent).
// CDN 会校验拉流 UA 与 stream URL 中 `c=` 客户端参数一致, 不一致直接 403.
// 因此拉流侧必须按铸造该直链的客户端选择匹配 UA, 而非固定 Chrome UA.
// 注意: 下列 UA 字符串须与 playback_client_profiles() 中对应 client_version 同步.
const STREAM_ANDROID_VR_USER_AGENT: &str =
    "com.google.android.apps.youtube.vr.oculus/1.65.10 (Linux; U; Android 12L; eureka-user Build/SQ3A.220605.009.A1) gzip";
const STREAM_IOS_USER_AGENT: &str =
    "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)";
const STREAM_ANDROID_USER_AGENT: &str =
    "com.google.android.youtube/20.10.38 (Linux; U; Android 15) gzip";
const STREAM_ANDROID_MUSIC_USER_AGENT: &str =
    "com.google.android.apps.youtube.music/8.32.52 (Linux; U; Android 15) gzip";
// WEB / TV 及未知客户端回退到桌面 Chrome UA
const STREAM_WEB_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/146.0.0.0 Safari/537.36";
const STREAM_VISIONOS_USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";
// 对齐 Android YOUTUBE_MUSIC_SAFE_FALLBACK_HL/GL，也是桌面端关掉国际化时的默认区域
const PLAYER_FALLBACK_LOCALE: (&str, &str) = ("zh-CN", "JP");

/// 解析失败的直接原因是拿不到 GVS PO token（对齐 Android YouTubePoTokenUnavailableReason）。
/// 短码会进错误信息和用户提示，只能是固定值，不能带令牌、visitorData、URL 或 Cookie
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PoTokenUnavailable {
    /// 铸造已经结束却没有令牌
    Empty,
    /// 等待上限内还没铸好
    Timeout,
}

impl PoTokenUnavailable {
    fn code(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Timeout => "timeout",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum PlayerHost {
    Www,
    Music,
}

#[derive(Debug, Clone)]
struct PlayerClientProfile {
    client_id: &'static str,
    client_name: &'static str,
    client_version: &'static str,
    user_agent: &'static str,
    platform: &'static str,
    /// 兜底 locale；实际请求以 innertube_locale() 为准，随国际化开关变化
    #[allow(dead_code)]
    hl: &'static str,
    #[allow(dead_code)]
    gl: &'static str,
    host: PlayerHost,
    android_sdk_version: Option<i32>,
    os_name: Option<&'static str>,
    os_version: Option<&'static str>,
    device_make: Option<&'static str>,
    device_model: Option<&'static str>,
    // 部分移动客户端依赖 playerParams 才吐 plain url
    player_params: Option<&'static str>,
    // ANDROID_VR 等 jsless 客户端缺 visitorData 会被 bot check 拦下
    requires_visitor_data: bool,
    supports_authenticated_context: bool,
    requires_po_token: bool,
}

// 客户端版本和自动顺序取自 Android YouTubePlayerRequestComposer
fn playback_client_profiles() -> &'static [PlayerClientProfile] {
    &[
        PlayerClientProfile {
            client_id: "101", client_name: "VISIONOS", client_version: "0.1",
            user_agent: STREAM_VISIONOS_USER_AGENT, platform: "MOBILE", hl: "en", gl: "US",
            host: PlayerHost::Www, android_sdk_version: None, os_name: Some("visionOS"),
            os_version: Some("1.3.21O771"), device_make: Some("Apple"), device_model: Some("RealityDevice14,1"),
            player_params: None, requires_visitor_data: false, supports_authenticated_context: false,
            requires_po_token: false,
        },
        PlayerClientProfile {
            client_id: "28", client_name: "ANDROID_VR", client_version: "1.65.10",
            user_agent: STREAM_ANDROID_VR_USER_AGENT, platform: "MOBILE", hl: "en", gl: "US",
            host: PlayerHost::Www, android_sdk_version: Some(32), os_name: Some("Android"),
            os_version: Some("12L"), device_make: Some("Oculus"), device_model: Some("Quest 3"),
            player_params: None, requires_visitor_data: true, supports_authenticated_context: false,
            requires_po_token: false,
        },
        PlayerClientProfile {
            client_id: "67", client_name: "WEB_REMIX", client_version: "1.20260403.09.00",
            user_agent: STREAM_WEB_USER_AGENT, platform: "DESKTOP", hl: "en", gl: "US",
            host: PlayerHost::Music, android_sdk_version: None, os_name: Some("Windows"),
            os_version: Some("10.0"), device_make: None, device_model: None,
            player_params: None, requires_visitor_data: false, supports_authenticated_context: true,
            requires_po_token: true,
        },
        PlayerClientProfile {
            client_id: "7", client_name: "TVHTML5", client_version: "7.20260114.12.00",
            user_agent: "Mozilla/5.0 (ChromiumStylePlatform) Cobalt/25.lts.30.1034943-gold (unlike Gecko), Unknown_TV_Unknown_0/Unknown (Unknown, Unknown)",
            platform: "TV", hl: "en", gl: "US", host: PlayerHost::Www, android_sdk_version: None,
            os_name: None, os_version: None, device_make: None, device_model: None,
            player_params: None, requires_visitor_data: false, supports_authenticated_context: true,
            requires_po_token: true,
        },
        PlayerClientProfile {
            client_id: "62", client_name: "WEB_CREATOR", client_version: "1.20260114.05.00",
            user_agent: STREAM_WEB_USER_AGENT, platform: "DESKTOP", hl: "en", gl: "US",
            host: PlayerHost::Www, android_sdk_version: None, os_name: Some("Windows"),
            os_version: Some("10.0"), device_make: None, device_model: None,
            player_params: None, requires_visitor_data: false, supports_authenticated_context: true,
            requires_po_token: true,
        },
        PlayerClientProfile {
            client_id: "7", client_name: "TVHTML5", client_version: "5.20260114",
            user_agent: "Mozilla/5.0 (ChromiumStylePlatform) Cobalt/Version",
            platform: "TV", hl: "en", gl: "US", host: PlayerHost::Www, android_sdk_version: None,
            os_name: None, os_version: None, device_make: None, device_model: None,
            player_params: None, requires_visitor_data: false, supports_authenticated_context: true,
            requires_po_token: true,
        },
    ]
}

fn ordered_profiles(authenticated: bool) -> Vec<&'static PlayerClientProfile> {
    let profiles = playback_client_profiles();
    let indices = if authenticated {
        [2, 3, 4, 5, 0, 1]
    } else {
        [0, 1, 2, 3, 4, 5]
    };
    indices.into_iter().map(|index| &profiles[index]).collect()
}

pub fn normalize_playback_source(source: &str) -> &'static str {
    match source.trim().to_ascii_lowercase().as_str() {
        "visionos" => "visionos",
        "android_vr" => "android_vr",
        "web_remix" => "web_remix",
        "tv_html5" => "tv_html5",
        "web_creator" => "web_creator",
        _ => "automatic",
    }
}

/// 用户在设置里指定的播放源对应的客户端
fn preferred_client(source: &str) -> Option<&'static str> {
    match normalize_playback_source(source) {
        "visionos" => Some("VISIONOS"),
        "android_vr" => Some("ANDROID_VR"),
        "web_remix" => Some("WEB_REMIX"),
        "tv_html5" => Some("TVHTML5"),
        "web_creator" => Some("WEB_CREATOR"),
        _ => None,
    }
}

fn ordered_profiles_with_source(
    authenticated: bool,
    source: &str,
) -> Vec<&'static PlayerClientProfile> {
    let preferred = preferred_client(source);
    let mut profiles = ordered_profiles(authenticated);
    if let Some(index) = preferred.and_then(|client| {
        profiles
            .iter()
            .position(|profile| profile.client_name == client)
    }) {
        let preferred = profiles.remove(index);
        profiles.insert(0, preferred);
    }
    profiles
}

fn player_endpoint(profile: &PlayerClientProfile) -> (&'static str, &'static str) {
    match profile.host {
        PlayerHost::Www => (PLAYER_URL_WWW, ORIGIN_WWW),
        PlayerHost::Music => (PLAYER_URL_MUSIC, ORIGIN_MUSIC),
    }
}

/// player 请求用的 (hl, gl)
type PlayerLocale = (String, String);

/// 对齐 Android YouTubeMusicLocaleResolver.requestCandidates：先用首选 locale，个别按区域不给放的歌再用回退 locale 问一次。
/// 首选随国际化开关和界面语言；国际化模式是用户显式选的区域，相当于 Android 显式设了内容语言和国家，不再回退
fn player_locale_candidates(preferred: PlayerLocale, international: bool) -> Vec<PlayerLocale> {
    let fallback = (
        PLAYER_FALLBACK_LOCALE.0.to_owned(),
        PLAYER_FALLBACK_LOCALE.1.to_owned(),
    );
    if international || preferred == fallback {
        vec![preferred]
    } else {
        vec![preferred, fallback]
    }
}

/// 对齐 Android shouldRetryPlayerLocaleFallback：登录、内容确认、年龄确认换区域也改变不了
fn should_retry_player_locale_fallback(status: &str) -> bool {
    ![
        "LOGIN_REQUIRED",
        "CONTENT_CHECK_REQUIRED",
        "AGE_CHECK_REQUIRED",
    ]
    .iter()
    .any(|terminal| status.eq_ignore_ascii_case(terminal))
}

fn build_player_context(
    profile: &PlayerClientProfile,
    visitor_data: Option<&str>,
    locale: &PlayerLocale,
) -> Value {
    let mut client = json!({
        "clientName": profile.client_name,
        "clientVersion": profile.client_version,
        "hl": locale.0,
        "gl": locale.1,
        "platform": profile.platform,
        "clientScreen": "WATCH",
        "utcOffsetMinutes": chrono::Local::now().offset().local_minus_utc() / 60
    });
    if matches!(profile.client_name, "ANDROID_VR" | "TVHTML5") {
        client["userAgent"] = json!(format!("{},gzip(gfe)", profile.user_agent));
    }

    if let Some(sdk) = profile.android_sdk_version {
        client["androidSdkVersion"] = json!(sdk);
    }
    if let Some(os_name) = profile.os_name {
        client["osName"] = json!(os_name);
    }
    if let Some(os_version) = profile.os_version {
        client["osVersion"] = json!(os_version);
    }
    if let Some(device_make) = profile.device_make {
        client["deviceMake"] = json!(device_make);
    }
    if let Some(device_model) = profile.device_model {
        client["deviceModel"] = json!(device_model);
    }
    // ANDROID_VR 等 jsless 客户端: visitorData 是绕过 bot check 的关键
    if let Some(vd) = visitor_data.map(str::trim).filter(|s| !s.is_empty()) {
        client["visitorData"] = json!(vd);
    }

    json!({
        "client": client,
        "request": { "useSsl": true, "internalExperimentFlags": [], "consistencyTokenJars": [] },
        "user": { "lockedSafetyMode": false }
    })
}

fn build_player_body(
    profile: &PlayerClientProfile,
    video_id: &str,
    visitor_data: Option<&str>,
    locale: &PlayerLocale,
) -> Value {
    let mut body = json!({
        "context": build_player_context(profile, visitor_data, locale),
        "videoId": video_id,
        "contentCheckOk": true,
        "racyCheckOk": true,
        // 对齐 Android/桌面: 声明 HTML5 偏好, 提高 progressive 直链概率
        "playbackContext": {
            "contentPlaybackContext": {
                "html5Preference": "HTML5_PREF_WANTS",
                "lactMilliseconds": "9",
                "autonavState": "STATE_OFF",
                "autoCaptionsDefaultOn": false,
                "mdxContext": {},
                "vis": 10
            },
            "devicePlaybackCapabilities": {"supportsVp9Encoding": true, "supportXhr": true}
        }
    });

    if let Some(params) = profile.player_params {
        body["params"] = json!(params);
    }

    body
}

fn authenticated_player_body(
    profile: &PlayerClientProfile,
    video_id: &str,
    bootstrap: &PlaybackBootstrap,
    locale: &PlayerLocale,
) -> Value {
    let mut body = build_player_body(profile, video_id, Some(&bootstrap.visitor_data), locale);
    if profile.supports_authenticated_context {
        if let Some(timestamp) = bootstrap.signature_timestamp {
            body["playbackContext"]["contentPlaybackContext"]["signatureTimestamp"] =
                json!(timestamp);
        }
    }
    if profile.client_name == "WEB_REMIX" {
        let client = &mut body["context"]["client"];
        client["clientVersion"] = json!(bootstrap.client_version);
        client["clientScreen"] = json!("WATCH_FULL_SCREEN");
        client["userAgent"] = json!(format!("{},gzip(gfe)", profile.user_agent));
        client["browserName"] = json!("Chrome");
        client["browserVersion"] = json!("146.0.0.0");
        client["originalUrl"] = json!(format!("{ORIGIN_MUSIC}/"));
        client["clientFormFactor"] = json!("UNKNOWN_FORM_FACTOR");
        client["playerType"] = json!("UNIPLAYER");
        client["userInterfaceTheme"] = json!("USER_INTERFACE_THEME_LIGHT");
        client["connectionType"] = json!("CONN_CELLULAR_4G");
        client["screenWidthPoints"] = json!(771);
        client["screenHeightPoints"] = json!(897);
        client["screenPixelDensity"] = json!(1);
        client["screenDensityFloat"] = json!(1.375);
        client["tvAppInfo"] = json!({"livingRoomAppMode": "LIVING_ROOM_APP_MODE_UNSPECIFIED"});
        client["deviceMake"] = json!("");
        client["deviceModel"] = json!("");
        client["acceptHeader"] = json!("text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7");
        if let Ok(time_zone) = iana_time_zone::get_timezone() {
            client["timeZone"] = json!(time_zone);
        }
        client["configInfo"] = if bootstrap.config_info.is_object() {
            bootstrap.config_info.clone()
        } else {
            json!({})
        };
        for (key, value) in [
            ("rolloutToken", &bootstrap.rollout_token),
            ("deviceExperimentId", &bootstrap.device_experiment_id),
            ("remoteHost", &bootstrap.remote_host),
        ] {
            if !value.is_empty() {
                client[key] = json!(value);
            }
        }
        body["context"]["clientScreenNonce"] = json!(request_nonce());
        body["context"]["clickTracking"] = json!({"clickTrackingParams": ""});
        body["context"]["adSignalsInfo"] = web_remix_ad_signals();
        body["playbackContext"]["contentPlaybackContext"]["referer"] =
            json!(format!("{ORIGIN_MUSIC}/"));
        body["cpn"] = json!(request_nonce());
        body["captionParams"] = json!({});
        body["playlistId"] = json!(format!("RDAMVM{video_id}"));
    }
    body
}

fn web_remix_ad_signals() -> Value {
    let params = [
        ("dt", now_ms().to_string()),
        ("flash", "0".into()),
        ("frm", "0".into()),
        (
            "u_tz",
            (chrono::Local::now().offset().local_minus_utc() / 60).to_string(),
        ),
        ("u_his", "5".into()),
        ("u_h", "1152".into()),
        ("u_w", "2048".into()),
        ("u_ah", "1104".into()),
        ("u_aw", "2048".into()),
        ("u_cd", "32".into()),
        ("bc", "31".into()),
        ("bih", "897".into()),
        ("biw", "757".into()),
        ("brdim", "0,0,0,0,2048,0,2048,1104,771,897".into()),
        ("vis", "1".into()),
        ("wgl", "true".into()),
        ("ca_type", "image".into()),
    ];
    json!({"params": params.into_iter().map(|(key, value)| json!({"key": key, "value": value})).collect::<Vec<_>>()})
}

fn request_nonce() -> String {
    use rand::Rng;
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut random = rand::thread_rng();
    (0..16)
        .map(|_| ALPHABET[random.gen_range(0..ALPHABET.len())] as char)
        .collect()
}

fn parse_query_map(query: &str) -> std::collections::HashMap<String, String> {
    url::form_urlencoded::parse(query.as_bytes())
        .filter(|(key, _)| !key.is_empty())
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect()
}

/// 从 stream URL 的 `c=` 客户端参数推导拉流 User-Agent.
/// googlevideo CDN 校验拉流 UA 与铸造该直链的客户端一致, 否则 HTTP 403.
/// 对齐 Android resolveYouTubeStreamUserAgent: IOS/ANDROID/... 各用对应 app UA, 其余回退 Web.
pub fn stream_user_agent_for_url(url: &str) -> &'static str {
    match stream_client_name(url).as_str() {
        "VISIONOS" => STREAM_VISIONOS_USER_AGENT,
        "IOS" => STREAM_IOS_USER_AGENT,
        "ANDROID" | "ANDROID_TESTSUITE" => STREAM_ANDROID_USER_AGENT,
        "ANDROID_MUSIC" => STREAM_ANDROID_MUSIC_USER_AGENT,
        "ANDROID_VR" => STREAM_ANDROID_VR_USER_AGENT,
        _ => STREAM_WEB_USER_AGENT,
    }
}

/// 铸造这条直链的客户端（`c=`）
fn stream_client_name(url: &str) -> String {
    let query = url.split_once('?').map(|(_, q)| q).unwrap_or("");
    parse_query_map(query)
        .get("c")
        .map(|s| s.trim().to_ascii_uppercase())
        .unwrap_or_default()
}

fn append_query_param(url: &str, key: &str, value: &str) -> String {
    let encoded_key = urlencoding::encode(key);
    let encoded_value = urlencoding::encode(value);
    if url.contains('?') {
        format!("{url}&{encoded_key}={encoded_value}")
    } else {
        format!("{url}?{encoded_key}={encoded_value}")
    }
}

/// 解析 format 的可播 URL
/// 支持 plain `url`, 以及已带 sig 的 signatureCipher;
/// 若仅有加密 `s` 且无解签器, 则跳过该 format (由其他客户端回退)
pub fn resolve_format_url(format: &Value) -> Option<String> {
    if let Some(url) = format.get("url").and_then(|v| v.as_str()).map(str::trim) {
        if !url.is_empty() {
            return Some(url.to_string());
        }
    }

    let cipher = format
        .get("signatureCipher")
        .and_then(|v| v.as_str())
        .or_else(|| format.get("cipher").and_then(|v| v.as_str()))
        .map(str::trim)
        .filter(|s| !s.is_empty())?;

    let params = parse_query_map(cipher);
    let url = params.get("url").map(String::as_str).unwrap_or("").trim();
    if url.is_empty() {
        return None;
    }

    if let Some(signature) = params
        .get("sig")
        .or_else(|| params.get("signature"))
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let sp = params.get("sp").map(String::as_str).unwrap_or("sig").trim();
        return Some(append_query_param(url, sp, signature));
    }

    // 需要 player JS 解签的 `s=` 路径: 当前阶段跳过, 等待其它客户端给出 plain url
    if params.contains_key("s") {
        return None;
    }

    Some(url.to_string())
}

fn collect_format_arrays(resp: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(arr) = resp
        .pointer("/streamingData/adaptiveFormats")
        .and_then(|v| v.as_array())
    {
        out.extend(arr.iter().cloned());
    }
    // progressive formats 作为兜底 (部分 TV/IOS 客户端主要吐这里)
    if let Some(arr) = resp
        .pointer("/streamingData/formats")
        .and_then(|v| v.as_array())
    {
        out.extend(arr.iter().cloned());
    }
    out
}

fn response_needs_po_token(response: &Value, avoid_direct: bool) -> bool {
    let mut formats = collect_format_arrays(response);
    if formats.iter().any(is_audio_like) {
        formats.retain(is_audio_like);
    }
    let manifest_needs_token = response
        .pointer("/streamingData/hlsManifestUrl")
        .and_then(Value::as_str)
        .is_some_and(|url| {
            super::hls::is_trusted_hls_url(url) && !super::hls::has_manifest_token(url)
        });
    manifest_needs_token
        || (!avoid_direct
            && formats.iter().any(|format| {
                if let Some(url) = resolve_format_url(format) {
                    trusted_stream_url(&url) && !super::hls::has_manifest_token(&url)
                } else {
                    format
                        .get("signatureCipher")
                        .or_else(|| format.get("cipher"))
                        .and_then(Value::as_str)
                        .is_some_and(|cipher| !cipher.is_empty())
                }
            }))
}

fn is_audio_like(format: &Value) -> bool {
    let mime = format
        .get("mimeType")
        .and_then(|m| m.as_str())
        .unwrap_or("");
    if mime.starts_with("audio/") {
        return true;
    }
    // progressive 可能是 muxed, 仅在无独立 audio 时由调用方兜底
    false
}

fn format_to_stream(format: &Value) -> Option<YtAudioStream> {
    let url = resolve_format_url(format)?;
    Some(YtAudioStream {
        url,
        stream_type: super::client::YtStreamType::Direct,
        bitrate: format.get("bitrate").and_then(|v| v.as_u64()).unwrap_or(0),
        mime_type: format
            .get("mimeType")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        content_length: format
            .get("contentLength")
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse().ok())
            .or_else(|| format.get("contentLength").and_then(|v| v.as_u64()))
            .unwrap_or(0),
    })
}

fn extract_audio_streams(resp: &Value) -> Vec<YtAudioStream> {
    let formats = collect_format_arrays(resp);

    let mut streams: Vec<YtAudioStream> = formats
        .iter()
        .filter(|f| is_audio_like(f))
        .filter_map(format_to_stream)
        .collect();

    // 若完全没有 audio/* 直链, 尝试 progressive muxed 里可解析 url 的条目
    // (少数 TV 响应只有 muxed; cpal/symphonia 可解常见容器中的音轨)
    if streams.is_empty() {
        streams = formats
            .iter()
            .filter(|f| {
                f.get("mimeType")
                    .and_then(|m| m.as_str())
                    .map(|m| m.starts_with("video/") || m.starts_with("audio/"))
                    .unwrap_or(false)
            })
            .filter_map(format_to_stream)
            .collect();
    }

    streams.sort_by(|a, b| {
        // 优先 audio/mp4 (AAC, symphonia 可解) > 其它 audio/* > muxed
        // webm/opus 当前未启 symphonia opus feature, 会 unsupported codec
        let a_score = mime_playback_score(&a.mime_type);
        let b_score = mime_playback_score(&b.mime_type);
        b_score
            .cmp(&a_score)
            .then(b.bitrate.cmp(&a.bitrate))
            .then(b.content_length.cmp(&a.content_length))
    });
    streams
}

fn mime_playback_score(mime: &str) -> u8 {
    let base = mime
        .split(';')
        .next()
        .unwrap_or(mime)
        .trim()
        .to_ascii_lowercase();
    if base.starts_with("audio/mp4") || base == "audio/m4a" || base == "audio/aac" {
        3
    } else if base.starts_with("audio/") {
        2
    } else if base.starts_with("video/") {
        1
    } else {
        0
    }
}

fn playability_summary(resp: &Value) -> (String, String, String) {
    let status = resp
        .pointer("/playabilityStatus/status")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let reason = resp
        .pointer("/playabilityStatus/reason")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let subreason = resp
        .pointer("/playabilityStatus/errorScreen/playerErrorMessageRenderer/subreason/simpleText")
        .and_then(|v| v.as_str())
        .or_else(|| {
            resp.pointer(
                "/playabilityStatus/errorScreen/playerErrorMessageRenderer/reason/simpleText",
            )
            .and_then(|v| v.as_str())
        })
        .unwrap_or("")
        .to_string();
    (status, reason, subreason)
}

fn build_playback_client(no_proxy: bool) -> AppResult<Client> {
    let builder = Client::builder()
        // 默认 UA 仅作兜底; 实际请求按 profile 覆盖
        .user_agent("com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)")
        // 不启用 cookie_store: 登录 Cookie 仅在 player 请求上显式附带,
        // CDN 拉流路径不会被 jar 自动污染
        .cookie_store(false)
        // API 与 CDN 地址均已规范化，禁止带 token 的 Location 跨来源跟随
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        // 经代理时一次 TLS 握手就要 2-3 秒，连接留在池里跨曲目复用，并用心跳保活
        .pool_idle_timeout(Duration::from_secs(10 * 60))
        .tcp_keepalive(Duration::from_secs(30))
        .http2_keep_alive_interval(Duration::from_secs(30))
        .http2_keep_alive_while_idle(true);
    crate::api::network::configure(builder, no_proxy)
        .build()
        .map_err(|e| AppError::Other(format!("build youtube playback client: {e}")))
}

fn proxy_order(bypass_proxy: bool) -> [bool; 2] {
    [bypass_proxy, !bypass_proxy]
}

// 直连与走代理各一个进程级客户端；每次解析都新建会丢掉连接池，次次重新握手。代理或 DoH 改了才重建
static PLAYBACK_CLIENTS: crate::api::network::RouteScoped<[Client; 2]> =
    crate::api::network::RouteScoped::new();

fn shared_playback_client(no_proxy: bool) -> AppResult<Client> {
    let clients = PLAYBACK_CLIENTS.get_or_try_init(|| {
        Ok::<_, AppError>([build_playback_client(false)?, build_playback_client(true)?])
    })?;
    Ok(clients[usize::from(no_proxy)].clone())
}

// 与主应用保持相同代理优先级，独立客户端避免自动携带账号 Cookie
//
// 先取路由记忆代次再读偏好：读到旧偏好时代次也是旧的，按旧顺序走通的结论不会写进新代次，
// 被 state.rs 的 media_http 按新顺序误读
fn playback_http_client(bypass_proxy: impl FnOnce() -> bool) -> AppResult<FallbackHttp> {
    let route_epoch = crate::api::transport::route_epoch();
    let [primary, fallback] = proxy_order(bypass_proxy());
    Ok(FallbackHttp::with_fallback(
        &shared_playback_client(primary)?,
        &shared_playback_client(fallback)?,
        "youtube-playback",
    )
    .with_route_epoch(route_epoch))
}

fn build_player_request(
    client: &Client,
    profile: &PlayerClientProfile,
    video_id: &str,
    bootstrap: &PlaybackBootstrap,
    locale: &PlayerLocale,
) -> reqwest::RequestBuilder {
    let body = authenticated_player_body(profile, video_id, bootstrap, locale);
    let (endpoint, origin) = player_endpoint(profile);
    let mut url = url::Url::parse(endpoint).expect("static player URL");
    url.query_pairs_mut()
        .append_pair("prettyPrint", "false")
        .append_pair("key", &bootstrap.api_key);
    if profile.client_name != "WEB_REMIX" {
        url.query_pairs_mut().append_pair("id", video_id);
    }
    let host = if matches!(profile.host, PlayerHost::Music) {
        "music.youtube.com"
    } else {
        "www.youtube.com"
    };
    let cookie_values = super::account::select_cookie_values(&bootstrap.cookies, host);
    let cookie_header = cookie_values
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("; ");
    let authorization = if profile.supports_authenticated_context && bootstrap.logged_in {
        crate::auth::youtube_hash::build_youtube_authorization(
            cookie_values.get("SAPISID").map(String::as_str),
            cookie_values.get("__Secure-1PAPISID").map(String::as_str),
            cookie_values.get("__Secure-3PAPISID").map(String::as_str),
            cookie_values.get("APISID").map(String::as_str),
            origin,
            &bootstrap.user_session_id,
        )
    } else {
        None
    };
    let version = if profile.client_name == "WEB_REMIX" {
        bootstrap.client_version.as_str()
    } else {
        profile.client_version
    };
    let referer = if profile.client_name == "WEB_REMIX" {
        format!("{origin}/watch?v={video_id}&list=RDAMVM{video_id}")
    } else {
        format!("{origin}/")
    };
    let mut request = client
        .post(url.clone())
        .header("User-Agent", profile.user_agent)
        .header("Content-Type", "application/json")
        .header("Accept-Language", format!("{},en;q=0.8", locale.0))
        .header("Origin", origin)
        .header("Referer", &referer)
        .header("X-YouTube-Client-Name", profile.client_id)
        .header("X-YouTube-Client-Version", version);
    if !bootstrap.visitor_data.is_empty() {
        request = request.header("X-Goog-Visitor-Id", &bootstrap.visitor_data);
    }
    if profile.client_name != "WEB_REMIX" {
        request = request.header("X-Goog-Api-Format-Version", "2");
    }
    if profile.supports_authenticated_context {
        request = request.header("X-Goog-AuthUser", &bootstrap.session_index);
        if !cookie_header.is_empty() {
            request = request.header("Cookie", &cookie_header);
        }
        if profile.client_name == "WEB_REMIX" {
            request = request.header(
                "X-YouTube-Bootstrap-Logged-In",
                bootstrap.logged_in.to_string(),
            );
        }
        if let Some(value) = &authorization {
            request = request
                .header("Authorization", value)
                .header("X-Origin", origin);
        }
        if bootstrap.logged_in {
            request = request.header("X-YouTube-Bootstrap-Logged-In", "true");
        }
        if profile.client_name == "TVHTML5" && !bootstrap.delegated_session_id.is_empty() {
            request = request.header("X-Goog-PageId", &bootstrap.delegated_session_id);
        }
    }
    request.json(&body)
}

/// player 请求失败；拿到了响应时带上 HTTP 状态，用来判断换 bootstrap 值不值得、要不要退避
struct PlayerRequestError {
    status: Option<reqwest::StatusCode>,
    retry_after: Option<Duration>,
}

/// 结论顺带记进发起请求的会话的客户端健康表
async fn player_request(
    http: &FallbackHttp,
    profile: &PlayerClientProfile,
    video_id: &str,
    bootstrap: &PlaybackBootstrap,
    locale: &PlayerLocale,
    health_generation: Option<u64>,
) -> Result<Value, PlayerRequestError> {
    let response = http
        .send(|client| build_player_request(client, profile, video_id, bootstrap, locale))
        .await
        .map_err(|_| PlayerRequestError {
            status: None,
            retry_after: None,
        })?;
    let status = response.status();
    let retry_after = health::retry_after(response.headers());
    let result = crate::api::transport::parse_json_response(
        response,
        &format!("youtube player {}", profile.client_name),
    )
    .await;
    if let Ok(mut health) = CLIENT_HEALTH.lock() {
        health.record_player_outcome(
            health_generation,
            profile.client_name,
            result.is_ok(),
            status,
            now_ms(),
        );
    }
    result.map_err(|_| PlayerRequestError {
        status: Some(status),
        retry_after,
    })
}

/// 令牌按发 /player 请求的那份 bootstrap 铸：会话 Cookie 取自 bootstrap（含首页响应新下发的），
/// 身份见 `PlaybackBootstrap::po_token_identity`。解析和预热必须用同一套，否则预热白铸
fn po_token_request(
    bootstrap: &PlaybackBootstrap,
    auth: Option<&YouTubeAuth>,
    video_id: &str,
) -> PoTokenRequest {
    let session_auth = YouTubeAuth {
        cookies: bootstrap.cookies.clone(),
        nickname: None,
        avatar_url: None,
        auth_user: auth
            .and_then(YouTubeAuth::selected_auth_user)
            .map(String::from),
    };
    PoTokenRequest {
        fingerprint: super::bootstrap::auth_fingerprint(Some(&session_auth)),
        session: super::bootstrap::auth_fingerprint(auth),
        auth: session_auth,
        video_id: video_id.to_owned(),
        identity: bootstrap.po_token_identity().to_owned(),
        remote_host: bootstrap.remote_host.clone(),
    }
}

fn stream_cache_key(video_id: &str, auth: Option<&YouTubeAuth>) -> String {
    let locale = super::innertube_locale();
    format!(
        "{}|{}|{}|{}",
        video_id,
        super::bootstrap::auth_fingerprint(auth),
        locale.0,
        locale.1
    )
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

fn trusted_stream_url(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    let host = url.host_str().unwrap_or_default();
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.password().is_none()
        && (host == "googlevideo.com"
            || host.ends_with(".googlevideo.com")
            || host == "youtube.com"
            || host.ends_with(".youtube.com"))
}

fn replace_query(url: &str, key: &str, value: &str) -> Option<String> {
    let mut url = url::Url::parse(url).ok()?;
    let pairs = url
        .query_pairs()
        .filter(|(name, _)| name != key)
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<Vec<_>>();
    url.set_query(None);
    url.query_pairs_mut()
        .extend_pairs(pairs)
        .append_pair(key, value);
    Some(url.into())
}

async fn resolve_response_streams(
    http: &FallbackHttp,
    response: &Value,
    bootstrap: &PlaybackBootstrap,
    challenge_wait: Option<Duration>,
) -> AppResult<Vec<YtAudioStream>> {
    let (audio_formats, mut muxed_formats): (Vec<_>, Vec<_>) = collect_format_arrays(response)
        .into_iter()
        .partition(is_audio_like);
    muxed_formats.retain(|format| {
        format
            .get("mimeType")
            .and_then(Value::as_str)
            .is_some_and(|mime| mime.starts_with("video/"))
    });
    // 成功音频不处理视频 challenge，音频不可用时保留 progressive 兜底
    match resolve_format_streams(http, audio_formats, bootstrap, challenge_wait).await {
        Ok(streams) if !streams.is_empty() => return Ok(streams),
        Err(error) if muxed_formats.is_empty() || is_challenge_warming(&error) => {
            return Err(error)
        }
        _ => {}
    }
    resolve_format_streams(http, muxed_formats, bootstrap, challenge_wait).await
}

fn is_challenge_warming(error: &AppError) -> bool {
    matches!(error, AppError::Api(message) if message == CHALLENGE_WARMING)
}

async fn resolve_format_streams(
    http: &FallbackHttp,
    formats: Vec<Value>,
    bootstrap: &PlaybackBootstrap,
    challenge_wait: Option<Duration>,
) -> AppResult<Vec<YtAudioStream>> {
    let mut signatures = Vec::new();
    let mut throttling = Vec::new();
    for format in &formats {
        let cipher = format
            .get("signatureCipher")
            .or_else(|| format.get("cipher"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let params = parse_query_map(cipher);
        if let Some(signature) = params.get("s").filter(|value| !value.is_empty()) {
            if !signatures.contains(signature) {
                signatures.push(signature.clone());
            }
        }
        let raw = format
            .get("url")
            .and_then(Value::as_str)
            .or_else(|| params.get("url").map(String::as_str))
            .unwrap_or_default();
        if let Some(value) = url::Url::parse(raw).ok().and_then(|url| {
            url.query_pairs()
                .find(|(key, _)| key == "n")
                .map(|(_, value)| value.into_owned())
        }) {
            if !throttling.contains(&value) {
                throttling.push(value);
            }
        }
    }
    let solving = super::challenge::solve(http, &bootstrap.player_js_url, signatures, throttling);
    let solutions = match challenge_wait {
        Some(wait) => tokio::time::timeout(wait, solving)
            .await
            .map_err(|_| AppError::Api(CHALLENGE_WARMING.into()))??,
        None => solving.await?,
    };
    let mut resolved = Vec::new();
    for mut format in formats {
        let cipher = format
            .get("signatureCipher")
            .or_else(|| format.get("cipher"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let params = parse_query_map(cipher);
        let mut raw = resolve_format_url(&format);
        if raw.is_none() {
            if let (Some(url), Some(signature)) = (
                params.get("url"),
                params
                    .get("s")
                    .and_then(|value| solutions.signatures.get(value)),
            ) {
                raw = replace_query(
                    url,
                    params
                        .get("sp")
                        .filter(|value| !value.is_empty())
                        .map(String::as_str)
                        .unwrap_or("sig"),
                    signature,
                );
            }
        }
        let Some(mut raw) = raw.filter(|url| trusted_stream_url(url)) else {
            continue;
        };
        let n = url::Url::parse(&raw).ok().and_then(|url| {
            url.query_pairs()
                .find(|(key, _)| key == "n")
                .map(|(_, value)| value.into_owned())
        });
        if let Some(n) = n {
            let Some(value) = solutions.throttling.get(&n) else {
                continue;
            };
            let Some(url) = replace_query(&raw, "n", value) else {
                continue;
            };
            raw = url;
        }
        format["url"] = json!(raw);
        resolved.push(format);
    }
    Ok(extract_audio_streams(
        &json!({"streamingData": {"adaptiveFormats": resolved}}),
    ))
}

/// 启动预热，对齐 Android warmYouTubePlaybackIfEnabled：首页配置和 player.js 是首选客户端取流的前置，
/// 等第一次点播才去拿，首选客户端全部顺延、退到备用客户端，再叠上 API 域名的冷握手（经代理一次 2 秒左右）。
/// 提前拿好并把连接留在池里，第一首就能直接走首选客户端
pub async fn warm_playback(auth: Option<YouTubeAuth>, bypass_proxy: impl FnOnce() -> bool) {
    let Ok(http) = playback_http_client(bypass_proxy) else {
        return;
    };
    let started = std::time::Instant::now();
    let auth = auth.filter(YouTubeAuth::has_login);
    let preconnect = |url: &'static str| {
        let http = http.clone();
        async move { http.send(|client| client.head(url)).await.is_ok() }
    };
    let (music, anonymous, www_ready, music_ready) = tokio::join!(
        super::bootstrap::fetch(&http, auth.as_ref(), true, false),
        super::bootstrap::fetch(&http, None, false, false),
        preconnect(PLAYER_URL_WWW),
        preconnect(PLAYER_URL_MUSIC),
    );
    if let Ok(bootstrap) = &music {
        if !bootstrap.player_js_url.is_empty()
            && !super::challenge::player_ready(&bootstrap.player_js_url)
        {
            super::challenge::warm(http.clone(), bootstrap.player_js_url.clone());
        }
    }
    log::info!(
        target: "youtube-playback",
        "startup warm-up music_bootstrap={} anonymous_bootstrap={} www_connected={www_ready} music_connected={music_ready} elapsed_ms={}",
        music.is_ok(),
        anonymous.is_ok(),
        started.elapsed().as_millis(),
    );
}

// 预热的令牌不针对哪首歌；页面要求按视频绑定时这份用不上，宿主会记下并不再预热
const WARM_VIDEO_ID: &str = "dQw4w9WgXcQ";

/// 启动时预热 WebPo 令牌，对齐 Android warmWebPoTokenSessionAsync：登录用户首选的 WEB_REMIX 要令牌，
/// 等第一次点播才铸，第一首只能退到 VISIONOS，只有登录才能放的歌还要现场等一次整页铸造。
/// 令牌要绑首页配置里的身份，只在 warm_playback 已缓存好登录态配置时预热，参数与解析路径一致
pub fn warm_po_token_session(auth: Option<&YouTubeAuth>, host: &SharedYouTubeHost) -> bool {
    let Some(auth) = auth.filter(|auth| auth.has_login()) else {
        return false;
    };
    let Ok(http) = playback_http_client(|| host.bypasses_system_proxy()) else {
        return false;
    };
    warm_po_token_with(
        super::bootstrap::cached(&http, Some(auth), true),
        auth,
        host,
    )
}

fn warm_po_token_with(
    bootstrap: Option<PlaybackBootstrap>,
    auth: &YouTubeAuth,
    host: &SharedYouTubeHost,
) -> bool {
    let Some(bootstrap) = bootstrap else {
        return false;
    };
    let request = po_token_request(&bootstrap, Some(auth), WARM_VIDEO_ID);
    if host
        .cached_po_token(
            &request.fingerprint,
            &request.remote_host,
            &request.identity,
            WARM_VIDEO_ID,
        )
        .is_some()
    {
        return false;
    }
    host.warm_po_token(request);
    true
}

/// 宿主后台铸造确认这个会话铸不出令牌（页面没有 WebPoClient 等）：半小时内先问不需要令牌的客户端。
/// fingerprint 取自预热请求，期间换了会话就丢弃
pub fn report_po_token_unavailable(fingerprint: &str) {
    if let Ok(mut rejections) = STREAM_REJECTIONS.lock() {
        rejections.record_gvs_token_unavailable_for(fingerprint, now_ms());
    }
}

fn valid_video_id(video_id: &str) -> bool {
    !video_id.is_empty()
        && video_id.len() <= 128
        && video_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// googlevideo 拒绝了之前交出的直链（403）：作废它带的 pot、丢掉这首歌和其它挂着这个 pot 的流缓存，
/// 并记下是哪个客户端的流，下次解析这首歌先问别的客户端。
/// 链接不是当前会话交出的（换账号前解析的、出处不明的）只作废令牌，不动当前会话的记录。
/// 只接受 googlevideo 链接，避免任意值污染拒绝记录；返回是否已记录
pub fn report_rejected_stream(
    video_id: &str,
    stream_url: &str,
    auth: Option<&YouTubeAuth>,
    host: Option<&SharedYouTubeHost>,
) -> bool {
    let video_id = video_id.trim();
    if !valid_video_id(video_id) || !super::hls::is_trusted_hls_url(stream_url) {
        return false;
    }
    let session = sync_playback_session(auth);
    let records = session.issued(stream_url).then(|| session.records());
    record_rejected_stream(
        records,
        &AUDIO_STREAM_CACHE,
        video_id,
        stream_url,
        host,
        now_ms(),
    );
    true
}

/// `records` 为 None 表示链接不是当前会话交出的
fn record_rejected_stream(
    records: Option<rejections::SessionRecords<'_>>,
    cache: &Mutex<super::cache::AudioStreamCache>,
    video_id: &str,
    stream_url: &str,
    host: Option<&SharedYouTubeHost>,
    now: u64,
) {
    let token = super::hls::manifest_token(stream_url);
    if let Some(token) = token.as_deref() {
        forget_rejected_token(cache, host, token);
    }
    let client_name = stream_client_name(stream_url);
    let Some(records) = records else {
        log::warn!(
            target: "youtube-playback",
            "stream rejected by googlevideo outside the current session client={client_name} had_po_token={}",
            token.is_some(),
        );
        return;
    };
    if let Ok(mut cache) = cache.lock() {
        cache.remove_video(video_id);
    }
    let (first_report, cooling_down) = records
        .rejections
        .lock()
        .map(|mut rejections| {
            let first = rejections.record(
                video_id,
                &client_name,
                token.is_some(),
                stream_url,
                now,
                records.generation,
            );
            (first, rejections.is_gvs_cooling_down(now))
        })
        .unwrap_or((false, false));
    log::warn!(
        target: "youtube-playback",
        "stream rejected by googlevideo client={client_name} had_po_token={} first_report={first_report} gvs_cooling_down={cooling_down}",
        token.is_some(),
    );
}

pub async fn resolve_audio_streams(
    video_id: &str,
    auth: Option<&YouTubeAuth>,
) -> AppResult<Vec<YtAudioStream>> {
    resolve_audio_streams_with_host(video_id, auth, None, false).await
}

pub async fn resolve_audio_streams_with_host(
    video_id: &str,
    auth: Option<&YouTubeAuth>,
    host: Option<&SharedYouTubeHost>,
    force_refresh: bool,
) -> AppResult<Vec<YtAudioStream>> {
    resolve_audio_streams_with_strategy(video_id, auth, host, force_refresh, false).await
}

pub async fn resolve_audio_streams_with_strategy(
    video_id: &str,
    auth: Option<&YouTubeAuth>,
    host: Option<&SharedYouTubeHost>,
    force_refresh: bool,
    avoid_direct: bool,
) -> AppResult<Vec<YtAudioStream>> {
    resolve_audio_streams_with_source(
        video_id,
        auth,
        host,
        force_refresh,
        avoid_direct,
        "automatic",
        None,
    )
    .await
}

/// `deadline` 是调用方给这次解析定的截止时间（下载限时解析），交出前的尾字节探测要在它之前收尾
pub async fn resolve_audio_streams_with_source(
    video_id: &str,
    auth: Option<&YouTubeAuth>,
    host: Option<&SharedYouTubeHost>,
    force_refresh: bool,
    avoid_direct: bool,
    playback_source: &str,
    deadline: Option<tokio::time::Instant>,
) -> AppResult<Vec<YtAudioStream>> {
    let video_id = video_id.trim();
    if !valid_video_id(video_id) {
        return Err(AppError::Api("Invalid YouTube video id".into()));
    }
    let session = sync_playback_session(auth);
    let playback_source = normalize_playback_source(playback_source);
    let cache_key = format!(
        "{}|hls={avoid_direct}|source={playback_source}",
        stream_cache_key(video_id, auth)
    );
    let cached = AUDIO_STREAM_CACHE.lock().ok().and_then(|mut cache| {
        if force_refresh {
            cache.remove(&cache_key);
            None
        } else {
            cache.get(&cache_key, now_ms())
        }
    });
    if let Some(streams) = cached {
        session.remember_issued(&streams);
        return Ok(streams);
    }
    let http = playback_http_client(|| {
        host.map(|host| host.bypasses_system_proxy())
            .unwrap_or(true)
    })?;
    let request = ResolveRequest {
        video_id,
        auth,
        host,
        http: &http,
        force_refresh,
        avoid_direct,
        playback_source,
        cache_key: &cache_key,
        session: &session,
        deadline,
        rate_limit_hits: AtomicU32::new(0),
    };
    let streams =
        retry_with_fresh_bootstrap(|refresh_bootstrap| resolve_round(&request, refresh_bootstrap))
            .await
            .map_err(ResolveFailure::into_error)?;
    session.remember_issued(&streams);
    Ok(streams)
}

/// 收进缓存再交出：在缓存锁内再核一次令牌，等探测期间别处作废的令牌既不缓存也不交出
fn commit_streams(cache_key: &str, streams: Vec<YtAudioStream>) -> Vec<YtAudioStream> {
    match AUDIO_STREAM_CACHE.lock() {
        Ok(mut cache) => cache.put(cache_key.to_owned(), streams, now_ms()),
        Err(_) => streams,
    }
}

/// 整次解析失败：两轮的全部错误，以及是不是只差 GVS PO token
#[derive(Debug, Default)]
struct ResolveFailure {
    errors: Vec<String>,
    po_token_unavailable: Option<PoTokenUnavailable>,
}

impl ResolveFailure {
    /// 只差令牌时单独报出来（对齐 Android YouTubePoTokenUnavailableException），
    /// 前端据此给出专门的提示，否则用户只看到泛泛的取流失败，会误以为是网络或歌曲的问题
    fn into_error(self) -> AppError {
        let details = self.errors.join(" | ");
        match self.po_token_unavailable {
            Some(reason) => {
                log::warn!(
                    target: "youtube-playback",
                    "resolve failed for missing gvs po token reason={}: {details}",
                    reason.code(),
                );
                AppError::Api(format!(
                    "YouTube GVS PO token unavailable: {}",
                    reason.code()
                ))
            }
            None => AppError::Api(format!("YouTube playback failed: {details}")),
        }
    }
}

/// 跑一轮解析，不行再视结论换一份首页配置跑第二轮；失败时带回两轮的全部错误
async fn retry_with_fresh_bootstrap<F, Fut>(
    mut round: F,
) -> Result<Vec<YtAudioStream>, ResolveFailure>
where
    F: FnMut(bool) -> Fut,
    Fut: std::future::Future<Output = Result<Vec<YtAudioStream>, RoundOutcome>>,
{
    let mut failure = ResolveFailure::default();
    for attempt in 0..PLAYER_REQUEST_MAX_ATTEMPTS {
        let outcome = match round(attempt > 0).await {
            Ok(streams) => return Ok(streams),
            Err(outcome) => outcome,
        };
        failure.errors.extend(outcome.errors.iter().cloned());
        // 后一轮没再问到要令牌的客户端时，不能抹掉前一轮缺令牌的结论
        failure.po_token_unavailable = outcome
            .po_token_unavailable
            .or(failure.po_token_unavailable);
        if attempt + 1 == PLAYER_REQUEST_MAX_ATTEMPTS || !outcome.should_refresh_bootstrap() {
            break;
        }
        log::info!(
            target: "youtube-playback",
            "no client answered OK, refresh bootstrap before player retry: {}",
            outcome.errors.join(" | "),
        );
    }
    Err(failure)
}

struct ResolveRequest<'a> {
    video_id: &'a str,
    auth: Option<&'a YouTubeAuth>,
    host: Option<&'a SharedYouTubeHost>,
    http: &'a FallbackHttp,
    force_refresh: bool,
    avoid_direct: bool,
    playback_source: &'a str,
    cache_key: &'a str,
    session: &'a PlaybackSession,
    deadline: Option<tokio::time::Instant>,
    /// 整次解析（两轮合计）撞上 429/503 的次数，退避按它指数增长
    rate_limit_hits: AtomicU32,
}

/// 一轮解析没拿到可播的流时，判断要不要换一份首页配置再问一轮
#[derive(Default)]
struct RoundOutcome {
    errors: Vec<String>,
    /// 有客户端回了 OK：bootstrap 与账号上下文能用，问题出在签名、令牌或选流
    saw_ok: bool,
    /// 发出过 player 请求却没拿到 OK（非 OK 状态或请求失败）
    saw_player_failure: bool,
    /// 最后一次失败是 408、429 以外的 4xx：请求本身不被接受
    last_failure_non_retryable: bool,
    /// 要令牌的客户端回了 OK、其余来源都没拿到流，最后等令牌也没等到
    po_token_unavailable: Option<PoTokenUnavailable>,
}

impl RoundOutcome {
    /// 对齐 Android shouldRefreshBootstrapBeforePlayerRetry：见过 OK 时重拉首页换不来不同结果，
    /// 4xx 换新 bootstrap 也改变不了；只在 player 都没给出 OK 时怀疑 visitor 或配置被风控。
    /// 一次 player 请求都没发出（首页本身拿不到）时立刻重拉也没用
    fn should_refresh_bootstrap(&self) -> bool {
        !self.saw_ok && self.saw_player_failure && !self.last_failure_non_retryable
    }

    fn record_status(&mut self, status: &str) {
        if status == "OK" {
            self.saw_ok = true;
        } else {
            self.saw_player_failure = true;
            self.last_failure_non_retryable = false;
        }
    }

    fn record_request_failure(&mut self, status: Option<reqwest::StatusCode>) {
        self.saw_player_failure = true;
        self.last_failure_non_retryable = status.is_some_and(health::is_non_retryable_client_error);
    }
}

/// 一轮解析；refresh_bootstrap 时两份首页配置都强制重拉，令牌也强制重铸
async fn resolve_round(
    request: &ResolveRequest<'_>,
    refresh_bootstrap: bool,
) -> Result<Vec<YtAudioStream>, RoundOutcome> {
    let ResolveRequest {
        video_id,
        auth,
        host,
        http,
        force_refresh,
        avoid_direct,
        playback_source,
        cache_key,
        ..
    } = *request;
    let force_refresh = force_refresh || refresh_bootstrap;
    let logged_in = auth.is_some_and(YouTubeAuth::has_login);
    let mut outcome = RoundOutcome::default();
    let mut errors = Vec::new();
    let mut authenticated_bootstrap = BootstrapAttempt::default();
    let mut anonymous_bootstrap = BootstrapAttempt::default();
    let mut hls_fallback = Vec::new();
    let mut token_acquisition: Option<PoTokenAcquisition> = None;
    let mut token_pending_streams = Vec::new();
    // 本次解析里已被 googlevideo 拒绝的令牌：同一会话令牌挂在多个客户端的直链和清单上，不再拼给或交出后面的候选
    let mut rejected_tokens: Vec<String> = Vec::new();
    let probe = ProbeScope {
        client: http.primary(),
        records: request.session.records(),
        host,
        video_id,
        deadline: request.deadline,
    };
    let resolve_started = std::time::Instant::now();
    let deprioritized = STREAM_REJECTIONS
        .lock()
        .map(|mut rejections| rejections.deprioritized_clients(video_id, now_ms()))
        .unwrap_or_default();
    if !deprioritized.is_empty() {
        log::info!(
            target: "youtube-playback",
            "deprioritize clients after stream rejection: {}",
            deprioritized.join(","),
        );
    }
    // 播放侧同样跟随国际化开关，否则库列表和可播曲目的区域会不一致
    let locales =
        player_locale_candidates(super::innertube_locale(), super::is_international_mode());
    let (usable, suppressed) = usable_profiles(
        rejections::reorder_after_rejection(
            ordered_profiles_with_source(logged_in, playback_source),
            |profile| profile.client_name,
            &deprioritized,
        ),
        preferred_client(playback_source),
        &CLIENT_HEALTH,
        now_ms(),
    );
    // 第一轮只跑能立即出结果的客户端；还要等 player 预热或令牌铸造的挪到队尾，
    // 其它客户端都失败后再按原顺序阻塞重试，需要登录的内容不受影响
    let mut queue = ClientQueue::new(usable, suppressed);
    while let Some((profile, deferred)) = queue.next() {
        let profile_started = std::time::Instant::now();
        let bootstrap_slot = if profile.supports_authenticated_context {
            &mut authenticated_bootstrap
        } else {
            &mut anonymous_bootstrap
        };
        let bootstrap_auth = if profile.supports_authenticated_context {
            auth
        } else {
            None
        };
        // 第一轮不为首页配置等网络：有缓存或快照就直接用；登录态还没有时先让匿名客户端起播
        if !refresh_bootstrap && !deferred && !bootstrap_slot.is_resolved() {
            if let Some(value) = super::bootstrap::cached(
                http,
                bootstrap_auth,
                profile.supports_authenticated_context,
            ) {
                bootstrap_slot.set(value);
            } else if profile.supports_authenticated_context {
                super::bootstrap::refresh_in_background(http, bootstrap_auth, true);
                log::info!(target: "youtube-playback", "client={} deferred: bootstrap not cached", profile.client_name);
                queue.defer(profile);
                continue;
            }
        }
        let bootstrap = bootstrap_slot
            .get_or_fetch(|| {
                super::bootstrap::fetch(
                    http,
                    bootstrap_auth,
                    profile.supports_authenticated_context,
                    // 流级重试复用有效配置；只有上一轮 player 全部没给 OK 才换一份
                    refresh_bootstrap,
                )
            })
            .await;
        let Some(mut bootstrap) = bootstrap.cloned() else {
            errors.push(format!("{}:bootstrap_failed", profile.client_name));
            continue;
        };
        if profile.supports_authenticated_context && !bootstrap.player_js_url.is_empty() {
            let player_js_url = bootstrap.player_js_url.clone();
            if bootstrap.signature_timestamp.is_none() {
                bootstrap.signature_timestamp =
                    super::challenge::cached_signature_timestamp(&player_js_url);
            }
            if bootstrap.signature_timestamp.is_none()
                || !super::challenge::player_ready(&player_js_url)
            {
                super::challenge::warm(http.clone(), player_js_url.clone());
                if !deferred {
                    log::info!(target: "youtube-playback", "client={} deferred: player warming", profile.client_name);
                    queue.defer(profile);
                    continue;
                }
                if bootstrap.signature_timestamp.is_none() {
                    bootstrap.signature_timestamp =
                        super::challenge::signature_timestamp(http, &player_js_url).await;
                }
            }
        }
        if profile.requires_po_token && !deferred {
            if let Some(host) = host {
                let request = po_token_request(&bootstrap, auth, video_id);
                if host
                    .cached_po_token(
                        &request.fingerprint,
                        &request.remote_host,
                        &request.identity,
                        video_id,
                    )
                    .is_none()
                {
                    host.warm_po_token(request);
                    log::info!(target: "youtube-playback", "client={} deferred: po token not ready", profile.client_name);
                    queue.defer(profile);
                    continue;
                }
            }
        }
        if profile.requires_visitor_data && bootstrap.visitor_data.is_empty() {
            errors.push(format!("{}:missing_visitor", profile.client_name));
            continue;
        }
        let bootstrap_ms = profile_started.elapsed().as_millis();
        let health_generation = request.session.health_generation;
        let mut response = player_request(
            http,
            profile,
            video_id,
            &bootstrap,
            &locales[0],
            health_generation,
        )
        .await;
        let locale_retry = match (&response, locales.get(1)) {
            (Ok(value), Some(fallback)) => {
                let (status, _, _) = playability_summary(value);
                (status != "OK" && should_retry_player_locale_fallback(&status))
                    .then_some((status, fallback))
            }
            _ => None,
        };
        if let Some((status, fallback)) = locale_retry {
            outcome.record_status(&status);
            log::info!(
                target: "youtube-playback",
                "client={} status={status} retry with fallback locale {}/{}",
                profile.client_name,
                fallback.1,
                fallback.0,
            );
            response = player_request(
                http,
                profile,
                video_id,
                &bootstrap,
                fallback,
                health_generation,
            )
            .await;
        }
        let response = match response {
            Ok(value) => value,
            Err(error) => {
                outcome.record_request_failure(error.status);
                let backoff = error.status.and_then(|status| {
                    health::rate_limit_backoff(
                        status,
                        error.retry_after,
                        request.rate_limit_hits.load(Ordering::Relaxed),
                    )
                });
                if let Some(backoff) = backoff {
                    request.rate_limit_hits.fetch_add(1, Ordering::Relaxed);
                    log::warn!(
                        target: "youtube-playback",
                        "client={} rate limited, back off {}ms before the next client",
                        profile.client_name,
                        backoff.as_millis(),
                    );
                    tokio::time::sleep(backoff).await;
                }
                errors.push(format!("{}:request_failed", profile.client_name));
                continue;
            }
        };
        let (status, _, _) = playability_summary(&response);
        outcome.record_status(&status);
        let player_ms = profile_started.elapsed().as_millis();
        if status != "OK" {
            log::info!(
                target: "youtube-playback",
                "client={} status={status} bootstrap_ms={bootstrap_ms} player_ms={player_ms}",
                profile.client_name,
            );
            errors.push(format!("{}:{}", profile.client_name, status));
            continue;
        }
        let manifest = response
            .pointer("/streamingData/hlsManifestUrl")
            .and_then(Value::as_str)
            .filter(|url| super::hls::is_trusted_hls_url(url));
        let mut requires_token =
            profile.requires_po_token && response_needs_po_token(&response, avoid_direct);
        let start_token_acquisition = || {
            let host = host?;
            let request = po_token_request(&bootstrap, auth, video_id);
            Some(PoTokenAcquisition::new(
                host.mint_po_token(request, force_refresh),
                force_refresh,
            ))
        };
        if requires_token && token_acquisition.is_none() {
            token_acquisition = start_token_acquisition();
        }
        // 令牌预取与签名解析并行，短等待后让其它客户端接管
        let mut streams = if avoid_direct {
            Vec::new()
        } else {
            let challenge_wait = (!deferred).then_some(CHALLENGE_WARMUP_WAIT);
            match resolve_response_streams(http, &response, &bootstrap, challenge_wait).await {
                Ok(value) => value,
                Err(error) if is_challenge_warming(&error) => {
                    log::info!(target: "youtube-playback", "client={} deferred: challenge still solving", profile.client_name);
                    queue.defer(profile);
                    continue;
                }
                Err(_) => {
                    errors.push(format!("{}:challenge_failed", profile.client_name));
                    Vec::new()
                }
            }
        };
        // progressive 兜底可能在原始音频格式之外，需要沿用相同令牌校验
        requires_token |= profile.requires_po_token
            && streams
                .iter()
                .any(|stream| !super::hls::has_manifest_token(&stream.url));
        if requires_token && token_acquisition.is_none() {
            token_acquisition = start_token_acquisition();
        }
        let mut acquired_token = if requires_token {
            if let Some(acquisition) = token_acquisition.as_mut() {
                acquisition.fast_token().await
            } else {
                None
            }
        } else {
            None
        }
        .filter(|token| !rejected_tokens.contains(token));
        let duration_ms = response
            .pointer("/videoDetails/lengthSeconds")
            .and_then(|value| {
                value
                    .as_str()
                    .and_then(|value| value.parse::<u64>().ok())
                    .or_else(|| value.as_u64())
            })
            .unwrap_or(0)
            .saturating_mul(1000);
        if requires_token && acquired_token.is_none() && token_acquisition.is_some() {
            token_pending_streams.push(TokenPendingStreams {
                client_name: profile.client_name,
                streams: streams
                    .iter()
                    .filter(|stream| !super::hls::has_manifest_token(&stream.url))
                    .cloned()
                    .collect(),
                manifest: manifest
                    .filter(|url| !super::hls::has_manifest_token(url))
                    .map(str::to_owned),
                duration_ms,
            });
        }
        if profile.requires_po_token {
            if let Some(token) = &acquired_token {
                for stream in &mut streams {
                    if !super::hls::has_manifest_token(&stream.url) {
                        if let Some(url) = replace_query(&stream.url, "pot", token) {
                            stream.url = url;
                        }
                    }
                }
            }
            streams.retain(|stream| super::hls::has_manifest_token(&stream.url));
            let known_rejections = rejected_tokens.len();
            drop_rejected_token_groups(
                probe,
                profile.client_name,
                &mut streams,
                &mut rejected_tokens,
            )
            .await;
            if rejected_tokens.len() > known_rejections {
                acquired_token = acquired_token.filter(|token| !rejected_tokens.contains(token));
                errors.push(format!("{}:pot_rejected", profile.client_name));
            }
        }
        log::info!(
            target: "youtube-playback",
            "client={} streams={} token_required={requires_token} token={} bootstrap_ms={bootstrap_ms} player_ms={player_ms} profile_ms={} total_ms={}",
            profile.client_name,
            streams.len(),
            acquired_token.is_some(),
            profile_started.elapsed().as_millis(),
            resolve_started.elapsed().as_millis(),
        );
        if !avoid_direct && !streams.is_empty() {
            let streams = commit_streams(cache_key, streams);
            if !streams.is_empty() {
                return Ok(streams);
            }
        }
        if let Some(manifest) = manifest {
            let manifest = if profile.requires_po_token && !super::hls::has_manifest_token(manifest)
            {
                acquired_token
                    .as_ref()
                    .and_then(|token| super::hls::append_manifest_token(manifest, token))
            } else {
                Some(manifest.into())
            };
            if let Some(manifest) = manifest {
                collect_hls_candidates(
                    http,
                    &manifest,
                    duration_ms,
                    &rejected_tokens,
                    &mut hls_fallback,
                )
                .await;
            }
        }
        errors.push(format!("{}:no_playable_audio", profile.client_name));
    }
    // 先收下的清单候选可能挂着后面才被拒的令牌
    hls_fallback.retain(|stream| !carries_rejected_token(&stream.url, &rejected_tokens));
    // 所有其它来源都失败时复用预取结果，不重新请求 player 或重新铸造
    if hls_fallback.is_empty() && !token_pending_streams.is_empty() {
        if let Some(acquisition) = token_acquisition.as_mut() {
            let token = match finish_pending_token(acquisition, probe.records).await {
                Ok(token) => Some(token),
                Err(reason) => {
                    outcome.po_token_unavailable = Some(reason);
                    if !avoid_direct {
                        if let Some(streams) =
                            verified_tokenless_streams(probe, &token_pending_streams).await
                        {
                            return Ok(commit_streams(cache_key, streams));
                        }
                    }
                    None
                }
            };
            if let Some(token) = token.filter(|token| !rejected_tokens.contains(token)) {
                for pending in token_pending_streams {
                    if !avoid_direct {
                        let streams = pending
                            .streams
                            .into_iter()
                            .filter_map(|mut stream| {
                                stream.url = replace_query(&stream.url, "pot", &token)?;
                                Some(stream)
                            })
                            .collect::<Vec<_>>();
                        if let Some(stream) = streams.first() {
                            // 这些候选都挂着同一个令牌，被拒后其余候选和清单也不必再试
                            if verify_stream_tail(probe, pending.client_name, stream).await
                                == TailProbe::Rejected
                            {
                                errors.push(format!("{}:pot_rejected", pending.client_name));
                                rejected_tokens.push(token.clone());
                                break;
                            }
                            let streams = commit_streams(cache_key, streams);
                            if streams.is_empty() {
                                // 探测期间别处作废了这个令牌，其余候选和清单挂的也是它
                                break;
                            }
                            return Ok(streams);
                        }
                    }
                    if let Some(manifest) = pending
                        .manifest
                        .and_then(|manifest| super::hls::append_manifest_token(&manifest, &token))
                    {
                        collect_hls_candidates(
                            http,
                            &manifest,
                            pending.duration_ms,
                            &rejected_tokens,
                            &mut hls_fallback,
                        )
                        .await;
                    }
                }
            }
        }
    }
    hls_fallback.retain(|stream| !carries_rejected_token(&stream.url, &rejected_tokens));
    if !hls_fallback.is_empty() {
        hls_fallback.sort_by_key(|stream| std::cmp::Reverse(stream.bitrate));
        let streams = commit_streams(cache_key, hls_fallback);
        if !streams.is_empty() {
            return Ok(streams);
        }
    }
    outcome.errors = errors;
    Err(outcome)
}

#[cfg(test)]
mod tests {
    use super::{
        append_query_param, build_playback_client, build_player_body, build_player_request,
        collect_format_arrays, extract_audio_streams, ordered_profiles, parse_query_map,
        playback_client_profiles, replace_query, resolve_format_url, stream_user_agent_for_url,
        trusted_stream_url, STREAM_ANDROID_MUSIC_USER_AGENT, STREAM_ANDROID_USER_AGENT,
        STREAM_ANDROID_VR_USER_AGENT, STREAM_IOS_USER_AGENT, STREAM_WEB_USER_AGENT,
    };
    use serde_json::json;

    #[test]
    fn selected_source_is_first_without_losing_android_fallback_order() {
        for authenticated in [false, true] {
            for (source, client) in [
                ("visionos", "VISIONOS"),
                ("android_vr", "ANDROID_VR"),
                ("web_remix", "WEB_REMIX"),
                ("tv_html5", "TVHTML5"),
                ("web_creator", "WEB_CREATOR"),
            ] {
                let profiles = super::ordered_profiles_with_source(authenticated, source);
                assert_eq!(profiles[0].client_name, client);
                assert_eq!(profiles.len(), playback_client_profiles().len());
                let mut expected = ordered_profiles(authenticated);
                let selected = expected
                    .iter()
                    .position(|profile| profile.client_name == client)
                    .unwrap();
                let selected = expected.remove(selected);
                expected.insert(0, selected);
                assert_eq!(
                    profiles
                        .iter()
                        .map(|profile| profile.client_version)
                        .collect::<Vec<_>>(),
                    expected
                        .iter()
                        .map(|profile| profile.client_version)
                        .collect::<Vec<_>>()
                );
            }
        }
        assert_eq!(super::normalize_playback_source("unknown"), "automatic");
        assert_eq!(super::normalize_playback_source(" WEB_REMIX "), "web_remix");
    }

    #[tokio::test]
    async fn video_challenges_do_not_delay_an_already_playable_audio_format() {
        let bootstrap: super::PlaybackBootstrap = serde_json::from_value(json!({
            "api_key":"fixture", "client_version":"fixture", "visitor_data":"",
            "player_js_url":"https://untrusted.invalid/player.js", "signature_timestamp":null,
            "session_index":"0", "user_session_id":"", "delegated_session_id":"", "logged_in":false
        }))
        .unwrap();
        let client = build_playback_client(true).unwrap();
        let http = crate::api::transport::FallbackHttp::new(&client, "fixture");
        let response = json!({"streamingData":{"adaptiveFormats":[
            {"mimeType":"video/mp4", "signatureCipher":"url=https%3A%2F%2Frr.googlevideo.com%2Fvideo&s=irrelevant-video-challenge"},
            {"mimeType":"audio/mp4", "url":"https://rr.googlevideo.com/audio?c=VISIONOS", "bitrate":160000}
        ]}});
        let streams = super::resolve_response_streams(&http, &response, &bootstrap, None)
            .await
            .unwrap();
        assert_eq!(streams.len(), 1);
        assert_eq!(streams[0].bitrate, 160000);
    }

    #[tokio::test]
    async fn unusable_audio_formats_preserve_progressive_fallback() {
        let bootstrap: super::PlaybackBootstrap = serde_json::from_value(json!({
            "api_key":"fixture", "client_version":"fixture", "visitor_data":"",
            "player_js_url":"https://untrusted.invalid/player.js", "signature_timestamp":null,
            "session_index":"0", "user_session_id":"", "delegated_session_id":"", "logged_in":false
        }))
        .unwrap();
        let client = build_playback_client(true).unwrap();
        let http = crate::api::transport::FallbackHttp::new(&client, "fixture");
        for audio in [
            json!({"mimeType":"audio/mp4", "bitrate":160000}),
            json!({"mimeType":"audio/mp4", "signatureCipher":"url=https%3A%2F%2Frr.googlevideo.com%2Faudio&s=unavailable-audio-challenge"}),
        ] {
            let response = json!({"streamingData":{
                "adaptiveFormats":[audio],
                "formats":[{"mimeType":"video/mp4", "url":"https://rr.googlevideo.com/progressive?c=VISIONOS", "bitrate":128000}]
            }});
            let streams = super::resolve_response_streams(&http, &response, &bootstrap, None)
                .await
                .unwrap();
            assert_eq!(streams.len(), 1);
            assert_eq!(streams[0].mime_type, "video/mp4");
            assert_eq!(streams[0].bitrate, 128000);
            assert!(streams[0].url.contains("/progressive"));
        }
    }

    #[tokio::test]
    async fn failed_bootstrap_is_not_retried_for_each_client_in_the_same_resolve() {
        let mut attempt = super::BootstrapAttempt::<usize>::default();
        let mut hits = 0;
        for _ in 0..4 {
            let value = attempt
                .get_or_fetch(|| async {
                    hits += 1;
                    Err(neri_common::error::AppError::Api(
                        "fixture unavailable".into(),
                    ))
                })
                .await;
            assert!(value.is_none());
        }
        assert_eq!(hits, 1);
    }

    fn minted(token: Option<String>) -> super::PoTokenMint {
        token.map_or(super::PoTokenMint::Failed, super::PoTokenMint::Token)
    }

    #[tokio::test]
    async fn slow_po_token_yields_to_fallback_and_is_reused_without_a_second_mint() {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let mut acquisition =
            super::PoTokenAcquisition::new(async { minted(receiver.await.ok()) }, false);
        let started = std::time::Instant::now();
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(1), acquisition.fast_token())
                .await
                .unwrap()
                .is_none()
        );
        assert!(started.elapsed() >= super::PO_TOKEN_FAST_PATH_WAIT);
        assert!(acquisition.fast_token().await.is_none());
        sender.send("fixture-token".to_string()).unwrap();
        assert_eq!(acquisition.finish().await.as_deref(), Some("fixture-token"));
        assert_eq!(
            acquisition.fast_token().await.as_deref(),
            Some("fixture-token")
        );
    }

    struct CancelGuard(Option<tokio::sync::oneshot::Sender<()>>);
    impl Drop for CancelGuard {
        fn drop(&mut self) {
            if let Some(sender) = self.0.take() {
                let _ = sender.send(());
            }
        }
    }

    #[tokio::test]
    async fn pending_po_token_is_cancelled_when_a_faster_client_wins() {
        let (started_sender, started_receiver) = tokio::sync::oneshot::channel();
        let (cancelled_sender, cancelled_receiver) = tokio::sync::oneshot::channel();
        let acquisition = super::PoTokenAcquisition::new(
            async move {
                let _guard = CancelGuard(Some(cancelled_sender));
                let _ = started_sender.send(());
                std::future::pending::<super::PoTokenMint>().await
            },
            false,
        );
        started_receiver.await.unwrap();
        drop(acquisition);
        tokio::time::timeout(std::time::Duration::from_secs(1), cancelled_receiver)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn a_forced_remint_outlives_a_resolve_won_by_a_tokenless_client() {
        let (started_sender, started_receiver) = tokio::sync::oneshot::channel();
        let (token_sender, token_receiver) = tokio::sync::oneshot::channel::<String>();
        let (done_sender, done_receiver) = tokio::sync::oneshot::channel();
        let acquisition = super::PoTokenAcquisition::new(
            async move {
                let _ = started_sender.send(());
                let token = token_receiver.await.ok();
                let _ = done_sender.send(token.clone());
                minted(token)
            },
            true,
        );
        started_receiver.await.unwrap();
        // VISIONOS 先给出流，这次解析随即结束；强制重铸照样铸完，新令牌留给下一次解析
        drop(acquisition);
        token_sender.send("fresh-token".into()).unwrap();
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(1), done_receiver)
                .await
                .unwrap()
                .unwrap()
                .as_deref(),
            Some("fresh-token")
        );
    }

    #[tokio::test]
    async fn a_slow_po_token_keeps_minting_in_the_background_after_the_final_wait() {
        let (sender, receiver) = tokio::sync::oneshot::channel::<String>();
        let (done_sender, done_receiver) = tokio::sync::oneshot::channel();
        let mut acquisition = super::PoTokenAcquisition::new(
            async move {
                let token = receiver.await.ok();
                let _ = done_sender.send(token.clone());
                minted(token)
            },
            false,
        );
        assert!(acquisition
            .finish_within(std::time::Duration::from_millis(20))
            .await
            .is_none());
        // 等不到不等于铸不出，也不能取消：铸好的令牌留给下一次解析
        assert!(!acquisition.unavailable);
        drop(acquisition);
        sender.send("late-token".into()).unwrap();
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(1), done_receiver)
                .await
                .unwrap()
                .unwrap()
                .as_deref(),
            Some("late-token")
        );
    }

    #[tokio::test]
    async fn a_mint_that_ended_without_a_token_is_reported_as_unavailable() {
        let mut acquisition =
            super::PoTokenAcquisition::new(async { super::PoTokenMint::Failed }, false);
        assert!(acquisition.finish().await.is_none());
        assert!(acquisition.unavailable);
        let mut minted = super::PoTokenAcquisition::new(
            async { super::PoTokenMint::Token("token".to_string()) },
            false,
        );
        assert_eq!(minted.finish().await.as_deref(), Some("token"));
        assert!(!minted.unavailable);
    }

    #[tokio::test]
    async fn a_mint_that_yielded_to_foreground_login_is_not_reported_as_unavailable() {
        let mut acquisition =
            super::PoTokenAcquisition::new(async { super::PoTokenMint::Yielded }, false);
        assert!(acquisition.fast_token().await.is_none());
        assert!(acquisition.finish().await.is_none());
        // 登录窗口关掉后就能铸，不能因此开启半小时 tokenless 优先，也不报成 empty
        assert!(!acquisition.unavailable);
    }

    #[tokio::test]
    async fn an_inconclusive_mint_is_not_reported_as_unavailable() {
        let mut acquisition =
            super::PoTokenAcquisition::new(async { super::PoTokenMint::Inconclusive }, false);
        assert!(acquisition.finish().await.is_none());
        // 窗口一时建不起来不能当成会话铸不出：不开启 tokenless 优先，缺令牌时报 timeout 而不是 empty
        assert!(!acquisition.unavailable);
    }

    #[test]
    fn bootstrap_is_refreshed_only_when_no_player_answered_ok() {
        use reqwest::StatusCode;
        let round = |events: &[Result<&str, Option<StatusCode>>]| {
            let mut outcome = super::RoundOutcome::default();
            for event in events {
                match event {
                    Ok(status) => outcome.record_status(status),
                    Err(status) => outcome.record_request_failure(*status),
                }
            }
            outcome.should_refresh_bootstrap()
        };
        // visitor 或配置被风控时每个客户端都不给 OK
        assert!(round(&[
            Ok("LOGIN_REQUIRED"),
            Ok("UNPLAYABLE"),
            Ok("ERROR")
        ]));
        assert!(round(&[Ok("LOGIN_REQUIRED"), Err(None)]));
        assert!(round(&[Err(Some(StatusCode::TOO_MANY_REQUESTS))]));
        assert!(round(&[Err(Some(StatusCode::REQUEST_TIMEOUT))]));
        assert!(round(&[Err(Some(StatusCode::SERVICE_UNAVAILABLE))]));
        // 见过 OK 说明 bootstrap 能用，签名或选流失败重拉首页换不来不同结果
        assert!(!round(&[Ok("OK"), Ok("LOGIN_REQUIRED")]));
        assert!(!round(&[Ok("UNPLAYABLE"), Ok("OK")]));
        // 4xx 是请求本身不被接受
        assert!(!round(&[
            Ok("LOGIN_REQUIRED"),
            Err(Some(StatusCode::BAD_REQUEST))
        ]));
        assert!(round(&[
            Err(Some(StatusCode::FORBIDDEN)),
            Ok("LOGIN_REQUIRED")
        ]));
        // 一次 player 请求都没发出去（首页本身拿不到）时立刻重拉也没用
        assert!(!round(&[]));
    }

    #[tokio::test]
    async fn a_round_without_any_ok_is_retried_once_with_a_fresh_bootstrap() {
        let failed_round = |statuses: &[&str]| {
            let mut outcome = super::RoundOutcome::default();
            for status in statuses {
                outcome.record_status(status);
                outcome.errors.push(format!("CLIENT:{status}"));
            }
            outcome
        };
        // 第一轮全部 LOGIN_REQUIRED，换一份首页配置后放得出来
        let mut calls = Vec::new();
        let streams = super::retry_with_fresh_bootstrap(|refresh| {
            calls.push(refresh);
            let result = if refresh {
                Ok(vec![tokenized_stream(
                    "https://rr1.googlevideo.com",
                    "t",
                    1,
                )])
            } else {
                Err(failed_round(&["LOGIN_REQUIRED", "LOGIN_REQUIRED"]))
            };
            async move { result }
        })
        .await
        .unwrap();
        assert_eq!(streams.len(), 1);
        assert_eq!(calls, [false, true]);
        // 换了也不行就停在第二轮，两轮的错误都留着
        let mut calls = Vec::new();
        let errors = super::retry_with_fresh_bootstrap(|refresh| {
            calls.push(refresh);
            let result = Err(failed_round(&["ERROR"]));
            async move { result }
        })
        .await
        .unwrap_err();
        assert_eq!(calls, [false, true]);
        assert_eq!(errors.errors, ["CLIENT:ERROR", "CLIENT:ERROR"]);
        assert!(errors.po_token_unavailable.is_none());
        // 见过 OK 只是签名失败：首页配置没问题，不重拉
        let mut calls = Vec::new();
        assert!(super::retry_with_fresh_bootstrap(|refresh| {
            calls.push(refresh);
            let result = Err(failed_round(&["OK", "UNPLAYABLE"]));
            async move { result }
        })
        .await
        .is_err());
        assert_eq!(calls, [false]);
    }

    #[tokio::test]
    async fn a_missing_po_token_is_reported_as_its_own_failure() {
        let token_round = || super::RoundOutcome {
            errors: vec![
                "VISIONOS:LOGIN_REQUIRED".into(),
                "WEB_REMIX:no_playable_audio".into(),
            ],
            saw_ok: true,
            po_token_unavailable: Some(super::PoTokenUnavailable::Timeout),
            ..Default::default()
        };
        let failure = super::retry_with_fresh_bootstrap(|_| {
            let result = Err(token_round());
            async move { result }
        })
        .await
        .unwrap_err();
        assert_eq!(
            failure.into_error().to_string(),
            "API error: YouTube GVS PO token unavailable: timeout"
        );
        let empty = super::ResolveFailure {
            errors: vec!["WEB_REMIX:no_playable_audio".into()],
            po_token_unavailable: Some(super::PoTokenUnavailable::Empty),
        };
        assert_eq!(
            empty.into_error().to_string(),
            "API error: YouTube GVS PO token unavailable: empty"
        );
        // 其它失败照旧带上每个客户端的结论
        let generic = super::ResolveFailure {
            errors: vec![
                "VISIONOS:UNPLAYABLE".into(),
                "ANDROID_VR:request_failed".into(),
            ],
            po_token_unavailable: None,
        };
        assert_eq!(
            generic.into_error().to_string(),
            "API error: YouTube playback failed: VISIONOS:UNPLAYABLE | ANDROID_VR:request_failed"
        );
        // 重拉首页那一轮没再问到要令牌的客户端，前一轮缺令牌的结论保留
        let mut rounds = vec![
            super::RoundOutcome {
                errors: vec!["CLIENT:UNPLAYABLE".into()],
                saw_player_failure: true,
                ..Default::default()
            },
            super::RoundOutcome {
                errors: vec!["WEB_REMIX:no_playable_audio".into()],
                saw_player_failure: true,
                po_token_unavailable: Some(super::PoTokenUnavailable::Empty),
                ..Default::default()
            },
        ];
        let failure = super::retry_with_fresh_bootstrap(|_| {
            let result = Err(rounds.pop().unwrap());
            async move { result }
        })
        .await
        .unwrap_err();
        assert_eq!(
            failure.po_token_unavailable,
            Some(super::PoTokenUnavailable::Empty)
        );
        assert_eq!(failure.errors.len(), 2);
    }

    #[test]
    fn player_locale_falls_back_once_unless_the_region_was_chosen_explicitly() {
        let locale = |hl: &str, gl: &str| (hl.to_string(), gl.to_string());
        assert_eq!(
            super::player_locale_candidates(locale("ja", "JP"), false),
            [locale("ja", "JP"), locale("zh-CN", "JP")]
        );
        assert_eq!(
            super::player_locale_candidates(locale("zh-CN", "JP"), false),
            [locale("zh-CN", "JP")]
        );
        assert_eq!(
            super::player_locale_candidates(locale("en", "US"), true),
            [locale("en", "US")]
        );
        for status in ["UNPLAYABLE", "ERROR", "unplayable", ""] {
            assert!(
                super::should_retry_player_locale_fallback(status),
                "{status}"
            );
        }
        for status in [
            "LOGIN_REQUIRED",
            "CONTENT_CHECK_REQUIRED",
            "AGE_CHECK_REQUIRED",
            "login_required",
        ] {
            assert!(
                !super::should_retry_player_locale_fallback(status),
                "{status}"
            );
        }
    }

    #[test]
    fn clients_that_keep_rejecting_requests_are_asked_last_unless_chosen_by_the_user() {
        let health = std::sync::Mutex::new(super::ClientHealth::default());
        let now = super::now_ms();
        for _ in 0..3 {
            health.lock().unwrap().record_rejection("WEB_CREATOR", now);
        }
        let names = |profiles: Vec<&super::PlayerClientProfile>| {
            profiles
                .iter()
                .map(|profile| profile.client_name)
                .collect::<Vec<_>>()
        };
        let (usable, suppressed) =
            super::usable_profiles(ordered_profiles(true), None, &health, now);
        assert_eq!(
            names(usable),
            ["WEB_REMIX", "TVHTML5", "TVHTML5", "VISIONOS", "ANDROID_VR"]
        );
        // 被压制的仍留着兜底：只有它能放的内容不能等到压制到期
        assert_eq!(names(suppressed), ["WEB_CREATOR"]);
        let (usable, suppressed) = super::usable_profiles(
            super::ordered_profiles_with_source(true, "web_creator"),
            super::preferred_client("web_creator"),
            &health,
            now,
        );
        assert_eq!(names(usable)[0], "WEB_CREATOR");
        assert!(suppressed.is_empty());
        // 全部被压制时一个不少，都在兜底里
        for client in ["WEB_REMIX", "TVHTML5", "VISIONOS", "ANDROID_VR"] {
            for _ in 0..3 {
                health.lock().unwrap().record_rejection(client, now);
            }
        }
        let (usable, suppressed) =
            super::usable_profiles(ordered_profiles(false), None, &health, now);
        assert!(usable.is_empty());
        assert_eq!(suppressed.len(), playback_client_profiles().len());
    }

    fn fixture_bootstrap(
        cookies: Vec<crate::auth::state::CookieEntry>,
    ) -> super::PlaybackBootstrap {
        let mut bootstrap: super::PlaybackBootstrap = serde_json::from_value(json!({
            "api_key": "fixture-key", "client_version": "1", "visitor_data": "fixture-visitor",
            "player_js_url": "", "signature_timestamp": null, "session_index": "1",
            "user_session_id": "", "delegated_session_id": "", "logged_in": true,
            "remote_host": "fixture-remote", "data_sync_id": "fixture-account||fixture-session"
        }))
        .unwrap();
        bootstrap.cookies = cookies;
        bootstrap
    }

    fn fixture_cookie(name: &str, value: &str) -> crate::auth::state::CookieEntry {
        crate::auth::state::CookieEntry {
            name: name.into(),
            value: value.into(),
            domain: ".youtube.com".into(),
        }
    }

    #[test]
    fn po_token_session_ignores_cookies_the_bootstrap_page_renewed() {
        use crate::api::youtube::bootstrap::auth_fingerprint;
        let auth = crate::auth::state::YouTubeAuth {
            cookies: vec![
                fixture_cookie("SAPISID", "sap"),
                fixture_cookie("SID", "sid"),
                fixture_cookie("__Secure-1PSIDTS", "ts-a"),
                fixture_cookie("SIDCC", "cc-a"),
            ],
            nickname: None,
            avatar_url: None,
            auth_user: Some("1".into()),
        };
        // 在线拉首页时响应顺带续了 *PSIDTS、SIDCC，又发了访客 Cookie
        let mut live_cookies = auth.cookies.clone();
        live_cookies[2].value = "ts-b".into();
        live_cookies[3].value = "cc-b".into();
        live_cookies.push(fixture_cookie("YSC", "ysc"));
        live_cookies.push(fixture_cookie("VISITOR_INFO1_LIVE", "visitor"));
        let live = super::po_token_request(&fixture_bootstrap(live_cookies), Some(&auth), "video");
        let archived = super::po_token_request(
            &fixture_bootstrap(auth.cookies.clone()),
            Some(&auth),
            "video",
        );
        assert_eq!(live.fingerprint, auth_fingerprint(Some(&auth)));
        assert_eq!(live.fingerprint, archived.fingerprint);
        assert_eq!(live.identity, "fixture-account||fixture-session");
        assert_eq!(live.remote_host, "fixture-remote");
        assert_eq!(live.auth.auth_user.as_deref(), Some("1"));
        assert_eq!(live.session, auth_fingerprint(Some(&auth)));
        // 首页响应连稳定 Cookie 都换了：令牌按实际铸造的 Cookie 缓存，铸不出的结论仍记给存档会话
        let mut renewed = auth.cookies.clone();
        renewed[1].value = "sid-renewed".into();
        let renewed = super::po_token_request(&fixture_bootstrap(renewed), Some(&auth), "video");
        assert_ne!(renewed.fingerprint, auth_fingerprint(Some(&auth)));
        assert_eq!(renewed.session, auth_fingerprint(Some(&auth)));
        // 游客每次拿到的访客 Cookie 都不同，指纹恒定，令牌靠 visitorData 区分
        let mut guest = fixture_bootstrap(vec![fixture_cookie("VISITOR_INFO1_LIVE", "visitor-b")]);
        guest.logged_in = false;
        let guest = super::po_token_request(&guest, None, "video");
        assert_eq!(guest.fingerprint, auth_fingerprint(None));
        assert_eq!(guest.identity, "fixture-visitor");
    }

    #[derive(Default)]
    struct WarmRecordingHost {
        cached: Option<String>,
        warmed: std::sync::Mutex<Vec<super::PoTokenRequest>>,
    }

    impl crate::api::youtube::host::YouTubeHost for WarmRecordingHost {
        fn bypasses_system_proxy(&self) -> bool {
            true
        }

        fn cached_po_token(&self, _: &str, _: &str, _: &str, _: &str) -> Option<String> {
            self.cached.clone()
        }

        fn warm_po_token(&self, request: super::PoTokenRequest) {
            self.warmed.lock().unwrap().push(request);
        }

        fn mint_po_token(
            &self,
            _: super::PoTokenRequest,
            _: bool,
        ) -> crate::api::youtube::host::PoTokenFuture {
            Box::pin(async { super::PoTokenMint::Failed })
        }

        fn invalidate_po_token(&self, _: &str) {}
    }

    #[test]
    fn startup_warm_mints_for_the_same_session_the_first_resolve_will_ask_for() {
        let auth = crate::auth::state::YouTubeAuth {
            cookies: vec![
                fixture_cookie("SAPISID", "sap"),
                fixture_cookie("SID", "sid"),
            ],
            nickname: None,
            avatar_url: None,
            auth_user: Some("1".into()),
        };
        let bootstrap = fixture_bootstrap(auth.cookies.clone());
        let host = std::sync::Arc::new(WarmRecordingHost::default());
        let shared: super::SharedYouTubeHost = host.clone();
        assert!(super::warm_po_token_with(
            Some(bootstrap.clone()),
            &auth,
            &shared
        ));
        let expected = super::po_token_request(&bootstrap, Some(&auth), super::WARM_VIDEO_ID);
        {
            let warmed = host.warmed.lock().unwrap();
            assert_eq!(warmed.len(), 1);
            assert_eq!(warmed[0].fingerprint, expected.fingerprint);
            assert_eq!(warmed[0].remote_host, expected.remote_host);
            assert_eq!(warmed[0].identity, expected.identity);
        }
        // 没有首页配置、已有令牌、未登录时都不预热
        assert!(!super::warm_po_token_with(None, &auth, &shared));
        let cached: super::SharedYouTubeHost = std::sync::Arc::new(WarmRecordingHost {
            cached: Some("token".into()),
            ..Default::default()
        });
        assert!(!super::warm_po_token_with(Some(bootstrap), &auth, &cached));
        let guest = crate::auth::state::YouTubeAuth {
            cookies: vec![fixture_cookie("VISITOR_INFO1_LIVE", "visitor")],
            nickname: None,
            avatar_url: None,
            auth_user: None,
        };
        assert!(!super::warm_po_token_session(Some(&guest), &shared));
        assert!(!super::warm_po_token_session(None, &shared));
        assert_eq!(host.warmed.lock().unwrap().len(), 1);
    }

    struct RecordingHost(std::sync::Mutex<Vec<String>>);

    impl crate::api::youtube::host::YouTubeHost for RecordingHost {
        fn bypasses_system_proxy(&self) -> bool {
            true
        }

        fn cached_po_token(&self, _: &str, _: &str, _: &str, _: &str) -> Option<String> {
            None
        }

        fn warm_po_token(&self, _: super::PoTokenRequest) {}

        fn mint_po_token(
            &self,
            _: super::PoTokenRequest,
            _: bool,
        ) -> crate::api::youtube::host::PoTokenFuture {
            Box::pin(async { super::PoTokenMint::Failed })
        }

        fn invalidate_po_token(&self, token: &str) {
            self.0.lock().unwrap().push(token.into());
        }
    }

    fn recording_host() -> (std::sync::Arc<RecordingHost>, super::SharedYouTubeHost) {
        let host = std::sync::Arc::new(RecordingHost(Default::default()));
        let shared: super::SharedYouTubeHost = host.clone();
        (host, shared)
    }

    /// 本地模拟 googlevideo：0-0 照样放行，尾字节按 tail_status 应答，记录每个请求的头
    async fn spawn_stream_server(
        tail_status: &'static str,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        spawn_stream_server_with(move |_| tail_status).await
    }

    /// 尾字节的应答按请求头（小写）决定
    async fn spawn_stream_server_with(
        tail_status: impl Fn(&str) -> &'static str + Send + 'static,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = Vec::new();
                let mut buffer = [0u8; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let Ok(read) = socket.read(&mut buffer).await else {
                        break;
                    };
                    if read == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..read]);
                }
                let head = String::from_utf8_lossy(&request).to_ascii_lowercase();
                let status = if head.contains("range: bytes=0-0") {
                    "206 Partial Content"
                } else {
                    tail_status(&head)
                };
                seen.lock().unwrap().push(head);
                let response =
                    format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        (format!("http://{address}"), requests)
    }

    fn scope<'a>(
        client: &'a reqwest::Client,
        records: super::rejections::SessionRecords<'a>,
        host: Option<&'a super::SharedYouTubeHost>,
        video_id: &'a str,
    ) -> super::ProbeScope<'a> {
        super::ProbeScope {
            client,
            records,
            host,
            video_id,
            deadline: None,
        }
    }

    fn probe_client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    fn tokenized_stream(base: &str, token: &str, content_length: u64) -> super::YtAudioStream {
        super::YtAudioStream {
            url: format!("{base}/videoplayback?c=WEB_REMIX&itag=140&pot={token}"),
            stream_type: crate::api::youtube::client::YtStreamType::Direct,
            bitrate: 128_000,
            mime_type: "audio/mp4".into(),
            content_length,
        }
    }

    #[tokio::test]
    async fn tail_probe_rejection_drops_the_token_and_pushes_the_client_back() {
        let (base, requests) = spawn_stream_server("403 Forbidden").await;
        let (host, shared) = recording_host();
        let rejections = std::sync::Mutex::new(super::StreamRejections::default());
        let stream = tokenized_stream(&base, "rejected-token", 3_586_688);
        let verdict = super::verify_stream_tail(
            scope(
                &probe_client(),
                super::rejections::SessionRecords::current(&rejections),
                Some(&shared),
                "video-a",
            ),
            "WEB_REMIX",
            &stream,
        )
        .await;
        assert_eq!(verdict, super::TailProbe::Rejected);
        assert_eq!(*host.0.lock().unwrap(), ["rejected-token"]);
        {
            let now = super::now_ms();
            let mut state = rejections.lock().unwrap();
            assert_eq!(state.deprioritized_clients("video-a", now), ["WEB_REMIX"]);
            assert!(state.deprioritized_clients("video-b", now).is_empty());
        }
        // 探的是最后一个字节，并与 neri-playback 拉流用同样的 UA 和 Referer
        let head = requests.lock().unwrap()[0].clone();
        assert!(head.contains("range: bytes=3586687-3586687"), "{head}");
        assert!(head.contains(&format!(
            "user-agent: {}",
            STREAM_WEB_USER_AGENT.to_ascii_lowercase()
        )));
        assert!(head.contains("referer: https://music.youtube.com"));
        // 第二首也被拒：所有要 token 的客户端都先往后放
        let stream = tokenized_stream(&base, "another-token", 1000);
        assert_eq!(
            super::verify_stream_tail(
                scope(
                    &probe_client(),
                    super::rejections::SessionRecords::current(&rejections),
                    Some(&shared),
                    "video-b"
                ),
                "WEB_REMIX",
                &stream
            )
            .await,
            super::TailProbe::Rejected
        );
        assert!(rejections
            .lock()
            .unwrap()
            .is_gvs_cooling_down(super::now_ms()));
    }

    /// 本地模拟出口 IP 对不上时的 googlevideo：一律 302 到 location
    async fn spawn_redirect_server(location: String) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buffer = [0u8; 4096];
                let _ = socket.read(&mut buffer).await;
                let response = format!(
                    "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        format!("http://{address}")
    }

    #[tokio::test]
    async fn tail_probe_judges_the_node_a_googlevideo_redirect_lands_on() {
        fn media_path(url: &url::Url) -> bool {
            url.path() == "/videoplayback"
        }
        // 与解析时探测用的是同一种客户端：自己不跟随跳转
        let client = build_playback_client(true).unwrap();
        for (tail_status, expected) in [
            ("403 Forbidden", super::TailProbe::Rejected),
            ("206 Partial Content", super::TailProbe::Accepted),
        ] {
            let (node, requests) = spawn_stream_server(tail_status).await;
            let origin = spawn_redirect_server(format!(
                "{node}/videoplayback?c=WEB_REMIX&itag=140&pot=node-token"
            ))
            .await;
            let (host, shared) = recording_host();
            let rejections = std::sync::Mutex::new(super::StreamRejections::default());
            let verdict = super::tail_probe::verify_tail(
                scope(
                    &client,
                    super::rejections::SessionRecords::current(&rejections),
                    Some(&shared),
                    "video-a",
                ),
                "WEB_REMIX",
                &tokenized_stream(&origin, "node-token", 1000),
                media_path,
            )
            .await;
            assert_eq!(verdict, expected, "{tail_status}");
            let heads = requests.lock().unwrap().clone();
            assert_eq!(heads.len(), 1);
            assert!(heads[0].contains("range: bytes=999-999"), "{}", heads[0]);
            let rejected = expected == super::TailProbe::Rejected;
            assert_eq!(host.0.lock().unwrap().len(), usize::from(rejected));
        }
        // 跳到 googlevideo 媒体直链以外的地方不跟，按无结论处理
        let (elsewhere, requests) = spawn_stream_server("403 Forbidden").await;
        let origin = spawn_redirect_server(format!("{elsewhere}/elsewhere?pot=node-token")).await;
        let (host, shared) = recording_host();
        let rejections = std::sync::Mutex::new(super::StreamRejections::default());
        assert_eq!(
            super::tail_probe::verify_tail(
                scope(
                    &client,
                    super::rejections::SessionRecords::current(&rejections),
                    Some(&shared),
                    "video-a"
                ),
                "WEB_REMIX",
                &tokenized_stream(&origin, "node-token", 1000),
                media_path
            )
            .await,
            super::TailProbe::Inconclusive
        );
        assert!(requests.lock().unwrap().is_empty());
        assert!(host.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn accepted_tail_resets_the_consecutive_rejection_count() {
        let (base, _) = spawn_stream_server("206 Partial Content").await;
        let (host, shared) = recording_host();
        let rejections = std::sync::Mutex::new(super::StreamRejections::default());
        let now = super::now_ms();
        rejections.lock().unwrap().record(
            "video-a",
            "WEB_REMIX",
            true,
            "https://rr1.googlevideo.com/videoplayback?id=earlier",
            now,
            None,
        );
        let stream = tokenized_stream(&base, "accepted-token", 1000);
        assert_eq!(
            super::verify_stream_tail(
                scope(
                    &probe_client(),
                    super::rejections::SessionRecords::current(&rejections),
                    Some(&shared),
                    "video-b"
                ),
                "WEB_REMIX",
                &stream
            )
            .await,
            super::TailProbe::Accepted
        );
        assert!(host.0.lock().unwrap().is_empty());
        rejections.lock().unwrap().record(
            "video-c",
            "WEB_REMIX",
            true,
            "https://rr1.googlevideo.com/videoplayback?id=later",
            now,
            None,
        );
        assert!(!rejections.lock().unwrap().is_gvs_cooling_down(now));
    }

    #[tokio::test]
    async fn timeouts_errors_and_unknown_lengths_are_not_rejections() {
        let (host, shared) = recording_host();
        let rejections = std::sync::Mutex::new(super::StreamRejections::default());
        let unreachable = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}", listener.local_addr().unwrap())
        };
        let (server_error, requests) = spawn_stream_server("500 Internal Server Error").await;
        for stream in [
            tokenized_stream(&unreachable, "token", 1000),
            tokenized_stream(&server_error, "token", 1000),
            tokenized_stream(&server_error, "token", 0),
            tokenized_stream(&server_error, "token", 1),
        ] {
            assert_eq!(
                super::verify_stream_tail(
                    scope(
                        &probe_client(),
                        super::rejections::SessionRecords::current(&rejections),
                        Some(&shared),
                        "video-a"
                    ),
                    "WEB_REMIX",
                    &stream
                )
                .await,
                super::TailProbe::Inconclusive
            );
        }
        // 长度未知或只有一个字节时不发请求
        assert_eq!(requests.lock().unwrap().len(), 1);
        assert!(host.0.lock().unwrap().is_empty());
        assert!(rejections
            .lock()
            .unwrap()
            .deprioritized_clients("video-a", super::now_ms())
            .is_empty());
    }

    #[tokio::test]
    async fn a_tail_rejection_seen_after_switching_accounts_is_not_recorded_for_the_new_one() {
        let (base, _) = spawn_stream_server("403 Forbidden").await;
        let (host, shared) = recording_host();
        let rejections = std::sync::Mutex::new(super::StreamRejections::default());
        rejections.lock().unwrap().sync_session("account-a");
        // 账号 A 开始解析时绑定的代次
        let records = super::rejections::SessionRecords::current(&rejections);
        // A 的 /player 还在等时 B 开始解析，换掉了拒绝记录的会话
        rejections.lock().unwrap().sync_session("account-b");
        let stream = tokenized_stream(&base, "account-a-token", 1000);
        assert_eq!(
            super::verify_stream_tail(
                scope(&probe_client(), records, Some(&shared), "video-a"),
                "WEB_REMIX",
                &stream
            )
            .await,
            super::TailProbe::Rejected
        );
        // 被拒的令牌照样作废，但 A 的结论不写进 B 的记录
        assert_eq!(*host.0.lock().unwrap(), ["account-a-token"]);
        assert!(rejections
            .lock()
            .unwrap()
            .deprioritized_clients("video-a", super::now_ms())
            .is_empty());
        // 会话没换时照常记下
        let stream = tokenized_stream(&base, "account-b-token", 1000);
        super::verify_stream_tail(
            scope(
                &probe_client(),
                super::rejections::SessionRecords::current(&rejections),
                Some(&shared),
                "video-a",
            ),
            "WEB_REMIX",
            &stream,
        )
        .await;
        assert_eq!(
            rejections
                .lock()
                .unwrap()
                .deprioritized_clients("video-a", super::now_ms()),
            ["WEB_REMIX"]
        );
    }

    #[tokio::test]
    async fn a_mint_failure_is_recorded_only_for_the_session_that_started_the_resolve() {
        let rejections = std::sync::Mutex::new(super::StreamRejections::default());
        rejections.lock().unwrap().sync_session("account-a");
        let records = super::rejections::SessionRecords::current(&rejections);
        let mut acquisition =
            super::PoTokenAcquisition::new(async { super::PoTokenMint::Failed }, false);
        // 等待期间 B 开始解析：A 铸不出不能让 B 半小时内先问不需要令牌的客户端
        rejections.lock().unwrap().sync_session("account-b");
        assert_eq!(
            super::finish_pending_token(&mut acquisition, records).await,
            Err(super::PoTokenUnavailable::Empty)
        );
        assert!(rejections
            .lock()
            .unwrap()
            .deprioritized_clients("video", super::now_ms())
            .is_empty());
        let mut acquisition =
            super::PoTokenAcquisition::new(async { super::PoTokenMint::Failed }, false);
        assert_eq!(
            super::finish_pending_token(
                &mut acquisition,
                super::rejections::SessionRecords::current(&rejections)
            )
            .await,
            Err(super::PoTokenUnavailable::Empty)
        );
        assert_eq!(
            rejections
                .lock()
                .unwrap()
                .deprioritized_clients("video", super::now_ms()),
            ["WEB_REMIX", "WEB_CREATOR", "TVHTML5"]
        );
        let mut minted = super::PoTokenAcquisition::new(
            async { super::PoTokenMint::Token("token".into()) },
            false,
        );
        assert_eq!(
            super::finish_pending_token(
                &mut minted,
                super::rejections::SessionRecords::current(&rejections)
            )
            .await
            .as_deref(),
            Ok("token")
        );
    }

    #[tokio::test]
    async fn a_rejected_token_drops_only_the_candidates_that_carry_it() {
        let (base, requests) = spawn_stream_server_with(|head| {
            if head.contains("pot=token-t") {
                "403 Forbidden"
            } else {
                "206 Partial Content"
            }
        })
        .await;
        let (host, shared) = recording_host();
        let rejections = std::sync::Mutex::new(super::StreamRejections::default());
        let client = probe_client();
        let probe = scope(
            &client,
            super::rejections::SessionRecords::current(&rejections),
            Some(&shared),
            "video-a",
        );
        // 同一 /player 响应里首条带 T、第二条带 U：T 被拒不能连带丢掉 U
        let mut streams = vec![
            tokenized_stream(&base, "token-t", 1000),
            tokenized_stream(&base, "token-u", 1000),
            tokenized_stream(&base, "token-t", 2000),
        ];
        let mut rejected = Vec::new();
        super::drop_rejected_token_groups(probe, "WEB_REMIX", &mut streams, &mut rejected).await;
        assert_eq!(rejected, ["token-t"]);
        assert_eq!(streams.len(), 1);
        assert!(streams[0].url.ends_with("pot=token-u"));
        assert_eq!(*host.0.lock().unwrap(), ["token-t"]);
        assert_eq!(requests.lock().unwrap().len(), 2);
        // URL 自带的令牌之前已被拒：不再探，也不交出，剩下的照常探
        requests.lock().unwrap().clear();
        let mut streams = vec![
            tokenized_stream(&base, "token-t", 1000),
            tokenized_stream(&base, "token-u", 1000),
        ];
        super::drop_rejected_token_groups(probe, "TVHTML5", &mut streams, &mut rejected).await;
        assert_eq!(streams.len(), 1);
        assert!(streams[0].url.ends_with("pot=token-u"));
        let heads = requests.lock().unwrap().clone();
        assert_eq!(heads.len(), 1);
        assert!(heads[0].contains("pot=token-u"), "{}", heads[0]);
        // 全都挂着被拒的令牌时整组淘汰
        let mut streams = vec![
            tokenized_stream(&base, "token-x", 1000),
            tokenized_stream(&base, "token-t", 1000),
        ];
        let mut rejected = vec!["token-x".to_string()];
        super::drop_rejected_token_groups(probe, "WEB_REMIX", &mut streams, &mut rejected).await;
        assert!(streams.is_empty());
        assert_eq!(rejected, ["token-x", "token-t"]);
    }

    #[tokio::test]
    async fn tail_probe_stays_within_the_caller_deadline() {
        let (base, requests) = spawn_stream_server("403 Forbidden").await;
        let (host, shared) = recording_host();
        let rejections = std::sync::Mutex::new(super::StreamRejections::default());
        let client = probe_client();
        let stream = tokenized_stream(&base, "late-token", 1000);
        let mut probe = scope(
            &client,
            super::rejections::SessionRecords::current(&rejections),
            Some(&shared),
            "video-a",
        );
        // 下载解析快到 18 秒上限：不探，按无结论放行，直链照样交得出去
        probe.deadline = Some(tokio::time::Instant::now() + std::time::Duration::from_millis(800));
        assert_eq!(
            super::verify_stream_tail(probe, "WEB_REMIX", &stream).await,
            super::TailProbe::Inconclusive
        );
        assert!(requests.lock().unwrap().is_empty());
        assert!(host.0.lock().unwrap().is_empty());
        // 时间够的时候收到的 403 照样拒绝
        probe.deadline = Some(tokio::time::Instant::now() + std::time::Duration::from_secs(6));
        assert_eq!(
            super::verify_stream_tail(probe, "WEB_REMIX", &stream).await,
            super::TailProbe::Rejected
        );
        assert_eq!(*host.0.lock().unwrap(), ["late-token"]);
    }

    #[test]
    fn a_report_for_a_link_another_session_handed_out_only_drops_its_token() {
        let (host, shared) = recording_host();
        let rejections = std::sync::Mutex::new(super::StreamRejections::default());
        let cache = std::sync::Mutex::new(crate::api::youtube::cache::AudioStreamCache::default());
        let now = super::now_ms();
        rejections.lock().unwrap().sync_session("account-b");
        let key = "video-a|fp-b|en|US|hls=false|source=automatic";
        cache.lock().unwrap().put(
            key.into(),
            vec![tokenized_stream(
                "https://rr1.googlevideo.com",
                "b-token",
                1000,
            )],
            now,
        );
        // 账号 A 解析出的直链在切到 B 之后才报 403
        for index in 0..2 {
            let url = format!(
                "https://rr1---sn.googlevideo.com/videoplayback?id={index}&c=WEB_REMIX&pot=a-token"
            );
            super::record_rejected_stream(None, &cache, "video-a", &url, Some(&shared), now);
        }
        assert_eq!(*host.0.lock().unwrap(), ["a-token", "a-token"]);
        let mut state = rejections.lock().unwrap();
        assert!(state.deprioritized_clients("video-a", now).is_empty());
        assert!(!state.is_gvs_cooling_down(now));
        drop(state);
        // B 这首歌的缓存不受影响
        assert!(cache.lock().unwrap().get(key, now).is_some());
    }

    #[test]
    fn hls_candidates_carrying_a_rejected_token_are_not_handed_out() {
        let hls = |url: &str| super::YtAudioStream {
            url: url.into(),
            stream_type: crate::api::youtube::client::YtStreamType::Hls,
            bitrate: 128_000,
            mime_type: "audio/mp4".into(),
            content_length: 0,
        };
        let manifest =
            "https://manifest.googlevideo.com/api/manifest/hls_variant/id/x/pot/rejected/file/index.m3u8";
        let rejected = vec!["rejected".to_string()];
        assert!(super::carries_rejected_token(manifest, &rejected));
        assert!(!super::carries_rejected_token(manifest, &[]));
        assert!(!super::carries_rejected_token(
            "https://manifest.googlevideo.com/api/manifest/hls_variant/id/x/pot/fresh/file/index.m3u8",
            &rejected
        ));
        let kept = "https://manifest.googlevideo.com/api/manifest/hls_playlist/id/x/itag/233/pot/fresh/playlist/index.m3u8";
        let tokenless = "https://manifest.googlevideo.com/api/manifest/hls_playlist/id/x/itag/234/playlist/index.m3u8";
        let mut fallback = vec![hls(kept)];
        super::hls_fallback::merge_hls_candidates(
            &mut fallback,
            vec![
                hls("https://manifest.googlevideo.com/api/manifest/hls_playlist/id/x/itag/233/pot/rejected/playlist/index.m3u8"),
                hls(kept),
                hls(tokenless),
            ],
            &rejected,
        );
        let urls = fallback
            .iter()
            .map(|stream| stream.url.as_str())
            .collect::<Vec<_>>();
        assert_eq!(urls, [kept, tokenless]);
    }

    fn tokenless_pending(
        base: &str,
        client_name: &'static str,
        content_length: u64,
    ) -> super::TokenPendingStreams {
        let stream = |itag: u32| super::YtAudioStream {
            url: format!("{base}/videoplayback?c={client_name}&itag={itag}"),
            stream_type: crate::api::youtube::client::YtStreamType::Direct,
            bitrate: 128_000,
            mime_type: "audio/mp4".into(),
            content_length,
        };
        super::TokenPendingStreams {
            client_name,
            streams: vec![stream(140), stream(251)],
            manifest: None,
            duration_ms: 0,
        }
    }

    #[tokio::test]
    async fn tokenless_tv_and_creator_streams_are_handed_out_only_after_the_tail_is_served() {
        let (served, requests) = spawn_stream_server("206 Partial Content").await;
        let (host, shared) = recording_host();
        let rejections = std::sync::Mutex::new(super::StreamRejections::default());
        let now = super::now_ms();
        // 之前有一次带 pot 的拒绝：不带 pot 的流放行说明不了令牌好不好，计数不能清零
        rejections.lock().unwrap().record(
            "video-a",
            "WEB_REMIX",
            true,
            "https://rr1.googlevideo.com/videoplayback?id=earlier",
            now,
            None,
        );
        let pending = [
            tokenless_pending(&served, "WEB_REMIX", 1000),
            tokenless_pending(&served, "TVHTML5", 1000),
        ];
        let streams = super::verified_tokenless_streams(
            scope(
                &probe_client(),
                super::rejections::SessionRecords::current(&rejections),
                Some(&shared),
                "video-b",
            ),
            &pending,
        )
        .await
        .unwrap();
        assert_eq!(streams.len(), 2);
        assert!(streams
            .iter()
            .all(|stream| stream.url.contains("c=TVHTML5")));
        // WEB_REMIX 不带 pot 已知只放行开头，连探都不探
        let heads = requests.lock().unwrap().clone();
        assert_eq!(heads.len(), 1);
        assert!(heads[0].contains("c=tvhtml5"), "{}", heads[0]);
        assert!(heads[0].contains("range: bytes=999-999"), "{}", heads[0]);
        assert!(host.0.lock().unwrap().is_empty());
        rejections.lock().unwrap().record(
            "video-c",
            "WEB_REMIX",
            true,
            "https://rr1.googlevideo.com/videoplayback?id=later",
            now,
            None,
        );
        assert!(rejections.lock().unwrap().is_gvs_cooling_down(now));
    }

    #[tokio::test]
    async fn tokenless_streams_rejected_or_unverified_at_the_tail_are_not_handed_out() {
        let (rejected, _) = spawn_stream_server("403 Forbidden").await;
        let (failing, _) = spawn_stream_server("500 Internal Server Error").await;
        let (host, shared) = recording_host();
        let rejections = std::sync::Mutex::new(super::StreamRejections::default());
        let pending = [
            tokenless_pending(&rejected, "WEB_CREATOR", 1000),
            tokenless_pending(&failing, "TVHTML5", 1000),
            tokenless_pending(&failing, "TVHTML5", 0),
        ];
        assert!(super::verified_tokenless_streams(
            scope(
                &probe_client(),
                super::rejections::SessionRecords::current(&rejections),
                Some(&shared),
                "video-a"
            ),
            &pending
        )
        .await
        .is_none());
        let now = super::now_ms();
        let mut state = rejections.lock().unwrap();
        // 没带 pot 不算令牌被拒，不作废令牌也不冷却；但说明眼下离不开令牌，所有歌先问不需要令牌的客户端
        assert_eq!(
            state.deprioritized_clients("video-a", now),
            ["WEB_CREATOR", "WEB_REMIX", "TVHTML5"]
        );
        assert_eq!(
            state.deprioritized_clients("video-b", now),
            ["WEB_REMIX", "WEB_CREATOR", "TVHTML5"]
        );
        assert!(!state.is_gvs_cooling_down(now));
        assert!(host.0.lock().unwrap().is_empty());
    }

    #[test]
    fn reported_rejection_drops_the_token_and_every_cached_variant_of_the_video() {
        let (host, shared) = recording_host();
        let rejections = std::sync::Mutex::new(super::StreamRejections::default());
        let cache = std::sync::Mutex::new(crate::api::youtube::cache::AudioStreamCache::default());
        let now = super::now_ms();
        let cached = tokenized_stream("https://rr1.googlevideo.com", "bad-token", 1000);
        let other = tokenized_stream("https://rr1.googlevideo.com", "other-token", 1000);
        for (key, stream) in [
            ("video-a|fp|en|US|hls=false|source=automatic", &other),
            ("video-b|fp|en|US|hls=false|source=automatic", &cached),
            ("video-c|fp|en|US|hls=false|source=automatic", &other),
        ] {
            cache
                .lock()
                .unwrap()
                .put(key.into(), vec![stream.clone()], now);
        }
        let url =
            "https://rr1---sn.googlevideo.com/videoplayback?id=demo&c=WEB_REMIX&pot=bad-token";
        super::record_rejected_stream(
            Some(super::rejections::SessionRecords::current(&rejections)),
            &cache,
            "video-a",
            url,
            Some(&shared),
            now,
        );
        assert_eq!(*host.0.lock().unwrap(), ["bad-token"]);
        assert!(cache
            .lock()
            .unwrap()
            .get("video-a|fp|en|US|hls=false|source=automatic", now)
            .is_none());
        // 别的歌缓存里挂着同一个令牌的流命中缓存也会再撞 403；不带它的照旧保留
        assert!(cache
            .lock()
            .unwrap()
            .get("video-b|fp|en|US|hls=false|source=automatic", now)
            .is_none());
        assert!(cache
            .lock()
            .unwrap()
            .get("video-c|fp|en|US|hls=false|source=automatic", now)
            .is_some());
        assert_eq!(
            rejections
                .lock()
                .unwrap()
                .deprioritized_clients("video-a", now),
            ["WEB_REMIX"]
        );
        // 只接受 googlevideo 链接和合法的视频 ID，其它值不能污染拒绝记录
        assert!(!super::report_rejected_stream(
            "video-a",
            "https://evil.test/videoplayback?c=WEB_REMIX&pot=x",
            None,
            None
        ));
        assert!(!super::report_rejected_stream(
            "../video",
            "https://rr1.googlevideo.com/videoplayback?c=WEB_REMIX",
            None,
            None
        ));
    }

    #[test]
    fn http_proxy_priority_respects_the_user_preference() {
        assert_eq!(super::proxy_order(true), [true, false]);
        assert_eq!(super::proxy_order(false), [false, true]);
    }

    #[test]
    fn playback_channel_keeps_the_route_epoch_taken_before_the_preference() {
        use crate::api::transport::{forget_routes, route_epoch};
        let before = route_epoch();
        // 读偏好期间另一线程改了代理设置、清空了路由记忆
        let http = super::playback_http_client(|| {
            forget_routes();
            true
        })
        .unwrap();

        assert_ne!(route_epoch(), before);
        assert_eq!(http.route_epoch_for_test(), before);
    }

    #[test]
    fn actual_player_requests_match_android_headers_context_and_cookie_isolation() {
        use crate::api::youtube::bootstrap::PlaybackBootstrap;
        use crate::auth::state::CookieEntry;
        let mut bootstrap: PlaybackBootstrap = serde_json::from_value(json!({
            "api_key": "fixture-key", "client_version": "dynamic-version", "visitor_data": "fixture-visitor",
            "player_js_url": "", "signature_timestamp": 12345, "session_index": "2",
            "user_session_id": "fixture-user", "delegated_session_id": "fixture-page", "logged_in": true,
            "remote_host": "fixture-remote", "config_info": {"appInstallData": "fixture-install"},
            "rollout_token": "fixture-rollout", "device_experiment_id": "fixture-device"
        })).unwrap();
        bootstrap.cookies = vec![
            CookieEntry {
                name: "SAPISID".into(),
                value: "fixture-secret".into(),
                domain: ".youtube.com".into(),
            },
            CookieEntry {
                name: "music-only".into(),
                value: "fixture".into(),
                domain: "music.youtube.com".into(),
            },
        ];
        let client = build_playback_client(true).unwrap();
        for profile in playback_client_profiles() {
            let request = build_player_request(
                &client,
                profile,
                "fixture-video",
                &bootstrap,
                &("ja".into(), "JP".into()),
            )
            .build()
            .unwrap();
            let headers = request.headers();
            let body: serde_json::Value =
                serde_json::from_slice(request.body().unwrap().as_bytes().unwrap()).unwrap();
            assert_eq!(headers["x-youtube-client-name"], profile.client_id);
            assert_eq!(headers["x-goog-visitor-id"], "fixture-visitor");
            assert_eq!(headers["accept-language"], "ja,en;q=0.8");
            assert_eq!(body["context"]["client"]["hl"], "ja");
            assert_eq!(body["context"]["client"]["gl"], "JP");
            assert_eq!(body["videoId"], "fixture-video");
            assert_eq!(
                request
                    .url()
                    .query_pairs()
                    .find(|(key, _)| key == "key")
                    .unwrap()
                    .1,
                "fixture-key"
            );
            if !profile.supports_authenticated_context {
                assert!(!headers.contains_key("cookie"));
                assert!(!headers.contains_key("authorization"));
                assert!(!headers.contains_key("x-goog-authuser"));
                assert!(
                    body["playbackContext"]["contentPlaybackContext"]["signatureTimestamp"]
                        .is_null()
                );
            } else {
                assert!(headers["authorization"]
                    .to_str()
                    .unwrap()
                    .contains("SAPISIDHASH"));
                assert_eq!(headers["x-goog-authuser"], "2");
                assert_eq!(
                    body["playbackContext"]["contentPlaybackContext"]["signatureTimestamp"],
                    12345
                );
            }
            if profile.client_name == "WEB_REMIX" {
                assert_eq!(request.url().host_str(), Some("music.youtube.com"));
                assert!(headers["cookie"]
                    .to_str()
                    .unwrap()
                    .contains("music-only=fixture"));
                assert_eq!(headers["x-youtube-client-version"], "dynamic-version");
                assert_eq!(
                    headers["referer"],
                    "https://music.youtube.com/watch?v=fixture-video&list=RDAMVMfixture-video"
                );
                assert_eq!(
                    body["context"]["client"]["configInfo"]["appInstallData"],
                    "fixture-install"
                );
                assert_eq!(body["context"]["client"]["remoteHost"], "fixture-remote");
                assert_eq!(body["context"]["client"]["rolloutToken"], "fixture-rollout");
                assert_eq!(body["context"]["adSignalsInfo"]["params"][0]["key"], "dt");
                assert_eq!(body["cpn"].as_str().unwrap().len(), 16);
            } else {
                assert_eq!(request.url().host_str(), Some("www.youtube.com"));
                assert!(!headers
                    .get("cookie")
                    .is_some_and(|value| value.to_str().unwrap().contains("music-only")));
                assert_eq!(headers["x-goog-api-format-version"], "2");
            }
        }
    }

    #[test]
    fn stream_ua_matches_client_param() {
        // googlevideo 直链 `c=` 客户端参数决定 CDN 允许的拉流 UA
        assert_eq!(
            stream_user_agent_for_url("https://rr1.googlevideo.com/videoplayback?c=IOS&id=1"),
            STREAM_IOS_USER_AGENT
        );
        assert_eq!(
            stream_user_agent_for_url("https://rr1.googlevideo.com/videoplayback?c=ANDROID&id=1"),
            STREAM_ANDROID_USER_AGENT
        );
        assert_eq!(
            stream_user_agent_for_url(
                "https://rr1.googlevideo.com/videoplayback?c=ANDROID_MUSIC&id=1"
            ),
            STREAM_ANDROID_MUSIC_USER_AGENT
        );
        assert_eq!(
            stream_user_agent_for_url(
                "https://rr1.googlevideo.com/videoplayback?c=ANDROID_VR&id=1"
            ),
            STREAM_ANDROID_VR_USER_AGENT
        );
        // 小写 / TVHTML5 / 缺失 c= 均回退 Web UA
        assert_eq!(
            stream_user_agent_for_url("https://rr1.googlevideo.com/videoplayback?c=ios&id=1"),
            STREAM_IOS_USER_AGENT
        );
        assert_eq!(
            stream_user_agent_for_url("https://rr1.googlevideo.com/videoplayback?c=TVHTML5&id=1"),
            STREAM_WEB_USER_AGENT
        );
        assert_eq!(
            stream_user_agent_for_url("https://rr1.googlevideo.com/videoplayback?id=1"),
            STREAM_WEB_USER_AGENT
        );
    }

    #[test]
    fn resolve_plain_url() {
        let format = json!({ "url": "https://googlevideo.com/videoplayback?id=1" });
        assert_eq!(
            resolve_format_url(&format).as_deref(),
            Some("https://googlevideo.com/videoplayback?id=1")
        );
    }

    #[test]
    fn resolve_signature_cipher_with_sig() {
        let cipher = "url=https%3A%2F%2Fgooglevideo.com%2Fvideoplayback%3Fid%3D1&sig=ABC123&sp=sig";
        let format = json!({ "signatureCipher": cipher });
        let url = resolve_format_url(&format).expect("url");
        assert!(url.starts_with("https://googlevideo.com/videoplayback?id=1"));
        assert!(url.contains("sig=ABC123"));
    }

    #[test]
    fn skip_encrypted_s_without_solver() {
        let cipher = "url=https%3A%2F%2Fgooglevideo.com%2Fvideoplayback&s=ENCRYPTED&sp=sig";
        let format = json!({ "signatureCipher": cipher });
        assert!(resolve_format_url(&format).is_none());
    }

    #[test]
    fn parse_query_and_append() {
        let map = parse_query_map("a=1&b=hello%20world");
        assert_eq!(map.get("b").map(String::as_str), Some("hello world"));
        let url = append_query_param("https://x.test/p", "sig", "a+b");
        assert_eq!(url, "https://x.test/p?sig=a%2Bb");
    }

    #[test]
    fn profiles_follow_android_authenticated_and_anonymous_order() {
        let anonymous = ordered_profiles(false);
        assert_eq!(
            anonymous
                .iter()
                .map(|profile| profile.client_name)
                .collect::<Vec<_>>(),
            vec![
                "VISIONOS",
                "ANDROID_VR",
                "WEB_REMIX",
                "TVHTML5",
                "WEB_CREATOR",
                "TVHTML5"
            ]
        );
        assert_eq!(
            ordered_profiles(true)
                .iter()
                .map(|profile| profile.client_name)
                .collect::<Vec<_>>(),
            vec![
                "WEB_REMIX",
                "TVHTML5",
                "WEB_CREATOR",
                "TVHTML5",
                "VISIONOS",
                "ANDROID_VR"
            ]
        );
        assert!(anonymous
            .iter()
            .take(2)
            .all(|profile| !profile.supports_authenticated_context));
        assert_eq!(anonymous[0].client_version, "0.1");
        assert_eq!(anonymous[2].client_version, "1.20260403.09.00");
    }

    #[test]
    fn encrypted_parameters_are_not_returned_without_solver() {
        assert!(resolve_format_url(
            &json!({"signatureCipher": "url=https%3A%2F%2Frr.googlevideo.com%2Fv&s=secret"})
        )
        .is_none());
    }

    #[test]
    fn stream_urls_and_replacements_are_restricted() {
        assert!(trusted_stream_url(
            "https://rr1.googlevideo.com/videoplayback?c=VISIONOS"
        ));
        assert!(!trusted_stream_url("https://googlevideo.com.evil.test/v"));
        assert!(!trusted_stream_url("http://rr.googlevideo.com/v"));
        assert!(!trusted_stream_url("https://user@rr.googlevideo.com/v"));
        assert!(!trusted_stream_url("https://rr.googlevideo.com:8443/v"));
        assert_eq!(
            replace_query(
                "https://rr.googlevideo.com/v?n=old&n=dup&a=1#fragment",
                "n",
                "solved"
            )
            .unwrap(),
            "https://rr.googlevideo.com/v?a=1&n=solved#fragment"
        );
        assert_eq!(parse_query_map("bad=%é").get("bad").unwrap(), "%é");
    }

    #[test]
    fn android_vr_body_includes_visitor_data() {
        let profile = playback_client_profiles()
            .iter()
            .find(|p| p.client_name == "ANDROID_VR")
            .expect("android vr profile");
        let body = build_player_body(
            profile,
            "dQw4w9WgXcQ",
            Some("CgtVisitorTest"),
            &("en".into(), "US".into()),
        );
        assert_eq!(body["context"]["client"]["visitorData"], "CgtVisitorTest");
        assert_eq!(body["context"]["client"]["clientName"], "ANDROID_VR");
    }

    #[test]
    fn extract_prefers_audio_over_muxed() {
        let resp = json!({
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "mimeType": "audio/mp4",
                        "bitrate": 128000,
                        "url": "https://googlevideo.com/a",
                        "contentLength": "100"
                    }
                ],
                "formats": [
                    {
                        "mimeType": "video/mp4",
                        "bitrate": 500000,
                        "url": "https://googlevideo.com/v",
                        "contentLength": "900"
                    }
                ]
            }
        });
        let streams = extract_audio_streams(&resp);
        assert_eq!(streams.len(), 1);
        assert!(streams[0].url.ends_with("/a"));
        assert!(streams[0].mime_type.starts_with("audio/"));
    }

    #[test]
    fn extract_prefers_m4a_over_webm_opus() {
        // symphonia 未启 opus: 同码率下必须优先 AAC/mp4, 否则解码 unsupported codec
        let resp = json!({
            "streamingData": {
                "adaptiveFormats": [
                    {
                        "mimeType": "audio/webm; codecs=\"opus\"",
                        "bitrate": 160000,
                        "url": "https://googlevideo.com/opus",
                        "contentLength": "200"
                    },
                    {
                        "mimeType": "audio/mp4; codecs=\"mp4a.40.2\"",
                        "bitrate": 128000,
                        "url": "https://googlevideo.com/aac",
                        "contentLength": "180"
                    }
                ]
            }
        });
        let streams = extract_audio_streams(&resp);
        assert_eq!(streams.len(), 2);
        assert!(streams[0].url.ends_with("/aac"));
        assert!(streams[0].mime_type.contains("mp4"));
    }

    #[test]
    fn extract_falls_back_to_progressive_when_no_audio() {
        let resp = json!({
            "streamingData": {
                "formats": [
                    {
                        "mimeType": "video/mp4",
                        "bitrate": 500000,
                        "url": "https://googlevideo.com/v",
                        "contentLength": "900"
                    }
                ]
            }
        });
        let streams = extract_audio_streams(&resp);
        assert_eq!(streams.len(), 1);
        assert!(streams[0].url.ends_with("/v"));
    }

    #[test]
    fn collect_merges_adaptive_and_progressive() {
        let resp = json!({
            "streamingData": {
                "adaptiveFormats": [{ "url": "a" }],
                "formats": [{ "url": "b" }]
            }
        });
        let all = collect_format_arrays(&resp);
        assert_eq!(all.len(), 2);
    }
}
