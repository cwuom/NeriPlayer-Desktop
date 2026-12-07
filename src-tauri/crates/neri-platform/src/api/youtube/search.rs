use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::client::{RequestLocale, YouTubeClient, YtSearchResult};
use neri_common::error::{AppError, AppResult};

const SONG_PARAMS: &str = "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D";
const VIDEO_PARAMS: &str = "EgWKAQIQAWoKEAkQChAFEAMQBA%3D%3D";
const CREATOR_PARAMS: &str = "EgWKAQIgAWoKEAkQChAFEAMQBA%3D%3D";
const ALBUM_PARAMS: &str = "EgWKAQIYAWoKEAkQChAFEAMQBA%3D%3D";
const FEATURED_PLAYLIST_PARAMS: &str = "EgeKAQQoADgBagwQDhAKEAMQBRAJEAQ%3D";
const COMMUNITY_PLAYLIST_PARAMS: &str = "EgeKAQQoAEABagoQAxAEEAoQCRAF";
const CREATOR_LIMIT: usize = 20;
/// 游标来自前端，超长的 token 一律当作无效输入
const MAX_TOKEN_LEN: usize = 16384;

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YtCreatorResult {
    pub browse_id: String,
    pub title: String,
    pub subtitle: String,
    pub cover_url: Option<String>,
}

/// 专辑、歌单搜索结果，打开时都走歌单详情
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YtCollectionResult {
    pub browse_id: String,
    pub title: String,
    pub subtitle: String,
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchCollectionKind {
    Album,
    FeaturedPlaylist,
    CommunityPlaylist,
}

impl SearchCollectionKind {
    fn params(self) -> &'static str {
        match self {
            Self::Album => ALBUM_PARAMS,
            Self::FeaturedPlaylist => FEATURED_PLAYLIST_PARAMS,
            Self::CommunityPlaylist => COMMUNITY_PLAYLIST_PARAMS,
        }
    }

    fn item_type(self) -> BrowseItemType {
        match self {
            Self::Album => BrowseItemType::Album,
            Self::FeaturedPlaylist | Self::CommunityPlaylist => BrowseItemType::Playlist,
        }
    }
}

/// 搜索续页游标：续页沿用首屏实际用的 locale，visited_tokens 防止 token 绕圈（对齐 Android YouTubeMusicSearchCursor）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchCursor {
    pub token: String,
    pub locale: RequestLocale,
    pub visited_tokens: Vec<String>,
}

impl SearchCursor {
    /// 前端原样交回的不透明游标
    pub fn encode(&self) -> AppResult<String> {
        serde_json::to_string(self).map_err(Into::into)
    }

    pub fn decode(raw: &str) -> AppResult<Self> {
        let invalid = || AppError::Api("Invalid YouTube search cursor".into());
        let cursor: Self = serde_json::from_str(raw).map_err(|_| invalid())?;
        let valid_token = |token: &str| {
            !token.trim().is_empty()
                && token.len() <= MAX_TOKEN_LEN
                && !token.chars().any(char::is_control)
        };
        if !valid_token(&cursor.token)
            || cursor.visited_tokens.len() >= PAGE_LIMIT
            || !cursor.visited_tokens.iter().all(|token| valid_token(token))
            || !cursor.locale.is_valid()
        {
            return Err(invalid());
        }
        Ok(cursor)
    }
}

/// 一页搜索结果；next 为空表示没有下一页
#[derive(Debug, Clone)]
pub struct SearchPage<T> {
    pub items: Vec<T>,
    pub next: Option<SearchCursor>,
}

const RESULT_LIMIT: usize = 30;
const PAGE_LIMIT: usize = 80;

fn text(node: &Value) -> String {
    node["simpleText"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| {
            node["runs"]
                .as_array()
                .map(|runs| runs.iter().filter_map(|run| run["text"].as_str()).collect())
                .unwrap_or_default()
        })
}

fn column(renderer: &Value, index: usize) -> &Value {
    &renderer["flexColumns"][index]["musicResponsiveListItemFlexColumnRenderer"]["text"]
}

fn video_id(renderer: &Value) -> Option<&str> {
    for path in [
        "/playlistItemData/videoId",
        "/navigationEndpoint/watchEndpoint/videoId",
        "/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId",
    ] {
        if let Some(value) = renderer.pointer(path).and_then(Value::as_str).filter(|value| !value.trim().is_empty()) { return Some(value); }
    }
    if let Some(id) = renderer["flexColumns"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|col| {
            col["musicResponsiveListItemFlexColumnRenderer"]["text"]["runs"]
                .as_array()
                .into_iter()
                .flatten()
        })
        .find_map(|run| {
            run.pointer("/navigationEndpoint/watchEndpoint/videoId")
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
        })
    {
        return Some(id);
    }
    renderer.pointer("/menu/menuRenderer/items").and_then(Value::as_array)?.iter().find_map(|item| {
        ["/menuNavigationItemRenderer/navigationEndpoint/watchEndpoint/videoId", "/menuServiceItemRenderer/serviceEndpoint/queueAddEndpoint/queueTarget/videoId", "/menuServiceItemRenderer/serviceEndpoint/queueAddEndpoint/queueTarget/onEmptyQueue/watchEndpoint/videoId"]
            .iter().find_map(|path| item.pointer(path).and_then(Value::as_str).filter(|value| !value.trim().is_empty()))
    })
}

