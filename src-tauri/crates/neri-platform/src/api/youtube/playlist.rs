// YouTube Music 歌单 browse / continuation
use serde_json::{json, Value};

use neri_common::error::{AppError, AppResult};

use super::client::{PagedSession, RequestLocale, YouTubeClient, YouTubeSessionUpdate};
use crate::auth::state::YouTubeAuth;

/// 提取 continuation token（多种布局）
pub fn extract_continuation_token(root: &Value) -> Option<String> {
    // 直接 continuationContents
    if let Some(token) = root
        .pointer("/continuationContents/musicPlaylistShelfContinuation/continuations/0/nextContinuationData/continuation")
        .and_then(|v| v.as_str())
    {
        return Some(token.to_string());
    }
    if let Some(token) = root
        .pointer("/continuationContents/musicShelfContinuation/continuations/0/nextContinuationData/continuation")
        .and_then(|v| v.as_str())
    {
        return Some(token.to_string());
    }

    // section 内 shelf continuations
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(node) = stack.pop() {
        visited += 1;
        if visited > 8000 {
            break;
        }
        if let Some(obj) = node.as_object() {
            if let Some(token) = obj
                .get("nextContinuationData")
                .and_then(|v| v.get("continuation"))
                .and_then(|v| v.as_str())
            {
                if !token.is_empty() {
                    return Some(token.to_string());
                }
            }
            if let Some(token) = obj
                .get("continuationCommand")
                .and_then(|value| value.get("token"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                return Some(token.to_string());
            }
            for value in obj.values() {
                stack.push(value);
            }
        } else if let Some(arr) = node.as_array() {
            for value in arr {
                stack.push(value);
            }
        }
    }
    None
}

const PLAYLIST_SECTION_PATHS: [&str; 3] = [
    "/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer/contents",
    "/contents/singleColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents",
    "/contents/twoColumnBrowseResultsRenderer/tabs/0/tabRenderer/content/sectionListRenderer/contents",
];

/// 定位曲目 shelf（对齐 Android findPlaylistShelfRenderer）
fn find_playlist_shelf(root: &Value) -> Option<&Value> {
    PLAYLIST_SECTION_PATHS
        .iter()
        .filter_map(|path| root.pointer(path).and_then(Value::as_array))
        .flatten()
        .find_map(|section| {
            section
                .get("musicPlaylistShelfRenderer")
                .or_else(|| section.get("musicShelfRenderer"))
        })
        .or_else(|| root.pointer("/continuationContents/musicPlaylistShelfContinuation"))
        .or_else(|| root.pointer("/continuationContents/musicShelfContinuation"))
}

/// 当前页的曲目条目：首屏/旧分页在 shelf.contents，新分页在 appendContinuationItemsAction
fn playlist_page_items(root: &Value) -> Option<&Vec<Value>> {
    find_playlist_shelf(root)
        .and_then(|shelf| shelf.get("contents"))
        .and_then(Value::as_array)
        .or_else(|| {
            root.get("onResponseReceivedActions")?
                .as_array()?
                .iter()
                .find_map(|action| {
                    action
                        .pointer("/appendContinuationItemsAction/continuationItems")
                        .and_then(Value::as_array)
                })
        })
}

/// 只从曲目 shelf 和当前页条目取下一页 token。通用深搜会先命中 sectionListRenderer
/// 上「推荐歌曲」的续页 token，翻页请求拿不到曲目，于是在首页约 100 首处静默结束（#73）
pub fn extract_playlist_continuation_token(root: &Value) -> Option<String> {
    let non_empty = |token: Option<&Value>| {
        token
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .map(str::to_string)
    };
    find_playlist_shelf(root)
        .and_then(|shelf| shelf.get("continuations"))
        .and_then(Value::as_array)
        .and_then(|continuations| {
            continuations
                .iter()
                .find_map(|item| non_empty(item.pointer("/nextContinuationData/continuation")))
        })
        .or_else(|| {
            playlist_page_items(root)?.iter().find_map(|item| {
                non_empty(item.pointer(
                    "/continuationItemRenderer/continuationEndpoint/continuationCommand/token",
                ))
            })
        })
}

/// 有 music 域登录会话时走认证请求；未登录或只有 www 会话时按游客浏览公开歌单
/// （对齐 Android fetchPlaylistDetail 没有登录 Cookie 时用游客 bootstrap，判定与歌手页一致）
pub fn playlist_session(auth: Option<&YouTubeAuth>) -> Option<&YouTubeAuth> {
    auth.filter(|auth| YouTubeClient::has_music_login(auth))
}

/// 拉取歌单详情，并尽量展开 continuation 分页；第二项是续期或回收 Cookie 后的新会话，游客路径恒为 None
pub async fn fetch_playlist_detail_pages(
    client: &YouTubeClient,
    browse_id: &str,
    auth: Option<&YouTubeAuth>,
    max_pages: usize,
) -> AppResult<(Value, Option<YouTubeSessionUpdate>)> {
    match playlist_session(auth) {
        Some(auth) => fetch_authenticated_pages(client, browse_id, auth, max_pages).await,
        None => {
            let first = client
                .innertube_post_in("browse", &json!({ "browseId": browse_id }), None, false)
                .await?;
            let root = expand_guest_continuations(first, max_pages, |token, locale| async move {
                client
                    .innertube_post_in(
                        "browse",
                        &json!({ "continuation": token }),
                        Some(&locale),
                        false,
                    )
                    .await
            })
            .await;
            Ok((root, None))
        }
    }
}

/// 游客续页沿用上一页实际用的 locale，不带任何账号 Cookie
async fn expand_guest_continuations<F, Fut>(
    first: (Value, RequestLocale),
    max_pages: usize,
    mut fetch_continuation: F,
) -> Value
where
    F: FnMut(String, RequestLocale) -> Fut,
    Fut: std::future::Future<Output = AppResult<(Value, RequestLocale)>>,
{
    let (root, locale) = first;
    let locale = parking_lot::Mutex::new(locale);
    expand_playlist_continuations(root, max_pages, |token| {
        let current = locale.lock().clone();
        let next = fetch_continuation(token, current);
        let locale = &locale;
        async move {
            let (data, used) = next.await?;
            *locale.lock() = used;
            Ok(data)
        }
    })
    .await
}

async fn fetch_authenticated_pages(
    client: &YouTubeClient,
    browse_id: &str,
    auth: &YouTubeAuth,
    max_pages: usize,
) -> AppResult<(Value, Option<YouTubeSessionUpdate>)> {
    let first = client
        .get_playlist_detail_with_session(browse_id, auth)
        .await?;
    // 续页沿用首屏实际用的 locale 和最新会话
    let mut session = PagedSession::new(auth);
    session.adopt(&first);
    let latest = parking_lot::Mutex::new((session, first.locale));
    let root = expand_playlist_continuations(first.data, max_pages, |token| {
        let latest = &latest;
        async move {
            let (current, locale) = {
                let latest = latest.lock();
                (latest.0.auth.clone(), latest.1.clone())
            };
            let reply = client
                .continue_playlist_with_session(&token, &current, &locale)
                .await?;
            let mut latest = latest.lock();
            latest.0.adopt(&reply);
            latest.1 = reply.locale;
            Ok(reply.data)
        }
    })
    .await;
    Ok((root, latest.into_inner().0.into_update()))
}

async fn expand_playlist_continuations<F, Fut>(
    mut root: Value,
    max_pages: usize,
    mut fetch_continuation: F,
) -> Value
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = AppResult<Value>>,
{
    let mut page = 1usize;
    let mut token = extract_playlist_continuation_token(&root);
    let mut seen_tokens = std::collections::HashSet::new();
    let mut interrupted = false;
    while page < max_pages {
        let Some(next_token) = token.take() else {
            break;
        };
        if !seen_tokens.insert(next_token.clone()) {
            // token 回环说明没能翻到末页，同样算未加载完整
            interrupted = true;
            break;
        }
        // 对齐 Android / Metrolist：后续页失败只停止翻页并保留已加载的曲目。
        // 整体报错会让前端回退到旧缓存，长歌单又只剩首页约 100 首（#73）
        let next = match fetch_continuation(next_token).await {
            Ok(next) => next,
            Err(error) => {
                log::warn!(
                    target: "youtube",
                    "playlist continuation stopped after page {page}: {error}"
                );
                interrupted = true;
                break;
            }
        };
        // 下一页 token 只从刚收到的页面获取，旧 root 中可能仍有其它 shelf 的 token
        token = extract_playlist_continuation_token(&next);
        merge_continuation_items(&mut root, &next);
        page += 1;
    }
    // 对齐 Android fullyLoaded：未翻到最后一页时告知前端，避免残缺结果覆盖更完整的缓存
    if interrupted || token.is_some() {
        if let Some(obj) = root.as_object_mut() {
            obj.insert(PLAYLIST_INCOMPLETE_KEY.into(), Value::Bool(true));
        }
    }
    root
}

/// 歌单详情、资料库未完整展开的标记，前端据此决定能不能覆盖缓存
const PLAYLIST_INCOMPLETE_KEY: &str = "_neriContinuationIncomplete";

const LIBRARY_MAX_CONTINUATIONS: usize = 79;

/// 展开资料库分页，续页原样附在 root 上由前端解析；没翻到末页时和歌单详情一样打上未完整标记
pub(super) async fn expand_library_continuations<F, Fut>(
    mut root: Value,
    mut fetch_continuation: F,
) -> Value
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = AppResult<Value>>,
{
    let mut token = extract_continuation_token(&root);
    let mut seen_tokens = std::collections::HashSet::new();
    let mut pages = Vec::new();
    let mut interrupted = false;
    while pages.len() < LIBRARY_MAX_CONTINUATIONS {
        let Some(next_token) = token.take() else {
            break;
        };
        if !seen_tokens.insert(next_token.clone()) {
            interrupted = true;
            break;
        }
        match fetch_continuation(next_token).await {
            Ok(page) => {
                token = extract_continuation_token(&page);
                pages.push(page);
            }
            Err(error) => {
                log::warn!(
                    target: "youtube",
                    "library continuation stopped after page {}: {error}",
                    pages.len() + 1,
                );
                interrupted = true;
                break;
            }
        }
    }
    if let Some(obj) = root.as_object_mut() {
        if !pages.is_empty() {
            obj.insert("_neriLibraryContinuationPages".into(), Value::Array(pages));
        }
        if interrupted || token.is_some() {
            obj.insert(PLAYLIST_INCOMPLETE_KEY.into(), Value::Bool(true));
        }
    }
    root
}

fn merge_continuation_items(root: &mut Value, next: &Value) {
    let next_items = playlist_page_items(next).cloned().unwrap_or_default();

    if next_items.is_empty() {
        return;
    }

    // 尝试追加到现有 shelf
    for path in PLAYLIST_SECTION_PATHS {
        if let Some(contents) = root.pointer_mut(path).and_then(|v| v.as_array_mut()) {
            for section in contents.iter_mut() {
                for shelf_key in ["musicPlaylistShelfRenderer", "musicShelfRenderer"] {
                    if let Some(items) = section
                        .pointer_mut(&format!("/{shelf_key}/contents"))
                        .and_then(|v| v.as_array_mut())
                    {
                        items.retain(|item| item.get("continuationItemRenderer").is_none());
                        items.extend(next_items.clone());
                        // 更新 continuation token
                        if let Some(conts) = next
                            .pointer("/continuationContents/musicPlaylistShelfContinuation/continuations")
                            .or_else(|| {
                                next.pointer(
                                    "/continuationContents/musicShelfContinuation/continuations",
                                )
                            })
                        {
                            if let Some(shelf) = section
                                .as_object_mut()
                                .and_then(|obj| obj.get_mut(shelf_key))
                                .and_then(Value::as_object_mut)
                            {
                                shelf.insert("continuations".into(), conts.clone());
                            }
                        } else if let Some(shelf) = section
                            .as_object_mut()
                            .and_then(|obj| obj.get_mut(shelf_key))
                            .and_then(|v| v.as_object_mut())
                        {
                            shelf.remove("continuations");
                        }
                        return;
                    }
                }
            }
        }
    }

    // 兜底: 把 continuation 结果挂到根上, 供前端深搜
    if let Some(obj) = root.as_object_mut() {
        match obj.get_mut("_neriMergedContinuationItems") {
            Some(Value::Array(existing)) => {
                existing.extend(next_items);
            }
            _ => {
                obj.insert("_neriMergedContinuationItems".into(), json!(next_items));
            }
        }
    }
}

/// 曲目所属的 YouTube Music 专辑：`browse_id` 是 MPREb_ 专辑页，可直接交给歌单详情打开
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackAlbum {
    pub browse_id: String,
    pub title: String,
}

/// 从 next 接口的播放队列里找出 `video_id` 所属的专辑（#118）：
/// 先看署名行里页面类型为专辑的链接，再看「前往专辑」菜单。官方 MV、单独上传的视频没有专辑，返回 None
pub fn track_album_from_watch(root: &Value, video_id: &str) -> Option<TrackAlbum> {
    let queue = root["contents"]["singleColumnMusicWatchNextResultsRenderer"]["tabbedRenderer"]
        ["watchNextTabbedResultsRenderer"]["tabs"]
        .as_array()?
        .iter()
        .find_map(|tab| {
            tab["tabRenderer"]["content"]["musicQueueRenderer"]["content"]["playlistPanelRenderer"]
                ["contents"]
                .as_array()
        })?;
    let video = queue.iter().find_map(|item| {
        let wrapper = &item["playlistPanelVideoWrapperRenderer"];
        let counterparts = wrapper["counterpart"].as_array().into_iter().flatten();
        std::iter::once(&item["playlistPanelVideoRenderer"])
            .chain(std::iter::once(
                &wrapper["primaryRenderer"]["playlistPanelVideoRenderer"],
            ))
            .chain(counterparts.map(|c| &c["counterpartRenderer"]["playlistPanelVideoRenderer"]))
            .find(|renderer| renderer["videoId"].as_str() == Some(video_id))
    })?;
    let byline = video["longBylineText"]["runs"]
        .as_array()
        .into_iter()
        .flatten();
    if let Some(album) = byline.clone().find_map(|run| {
        album_browse_id(&run["navigationEndpoint"]["browseEndpoint"]).map(|browse_id| TrackAlbum {
            browse_id,
            title: run["text"].as_str().unwrap_or_default().trim().to_string(),
        })
    }) {
        return Some(album);
    }
    video["menu"]["menuRenderer"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|item| {
            album_browse_id(
                &item["menuNavigationItemRenderer"]["navigationEndpoint"]["browseEndpoint"],
            )
        })
        .map(|browse_id| TrackAlbum {
            browse_id,
            title: String::new(),
        })
}

/// 只认专辑页：MPREb_ 前缀，带页面类型时必须是专辑，排除歌手、歌曲信息等其他 browse 链接
fn album_browse_id(endpoint: &Value) -> Option<String> {
    let id = endpoint["browseId"].as_str()?.trim();
    let page_type = endpoint["browseEndpointContextSupportedConfigs"]
        ["browseEndpointContextMusicConfig"]["pageType"]
        .as_str();
    (id.starts_with("MPREb_") && page_type.is_none_or(|kind| kind == "MUSIC_PAGE_TYPE_ALBUM"))
        .then(|| id.to_string())
}

pub fn ensure_browse_id(browse_id: &str) -> AppResult<String> {
    let id = browse_id.trim();
    if id.is_empty() {
        return Err(AppError::Api("empty youtube playlist id".into()));
    }
    Ok(normalize_playlist_browse_id(id))
}

/// 歌单 browseId 规范化: 裸 playlistId 需加 VL 前缀才能 browse 到歌单内容
/// 已是完整 browseId 的 VL/MP/FE 前缀保持不变(对齐 Android normalizePlaylistBrowseId)
pub fn normalize_playlist_browse_id(browse_id: &str) -> String {
    let trimmed = browse_id.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("VL")
        || trimmed.starts_with("MP")
        || trimmed.starts_with("FE")
    {
        return trimmed.to_string();
    }
    format!("VL{trimmed}")
}

#[cfg(test)]
mod tests {
    fn watch_response(queue_item: serde_json::Value) -> serde_json::Value {
        serde_json::json!({"contents": {"singleColumnMusicWatchNextResultsRenderer": {"tabbedRenderer": {
            "watchNextTabbedResultsRenderer": {"tabs": [
                {"tabRenderer": {"title": "Up next", "content": {"musicQueueRenderer": {"content": {
                    "playlistPanelRenderer": {"contents": [queue_item, {"automixPreviewVideoRenderer": {}}]}
                }}}}},
                {"tabRenderer": {"title": "Lyrics", "endpoint": {"browseEndpoint": {"browseId": "MPLYt_x"}}}}
            ]}
        }}}})
    }

    fn browse(id: &str, page_type: &str) -> serde_json::Value {
        serde_json::json!({"browseEndpoint": {"browseId": id, "browseEndpointContextSupportedConfigs": {
            "browseEndpointContextMusicConfig": {"pageType": page_type}
        }}})
    }

    // 按 2026-12 真实 next 响应裁剪：署名行是「歌手 • 专辑 • 年份」，菜单里也有「前往专辑」
    fn album_track() -> serde_json::Value {
        serde_json::json!({"playlistPanelVideoRenderer": {
            "videoId": "lYBUbBu4W08",
            "longBylineText": {"runs": [
                {"text": "Rick Astley", "navigationEndpoint": browse("UCwZEU0wAwIyZb4x5G_KJp2w", "MUSIC_PAGE_TYPE_ARTIST")},
                {"text": " • "},
                {"text": "Whenever You Need Somebody", "navigationEndpoint": browse("MPREb_dcYZhAh5urI", "MUSIC_PAGE_TYPE_ALBUM")},
                {"text": " • "},
                {"text": "1987"}
            ]},
            "menu": {"menuRenderer": {"items": [
                {"menuNavigationItemRenderer": {"text": {"runs": [{"text": "Go to album"}]}, "navigationEndpoint": browse("MPREb_dcYZhAh5urI", "MUSIC_PAGE_TYPE_ALBUM")}},
                {"menuNavigationItemRenderer": {"text": {"runs": [{"text": "View song credits"}]}, "navigationEndpoint": browse("MPTClYBUbBu4W08", "MUSIC_PAGE_TYPE_TRACK_CREDITS")}}
            ]}}
        }})
    }

    #[test]
    fn the_album_comes_from_the_byline() {
        let album = super::track_album_from_watch(&watch_response(album_track()), "lYBUbBu4W08");
        assert_eq!(
            album,
            Some(super::TrackAlbum {
                browse_id: "MPREb_dcYZhAh5urI".into(),
                title: "Whenever You Need Somebody".into(),
            })
        );
    }

    #[test]
    fn the_menu_is_used_when_the_byline_has_no_album() {
        let mut track = album_track();
        track["playlistPanelVideoRenderer"]["longBylineText"]["runs"]
            .as_array_mut()
            .unwrap()
            .truncate(1);
        let album = super::track_album_from_watch(&watch_response(track), "lYBUbBu4W08").unwrap();
        assert_eq!(album.browse_id, "MPREb_dcYZhAh5urI");
        assert_eq!(album.title, "");
    }

    #[test]
    fn music_videos_and_other_tracks_have_no_album() {
        // 官方 MV：署名行是「歌手 • 播放量 • 点赞」，菜单没有专辑
        let video = serde_json::json!({"playlistPanelVideoRenderer": {
            "videoId": "dQw4w9WgXcQ",
            "longBylineText": {"runs": [
                {"text": "Rick Astley", "navigationEndpoint": browse("UCwZEU0wAwIyZb4x5G_KJp2w", "MUSIC_PAGE_TYPE_ARTIST")},
                {"text": " • "}, {"text": "1.8B views"}
            ]}
        }});
        assert_eq!(
            super::track_album_from_watch(&watch_response(video), "dQw4w9WgXcQ"),
            None
        );
        // 队列里不是请求的那首歌时不能拿别人的专辑
        assert_eq!(
            super::track_album_from_watch(&watch_response(album_track()), "other"),
            None
        );
        assert_eq!(
            super::track_album_from_watch(&serde_json::json!({}), "lYBUbBu4W08"),
            None
        );
    }

    #[test]
    fn counterpart_versions_are_matched_by_video_id() {
        let wrapped = serde_json::json!({"playlistPanelVideoWrapperRenderer": {
            "primaryRenderer": {"playlistPanelVideoRenderer": {"videoId": "omv", "longBylineText": {"runs": []}}},
            "counterpart": [{"counterpartRenderer": album_track()}]
        }});
        let album = super::track_album_from_watch(&watch_response(wrapped), "lYBUbBu4W08").unwrap();
        assert_eq!(album.browse_id, "MPREb_dcYZhAh5urI");
    }

    #[test]
    fn non_album_browse_links_are_ignored() {
        assert_eq!(
            super::album_browse_id(&browse("MPREb_x", "MUSIC_PAGE_TYPE_ARTIST")["browseEndpoint"]),
            None
        );
        assert_eq!(
            super::album_browse_id(&browse("UCx", "MUSIC_PAGE_TYPE_ALBUM")["browseEndpoint"]),
            None
        );
        assert_eq!(
            super::album_browse_id(&serde_json::json!({"browseId": " MPREb_y "})),
            Some("MPREb_y".into())
        );
    }

    use super::{
        expand_guest_continuations, expand_library_continuations, expand_playlist_continuations,
        extract_continuation_token, extract_playlist_continuation_token, merge_continuation_items,
        normalize_playlist_browse_id, playlist_session, PLAYLIST_INCOMPLETE_KEY,
    };
    use crate::api::youtube::client::RequestLocale;
    use crate::auth::state::YouTubeAuth;
    use serde_json::{json, Value};

    fn fixture(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    fn shelf_video_ids(root: &Value) -> Vec<String> {
        root.pointer("/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer/contents/0/musicPlaylistShelfRenderer/contents")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .filter_map(|item| {
                item.pointer("/musicResponsiveListItemRenderer/playlistItemData/videoId")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect()
    }

    #[test]
    fn playlist_token_ignores_section_list_suggestion_continuation() {
        // #73：首屏 sectionListRenderer.continuations 是推荐区续页，不是曲目分页
        let root = fixture(include_str!("fixtures/playlist_first_page.json"));
        assert_eq!(
            extract_playlist_continuation_token(&root).as_deref(),
            Some("SHELF_PAGE_2")
        );
        let next = fixture(include_str!("fixtures/playlist_continuation_page.json"));
        assert_eq!(
            extract_playlist_continuation_token(&next).as_deref(),
            Some("SHELF_PAGE_3")
        );
        let last = fixture(include_str!("fixtures/playlist_last_page.json"));
        assert_eq!(extract_playlist_continuation_token(&last), None);
        let legacy = json!({"continuationContents": {"musicPlaylistShelfContinuation": {"contents": [], "continuations": [{"nextContinuationData": {"continuation": "LEGACY"}}]}}});
        assert_eq!(
            extract_playlist_continuation_token(&legacy).as_deref(),
            Some("LEGACY")
        );
    }

    #[tokio::test]
    async fn playlist_pagination_follows_shelf_tokens_across_all_pages() {
        let root = fixture(include_str!("fixtures/playlist_first_page.json"));
        let mut requested = Vec::new();
        let merged = expand_playlist_continuations(root, 80, |token| {
            requested.push(token.clone());
            let page = match token.as_str() {
                "SHELF_PAGE_2" => Some(include_str!("fixtures/playlist_continuation_page.json")),
                "SHELF_PAGE_3" => Some(include_str!("fixtures/playlist_last_page.json")),
                _ => None,
            };
            async move {
                page.map(fixture).ok_or_else(|| {
                    neri_common::error::AppError::Api(format!("unexpected token {token}"))
                })
            }
        })
        .await;
        assert_eq!(requested, ["SHELF_PAGE_2", "SHELF_PAGE_3"]);
        assert_eq!(shelf_video_ids(&merged), ["v1", "v2", "v3", "v4", "v5"]);
        assert!(!merged.to_string().contains("continuationItemRenderer"));
        assert!(merged.get(PLAYLIST_INCOMPLETE_KEY).is_none());
    }

    #[tokio::test]
    async fn playlist_pagination_keeps_loaded_pages_when_a_later_page_fails() {
        // #73：中途某页失败不能让整次详情报错，否则前端回退到只有首页的旧缓存
        let root = fixture(include_str!("fixtures/playlist_first_page.json"));
        let mut requested = Vec::new();
        let merged = expand_playlist_continuations(root, 80, |token| {
            requested.push(token.clone());
            async move {
                match token.as_str() {
                    "SHELF_PAGE_2" => Ok(fixture(include_str!(
                        "fixtures/playlist_continuation_page.json"
                    ))),
                    _ => Err(neri_common::error::AppError::Api("HTTP 503".into())),
                }
            }
        })
        .await;
        assert_eq!(requested, ["SHELF_PAGE_2", "SHELF_PAGE_3"]);
        assert_eq!(shelf_video_ids(&merged), ["v1", "v2", "v3", "v4"]);
        assert_eq!(merged[PLAYLIST_INCOMPLETE_KEY], true);
    }

    #[tokio::test]
    async fn playlist_pagination_marks_repeated_token_as_incomplete() {
        // 续页回传已用过的 token 时停止翻页，但没到末页，不能当作完整结果写缓存
        let root = fixture(include_str!("fixtures/playlist_first_page.json"));
        let mut calls = 0;
        let merged = expand_playlist_continuations(root, 80, |_| {
            calls += 1;
            async {
                Ok(json!({"onResponseReceivedActions": [{"appendContinuationItemsAction": {"continuationItems": [
                    {"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": "v3"}}},
                    {"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": "SHELF_PAGE_2"}}}}
                ]}}]}))
            }
        })
        .await;
        assert_eq!(calls, 1);
        assert_eq!(shelf_video_ids(&merged), ["v1", "v2", "v3"]);
        assert_eq!(merged[PLAYLIST_INCOMPLETE_KEY], true);
    }

    #[tokio::test]
    async fn playlist_pagination_respects_page_limit() {
        let root = fixture(include_str!("fixtures/playlist_first_page.json"));
        let mut calls = 0;
        let merged = expand_playlist_continuations(root, 2, |_| {
            calls += 1;
            async {
                Ok(fixture(include_str!(
                    "fixtures/playlist_continuation_page.json"
                )))
            }
        })
        .await;
        assert_eq!(calls, 1);
        assert_eq!(shelf_video_ids(&merged), ["v1", "v2", "v3", "v4"]);
        // 页数上限截断时仍有下一页，同样算未加载完整
        assert_eq!(merged[PLAYLIST_INCOMPLETE_KEY], true);
    }

    fn library_page(next: Option<&str>) -> Value {
        match next {
            Some(token) => json!({"nextContinuationData": {"continuation": token}}),
            None => json!({"gridContinuation": {"items": []}}),
        }
    }

    #[tokio::test]
    async fn a_library_that_stops_before_the_last_page_is_marked_incomplete() {
        let expand = |second: fn() -> neri_common::error::AppResult<Value>| async move {
            expand_library_continuations(library_page(Some("P2")), |token| async move {
                match token.as_str() {
                    "P2" => Ok(library_page(Some("P3"))),
                    _ => second(),
                }
            })
            .await
        };
        let complete = expand(|| Ok(library_page(None))).await;
        assert_eq!(
            complete["_neriLibraryContinuationPages"]
                .as_array()
                .map(Vec::len),
            Some(2)
        );
        assert!(complete.get(PLAYLIST_INCOMPLETE_KEY).is_none());
        // 后面的页失败时保留已拿到的页，同时告诉前端这份不完整
        let failed =
            expand(|| Err(neri_common::error::AppError::Api("fixture offline".into()))).await;
        assert_eq!(
            failed["_neriLibraryContinuationPages"]
                .as_array()
                .map(Vec::len),
            Some(1)
        );
        assert_eq!(failed[PLAYLIST_INCOMPLETE_KEY], true);
        let looped = expand(|| Ok(library_page(Some("P2")))).await;
        assert_eq!(looped[PLAYLIST_INCOMPLETE_KEY], true);
        // 只有一页的资料库不受影响
        let single =
            expand_library_continuations(library_page(None), |_| async { unreachable!() }).await;
        assert_eq!(single, library_page(None));
    }

    fn youtube_auth(domain: &str) -> YouTubeAuth {
        serde_json::from_value(json!({
            "cookies": [{"name": "SAPISID", "value": "fixture", "domain": domain}],
        }))
        .unwrap()
    }

    #[test]
    fn playlist_detail_falls_back_to_guest_without_a_music_session() {
        assert!(playlist_session(None).is_none());
        // 只有 www 会话时 music 域没有 SAPISID，认证请求只会报错，按游客浏览公开歌单
        let www_only = youtube_auth("www.youtube.com");
        assert!(www_only.has_login());
        assert!(playlist_session(Some(&www_only)).is_none());
        let music = youtube_auth(".youtube.com");
        assert!(playlist_session(Some(&music)).is_some());
    }

    #[tokio::test]
    async fn guest_playlist_pages_follow_the_locale_of_the_previous_page() {
        let locale = |hl: &str, gl: &str| RequestLocale {
            hl: hl.into(),
            gl: gl.into(),
        };
        let first = (
            fixture(include_str!("fixtures/playlist_first_page.json")),
            locale("zh-CN", "JP"),
        );
        let mut requested = Vec::new();
        let merged = expand_guest_continuations(first, 80, |token, used| {
            requested.push((token.clone(), used.hl.clone()));
            let page = match token.as_str() {
                "SHELF_PAGE_2" => Some(include_str!("fixtures/playlist_continuation_page.json")),
                "SHELF_PAGE_3" => Some(include_str!("fixtures/playlist_last_page.json")),
                _ => None,
            };
            // 第二页换到了兜底 locale，第三页必须跟着用它
            let replied = if token == "SHELF_PAGE_2" {
                locale("en", "US")
            } else {
                used
            };
            async move {
                page.map(|page| (fixture(page), replied)).ok_or_else(|| {
                    neri_common::error::AppError::Api(format!("unexpected token {token}"))
                })
            }
        })
        .await;
        assert_eq!(
            requested,
            [
                ("SHELF_PAGE_2".to_string(), "zh-CN".to_string()),
                ("SHELF_PAGE_3".to_string(), "en".to_string()),
            ]
        );
        assert_eq!(shelf_video_ids(&merged), ["v1", "v2", "v3", "v4", "v5"]);
        assert!(merged.get(PLAYLIST_INCOMPLETE_KEY).is_none());
    }

    #[test]
    fn extract_token_from_playlist_shelf() {
        let root = json!({
            "continuationContents": {
                "musicPlaylistShelfContinuation": {
                    "continuations": [{
                        "nextContinuationData": { "continuation": "TOKEN123" }
                    }]
                }
            }
        });
        assert_eq!(
            extract_continuation_token(&root).as_deref(),
            Some("TOKEN123")
        );
    }

    #[test]
    fn normalize_prefixes_bare_playlist_id() {
        assert_eq!(normalize_playlist_browse_id("PLabc"), "VLPLabc");
        assert_eq!(normalize_playlist_browse_id("OLAK5uy_x"), "VLOLAK5uy_x");
        assert_eq!(normalize_playlist_browse_id("LM"), "VLLM");
        assert_eq!(normalize_playlist_browse_id("VLPLabc"), "VLPLabc");
        assert_eq!(normalize_playlist_browse_id("MPREb_x"), "MPREb_x");
        assert_eq!(normalize_playlist_browse_id("FEmusic_home"), "FEmusic_home");
    }

    #[test]
    fn recognizes_android_append_action_continuation_command() {
        let root = json!({"onResponseReceivedActions": [{"appendContinuationItemsAction": {"continuationItems": [{"continuationItemRenderer": {"continuationEndpoint": {"continuationCommand": {"token": "NEXT"}}}}]}}]});
        assert_eq!(extract_continuation_token(&root).as_deref(), Some("NEXT"));
        assert!(
            extract_continuation_token(&json!({"continuationCommand": {"token": ""}})).is_none()
        );
    }

    #[test]
    fn merges_pages_without_retaining_previous_continuation_items() {
        let path = "/contents/twoColumnBrowseResultsRenderer/secondaryContents/sectionListRenderer/contents/0/musicPlaylistShelfRenderer";
        let mut root = json!({"contents": {"twoColumnBrowseResultsRenderer": {"secondaryContents": {"sectionListRenderer": {"contents": [{"musicPlaylistShelfRenderer": {"contents": [{"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": "first"}}}]}}]}}}}});
        let next = json!({"continuationContents": {"musicPlaylistShelfContinuation": {"contents": [{"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": "second"}}}], "continuations": [{"nextContinuationData": {"continuation": "THIRD"}}]}}});
        merge_continuation_items(&mut root, &next);
        assert_eq!(
            root.pointer(&format!("{path}/contents"))
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            root.pointer(&format!(
                "{path}/continuations/0/nextContinuationData/continuation"
            ))
            .unwrap(),
            "THIRD"
        );
        let final_page = json!({"onResponseReceivedActions": [{"appendContinuationItemsAction": {"continuationItems": [{"musicResponsiveListItemRenderer": {"playlistItemData": {"videoId": "third"}}}]}}]});
        merge_continuation_items(&mut root, &final_page);
        assert_eq!(
            root.pointer(&format!("{path}/contents"))
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert!(root.pointer(&format!("{path}/continuations")).is_none());
    }
}
