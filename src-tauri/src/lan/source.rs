//! 主控发布音源与展示信息，成员取回展示信息。音源由前端解析成本地文件或上游直链后交给这里

use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt;
use neri_lanltw::model::{LanFileResource, LanSharedPresentation, LanStreamResource, LanTrack};
use neri_lanltw::net::media_server::{LanMediaServer, MediaBody};
use neri_lanltw::net::relay;
use neri_lanltw::net::spool::Spool;
use neri_platform::api::subsonic::resource;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;

const MAX_FILE_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_COVER_BYTES: usize = 8 * 1024 * 1024;
const MAX_PRESENTATION_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PublishedSource {
    #[serde(rename_all = "camelCase")]
    File {
        path: String,
        mime_type: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Url {
        url: String,
        quality_key: Option<String>,
    },
}

/// 已发布的音源；中继缓存跟着它一起释放
pub(crate) struct Publication {
    pub(crate) resource: LanStreamResource,
    pub(crate) spool: Option<Arc<Spool>>,
    /// 随这次音源发布的封面与展示资源，淘汰音源时一并下线
    pub(crate) extras: Vec<String>,
}

impl Drop for Publication {
    fn drop(&mut self) {
        if let Some(spool) = &self.spool {
            spool.abort();
            let _ = std::fs::remove_file(spool.path());
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn file_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("mp3") => "audio/mpeg",
        Some("flac") => "audio/flac",
        Some("m4a" | "m4b" | "mp4" | "aac" | "alac") => "audio/mp4",
        Some("ogg" | "opus" | "oga") => "audio/ogg",
        Some("wav") => "audio/wav",
        _ => "application/octet-stream",
    }
}

fn valid_quality(key: Option<String>) -> Option<String> {
    key.filter(|key| (1..=64).contains(&key.encode_utf16().count()))
}

/// 本地文件整份发布并附带摘要，成员可以校验完整性
async fn publish_file(
    media: &LanMediaServer,
    path: PathBuf,
    mime: Option<String>,
) -> Result<Publication, String> {
    let mut file = tokio::fs::File::open(&path)
        .await
        .map_err(|_| "LOCAL_READ".to_string())?;
    let mut hasher = Sha256::new();
    let mut len = 0u64;
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .await
            .map_err(|_| "LOCAL_READ".to_string())?;
        if read == 0 {
            break;
        }
        len += read as u64;
        if len > MAX_FILE_BYTES {
            return Err("MEMORY_LIMIT".into());
        }
        hasher.update(&buffer[..read]);
    }
    if len == 0 {
        return Err("LOCAL_READ".into());
    }
    let id = uuid::Uuid::new_v4().to_string();
    let mime = mime
        .filter(|value| value.starts_with("audio/") && value.len() <= 128)
        .unwrap_or_else(|| file_mime(&path).to_string());
    media.publish(&id, &mime, MediaBody::File { path, len });
    Ok(Publication {
        resource: LanStreamResource {
            media_id: id,
            mime_type: mime,
            byte_length: Some(len as i64),
            sha256: Some(hex(&hasher.finalize())),
            ..LanStreamResource::default()
        },
        spool: None,
        extras: Vec::new(),
    })
}

/// 在线音源只打开一次上游，边下边转给成员
async fn publish_url(
    media: &LanMediaServer,
    upstream: reqwest::Client,
    url: &str,
    quality: Option<String>,
    spool_dir: &Path,
) -> Result<Publication, String> {
    let id = uuid::Uuid::new_v4().to_string();
    tokio::fs::create_dir_all(spool_dir)
        .await
        .map_err(|_| "LOCAL_STORAGE".to_string())?;
    let spool = Arc::new(Spool::new(spool_dir.join(format!("{id}.audio"))));
    let response = resource::get(&upstream, url, |request| {
        crate::commands::player_cmd::upstream_headers(url)
            .into_iter()
            .fold(request, |request, (name, value)| {
                request.header(name, value)
            })
            .header("Accept-Encoding", "identity")
    })
    .await
    .map_err(|_| "SOURCE".to_string())?;
    let mime = relay::open_relay(response, Arc::clone(&spool))
        .await
        .map_err(|_| "SOURCE".to_string())?;
    media.publish(&id, &mime, MediaBody::Spool(Arc::clone(&spool)));
    let byte_length = spool.total_len().await.map(|len| len as i64);
    Ok(Publication {
        resource: LanStreamResource {
            media_id: id,
            mime_type: mime,
            byte_length,
            quality_key: valid_quality(quality),
            ..LanStreamResource::default()
        },
        spool: Some(spool),
        extras: Vec::new(),
    })
}

pub(crate) async fn publish(
    media: &LanMediaServer,
    upstream: reqwest::Client,
    source: PublishedSource,
    spool_dir: &Path,
) -> Result<Publication, String> {
    match source {
        PublishedSource::File { path, mime_type } => {
            publish_file(media, PathBuf::from(path), mime_type).await
        }
        PublishedSource::Url {
            url, quality_key, ..
        } => {
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err("SOURCE".into());
            }
            publish_url(media, upstream, &url, quality_key, spool_dir).await
        }
    }
}

