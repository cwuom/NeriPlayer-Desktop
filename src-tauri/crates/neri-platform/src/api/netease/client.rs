// 网易云音乐 API 客户端
use reqwest::{
    cookie::{CookieStore, Jar},
    Client,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;

use super::crypto;
use super::errors::{decode_abroad_search_body, netease_api_failure, NeteaseApiFailure};
use super::scrobble::{self, NeteaseScrobble, NeteaseScrobbleIdentity, NeteaseScrobbleUploader};
use crate::api::transport::{parse_json_response, FallbackHttp};
use neri_common::error::{AppError, AppResult};

const BASE_URL: &str = "https://music.163.com";
const SONG_URL_PATH: &str = "/eapi/song/enhance/player/url/v1";
const SONG_LIKE_PATH: &str = "/weapi/radio/like";
const PLAYLIST_TRACKS_PATH: &str = "/weapi/playlist/manipulate/tracks";
const EAPI_BASE_URL: &str = "https://interface.music.163.com";
const CLOUDSEARCH_WEAPI_PATH: &str = "/weapi/cloudsearch/get/web";
const CLOUDSEARCH_EAPI_PATH: &str = "/eapi/cloudsearch/pc";
const LEGACY_SEARCH_WEAPI_PATH: &str = "/weapi/search/get";
const PLAYMODE_EAPI_PATH: &str = "/eapi/playmode/intelligence/list";

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
const EAPI_USER_AGENT: &str = "Mozilla/5.0 (Linux; Android 10; NeriPlayer) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Mobile Safari/537.36";

const HOME_SECTION_LIMIT: usize = 30;
const PRIVATE_FM_MAX_BATCHES: usize = 10;
const RADAR_PLAYLISTS: [(i64, &str); 5] = [
    (5320167908, "时光雷达"),
    (5362359247, "宝藏雷达"),
    (5300458264, "新歌雷达"),
    (5327906368, "乐迷雷达"),
    (5341776086, "神秘雷达"),
];

#[derive(Clone, Copy)]
enum HomeSectionKind {
    Raw,
    PrivateFm,
    RadarPlaylists,
}

struct HomeSectionRequest {
    path: &'static str,
    params: Value,
    encrypted: bool,
    requires_login: bool,
    kind: HomeSectionKind,
}

fn home_section_request(source: &str) -> AppResult<HomeSectionRequest> {
    let chart = |id: &str| HomeSectionRequest {
        path: "/api/v6/playlist/detail",
        params: json!({"id":id,"n":"30","s":"0"}),
        encrypted: false,
        requires_login: false,
        kind: HomeSectionKind::Raw,
    };
    let weapi = |path, params, requires_login| HomeSectionRequest {
        path,
        params,
        encrypted: true,
        requires_login,
        kind: HomeSectionKind::Raw,
    };
    Ok(match source {
        "personal_radar" => chart("3136952023"),
        "top_soaring" => chart("19723756"),
        "top_hot" => chart("3778678"),
        "top_new" => chart("3779629"),
        "daily_recommend" => weapi(
            "/weapi/v3/discovery/recommend/songs",
            json!({"afresh":"true"}),
            true,
        ),
        "private_fm" => HomeSectionRequest {
            kind: HomeSectionKind::PrivateFm,
            ..weapi("/weapi/v1/radio/get", json!({}), true)
        },
        "personalized_new_songs" => weapi(
            "/weapi/personalized/newsong",
            json!({"type":"recommend","limit":"30","areaId":"0"}),
            false,
        ),
        "personalized" => weapi("/weapi/personalized/playlist", json!({"limit":"30"}), false),
        "daily_resource" => weapi("/weapi/v1/discovery/recommend/resource", json!({}), true),
        "high_quality" => weapi(
            "/weapi/playlist/highquality/list",
            json!({"cat":"全部","limit":30,"lasttime":0,"total":true}),
            false,
        ),
        "hot_playlists" | "acg_playlists" => weapi(
            "/weapi/playlist/list",
            json!({
                "cat":if source == "acg_playlists" { "ACG" } else { "全部" },
                "order":"hot","limit":"30","offset":"0","total":"true",
            }),
            false,
        ),
        "radar_playlists" => HomeSectionRequest {
            path: "/api/playlist/detail",
            params: json!({"n":"1","s":"0","uiPlaylistType":"MGC"}),
            encrypted: false,
            requires_login: false,
            kind: HomeSectionKind::RadarPlaylists,
        },
        _ => {
            return Err(AppError::Api(format!(
                "Unknown NetEase home source: {source}"
            )))
        }
    })
}

fn validate_home_response(body: Value) -> AppResult<Value> {
    if json_i64(&body["code"]).is_none() {
        return Err(AppError::Api(
            "NetEase home response is missing a valid code".into(),
        ));
    }
    // 前端按业务码分类决定是否重试、未登录被风控时是否隐藏分区
    match netease_api_failure(&body) {
        Some(failure) => Err(failure.into()),
        None => Ok(body),
    }
}

fn should_retry_home_anonymously(source: &str, logged_in: bool, body: &Value) -> bool {
    source == "personalized" && logged_in && matches!(json_i64(&body["code"]), Some(301 | 50000005))
}

fn home_song_batch(body: &Value) -> Vec<&Value> {
    let songs = [
        "/data/dailySongs",
        "/data/songs",
        "/data",
        "/result",
        "/songs",
        "/playlist/tracks",
    ]
    .into_iter()
    .find_map(|pointer| body.pointer(pointer).and_then(Value::as_array));
    songs
        .into_iter()
        .flatten()
        .filter_map(|container| {
            let song = container
                .get("song")
                .filter(|value| value.is_object())
                .unwrap_or(container);
            let id = json_i64(&song["id"])?;
            let name = song["name"].as_str()?;
            (id > 0 && !name.trim().is_empty()).then_some(song)
        })
        .take(HOME_SECTION_LIMIT)
        .collect()
}

async fn collect_private_fm<F, Fut>(mut fetch: F) -> AppResult<Value>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = AppResult<Value>>,
{
    let mut songs = Vec::new();
    let mut seen = HashSet::new();
    for _ in 0..PRIVATE_FM_MAX_BATCHES {
        let body = match fetch().await.and_then(validate_home_response) {
            Ok(body) => body,
            Err(error) if songs.is_empty() => return Err(error),
            Err(_) => break,
        };
        let previous_count = songs.len();
        for song in home_song_batch(&body) {
            if seen.insert(json_i64(&song["id"]).expect("validated song id")) {
                songs.push(song.clone());
                if songs.len() == HOME_SECTION_LIMIT {
                    break;
                }
            }
        }
        if songs.len() == previous_count || songs.len() == HOME_SECTION_LIMIT {
            break;
        }
    }
    Ok(json!({"code":200,"data":songs}))
}

fn radar_metadata_params(id: i64) -> Value {
    json!({"id":id.to_string(),"n":"1","s":"0","uiPlaylistType":"MGC"})
}

fn radar_playlist_summary((id, name): (i64, &str), body: Option<&Value>) -> Value {
    let fallback = || json!({"id":id,"name":name,"picUrl":"","playCount":0,"trackCount":0});
    let Some(body) = body.filter(|body| json_i64(&body["code"]) == Some(200)) else {
        return fallback();
    };
    let Some(playlist) = body
        .get("playlist")
        .filter(|value| value.is_object())
        .or_else(|| body.get("result").filter(|value| value.is_object()))
    else {
        return fallback();
    };
    let Some(current_name) = playlist["name"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
    else {
        return fallback();
    };
    if json_i64(&playlist["id"]) != Some(id) {
        return fallback();
    }
    let cover = ["picUrl", "coverImgUrl", "coverUrl"]
        .into_iter()
        .find_map(|field| {
            playlist[field]
                .as_str()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or("")
        .replacen("http://", "https://", 1);
    let play_count = json_i64(&playlist["playCount"])
        .or_else(|| json_i64(&playlist["playcount"]))
        .unwrap_or(0);
    let track_count = json_i64(&playlist["trackCount"])
        .or_else(|| json_i64(&playlist["songCount"]))
        .unwrap_or(0);
    json!({"id":id,"name":current_name,"picUrl":cover,"playCount":play_count,"trackCount":track_count})
}

pub struct NeteaseClient {
    http: FallbackHttp,
    /// 无共享 Jar 时的 csrf_token 回退值，歌词管理器等独立调用仍可使用
    csrf: String,
    /// AppState 的共享 Cookie Jar，首页预热后必须从这里重新读取 __csrf
    cookie_jar: Option<Arc<Jar>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeteaseSearchResult {
    pub id: u64,
    pub name: String,
    pub artists: Vec<String>,
    pub album: String,
    pub duration_ms: u64,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeteaseSongUrl {
    pub url: Option<String>,
    pub br: u64,
    pub size: u64,
    pub r#type: String,
    pub is_preview: bool,
    pub unavailable_reason: Option<NeteasePlaybackUnavailableReason>,
    pub level: Option<String>,
    pub content_md5: Option<String>,
    pub duration_ms: Option<u64>,
    pub song_id: Option<u64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NeteasePlaybackUnavailableReason {
    RequiresLogin,
    NoPermission,
    NoPlayUrl,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NeteaseLyrics {
    pub lrc: Option<String>,
    pub tlyric: Option<String>,
    pub yrc: Option<String>,
    pub ytlrc: Option<String>,
    pub romalrc: Option<String>,
}

impl NeteaseClient {
    pub fn with_transport(http: crate::api::transport::FallbackHttp) -> Self {
        Self {
            http,
            csrf: String::new(),
            cookie_jar: None,
        }
    }

    pub fn new(http: &Client) -> Self {
        Self::with_transport(FallbackHttp::new(http, "netease"))
    }

    pub fn with_fallback(http: &Client, fallback: &Client) -> Self {
        Self::with_transport(FallbackHttp::with_fallback(http, fallback, "netease"))
    }

    fn cookieless_client(bypass_proxy: bool) -> AppResult<Self> {
        // 克隆已有 Client 会共享 CookieProvider，因此匿名重试和听歌打卡都必须新建无 Jar 的传输通道
        let build = |no_proxy| {
            let builder = Client::builder()
                .user_agent(USER_AGENT)
                .connect_timeout(std::time::Duration::from_secs(10))
                .read_timeout(std::time::Duration::from_secs(30));
            crate::api::network::configure(builder, no_proxy).build()
        };
        Ok(Self::with_fallback(
            &build(bypass_proxy)?,
            &build(!bypass_proxy)?,
        ))
    }

    async fn fetch_home_request(&self, request: &HomeSectionRequest) -> AppResult<Value> {
        let url = format!("{BASE_URL}{}", request.path);
        if request.encrypted {
            return self.weapi_post(&url, &request.params).await;
        }
        let form: Vec<_> = request
            .params
            .as_object()
            .expect("home request parameters")
            .iter()
            .map(|(key, value)| {
                (
                    key.clone(),
                    value
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| value.to_string()),
                )
            })
            .collect();
        let response = self
            .send_with_fallback(|client| {
                client
                    .post(&url)
                    .header("User-Agent", EAPI_USER_AGENT)
                    .header("Referer", BASE_URL)
                    .form(&form)
            })
            .await?;
        parse_json_response(response, "netease home api").await
    }

    pub async fn get_home_section(&self, source: &str, bypass_proxy: bool) -> AppResult<Value> {
        let request = home_section_request(source)?;
        let logged_in = self.has_login();
        if request.requires_login && !logged_in {
            return Err(AppError::Api("NetEase home source requires login".into()));
        }
        match request.kind {
            HomeSectionKind::PrivateFm => {
                collect_private_fm(|| self.fetch_home_request(&request)).await
            }
            HomeSectionKind::RadarPlaylists => {
                if logged_in {
                    self.ensure_weapi_session().await;
                }
                let mut playlists = Vec::with_capacity(RADAR_PLAYLISTS.len());
                for definition in RADAR_PLAYLISTS {
                    let metadata_request = HomeSectionRequest {
                        params: radar_metadata_params(definition.0),
                        ..home_section_request(source)?
                    };
                    let body = self.fetch_home_request(&metadata_request).await.ok();
                    playlists.push(radar_playlist_summary(definition, body.as_ref()));
                }
                Ok(json!({"code":200,"playlists":playlists}))
            }
            HomeSectionKind::Raw => {
                let mut body = self.fetch_home_request(&request).await?;
                if should_retry_home_anonymously(source, logged_in, &body) {
                    body = Self::cookieless_client(bypass_proxy)?
                        .fetch_home_request(&request)
                        .await?;
                }
                // 前端按 Android 规则过滤有效条目后再取 30，保留原始数组避免提前截掉有效项
                validate_home_response(body)
            }
        }
    }

    /// 注入 WEAPI 使用的 csrf_token(取自 __csrf Cookie), 对齐 Android 行为
    pub fn with_csrf(mut self, csrf: String) -> Self {
        self.csrf = csrf;
        self
    }

    pub fn with_cookie_jar(mut self, cookie_jar: Arc<Jar>) -> Self {
        let url = BASE_URL.parse().expect("valid netease URL");
        let existing = cookie_jar.cookies(&url);
        let existing = existing
            .as_ref()
            .and_then(|header| header.to_str().ok())
            .unwrap_or("");
        let context = [
            ("os", "pc".to_string()),
            ("appver", "8.10.35".to_string()),
            ("__remember_me", "true".to_string()),
            ("NMTID", random_session_cookie()),
            ("_ntes_nuid", random_session_cookie()),
        ];
        for (name, value) in context {
            if !cookie_header_has_value(existing, name) {
                cookie_jar.add_cookie_str(
                    &format!("{name}={value}; Domain=music.163.com; Path=/"),
                    &url,
                );
            }
        }
        self.cookie_jar = Some(cookie_jar);
        self
    }

    pub(super) fn has_login(&self) -> bool {
        let Some(jar) = self.cookie_jar.as_ref() else {
            return false;
        };
        let url = BASE_URL.parse().expect("valid netease URL");
        jar.cookies(&url)
            .and_then(|header| {
                header
                    .to_str()
                    .ok()
                    .map(|value| cookie_header_has_value(value, "MUSIC_U"))
            })
            .unwrap_or(false)
    }

    fn csrf_token(&self) -> String {
        match self.cookie_jar.as_ref() {
            Some(cookie_jar) => crate::auth::cookie_jar::read_netease_csrf(cookie_jar),
            None => self.csrf.clone(),
        }
    }

    async fn send_with_fallback(
        &self,
        build: impl Fn(&Client) -> reqwest::RequestBuilder,
    ) -> AppResult<reqwest::Response> {
        Ok(self.http.send(build).await?)
    }

    /// 非幂等写请求专用：只在连接失败时兜底，避免超时重发造成重复提交
    async fn send_once_with_fallback(
        &self,
        build: impl Fn(&Client) -> reqwest::RequestBuilder,
    ) -> AppResult<reqwest::Response> {
        Ok(self.http.send_once(build).await?)
    }

    /// 访问一次站点首页，通常会下发 __csrf 等 Cookie，用于取流 code==301 后预热重试
    /// 对齐 Android NeteaseClient.ensureWeapiSession
    pub(super) async fn ensure_weapi_session(&self) {
        let _ = self
            .send_with_fallback(|client| {
                client
                    .get(BASE_URL)
                    .header("User-Agent", USER_AGENT)
                    .header("Referer", "https://music.163.com")
            })
            .await;
    }

    /// WEAPI POST 请求（幂等读接口）
    async fn weapi_post(&self, url: &str, params: &Value) -> AppResult<Value> {
        self.weapi_request(url, params, true).await
    }

    /// WEAPI POST 写接口（非幂等）：只在连接失败时兜底，避免超时重发造成重复提交
    async fn weapi_post_write(&self, url: &str, params: &Value) -> AppResult<Value> {
        self.weapi_request(url, params, false).await
    }

    /// WEAPI POST 公共实现；`idempotent` 决定传输层是否允许超时重试
    async fn weapi_request(&self, url: &str, params: &Value, idempotent: bool) -> AppResult<Value> {
        if self.has_login() && self.csrf_token().is_empty() {
            self.ensure_weapi_session().await;
            if self.csrf_token().is_empty() {
                return Err(AppError::Api(
                    "NetEase session preheat did not provide __csrf".into(),
                ));
            }
        }
        let json_str = serde_json::to_string(params)?;
        let (encrypted_params, enc_sec_key) = crypto::weapi_encrypt(&json_str);
        let csrf = self.csrf_token();

        let build = |client: &Client| {
            client
                .post(url)
                .query(&[("csrf_token", csrf.as_str())])
                .header("User-Agent", USER_AGENT)
                .header("Referer", "https://music.163.com")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .form(&[("params", &encrypted_params), ("encSecKey", &enc_sec_key)])
        };

        let resp = if idempotent {
            self.send_with_fallback(build).await?
        } else {
            self.send_once_with_fallback(build).await?
        };

        parse_json_response(resp, "netease weapi").await
    }

    /// 明文表单 POST（对齐 Android CryptoMode.API），带登录 Cookie
    async fn api_post(&self, url: &str, params: &[(&str, String)]) -> AppResult<Value> {
        let build = |client: &Client| {
            client
                .post(url)
                .header("User-Agent", USER_AGENT)
                .header("Referer", "https://music.163.com")
                .form(params)
        };
        let resp = self.send_with_fallback(build).await?;
        parse_json_response(resp, "netease api").await
    }

    async fn search_with_fallback(&self, params: &Value) -> AppResult<Value> {
        search_with_fallbacks(|endpoint| self.search_endpoint(endpoint, params)).await
    }

    async fn search_endpoint(&self, endpoint: SearchEndpoint, params: &Value) -> AppResult<Value> {
        match endpoint {
            SearchEndpoint::WebCloudsearch => {
                self.weapi_post(&format!("{BASE_URL}{CLOUDSEARCH_WEAPI_PATH}"), params)
                    .await
            }
            SearchEndpoint::PcCloudsearch => self.search_eapi_post(params).await,
            SearchEndpoint::LegacyWeb => {
                self.weapi_post(&format!("{BASE_URL}{LEGACY_SEARCH_WEAPI_PATH}"), params)
                    .await
            }
        }
    }

    fn build_search_eapi_request(client: &Client, encrypted: &str) -> reqwest::RequestBuilder {
        client
            .post(format!("{EAPI_BASE_URL}{CLOUDSEARCH_EAPI_PATH}"))
            .header("User-Agent", EAPI_USER_AGENT)
            .header("Referer", BASE_URL)
            .form(&[("params", encrypted)])
    }

    async fn search_eapi_post(&self, params: &Value) -> AppResult<Value> {
        let encrypted =
            crypto::eapi_encrypt(CLOUDSEARCH_EAPI_PATH, &serde_json::to_string(params)?);
        let response = self
            .send_with_fallback(|client| Self::build_search_eapi_request(client, &encrypted))
            .await?;
        parse_json_response(response, "netease eapi search").await
    }

    /// 探索页分类搜索（对齐 Android cloudsearch）：type 1 歌曲 / 1000 歌单 / 100 歌手
    pub async fn cloudsearch(
        &self,
        keyword: &str,
        search_type: u32,
        limit: u32,
        offset: u32,
    ) -> AppResult<Value> {
        let params = json!({
            "s": keyword,
            "type": search_type.to_string(),
            "limit": limit.to_string(),
            "offset": offset.to_string(),
            "total": "true"
        });
        self.search_with_fallback(&params).await
    }

    /// 歌曲评论（对齐 Android getSongCommentsCancellable）：
    /// sort 2 热门（游标 normalHot#偏移）/ 3 最新（必须沿用上一页游标）/ 99 推荐（游标为偏移）
    pub async fn get_song_comments(
        &self,
        song_id: u64,
        page: u32,
        page_size: u32,
        sort_type: u32,
        cursor: Option<&str>,
    ) -> AppResult<Value> {
        let page = page.max(1);
        let page_size = page_size.clamp(1, 100);
        let offset = u64::from(page - 1) * u64::from(page_size);
        let cursor = match sort_type {
            3 if page == 1 => "0".to_string(),
            3 => cursor
                .filter(|value| !value.is_empty())
                .ok_or_else(|| AppError::Api("newest comments need the previous cursor".into()))?
                .to_string(),
            99 => offset.to_string(),
            _ => format!("normalHot#{offset}"),
        };
        let sort_type = if matches!(sort_type, 3 | 99) {
            sort_type
        } else {
            2
        };
        self.api_post(
            &format!("{}/api/v2/resource/comments", BASE_URL),
            &[
                ("threadId", format!("R_SO_4_{song_id}")),
                ("pageNo", page.to_string()),
                ("pageSize", page_size.to_string()),
                ("sortType", sort_type.to_string()),
                ("cursor", cursor),
                ("showInner", "true".to_string()),
            ],
        )
        .await
    }

    /// 楼层回复（对齐 Android getSongCommentReplies），time 为上一页游标，首页 -1
    pub async fn get_song_comment_replies(
        &self,
        song_id: u64,
        parent_comment_id: u64,
        limit: u32,
        cursor: Option<&str>,
    ) -> AppResult<Value> {
        let params = json!({
            "threadId": format!("R_SO_4_{song_id}"),
            "parentCommentId": parent_comment_id.to_string(),
            "limit": limit.clamp(1, 100).to_string(),
            "time": cursor.filter(|value| !value.is_empty()).unwrap_or("-1"),
        });
        self.weapi_post(
            &format!("{}/weapi/resource/comment/floor/get", BASE_URL),
            &params,
        )
        .await
    }

    /// music.163.com 请求实际会带的全部 Cookie
    fn session_cookies(&self) -> HashMap<String, String> {
        let Some(jar) = self.cookie_jar.as_ref() else {
            return HashMap::new();
        };
        jar.cookies(&BASE_URL.parse().expect("valid netease URL"))
            .and_then(|header| header.to_str().ok().map(cookie_header_map))
            .unwrap_or_default()
    }

    /// 听歌打卡，计入网易云的最近播放与听歌排行（对齐 Android scrobbleSongCancellable）。
    /// 未登录或已不是 `account` 这个账号时直接跳过并返回 false；未被接收时返回错误交给调用方记录，
    /// 不能当作登录失效处理。
    /// 上传走新建的无 Jar 通道：Cookie 头必须与加密元数据里的设备配置一致，不能混进网页端的 os / appver
    pub async fn scrobble(
        &self,
        listen: &NeteaseScrobble,
        account: &str,
        device_name: &str,
        bypass_proxy: bool,
    ) -> AppResult<bool> {
        // 已换号的旧收听直接跳过，不能因为新账号预热失败而记成上报失败
        if self.scrobble_credentials(account).is_none() {
            return Ok(false);
        }
        if self.csrf_token().is_empty() {
            self.ensure_weapi_session().await;
            if self.csrf_token().is_empty() {
                return Err(AppError::Api(
                    "NetEase session preheat did not provide __csrf".into(),
                ));
            }
        }
        // 预热期间也可能换号，上传用的凭据要重新读取并核对
        let Some((music_u, cookies)) = self.scrobble_credentials(account) else {
            return Ok(false);
        };
        let identity = NeteaseScrobbleIdentity::new(music_u, cookies, device_name);
        let http = Self::cookieless_client(bypass_proxy)?.http;
        NeteaseScrobbleUploader::shared()
            .upload(&identity, listen, |request| scrobble::send(&http, request))
            .await?;
        Ok(true)
    }

    /// 收听是在 account 登录期间计的时；当前凭据仍属于它才返回 MUSIC_U 与整份 Cookie
    fn scrobble_credentials(&self, account: &str) -> Option<(String, HashMap<String, String>)> {
        let cookies = self.session_cookies();
        let music_u = cookies
            .get("MUSIC_U")
            .filter(|value| !value.trim().is_empty() && login_digest(value) == account)?
            .clone();
        Some((music_u, cookies))
    }

    /// 网页登录态（MUSIC_U）的摘要，写操作据此核对仍是同一账号；凭据本身不离开 Cookie Jar
    pub fn comment_account(&self) -> Option<String> {
        self.write_credentials()
            .map(|credentials| credentials.account)
    }

    /// 一次性取下 music.163.com 的全部 Cookie，账号摘要、Cookie 头和 csrf 出自同一份快照
    fn write_credentials(&self) -> Option<WriteCredentials> {
        let jar = self.cookie_jar.as_ref()?;
        let header = jar.cookies(&BASE_URL.parse().expect("valid netease URL"))?;
        let header = header.to_str().ok()?;
        let account = login_digest(cookie_header_value(header, "MUSIC_U")?);
        Some(WriteCredentials {
            account,
            csrf: cookie_header_value(header, "__csrf")
                .unwrap_or_default()
                .to_owned(),
            cookie_header: header.to_owned(),
        })
    }

    /// 以 `account` 的身份发 WEAPI 写请求：主通道和兜底通道都只带同一份凭据快照，不读共享 Jar；
    /// 发出前或换通道前发现已经换号、退出，就不再发送，按登录失效（301）返回给调用方
    async fn weapi_write_as(
        &self,
        account: &str,
        url: &str,
        params: impl FnOnce(&str) -> Value,
    ) -> AppResult<Value> {
        let current = || {
            self.write_credentials()
                .filter(|found| found.account == account)
        };
        let mut credentials = current();
        if credentials
            .as_ref()
            .is_some_and(|found| found.csrf.is_empty())
        {
            self.ensure_weapi_session().await;
            credentials = current();
        }
        let Some(credentials) = credentials else {
            return Ok(account_switched_response());
        };
        if credentials.csrf.is_empty() {
            return Err(AppError::Api(
                "NetEase session preheat did not provide __csrf".into(),
            ));
        }
        let json_str = serde_json::to_string(&params(&credentials.csrf))?;
        let (encrypted_params, enc_sec_key) = crypto::weapi_encrypt(&json_str);
        let build = |client: &Client| {
            client
                .post(url)
                .query(&[("csrf_token", credentials.csrf.as_str())])
                .header(reqwest::header::COOKIE, credentials.cookie_header.as_str())
                .header("User-Agent", USER_AGENT)
                .header("Referer", "https://music.163.com")
                .header("Content-Type", "application/x-www-form-urlencoded")
                .form(&[("params", &encrypted_params), ("encSecKey", &enc_sec_key)])
        };
        let same_account = || self.comment_account().as_deref() == Some(account);
        match self.http.send_once_if(build, same_account).await {
            Ok(response) => parse_json_response(response, "netease weapi").await,
            // 只有连接都没建立（确认没发出去）才按换号处理；已发出却等不到响应时结果未知，原样报错让用户核对
            Err(error) if error.is_connect() && !same_account() => Ok(account_switched_response()),
            Err(error) => Err(error.into()),
        }
    }

    /// 发表评论 / 回复（对齐 Android sendSongComment）：没有幂等键，只发一次，结果不确定时交给用户核对；
    /// 只以取令牌前核对过的 `account` 身份发出
    pub async fn send_song_comment(
        &self,
        account: &str,
        song_id: u64,
        content: &str,
        reply_to: Option<u64>,
        check_token: &str,
    ) -> AppResult<Value> {
        let path = match reply_to {
            Some(_) => "weapi/v1/resource/comments/reply",
            None => "weapi/resource/comments/add",
        };
        self.weapi_write_as(account, &format!("{BASE_URL}/{path}"), |csrf| {
            let mut params = json!({
                "threadId": format!("R_SO_4_{song_id}"),
                "content": content,
                "checkToken": check_token,
                "csrf_token": csrf,
            });
            if let Some(comment_id) = reply_to {
                params["commentId"] = json!(comment_id.to_string());
            }
            params
        })
        .await
    }

    /// 评论点赞 / 取消点赞（对齐 Android setSongCommentLiked）
    pub async fn set_song_comment_liked(
        &self,
        account: &str,
        song_id: u64,
        comment_id: u64,
        liked: bool,
        check_token: &str,
    ) -> AppResult<Value> {
        let action = if liked { "like" } else { "unlike" };
        self.weapi_write_as(
            account,
            &format!("{BASE_URL}/weapi/v1/comment/{action}"),
            |csrf| {
                json!({
                    "threadId": format!("R_SO_4_{song_id}"),
                    "commentId": comment_id.to_string(),
                    "like": liked,
                    "checkToken": check_token,
                    "csrf_token": csrf,
                })
            },
        )
        .await
    }

    /// 搜索歌曲
    pub async fn search(
        &self,
        keyword: &str,
        limit: u32,
        offset: u32,
    ) -> AppResult<Vec<NeteaseSearchResult>> {
        let params = json!({
            "s": keyword,
            "type": "1",
            "limit": limit.to_string(),
            "offset": offset.to_string(),
            "total": "true"
        });

        let body = self.search_with_fallback(&params).await?;
        if body["result"]["songs"].is_null() {
            return Err(AppError::Api("No search results".into()));
        }
        Ok(parse_search_songs(&body))
    }

    /// 与 Android 使用同一 EAPI 取流入口
    pub async fn get_song_url(&self, song_id: u64, quality: &str) -> AppResult<NeteaseSongUrl> {
        let level = match quality {
            "standard" => "standard",
            "high" | "higher" => "higher",
            "exhigh" => "exhigh",
            "lossless" => "lossless",
            "hires" => "hires",
            "jyeffect" => "jyeffect",
            "sky" => "sky",
            "jymaster" => "jymaster",
            _ => "exhigh",
        };

        let params = json!({
            "ids": format!("[{}]", song_id),
            "level": level,
            "encodeType": "flac"
        });

        log::debug!(target: "netease", "get_song_url: id={}, level={}", song_id, level);

        let mut body = self.song_url_eapi_post(&params).await?;

        log::debug!(target: "netease", "song url response code: {:?}", body["code"]);

        // code==301 多见于登录态 __csrf 会话失效；预热首页后重试一次，对齐 Android getSongDownloadUrl
        if json_i64(&body["code"]) == Some(301) && self.has_login() {
            log::debug!(target: "netease", "song url code 301, warming session then retrying once");
            self.ensure_weapi_session().await;
            body = self.song_url_eapi_post(&params).await?;
            log::debug!(target: "netease", "song url retry response code: {:?}", body["code"]);
        }

        let result = parse_song_url_response(&body);
        // 问题报告只收 INFO 以上：只播 30 秒时要能区分是接口给了试听片段（登录失效 / 无会员）还是播放端提前结束
        if result.is_preview || result.url.is_none() {
            log::info!(
                target: "netease",
                "song url degraded: id={song_id}, requested={level}, returned={:?}, preview={}, has_url={}, reason={:?}, logged_in={}, code={:?}",
                result.level,
                result.is_preview,
                result.url.is_some(),
                result.unavailable_reason,
                self.has_login(),
                body["code"],
            );
        } else {
            log::debug!(target: "netease", "song url result: has_url=true, br={}", result.br);
        }
        Ok(result)
    }

    fn build_song_url_eapi_request(client: &Client, encrypted: &str) -> reqwest::RequestBuilder {
        client
            .post(format!("{EAPI_BASE_URL}{SONG_URL_PATH}"))
            .header("User-Agent", EAPI_USER_AGENT)
            .header("Referer", BASE_URL)
            .form(&[("params", encrypted)])
    }

    async fn song_url_eapi_post(&self, params: &Value) -> AppResult<Value> {
        let body = serde_json::to_string(params)?;
        let encrypted = crypto::eapi_encrypt(SONG_URL_PATH, &body);
        // 取流、歌词、专辑详情、心动模式走 fetch_json：HTTP/2 流被重置时改用 HTTP/1.1 重发，
        // 与 Android 开启 retryHttp1OnStreamReset 的接口一致
        self.http
            .fetch_json(
                |client| Self::build_song_url_eapi_request(client, &encrypted),
                "netease eapi playback",
            )
            .await
    }

    /// 获取歌词（plain API，无需加密，最可靠）
    pub async fn get_lyrics(&self, song_id: u64) -> AppResult<NeteaseLyrics> {
        // 使用 v1 端点获取逐字歌词支持
        // tv/yv/ytv 显式请求翻译、逐字与翻译逐字字段；网易云在省略或传 0
        // 时可能省略 romalrc/ytlrc，导致音译链路只能偶发命中
        let url = format!(
            "{}/api/song/lyric/v1?id={}&cp=false&lv=0&tv=1&rv=0&kv=0&yv=1&ytv=1&yrv=0",
            BASE_URL, song_id
        );

        log::debug!(target: "netease", "get_lyrics: id={}", song_id);

        let build = |client: &Client| {
            client
                .get(&url)
                .header("User-Agent", USER_AGENT)
                .header("Referer", "https://music.163.com")
        };

        let mut body: Value = self
            .http
            .fetch_json(build, "netease lyrics")
            .await
            .inspect_err(|error| {
                log::error!(target: "netease", "lyrics response invalid: {}", error);
            })?;

        // 登录态失效时接口会返回 301；预热首页让 __csrf/会话恢复后只重试一次，
        // 避免把临时鉴权过期误报成无歌词
        if body["code"].as_i64() == Some(301) {
            self.ensure_weapi_session().await;
            body = self.http.fetch_json(build, "netease lyrics retry").await?;
        }

        let code = body["code"].as_i64().unwrap_or(-1);
        log::debug!(target: "netease", "lyrics response code={}, has_lrc={}, has_tlyric={}, has_yrc={}, has_romalrc={}",
            code,
            body["lrc"]["lyric"].is_string(),
            body["tlyric"]["lyric"].is_string(),
            body["yrc"]["lyric"].is_string(),
            body["romalrc"]["lyric"].is_string(),
        );

        if code != 200 {
            return Err(AppError::Api(format!("Lyrics API code: {}", code)));
        }

        Ok(NeteaseLyrics {
            lrc: body["lrc"]["lyric"].as_str().map(String::from),
            tlyric: body["tlyric"]["lyric"].as_str().map(String::from),
            yrc: body["yrc"]["lyric"].as_str().map(String::from),
            ytlrc: body["ytlrc"]["lyric"].as_str().map(String::from),
            romalrc: body["romalrc"]["lyric"].as_str().map(String::from),
        })
    }

    /// 获取歌曲详情
    pub async fn get_song_detail(&self, song_ids: &[u64]) -> AppResult<Value> {
        let c: Vec<Value> = song_ids.iter().map(|id| json!({"id": id})).collect();
        let params = json!({
            "c": serde_json::to_string(&c).unwrap_or_default(),
            "ids": serde_json::to_string(&song_ids).unwrap_or_default()
        });

        self.weapi_post(&format!("{}/weapi/v3/song/detail", BASE_URL), &params)
            .await
    }

    /// 获取歌单详情
    pub async fn get_playlist(&self, playlist_id: u64) -> AppResult<Value> {
        let params = json!({
            "id": playlist_id.to_string(),
            "n": 100000,
            "s": 8
        });

        self.weapi_post(&format!("{}/weapi/v3/playlist/detail", BASE_URL), &params)
            .await
    }

    // 需要登录的 API
    /// 获取当前登录用户信息
    pub async fn get_user_account(&self) -> AppResult<Value> {
        self.weapi_post(
            &format!("{}/weapi/w/nuser/account/get", BASE_URL),
            &json!({}),
        )
        .await
    }

    /// 获取用户自建和收藏的全部歌单
    pub async fn get_user_playlists(&self, uid: u64) -> AppResult<Value> {
        self.weapi_post(
            &format!("{}/weapi/user/playlist", BASE_URL),
            &user_playlist_params(uid),
        )
        .await
    }

    /// 个性化推荐歌单（需登录）
    pub async fn get_recommended_playlists(&self, limit: u32) -> AppResult<Value> {
        self.weapi_post(
            &format!("{}/weapi/personalized/playlist", BASE_URL),
            &json!({ "limit": limit.to_string() }),
        )
        .await
    }

    /// 每日推荐歌曲（需登录）
    pub async fn get_recommended_songs(&self) -> AppResult<Value> {
        self.weapi_post(
            &format!("{}/weapi/v3/discovery/recommend/songs", BASE_URL),
            &json!({}),
        )
        .await
    }

    /// 精品歌单（按分类）
    pub async fn get_high_quality_playlists(&self, cat: &str, limit: u32) -> AppResult<Value> {
        self.weapi_post(
            &format!("{}/weapi/playlist/highquality/list", BASE_URL),
            &json!({
                "cat": cat,
                "limit": limit,
                "lasttime": 0,
                "total": true
            }),
        )
        .await
    }

    /// 用户喜欢的歌曲 ID 列表
    pub async fn get_liked_song_ids(&self, uid: u64) -> AppResult<Value> {
        self.weapi_post(
            &format!("{}/weapi/song/like/get", BASE_URL),
            &json!({ "uid": uid.to_string() }),
        )
        .await
    }

    /// 喜欢/取消喜欢歌曲
    pub async fn like_song(&self, song_id: u64, like: bool) -> AppResult<Value> {
        self.weapi_post_write(
            &format!("{BASE_URL}{SONG_LIKE_PATH}"),
            &song_like_params(song_id, like),
        )
        .await
    }

    /// 同步歌单时的红心回退：只以同步开始时核对过的 `account` 身份发出
    pub async fn like_song_as(&self, account: &str, song_id: u64) -> AppResult<Value> {
        let params = song_like_params(song_id, true);
        self.weapi_write_as(account, &format!("{BASE_URL}{SONG_LIKE_PATH}"), |_| params)
            .await
    }

    /// 往自己的歌单添加歌曲（对齐 Android addSongsToPlaylist）。没有幂等键，只在连接失败时换通道；
    /// `check_token` 是遇到 524 后取的易盾令牌；只以同步开始时核对过的 `account` 身份发出
    pub async fn add_playlist_tracks(
        &self,
        account: &str,
        playlist_id: u64,
        song_ids: &[u64],
        check_token: Option<&str>,
    ) -> AppResult<Value> {
        let params =
            super::playlist_sync::playlist_add_tracks_params(playlist_id, song_ids, check_token)?;
        self.weapi_write_as(
            account,
            &format!("{BASE_URL}{PLAYLIST_TRACKS_PATH}"),
            |_| params,
        )
        .await
    }

    /// 下载和在线播放使用同一个 EAPI 入口
    pub async fn get_song_download_url(
        &self,
        song_id: u64,
        quality: &str,
    ) -> AppResult<NeteaseSongUrl> {
        self.get_song_url(song_id, quality).await
    }

    /// 关注歌手列表使用 Android 相同的 WEAPI 分页入口
    pub async fn get_followed_artists(&self, offset: u32, limit: u32) -> AppResult<Value> {
        self.weapi_post(
            &format!("{}/weapi/artist/sublist", BASE_URL),
            &json!({ "offset": offset, "limit": limit.clamp(1, 100), "total": true }),
        )
        .await
    }

    /// 歌手头部信息 (对齐 Android getArtistDetail: /api/artist/head/info/get)
    pub async fn get_artist_detail(&self, artist_id: u64) -> AppResult<Value> {
        let resp = self
            .send_with_fallback(|client| {
                client
                    .post(format!("{}/api/artist/head/info/get", BASE_URL))
                    .header("User-Agent", USER_AGENT)
                    .header("Referer", "https://music.163.com")
                    .form(&[("id", artist_id.to_string())])
            })
            .await?;
        parse_json_response(resp, "netease artist detail").await
    }

    /// 歌手专辑列表 (对齐 Android getArtistAlbums: /api/artist/albums/{id})
    pub async fn get_artist_albums(
        &self,
        artist_id: u64,
        offset: u32,
        limit: u32,
    ) -> AppResult<Value> {
        let resp = self
            .send_with_fallback(|client| {
                client
                    .post(format!("{}/api/artist/albums/{}", BASE_URL, artist_id))
                    .header("User-Agent", USER_AGENT)
                    .header("Referer", "https://music.163.com")
                    .form(&[
                        ("limit", limit.to_string()),
                        ("offset", offset.to_string()),
                        ("total", "true".into()),
                    ])
            })
            .await?;
        parse_json_response(resp, "netease artist albums").await
    }

    /// 歌手全部歌曲 (对齐 Android getArtistSongs: /api/v1/artist/songs)
    pub async fn get_artist_songs(
        &self,
        artist_id: u64,
        order: &str,
        offset: u32,
        limit: u32,
    ) -> AppResult<Value> {
        let resp = self
            .send_with_fallback(|client| {
                client
                    .post(format!("{}/api/v1/artist/songs", BASE_URL))
                    .header("User-Agent", USER_AGENT)
                    .header("Referer", "https://music.163.com")
                    .form(&[
                        ("id", artist_id.to_string()),
                        ("private_cloud", "true".into()),
                        ("work_type", "1".into()),
                        ("order", order.to_string()),
                        ("offset", offset.to_string()),
                        ("limit", limit.to_string()),
                    ])
            })
            .await?;
        parse_json_response(resp, "netease artist songs").await
    }

    /// 获取专辑详情
    pub async fn get_album_detail(&self, album_id: u64) -> AppResult<Value> {
        self.http
            .fetch_json(
                |client| {
                    client
                        .get(format!("{}/api/v1/album/{}", BASE_URL, album_id))
                        .header("User-Agent", USER_AGENT)
                        .header("Referer", "https://music.163.com")
                },
                "netease album detail",
            )
            .await
    }

    /// 获取精品歌单分类标签
    pub async fn get_high_quality_tags(&self) -> AppResult<Value> {
        self.weapi_post(
            &format!("{}/weapi/playlist/highquality/tags", BASE_URL),
            &json!({}),
        )
        .await
    }

    /// 获取用户收藏的专辑列表
    pub async fn get_user_stared_albums(&self, offset: u32, limit: u32) -> AppResult<Value> {
        let params = json!({
            "offset": offset.to_string(),
            "limit": limit.to_string(),
            "total": "true",
            "csrf_token": ""
        });
        self.weapi_post(&format!("{}/weapi/album/sublist", BASE_URL), &params)
            .await
    }

    /// 云盘单页（对齐 Android getCloudSongsCancellable）；没登录直接报需要登录，不发请求
    pub async fn get_cloud_page(&self, offset: u32) -> AppResult<super::cloud::NeteaseCloudPage> {
        use super::cloud;
        if !self.has_login() {
            return Err(cloud::cloud_login_required());
        }
        let params = cloud::cloud_page_params(offset, cloud::CLOUD_PAGE_SIZE)?;
        let body = self
            .weapi_post(&format!("{BASE_URL}{}", cloud::CLOUD_PAGE_PATH), &params)
            .await?;
        cloud::parse_cloud_page(&body, offset)
    }

    /// 歌曲百科；`None` 表示接口可达但这首歌没有百科资料
    pub async fn get_song_encyclopedia(
        &self,
        song_id: u64,
    ) -> AppResult<Option<super::encyclopedia::SongEncyclopedia>> {
        if song_id == 0 {
            return Err(AppError::Api("NetEase song id must be positive".into()));
        }
        super::encyclopedia::load_song_encyclopedia(song_id, |request| {
            self.encyclopedia_get(request)
        })
        .await
    }

    /// 只问曲风、情绪标签与速度，一次请求；百科页用 [`Self::get_song_encyclopedia`]
    pub async fn get_song_music_info(
        &self,
        song_id: u64,
    ) -> AppResult<Option<super::encyclopedia::EncyclopediaMusicInfo>> {
        super::encyclopedia::load_music_info(song_id, |request| self.encyclopedia_get(request))
            .await
    }

    pub async fn get_song_duration_ms(
        &self,
        song_id: u64,
    ) -> AppResult<super::encyclopedia::SongDuration> {
        super::encyclopedia::load_song_duration_ms(song_id, |request| {
            self.encyclopedia_get(request)
        })
        .await
    }

    async fn encyclopedia_get(
        &self,
        request: super::encyclopedia::EncyclopediaRequest,
    ) -> AppResult<Value> {
        let (path, query) = request.path_and_query();
        let url = format!("{BASE_URL}{path}");
        let response = self
            .send_with_fallback(|client| {
                client
                    .get(&url)
                    .query(&query)
                    .header("User-Agent", USER_AGENT)
                    .header("Referer", BASE_URL)
            })
            .await?;
        parse_json_response(response, "netease encyclopedia").await
    }

    /// 「我喜欢的音乐」歌单 id，心动模式请求必须带真实 id，不能用 0 占位
    pub async fn get_liked_playlist(&self, uid: u64) -> AppResult<super::playmode::LikedPlaylist> {
        let body = self.get_user_playlists(uid).await?;
        Ok(super::playmode::parse_liked_playlist(&body, uid))
    }

    /// 心动模式单页推荐（对齐 Android getPlaymodeIntelligenceListCancellable）。
    /// 只能走 eapi：明文 POST 只回空 body，api 模式有额外校验；已登录却回 301 时预热会话重试一次
    pub async fn get_playmode_intelligence(
        &self,
        song_id: u64,
        playlist_id: u64,
        start_music_id: u64,
        count: u32,
    ) -> AppResult<Value> {
        let params = json!({
            "songId": song_id.to_string(),
            "type": "fromPlayOne",
            "playlistId": playlist_id.to_string(),
            "startMusicId": start_music_id.to_string(),
            "count": count.clamp(1, super::playmode::PLAYMODE_PAGE_SIZE).to_string(),
        });
        let mut body = self.playmode_eapi_post(&params).await?;
        if json_i64(&body["code"]) == Some(301) && self.has_login() {
            self.ensure_weapi_session().await;
            body = self.playmode_eapi_post(&params).await?;
        }
        Ok(body)
    }

    async fn playmode_eapi_post(&self, params: &Value) -> AppResult<Value> {
        let encrypted = crypto::eapi_encrypt(PLAYMODE_EAPI_PATH, &serde_json::to_string(params)?);
        self.http
            .fetch_json(
                |client| {
                    client
                        .post(format!("{EAPI_BASE_URL}{PLAYMODE_EAPI_PATH}"))
                        .header("User-Agent", EAPI_USER_AGENT)
                        .header("Referer", BASE_URL)
                        .form(&[("params", encrypted.as_str())])
                },
                "netease eapi playmode",
            )
            .await
    }
}

/// 一次取完，不翻页：歌单多的用户，后面收藏的歌单不能被截掉
const USER_PLAYLIST_LIMIT: u32 = 1000;

fn user_playlist_params(uid: u64) -> Value {
    json!({
        "uid": uid.to_string(),
        "offset": "0",
        "limit": USER_PLAYLIST_LIMIT.to_string(),
        "includeVideo": "true"
    })
}

/// 与 api-enhanced 的 like 模块和 Android buildSongLikeParams 一致：like 是 JSON 布尔值
fn song_like_params(song_id: u64, like: bool) -> Value {
    json!({
        "alg": "itembased",
        "trackId": song_id.to_string(),
        "like": like,
        "time": "3"
    })
}

fn parse_song_url_response(body: &Value) -> NeteaseSongUrl {
    let root_code = json_i64(&body["code"]).unwrap_or(-1);
    if root_code == 301 {
        return unavailable_song_url(NeteasePlaybackUnavailableReason::RequiresLogin);
    }
    if root_code != 200 {
        return unavailable_song_url(NeteasePlaybackUnavailableReason::Unknown);
    }

    let data = match &body["data"] {
        Value::Array(values) => values.first(),
        Value::Object(_) => Some(&body["data"]),
        _ => None,
    };
    let Some(data) = data else {
        return unavailable_song_url(NeteasePlaybackUnavailableReason::NoPlayUrl);
    };

    // 对齐 Android PlayerUrlResolver：网易云偶尔返回 http 直链，统一改走 https
    let url = clean_json_string(&data["url"]).map(|url| match url.strip_prefix("http://") {
        Some(rest) => format!("https://{rest}"),
        None => url,
    });
    let unavailable_reason = if url.is_none() {
        let data_code = json_i64(&data["code"]).unwrap_or(-1);
        let cannot_listen_reason = data["freeTrialPrivilege"]["cannotListenReason"]
            .as_i64()
            .or_else(|| {
                data["freeTrialPrivilege"]["cannotListenReason"]
                    .as_str()
                    .and_then(|value| value.parse::<i64>().ok())
            });
        let fee = json_i64(&data["fee"]).unwrap_or(0);
        Some(
            if data_code == 404 || cannot_listen_reason == Some(1) || fee > 0 {
                NeteasePlaybackUnavailableReason::NoPermission
            } else {
                NeteasePlaybackUnavailableReason::NoPlayUrl
            },
        )
    } else {
        None
    };

    NeteaseSongUrl {
        url,
        br: ["br", "bitrate", "bitrateKbps"]
            .iter()
            .map(|field| json_u64(&data[*field]))
            .find(|value| *value > 0)
            .map(|value| if value < 10_000 { value * 1_000 } else { value })
            .unwrap_or(0),
        size: json_u64(&data["size"]),
        r#type: clean_json_string(&data["type"]).unwrap_or_else(|| "mp3".into()),
        is_preview: data
            .get("freeTrialInfo")
            .is_some_and(|value| !value.is_null()),
        unavailable_reason,
        level: clean_json_string(&data["level"]),
        content_md5: clean_json_string(&data["md5"])
            .filter(|value| value.len() == 32 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .map(|value| value.to_lowercase()),
        duration_ms: positive_json_u64(&data["time"]),
        song_id: positive_json_u64(&data["id"]),
    }
}

fn unavailable_song_url(reason: NeteasePlaybackUnavailableReason) -> NeteaseSongUrl {
    NeteaseSongUrl {
        url: None,
        br: 0,
        size: 0,
        r#type: "mp3".into(),
        is_preview: false,
        unavailable_reason: Some(reason),
        level: None,
        content_md5: None,
        duration_ms: None,
        song_id: None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SearchEndpoint {
    WebCloudsearch,
    /// PC 端 eapi cloudsearch 未登录也可用，结果结构相同
    PcCloudsearch,
    LegacyWeb,
}

#[derive(Debug)]
enum SearchAttempt {
    Ready(Value),
    /// 风控或限流：换接口也会被拦，再发请求只会延长限制
    Blocked(NeteaseApiFailure),
    /// 请求失败、业务码被拒（典型是未登录的 50000005）或密文解不开，可以换下一个接口
    Unusable(AppError),
}

fn classify_search_response(response: AppResult<Value>) -> SearchAttempt {
    let body = match response.and_then(decode_abroad_search_body) {
        Ok(body) => body,
        Err(error) => return SearchAttempt::Unusable(error),
    };
    if let Some(failure) = netease_api_failure(&body) {
        return if failure.kind.blocks_retry() {
            SearchAttempt::Blocked(failure)
        } else {
            SearchAttempt::Unusable(failure.into())
        };
    }
    // 无匹配时 result 可能整体缺失，按空结果处理而不是当作失败
    match &body["result"] {
        Value::Object(_) | Value::Null => SearchAttempt::Ready(body),
        _ => SearchAttempt::Unusable(AppError::Api(
            "netease search returned an unreadable result".into(),
        )),
    }
}

/// 每个响应先解开海外出口的密文（#796）；网页搜索不可用时依次回退 PC eapi 与旧版 search/get，
/// 风控、限流直接报错不再回退（对齐 Android searchSongsCancellable）。全部失败时报主请求的原因
async fn search_with_fallbacks<F, Fut>(mut fetch: F) -> AppResult<Value>
where
    F: FnMut(SearchEndpoint) -> Fut,
    Fut: Future<Output = AppResult<Value>>,
{
    let primary_error = match classify_search_response(fetch(SearchEndpoint::WebCloudsearch).await)
    {
        SearchAttempt::Ready(body) => return Ok(body),
        SearchAttempt::Blocked(failure) => return Err(failure.into()),
        SearchAttempt::Unusable(error) => error,
    };
    for endpoint in [SearchEndpoint::PcCloudsearch, SearchEndpoint::LegacyWeb] {
        match classify_search_response(fetch(endpoint).await) {
            SearchAttempt::Ready(body) => {
                log::debug!(target: "netease", "search served by {endpoint:?} fallback");
                return Ok(body);
            }
            SearchAttempt::Blocked(failure) => return Err(failure.into()),
            SearchAttempt::Unusable(error) => {
                log::debug!(target: "netease", "search {endpoint:?} fallback unusable: {error}")
            }
        }
    }
    Err(primary_error)
}

/// 同时兼容 cloudsearch（ar/al/dt）与旧版 search/get（artists/album/duration）的歌曲结构
fn parse_search_songs(body: &Value) -> Vec<NeteaseSearchResult> {
    let Some(songs) = body["result"]["songs"].as_array() else {
        return Vec::new();
    };
    songs
        .iter()
        .filter_map(|song| {
            let artists = song["ar"]
                .as_array()
                .or_else(|| song["artists"].as_array())?;
            let album = if song["al"].is_object() {
                &song["al"]
            } else {
                &song["album"]
            };
            Some(NeteaseSearchResult {
                id: song["id"].as_u64()?,
                name: song["name"].as_str()?.to_string(),
                artists: artists
                    .iter()
                    .filter_map(|artist| artist["name"].as_str().map(String::from))
                    .collect(),
                album: album["name"].as_str().unwrap_or("").to_string(),
                duration_ms: song["dt"]
                    .as_u64()
                    .or_else(|| song["duration"].as_u64())
                    .unwrap_or(0),
                cover_url: album["picUrl"]
                    .as_str()
                    .filter(|url| !url.is_empty())
                    .map(String::from),
            })
        })
        .collect()
}

fn clean_json_string(value: &Value) -> Option<String> {
    let value = value.as_str()?.trim();
    (!value.is_empty() && !value.eq_ignore_ascii_case("null")).then(|| value.to_string())
}

fn json_u64(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|value| value.parse::<u64>().ok()))
        .unwrap_or(0)
}

pub(super) fn json_i64(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|value| value.trim().parse().ok()))
}

fn positive_json_u64(value: &Value) -> Option<u64> {
    let value = json_u64(value);
    (value > 0).then_some(value)
}

fn random_session_cookie() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// 写请求用的一份网页凭据快照
struct WriteCredentials {
    account: String,
    csrf: String,
    cookie_header: String,
}

/// 登录 Cookie 的摘要，用来核对是不是同一个账号，又不必把凭据本身传出去
fn login_digest(music_u: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(music_u.as_bytes()))
}

/// 写请求发出前已经换号或退出：与网易云的登录失效同样处理
fn account_switched_response() -> Value {
    json!({"code": 301, "message": "NetEase account changed before the write was sent"})
}

fn cookie_header_map(header: &str) -> HashMap<String, String> {
    header
        .split(';')
        .filter_map(|item| item.trim().split_once('='))
        .map(|(key, value)| (key.trim().to_string(), value.trim().to_string()))
        .collect()
}

fn cookie_header_has_value(header: &str, name: &str) -> bool {
    cookie_header_value(header, name).is_some()
}

fn cookie_header_value<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    header
        .split(';')
        .filter_map(|item| item.trim().split_once('='))
        .find(|(key, value)| *key == name && !value.trim().is_empty())
        .map(|(_, value)| value.trim())
}

#[cfg(test)]
mod tests {
    use super::{
        parse_song_url_response, song_like_params, user_playlist_params, NeteaseClient,
        NeteasePlaybackUnavailableReason, SONG_LIKE_PATH,
    };
    use crate::api::transport::FallbackHttp;
    use reqwest::cookie::Jar;
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn user_playlists_are_requested_in_one_large_page() {
        assert_eq!(
            user_playlist_params(42),
            json!({ "uid": "42", "offset": "0", "limit": "1000", "includeVideo": "true" })
        );
    }

    #[test]
    fn weapi_csrf_uses_latest_value_from_shared_cookie_jar() {
        let jar = Arc::new(Jar::default());
        let http = reqwest::Client::builder()
            .cookie_provider(jar.clone())
            .build()
            .unwrap();
        let url = "https://music.163.com/".parse().unwrap();
        jar.add_cookie_str("__csrf=before; Domain=music.163.com; Path=/", &url);
        let client = NeteaseClient::with_transport(FallbackHttp::new(&http, "test"))
            .with_csrf("fallback".into())
            .with_cookie_jar(jar.clone());

        assert_eq!(client.csrf_token(), "before");
        jar.add_cookie_str("__csrf=after; Domain=music.163.com; Path=/", &url);
        assert_eq!(client.csrf_token(), "after");
    }

    #[test]
    fn song_like_uses_the_radio_like_endpoint_with_a_boolean_flag() {
        assert_eq!(SONG_LIKE_PATH, "/weapi/radio/like");
        assert_eq!(
            song_like_params(42, true),
            json!({"alg":"itembased","trackId":"42","like":true,"time":"3"})
        );
        assert_eq!(song_like_params(42, false)["like"], json!(false));
    }

    #[test]
    fn comment_account_follows_the_login_cookie_without_exposing_it() {
        let jar = Arc::new(Jar::default());
        let http = reqwest::Client::builder()
            .cookie_provider(jar.clone())
            .build()
            .unwrap();
        let url = "https://music.163.com/".parse().unwrap();
        let account = || {
            NeteaseClient::with_transport(FallbackHttp::new(&http, "test"))
                .with_cookie_jar(jar.clone())
                .comment_account()
        };
        assert_eq!(account(), None);
        jar.add_cookie_str("MUSIC_U=fixture-a; Domain=music.163.com; Path=/", &url);
        let first = account().unwrap();
        assert!(!first.contains("fixture-a"));
        assert_eq!(account().as_deref(), Some(first.as_str()));
        jar.add_cookie_str("MUSIC_U=fixture-b; Domain=music.163.com; Path=/", &url);
        assert_ne!(account().unwrap(), first);
        assert_eq!(
            NeteaseClient::with_transport(FallbackHttp::new(&http, "test")).comment_account(),
            None
        );
    }

    #[tokio::test]
    async fn signed_out_scrobble_is_skipped_before_any_request() {
        // 指向不可路由的代理：只要发出任何请求就会报错，而不是返回 Ok(false)
        let http = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
            .build()
            .unwrap();
        let listen = super::NeteaseScrobble::new(186016, 60, 240, true).unwrap();
        let jar = Arc::new(Jar::default());
        let client = NeteaseClient::with_transport(FallbackHttp::new(&http, "test"))
            .with_cookie_jar(jar.clone());

        assert!(!client
            .scrobble(&listen, "account", "Mac mini", true)
            .await
            .unwrap());
        let without_jar = NeteaseClient::with_transport(FallbackHttp::new(&http, "test"));
        assert!(!without_jar
            .scrobble(&listen, "account", "Mac mini", true)
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn a_scrobble_timed_under_another_account_is_skipped_before_any_upload() {
        // 指向不可路由的代理：只要发出任何请求就会报错，而不是返回 Ok(false)
        let http = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
            .build()
            .unwrap();
        let listen = super::NeteaseScrobble::new(186016, 60, 240, true).unwrap();
        let jar = Arc::new(Jar::default());
        let url = "https://music.163.com/".parse().unwrap();
        jar.add_cookie_str("MUSIC_U=fixture-a; Domain=music.163.com; Path=/", &url);
        jar.add_cookie_str("__csrf=csrf; Domain=music.163.com; Path=/", &url);
        let client = NeteaseClient::with_transport(FallbackHttp::new(&http, "test"))
            .with_cookie_jar(jar.clone());
        let account_a = client.comment_account().unwrap();
        jar.add_cookie_str("MUSIC_U=fixture-b; Domain=music.163.com; Path=/", &url);

        assert!(!client
            .scrobble(&listen, &account_a, "Mac mini", true)
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn signed_out_cloud_page_reports_login_required_before_any_request() {
        let http = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
            .build()
            .unwrap();
        let client = NeteaseClient::with_transport(FallbackHttp::new(&http, "test"))
            .with_cookie_jar(Arc::new(Jar::default()));

        let error = client.get_cloud_page(0).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("API error: {}", super::super::cloud::CLOUD_LOGIN_REQUIRED)
        );
    }

    #[tokio::test]
    async fn encyclopedia_rejects_an_empty_song_id_before_any_request() {
        let http = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
            .build()
            .unwrap();
        let client = NeteaseClient::with_transport(FallbackHttp::new(&http, "test"));

        assert!(client
            .get_song_encyclopedia(0)
            .await
            .unwrap_err()
            .to_string()
            .contains("song id"));
    }

    #[tokio::test]
    async fn scrobble_stops_when_the_session_preheat_cannot_provide_csrf() {
        // 预热请求只会打到本机拒绝连接的代理上，拿不到 __csrf 就不再上传日志
        let http = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
            .build()
            .unwrap();
        let listen = super::NeteaseScrobble::new(186016, 60, 240, true).unwrap();
        let jar = Arc::new(Jar::default());
        let url = "https://music.163.com/".parse().unwrap();
        jar.add_cookie_str("MUSIC_U=fixture; Domain=music.163.com; Path=/", &url);
        let client =
            NeteaseClient::with_transport(FallbackHttp::new(&http, "test")).with_cookie_jar(jar);

        let error = client
            .scrobble(&listen, &super::login_digest("fixture"), "Mac mini", true)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("__csrf"));
    }

    #[tokio::test]
    async fn a_scrobble_from_another_account_is_skipped_before_preheating_the_new_session() {
        // 当前账号缺 __csrf 且预热必然失败；旧账号的收听应直接跳过，而不是报预热失败
        let http = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
            .build()
            .unwrap();
        let listen = super::NeteaseScrobble::new(186016, 60, 240, true).unwrap();
        let jar = Arc::new(Jar::default());
        let url = "https://music.163.com/".parse().unwrap();
        jar.add_cookie_str("MUSIC_U=fixture-b; Domain=music.163.com; Path=/", &url);
        let client =
            NeteaseClient::with_transport(FallbackHttp::new(&http, "test")).with_cookie_jar(jar);

        assert!(!client
            .scrobble(&listen, &super::login_digest("fixture-a"), "Mac mini", true)
            .await
            .unwrap());
    }

    #[test]
    fn scrobble_session_cookies_come_from_the_shared_jar() {
        let jar = Arc::new(Jar::default());
        let http = reqwest::Client::new();
        let url = "https://music.163.com/".parse().unwrap();
        jar.add_cookie_str("MUSIC_U=fixture; Domain=music.163.com; Path=/", &url);
        jar.add_cookie_str("__csrf=csrf; Domain=music.163.com; Path=/", &url);
        let client =
            NeteaseClient::with_transport(FallbackHttp::new(&http, "test")).with_cookie_jar(jar);

        let cookies = client.session_cookies();
        assert_eq!(cookies.get("MUSIC_U").map(String::as_str), Some("fixture"));
        assert_eq!(cookies.get("__csrf").map(String::as_str), Some("csrf"));
        // 网页端上下文 Cookie 也在里面，由打卡配置自行挑选需要的字段
        assert_eq!(cookies.get("os").map(String::as_str), Some("pc"));
    }

    #[test]
    fn playback_response_marks_explicit_free_trial_as_preview() {
        let result = parse_song_url_response(&json!({
            "code": 200,
            "data": [{
                "url": "https://m801.music.126.net/demo.mp3",
                "br": 320000,
                "size": "1234567",
                "type": "mp3",
                "freeTrialInfo": { "fragmentType": 6 }
            }]
        }));

        assert!(result.is_preview);
        assert_eq!(result.size, 1_234_567);
        assert_eq!(result.unavailable_reason, None);
    }

    #[test]
    fn playback_response_does_not_infer_preview_without_free_trial_info() {
        let result = parse_song_url_response(&json!({
            "code": 200,
            "data": [{
                "url": "https://m801.music.126.net/full.flac",
                "freeTrialInfo": null
            }]
        }));

        assert!(!result.is_preview);
    }

    #[test]
    fn playback_response_classifies_null_url_permission_failure() {
        let result = parse_song_url_response(&json!({
            "code": 200,
            "data": [{
                "url": null,
                "code": 404,
                "fee": 0,
                "freeTrialPrivilege": { "cannotListenReason": 1 }
            }]
        }));

        assert_eq!(result.url, None);
        assert_eq!(
            result.unavailable_reason,
            Some(NeteasePlaybackUnavailableReason::NoPermission)
        );
    }

    #[test]
    fn playback_response_classifies_login_requirement() {
        let result = parse_song_url_response(&json!({ "code": 301 }));

        assert_eq!(
            result.unavailable_reason,
            Some(NeteasePlaybackUnavailableReason::RequiresLogin)
        );
    }

    #[test]
    fn playback_response_upgrades_http_urls_to_https() {
        let result = parse_song_url_response(&json!({
            "code": 200,
            "data": [{ "url": "http://m701.music.126.net/x.flac" }]
        }));
        assert_eq!(
            result.url.as_deref(),
            Some("https://m701.music.126.net/x.flac")
        );
    }

    #[test]
    fn playback_response_rejects_literal_null_url() {
        let result = parse_song_url_response(&json!({
            "code": 200,
            "data": [{ "url": "null" }]
        }));

        assert_eq!(result.url, None);
        assert_eq!(
            result.unavailable_reason,
            Some(NeteasePlaybackUnavailableReason::NoPlayUrl)
        );
    }

    #[test]
    fn android_alignment_playback_accepts_numeric_strings_and_bitrate_aliases() {
        let result = parse_song_url_response(&json!({
            "code": "200",
            "data": { "url": "https://m801.music.126.net/full.flac", "bitrateKbps": "192" }
        }));
        assert_eq!(
            result.url.as_deref(),
            Some("https://m801.music.126.net/full.flac")
        );
        assert_eq!(result.br, 192_000);
    }

    #[test]
    fn android_alignment_playback_classifies_numeric_string_fee() {
        let result = parse_song_url_response(&json!({
            "code": 200,
            "data": { "url": null, "fee": "1" }
        }));
        assert_eq!(
            result.unavailable_reason,
            Some(NeteasePlaybackUnavailableReason::NoPermission)
        );
    }

    #[test]
    fn android_alignment_eapi_request_matches_playback_endpoint_and_encryption() {
        let params = json!({ "ids": "[42]", "level": "hires", "encodeType": "flac" });
        let encrypted = super::crypto::eapi_encrypt(super::SONG_URL_PATH, &params.to_string());
        let request =
            NeteaseClient::build_song_url_eapi_request(&reqwest::Client::new(), &encrypted)
                .build()
                .unwrap();
        assert_eq!(
            request.url().as_str(),
            "https://interface.music.163.com/eapi/song/enhance/player/url/v1"
        );
        assert_eq!(request.method(), reqwest::Method::POST);
        let form = request.body().unwrap().as_bytes().unwrap();
        let values: std::collections::HashMap<_, _> =
            url::form_urlencoded::parse(form).into_owned().collect();
        assert_eq!(values.len(), 1);
        let decrypted =
            super::crypto::eapi_decrypt(&hex::decode(&values["params"]).unwrap()).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&decrypted).unwrap(),
            json!({ "ids": "[42]", "level": "hires", "encodeType": "flac" })
        );
    }

    #[test]
    fn android_alignment_response_preserves_actual_quality_and_cache_integrity() {
        let result = parse_song_url_response(&json!({
            "code": 200,
            "data": [{ "url": "https://m801.music.126.net/full.flac", "level": "lossless", "br": "1411000", "size": "7000000", "id": "42", "time": "180000", "md5": "0123456789ABCDEF0123456789ABCDEF" }]
        }));
        assert_eq!(result.level.as_deref(), Some("lossless"));
        assert_eq!(result.br, 1_411_000);
        assert_eq!(result.song_id, Some(42));
        assert_eq!(result.duration_ms, Some(180_000));
        assert_eq!(
            result.content_md5.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
        let invalid = parse_song_url_response(
            &json!({ "code": 200, "data": [{ "url": "https://m801.music.126.net/full.flac", "md5": "invalid", "id": 0, "time": -1 }] }),
        );
        assert_eq!(invalid.content_md5, None);
        assert_eq!(invalid.duration_ms, None);
        assert_eq!(invalid.song_id, None);
    }

    #[test]
    fn android_alignment_cookie_context_preserves_login_and_is_stable() {
        use reqwest::cookie::CookieStore;
        let jar = Arc::new(Jar::default());
        let url = "https://music.163.com/".parse().unwrap();
        jar.add_cookie_str("MUSIC_U=fixture-login; Domain=music.163.com; Path=/", &url);
        jar.add_cookie_str("appver=fixture-version; Domain=music.163.com; Path=/", &url);
        let http = reqwest::Client::builder()
            .cookie_provider(jar.clone())
            .build()
            .unwrap();
        let client = NeteaseClient::new(&http).with_cookie_jar(jar.clone());
        assert!(client.has_login());
        let before = jar.cookies(&url).unwrap().to_str().unwrap().to_string();
        NeteaseClient::new(&http).with_cookie_jar(jar.clone());
        let after = jar.cookies(&url).unwrap().to_str().unwrap().to_string();
        assert_eq!(before, after);
        assert!(after.contains("MUSIC_U=fixture-login"));
        assert!(after.contains("appver=fixture-version"));
        assert!(after.contains("os=pc"));
        assert!(after.contains("NMTID="));
        let eapi_url = "https://interface.music.163.com/".parse().unwrap();
        assert!(jar
            .cookies(&eapi_url)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("MUSIC_U=fixture-login"));
    }
}

#[cfg(test)]
mod home_section_tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn home_requests_match_android_endpoints_parameters_and_login_rules() {
        for (source, path, params, encrypted, login) in [
            (
                "personal_radar",
                "/api/v6/playlist/detail",
                json!({"id":"3136952023","n":"30","s":"0"}),
                false,
                false,
            ),
            (
                "daily_recommend",
                "/weapi/v3/discovery/recommend/songs",
                json!({"afresh":"true"}),
                true,
                true,
            ),
            ("private_fm", "/weapi/v1/radio/get", json!({}), true, true),
            (
                "top_soaring",
                "/api/v6/playlist/detail",
                json!({"id":"19723756","n":"30","s":"0"}),
                false,
                false,
            ),
            (
                "personalized_new_songs",
                "/weapi/personalized/newsong",
                json!({"type":"recommend","limit":"30","areaId":"0"}),
                true,
                false,
            ),
            (
                "top_hot",
                "/api/v6/playlist/detail",
                json!({"id":"3778678","n":"30","s":"0"}),
                false,
                false,
            ),
            (
                "top_new",
                "/api/v6/playlist/detail",
                json!({"id":"3779629","n":"30","s":"0"}),
                false,
                false,
            ),
            (
                "personalized",
                "/weapi/personalized/playlist",
                json!({"limit":"30"}),
                true,
                false,
            ),
            (
                "daily_resource",
                "/weapi/v1/discovery/recommend/resource",
                json!({}),
                true,
                true,
            ),
            (
                "high_quality",
                "/weapi/playlist/highquality/list",
                json!({"cat":"全部","limit":30,"lasttime":0,"total":true}),
                true,
                false,
            ),
            (
                "hot_playlists",
                "/weapi/playlist/list",
                json!({"cat":"全部","order":"hot","limit":"30","offset":"0","total":"true"}),
                true,
                false,
            ),
            (
                "acg_playlists",
                "/weapi/playlist/list",
                json!({"cat":"ACG","order":"hot","limit":"30","offset":"0","total":"true"}),
                true,
                false,
            ),
            (
                "radar_playlists",
                "/api/playlist/detail",
                json!({"n":"1","s":"0","uiPlaylistType":"MGC"}),
                false,
                false,
            ),
        ] {
            let request = home_section_request(source).unwrap();
            assert_eq!(request.path, path, "{source}");
            assert_eq!(request.params, params, "{source}");
            assert_eq!(request.encrypted, encrypted, "{source}");
            assert_eq!(request.requires_login, login, "{source}");
        }
        assert!(home_section_request("unknown").is_err());
        assert!(home_section_request("/weapi/song/like").is_err());
    }

    #[test]
    fn home_responses_preserve_raw_arrays_for_frontend_filtering_and_reject_api_errors() {
        for pointer in [
            "/data/dailySongs",
            "/data/songs",
            "/data",
            "/result",
            "/songs",
            "/playlist/tracks",
            "/recommend",
            "/playlists",
            "/data/playlists",
            "/data/list",
        ] {
            let mut body = json!({"code":200,"untouched":"metadata"});
            let parts: Vec<_> = pointer.trim_start_matches('/').split('/').collect();
            let mut parent = &mut body;
            for key in &parts[..parts.len() - 1] {
                parent[*key] = json!({});
                parent = &mut parent[*key];
            }
            parent[parts[parts.len() - 1]] = json!((1..=50).collect::<Vec<_>>());
            let response = validate_home_response(body).unwrap();
            assert_eq!(
                response.pointer(pointer).unwrap().as_array().unwrap().len(),
                50
            );
            assert_eq!(response["untouched"], "metadata");
        }
        assert!(validate_home_response(json!({"code":301,"data":[]})).is_err());
        assert!(validate_home_response(json!({"data":[]})).is_err());
    }

    #[test]
    fn home_errors_carry_the_business_code_classification() {
        for (body, expected) in [
            (
                json!({"code":-462,"data":{"blockText":"blocked"}}),
                "NETEASE_RISK_CONTROL code=-462: blocked",
            ),
            (json!({"code":"406"}), "NETEASE_THROTTLED code=406"),
            (json!({"code":301}), "NETEASE_API code=301"),
        ] {
            let error = validate_home_response(body).unwrap_err().to_string();
            assert!(error.ends_with(expected), "{error}");
        }
    }

    fn fm_batch(ids: &[i64]) -> Value {
        json!({"code":200,"data":ids.iter().map(|id| json!({"id":id,"name":format!("Song {id}")})).collect::<Vec<_>>()})
    }

    #[test]
    fn fm_parser_filters_invalid_songs_before_limiting_and_unwraps_android_arrays() {
        let mut items = vec![json!({"id":0,"name":"Invalid"}); 35];
        items.extend([
            json!(null),
            json!({"id":-1,"name":"Invalid"}),
            json!({"id":1,"name":" "}),
        ]);
        items.extend((1..=35).map(|id| json!({"song":{"id":id.to_string(),"name":"Valid"}})));
        for pointer in [
            "/data/dailySongs",
            "/data/songs",
            "/data",
            "/result",
            "/songs",
            "/playlist/tracks",
        ] {
            let mut body = json!({"code":200});
            let parts: Vec<_> = pointer.trim_start_matches('/').split('/').collect();
            let mut parent = &mut body;
            for key in &parts[..parts.len() - 1] {
                parent[*key] = json!({});
                parent = &mut parent[*key];
            }
            parent[parts[parts.len() - 1]] = json!(items);
            let songs = home_song_batch(&body);
            assert_eq!(songs.len(), 30, "{pointer}");
            assert_eq!(songs[0]["id"], "1");
            assert_eq!(songs[29]["id"], "30");
        }
    }

    #[tokio::test]
    async fn private_fm_preserves_first_seen_order_and_stops_on_duplicate_or_empty_batches() {
        let mut calls = 0;
        let mut batches =
            VecDeque::from([fm_batch(&[1, 2, 1]), fm_batch(&[2, 3]), fm_batch(&[3, 1])]);
        let response = collect_private_fm(|| {
            calls += 1;
            std::future::ready(Ok(batches.pop_front().unwrap()))
        })
        .await
        .unwrap();
        assert_eq!(calls, 3);
        assert_eq!(
            response["data"]
                .as_array()
                .unwrap()
                .iter()
                .map(|song| song["id"].as_i64().unwrap())
                .collect::<Vec<_>>(),
            vec![1, 2, 3]
        );

        let mut calls = 0;
        let response = collect_private_fm(|| {
            calls += 1;
            std::future::ready(Ok(fm_batch(&[])))
        })
        .await
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(response, json!({"code":200,"data":[]}));
    }

    #[tokio::test]
    async fn private_fm_limits_both_requests_and_returned_songs() {
        let mut calls = 0;
        let response = collect_private_fm(|| {
            calls += 1;
            std::future::ready(Ok(fm_batch(&[calls])))
        })
        .await
        .unwrap();
        assert_eq!(calls, 10);
        assert_eq!(response["data"].as_array().unwrap().len(), 10);

        let mut calls = 0;
        let response = collect_private_fm(|| {
            calls += 1;
            std::future::ready(Ok(fm_batch(&(1..=50).collect::<Vec<_>>())))
        })
        .await
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(response["data"].as_array().unwrap().len(), 30);
    }

    #[tokio::test]
    async fn private_fm_keeps_fetched_songs_after_an_error_but_rejects_initial_errors() {
        let mut batches = VecDeque::from([fm_batch(&[1]), json!({"code":301})]);
        let response = collect_private_fm(|| std::future::ready(Ok(batches.pop_front().unwrap())))
            .await
            .unwrap();
        assert_eq!(response, fm_batch(&[1]));
        assert!(collect_private_fm(|| std::future::ready(Err(AppError::Api(
            "fixture failure".into()
        ))))
        .await
        .is_err());
        assert!(
            collect_private_fm(|| std::future::ready(Ok(json!({"code":301}))))
                .await
                .is_err()
        );
    }

    #[test]
    fn radar_metadata_uses_fixed_android_order_and_keeps_failed_cards() {
        let expected = [
            (5320167908_i64, "时光雷达"),
            (5362359247, "宝藏雷达"),
            (5300458264, "新歌雷达"),
            (5327906368, "乐迷雷达"),
            (5341776086, "神秘雷达"),
        ];
        for ((id, name), definition) in expected.into_iter().zip(RADAR_PLAYLISTS) {
            assert_eq!(definition, (id, name));
            assert_eq!(
                radar_metadata_params(id),
                json!({"id":id.to_string(),"n":"1","s":"0","uiPlaylistType":"MGC"})
            );
            let fallback = json!({"id":id,"name":name,"picUrl":"","playCount":0,"trackCount":0});
            assert_eq!(radar_playlist_summary(definition, None), fallback);
            assert_eq!(
                radar_playlist_summary(definition, Some(&json!({"code":301}))),
                fallback
            );
            assert_eq!(
                radar_playlist_summary(
                    definition,
                    Some(&json!({"playlist":{"id":id,"name":"missing code"}}))
                ),
                fallback
            );
            assert_eq!(
                radar_playlist_summary(
                    definition,
                    Some(&json!({"code":200,"playlist":{"id":1,"name":"wrong"}}))
                ),
                fallback
            );
            let metadata = json!({"code":200,"result":{"id":id,"name":"Current cycle","coverImgUrl":"http://cover/demo","playcount":12,"songCount":8}});
            assert_eq!(
                radar_playlist_summary(definition, Some(&metadata)),
                json!({"id":id,"name":"Current cycle","picUrl":"https://cover/demo","playCount":12,"trackCount":8})
            );
        }
    }

    #[test]
    fn personalized_anonymous_retry_is_only_for_android_login_failure_codes() {
        for code in [301, 50000005] {
            assert!(should_retry_home_anonymously(
                "personalized",
                true,
                &json!({"code":code})
            ));
            assert!(!should_retry_home_anonymously(
                "personalized",
                false,
                &json!({"code":code})
            ));
            assert!(!should_retry_home_anonymously(
                "daily_resource",
                true,
                &json!({"code":code})
            ));
        }
        for body in [json!({"code":200}), json!({"code":500}), json!({})] {
            assert!(!should_retry_home_anonymously("personalized", true, &body));
        }
        let anonymous = NeteaseClient::cookieless_client(true).unwrap();
        assert!(!anonymous.has_login());
        assert!(anonymous.csrf_token().is_empty());
        assert!(anonymous.cookie_jar.is_none());
    }

    #[tokio::test]
    async fn login_required_sources_and_unknown_sources_fail_before_network() {
        let client = NeteaseClient::cookieless_client(true).unwrap();
        for source in ["daily_recommend", "private_fm", "daily_resource", "unknown"] {
            assert!(client.get_home_section(source, true).await.is_err());
        }
    }

    #[tokio::test]
    async fn anonymous_transport_neither_sends_nor_mutates_shared_login_cookies() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::Duration;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let local_url: reqwest::Url = format!("http://{}/", listener.local_addr().unwrap())
            .parse()
            .unwrap();
        let netease_url: reqwest::Url = BASE_URL.parse().unwrap();
        let jar = Arc::new(Jar::default());
        jar.add_cookie_str("MUSIC_U=fixture-shared; Path=/", &local_url);
        jar.add_cookie_str("MUSIC_U=fixture-login; Path=/", &netease_url);
        let http = Client::builder()
            .cookie_provider(jar.clone())
            .no_proxy()
            .build()
            .unwrap();
        let original = NeteaseClient::new(&http).with_cookie_jar(jar.clone());
        let before_local = jar.cookies(&local_url);
        let before_netease = jar.cookies(&netease_url);
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).unwrap();
                assert!(read > 0);
                request.extend_from_slice(&buffer[..read]);
                assert!(request.len() < 8192);
            }
            stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\nSet-Cookie: MUSIC_U=anonymous-response; Path=/\r\n\r\n{}").unwrap();
            String::from_utf8(request).unwrap()
        });

        let anonymous = NeteaseClient::cookieless_client(true).unwrap();
        anonymous
            .http
            .primary()
            .get(local_url.clone())
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let request = server.join().unwrap();
        assert!(!request.to_ascii_lowercase().contains("\r\ncookie:"));
        assert_eq!(jar.cookies(&local_url), before_local);
        assert_eq!(jar.cookies(&netease_url), before_netease);
        assert!(original.has_login());
        assert!(!anonymous.has_login());
    }
}