fn thumbnail(renderer: &Value) -> Option<String> {
    for path in [
        "/thumbnail/musicThumbnailRenderer/thumbnail/thumbnails",
        "/thumbnail/croppedSquareThumbnailRenderer/thumbnail/thumbnails",
        "/thumbnail/thumbnail/thumbnails",
        "/thumbnail/thumbnails",
        "/thumbnailRenderer/musicThumbnailRenderer/thumbnail/thumbnails",
    ] {
        if let Some(url) = renderer
            .pointer(path)
            .and_then(Value::as_array)
            .and_then(|array| array.last())
            .and_then(|item| item["url"].as_str())
            .filter(|value| !value.trim().is_empty())
        {
            return Some(if url.starts_with("//") {
                format!("https:{url}")
            } else {
                url.trim().into()
            });
        }
    }
    None
}

/// 播放量、订阅者等统计片段的关键词（对齐 Android SEARCH_STAT_TOKENS）；
/// 前端 youtubeHomeLayout.ts 的 YOUTUBE_STAT_TOKENS 有一份相同的词表，单测校验两边一致
const SEARCH_STAT_TOKENS: &[&str] = &[
    "播放",
    "观看",
    "views",
    "view",
    "listeners",
    "listener",
    "monthly",
    "观众",
    "订阅者",
    "subscriber",
    "wiedergaben",
    "aufrufe",
    "reproducciones",
    "visualizaciones",
    "visualizações",
    "vues",
    "écoutes",
    "視聴",
    "再生",
    "조회",
    "회 재생",
];

/// 必须带数字才算统计：名字里含 view、monthly 等子串的歌手（如 Preview）不能被丢掉
fn looks_like_search_stat_text(text: &str) -> bool {
    let normalized = text.trim().to_lowercase();
    normalized.chars().any(char::is_numeric)
        && SEARCH_STAT_TOKENS
            .iter()
            .any(|token| normalized.contains(token))
}

fn parse_row(renderer: &Value) -> Option<YtSearchResult> {
    let title = text(column(renderer, 0));
    if title.trim().is_empty() {
        return None;
    }
    let id = video_id(renderer)?;
    let mut artists = Vec::new();
    let mut album = String::new();
    let runs = column(renderer, 1)["runs"].as_array();
    for (index, run) in runs.into_iter().flatten().enumerate().step_by(2) {
        let label = run["text"].as_str().unwrap_or_default().trim();
        let endpoint = &run["navigationEndpoint"]["browseEndpoint"];
        let browse_id = endpoint["browseId"].as_str().unwrap_or_default();
        let page_type = endpoint
            .pointer(
                "/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType",
            )
            .and_then(Value::as_str)
            .unwrap_or_default();
        let normalized = label.to_lowercase().replace(' ', "");
        if label.is_empty()
            || (index == 0
                && runs.is_some_and(|runs| runs.len() >= 3)
                && matches!(
                    normalized.as_str(),
                    "song" | "songs" | "video" | "videos" | "歌曲" | "曲" | "视频" | "mv"
                ))
            || (label.contains(':') && label.split(':').all(|part| part.parse::<u64>().is_ok()))
        {
            continue;
        }
        // 带专辑链接的片段先认专辑，专辑名里有数字和 views 之类的词也不算统计（对齐 Android searchMetadataKind）
        if page_type == "MUSIC_PAGE_TYPE_ALBUM"
            || browse_id.starts_with("MPRE")
            || browse_id.contains("release_detail")
        {
            album = label.into();
        } else if !looks_like_search_stat_text(label)
            && !artists.iter().any(|artist| artist == label)
        {
            artists.push(label.to_owned());
        }
    }
    if runs.is_none() {
        if let Some(label) = text(column(renderer, 1))
            .split(['•', '·'])
            .map(str::trim)
            .find(|value| {
                !(value.is_empty()
                    || value.contains(':')
                        && value.split(':').all(|part| part.parse::<u64>().is_ok()))
            })
        {
            artists.push(label.into());
        }
    }
    if album.is_empty() && artists.len() >= 2 {
        album = artists.pop().unwrap_or_default();
    }
    Some(YtSearchResult {
        video_id: id.into(),
        title,
        artist: artists.join(" / "),
        album,
        duration_ms: super::duration::extract_track_duration_ms(renderer),
        thumbnail_url: thumbnail(renderer),
    })
}

pub(super) fn parse_page(root: &Value, limit: usize) -> Vec<YtSearchResult> {
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![root];
    let mut visited = 0;
    while let Some(node) = stack.pop() {
        visited += 1;
        if visited > 8000 || rows.len() >= limit {
            break;
        }
        if let Some(renderer) = node.get("musicResponsiveListItemRenderer") {
            if let Some(row) = parse_row(renderer) {
                if seen.insert(row.video_id.clone()) {
                    rows.push(row);
                }
            }
        }
        match node {
            Value::Object(object) => stack.extend(object.values().rev()),
            Value::Array(array) => stack.extend(array.iter().rev()),
            _ => {}
        }
    }
    rows
}

