// 探索页：分类搜索、分享链接识别（对齐 Android ExploreViewModel / ExploreLinkRecognizer）
use serde::Serialize;
use serde_json::Value;
use tauri::State;

use super::search_cmd::{strip_bili_highlight, upgrade_youtube_thumbnail_url};
use crate::state::AppState;
use neri_common::error::{AppError, AppResult};
use neri_library::lyrics::matcher::fuzzy_score;
use neri_platform::api::bilibili::client::BiliVideoInfo;
use neri_platform::api::bilibili::search::{BiliSearchPage, BiliSearchUploader, BiliSearchVideo};
use neri_platform::api::youtube::client::{
    SearchCollectionKind, SearchCursor, SearchPage, YouTubeClient, YtCollectionResult,
    YtCreatorResult, YtSearchResult,
};

const NETEASE_PAGE_SIZE: u32 = 30;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExploreItem {
    Song {
        id: String,
        title: String,
        artist: String,
        album: String,
        duration_ms: u64,
        source: String,
        cover_url: Option<String>,
    },
    Playlist {
        platform: String,
        id: String,
        name: String,
        cover_url: Option<String>,
        track_count: u64,
        subtitle: String,
        /// B 站合集所属 UP 主 mid：有值时按合集打开，详情要靠它分页拉取
        #[serde(skip_serializing_if = "Option::is_none")]
        collection_mid: Option<u64>,
    },
    Artist {
        platform: String,
        id: String,
        name: String,
        cover_url: Option<String>,
        subtitle: String,
        /// 目前只有 B 站创作者搜索结果带粉丝数与投稿数
        #[serde(skip_serializing_if = "Option::is_none")]
        follower_count: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        video_count: Option<u64>,
    },
    /// 识别到了链接但桌面端打不开（Android 同款提示）
    Notice { reason: String },
}

#[derive(Debug, Serialize)]
pub struct ExplorePage {
    pub items: Vec<ExploreItem>,
    pub has_more: bool,
    /// 仅 YouTube：续页游标，前端原样交回
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

fn https(url: &str) -> Option<String> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    Some(if let Some(rest) = url.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        url.replacen("http://", "https://", 1)
    })
}

fn str_of(value: &Value) -> String {
    value.as_str().map(str::to_string).unwrap_or_else(|| {
        if value.is_number() {
            value.to_string()
        } else {
            String::new()
        }
    })
}

// ---------- 网易云 ----------

/// 对齐 Android 搜索结果映射：id 必须为正数（兼容数字字符串），否则整条丢弃
fn netease_id(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        .filter(|id| *id > 0)
}

/// 名字为空白的条目点开也没法展示，和无效 id 一样丢弃
fn netease_name(value: &Value) -> Option<String> {
    Some(str_of(value)).filter(|name| !name.trim().is_empty())
}

/// 网易云常把缺图字段写成空串，取第一个非空白的地址，不能让空串挡住备用字段
fn first_cover(candidates: &[&Value]) -> Option<String> {
    candidates
        .iter()
        .find_map(|value| value.as_str().and_then(https))
}

fn netease_song(song: &Value) -> Option<ExploreItem> {
    let id = netease_id(&song["id"])?;
    let title = netease_name(&song["name"])?;
    let artists = song["ar"].as_array().or_else(|| song["artists"].as_array());
    let album = if song["al"].is_object() {
        &song["al"]
    } else {
        &song["album"]
    };
    Some(ExploreItem::Song {
        id: format!("netease:{id}"),
        title,
        artist: artists
            .map(|list| {
                list.iter()
                    .filter_map(|artist| artist["name"].as_str())
                    .collect::<Vec<_>>()
                    .join(" / ")
            })
            .unwrap_or_default(),
        album: str_of(&album["name"]),
        duration_ms: song["dt"]
            .as_u64()
            .or_else(|| song["duration"].as_u64())
            .unwrap_or(0),
        source: "netease".into(),
        cover_url: album["picUrl"].as_str().and_then(https),
    })
}

fn netease_playlist(playlist: &Value) -> Option<ExploreItem> {
    let id = netease_id(&playlist["id"])?;
    Some(ExploreItem::Playlist {
        platform: "netease".into(),
        id: id.to_string(),
        name: netease_name(&playlist["name"])?,
        cover_url: first_cover(&[&playlist["coverImgUrl"], &playlist["picUrl"]]),
        track_count: playlist["trackCount"].as_u64().unwrap_or(0),
        subtitle: str_of(&playlist["creator"]["nickname"]),
        collection_mid: None,
    })
}

fn netease_artist(artist: &Value) -> Option<ExploreItem> {
    let id = netease_id(&artist["id"])?;
    let name = netease_name(&artist["name"])?;
    let songs = artist["musicSize"].as_u64().unwrap_or(0);
    let albums = artist["albumSize"].as_u64().unwrap_or(0);
    Some(ExploreItem::Artist {
        platform: "netease".into(),
        id: id.to_string(),
        name,
        cover_url: first_cover(&[&artist["picUrl"], &artist["img1v1Url"]]),
        subtitle: if songs + albums > 0 {
            format!("{songs}|{albums}")
        } else {
            String::new()
        },
        follower_count: None,
        video_count: None,
    })
}

type ExploreMapper = fn(&Value) -> Option<ExploreItem>;

fn netease_page(body: &Value, kind: &str, offset: u32) -> ExplorePage {
    let result = &body["result"];
    let (list, total_key, mapper): (&str, &str, ExploreMapper) = match kind {
        "playlists" => ("playlists", "playlistCount", netease_playlist),
        "artists" => ("artists", "artistCount", netease_artist),
        _ => ("songs", "songCount", netease_song),
    };
    let raw = result[list].as_array().cloned().unwrap_or_default();
    let items: Vec<ExploreItem> = raw.iter().filter_map(mapper).collect();
    let loaded = u64::from(offset) + raw.len() as u64;
    let has_more = match result[total_key].as_u64() {
        Some(total) => loaded < total && !raw.is_empty(),
        None => raw.len() as u32 >= NETEASE_PAGE_SIZE,
    };
    ExplorePage {
        items,
        has_more,
        cursor: None,
    }
}

// 歌手名命中排在标题命中之后（Android SongSearchValues 的 ARTIST_BIAS）
const ARTIST_MATCH_BIAS: i32 = 24;

fn song_match_score(query: &str, title: &str, artist: &str) -> Option<i32> {
    fuzzy_score(query, &[title.to_owned()]).or_else(|| {
        fuzzy_score(query, &[title.to_owned(), artist.to_owned()])
            .map(|score| score + ARTIST_MATCH_BIAS)
    })
}

/// 对齐 Android rankExploreSongSearchResults：每页内命中的按相关度靠前，未命中的保持原序垫后
fn rank_song_matches<T>(query: &str, items: Vec<T>, fields: impl Fn(&T) -> (&str, &str)) -> Vec<T> {
    let mut scored: Vec<(Option<i32>, usize, T)> = items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            let (title, artist) = fields(&item);
            (song_match_score(query, title, artist), index, item)
        })
        .collect();
    scored.sort_by_key(|(score, index, _)| (score.is_none(), score.unwrap_or(0), *index));
    scored.into_iter().map(|(_, _, item)| item).collect()
}

// ---------- B 站 ----------

fn rank_bili_songs(query: &str, videos: Vec<BiliSearchVideo>) -> Vec<BiliSearchVideo> {
    rank_song_matches(query, videos, |video| (&video.title, &video.author))
}

