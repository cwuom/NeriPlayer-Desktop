use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use tauri::{
    webview::PageLoadEvent, AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

use crate::webview_args::MainBrowserArgs;
use neri_common::error::AppError;
use neri_platform::api::youtube::host::PoTokenRequest;
use neri_platform::auth::state::YouTubeAuth;

const TOKEN_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const BRIDGE_HOST: &str = "neriplayer-youtube-bridge.invalid";
static ACCESS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static TOKENS: LazyLock<Mutex<VecDeque<Token>>> = LazyLock::new(|| Mutex::new(VecDeque::new()));
static LAST_MINT_VIDEO_BOUND: AtomicBool = AtomicBool::new(false);
static WARMING: AtomicBool = AtomicBool::new(false);
static WARM_BACKOFF_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);
const WARM_FAILURE_BACKOFF: Duration = Duration::from_secs(30 * 60);
// Android 的 WebPo 页面常驻，缺 WebPoClient 时下一次请求马上就知道；这里每次都要新开整页，
// 同一会话刚铸失败又立刻重开只会让每首歌都白等一次页面加载。强制重铸不受限
static MINT_UNAVAILABLE: Mutex<Option<MintBackoff>> = Mutex::new(None);
const MINT_FAILURE_BACKOFF: Duration = Duration::from_secs(5 * 60);

/// 同一会话最近一次没铸出：退避期内再来的请求不开页面，沿用这次的结论
struct MintBackoff {
    /// 见 [`page_session_key`]
    key: String,
    until: Instant,
    verdict: MintFailure,
}

struct Token {
    /// 见 [`token_key`]
    key: String,
    video_id: Option<String>,
    value: String,
    minted_at: Instant,
}

/// 令牌绑的是 /player 请求的身份，键里少了它，换了 visitor 还会命中别人的令牌
fn token_key(fingerprint: &str, remote_host: &str, identity: &str) -> String {
    format!("{remote_host}|{fingerprint}|{identity}")
}

/// 同一会话先后铸过多份时取最新的，强制重铸的结果不能被更早的令牌盖住
fn find_token<'a>(tokens: &'a VecDeque<Token>, key: &str, video_id: &str) -> Option<&'a Token> {
    tokens.iter().rev().find(|token| {
        token.minted_at.elapsed() < TOKEN_TTL
            && token.key == key
            && token.video_id.as_deref().is_none_or(|id| id == video_id)
    })
}

fn store_token(tokens: &mut VecDeque<Token>, token: Token) {
    tokens.retain(|existing| existing.key != token.key || existing.video_id != token.video_id);
    tokens.push_back(token);
    while tokens.len() > 16 {
        tokens.pop_front();
    }
}

/// 非强制时取缓存；强制重铸只认这次请求发出之后才铸好的。连续几次强制解析排队等同一会话的铸造时，
/// 前一次铸好的就是新令牌，不必每次都再开一遍整页（铸造比解析的等待上限慢时次次都等不到）
fn reusable_token(
    tokens: &VecDeque<Token>,
    key: &str,
    video_id: &str,
    minted_after: Option<Instant>,
) -> Option<String> {
    find_token(tokens, key, video_id)
        .filter(|token| minted_after.is_none_or(|after| token.minted_at >= after))
        .map(|token| token.value.clone())
}

/// 页面能不能铸与 visitor 无关，按会话和出口 IP 记
fn page_session_key(fingerprint: &str, remote_host: &str) -> String {
    format!("{remote_host}|{fingerprint}")
}

fn recently_unavailable(failure: &Option<MintBackoff>, key: &str, now: Instant) -> bool {
    failure
        .as_ref()
        .is_some_and(|failure| failure.key == key && now < failure.until)
}

/// 强制重铸不受短退避限制，但排在同一会话刚铸失败的那次后面时，那次的结论就是这次的结论：
/// 强制重铸不随解析取消，连续几次强制解析排上来时不该各自再开一遍页面
fn failed_since(failure: &Option<MintBackoff>, key: &str, requested_at: Instant) -> bool {
    failure.as_ref().is_some_and(|failure| {
        failure.key == key
            && failure
                .until
                .checked_sub(MINT_FAILURE_BACKOFF)
                .is_some_and(|failed_at| failed_at >= requested_at)
    })
}

/// 退避命中时交回上次的结论：页面确认过铸不出的仍算铸不出，否则 tokenless 优先开不起来、
/// 缺令牌也会被报成超时；上次只是窗口故障之类的仍算不确定
fn backed_off_verdict(
    failure: &Option<MintBackoff>,
    key: &str,
    force_refresh: bool,
    requested_at: Instant,
    now: Instant,
) -> Option<MintFailure> {
    let hit = if force_refresh {
        failed_since(failure, key, requested_at)
    } else {
        recently_unavailable(failure, key, now)
    };
    failure
        .as_ref()
        .filter(|_| hit)
        .map(|failure| failure.verdict)
}

/// 只清过期的：别的身份的令牌按键隔离，这次铸不铸得出都不该连累它们
fn drop_expired(tokens: &mut VecDeque<Token>) {
    tokens.retain(|token| token.minted_at.elapsed() < TOKEN_TTL);
}

/// 铸好了清掉短退避。只差请求身份（Unbound）时页面本身能铸，补齐 visitor 的下一次请求就可能成，不写成会话级退避
fn settle_backoff(
    backoff: &mut Option<MintBackoff>,
    minted: bool,
    unbound: bool,
    key: String,
    verdict: MintFailure,
    now: Instant,
) {
    if minted {
        *backoff = None;
    } else if !unbound {
        *backoff = Some(MintBackoff {
            key,
            until: now + MINT_FAILURE_BACKOFF,
            verdict,
        });
    }
}

fn remove_token(tokens: &mut VecDeque<Token>, value: &str) -> bool {
    let before = tokens.len();
    if !value.is_empty() {
        tokens.retain(|token| token.value != value);
    }
    tokens.len() != before
}

