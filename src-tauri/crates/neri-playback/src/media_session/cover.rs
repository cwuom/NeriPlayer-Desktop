//! 封面标识转成系统媒体会话能读取的 URI

use std::path::{Path, PathBuf};

/// 将封面标识规整为系统媒体会话可读的 URI：远程 http(s)/data 原样保留；
/// 指向本地文件的（裸路径、file://、Tauri asset 协议）统一还原成路径后按平台重新拼装，
/// 无法识别则丢弃
pub(super) fn normalize_cover_uri(raw: &str) -> Option<String> {
    match classify_cover(raw)? {
        CoverSource::Remote(uri) => Some(uri),
        CoverSource::Local(path) => local_cover_uri(&path, cfg!(target_os = "windows")),
    }
}

#[derive(Debug, PartialEq)]
enum CoverSource {
    Remote(String),
    Local(PathBuf),
}

fn classify_cover(raw: &str) -> Option<CoverSource> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(url) = url::Url::parse(raw) {
        match url.scheme() {
            "data" => return Some(CoverSource::Remote(raw.to_string())),
            "file" => return url.to_file_path().ok().map(CoverSource::Local),
            "asset" => return absolute_path(asset_url_path(&url)?),
            "http" | "https" => {
                // 本地封面在前端经 convertFileSrc 变成 http://asset.localhost/…，
                // 这个地址只有 WebView 内部能访问，SMTC 拿去下载必然失败
                if url
                    .host_str()
                    .is_some_and(|host| host.eq_ignore_ascii_case("asset.localhost"))
                {
                    return absolute_path(asset_url_path(&url)?);
                }
                return Some(CoverSource::Remote(raw.to_string()));
            }
            // Windows 盘符路径 C:\… 会被解析成单字母 scheme，按裸路径处理
            _ => {}
        }
    }
    absolute_path(raw.to_string())
}

/// convertFileSrc 产物的路径部分是 encodeURIComponent(原始路径)
fn asset_url_path(url: &url::Url) -> Option<String> {
    let encoded = url.path().trim_start_matches('/');
    urlencoding::decode(encoded)
        .ok()
        .map(|path| path.into_owned())
}

fn absolute_path(path: String) -> Option<CoverSource> {
    let path = PathBuf::from(path);
    path.is_absolute().then_some(CoverSource::Local(path))
}

fn local_cover_uri(path: &Path, windows: bool) -> Option<String> {
    if windows {
        // souvlaki 0.7 的 Windows 实现只是剥掉 "file://" 前缀，把剩余部分交给
        // StorageFile::GetFileFromPathAsync；标准 URI file:///C:/a%20b.jpg 会剩下
        // "/C:/a%20b.jpg" 而打不开，必须拼原生路径
        return Some(format!("file://{}", path.display()));
    }
    // MPRIS mpris:artUrl 与 macOS NSURL 都要求标准 file:// URI
    url::Url::from_file_path(path)
        .ok()
        .map(|uri| uri.to_string())
}

#[cfg(test)]
mod tests {
    use super::{classify_cover, local_cover_uri, normalize_cover_uri, CoverSource};
    use std::path::PathBuf;

    fn encode_component(value: &str) -> String {
        urlencoding::encode(value).into_owned()
    }

    #[test]
    fn remote_and_data_covers_pass_through() {
        assert_eq!(
            normalize_cover_uri("https://example.com/a.jpg"),
            Some("https://example.com/a.jpg".into())
        );
        assert_eq!(
            normalize_cover_uri("http://p1.music.126.net/a.jpg"),
            Some("http://p1.music.126.net/a.jpg".into())
        );
        assert_eq!(
            normalize_cover_uri("data:image/png;base64,AAAA"),
            Some("data:image/png;base64,AAAA".into())
        );
    }

    #[test]
    fn bare_local_path_is_local() {
        let path = std::env::temp_dir().join("neri cover.jpg");
        assert_eq!(
            classify_cover(&path.to_string_lossy()),
            Some(CoverSource::Local(path))
        );
    }

    #[test]
    fn file_uri_is_local() {
        let path = std::env::temp_dir().join("neri cover.jpg");
        let uri = url::Url::from_file_path(&path).unwrap().to_string();
        assert_eq!(classify_cover(&uri), Some(CoverSource::Local(path)));
    }

    // 回归 #113：本地封面经 convertFileSrc 成为 asset 地址后，SMTC 无法访问
    #[test]
    fn tauri_asset_urls_resolve_to_local_path() {
        let path = std::env::temp_dir().join("本地 封面.jpg");
        let encoded = encode_component(&path.to_string_lossy());
        for uri in [
            format!("asset://localhost/{encoded}"),
            format!("http://asset.localhost/{encoded}"),
            format!("https://asset.localhost/{encoded}"),
        ] {
            assert_eq!(
                classify_cover(&uri),
                Some(CoverSource::Local(path.clone())),
                "{uri}"
            );
        }
    }

    #[test]
    fn windows_asset_url_decodes_native_path() {
        let url = url::Url::parse("http://asset.localhost/C%3A%5CMusic%5Ca%20b.jpg").unwrap();
        assert_eq!(
            super::asset_url_path(&url).as_deref(),
            Some(r"C:\Music\a b.jpg")
        );
    }

    #[test]
    fn windows_session_uri_keeps_native_path() {
        let path = PathBuf::from(r"C:\Music\本地 封面.jpg");
        assert_eq!(
            local_cover_uri(&path, true),
            Some(r"file://C:\Music\本地 封面.jpg".into())
        );
    }

    #[test]
    fn non_windows_session_uri_is_standard_file_uri() {
        let path = std::env::temp_dir().join("neri cover.jpg");
        let uri = local_cover_uri(&path, false).expect("absolute path converts");
        assert!(uri.starts_with("file://"), "got {uri}");
        assert!(!uri.contains(' '));
        assert_eq!(url::Url::parse(&uri).unwrap().to_file_path().unwrap(), path);
    }

    #[test]
    fn relative_or_unknown_covers_are_dropped() {
        assert_eq!(normalize_cover_uri("covers/a.jpg"), None);
        assert_eq!(normalize_cover_uri("blob:https://x/abc"), None);
        assert_eq!(
            normalize_cover_uri("asset://localhost/covers%2Fa.jpg"),
            None
        );
        assert_eq!(normalize_cover_uri("  "), None);
    }
}