fn file_resource(media: &LanMediaServer, bytes: Vec<u8>, mime: &str) -> LanFileResource {
    let id = uuid::Uuid::new_v4().to_string();
    let resource = LanFileResource {
        media_id: id.clone(),
        sha256: hex(&Sha256::digest(&bytes)),
        byte_length: bytes.len() as i64,
        mime_type: mime.to_string(),
    };
    media.publish(&id, mime, MediaBody::Bytes(Arc::new(bytes)));
    resource
}

async fn read_limited(
    response: reqwest::Response,
    limit: usize,
) -> Option<(Vec<u8>, Option<String>)> {
    let response = response.error_for_status().ok()?;
    let mime = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(';').next().unwrap_or(value).trim().to_string());
    let mut body = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = body.next().await {
        bytes.extend_from_slice(&chunk.ok()?);
        if bytes.len() > limit {
            return None;
        }
    }
    (!bytes.is_empty()).then_some((bytes, mime))
}

/// 主控把名称和封面共享给成员；封面取不到时仍发布文字信息
pub(crate) async fn publish_presentation(
    media: &LanMediaServer,
    cover_client: reqwest::Client,
    track: &LanTrack,
    cover_url: Option<String>,
) -> Option<(LanFileResource, Vec<String>)> {
    let mut extras = Vec::new();
    let mut presentation = LanSharedPresentation {
        name: track.name.clone(),
        artist: track.artist.clone(),
        album: track.album.clone().unwrap_or_default(),
        ..LanSharedPresentation::default()
    };
    if let Some(url) =
        cover_url.filter(|url| url.starts_with("http://") || url.starts_with("https://"))
    {
        let cover = async {
            let response = resource::get(&cover_client, &url, |request| request).await;
            read_limited(response.ok()?, MAX_COVER_BYTES).await
        };
        if let Some((bytes, mime)) = cover.await {
            let mime = mime
                .filter(|mime| mime.starts_with("image/"))
                .unwrap_or_else(|| "image/jpeg".into());
            let cover = file_resource(media, bytes, &mime);
            extras.push(cover.media_id.clone());
            presentation.cover = Some(cover);
        }
    }
    let json = serde_json::to_vec(&presentation).ok()?;
    let resource = file_resource(media, json, "application/json");
    extras.push(resource.media_id.clone());
    Some((resource, extras))
}

fn media_request(
    client: &reqwest::Client,
    endpoint: &MediaEndpoint,
    id: &str,
) -> reqwest::RequestBuilder {
    client
        .get(format!("http://{}/media/{id}", endpoint.authority))
        .bearer_auth(&endpoint.token)
}

#[derive(Clone)]
pub(crate) struct MediaEndpoint {
    /// host:port，IPv6 已带方括号
    pub(crate) authority: String,
    pub(crate) token: String,
}

impl MediaEndpoint {
    pub(crate) fn url(&self, id: &str) -> String {
        format!("http://{}/media/{id}", self.authority)
    }
}

