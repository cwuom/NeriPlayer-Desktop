use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;
use tokio::task::JoinHandle;

use neri_listentogether::session::LtSession;
use neri_platform::api::network::{self, NetworkRoute};
use neri_platform::api::subsonic::resource::ServerRoute;
use neri_platform::api::subsonic::{AccountStore, Credentials, SubsonicClient, SubsonicResult};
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
const MAX_SERVER_REDIRECTS: usize = 5;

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

/// 不带 Cookie、不跟随重定向的客户端
fn sync_client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .read_timeout(HTTP_READ_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
}

/// 自建音乐服务器专用：不带平台 Cookie，跳转时不把上一跳地址写进 Referer（查询参数里有签名）
///
/// 接口、取流和封面共用一个连接池；只走 HTTP/1.1 的理由与 [`build_http1_client`] 相同
fn build_server_http(direct: bool) -> Result<reqwest::Client, reqwest::Error> {
    let builder = reqwest::Client::builder()
        .user_agent(concat!("NeriPlayer-Desktop/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .read_timeout(HTTP_READ_TIMEOUT)
        .pool_idle_timeout(HTTP_POOL_IDLE_TIMEOUT)
        .tcp_keepalive(HTTP_KEEPALIVE_INTERVAL)
        .http1_only()
        .referer(false)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            // 从 HTTPS 跳回 HTTP 会让签名以明文经过网络
            let downgraded = attempt.url().scheme() == "http"
                && attempt
                    .previous()
                    .last()
                    .is_some_and(|previous| previous.scheme() == "https");
            if downgraded || attempt.previous().len() > MAX_SERVER_REDIRECTS {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }));
    network::configure(builder, direct).build()
}

fn build_sync_http(direct: bool) -> Result<reqwest::Client, reqwest::Error> {
    network::configure(sync_client_builder(), direct).build()
}

/// HLS 清单与分片和取流一样只走 HTTP/1.1：hyper 把读 body 时的 h2 CANCEL 当成正常结束，
/// 不带 Range 的分片会被静默截断
fn build_hls_http(direct: bool) -> Result<reqwest::Client, reqwest::Error> {
    network::configure(sync_client_builder().http1_only(), direct).build()
}

/// 同一条路由下的全部客户端；每对第一个走首选路由，第二个走相反路由供兜底
struct ClientSet {
    /// 平台 API；兜底一侧应对「系统代理配错时直连能通，需要代理才能出网时直连不通」，
    /// 单一设置无法覆盖，网络层失败时换它重试一次，两个方向都能自愈
    api: [reqwest::Client; 2],
    sync: [reqwest::Client; 2],
    /// 与 api 代理设置分别相同、只走 HTTP/1.1
    http1: [reqwest::Client; 2],
    hls: [reqwest::Client; 2],
    /// YouTube 游客请求专用：独立 Jar，不带共享 Jar 里的登录 Cookie。
    /// 登出或换号前发出的响应晚到时会把登录 Cookie 写回共享 Jar，游客请求不能把它们带出去
    guest_api: [reqwest::Client; 2],
    guest_http1: [reqwest::Client; 2],
    /// 自建音乐服务器
    server: [reqwest::Client; 2],
    /// 这组客户端里直连的那一个的下标
    direct_index: usize,
}

impl ClientSet {
    fn build(
        jar: &Arc<reqwest::cookie::Jar>,
        guest_jar: &Arc<reqwest::cookie::Jar>,
        direct: bool,
    ) -> Result<Self, reqwest::Error> {
        let pair = |build: &dyn Fn(bool) -> Result<reqwest::Client, reqwest::Error>| {
            Ok::<_, reqwest::Error>([build(direct)?, build(!direct)?])
        };
        Ok(Self {
            api: pair(&|direct| build_api_client(jar.clone(), direct))?,
            sync: pair(&build_sync_http)?,
            http1: pair(&|direct| build_http1_client(jar.clone(), direct))?,
            hls: pair(&build_hls_http)?,
            guest_api: pair(&|direct| build_api_client(guest_jar.clone(), direct))?,
            guest_http1: pair(&|direct| build_http1_client(guest_jar.clone(), direct))?,
            server: pair(&build_server_http)?,
            direct_index: usize::from(!direct),
        })
    }