pub(super) fn request_body(query: &str, params: &str, continuation: Option<&str>) -> Value {
    let mut body = json!({"query": query, "params": params});
    if let Some(token) = continuation {
        body["continuation"] = json!(token);
    }
    body
}

async fn collect_with<F, Fut>(
    query: &str,
    params: &str,
    mut send: F,
) -> AppResult<Vec<YtSearchResult>>
where
    F: FnMut(Value) -> Fut,
    Fut: std::future::Future<Output = AppResult<Value>>,
{
    let mut rows = Vec::new();
    let mut seen_rows = HashSet::new();
    let mut seen_tokens = HashSet::new();
    let mut continuation = None;
    for page in 0..PAGE_LIMIT {
        let body = request_body(query, params, continuation.as_deref());
        let response = match send(body).await {
            Ok(value) => value,
            Err(error) if page == 0 => return Err(error),
            Err(_) => break,
        };
        for row in parse_page(&response, RESULT_LIMIT) {
            if seen_rows.insert(row.video_id.clone()) {
                rows.push(row);
            }
            if rows.len() >= RESULT_LIMIT {
                return Ok(rows);
            }
        }
        continuation = extract_search_continuation(&response);
        if !continuation
            .as_ref()
            .is_some_and(|token| seen_tokens.insert(token.clone()))
        {
            break;
        }
    }
    Ok(rows)
}

async fn collect(
    client: &YouTubeClient,
    query: &str,
    params: &str,
) -> AppResult<Vec<YtSearchResult>> {
    // 续页沿用首屏实际用的 locale，首屏缺筛选 shelf 时由客户端换兜底 locale
    let locale = parking_lot::Mutex::new(None::<RequestLocale>);
    collect_with(query, params, |body| {
        let locale = &locale;
        async move {
            let preferred = locale.lock().clone();
            let (mut response, used) = client
                .innertube_post_in("search", &body, preferred.as_ref(), true)
                .await?;
            *locale.lock() = Some(used);
            super::content::apply_catalog_filter(&mut response);
            Ok(response)
        }
    })
    .await
}

/// 首个筛选 shelf 的 continuations → musicShelfContinuation → 各结果数组里的 continuationItemRenderer
/// （对齐 Android extractSearchContinuation）
fn extract_search_continuation(root: &Value) -> Option<String> {
    search_shelves(root)
        .first()
        .and_then(|shelf| renderer_continuation(shelf))
        .or_else(|| {
            root.pointer("/continuationContents/musicShelfContinuation")
                .and_then(renderer_continuation)
        })
        .or_else(|| {
            search_content_arrays(root)
                .into_iter()
                .find_map(items_continuation)
        })
}

fn renderer_continuation(renderer: &Value) -> Option<String> {
    renderer["continuations"]
        .as_array()?
        .iter()
        .filter_map(|item| item.pointer("/nextContinuationData/continuation")?.as_str())
        .find(|token| !token.trim().is_empty())
        .map(str::to_owned)
}

fn items_continuation(items: &[Value]) -> Option<String> {
    items
        .iter()
        .filter_map(|item| {
            item.pointer(
                "/continuationItemRenderer/continuationEndpoint/continuationCommand/token",
            )?
            .as_str()
        })
        .find(|token| !token.trim().is_empty())
        .map(str::to_owned)
}

fn search_sections(root: &Value) -> &[Value] {
    root.pointer("/contents/tabbedSearchResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn search_shelves(root: &Value) -> Vec<&Value> {
    search_sections(root)
        .iter()
        .flat_map(|section| {
            let nested = section
                .pointer("/itemSectionRenderer/contents")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
                .iter()
                .filter_map(|item| item.get("musicShelfRenderer"));
            section.get("musicShelfRenderer").into_iter().chain(nested)
        })
        .collect()
}

fn array(value: Option<&Value>) -> Option<&[Value]> {
    value.and_then(Value::as_array).map(Vec::as_slice)
}

/// 结果条目所在的数组：shelf、itemSection、continuation 与 append 动作（对齐 Android findSearchResultContentArrays）
fn search_content_arrays(root: &Value) -> Vec<&[Value]> {
    let shelves = search_shelves(root)
        .into_iter()
        .filter_map(|shelf| array(shelf.get("contents")));
    let item_sections = search_sections(root)
        .iter()
        .filter_map(|section| array(section.pointer("/itemSectionRenderer/contents")));
    let continuation = array(root.pointer("/continuationContents/musicShelfContinuation/contents"));
    let appended = ["onResponseReceivedActions", "onResponseReceivedCommands"]
        .into_iter()
        .filter_map(|key| root.get(key).and_then(Value::as_array))
        .flatten()
        .filter_map(|action| {
            array(action.pointer("/appendContinuationItemsAction/continuationItems"))
        });
    shelves
        .chain(item_sections)
        .chain(continuation)
        .chain(appended)
        .collect()
}

/// token 为空、已访问过或累计 80 页时不再给游标（对齐 Android fetchSearchPage）
fn next_cursor(
    root: &Value,
    locale: RequestLocale,
    cursor: Option<&SearchCursor>,
) -> Option<SearchCursor> {
    let visited = cursor
        .map(|cursor| cursor.visited_tokens.as_slice())
        .unwrap_or_default();
    let token = extract_search_continuation(root)?;
    if visited.contains(&token) || visited.len() >= PAGE_LIMIT - 1 {
        return None;
    }
    let mut visited_tokens = visited.to_vec();
    visited_tokens.push(token.clone());
    Some(SearchCursor {
        token,
        locale,
        visited_tokens,
    })
}

/// 探索页按页搜索：一次只发一个请求，续页带回首屏的 locale；首屏才要求筛选 shelf
async fn fetch_page<T>(
    client: &YouTubeClient,
    query: &str,
    params: &str,
    cursor: Option<&SearchCursor>,
    parse: impl FnOnce(&Value) -> Vec<T>,
) -> AppResult<SearchPage<T>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(SearchPage {
            items: Vec::new(),
            next: None,
        });
    }
    let body = request_body(query, params, cursor.map(|cursor| cursor.token.as_str()));
    let (mut root, locale) = client
        .innertube_post_in(
            "search",
            &body,
            cursor.map(|cursor| &cursor.locale),
            cursor.is_none(),
        )
        .await?;
    super::content::apply_catalog_filter(&mut root);
    Ok(SearchPage {
        items: parse(&root),
        next: next_cursor(&root, locale, cursor),
    })
}

