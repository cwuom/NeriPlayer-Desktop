// YouTube Music InnerTube API 客户端
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use parking_lot::Mutex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::transport::FallbackHttp;
use crate::auth::state::YouTubeAuth;
use neri_common::error::{AppError, AppResult};

pub use super::account::YouTubeAccountProfile;
pub use super::artist::YtFollowedArtist;
pub use super::search::{
    SearchCollectionKind, SearchCursor, SearchPage, YtCollectionResult, YtCreatorResult,
};

const INNERTUBE_URL: &str = "https://music.youtube.com/youtubei/v1";
pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/146.0.0.0 Safari/537.36";

// 默认 API key（可能随时变化，需要从页面 bootstrap 获取）
const DEFAULT_API_KEY: &str = "AIzaSyC9XL3ZjWddXya6X74dJoCTL-WEYFDNX30";
const DEFAULT_CLIENT_VERSION: &str = "1.20260403.09.00";

/// 每组 locale 最多请求两次（对齐 Android YOUTUBE_MUSIC_MAX_REQUEST_ATTEMPTS）
const MAX_REQUEST_ATTEMPTS: usize = 2;

type AuthRenewal = Arc<
    dyn Fn(YouTubeAuth) -> Pin<Box<dyn Future<Output = Option<YouTubeAuth>> + Send>> + Send + Sync,
>;

pub struct YouTubeClient {
    http: FallbackHttp,
    /// 游客请求专用通道：不挂共享登录 Jar，换号或登出前发出的响应晚到时写回 Jar 的登录 Cookie 不会被游客请求带出去
    guest_http: Option<FallbackHttp>,
    api_key: Mutex<String>,
    client_version: Mutex<String>,
    auth_renewal: Option<AuthRenewal>,
}

/// InnerTube 请求实际使用的语言和地区；续页沿用首屏那组，换了 locale 的 continuation 不保证可用
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestLocale {
    pub hl: String,
    pub gl: String,
}

impl RequestLocale {
    pub fn preferred() -> Self {
        let (hl, gl) = super::innertube_locale();
        Self { hl, gl }
    }

    /// 续页时前端交回的 locale 只接受语言代码形状的值
    pub fn is_valid(&self) -> bool {
        let valid = |value: &str| {
            !value.is_empty()
                && value.len() <= 16
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        };
        valid(&self.hl) && valid(&self.gl)
    }
}

/// 响应里轮换出的新会话及其对照基准。续期把存档里的新会话交给了重试时，基准是那份会话，
/// 不是请求前的快照；命令层按基准核对存档，只落基准之后真正变化的 Cookie
#[derive(Debug, Clone)]
pub struct YouTubeSessionUpdate {
    pub base: YouTubeAuth,
    pub updated: YouTubeAuth,
}

/// 认证请求的结果：响应、实际使用的 locale，以及续期或回收 Set-Cookie 后的新登录态
pub struct InnertubeReply {
    pub data: Value,
    pub locale: RequestLocale,
    pub updated_auth: Option<YouTubeAuth>,
    /// 续期交回的存档会话（最后一次），后续变化以它为基准
    renewed_auth: Option<YouTubeAuth>,
    /// 这次交换已经强制续期过（或不允许续期），空目录恢复不能再续一次
    renewal_spent: bool,
    /// 最后一次请求所用 bootstrap 页面是否确认了登录
    bootstrap_confirms_login: bool,
    /// 每组 locale 都只回了空壳（HTTP 成功但没有 contents）时的原错误，data 此时为空对象
    empty_shell: Option<AppError>,
}

impl InnertubeReply {
    /// sent 是调用方交进来的会话快照
    fn session_update(&self, sent: &YouTubeAuth) -> Option<YouTubeSessionUpdate> {
        self.updated_auth
            .clone()
            .map(|updated| YouTubeSessionUpdate {
                base: self.renewed_auth.clone().unwrap_or_else(|| sent.clone()),
                updated,
            })
    }

    /// 空壳只留给目录首屏判断要不要续期，其余调用方照旧当作失败
    fn reject_empty_shell(mut self) -> AppResult<Self> {
        match self.empty_shell.take() {
            Some(error) => Err(error),
            None => Ok(self),
        }
    }
}

/// 跨请求跟踪会话：后续请求用 YouTube 刚下发的 Cookie，结束时把轮换结果交给调用方写回存档
pub(super) struct PagedSession {
    pub(super) auth: YouTubeAuth,
    /// 最近一次存档里的会话：请求前的快照，或中途续期交回的那份
    base: YouTubeAuth,
    changed: bool,
}

impl PagedSession {
    pub(super) fn new(auth: &YouTubeAuth) -> Self {
        Self {
            auth: auth.clone(),
            base: auth.clone(),
            changed: false,
        }
    }

    pub(super) fn adopt(&mut self, reply: &InnertubeReply) {
        if let Some(renewed) = &reply.renewed_auth {
            self.base = renewed.clone();
        }
        if let Some(updated) = &reply.updated_auth {
            self.auth = updated.clone();
            self.changed = true;
        }
    }