#[cfg(test)]
mod write_credential_tests {
    use super::*;
    use std::io::{Read, Write};
    use std::time::Duration;

    fn netease_jar(music_u: &str) -> Arc<Jar> {
        let jar = Arc::new(Jar::default());
        let url: reqwest::Url = BASE_URL.parse().unwrap();
        jar.add_cookie_str(
            &format!("MUSIC_U={music_u}; Domain=music.163.com; Path=/"),
            &url,
        );
        jar.add_cookie_str("__csrf=csrf-a; Domain=music.163.com; Path=/", &url);
        jar
    }

    /// 只接一次连接，回 {"code":200}，交出请求行和请求头
    fn capture_once(listener: std::net::TcpListener) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).unwrap();
                assert!(read > 0);
                request.extend_from_slice(&buffer[..read]);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\nConnection: close\r\n\r\n{\"code\":200}")
                .unwrap();
            String::from_utf8(request).unwrap()
        })
    }

    #[tokio::test]
    async fn a_write_for_an_account_that_was_switched_away_is_never_sent() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let jar = netease_jar("fixture-a");
        let http = Client::builder()
            .cookie_provider(jar.clone())
            .no_proxy()
            .build()
            .unwrap();
        let client = NeteaseClient::new(&http).with_cookie_jar(jar.clone());
        let account_a = client.comment_account().unwrap();
        jar.add_cookie_str(
            "MUSIC_U=fixture-b; Domain=music.163.com; Path=/",
            &BASE_URL.parse().unwrap(),
        );

        let body = client
            .weapi_write_as(&account_a, &url, |_| json!({}))
            .await
            .unwrap();

        assert_eq!(body["code"], 301);
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[tokio::test]
    async fn a_sent_write_that_times_out_after_switching_accounts_keeps_its_error() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/write", listener.local_addr().unwrap());
        let jar = netease_jar("fixture-a");
        let switch = jar.clone();
        // 收到请求后才换号，且不回响应：请求已经发出，结果未知
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 1024];
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).unwrap();
                assert!(read > 0);
                request.extend_from_slice(&buffer[..read]);
            }
            switch.add_cookie_str(
                "MUSIC_U=fixture-b; Domain=music.163.com; Path=/",
                &BASE_URL.parse().unwrap(),
            );
            let _ = stream.read(&mut buffer);
        });
        let http = Client::builder()
            .cookie_provider(jar.clone())
            .no_proxy()
            .timeout(Duration::from_millis(500))
            .build()
            .unwrap();
        let client = NeteaseClient::new(&http).with_cookie_jar(jar.clone());
        let account_a = client.comment_account().unwrap();

        let result = client.weapi_write_as(&account_a, &url, |_| json!({})).await;

        assert!(result.is_err(), "{result:?}");
        assert_ne!(client.comment_account(), Some(account_a));
        server.join().unwrap();
    }

    #[tokio::test]
    async fn the_fallback_send_carries_the_checked_snapshot_instead_of_the_shared_jar() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/write", listener.local_addr().unwrap());
        let server = capture_once(listener);
        let jar = netease_jar("fixture-a");
        // 同一个 Jar 里还有别的 Cookie 会自动匹配这个地址，显式 Cookie 头必须盖过它
        jar.add_cookie_str("MUSIC_U=fixture-jar; Path=/", &url.parse().unwrap());
        // 主通道的代理连不上，请求只能经兜底通道发出
        let dead_proxy = tokio::net::TcpSocket::new_v4().unwrap();
        dead_proxy.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let proxy = format!("http://{}", dead_proxy.local_addr().unwrap());
        let primary = Client::builder()
            .cookie_provider(jar.clone())
            .proxy(reqwest::Proxy::all(&proxy).unwrap())
            .build()
            .unwrap();
        let fallback = Client::builder()
            .cookie_provider(jar.clone())
            .no_proxy()
            .build()
            .unwrap();
        let client = NeteaseClient::with_fallback(&primary, &fallback).with_cookie_jar(jar.clone());
        let account = client.comment_account().unwrap();

        let body = client
            .weapi_write_as(&account, &url, |csrf| json!({"csrf_token": csrf}))
            .await
            .unwrap();

        assert_eq!(body["code"], 200);
        let request = server.join().unwrap();
        let cookies: Vec<&str> = request
            .lines()
            .filter(|line| line.to_ascii_lowercase().starts_with("cookie:"))
            .collect();
        assert_eq!(cookies.len(), 1, "{request}");
        assert!(cookies[0].contains("MUSIC_U=fixture-a"), "{request}");
        assert!(!cookies[0].contains("fixture-jar"), "{request}");
        assert!(request.contains("csrf_token=csrf-a"), "{request}");
    }

    #[test]
    fn login_digests_identify_accounts_without_exposing_the_cookie() {
        let jar = netease_jar("fixture-a");
        let http = Client::builder()
            .cookie_provider(jar.clone())
            .build()
            .unwrap();
        let client = NeteaseClient::new(&http).with_cookie_jar(jar);
        let account = client.comment_account().unwrap();
        assert_eq!(account, login_digest("fixture-a"));
        assert_ne!(account, login_digest("fixture-b"));
        assert!(!account.contains("fixture-a"));
    }
}