async fn fetch_file(
    client: &reqwest::Client,
    endpoint: &MediaEndpoint,
    resource: &LanFileResource,
    limit: usize,
) -> Option<Vec<u8>> {
    let response = media_request(client, endpoint, &resource.media_id)
        .send()
        .await
        .ok()?;
    let (bytes, _) = read_limited(response, limit).await?;
    (bytes.len() as i64 == resource.byte_length && hex(&Sha256::digest(&bytes)) == resource.sha256)
        .then_some(bytes)
}

/// 成员取回主控共享的展示信息，封面写进本机缓存目录
pub(crate) async fn resolve_presentation(
    client: reqwest::Client,
    endpoint: MediaEndpoint,
    resource: LanFileResource,
    cache_dir: PathBuf,
) -> Option<(LanSharedPresentation, Option<PathBuf>)> {
    let bytes = fetch_file(&client, &endpoint, &resource, MAX_PRESENTATION_BYTES).await?;
    let presentation: LanSharedPresentation = serde_json::from_slice(&bytes).ok()?;
    let mut cover_path = None;
    if let Some(cover) = presentation
        .cover
        .as_ref()
        .filter(|cover| cover.mime_type.starts_with("image/"))
    {
        let path = cache_dir.join(format!("{}.img", cover.sha256));
        if tokio::fs::metadata(&path).await.is_ok() {
            cover_path = Some(path);
        } else if let Some(image) = fetch_file(&client, &endpoint, cover, MAX_COVER_BYTES).await {
            if tokio::fs::create_dir_all(&cache_dir).await.is_ok()
                && tokio::fs::write(&path, image).await.is_ok()
            {
                cover_path = Some(path);
            }
        }
    }
    Some((presentation, cover_path))
}

/// 房间封面只增不减：离开房间时把最旧的删到上限以内。
/// 刚用过的留着，播放历史里还可能引用它们
pub(crate) fn trim_covers(dir: &Path, limit: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut covers: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "img"))
        .filter_map(|entry| {
            let meta = entry.metadata().ok().filter(|meta| meta.is_file())?;
            Some((meta.modified().ok()?, meta.len(), entry.path()))
        })
        .collect();
    covers.sort_by_key(|(modified, ..)| std::cmp::Reverse(*modified));
    let mut kept = 0u64;
    for (_, size, path) in covers {
        kept = kept.saturating_add(size);
        if kept > limit {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{file_mime, hex, trim_covers, PublishedSource};
    use std::path::Path;

    #[test]
    fn room_covers_are_trimmed_from_the_oldest() {
        let dir = tempfile::tempdir().unwrap();
        for (index, name) in ["old.img", "new.img", "notes.txt"].iter().enumerate() {
            let path = dir.path().join(name);
            std::fs::write(&path, [0u8; 100]).unwrap();
            let modified = std::time::SystemTime::UNIX_EPOCH
                + std::time::Duration::from_secs(1_000 * (index as u64 + 1));
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(modified)
                .unwrap();
        }
        trim_covers(dir.path(), 200);
        assert!(dir.path().join("old.img").exists());
        trim_covers(dir.path(), 150);
        assert!(!dir.path().join("old.img").exists());
        assert!(dir.path().join("new.img").exists());
        assert!(dir.path().join("notes.txt").exists());
        trim_covers(&dir.path().join("missing"), 0);
    }

    #[test]
    fn local_files_get_audio_mime_from_extension() {
        assert_eq!(file_mime(Path::new("/a/b.FLAC")), "audio/flac");
        assert_eq!(file_mime(Path::new("/a/b.m4a")), "audio/mp4");
        assert_eq!(file_mime(Path::new("/a/b")), "application/octet-stream");
    }

    #[test]
    fn digest_is_lower_hex() {
        assert_eq!(hex(&[0x0a, 0xff]), "0aff");
    }

    #[test]
    fn frontend_source_shapes_deserialize() {
        let file: PublishedSource =
            serde_json::from_str(r#"{"kind":"file","path":"/x.mp3"}"#).unwrap();
        assert!(matches!(file, PublishedSource::File { .. }));
        let url: PublishedSource =
            serde_json::from_str(r#"{"kind":"url","url":"https://a/b","qualityKey":"exhigh"}"#)
                .unwrap();
        assert!(matches!(
            url,
            PublishedSource::Url {
                quality_key: Some(_),
                ..
            }
        ));
    }
}
