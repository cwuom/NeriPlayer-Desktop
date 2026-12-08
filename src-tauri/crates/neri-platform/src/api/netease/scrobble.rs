// 网易云听歌打卡（对齐 Android NeteaseScrobbleRequest / NeteaseScrobbleUploader）
//
// 走桌面客户端的加密日志上传（_plv 记播放，_pld 记时长），参照 api-enhanced 的
// module/scrobble_v1.js、util/ncbl.js；设备命名参照 CurrentMusic 的 backend/cm_ncm.py，设备名用本机名称。
// 旧的 eapi feedback/weblog 不带设备名，网易云「全部播放记录」里显示为未知设备，几天后被清理。

use std::collections::HashMap;
use std::fmt::Write as _;
use std::future::Future;
use std::sync::OnceLock;

use parking_lot::Mutex;
use rand::Rng;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::clientlog::{self, ClientLogEntropy};
use super::crypto;
use crate::api::transport::FallbackHttp;
use neri_common::error::{AppError, AppResult};

const CLIENT_LOG_UPLOAD_URL: &str =
    "https://clientlog3.music.163.com/api/clientlog/encrypt/upload?multiupload=true";
const DEVICE_NAME_URL: &str = "https://interfacepc.music.163.com/eapi/deviceinfo/center/upload";
const DEVICE_NAME_PATH: &str = "/eapi/deviceinfo/center/upload";
const FALLBACK_DEVICE_NAME: &str = "NeriPlayer";
// 网易云对设备名长度的限制未知，按常见机型名留足余量；与 Android 一样按 UTF-16 码元计
const DEVICE_NAME_MAX_LENGTH: usize = 32;

const DESKTOP_APP_VERSION: &str = "3.1.35";
const DESKTOP_VERSION_CODE: &str = "205293";
const DESKTOP_OS_VERSION: &str = "Microsoft-Windows-10-Professional-build-19045-64bit";
const CLIENT_LOG_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 \
(KHTML, like Gecko) Safari/537.36 Chrome/91.0.4472.164 NeteaseMusicDesktop/3.1.35";
const CLIENT_LOG_REFERER: &str = "https://music.163.com/di";

const DEVICE_ID_SALT: &str = "neriplayer-scrobble-device:";
const RECORD_SEPARATOR: char = '\u{1}';
const DEVICE_NAMING_RETRY_MS: i64 = 60 * 60 * 1000;

/// 一次收听：时长都按整秒，duration_sec 未知时为 0
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NeteaseScrobble {
    song_id: u64,
    listened_sec: u64,
    duration_sec: u64,
    completed: bool,
}

impl NeteaseScrobble {
    pub fn new(
        song_id: u64,
        listened_sec: u64,
        duration_sec: u64,
        completed: bool,
    ) -> AppResult<Self> {
        if song_id == 0 {
            return Err(AppError::Api("NetEase scrobble needs a song id".into()));
        }
        Ok(Self {
            song_id,
            listened_sec,
            duration_sec,
            completed,
        })
    }
}

/// 上报所用的账号与设备身份。session_cookies 是 music.163.com 请求实际带的 Cookie，
/// 只从中取会话标识，设备字段一律由这里统一给出，避免混入网页端的 os / appver
pub(crate) struct NeteaseScrobbleIdentity {
    music_u: String,
    session_cookies: HashMap<String, String>,
    device_name: String,
    device_id: String,
}

impl NeteaseScrobbleIdentity {
    pub(crate) fn new(
        music_u: String,
        session_cookies: HashMap<String, String>,
        device_name: &str,
    ) -> Self {
        let device_name = scrobble_device_name(device_name);
        let device_id = scrobble_device_id(&music_u, &device_name);
        Self {
            music_u,
            session_cookies,
            device_name,
            device_id,
        }
    }

    fn csrf(&self) -> String {
        self.session_cookies
            .get("__csrf")
            .cloned()
            .unwrap_or_default()
    }
}

impl std::fmt::Debug for NeteaseScrobbleIdentity {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("NeteaseScrobbleIdentity(redacted)")
    }
}

/// 本机名称可能很长或带换行，只留可显示的部分；一个字都不剩时退回应用名
fn scrobble_device_name(raw: &str) -> String {
    let printable: String = raw.chars().filter(|value| !value.is_control()).collect();
    let printable = printable.trim();
    if printable.is_empty() {
        return FALLBACK_DEVICE_NAME.into();
    }
    // 按码元截断时不能把代理对从中间切开，整个字符一起丢掉
    let mut units = 0;
    let clipped: String = printable
        .chars()
        .take_while(|value| {
            units += value.len_utf16();
            units <= DEVICE_NAME_MAX_LENGTH
        })
        .collect();
    if clipped.len() == printable.len() {
        clipped
    } else {
        clipped.trim_end().to_string()
    }
}

/// 同一登录态的同一台电脑始终落在同一台"设备"上，换号、重新登录或改设备名才会换；
/// 设备名参与计算，同一账号登录在两台电脑上时各算各的设备
fn scrobble_device_id(music_u: &str, device_name: &str) -> String {
    let digest = Sha256::digest(format!("{DEVICE_ID_SALT}{device_name}\0{music_u}").as_bytes());
    hex::encode_upper(&digest[..16])
}

