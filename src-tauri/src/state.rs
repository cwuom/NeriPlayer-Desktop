use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;
use tokio::task::JoinHandle;

use neri_listentogether::session::LtSession;
use neri_platform::api::network::{self, NetworkRoute};
use neri_platform::auth::state::AuthState;
use neri_playback::player::PlayerEngine;
use neri_playback::queue::PlayQueue;

// 曲目模型定义在 neri-model；AppState 持有队列与当前曲目，命令层沿用 crate::state 路径
pub use neri_model::{RepeatMode, TrackInfo, TrackSource};

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

/// TCP 建连超时：SYN 黑洞网络下 OS 默认 TCP 超时（macOS 约 75s）太长，
/// 会拖垮代理兜底通道的切换速度
const HTTP_CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// 单次读超时：这是「两次读到数据之间」的间隔上限，不是总时长上限——
/// 流式播放/大文件下载只要在稳定传输就不会触发；只有连接假死
/// （半开 TCP、服务器停止发数据）才会在 30s 后报错，让上层可重试。
/// 刻意不设总超时（`.timeout()`），否则会杀掉正常的长流式请求
const HTTP_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
/// 经代理时一次 TLS 握手就要 2 秒左右，连接留在池里供下一首、下一次 Range 复用。
/// API 连接协商到 HTTP/2 时用 PING 保活；取流连接只走 HTTP/1.1，只有 TCP keepalive
const HTTP_POOL_IDLE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10 * 60);
const HTTP_KEEPALIVE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

fn api_client_builder(jar: Arc<reqwest::cookie::Jar>) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .cookie_provider(jar)
        .user_agent(USER_AGENT)
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .read_timeout(HTTP_READ_TIMEOUT)
        .pool_idle_timeout(HTTP_POOL_IDLE_TIMEOUT)
        .tcp_keepalive(HTTP_KEEPALIVE_INTERVAL)
        .http2_keep_alive_interval(HTTP_KEEPALIVE_INTERVAL)
        .http2_keep_alive_while_idle(true)
}

/// `direct` 为 true 时直连，否则走当前路由的代理（自定义代理或系统代理）
fn build_api_client(
    jar: Arc<reqwest::cookie::Jar>,
    direct: bool,
) -> Result<reqwest::Client, reqwest::Error> {
    network::configure(api_client_builder(jar), direct).build()
}

/// 只走 HTTP/1.1 的客户端：取流/下载用它，HTTP/2 流被重置时也用它重发
///
/// 远程读取靠多条并发 Range 请求掩盖单连接吞吐不足，协商成 HTTP/2 会被并到一条 TCP 连接上，
/// 这条路径的 HTTP/2 表现没有实测，先保持原来的 HTTP/1.1
fn build_http1_client(
    jar: Arc<reqwest::cookie::Jar>,
    direct: bool,
) -> Result<reqwest::Client, reqwest::Error> {
    network::configure(api_client_builder(jar).http1_only(), direct).build()
}

pub struct DownloadTaskControl {
    pub cancel_flag: Arc<AtomicBool>,
    pub handle: JoinHandle<()>,
}

/// 全局应用状态，通过 tauri::State 注入
/// 媒体会话元数据镜像（前端切歌时推送，供 ticker 更新 SMTC/MPRIS，PB-01）
#[derive(Clone, Default)]
pub struct MediaMetadataMirror {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover_url: Option<String>,
    pub duration_ms: u64,
}