/// 歌曲、视频分类用的搜索参数；隐藏 MV 时视频分类整页都是要隐藏的内容，返回 None 表示不必请求（对齐 Android searchPage）
fn track_search_params(
    videos: bool,
    preferences: &super::content::ContentPreferences,
) -> Option<&'static str> {
    match (videos, preferences.hide_music_videos) {
        (false, _) => Some(SONG_PARAMS),
        (true, false) => Some(VIDEO_PARAMS),
        (true, true) => None,
    }
}

pub(super) async fn search_tracks_page(
    client: &YouTubeClient,
    query: &str,
    videos: bool,
    cursor: Option<&SearchCursor>,
) -> AppResult<SearchPage<YtSearchResult>> {
    let Some(params) = track_search_params(videos, &super::content_preferences()) else {
        return Ok(SearchPage {
            items: Vec::new(),
            next: None,
        });
    };
    fetch_page(client, query, params, cursor, |root| {
        parse_page(root, usize::MAX)
    })
    .await
}

pub(super) async fn search_creators_page(
    client: &YouTubeClient,
    query: &str,
    cursor: Option<&SearchCursor>,
) -> AppResult<SearchPage<YtCreatorResult>> {
    fetch_page(client, query, CREATOR_PARAMS, cursor, |root| {
        parse_creators(root, usize::MAX)
    })
    .await
}

pub(super) async fn search_collections_page(
    client: &YouTubeClient,
    query: &str,
    kind: SearchCollectionKind,
    cursor: Option<&SearchCursor>,
) -> AppResult<SearchPage<YtCollectionResult>> {
    fetch_page(client, query, kind.params(), cursor, |root| {
        parse_collections(root, kind)
    })
    .await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrowseItemType {
    Creator,
    Album,
    Playlist,
}

/// pageType 或 browseId 前缀命中哪条规则就是哪类，都不中按歌单（对齐 Android CREATOR_BROWSE_TYPE_RULES）
fn browse_item_type(endpoint: &Value, browse_id: &str) -> BrowseItemType {
    let page_type = endpoint
        .pointer("/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_uppercase();
    [
        ("ARTIST", "UC", BrowseItemType::Creator),
        ("ALBUM", "MPRE", BrowseItemType::Album),
        ("PLAYLIST", "VL", BrowseItemType::Playlist),
    ]
    .into_iter()
    .find(|(token, prefix, _)| page_type.contains(token) || browse_id.starts_with(prefix))
    .map_or(BrowseItemType::Playlist, |(_, _, kind)| kind)
}

fn browse_endpoint_in_runs(runs: &Value) -> Option<&Value> {
    runs.as_array()?
        .iter()
        .find_map(|run| run.pointer("/navigationEndpoint/browseEndpoint"))
}

/// 导航、标题链接、各列链接里第一个 browseEndpoint（对齐 Android extractBrowseEndpoint）
fn browse_endpoint(renderer: &Value) -> Option<&Value> {
    renderer
        .pointer("/navigationEndpoint/browseEndpoint")
        .or_else(|| browse_endpoint_in_runs(&renderer["title"]["runs"]))
        .or_else(|| {
            renderer["flexColumns"]
                .as_array()?
                .iter()
                .find_map(|column| {
                    browse_endpoint_in_runs(
                        &column["musicResponsiveListItemFlexColumnRenderer"]["text"]["runs"],
                    )
                })
        })
}

fn parse_collection(
    renderer: &Value,
    responsive: bool,
) -> Option<(BrowseItemType, YtCollectionResult)> {
    let (title, subtitle) = if responsive {
        (text(column(renderer, 0)), text(column(renderer, 1)))
    } else {
        (text(&renderer["title"]), text(&renderer["subtitle"]))
    };
    // 能直接播放的是歌曲或视频
    if title.trim().is_empty() || video_id(renderer).is_some() {
        return None;
    }
    let endpoint = browse_endpoint(renderer)?;
    let browse_id = endpoint["browseId"].as_str()?.trim();
    if browse_id.is_empty() {
        return None;
    }
    Some((
        browse_item_type(endpoint, browse_id),
        YtCollectionResult {
            browse_id: browse_id.to_owned(),
            title,
            subtitle,
            cover_url: thumbnail(renderer),
        },
    ))
}

/// 专辑、歌单搜索：按类型过滤并按 browseId 去重（对齐 Android parseCollectionSearchResults）
pub(super) fn parse_collections(
    root: &Value,
    kind: SearchCollectionKind,
) -> Vec<YtCollectionResult> {
    let wanted = kind.item_type();
    let mut seen = HashSet::new();
    search_content_arrays(root)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            item.get("musicResponsiveListItemRenderer")
                .and_then(|renderer| parse_collection(renderer, true))
                .or_else(|| {
                    item.get("musicTwoRowItemRenderer")
                        .and_then(|renderer| parse_collection(renderer, false))
                })
        })
        .filter(|(item_type, item)| *item_type == wanted && seen.insert(item.browse_id.clone()))
        .map(|(_, item)| item)
        .collect()
}