/// 页面脚本的结论，对齐 Android WebPoMintResult.status；SDF:notready 由脚本自己退避重试
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum MintStatus {
    Ok,
    /// 页面已解析完仍找不到 WebPoClient
    Missing,
    /// 页面不按 videoId 绑定，又没有 /player 请求的身份可绑
    Unbound,
    Error,
    Timeout,
}

impl MintStatus {
    /// 页面的回报能不能说明这个会话铸不出令牌；Unbound 是请求缺身份，换会话也一样
    fn is_conclusive_failure(self) -> bool {
        matches!(self, Self::Missing | Self::Error | Self::Timeout)
    }
}

/// 没铸出令牌的原因
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MintFailure {
    /// 前台登录窗口开着，令牌页面让位给它
    Yielded,
    /// 窗口、Cookie 或请求身份没准备好，说明不了这个会话能不能铸
    Inconclusive,
    /// 每个页面都给了结论：加载完仍缺 WebPoClient、铸造出错或超时
    Unavailable,
}

impl MintFailure {
    /// 后台预热只在会话确实铸不出时上报并长时间退避（对齐 Android warmSession 只把缺 ytcfg/WebPoClient 报成 not ready）：
    /// 让位给前台登录、窗口建不起来也报的话，会白白开启半小时 tokenless 优先
    fn reported_by_warm(self) -> bool {
        self == Self::Unavailable
    }

    /// 交给平台层的结论：只有 Unavailable 会让解析开启 tokenless 优先并报成 empty
    pub(crate) fn into_mint(self) -> neri_platform::api::youtube::host::PoTokenMint {
        use neri_platform::api::youtube::host::PoTokenMint;
        match self {
            Self::Yielded => PoTokenMint::Yielded,
            Self::Inconclusive => PoTokenMint::Inconclusive,
            Self::Unavailable => PoTokenMint::Failed,
        }
    }
}

/// 单个页面没铸出来；conclusive 表示页面自己给了结论，unbound 表示页面能铸、只是这次请求没有可绑的身份
struct PageFailure {
    conclusive: bool,
    unbound: bool,
    error: AppError,
}

impl From<AppError> for PageFailure {
    fn from(error: AppError) -> Self {
        Self {
            conclusive: false,
            unbound: false,
            error,
        }
    }
}

/// 页面回报换成单页结论。等满超时也没收到回报（导航卡住、脚本没跑起来）说明不了会话铸不出，
/// 对应 Android 拿不到页面快照；页面明确回报 missing 等才算
fn page_verdict(report: Option<MintResult>) -> Result<MintResult, PageFailure> {
    let Some(result) = report else {
        return Err(AppError::Api("YouTube playback token page did not report".into()).into());
    };
    if result.status == MintStatus::Ok {
        return Ok(result);
    }
    Err(PageFailure {
        conclusive: result.status.is_conclusive_failure(),
        unbound: result.status == MintStatus::Unbound,
        error: AppError::Api(format!(
            "YouTube playback token page reported {:?}",
            result.status
        )),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MintResult {
    status: MintStatus,
    #[serde(default)]
    token: String,
    #[serde(default)]
    video_bound: bool,
}

trait CloseWindow {
    fn close_window(&self);
}

impl CloseWindow for WebviewWindow {
    fn close_window(&self) {
        let _ = self.close();
    }
}

struct WindowGuard<W: CloseWindow = WebviewWindow>(W);
impl<W: CloseWindow> Drop for WindowGuard<W> {
    fn drop(&mut self) {
        self.0.close_window();
    }
}

fn allowed_navigation(url: &url::Url) -> bool {
    url.as_str() == "about:blank"
        || (url.scheme() == "https"
            && url.port_or_known_default() == Some(443)
            && matches!(
                url.host_str(),
                Some("www.youtube.com" | "music.youtube.com")
            )
            && url.username().is_empty()
            && url.password().is_none())
}

fn parse_bridge_result(url: &url::Url, nonce: &str) -> Option<MintResult> {
    if url.scheme() != "https"
        || url.host_str() != Some(BRIDGE_HOST)
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != format!("/{nonce}")
    {
        return None;
    }
    let mut pairs = url.query_pairs().filter(|(key, _)| key == "payload");
    let payload = pairs.next()?.1;
    if pairs.next().is_some() || url.fragment().is_some() || payload.len() > 16384 {
        return None;
    }
    let result: MintResult = serde_json::from_str(&payload).ok()?;
    if result.status == MintStatus::Ok
        && (result.token.is_empty()
            || result.token.len() > 8192
            || result.token.chars().any(char::is_control))
    {
        return None;
    }
    Some(result)
}

fn mint_script(video_id: &str, identity: &str, nonce: &str) -> String {
    let config = serde_json::json!({
        "videoId": video_id, "identity": identity,
        "callback": format!("https://{BRIDGE_HOST}/{nonce}")
    });
    // 与 Android WebPoTokenProvider 使用相同 factory、内容绑定与 SDF:notready 退避。
    // 不按 videoId 绑定时用 /player 请求的身份，不读页面 ytcfg：页面 Cookie 不一定和 bootstrap 同步。
    // 每条出路都回报结论，铸不出时 Rust 侧立即换页或放弃，不必等满超时；
    // 页面已解析完却连续两次（间隔 500ms）找不到 WebPoClient 就不会再有，对齐 Android PAGE_READY_UNAVAILABLE_THRESHOLD
    format!(
        r#"(()=>{{
      if(window.__neriMintStarted)return;window.__neriMintStarted=true;
      const cfg={config}, deadline=Date.now()+20000;
      const report=(status,extra)=>{{location.href=cfg.callback+'?payload='+encodeURIComponent(JSON.stringify(Object.assign({{status}},extra)));}};
      const wait=ms=>new Promise(resolve=>setTimeout(resolve,ms));
      const get=k=>{{try{{return window.ytcfg?.get?.(k)??window.ytcfg?.data_?.[k]}}catch(_){{return null}}}};
      const find=()=>{{try{{const w=window.top;for(const key of Object.getOwnPropertyNames(w)){{const f=w[key]?.bevasrs?.wpc;if(typeof f==='function')return f;}}}}catch(_){{}}return null;}};
      const parsed=()=>{{try{{return /^(interactive|complete)$/.test(document.readyState)}}catch(_){{return false}}}};
      (async()=>{{
        let missing=0;
        while(Date.now()<deadline){{
          const factory=find();
          if(!factory){{
            missing=parsed()?missing+1:0;
            if(missing>=2)return report('missing');
            await wait(500);continue;
          }}
          missing=0;
          const contexts=get('WEB_PLAYER_CONTEXT_CONFIGS')||{{}};
          const videoBound=Object.values(contexts).some(c=>String(c?.serializedExperimentFlags||'').includes('html5_generate_content_po_token=true'));
          const binding=videoBound?cfg.videoId:cfg.identity;
          if(!binding)return report('unbound');
          try{{
            const client=await factory();const token=String(await client.mws({{c:binding,mc:false,me:false}})||'');
            if(token&&Date.now()<deadline)return report('ok',{{token,videoBound}});
          }}catch(error){{if(!String(error).includes('SDF:notready'))return report('error');}}
          await wait(1000);
        }}
        report('timeout');
      }})().catch(()=>{{try{{report('error')}}catch(_){{}}}});
    }})();"#
    )
}