pub struct AppState {
    pub player: Arc<Mutex<PlayerEngine>>,
    pub playback_generation: Arc<AtomicU64>,
    pub queue: Mutex<PlayQueue>,
    pub http: parking_lot::RwLock<reqwest::Client>,
    sync_http: parking_lot::RwLock<reqwest::Client>,
    sync_alt_http: parking_lot::RwLock<reqwest::Client>,
    /// 与 http / alt_http 代理设置分别相同、只走 HTTP/1.1 的客户端
    http1: parking_lot::RwLock<reqwest::Client>,
    alt_http1: parking_lot::RwLock<reqwest::Client>,
    /// 当前生效的代理与 DoH 设置；客户端按它重建
    network_route: Mutex<NetworkRoute>,
    /// 共享 Cookie Jar：允许外部注入持久化登录 Cookie
    pub cookie_jar: Arc<reqwest::cookie::Jar>,
    /// 三平台登录状态
    pub auth: Mutex<AuthState>,
    pub auth_operations: Mutex<neri_platform::auth::coordination::AuthOperations>,
    /// 一起听会话
    pub lt_session: Mutex<LtSession>,
    /// 后台下载任务
    pub download_tasks: Mutex<HashMap<String, DownloadTaskControl>>,
    /// YouTube 会话保鲜闸门(冷却 + 熔断), 对齐 Android 自动刷新
    pub youtube_refresh: Mutex<neri_platform::api::youtube::refresh::YouTubeRefreshGate>,
    /// YouTube SIDTS 主动轮换闸门，避免 RotateCookies 请求风暴
    pub youtube_cookie_rotation:
        Mutex<neri_platform::api::youtube::refresh::YouTubeCookieRotationGate>,
    /// 播放统计, 启动时从磁盘恢复
    pub stats: Mutex<neri_library::stats::StatsStore>,
    /// 前端切歌时镜像的媒体会话元数据（PlayQueue 从不被前端填充, 不能作为元数据源, PB-01）
    pub media_metadata: Mutex<Option<MediaMetadataMirror>>,
    /// 与 http 代理设置相反的备用客户端
    ///
    /// 系统代理配错时直连能通，需要代理才能出网时直连不通 —— 两种情况都存在，
    /// 单一设置无法覆盖。平台请求在网络层失败时用它重试一次，两个方向都能自愈。
    alt_http: parking_lot::RwLock<reqwest::Client>,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    pub fn new() -> Self {
        let jar = Arc::new(reqwest::cookie::Jar::default());
        let http = build_api_client(jar.clone(), true).expect("Failed to create HTTP client");

        // 初始客户端直连，备用客户端走系统代理
        let alt =
            build_api_client(jar.clone(), false).expect("Failed to create fallback HTTP client");

        let playback_generation = Arc::new(AtomicU64::new(0));
        Self {
            player: Arc::new(Mutex::new(PlayerEngine::with_playback_generation(
                playback_generation.clone(),
            ))),
            playback_generation,
            queue: Mutex::new(PlayQueue::new()),
            http: parking_lot::RwLock::new(http),
            sync_http: parking_lot::RwLock::new(
                Self::build_sync_http(true).expect("Failed to create sync HTTP client"),
            ),
            sync_alt_http: parking_lot::RwLock::new(
                Self::build_sync_http(false).expect("Failed to create fallback sync HTTP client"),
            ),
            http1: parking_lot::RwLock::new(
                build_http1_client(jar.clone(), true).expect("Failed to create HTTP/1.1 client"),
            ),
            alt_http1: parking_lot::RwLock::new(
                build_http1_client(jar.clone(), false)
                    .expect("Failed to create fallback HTTP/1.1 client"),
            ),
            network_route: Mutex::new(NetworkRoute::default()),
            cookie_jar: jar,
            auth: Mutex::new(AuthState::default()),
            auth_operations: Mutex::new(
                neri_platform::auth::coordination::AuthOperations::default(),
            ),
            lt_session: Mutex::new(LtSession::new()),
            download_tasks: Mutex::new(HashMap::new()),
            youtube_refresh: Mutex::new(
                neri_platform::api::youtube::refresh::YouTubeRefreshGate::default(),
            ),
            youtube_cookie_rotation: Mutex::new(
                neri_platform::api::youtube::refresh::YouTubeCookieRotationGate::default(),
            ),
            stats: Mutex::new(neri_library::stats::load()),
            media_metadata: Mutex::new(None),
            alt_http: parking_lot::RwLock::new(alt),
        }
    }

    /// 重建 HTTP Client，切换代理模式
    pub fn rebuild_http(&self, bypass_proxy: bool) {
        self.update_network_route(|route| route.bypass_proxy = bypass_proxy);
    }

    /// 换自定义代理与 DoH，「绕过系统代理」保持不变
    pub fn set_network_endpoints(
        &self,
        proxy: Option<network::ProxyEndpoint>,
        doh: Option<url::Url>,
    ) {
        self.update_network_route(|route| {
            route.proxy = proxy;
            route.doh = doh;
        });
    }

    pub fn apply_network_route(&self, route: NetworkRoute) {
        self.update_network_route(|current| *current = route);
    }

    pub fn network_route(&self) -> NetworkRoute {
        self.network_route.lock().clone()
    }

    /// 安装路由并按它重建全部客户端；首选客户端走首选路由，备用客户端始终取相反路由
    fn update_network_route(&self, update: impl FnOnce(&mut NetworkRoute)) {
        // 持锁到重建完成：并发的两次修改不会互相覆盖，也不会交错写入客户端
        let mut current = self.network_route.lock();
        let mut route = current.clone();
        update(&mut route);
        network::install(&route);
        let direct = route.prefers_direct();
        if let Ok(client) = build_api_client(self.cookie_jar.clone(), direct) {
            *self.http.write() = client;
        }
        if let Ok(client) = build_api_client(self.cookie_jar.clone(), !direct) {
            *self.alt_http.write() = client;
        }
        if let Ok(client) = Self::build_sync_http(direct) {
            *self.sync_http.write() = client;
        }
        if let Ok(client) = Self::build_sync_http(!direct) {
            *self.sync_alt_http.write() = client;
        }
        if let Ok(client) = build_http1_client(self.cookie_jar.clone(), direct) {
            *self.http1.write() = client;
        }
        if let Ok(client) = build_http1_client(self.cookie_jar.clone(), !direct) {
            *self.alt_http1.write() = client;
        }
        *current = route;
        // 「哪条路通」是按旧的代理设置得出的，换了设置要重新试
        neri_platform::api::transport::forget_routes();
    }