    pub(super) fn into_update(self) -> Option<YouTubeSessionUpdate> {
        self.changed.then_some(YouTubeSessionUpdate {
            base: self.base,
            updated: self.auth,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YtSearchResult {
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub thumbnail_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct YtAudioStream {
    pub url: String,
    pub bitrate: u64,
    pub mime_type: String,
    pub content_length: u64,
    #[serde(default)]
    pub stream_type: YtStreamType,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum YtStreamType {
    #[default]
    Direct,
    Hls,
}

fn is_lyrics_browse_id(browse_id: &str) -> bool {
    browse_id.starts_with("MPLYt")
}

fn parse_description_lyrics(root: &Value) -> Option<String> {
    root["contents"]["sectionListRenderer"]["contents"]
        .as_array()?
        .iter()
        .find_map(|section| {
            let description = &section["musicDescriptionShelfRenderer"]["description"];
            let value = description["runs"]
                .as_array()
                .map(|runs| {
                    runs.iter()
                        .filter_map(|run| run["text"].as_str())
                        .collect::<String>()
                })
                .unwrap_or_else(|| {
                    description["simpleText"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned()
                });
            let value = value.trim();
            (!value.is_empty()).then(|| value.to_owned())
        })
}

impl YouTubeClient {
    pub fn new(http: &Client) -> Self {
        Self::with_transport(FallbackHttp::new(http, "youtube"))
    }

    pub fn with_transport(http: FallbackHttp) -> Self {
        Self {
            http,
            guest_http: None,
            api_key: Mutex::new(DEFAULT_API_KEY.to_string()),
            client_version: Mutex::new(DEFAULT_CLIENT_VERSION.to_string()),
            auth_renewal: None,
        }
    }

    /// 游客 bootstrap 和游客请求改走这条不挂登录 Jar 的通道
    pub fn with_guest_transport(mut self, http: FallbackHttp) -> Self {
        self.guest_http = Some(http);
        self
    }

    fn guest_transport(&self) -> &FallbackHttp {
        self.guest_http.as_ref().unwrap_or(&self.http)
    }

    /// 认证请求遇到 401 或已登出时调用：由命令层强制续期，交回同一账号的最新登录态
    /// （对齐 Android YouTubeMusicClient 持有的 refreshIfNeeded(force = true)）
    pub fn with_auth_renewal<F, Fut>(mut self, renew: F) -> Self
    where
        F: Fn(YouTubeAuth) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Option<YouTubeAuth>> + Send + 'static,
    {
        self.auth_renewal = Some(Arc::new(move |auth| Box::pin(renew(auth))));
        self
    }

    /// 续期后换上最新登录态；没有续期回调或会话没变时返回 false
    async fn renew_auth(&self, auth: &mut YouTubeAuth) -> bool {
        let Some(renewal) = self.auth_renewal.as_ref() else {
            return false;
        };
        let Some(latest) = renewal(auth.clone()).await else {
            return false;
        };
        if !super::session::youtube_auth_changed(auth, &latest) {
            return false;
        }
        *auth = latest;
        true
    }

    /// 底层传输通道，供本模块内的自由函数复用同一套代理兜底
    pub fn transport(&self) -> &FallbackHttp {
        &self.http
    }

    /// 构建 InnerTube context
    fn build_context(&self) -> Value {
        self.build_context_for(&RequestLocale::preferred())
    }

    fn build_context_for(&self, locale: &RequestLocale) -> Value {
        let version = self.client_version.lock().clone();
        json!({
            "client": {
                "clientName": "WEB_REMIX",
                "clientVersion": version,
                "hl": locale.hl,
                "gl": locale.gl,
                "platform": "DESKTOP",
                "userAgent": USER_AGENT,
                "utcOffsetMinutes": super::content::utc_offset_minutes()
            },
            "user": { "lockedSafetyMode": false }
        })
    }

    /// InnerTube POST 请求
    pub(super) async fn innertube_post(&self, endpoint: &str, body: &Value) -> AppResult<Value> {
        self.innertube_post_in(endpoint, body, None, false)
            .await
            .map(|(data, _)| data)
    }

    /// 匿名 InnerTube POST：失败换新 bootstrap 重试，空壳换兜底 locale；续页传入首屏用的 locale
    pub(super) async fn innertube_post_in(
        &self,
        endpoint: &str,
        body: &Value,
        locale: Option<&RequestLocale>,
        expect_search_shelf: bool,
    ) -> AppResult<(Value, RequestLocale)> {
        let preferred = locale.cloned().unwrap_or_else(RequestLocale::preferred);
        let mut exchange = AnonymousExchange {
            client: self,
            endpoint,
            bootstrap: None,
        };
        exchange_with_retry(&mut exchange, body, &preferred, expect_search_shelf).await
    }

    /// 搜索音乐
    pub async fn search(&self, query: &str) -> AppResult<Value> {
        let body = json!({
            "context": self.build_context(),
            "query": query,
            "params": "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D"
        });

        self.innertube_post_in("search", &body, None, true)
            .await
            .map(|(data, _)| data)
    }

    pub async fn search_tracks(&self, query: &str) -> AppResult<Vec<YtSearchResult>> {
        super::search::search_tracks(self, query).await
    }

    /// 探索页歌曲/视频搜索的一页：songs / videos 各走 Android 同一组筛选参数，续页传回上一页的游标
    pub async fn search_tracks_page(
        &self,
        query: &str,
        videos: bool,
        cursor: Option<&SearchCursor>,
    ) -> AppResult<SearchPage<YtSearchResult>> {
        super::search::search_tracks_page(self, query, videos, cursor).await
    }

    pub async fn search_creators(&self, query: &str) -> AppResult<Vec<YtCreatorResult>> {
        super::search::search_creators(self, query).await
    }

    pub async fn search_creators_page(
        &self,
        query: &str,
        cursor: Option<&SearchCursor>,
    ) -> AppResult<SearchPage<YtCreatorResult>> {
        super::search::search_creators_page(self, query, cursor).await
    }

    /// 专辑、精选歌单、社区歌单搜索的一页（对齐 Android searchCollectionsPage）
    pub async fn search_collections_page(
        &self,
        query: &str,
        kind: SearchCollectionKind,
        cursor: Option<&SearchCursor>,
    ) -> AppResult<SearchPage<YtCollectionResult>> {
        super::search::search_collections_page(self, query, kind, cursor).await
    }

    /// 获取音频流 (兼容入口: 委托 playback; 无 auth 时仅 guest 路径)
    /// 正式播放请走 commands 注入 YouTubeAuth, 以便 Premium 生效
    pub async fn get_streams(&self, video_id: &str) -> AppResult<Vec<YtAudioStream>> {
        let _ = self;
        super::playback::resolve_audio_streams(video_id, None).await
    }

    /// 获取歌词（通过 next endpoint）
    pub async fn get_lyrics(&self, video_id: &str) -> AppResult<Option<String>> {
        let body = json!({
            "context": self.build_context(),
            "videoId": video_id,
            "isAudioOnly": true
        });

        let resp = self.innertube_post("next", &body).await?;

        // 歌词在 tabs 中
        let tabs = resp["contents"]["singleColumnMusicWatchNextResultsRenderer"]["tabbedRenderer"]
            ["watchNextTabbedResultsRenderer"]["tabs"]
            .as_array();

        if let Some(tabs) = tabs {
            for tab in tabs {
                let endpoint = &tab["tabRenderer"]["endpoint"];
                if let Some(browse_id) = endpoint["browseEndpoint"]["browseId"].as_str() {
                    if is_lyrics_browse_id(browse_id) {
                        // 获取歌词内容
                        let lyrics_body = json!({
                            "context": self.build_context(),
                            "browseId": browse_id
                        });
                        let lyrics_resp = self.innertube_post("browse", &lyrics_body).await?;
                        return Ok(parse_description_lyrics(&lyrics_resp));
                    }
                }
            }
        }

        Ok(None)
    }

    /// 曲目所属专辑（#118）：读 next 接口里这首歌的署名行和菜单；游客请求即可，不带账号
    pub async fn get_track_album(
        &self,
        video_id: &str,
    ) -> AppResult<Option<super::playlist::TrackAlbum>> {
        let body = json!({
            "context": self.build_context(),
            "videoId": video_id,
            "isAudioOnly": true
        });
        let resp = self.innertube_post("next", &body).await?;
        Ok(super::playlist::track_album_from_watch(&resp, video_id))
    }

    // 需要登录的 API
    /// 认证版 InnerTube POST: 使用完整 SAPISID*HASH (对齐 Android buildYouTubeInnertubeRequestHeaders)
    async fn innertube_post_auth(
        &self,
        endpoint: &str,
        body: &Value,
        auth: &crate::auth::state::YouTubeAuth,
    ) -> AppResult<Value> {
        self.innertube_post_auth_in(endpoint, body, auth, None)
            .await
            .map(|reply| reply.data)
    }

    /// 构建 Cookie 头字符串
    /// 只取 music.youtube.com 能用的那一份 Cookie
    ///
    /// 不做域过滤会把 google.com / accounts.google.com 的同名 cookie 一起塞进来，
    /// 而 HSID / SSID 这些在两个域下的值并不相同。Cookie 头里出现重名时服务端
    /// 只认一个，取到 google 那份就等于会话无效 —— 表现是 InnerTube 返回一张
    /// 「请登录」提示页（messageRenderer），而不是报错，于是界面只剩空列表。
    fn music_cookies(
        auth: &crate::auth::state::YouTubeAuth,
    ) -> std::collections::BTreeMap<String, String> {
        super::account::select_cookie_values(&auth.cookies, super::account::MUSIC_HOST)
    }

    pub(super) fn has_music_login(auth: &crate::auth::state::YouTubeAuth) -> bool {
        // 登录状态允许仅有 WWW 会话，Music 浏览只使用该域实际发送的 SAPISID 家族
        let cookies = Self::music_cookies(auth);
        ["SAPISID", "__Secure-1PAPISID", "__Secure-3PAPISID"]
            .into_iter()
            .any(|name| cookies.get(name).is_some_and(|value| !value.is_empty()))
    }

    fn authorization_header(
        auth: &crate::auth::state::YouTubeAuth,
        user_session_id: &str,
    ) -> AppResult<String> {
        // 与 Cookie 头同源：跨域混用会让签名和实际发送的会话对不上
        let cookies = Self::music_cookies(auth);
        crate::auth::youtube_hash::build_youtube_authorization(
            cookies.get("SAPISID").map(String::as_str),
            cookies.get("__Secure-1PAPISID").map(String::as_str),
            cookies.get("__Secure-3PAPISID").map(String::as_str),
            cookies.get("APISID").map(String::as_str),
            "https://music.youtube.com",
            user_session_id,
        )
        .ok_or_else(|| AppError::Api("No SAPISID for YouTube auth".into()))
    }

    /// 获取当前 YouTube Music 账号资料
    pub async fn get_account_profile(
        &self,
        auth: &crate::auth::state::YouTubeAuth,
    ) -> AppResult<super::account::YouTubeAccountProfileResult> {
        super::account::get_account_profile(&self.http, auth).await
    }

    /// YouTube Music 首页信息流（需登录）
    pub async fn get_home_feed(&self, auth: &crate::auth::state::YouTubeAuth) -> AppResult<Value> {
        let body = json!({
            "context": self.build_context(),
            "browseId": "FEmusic_home"
        });
        self.innertube_post_auth("browse", &body, auth).await
    }

    /// 首页信息流的一页：有 Music 会话走认证请求，没有就用游客 bootstrap（对齐 Android getHomeFeedPage）。
    /// 续页同样带会话，个性化首页的 continuation 离开原会话不保证可用；续页沿用首屏实际用的 locale。
    /// 第三项是 YouTube 在响应里轮换出的新会话，调用方要写回存档，否则续页还会带旧 Cookie
    pub async fn get_home_feed_page(
        &self,
        auth: Option<&crate::auth::state::YouTubeAuth>,
        continuation: Option<&str>,
        locale: Option<&RequestLocale>,
    ) -> AppResult<(Value, RequestLocale, Option<YouTubeSessionUpdate>)> {
        let body = home_feed_body(continuation)?;
        if locale.is_some_and(|locale| !locale.is_valid()) {
            return Err(AppError::Api("Invalid YouTube home feed locale".into()));
        }
        let (reply, sent) = match auth.filter(|auth| Self::has_music_login(auth)) {
            Some(auth) if continuation.is_none() => {
                let reply = self
                    .renew_after_empty_reply(auth, |auth, allow_renewal| {
                        let body = &body;
                        async move {
                            self.post_auth_exchange("browse", body, &auth, locale, allow_renewal)
                                .await
                        }
                    })
                    .await?;
                (reply, auth)
            }
            Some(auth) => {
                let reply = self
                    .innertube_post_auth_in("browse", &body, auth, locale)
                    .await?;
                (reply, auth)
            }
            None => {
                let (mut data, locale) = self
                    .innertube_post_in("browse", &body, locale, false)
                    .await?;
                super::content::apply_catalog_filter(&mut data);
                return Ok((data, locale, None));
            }
        };
        let update = reply.session_update(sent);
        let mut data = reply.data;
        super::content::apply_catalog_filter(&mut data);
        Ok((data, reply.locale, update))
    }

    /// YouTube Music 用户音乐库歌单（需登录）；第二项是翻页过程中轮换出的新会话，调用方要写回存档
    pub async fn get_library_playlists(
        &self,
        auth: &crate::auth::state::YouTubeAuth,
    ) -> AppResult<(Value, Option<YouTubeSessionUpdate>)> {
        let body = json!({
            "context": self.build_context(),
            "browseId": "FEmusic_liked_playlists"
        });
        let first = self
            .renew_after_empty_reply(auth, |auth, allow_renewal| {
                let body = &body;
                async move {
                    self.post_auth_exchange("browse", body, &auth, None, allow_renewal)
                        .await
                }
            })
            .await?;
        let mut session = PagedSession::new(auth);
        session.adopt(&first);
        let mut data = first.data;
        super::content::apply_catalog_filter(&mut data);
        let mut locale = first.locale;
        let mut continuation = super::playlist::extract_continuation_token(&data);
        let mut seen_tokens = std::collections::HashSet::new();
        let mut pages = Vec::new();
        while pages.len() < 79 {
            let Some(token) = continuation.take() else {
                break;
            };
            if !seen_tokens.insert(token.clone()) {
                break;
            }
            let body = json!({"context": self.build_context(), "continuation": token});
            let page = match self
                .innertube_post_auth_in("browse", &body, &session.auth, Some(&locale))
                .await
            {
                Ok(value) => value,
                Err(_) => {
                    break;
                }
            };
            session.adopt(&page);
            locale = page.locale;
            let mut page_data = page.data;
            super::content::apply_catalog_filter(&mut page_data);
            continuation = super::playlist::extract_continuation_token(&page_data);
            pages.push(page_data);
        }
        if !pages.is_empty() {
            data["_neriLibraryContinuationPages"] = json!(pages);
        }
        // 诊断用：区分「请求没发出」「返回了但目录为空」「返回有内容但前端解析不出」
        log::info!(
            target: "youtube",
            "library playlists response: shelves={}, has_contents={}, node_types=[{}]",
            count_browse_items(&data),
            data.get("contents").is_some(),
            summarize_node_types(&data),
        );
        // 返回的是提示页而不是歌单时，把 YouTube 的原话打出来
        // （「请登录」「暂无内容」是完全不同的问题，不该都表现成空列表）
        if let Some(message) = extract_message_renderer_text(&data) {
            log::warn!(target: "youtube", "library returned a message page: {}", message);
        }
        Ok((data, session.into_update()))
    }

    /// 歌手页沿用当前账号上下文，未登录时允许匿名浏览；第二项是轮换出的新会话，调用方要写回存档
    pub async fn get_creator_detail(
        &self,
        browse_id: &str,
        auth: Option<&crate::auth::state::YouTubeAuth>,
    ) -> AppResult<(Value, Option<YouTubeSessionUpdate>)> {
        self.get_creator_items(browse_id, None, None, auth).await
    }

    pub async fn get_creator_items(
        &self,
        browse_id: &str,
        params: Option<&str>,
        continuation: Option<&str>,
        auth: Option<&crate::auth::state::YouTubeAuth>,
    ) -> AppResult<(Value, Option<YouTubeSessionUpdate>)> {
        let mut body = json!({"context": self.build_context()});
        if let Some(continuation) = continuation
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            if continuation.len() > 16384 || continuation.chars().any(char::is_control) {
                return Err(AppError::Api("Invalid YouTube creator continuation".into()));
            }
            body["continuation"] = json!(continuation);
        } else {
            let browse_id = browse_id.trim();
            if browse_id.is_empty()
                || browse_id.len() > 256
                || !browse_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
            {
                return Err(AppError::Api("Invalid YouTube creator browse id".into()));
            }
            body["browseId"] = json!(browse_id);
            if let Some(params) = params.filter(|value| !value.is_empty()) {
                if params.len() > 16384 || params.chars().any(char::is_control) {
                    return Err(AppError::Api("Invalid YouTube creator params".into()));
                }
                body["params"] = json!(params);
            }
        }
        let (mut data, updated_auth) =
            if let Some(auth) = auth.filter(|auth| Self::has_music_login(auth)) {
                let reply = self
                    .innertube_post_auth_in("browse", &body, auth, None)
                    .await?;
                let update = reply.session_update(auth);
                (reply.data, update)
            } else {
                (self.innertube_post("browse", &body).await?, None)
            };
        super::content::apply_catalog_filter(&mut data);
        Ok((data, updated_auth))
    }

    /// 关注的歌手；第二项是翻页过程中轮换出的新会话，调用方要写回存档
    pub async fn get_followed_artists(
        &self,
        auth: &crate::auth::state::YouTubeAuth,
    ) -> AppResult<(Vec<YtFollowedArtist>, Option<YouTubeSessionUpdate>)> {
        if !auth.has_login() {
            return Err(AppError::Api(
                "YouTube login is required to fetch followed artists".into(),
            ));
        }
        let mut session = PagedSession::new(auth);
        let mut locale = None;
        let mut continuation = None;
        let mut seen_tokens = std::collections::HashSet::new();
        let mut seen_artists = std::collections::HashSet::new();
        let mut artists = Vec::new();
        for _ in 0..80 {
            let body = if let Some(token) = continuation.take() {
                json!({"context": self.build_context(), "continuation": token})
            } else {
                json!({"context": self.build_context(), "browseId": "FEmusic_library_corpus_artists"})
            };
            let reply = self
                .innertube_post_auth_in("browse", &body, &session.auth, locale.as_ref())
                .await?;
            session.adopt(&reply);
            locale = Some(reply.locale);
            let response = reply.data;
            let page = super::artist::parse_followed_artists_page(&response).ok_or_else(|| {
                AppError::Api("YouTube followed artists response missing library contents".into())
            })?;
            artists.extend(
                page.artists
                    .into_iter()
                    .filter(|artist| seen_artists.insert(artist.browse_id.clone())),
            );
            let Some(token) = page.continuation else {
                return Ok((artists, session.into_update()));
            };
            if !seen_tokens.insert(token.clone()) {
                return Err(AppError::Api(
                    "YouTube followed artists continuation repeated".into(),
                ));
            }
            continuation = Some(token);
        }
        Err(AppError::Api(
            "YouTube followed artists pagination did not reach an end".into(),
        ))
    }

    /// YouTube Music 歌单详情（需登录）
    pub async fn get_playlist_detail(
        &self,
        browse_id: &str,
        auth: &crate::auth::state::YouTubeAuth,
    ) -> AppResult<Value> {
        let body = json!({
            "context": self.build_context(),
            "browseId": browse_id
        });
        self.innertube_post_auth("browse", &body, auth).await
    }

    /// 认证版 InnerTube POST, 并回收 Set-Cookie 用于会话保鲜
    /// 采用轻量 InnerTube + Cookie 方案, 不模拟完整浏览器环境, 避免与移动端会话互相挤掉登录
    async fn innertube_post_auth_in(
        &self,
        endpoint: &str,
        body: &Value,
        auth: &crate::auth::state::YouTubeAuth,
        locale: Option<&RequestLocale>,
    ) -> AppResult<InnertubeReply> {
        self.post_auth_exchange(endpoint, body, auth, locale, true)
            .await?
            .reject_empty_shell()
    }

    /// 同 innertube_post_auth_in，但每组 locale 都只回空壳时交回空结果和 bootstrap 登录确认，
    /// 由目录首屏决定是否续期；传输失败仍是错误。allow_renewal 为 false 时这次交换不再强制续期
    async fn post_auth_exchange(
        &self,
        endpoint: &str,
        body: &Value,
        auth: &crate::auth::state::YouTubeAuth,
        locale: Option<&RequestLocale>,
        allow_renewal: bool,
    ) -> AppResult<InnertubeReply> {
        if !auth.has_login() {
            return Err(AppError::Api("YouTube not logged in".into()));
        }
        let preferred = locale.cloned().unwrap_or_else(RequestLocale::preferred);
        let mut exchange = AuthenticatedExchange {
            client: self,
            endpoint,
            auth: auth.clone(),
            bootstrap: None,
            auth_changed: false,
            renewal_spent: !allow_renewal,
            renewed: None,
        };
        let (data, locale, empty_shell) =
            match exchange_with_retry(&mut exchange, body, &preferred, false).await {
                Ok((data, locale)) => (data, locale, None),
                Err(error) if is_empty_shell_error(&error) => (json!({}), preferred, Some(error)),
                Err(error) => return Err(error),
            };
        Ok(InnertubeReply {
            data,
            locale,
            empty_shell,
            bootstrap_confirms_login: exchange
                .bootstrap
                .as_ref()
                .is_some_and(super::account::YouTubeBootstrap::confirms_login),
            renewed_auth: exchange.renewed,
            renewal_spent: exchange.renewal_spent,
            updated_auth: exchange.auth_changed.then_some(exchange.auth),
        })
    }

    /// 资料库、首页首屏一条都没有且 bootstrap 没确认登录时，强制续期一次再整页重取
    /// （对齐 Android shouldRefreshYouTubeAuthAfterEmptyResponse，上限一次）；
    /// 续期没换出新会话就交回原结果，真正为空的资料库不会反复续期。
    /// 401 恢复和空目录恢复共用一次续期额度：fetch 的第二个参数表示这次交换还能不能续期
    async fn renew_after_empty_reply<F, Fut>(
        &self,
        auth: &YouTubeAuth,
        mut fetch: F,
    ) -> AppResult<InnertubeReply>
    where
        F: FnMut(YouTubeAuth, bool) -> Fut,
        Fut: Future<Output = AppResult<InnertubeReply>>,
    {
        let first = fetch(auth.clone(), true).await?;
        if first.bootstrap_confirms_login
            || first.renewal_spent
            || count_browse_items(&first.data) > 0
        {
            return first.reject_empty_shell();
        }
        let mut latest = first.updated_auth.clone().unwrap_or_else(|| auth.clone());
        if !self.renew_auth(&mut latest).await || !latest.has_login() {
            return first.reject_empty_shell();
        }
        log::warn!(target: "youtube", "catalog page is empty on an unconfirmed session, retrying after renewal");
        super::account::invalidate_bootstrap_cache();
        let mut retried = fetch(latest.clone(), false).await?;
        retried.renewed_auth.get_or_insert_with(|| latest.clone());
        retried.updated_auth.get_or_insert(latest);
        retried.reject_empty_shell()
    }

    /// 歌单详情(携带会话刷新)
    pub async fn get_playlist_detail_with_session(
        &self,
        browse_id: &str,
        auth: &crate::auth::state::YouTubeAuth,
    ) -> AppResult<InnertubeReply> {
        let body = json!({
            "context": self.build_context(),
            "browseId": browse_id
        });
        self.innertube_post_auth_in("browse", &body, auth, None)
            .await
    }

    /// 歌单分页 continuation(携带会话刷新)，沿用首屏实际使用的 locale
    pub async fn continue_playlist_with_session(
        &self,
        continuation: &str,
        auth: &crate::auth::state::YouTubeAuth,
        locale: &RequestLocale,
    ) -> AppResult<InnertubeReply> {
        let body = json!({
            "context": self.build_context(),
            "continuation": continuation
        });
        self.innertube_post_auth_in("browse", &body, auth, Some(locale))
            .await
    }
}

/// 需要先续期会话再重试的失败：HTTP 401 或服务端认定已登出。
/// 403/429 只换 bootstrap 重试，不起续期（对齐 Android shouldStartYouTubeWebAuthRecovery）
pub fn needs_auth_renewal(error: &AppError) -> bool {
    let AppError::Api(message) = error else {
        return false;
    };
    http_status_in(message) == Some(401) || message.contains(SIGNED_OUT_SESSION_REASON)
}

fn http_status_in(message: &str) -> Option<u16> {
    let (_, rest) = message.split_once("HTTP ")?;
    let digits = rest.get(..3)?;
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// 首屏请求 FEmusic_home，续页只带 continuation（对齐 Android homeFeedPayload）
fn home_feed_body(continuation: Option<&str>) -> AppResult<Value> {
    let Some(token) = continuation.filter(|token| !token.trim().is_empty()) else {
        return Ok(json!({"browseId": "FEmusic_home"}));
    };
    if token.len() > 16384 || token.chars().any(char::is_control) {
        return Err(AppError::Api("Invalid YouTube home continuation".into()));
    }
    Ok(json!({"continuation": token}))
}

/// 搜索续页的 token 同时放进 URL 的 ctoken/continuation（对齐 Android musicSearchUrl）
fn innertube_url(endpoint: &str, api_key: &str, body: &Value) -> String {
    let mut url = format!("{INNERTUBE_URL}/{endpoint}?prettyPrint=false&key={api_key}");
    let continuation = body
        .get("continuation")
        .and_then(Value::as_str)
        .filter(|token| !token.trim().is_empty());
    if let Some(token) = continuation.filter(|_| endpoint == "search") {
        let token = urlencoding::encode(token);
        url.push_str(&format!("&ctoken={token}&continuation={token}"));
    }
    url
}

/// 首选 locale 之后补一组兜底，两者相同时只请求一次（对齐 Android requestCandidates）
fn locale_candidates(preferred: &RequestLocale) -> Vec<RequestLocale> {
    let (hl, gl) = super::innertube_fallback_locale();
    let fallback = RequestLocale { hl, gl };
    if *preferred == fallback {
        vec![fallback]
    } else {
        vec![preferred.clone(), fallback]
    }
}

const EMPTY_SHELL_ERROR: &str = "YouTube Music response missing contents";

/// 最后一组 locale 也只回了空壳：请求本身成功，只是没有内容
fn is_empty_shell_error(error: &AppError) -> bool {
    matches!(error, AppError::Api(message) if message.starts_with(EMPTY_SHELL_ERROR))
}

/// 既没有 contents 也没有 continuationContents：这组 hl/gl 只回了空壳（对齐 Android shouldRetryWithSafeFallback）
fn is_empty_shell(root: &Value) -> bool {
    !root.get("contents").is_some_and(Value::is_object)
        && !root
            .get("continuationContents")
            .is_some_and(Value::is_object)
}

/// 筛选搜索的首屏应当带 musicShelfRenderer，缺了说明这组 locale 没按筛选返回（对齐 Android hasSearchShelf）
fn has_search_shelf(root: &Value) -> bool {
    let is_shelf = |value: &Value| {
        value
            .get("musicShelfRenderer")
            .is_some_and(Value::is_object)
    };
    root.pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .and_then(Value::as_array)
        .is_some_and(|sections| {
            sections.iter().any(|section| {
                is_shelf(section)
                    || section
                        .pointer("/itemSectionRenderer/contents")
                        .and_then(Value::as_array)
                        .is_some_and(|items| items.iter().any(is_shelf))
            })
        })
}

/// 一次 InnerTube 请求的收发，由 exchange_with_retry 决定何时换 bootstrap、续期和换 locale
trait InnertubeExchange {
    /// 取一份 bootstrap；force 时丢掉缓存重新抓
    fn load_bootstrap(&mut self, force: bool) -> impl Future<Output = AppResult<()>> + Send;
    /// 401 或已登出时强制续期会话，匿名请求没有可续的会话
    fn renew_auth(&mut self) -> impl Future<Output = ()> + Send;
    fn send(
        &mut self,
        body: &Value,
        locale: &RequestLocale,
    ) -> impl Future<Output = AppResult<Value>> + Send;
}

/// 每组 locale 最多两次，失败之间强刷 bootstrap（401/已登出先续期）；非续页的空壳换下一组 locale。
/// bootstrap 本身取不到时直接报错（对齐 Android postMusicBrowseWithRetry / postMusicSearchWithRetry）
async fn exchange_with_retry<E: InnertubeExchange>(
    exchange: &mut E,
    body: &Value,
    preferred: &RequestLocale,
    expect_search_shelf: bool,
) -> AppResult<(Value, RequestLocale)> {
    if let Err(error) = exchange.load_bootstrap(false).await {
        // bootstrap 页面 401 时先续期再重取（对齐 Android shouldRefreshYouTubeAuthAfterBootstrapFailure）
        if !needs_auth_renewal(&error) {
            return Err(error);
        }
        exchange.renew_auth().await;
        exchange.load_bootstrap(true).await?;
    }
    let is_continuation = body.get("continuation").is_some();
    // 续页游标绑定生成它的 locale，换 locale 重发同一个游标不保证可用，只在原 locale 内重试
    let candidates = if is_continuation {
        vec![preferred.clone()]
    } else {
        locale_candidates(preferred)
    };
    let mut request_error = None;
    let mut empty_shell = None;
    // 没有结果的搜索同样没有 shelf，所有 locale 都缺时交回首选 locale 那页，不把「无结果」变成报错
    let mut shelfless = None;
    for locale in candidates {
        for attempt in 1..=MAX_REQUEST_ATTEMPTS {
            let error = match exchange.send(body, &locale).await {
                Ok(root) if !is_continuation && is_empty_shell(&root) => {
                    log::warn!(
                        target: "youtube",
                        "innertube response is an empty shell for {}/{}, trying the fallback locale",
                        locale.hl,
                        locale.gl,
                    );
                    empty_shell = Some(AppError::Api(format!(
                        "{EMPTY_SHELL_ERROR} for {}/{}",
                        locale.hl, locale.gl
                    )));
                    break;
                }
                Ok(root) if expect_search_shelf && !is_continuation && !has_search_shelf(&root) => {
                    log::warn!(
                        target: "youtube",
                        "innertube search shelf is missing for {}/{}, trying the fallback locale",
                        locale.hl,
                        locale.gl,
                    );
                    shelfless.get_or_insert((root, locale.clone()));
                    break;
                }
                Ok(root) => return Ok((root, locale)),
                Err(error) => error,
            };
            log::warn!(
                target: "youtube",
                "innertube attempt {attempt}/{MAX_REQUEST_ATTEMPTS} failed for {}/{}: {error}",
                locale.hl,
                locale.gl,
            );
            if attempt < MAX_REQUEST_ATTEMPTS {
                if needs_auth_renewal(&error) {
                    exchange.renew_auth().await;
                }
                exchange.load_bootstrap(true).await?;
            }
            request_error = Some(error);
        }
    }
    if let Some(found) = shelfless {
        return Ok(found);
    }
    // 只有每组 locale 都回了成功的空壳才算空壳；任何一组的请求错误优先，免得被当成空目录去续期
    Err(request_error
        .or(empty_shell)
        .unwrap_or_else(|| AppError::Api("YouTube Music request failed".into())))
}

struct AnonymousExchange<'a> {
    client: &'a YouTubeClient,
    endpoint: &'a str,
    bootstrap: Option<super::bootstrap::PlaybackBootstrap>,
}

impl InnertubeExchange for AnonymousExchange<'_> {
    async fn load_bootstrap(&mut self, force: bool) -> AppResult<()> {
        let bootstrap =
            super::bootstrap::fetch(self.client.guest_transport(), None, true, force).await?;
        *self.client.api_key.lock() = bootstrap.api_key.clone();
        *self.client.client_version.lock() = bootstrap.client_version.clone();
        self.bootstrap = Some(bootstrap);
        Ok(())
    }

    async fn renew_auth(&mut self) {}

    async fn send(&mut self, body: &Value, locale: &RequestLocale) -> AppResult<Value> {
        let bootstrap = self
            .bootstrap
            .as_ref()
            .ok_or_else(|| AppError::Api("YouTube Music bootstrap is not ready".into()))?;
        let url = innertube_url(self.endpoint, &bootstrap.api_key, body);
        let mut body = body.clone();
        body["context"] = self.client.build_context_for(locale);
        body["context"]["client"]["visitorData"] = json!(bootstrap.visitor_data);

        let resp = self
            .client
            .guest_transport()
            .send(|client| {
                client
                    .post(&url)
                    .header("User-Agent", USER_AGENT)
                    .header(
                        "Accept-Language",
                        super::content::accept_language(&locale.hl),
                    )
                    .header("Content-Type", "application/json")
                    .header("Origin", "https://music.youtube.com")
                    .header("Referer", "https://music.youtube.com/")
                    .header("X-YouTube-Client-Name", "67")
                    .header("X-YouTube-Client-Version", &bootstrap.client_version)
                    .header("X-Goog-Visitor-Id", &bootstrap.visitor_data)
                    .json(&body)
            })
            .await?;

        crate::api::transport::parse_json_response(resp, &format!("youtube {}", self.endpoint))
            .await
    }
}

struct AuthenticatedExchange<'a> {
    client: &'a YouTubeClient,
    endpoint: &'a str,
    /// 续期或回收 Set-Cookie 后随之更新，后续尝试用的总是最新会话
    auth: YouTubeAuth,
    bootstrap: Option<super::account::YouTubeBootstrap>,
    auth_changed: bool,
    /// 同一次交换只强制续期一次：bootstrap 和各 locale 的 401 共用这次额度
    renewal_spent: bool,
    /// 续期交回的存档会话，之后的响应变化以它为基准
    renewed: Option<YouTubeAuth>,
}

impl InnertubeExchange for AuthenticatedExchange<'_> {
    async fn load_bootstrap(&mut self, force: bool) -> AppResult<()> {
        if force {
            super::account::invalidate_bootstrap_cache();
        }
        // 必须用 bootstrap 而不是硬编码常量：InnerTube 对过期的 clientVersion
        // 往往返回 HTTP 200 + 空目录而不是报错，表现就是「登录了但没有云端歌单」。
        // 同时它提供 visitorData / sessionIndex / userSessionId，Android 也是这么做的。
        self.bootstrap =
            Some(super::account::cached_bootstrap(&self.client.http, &self.auth).await?);
        Ok(())
    }

    async fn renew_auth(&mut self) {
        if std::mem::replace(&mut self.renewal_spent, true) {
            return;
        }
        if self.client.renew_auth(&mut self.auth).await {
            self.auth_changed = true;
            self.renewed = Some(self.auth.clone());
        }
    }

    async fn send(&mut self, body: &Value, locale: &RequestLocale) -> AppResult<Value> {
        let endpoint = self.endpoint;
        let bootstrap = self
            .bootstrap
            .as_ref()
            .ok_or_else(|| AppError::Api("YouTube Music bootstrap is not ready".into()))?;
        let cookie_values = YouTubeClient::music_cookies(&self.auth);
        let cookie_header = super::account::build_cookie_header(&cookie_values);
        let url = innertube_url(endpoint, &bootstrap.api_key, body);
        let auth_header =
            YouTubeClient::authorization_header(&self.auth, &bootstrap.user_session_id)?;

        // 用 bootstrap 的 context 覆盖调用方拼的那份
        let mut body = body.clone();
        body["context"] = bootstrap.context_for(locale);
        let body = &body;

        let resp = self
            .client
            .http
            .send(|client| {
                client
                    .post(&url)
                    .header("User-Agent", USER_AGENT)
                    .header(
                        "Accept-Language",
                        super::content::accept_language(&locale.hl),
                    )
                    .header("Content-Type", "application/json")
                    .header("Origin", "https://music.youtube.com")
                    .header("X-Origin", "https://music.youtube.com")
                    .header("Referer", "https://music.youtube.com/")
                    .header("X-YouTube-Client-Name", "67")
                    .header("X-YouTube-Client-Version", &bootstrap.client_version)
                    .header("X-Goog-Visitor-Id", &bootstrap.visitor_data)
                    .header("Authorization", &auth_header)
                    .header("X-Goog-AuthUser", &bootstrap.session_index)
                    .header("Cookie", &cookie_header)
                    .json(body)
            })
            .await?;

        let set_cookie: Vec<String> = resp
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok().map(str::to_string))
            .collect();
        let host = resp.url().host_str().unwrap_or_default().to_string();
        let body = read_innertube_body(resp, endpoint).await?;
        let data: Value = serde_json::from_str(&body).map_err(|error| {
            AppError::Api(format!("YouTube response is not valid JSON: {error}"))
        })?;
        if let Some(reason) = innertube_rejection_reason(&data) {
            // 被拒往往意味着 bootstrap 过期，丢掉缓存让下次重新抓
            super::account::invalidate_bootstrap_cache();
            log::warn!(target: "youtube", "innertube {} rejected: {}", endpoint, reason);
            return Err(AppError::Api(format!("YouTube request rejected: {reason}")));
        }

        // 若响应携带新的身份 cookie, 合并回会话(保留旧身份, 避免被短暂响应冲掉)
        let observed = super::session::parse_set_cookie_headers(&set_cookie, &host);
        if !observed.is_empty() {
            let merged = super::session::merge_youtube_auth_cookies(&self.auth, &observed);
            if super::session::youtube_auth_changed(&self.auth, &merged) {
                self.auth = merged;
                self.auth_changed = true;
            }
        }

        Ok(data)
    }
}

/// 必须先看状态码：401/403 的错误体同样是 JSON，直接 json() 解析会得到一个"合法但没有内容"的响应，
/// 前端只会渲染成空列表。非成功响应的正文只用来补充详情，读不到也照样交出 HTTP 状态，续期判定靠它
async fn read_innertube_body(resp: reqwest::Response, endpoint: &str) -> AppResult<String> {
    let status = resp.status();
    if status.is_success() {
        return Ok(resp.text().await?);
    }
    super::account::invalidate_bootstrap_cache();
    let detail = resp
        .text()
        .await
        .map(|body| innertube_error_detail(&body))
        .unwrap_or_default();
    log::warn!(
        target: "youtube",
        "innertube {} failed: HTTP {} {}",
        endpoint,
        status,
        detail,
    );
    Err(innertube_status_error(status, &detail))
}

fn innertube_status_error(status: reqwest::StatusCode, detail: &str) -> AppError {
    AppError::Api(format!(
        "YouTube request failed: HTTP {status}{}",
        if detail.is_empty() {
            String::new()
        } else {
            format!(" - {detail}")
        }
    ))
}

/// 从 InnerTube 错误体里提取可读原因，截断避免把整页 HTML 灌进日志
fn innertube_error_detail(body: &str) -> String {
    const MAX: usize = 200;
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let message = parsed
        .as_ref()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .or_else(|| value.pointer("/error/status"))
                .and_then(Value::as_str)
        })
        .map(str::to_string)
        .unwrap_or_else(|| body.split_whitespace().collect::<Vec<_>>().join(" "));
    if message.chars().count() <= MAX {
        return message;
    }
    message.chars().take(MAX).collect::<String>() + "…"
}

