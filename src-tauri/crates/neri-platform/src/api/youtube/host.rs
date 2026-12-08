//! 取流时需要宿主提供的能力：系统代理策略与隐藏 WebView 里的 PoToken 铸造。
//! 平台层不依赖 Tauri；桌面端实现见 app 的 `platform_webview` 模块

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::auth::state::YouTubeAuth;

/// 一次铸造的结论
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PoTokenMint {
    Token(String),
    /// 让位给前台登录，这次没去铸：说明不了这个会话铸不铸得出
    Yielded,
    /// 窗口、Cookie 或请求身份没准备好，没有页面给出结论，同样说明不了会话铸不铸得出
    Inconclusive,
    Failed,
}

pub type PoTokenFuture = Pin<Box<dyn Future<Output = PoTokenMint> + Send + 'static>>;

/// PoToken 铸造请求；fingerprint 已按 `bootstrap::auth_fingerprint` 计算
pub struct PoTokenRequest {
    pub auth: YouTubeAuth,
    pub fingerprint: String,
    /// 存档会话的指纹（`sync_playback_session` 用的那份）。首页响应可能换掉 bootstrap 里的稳定 Cookie，
    /// 令牌缓存按实际铸造用的 `fingerprint`，铸不出的结论要按它记给拒绝表的会话
    pub session: String,
    pub video_id: String,
    /// 页面不按 videoId 绑定时令牌绑的身份，与 /player 请求一致（见 `PlaybackBootstrap::po_token_identity`）
    pub identity: String,
    pub remote_host: String,
}

pub trait YouTubeHost: Send + Sync {
    /// 用户关闭了「走系统代理」时，取流客户端直连
    fn bypasses_system_proxy(&self) -> bool;
    /// 只查缓存，不触发铸造
    fn cached_po_token(
        &self,
        fingerprint: &str,
        remote_host: &str,
        identity: &str,
        video_id: &str,
    ) -> Option<String>;
    /// 后台预热令牌，不等待结果
    fn warm_po_token(&self, request: PoTokenRequest);
    /// 铸造（或复用缓存的）令牌。强制重铸跳过缓存，铸好后才替换同一会话的旧令牌，
    /// 旧令牌在此之前照常可用；被 googlevideo 拒过的走 `invalidate_po_token`
    fn mint_po_token(&self, request: PoTokenRequest, force_refresh: bool) -> PoTokenFuture;
    /// googlevideo 已经拒绝过的令牌，留在缓存里下次解析还会把它拼进直链
    fn invalidate_po_token(&self, token: &str);
}

pub type SharedYouTubeHost = Arc<dyn YouTubeHost>;

/// 页面脚本经 RotateCookiesPage 再调 RotateCookies 给会话续期。借用存档会话的后台 WebView 放行的话，
/// 新 *PSIDTS 只留在 WebView，存档还拿着被顶掉的旧值发请求，同一会话就分成了两条线；
/// 续期统一走 HTTP 轮换后写回存档（对齐 Android isYouTubeSessionRotationRequest）
pub fn is_session_rotation_request(host: &str, path: &str) -> bool {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host != "accounts.youtube.com" && host != "accounts.google.com" {
        return false;
    }
    let path = path.trim_end_matches('/');
    path.eq_ignore_ascii_case("/RotateCookies") || path.eq_ignore_ascii_case("/RotateCookiesPage")
}

#[cfg(test)]
mod tests {
    use super::is_session_rotation_request;

    #[test]
    fn recognizes_only_the_session_rotation_endpoints() {
        assert!(is_session_rotation_request(
            "accounts.youtube.com",
            "/RotateCookies"
        ));
        assert!(is_session_rotation_request(
            "accounts.youtube.com",
            "/RotateCookiesPage"
        ));
        assert!(is_session_rotation_request(
            "accounts.google.com",
            "/RotateCookies/"
        ));
        assert!(is_session_rotation_request(
            " Accounts.YouTube.com. ",
            "/rotatecookiespage"
        ));
        assert!(!is_session_rotation_request(
            "accounts.youtube.com",
            "/accounts/SetSID"
        ));
        assert!(!is_session_rotation_request(
            "music.youtube.com",
            "/RotateCookies"
        ));
        assert!(!is_session_rotation_request(
            "accounts.youtube.com.evil.test",
            "/RotateCookies"
        ));
        assert!(!is_session_rotation_request("", ""));
    }
}