    fn build_sync_http(direct: bool) -> Result<reqwest::Client, reqwest::Error> {
        let builder = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(HTTP_CONNECT_TIMEOUT)
            .read_timeout(HTTP_READ_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none());
        network::configure(builder, direct).build()
    }

    /// 首选路由是否直连：设了自定义代理时首选代理，否则看「绕过系统代理」
    pub fn bypasses_system_proxy(&self) -> bool {
        self.network_route.lock().prefers_direct()
    }

    // 同步锁和条件写入绑定资源地址，重定向不能绕过目标校验
    pub fn sync_http(&self) -> reqwest::Client {
        self.sync_http.read().clone()
    }

    pub fn hls_transport(&self) -> neri_platform::api::transport::FallbackHttp {
        // HLS 地址和直链一样由 YouTube 播放解析签出，要沿用它实际走通的路由
        neri_platform::api::transport::FallbackHttp::with_fallback(
            &self.sync_http(),
            &self.sync_alt_http.read().clone(),
            "youtube-playback",
        )
    }

    pub fn subtitle_transport(&self) -> neri_platform::api::transport::FallbackHttp {
        neri_platform::api::transport::FallbackHttp::with_fallback(
            &self.sync_http(),
            &self.sync_alt_http.read().clone(),
            "bilibili_subtitle",
        )
    }

    /// 代理设置与 http() 相反的备用客户端
    pub fn alt_http(&self) -> reqwest::Client {
        self.alt_http.read().clone()
    }

    /// 取流、下载用的客户端：按该平台 API 实际走通的路由选代理设置
    ///
    /// 直链常绑定解析时的出口，API 靠兜底才通时取流也要走兜底，否则能解析却播不了
    pub fn media_http(&self, route: Option<&str>) -> reqwest::Client {
        if route.is_some_and(neri_platform::api::transport::prefers_fallback_route) {
            self.alt_http1.read().clone()
        } else {
            self.http1.read().clone()
        }
    }

    /// 带代理兜底的传输通道
    ///
    /// 平台客户端一律经由它构造，代理配错或必须走代理两种情况都能自愈。
    pub fn transport(&self, target: &'static str) -> neri_platform::api::transport::FallbackHttp {
        neri_platform::api::transport::FallbackHttp::with_fallback(
            &self.http(),
            &self.alt_http(),
            target,
        )
        .with_http1_retry(&self.http1.read().clone(), &self.alt_http1.read().clone())
    }

    pub fn auth_http_clients(
        &self,
        jar: Arc<reqwest::cookie::Jar>,
    ) -> neri_common::error::AppResult<(reqwest::Client, reqwest::Client)> {
        let direct = self.bypasses_system_proxy();
        Ok((
            build_api_client(jar.clone(), direct)?,
            build_api_client(jar, !direct)?,
        ))
    }

    pub fn netease(&self) -> neri_platform::api::netease::client::NeteaseClient {
        let csrf = neri_platform::auth::cookie_jar::read_netease_csrf(&self.cookie_jar);
        neri_platform::api::netease::client::NeteaseClient::with_transport(
            self.transport("netease"),
        )
        .with_csrf(csrf)
        .with_cookie_jar(self.cookie_jar.clone())
    }

    pub fn youtube(&self) -> neri_platform::api::youtube::client::YouTubeClient {
        neri_platform::api::youtube::client::YouTubeClient::with_transport(
            self.transport("youtube"),
        )
    }

    pub fn bilibili(&self) -> neri_platform::api::bilibili::client::BiliClient {
        neri_platform::api::bilibili::client::BiliClient::with_transport(self.transport("bilibili"))
            .with_cookie_jar(self.cookie_jar.clone())
    }

    pub fn qq(&self) -> neri_platform::api::qq::client::QqMusicClient {
        neri_platform::api::qq::client::QqMusicClient::with_transport(self.transport("qq"))
    }

    pub fn lrclib(&self) -> neri_platform::api::lrclib::LrcLibClient {
        neri_platform::api::lrclib::LrcLibClient::with_transport(self.transport("lrclib"))
    }

    /// 获取当前 HTTP Client 的克隆（O(1)，reqwest::Client 内部是 Arc）
    pub fn http(&self) -> reqwest::Client {
        self.http.read().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::AppState;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn sync_client_does_not_follow_redirects() {
        let target = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let redirected = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = target.local_addr().unwrap();
        let redirected_address = redirected.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = target.accept().await.unwrap();
            let mut request = [0; 4096];
            assert!(socket.read(&mut request).await.unwrap() > 0);
            socket.write_all(format!("HTTP/1.1 302 Found\r\nLocation: http://{redirected_address}/locked\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        });
        let response = AppState::build_sync_http(true)
            .unwrap()
            .get(format!("http://{address}/manifest"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::FOUND);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), redirected.accept())
                .await
                .is_err()
        );
        server.await.unwrap();
    }
}
