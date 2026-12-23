//! 自建音乐服务器（Navidrome 与其它 OpenSubsonic 兼容服务器）的账号、浏览和取源命令
//!
//! 失败以 `subsonic:<类别>` 交给前端本地化，返回值里没有密码和签名地址

use neri_common::error::{AppError, AppResult};
use neri_model::server_song::ServerResourceKind;
use neri_model::ServerSongRef;
use neri_platform::api::subsonic::audio::AudioDetails;
use neri_platform::api::subsonic::library::{BrowseRequest, ServerPage};
use neri_platform::api::subsonic::resource;
use neri_platform::api::subsonic::{
    AccountStore, Credentials, FailureKind, ServerProfile, SubsonicResult,
};
use serde::Serialize;
use tauri::State;

use crate::state::AppState;

mod lyrics;

pub use lyrics::*;

/// 凭据在系统钥匙串或加密文件里，读写会阻塞
async fn with_accounts<T: Send + 'static>(
    run: impl FnOnce(&AccountStore) -> SubsonicResult<T> + Send + 'static,
) -> AppResult<T> {
    tokio::task::spawn_blocking(move || run(AccountStore::shared()))
        .await
        .map_err(|error| AppError::Other(error.to_string()))?
        .map_err(AppError::from)
}

/// 账号移除或重新登录后，旧的浏览快照不能再显示，也没有别的机会清理
fn forget_browse_snapshots(profile_id: &str) {
    use neri_library::db::{cache, user_db};
    let prefix = format!("{profile_id}:");
    let removed = user_db().and_then(|database| {
        database.write(|transaction| {
            cache::remove_prefix(transaction, cache::SERVER_BROWSE_BUCKET, &prefix)
        })
    });
    if let Err(error) = removed {
        log::warn!(target: "subsonic", "清理服务器浏览缓存失败: {error}");
    }
}

fn song_ref(track_id: &str) -> SubsonicResult<ServerSongRef> {
    ServerSongRef::from_track_id(track_id).ok_or_else(|| FailureKind::InvalidInput.into())
}

#[tauri::command]
pub async fn list_subsonic_servers() -> AppResult<Vec<ServerProfile>> {
    with_accounts(AccountStore::profiles).await
}

/// 登录验证通过才保存
#[tauri::command]
pub async fn add_subsonic_server(
    label: String,
    address: String,
    username: String,
    password: String,
    state: State<'_, AppState>,
) -> AppResult<ServerProfile> {
    if password.is_empty() {
        return Err(
            neri_platform::api::subsonic::SubsonicError::from(FailureKind::InvalidInput).into(),
        );
    }
    let profile = ServerProfile::draft(&label, &address, &username)?;
    let credentials = Credentials {
        profile: profile.clone(),
        password,
    };
    state.subsonic_with(credentials.clone()).ping().await?;
    with_accounts(move |accounts| accounts.add(credentials)).await?;
    Ok(profile)
}

/// 改名或换密码；密码留空沿用原来的。地址和用户名属于歌曲身份，不能改
#[tauri::command]
pub async fn update_subsonic_server(
    id: String,
    label: String,
    password: String,
    expected_revision: u64,
    state: State<'_, AppState>,
) -> AppResult<ServerProfile> {
    let current =
        with_accounts(move |accounts| accounts.credentials_at(&id, expected_revision)).await?;
    let saved = current.profile;
    let credentials = Credentials {
        profile: saved.revised(&label)?,
        password: if password.is_empty() {
            current.password
        } else {
            password
        },
    };
    state
        .subsonic_with(credentials.clone())
        .with_guard(AccountStore::shared().clone(), saved)
        .ping()
        .await?;
    with_accounts(move |accounts| {
        let profile = credentials.profile.clone();
        accounts.update(credentials, expected_revision)?;
        forget_browse_snapshots(&profile.id);
        Ok(profile)
    })
    .await
}

#[tauri::command]
pub async fn remove_subsonic_server(id: String) -> AppResult<()> {
    with_accounts(move |accounts| {
        accounts.remove(&id)?;
        forget_browse_snapshots(&id);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn browse_subsonic_server(
    profile_id: String,
    request: BrowseRequest,
    state: State<'_, AppState>,
) -> AppResult<ServerPage> {
    Ok(state.subsonic(&profile_id)?.browse(&request).await?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubsonicAudioSource {
    /// 不含凭据的占位地址，发送时才签名
    url: String,
    details: AudioDetails,
}

/// 播放或下载用的音源；都取原文件，不让服务器转码
#[tauri::command]
pub async fn get_subsonic_audio_source(
    track_id: String,
    download: bool,
    state: State<'_, AppState>,
) -> AppResult<SubsonicAudioSource> {
    let song = song_ref(&track_id)?;
    // 下载要按最新的格式信息命名，曲库重扫后不能沿用旧的
    let details = state
        .subsonic(&song.profile_id)?
        .audio_details(&song, download)
        .await?;
    Ok(SubsonicAudioSource {
        url: song.resource_url(if download {
            ServerResourceKind::Download
        } else {
            ServerResourceKind::Stream
        }),
        details,
    })
}

/// 重新下载会先删掉旧文件，删之前用它确认服务器还肯给原文件
#[tauri::command]
pub async fn check_subsonic_download(
    track_id: String,
    state: State<'_, AppState>,
) -> AppResult<()> {
    let url = song_ref(&track_id)?.resource_url(ServerResourceKind::Download);
    let client = super::player_cmd::media_client(&state, &url);
    resource::probe(&client, &url).await
}

/// 服务器登记的原文件扩展名；刚解析过音源时直接用缓存，读不到就由调用方按内容判断
pub(super) async fn registered_suffix(state: &AppState, track_id: &str) -> Option<String> {
    let song = ServerSongRef::from_track_id(track_id)?;
    let client = state.subsonic(&song.profile_id).ok()?;
    client.audio_details(&song, false).await.ok()?.suffix
}

/// 播放记录：开始播放时 `submission` 为 false，听够之后带开始时间再报一次
#[tauri::command]
pub async fn scrobble_subsonic_song(
    track_id: String,
    started_at_ms: i64,
    submission: bool,
    state: State<'_, AppState>,
) -> AppResult<()> {
    let song = song_ref(&track_id)?;
    Ok(state
        .subsonic(&song.profile_id)?
        .scrobble(
            &song.song_id,
            submission.then_some(started_at_ms),
            submission,
        )
        .await?)
}
