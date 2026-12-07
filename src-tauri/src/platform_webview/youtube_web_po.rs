use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use tauri::{
    webview::PageLoadEvent, AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

use crate::webview_args::MainBrowserArgs;
use neri_common::error::{AppError, AppResult};
use neri_platform::auth::state::YouTubeAuth;

const TOKEN_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const BRIDGE_HOST: &str = "neriplayer-youtube-bridge.invalid";
static ACCESS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static TOKENS: LazyLock<Mutex<VecDeque<Token>>> = LazyLock::new(|| Mutex::new(VecDeque::new()));
static LAST_MINT_VIDEO_BOUND: AtomicBool = AtomicBool::new(false);
static WARMING: AtomicBool = AtomicBool::new(false);
static WARM_BACKOFF_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);
const WARM_FAILURE_BACKOFF: Duration = Duration::from_secs(30 * 60);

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

/// 强制重铸的令牌会随解析结束被取消，等它铸好再替换就晚了，开始铸造时就丢掉旧的
fn discard_tokens(tokens: &mut VecDeque<Token>, key: &str, video_id: &str) {
    tokens.retain(|token| {
        token.key != key || token.video_id.as_deref().is_some_and(|id| id != video_id)
    });
}

fn remove_token(tokens: &mut VecDeque<Token>, value: &str) -> bool {
    let before = tokens.len();
    if !value.is_empty() {
        tokens.retain(|token| token.value != value);
    }
    tokens.len() != before
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MintResult {
    token: String,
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
    if result.token.is_empty()
        || result.token.len() > 8192
        || result.token.chars().any(char::is_control)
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
    // 不按 videoId 绑定时用 /player 请求的身份，不读页面 ytcfg：页面 Cookie 不一定和 bootstrap 同步
    format!(
        r#"(async()=>{{
      if(window.__neriMintStarted)return;window.__neriMintStarted=true;
      const cfg={config}, deadline=Date.now()+20000;
      const wait=ms=>new Promise(resolve=>setTimeout(resolve,ms));
      const get=k=>{{try{{return window.ytcfg?.get?.(k)??window.ytcfg?.data_?.[k]}}catch(_){{return null}}}};
      const find=()=>{{try{{const w=window.top;for(const key of Object.getOwnPropertyNames(w)){{const f=w[key]?.bevasrs?.wpc;if(typeof f==='function')return f;}}}}catch(_){{}}return null;}};
      while(Date.now()<deadline){{
        const factory=find();
        if(!factory){{await wait(500);continue;}}
        const contexts=get('WEB_PLAYER_CONTEXT_CONFIGS')||{{}};
        const videoBound=Object.values(contexts).some(c=>String(c?.serializedExperimentFlags||'').includes('html5_generate_content_po_token=true'));
        const binding=videoBound?cfg.videoId:cfg.identity;
        if(!binding)return;
        try{{
          const client=await factory();const token=String(await client.mws({{c:binding,mc:false,me:false}})||'');
          if(token&&Date.now()<deadline){{location.href=cfg.callback+'?payload='+encodeURIComponent(JSON.stringify({{token,videoBound}}));return;}}
        }}catch(error){{if(!String(error).includes('SDF:notready'))return;}}
        await wait(1000);
      }}
    }})().catch(()=>{{}});"#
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

pub(crate) fn discard_for_refresh(
    fingerprint: &str,
    remote_host: &str,
    identity: &str,
    video_id: &str,
) {
    if let Ok(mut tokens) = TOKENS.lock() {
        discard_tokens(
            &mut tokens,
            &token_key(fingerprint, remote_host, identity),
            video_id,
        );
    }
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
/// 铸造失败后退避一段时间，避免隐藏页面反复加载拖慢播放
pub(crate) fn warm(
    app: AppHandle,
    auth: YouTubeAuth,
    video_id: String,
    identity: String,
    remote_host: String,
) {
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
        let fingerprint = neri_platform::api::youtube::bootstrap::auth_fingerprint(Some(&auth));
        let minted = mint(
            &app,
            Some(&auth),
            &fingerprint,
            &video_id,
            &identity,
            &remote_host,
            false,
        )
        .await;
        if minted.is_err() {
            if let Ok(mut until) = WARM_BACKOFF_UNTIL.lock() {
                *until = Some(Instant::now() + WARM_FAILURE_BACKOFF);
            }
        }
        WARMING.store(false, Ordering::Release);
    });
}