/// 不等待铸造，只查已缓存且仍可用于该视频的令牌
pub(crate) fn cached_token(
    fingerprint: &str,
    remote_host: &str,
    identity: &str,
    video_id: &str,
) -> Option<String> {
    let tokens = TOKENS.lock().ok()?;
    find_token(
        &tokens,
        &token_key(fingerprint, remote_host, identity),
        video_id,
    )
    .map(|token| token.value.clone())
}

pub(crate) fn invalidate(token: &str) {
    let removed = TOKENS
        .lock()
        .map(|mut tokens| remove_token(&mut tokens, token))
        .unwrap_or(false);
    if removed {
        log::warn!(target: "youtube-po-token", "GVS PO token rejected by googlevideo, dropped from cache");
    }
}

/// 后台铸造令牌供后续播放直接使用。令牌按视频绑定时换一首就要重铸，
/// 为每首歌都在后台打开一次 YouTube 页面不划算，只在会话级令牌时预热；
/// 页面确认铸不出后退避一段时间，避免隐藏页面反复加载拖慢播放；其余失败由 mint 的短退避兜住
pub(crate) fn warm(app: AppHandle, request: PoTokenRequest) {
    let backing_off = WARM_BACKOFF_UNTIL
        .lock()
        .ok()
        .and_then(|until| *until)
        .is_some_and(|until| Instant::now() < until);
    if backing_off
        || LAST_MINT_VIDEO_BOUND.load(Ordering::Acquire)
        || WARMING.swap(true, Ordering::AcqRel)
    {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(neri_platform::api::youtube::BACKGROUND_WARMUP_DELAY).await;
        // 让位给前台登录不算铸不出
        if !foreground_login_active(&app) {
            let minted = mint(
                &app,
                Some(&request.auth),
                &request.fingerprint,
                &request.video_id,
                &request.identity,
                &request.remote_host,
                false,
            )
            .await;
            if minted.is_err_and(MintFailure::reported_by_warm) {
                if let Ok(mut until) = WARM_BACKOFF_UNTIL.lock() {
                    *until = Some(Instant::now() + WARM_FAILURE_BACKOFF);
                }
                // 对齐 Android warmSession 返回 not ready：先问不需要令牌的客户端，别让每首歌都白等
                neri_platform::api::youtube::playback::report_po_token_unavailable(
                    &request.session,
                );
            }
        }
        WARMING.store(false, Ordering::Release);
    });
}

fn foreground_login_active(app: &AppHandle) -> bool {
    app.webview_windows()
        .keys()
        .any(|label| label == "youtube-login" || label.starts_with("youtube-login-"))
}

