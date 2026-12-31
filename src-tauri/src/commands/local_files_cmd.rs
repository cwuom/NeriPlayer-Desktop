use crate::state::TrackInfo;
use lofty::config::ParseOptions;
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::probe::Probe;
use lofty::properties::FileProperties;
use neri_common::error::{AppError, AppResult};
use neri_library::library::scanner;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, OnceLock,
};
use tauri::{AppHandle, Emitter, Manager};

static SCANS: OnceLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = OnceLock::new();

fn scans() -> &'static Mutex<HashMap<String, Arc<AtomicBool>>> {
    SCANS.get_or_init(|| Mutex::new(HashMap::new()))
}

struct ScanSession(String);

impl Drop for ScanSession {
    fn drop(&mut self) {
        scans()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.0);
    }
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalScanProgress {
    session_id: String,
    visited_entries: usize,
    tracks: usize,
    skipped: usize,
    current_path: String,
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalAudioInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    bitrate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sample_rate_hz: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bit_depth: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    channel_count: Option<u8>,
}

fn local_audio_info(file_type: FileType, properties: &FileProperties) -> LocalAudioInfo {
    let (codec, format) = match file_type {
        FileType::Aac => (Some("AAC"), Some("aac")),
        FileType::Aiff => (None, Some("aiff")),
        FileType::Ape => (Some("APE"), Some("ape")),
        FileType::Flac => (Some("FLAC"), Some("flac")),
        FileType::Mpeg => (Some("MPEG"), Some("mpeg")),
        FileType::Mp4 => (None, Some("mp4")),
        FileType::Mpc => (Some("Musepack"), Some("mpc")),
        FileType::Opus => (Some("Opus"), Some("opus")),
        FileType::Vorbis => (Some("Vorbis"), Some("vorbis")),
        FileType::Speex => (Some("Speex"), Some("speex")),
        FileType::Wav => (None, Some("wav")),
        FileType::WavPack => (Some("WavPack"), Some("wavpack")),
        FileType::Custom(name) => (None, Some(name)),
        _ => (None, None),
    };
    LocalAudioInfo {
        bitrate: properties.audio_bitrate().filter(|value| *value > 0),
        codec: codec.map(str::to_string),
        format: format.map(str::to_string),
        sample_rate_hz: properties.sample_rate().filter(|value| *value > 0),
        bit_depth: properties.bit_depth().filter(|value| *value > 0),
        channel_count: properties.channels().filter(|value| *value > 0),
    }
}

fn read_local_audio_info(path: &Path) -> AppResult<LocalAudioInfo> {
    if !std::fs::metadata(path)?.is_file() {
        return Err(AppError::Metadata("音频路径不是文件".into()));
    }
    // 文件打不开和认不出格式要分得开：局域网一起听据此决定用不用下载的文件
    std::fs::File::open(path)?;
    // 容器不能确定具体编码时只返回格式，避免把 MP4 中的 ALAC 当成 AAC
    let audio = Probe::open(path)
        .map_err(|error| AppError::Metadata(error.to_string()))?
        .options(ParseOptions::new().read_tags(false).read_cover_art(false))
        .guess_file_type()?
        .read()
        .map_err(|error| AppError::Metadata(error.to_string()))?;
    Ok(local_audio_info(audio.file_type(), audio.properties()))
}

#[tauri::command]
pub async fn get_local_audio_info(path: String) -> AppResult<LocalAudioInfo> {
    tokio::task::spawn_blocking(move || read_local_audio_info(Path::new(&path)))
        .await
        .map_err(|error| AppError::Other(error.to_string()))?
}

#[tauri::command]
pub async fn scan_local_files(
    app: AppHandle,
    session_id: String,
    dir: String,
    name_template: Option<String>,
) -> AppResult<scanner::ScanResult> {
    if session_id.is_empty() || session_id.len() > 128 {
        return Err(AppError::Other("Invalid scan session".into()));
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    {
        let mut active = scans().lock().unwrap_or_else(|error| error.into_inner());
        if !active.is_empty() {
            return Err(AppError::Other("A local scan is already running".into()));
        }
        active.insert(session_id.clone(), cancelled.clone());
    }
    let session = ScanSession(session_id.clone());
    tokio::task::spawn_blocking(move || {
        let _session = session;
        scanner::scan_directory_with_control(
            &dir,
            name_template.as_deref(),
            &cancelled,
            |visited_entries, tracks, skipped, path| {
                let _ = app.emit(
                    "local-scan-progress",
                    LocalScanProgress {
                        session_id: session_id.clone(),
                        visited_entries,
                        tracks,
                        skipped,
                        current_path: path.display().to_string(),
                    },
                );
            },
        )
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))?
}

#[tauri::command]
pub fn cancel_local_scan(session_id: String) -> bool {
    if let Some(cancelled) = scans()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&session_id)
    {
        cancelled.store(true, Ordering::Release);
        return true;
    }
    false
}

use neri_library::library::local_index::{self, LocalLibrarySnapshot};

