// B站 API 客户端
use reqwest::{
    cookie::{CookieStore, Jar},
    Client, StatusCode,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::future::Future;
use std::ops::RangeInclusive;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Mutex as TokioMutex;

use super::search::{
    self, normalize_cover_url, BiliSearchPage, BiliSearchUploader, BiliSearchVideo,
};
use super::wbi;
use crate::api::transport::{parse_json_response, FallbackHttp};
use neri_common::error::{AppError, AppResult};

mod music;
pub use music::{BiliMusicRank, BiliMusicRankPeriod};

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
const MIXIN_KEY_TTL: Duration = Duration::from_secs(10 * 60);
const ANONYMOUS_COOKIE_TTL: Duration = Duration::from_secs(3600);
/// 指纹没拿到时隔多久再要；断网时每个请求都先等一次指纹超时会慢一倍
const ANONYMOUS_COOKIE_RETRY_GAP: Duration = Duration::from_secs(30);

type MixinKeyCache = TokioMutex<Option<(String, Instant)>>;
type AnonymousCookieCache = TokioMutex<Option<(BTreeMap<String, String>, Instant)>>;

fn mixin_key_cache() -> &'static MixinKeyCache {
    static CACHE: OnceLock<MixinKeyCache> = OnceLock::new();
    CACHE.get_or_init(|| TokioMutex::new(None))
}

