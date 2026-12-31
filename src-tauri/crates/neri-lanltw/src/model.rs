use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const LAN_PROTOCOL_VERSION: i32 = 9;

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

fn is_false(value: &bool) -> bool {
    !value
}
fn is_true(value: &bool) -> bool {
    *value
}
fn true_value() -> bool {
    true
}
fn is_zero_i32(value: &i32) -> bool {
    *value == 0
}
fn is_zero_i64(value: &i64) -> bool {
    *value == 0
}
fn is_zero_f64(value: &f64) -> bool {
    value.to_bits() == 0
}
fn one_f32() -> f32 {
    1.0
}
fn is_one_f32(value: &f32) -> bool {
    *value == one_f32()
}
fn legacy_version() -> i32 {
    2
}
fn is_legacy_version(value: &i32) -> bool {
    *value == legacy_version()
}

pub(crate) fn kotlin_len(value: &str) -> usize {
    value.encode_utf16().count()
}

pub(crate) fn kotlin_whitespace(value: char) -> bool {
    matches!(value, '\u{1c}'..='\u{1f}') || (value.is_whitespace() && value != '\u{85}')
}

pub(crate) fn base36(mut value: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut digits = [0; 13];
    let mut start = digits.len();
    loop {
        start -= 1;
        digits[start] = DIGITS[(value % 36) as usize];
        value /= 36;
        if value == 0 {
            return digits[start..].iter().copied().map(char::from).collect();
        }
    }
}