pub(crate) async fn mint(
    app: &AppHandle,
    auth: Option<&YouTubeAuth>,
    fingerprint: &str,
    video_id: &str,
    identity: &str,
    remote_host: &str,
    force_refresh: bool,
) -> Result<String, MintFailure> {
    let requested_at = Instant::now();
    let key = token_key(fingerprint, remote_host, identity);
    let page_key = page_session_key(fingerprint, remote_host);
    // 查缓存用不着窗口，排在后台预热或别的会话铸造后面会错过快路径（对齐 Android：锁外先查一次）
    if !force_refresh && !foreground_login_active(app) {
        if let Some(token) = TOKENS
            .lock()
            .ok()
            .and_then(|tokens| reusable_token(&tokens, &key, video_id, None))
        {
            return Ok(token);
        }
    }
    let _access = ACCESS.lock().await;
    if foreground_login_active(app) {
        log::info!(target: "youtube-po-token", "mint skipped: waits for foreground login");
        return Err(MintFailure::Yielded);
    }
    if let Ok(mut tokens) = TOKENS.lock() {
        drop_expired(&mut tokens);
        if let Some(token) = reusable_token(
            &tokens,
            &key,
            video_id,
            force_refresh.then_some(requested_at),
        ) {
            return Ok(token);
        }
    }
    if let Some(verdict) = MINT_UNAVAILABLE.lock().ok().and_then(|failure| {
        backed_off_verdict(
            &failure,
            &page_key,
            force_refresh,
            requested_at,
            Instant::now(),
        )
    }) {
        return Err(verdict);
    }
    let mut result = None;
    let mut conclusive = true;
    let mut unbound = false;
    let started = Instant::now();
    // 前台按 Android 顺序回退到 Music 首页，每次尝试均独立持有窗口 guard
    for page_url in [
        "https://www.youtube.com/?themeRefresh=1",
        "https://music.youtube.com/",
    ] {
        match mint_on_page(app, auth, video_id, identity, page_url).await {
            Ok(value) => {
                log::info!(
                    target: "youtube-po-token",
                    "minted page={page_url}, video_bound={}, elapsed_ms={}",
                    value.video_bound,
                    started.elapsed().as_millis(),
                );
                LAST_MINT_VIDEO_BOUND.store(value.video_bound, Ordering::Release);
                result = Some(value);
                break;
            }
            Err(failure) => {
                conclusive &= failure.conclusive;
                unbound |= failure.unbound;
                log::warn!(
                    target: "youtube-po-token",
                    "mint failed page={page_url}, conclusive={}, elapsed_ms={}: {}",
                    failure.conclusive,
                    started.elapsed().as_millis(),
                    failure.error,
                );
            }
        }
    }
    let verdict = if conclusive {
        MintFailure::Unavailable
    } else {
        MintFailure::Inconclusive
    };
    if let Ok(mut failure) = MINT_UNAVAILABLE.lock() {
        settle_backoff(
            &mut failure,
            result.is_some(),
            unbound,
            page_key,
            verdict,
            Instant::now(),
        );
    }
    let Some(result) = result else {
        return Err(verdict);
    };
    if let Ok(mut tokens) = TOKENS.lock() {
        store_token(
            &mut tokens,
            Token {
                key,
                video_id: result.video_bound.then(|| video_id.into()),
                value: result.token.clone(),
                minted_at: Instant::now(),
            },
        );
    }
    Ok(result.token)
}

async fn mint_on_page(
    app: &AppHandle,
    auth: Option<&YouTubeAuth>,
    video_id: &str,
    identity: &str,
    page_url: &str,
) -> Result<MintResult, PageFailure> {
    let nonce = uuid::Uuid::new_v4().to_string();
    let label = format!("youtube-token-{nonce}");
    let script = mint_script(video_id, identity, &nonce);
    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    let sender = Arc::new(Mutex::new(Some(result_tx)));
    let builder_app = app.clone();
    let (created_tx, created_rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let window = WebviewWindowBuilder::new(
            &builder_app,
            &label,
            WebviewUrl::External("about:blank".parse().expect("static URL")),
        )
        .visible(false)
        .skip_taskbar(true)
        .incognito(true)
        .user_agent(neri_platform::api::youtube::client::USER_AGENT)
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .on_navigation(move |url| {
            if let Some(result) = parse_bridge_result(url, &nonce) {
                if let Ok(mut sender) = sender.lock() {
                    if let Some(sender) = sender.take() {
                        let _ = sender.send(result);
                    }
                }
                return false;
            }
            allowed_navigation(url)
        })
        .on_page_load(move |window, payload| {
            if payload.event() == PageLoadEvent::Finished
                && allowed_navigation(payload.url())
                && payload.url().scheme() == "https"
            {
                let _ = window.eval(&script);
            }
        })
        .main_browser_args(&builder_app)
        .build()
        .map(WindowGuard);
        // receiver 超时或取消时仍由 guard 关闭刚创建的窗口
        let _ = created_tx.send(window);
    })
    .map_err(|_| AppError::Api("YouTube token window could not be scheduled".into()))?;
    let guard = tokio::time::timeout(Duration::from_secs(5), created_rx)
        .await
        .map_err(|_| AppError::Api("YouTube token window creation timed out".into()))?
        .map_err(|_| AppError::Api("YouTube token window creation cancelled".into()))?
        .map_err(|_| AppError::Api("YouTube token window unavailable".into()))?;
    // 先拦住会话轮换再注入存档 Cookie；拦不住就不借会话给这个页面
    #[cfg(windows)]
    rotation_guard::install(&guard.0).await?;
    if let Some(auth) = auth {
        for cookie in &auth.cookies {
            let domain = cookie.domain.trim_start_matches('.');
            if !(domain == "youtube.com" || domain.ends_with(".youtube.com"))
                || cookie.name.is_empty()
            {
                continue;
            }
            let cookie = tauri::webview::Cookie::build((cookie.name.clone(), cookie.value.clone()))
                .domain(cookie.domain.clone())
                .path("/")
                .secure(true)
                .http_only(true)
                .build();
            guard.0.set_cookie(cookie).map_err(|_| {
                AppError::Api("YouTube token session cookies could not be initialized".into())
            })?;
        }
    }
    let mut page_url: url::Url = page_url.parse().expect("static URL");
    if let Some(auth_user) = auth.and_then(YouTubeAuth::selected_auth_user) {
        page_url
            .query_pairs_mut()
            .append_pair("authuser", auth_user);
    }
    guard
        .0
        .navigate(page_url)
        .map_err(|_| AppError::Api("YouTube token page unavailable".into()))?;
    let report = match tokio::time::timeout(Duration::from_secs(25), result_rx).await {
        Ok(Ok(result)) => Some(result),
        Ok(Err(_)) => return Err(AppError::Api("YouTube playback token cancelled".into()).into()),
        Err(_) => None,
    };
    page_verdict(report)
}

/// 页面会经 accounts.youtube.com 的 RotateCookiesPage iframe 自己续期会话。macOS/Linux 的子框架导航会走
/// on_navigation 被白名单挡下，Windows 上 wry 只拦主框架导航，iframe 和其中的 RotateCookies 请求都会放行；
/// 这里像 Android interceptYouTubeSessionRotation 一样直接回 204。
/// 跨源 iframe 里的请求只有 ICoreWebView2_22 的过滤器拦得到，旧运行时注册成功也拦不住，按装不上处理，不借会话
#[cfg(windows)]
mod rotation_guard {
    use std::time::Duration;