pub struct BiliClient {
    http: FallbackHttp,
    cookie_jar: Option<Arc<Jar>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BiliAudioStream {
    pub url: String,
    pub bandwidth: u64,
    pub codecs: String,
    pub quality_id: u32,
    pub mime_type: String,
    pub quality_tag: Option<String>,
    pub candidate_urls: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BiliVideoInfo {
    pub bvid: String,
    #[serde(default)]
    pub aid: u64,
    pub title: String,
    pub owner: String,
    #[serde(default)]
    pub owner_mid: u64,
    #[serde(default)]
    pub owner_face: String,
    pub cover: String,
    pub cid: u64,
    pub duration: u64,
    pub pages: Vec<BiliVideoPage>,
    /// 视频所属的 UP 主合集，合集分享链接靠它打开整个合集
    #[serde(default)]
    pub ugc_season: Option<BiliUgcSeason>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BiliUgcSeason {
    pub id: u64,
    pub mid: u64,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BiliVideoPage {
    pub cid: u64,
    pub page: u64,
    pub part: String,
    pub duration: u64,
}

/// 收藏夹、稍后再看、音乐榜里可播放的一条视频；收藏的合集已展开成其中的视频
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BiliFavoriteVideo {
    pub aid: u64,
    pub bvid: String,
    pub title: String,
    pub uploader: String,
    pub uploader_mid: u64,
    pub cover: String,
    pub duration_sec: u64,
}

/// 登录账号稍后再看里可播放的稿件（对齐 Android getAllWatchLaterItemsResult）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BiliWatchLaterList {
    pub videos: Vec<BiliFavoriteVideo>,
    /// 请求失败或因风控没有请求的页数，大于 0 时 videos 只是部分内容
    pub missing_pages: u32,
    /// 页数超过安全上限，只取了前面一部分
    pub capped: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BiliFavoriteFolderContents {
    /// 第 1 页的 data.info：标题、封面、计数和归属
    pub info: Value,
    /// 第 1 页签名，调用方随列表一起缓存，下次带回来比对
    pub signature: String,
    /// 签名与调用方的缓存一致：没有再翻页，videos 为空，沿用缓存
    pub unchanged: bool,
    pub videos: Vec<BiliFavoriteVideo>,
    /// 请求失败或因风控没有请求的页数（含收藏的合集），大于 0 时 videos 只是部分内容
    pub missing_pages: u32,
    /// 页数超过安全上限，只取了前面一部分
    pub capped: bool,
    /// 这次整夹加载里有收藏的合集。合集里的视频增删不会改第 1 页签名，
    /// 调用方要给这样的快照设有效期，过期后不再带签名
    pub has_collections: bool,
}

/// 多页接口的聚合结果（对齐 Android BiliPagedItems）
#[derive(Debug, Clone, PartialEq)]
struct BiliPagedItems<T> {
    items: Vec<T>,
    missing_pages: u32,
    /// 碰到了 412 风控，后面的请求也该停下
    risk_controlled: bool,
    capped: bool,
}

impl<T> BiliPagedItems<T> {
    fn complete(items: Vec<T>) -> Self {
        Self {
            items,
            missing_pages: 0,
            risk_controlled: false,
            capped: false,
        }
    }
}

impl BiliClient {
    /// Report whether the cookie jar contains a Bilibili login session for subtitle requests.
    pub fn has_login_session(&self) -> bool {
        self.cookie_jar
            .as_ref()
            .and_then(|jar| bili_cookie_value(jar, "SESSDATA"))
            .is_some()
    }

    /// Retrieve subtitle metadata for a resolved video part through the signed player endpoint.
    pub async fn get_player_subtitles(&self, bvid: &str, cid: u64) -> AppResult<Value> {
        if cid == 0 {
            return Err(AppError::Api("Invalid Bilibili subtitle CID".into()));
        }
        let response = self
            .wbi_get(
                "https://api.bilibili.com/x/player/wbi/v2",
                BTreeMap::from([
                    ("bvid".into(), bvid.into()),
                    ("cid".into(), cid.to_string()),
                ]),
            )
            .await?;
        Ok(response["data"]["subtitle"].clone())
    }

    /// The supplied transport rejects redirects, including redirects to another trusted host.
    pub async fn get_subtitle_payload(
        &self,
        http: FallbackHttp,
        raw_url: &str,
        bvid: &str,
    ) -> AppResult<Value> {
        let url = super::subtitle::subtitle_url(raw_url)?;
        let referer = super::subtitle::subtitle_referer(bvid)?;
        let cookie = self.subtitle_cookie(&url);
        let mut response = http
            .send(|client| {
                let mut request = client
                    .get(url.clone())
                    .header("User-Agent", USER_AGENT)
                    .header("Referer", &referer)
                    .header("Origin", "https://www.bilibili.com")
                    .timeout(Duration::from_secs(20));
                if let Some(cookie) = &cookie {
                    request = request.header(reqwest::header::COOKIE, cookie);
                }
                request
            })
            .await?;
        if !response.status().is_success() {
            return Err(AppError::Api(format!(
                "Bilibili subtitle: HTTP {}",
                response.status()
            )));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(reqwest::Error::without_url)?
        {
            if bytes.len() + chunk.len() > 4 * 1024 * 1024 {
                return Err(AppError::Api("Bilibili subtitle exceeds 4 MiB".into()));
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes)
            .map_err(|_| AppError::Api("Invalid Bilibili subtitle JSON".into()))
    }

    /// Keep subtitle cookies on bilibili.com and honor the jar's host and path restrictions.
    fn subtitle_cookie(&self, url: &reqwest::Url) -> Option<reqwest::header::HeaderValue> {
        url.host_str()
            .filter(|host| *host == "bilibili.com" || host.ends_with(".bilibili.com"))
            .and(self.cookie_jar.as_ref())
            .and_then(|jar| jar.cookies(url))
    }

    pub fn new(http: &Client) -> Self {
        Self::with_transport(FallbackHttp::new(http, "bilibili"))
    }

    pub fn with_transport(http: FallbackHttp) -> Self {
        Self {
            http,
            cookie_jar: None,
        }
    }

    pub fn with_cookie_jar(mut self, cookie_jar: Arc<Jar>) -> Self {
        self.cookie_jar = Some(cookie_jar);
        self
    }

    /// 给匿名请求补上设备指纹；指纹只用来降低风控概率，拿不到也照常发后面的请求
    async fn ensure_anonymous_session(&self) {
        let Some(jar) = self.cookie_jar.as_ref() else {
            return;
        };
        if has_bili_identity(jar) {
            return;
        }
        static CACHE: OnceLock<AnonymousCookieCache> = OnceLock::new();
        let mut cache = CACHE.get_or_init(|| TokioMutex::new(None)).lock().await;
        if cache
            .as_ref()
            .is_none_or(|(_, expires)| *expires <= Instant::now())
        {
            let (cookies, ttl) = anonymous_cookie_entry(self.fetch_fingerprint().await);
            *cache = Some((cookies, Instant::now() + ttl));
        }
        // 等待指纹请求时用户可能已登录，不能覆盖新的会话
        if !has_bili_identity(jar) {
            if let Some((cookies, expires)) = cache.as_ref() {
                let max_age = expires.saturating_duration_since(Instant::now()).as_secs();
                inject_anonymous_cookies(jar, cookies, max_age);
            }
        }
    }

    async fn fetch_fingerprint(&self) -> AppResult<Value> {
        let response = self.http.send(|client| client.get("https://api.bilibili.com/x/frontend/finger/spi")
            .header("User-Agent", "Mozilla/5.0 (iPhone; CPU iPhone OS 13_2_3 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/13.0.3 Mobile/15E148 Safari/604.1 Edg/114.0.0.0")).await?;
        parse_json_response(response, "bilibili fingerprint").await
    }

    /// 获取或刷新 mixin_key
    async fn ensure_mixin_key(&self) -> AppResult<String> {
        // BiliClient 按命令临时构造，缓存必须放在客户端之外；用异步锁
        // 合并并发冷启动，避免收藏夹分页同时触发多次 nav（AP-02）
        let mut cache = mixin_key_cache().lock().await;
        if let Some((key, expires_at)) = cache.as_ref() {
            if *expires_at > Instant::now() {
                return Ok(key.clone());
            }
        }

        self.ensure_anonymous_session().await;
        let nav: AppResult<String> = async {
            let response = self
                .http
                .send(|client| {
                    client
                        .get("https://api.bilibili.com/x/web-interface/nav")
                        .header("User-Agent", USER_AGENT)
                        .header("Referer", "https://www.bilibili.com")
                })
                .await?;
            let body: Value = parse_json_response(response, "bilibili nav").await?;
            parse_mixin_key(&body["data"]["wbi_img"], "img_url", "sub_url")
        }
        .await;
        let key = match nav {
            Ok(key) => key,
            Err(_) => self.fetch_ticket_mixin_key().await?,
        };
        *cache = Some((key.clone(), Instant::now() + MIXIN_KEY_TTL));
        Ok(key)
    }

    async fn fetch_ticket_mixin_key(&self) -> AppResult<String> {
        let ts = chrono::Utc::now().timestamp().to_string();
        let mut params = BTreeMap::from([
            ("key_id".to_string(), "ec02".to_string()),
            ("hexsign".to_string(), web_ticket_signature(&ts)),
            ("context[ts]".to_string(), ts),
        ]);
        if let Some(csrf) = self
            .cookie_jar
            .as_ref()
            .and_then(|jar| bili_cookie_value(jar, "bili_jct"))
        {
            params.insert("csrf".into(), csrf);
        }
        let response = self
            .http
            .send(|client| {
                client
                    .post(
                        "https://api.bilibili.com/bapis/bilibili.api.ticket.v1.Ticket/GenWebTicket",
                    )
                    .query(&params)
                    .header(
                        "User-Agent",
                        "Mozilla/5.0 (X11; Linux x86_64; rv:109.0) Gecko/20100101 Firefox/115.0",
                    )
                    .body(Vec::<u8>::new())
            })
            .await?;
        let body: Value = parse_json_response(response, "bilibili ticket").await?;
        parse_mixin_key(&body["data"]["nav"], "img", "sub")
    }

    async fn api_get(&self, url: &str, params: &BTreeMap<String, String>) -> AppResult<Value> {
        self.ensure_anonymous_session().await;
        let response = self
            .http
            .send(|client| {
                client
                    .get(url)
                    .query(params)
                    .header("User-Agent", USER_AGENT)
                    .header("Referer", "https://www.bilibili.com")
            })
            .await?;
        let body = read_bili_json(response, "bilibili api").await?;
        validate_bili_response(body)
    }

    /// 带 Wbi 签名的 GET 请求
    async fn wbi_get(&self, url: &str, mut params: BTreeMap<String, String>) -> AppResult<Value> {
        self.ensure_anonymous_session().await;
        let mixin_key = self.ensure_mixin_key().await?;
        wbi::sign_params(&mut params, &mixin_key);

        let query: String = params
            .iter()
            .map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v)))
            .collect::<Vec<_>>()
            .join("&");

        let full_url = format!("{}?{}", url, query);
        let response = self
            .http
            .send(|client| {
                client
                    .get(&full_url)
                    .header("User-Agent", USER_AGENT)
                    .header("Referer", "https://www.bilibili.com")
            })
            .await?;

        validate_bili_response(read_bili_json(response, "bilibili wbi").await?)
    }

    pub async fn get_uploader_profile(&self, mid: u64) -> AppResult<Value> {
        self.wbi_get(
            "https://api.bilibili.com/x/space/wbi/acc/info",
            BTreeMap::from([
                ("mid".into(), mid.to_string()),
                ("platform".into(), "web".into()),
                ("web_location".into(), "1550101".into()),
            ]),
        )
        .await
    }

    pub async fn get_uploader_videos(&self, mid: u64, page: u32) -> AppResult<Value> {
        self.wbi_get(
            "https://api.bilibili.com/x/space/wbi/arc/search",
            BTreeMap::from([
                ("mid".into(), mid.to_string()),
                ("pn".into(), page.max(1).to_string()),
                ("ps".into(), "30".into()),
                ("order".into(), "pubdate".into()),
            ]),
        )
        .await
    }

    pub async fn get_uploader_contents(&self, mid: u64, page: u32) -> AppResult<Value> {
        self.wbi_get(
            "https://api.bilibili.com/x/polymer/web-space/seasons_series_list",
            BTreeMap::from([
                ("mid".into(), mid.to_string()),
                ("page_num".into(), page.max(1).to_string()),
                ("page_size".into(), "20".into()),
                ("web_location".into(), "333.999".into()),
            ]),
        )
        .await
    }

    pub async fn get_uploader_collection(
        &self,
        mid: u64,
        content_id: u64,
        kind: &str,
        page: u32,
    ) -> AppResult<Value> {
        match kind {
            "collection" => {
                self.wbi_get(
                    "https://api.bilibili.com/x/polymer/web-space/seasons_archives_list",
                    BTreeMap::from([
                        ("mid".into(), mid.to_string()),
                        ("season_id".into(), content_id.to_string()),
                        ("page_num".into(), page.max(1).to_string()),
                        (
                            "page_size".into(),
                            COLLECTION_ARCHIVES_PAGE_SIZE.to_string(),
                        ),
                        ("sort_reverse".into(), "false".into()),
                        ("web_location".into(), "333.999".into()),
                    ]),
                )
                .await
            }
            "series" => {
                self.api_get(
                    "https://api.bilibili.com/x/series/archives",
                    &BTreeMap::from([
                        ("mid".into(), mid.to_string()),
                        ("series_id".into(), content_id.to_string()),
                        ("pn".into(), page.max(1).to_string()),
                        ("ps".into(), "30".into()),
                        ("only_normal".into(), "true".into()),
                        ("sort".into(), "desc".into()),
                    ]),
                )
                .await
            }
            _ => Err(AppError::Other("Unsupported uploader content type".into())),
        }
    }

    /// 获取视频信息
    pub async fn get_video_info(&self, bvid: &str) -> AppResult<BiliVideoInfo> {
        let mut params = BTreeMap::new();
        params.insert("bvid".into(), bvid.into());

        let resp = self
            .wbi_get("https://api.bilibili.com/x/web-interface/wbi/view", params)
            .await?;
        let mut info = video_info_from_view(&resp["data"]);
        info.bvid = bvid.to_string();
        Ok(info)
    }

    /// 获取音频流 URL（DASH 模式）
    pub async fn get_audio_url(&self, bvid: &str, cid: u64) -> AppResult<Vec<BiliAudioStream>> {
        fetch_audio_streams(|html5| async move {
            let params = playback_params(bvid, cid, html5);
            self.wbi_get("https://api.bilibili.com/x/player/wbi/playurl", params)
                .await
        })
        .await
    }

    /// 搜索视频
    pub async fn search(&self, keyword: &str) -> AppResult<Value> {
        self.search_with_duration(keyword, 0).await
    }

    pub async fn search_with_duration(&self, keyword: &str, duration: u8) -> AppResult<Value> {
        let mut params = BTreeMap::new();
        params.insert("search_type".into(), "video".into());
        params.insert("keyword".into(), keyword.into());
        params.insert("page".into(), "1".into());
        params.insert("duration".into(), duration.to_string());

        self.wbi_get(
            "https://api.bilibili.com/x/web-interface/wbi/search/type",
            params,
        )
        .await
    }

    // 需要登录的 API
    /// 获取登录用户信息（也用于 Wbi key 刷新）
    pub async fn get_user_info(&self) -> AppResult<Value> {
        self.ensure_anonymous_session().await;
        let resp = self
            .http
            .send(|client| {
                client
                    .get("https://api.bilibili.com/x/web-interface/nav")
                    .header("User-Agent", USER_AGENT)
                    .header("Referer", "https://www.bilibili.com")
            })
            .await?;
        parse_json_response(resp, "bilibili nav").await
    }

    /// 获取用户创建的全部收藏夹（分页版，包含封面）；超过一页时按 count 继续翻页合并
    pub async fn get_user_favorites(&self, mid: u64) -> AppResult<Value> {
        fetch_all_created_fav_folders(|page| {
            let params = BTreeMap::from([
                ("up_mid".into(), mid.to_string()),
                ("pn".into(), page.to_string()),
                ("ps".into(), FAV_FOLDER_PAGE_SIZE.to_string()),
                ("web_location".into(), "333.1387".into()),
            ]);
            async move {
                self.api_get(
                    "https://api.bilibili.com/x/v3/fav/folder/created/list",
                    &params,
                )
                .await
            }
        })
        .await
    }

    /// 获取用户订阅的收藏夹与合集（单页）；合集条目 type 为 21，id 是 season_id
    pub async fn get_user_collected_favorites(
        &self,
        mid: u64,
        page: u32,
        page_size: u32,
    ) -> AppResult<Value> {
        let mut params = BTreeMap::new();
        params.insert("up_mid".into(), mid.to_string());
        params.insert("pn".into(), page.to_string());
        params.insert("ps".into(), page_size.to_string());
        params.insert("platform".into(), "web".into());
        self.api_get(
            "https://api.bilibili.com/x/v3/fav/folder/collected/list",
            &params,
        )
        .await
    }

    /// 获取收藏夹内容
    pub async fn get_favorite_items(&self, media_id: u64, page: u32) -> AppResult<Value> {
        let mut params = BTreeMap::new();
        params.insert("media_id".into(), media_id.to_string());
        params.insert("pn".into(), page.to_string());
        params.insert("ps".into(), FAVORITE_ITEMS_PAGE_SIZE.to_string());
        params.insert("platform".into(), "web".into());
        self.api_get("https://api.bilibili.com/x/v3/fav/resource/list", &params)
            .await
    }

    /// 收藏夹完整内容（对齐 Android loadFavoriteFolderVideos）：先取第 1 页，签名与缓存一致就不再翻页；
    /// 否则补齐其余分页，再把收藏的合集展开成其中的视频
    pub async fn get_favorite_folder_contents(
        &self,
        media_id: u64,
        cached_signature: Option<&str>,
    ) -> AppResult<BiliFavoriteFolderContents> {
        let first_page = self.get_favorite_items(media_id, 1).await?;
        Ok(load_favorite_folder_contents(
            first_page,
            cached_signature,
            |page| self.get_favorite_items(media_id, page),
            |mid, season_id| self.get_all_collection_archives(mid, season_id),
        )
        .await)
    }

    async fn get_all_collection_archives(
        &self,
        mid: u64,
        season_id: u64,
    ) -> AppResult<BiliPagedItems<Value>> {
        collect_collection_archives(|page| {
            self.get_uploader_collection(mid, season_id, "collection", page)
        })
        .await
    }

    /// 登录账号的稍后再看（对齐 Android getAllWatchLaterItemsResult）：接口只认当前 Cookie，
    /// 归属由调用方在请求前后核对；第 1 页失败直接报错，其余分页 3 页一组并发、碰到风控止损
    pub async fn get_watch_later(&self) -> AppResult<BiliWatchLaterList> {
        collect_watch_later(|page| {
            self.wbi_get(
                "https://api.bilibili.com/x/v2/history/toview/web",
                watch_later_params(page),
            )
        })
        .await
    }

    /// 验证登录会话是否有效
    pub async fn validate_session(&self) -> AppResult<bool> {
        let resp = self.get_user_info().await?;
        // code == 0 且 isLogin == true 表示会话有效
        let is_login = resp["data"]["isLogin"].as_bool().unwrap_or(false);
        Ok(resp["code"].as_i64() == Some(0)
            && is_login
            && resp["data"]["mid"].as_u64().is_some_and(|mid| mid > 0))
    }

    /// 获取单个收藏夹信息
    pub async fn get_fav_folder_info(&self, media_id: u64) -> AppResult<Value> {
        let mut params = BTreeMap::new();
        params.insert("media_id".into(), media_id.to_string());
        self.api_get("https://api.bilibili.com/x/v3/fav/folder/info", &params)
            .await
    }

    /// 按 avid 获取视频信息
    pub async fn get_video_info_by_avid(&self, avid: u64) -> AppResult<BiliVideoInfo> {
        let mut params = BTreeMap::new();
        params.insert("aid".into(), avid.to_string());

        let resp = self
            .wbi_get("https://api.bilibili.com/x/web-interface/wbi/view", params)
            .await?;
        Ok(video_info_from_view(&resp["data"]))
    }

    /// 分页视频搜索（对齐 Android：综合排序、全部时长、全站分区）
    pub async fn search_videos(
        &self,
        keyword: &str,
        page: u32,
    ) -> AppResult<BiliSearchPage<BiliSearchVideo>> {
        self.search_videos_in_zone(keyword, page, 0).await
    }

    /// 探索页「歌曲」：限定音乐分区的视频搜索
    pub async fn search_music_videos(
        &self,
        keyword: &str,
        page: u32,
    ) -> AppResult<BiliSearchPage<BiliSearchVideo>> {
        self.search_videos_in_zone(keyword, page, search::MUSIC_ZONE_TID)
            .await
    }

    async fn search_videos_in_zone(
        &self,
        keyword: &str,
        page: u32,
        tids: u32,
    ) -> AppResult<BiliSearchPage<BiliSearchVideo>> {
        let params = search::video_search_params(keyword, page, tids);
        let body = self.wbi_get(search::SEARCH_TYPE_URL, params).await?;
        Ok(search::parse_video_search(&body, page.max(1)))
    }

    /// 探索页「创作者」：UP 主搜索
    pub async fn search_uploaders(
        &self,
        keyword: &str,
        page: u32,
    ) -> AppResult<BiliSearchPage<BiliSearchUploader>> {
        let params = search::uploader_search_params(keyword, page);
        let body = self.wbi_get(search::SEARCH_TYPE_URL, params).await?;
        Ok(search::parse_uploader_search(&body, page.max(1)))
    }

    /// 视频评论（对齐 Android）：sort 1 热门 / 0 最新
    pub async fn get_video_comments(
        &self,
        aid: u64,
        page: u32,
        page_size: u32,
        sort: u32,
    ) -> AppResult<Value> {
        self.api_get(
            "https://api.bilibili.com/x/v2/reply",
            &BTreeMap::from([
                ("type".into(), "1".into()),
                ("oid".into(), aid.to_string()),
                ("pn".into(), page.max(1).to_string()),
                ("ps".into(), page_size.clamp(1, 49).to_string()),
                ("sort".into(), if sort == 0 { "0" } else { "1" }.into()),
            ]),
        )
        .await
    }

    pub async fn get_video_comment_replies(
        &self,
        aid: u64,
        root: u64,
        page: u32,
        page_size: u32,
    ) -> AppResult<Value> {
        self.api_get(
            "https://api.bilibili.com/x/v2/reply/reply",
            &BTreeMap::from([
                ("type".into(), "1".into()),
                ("oid".into(), aid.to_string()),
                ("root".into(), root.to_string()),
                ("pn".into(), page.max(1).to_string()),
                ("ps".into(), page_size.clamp(1, 49).to_string()),
            ]),
        )
        .await
    }

    /// 评论写操作要求网页登录态（SESSDATA + bili_jct）
    fn comment_csrf(&self) -> Option<String> {
        let jar = self.cookie_jar.as_ref()?;
        bili_cookie_value(jar, "SESSDATA")?;
        bili_cookie_value(jar, "bili_jct")
    }

    pub fn has_comment_login(&self) -> bool {
        self.comment_csrf().is_some()
    }

    /// 发表评论 / 楼中楼回复（对齐 Android BiliCommentApi.sendVideoComment）：
    /// 返回原始响应交给调用方按业务码分类；没有幂等键，只发一次
    pub async fn send_video_comment(
        &self,
        aid: u64,
        message: &str,
        reply: Option<(u64, u64)>,
    ) -> AppResult<Value> {
        let Some(csrf) = self.comment_csrf() else {
            return Ok(serde_json::json!({ "code": -101 }));
        };
        let (root, parent) = reply.unwrap_or((0, 0));
        let form = [
            ("type", "1".to_string()),
            ("oid", aid.to_string()),
            ("message", message.to_string()),
            ("root", root.to_string()),
            ("parent", parent.to_string()),
            ("plat", "1".to_string()),
            ("statistics", r#"{"appId":100,"platform":5}"#.to_string()),
            ("gaia_source", "main_web".to_string()),
            ("csrf", csrf),
        ];
        let response = self
            .http
            .send_once(|client| {
                client
                    .post("https://api.bilibili.com/x/v2/reply/add")
                    .header("User-Agent", USER_AGENT)
                    .header("Referer", "https://www.bilibili.com")
                    .form(&form)
            })
            .await?;
        parse_json_response(response, "bilibili reply add").await
    }

    /// 评论点赞 / 取消点赞（对齐 Android BiliCommentApi.setVideoCommentLiked）
    pub async fn set_video_comment_liked(
        &self,
        aid: u64,
        rpid: u64,
        liked: bool,
    ) -> AppResult<Value> {
        let Some(csrf) = self.comment_csrf() else {
            return Ok(serde_json::json!({ "code": -101 }));
        };
        let form = [
            ("type", "1".to_string()),
            ("oid", aid.to_string()),
            ("rpid", rpid.to_string()),
            ("action", if liked { "1" } else { "0" }.to_string()),
            ("csrf", csrf),
        ];
        let response = self
            .http
            .send_once(|client| {
                client
                    .post("https://api.bilibili.com/x/v2/reply/action")
                    .header("User-Agent", USER_AGENT)
                    .header("Referer", "https://www.bilibili.com")
                    .form(&form)
            })
            .await?;
        parse_json_response(response, "bilibili reply action").await
    }

    /// 获取视频分 P 列表
    pub async fn get_video_pages(&self, bvid: &str) -> AppResult<Value> {
        let mut params = BTreeMap::new();
        params.insert("bvid".into(), bvid.into());
        self.api_get("https://api.bilibili.com/x/player/pagelist", &params)
            .await
    }

    /// 按 Android 旧式分 P 编号查找对应 cid
    pub async fn get_video_page_cid(&self, bvid: &str, page: u64) -> AppResult<Option<u64>> {
        let response = self.get_video_pages(bvid).await?;
        Ok(find_video_page_cid(&response, page))
    }
}

const FAV_FOLDER_PAGE_SIZE: usize = 50;
// count 异常偏大时也不会无限翻页
const MAX_FAV_FOLDER_PAGES: usize = 40;

/// 首页之后按 count 补齐自建收藏夹（对齐 Android getUserCreatedFavFolders 的分页回退）：
/// 补页失败时保留已拿到的部分；合并时丢弃 id 为 0 或标题为空的条目，并按 id 去重。
/// 不用 list-all：它不带封面，换过去书库会为每个收藏夹再查一次 folder/info
async fn fetch_all_created_fav_folders<F, Fut>(mut fetch: F) -> AppResult<Value>
where
    F: FnMut(usize) -> Fut,
    Fut: std::future::Future<Output = AppResult<Value>>,
{
    let mut response = fetch(1).await?;
    let mut folders = response["data"]["list"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let count = json_u64(&response["data"]["count"]).unwrap_or(0) as usize;
    if count <= folders.len() {
        return Ok(response);
    }
    let pages = count
        .div_ceil(FAV_FOLDER_PAGE_SIZE)
        .min(MAX_FAV_FOLDER_PAGES);
    for page in 2..=pages {
        match fetch(page).await {
            Ok(body) => {
                let items = body["data"]["list"].as_array().cloned().unwrap_or_default();
                if items.is_empty() {
                    break;
                }
                folders.extend(items);
            }
            Err(error) => {
                log::warn!(target: "bilibili", "created fav folder page {page} failed: {error}");
                break;
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    folders.retain(|folder| {
        let id = json_u64(&folder["id"]).unwrap_or(0);
        let titled = clean_string(&folder["title"])
            .or_else(|| clean_string(&folder["name"]))
            .is_some();
        id != 0 && titled && seen.insert(id)
    });
    response["data"]["list"] = Value::Array(folders);
    Ok(response)
}

const FAVORITE_ITEMS_PAGE_SIZE: u32 = 20;
// 收藏夹翻页的安全上限，超过时只取前面部分
const MAX_FAVORITE_ITEM_PAGES: u32 = 50;
const COLLECTION_ARCHIVES_PAGE_SIZE: u32 = 30;
const MAX_COLLECTION_ARCHIVE_PAGES: u32 = 100;
// 连续并发翻页容易触发 412 风控，并发和组间隔都对齐 Android
const MAX_PARALLEL_PAGE_REQUESTS: usize = 3;
const PAGE_CHUNK_GAP: Duration = Duration::from_millis(250);
const RESOURCE_TYPE_VIDEO: u64 = 2;
const RESOURCE_TYPE_COLLECTION: u64 = 21;

/// 读取 B 站接口的 JSON；412 是风控拦截，保留成带状态码的错误，分页靠它止损
async fn read_bili_json(response: reqwest::Response, context: &str) -> AppResult<Value> {
    let response = if response.status() == StatusCode::PRECONDITION_FAILED {
        response
            .error_for_status()
            .map_err(|error| AppError::Network(error.without_url()))?
    } else {
        response
    };
    parse_json_response(response, context).await
}

/// 是否是 B 站返回 HTTP 412 的风控拦截（对齐 Android BiliHttpStatusException(412)）
pub fn is_bili_risk_control(error: &AppError) -> bool {
    matches!(error, AppError::Network(error) if error.status() == Some(StatusCode::PRECONDITION_FAILED))
}

/// 3 页一组并发请求，组间隔 250ms（对齐 Android fetchPagesInChunks）：单页失败只记缺页；
/// 碰到 412 风控后不再请求，剩下的页都记为缺页
async fn fetch_pages_in_chunks<T, F, Fut>(pages: RangeInclusive<u32>, fetch: F) -> BiliPagedItems<T>
where
    F: Fn(u32) -> Fut,
    Fut: Future<Output = AppResult<Vec<T>>>,
{
    let pages: Vec<u32> = pages.collect();
    let mut result = BiliPagedItems::complete(Vec::new());
    let mut requested = 0;
    for chunk in pages.chunks(MAX_PARALLEL_PAGE_REQUESTS) {
        if requested > 0 {
            tokio::time::sleep(PAGE_CHUNK_GAP).await;
        }
        requested += chunk.len();
        let outcomes = futures_util::future::join_all(chunk.iter().map(|&page| fetch(page))).await;
        for (page, outcome) in chunk.iter().zip(outcomes) {
            match outcome {
                Ok(items) => result.items.extend(items),
                Err(error) => {
                    log::warn!(target: "bilibili", "paged request {page} failed: {error}");
                    result.missing_pages += 1;
                    result.risk_controlled |= is_bili_risk_control(&error);
                }
            }
        }
        if result.risk_controlled {
            let skipped = pages.len() - requested;
            log::warn!(target: "bilibili", "paged requests hit risk control, skipped {skipped} pages");
            result.missing_pages += skipped as u32;
            break;
        }
    }
    result
}

/// 按总条数补齐第 2 页起的分页；页数超过上限时只取前面部分并标记 capped
async fn fetch_remaining_pages<T, F, Fut>(
    total: u64,
    page_size: u32,
    max_pages: u32,
    fetch: F,
) -> BiliPagedItems<T>
where
    F: Fn(u32) -> Fut,
    Fut: Future<Output = AppResult<Vec<T>>>,
{
    let total_pages = total.div_ceil(u64::from(page_size));
    let last_page = total_pages.min(u64::from(max_pages)) as u32;
    let mut result = if last_page >= 2 {
        fetch_pages_in_chunks(2..=last_page, fetch).await
    } else {
        BiliPagedItems::complete(Vec::new())
    };
    result.capped = total_pages > u64::from(max_pages);
    result
}

/// 收藏夹第 1 页签名（对齐 Android latestPageSignature）：计数加每条的类型、id、bvid、收藏时间、时长和标题，
/// 任何一项变了都要重新翻页
pub fn favorite_page_signature(first_page: &Value) -> String {
    let data = &first_page["data"];
    let mut signature = format!("{}#", json_u64(&data["info"]["media_count"]).unwrap_or(0));
    for item in favorite_medias(first_page) {
        let _ = write!(
            signature,
            "{}:{}:{}:{}:{}:{}|",
            json_u64(&item["type"]).unwrap_or(0),
            json_u64(&item["id"]).unwrap_or(0),
            favorite_item_bvid(&item).unwrap_or_default(),
            json_u64(&item["fav_time"]).unwrap_or(0),
            json_u64(&item["duration"]).unwrap_or(0),
            item["title"].as_str().unwrap_or_default(),
        );
    }
    signature
}

fn favorite_medias(page: &Value) -> Vec<Value> {
    page["data"]["medias"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item.is_object())
        .cloned()
        .collect()
}

fn favorite_item_bvid(item: &Value) -> Option<String> {
    clean_string(&item["bvid"]).or_else(|| clean_string(&item["bv_id"]))
}

/// 收藏夹其余分页（对齐 Android collectAllFavFolderItems）：按 media_count 算页数，
/// 合并后按 type:id:bvid 去重
async fn collect_favorite_items<F, Fut>(first_page: &Value, fetch: F) -> BiliPagedItems<Value>
where
    F: Fn(u32) -> Fut,
    Fut: Future<Output = AppResult<Value>>,
{
    let first_items = favorite_medias(first_page);
    let data = &first_page["data"];
    let total = json_u64(&data["info"]["media_count"]).unwrap_or(0);
    if !data["has_more"].as_bool().unwrap_or(false) || total <= first_items.len() as u64 {
        return BiliPagedItems::complete(first_items);
    }
    let rest = fetch_remaining_pages(
        total,
        FAVORITE_ITEMS_PAGE_SIZE,
        MAX_FAVORITE_ITEM_PAGES,
        |page| {
            let request = fetch(page);
            async move { Ok(favorite_medias(&request.await?)) }
        },
    )
    .await;
    let mut seen = HashSet::new();
    let items = first_items
        .into_iter()
        .chain(rest.items)
        .filter(|item| {
            seen.insert(format!(
                "{}:{}:{}",
                json_u64(&item["type"]).unwrap_or(0),
                json_u64(&item["id"]).unwrap_or(0),
                favorite_item_bvid(item).unwrap_or_default()
            ))
        })
        .collect();
    BiliPagedItems { items, ..rest }
}

fn collection_archives(page: &Value) -> Vec<Value> {
    page["data"]["archives"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|archive| archive.is_object())
        .cloned()
        .collect()
}

/// 合集全部视频（对齐 Android getAllCollectionArchivesResult）：第 1 页失败直接报错，
/// 其余分页同收藏夹；合并后按 bvid（没有时按 aid）去重
async fn collect_collection_archives<F, Fut>(fetch: F) -> AppResult<BiliPagedItems<Value>>
where
    F: Fn(u32) -> Fut,
    Fut: Future<Output = AppResult<Value>>,
{
    let first_page = fetch(1).await?;
    let first_items = collection_archives(&first_page);
    let total = json_u64(&first_page["data"]["page"]["total"])
        .or_else(|| json_u64(&first_page["data"]["meta"]["total"]))
        .unwrap_or(0);
    if total <= u64::from(COLLECTION_ARCHIVES_PAGE_SIZE) || total <= first_items.len() as u64 {
        return Ok(BiliPagedItems::complete(first_items));
    }
    let rest = fetch_remaining_pages(
        total,
        COLLECTION_ARCHIVES_PAGE_SIZE,
        MAX_COLLECTION_ARCHIVE_PAGES,
        |page| {
            let request = fetch(page);
            async move { Ok(collection_archives(&request.await?)) }
        },
    )
    .await;
    let mut seen = HashSet::new();
    let items = first_items
        .into_iter()
        .chain(rest.items)
        .filter(|archive| {
            seen.insert(
                clean_string(&archive["bvid"])
                    .unwrap_or_else(|| json_u64(&archive["aid"]).unwrap_or(0).to_string()),
            )
        })
        .collect();
    Ok(BiliPagedItems { items, ..rest })
}

fn favorite_video(item: &Value) -> Option<BiliFavoriteVideo> {
    Some(BiliFavoriteVideo {
        aid: json_u64(&item["id"]).unwrap_or(0),
        bvid: favorite_item_bvid(item)?,
        title: item["title"].as_str().unwrap_or_default().to_string(),
        uploader: item["upper"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        uploader_mid: json_u64(&item["upper"]["mid"]).unwrap_or(0),
        cover: normalize_cover_url(item["cover"].as_str().unwrap_or_default()).unwrap_or_default(),
        duration_sec: json_u64(&item["duration"]).unwrap_or(0),
    })
}

fn collection_video(
    archive: &Value,
    uploader: &str,
    uploader_mid: u64,
) -> Option<BiliFavoriteVideo> {
    Some(BiliFavoriteVideo {
        aid: json_u64(&archive["aid"]).unwrap_or(0),
        bvid: clean_string(&archive["bvid"])?,
        title: archive["title"].as_str().unwrap_or_default().to_string(),
        uploader: uploader.to_string(),
        uploader_mid,
        cover: normalize_cover_url(archive["pic"].as_str().unwrap_or_default()).unwrap_or_default(),
        duration_sec: json_u64(&archive["duration"]).unwrap_or(0),
    })
}

/// 收藏夹条目转成可播放的视频（对齐 Android mapBiliFavoriteItemsToVideos）：视频需要 bvid；
/// 收藏的合集展开成其中的视频，加载失败记一页缺页而不是当成空合集；最后按 bvid 去重。
/// 已经碰到风控时不再展开剩下的合集，每个各记一页缺页
async fn expand_favorite_items<F, Fut>(
    items: &[Value],
    risk_controlled: bool,
    load_collection: F,
) -> BiliPagedItems<BiliFavoriteVideo>
where
    F: Fn(u64, u64) -> Fut,
    Fut: Future<Output = AppResult<BiliPagedItems<Value>>>,
{
    let mut result = BiliPagedItems::complete(Vec::new());
    result.risk_controlled = risk_controlled;
    for item in items {
        match json_u64(&item["type"]) {
            Some(RESOURCE_TYPE_VIDEO) => result.items.extend(favorite_video(item)),
            Some(RESOURCE_TYPE_COLLECTION) => {
                if result.risk_controlled {
                    result.missing_pages += 1;
                    continue;
                }
                let upper_mid = json_u64(&item["upper"]["mid"]).unwrap_or(0);
                let season_id = json_u64(&item["id"]).unwrap_or(0);
                match load_collection(upper_mid, season_id).await {
                    Ok(collection) => {
                        result.missing_pages += collection.missing_pages;
                        result.risk_controlled |= collection.risk_controlled;
                        result.capped |= collection.capped;
                        let uploader = clean_string(&item["upper"]["name"])
                            .or_else(|| clean_string(&item["title"]))
                            .unwrap_or_default();
                        result.items.extend(
                            collection.items.iter().filter_map(|archive| {
                                collection_video(archive, &uploader, upper_mid)
                            }),
                        );
                    }
                    Err(error) => {
                        log::warn!(target: "bilibili", "favorite collection {season_id} failed: {error}");
                        result.missing_pages += 1;
                        result.risk_controlled |= is_bili_risk_control(&error);
                    }
                }
            }
            _ => {}
        }
    }
    let mut seen = HashSet::new();
    result.items.retain(|video| seen.insert(video.bvid.clone()));
    result
}

async fn load_favorite_folder_contents<F, Fut, C, CFut>(
    first_page: Value,
    cached_signature: Option<&str>,
    fetch_page: F,
    load_collection: C,
) -> BiliFavoriteFolderContents
where
    F: Fn(u32) -> Fut,
    Fut: Future<Output = AppResult<Value>>,
    C: Fn(u64, u64) -> CFut,
    CFut: Future<Output = AppResult<BiliPagedItems<Value>>>,
{
    let signature = favorite_page_signature(&first_page);
    let info = first_page["data"]["info"].clone();
    if cached_signature == Some(signature.as_str()) {
        return BiliFavoriteFolderContents {
            info,
            signature,
            unchanged: true,
            videos: Vec::new(),
            missing_pages: 0,
            capped: false,
            has_collections: false,
        };
    }
    let items = collect_favorite_items(&first_page, fetch_page).await;
    let has_collections = items
        .items
        .iter()
        .any(|item| json_u64(&item["type"]) == Some(RESOURCE_TYPE_COLLECTION));
    let videos = expand_favorite_items(&items.items, items.risk_controlled, load_collection).await;
    BiliFavoriteFolderContents {
        info,
        signature,
        unchanged: false,
        videos: videos.items,
        missing_pages: items.missing_pages + videos.missing_pages,
        capped: items.capped || videos.capped,
        has_collections,
    }
}

const WATCH_LATER_PAGE_SIZE: u32 = 20;
// Android 不设上限；这里只防 count 异常时无限翻页
const MAX_WATCH_LATER_PAGES: u32 = 100;

fn watch_later_params(page: u32) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("pn".into(), page.to_string()),
        ("ps".into(), WATCH_LATER_PAGE_SIZE.to_string()),
        ("viewed".into(), "0".into()),
        ("key".into(), String::new()),
        ("asc".into(), "false".into()),
        ("need_split".into(), "true".into()),
        ("web_location".into(), "333.881".into()),
    ])
}

/// 稍后再看的一页（对齐 Android parseWatchLaterPage）：番剧和课堂不能按普通稿件播放，
/// 缺 aid、bvid 或标题的跳过；返回的总条数不小于本页条数，按它算分页
fn parse_watch_later_page(page: &Value) -> (u64, Vec<BiliFavoriteVideo>) {
    let list = page["data"]["list"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let count = json_u64(&page["data"]["count"])
        .unwrap_or(0)
        .max(list.len() as u64);
    (count, list.iter().filter_map(watch_later_video).collect())
}

fn watch_later_video(item: &Value) -> Option<BiliFavoriteVideo> {
    if item["is_pgc"].as_bool() == Some(true) || item["is_pugv"].as_bool() == Some(true) {
        return None;
    }
    Some(BiliFavoriteVideo {
        aid: json_u64(&item["aid"]).filter(|aid| *aid > 0)?,
        bvid: clean_string(&item["bvid"])?,
        title: item["title"]
            .as_str()
            .filter(|title| !title.trim().is_empty())?
            .to_string(),
        uploader: item["owner"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        uploader_mid: json_u64(&item["owner"]["mid"]).unwrap_or(0),
        cover: normalize_cover_url(item["pic"].as_str().unwrap_or_default()).unwrap_or_default(),
        duration_sec: json_u64(&item["duration"]).unwrap_or(0),
    })
}

/// 按第 1 页的总条数补齐其余分页，合并后按 bvid 去重
async fn collect_watch_later<F, Fut>(fetch: F) -> AppResult<BiliWatchLaterList>
where
    F: Fn(u32) -> Fut,
    Fut: Future<Output = AppResult<Value>>,
{
    let (count, first_videos) = parse_watch_later_page(&fetch(1).await?);
    let rest = fetch_remaining_pages(
        count,
        WATCH_LATER_PAGE_SIZE,
        MAX_WATCH_LATER_PAGES,
        |page| {
            let request = fetch(page);
            async move { Ok(parse_watch_later_page(&request.await?).1) }
        },
    )
    .await;
    let mut seen = HashSet::new();
    let videos = first_videos
        .into_iter()
        .chain(rest.items)
        .filter(|video| seen.insert(video.bvid.clone()))
        .collect();
    Ok(BiliWatchLaterList {
        videos,
        missing_pages: rest.missing_pages,
        capped: rest.capped,
    })
}

fn video_info_from_view(data: &Value) -> BiliVideoInfo {
    BiliVideoInfo {
        bvid: data["bvid"].as_str().unwrap_or("").to_string(),
        aid: data["aid"].as_u64().unwrap_or(0),
        title: data["title"].as_str().unwrap_or("").to_string(),
        owner: data["owner"]["name"].as_str().unwrap_or("").to_string(),
        owner_mid: data["owner"]["mid"].as_u64().unwrap_or(0),
        owner_face: data["owner"]["face"].as_str().unwrap_or("").to_string(),
        cover: data["pic"].as_str().unwrap_or("").to_string(),
        cid: data["cid"].as_u64().unwrap_or(0),
        duration: data["duration"].as_u64().unwrap_or(0),
        pages: parse_video_pages(data),
        ugc_season: parse_ugc_season(&data["ugc_season"]),
    }
}

fn parse_ugc_season(season: &Value) -> Option<BiliUgcSeason> {
    let id = json_u64(&season["id"])
        .or_else(|| json_u64(&season["season_id"]))
        .filter(|id| *id > 0)?;
    Some(BiliUgcSeason {
        id,
        mid: json_u64(&season["mid"]).unwrap_or(0),
        title: clean_string(&season["title"]).unwrap_or_default(),
    })
}

fn validate_bili_response(body: Value) -> AppResult<Value> {
    if json_u64(&body["code"]) != Some(0) {
        return Err(AppError::Api(format!(
            "Bili API error: code={}, message={}",
            body["code"], body["message"]
        )));
    }
    Ok(body)
}

fn json_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|value| value.trim().parse().ok()))
}

fn clean_string(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("null"))
        .map(str::to_string)
}

fn parse_video_pages(data: &Value) -> Vec<BiliVideoPage> {
    data["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|page| {
            let cid = json_u64(&page["cid"]).filter(|cid| *cid > 0)?;
            Some(BiliVideoPage {
                cid,
                page: json_u64(&page["page"]).unwrap_or(0),
                part: clean_string(&page["part"]).unwrap_or_default(),
                duration: json_u64(&page["duration"]).unwrap_or(0),
            })
        })
        .collect()
}

fn bili_cookie_value(jar: &Jar, name: &str) -> Option<String> {
    let url = "https://api.bilibili.com/"
        .parse()
        .expect("valid bilibili URL");
    let header = jar.cookies(&url)?;
    header
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, value)| *key == name && !value.trim().is_empty())
        .map(|(_, value)| value.to_string())
}

fn has_bili_identity(jar: &Jar) -> bool {
    bili_cookie_value(jar, "SESSDATA").is_some() || bili_cookie_value(jar, "buvid3").is_some()
}

fn parse_anonymous_cookies(body: &Value) -> BTreeMap<String, String> {
    let data = &body["data"];
    [
        ("buvid3", "b_3"),
        ("buvid4", "b_4"),
        ("buvid_fp", "buvid_fp"),
        ("buvid_fp_plain", "buvid_fp_plain"),
        ("b_lsid", "b_lsid"),
    ]
    .iter()
    .filter_map(|(name, source)| {
        clean_string(&data[*source])
            .or_else(|| clean_string(&data[*name]))
            .map(|value| ((*name).to_string(), value))
    })
    .collect()
}

/// 指纹应答该缓存什么、缓存多久。没有 buvid3 的应答（风控、报错）等于没拿到，不能占住缓存一小时
fn anonymous_cookie_entry(answer: AppResult<Value>) -> (BTreeMap<String, String>, Duration) {
    match answer.map(|body| parse_anonymous_cookies(&body)) {
        Ok(cookies) if cookies.contains_key("buvid3") => return (cookies, ANONYMOUS_COOKIE_TTL),
        Ok(_) => log::warn!(target: "bilibili", "fingerprint response has no buvid3"),
        Err(error) => log::warn!(target: "bilibili", "fingerprint request failed: {error}"),
    }
    (BTreeMap::new(), ANONYMOUS_COOKIE_RETRY_GAP)
}

fn inject_anonymous_cookies(jar: &Jar, cookies: &BTreeMap<String, String>, max_age: u64) {
    if has_bili_identity(jar) {
        return;
    }
    let url = "https://api.bilibili.com/"
        .parse()
        .expect("valid bilibili URL");
    for (name, value) in cookies {
        jar.add_cookie_str(
            &format!("{name}={value}; Domain=bilibili.com; Path=/; Max-Age={max_age}"),
            &url,
        );
    }
}

fn parse_mixin_key(data: &Value, img_field: &str, sub_field: &str) -> AppResult<String> {
    let img = clean_string(&data[img_field])
        .ok_or_else(|| AppError::Api("Missing WBI image key".into()))?;
    let sub = clean_string(&data[sub_field])
        .ok_or_else(|| AppError::Api("Missing WBI sub key".into()))?;
    let key_part = |url: &str| {
        url.rsplit('/')
            .next()
            .unwrap_or("")
            .split('.')
            .next()
            .unwrap_or("")
            .to_string()
    };
    let key = wbi::get_mixin_key(&key_part(&img), &key_part(&sub));
    if key.len() != 32 {
        return Err(AppError::Api("Invalid WBI image keys".into()));
    }
    Ok(key)
}

fn web_ticket_signature(ts: &str) -> String {
    use hmac::{Hmac, Mac};
    let mut mac = Hmac::<sha2::Sha256>::new_from_slice(b"XgwSnGZ1p").expect("valid HMAC key");
    mac.update(format!("ts{ts}").as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

fn playback_params(bvid: &str, cid: u64, html5: bool) -> BTreeMap<String, String> {
    let mut params = BTreeMap::from([
        ("bvid".into(), bvid.into()),
        ("cid".into(), cid.to_string()),
        ("fnval".into(), if html5 { "0" } else { "272" }.into()),
        ("fnver".into(), "0".into()),
        ("fourk".into(), "0".into()),
        ("otype".into(), "json".into()),
        ("platform".into(), if html5 { "html5" } else { "pc" }.into()),
    ]);
    if html5 {
        params.insert("high_quality".into(), "1".into());
    }
    params
}

async fn fetch_audio_streams<F, Fut>(mut fetch: F) -> AppResult<Vec<BiliAudioStream>>
where
    F: FnMut(bool) -> Fut,
    Fut: std::future::Future<Output = AppResult<Value>>,
{
    let mut last_response = Value::Null;
    for attempt in 0..3 {
        let response = fetch(false).await?;
        let streams = parse_dash_audio_streams(&response);
        if !streams.is_empty() {
            return Ok(streams);
        }
        let has_video = response["data"]["dash"]["video"]
            .as_array()
            .is_some_and(|video| !video.is_empty());
        let has_progressive = response["data"]["durl"]
            .as_array()
            .is_some_and(|durl| !durl.is_empty());
        if !has_video && !has_progressive {
            return Ok(parse_progressive_audio_streams(&response));
        }
        last_response = response;
        if attempt < 2 {
            tokio::time::sleep(Duration::from_millis(250 * (attempt + 1))).await;
        }
    }
    let html5_response = fetch(true).await?;
    let streams = parse_progressive_audio_streams(&html5_response);
    Ok(if streams.is_empty() {
        parse_progressive_audio_streams(&last_response)
    } else {
        streams
    })
}

fn stream_urls(primary: String, backups: &Value) -> Vec<String> {
    let mut candidates = vec![primary];
    candidates.extend(
        backups
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(clean_string),
    );
    let mut deduped = Vec::new();
    for url in candidates {
        let url = url.trim();
        let url = if url.starts_with("//") {
            format!("https:{url}")
        } else {
            url.to_string()
        };
        if !url.is_empty() && !deduped.contains(&url) {
            deduped.push(url);
        }
    }
    deduped.sort_by_key(|url| {
        let host = url::Url::parse(url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_lowercase))
            .unwrap_or_default();
        std::cmp::Reverse(
            if host.starts_with("upos-") && host.contains("bilivideo.") {
                3
            } else if host.contains("bilivideo.") {
                2
            } else if host.ends_with(".mountaintoys.cn") {
                1
            } else {
                0
            },
        )
    });
    deduped
}

fn parse_dash_audio_streams(body: &Value) -> Vec<BiliAudioStream> {
    let dash = &body["data"]["dash"];
    let mut streams = Vec::new();
    let mut append =
        |audio: &Value, tag: Option<&str>, fallback_codec: &str, fallback_mime: &str| {
            let Some(primary) =
                clean_string(&audio["baseUrl"]).or_else(|| clean_string(&audio["base_url"]))
            else {
                return;
            };
            let backups = audio
                .get("backupUrl")
                .filter(|value| value.is_array())
                .unwrap_or(&audio["backup_url"]);
            let candidates = stream_urls(primary, backups);
            let Some(url) = candidates.first().cloned() else {
                return;
            };
            streams.push(BiliAudioStream {
                url,
                bandwidth: json_u64(&audio["bandwidth"]).unwrap_or(0),
                codecs: clean_string(&audio["codecs"]).unwrap_or_else(|| fallback_codec.into()),
                quality_id: json_u64(&audio["id"])
                    .and_then(|id| u32::try_from(id).ok())
                    .unwrap_or(0),
                mime_type: clean_string(&audio["mimeType"])
                    .or_else(|| clean_string(&audio["mime_type"]))
                    .unwrap_or_else(|| fallback_mime.into()),
                quality_tag: tag.map(str::to_string),
                candidate_urls: candidates,
            });
        };
    for audio in dash["audio"].as_array().into_iter().flatten() {
        append(audio, None, "mp4a.40.2", "audio/mp4");
    }
    for audio in dash["dolby"]["audio"].as_array().into_iter().flatten() {
        append(audio, Some("dolby"), "ec-3", "audio/eac3");
    }
    if dash["flac"]["audio"].is_object() {
        append(&dash["flac"]["audio"], Some("hires"), "flac", "audio/flac");
    }
    streams.sort_by_key(|stream| std::cmp::Reverse(stream.bandwidth));
    streams
}

fn parse_progressive_audio_streams(body: &Value) -> Vec<BiliAudioStream> {
    let Some(durl) = body["data"]["durl"]
        .as_array()
        .filter(|durl| durl.len() == 1)
    else {
        return Vec::new();
    };
    let item = &durl[0];
    let Some(primary) = clean_string(&item["url"]) else {
        return Vec::new();
    };
    let backups = item
        .get("backup_url")
        .filter(|value| value.is_array())
        .unwrap_or(&item["backupUrl"]);
    let candidates = stream_urls(primary, backups);
    let duration_ms = json_u64(&item["length"]).unwrap_or(0);
    let size = json_u64(&item["size"]).unwrap_or(0);
    let bandwidth = size
        .saturating_mul(8)
        .saturating_mul(1000)
        .checked_div(duration_ms)
        .unwrap_or(0);
    vec![BiliAudioStream {
        url: candidates[0].clone(),
        candidate_urls: candidates,
        bandwidth,
        codecs: "mp4a.40.2".into(),
        quality_id: 0,
        mime_type: "video/mp4".into(),
        quality_tag: None,
    }]
}

pub fn bili_quality_key(stream: &BiliAudioStream) -> &'static str {
    match stream.quality_tag.as_deref() {
        Some("dolby") => "dolby",
        Some("hires") => "hires",
        Some("lossless") => "lossless",
        _ if is_lossless_stream(stream) => "lossless",
        _ if stream.bandwidth >= 1_000_000 => "hires",
        _ if stream.bandwidth >= 500_000 => "lossless",
        _ if stream.bandwidth >= 180_000 => "high",
        _ if stream.bandwidth >= 120_000 => "medium",
        _ => "low",
    }
}

pub fn is_lossless_stream(stream: &BiliAudioStream) -> bool {
    matches!(stream.quality_tag.as_deref(), Some("hires" | "lossless"))
        || matches!(
            stream
                .mime_type
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
                .as_str(),
            "audio/flac" | "audio/x-flac"
        )
        || stream.codecs.eq_ignore_ascii_case("flac")
}

fn find_video_page_cid(response: &Value, page: u64) -> Option<u64> {
    response["data"]
        .as_array()?
        .iter()
        .find(|item| json_u64(&item["page"]) == Some(page))
        .and_then(|item| json_u64(&item["cid"]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Verify destination matching preserves host-only cookies and excludes unrelated URL paths.
    #[test]
    fn subtitle_cookies_preserve_destination_host_and_path_scope() {
        let jar = Arc::new(Jar::default());
        let origin = "https://www.bilibili.com/".parse().unwrap();
        jar.add_cookie_str(
            "SESSDATA=fixture-session; Domain=bilibili.com; Path=/; Secure",
            &origin,
        );
        jar.add_cookie_str(
            "bili_jct=fixture-csrf; Domain=bilibili.com; Path=/; Secure",
            &origin,
        );
        jar.add_cookie_str("host_only=fixture-www; Path=/; Secure", &origin);
        jar.add_cookie_str(
            "private_path=fixture-private; Domain=bilibili.com; Path=/account; Secure",
            &origin,
        );
        let client = BiliClient::new(&Client::new()).with_cookie_jar(jar);

        for host in ["bilibili.com", "www.bilibili.com", "api.bilibili.com"] {
            let url = format!("https://{host}/subtitle.json").parse().unwrap();
            let cookie = client.subtitle_cookie(&url).unwrap();
            let cookie = cookie.to_str().unwrap();
            assert!(cookie.contains("SESSDATA=fixture-session"));
            assert!(cookie.contains("bili_jct=fixture-csrf"));
            assert_eq!(cookie.contains("host_only="), host == "www.bilibili.com");
            assert!(!cookie.contains("private_path="));
        }
        let anonymous = BiliClient::new(&Client::new());
        assert!(anonymous.subtitle_cookie(&origin).is_none());
    }

    /// Verify subtitle CDN and lookalike domains never receive cookies, including CDN-scoped cookies.
    #[test]
    fn subtitle_cookies_are_omitted_for_cdn_and_lookalike_hosts() {
        let jar = Arc::new(Jar::default());
        let origin = "https://www.bilibili.com/".parse().unwrap();
        jar.add_cookie_str(
            "SESSDATA=fixture-session; Domain=bilibili.com; Path=/; Secure",
            &origin,
        );
        let cdn = "https://aisubtitle.hdslb.com/".parse().unwrap();
        jar.add_cookie_str(
            "cdn_cookie=fixture-cdn; Domain=hdslb.com; Path=/; Secure",
            &cdn,
        );
        let client = BiliClient::new(&Client::new()).with_cookie_jar(jar);

        for host in [
            "hdslb.com",
            "aisubtitle.hdslb.com",
            "i0.hdslb.com",
            "evilbilibili.com",
            "bilibili.com.evil.test",
        ] {
            let url = format!("https://{host}/subtitle.json?auth_key=fixture-signature")
                .parse()
                .unwrap();
            assert!(
                client.subtitle_cookie(&url).is_none(),
                "sent cookies to {host}"
            );
        }
    }

    #[tokio::test]
    async fn created_fav_folders_on_one_page_skip_paged_requests() {
        let mut pages = Vec::new();
        let response = fetch_all_created_fav_folders(|page| {
            pages.push(page);
            std::future::ready(Ok(json!({ "code": 0, "data": { "count": 2, "list": [
                { "id": 1001, "title": "默认收藏夹", "cover": "//i0.hdslb.com/c.jpg" },
                { "id": 1002, "title": "音乐" }
            ] } })))
        })
        .await
        .unwrap();

        assert_eq!(pages, [1]);
        assert_eq!(response["data"]["list"].as_array().unwrap().len(), 2);
        assert_eq!(response["data"]["list"][0]["cover"], "//i0.hdslb.com/c.jpg");
    }

    #[tokio::test]
    async fn truncated_created_fav_folders_merge_pages_dropping_invalid_and_duplicate_entries() {
        // 移植自 Android BiliClientFavoriteFolderTest：补页结果与首页合并，去掉 id 为 0、空标题和重复条目
        let mut pages = Vec::new();
        let response = fetch_all_created_fav_folders(|page| {
            pages.push(page);
            std::future::ready(Ok(match page {
                1 => json!({ "code": 0, "data": { "count": 53, "list": [
                    { "id": 1001, "title": "默认收藏夹" }, { "id": 1002, "title": "音乐" }
                ] } }),
                _ => json!({ "code": 0, "data": { "count": 53, "list": [
                    { "id": 1001, "title": "默认收藏夹" }, { "id": 0, "title": "zero" },
                    { "id": 1004, "title": "  " }, { "id": "1003", "name": "按名称" }
                ] } }),
            }))
        })
        .await
        .unwrap();

        assert_eq!(pages, [1, 2]);
        let ids: Vec<_> = response["data"]["list"]
            .as_array()
            .unwrap()
            .iter()
            .map(|folder| json_u64(&folder["id"]).unwrap())
            .collect();
        assert_eq!(ids, [1001, 1002, 1003]);
    }

    #[tokio::test]
    async fn failed_or_empty_extra_fav_folder_pages_keep_the_folders_already_loaded() {
        for failing in [true, false] {
            let mut pages = Vec::new();
            let response = fetch_all_created_fav_folders(|page| {
                pages.push(page);
                std::future::ready(match page {
                    1 => Ok(json!({ "data": { "count": 500, "list": [{ "id": 1, "title": "first" }] } })),
                    _ if failing => Err(AppError::Api("HTTP 412".into())),
                    _ => Ok(json!({ "data": { "count": 500, "list": [] } })),
                })
            })
            .await
            .unwrap();

            assert_eq!(pages, [1, 2]);
            assert_eq!(
                response["data"]["list"],
                json!([{ "id": 1, "title": "first" }])
            );
        }
        let error = fetch_all_created_fav_folders(|_| {
            std::future::ready(Err::<Value, _>(AppError::Api("first page".into())))
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains("first page"));
    }

    #[test]
    fn finds_cid_for_legacy_page_number() {
        let response = json!({
            "data": [
                { "page": 1, "cid": 101 },
                { "page": 7, "cid": 707 }
            ]
        });

        assert_eq!(find_video_page_cid(&response, 7), Some(707));
        assert_eq!(find_video_page_cid(&response, 2), None);
    }

    #[test]
    fn android_alignment_dash_keeps_backup_cdns_and_audio_metadata() {
        let streams = parse_dash_audio_streams(&json!({ "data": { "dash": {
            "audio": [{ "id": 30280, "base_url": "https://xy.example.bilivideo.cn/a.m4s", "backup_url": ["https://upos-a.bilivideo.com/a.m4s", "https://upos-a.bilivideo.com/a.m4s", "https://other.mountaintoys.cn/a.m4s"], "bandwidth": "192000", "codecs": "mp4a.40.2", "mime_type": "audio/mp4" }],
            "flac": { "audio": { "id": 30251, "baseUrl": "https://upos-a.bilivideo.com/lossless.m4s", "bandwidth": 1411000, "codecs": "fLaC", "mimeType": "audio/flac" } },
            "dolby": { "audio": [{ "id": 30250, "baseUrl": "https://upos-a.bilivideo.com/dolby.m4s", "bandwidth": 448000, "codecs": "ec-3", "mimeType": "audio/eac3" }] }
        } } }));
        let regular = streams
            .iter()
            .find(|stream| stream.quality_id == 30280)
            .unwrap();
        assert_eq!(regular.url, "https://upos-a.bilivideo.com/a.m4s");
        assert_eq!(
            regular.candidate_urls,
            vec![
                "https://upos-a.bilivideo.com/a.m4s",
                "https://xy.example.bilivideo.cn/a.m4s",
                "https://other.mountaintoys.cn/a.m4s"
            ]
        );
        assert_eq!(regular.bandwidth, 192_000);
        assert_eq!(bili_quality_key(regular), "high");
        assert_eq!(bili_quality_key(&streams[0]), "hires");
        let dolby = streams
            .iter()
            .find(|stream| stream.quality_id == 30250)
            .unwrap();
        assert_eq!(bili_quality_key(dolby), "dolby");
        assert_eq!(dolby.mime_type, "audio/eac3");
    }

    #[test]
    fn android_alignment_progressive_fallback_requires_one_complete_segment() {
        let response = json!({ "data": { "durl": [{ "url": "https://xy.example.bilivideo.cn/video.mp4", "backup_url": ["https://upos-a.bilivideo.com/video.mp4"], "size": 1000000, "length": 10000 }] } });
        let streams = parse_progressive_audio_streams(&response);
        assert_eq!(streams[0].url, "https://upos-a.bilivideo.com/video.mp4");
        assert_eq!(streams[0].bandwidth, 800_000);
        assert_eq!(streams[0].mime_type, "video/mp4");
        let split = json!({ "data": { "durl": [{ "url": "https://a/part1.mp4" }, { "url": "https://a/part2.mp4" }] } });
        assert!(parse_progressive_audio_streams(&split).is_empty());
    }

    #[tokio::test]
    async fn android_alignment_empty_dash_retries_then_falls_back_to_html5_mp4() {
        let mut calls = Vec::new();
        let streams = fetch_audio_streams(|html5| {
            calls.push(html5);
            std::future::ready(Ok(if html5 {
                json!({ "data": { "durl": [{ "url": "https://upos-a.bilivideo.com/full.mp4", "size": 1000000, "length": 10000 }] } })
            } else { json!({ "data": { "dash": { "video": [{}], "audio": [] } } }) }))
        }).await.unwrap();
        assert_eq!(streams[0].url, "https://upos-a.bilivideo.com/full.mp4");
        assert_eq!(calls, vec![false, false, false, true]);
        assert_eq!(playback_params("BVfixture", 7, true)["fnval"], "0");
        assert_eq!(playback_params("BVfixture", 7, true)["platform"], "html5");
        assert_eq!(playback_params("BVfixture", 7, true)["high_quality"], "1");
    }

    #[tokio::test]
    async fn android_alignment_empty_dash_recovery_stops_before_html5() {
        let mut calls = Vec::new();
        let streams = fetch_audio_streams(|html5| {
            calls.push(html5);
            std::future::ready(Ok(if calls.len() == 1 {
                json!({ "data": { "dash": { "video": [{}] } } })
            } else {
                json!({ "data": { "dash": { "audio": [{ "baseUrl": "https://upos-a.bilivideo.com/full.m4s", "bandwidth": 192000 }] } } })
            }))
        }).await.unwrap();
        assert_eq!(streams[0].url, "https://upos-a.bilivideo.com/full.m4s");
        assert_eq!(calls, vec![false, false]);
    }

    #[tokio::test]
    async fn android_alignment_empty_unavailable_response_is_not_amplified() {
        let mut calls = 0;
        let streams = fetch_audio_streams(|_| {
            calls += 1;
            std::future::ready(Ok(json!({ "data": {} })))
        })
        .await
        .unwrap();
        assert!(streams.is_empty());
        assert_eq!(calls, 1);
        let mut calls = 0;
        let error = fetch_audio_streams(|_| {
            calls += 1;
            std::future::ready(Err(AppError::Api("restricted fixture".into())))
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains("restricted fixture"));
        assert_eq!(calls, 1);
    }

    #[test]
    fn only_a_usable_fingerprint_is_cached_for_long() {
        let (cookies, ttl) = anonymous_cookie_entry(Ok(
            json!({ "code": 0, "data": { "b_3": "fixture-buvid", "b_4": "fixture-buvid4" } }),
        ));
        assert_eq!(cookies["buvid3"], "fixture-buvid");
        assert_eq!(ttl, ANONYMOUS_COOKIE_TTL);
        // 请求失败或应答里没有指纹：不带指纹继续，过一会儿再要
        for answer in [
            Err(AppError::Api("offline fixture".into())),
            Ok(json!({ "code": -412, "message": "request was banned" })),
            Ok(json!({ "code": 0, "data": { "b_3": "", "b_4": "fixture-buvid4" } })),
        ] {
            let (cookies, ttl) = anonymous_cookie_entry(answer);
            assert!(cookies.is_empty());
            assert_eq!(ttl, ANONYMOUS_COOKIE_RETRY_GAP);
        }
    }

    #[test]
    fn android_alignment_anonymous_cookies_are_allowlisted_and_never_replace_login() {
        let cookies = parse_anonymous_cookies(
            &json!({ "data": { "b_3": "fixture-buvid", "b_4": "fixture-buvid4", "buvid_fp": "fixture-fingerprint", "SESSDATA": "must-not-import" } }),
        );
        assert!(!cookies.contains_key("SESSDATA"));
        let jar = Jar::default();
        let url = "https://api.bilibili.com/".parse().unwrap();
        inject_anonymous_cookies(&jar, &cookies, 3600);
        assert_eq!(
            bili_cookie_value(&jar, "buvid3").as_deref(),
            Some("fixture-buvid")
        );
        jar.add_cookie_str("SESSDATA=fixture-login; Domain=bilibili.com; Path=/", &url);
        let changed = BTreeMap::from([("buvid3".into(), "different-fingerprint".into())]);
        inject_anonymous_cookies(&jar, &changed, 3600);
        assert_eq!(
            bili_cookie_value(&jar, "SESSDATA").as_deref(),
            Some("fixture-login")
        );
        assert_eq!(
            bili_cookie_value(&jar, "buvid3").as_deref(),
            Some("fixture-buvid")
        );
    }

    #[test]
    fn android_alignment_ticket_signature_and_mixin_parsing_match() {
        assert_eq!(
            web_ticket_signature("1700000000"),
            "bb79f0d980ffbb51597aa1a3e8b55603025cc1322ac766f4c1a98852e6182514"
        );
        let nav = json!({ "img_url": "https://i.example/7cd084941338484aae1ad9425b84077c.png", "sub_url": "https://i.example/4932caff0ff746eab6f01bf08b70ac45.png" });
        assert_eq!(
            parse_mixin_key(&nav, "img_url", "sub_url").unwrap(),
            "ea1db124af3c7062474693fa704f4ff8"
        );
        let ticket = json!({ "img": nav["img_url"], "sub": nav["sub_url"] });
        assert_eq!(
            parse_mixin_key(&ticket, "img", "sub").unwrap(),
            "ea1db124af3c7062474693fa704f4ff8"
        );
        assert!(parse_mixin_key(
            &json!({ "img_url": "x", "sub_url": "y" }),
            "img_url",
            "sub_url"
        )
        .is_err());
    }

    #[test]
    fn view_keeps_the_ugc_season_for_collection_share_links() {
        let info = video_info_from_view(&json!({
            "bvid": "BV1xx411c7mD", "aid": 170001, "owner": { "mid": 42, "name": "UP" },
            "ugc_season": { "id": 3001, "mid": 43, "title": "合集" }
        }));
        assert_eq!(
            info.ugc_season,
            Some(BiliUgcSeason {
                id: 3001,
                mid: 43,
                title: "合集".into()
            })
        );
        let by_season_id = video_info_from_view(&json!({ "ugc_season": { "season_id": "3002" } }));
        assert_eq!(
            by_season_id
                .ugc_season
                .map(|season| (season.id, season.mid)),
            Some((3002, 0))
        );
        assert!(video_info_from_view(&json!({ "ugc_season": { "id": 0 } }))
            .ugc_season
            .is_none());
        assert!(video_info_from_view(&json!({})).ugc_season.is_none());
    }

    #[test]
    fn android_alignment_video_pages_preserve_explicit_cid() {
        let pages = parse_video_pages(
            &json!({ "pages": [{ "page": 1, "cid": 101, "part": "first" }, { "page": "7", "cid": "707", "part": "requested", "duration": "180" }] }),
        );
        assert_eq!(pages[1].cid, 707);
        assert_eq!(pages[1].duration, 180);
        assert!(!pages.iter().any(|page| page.cid == 999));
    }

    /// 起一个只回一次固定响应的本地服务，拿到真实的 reqwest 响应
    async fn local_response(status: &str, body: &str) -> reqwest::Response {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = [0_u8; 1024];
            let _ = socket.read(&mut buffer).await;
            let _ = socket.write_all(reply.as_bytes()).await;
            let _ = socket.shutdown().await;
        });
        Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(format!(
                "http://{address}/x/v3/fav/resource/list?w_rid=fixture"
            ))
            .send()
            .await
            .unwrap()
    }

    async fn risk_control_error() -> AppError {
        let response = local_response("412 Precondition Failed", "<html>risk control</html>").await;
        read_bili_json(response, "bilibili api").await.unwrap_err()
    }

    fn resource_page(count: u64, has_more: bool, ids: &[u64]) -> Value {
        let medias: Vec<_> = ids
            .iter()
            .map(|id| json!({ "type": 2, "id": id, "bvid": format!("BV{id}"), "title": format!("item {id}") }))
            .collect();
        json!({ "code": 0, "data": {
            "info": { "id": 1001, "title": "默认收藏夹", "media_count": count },
            "medias": medias,
            "has_more": has_more
        } })
    }

    fn archive_page(total: u64, archives: Value) -> Value {
        json!({ "code": 0, "data": { "meta": { "total": total }, "archives": archives } })
    }

    fn item_ids(items: &[Value], key: &str) -> Vec<u64> {
        items
            .iter()
            .map(|item| json_u64(&item[key]).unwrap())
            .collect()
    }

    fn sorted(pages: &std::sync::Mutex<Vec<u32>>) -> Vec<u32> {
        let mut pages = pages.lock().unwrap().clone();
        pages.sort_unstable();
        pages
    }

    #[tokio::test]
    async fn http_412_is_kept_as_risk_control_while_other_failures_are_not() {
        let error = risk_control_error().await;
        assert!(is_bili_risk_control(&error));
        // 签名 URL 不能进错误文案和日志
        assert!(!error.to_string().contains("w_rid"));

        let response = local_response("500 Internal Server Error", r#"{"code":-500}"#).await;
        let server_error = read_bili_json(response, "bilibili api").await.unwrap_err();
        assert!(!is_bili_risk_control(&server_error));
        assert!(server_error.to_string().contains("HTTP 500"));
        assert!(!is_bili_risk_control(&AppError::Api("HTTP 412".into())));

        let response = local_response("200 OK", r#"{"code":0}"#).await;
        assert_eq!(
            read_bili_json(response, "bilibili api").await.unwrap()["code"],
            0
        );
    }

    #[tokio::test]
    async fn favorite_items_fetch_remaining_pages_and_skip_a_failed_page() {
        // 移植自 Android BiliClientFavoriteFolderTest：单页失败只记缺页，不影响其它页
        let requested = std::sync::Mutex::new(Vec::new());
        let result = collect_favorite_items(&resource_page(45, true, &[1, 2]), |page| {
            requested.lock().unwrap().push(page);
            std::future::ready(match page {
                2 => Ok(resource_page(45, true, &[2, 3])),
                _ => Err(AppError::Api("bilibili api: HTTP 500".into())),
            })
        })
        .await;

        assert_eq!(item_ids(&result.items, "id"), [1, 2, 3]);
        assert_eq!(result.missing_pages, 1);
        assert!(!result.risk_controlled);
        assert_eq!(sorted(&requested), [2, 3]);
    }

    #[tokio::test]
    async fn risk_control_on_a_favorite_page_stops_paging_and_reports_the_missing_pages() {
        // 160 条共 8 页：第 3 页 412 后，第 5～8 页不再请求，连同第 3 页记 5 页缺页
        let requested = std::sync::Mutex::new(Vec::new());
        let result = collect_favorite_items(&resource_page(160, true, &[1]), |page| {
            requested.lock().unwrap().push(page);
            async move {
                if page == 3 {
                    Err(risk_control_error().await)
                } else {
                    Ok(resource_page(160, true, &[u64::from(page)]))
                }
            }
        })
        .await;

        assert_eq!(item_ids(&result.items, "id"), [1, 2, 4]);
        assert_eq!(result.missing_pages, 5);
        assert!(result.risk_controlled);
        assert_eq!(sorted(&requested), [2, 3, 4]);
    }

    #[tokio::test]
    async fn favorite_pages_run_at_most_three_at_a_time_with_a_gap_between_chunks() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        let in_flight = AtomicUsize::new(0);
        let max_in_flight = AtomicUsize::new(0);
        let timings = std::sync::Mutex::new(std::collections::HashMap::new());
        let result = collect_favorite_items(&resource_page(200, true, &[1]), |page| {
            let (in_flight, max_in_flight, timings) = (&in_flight, &max_in_flight, &timings);
            async move {
                let started = Instant::now();
                max_in_flight.fetch_max(in_flight.fetch_add(1, SeqCst) + 1, SeqCst);
                tokio::time::sleep(Duration::from_millis(40)).await;
                in_flight.fetch_sub(1, SeqCst);
                timings
                    .lock()
                    .unwrap()
                    .insert(page, (started, Instant::now()));
                Ok(resource_page(200, true, &[u64::from(page)]))
            }
        })
        .await;

        assert_eq!(item_ids(&result.items, "id"), (1..=10).collect::<Vec<_>>());
        assert_eq!((result.missing_pages, result.capped), (0, false));
        assert_eq!(max_in_flight.load(SeqCst), 3);
        let timings = timings.lock().unwrap();
        let first_chunk_done = [2, 3, 4].iter().map(|page| timings[page].1).max().unwrap();
        let gap = timings[&5].0.duration_since(first_chunk_done);
        assert!(
            gap >= Duration::from_millis(200),
            "gap between chunks was {gap:?}"
        );
    }

    #[tokio::test]
    async fn complete_first_favorite_page_is_returned_without_further_requests() {
        for first in [resource_page(45, false, &[1]), resource_page(1, true, &[1])] {
            let result =
                collect_favorite_items(&first, |_| -> std::future::Ready<AppResult<Value>> {
                    unreachable!("the first page is already complete")
                })
                .await;
            assert_eq!(item_ids(&result.items, "id"), [1]);
            assert_eq!(result.missing_pages, 0);
        }
    }

    #[tokio::test]
    async fn pages_beyond_the_safety_cap_are_not_requested_and_marked_capped() {
        let requested = std::sync::Mutex::new(Vec::new());
        let result = fetch_remaining_pages(95, 10, 3, |page| {
            requested.lock().unwrap().push(page);
            std::future::ready(Ok(vec![page]))
        })
        .await;

        assert_eq!(result.items, [2, 3]);
        assert!(result.capped);
        assert_eq!(result.missing_pages, 0);
        assert_eq!(sorted(&requested), [2, 3]);
    }

    #[tokio::test]
    async fn collection_archives_report_pages_that_failed_to_load() {
        let result = collect_collection_archives(|page| {
            std::future::ready(match page {
                1 => Ok(archive_page(
                    65,
                    json!([{ "aid": 1, "bvid": "BV1", "title": "a" }]),
                )),
                2 => Ok(archive_page(
                    65,
                    json!([{ "aid": 2, "bvid": "BV2", "title": "b" }]),
                )),
                _ => Err(AppError::Api("bilibili wbi: HTTP 500".into())),
            })
        })
        .await
        .unwrap();
        assert_eq!(item_ids(&result.items, "aid"), [1, 2]);
        assert_eq!(result.missing_pages, 1);

        let error = collect_collection_archives(|_| {
            std::future::ready(Err::<Value, _>(AppError::Api("first page".into())))
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains("first page"));
    }

    #[tokio::test]
    async fn collection_archives_merge_pages_and_dedupe_by_bvid_or_aid() {
        let requested = std::sync::Mutex::new(Vec::new());
        let result = collect_collection_archives(|page| {
            requested.lock().unwrap().push(page);
            std::future::ready(Ok(match page {
                1 => archive_page(
                    35,
                    json!([{ "aid": 1, "bvid": "BV1", "title": "a" }, { "aid": 2, "bvid": "", "title": "b" }]),
                ),
                _ => archive_page(
                    35,
                    json!([{ "aid": 2, "bvid": "", "title": "b" }, { "aid": 3, "bvid": "BV3", "title": "c" }]),
                ),
            }))
        })
        .await
        .unwrap();
        assert_eq!(item_ids(&result.items, "aid"), [1, 2, 3]);
        assert_eq!(sorted(&requested), [1, 2]);

        // page.total 优先于 meta.total；总数不超过一页时不再翻页
        let single = collect_collection_archives(|page| {
            assert_eq!(page, 1);
            std::future::ready(Ok(archive_page(1, json!([{ "aid": 9, "bvid": "BV9" }]))))
        })
        .await
        .unwrap();
        assert_eq!(item_ids(&single.items, "aid"), [9]);
        let by_page_total = collect_collection_archives(|page| {
            std::future::ready(Ok(json!({ "data": {
                "meta": { "total": 4 }, "page": { "total": 31 },
                "archives": [{ "aid": page, "bvid": format!("BV{page}") }]
            } })))
        })
        .await
        .unwrap();
        assert_eq!(item_ids(&by_page_total.items, "aid"), [1, 2]);
    }

    fn favorite_item(id: u64, bvid: Option<&str>) -> Value {
        json!({
            "type": 2, "id": id, "bvid": bvid, "title": "Video", "cover": "https://cover.jpg",
            "duration": 60, "upper": { "mid": 7, "name": "Uploader" }, "fav_time": 5
        })
    }

    fn favorite_collection(id: u64) -> Value {
        json!({ "type": 21, "id": id, "title": "Season", "upper": { "mid": 7, "name": "" } })
    }

    #[tokio::test]
    async fn favorite_items_expand_collections_and_skip_unplayable_entries() {
        // 移植自 Android BiliPlaylistDetailMappingTest；Desktop 的曲目 id 依赖 bvid，合集里缺 bvid 的视频也一并跳过
        let requested = std::sync::Mutex::new(Vec::new());
        let mut audio = favorite_item(3, Some("BV3"));
        audio["type"] = json!(12);
        let items = [
            favorite_item(1, Some("BV1")),
            favorite_item(2, None),
            audio,
            favorite_collection(40),
            favorite_item(1, Some("BV1")),
        ];
        let result = expand_favorite_items(&items, false, |upper_mid, season_id| {
            requested.lock().unwrap().push((upper_mid, season_id));
            std::future::ready(Ok(BiliPagedItems {
                items: vec![
                    json!({ "aid": 5, "bvid": "BV5", "title": "Archive 5", "pic": "http://archive.jpg", "duration": 30 }),
                    json!({ "aid": 6, "bvid": "", "title": "Archive 6" }),
                ],
                missing_pages: 2,
                risk_controlled: false,
                capped: false,
            }))
        })
        .await;

        assert_eq!(*requested.lock().unwrap(), [(7, 40)]);
        let bvids: Vec<_> = result
            .items
            .iter()
            .map(|video| video.bvid.as_str())
            .collect();
        assert_eq!(bvids, ["BV1", "BV5"]);
        assert_eq!(
            result.items[1],
            BiliFavoriteVideo {
                aid: 5,
                bvid: "BV5".into(),
                title: "Archive 5".into(),
                uploader: "Season".into(),
                uploader_mid: 7,
                cover: "https://archive.jpg".into(),
                duration_sec: 30,
            }
        );
        assert_eq!(result.items[0].uploader, "Uploader");
        assert_eq!(result.missing_pages, 2);
    }

    #[tokio::test]
    async fn failed_collection_loads_are_counted_as_missing_pages() {
        let result = expand_favorite_items(
            &[favorite_collection(40), favorite_collection(41)],
            false,
            |_, _| {
                std::future::ready(Err::<BiliPagedItems<Value>, _>(AppError::Api(
                    "offline".into(),
                )))
            },
        )
        .await;
        assert!(result.items.is_empty());
        assert_eq!(result.missing_pages, 2);
        assert!(!result.risk_controlled);
    }

    #[tokio::test]
    async fn risk_control_skips_the_remaining_collections() {
        let requested = std::sync::Mutex::new(Vec::new());
        let items = [
            favorite_collection(40),
            favorite_item(1, Some("BV1")),
            favorite_collection(41),
        ];
        let result = expand_favorite_items(&items, false, |_, season_id| {
            requested.lock().unwrap().push(season_id);
            async { Err(risk_control_error().await) }
        })
        .await;
        assert_eq!(*requested.lock().unwrap(), [40]);
        assert_eq!(result.items.len(), 1);
        assert_eq!(result.missing_pages, 2);
        assert!(result.risk_controlled);

        // 收藏夹翻页时已经碰到风控：一个合集都不展开
        let result = expand_favorite_items(
            &[favorite_collection(40)],
            true,
            |_, _| -> std::future::Ready<AppResult<BiliPagedItems<Value>>> {
                unreachable!("risk control already hit")
            },
        )
        .await;
        assert_eq!(result.missing_pages, 1);
    }

    #[test]
    fn latest_page_signature_changes_with_any_visible_item_field() {
        let mut second = favorite_item(10, None);
        second["fav_time"] = Value::Null;
        let page = json!({ "data": {
            "info": { "media_count": 2 },
            "medias": [favorite_item(10, Some("BV1")), second, 9]
        } });
        assert_eq!(
            favorite_page_signature(&page),
            "2#2:10:BV1:5:60:Video|2:10::0:60:Video|"
        );

        let mut renamed = page.clone();
        renamed["data"]["medias"][0]["title"] = json!("Renamed");
        assert_ne!(
            favorite_page_signature(&page),
            favorite_page_signature(&renamed)
        );
        let mut legacy = page.clone();
        legacy["data"]["medias"][1]["bv_id"] = json!("BV2");
        assert!(favorite_page_signature(&legacy).contains("2:10:BV2:0:60:Video|"));
    }

    #[tokio::test]
    async fn matching_first_page_signature_skips_paging_and_collection_expansion() {
        let first = json!({ "code": 0, "data": {
            "info": { "id": 1001, "title": "默认收藏夹", "media_count": 45 },
            "has_more": true,
            "medias": [
                { "type": 2, "id": 1, "bvid": "BV1", "title": "one", "cover": "//i0.hdslb.com/1.jpg",
                  "duration": 61, "upper": { "mid": 5, "name": "U5" }, "fav_time": 9 },
                { "type": 21, "id": 40, "title": "合集", "upper": { "mid": 7, "name": "UP" } }
            ]
        } });
        let signature = favorite_page_signature(&first);
        let unchanged = load_favorite_folder_contents(
            first.clone(),
            Some(&signature),
            |_| -> std::future::Ready<AppResult<Value>> { unreachable!("signature matched") },
            |_, _| -> std::future::Ready<AppResult<BiliPagedItems<Value>>> {
                unreachable!("signature matched")
            },
        )
        .await;
        assert!(unchanged.unchanged);
        assert!(unchanged.videos.is_empty());
        assert!(!unchanged.has_collections, "没有翻页时不知道有没有合集");
        assert_eq!(unchanged.signature, signature);
        assert_eq!(unchanged.info["title"], "默认收藏夹");

        let refreshed = load_favorite_folder_contents(
            first,
            Some("stale"),
            |page| std::future::ready(Ok(resource_page(45, true, &[u64::from(page)]))),
            |_, season_id| {
                std::future::ready(Ok(BiliPagedItems::complete(vec![
                    json!({ "aid": season_id, "bvid": format!("BV{season_id}"), "title": "in season" }),
                ])))
            },
        )
        .await;
        assert!(!refreshed.unchanged);
        let bvids: Vec<_> = refreshed
            .videos
            .iter()
            .map(|video| video.bvid.as_str())
            .collect();
        assert_eq!(bvids, ["BV1", "BV40", "BV2", "BV3"]);
        assert_eq!(refreshed.videos[0].cover, "https://i0.hdslb.com/1.jpg");
        assert_eq!(
            (
                refreshed.videos[0].duration_sec,
                refreshed.videos[0].uploader.as_str()
            ),
            (61, "U5")
        );
        assert_eq!(refreshed.videos[1].uploader, "UP");
        assert_eq!((refreshed.missing_pages, refreshed.capped), (0, false));
        assert!(refreshed.has_collections);

        let videos_only = load_favorite_folder_contents(
            resource_page(1, false, &[7]),
            None,
            |_| -> std::future::Ready<AppResult<Value>> { unreachable!("single page") },
            |_, _| -> std::future::Ready<AppResult<BiliPagedItems<Value>>> {
                unreachable!("no collection")
            },
        )
        .await;
        assert!(!videos_only.has_collections);
    }

    fn watch_later_entry(aid: u64) -> Value {
        watch_later_entry_with_cover(aid, &format!("http://i0.hdslb.com/{aid}.jpg"))
    }

    fn watch_later_entry_with_cover(aid: u64, pic: &str) -> Value {
        json!({
            "aid": aid, "bvid": format!("BV{aid}"), "title": format!("Video {aid}"), "pic": pic,
            "duration": 60 + aid, "owner": { "mid": 6 + aid, "name": format!("Up {aid}") }
        })
    }

    fn watch_later_page(count: u64, list: Vec<Value>) -> Value {
        json!({ "code": 0, "data": { "count": count, "list": list } })
    }

    #[test]
    fn watch_later_requests_match_the_android_query() {
        let params = watch_later_params(3);
        let query: Vec<_> = params
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        assert_eq!(
            query,
            [
                ("asc", "false"),
                ("key", ""),
                ("need_split", "true"),
                ("pn", "3"),
                ("ps", "20"),
                ("viewed", "0"),
                ("web_location", "333.881"),
            ]
        );
    }

    #[tokio::test]
    async fn watch_later_pages_follow_the_account_count_and_keep_only_playable_videos() {
        // 移植自 Android BiliClientWatchLaterTest：番剧、课堂和失效稿件不进列表，跨页重复的按 bvid 去重
        let pgc = json!({ "aid": 900, "bvid": "BV900", "title": "番剧", "is_pgc": true, "pic": "", "duration": 1400 });
        let pugv = json!({ "aid": 901, "bvid": "BV901", "title": "课堂", "is_pugv": true, "pic": "", "duration": 1400 });
        let invalid = json!({ "aid": 0, "bvid": "", "title": "已失效视频" });
        let requested = std::sync::Mutex::new(Vec::new());
        let result = collect_watch_later(|page| {
            requested.lock().unwrap().push(page);
            std::future::ready(match page {
                1 => Ok(watch_later_page(
                    23,
                    (1..=18)
                        .map(watch_later_entry)
                        .chain([pgc.clone(), pugv.clone()])
                        .collect(),
                )),
                2 => Ok(watch_later_page(
                    23,
                    vec![
                        watch_later_entry(19),
                        watch_later_entry(1),
                        invalid.clone(),
                        watch_later_entry_with_cover(20, "//i0.hdslb.com/c.jpg"),
                    ],
                )),
                _ => Err(AppError::Api("unexpected watch later page".into())),
            })
        })
        .await
        .unwrap();

        assert_eq!((result.missing_pages, result.capped), (0, false));
        let aids: Vec<_> = result.videos.iter().map(|video| video.aid).collect();
        assert_eq!(aids, (1..=20).collect::<Vec<_>>());
        assert_eq!(
            result.videos[0],
            BiliFavoriteVideo {
                aid: 1,
                bvid: "BV1".into(),
                title: "Video 1".into(),
                uploader: "Up 1".into(),
                uploader_mid: 7,
                cover: "https://i0.hdslb.com/1.jpg".into(),
                duration_sec: 61,
            }
        );
        assert_eq!(result.videos[19].cover, "https://i0.hdslb.com/c.jpg");
        assert_eq!(sorted(&requested), [1, 2]);
    }

    #[tokio::test]
    async fn a_failed_watch_later_page_is_reported_as_missing_instead_of_a_shorter_list() {
        let result = collect_watch_later(|page| async move {
            match page {
                1 => Ok(watch_later_page(
                    41,
                    (1..=20).map(watch_later_entry).collect(),
                )),
                2 => Err(risk_control_error().await),
                _ => Ok(watch_later_page(41, vec![watch_later_entry(41)])),
            }
        })
        .await
        .unwrap();

        assert_eq!(result.missing_pages, 1);
        let aids: Vec<_> = result.videos.iter().map(|video| video.aid).collect();
        assert_eq!(aids, (1..=20).chain([41]).collect::<Vec<_>>());
    }

    #[tokio::test]
    async fn a_watch_later_rejection_such_as_a_signed_out_account_surfaces_as_an_error() {
        let error = collect_watch_later(|_| {
            std::future::ready(validate_bili_response(
                json!({ "code": -101, "message": "账号未登录" }),
            ))
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains("code=-101"));
    }

    #[test]
    fn watch_later_count_is_never_below_the_items_on_the_page() {
        let (count, videos) = parse_watch_later_page(&watch_later_page(
            1,
            (1..=3).map(watch_later_entry).collect(),
        ));
        assert_eq!((count, videos.len()), (3, 3));
        let (count, videos) = parse_watch_later_page(&json!({ "code": 0, "data": {} }));
        assert_eq!((count, videos.len()), (0, 0));
    }
}