/// 页面拿到曲目之前先放行它们的文件夹，封面才读得到；中途插上的移动硬盘也从这里补上
fn open_to_page(app: &AppHandle, snapshot: LocalLibrarySnapshot) -> LocalLibrarySnapshot {
    let available = snapshot.folders.iter().filter(|folder| folder.available);
    crate::startup::asset_scope::allow_folders(app, available.map(|folder| &folder.path));
    snapshot
}

#[tauri::command]
pub async fn local_library_snapshot(
    app: AppHandle,
    name_template: Option<String>,
) -> AppResult<LocalLibrarySnapshot> {
    tokio::task::spawn_blocking(move || {
        local_index::set_name_template(name_template);
        open_to_page(&app, local_index::snapshot())
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))
}

#[tauri::command]
pub async fn local_library_add_folder(
    app: AppHandle,
    path: String,
    name_template: Option<String>,
) -> AppResult<LocalLibrarySnapshot> {
    tokio::task::spawn_blocking(move || {
        local_index::set_name_template(name_template);
        local_index::add_folder(&path).map(|snapshot| open_to_page(&app, snapshot))
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))?
}

#[tauri::command]
pub async fn local_library_remove_folder(path: String) -> AppResult<LocalLibrarySnapshot> {
    tokio::task::spawn_blocking(move || local_index::remove_folder(&path))
        .await
        .map_err(|error| AppError::Other(error.to_string()))
}

#[tauri::command]
pub async fn local_library_rescan(
    full: Option<bool>,
    name_template: Option<String>,
) -> AppResult<LocalLibrarySnapshot> {
    tokio::task::spawn_blocking(move || {
        local_index::set_name_template(name_template);
        local_index::rescan(full.unwrap_or(false))
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))
}

#[tauri::command]
pub fn local_library_cancel_scan() {
    local_index::cancel();
}

#[tauri::command]
pub async fn get_local_playlist_tracks() -> AppResult<Vec<TrackInfo>> {
    tokio::task::spawn_blocking(|| neri_library::library::playlist::load_all_tracks(None))
        .await
        .map_err(|error| AppError::Other(error.to_string()))?
}

#[tauri::command]
pub async fn edit_local_file_tags(
    app: AppHandle,
    scan_root: String,
    file_path: String,
    title: String,
    artist: String,
    album: String,
) -> AppResult<()> {
    super::player_cmd::release_player_file(
        Arc::clone(&app.state::<crate::state::AppState>().player),
        file_path.clone(),
    )
    .await?;
    tokio::task::spawn_blocking(move || {
        let root = std::path::Path::new(&scan_root);
        let audio = std::path::Path::new(&file_path);
        super::download_cmd::edit_download_metadata(&app, audio, &title, &artist, &album, || {
            neri_library::library::local_file_tags::edit_tags(root, audio, &title, &artist, &album)
        })?;
        local_index::update_track_tags(&file_path, &title, &artist, &album);
        Ok(())
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav() -> Vec<u8> {
        let data_len = 16000u32;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVEfmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&8000u32.to_le_bytes());
        bytes.extend_from_slice(&16000u32.to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        bytes.resize(44 + data_len as usize, 0);
        bytes
    }

    #[test]
    fn local_audio_info_reads_wav_properties_in_kbps_without_changing_the_file() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("downloaded-audio.mp3");
        let bytes = wav();
        std::fs::write(&path, &bytes).unwrap();
        let info = read_local_audio_info(&path).unwrap();
        assert_eq!(info.format.as_deref(), Some("wav"));
        assert_eq!(info.bitrate, Some(128));
        assert_eq!(info.sample_rate_hz, Some(8000));
        assert_eq!(info.bit_depth, Some(16));
        assert_eq!(info.channel_count, Some(1));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["sampleRateHz"], 8000);
        assert_eq!(json["bitDepth"], 16);
        assert_eq!(json["channelCount"], 1);
        assert!(!json.as_object().unwrap().contains_key("codec"));
    }

    #[test]
    fn local_audio_info_missing_file_and_directory_return_errors() {
        let directory = tempfile::tempdir().unwrap();
        assert!(matches!(
            read_local_audio_info(&directory.path().join("missing.wav")),
            Err(AppError::Io(_))
        ));
        assert!(matches!(
            read_local_audio_info(directory.path()),
            Err(AppError::Metadata(_))
        ));
    }

    /// 局域网一起听靠这个区别决定用下载的文件，还是改向服务器取
    #[test]
    fn a_file_that_cannot_be_opened_differs_from_one_of_an_unknown_format() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("song.webm");
        std::fs::write(&path, b"unknown format").unwrap();
        assert!(matches!(
            read_local_audio_info(&path),
            Err(AppError::Metadata(_))
        ));

        #[cfg(windows)]
        let _held = {
            use std::os::windows::fs::OpenOptionsExt;
            let mut options = std::fs::OpenOptions::new();
            options.read(true).share_mode(0).open(&path).unwrap()
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        assert!(matches!(read_local_audio_info(&path), Err(AppError::Io(_))));
    }

    #[test]
    fn local_audio_info_omits_missing_properties_and_does_not_guess_mp4_codec() {
        let info = local_audio_info(FileType::Mp4, &FileProperties::default());
        assert_eq!(
            serde_json::to_value(info).unwrap(),
            serde_json::json!({ "format": "mp4" })
        );
        let zero = FileProperties::new(
            std::time::Duration::ZERO,
            None,
            Some(0),
            Some(0),
            Some(0),
            Some(0),
            None,
        );
        assert_eq!(
            serde_json::to_value(local_audio_info(FileType::Wav, &zero)).unwrap(),
            serde_json::json!({ "format": "wav" })
        );
    }
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct M3uImportResult {
    /// 没有任何本地音频可导入时不建歌单，为 None
    playlist_id: Option<i64>,
    name: String,
    added: usize,
    /// 列表里写了、但本机找不到或读不出来的文件
    missing: usize,
    /// 网络地址等无法放进本地歌单的条目
    unsupported: usize,
    /// 超过单个播放列表的条目上限、没有导入的条目
    omitted: usize,
}

/// 读出的歌曲和要报告给用户的计数；`result` 里的歌单 id 与 added 在建好歌单后填
fn read_m3u_playlist(
    path: &Path,
    name_template: Option<&str>,
) -> AppResult<(M3uImportResult, Vec<TrackInfo>)> {
    use neri_library::library::m3u;
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() > m3u::MAX_M3U_BYTES {
        return Err(AppError::Other("不是可导入的播放列表文件".into()));
    }
    let bytes = std::fs::read(path)?;
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let playlist = m3u::parse_m3u_bytes(&bytes, base_dir, Path::is_file);
    let files: Vec<std::path::PathBuf> = playlist
        .files()
        .map(|file| m3u::local_file_identity(file, |path| std::fs::canonicalize(path).ok()))
        .collect();
    let unsupported = playlist.entries.len() - files.len();
    let (tracks, skipped) = scanner::read_audio_files(&files, name_template);
    for item in skipped.iter().take(20) {
        log::info!(target: "m3u", "skip {}: {}", item.path, item.reason);
    }
    let name = playlist
        .name
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().trim().to_string())
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "M3U".to_string());
    let result = M3uImportResult {
        playlist_id: None,
        name,
        added: 0,
        missing: skipped.len(),
        unsupported,
        omitted: playlist.omitted,
    };
    Ok((result, tracks))
}

