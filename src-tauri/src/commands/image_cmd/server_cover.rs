//! 自建服务器和模组的封面：前者要签名，后者要按模组的联网范围来，WebView 和系统媒体会话都不能直接加载
//!
//! 界面经 `neri-cover://localhost/<编码后的封面引用>` 显示，媒体会话用缓存里的本地文件

use std::path::PathBuf;
use std::sync::LazyLock;

use futures_util::StreamExt;
use neri_platform::api::mod_media;
use neri_platform::api::subsonic::cover::CoverReference;
use neri_platform::api::subsonic::{resource, FailureKind};
use tauri::http::{header, Request, Response, StatusCode};
use tauri::{Manager, UriSchemeContext, UriSchemeResponder, Wry};
use tokio::sync::Semaphore;

use super::*;

pub const SCHEME: &str = "neri-cover";
/// 专辑墙一屏几十张封面，家用服务器同时缩放太多图片会拖慢接口
const MAX_PARALLEL_REQUESTS: usize = 6;
const FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

static REQUEST_SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(MAX_PARALLEL_REQUESTS));

/// `neri-cover` 协议的入口；登录窗口加载的是第三方页面，不给它们取图
pub fn serve(
    context: UriSchemeContext<'_, Wry>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let trusted = [
        "main",
        crate::commands::desktop_lyrics_cmd::WINDOW_LABEL,
        crate::commands::tray_cmd::POPUP_LABEL,
    ]
    .contains(&context.webview_label());
    let reference = requested_reference(request.uri().path()).filter(|_| trusted);
    let Some(reference) = reference else {
        responder.respond(empty_response(StatusCode::FORBIDDEN));
        return;
    };
    let app = context.app_handle().clone();
    tauri::async_runtime::spawn(async move {
        responder.respond(match load(&app, &reference, false).await {
            Ok(cover) => image_response(cover),
            Err(error) => {
                log::debug!(target: "cover-fetch", "server cover unavailable: {error}");
                empty_response(StatusCode::NOT_FOUND)
            }
        });
    });
}

/// 要由应用代取的封面，不管引用是否还有效
pub(crate) fn is_reference(url: &str) -> bool {
    CoverReference::is_marked(url) || mod_media::is_cover(url)
}

fn requested_reference(path: &str) -> Option<String> {
    let reference = urlencoding::decode(path.strip_prefix('/')?)
        .ok()?
        .into_owned();
    let known = mod_media::is_cover(&reference) || CoverReference::parse(&reference).is_some();
    known.then_some(reference)
}

fn image_response(cover: CachedCover) -> Response<Vec<u8>> {
    Response::builder()
        .header(header::CONTENT_TYPE, cover.mime_type)
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(cover.bytes)
        .unwrap_or_else(|_| empty_response(StatusCode::INTERNAL_SERVER_ERROR))
}

fn empty_response(status: StatusCode) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = status;
    response
}

/// 取色、分享图片和托盘要的是图片数据
pub(super) async fn data_url(
    app: &AppHandle,
    reference: &str,
    force_refresh: bool,
) -> AppResult<String> {
    let cover = load(app, reference, force_refresh).await?;
    Ok(cover_data_url(&cover.bytes, cover.mime_type))
}

/// 系统媒体会话用的本地文件；取不到时只是不显示封面
pub(crate) async fn local_file(app: &AppHandle, reference: &str) -> Option<PathBuf> {
    load(app, reference, false).await.ok()?;
    let cache = disk_cache(app, reference)?;
    tokio::task::spawn_blocking(move || cache.ready_file())
        .await
        .ok()?
}

fn disk_cache(app: &AppHandle, reference: &str) -> Option<CoverDiskCache> {
    let root = crate::settings::media_cache::media_cache_root(app)?.join(IMAGE_CACHE_DIRECTORY);
    Some(CoverDiskCache::new(root, reference, IMAGE_CACHE_MAX_BYTES))
}

async fn cached(cache: Option<&CoverDiskCache>) -> Option<CachedCover> {
    let cache = cache?.clone();
    tokio::task::spawn_blocking(move || cache.read())
        .await
        .ok()?
}

async fn load(app: &AppHandle, reference: &str, force_refresh: bool) -> AppResult<CachedCover> {
    let cache = disk_cache(app, reference);
    if !force_refresh {
        if let Some(cover) = cached(cache.as_ref()).await {
            return Ok(cover);
        }
    }
    let _slot = REQUEST_SLOTS
        .acquire()
        .await
        .map_err(|error| AppError::Other(error.to_string()))?;
    // 排队期间另一处可能已经取到同一张
    if !force_refresh {
        if let Some(cover) = cached(cache.as_ref()).await {
            return Ok(cover);
        }
    }
    let bytes = tokio::time::timeout(FETCH_TIMEOUT, download(app, reference))
        .await
        .unwrap_or_else(|_| Err(failure(FailureKind::Timeout)))?;
    let mime_type =
        detect_image_mime(&bytes).ok_or_else(|| failure(FailureKind::InvalidResponse))?;
    tokio::task::spawn_blocking(move || {
        match cache {
            Some(cache) => cache.publish(&bytes, mime_type)?,
            None => {
                validate_image_decode(&bytes).map_err(|_| failure(FailureKind::InvalidResponse))?
            }
        }
        Ok(CachedCover { bytes, mime_type })
    })
    .await
    .map_err(|error| AppError::Other(error.to_string()))?
}

fn failure(kind: FailureKind) -> AppError {
    neri_platform::api::subsonic::SubsonicError::from(kind).into()
}

async fn download(app: &AppHandle, reference: &str) -> AppResult<Vec<u8>> {
    // 账号已移除时没有通路可选，用默认客户端走到签名那一步，由它给出准确错误
    let state = app.state::<AppState>();
    let client = match resource::route(reference) {
        Some(route) => state.server_http(route),
        // 模组的走它自己的联网范围，这个客户端用不上
        None if mod_media::is_cover(reference) => state.media_http(None),
        None => return Err(failure(FailureKind::AccountUnavailable)),
    };
    let response = resource::get(&client, reference, |request| {
        request.header(ACCEPT, "image/webp,image/png,image/jpeg,image/*;q=0.8")
    })
    .await?;
    let too_large = || AppError::Api("Cover image is too large".into());
    if response
        .content_length()
        .is_some_and(|length| length > MAX_COVER_BYTES)
    {
        return Err(too_large());
    }
    let mut body = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|error| AppError::Network(error.without_url()))?;
        if (bytes.len() + chunk.len()) as u64 > MAX_COVER_BYTES {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_marked_references_are_served() {
        let marked = format!(
            "http://nas:4533/x/rest/getCoverArt.view?id=al-1%2F2&size=600#neri-cover=v1:{}",
            "a".repeat(64)
        );
        let path = format!("/{}", urlencoding::encode(&marked));
        assert_eq!(requested_reference(&path).as_deref(), Some(marked.as_str()));
        let from_mod = "https://img.example/a.jpg#neri-mod=com.example";
        let path = format!("/{}", urlencoding::encode(from_mod));
        assert_eq!(requested_reference(&path).as_deref(), Some(from_mod));
        for raw in [
            "file:///etc/hosts#neri-mod=com.example",
            "http://nas:4533/x/rest/getCoverArt.view?id=al-1&size=600",
            "http://nas:4533/admin#neri-cover=v1:abc",
            "file:///etc/hosts",
        ] {
            let path = format!("/{}", urlencoding::encode(raw));
            assert_eq!(requested_reference(&path), None, "{raw}");
        }
    }
}