    /// 局域网里的服务器先直连：代理多半到不了，HTTP 代理还会把连不上报成 502，不会触发换路
    fn server_pair(&self, route: ServerRoute) -> [&reqwest::Client; 2] {
        let first = if route.local_network {
            self.direct_index
        } else {
            0
        };
        [&self.server[first], &self.server[1 - first]]
    }
}

/// 按当前网络路由建好的客户端；路由变了整套一起换
struct HttpClients {
    jar: Arc<reqwest::cookie::Jar>,
    guest_jar: Arc<reqwest::cookie::Jar>,
    /// 当前生效的代理与 DoH 设置
    route: Mutex<NetworkRoute>,
    clients: parking_lot::RwLock<ClientSet>,
}

impl HttpClients {
    fn new(jar: Arc<reqwest::cookie::Jar>) -> Self {
        let route = NetworkRoute::default();
        let guest_jar = Arc::new(reqwest::cookie::Jar::default());
        let clients = ClientSet::build(&jar, &guest_jar, route.prefers_direct())
            .expect("Failed to create HTTP clients");
        Self {
            jar,
            guest_jar,
            route: Mutex::new(route),
            clients: parking_lot::RwLock::new(clients),
        }
    }

    /// 安装路由并按它重建全部客户端，返回路由是否变了
    fn update(&self, update: impl FnOnce(&mut NetworkRoute)) -> bool {
        // 持锁到重建完成：并发的两次修改不会互相覆盖
        let mut current = self.route.lock();
        let mut route = current.clone();
        update(&mut route);
        // 前端每次启动都会再报一次「绕过系统代理」；没变就不动，预热好的连接池和路由记忆都留着
        if route == *current {
            return false;
        }
        network::install(&route);
        // 建客户端放在锁外，不挡住读取方
        let rebuilt = ClientSet::build(&self.jar, &self.guest_jar, route.prefers_direct());
        // 「哪条路通」是按旧的代理设置得出的，换了设置要重新试
        self.publish(rebuilt, neri_platform::api::transport::forget_routes);
        *current = route;
        true
    }

    /// 换上新客户端组并清空路由记忆，两步同在写锁内
    ///
    /// 读取方拿到新客户端组时旧记忆一定已清空，不会按旧设置下的结论把首次尝试引到相反的路由上
    fn publish(&self, rebuilt: Result<ClientSet, reqwest::Error>, forget_routes: impl FnOnce()) {
        let mut installed = self.clients.write();
        match rebuilt {
            Ok(clients) => *installed = clients,
            Err(error) => log::warn!(target: "network", "HTTP clients not rebuilt: {error}"),
        }
        forget_routes();
    }

    fn pair(
        &self,
        pick: impl FnOnce(&ClientSet) -> &[reqwest::Client; 2],
        target: &'static str,
    ) -> neri_platform::api::transport::FallbackHttp {
        let clients = self.clients.read();
        let [primary, fallback] = pick(&clients);
        neri_platform::api::transport::FallbackHttp::with_fallback(primary, fallback, target)
    }

    /// HLS 地址和直链一样由 YouTube 播放解析签出：每条流或每次传输建一个通道，钉住解析实际走通的路由
    fn hls(&self) -> neri_platform::api::transport::FallbackHttp {
        self.pair(|clients| &clients.hls, "youtube-playback")
            .pinned_to_last_worked_route()
    }

    fn transport(&self, target: &'static str) -> neri_platform::api::transport::FallbackHttp {
        let clients = self.clients.read();
        neri_platform::api::transport::FallbackHttp::with_fallback(
            &clients.api[0],
            &clients.api[1],
            target,
        )
        .with_http1_retry(&clients.http1[0], &clients.http1[1])
    }

    fn guest_transport(&self, target: &'static str) -> neri_platform::api::transport::FallbackHttp {
        let clients = self.clients.read();
        neri_platform::api::transport::FallbackHttp::with_fallback(
            &clients.guest_api[0],
            &clients.guest_api[1],
            target,
        )
        .with_http1_retry(&clients.guest_http1[0], &clients.guest_http1[1])
    }

    fn server_transport(&self, route: ServerRoute) -> neri_platform::api::transport::FallbackHttp {
        let clients = self.clients.read();
        let [primary, fallback] = clients.server_pair(route);
        neri_platform::api::transport::FallbackHttp::with_fallback(primary, fallback, route.key)
    }

