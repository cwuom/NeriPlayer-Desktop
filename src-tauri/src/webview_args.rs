//! 共享用户数据目录的窗口会连接同一组 WebView2 浏览器进程，附加浏览器参数必须与主窗口一致，
//! 否则之后创建的窗口会因环境参数不同而创建失败。参数只在 tauri.conf.json 的主窗口里写一份
use neri_platform::api::network::ProxyEndpoint;
use tauri::{Manager, Runtime, WebviewWindowBuilder};

pub trait MainBrowserArgs<R: Runtime>: Sized {
    /// 套用主窗口配置的附加浏览器参数
    fn main_browser_args(self, manager: &impl Manager<R>) -> Self;
}

impl<'a, R: Runtime, M: Manager<R>> MainBrowserArgs<R> for WebviewWindowBuilder<'a, R, M> {
    fn main_browser_args(self, manager: &impl Manager<R>) -> Self {
        let config = manager.config();
        let main = config
            .app
            .windows
            .iter()
            .find(|window| window.label == "main")
            .or_else(|| config.app.windows.first());
        let builder = match main.and_then(|window| window.additional_browser_args.as_deref()) {
            Some(args) => self.additional_browser_args(args),
            None => self,
        };
        match main.and_then(|window| window.proxy_url.clone()) {
            Some(url) => builder.proxy_url(url),
            None => builder,
        }
    }
}

/// 启动时保存的自定义代理；内嵌 WebView 的代理在建窗口时定下，改设置后重启应用才生效
pub fn bootstrap_proxy_endpoint() -> Option<ProxyEndpoint> {
    let settings = crate::logging::read_bootstrap_settings()?;
    ProxyEndpoint::parse(settings.get("networkProxyEndpoint")?.as_str()?)
}

/// 让登录、PoToken 等内嵌 WebView 也走自定义代理，对齐 Android 经 ProxyController 同步路由。
/// WebView2 设了附加参数时不看 proxy_url，只能写成浏览器启动参数；同一数据目录的窗口参数必须一致，
/// 所以写进每个配置窗口，其余窗口经 MainBrowserArgs 读到同一份。WebKitGTK 用 proxy_url；
/// macOS 的 WKWebView 代理要 macOS 14 的系统接口，最低支持 10.15 时不启用。
/// 没设自定义代理时不像 Android 那样按「绕过系统代理」强制直连：WebView 没有换路兜底，
/// 默认开着绕过时，只能经系统代理打开的登录页会直接打不开
pub fn apply_network_proxy(config: &mut tauri::Config, proxy: Option<&ProxyEndpoint>) {
    let Some(proxy) = proxy else {
        return;
    };
    for window in &mut config.app.windows {
        if cfg!(windows) {
            let argument = format!("--proxy-server={}", proxy.uri());
            window.additional_browser_args = Some(match window.additional_browser_args.take() {
                Some(args) if !args.trim().is_empty() => format!("{args} {argument}"),
                _ => argument,
            });
        } else if cfg!(not(target_os = "macos")) {
            window.proxy_url = url::Url::parse(&proxy.uri()).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use neri_platform::api::network::ProxyEndpoint;

    fn config() -> tauri::Config {
        serde_json::from_value(serde_json::json!({
            "identifier": "moe.ouom.neriplayer.test",
            "app": { "windows": [
                { "label": "main", "additionalBrowserArgs": "--disable-pinch" },
                { "label": "other" }
            ] }
        }))
        .expect("config")
    }

    #[test]
    fn embedded_webviews_follow_the_custom_proxy_on_every_configured_window() {
        let mut config = config();
        let proxy = ProxyEndpoint::parse("socks5://[::1]:1080").unwrap();
        super::apply_network_proxy(&mut config, Some(&proxy));

        let windows = &config.app.windows;
        if cfg!(windows) {
            assert_eq!(
                windows[0].additional_browser_args.as_deref(),
                Some("--disable-pinch --proxy-server=socks5://[::1]:1080")
            );
            assert_eq!(
                windows[1].additional_browser_args.as_deref(),
                Some("--proxy-server=socks5://[::1]:1080")
            );
        } else if cfg!(target_os = "macos") {
            assert!(windows.iter().all(|window| window.proxy_url.is_none()));
        } else {
            for window in windows {
                assert_eq!(
                    window.proxy_url.as_ref().map(url::Url::as_str),
                    Some("socks5://[::1]:1080")
                );
            }
        }
    }

    /// 带上 --disable-pinch 时 WebView2 会丢弃触控板捏合，封面预览在 Windows 上就不能捏合缩放；
    /// 整页缩放由前端 zoomGuard 与 touch-action 拦截，不需要这个参数
    #[test]
    fn touchpad_pinch_reaches_the_page() {
        let config: tauri::Config =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri.conf.json");
        assert!(config.app.windows.iter().all(|window| {
            !window
                .additional_browser_args
                .as_deref()
                .unwrap_or_default()
                .contains("--disable-pinch")
        }));
    }

    /// 播放页每帧都产生临时对象，引擎默认攒到约 200 MB 才清理；调低增长上限后约 100 MB 就清，每次停顿仍是几毫秒。
    /// --optimize-for-size 占用更低，但每次清理停顿是原来的四倍，慢电脑上歌词会顿
    #[test]
    fn the_page_engine_cleans_up_earlier_without_longer_pauses() {
        let config: tauri::Config =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri.conf.json");
        let args = config.app.windows[0]
            .additional_browser_args
            .as_deref()
            .unwrap_or_default();
        let flags: Vec<_> = args
            .split_whitespace()
            .filter(|arg| arg.starts_with("--js-flags="))
            .collect();
        assert_eq!(
            flags,
            ["--js-flags=--sqrt-allocation-limits-max-growing-factor=1.5"]
        );
    }

    #[test]
    fn without_a_custom_proxy_the_window_configuration_is_untouched() {
        let mut config = config();
        super::apply_network_proxy(&mut config, None);
        assert_eq!(
            config.app.windows[0].additional_browser_args.as_deref(),
            Some("--disable-pinch")
        );
        assert_eq!(config.app.windows[1].additional_browser_args, None);
        assert!(config
            .app
            .windows
            .iter()
            .all(|window| window.proxy_url.is_none()));
    }
}