    use neri_common::error::{AppError, AppResult};
    use neri_platform::api::youtube::host::is_session_rotation_request;
    use tauri::WebviewWindow;
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2Environment, ICoreWebView2_22,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
    };
    use webview2_com::{CoTaskMemPWSTR, WebResourceRequestedEventHandler};
    use windows_core::{w, Interface, PWSTR};

    pub(super) async fn install(window: &WebviewWindow) -> AppResult<()> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        window
            .with_webview(move |webview| {
                // SAFETY: with_webview 的回调在 UI 线程上执行，控制器和环境在窗口存活期间有效
                let registered = unsafe { webview.controller().CoreWebView2() }
                    .and_then(|core| register(&core, webview.environment()));
                let _ = sender.send(registered.map_err(|error| error.to_string()));
            })
            .map_err(|_| AppError::Api("YouTube token window unavailable".into()))?;
        match tokio::time::timeout(Duration::from_secs(5), receiver).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(error))) => {
                log::warn!(target: "youtube-po-token", "could not block session rotation: {error}");
                Err(AppError::Api(
                    "YouTube token window could not block session rotation".into(),
                ))
            }
            _ => Err(AppError::Api(
                "YouTube token window could not block session rotation".into(),
            )),
        }
    }

    /// 只在 UI 线程上调用
    fn register(
        core: &ICoreWebView2,
        environment: ICoreWebView2Environment,
    ) -> windows_core::Result<()> {
        for filter in [
            w!("https://accounts.youtube.com/*"),
            w!("https://accounts.google.com/*"),
        ] {
            // SAFETY: 在 UI 线程上，core 有效。只有新接口覆盖跨源 iframe 与 worker 发出的请求
            unsafe {
                core.cast::<ICoreWebView2_22>()?
                    .AddWebResourceRequestedFilterWithRequestSourceKinds(
                        filter,
                        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                        COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                    )?;
            }
        }
        let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
            let Some(args) = args else {
                return Ok(());
            };
            let mut uri = PWSTR::null();
            // SAFETY: 事件参数在回调期间有效；系统分配的字符串交给 CoTaskMemPWSTR 释放
            let uri = unsafe {
                args.Request()?.Uri(&mut uri)?;
                CoTaskMemPWSTR::from(uri).to_string()
            };
            let rotation = url::Url::parse(&uri).is_ok_and(|url| {
                is_session_rotation_request(url.host_str().unwrap_or_default(), url.path())
            });
            if rotation {
                // SAFETY: 同上
                unsafe {
                    let response = environment.CreateWebResourceResponse(
                        None,
                        204,
                        w!("No Content"),
                        w!(""),
                    )?;
                    args.SetResponse(&response)?;
                }
            }
            Ok(())
        }));
        let mut token = 0i64;
        // SAFETY: 在 UI 线程上；处理器由 WebView2 持有引用，窗口存活期间一直有效
        unsafe { core.add_WebResourceRequested(&handler, &mut token) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_is_limited_and_callback_requires_nonce() {
        for url in [
            "https://www.youtube.com/",
            "https://music.youtube.com/",
            "about:blank",
        ] {
            assert!(allowed_navigation(&url.parse().unwrap()));
        }
        for url in [
            "https://accounts.google.com/",
            "https://accounts.youtube.com/RotateCookiesPage?origin=https://music.youtube.com",
            "https://youtube.com.evil.test/",
            "http://music.youtube.com/",
            "https://www.youtube.com@evil.test/",
            "https://www.youtube.com:8443/",
        ] {
            assert!(!allowed_navigation(&url.parse().unwrap()));
        }
        let mut url = url::Url::parse("https://neriplayer-youtube-bridge.invalid/nonce").unwrap();
        url.query_pairs_mut().append_pair(
            "payload",
            r#"{"status":"ok","token":"test","videoBound":true}"#,
        );
        assert!(parse_bridge_result(&url, "nonce").unwrap().video_bound);
        assert!(parse_bridge_result(&url, "wrong").is_none());
        for invalid in [
            "https://user@neriplayer-youtube-bridge.invalid/nonce?payload=%7B%22status%22:%22ok%22,%22token%22:%22test%22,%22videoBound%22:true%7D",
            "https://neriplayer-youtube-bridge.invalid:8443/nonce?payload=%7B%22status%22:%22ok%22,%22token%22:%22test%22,%22videoBound%22:true%7D",
            "https://neriplayer-youtube-bridge.invalid/nonce?payload=%7B%22status%22:%22ok%22,%22token%22:%22test%22,%22videoBound%22:true%7D&payload=%7B%7D",
        ] {
            assert!(parse_bridge_result(&invalid.parse().unwrap(), "nonce").is_none());
        }
    }

    fn bridge(payload: &str) -> url::Url {
        let mut url = url::Url::parse("https://neriplayer-youtube-bridge.invalid/nonce").unwrap();
        url.query_pairs_mut().append_pair("payload", payload);
        url
    }

    #[test]
    fn bridge_carries_why_the_page_could_not_mint() {
        for (payload, status) in [
            (r#"{"status":"missing"}"#, MintStatus::Missing),
            (r#"{"status":"unbound"}"#, MintStatus::Unbound),
            (r#"{"status":"error"}"#, MintStatus::Error),
            (r#"{"status":"timeout"}"#, MintStatus::Timeout),
        ] {
            assert_eq!(
                parse_bridge_result(&bridge(payload), "nonce")
                    .unwrap()
                    .status,
                status
            );
        }
        // 说铸好了就必须带上合法的令牌；没有结论的旧格式和未知状态都不认
        for invalid in [
            r#"{"status":"ok"}"#,
            r#"{"status":"ok","token":"bad\u0000token"}"#,
            r#"{"token":"test","videoBound":true}"#,
            r#"{"status":"later"}"#,
        ] {
            assert!(
                parse_bridge_result(&bridge(invalid), "nonce").is_none(),
                "{invalid}"
            );
        }
    }

    /// 在 QuickJS 里跑铸造脚本：setTimeout 立即排进微任务，document.readyState 前 loading_reads 次读到 loading
    fn run_mint_script(factory: &str, loading_reads: u32) -> (Option<MintResult>, u32) {
        use rquickjs::{Context, Runtime};
        let runtime = Runtime::new().unwrap();
        let context = Context::full(&runtime).unwrap();
        context.with(|ctx| {
            ctx.eval::<(), _>(format!(
                "globalThis.location={{}};globalThis.window={{}};window.top=window;\
                 globalThis.setTimeout=fn=>Promise.resolve().then(fn);\
                 globalThis.reads=0;globalThis.document={{get readyState(){{return ++globalThis.reads>{loading_reads}?'complete':'loading'}}}};\
                 window.ytcfg={{get:()=>undefined}};{factory}"
            ))
            .unwrap();
            ctx.eval::<(), _>(mint_script("video", "visitor", "nonce")).unwrap();
        });
        while runtime.execute_pending_job().unwrap() {}
        context.with(|ctx| {
            let callback = ctx.eval::<Option<String>, _>("location.href").unwrap();
            let reads = ctx.eval::<u32, _>("globalThis.reads").unwrap();
            (
                callback
                    .and_then(|callback| parse_bridge_result(&callback.parse().unwrap(), "nonce")),
                reads,
            )
        })
    }

    #[test]
    fn token_script_reports_every_way_the_page_can_fail() {
        // 页面解析完仍连续两次找不到 WebPoClient：不再等到 20 秒超时
        let (result, reads) = run_mint_script("", 3);
        assert_eq!(result.unwrap().status, MintStatus::Missing);
        assert_eq!(reads, 5, "还在 loading 时不算找不到");
        let (result, _) = run_mint_script(
            "window.factory={bevasrs:{wpc:async()=>({mws:async()=>{throw new Error('blocked')}})}};",
            0,
        );
        assert_eq!(result.unwrap().status, MintStatus::Error);
        // SDF:notready 由脚本自己退避重试，最后照常铸出
        let (result, _) = run_mint_script(
            "let calls=0;window.factory={bevasrs:{wpc:async()=>({mws:async()=>{if(++calls<3)throw new Error('SDF:notready');return 'late-token'}})}};",
            0,
        );
        let result = result.unwrap();
        assert_eq!(result.status, MintStatus::Ok);
        assert_eq!(result.token, "late-token");
    }

    fn backoff(key: &str, until: Instant, verdict: MintFailure) -> Option<MintBackoff> {
        Some(MintBackoff {
            key: key.to_owned(),
            until,
            verdict,
        })
    }

    #[test]
    fn a_page_that_could_not_mint_is_not_reopened_for_the_same_session_right_away() {
        let now = Instant::now();
        let key = page_session_key("fingerprint", "remote");
        let failure = backoff(&key, now + MINT_FAILURE_BACKOFF, MintFailure::Unavailable);
        assert!(recently_unavailable(&failure, &key, now));
        assert!(!recently_unavailable(
            &failure,
            &page_session_key("other-account", "remote"),
            now
        ));
        assert!(!recently_unavailable(
            &failure,
            &key,
            now + MINT_FAILURE_BACKOFF
        ));
        assert!(!recently_unavailable(&None, &key, now));
        // 强制重铸只认请求发出之后才下的结论
        let requested_at = now;
        assert!(!failed_since(
            &backoff(
                &key,
                now + MINT_FAILURE_BACKOFF - Duration::from_secs(1),
                MintFailure::Unavailable
            ),
            &key,
            requested_at
        ));
        assert!(failed_since(
            &backoff(
                &key,
                now + Duration::from_secs(1) + MINT_FAILURE_BACKOFF,
                MintFailure::Unavailable
            ),
            &key,
            requested_at
        ));
        assert!(!failed_since(
            &backoff(
                &page_session_key("other-account", "remote"),
                now + Duration::from_secs(1) + MINT_FAILURE_BACKOFF,
                MintFailure::Unavailable
            ),
            &key,
            requested_at
        ));
        assert!(!failed_since(&None, &key, requested_at));
    }

    /// 退避期内不开页面，但结论要沿用上次的：页面确认过铸不出的仍报铸不出（开启 tokenless 优先、报 empty），
    /// 上次只是窗口故障的仍算不确定；强制重铸排在那次后面时同样如此
    #[test]
    fn a_backed_off_mint_keeps_the_verdict_of_the_failure_it_waits_on() {
        use neri_platform::api::youtube::host::PoTokenMint;
        let now = Instant::now();
        let key = page_session_key("fingerprint", "remote");
        let failed_later = now + Duration::from_secs(1) + MINT_FAILURE_BACKOFF;
        for (verdict, expected) in [
            (MintFailure::Unavailable, PoTokenMint::Failed),
            (MintFailure::Inconclusive, PoTokenMint::Inconclusive),
        ] {
            let failure = backoff(&key, failed_later, verdict);
            let backed_off = backed_off_verdict(&failure, &key, false, now, now)
                .expect("the session is still backing off");
            assert_eq!(backed_off.into_mint(), expected);
            let queued = backed_off_verdict(&failure, &key, true, now, now)
                .expect("the forced mint waited on this failure");
            assert_eq!(queued.into_mint(), expected);
            assert_eq!(
                backed_off_verdict(&failure, &key, false, now, failed_later),
                None
            );
            assert_eq!(
                backed_off_verdict(&failure, &key, true, now + Duration::from_secs(2), now),
                None
            );
            assert_eq!(
                backed_off_verdict(
                    &failure,
                    &page_session_key("other-account", "remote"),
                    false,
                    now,
                    now
                ),
                None
            );
        }
        assert_eq!(backed_off_verdict(&None, &key, false, now, now), None);
    }

    #[tokio::test]
    async fn cancelled_window_creation_closes_before_and_after_channel_send() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct FakeWindow(Arc<AtomicUsize>);
        impl CloseWindow for FakeWindow {
            fn close_window(&self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        for before_send in [true, false] {
            let closed = Arc::new(AtomicUsize::new(0));
            let (sender, receiver) = tokio::sync::oneshot::channel();
            let guard = WindowGuard(FakeWindow(closed.clone()));
            if before_send {
                drop(receiver);
                drop(sender.send(Ok::<_, ()>(guard)));
            } else {
                sender.send(Ok::<_, ()>(guard)).ok().unwrap();
                drop(receiver);
            }
            assert_eq!(closed.load(Ordering::SeqCst), 1);
        }
    }

    #[test]
    fn token_script_binds_the_request_identity_and_escapes_external_input() {
        use rquickjs::{Context, Runtime};
        for (identity, video_bound, expected) in [
            ("bootstrap-visitor", false, Some("bootstrap-visitor")),
            ("account||session", false, Some("account||session")),
            ("", true, Some("video');globalThis.injected=true;//")),
            // 没有身份时不拿页面的值兜底，回报铸不出，交给其它客户端
            ("", false, None),
        ] {
            let runtime = Runtime::new().unwrap();
            let context = Context::full(&runtime).unwrap();
            context.with(|ctx| {
                // 页面自己的 visitor 与游客态 DATASYNC_ID 都不能被拿去绑定
                let config = serde_json::json!({
                    "VISITOR_DATA": "page-visitor",
                    "DATASYNC_ID": "Vpage-visitor||",
                    "WEB_PLAYER_CONTEXT_CONFIGS": {"main": {"serializedExperimentFlags": if video_bound {"html5_generate_content_po_token=true"} else {""}}}
                });
                ctx.eval::<(), _>(format!("globalThis.location={{}};globalThis.window={{}};window.top=window;window.ytcfg={{get:key=>({config})[key]}};window.factory={{bevasrs:{{wpc:async()=>({{mws:async options=>{{globalThis.binding=options.c;return 'local-fixture-token'}}}})}}}};")).unwrap();
                ctx.eval::<(), _>(mint_script("video');globalThis.injected=true;//", identity, "nonce")).unwrap();
            });
            while runtime.execute_pending_job().unwrap() {}
            context.with(|ctx| {
                assert_eq!(
                    ctx.eval::<Option<String>, _>("globalThis.binding")
                        .unwrap()
                        .as_deref(),
                    expected
                );
                assert_eq!(
                    ctx.eval::<String, _>("typeof globalThis.injected").unwrap(),
                    "undefined"
                );
                let callback = ctx.eval::<String, _>("location.href").unwrap();
                let result = parse_bridge_result(&callback.parse().unwrap(), "nonce").unwrap();
                match expected {
                    Some(_) => {
                        assert_eq!(result.status, MintStatus::Ok);
                        assert_eq!(result.token, "local-fixture-token");
                    }
                    None => assert_eq!(result.status, MintStatus::Unbound),
                }
            });
        }
    }

    fn token(key: &str, video_id: Option<&str>, value: &str) -> Token {
        Token {
            key: key.into(),
            video_id: video_id.map(String::from),
            value: value.into(),
            minted_at: Instant::now(),
        }
    }

    #[test]
    fn forced_remint_replaces_the_session_token_instead_of_hiding_behind_it() {
        let key = token_key("fingerprint", "remote", "visitor");
        let mut tokens = VecDeque::new();
        store_token(&mut tokens, token(&key, None, "old"));
        store_token(&mut tokens, token(&key, Some("video-a"), "bound-a"));
        store_token(&mut tokens, token(&key, Some("video-b"), "bound-b"));
        // 强制重铸还没铸好（或随解析结束没铸成）时，旧令牌照常可用
        assert_eq!(find_token(&tokens, &key, "video-c").unwrap().value, "old");
        assert_eq!(
            find_token(&tokens, &key, "video-b").unwrap().value,
            "bound-b"
        );
        store_token(&mut tokens, token(&key, None, "new"));
        store_token(&mut tokens, token(&key, None, "newer"));
        assert_eq!(find_token(&tokens, &key, "video-c").unwrap().value, "newer");
        assert_eq!(
            tokens
                .iter()
                .filter(|token| token.video_id.is_none())
                .count(),
            1
        );
    }

    #[test]
    fn a_forced_remint_reuses_only_a_token_minted_after_it_was_requested() {
        let key = token_key("fingerprint", "remote", "visitor");
        let mut tokens = VecDeque::new();
        store_token(&mut tokens, token(&key, None, "before"));
        let requested_at = Instant::now();
        assert_eq!(
            reusable_token(&tokens, &key, "video", None).as_deref(),
            Some("before")
        );
        assert!(reusable_token(&tokens, &key, "video", Some(requested_at)).is_none());
        // 排在同一会话前一次铸造后面：那次在这次请求之后铸好，直接拿来用
        let mut queued = token(&key, None, "after");
        queued.minted_at = requested_at + Duration::from_millis(1);
        store_token(&mut tokens, queued);
        assert_eq!(
            reusable_token(&tokens, &key, "video", Some(requested_at)).as_deref(),
            Some("after")
        );
        assert!(reusable_token(
            &tokens,
            &token_key("fingerprint", "remote", "other-visitor"),
            "video",
            Some(requested_at)
        )
        .is_none());
    }

    #[test]
    fn only_a_page_that_concluded_it_cannot_mint_is_reported_by_the_warm_up() {
        for status in [MintStatus::Missing, MintStatus::Error, MintStatus::Timeout] {
            assert!(status.is_conclusive_failure(), "{status:?}");
        }
        for status in [MintStatus::Unbound, MintStatus::Ok] {
            assert!(!status.is_conclusive_failure(), "{status:?}");
        }
        assert!(MintFailure::Unavailable.reported_by_warm());
        // 让位给前台登录、窗口建不起来都说明不了会话铸不出，不能开启半小时 tokenless 优先
        assert!(!MintFailure::Yielded.reported_by_warm());
        assert!(!MintFailure::Inconclusive.reported_by_warm());
        // 解析侧同样只把 Unavailable 当成铸不出，窗口故障原样交回去
        use neri_platform::api::youtube::host::PoTokenMint;
        assert_eq!(MintFailure::Unavailable.into_mint(), PoTokenMint::Failed);
        assert_eq!(MintFailure::Yielded.into_mint(), PoTokenMint::Yielded);
        assert_eq!(
            MintFailure::Inconclusive.into_mint(),
            PoTokenMint::Inconclusive
        );
        let window_failure: PageFailure =
            AppError::Api("YouTube token window unavailable".into()).into();
        assert!(!window_failure.conclusive);
    }

    #[test]
    fn token_lookup_requires_the_same_request_identity() {
        let mut tokens = VecDeque::new();
        store_token(
            &mut tokens,
            token(&token_key("fingerprint", "remote", "visitor-a"), None, "a"),
        );
        assert!(find_token(
            &tokens,
            &token_key("fingerprint", "remote", "visitor-b"),
            "video"
        )
        .is_none());
        assert_eq!(
            find_token(
                &tokens,
                &token_key("fingerprint", "remote", "visitor-a"),
                "video"
            )
            .unwrap()
            .value,
            "a"
        );
    }

    #[test]
    fn rejected_token_is_dropped_from_every_slot() {
        let key = token_key("fingerprint", "remote", "visitor");
        let mut tokens = VecDeque::new();
        store_token(&mut tokens, token(&key, None, "rejected"));
        store_token(&mut tokens, token(&key, Some("video"), "rejected"));
        store_token(&mut tokens, token(&key, Some("other"), "kept"));
        assert!(!remove_token(&mut tokens, ""));
        assert!(remove_token(&mut tokens, "rejected"));
        assert!(!remove_token(&mut tokens, "rejected"));
        assert!(find_token(&tokens, &key, "video").is_none());
        assert_eq!(find_token(&tokens, &key, "other").unwrap().value, "kept");
    }

    #[test]
    fn minting_for_one_identity_keeps_the_valid_tokens_of_others() {
        let mut tokens = VecDeque::new();
        let key_a = token_key("fingerprint", "remote", "visitor-a");
        let key_b = token_key("fingerprint", "remote", "visitor-b");
        store_token(&mut tokens, token(&key_a, None, "a"));
        if let Some(expired_at) = Instant::now().checked_sub(TOKEN_TTL + Duration::from_secs(1)) {
            let mut expired = token(&key_b, Some("video"), "expired");
            expired.minted_at = expired_at;
            store_token(&mut tokens, expired);
        }
        // 身份 B 开始铸造：只清过期的，A 的令牌留着，B 铸失败了 A 下次也不必重开页面
        drop_expired(&mut tokens);
        assert_eq!(tokens.len(), 1);
        assert_eq!(find_token(&tokens, &key_a, "video").unwrap().value, "a");
    }

    #[test]
    fn a_page_that_never_reported_is_not_a_conclusive_failure() {
        let Err(failure) = page_verdict(None) else {
            panic!("a page without a report minted a token");
        };
        assert!(!failure.conclusive);
        assert!(!failure.unbound);
        let report = |status| MintResult {
            status,
            token: String::new(),
            video_bound: false,
        };
        // 页面明确回报缺 WebPoClient 的仍按铸不出处理
        let Err(missing) = page_verdict(Some(report(MintStatus::Missing))) else {
            panic!("missing was accepted");
        };
        assert!(missing.conclusive);
        let Err(unbound) = page_verdict(Some(report(MintStatus::Unbound))) else {
            panic!("unbound was accepted");
        };
        assert!(!unbound.conclusive);
        assert!(unbound.unbound);
        let minted = MintResult {
            status: MintStatus::Ok,
            token: "token".into(),
            video_bound: true,
        };
        let Ok(minted) = page_verdict(Some(minted)) else {
            panic!("a minted token was rejected");
        };
        assert_eq!(minted.token, "token");
    }

    #[test]
    fn a_request_without_a_binding_identity_does_not_back_off_the_session() {
        let now = Instant::now();
        let mut failure = None;
        // 游客 bootstrap 缺 visitor_data：补齐后的下一次请求要照常开页面
        settle_backoff(
            &mut failure,
            false,
            true,
            "remote|fp".into(),
            MintFailure::Inconclusive,
            now,
        );
        assert!(failure.is_none());
        assert!(backed_off_verdict(&failure, "remote|fp", false, now, now).is_none());
        settle_backoff(
            &mut failure,
            false,
            false,
            "remote|fp".into(),
            MintFailure::Unavailable,
            now,
        );
        assert_eq!(
            backed_off_verdict(&failure, "remote|fp", false, now, now),
            Some(MintFailure::Unavailable)
        );
        // 只差身份的请求不会抹掉页面确认铸不出的结论
        settle_backoff(
            &mut failure,
            false,
            true,
            "remote|fp".into(),
            MintFailure::Inconclusive,
            now,
        );
        assert_eq!(
            backed_off_verdict(&failure, "remote|fp", false, now, now),
            Some(MintFailure::Unavailable)
        );
        settle_backoff(
            &mut failure,
            true,
            false,
            "remote|fp".into(),
            MintFailure::Inconclusive,
            now,
        );
        assert!(failure.is_none());
    }
}
