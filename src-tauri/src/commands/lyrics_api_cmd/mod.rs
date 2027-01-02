//! 本地歌词接口：界面推送当前歌词、查看状态、复制和更换访问令牌；按设置启停服务。
//! 令牌只在用户点复制时交给主窗口，不写日志，也不进设置文件和配置导出

use serde::Deserialize;
use tauri::{AppHandle, Emitter, Manager, State};

use neri_common::error::{AppError, AppResult};
use neri_common::security;
use neri_lyrics_api::{LyricsState, LyricsUpdate, Status, MAX_LYRICS_BYTES};

use crate::settings::store::AppSettings;
use crate::state::AppState;

const STATUS_EVENT: &str = "local-lyrics-api:status";
const MAX_LABEL_BYTES: usize = 256;
const MAX_TRACK_ID_BYTES: usize = 8 * 1024;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PublishedState {
    Ready,
    Loading,
    Unavailable,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublishedLyrics {
    track_id: String,
    state: PublishedState,
    source: String,
    source_name: String,
    spl: String,
    track_offset_ms: i64,
    source_offset_ms: i64,
}

impl PublishedLyrics {
    fn into_update(self) -> AppResult<LyricsUpdate> {
        let fits = !self.track_id.is_empty()
            && self.track_id.len() <= MAX_TRACK_ID_BYTES
            && self.source.len() <= MAX_LABEL_BYTES
            && self.source_name.len() <= MAX_LABEL_BYTES;
        if !fits {
            return Err(AppError::Other("lyrics are out of range".into()));
        }
        // 不收的话，其他软件会一直拿着这首歌编辑之前的歌词
        let too_long = self.spl.len() > MAX_LYRICS_BYTES;
        if too_long {
            log::warn!(target: "lyrics-api", "lyrics are too long to share: {} bytes", self.spl.len());
        }
        Ok(LyricsUpdate {
            track_id: self.track_id,
            state: match self.state {
                _ if too_long => LyricsState::Unavailable,
                PublishedState::Ready => LyricsState::Ready,
                PublishedState::Loading => LyricsState::Loading,
                PublishedState::Unavailable => LyricsState::Unavailable,
            },
            source: self.source,
            source_name: self.source_name,
            spl: if too_long { String::new() } else { self.spl },
            track_offset_ms: self.track_offset_ms,
            source_offset_ms: self.source_offset_ms,
        })
    }
}

/// 界面推来的当前歌词，开启本地歌词接口后才会调用
#[tauri::command]
pub async fn publish_local_lyrics(
    state: State<'_, AppState>,
    lyrics: PublishedLyrics,
) -> AppResult<()> {
    state.lyrics_api.hub().set_lyrics(lyrics.into_update()?);
    Ok(())
}

#[tauri::command]
pub async fn get_local_lyrics_api_status(state: State<'_, AppState>) -> AppResult<Status> {
    Ok(state.lyrics_api.status())
}

/// 供用户复制到其他软件里的访问令牌
#[tauri::command]
pub async fn get_local_lyrics_api_token(state: State<'_, AppState>) -> AppResult<String> {
    state
        .lyrics_api
        .token(stored_token)
        .await
        .ok_or_else(token_unavailable)
}

/// 换一个新令牌，还在用旧令牌的软件立即断开
#[tauri::command]
pub async fn reset_local_lyrics_api_token(app: AppHandle) -> AppResult<()> {
    let status = app
        .state::<AppState>()
        .lyrics_api
        .replace_token(|| blocking(new_token))
        .await
        .ok_or_else(token_unavailable)?;
    let _ = app.emit(STATUS_EVENT, status);
    Ok(())
}

/// 按设置启停服务；已经符合时不动
pub fn apply(app: &AppHandle, settings: &AppSettings) {
    let port = settings
        .local_lyrics_api_enabled
        .then(|| u16::try_from(settings.local_lyrics_api_port).ok())
        .flatten();
    app.state::<AppState>().lyrics_api.want(port);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let status = app
            .state::<AppState>()
            .lyrics_api
            .reconcile(stored_token)
            .await;
        let _ = app.emit(STATUS_EVENT, status);
    });
}

fn token_unavailable() -> AppError {
    AppError::Other("the access token is unavailable".into())
}

async fn stored_token() -> Option<String> {
    blocking(load_or_create_token).await
}

/// 读写凭据要访问磁盘，release 首次还可能等系统弹窗，不占用异步线程
async fn blocking(work: fn() -> Option<String>) -> Option<String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .ok()
        .flatten()
}

fn load_or_create_token() -> Option<String> {
    match security::get_secret(security::LOCAL_LYRICS_API_TOKEN_KEY) {
        Ok(Some(token)) if neri_lyrics_api::is_valid_token(&token) => Some(token),
        Ok(_) => new_token(),
        // 存过但这次读不出来，不能换成新的：其他软件里填的还是原来那个
        Err(error) => {
            log::warn!(target: "lyrics-api", "access token not readable: {error}");
            None
        }
    }
}

fn new_token() -> Option<String> {
    let token = neri_lyrics_api::generate_token();
    if security::set_secret(security::LOCAL_LYRICS_API_TOKEN_KEY, &token) {
        return Some(token);
    }
    log::warn!(target: "lyrics-api", "access token not saved");
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn published(spl: String, track_id: &str) -> serde_json::Value {
        serde_json::json!({
            "trackId": track_id, "state": "ready", "source": "netease", "sourceName": "网易云音乐",
            "spl": spl, "trackOffsetMs": -50, "sourceOffsetMs": -1000,
        })
    }

    #[test]
    fn accepts_what_the_page_publishes() {
        let lyrics: PublishedLyrics =
            serde_json::from_value(published("[00:01.000]一".into(), "netease:1")).unwrap();
        let update = lyrics.into_update().unwrap();
        assert_eq!(update.state, LyricsState::Ready);
        assert_eq!(update.track_id, "netease:1");
        assert_eq!(update.source_offset_ms, -1000);
    }

    #[test]
    fn refuses_lyrics_without_a_song() {
        let lyrics: PublishedLyrics = serde_json::from_value(published(String::new(), "")).unwrap();
        assert!(lyrics.into_update().is_err());
    }

    #[test]
    fn lyrics_that_are_too_long_become_unavailable() {
        for (length, state) in [
            (MAX_LYRICS_BYTES, LyricsState::Ready),
            (MAX_LYRICS_BYTES + 1, LyricsState::Unavailable),
        ] {
            let lyrics: PublishedLyrics =
                serde_json::from_value(published("a".repeat(length), "netease:1")).unwrap();
            let update = lyrics.into_update().unwrap();
            assert_eq!(update.state, state);
            assert_eq!(update.spl.is_empty(), state == LyricsState::Unavailable);
        }
    }
}