/// 「歌曲」与「视频」都是整段视频：多 P 由前端在播放时展开
fn bili_video_page(page: BiliSearchPage<BiliSearchVideo>, rank_by: Option<&str>) -> ExplorePage {
    let has_more = page.has_more();
    let videos = match rank_by {
        Some(query) => rank_bili_songs(query, page.items),
        None => page.items,
    };
    let items = videos
        .into_iter()
        .map(|video| ExploreItem::Song {
            id: format!("bilibili:{}", video.bvid),
            title: video.title,
            artist: video.author,
            album: String::new(),
            duration_ms: video.duration_sec * 1000,
            source: "bilibili".into(),
            cover_url: video.cover_url,
        })
        .collect();
    ExplorePage {
        items,
        has_more,
        cursor: None,
    }
}

fn bili_creator_page(page: BiliSearchPage<BiliSearchUploader>) -> ExplorePage {
    let has_more = page.has_more();
    let items = page
        .items
        .into_iter()
        .map(|uploader| ExploreItem::Artist {
            platform: "bilibili".into(),
            id: uploader.mid.to_string(),
            name: uploader.name,
            cover_url: uploader.face_url,
            subtitle: uploader.sign,
            follower_count: uploader.fans,
            video_count: uploader.videos,
        })
        .collect();
    ExplorePage {
        items,
        has_more,
        cursor: None,
    }
}

// ---------- YouTube ----------

fn youtube_collection_kind(kind: &str) -> Option<SearchCollectionKind> {
    match kind {
        "albums" => Some(SearchCollectionKind::Album),
        "featured_playlists" => Some(SearchCollectionKind::FeaturedPlaylist),
        "community_playlists" => Some(SearchCollectionKind::CommunityPlaylist),
        _ => None,
    }
}

fn youtube_cover(url: Option<String>) -> Option<String> {
    url.as_deref().map(upgrade_youtube_thumbnail_url)
}

/// 有下一页才带游标（对齐 Android：hasMore 只看 next）
fn youtube_page(items: Vec<ExploreItem>, next: Option<SearchCursor>) -> AppResult<ExplorePage> {
    let cursor = next.map(|cursor| cursor.encode()).transpose()?;
    Ok(ExplorePage {
        items,
        has_more: cursor.is_some(),
        cursor,
    })
}

/// 歌曲和视频在页内按关键词相关度重排（对齐 Android fetchYouTubeSearchPage）
fn youtube_song_page(query: &str, page: SearchPage<YtSearchResult>) -> AppResult<ExplorePage> {
    let items = rank_song_matches(query, page.items, |row| (&row.title, &row.artist))
        .into_iter()
        .map(|row| ExploreItem::Song {
            id: format!("youtube:{}", row.video_id),
            title: row.title,
            artist: row.artist,
            album: row.album,
            duration_ms: row.duration_ms,
            source: "youtube".into(),
            cover_url: youtube_cover(row.thumbnail_url),
        })
        .collect();
    youtube_page(items, page.next)
}

/// 专辑和歌单都进歌单详情页，曲目数要打开后才知道
fn youtube_collection_page(page: SearchPage<YtCollectionResult>) -> AppResult<ExplorePage> {
    let items = page
        .items
        .into_iter()
        .map(|item| ExploreItem::Playlist {
            platform: "youtube".into(),
            id: item.browse_id,
            name: item.title,
            cover_url: youtube_cover(item.cover_url),
            track_count: 0,
            subtitle: item.subtitle,
            collection_mid: None,
        })
        .collect();
    youtube_page(items, page.next)
}

fn youtube_creator_page(page: SearchPage<YtCreatorResult>) -> AppResult<ExplorePage> {
    let items = page
        .items
        .into_iter()
        .map(|creator| ExploreItem::Artist {
            platform: "youtube".into(),
            id: creator.browse_id,
            name: creator.title,
            cover_url: youtube_cover(creator.cover_url),
            subtitle: creator.subtitle,
            follower_count: None,
            video_count: None,
        })
        .collect();
    youtube_page(items, page.next)
}

/// 每次只取一页，续页带回上一页的游标
async fn youtube_search(
    client: &YouTubeClient,
    kind: &str,
    query: &str,
    cursor: Option<&SearchCursor>,
) -> AppResult<ExplorePage> {
    if kind == "creators" {
        return youtube_creator_page(client.search_creators_page(query, cursor).await?);
    }
    if let Some(collection) = youtube_collection_kind(kind) {
        return youtube_collection_page(
            client
                .search_collections_page(query, collection, cursor)
                .await?,
        );
    }
    let page = client
        .search_tracks_page(query, kind == "videos", cursor)
        .await?;
    youtube_song_page(query, page)
}

// ---------- 分类搜索 ----------

/// platform: netease | youtube | bilibili；kind: songs | playlists | artists | videos | creators，
/// YouTube 另有 albums | featured_playlists | community_playlists，并靠 cursor 续页
#[tauri::command]
pub async fn explore_search(
    platform: String,
    kind: String,
    query: String,
    page: Option<u32>,
    cursor: Option<String>,
    state: State<'_, AppState>,
) -> AppResult<ExplorePage> {
    let query = query.trim().to_string();
    if query.is_empty() {
        return Ok(ExplorePage {
            items: Vec::new(),
            has_more: false,
            cursor: None,
        });
    }
    let page = page.unwrap_or(1).max(1);
    match platform.as_str() {
        "netease" => {
            let search_type = match kind.as_str() {
                "playlists" => 1000,
                "artists" => 100,
                _ => 1,
            };
            let offset = (page - 1) * NETEASE_PAGE_SIZE;
            let body = state
                .netease()
                .cloudsearch(&query, search_type, NETEASE_PAGE_SIZE, offset)
                .await?;
            Ok(netease_page(&body, &kind, offset))
        }
        "youtube" => {
            let cursor = cursor.as_deref().map(SearchCursor::decode).transpose()?;
            // 第二页起只认游标，没有游标说明上一页已经到底
            if page > 1 && cursor.is_none() {
                return Ok(ExplorePage {
                    items: Vec::new(),
                    has_more: false,
                    cursor: None,
                });
            }
            youtube_search(&state.youtube(), &kind, &query, cursor.as_ref()).await
        }
        "bilibili" => {
            let client = state.bilibili();
            Ok(match kind.as_str() {
                "creators" => bili_creator_page(client.search_uploaders(&query, page).await?),
                "videos" => bili_video_page(client.search_videos(&query, page).await?, None),
                _ => bili_video_page(
                    client.search_music_videos(&query, page).await?,
                    Some(&query),
                ),
            })
        }
        other => Err(AppError::Other(format!(
            "unsupported explore platform: {other}"
        ))),
    }
}

// ---------- 分享链接识别 ----------

#[derive(Debug, Clone, PartialEq)]
enum LinkTarget {
    NeteaseSong(u64),
    NeteasePlaylist(u64),
    NeteaseArtist(u64),
    NeteaseShort,
    BiliVideo {
        bvid: Option<String>,
        avid: Option<u64>,
        page: Option<u64>,
        cid: Option<u64>,
        /// 合集分享（share_from=season 或带 season_id）：view 之后改为打开整个合集
        collection_share: bool,
        season_id: Option<u64>,
    },
    BiliCollection {
        mid: u64,
        season_id: u64,
    },
    BiliShort,
    BiliFavorite(u64),
    BiliUploader(u64),
    YouTubeVideo(String),
    YouTubePlaylist(String),
    YouTubeChannel(String),
    Unsupported,
}