#[cfg(test)]
mod search_tests {
    use super::*;

    use crate::api::netease::crypto::abroad_tests::ABROAD_CIPHER;
    use crate::api::netease::errors::NeteaseFailureKind;
    use std::collections::VecDeque;

    #[test]
    fn search_response_classification_detects_encrypted_and_rejected_results() {
        // #61：result 是解不开的十六进制字符串时换接口
        let encrypted = json!({"code": 200, "result": "35b174dd82395f39a1c0"});
        assert!(matches!(
            classify_search_response(Ok(encrypted)),
            SearchAttempt::Unusable(_)
        ));
        let rejected = json!({"code": 50000005});
        assert!(matches!(
            classify_search_response(Ok(rejected)),
            SearchAttempt::Unusable(error) if error.to_string().contains("NETEASE_API code=50000005")
        ));
        let plain = json!({"code": 200, "result": {"songs": [], "songCount": 0}});
        assert!(matches!(
            classify_search_response(Ok(plain)),
            SearchAttempt::Ready(_)
        ));
        let empty = json!({"code": 200});
        assert!(matches!(
            classify_search_response(Ok(empty)),
            SearchAttempt::Ready(_)
        ));
        let blocked = json!({"code": -462, "abroad": true, "result": "abcd"});
        assert!(matches!(
            classify_search_response(Ok(blocked)),
            SearchAttempt::Blocked(failure) if failure.kind == NeteaseFailureKind::RiskControl
        ));
        let broken = json!({"code": 200, "abroad": true, "result": "abcd"});
        assert!(matches!(
            classify_search_response(Ok(broken)),
            SearchAttempt::Unusable(AppError::Crypto(_))
        ));
    }