/// 把一个 M3U / M3U8 文件导入为本地歌单（#101）：按列表顺序读取其中的本地音频，
/// 新建同名歌单（重名时自动加序号）
#[tauri::command]
pub async fn import_m3u_playlist(
    app: AppHandle,
    path: String,
    name_template: Option<String>,
) -> AppResult<M3uImportResult> {
    let file = std::path::PathBuf::from(&path);
    let (mut result, tracks) =
        tokio::task::spawn_blocking(move || read_m3u_playlist(&file, name_template.as_deref()))
            .await
            .map_err(|error| AppError::Other(error.to_string()))??;
    if !tracks.is_empty() {
        let (id, name, added) =
            super::library_cmd::create_playlist_with_tracks(&app, &result.name, tracks)?;
        result.playlist_id = Some(id);
        result.name = name;
        result.added = added;
    }
    Ok(result)
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct M3uExportResult {
    written: usize,
    /// 在线歌曲没有本地文件，M3U 放不下
    skipped_online: usize,
}

/// 把本地歌单导出为 UTF-8 的 M3U8：写入其中的本地文件，在线歌曲跳过并计数
#[tauri::command]
pub async fn export_playlist_m3u(
    id: i64,
    name: String,
    path: String,
) -> AppResult<M3uExportResult> {
    use neri_library::library::{m3u, playlist};
    tokio::task::spawn_blocking(move || {
        let tracks = playlist::load_playlist_tracks(id)?
            .ok_or_else(|| AppError::NotFound("Playlist not found".into()))?;
        let target = std::path::PathBuf::from(&path);
        let local: Vec<(&TrackInfo, &Path)> = tracks
            .iter()
            .filter(|track| {
                track.source == crate::state::TrackSource::Local && !track.url.trim().is_empty()
            })
            .map(|track| (track, Path::new(track.url.as_str())))
            .collect();
        let entries: Vec<m3u::M3uWriteEntry<'_>> = local
            .iter()
            .map(|(track, file)| m3u::M3uWriteEntry {
                path: file,
                duration_ms: track.duration_ms,
                artist: &track.artist,
                title: &track.title,
            })
            .collect();
        // 一首本地歌都没有时不写空文件，由前端提示在线歌曲放不进 M3U
        if !entries.is_empty() {
            // 覆盖已有歌单时先写完临时文件再替换：磁盘写满之类的失败不会毁掉原来的文件
            neri_common::fsutil::atomic_write(
                &target,
                m3u::write_m3u8(&name, &entries, target.parent()),
            )?;
        }
        Ok(M3uExportResult {
            written: entries.len(),
            skipped_online: tracks.len() - entries.len(),
        })
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))?
}