fn desktop_app_version() -> String {
    format!("{DESKTOP_APP_VERSION}.{DESKTOP_VERSION_CODE}")
}

/// 先 _plv 后 _pld，各自单独上传；时间戳是秒
fn scrobble_records(scrobble: &NeteaseScrobble, now_sec: i64) -> [String; 2] {
    let at_least_one = scrobble.listened_sec.max(1);
    let listened = if scrobble.duration_sec > 0 {
        at_least_one.min(scrobble.duration_sec)
    } else {
        at_least_one
    };
    // 时长未知时与 api-enhanced 一样用收听时长代替
    let resource_time = if scrobble.duration_sec > 0 {
        scrobble.duration_sec
    } else {
        listened
    };
    let mut play_view = common_record_fields(scrobble.song_id, resource_time);
    play_view.push(("app_mode", json!(2)));
    let mut play_duration = common_record_fields(scrobble.song_id, resource_time);
    play_duration.extend([
        ("app_mode", json!(1)),
        ("time", json!(listened)),
        ("realtime", json!(listened)),
        (
            "end",
            json!(if scrobble.completed {
                "playend"
            } else {
                "interrupt"
            }),
        ),
    ]);
    [("_plv", play_view), ("_pld", play_duration)].map(|(action, fields)| {
        format!(
            "{now_sec}{RECORD_SEPARATOR}{action}{RECORD_SEPARATOR}{}",
            ordered_json(&fields)
        )
    })
}

// 不知道的值不编造：不带码率、会员类型、fee，也不带伪造的 UI 来源路径（_addrefer）。
// 没有可靠的歌单来源，与 api-enhanced 一样以歌曲本身作为来源
fn common_record_fields(song_id: u64, resource_time: u64) -> Vec<(&'static str, Value)> {
    vec![
        ("mode", json!("circulation")),
        ("download", json!(0)),
        ("alg", json!("")),
        ("status", json!("front")),
        ("id", json!(song_id.to_string())),
        ("type", json!("song")),
        ("is_listentogether", json!(0)),
        ("source", json!("list")),
        ("is_heart", json!(0)),
        ("resource_ratio", json!("")),
        ("resource_time", json!(resource_time)),
        ("musiceffect_id", json!("")),
        ("file", json!(4)),
        ("rightSource", json!(0)),
        ("sourceId", json!(song_id.to_string())),
        ("sourcetype", json!("track")),
        ("libra_abt", json!("")),
        ("channel", json!("netease")),
        ("curStartChannel", json!("")),
    ]
}

// serde_json 的对象默认按键排序，这里按字段顺序手工拼，与 Android / 官方客户端的字段顺序一致
fn ordered_json(fields: &[(&str, Value)]) -> String {
    let mut out = String::from("{");
    for (index, (name, value)) in fields.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        let _ = write!(out, "{}:{value}", Value::from(*name));
    }
    out.push('}');
    out
}

fn ordered_string_json(fields: &[(&str, String)]) -> String {
    let fields: Vec<_> = fields
        .iter()
        .map(|(name, value)| (*name, Value::from(value.as_str())))
        .collect();
    ordered_json(&fields)
}

/// NCBL 加密元数据与 HTTP Cookie 必须是同一份桌面端配置；
/// mode 是桌面端日志里的设备名，网易云据此显示播放设备
fn client_log_profile(
    identity: &NeteaseScrobbleIdentity,
    now_ms: i64,
) -> Vec<(&'static str, String)> {
    let cookie = |name: &str| identity.session_cookies.get(name).cloned();
    vec![
        (
            "JSESSIONID-WYYY",
            cookie("JSESSIONID-WYYY").unwrap_or_default(),
        ),
        ("MUSIC_U", identity.music_u.clone()),
        ("NMTID", cookie("NMTID").unwrap_or_default()),
        ("WEVNSM", "1.0.0".into()),
        (
            "WNMCID",
            cookie("WNMCID").unwrap_or_else(|| {
                format!(
                    "{}.{now_ms}.01.0",
                    identity.device_id[..6].to_ascii_lowercase()
                )
            }),
        ),
        ("__csrf", identity.csrf()),
        ("_iuqxldmzr_", "33".into()),
        (
            "_ntes_nnid",
            cookie("_ntes_nnid").unwrap_or_else(|| ",".into()),
        ),
        ("_ntes_nuid", cookie("_ntes_nuid").unwrap_or_default()),
        ("appver", desktop_app_version()),
        ("channel", "netease".into()),
        ("clientSign", String::new()),
        ("deviceId", identity.device_id.clone()),
        ("mode", identity.device_name.clone()),
        ("ntes_kaola_ad", "1".into()),
        ("os", "pc".into()),
        ("osver", DESKTOP_OS_VERSION.into()),
    ]
}