    fn abroad_body() -> Value {
        json!({"result": ABROAD_CIPHER, "code": 200, "abroad": true})
    }

    /// 按接口顺序回放预设响应，并记录实际请求了哪些接口
    async fn run_search(
        responses: Vec<AppResult<Value>>,
    ) -> (AppResult<Value>, Vec<SearchEndpoint>) {
        let mut responses = VecDeque::from(responses);
        let mut requested = Vec::new();
        let result = search_with_fallbacks(|endpoint| {
            requested.push(endpoint);
            std::future::ready(responses.pop_front().expect("unexpected search request"))
        })
        .await;
        (result, requested)
    }

    #[tokio::test]
    async fn abroad_search_is_decrypted_without_any_fallback_request() {
        let (result, requested) = run_search(vec![Ok(abroad_body())]).await;
        let body = result.unwrap();
        assert_eq!(body["result"]["songs"][0]["id"], 186001);
        assert_eq!(requested, [SearchEndpoint::WebCloudsearch]);
        assert_eq!(parse_search_songs(&body)[0].artists, ["周杰伦"]);
    }

    #[tokio::test]
    async fn login_required_web_search_falls_back_to_the_pc_search_and_decrypts_it() {
        let (result, requested) =
            run_search(vec![Ok(json!({"code": 50000005})), Ok(abroad_body())]).await;
        assert_eq!(result.unwrap()["result"]["songCount"], 1);
        assert_eq!(
            requested,
            [
                SearchEndpoint::WebCloudsearch,
                SearchEndpoint::PcCloudsearch
            ]
        );
    }