pub(crate) async fn mint(
    app: &AppHandle,
    auth: Option<&YouTubeAuth>,
    fingerprint: &str,
    video_id: &str,
    identity: &str,
    remote_host: &str,
    force_refresh: bool,
) -> AppResult<String> {
    let _access = ACCESS.lock().await;
    if app
        .webview_windows()
        .keys()
        .any(|label| label == "youtube-login" || label.starts_with("youtube-login-"))
    {
        return Err(AppError::Api(
            "YouTube playback token waits for foreground login".into(),
        ));
    }
    let key = token_key(fingerprint, remote_host, identity);
    if let Ok(mut tokens) = TOKENS.lock() {
        tokens.retain(|token| token.minted_at.elapsed() < TOKEN_TTL && token.key == key);
        if !force_refresh {
            if let Some(token) = find_token(&tokens, &key, video_id) {
                return Ok(token.value.clone());
            }
        }
    }
    let mut result = None;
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
            Err(error) => log::warn!(
                target: "youtube-po-token",
                "mint failed page={page_url}, elapsed_ms={}: {error}",
                started.elapsed().as_millis(),
            ),
        }
    }
    let result =
        result.ok_or_else(|| AppError::Api("YouTube playback token pages unavailable".into()))?;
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
) -> AppResult<MintResult> {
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
    let result = tokio::time::timeout(Duration::from_secs(25), result_rx)
        .await
        .map_err(|_| AppError::Api("YouTube playback token timed out".into()))?
        .map_err(|_| AppError::Api("YouTube playback token cancelled".into()))?;
    Ok(result)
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
            "https://youtube.com.evil.test/",
            "http://music.youtube.com/",
            "https://www.youtube.com@evil.test/",
            "https://www.youtube.com:8443/",
        ] {
            assert!(!allowed_navigation(&url.parse().unwrap()));
        }
        let mut url = url::Url::parse("https://neriplayer-youtube-bridge.invalid/nonce").unwrap();
        url.query_pairs_mut()
            .append_pair("payload", r#"{"token":"test","videoBound":true}"#);
        assert!(parse_bridge_result(&url, "nonce").unwrap().video_bound);
        assert!(parse_bridge_result(&url, "wrong").is_none());
        for invalid in [
            "https://user@neriplayer-youtube-bridge.invalid/nonce?payload=%7B%22token%22:%22test%22,%22videoBound%22:true%7D",
            "https://neriplayer-youtube-bridge.invalid:8443/nonce?payload=%7B%22token%22:%22test%22,%22videoBound%22:true%7D",
            "https://neriplayer-youtube-bridge.invalid/nonce?payload=%7B%22token%22:%22test%22,%22videoBound%22:true%7D&payload=%7B%7D",
        ] {
            assert!(parse_bridge_result(&invalid.parse().unwrap(), "nonce").is_none());
        }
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
            // 没有身份时不拿页面的值兜底，铸不出就交给其它客户端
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
                let callback = ctx.eval::<Option<String>, _>("location.href").unwrap();
                assert_eq!(
                    callback.map(|callback| parse_bridge_result(
                        &callback.parse().unwrap(),
                        "nonce"
                    )
                    .unwrap()
                    .token),
                    expected.map(|_| "local-fixture-token".to_string())
                );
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
        // 强制重铸开始时就丢掉这份会话的旧令牌，别的歌绑定的令牌不受影响
        discard_tokens(&mut tokens, &key, "video-a");
        assert!(find_token(&tokens, &key, "video-c").is_none());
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
}