/// 与桌面端一致，普通值不做 URL 编码；设备名可能带中文或空格，HTTP 头不能放非 ASCII，
/// 这类值按 encodeURIComponent 编码，加密元数据里仍是原文
fn client_log_cookie_header(profile: &[(&'static str, String)]) -> String {
    profile
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .chain([("__remember_me", "true")])
        .map(|(name, value)| {
            if value.chars().all(is_raw_cookie_char) {
                format!("{name}={value}")
            } else {
                format!("{name}={}", encode_cookie_part(value))
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

// 桌面端原样发送的 _ntes_nnid="," 也要保持原样，所以只排除空格、分号和非 ASCII
fn is_raw_cookie_char(value: char) -> bool {
    ('!'..='~').contains(&value) && value != ';'
}

fn client_log_file_name(prefix_seed: i32, suffix_seed: i64) -> String {
    let prefix = 10_000 + prefix_seed.rem_euclid(90_000);
    let suffix = 1 + suffix_seed.rem_euclid(0xffff_ffff);
    format!("op_{prefix}_0_{suffix}")
}

fn response_code(root: &Value) -> i64 {
    match root.get("code") {
        Some(Value::Number(code)) => code.as_i64().unwrap_or(-1),
        Some(Value::String(code)) => code.trim().parse().unwrap_or(-1),
        _ => -1,
    }
}

fn raw_response_code(raw: &str) -> i64 {
    serde_json::from_str::<Value>(raw)
        .map(|root| response_code(&root))
        .unwrap_or(-1)
}

/// 只有回执里点名接收了这个文件才算成功；code=200 本身不代表日志被收下
fn client_log_accepted(raw: &str, file_name: &str) -> bool {
    let Ok(root) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    response_code(&root) == 200
        && root
            .pointer("/data/successfiles")
            .and_then(Value::as_array)
            .is_some_and(|files| files.iter().any(|file| file.as_str() == Some(file_name)))
}

/// 设备中心命名用 eapi，header 字段与 Cookie 必须一致，设备字段和日志上传相同
fn device_name_header(
    identity: &NeteaseScrobbleIdentity,
    now_ms: i64,
    request_suffix: i32,
) -> Vec<(&'static str, String)> {
    vec![
        ("osver", DESKTOP_OS_VERSION.into()),
        ("deviceId", identity.device_id.clone()),
        ("os", "pc".into()),
        ("appver", desktop_app_version()),
        ("versioncode", "140".into()),
        ("mobilename", identity.device_name.clone()),
        ("buildver", (now_ms / 1000).to_string()),
        ("resolution", "1920x1080".into()),
        ("__csrf", identity.csrf()),
        ("channel", "netease".into()),
        (
            "requestId",
            format!("{now_ms}_{:04}", request_suffix.rem_euclid(10_000)),
        ),
        ("MUSIC_U", identity.music_u.clone()),
    ]
}

fn device_name_payload(
    identity: &NeteaseScrobbleIdentity,
    header: &[(&'static str, String)],
) -> String {
    format!(
        "{{\"deviceName\":{},\"header\":{},\"e_r\":false}}",
        Value::from(identity.device_name.as_str()),
        ordered_string_json(header)
    )
}

fn eapi_cookie_header(header: &[(&'static str, String)]) -> String {
    header
        .iter()
        .map(|(name, value)| format!("{}={}", encode_cookie_part(name), encode_cookie_part(value)))
        .collect::<Vec<_>>()
        .join("; ")
}

// 与 api-enhanced 的 encodeURIComponent 保持一致
fn encode_cookie_part(value: &str) -> String {
    const UNRESERVED: &[u8] = b"-_.!~*'()";
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || UNRESERVED.contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// 设备命名只是让播放记录显示设备名，失败不能挡住听歌上报；
/// 同一设备成功一次就不再请求，失败后隔一段时间再试，避免每首歌都多打一次接口
pub(crate) struct DeviceNaming {
    retry_after_ms: i64,
    state: Mutex<DeviceNamingState>,
}

#[derive(Default)]
struct DeviceNamingState {
    named: Option<String>,
    failed: Option<String>,
    failed_at_ms: i64,
}

impl DeviceNaming {
    pub(crate) fn new(retry_after_ms: i64) -> Self {
        Self {
            retry_after_ms,
            state: Mutex::default(),
        }
    }

    pub(crate) fn should_name(&self, device_id: &str, now_ms: i64) -> bool {
        let state = self.state.lock();
        if state.named.as_deref() == Some(device_id) {
            return false;
        }
        let since_failure = now_ms - state.failed_at_ms;
        // 系统时间被往回调时不要一直卡在冷却里
        state.failed.as_deref() != Some(device_id)
            || since_failure < 0
            || since_failure >= self.retry_after_ms
    }

    pub(crate) fn record(&self, device_id: &str, named: bool, now_ms: i64) {
        let mut state = self.state.lock();
        if named {
            state.named = Some(device_id.to_string());
            state.failed = None;
        } else {
            state.failed = Some(device_id.to_string());
            state.failed_at_ms = now_ms;
        }
    }
}

/// 发出前的完整请求；测试直接检查它，生产环境由 [`send`] 交给不带 Cookie Jar 的通道
pub(crate) struct ScrobbleRequest {
    pub(crate) url: String,
    pub(crate) headers: Vec<(&'static str, String)>,
    pub(crate) body: Vec<u8>,
}

/// 把一次收听写进网易云：先给播放设备命名，再依次上传 _plv、_pld 两份加密日志
pub(crate) struct NeteaseScrobbleUploader {
    naming: DeviceNaming,
    clock: fn() -> i64,
    entropy: fn() -> ClientLogEntropy,
}

impl NeteaseScrobbleUploader {
    pub(crate) fn new(clock: fn() -> i64, entropy: fn() -> ClientLogEntropy) -> Self {
        Self {
            naming: DeviceNaming::new(DEVICE_NAMING_RETRY_MS),
            clock,
            entropy,
        }
    }

    /// 进程内共用一份命名状态：命名成功一次后不再请求
    pub(crate) fn shared() -> &'static Self {
        static UPLOADER: OnceLock<NeteaseScrobbleUploader> = OnceLock::new();
        UPLOADER.get_or_init(|| {
            Self::new(
                || chrono::Utc::now().timestamp_millis(),
                ClientLogEntropy::random,
            )
        })
    }

    pub(crate) async fn upload<F, Fut>(
        &self,
        identity: &NeteaseScrobbleIdentity,
        scrobble: &NeteaseScrobble,
        mut execute: F,
    ) -> AppResult<()>
    where
        F: FnMut(ScrobbleRequest) -> Fut,
        Fut: Future<Output = AppResult<String>>,
    {
        self.name_device_if_needed(identity, &mut execute).await;
        let now_ms = (self.clock)();
        let profile = client_log_profile(identity, now_ms);
        for record in scrobble_records(scrobble, now_ms / 1000) {
            self.upload_record(&profile, &record, &mut execute).await?;
        }
        Ok(())
    }

    async fn upload_record<F, Fut>(
        &self,
        profile: &[(&'static str, String)],
        record: &str,
        execute: &mut F,
    ) -> AppResult<()>
    where
        F: FnMut(ScrobbleRequest) -> Fut,
        Fut: Future<Output = AppResult<String>>,
    {
        let file_name = {
            let mut rng = rand::thread_rng();
            client_log_file_name(rng.gen(), rng.gen())
        };
        let payload = clientlog::encode(
            ordered_string_json(profile).as_bytes(),
            record.as_bytes(),
            &(self.entropy)(),
        )?;
        let boundary = uuid::Uuid::new_v4().to_string();
        let request = ScrobbleRequest {
            url: CLIENT_LOG_UPLOAD_URL.into(),
            headers: vec![
                ("User-Agent", CLIENT_LOG_USER_AGENT.into()),
                ("Referer", CLIENT_LOG_REFERER.into()),
                ("Cookie", client_log_cookie_header(profile)),
                (
                    "Content-Type",
                    format!("multipart/form-data; boundary={boundary}"),
                ),
            ],
            body: multipart_file_body(&boundary, &file_name, &payload),
        };
        let raw = execute(request).await?;
        if !client_log_accepted(&raw, &file_name) {
            return Err(AppError::Api(format!(
                "NetEase client log not accepted: code={}",
                raw_response_code(&raw)
            )));
        }
        Ok(())
    }

    async fn name_device_if_needed<F, Fut>(
        &self,
        identity: &NeteaseScrobbleIdentity,
        execute: &mut F,
    ) where
        F: FnMut(ScrobbleRequest) -> Fut,
        Fut: Future<Output = AppResult<String>>,
    {
        let started_at_ms = (self.clock)();
        if !self.naming.should_name(&identity.device_id, started_at_ms) {
            return;
        }
        let named = match self
            .request_device_name(identity, started_at_ms, execute)
            .await
        {
            Ok(named) => named,
            Err(error) => {
                log::warn!(target: "netease", "scrobble device naming failed: {error}");
                false
            }
        };
        self.naming
            .record(&identity.device_id, named, (self.clock)());
    }

    async fn request_device_name<F, Fut>(
        &self,
        identity: &NeteaseScrobbleIdentity,
        now_ms: i64,
        execute: &mut F,
    ) -> AppResult<bool>
    where
        F: FnMut(ScrobbleRequest) -> Fut,
        Fut: Future<Output = AppResult<String>>,
    {
        let header = device_name_header(identity, now_ms, rand::thread_rng().gen_range(0..10_000));
        let params =
            crypto::eapi_encrypt(DEVICE_NAME_PATH, &device_name_payload(identity, &header));
        let request = ScrobbleRequest {
            url: DEVICE_NAME_URL.into(),
            headers: vec![
                ("User-Agent", CLIENT_LOG_USER_AGENT.into()),
                ("Cookie", eapi_cookie_header(&header)),
                ("Content-Type", "application/x-www-form-urlencoded".into()),
            ],
            // eapi 密文是十六进制，表单编码后不变
            body: format!("params={params}").into_bytes(),
        };
        let code = raw_response_code(&execute(request).await?);
        if code != 200 {
            log::warn!(target: "netease", "scrobble device naming rejected: code={code}");
        }
        Ok(code == 200)
    }
}

/// 与 OkHttp MultipartBody 相同的单文件表单；文件部分的类型也照 Android 写成 multipart/form-data
fn multipart_file_body(boundary: &str, file_name: &str, payload: &[u8]) -> Vec<u8> {
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\n\
Content-Type: multipart/form-data\r\nContent-Length: {}\r\n\r\n",
        payload.len()
    )
    .into_bytes();
    body.extend_from_slice(payload);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

/// 打卡请求没有幂等键，只在连接建立失败时换代理重试
pub(crate) async fn send(http: &FallbackHttp, request: ScrobbleRequest) -> AppResult<String> {
    let response = http
        .send_once(|client| {
            let mut builder = client.post(&request.url);
            for (name, value) in &request.headers {
                builder = builder.header(*name, value);
            }
            builder.body(request.body.clone())
        })
        .await?;
    let status = response.status();
    let body = response.text().await.map_err(|error| {
        AppError::Api(format!(
            "netease scrobble: failed to read body: {}",
            error.without_url()
        ))
    })?;
    if !status.is_success() {
        return Err(AppError::Api(format!("netease scrobble: HTTP {status}")));
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;

    fn identity() -> NeteaseScrobbleIdentity {
        NeteaseScrobbleIdentity::new(
            "MUSICU".into(),
            HashMap::from([
                ("__csrf".into(), "csrf".into()),
                ("NMTID".into(), "nmtid".into()),
                ("_ntes_nuid".into(), "nuid".into()),
                ("os".into(), "pc".into()),
                ("appver".into(), "8.10.35".into()),
            ]),
            "OnePlus 15",
        )
    }

    fn json_of(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    fn record_json(scrobble: NeteaseScrobble, index: usize) -> Value {
        let record = &scrobble_records(&scrobble, 1)[index];
        json_of(record.split(RECORD_SEPARATOR).nth(2).unwrap())
    }

    #[test]
    fn device_id_is_stable_for_one_login_on_one_computer_and_changes_with_the_account_or_name() {
        let first = scrobble_device_id("token-a", "一加 15");

        assert_eq!(first, scrobble_device_id("token-a", "一加 15"));
        assert_ne!(first, scrobble_device_id("token-b", "一加 15"));
        assert_ne!(first, scrobble_device_id("token-a", "Xiaomi 15"));
        assert!(
            first.len() == 32
                && first
                    .chars()
                    .all(|value| matches!(value, '0'..='9' | 'A'..='F'))
        );
        let identity = NeteaseScrobbleIdentity::new("token-a".into(), HashMap::new(), " 一加 15\n");
        assert_eq!(identity.device_id, first);
    }

    #[test]
    fn device_name_keeps_what_the_system_shows_and_falls_back_when_nothing_printable_is_left() {
        assert_eq!(scrobble_device_name("  一加\u{0} 15\n"), "一加 15");
        assert_eq!(scrobble_device_name(" \t\r\n"), FALLBACK_DEVICE_NAME);
        assert_eq!(scrobble_device_name(&"A".repeat(40)), "A".repeat(32));
        // 截断处正好落在表情的前半个代理时整个丢掉，不留半个字符
        let clipped = scrobble_device_name(&format!("{}🎵tail", "A".repeat(31)));
        assert_eq!(clipped, "A".repeat(31));
        assert_eq!(
            scrobble_device_name(&format!("{} B", "A".repeat(31))),
            "A".repeat(31)
        );
    }

    #[test]
    fn records_send_play_view_then_play_duration_with_real_seconds() {
        let scrobble = NeteaseScrobble::new(186016, 213, 240, true).unwrap();
        let records = scrobble_records(&scrobble, 1_700_000_000);

        let plv: Vec<_> = records[0].split(RECORD_SEPARATOR).collect();
        let pld: Vec<_> = records[1].split(RECORD_SEPARATOR).collect();
        assert_eq!(plv[..2], ["1700000000", "_plv"]);
        assert_eq!(pld[..2], ["1700000000", "_pld"]);
        let plv = json_of(plv[2]);
        let pld = json_of(pld[2]);
        assert_eq!(plv["id"], "186016");
        assert_eq!(plv["resource_time"], 240);
        assert_eq!(plv["app_mode"], 2);
        assert!(plv.get("time").is_none());
        assert_eq!(pld["time"], 213);
        assert_eq!(pld["realtime"], 213);
        assert_eq!(pld["end"], "playend");
        assert_eq!(pld["sourceId"], "186016");
        // 不知道的值不能编造
        for unknown in ["_addrefer", "_multirefers", "bitrate", "vipType", "fee"] {
            assert!(pld.get(unknown).is_none(), "{unknown}");
        }
        // 字段顺序与 Android 一致
        assert!(records[1].contains("{\"mode\":\"circulation\",\"download\":0,\"alg\":\"\""));
    }

    #[test]
    fn interrupted_listens_are_marked_and_seconds_are_clamped_to_the_song_length() {
        let pld = record_json(NeteaseScrobble::new(1, 500, 200, false).unwrap(), 1);

        assert_eq!(pld["end"], "interrupt");
        assert_eq!(pld["time"], 200);
    }

    #[test]
    fn unknown_duration_falls_back_to_the_listened_seconds_and_zero_listens_report_one_second() {
        assert_eq!(
            record_json(NeteaseScrobble::new(1, 95, 0, true).unwrap(), 1)["resource_time"],
            95
        );
        assert_eq!(
            record_json(NeteaseScrobble::new(1, 0, 0, true).unwrap(), 1)["time"],
            1
        );
        assert!(NeteaseScrobble::new(0, 30, 0, true).is_err());
    }

    #[test]
    fn client_log_profile_names_the_device_and_never_leaks_the_web_session_os_or_appver() {
        let identity = identity();
        let profile = client_log_profile(&identity, 1_700_000_000_123);
        let value = |name: &str| {
            profile
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.as_str())
        };

        assert_eq!(value("os"), Some("pc"));
        assert_eq!(value("appver"), Some("3.1.35.205293"));
        assert_eq!(value("mode"), Some("OnePlus 15"));
        assert_eq!(value("deviceId"), Some(identity.device_id.as_str()));
        assert_eq!(value("__csrf"), Some("csrf"));
        assert_eq!(value("NMTID"), Some("nmtid"));
        let wnmcid = format!(
            "{}.1700000000123.01.0",
            identity.device_id[..6].to_ascii_lowercase()
        );
        assert_eq!(value("WNMCID"), Some(wnmcid.as_str()));

        let meta = json_of(&ordered_string_json(&profile));
        let keys: Vec<_> = meta.as_object().unwrap().keys().cloned().collect();
        let mut expected: Vec<_> = profile.iter().map(|(key, _)| key.to_string()).collect();
        expected.sort();
        let mut keys = keys;
        keys.sort();
        assert_eq!(keys, expected);
        assert!(meta.get("__remember_me").is_none());
        let cookie = client_log_cookie_header(&profile);
        assert!(cookie.contains("MUSIC_U=MUSICU"));
        assert!(cookie.contains(&format!("deviceId={}", identity.device_id)));
        assert!(cookie.contains("mode=OnePlus%2015"));
        assert!(cookie.contains("__remember_me=true"));
        assert!(!cookie.contains("8.10.35"));
        assert!(!format!("{identity:?}").contains("MUSICU"));
    }

    #[test]
    fn client_log_cookie_only_encodes_values_that_cannot_be_sent_raw() {
        let identity = NeteaseScrobbleIdentity::new("MUSICU".into(), HashMap::new(), "一加 15");
        let profile = client_log_profile(&identity, 1);

        let cookie = client_log_cookie_header(&profile);
        assert!(cookie.contains("mode=%E4%B8%80%E5%8A%A0%2015"));
        assert!(cookie.contains("_ntes_nnid=,;"));
        assert!(cookie.chars().all(|value| (' '..='~').contains(&value)));
        // 加密元数据里保留原文
        assert_eq!(json_of(&ordered_string_json(&profile))["mode"], "一加 15");
    }

    #[test]
    fn upload_counts_as_accepted_only_when_the_receipt_names_the_file() {
        let name = client_log_file_name(-1, -1);

        assert!(name.starts_with("op_") && name.split('_').count() == 4);
        assert!(client_log_accepted(
            &format!(r#"{{"code":200,"data":{{"successfiles":["x","{name}"]}}}}"#),
            &name
        ));
        assert!(!client_log_accepted(
            r#"{"code":200,"data":{"successfiles":["x"]}}"#,
            &name
        ));
        assert!(!client_log_accepted(
            r#"{"code":200,"data":"success"}"#,
            &name
        ));
        assert!(!client_log_accepted(
            &format!(r#"{{"code":301,"data":{{"successfiles":["{name}"]}}}}"#),
            &name
        ));
        assert!(!client_log_accepted("<html>blocked</html>", &name));
    }

    #[test]
    fn file_name_seeds_stay_inside_the_desktop_client_ranges() {
        assert_eq!(client_log_file_name(0, 0), "op_10000_0_1");
        assert_eq!(
            client_log_file_name(89_999, 0xffff_fffe),
            "op_99999_0_4294967295"
        );
        assert_eq!(client_log_file_name(-1, -1), "op_99999_0_4294967295");
    }

    #[test]
    fn device_name_request_uses_the_same_device_in_header_and_cookie() {
        let identity = identity();
        let header = device_name_header(&identity, 1_700_000_000_123, 7);
        let payload = json_of(&device_name_payload(&identity, &header));
        let value = |name: &str| {
            header
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.as_str())
        };

        assert_eq!(payload["deviceName"], "OnePlus 15");
        assert_eq!(payload["header"]["deviceId"], identity.device_id.as_str());
        assert_eq!(payload["e_r"], false);
        assert_eq!(value("mobilename"), Some("OnePlus 15"));
        assert_eq!(value("requestId"), Some("1700000000123_0007"));
        let cookie = eapi_cookie_header(&header);
        assert!(cookie.contains(&format!("deviceId={}", identity.device_id)));
        assert!(cookie.contains("os=pc"));
        assert!(cookie.contains("mobilename=OnePlus%2015"));
    }

    #[test]
    fn eapi_cookie_values_are_percent_encoded_like_encode_uri_component() {
        assert_eq!(
            eapi_cookie_header(&[("MUSIC_U", "a b+c".into()), ("k", "中".into())]),
            "MUSIC_U=a%20b%2Bc; k=%E4%B8%AD"
        );
    }

    #[test]
    fn device_naming_is_retried_only_after_the_cooldown_and_stops_once_it_succeeds() {
        let naming = DeviceNaming::new(1_000);

        assert!(naming.should_name("A", 0));
        naming.record("A", false, 0);
        assert!(!naming.should_name("A", 999));
        assert!(naming.should_name("B", 999));
        assert!(naming.should_name("A", 1_000));
        assert!(naming.should_name("A", -5));
        naming.record("A", true, 1_000);
        assert!(!naming.should_name("A", 10_000_000));
    }

    // ---- 上传流程（对齐 Android NeteaseScrobbleUploaderTest）----

    const NOW_MS: i64 = 1_700_000_000_123;
    const ENTROPY_KEY: [u8; 32] = {
        let mut key = [0u8; 32];
        let mut index = 0;
        while index < 32 {
            key[index] = 0x11 + index as u8;
            index += 1;
        }
        key
    };

    fn fixed_entropy() -> ClientLogEntropy {
        ClientLogEntropy {
            key: ENTROPY_KEY,
            uuid: std::array::from_fn(|index| 0x40 + index as u8),
            base_sequence: 0x0102,
        }
    }

    fn uploader() -> NeteaseScrobbleUploader {
        NeteaseScrobbleUploader::new(|| NOW_MS, fixed_entropy)
    }

    fn upload_identity() -> NeteaseScrobbleIdentity {
        NeteaseScrobbleIdentity::new(
            "MUSICU".into(),
            HashMap::from([
                ("__csrf".into(), "csrf".into()),
                ("NMTID".into(), "nmtid".into()),
            ]),
            "一加 15",
        )
    }

    fn listen() -> NeteaseScrobble {
        NeteaseScrobble::new(186016, 200, 269, true).unwrap()
    }

    struct Captured {
        url: String,
        headers: Vec<(&'static str, String)>,
        body: Vec<u8>,
    }

    impl Captured {
        fn header(&self, name: &str) -> &str {
            self.headers
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value.as_str())
                .unwrap_or("")
        }

        fn file_name(&self) -> String {
            let text = String::from_utf8_lossy(&self.body);
            let start = text.find("filename=\"").unwrap() + "filename=\"".len();
            text[start..].split('"').next().unwrap().to_string()
        }

        fn payload(&self) -> &[u8] {
            let boundary = self
                .header("Content-Type")
                .split("boundary=")
                .nth(1)
                .unwrap();
            let start = self
                .body
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .unwrap()
                + 4;
            &self.body[start..self.body.len() - format!("\r\n--{boundary}--\r\n").len()]
        }

        /// 用固定熵里的明文密钥解开正文，用头里的包裹密钥解开元数据
        fn decrypt(&self) -> (Value, String) {
            let bytes = self.payload();
            let u16_at =
                |offset: usize| usize::from(u16::from_le_bytes([bytes[offset], bytes[offset + 1]]));
            let header_size = u16_at(8);
            let nonce: [u8; 12] = bytes[10..22].try_into().unwrap();
            let counter = u32::from_le_bytes(bytes[22..26].try_into().unwrap()) >> 2;
            let wrapped_key: [u8; 32] = bytes[26..58].try_into().unwrap();
            let meta_size = u16_at(72);
            let meta =
                clientlog::chacha20(&wrapped_key, counter, &nonce, &bytes[74..74 + meta_size]);
            let frame_size = u16_at(header_size);
            let frame = &bytes[header_size + 6..header_size + 6 + frame_size];
            let zstd = clientlog::chacha20(&ENTROPY_KEY, counter, &nonce, frame);
            // 9 字节帧头加 3 字节 Raw 块头之后就是原文
            (
                serde_json::from_slice(&meta).unwrap(),
                String::from_utf8(zstd[12..].to_vec()).unwrap(),
            )
        }
    }

    struct FakeTransport {
        requests: StdMutex<Vec<Captured>>,
        name_response: Box<dyn Fn() -> AppResult<String> + Send + Sync>,
        accept_uploads: bool,
    }

    impl FakeTransport {
        fn new() -> Self {
            Self {
                requests: StdMutex::default(),
                name_response: Box::new(|| Ok(r#"{"code":200,"data":{}}"#.into())),
                accept_uploads: true,
            }
        }

        fn respond(&self, request: ScrobbleRequest) -> impl Future<Output = AppResult<String>> {
            let captured = Captured {
                url: request.url,
                headers: request.headers,
                body: request.body,
            };
            let response = if captured.url == DEVICE_NAME_URL {
                (self.name_response)()
            } else {
                let accepted = if self.accept_uploads {
                    format!("\"{}\"", captured.file_name())
                } else {
                    String::new()
                };
                Ok(format!(
                    r#"{{"code":200,"data":{{"successfiles":[{accepted}]}}}}"#
                ))
            };
            self.requests.lock().unwrap().push(captured);
            std::future::ready(response)
        }

        fn urls(&self) -> Vec<String> {
            self.requests
                .lock()
                .unwrap()
                .iter()
                .map(|request| request.url.clone())
                .collect()
        }
    }

    #[tokio::test]
    async fn names_the_device_then_uploads_play_view_and_play_duration_as_desktop_logs() {
        let transport = FakeTransport::new();
        let identity = upload_identity();

        uploader()
            .upload(&identity, &listen(), |request| transport.respond(request))
            .await
            .unwrap();

        assert_eq!(
            transport.urls(),
            [
                DEVICE_NAME_URL,
                CLIENT_LOG_UPLOAD_URL,
                CLIENT_LOG_UPLOAD_URL
            ]
        );
        let requests = transport.requests.lock().unwrap();
        let naming = &requests[0];
        assert!(naming
            .header("Cookie")
            .contains("mobilename=%E4%B8%80%E5%8A%A0%2015"));
        assert!(String::from_utf8_lossy(&naming.body).starts_with("params="));
        for upload in &requests[1..] {
            let cookie = upload.header("Cookie");
            assert!(cookie.contains(&format!("deviceId={}", identity.device_id)));
            assert!(cookie.contains("mode=%E4%B8%80%E5%8A%A0%2015"));
            assert!(cookie.contains("os=pc"));
            assert_eq!(upload.header("Referer"), "https://music.163.com/di");
            assert!(upload.header("User-Agent").contains("NeteaseMusicDesktop/"));
        }
        let (plv_meta, plv_record) = requests[1].decrypt();
        let (_, pld_record) = requests[2].decrypt();
        assert_eq!(plv_meta["deviceId"], identity.device_id.as_str());
        assert_eq!(plv_meta["mode"], "一加 15");
        assert!(plv_record.starts_with("1700000000\u{1}_plv\u{1}"));
        assert!(pld_record.starts_with("1700000000\u{1}_pld\u{1}"));
        assert_eq!(
            json_of(pld_record.rsplit(RECORD_SEPARATOR).next().unwrap())["time"],
            200
        );
    }

    #[tokio::test]
    async fn a_receipt_that_does_not_name_the_file_fails_before_the_duration_log_is_sent() {
        let transport = FakeTransport {
            accept_uploads: false,
            ..FakeTransport::new()
        };

        let error = uploader()
            .upload(&upload_identity(), &listen(), |request| {
                transport.respond(request)
            })
            .await
            .unwrap_err();

        assert!(error.to_string().contains("not accepted: code=200"));
        assert_eq!(transport.urls().len(), 2);
    }

    #[tokio::test]
    async fn device_naming_failures_never_block_the_listening_logs_and_are_not_retried_on_every_song(
    ) {
        let transport = FakeTransport {
            name_response: Box::new(|| Err(AppError::Api("timeout".into()))),
            ..FakeTransport::new()
        };
        let uploader = uploader();

        for _ in 0..2 {
            uploader
                .upload(&upload_identity(), &listen(), |request| {
                    transport.respond(request)
                })
                .await
                .unwrap();
        }

        let urls = transport.urls();
        assert_eq!(urls.iter().filter(|url| *url == DEVICE_NAME_URL).count(), 1);
        assert_eq!(
            urls.iter()
                .filter(|url| *url == CLIENT_LOG_UPLOAD_URL)
                .count(),
            4
        );
    }

    #[tokio::test]
    async fn rejected_device_naming_is_remembered_like_a_failure() {
        let transport = FakeTransport {
            name_response: Box::new(|| Ok(r#"{"code":400,"message":"参数错误"}"#.into())),
            ..FakeTransport::new()
        };
        let uploader = uploader();
        let identity = upload_identity();

        uploader
            .upload(&identity, &listen(), |request| transport.respond(request))
            .await
            .unwrap();

        assert!(uploader
            .naming
            .should_name(&identity.device_id, NOW_MS + DEVICE_NAMING_RETRY_MS));
        assert!(!uploader.naming.should_name(&identity.device_id, NOW_MS));
    }

    #[tokio::test]
    async fn send_posts_the_prepared_request_as_is_and_reports_http_failures() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        async fn serve_once(
            listener: &tokio::net::TcpListener,
            status: &str,
            body: &str,
        ) -> Vec<u8> {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 4096];
            loop {
                let read = socket.read(&mut buffer).await.unwrap();
                assert!(read > 0);
                request.extend_from_slice(&buffer[..read]);
                let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") else {
                    continue;
                };
                let head = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                let length: usize = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .map(|value| value.trim().parse().unwrap())
                    .unwrap_or(0);
                if request.len() >= end + 4 + length {
                    break;
                }
            }
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
            request
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/api/clientlog/encrypt/upload",
            listener.local_addr().unwrap()
        );
        let http = FallbackHttp::new(
            &reqwest::Client::builder().no_proxy().build().unwrap(),
            "test",
        );
        let payload: Vec<u8> = (0..=255u8).collect();
        let request = |body: Vec<u8>| ScrobbleRequest {
            url: url.clone(),
            headers: vec![
                ("Cookie", "os=pc; mode=Mac%20mini".into()),
                ("Content-Type", "multipart/form-data; boundary=b".into()),
            ],
            body,
        };

        let (received, response) = tokio::join!(
            serve_once(&listener, "200 OK", r#"{"code":200}"#),
            send(&http, request(payload.clone()))
        );
        assert_eq!(response.unwrap(), r#"{"code":200}"#);
        let text = String::from_utf8_lossy(&received).to_ascii_lowercase();
        assert!(text.starts_with("post /api/clientlog/encrypt/upload"));
        assert!(text.contains("\r\ncookie: os=pc; mode=mac%20mini\r\n"));
        assert!(text.contains("\r\ncontent-type: multipart/form-data; boundary=b\r\n"));
        assert!(received.ends_with(&payload));

        let (_, failure) = tokio::join!(
            serve_once(&listener, "503 Service Unavailable", "busy"),
            send(&http, request(Vec::new()))
        );
        assert!(failure.unwrap_err().to_string().contains("HTTP 503"));
    }
}
