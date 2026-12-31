use crate::model::{
    is_lower_hex, kotlin_len, track_key, LanMessage, LanPermissions, LanPlayback, LanTrack,
};

pub const LAN_AUDIO_NOT_SEEKABLE: &str = "AUDIO_NOT_SEEKABLE";

/// 对时完成后自动发的 SYNC 不是用户要求恢复，静音的成员不因此重新算进来；旧版主控照普通的处理
pub const LAN_SYNC_CLOCK: &str = "CLOCK";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayDecision {
    pub track: Option<LanTrack>,
    pub position: f64,
    pub error: Option<&'static str>,
}

impl PlayDecision {
    fn denied(error: &'static str) -> Self {
        Self {
            error: Some(error),
            ..Self::default()
        }
    }
}

pub struct LanRoomPolicy;

impl LanRoomPolicy {
    pub fn play(
        host: bool,
        permissions: LanPermissions,
        current: &LanPlayback,
        current_position: f64,
        message: &LanMessage,
    ) -> PlayDecision {
        let Some(track) = message.track.as_ref().or(current.track.as_ref()) else {
            return PlayDecision::denied("SOURCE");
        };
        if !Self::valid_identity(track) || !Self::valid_metadata(track) {
            return PlayDecision::denied("SOURCE");
        }
        let intent = message.intent.as_deref().unwrap_or("PLAY_PAUSE");
        let changed = current
            .track
            .as_ref()
            .is_none_or(|current| track.stable_key != current.stable_key);
        if !Self::allowed(host, permissions, intent, changed) {
            return PlayDecision::denied("DENIED");
        }
        let position = match intent {
            "NEXT" => Some(0.0),
            "SEEK" => message.track_time_seconds,
            _ => Some(Self::resume_position(track, current_position)),
        };
        let Some(position) = position.filter(|value| value.is_finite() && *value >= 0.0) else {
            return PlayDecision::denied("INVALID");
        };
        let bounded = if track.duration_ms > 0 {
            position.min(track.duration_ms as f64 / 1000.0)
        } else {
            position
        };
        let clean = LanTrack {
            stream_url: None,
            stream_urls: Vec::new(),
            media_uri: None,
            cover_url: None,
            ..track.clone()
        };
        PlayDecision {
            track: Some(clean),
            position: bounded,
            error: None,
        }
    }

    pub fn allowed(host: bool, permissions: LanPermissions, intent: &str, changed: bool) -> bool {
        if !matches!(intent, "NEXT" | "SEEK" | "PLAY_PAUSE") || (changed && intent != "NEXT") {
            return false;
        }
        host || if intent == "PLAY_PAUSE" {
            permissions.play_pause
        } else {
            permissions.seek
        }
    }

    pub fn valid_identity(track: &LanTrack) -> bool {
        matches!(
            track.channel_id.as_str(),
            "netease" | "bilibili" | "youtubeMusic" | "local" | "subsonic"
        ) && (track.channel_id != "subsonic" || is_lower_hex(&track.audio_id, 64))
            && track.stable_key
                == track_key(
                    &track.channel_id,
                    &track.audio_id,
                    track.sub_audio_id.as_deref(),
                    track.playlist_context_id.as_deref(),
                )
    }

    pub fn valid_metadata(track: &LanTrack) -> bool {
        (1..=512).contains(&kotlin_len(&track.stable_key))
            && (1..=256).contains(&kotlin_len(&track.audio_id))
            && kotlin_len(&track.name) <= 512
            && track.duration_ms >= 0
    }

    fn resume_position(track: &LanTrack, current: f64) -> f64 {
        if track.duration_ms > 0 && current >= track.duration_ms as f64 / 1000.0 {
            0.0
        } else {
            current
        }
    }

    pub fn initial_position(track: &LanTrack, position: Option<f64>) -> f64 {
        position
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map_or(0.0, |value| Self::resume_position(track, value))
    }

    pub fn volume(value: Option<f32>) -> Option<f32> {
        value.filter(|value| (0.0..=1.0).contains(value))
    }
}