/// 从分享文案里取第一个链接，并去掉粘在末尾的中英文标点
fn extract_url(text: &str) -> Option<url::Url> {
    static HTTP: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    // 只收 URL 合法的 ASCII 字符：分享文案常把中文说明紧贴在链接后面
    let regex = HTTP.get_or_init(|| {
        regex::Regex::new(r"(?i)https?://[A-Za-z0-9\-._~:/?#\[\]@!$&'()*+,;=%]+")
            .expect("url regex")
    });
    let raw = regex.find(text)?.as_str();
    let trimmed = raw.trim_end_matches(|c: char| {
        matches!(
            c,
            '。' | '，'
                | '、'
                | '！'
                | '？'
                | '）'
                | '】'
                | '」'
                | '》'
                | ','
                | '.'
                | '!'
                | '?'
                | ')'
                | ']'
                | '"'
                | '\''
                | '>'
        )
    });
    url::Url::parse(trimmed).ok()
}

fn query_param(url: &url::Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
        .filter(|value| !value.is_empty())
}

fn positive_query_id(url: &url::Url, key: &str) -> Option<u64> {
    query_param(url, key)
        .and_then(|value| value.parse().ok())
        .filter(|id| *id > 0)
}

/// space.bilibili.com/{mid}/lists/{id} 是 UP 主的合集（对齐 Android recognizeBiliCollectionLink）；
/// type=series 的视频列表仍交给 UP 主页
fn bili_space_collection(url: &url::Url) -> Option<LinkTarget> {
    let mut segments = url.path_segments()?;
    let mid = segments.next()?.parse().ok().filter(|mid| *mid > 0)?;
    if segments.next()? != "lists" {
        return None;
    }
    let season_id = segments.next()?.parse().ok().filter(|id| *id > 0)?;
    let series = query_param(url, "type").is_some_and(|kind| kind.eq_ignore_ascii_case("series"));
    (!series).then_some(LinkTarget::BiliCollection { mid, season_id })
}