fn parse_creator(renderer: &Value) -> Option<YtCreatorResult> {
    let endpoint = renderer
        .pointer("/navigationEndpoint/browseEndpoint")
        .or_else(|| renderer.pointer("/title/runs/0/navigationEndpoint/browseEndpoint"))?;
    let browse_id = endpoint["browseId"]
        .as_str()
        .filter(|id| !id.trim().is_empty())?;
    let page_type = endpoint
        .pointer("/browseEndpointContextSupportedConfigs/browseEndpointContextMusicConfig/pageType")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !page_type.is_empty()
        && page_type != "MUSIC_PAGE_TYPE_ARTIST"
        && page_type != "MUSIC_PAGE_TYPE_USER_CHANNEL"
    {
        return None;
    }
    let title = if renderer.get("flexColumns").is_some() {
        text(column(renderer, 0))
    } else {
        text(&renderer["title"])
    };
    if title.trim().is_empty() {
        return None;
    }
    let subtitle = if renderer.get("flexColumns").is_some() {
        text(column(renderer, 1))
    } else {
        text(&renderer["subtitle"])
    };
    Some(YtCreatorResult {
        browse_id: browse_id.to_string(),
        title,
        subtitle,
        cover_url: thumbnail(renderer),
    })
}

pub(super) fn parse_creators(root: &Value, limit: usize) -> Vec<YtCreatorResult> {
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![root];
    let mut visited = 0;
    while let Some(node) = stack.pop() {
        visited += 1;
        if visited > 8000 || rows.len() >= limit {
            break;
        }
        for key in ["musicResponsiveListItemRenderer", "musicTwoRowItemRenderer"] {
            if let Some(creator) = node.get(key).and_then(parse_creator) {
                if seen.insert(creator.browse_id.clone()) {
                    rows.push(creator);
                }
            }
        }
        match node {
            Value::Object(object) => stack.extend(object.values().rev()),
            Value::Array(array) => stack.extend(array.iter().rev()),
            _ => {}
        }
    }
    rows
}

/// 创作者搜索（对齐 Android searchCreators）：只取第一页，够做精确匹配与列表展示
pub(super) async fn search_creators(
    client: &YouTubeClient,
    query: &str,
) -> AppResult<Vec<YtCreatorResult>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let (mut response, _) = client
        .innertube_post_in(
            "search",
            &request_body(query, CREATOR_PARAMS, None),
            None,
            true,
        )
        .await?;
    super::content::apply_catalog_filter(&mut response);
    Ok(parse_creators(&response, CREATOR_LIMIT))
}