    fn server_http(&self, route: ServerRoute) -> reqwest::Client {
        let clients = self.clients.read();
        let fallback = neri_platform::api::transport::prefers_fallback_route(route.key);
        clients.server_pair(route)[usize::from(fallback)].clone()
    }

    fn media_http(&self, route: Option<&str>) -> reqwest::Client {
        // 持读锁再查记忆：与 publish 互斥，选出的客户端与记忆属于同一套代理设置
        let clients = self.clients.read();
        let fallback = route.is_some_and(neri_platform::api::transport::prefers_fallback_route);
        clients.http1[usize::from(fallback)].clone()
    }
}

pub struct DownloadTaskControl {
    pub cancel_flag: Arc<AtomicBool>,
    pub handle: JoinHandle<()>,
}

/// 全局应用状态，通过 tauri::State 注入
/// 媒体会话元数据镜像（前端切歌时推送，供 ticker 更新 SMTC/MPRIS，PB-01）
#[derive(Clone, Default, PartialEq, Eq)]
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
    /// Allocated on the first shader request; never acquired by the audio callback.
    pub live_analyzer: Mutex<Option<neri_playback::live_audio::LiveAudioAnalyzer>>,
    pub playback_generation: Arc<AtomicU64>,
    /// 与播放引擎用的是同一份，调响度、查状态不用等播放器的锁
    pub karaoke: Arc<neri_neural::karaoke::Karaoke>,
    pub queue: Mutex<PlayQueue>,
    /// 当前代理与 DoH 设置下的 HTTP 客户端
    net: HttpClients,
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
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    pub fn new() -> Self {
        let jar = Arc::new(reqwest::cookie::Jar::default());
        let playback_generation = Arc::new(AtomicU64::new(0));
        let player = PlayerEngine::with_playback_generation(playback_generation.clone());
        Self {
            karaoke: player.karaoke(),
            player: Arc::new(Mutex::new(player)),
            live_analyzer: Mutex::new(None),
            playback_generation,
            queue: Mutex::new(PlayQueue::new()),
            // 初始首选客户端直连，备用客户端走系统代理
            net: HttpClients::new(jar.clone()),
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
        }
    }

    /// 重建 HTTP Client，切换代理模式
    pub fn rebuild_http(&self, bypass_proxy: bool) {
        self.net.update(|route| route.bypass_proxy = bypass_proxy);
    }

    /// 换自定义代理与 DoH，「绕过系统代理」保持不变
    pub fn set_network_endpoints(
        &self,
        proxy: Option<network::ProxyEndpoint>,
        doh: Option<url::Url>,
    ) {
        self.net.update(|route| {
            route.proxy = proxy;
            route.doh = doh;
        });
    }

    pub fn apply_network_route(&self, route: NetworkRoute) {
        self.net.update(|current| *current = route);
    }

    pub fn network_route(&self) -> NetworkRoute {
        self.net.route.lock().clone()
    }

    /// 首选路由是否直连：设了自定义代理时首选代理，否则看「绕过系统代理」
    pub fn bypasses_system_proxy(&self) -> bool {
        self.net.route.lock().prefers_direct()
    }

    // 同步锁和条件写入绑定资源地址，重定向不能绕过目标校验
    pub fn sync_http(&self) -> reqwest::Client {
        self.net.clients.read().sync[0].clone()
    }

    pub fn hls_transport(&self) -> neri_platform::api::transport::FallbackHttp {
        self.net.hls()
    }

    pub fn subtitle_transport(&self) -> neri_platform::api::transport::FallbackHttp {
        self.net.pair(|clients| &clients.sync, "bilibili_subtitle")
    }

    /// 只走 HTTP/1.1 的带兜底通道：WebSocket 要靠 HTTP/1.1 Upgrade 建连，HTTP/2 上没有 Upgrade
    pub fn http1_transport(
        &self,
        target: &'static str,
    ) -> neri_platform::api::transport::FallbackHttp {
        self.net.pair(|clients| &clients.http1, target)
    }

    /// 代理设置与 http() 相反的备用客户端
    pub fn alt_http(&self) -> reqwest::Client {
        self.net.clients.read().api[1].clone()
    }

    /// 取流、下载用的客户端：按该平台 API 实际走通的路由选代理设置
    ///
    /// 直链常绑定解析时的出口，API 靠兜底才通时取流也要走兜底，否则能解析却播不了
    pub fn media_http(&self, route: Option<&str>) -> reqwest::Client {
        self.net.media_http(route)
    }

    /// 带代理兜底的传输通道
    ///
    /// 平台客户端一律经由它构造，代理配错或必须走代理两种情况都能自愈。
    pub fn transport(&self, target: &'static str) -> neri_platform::api::transport::FallbackHttp {
        self.net.transport(target)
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
        .with_guest_transport(self.net.guest_transport("youtube-guest"))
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

    /// 某台自建服务器的接口客户端；账号不存在时返回带类别的错误
    pub fn subsonic(&self, profile_id: &str) -> SubsonicResult<SubsonicClient> {
        let store = AccountStore::shared();
        let credentials = store.credentials(profile_id)?;
        Ok(self
            .subsonic_with(credentials)
            .with_store(Arc::clone(store)))
    }

    /// 用还没保存的账号信息建客户端，供添加和修改时验证
    pub fn subsonic_with(&self, credentials: Credentials) -> SubsonicClient {
        let route = ServerRoute::of(&credentials.profile);
        SubsonicClient::new(self.net.server_transport(route), credentials)
    }

    /// 向自建服务器取媒体和封面用的客户端，沿用接口实际走通的路由
    pub fn server_http(&self, route: ServerRoute) -> reqwest::Client {
        self.net.server_http(route)
    }

    /// 获取当前 HTTP Client 的克隆（O(1)，reqwest::Client 内部是 Arc）
    pub fn http(&self) -> reqwest::Client {
        self.net.clients.read().api[0].clone()
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::sync::Arc;

    use neri_platform::api::network;
    use neri_platform::api::subsonic::resource::ServerRoute;
    use neri_platform::api::transport::{forget_routes, prefers_fallback_route, FallbackHttp};
    use parking_lot::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::{ClientSet, HttpClients};
    use crate::commands::player_cmd::media_route;

    /// 路由记忆是进程级的：读写它的用例串行，免得互相清掉对方记下的结论
    static ROUTE_MEMORY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    fn clients() -> HttpClients {
        HttpClients::new(Arc::new(reqwest::cookie::Jar::default()))
    }

    /// 只回 204 的 HTTP 代理，记录收到的请求行（经代理时是绝对 URI）
    async fn recording_proxy() -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let lines = Arc::new(Mutex::new(Vec::new()));
        let seen = lines.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut head = Vec::new();
                let mut buffer = [0_u8; 1024];
                while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                    match socket.read(&mut buffer).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => head.extend_from_slice(&buffer[..read]),
                    }
                }
                let head = String::from_utf8_lossy(&head);
                seen.lock()
                    .push(head.lines().next().unwrap_or_default().to_owned());
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            }
        });
        (address, lines)
    }

    /// 保留一个不监听的端口：经它代理的请求连不上，等同于代理进程没开或端口写错
    fn refused_proxy() -> (SocketAddr, tokio::net::TcpSocket) {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        (socket.local_addr().unwrap(), socket)
    }

    /// 经 `proxy` 出网的客户端；有的系统对不监听的端口静默丢包，连不上时很快放弃
    fn through(proxy: SocketAddr) -> reqwest::Client {
        reqwest::Client::builder()
            .proxy(reqwest::Proxy::http(format!("http://{proxy}")).unwrap())
            .connect_timeout(std::time::Duration::from_millis(300))
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn an_unchanged_route_keeps_the_clients_and_the_remembered_routes() {
        let _routes = ROUTE_MEMORY.lock().await;
        let (live, _) = recording_proxy().await;
        let (refused, _reservation) = refused_proxy();
        FallbackHttp::with_fallback(&through(refused), &through(live), "state-unchanged-route")
            .send(|client| client.get("http://api.test.invalid/warm"))
            .await
            .unwrap();
        assert!(prefers_fallback_route("state-unchanged-route"));
        let clients = clients();
        let before = network::generation();

        // 前端启动时报的是已经生效的设置
        assert!(!clients.update(|route| route.bypass_proxy = true));
        assert!(!clients.update(|route| route.proxy = None));

        assert_eq!(network::generation(), before);
        assert!(prefers_fallback_route("state-unchanged-route"));
    }

    #[test]
    fn routes_are_forgotten_before_readers_can_reach_the_new_clients() {
        let clients = clients();
        let rebuilt = ClientSet::build(&clients.jar, &clients.guest_jar, false);
        let forgotten = std::cell::Cell::new(false);

        clients.publish(rebuilt, || {
            // 清记忆时写锁还在：这一刻没有读取方能拿到新客户端组再配上旧记忆
            assert!(clients.clients.try_read().is_none());
            forgotten.set(true);
        });

        assert!(forgotten.get());
        assert!(clients.clients.try_read().is_some());
    }

    #[tokio::test]
    async fn media_requests_follow_the_route_the_platform_api_settled_on() {
        let _routes = ROUTE_MEMORY.lock().await;
        forget_routes();
        let (primary, primary_lines) = recording_proxy().await;
        let (fallback, fallback_lines) = recording_proxy().await;
        let (refused, _reservation) = refused_proxy();
        let clients = clients();
        {
            let mut set = clients.clients.write();
            set.api = [through(refused), through(fallback)];
            set.http1 = [through(primary), through(fallback)];
        }
        let stream = "http://m701.music.126.net/a/b.flac";
        let fetch_stream = || async {
            clients
                .media_http(media_route(stream))
                .get(stream)
                .send()
                .await
                .unwrap();
        };

        fetch_stream().await;
        assert_eq!(primary_lines.lock().len(), 1);

        // 网易云 API 的主路由不通、兜底能通：之后取流也走兜底
        clients
            .transport("netease")
            .send(|client| client.get("http://music.163.com/api/song/enhance/player/url"))
            .await
            .unwrap();
        fetch_stream().await;
        assert_eq!(
            *fallback_lines.lock(),
            [
                "GET http://music.163.com/api/song/enhance/player/url HTTP/1.1",
                "GET http://m701.music.126.net/a/b.flac HTTP/1.1",
            ]
        );

        forget_routes();
        fetch_stream().await;
        assert_eq!(
            *primary_lines.lock(),
            [
                "GET http://m701.music.126.net/a/b.flac HTTP/1.1",
                "GET http://m701.music.126.net/a/b.flac HTTP/1.1",
            ]
        );
        assert_eq!(fallback_lines.lock().len(), 2);
    }

    /// 代理到不了家里的服务器，HTTP 代理还会把连不上报成 502，不会触发换路
    #[tokio::test]
    async fn servers_on_the_local_network_are_reached_without_the_proxy_first() {
        let _routes = ROUTE_MEMORY.lock().await;
        forget_routes();
        let (primary, primary_lines) = recording_proxy().await;
        let (direct, direct_lines) = recording_proxy().await;
        let clients = clients();
        {
            let mut set = clients.clients.write();
            set.server = [through(primary), through(direct)];
            set.direct_index = 1;
        }
        for (local_network, host) in [(true, "nas.lan"), (false, "music.test")] {
            let route = ServerRoute {
                key: "state-server-route",
                local_network,
            };
            clients
                .server_transport(route)
                .send(|client| client.get(format!("http://{host}/api")))
                .await
                .unwrap();
            clients
                .server_http(route)
                .get(format!("http://{host}/media"))
                .send()
                .await
                .unwrap();
        }
        assert_eq!(
            *direct_lines.lock(),
            [
                "GET http://nas.lan/api HTTP/1.1",
                "GET http://nas.lan/media HTTP/1.1"
            ]
        );
        assert_eq!(
            *primary_lines.lock(),
            [
                "GET http://music.test/api HTTP/1.1",
                "GET http://music.test/media HTTP/1.1"
            ]
        );
        forget_routes();
    }

    /// 读完请求头就断开的代理：请求级失败，与出口无关
    async fn hang_up_proxy() -> SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buffer = [0_u8; 1024];
                let _ = socket.read(&mut buffer).await;
            }
        });
        address
    }

    #[tokio::test]
    async fn hls_requests_stay_on_the_route_the_playback_resolution_worked_on() {
        let _routes = ROUTE_MEMORY.lock().await;
        forget_routes();
        let hang_up = hang_up_proxy().await;
        let (primary, primary_lines) = recording_proxy().await;
        let (fallback, fallback_lines) = recording_proxy().await;
        let clients = clients();
        {
            let mut set = clients.clients.write();
            set.api = [through(hang_up), through(fallback)];
            set.hls = [through(primary), through(fallback)];
        }
        // 解析请求在主路由上被断开、兜底走通：不算主路由不通，API 下次仍先试主路由，
        // 但签出的 HLS 地址绑的是兜底出口
        clients
            .transport("youtube-playback")
            .send(|client| client.get("http://www.youtube.com/youtubei/v1/player"))
            .await
            .unwrap();

        let segment = "http://rr1.googlevideo.com/videoplayback/seg.ts";
        clients
            .hls()
            .send(|client| client.get(segment))
            .await
            .unwrap();

        assert!(primary_lines.lock().is_empty());
        assert_eq!(
            fallback_lines.lock().last().map(String::as_str),
            Some("GET http://rr1.googlevideo.com/videoplayback/seg.ts HTTP/1.1")
        );
        forget_routes();
    }

    /// 客户端发出的 TLS ClientHello；本地服务读完就断开，握手不会完成
    async fn client_hello(client: &reqwest::Client) -> Vec<u8> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut hello = Vec::new();
            let mut buffer = [0_u8; 4096];
            // TLS 记录头 5 字节，后 2 字节是记录长度
            while hello.len() < 5
                || hello.len() < 5 + usize::from(u16::from_be_bytes([hello[3], hello[4]]))
            {
                match socket.read(&mut buffer).await {
                    Ok(0) | Err(_) => break,
                    Ok(read) => hello.extend_from_slice(&buffer[..read]),
                }
            }
            hello
        });
        let _ = client.get(format!("https://{address}/")).send().await;
        server.await.unwrap()
    }

    fn contains(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    #[tokio::test]
    async fn hls_segments_and_media_stay_on_http1_while_api_clients_may_negotiate_http2() {
        // ALPN 扩展（类型 0x0010）里的协议列表
        const HTTP1_ONLY: &[u8] = b"\x00\x10\x00\x0b\x00\x09\x08http/1.1";
        const H2_OR_HTTP1: &[u8] = b"\x00\x10\x00\x0e\x00\x0c\x02h2\x08http/1.1";
        // 只看直连一侧：另一侧跟随系统代理，本机设了代理时连不到本地服务
        let set = ClientSet::build(
            &Arc::new(reqwest::cookie::Jar::default()),
            &Arc::new(reqwest::cookie::Jar::default()),
            true,
        )
        .unwrap();
        for client in [&set.hls[0], &set.http1[0]] {
            let hello = client_hello(client).await;
            assert!(contains(&hello, HTTP1_ONLY), "{hello:?}");
            assert!(!contains(&hello, b"\x02h2"), "{hello:?}");
        }
        for client in [&set.api[0], &set.sync[0]] {
            assert!(contains(&client_hello(client).await, H2_OR_HTTP1));
        }
        for client in &set.hls {
            // 与 sync 客户端一样：不带 Cookie、不跟随重定向
            let text = format!("{client:?}");
            assert!(text.contains("redirect_policy"), "{text}");
            assert!(!text.contains("cookie_store"), "{text}");
        }
    }

    #[tokio::test]
    async fn youtube_guest_clients_never_carry_shared_login_cookies() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}/", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut requests = Vec::new();
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 4096];
                let size = socket.read(&mut request).await.unwrap();
                requests.push(String::from_utf8_lossy(&request[..size]).to_ascii_lowercase());
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
            }
            requests
        });
        // 晚到的响应把登录 Cookie 写进了共享 Jar
        let shared = std::sync::Arc::new(reqwest::cookie::Jar::default());
        shared.add_cookie_str("SID=login", &origin.parse::<reqwest::Url>().unwrap());
        let net = super::HttpClients::new(shared);

        net.guest_transport("youtube-guest")
            .send(|client| client.get(&origin))
            .await
            .unwrap();
        net.transport("youtube")
            .send(|client| client.get(&origin))
            .await
            .unwrap();
        let requests = server.await.unwrap();
        assert!(!requests[0].contains("cookie:"));
        assert!(requests[1].contains("sid=login"));
    }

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
        let response = super::build_sync_http(true)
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