fn recognize(url: &url::Url) -> LinkTarget {
    static BVID: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static AVID: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static MEDIA_LIST: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let bvid_re = BVID.get_or_init(|| regex::Regex::new(r"BV[0-9A-Za-z]{10}").expect("bvid regex"));
    let avid_re =
        AVID.get_or_init(|| regex::Regex::new(r"(?:/video/av|[?&]aid=)(\d+)").expect("avid regex"));
    let media_list_re = MEDIA_LIST.get_or_init(|| {
        regex::Regex::new(r"(?i)/medialist/(?:detail|play)/(?:ml)?(\d+)").expect("medialist regex")
    });

    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    let raw = url.as_str();

    if host == "music.163.com" || host.ends_with(".music.163.com") || host == "y.music.163.com" {
        // 网易云网页链接的路由常在 # 之后：/#/song?id=1
        let route = format!(
            "{}{}",
            url.path(),
            url.fragment()
                .map(|fragment| format!("#{fragment}"))
                .unwrap_or_default()
        );
        let id = query_param(url, "id")
            .or_else(|| {
                url.fragment()
                    .and_then(|fragment| fragment.split_once('?'))
                    .and_then(|(_, query)| {
                        url::form_urlencoded::parse(query.as_bytes()).find(|(key, _)| key == "id")
                    })
                    .map(|(_, value)| value.into_owned())
            })
            .and_then(|id| id.parse::<u64>().ok());
        let Some(id) = id else {
            return LinkTarget::Unsupported;
        };
        if route.contains("/song") {
            return LinkTarget::NeteaseSong(id);
        }
        if route.contains("/playlist") {
            return LinkTarget::NeteasePlaylist(id);
        }
        if route.contains("/artist") {
            return LinkTarget::NeteaseArtist(id);
        }
        return LinkTarget::Unsupported;
    }
    if host == "163cn.tv" {
        return LinkTarget::NeteaseShort;
    }

    let is_bili = host == "bilibili.com" || host.ends_with(".bilibili.com") || host == "b23.tv";
    if is_bili {
        let page = query_param(url, "p").map(|value| value.parse().unwrap_or(0));
        let cid = query_param(url, "cid").map(|value| value.parse().unwrap_or(0));
        let season_id = positive_query_id(url, "season_id");
        let collection_share = season_id.is_some()
            || query_param(url, "share_from")
                .is_some_and(|from| from.eq_ignore_ascii_case("season"));
        if let Some(found) = bvid_re.find(raw) {
            return LinkTarget::BiliVideo {
                bvid: Some(found.as_str().to_string()),
                avid: None,
                page,
                cid,
                collection_share,
                season_id,
            };
        }
        if let Some(captures) = avid_re.captures(raw) {
            let avid = captures[1].parse().ok();
            return LinkTarget::BiliVideo {
                bvid: None,
                avid,
                page,
                cid,
                collection_share,
                season_id,
            };
        }
        if host == "b23.tv" {
            return LinkTarget::BiliShort;
        }
        if let Some(captures) = media_list_re.captures(raw) {
            if let Ok(id) = captures[1].parse() {
                return LinkTarget::BiliFavorite(id);
            }
        }
        if host == "space.bilibili.com" {
            if let Some(fid) = query_param(url, "fid")
                .map(|fid| fid.trim_start_matches("ml").to_string())
                .and_then(|fid| fid.parse().ok())
            {
                return LinkTarget::BiliFavorite(fid);
            }
            if let Some(target) = bili_space_collection(url) {
                return target;
            }
            // UP 主主页与视频列表（series）链接都打开 UP 主页（视频列表在 UP 主页的合集分区里）
            if let Some(mid) = url
                .path_segments()
                .and_then(|mut segments| segments.next())
                .and_then(|mid| mid.parse().ok())
            {
                return LinkTarget::BiliUploader(mid);
            }
        }
        return LinkTarget::Unsupported;
    }

    if host == "youtu.be" {
        if let Some(id) = url
            .path_segments()
            .and_then(|mut segments| segments.next())
            .filter(|id| !id.is_empty())
        {
            return LinkTarget::YouTubeVideo(id.to_string());
        }
        return LinkTarget::Unsupported;
    }
    if host == "youtube.com"
        || host.ends_with(".youtube.com")
        || host.ends_with("youtube-nocookie.com")
    {
        if let Some(video) = query_param(url, "v") {
            return LinkTarget::YouTubeVideo(video);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map(|segments| segments.collect())
            .unwrap_or_default();
        if let (Some(&first), Some(&id)) = (segments.first(), segments.get(1)) {
            if matches!(first, "embed" | "shorts" | "live") && !id.is_empty() {
                return LinkTarget::YouTubeVideo(id.to_string());
            }
            if first == "channel" && id.starts_with("UC") {
                return LinkTarget::YouTubeChannel(id.to_string());
            }
            if first == "browse" && (id.starts_with("UC") || id.starts_with("MPLA")) {
                return LinkTarget::YouTubeChannel(id.to_string());
            }
            if first == "browse" && (id.starts_with("VL") || id.starts_with("MPRE")) {
                return LinkTarget::YouTubePlaylist(id.to_string());
            }
        }
        if let Some(list) = query_param(url, "list") {
            return LinkTarget::YouTubePlaylist(list);
        }
        return LinkTarget::Unsupported;
    }
    LinkTarget::Unsupported
}

async fn expand_short_link(state: &AppState, url: &url::Url) -> AppResult<url::Url> {
    let response = state
        .http()
        .get(url.as_str())
        .header("User-Agent", "Mozilla/5.0")
        .send()
        .await?;
    Ok(response.url().clone())
}

async fn youtube_oembed(state: &AppState, target: &str) -> Option<Value> {
    let response = state
        .http()
        .get("https://www.youtube.com/oembed")
        .query(&[("format", "json"), ("url", target)])
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json::<Value>().await.ok()
}

fn notice(reason: &str) -> ExploreItem {
    ExploreItem::Notice {
        reason: reason.into(),
    }
}

fn bili_video_explore_item(
    info: &BiliVideoInfo,
    page: Option<u64>,
    cid: Option<u64>,
) -> ExploreItem {
    if info.bvid.is_empty() {
        return notice("not_found");
    }
    let part = match (cid, page) {
        (Some(cid), _) => info.pages.iter().find(|part| cid > 0 && part.cid == cid),
        (None, Some(page)) => info.pages.iter().find(|part| page > 0 && part.page == page),
        (None, None) => None,
    };
    if (cid.is_some() || page.is_some()) && part.is_none() {
        return notice("not_found");
    }
    ExploreItem::Song {
        id: part
            .map(|part| format!("bilibili:{}:{}", info.aid, part.cid))
            .unwrap_or_else(|| format!("bilibili:{}", info.bvid)),
        title: match part {
            Some(part) if !part.part.is_empty() => format!("{} - {}", info.title, part.part),
            _ => info.title.clone(),
        },
        artist: info.owner.clone(),
        album: part
            .map(|part| format!("Bilibili|{}|{}", part.cid, info.bvid))
            .unwrap_or_default(),
        duration_ms: part.map(|part| part.duration).unwrap_or(info.duration) * 1000,
        source: "bilibili".into(),
        cover_url: https(&info.cover),
    }
}

/// 合集分享链接指向的合集：链接里的 season_id 优先，其次 view 的 ugc_season；
/// 归属取合集的 mid，缺省时用视频 UP 主（对齐 Android toExploreLinkCollectionTarget）
fn bili_share_collection(info: &BiliVideoInfo, season_id: Option<u64>) -> Option<(u64, u64)> {
    let season = info.ugc_season.as_ref();
    let season_id = season_id.or(season.map(|season| season.id))?;
    let mid = season
        .map(|season| season.mid)
        .filter(|mid| *mid > 0)
        .or(Some(info.owner_mid).filter(|mid| *mid > 0))?;
    Some((mid, season_id))
}

/// 链接里的 season_id 可能不是这个视频所在的合集，view 的合集标题只在同一合集时借用
fn bili_share_collection_title(info: &BiliVideoInfo, season_id: u64) -> Option<String> {
    info.ugc_season
        .as_ref()
        .filter(|season| season.id == season_id)
        .map(|season| season.title.clone())
}

/// 合集归档第 1 页的 meta 给出名称、封面和总数；meta 缺名称时用 season_title，
/// 仍为空时由前端按 season_id 起兜底名（对齐 Android explore_link_bili_playlist_fallback）
fn bili_collection_explore_item(
    archives: &Value,
    mid: u64,
    season_id: u64,
    uploader: String,
    season_title: Option<String>,
) -> ExploreItem {
    let meta = &archives["data"]["meta"];
    let positive = |value: &Value| value.as_u64().filter(|id| *id > 0);
    let name = [str_of(&meta["name"]), season_title.unwrap_or_default()]
        .into_iter()
        .map(|name| name.trim().to_string())
        .find(|name| !name.is_empty())
        .unwrap_or_default();
    ExploreItem::Playlist {
        platform: "bilibili".into(),
        id: positive(&meta["season_id"])
            .unwrap_or(season_id)
            .to_string(),
        name,
        cover_url: meta["cover"].as_str().and_then(https),
        track_count: archives["data"]["page"]["total"]
            .as_u64()
            .or_else(|| meta["total"].as_u64())
            .unwrap_or(0),
        subtitle: uploader,
        collection_mid: Some(positive(&meta["mid"]).unwrap_or(mid)),
    }
}

async fn resolve_bili_collection(
    state: &AppState,
    mid: u64,
    season_id: u64,
    uploader: Option<String>,
    season_title: Option<String>,
) -> AppResult<ExploreItem> {
    let client = state.bilibili();
    // 归档条目不带作者，空间链接还要查一次 UP 主名给曲目当歌手
    let (archives, uploader) = tokio::join!(
        client.get_uploader_collection(mid, season_id, "collection", 1),
        async {
            match uploader {
                Some(name) => name,
                None => str_of(
                    &client
                        .get_uploader_profile(mid)
                        .await
                        .unwrap_or(Value::Null)["data"]["name"],
                ),
            }
        }
    );
    Ok(bili_collection_explore_item(
        &archives?,
        mid,
        season_id,
        uploader,
        season_title,
    ))
}

async fn resolve_target(state: &AppState, target: LinkTarget) -> AppResult<ExploreItem> {
    match target {
        LinkTarget::NeteaseSong(id) => {
            let detail = state.netease().get_song_detail(&[id]).await?;
            Ok(detail["songs"]
                .as_array()
                .and_then(|songs| songs.first())
                .and_then(netease_song)
                .unwrap_or_else(|| notice("not_found")))
        }
        LinkTarget::NeteasePlaylist(id) => {
            let detail = state.netease().get_playlist(id).await?;
            Ok(netease_playlist(&detail["playlist"]).unwrap_or_else(|| notice("not_found")))
        }
        LinkTarget::NeteaseArtist(id) => {
            let detail = state
                .netease()
                .get_artist_detail(id)
                .await
                .unwrap_or(Value::Null);
            let artist = &detail["data"]["artist"];
            Ok(ExploreItem::Artist {
                platform: "netease".into(),
                id: id.to_string(),
                name: artist["name"].as_str().unwrap_or_default().to_string(),
                cover_url: artist["avatar"]
                    .as_str()
                    .or_else(|| artist["cover"].as_str())
                    .and_then(https),
                subtitle: String::new(),
                follower_count: None,
                video_count: None,
            })
        }
        LinkTarget::BiliVideo {
            bvid,
            avid,
            page,
            cid,
            collection_share,
            season_id,
        } => {
            let client = state.bilibili();
            let info = match (bvid, avid) {
                (Some(bvid), _) => client.get_video_info(&bvid).await?,
                (None, Some(avid)) => client.get_video_info_by_avid(avid).await?,
                _ => return Ok(notice("not_found")),
            };
            if collection_share {
                if let Some((mid, season_id)) = bili_share_collection(&info, season_id) {
                    let uploader = (mid == info.owner_mid).then(|| info.owner.clone());
                    let title = bili_share_collection_title(&info, season_id);
                    return resolve_bili_collection(state, mid, season_id, uploader, title).await;
                }
            }
            Ok(bili_video_explore_item(&info, page, cid))
        }
        LinkTarget::BiliCollection { mid, season_id } => {
            resolve_bili_collection(state, mid, season_id, None, None).await
        }
        LinkTarget::BiliFavorite(media_id) => {
            let info = state.bilibili().get_fav_folder_info(media_id).await?;
            let data = &info["data"];
            Ok(ExploreItem::Playlist {
                platform: "bilibili".into(),
                id: media_id.to_string(),
                name: strip_bili_highlight(data["title"].as_str().unwrap_or_default()),
                cover_url: data["cover"].as_str().and_then(https),
                track_count: data["media_count"].as_u64().unwrap_or(0),
                subtitle: str_of(&data["upper"]["name"]),
                collection_mid: None,
            })
        }
        LinkTarget::BiliUploader(mid) => {
            let profile = state
                .bilibili()
                .get_uploader_profile(mid)
                .await
                .unwrap_or(Value::Null);
            let data = &profile["data"];
            Ok(ExploreItem::Artist {
                platform: "bilibili".into(),
                id: mid.to_string(),
                name: str_of(&data["name"]),
                cover_url: data["face"].as_str().and_then(https),
                subtitle: str_of(&data["sign"]),
                follower_count: None,
                video_count: None,
            })
        }
        LinkTarget::YouTubeVideo(video_id) => {
            let meta = youtube_oembed(
                state,
                &format!("https://www.youtube.com/watch?v={video_id}"),
            )
            .await
            .unwrap_or(Value::Null);
            Ok(ExploreItem::Song {
                id: format!("youtube:{video_id}"),
                title: meta["title"].as_str().unwrap_or(&video_id).to_string(),
                artist: meta["author_name"]
                    .as_str()
                    .unwrap_or("YouTube")
                    .trim_end_matches(" - Topic")
                    .to_string(),
                album: String::new(),
                duration_ms: 0,
                source: "youtube".into(),
                cover_url: meta["thumbnail_url"]
                    .as_str()
                    .and_then(https)
                    .or_else(|| Some(format!("https://i.ytimg.com/vi/{video_id}/hqdefault.jpg"))),
            })
        }
        LinkTarget::YouTubePlaylist(list) => {
            let list_id = list.trim_start_matches("VL").to_string();
            let meta = youtube_oembed(
                state,
                &format!("https://www.youtube.com/playlist?list={list_id}"),
            )
            .await
            .unwrap_or(Value::Null);
            Ok(ExploreItem::Playlist {
                platform: "youtube".into(),
                id: list,
                name: meta["title"].as_str().unwrap_or_default().to_string(),
                cover_url: meta["thumbnail_url"].as_str().and_then(https),
                track_count: 0,
                subtitle: str_of(&meta["author_name"]),
                collection_mid: None,
            })
        }
        LinkTarget::YouTubeChannel(browse_id) => Ok(ExploreItem::Artist {
            platform: "youtube".into(),
            id: browse_id,
            name: String::new(),
            cover_url: None,
            subtitle: String::new(),
            follower_count: None,
            video_count: None,
        }),
        LinkTarget::NeteaseShort | LinkTarget::BiliShort | LinkTarget::Unsupported => {
            Ok(notice("unsupported"))
        }
    }
}

/// 识别粘贴的分享文案或链接。短链先跟随跳转再识别一次
#[tauri::command]
pub async fn resolve_share_link(
    text: String,
    state: State<'_, AppState>,
) -> AppResult<ExploreItem> {
    let Some(url) = extract_url(&text) else {
        return Ok(notice("no_link"));
    };
    let mut target = recognize(&url);
    if matches!(target, LinkTarget::NeteaseShort | LinkTarget::BiliShort) {
        let expanded = expand_short_link(&state, &url).await?;
        target = recognize(&expanded);
    }
    resolve_target(&state, target).await
}

/// 获取视频及全部分 P，保留每个分 P 的 CID 和时长
#[tauri::command]
pub async fn get_bili_video_info(
    bvid: Option<String>,
    avid: Option<u64>,
    state: State<'_, AppState>,
) -> AppResult<BiliVideoInfo> {
    let client = state.bilibili();
    match (
        bvid.as_deref()
            .map(str::trim)
            .filter(|bvid| !bvid.is_empty()),
        avid.filter(|avid| *avid > 0),
    ) {
        (Some(bvid), _) => client.get_video_info(bvid).await,
        (None, Some(avid)) => client.get_video_info_by_avid(avid).await,
        _ => Err(AppError::Other(
            "Bilibili video requires a BV or AV ID".into(),
        )),
    }
}

// ---------- 创作者 / UP 主解析（播放页点歌手名） ----------

#[derive(Debug, Serialize)]
pub struct CreatorLink {
    pub id: String,
    pub name: String,
    pub cover_url: Option<String>,
}

fn normalize_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// 对齐 Android resolveYouTubeMusicCreators：按分隔符拆出各位歌手，逐个搜创作者并只保留名字完全一致的
#[tauri::command]
pub async fn resolve_youtube_creators(
    artist: String,
    state: State<'_, AppState>,
) -> AppResult<Vec<CreatorLink>> {
    let names: Vec<String> = artist
        .split(['/', '&', '、', ','])
        .flat_map(|part| part.split(" feat. ").flat_map(|part| part.split(" x ")))
        .map(|part| part.trim().trim_end_matches(" - Topic").to_string())
        .filter(|part| !part.is_empty())
        .collect();
    let client = state.youtube();
    let mut links: Vec<CreatorLink> = Vec::new();
    for name in names {
        let wanted = normalize_name(&name);
        for creator in client.search_creators(&name).await.unwrap_or_default() {
            if normalize_name(&creator.title) == wanted
                && !links.iter().any(|link| link.id == creator.browse_id)
            {
                links.push(CreatorLink {
                    id: creator.browse_id,
                    name: creator.title,
                    cover_url: creator
                        .cover_url
                        .as_deref()
                        .map(upgrade_youtube_thumbnail_url),
                });
                break;
            }
        }
    }
    Ok(links)
}

/// 对齐 Android resolveBiliUploader：取视频信息里的 UP 主
#[tauri::command]
pub async fn resolve_bili_uploader(
    bvid: String,
    state: State<'_, AppState>,
) -> AppResult<Option<CreatorLink>> {
    let info = state.bilibili().get_video_info(&bvid).await?;
    Ok((info.owner_mid > 0).then(|| CreatorLink {
        id: info.owner_mid.to_string(),
        name: info.owner,
        cover_url: https(&info.owner_face),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::discover::search_cmd::parse_clock_duration_ms;

    fn target(text: &str) -> LinkTarget {
        recognize(&extract_url(text).expect("url"))
    }

    #[test]
    fn extracts_url_from_share_text_and_trims_punctuation() {
        let url = extract_url(
            "分享歌曲：「浴室」https://music.163.com/song?id=1234&uct=x。（来自@网易云音乐）",
        )
        .unwrap();
        assert_eq!(url.as_str(), "https://music.163.com/song?id=1234&uct=x");
        assert!(extract_url("没有链接").is_none());
    }

    #[test]
    fn recognizes_netease_routes_including_hash_routes() {
        assert_eq!(
            target("https://music.163.com/song?id=1"),
            LinkTarget::NeteaseSong(1)
        );
        assert_eq!(
            target("https://music.163.com/#/playlist?id=22"),
            LinkTarget::NeteasePlaylist(22)
        );
        assert_eq!(
            target("https://y.music.163.com/m/artist?id=3"),
            LinkTarget::NeteaseArtist(3)
        );
        assert_eq!(
            target("https://music.163.com/album?id=4"),
            LinkTarget::Unsupported
        );
        assert_eq!(target("https://163cn.tv/abcd"), LinkTarget::NeteaseShort);
    }

    #[test]
    fn recognizes_bilibili_videos_favorites_and_uploaders() {
        assert_eq!(
            target("https://www.bilibili.com/video/BV1xx411c7mD?p=2"),
            LinkTarget::BiliVideo {
                bvid: Some("BV1xx411c7mD".into()),
                avid: None,
                page: Some(2),
                cid: None,
                collection_share: false,
                season_id: None
            }
        );
        assert_eq!(
            target("https://www.bilibili.com/video/av170001"),
            LinkTarget::BiliVideo {
                bvid: None,
                avid: Some(170001),
                page: None,
                cid: None,
                collection_share: false,
                season_id: None
            }
        );
        assert_eq!(target("https://b23.tv/xyz"), LinkTarget::BiliShort);
        assert_eq!(
            target("https://www.bilibili.com/medialist/detail/ml123"),
            LinkTarget::BiliFavorite(123)
        );
        assert_eq!(
            target("https://space.bilibili.com/42/favlist?fid=ml99"),
            LinkTarget::BiliFavorite(99)
        );
        assert_eq!(
            target("https://space.bilibili.com/42"),
            LinkTarget::BiliUploader(42)
        );
    }

    #[test]
    fn recognizes_bilibili_explicit_pages_and_cids() {
        for (query, page, cid) in [
            ("p=1", Some(1), None),
            ("cid=1002", None, Some(1002)),
            ("p=1&cid=1002", Some(1), Some(1002)),
            ("p=bad", Some(0), None),
            ("cid=bad", None, Some(0)),
        ] {
            assert_eq!(
                target(&format!(
                    "https://www.bilibili.com/video/BV14Dn16tELC?{query}"
                )),
                LinkTarget::BiliVideo {
                    bvid: Some("BV14Dn16tELC".into()),
                    avid: None,
                    page,
                    cid,
                    collection_share: false,
                    season_id: None
                }
            );
        }
        assert_eq!(
            target("https://www.bilibili.com/video/av114?cid=1002"),
            LinkTarget::BiliVideo {
                bvid: None,
                avid: Some(114),
                page: None,
                cid: Some(1002),
                collection_share: false,
                season_id: None
            }
        );
    }

    #[test]
    fn recognizes_bilibili_collection_shares_and_space_lists() {
        // 移植自 Android ExploreLinkRecognizer：share_from=season 或带 season_id 的视频链接是合集分享
        for (query, season_id) in [
            ("share_from=season", None),
            ("share_from=SEASON&p=2", None),
            ("season_id=3001", Some(3001)),
            ("season_id=0&share_from=season", None),
        ] {
            assert!(
                matches!(
                    target(&format!("https://www.bilibili.com/video/BV1xx411c7mD?{query}")),
                    LinkTarget::BiliVideo { collection_share: true, season_id: found, .. } if found == season_id
                ),
                "{query}"
            );
        }
        assert!(matches!(
            target("https://www.bilibili.com/video/BV1xx411c7mD?share_from=ugc&season_id=0"),
            LinkTarget::BiliVideo {
                collection_share: false,
                season_id: None,
                ..
            }
        ));
        assert_eq!(
            target("https://space.bilibili.com/42/lists/3001?type=season"),
            LinkTarget::BiliCollection {
                mid: 42,
                season_id: 3001
            }
        );
        assert_eq!(
            target("https://space.bilibili.com/42/lists/3001"),
            LinkTarget::BiliCollection {
                mid: 42,
                season_id: 3001
            }
        );
        // 视频列表仍打开 UP 主页；缺 id 的 lists 链接同样退回 UP 主页
        assert_eq!(
            target("https://space.bilibili.com/42/lists/3001?type=series"),
            LinkTarget::BiliUploader(42)
        );
        assert_eq!(
            target("https://space.bilibili.com/42/lists"),
            LinkTarget::BiliUploader(42)
        );
    }

    #[test]
    fn bilibili_collection_shares_prefer_the_link_season_and_the_season_owner() {
        let mut info = multipart_bili_video();
        info.owner_mid = 42;
        assert_eq!(bili_share_collection(&info, Some(3001)), Some((42, 3001)));
        assert_eq!(bili_share_collection(&info, None), None);
        info.ugc_season = Some(neri_platform::api::bilibili::client::BiliUgcSeason {
            id: 3002,
            mid: 43,
            title: "合集".into(),
        });
        assert_eq!(bili_share_collection(&info, None), Some((43, 3002)));
        assert_eq!(bili_share_collection(&info, Some(3001)), Some((43, 3001)));
        assert_eq!(
            bili_share_collection_title(&info, 3002).as_deref(),
            Some("合集")
        );
        assert_eq!(bili_share_collection_title(&info, 3001), None);
        info.ugc_season.as_mut().unwrap().mid = 0;
        info.owner_mid = 0;
        assert_eq!(bili_share_collection(&info, None), None);
    }

    #[test]
    fn bilibili_collection_items_carry_the_owner_mid_for_archive_paging() {
        let archives = serde_json::json!({ "data": {
            "meta": { "season_id": 3001, "mid": 43, "name": " 合集 ", "cover": "http://i0.hdslb.com/s.jpg", "total": 8 },
            "page": { "total": 9 }, "archives": []
        } });
        let item = bili_collection_explore_item(&archives, 42, 3001, "UP".into(), None);
        assert_eq!(
            item,
            ExploreItem::Playlist {
                platform: "bilibili".into(),
                id: "3001".into(),
                name: "合集".into(),
                cover_url: Some("https://i0.hdslb.com/s.jpg".into()),
                track_count: 9,
                subtitle: "UP".into(),
                collection_mid: Some(43),
            }
        );
        let json = serde_json::to_value(&item).unwrap();
        assert_eq!(json["collection_mid"], 43);
        let empty =
            bili_collection_explore_item(&serde_json::json!({}), 42, 3001, String::new(), None);
        assert!(
            matches!(empty, ExploreItem::Playlist { id, name, collection_mid: Some(42), track_count: 0, .. } if id == "3001" && name.is_empty())
        );
        // meta 缺名称时借用 view 里同一合集的标题
        let unnamed = serde_json::json!({ "data": { "meta": { "season_id": 3001, "name": " " } } });
        assert!(matches!(
            bili_collection_explore_item(&unnamed, 42, 3001, String::new(), Some(" 合集标题 ".into())),
            ExploreItem::Playlist { name, .. } if name == "合集标题"
        ));
        assert!(matches!(
            bili_collection_explore_item(&archives, 42, 3001, String::new(), Some("别的标题".into())),
            ExploreItem::Playlist { name, .. } if name == "合集"
        ));
        let favorite = netease_playlist(&serde_json::json!({ "id": 1, "name": "N" })).unwrap();
        assert!(serde_json::to_value(&favorite)
            .unwrap()
            .get("collection_mid")
            .is_none());
    }

    #[test]
    fn recognizes_youtube_videos_playlists_and_channels() {
        assert_eq!(
            target("https://youtu.be/abcdefghijk?si=1"),
            LinkTarget::YouTubeVideo("abcdefghijk".into())
        );
        assert_eq!(
            target("https://music.youtube.com/watch?v=abc&list=PL1"),
            LinkTarget::YouTubeVideo("abc".into())
        );
        assert_eq!(
            target("https://www.youtube.com/shorts/xyz"),
            LinkTarget::YouTubeVideo("xyz".into())
        );
        assert_eq!(
            target("https://music.youtube.com/playlist?list=PL1"),
            LinkTarget::YouTubePlaylist("PL1".into())
        );
        assert_eq!(
            target("https://www.youtube.com/channel/UCabc"),
            LinkTarget::YouTubeChannel("UCabc".into())
        );
        assert_eq!(
            target("https://www.youtube.com/@someone"),
            LinkTarget::Unsupported
        );
    }

    #[test]
    fn netease_page_maps_each_search_type_and_paging() {
        let body = serde_json::json!({"result": {
            "songs": [{"id": 1, "name": "S", "ar": [{"name": "A"}, {"name": "B"}], "al": {"name": "Al", "picUrl": "http://p1.music.126.net/x.jpg"}, "dt": 1000}],
            "songCount": 31,
            "playlists": [{"id": 2, "name": "P", "coverImgUrl": "http://p1/x.jpg", "trackCount": 5, "creator": {"nickname": "C"}}],
            "playlistCount": 1,
            "artists": [{"id": 3, "name": "Ar", "img1v1Url": "http://p1/a.jpg", "musicSize": 10, "albumSize": 2}],
            "artistCount": 1,
        }});
        let songs = netease_page(&body, "songs", 0);
        assert!(songs.has_more);
        assert_eq!(
            songs.items[0],
            ExploreItem::Song {
                id: "netease:1".into(),
                title: "S".into(),
                artist: "A / B".into(),
                album: "Al".into(),
                duration_ms: 1000,
                source: "netease".into(),
                cover_url: Some("https://p1.music.126.net/x.jpg".into()),
            }
        );
        let playlists = netease_page(&body, "playlists", 0);
        assert!(!playlists.has_more);
        assert!(
            matches!(&playlists.items[0], ExploreItem::Playlist { id, track_count: 5, .. } if id == "2")
        );
        let artists = netease_page(&body, "artists", 0);
        assert!(
            matches!(&artists.items[0], ExploreItem::Artist { subtitle, .. } if subtitle == "10|2")
        );
    }

    #[test]
    fn netease_page_maps_legacy_search_get_fallback_shape() {
        // #61 回退到 /weapi/search/get 时歌曲用 artists/album/duration，且专辑常无封面
        let body = serde_json::json!({"code": 200, "result": {
            "songs": [{"id": 7, "name": "S", "artists": [{"name": "A"}], "album": {"name": "Al", "picId": 1}, "duration": 2000}],
            "songCount": 1,
            "artists": [{"id": 8, "name": "Ar", "picUrl": "http://p1/a.jpg", "albumSize": 3}],
            "artistCount": 1,
        }});
        let songs = netease_page(&body, "songs", 0);
        assert!(!songs.has_more);
        assert_eq!(
            songs.items[0],
            ExploreItem::Song {
                id: "netease:7".into(),
                title: "S".into(),
                artist: "A".into(),
                album: "Al".into(),
                duration_ms: 2000,
                source: "netease".into(),
                cover_url: None,
            }
        );
        let artists = netease_page(&body, "artists", 0);
        assert!(
            matches!(&artists.items[0], ExploreItem::Artist { subtitle, cover_url: Some(_), .. } if subtitle == "0|3")
        );
    }

    fn netease_ids(page: &ExplorePage) -> Vec<String> {
        page.items
            .iter()
            .map(|item| match item {
                ExploreItem::Song { id, .. }
                | ExploreItem::Playlist { id, .. }
                | ExploreItem::Artist { id, .. } => id.clone(),
                ExploreItem::Notice { reason } => reason.clone(),
            })
            .collect()
    }

    #[test]
    fn netease_artist_results_without_an_artists_array_are_empty() {
        let page = netease_page(
            &serde_json::json!({"code": 200, "result": {"artistCount": 3}}),
            "artists",
            0,
        );
        assert!(page.items.is_empty());
        assert!(!page.has_more);
    }

    #[test]
    fn netease_results_without_a_positive_id_or_a_visible_name_are_dropped() {
        let invalid = serde_json::json!([
            {"id": 0, "name": "Zero"},
            {"id": -4, "name": "Negative"},
            {"id": 7, "name": "   "},
            {"id": 9},
            {"id": "8", "name": "Kept"},
        ]);
        let body = serde_json::json!({"result": {
            "artists": invalid, "playlists": invalid, "songs": invalid,
        }});
        assert_eq!(netease_ids(&netease_page(&body, "artists", 0)), ["8"]);
        assert_eq!(netease_ids(&netease_page(&body, "playlists", 0)), ["8"]);
        assert_eq!(netease_ids(&netease_page(&body, "songs", 0)), ["netease:8"]);
        // 丢弃的条目仍算已加载，分页偏移要按接口返回的条数推进
        let paged = serde_json::json!({"result": {"songs": invalid, "songCount": 6}});
        assert!(netease_page(&paged, "songs", 0).has_more);
    }

    #[test]
    fn netease_blank_pictures_fall_back_to_the_next_field_and_then_to_none() {
        let body = serde_json::json!({"result": {
            "artists": [
                {"id": 1, "name": "Fallback", "picUrl": "  ", "img1v1Url": "http://example.invalid/square.jpg", "musicSize": 3, "albumSize": 1},
                {"id": 2, "name": "No picture"},
            ],
            "playlists": [
                {"id": 3, "name": "Fallback", "coverImgUrl": "", "picUrl": "http://example.invalid/list.jpg"},
            ],
        }});
        let artists = netease_page(&body, "artists", 0);
        assert!(matches!(
            &artists.items[0],
            ExploreItem::Artist { cover_url: Some(url), subtitle, .. }
                if url == "https://example.invalid/square.jpg" && subtitle == "3|1"
        ));
        assert!(matches!(
            &artists.items[1],
            ExploreItem::Artist { cover_url: None, subtitle, .. } if subtitle.is_empty()
        ));
        assert!(matches!(
            &netease_page(&body, "playlists", 0).items[0],
            ExploreItem::Playlist { cover_url: Some(url), .. } if url == "https://example.invalid/list.jpg"
        ));
    }

    #[test]
    fn bilibili_clock_durations_and_highlights() {
        assert_eq!(parse_clock_duration_ms("3:45"), 225_000);
        assert_eq!(parse_clock_duration_ms("1:02:03"), 3_723_000);
        assert_eq!(
            strip_bili_highlight("<em class=\"keyword\">浴室</em> &amp; 现场"),
            "浴室 & 现场"
        );
    }

    fn bili_search_video(aid: u64, title: &str, author: &str) -> BiliSearchVideo {
        BiliSearchVideo {
            aid,
            bvid: format!("BV{aid}"),
            title: title.into(),
            author: author.into(),
            mid: 81,
            cover_url: None,
            duration_sec: 30,
        }
    }

    fn song_ids(page: &ExplorePage) -> Vec<&str> {
        page.items
            .iter()
            .map(|item| match item {
                ExploreItem::Song { id, .. } => id.as_str(),
                _ => panic!("expected song"),
            })
            .collect()
    }

    #[test]
    fn bilibili_songs_rank_matches_first_while_videos_keep_site_order() {
        let page = || BiliSearchPage {
            page: 2,
            num_pages: 3,
            items: vec![
                bili_search_video(10, "First", "Uploader"),
                bili_search_video(20, "Needle", "Uploader"),
                bili_search_video(30, "Other", "Needle Band"),
                bili_search_video(40, "Needles live", "Uploader"),
            ],
        };
        let songs = bili_video_page(page(), Some("needle"));
        assert_eq!(
            song_ids(&songs),
            [
                "bilibili:BV20",
                "bilibili:BV40",
                "bilibili:BV30",
                "bilibili:BV10"
            ],
            "标题完全命中 > 标题前缀 > 仅 UP 主命中 > 未命中保持原序"
        );
        assert!(songs.has_more);

        let videos = bili_video_page(page(), None);
        assert_eq!(
            song_ids(&videos),
            [
                "bilibili:BV10",
                "bilibili:BV20",
                "bilibili:BV30",
                "bilibili:BV40"
            ]
        );
        assert_eq!(
            videos.items[0],
            ExploreItem::Song {
                id: "bilibili:BV10".into(),
                title: "First".into(),
                artist: "Uploader".into(),
                album: String::new(),
                duration_ms: 30_000,
                source: "bilibili".into(),
                cover_url: None,
            },
            "整段视频不带分 P 标识，多 P 由播放时展开"
        );
    }

    #[test]
    fn bilibili_songs_without_any_match_keep_original_order() {
        let page = BiliSearchPage {
            page: 1,
            num_pages: 1,
            items: vec![
                bili_search_video(1, "Alpha", "A"),
                bili_search_video(2, "Beta", "B"),
            ],
        };
        let songs = bili_video_page(page, Some("zzz"));
        assert_eq!(song_ids(&songs), ["bilibili:BV1", "bilibili:BV2"]);
        assert!(!songs.has_more);
    }

    fn youtube_row(id: &str, title: &str, artist: &str) -> YtSearchResult {
        YtSearchResult {
            video_id: id.into(),
            title: title.into(),
            artist: artist.into(),
            album: "Album".into(),
            duration_ms: 1000,
            thumbnail_url: Some("https://lh3.googleusercontent.com/a=w60-h60".into()),
        }
    }

    fn youtube_cursor(token: &str) -> SearchCursor {
        SearchCursor {
            token: token.into(),
            locale: neri_platform::api::youtube::client::RequestLocale {
                hl: "en".into(),
                gl: "US".into(),
            },
            visited_tokens: vec![token.into()],
        }
    }

    #[test]
    fn youtube_songs_rank_matches_within_the_page_and_carry_the_cursor() {
        let page = SearchPage {
            items: vec![
                youtube_row("cover", "Other cover", "Fan"),
                youtube_row("exact", "Needle", "Singer"),
                youtube_row("artist", "Live set", "Needle Band"),
                youtube_row("prefix", "Needles live", "Singer"),
            ],
            next: Some(youtube_cursor("next")),
        };
        let songs = youtube_song_page("needle", page).unwrap();
        assert_eq!(
            song_ids(&songs),
            [
                "youtube:exact",
                "youtube:prefix",
                "youtube:artist",
                "youtube:cover"
            ]
        );
        assert!(songs.has_more);
        assert_eq!(
            SearchCursor::decode(songs.cursor.as_deref().unwrap()).unwrap(),
            youtube_cursor("next")
        );
        let ExploreItem::Song { cover_url, .. } = &songs.items[0] else {
            panic!("expected song");
        };
        assert_eq!(
            cover_url.as_deref(),
            Some("https://lh3.googleusercontent.com/a=w1200-h1200")
        );
    }

    #[test]
    fn youtube_last_page_has_no_cursor_and_unmatched_rows_keep_site_order() {
        let page = SearchPage {
            items: vec![
                youtube_row("a", "Alpha", "A"),
                youtube_row("b", "Beta", "B"),
            ],
            next: None,
        };
        let songs = youtube_song_page("zzz", page).unwrap();
        assert_eq!(song_ids(&songs), ["youtube:a", "youtube:b"]);
        assert!(!songs.has_more);
        assert_eq!(songs.cursor, None);
        let serialized = serde_json::to_value(&songs).unwrap();
        assert!(
            serialized.get("cursor").is_none(),
            "非 YouTube 与末页不带游标字段"
        );
    }

    #[test]
    fn youtube_album_and_playlist_results_open_as_playlists() {
        for (kind, expected) in [
            ("albums", Some(SearchCollectionKind::Album)),
            (
                "featured_playlists",
                Some(SearchCollectionKind::FeaturedPlaylist),
            ),
            (
                "community_playlists",
                Some(SearchCollectionKind::CommunityPlaylist),
            ),
            ("songs", None),
            ("creators", None),
        ] {
            assert_eq!(youtube_collection_kind(kind), expected, "{kind}");
        }
        let page = youtube_collection_page(SearchPage {
            items: vec![YtCollectionResult {
                browse_id: "MPREb_album".into(),
                title: "Album".into(),
                subtitle: "Album • Artist".into(),
                cover_url: None,
            }],
            next: None,
        })
        .unwrap();
        assert_eq!(
            page.items,
            [ExploreItem::Playlist {
                platform: "youtube".into(),
                id: "MPREb_album".into(),
                name: "Album".into(),
                cover_url: None,
                track_count: 0,
                subtitle: "Album • Artist".into(),
                collection_mid: None,
            }]
        );
        assert!(!page.has_more);
    }

    #[test]
    fn youtube_creator_pages_keep_their_cursor() {
        let page = youtube_creator_page(SearchPage {
            items: vec![YtCreatorResult {
                browse_id: "UCartist".into(),
                title: "Artist".into(),
                subtitle: "1M subscribers".into(),
                cover_url: None,
            }],
            next: Some(youtube_cursor("more")),
        })
        .unwrap();
        assert!(matches!(&page.items[0], ExploreItem::Artist { id, .. } if id == "UCartist"));
        assert!(page.has_more);
    }

    #[test]
    fn bilibili_creators_map_to_artist_rows_with_stats() {
        let page = BiliSearchPage {
            page: 1,
            num_pages: 2,
            items: vec![BiliSearchUploader {
                mid: 9876543210,
                name: "Mili".into(),
                face_url: Some("https://i0.hdslb.com/face.jpg".into()),
                sign: "sign".into(),
                fans: Some(123456),
                videos: None,
            }],
        };
        let mapped = bili_creator_page(page);
        assert!(mapped.has_more);
        assert_eq!(
            mapped.items,
            vec![ExploreItem::Artist {
                platform: "bilibili".into(),
                id: "9876543210".into(),
                name: "Mili".into(),
                cover_url: Some("https://i0.hdslb.com/face.jpg".into()),
                subtitle: "sign".into(),
                follower_count: Some(123456),
                video_count: None,
            }]
        );
        let json = serde_json::to_value(&mapped.items[0]).unwrap();
        assert_eq!(json["kind"], "artist");
        assert_eq!(json["follower_count"], 123456);
        assert!(json.get("video_count").is_none(), "缺失的统计不序列化");
        let netease = serde_json::to_value(
            netease_artist(&serde_json::json!({"id": 1, "name": "N"})).unwrap(),
        )
        .unwrap();
        assert!(netease.get("follower_count").is_none());
    }

    fn multipart_bili_video() -> BiliVideoInfo {
        serde_json::from_value(serde_json::json!({
            "bvid": "BV14Dn16tELC", "aid": 114, "title": "世界纯音乐100首", "owner": "UP",
            "cover": "http://i0.hdslb.com/cover.jpg", "cid": 1001, "duration": 600,
            "pages": [
                {"cid": 1001, "page": 1, "part": "第一首", "duration": 120},
                {"cid": 1002, "page": 2, "part": "第二首", "duration": 480}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn bilibili_share_first_page_keeps_its_identity_and_duration() {
        assert!(matches!(
            bili_video_explore_item(&multipart_bili_video(), Some(1), None),
            ExploreItem::Song { id, album, duration_ms: 120_000, .. }
                if id == "bilibili:114:1001" && album == "Bilibili|1001|BV14Dn16tELC"
        ));
    }

    #[test]
    fn bilibili_share_pages_have_distinct_ids() {
        let info = multipart_bili_video();
        let ExploreItem::Song { id: first_id, .. } = bili_video_explore_item(&info, Some(1), None)
        else {
            panic!("first page should resolve");
        };
        assert!(matches!(
            bili_video_explore_item(&info, Some(2), None),
            ExploreItem::Song { id, album, duration_ms: 480_000, .. }
                if id == "bilibili:114:1002" && id != first_id && album == "Bilibili|1002|BV14Dn16tELC"
        ));
    }

    #[test]
    fn bilibili_share_invalid_explicit_page_does_not_fall_back() {
        let info = multipart_bili_video();
        for page in [0, 3] {
            assert_eq!(
                bili_video_explore_item(&info, Some(page), None),
                notice("not_found")
            );
        }
    }

    #[test]
    fn bilibili_share_without_page_remains_a_parent_video() {
        assert!(matches!(
            bili_video_explore_item(&multipart_bili_video(), None, None),
            ExploreItem::Song { id, title, album, duration_ms: 600_000, .. }
                if id == "bilibili:BV14Dn16tELC" && title == "世界纯音乐100首" && album.is_empty()
        ));
    }

    #[test]
    fn bilibili_share_cid_wins_over_page_number() {
        assert!(matches!(
            bili_video_explore_item(&multipart_bili_video(), Some(1), Some(1002)),
            ExploreItem::Song { id, album, duration_ms: 480_000, .. }
                if id == "bilibili:114:1002" && album == "Bilibili|1002|BV14Dn16tELC"
        ));
    }

    #[test]
    fn bilibili_share_invalid_explicit_cid_does_not_fall_back() {
        let info = multipart_bili_video();
        for cid in [0, 1003] {
            assert_eq!(
                bili_video_explore_item(&info, Some(1), Some(cid)),
                notice("not_found")
            );
        }
    }
}