pub(super) async fn search_tracks(
    client: &YouTubeClient,
    query: &str,
) -> AppResult<Vec<YtSearchResult>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    // 桌面搜索没有单独的歌曲/视频切换，合并 Android 的两种筛选结果；隐藏 MV 时只搜歌曲
    let Some(video_params) = track_search_params(true, &super::content_preferences()) else {
        return collect(client, query, SONG_PARAMS).await;
    };
    let (songs, videos) = tokio::join!(
        collect(client, query, SONG_PARAMS),
        collect(client, query, video_params)
    );
    let mut result = match (songs, videos) {
        (Err(error), Err(_)) => return Err(error),
        (Ok(songs), Err(_)) | (Err(_), Ok(songs)) => songs,
        (Ok(mut songs), Ok(videos)) => {
            songs.extend(videos);
            songs
        }
    };
    let mut seen = HashSet::new();
    result.retain(|row| seen.insert(row.video_id.clone()));
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str) -> Value {
        json!({"musicResponsiveListItemRenderer": {
            "navigationEndpoint": {"watchEndpoint": {"videoId": id}},
            "flexColumns": [
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "完整"}, {"text": "标题"}]}}},
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [
                    {"text": "Artist A", "navigationEndpoint": {"browseEndpoint": {"browseId": "UC-artist"}}},
                    {"text": " / "},
                    {"text": "Artist B", "navigationEndpoint": {"browseEndpoint": {"browseId": "UC-second"}}},
                    {"text": " • "},
                    {"text": "Album", "navigationEndpoint": {"browseEndpoint": {"browseId": "MPRE-album"}}},
                    {"text": " • "}, {"text": "3:45"}
                ]}}}
            ],
            "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "//i.ytimg.com/cover.jpg"}]}}}
        }})
    }

    #[test]
    fn parses_android_nested_search_video_metadata_and_continuation_rows() {
        let first = row("first");
        let root = json!({"contents": {"tabbedSearchResultsRenderer": {"tabs": [{"tabRenderer": {"content": {"sectionListRenderer": {"contents": [
            {"itemSectionRenderer": {"contents": [{"musicShelfRenderer": {"contents": [first.clone(), first]}}]}}
        ]}}}}]}}, "continuationContents": {"musicShelfContinuation": {"contents": [row("video")]}}});
        let rows = parse_page(&root, 30);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "完整标题");
        assert_eq!(rows[0].artist, "Artist A / Artist B");
        assert_eq!(rows[0].album, "Album");
        assert_eq!(rows[0].duration_ms, 225_000);
        assert_eq!(
            rows[0].thumbnail_url.as_deref(),
            Some("https://i.ytimg.com/cover.jpg")
        );
        assert_eq!(parse_page(&root, 1).len(), 1);
    }

    #[test]
    fn request_filters_and_continuations_match_android_contract() {
        assert_eq!(
            request_body("query", SONG_PARAMS, None),
            json!({"query":"query", "params":"EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D"})
        );
        assert_eq!(
            request_body("query", VIDEO_PARAMS, Some("next")),
            json!({"query":"query", "params":"EgWKAQIQAWoKEAkQChAFEAMQBA%3D%3D", "continuation":"next"})
        );
        assert!(parse_page(&json!({"musicResponsiveListItemRenderer": {"navigationEndpoint": {"watchEndpoint": {"videoId": "missing-title"}}}}), 30).is_empty());
    }

    #[test]
    fn menu_video_identity_and_unlinked_metadata_match_android() {
        let mut fixture = row("remove");
        let renderer = fixture.get_mut("musicResponsiveListItemRenderer").unwrap();
        renderer
            .as_object_mut()
            .unwrap()
            .remove("navigationEndpoint");
        renderer["menu"] = json!({"menuRenderer": {"items": [{"menuServiceItemRenderer": {"serviceEndpoint": {"queueAddEndpoint": {"queueTarget": {"onEmptyQueue": {"watchEndpoint": {"videoId": "menu-video"}}}}}}}]}});
        renderer["flexColumns"][1]["musicResponsiveListItemFlexColumnRenderer"]["text"] = json!({"runs": [{"text":"Song"}, {"text":" • "}, {"text":"Plain artist"}, {"text":" • "}, {"text":"Plain album"}, {"text":" • "}, {"text":"12M views"}, {"text":" • "}, {"text":"3:45"}]});
        let rows = parse_page(&fixture, 30);
        assert_eq!(rows[0].video_id, "menu-video");
        assert_eq!(rows[0].artist, "Plain artist");
        assert_eq!(rows[0].album, "Plain album");
        assert_eq!(rows[0].duration_ms, 225_000);
    }

    fn metadata_row(runs: &[&str]) -> Value {
        let mut fixture = row("localized");
        let separated: Vec<Value> = runs
            .iter()
            .enumerate()
            .flat_map(|(index, text)| {
                let separator = (index > 0).then(|| json!({"text": " • "}));
                separator.into_iter().chain([json!({"text": text})])
            })
            .collect();
        fixture["musicResponsiveListItemRenderer"]["flexColumns"][1]
            ["musicResponsiveListItemFlexColumnRenderer"]["text"] = json!({"runs": separated});
        fixture
    }

    #[test]
    fn localized_view_counts_are_not_taken_as_artist_or_album() {
        for (runs, artist) in [
            (vec!["Artist", "1.2億回視聴", "3:45"], "Artist"),
            (vec!["Künstler", "1,7 Mrd. Wiedergaben", "3:45"], "Künstler"),
            (vec!["가수", "조회수 1.2억회", "3:45"], "가수"),
            (vec!["Artiste", "12 M de vues", "3:45"], "Artiste"),
            (
                vec!["Artista", "1,2 mil millones de reproducciones", "3:45"],
                "Artista",
            ),
        ] {
            let rows = parse_page(&metadata_row(&runs), 30);
            assert_eq!(rows[0].artist, artist, "{runs:?}");
            assert_eq!(rows[0].album, "", "{runs:?}");
        }
    }

    #[test]
    fn linked_album_titles_that_look_like_stats_stay_albums() {
        let mut fixture = metadata_row(&["Artist", "100 Views of Tokyo", "3:45"]);
        fixture["musicResponsiveListItemRenderer"]["flexColumns"][1]
            ["musicResponsiveListItemFlexColumnRenderer"]["text"]["runs"][2]
            ["navigationEndpoint"] = json!({"browseEndpoint": {"browseId": "MPREb_album"}});
        let rows = parse_page(&fixture, 30);
        assert_eq!(rows[0].artist, "Artist");
        assert_eq!(rows[0].album, "100 Views of Tokyo");
    }

    #[test]
    fn artist_names_containing_stat_words_are_kept() {
        let rows = parse_page(&metadata_row(&["Preview", "Monthly Club", "3:45"]), 30);
        // 两个歌手且没有专辑链接时，最后一位按 Android 规则当专辑
        assert_eq!(rows[0].artist, "Preview");
        assert_eq!(rows[0].album, "Monthly Club");
        assert!(looks_like_search_stat_text(" 42 Views "));
        assert!(!looks_like_search_stat_text("Preview"));
        assert!(!looks_like_search_stat_text("订阅者"));
    }

    #[test]
    fn creators_keep_artist_and_channel_pages_only() {
        let creator = |id: &str, page: &str, name: &str| {
            json!({"musicResponsiveListItemRenderer": {
                "navigationEndpoint": {"browseEndpoint": {"browseId": id, "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": page}}}},
                "flexColumns": [
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": name}]}}},
                    {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Artist • 1M subscribers"}]}}}
                ],
                "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "https://yt3.ggpht.com/a=s120"}]}}}
            }})
        };
        let root = json!({"contents": [
            creator("UC1", "MUSIC_PAGE_TYPE_ARTIST", "Singer"),
            creator("UC1", "MUSIC_PAGE_TYPE_ARTIST", "Singer"),
            creator("UC2", "MUSIC_PAGE_TYPE_USER_CHANNEL", "Channel"),
            creator("MPREalbum", "MUSIC_PAGE_TYPE_ALBUM", "Album"),
        ]});
        let creators = parse_creators(&root, 20);
        assert_eq!(
            creators
                .iter()
                .map(|c| c.browse_id.as_str())
                .collect::<Vec<_>>(),
            ["UC1", "UC2"]
        );
        assert_eq!(creators[0].title, "Singer");
        assert_eq!(creators[0].subtitle, "Artist • 1M subscribers");
        assert_eq!(
            request_body("q", CREATOR_PARAMS, None)["params"],
            "EgWKAQIgAWoKEAkQChAFEAMQBA%3D%3D"
        );
    }

    #[tokio::test]
    async fn collects_pages_without_duplicates_or_repeated_token_requests() {
        let mut requests = Vec::new();
        let mut page = 0;
        let rows = collect_with("query", VIDEO_PARAMS, |body| {
            requests.push(body);
            page += 1;
            let values = if page == 1 { vec![row("first")] } else { vec![row("first"), row("second")] };
            std::future::ready(Ok(json!({"continuationContents": {"musicShelfContinuation": {
                "contents": values, "continuations": [{"nextContinuationData": {"continuation": "same-token"}}]
            }}})))
        }).await.unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| row.video_id.as_str())
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
        assert_eq!(requests.len(), 2);
        assert!(requests[0].get("continuation").is_none());
        assert_eq!(requests[1]["continuation"], "same-token");
        assert_eq!(requests[1]["params"], VIDEO_PARAMS);
    }

    fn locale(hl: &str, gl: &str) -> RequestLocale {
        RequestLocale {
            hl: hl.into(),
            gl: gl.into(),
        }
    }

    fn continuation_item(token: &str) -> Value {
        json!({"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": token}}}})
    }

    fn search_root(items: Vec<Value>) -> Value {
        json!({"contents": {"tabbedSearchResultsRenderer": {"tabs": [{"tabRenderer": {"content": {"sectionListRenderer": {"contents": [
            {"musicShelfRenderer": {"contents": items}}
        ]}}}}]}}})
    }

    #[test]
    fn collection_searches_send_android_category_params() {
        assert_eq!(
            [
                SearchCollectionKind::Album,
                SearchCollectionKind::FeaturedPlaylist,
                SearchCollectionKind::CommunityPlaylist,
            ]
            .map(|kind| request_body("q", kind.params(), None)["params"].clone()),
            [
                "EgWKAQIYAWoKEAkQChAFEAMQBA%3D%3D",
                "EgeKAQQoADgBagwQDhAKEAMQBRAJEAQ%3D",
                "EgeKAQQoAEABagoQAxAEEAoQCRAF",
            ]
        );
    }

    #[test]
    fn collection_results_filter_by_type_and_deduplicate_browse_ids() {
        let card = |id: &str, title: &str| {
            json!({"musicTwoRowItemRenderer": {
                "navigationEndpoint": {"browseEndpoint": {"browseId": id}},
                "title": {"simpleText": title}
            }})
        };
        let root = search_root(vec![
            card("VLmix", "Mix"),
            card("MPRE-a", "First album"),
            card("MPRE-a", "Duplicate"),
            card("UC-creator", "Artist"),
            card("MPRE-b", "Second album"),
            row("song"),
        ]);
        let titles = |kind| {
            parse_collections(&root, kind)
                .into_iter()
                .map(|item| item.title)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            titles(SearchCollectionKind::Album),
            ["First album", "Second album"]
        );
        assert_eq!(titles(SearchCollectionKind::FeaturedPlaylist), ["Mix"]);
    }

    #[test]
    fn collection_rows_route_through_title_links_and_skip_rows_without_browse_ids() {
        let album_row = json!({"musicResponsiveListItemRenderer": {
            "flexColumns": [
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Album", "navigationEndpoint": {"browseEndpoint": {
                    "browseId": "OLAK-album",
                    "browseEndpointContextSupportedConfigs": {"browseEndpointContextMusicConfig": {"pageType": "MUSIC_PAGE_TYPE_ALBUM"}}
                }}}]}}},
                {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "Album • Artist • 2024"}]}}}
            ],
            "thumbnail": {"musicThumbnailRenderer": {"thumbnail": {"thumbnails": [{"url": "//i.ytimg.com/album.jpg"}]}}}
        }});
        let orphan = json!({"musicResponsiveListItemRenderer": {"flexColumns": [
            {"musicResponsiveListItemFlexColumnRenderer": {"text": {"runs": [{"text": "No route"}]}}}
        ]}});
        let root = json!({"continuationContents": {"musicShelfContinuation": {"contents": [album_row, orphan]}}});
        assert_eq!(
            parse_collections(&root, SearchCollectionKind::Album),
            [YtCollectionResult {
                browse_id: "OLAK-album".into(),
                title: "Album".into(),
                subtitle: "Album • Artist • 2024".into(),
                cover_url: Some("https://i.ytimg.com/album.jpg".into()),
            }]
        );
    }

    #[test]
    fn search_cursor_keeps_the_first_page_locale_and_stops_on_repeated_tokens() {
        let mut first_page = search_root(vec![row("song-1")]);
        first_page["contents"]["tabbedSearchResultsRenderer"]["tabs"][0]["tabRenderer"]
            ["content"]["sectionListRenderer"]["contents"][0]["musicShelfRenderer"]
            ["continuations"] = json!([{"nextContinuationData": {"continuation": "page 2"}}]);
        let first = next_cursor(&first_page, locale("ja", "JP"), None).unwrap();
        assert_eq!(first.token, "page 2");
        assert_eq!(first.locale, locale("ja", "JP"));
        assert_eq!(first.visited_tokens, ["page 2"]);

        // 续页的 locale 取实际请求用的那组，token 回到已访问过的值就停
        let repeated = json!({"onResponseReceivedActions": [{"appendContinuationItemsAction": {"continuationItems": [row("song-2"), continuation_item("page 2")]}}]});
        assert_eq!(
            next_cursor(&repeated, locale("ja", "JP"), Some(&first)),
            None
        );
        let fresh = json!({"continuationContents": {"musicShelfContinuation": {
            "contents": [row("song-3")],
            "continuations": [{"nextContinuationData": {"continuation": "page 3"}}]
        }}});
        let second = next_cursor(&fresh, locale("ja", "JP"), Some(&first)).unwrap();
        assert_eq!(second.visited_tokens, ["page 2", "page 3"]);
        assert_eq!(parse_page(&repeated, usize::MAX).len(), 1);
    }

    #[test]
    fn an_empty_first_shelf_still_yields_its_continuation() {
        let root = search_root(vec![continuation_item("next")]);
        assert!(parse_page(&root, usize::MAX).is_empty());
        assert_eq!(
            next_cursor(&root, locale("en", "US"), None).map(|cursor| cursor.token),
            Some("next".into())
        );
    }

    #[test]
    fn search_cursor_stops_after_eighty_pages() {
        let root = search_root(vec![continuation_item("last")]);
        let cursor = |visited: usize| SearchCursor {
            token: "t".into(),
            locale: locale("en", "US"),
            visited_tokens: (0..visited).map(|index| format!("t{index}")).collect(),
        };
        assert!(next_cursor(&root, locale("en", "US"), Some(&cursor(78))).is_some());
        assert_eq!(
            next_cursor(&root, locale("en", "US"), Some(&cursor(79))),
            None
        );
    }

    #[test]
    fn search_cursor_round_trips_and_rejects_tampered_input() {
        let cursor = SearchCursor {
            token: "next".into(),
            locale: locale("zh-CN", "JP"),
            visited_tokens: vec!["next".into()],
        };
        assert_eq!(
            SearchCursor::decode(&cursor.encode().unwrap()).unwrap(),
            cursor
        );
        for invalid in [
            "not json".to_owned(),
            json!({"token": " ", "locale": {"hl": "en", "gl": "US"}, "visitedTokens": []}).to_string(),
            json!({"token": "a\nb", "locale": {"hl": "en", "gl": "US"}, "visitedTokens": []}).to_string(),
            json!({"token": "ok", "locale": {"hl": "en&x=1", "gl": "US"}, "visitedTokens": []}).to_string(),
            json!({"token": "ok", "locale": {"hl": "en", "gl": "US"}, "visitedTokens": vec!["t"; PAGE_LIMIT]}).to_string(),
        ] {
            assert!(SearchCursor::decode(&invalid).is_err(), "{invalid}");
        }
    }

    /// 对齐 Android searchPage：隐藏 MV 时视频分类不再请求，歌曲分类不受影响
    #[test]
    fn hiding_music_videos_skips_only_the_video_search() {
        use crate::api::youtube::content::ContentPreferences;
        let shown = ContentPreferences::new();
        let hidden = ContentPreferences {
            hide_music_videos: true,
            ..ContentPreferences::new()
        };
        assert_eq!(track_search_params(false, &shown), Some(SONG_PARAMS));
        assert_eq!(track_search_params(true, &shown), Some(VIDEO_PARAMS));
        assert_eq!(track_search_params(false, &hidden), Some(SONG_PARAMS));
        assert_eq!(track_search_params(true, &hidden), None);
    }
}