    #[tokio::test]
    async fn risk_control_and_throttling_fail_without_fallback_requests() {
        for (body, kind) in [
            (
                json!({"code": -462, "data": {"blockText": "blocked", "url": "https://st.music.163.com/encrypt-pages?verifyId=2"}}),
                "NETEASE_RISK_CONTROL code=-462: blocked",
            ),
            (json!({"code": 405}), "NETEASE_THROTTLED code=405"),
        ] {
            let (result, requested) = run_search(vec![Ok(body)]).await;
            assert!(result.unwrap_err().to_string().ends_with(kind));
            assert_eq!(requested, [SearchEndpoint::WebCloudsearch]);
        }
        // 回退接口也被风控时不再继续请求下一个
        let (result, requested) = run_search(vec![
            Ok(json!({"code": 50000005})),
            Ok(json!({"code": -460})),
        ])
        .await;
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("NETEASE_RISK_CONTROL code=-460"));
        assert_eq!(requested.len(), 2);
    }

    #[tokio::test]
    async fn search_that_fails_everywhere_reports_the_primary_code_instead_of_an_empty_result() {
        let (result, requested) = run_search(vec![
            Ok(json!({"code": 50000005})),
            Ok(json!({"code": 50000005})),
            Err(AppError::Api("fixture legacy failure".into())),
        ])
        .await;
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("NETEASE_API code=50000005"));
        assert_eq!(
            requested,
            [
                SearchEndpoint::WebCloudsearch,
                SearchEndpoint::PcCloudsearch,
                SearchEndpoint::LegacyWeb
            ]
        );
    }

    #[tokio::test]
    async fn broken_abroad_payload_falls_back_to_the_legacy_search() {
        let legacy = json!({"code": 200, "result": {"songs": [], "songCount": 0}});
        let (result, requested) = run_search(vec![
            Ok(json!({"code": 200, "abroad": true, "result": "abcd"})),
            Ok(json!({"code": 200, "abroad": true, "result": "ef01"})),
            Ok(legacy.clone()),
        ])
        .await;
        assert_eq!(result.unwrap(), legacy);
        assert_eq!(requested.len(), 3);
    }

    #[test]
    fn parse_search_songs_supports_cloudsearch_and_legacy_shapes() {
        let cloudsearch = json!({"code": 200, "result": {"songs": [{
            "id": 1, "name": "晴天", "ar": [{"name": "周杰伦"}],
            "al": {"name": "叶惠美", "picUrl": "https://p1.music.126.net/a.jpg"}, "dt": 269000
        }]}});
        let songs = parse_search_songs(&cloudsearch);
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].artists, vec!["周杰伦"]);
        assert_eq!(songs[0].album, "叶惠美");
        assert_eq!(songs[0].duration_ms, 269000);
        assert_eq!(
            songs[0].cover_url.as_deref(),
            Some("https://p1.music.126.net/a.jpg")
        );

        // 旧版 /weapi/search/get：artists/album/duration，专辑通常不带封面
        let legacy = json!({"code": 200, "result": {"songCount": 2, "songs": [
            {"id": 2, "name": "七里香", "artists": [{"name": "周杰伦"}, {"name": "X"}],
             "album": {"id": 9, "name": "七里香", "picId": 123}, "duration": 299000},
            {"id": 3, "name": "缺少歌手"}
        ]}});
        let songs = parse_search_songs(&legacy);
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].id, 2);
        assert_eq!(songs[0].artists, vec!["周杰伦", "X"]);
        assert_eq!(songs[0].album, "七里香");
        assert_eq!(songs[0].duration_ms, 299000);
        assert_eq!(songs[0].cover_url, None);

        assert!(parse_search_songs(&json!({"code": 200, "result": "abcdef"})).is_empty());
    }

    #[test]
    fn search_eapi_fallback_targets_cloudsearch_pc_with_api_digest() {
        let params =
            json!({"s": "周杰伦", "type": "1", "limit": "30", "offset": "0", "total": "true"});
        let encrypted = crypto::eapi_encrypt(CLOUDSEARCH_EAPI_PATH, &params.to_string());
        let request = NeteaseClient::build_search_eapi_request(&reqwest::Client::new(), &encrypted)
            .build()
            .unwrap();
        assert_eq!(
            request.url().as_str(),
            "https://interface.music.163.com/eapi/cloudsearch/pc"
        );
        let form = request.body().unwrap().as_bytes().unwrap();
        let values: std::collections::HashMap<_, _> =
            url::form_urlencoded::parse(form).into_owned().collect();
        let plain = crypto::eapi_decrypt(&hex::decode(&values["params"]).unwrap()).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&plain).unwrap(), params);
    }
}
