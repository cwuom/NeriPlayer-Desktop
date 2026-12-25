//! 用系统默认的程序打开网页和文件夹

use std::ffi::OsStr;

use neri_common::error::{AppError, AppResult};

/// 界面上会出现的网站；页面里混进别的地址时不去打开
const WEB_HOSTS: [&str; 6] = [
    "github.com",
    "ffmpeg.org",
    "music.163.com",
    "www.bilibili.com",
    "space.bilibili.com",
    "music.youtube.com",
];

/// 用默认浏览器打开界面上的外部链接
#[tauri::command]
pub async fn open_external_url(url: String) -> AppResult<()> {
    let parsed = allowed_url(&url)
        .ok_or_else(|| AppError::Other("this address may not be opened".into()))?;
    open_web_page(&parsed)
}

/// 地址由调用的地方核对
pub fn open_web_page(url: &url::Url) -> AppResult<()> {
    open(OsStr::new(url.as_str()), || {
        tauri_plugin_opener::open_url(url.as_str(), None::<&str>)
    })
}

pub fn open_directory(path: &std::path::Path) -> AppResult<()> {
    path.metadata()?;
    open(path.as_os_str(), || {
        tauri_plugin_opener::open_path(path, None::<&str>)
    })
}

fn allowed_url(url: &str) -> Option<url::Url> {
    let parsed = url::Url::parse(url).ok()?;
    let allowed = parsed.scheme() == "https"
        && parsed.port().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed
            .host_str()
            .is_some_and(|host| WEB_HOSTS.contains(&host));
    allowed.then_some(parsed)
}

fn open(
    target: &OsStr,
    by_default: impl FnOnce() -> Result<(), tauri_plugin_opener::Error>,
) -> AppResult<()> {
    // 插件启动的程序会继承 AppImage 的库路径，浏览器和文件管理器因此起不来
    if neri_common::appimage::app_dir().is_some() {
        return open_outside_appimage(target);
    }
    by_default().map_err(|error| AppError::Other(format!("open failed: {error}")))
}

fn open_outside_appimage(target: &OsStr) -> AppResult<()> {
    let mut last_error = None;
    for (program, arguments) in [("xdg-open", &[][..]), ("gio", &["open"][..])] {
        let spawned = neri_common::appimage::system_command(program)
            .args(arguments)
            .arg(target)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        match spawned {
            Ok(mut child) => {
                // 有的桌面上它会等到浏览器退出才返回，收尾放到后台
                std::thread::spawn(move || child.wait());
                return Ok(());
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(AppError::Other(format!("open failed: {last_error:?}")))
}

#[cfg(test)]
mod tests {
    use super::allowed_url;

    #[test]
    fn only_known_sites_over_https_are_opened() {
        for url in [
            "https://github.com/cwuom/NeriPlayer-Desktop/releases",
            "https://music.163.com/#/playlist?id=1",
            "https://space.bilibili.com/1/favlist",
        ] {
            assert!(allowed_url(url).is_some(), "{url}");
        }
        for url in [
            "http://github.com/",
            "https://github.com.example.org/",
            "https://github.com@example.org/",
            "https://user@github.com/",
            "https://github.com:8443/",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "",
        ] {
            assert!(allowed_url(url).is_none(), "{url}");
        }
    }
}