pub fn track_key(
    channel: &str,
    audio: &str,
    sub: Option<&str>,
    playlist_ctx: Option<&str>,
) -> String {
    let suffix = match channel {
        "bilibili" => sub,
        "youtubeMusic" => playlist_ctx,
        _ => return format!("{channel}:{audio}"),
    };
    [Some(channel), Some(audio), suffix]
        .into_iter()
        .flatten()
        .filter(|part| !part.chars().all(kotlin_whitespace))
        .collect::<Vec<_>>()
        .join(":")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LanPermissions {
    pub play_pause: bool,
    pub seek: bool,
    pub volume: bool,
}

impl Default for LanPermissions {
    fn default() -> Self {
        Self {
            play_pause: true,
            seek: true,
            volume: false,
        }
    }
}

impl LanPermissions {
    pub fn allows_member_device_volume(self, self_id: Option<&str>, target: &LanMember) -> bool {
        self_id.is_some_and(|id| id == target.id || (self.volume && target.host))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WirePermissions {
    #[serde(default = "true_value", skip_serializing_if = "is_true")]
    next: bool,
    #[serde(default = "true_value", skip_serializing_if = "is_true")]
    play_pause: bool,
    #[serde(default = "true_value", skip_serializing_if = "is_true")]
    seek: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    volume: bool,
}

impl Serialize for LanPermissions {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        WirePermissions {
            next: self.seek,
            play_pause: self.play_pause,
            seek: self.seek,
            volume: self.volume,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for LanPermissions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let flags = WirePermissions::deserialize(deserializer)?;
        Ok(Self {
            play_pause: flags.play_pause,
            seek: flags.next && flags.seek,
            volume: flags.volume,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanTrack {
    pub stable_key: String,
    pub channel_id: String,
    pub audio_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_audio_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlist_context_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_uri: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stream_urls: Vec<String>,
    pub name: String,
    pub artist: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub duration_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanMember {
    #[serde(rename = "clientId")]
    pub id: String,
    #[serde(rename = "username")]
    pub name: String,
    #[serde(rename = "isAdmin", default, skip_serializing_if = "is_false")]
    pub host: bool,
    #[serde(rename = "rtt", default, skip_serializing_if = "is_zero_f64")]
    pub rtt_ms: f64,
    #[serde(default = "one_f32", skip_serializing_if = "is_one_f32")]
    pub volume: f32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub ready: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub output_ready: bool,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub received_bytes: i64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub total_bytes: i64,
}

impl Default for LanMember {
    fn default() -> Self {
        Self {
            id: Default::default(),
            name: Default::default(),
            host: Default::default(),
            rtt_ms: Default::default(),
            volume: 1.0,
            ready: Default::default(),
            output_ready: Default::default(),
            received_bytes: Default::default(),
            total_bytes: Default::default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanPlayback {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<LanTrack>,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub position_seconds: f64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub playing: bool,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub execute_at_ms: f64,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub revision: i64,
    #[serde(default, skip_serializing_if = "is_false")]
    pub preparing: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub play_after_preparation: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanRoom {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<LanMember>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub permissions: LanPermissions,
    #[serde(default = "one_f32", skip_serializing_if = "is_one_f32")]
    pub volume: f32,
    #[serde(default, skip_serializing_if = "is_default_playback")]
    pub playback: LanPlayback,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<LanQueueState>,
}

fn is_default_playback(playback: &LanPlayback) -> bool {
    // Kotlin 的序列化默认值比较保留负零
    is_default(playback)
        && is_zero_f64(&playback.position_seconds)
        && is_zero_f64(&playback.execute_at_ms)
}

impl Default for LanRoom {
    fn default() -> Self {
        Self {
            id: Default::default(),
            name: Default::default(),
            members: Default::default(),
            permissions: Default::default(),
            volume: 1.0,
            playback: Default::default(),
            queue: Default::default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanAction {
    pub r#type: String,
    pub audio_source: String,
    pub track_time_seconds: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<LanTrack>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanRoomEvent {
    pub r#type: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clients: Vec<LanMember>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<LanRoom>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<LanTrack>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_time_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_generation: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_resource: Option<LanStreamResource>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanMessage {
    pub r#type: String,
    #[serde(default = "legacy_version", skip_serializing_if = "is_legacy_version")]
    pub protocol_version: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<LanRoom>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<LanRoomEvent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_resource: Option<LanStreamResource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_port: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_action: Option<LanAction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_time_to_execute: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<LanTrack>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_time_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_generation: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_in_playlist: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<LanPermissions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation_resource: Option<LanFileResource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t0: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t1: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t2: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_group_id: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe_group_index: Option<i32>,
    #[serde(rename = "clientRTT", default, skip_serializing_if = "Option::is_none")]
    pub client_rtt: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_compensation_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_nudge_ms: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buffered_until_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_state: Option<LanQueueState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_edit: Option<LanQueueEdit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_chunk: Option<LanQueueChunk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_ack: Option<LanQueueAck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_revision: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_current_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complete_audio: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received_bytes: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_edit_result: Option<LanQueueEditResult>,
}

impl Default for LanMessage {
    fn default() -> Self {
        Self {
            r#type: Default::default(),
            protocol_version: legacy_version(),
            room_id: Default::default(),
            name: Default::default(),
            host_token: Default::default(),
            client_id: Default::default(),
            room: Default::default(),
            event: Default::default(),
            stream_resource: Default::default(),
            media_id: Default::default(),
            media_port: Default::default(),
            media_token: Default::default(),
            scheduled_action: Default::default(),
            server_time_to_execute: Default::default(),
            revision: Default::default(),
            track: Default::default(),
            audio_source: Default::default(),
            track_time_seconds: Default::default(),
            intent: Default::default(),
            load_generation: Default::default(),
            last_in_playlist: Default::default(),
            permissions: Default::default(),
            volume: Default::default(),
            code: Default::default(),
            presentation_resource: Default::default(),
            t0: Default::default(),
            t1: Default::default(),
            t2: Default::default(),
            probe_group_id: Default::default(),
            probe_group_index: Default::default(),
            client_rtt: Default::default(),
            client_compensation_ms: Default::default(),
            client_nudge_ms: Default::default(),
            buffered_until_seconds: Default::default(),
            queue_state: Default::default(),
            queue_edit: Default::default(),
            queue_chunk: Default::default(),
            queue_ack: Default::default(),
            queue_revision: Default::default(),
            queue_current_id: Default::default(),
            complete_audio: Default::default(),
            received_bytes: Default::default(),
            total_bytes: Default::default(),
            queue_edit_result: Default::default(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanQueueEntry {
    pub id: String,
    pub track: LanTrack,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanQueueState {
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub revision: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<LanQueueEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub repeat_mode: i32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub shuffle_enabled: bool,
    /// 房主一次能收下很多首插入；旧版房主没有这个字段，要一首一首发
    #[serde(default, skip_serializing_if = "is_false")]
    pub accepts_batch: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanQueueEdit {
    pub r#type: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub base_revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<LanTrack>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_index: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_mode: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shuffle_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanQueueEditResult {
    pub request_id: String,
    pub revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanQueueChunk {
    pub transfer_id: String,
    pub kind: String,
    pub index: i32,
    pub count: i32,
    pub byte_length: i32,
    pub data: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanQueueAck {
    pub transfer_id: String,
    pub index: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanStreamResource {
    pub media_id: String,
    pub mime_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_length: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presentation: Option<LanFileResource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanFileResource {
    pub media_id: String,
    pub sha256: String,
    pub byte_length: i64,
    pub mime_type: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanSharedPresentation {
    pub name: String,
    pub artist: String,
    pub album: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub lyric_offset_ms: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lyrics: Vec<LanSharedLyricLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub translations: Vec<LanSharedLyricLine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub romanized: Vec<LanSharedLyricLine>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<LanFileResource>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanSharedLyricLine {
    pub text: String,
    pub start_time_ms: i64,
    pub end_time_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<Vec<LanSharedWordTiming>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translation: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanSharedWordTiming {
    pub start_time_ms: i64,
    pub end_time_ms: i64,
    pub char_count: i32,
}

impl LanMessage {
    pub fn new(message_type: impl Into<String>) -> Self {
        Self {
            r#type: message_type.into(),
            ..Self::default()
        }
    }
}

impl LanQueueEdit {
    pub fn new(edit_type: impl Into<String>) -> Self {
        Self {
            r#type: edit_type.into(),
            ..Self::default()
        }
    }
}

pub(crate) fn is_lower_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn canonical_media_id(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                matches!(byte, b'0'..=b'9' | b'a'..=b'f')
            }
        })
}

impl LanStreamResource {
    pub fn valid(&self) -> bool {
        canonical_media_id(&self.media_id)
            && (self.mime_type.starts_with("audio/")
                || self.mime_type == "application/octet-stream")
            && kotlin_len(&self.mime_type) <= 128
            && self.byte_length.is_none_or(|length| length > 0)
            && self
                .quality_key
                .as_ref()
                .is_none_or(|key| (1..=64).contains(&kotlin_len(key)))
            && self
                .sha256
                .as_ref()
                .is_none_or(|hash| is_lower_hex(hash, 64))
    }

    pub fn complete_file(&self) -> Option<LanFileResource> {
        if !self.valid() {
            return None;
        }
        let file = LanFileResource {
            media_id: self.media_id.clone(),
            mime_type: self.mime_type.clone(),
            byte_length: self.byte_length?,
            sha256: self.sha256.clone()?,
        };
        file.valid(1024 * 1024 * 1024).then_some(file)
    }
}

impl LanFileResource {
    pub fn valid(&self, max_bytes: i64) -> bool {
        self.media_id.len() == 36
            && self
                .media_id
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f' | b'-'))
            && is_lower_hex(&self.sha256, 64)
            && (1..=max_bytes).contains(&self.byte_length)
            && (1..=128).contains(&kotlin_len(&self.mime_type))
    }
}
