//! 模组包里的图片。界面经 `neri-mod://localhost/<模组编号>/<代码摘要>/<路径>` 显示，
//! 摘要只用来让更新以后的图片换一个地址，不会显示旧的

use neri_mod::Mods;
use tauri::http::{header, Request, Response, StatusCode};
use tauri::{UriSchemeContext, UriSchemeResponder, Wry};

pub const SCHEME: &str = "neri-mod";
const MAX_BYTES: usize = 4 * 1024 * 1024;

/// 只认图片。SVG 里可以带脚本，但作为 `<img>` 显示时不会执行，响应头再拦一道直接打开的
fn mime_type(path: &str) -> Option<&'static str> {
    let (_, extension) = path.rsplit_once('.')?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        _ => return None,
    })
}

fn refuse(status: StatusCode) -> Response<Vec<u8>> {
    let mut response = Response::new(Vec::new());
    *response.status_mut() = status;
    response
}

fn requested(path: &str) -> Option<(String, String)> {
    let path = urlencoding::decode(path.strip_prefix('/')?).ok()?;
    let mut parts = path.splitn(3, '/');
    let mod_id = parts.next()?.to_owned();
    let _version = parts.next()?;
    Some((mod_id, parts.next()?.to_owned()))
}

async fn load(mods: &Mods, mod_id: &str, path: &str) -> Response<Vec<u8>> {
    let (Some(mime), Ok(Some(bytes))) = (mime_type(path), mods.file(mod_id, path).await) else {
        return refuse(StatusCode::NOT_FOUND);
    };
    if bytes.len() > MAX_BYTES {
        return refuse(StatusCode::PAYLOAD_TOO_LARGE);
    }
    Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(
            header::CACHE_CONTROL,
            "private, max-age=31536000, immutable",
        )
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'",
        )
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(bytes)
        .unwrap_or_else(|_| refuse(StatusCode::INTERNAL_SERVER_ERROR))
}

/// 登录窗口加载的是第三方页面，不给它们
pub fn serve(
    context: UriSchemeContext<'_, Wry>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let trusted = ["main", crate::commands::tray_cmd::POPUP_LABEL];
    let wanted = requested(request.uri().path())
        .filter(|_| trusted.contains(&context.webview_label()))
        .zip(super::service());
    let Some(((mod_id, path), service)) = wanted else {
        responder.respond(refuse(StatusCode::FORBIDDEN));
        return;
    };
    tauri::async_runtime::spawn(async move {
        responder.respond(load(&service.mods, &mod_id, &path).await);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pictures_inside_a_mod_have_an_address() {
        let parts = requested("/com.example/ab12/img%2Fa%20b.png").unwrap();
        assert_eq!(parts, ("com.example".into(), "img/a b.png".into()));
        assert_eq!(requested("/com.example/ab12"), None);
        assert_eq!(mime_type("a/b.PNG"), Some("image/png"));
        assert_eq!(mime_type("mod.js"), None);
        assert_eq!(mime_type("png"), None);
    }
}