const SIGNED_OUT_SESSION_REASON: &str = "YouTube session is signed out";

/// 状态码 200 但内容被拒（登录失效、地区不可用等）时的原因
///
/// InnerTube 这类拒绝同样返回 200，不识别就会静默变成空列表。
fn innertube_rejection_reason(data: &Value) -> Option<String> {
    if let Some(message) = data
        .pointer("/error/message")
        .and_then(Value::as_str)
        .filter(|message| !message.is_empty())
    {
        return Some(message.to_string());
    }
    let status = data
        .pointer("/responseContext/mainAppWebResponseContext/loggedOut")
        .and_then(Value::as_bool);
    if status == Some(true) {
        return Some(SIGNED_OUT_SESSION_REASON.into());
    }
    None
}

/// 粗略统计 browse 响应里的条目数，仅用于诊断
fn count_browse_items(data: &Value) -> usize {
    fn walk(value: &Value, count: &mut usize) {
        match value {
            Value::Object(map) => {
                if map.contains_key("musicTwoRowItemRenderer")
                    || map.contains_key("musicResponsiveListItemRenderer")
                {
                    *count += 1;
                }
                for nested in map.values() {
                    walk(nested, count);
                }
            }
            Value::Array(items) => {
                for nested in items {
                    walk(nested, count);
                }
            }
            _ => {}
        }
    }
    let mut count = 0;
    walk(data, &mut count);
    count
}

/// 列出响应里出现的渲染器 / ViewModel 类型及数量
///
/// YouTube 会不打招呼地改渲染结构（例如从 *Renderer 迁到 *ViewModel），
/// 解析器认不出新类型时表现就是"请求成功但列表为空"。
/// 把真实类型名打出来，下次结构再变可以一眼定位，不用靠猜。
fn summarize_node_types(data: &Value) -> String {
    use std::collections::BTreeMap;

    fn walk(value: &Value, counts: &mut BTreeMap<String, usize>) {
        match value {
            Value::Object(map) => {
                for (key, nested) in map {
                    if key.ends_with("Renderer") || key.ends_with("ViewModel") {
                        *counts.entry(key.clone()).or_default() += 1;
                    }
                    walk(nested, counts);
                }
            }
            Value::Array(items) => items.iter().for_each(|nested| walk(nested, counts)),
            _ => {}
        }
    }

    let mut counts = BTreeMap::new();
    walk(data, &mut counts);
    let mut ordered: Vec<_> = counts.into_iter().collect();
    ordered.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    ordered
        .into_iter()
        .take(12)
        .map(|(name, count)| format!("{name}={count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// 抽取 messageRenderer / messageSubtextRenderer 里的可读文案
fn extract_message_renderer_text(data: &Value) -> Option<String> {
    fn collect_text(node: &Value, out: &mut Vec<String>) {
        match node {
            Value::Object(map) => {
                if let Some(Value::String(text)) = map.get("simpleText") {
                    if !text.trim().is_empty() {
                        out.push(text.trim().to_string());
                    }
                }
                if let Some(Value::Array(runs)) = map.get("runs") {
                    let joined: String = runs
                        .iter()
                        .filter_map(|run| run.get("text").and_then(Value::as_str))
                        .collect();
                    if !joined.trim().is_empty() {
                        out.push(joined.trim().to_string());
                    }
                }
                for nested in map.values() {
                    collect_text(nested, out);
                }
            }
            Value::Array(items) => items.iter().for_each(|nested| collect_text(nested, out)),
            _ => {}
        }
    }

    fn find_message(node: &Value, out: &mut Vec<String>) {
        match node {
            Value::Object(map) => {
                for (key, nested) in map {
                    if key == "messageRenderer" || key == "messageSubtextRenderer" {
                        collect_text(nested, out);
                    }
                    find_message(nested, out);
                }
            }
            Value::Array(items) => items.iter().for_each(|nested| find_message(nested, out)),
            _ => {}
        }
    }

    let mut parts = Vec::new();
    find_message(data, &mut parts);
    parts.dedup();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" / "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::state::{CookieEntry, YouTubeAuth};

    fn cookie(name: &str, value: &str, domain: &str) -> CookieEntry {
        CookieEntry {
            name: name.into(),
            value: value.into(),
            domain: domain.into(),
        }
    }

    fn locale(hl: &str, gl: &str) -> RequestLocale {
        RequestLocale {
            hl: hl.into(),
            gl: gl.into(),
        }
    }

    /// 按顺序回放预设结果，并记下驱动发起的每一步
    #[derive(Default)]
    struct ScriptedExchange {
        bootstraps: std::collections::VecDeque<AppResult<()>>,
        replies: std::collections::VecDeque<AppResult<Value>>,
        calls: Vec<String>,
    }

    impl ScriptedExchange {
        fn replying(replies: Vec<AppResult<Value>>) -> Self {
            Self {
                replies: replies.into(),
                ..Self::default()
            }
        }
    }

    impl InnertubeExchange for ScriptedExchange {
        async fn load_bootstrap(&mut self, force: bool) -> AppResult<()> {
            self.calls.push(format!("bootstrap force={force}"));
            self.bootstraps.pop_front().unwrap_or(Ok(()))
        }

        async fn renew_auth(&mut self) {
            self.calls.push("renew".into());
        }

        async fn send(&mut self, _body: &Value, locale: &RequestLocale) -> AppResult<Value> {
            self.calls.push(format!("send {}/{}", locale.hl, locale.gl));
            self.replies
                .pop_front()
                .expect("unexpected InnerTube request")
        }
    }

    fn browse_page() -> Value {
        json!({"contents": {"singleColumnBrowseResultsRenderer": {}}})
    }

    fn api_error(message: &str) -> AppError {
        AppError::Api(message.into())
    }

    #[tokio::test]
    async fn browse_falls_back_to_the_safe_locale_when_the_preferred_one_returns_an_empty_shell() {
        let mut exchange = ScriptedExchange::replying(vec![
            Ok(json!({"responseContext": {}, "microformat": {}})),
            Ok(browse_page()),
        ]);

        let (root, used) = exchange_with_retry(
            &mut exchange,
            &json!({"browseId": "UC-creator"}),
            &locale("en", "US"),
            false,
        )
        .await
        .unwrap();

        assert_eq!(root, browse_page());
        assert_eq!(used, locale("zh-CN", "JP"));
        assert_eq!(
            exchange.calls,
            ["bootstrap force=false", "send en/US", "send zh-CN/JP"]
        );
    }

    #[tokio::test]
    async fn browse_retries_an_unauthorized_response_after_renewing_on_a_fresh_bootstrap() {
        let mut exchange = ScriptedExchange::replying(vec![
            Err(innertube_status_error(
                reqwest::StatusCode::UNAUTHORIZED,
                "Request had invalid authentication credentials.",
            )),
            Ok(browse_page()),
        ]);

        let (_, used) = exchange_with_retry(
            &mut exchange,
            &json!({"browseId": "FEmusic_home"}),
            &locale("en", "US"),
            false,
        )
        .await
        .unwrap();

        assert_eq!(used, locale("en", "US"));
        assert_eq!(
            exchange.calls,
            [
                "bootstrap force=false",
                "send en/US",
                "renew",
                "bootstrap force=true",
                "send en/US",
            ]
        );
    }

    #[tokio::test]
    async fn browse_gives_up_after_two_failed_attempts_for_every_locale() {
        let mut exchange = ScriptedExchange::replying(
            (0..4)
                .map(|attempt| {
                    Err(innertube_status_error(
                        reqwest::StatusCode::INTERNAL_SERVER_ERROR,
                        &format!("busy {attempt}"),
                    ))
                })
                .collect(),
        );

        let error = exchange_with_retry(
            &mut exchange,
            &json!({"browseId": "UC-creator"}),
            &locale("en", "US"),
            false,
        )
        .await
        .unwrap_err();

        assert_eq!(
            error.to_string(),
            "API error: YouTube request failed: HTTP 500 Internal Server Error - busy 3"
        );
        assert_eq!(
            exchange.calls,
            [
                "bootstrap force=false",
                "send en/US",
                "bootstrap force=true",
                "send en/US",
                "send zh-CN/JP",
                "bootstrap force=true",
                "send zh-CN/JP",
            ]
        );
    }

    #[tokio::test]
    async fn continuation_pages_keep_their_locale_even_when_empty() {
        let mut exchange = ScriptedExchange::replying(vec![Ok(json!({}))]);

        let (root, used) = exchange_with_retry(
            &mut exchange,
            &json!({"continuation": "token-123"}),
            &locale("en", "US"),
            true,
        )
        .await
        .unwrap();

        assert_eq!(root, json!({}));
        assert_eq!(used, locale("en", "US"));
        assert_eq!(exchange.calls, ["bootstrap force=false", "send en/US"]);
    }

    #[tokio::test]
    async fn unauthorized_bootstrap_renews_the_session_before_the_first_request() {
        let mut exchange = ScriptedExchange {
            bootstraps: vec![
                Err(super::super::account::bootstrap_status_error(
                    reqwest::StatusCode::UNAUTHORIZED,
                )),
                Ok(()),
            ]
            .into(),
            ..ScriptedExchange::replying(vec![Ok(browse_page())])
        };

        exchange_with_retry(
            &mut exchange,
            &json!({"browseId": "FEmusic_liked_playlists"}),
            &locale("zh-CN", "JP"),
            false,
        )
        .await
        .unwrap();

        assert_eq!(
            exchange.calls,
            [
                "bootstrap force=false",
                "renew",
                "bootstrap force=true",
                "send zh-CN/JP",
            ]
        );
    }

    #[tokio::test]
    async fn bootstrap_failures_without_an_auth_signal_are_reported_directly() {
        let mut exchange = ScriptedExchange {
            bootstraps: vec![Err(api_error(
                "YouTube Music bootstrap missing INNERTUBE_API_KEY",
            ))]
            .into(),
            ..ScriptedExchange::default()
        };

        let error = exchange_with_retry(
            &mut exchange,
            &json!({"browseId": "FEmusic_home"}),
            &locale("zh-CN", "JP"),
            false,
        )
        .await
        .unwrap_err();

        assert!(error.to_string().contains("INNERTUBE_API_KEY"));
        assert_eq!(exchange.calls, ["bootstrap force=false"]);
    }

    #[tokio::test]
    async fn the_safe_locale_is_tried_once_when_it_is_already_preferred() {
        let mut exchange = ScriptedExchange::replying(vec![Ok(json!({"responseContext": {}}))]);

        let error = exchange_with_retry(
            &mut exchange,
            &json!({"browseId": "VLPL"}),
            &locale("zh-CN", "JP"),
            false,
        )
        .await
        .unwrap_err();

        assert!(error.to_string().contains("missing contents for zh-CN/JP"));
        assert_eq!(exchange.calls, ["bootstrap force=false", "send zh-CN/JP"]);
    }

    fn search_page(with_shelf: bool) -> Value {
        let section = if with_shelf {
            json!({"itemSectionRenderer": {"contents": [{"musicShelfRenderer": {"contents": []}}]}})
        } else {
            json!({"itemSectionRenderer": {"contents": [{"messageRenderer": {}}]}})
        };
        json!({"contents": {"tabbedSearchResultsRenderer": {"tabs": [{"tabRenderer": {"content": {
            "sectionListRenderer": {"contents": [section]}
        }}}]}}})
    }

    #[tokio::test]
    async fn filtered_search_switches_locale_when_the_shelf_is_missing() {
        let mut exchange =
            ScriptedExchange::replying(vec![Ok(search_page(false)), Ok(search_page(true))]);

        let (root, used) = exchange_with_retry(
            &mut exchange,
            &json!({"query": "lofi"}),
            &locale("ja", "JP"),
            true,
        )
        .await
        .unwrap();

        assert!(has_search_shelf(&root));
        assert_eq!(used, locale("zh-CN", "JP"));

        // 两组 locale 都没有 shelf（比如确实无结果）时交回首选 locale 的那页
        let mut exchange =
            ScriptedExchange::replying(vec![Ok(search_page(false)), Ok(search_page(false))]);
        let (root, used) = exchange_with_retry(
            &mut exchange,
            &json!({"query": "no such song"}),
            &locale("ja", "JP"),
            true,
        )
        .await
        .unwrap();
        assert_eq!(root, search_page(false));
        assert_eq!(used, locale("ja", "JP"));
        assert_eq!(
            exchange.calls,
            ["bootstrap force=false", "send ja/JP", "send zh-CN/JP"]
        );
    }

    #[test]
    fn search_continuations_repeat_the_token_in_the_url_like_android() {
        let continuation = json!({"query": "q", "continuation": "page 2"});
        assert_eq!(
            innertube_url("search", "key", &continuation),
            "https://music.youtube.com/youtubei/v1/search?prettyPrint=false&key=key&ctoken=page%202&continuation=page%202"
        );
        assert_eq!(
            innertube_url("search", "key", &json!({"query": "q"})),
            "https://music.youtube.com/youtubei/v1/search?prettyPrint=false&key=key"
        );
        assert_eq!(
            innertube_url("browse", "key", &json!({"continuation": "page 2"})),
            "https://music.youtube.com/youtubei/v1/browse?prettyPrint=false&key=key"
        );
    }

    #[test]
    fn home_feed_pages_request_the_home_browse_id_or_only_the_continuation() {
        assert_eq!(
            home_feed_body(None).unwrap(),
            json!({"browseId": "FEmusic_home"})
        );
        assert_eq!(
            home_feed_body(Some("  ")).unwrap(),
            json!({"browseId": "FEmusic_home"})
        );
        assert_eq!(
            home_feed_body(Some("next")).unwrap(),
            json!({"continuation": "next"})
        );
        assert!(home_feed_body(Some("a\nb")).is_err());
        assert!(home_feed_body(Some(&"x".repeat(16385))).is_err());
        assert!(locale("zh-CN", "JP").is_valid());
        assert!(!locale("en&gl=CN", "US").is_valid());
        assert!(!locale("", "US").is_valid());
    }

    #[test]
    fn web_auth_renewal_accepts_unauthorized_and_signed_out_only() {
        assert!(needs_auth_renewal(&innertube_status_error(
            reqwest::StatusCode::UNAUTHORIZED,
            ""
        )));
        assert!(needs_auth_renewal(
            &super::super::account::bootstrap_status_error(reqwest::StatusCode::UNAUTHORIZED)
        ));
        assert!(needs_auth_renewal(&api_error(&format!(
            "YouTube request rejected: {SIGNED_OUT_SESSION_REASON}"
        ))));
        assert_eq!(
            innertube_rejection_reason(
                &json!({"responseContext": {"mainAppWebResponseContext": {"loggedOut": true}}})
            )
            .as_deref(),
            Some(SIGNED_OUT_SESSION_REASON)
        );
        for status in [
            reqwest::StatusCode::FORBIDDEN,
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
        ] {
            assert!(!needs_auth_renewal(&innertube_status_error(status, "")));
        }
        assert!(!needs_auth_renewal(&api_error("blocked response")));
        assert!(!needs_auth_renewal(&api_error("HTTP 40")));
        assert!(!needs_auth_renewal(&AppError::Other(
            "YouTube request failed: HTTP 401".into()
        )));
    }

    fn session(sapisid: &str, sidts: &str) -> YouTubeAuth {
        YouTubeAuth {
            cookies: vec![
                cookie("SAPISID", sapisid, ".youtube.com"),
                cookie("__Secure-1PSIDTS", sidts, ".youtube.com"),
            ],
            nickname: None,
            avatar_url: None,
            auth_user: None,
        }
    }

    fn test_client() -> YouTubeClient {
        YouTubeClient::new(&reqwest::Client::builder().no_proxy().build().unwrap())
    }

    #[tokio::test]
    async fn renewal_swaps_in_the_latest_session_only_when_it_changed() {
        let mut auth = session("identity", "old");
        assert!(!test_client().renew_auth(&mut auth).await);

        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = seen.clone();
        let client = test_client().with_auth_renewal(move |previous: YouTubeAuth| {
            recorded.lock().push(previous.cookies[1].value.clone());
            let latest = session("identity", "rotated");
            async move { Some(latest) }
        });
        assert!(client.renew_auth(&mut auth).await);
        assert_eq!(auth.cookies[1].value, "rotated");
        // 已是最新会话时不算续期成功
        assert!(!client.renew_auth(&mut auth).await);
        assert_eq!(*seen.lock(), ["old", "rotated"]);

        let declined = test_client().with_auth_renewal(|_| async { None });
        assert!(!declined.renew_auth(&mut auth).await);
        assert_eq!(auth.cookies[1].value, "rotated");
    }

    fn page_reply(updated: Option<&str>, renewed: Option<&str>) -> InnertubeReply {
        InnertubeReply {
            updated_auth: updated.map(|sidts| session("identity", sidts)),
            renewed_auth: renewed.map(|sidts| session("identity", sidts)),
            ..catalog_reply(json!({}), true)
        }
    }

    #[test]
    fn paged_session_hands_back_only_rotations_youtube_issued() {
        let untouched = PagedSession::new(&session("identity", "old"));
        assert!(untouched.into_update().is_none());

        let mut paged = PagedSession::new(&session("identity", "old"));
        paged.adopt(&page_reply(None, None));
        assert_eq!(paged.auth.cookies[1].value, "old");
        paged.adopt(&page_reply(Some("page-1"), None));
        // 后续页要带刚下发的 Cookie，没再轮换的页不能把它退回旧值
        assert_eq!(paged.auth.cookies[1].value, "page-1");
        paged.adopt(&page_reply(None, None));
        paged.adopt(&page_reply(Some("page-3"), None));
        let update = paged.into_update().unwrap();
        assert_eq!(update.updated.cookies[1].value, "page-3");
        assert_eq!(update.base.cookies[1].value, "old");
    }

    #[test]
    fn session_updates_are_based_on_the_session_renewal_handed_back() {
        let sent = session("identity", "T0");
        // 401 后续期交回存档里的 T1，重试又收到 T2：基准是 T1 而不是请求前的 T0
        let reply = page_reply(Some("T2"), Some("T1"));
        let update = reply.session_update(&sent).unwrap();
        assert_eq!(update.base.cookies[1].value, "T1");
        assert_eq!(update.updated.cookies[1].value, "T2");
        let update = page_reply(Some("T2"), None).session_update(&sent).unwrap();
        assert_eq!(update.base.cookies[1].value, "T0");
        assert!(page_reply(None, None).session_update(&sent).is_none());

        let mut paged = PagedSession::new(&sent);
        paged.adopt(&page_reply(Some("A"), None));
        paged.adopt(&page_reply(Some("T2"), Some("T1")));
        let update = paged.into_update().unwrap();
        assert_eq!(update.base.cookies[1].value, "T1");
        assert_eq!(update.updated.cookies[1].value, "T2");
    }

    fn catalog_reply(data: Value, confirms_login: bool) -> InnertubeReply {
        InnertubeReply {
            data,
            locale: locale("zh-CN", "JP"),
            updated_auth: None,
            renewed_auth: None,
            renewal_spent: false,
            bootstrap_confirms_login: confirms_login,
            empty_shell: None,
        }
    }

    fn library_shelf() -> Value {
        json!({"contents": {"gridRenderer": {"items": [{"musicTwoRowItemRenderer": {}}]}}})
    }

    /// 依次回放 replies，记下每次请求用的 *PSIDTS
    async fn fetch_catalog(
        client: &YouTubeClient,
        replies: Vec<InnertubeReply>,
    ) -> (InnertubeReply, Vec<String>) {
        let mut replies = std::collections::VecDeque::from(replies);
        let mut sessions = Vec::new();
        let reply = client
            .renew_after_empty_reply(&session("identity", "old"), |auth, allow_renewal| {
                // 空目录恢复已经用掉了续期额度，重取那次交换不能再续期
                assert_eq!(allow_renewal, sessions.is_empty());
                sessions.push(auth.cookies[1].value.clone());
                let next = replies.pop_front().expect("unexpected catalog request");
                async move { Ok(next) }
            })
            .await
            .unwrap();
        (reply, sessions)
    }

    fn renewing_client(renewals: Arc<Mutex<usize>>) -> YouTubeClient {
        test_client().with_auth_renewal(move |_| {
            *renewals.lock() += 1;
            async { Some(session("identity", "rotated")) }
        })
    }

    /// 移植 Android YouTubeMusicClientSessionTest：bootstrap 没确认登录时资料库照样按存档会话请求，
    /// 一条都没取到才续期一次再重取
    #[tokio::test]
    async fn empty_catalog_on_an_unconfirmed_session_is_retried_once_after_renewal() {
        let renewals = Arc::new(Mutex::new(0));
        let client = renewing_client(renewals.clone());

        let (reply, sessions) = fetch_catalog(
            &client,
            vec![
                catalog_reply(json!({"contents": {}}), false),
                catalog_reply(json!({"contents": {}}), false),
            ],
        )
        .await;
        assert_eq!(sessions, ["old", "rotated"]);
        assert_eq!(*renewals.lock(), 1);
        assert_eq!(
            reply.updated_auth.map(|auth| auth.cookies[1].value.clone()),
            Some("rotated".into())
        );

        let (reply, sessions) = fetch_catalog(
            &client,
            vec![
                catalog_reply(json!({"contents": {}}), false),
                catalog_reply(library_shelf(), true),
            ],
        )
        .await;
        assert_eq!(sessions, ["old", "rotated"]);
        assert_eq!(reply.data, library_shelf());
    }

    #[tokio::test]
    async fn catalog_pages_with_content_or_a_confirmed_login_are_not_renewed() {
        let renewals = Arc::new(Mutex::new(0));
        let client = renewing_client(renewals.clone());

        // 游客页渲染但存档会话照样取到了内容（对齐 Android hasEffectiveLogin）
        let (reply, sessions) =
            fetch_catalog(&client, vec![catalog_reply(library_shelf(), false)]).await;
        assert_eq!(reply.data, library_shelf());
        assert_eq!(sessions, ["old"]);

        // 登录确认过的空资料库就是真的空
        let (_, sessions) =
            fetch_catalog(&client, vec![catalog_reply(json!({"contents": {}}), true)]).await;
        assert_eq!(sessions, ["old"]);
        assert_eq!(*renewals.lock(), 0);

        // 续期没换出新会话时不重取
        let unchanged =
            test_client().with_auth_renewal(|_| async { Some(session("identity", "old")) });
        let (_, sessions) = fetch_catalog(
            &unchanged,
            vec![catalog_reply(json!({"contents": {}}), false)],
        )
        .await;
        assert_eq!(sessions, ["old"]);
    }

    fn empty_shell_reply(confirms_login: bool) -> InnertubeReply {
        InnertubeReply {
            empty_shell: Some(api_error(
                "YouTube Music response missing contents for en/US",
            )),
            ..catalog_reply(json!({}), confirms_login)
        }
    }

    /// 回放目录首屏结果（含失败），返回最终结果和每次请求用的 *PSIDTS
    async fn fetch_catalog_result(
        client: &YouTubeClient,
        replies: Vec<AppResult<InnertubeReply>>,
    ) -> (AppResult<InnertubeReply>, Vec<String>) {
        let mut replies = std::collections::VecDeque::from(replies);
        let mut sessions = Vec::new();
        let result = client
            .renew_after_empty_reply(&session("identity", "old"), |auth, allow_renewal| {
                assert_eq!(allow_renewal, sessions.is_empty());
                sessions.push(auth.cookies[1].value.clone());
                let next = replies.pop_front().expect("unexpected catalog request");
                async move { next }
            })
            .await;
        (result, sessions)
    }

    #[tokio::test]
    async fn guest_empty_shells_still_trigger_one_renewal_but_transport_failures_do_not() {
        let renewals = Arc::new(Mutex::new(0));
        let client = renewing_client(renewals.clone());

        // 游客 bootstrap 下每组 locale 都只回空壳：续期后重取到内容
        let (result, sessions) = fetch_catalog_result(
            &client,
            vec![
                Ok(empty_shell_reply(false)),
                Ok(catalog_reply(library_shelf(), false)),
            ],
        )
        .await;
        assert_eq!(result.unwrap().data, library_shelf());
        assert_eq!(sessions, ["old", "rotated"]);
        assert_eq!(*renewals.lock(), 1);

        // 续期后仍是空壳就照旧报错，不把空壳当成空目录交出去
        let (result, _) = fetch_catalog_result(
            &client,
            vec![Ok(empty_shell_reply(false)), Ok(empty_shell_reply(false))],
        )
        .await;
        assert!(result
            .err()
            .is_some_and(|error| is_empty_shell_error(&error)));
        assert_eq!(*renewals.lock(), 2);

        // 登录已确认的空壳不续期
        let (result, sessions) =
            fetch_catalog_result(&client, vec![Ok(empty_shell_reply(true))]).await;
        assert!(result.is_err());
        assert_eq!(sessions, ["old"]);

        // 传输失败不是空结果
        let (result, sessions) =
            fetch_catalog_result(&client, vec![Err(api_error("network down"))]).await;
        assert!(result.is_err());
        assert_eq!(sessions, ["old"]);
        assert_eq!(*renewals.lock(), 2);
    }

    #[tokio::test]
    async fn only_shells_from_every_locale_count_as_an_empty_shell() {
        let shell = || Ok(json!({"responseContext": {}}));
        let mut exchange = ScriptedExchange::replying(vec![shell(), shell()]);
        let error = exchange_with_retry(
            &mut exchange,
            &json!({"browseId": "FEmusic_home"}),
            &locale("en", "US"),
            false,
        )
        .await
        .unwrap_err();
        assert!(is_empty_shell_error(&error));

        let mut exchange = ScriptedExchange::replying(vec![
            shell(),
            Err(api_error("YouTube request failed: HTTP 503")),
            Err(api_error("YouTube request failed: HTTP 503")),
        ]);
        let error = exchange_with_retry(
            &mut exchange,
            &json!({"browseId": "FEmusic_home"}),
            &locale("en", "US"),
            false,
        )
        .await
        .unwrap_err();
        assert!(!is_empty_shell_error(&error));

        // 反过来：首选 locale 两次 503、备用 locale 回空壳，也不算空壳
        let mut exchange = ScriptedExchange::replying(vec![
            Err(api_error("YouTube request failed: HTTP 503")),
            Err(api_error("YouTube request failed: HTTP 503")),
            shell(),
        ]);
        let error = exchange_with_retry(
            &mut exchange,
            &json!({"browseId": "FEmusic_home"}),
            &locale("en", "US"),
            false,
        )
        .await
        .unwrap_err();
        assert!(!is_empty_shell_error(&error));
        assert!(error.to_string().contains("HTTP 503"));
    }

    #[tokio::test]
    async fn continuation_retries_stay_on_the_cursor_locale() {
        let mut exchange = ScriptedExchange::replying(vec![
            Err(api_error("YouTube request failed: HTTP 503 - first")),
            Err(api_error("YouTube request failed: HTTP 503 - second")),
        ]);
        let error = exchange_with_retry(
            &mut exchange,
            &json!({"continuation": "token-123"}),
            &locale("en", "US"),
            false,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("second"));
        assert_eq!(
            exchange.calls,
            [
                "bootstrap force=false",
                "send en/US",
                "bootstrap force=true",
                "send en/US"
            ]
        );
    }

    #[tokio::test]
    async fn empty_catalog_recovery_shares_the_renewal_spent_on_a_401() {
        let renewals = Arc::new(Mutex::new(0));
        let client = renewing_client(renewals.clone());
        let spent = InnertubeReply {
            renewal_spent: true,
            ..catalog_reply(json!({"contents": {}}), false)
        };
        let (_, sessions) = fetch_catalog(&client, vec![spent]).await;
        assert_eq!(sessions, ["old"]);
        assert_eq!(*renewals.lock(), 0);
    }

    #[tokio::test]
    async fn guest_requests_use_the_transport_without_the_login_jar() {
        use super::super::test_http::{http_response, serve};
        let (origin, server) = serve(vec![
            http_response("200 OK", &[], "{}"),
            http_response("200 OK", &[], "{}"),
        ])
        .await;
        let jar = Arc::new(reqwest::cookie::Jar::default());
        jar.add_cookie_str("SID=login", &origin.parse::<reqwest::Url>().unwrap());
        let shared = reqwest::Client::builder()
            .no_proxy()
            .cookie_provider(jar)
            .build()
            .unwrap();
        let guest = reqwest::Client::builder().no_proxy().build().unwrap();
        let client = YouTubeClient::new(&shared)
            .with_guest_transport(FallbackHttp::new(&guest, "youtube-guest"));

        client
            .guest_transport()
            .send(|http| http.get(&origin))
            .await
            .unwrap();
        client
            .transport()
            .send(|http| http.get(&origin))
            .await
            .unwrap();
        let requests = server.await.unwrap();
        assert!(!requests[0].to_ascii_lowercase().contains("cookie:"));
        assert!(requests[1].contains("SID=login"));
    }

    #[tokio::test]
    async fn one_exchange_forces_at_most_one_renewal() {
        let renewals = Arc::new(Mutex::new(0));
        let client = renewing_client(renewals.clone());
        let mut exchange = AuthenticatedExchange {
            client: &client,
            endpoint: "browse",
            auth: session("identity", "old"),
            bootstrap: None,
            auth_changed: false,
            renewal_spent: false,
            renewed: None,
        };
        for _ in 0..3 {
            InnertubeExchange::renew_auth(&mut exchange).await;
        }
        assert_eq!(*renewals.lock(), 1);
        assert!(exchange.auth_changed);
        assert_eq!(exchange.auth.cookies[1].value, "rotated");
        assert_eq!(
            exchange.renewed.map(|auth| auth.cookies[1].value.clone()),
            Some("rotated".into())
        );
    }

    #[tokio::test]
    async fn unauthorized_status_survives_an_unreadable_error_body() {
        use super::super::test_http::serve;

        let (origin, server) = serve(vec![
            // 响应头已到，正文没读完连接就断了
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 64\r\nConnection: close\r\n\r\n{\"error\"".into(),
            "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".into(),
        ])
        .await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();

        let response = http.get(&origin).send().await.unwrap();
        let error = read_innertube_body(response, "browse").await.unwrap_err();
        assert!(needs_auth_renewal(&error), "{error}");

        let response = http.get(&origin).send().await.unwrap();
        assert_eq!(read_innertube_body(response, "browse").await.unwrap(), "{}");
        server.await.unwrap();
    }

    #[test]
    fn creator_browse_keeps_www_sessions_for_web_playback_but_does_not_use_them_for_music() {
        for name in ["SAPISID", "__Secure-1PAPISID", "__Secure-3PAPISID"] {
            for visitor in [false, true] {
                let mut cookies = vec![cookie(name, "web-session", "www.youtube.com")];
                if visitor {
                    cookies.push(cookie("SID", "visitor", "music.youtube.com"));
                }
                let auth = YouTubeAuth {
                    cookies,
                    nickname: None,
                    avatar_url: None,
                    auth_user: None,
                };
                assert!(auth.has_login(), "WEB playback must keep accepting {name}");
                assert!(
                    !YouTubeClient::has_music_login(&auth),
                    "WWW-only {name}, visitor: {visitor}"
                );
            }
        }
    }

    #[test]
    fn creator_browse_authenticates_only_nonempty_music_visible_sapisid_family_cookies() {
        for name in ["SAPISID", "__Secure-1PAPISID", "__Secure-3PAPISID"] {
            for domain in ["music.youtube.com", ".youtube.com", ".YouTube.com"] {
                let auth = YouTubeAuth {
                    cookies: vec![
                        cookie("SAPISID", "google-session", ".google.com"),
                        cookie(name, "music-session", domain),
                    ],
                    nickname: None,
                    avatar_url: None,
                    auth_user: Some("2".into()),
                };
                assert!(YouTubeClient::has_music_login(&auth), "{name}: {domain}");
                assert!(
                    YouTubeClient::authorization_header(&auth, "session").is_ok(),
                    "eligible cookies must sign the actual Music request"
                );
            }
        }
        for cookies in [
            vec![cookie("SAPISID", "google-only", ".google.com")],
            vec![cookie("SID", "visitor", "music.youtube.com")],
            vec![cookie("APISID", "visitor", "music.youtube.com")],
            vec![cookie("SAPISID", "", "music.youtube.com")],
            vec![
                cookie("SAPISID", "web-session", "www.youtube.com"),
                cookie("SAPISID", "", "music.youtube.com"),
            ],
        ] {
            let auth = YouTubeAuth {
                cookies,
                nickname: None,
                avatar_url: None,
                auth_user: None,
            };
            assert!(
                !YouTubeClient::has_music_login(&auth),
                "visitor, empty, or domain-invisible cookies must browse anonymously"
            );
        }
    }

    #[test]
    fn native_lyrics_match_android_browse_prefix_and_join_all_text_runs() {
        assert!(is_lyrics_browse_id("MPLYt-no-underscore"));
        assert!(!is_lyrics_browse_id("MPLA-album"));
        let fixture = json!({"contents": {"sectionListRenderer": {"contents": [
            {"musicDescriptionShelfRenderer": {"description": {"runs": [{"text":" "}]}}},
            {"musicDescriptionShelfRenderer": {"description": {"runs": [{"text":"第一行\n"}, {"text":"第二行"}]}}}
        ]}}});
        assert_eq!(
            parse_description_lyrics(&fixture).as_deref(),
            Some("第一行\n第二行")
        );
        assert_eq!(parse_description_lyrics(&json!({"contents": {"sectionListRenderer": {"contents": [{"musicDescriptionShelfRenderer": {"description": {"simpleText":"plain text"}}}]}}})).as_deref(), Some("plain text"));
        assert!(parse_description_lyrics(&json!({})).is_none());
    }

    /// 回归：同名 cookie 在 google.com 与 youtube.com 下的值并不相同
    ///
    /// 不做域过滤时 Cookie 头会出现重名，服务端只认一个，取到 google 那份
    /// 就等于会话无效；InnerTube 不会报错，而是回一张「请登录」提示页
    /// （messageRenderer），界面于是只剩空列表。
    #[test]
    fn music_cookies_never_mix_in_other_domains() {
        let auth = YouTubeAuth {
            cookies: vec![
                cookie("HSID", "google-value", "google.com"),
                cookie("HSID", "youtube-value", ".youtube.com"),
                cookie("SSID", "google-ssid", "google.com"),
                cookie("SSID", "youtube-ssid", ".youtube.com"),
                cookie("SAPISID", "shared", ".youtube.com"),
                cookie("__Host-GAPS", "accounts-only", "accounts.google.com"),
            ],
            nickname: None,
            avatar_url: None,
            auth_user: None,
        };

        let selected = YouTubeClient::music_cookies(&auth);

        assert_eq!(
            selected.get("HSID").map(String::as_str),
            Some("youtube-value")
        );
        assert_eq!(
            selected.get("SSID").map(String::as_str),
            Some("youtube-ssid")
        );
        assert_eq!(selected.get("SAPISID").map(String::as_str), Some("shared"));
        // 其它域的 cookie 不得混入
        assert!(!selected.contains_key("__Host-GAPS"));

        // 渲染出的 Cookie 头里不能出现重名
        let header = super::super::account::build_cookie_header(&selected);
        let names: Vec<&str> = header
            .split("; ")
            .filter_map(|pair| pair.split('=').next())
            .collect();
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(
            names.len(),
            unique.len(),
            "duplicate cookie names: {header}"
        );
    }
}
