//! 网易云歌曲百科（对齐 Android `NeteaseEncyclopediaParser`、`NeteaseSongEncyclopediaRepository`
//! 与 `SongEncyclopediaMemoryCache`）。
//!
//! 四个接口都能匿名访问；所有字段只取接口原文，没给就留空，不按歌名或歌手推断。

use std::future::Future;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use super::client::json_i64;
use super::errors::{non_blank, require_success};
use neri_common::error::AppResult;

const BASIC_BLOCK_CODE: &str = "SONG_PLAY_ABOUT_SONG_BASIC";
const CODE_OK: i64 = 200;
const ROLE_LYRICIST: &str = "作词";
const ROLE_COMPOSER: &str = "作曲";
const ROLE_ARRANGER: &str = "编曲";
const ROLE_PRODUCER: &str = "制作人";
const CACHE_TTL: Duration = Duration::from_secs(10 * 60);
const CACHE_MAX_ENTRIES: usize = 32;

/// 百科用到的匿名 GET；编排逻辑只依赖这个枚举，测试可以按请求注入响应
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncyclopediaRequest {
    Summary(u64),
    Creators(u64),
    SongDetail(u64),
    Artist(u64),
}

impl EncyclopediaRequest {
    pub fn path_and_query(self) -> (String, Vec<(&'static str, String)>) {
        match self {
            Self::Summary(id) => (
                "/api/song/play/about/block/page".into(),
                vec![("songId", id.to_string())],
            ),
            Self::Creators(id) => (
                "/api/song/creators".into(),
                vec![("songId", id.to_string())],
            ),
            Self::SongDetail(id) => ("/api/song/detail".into(), vec![("ids", format!("[{id}]"))]),
            Self::Artist(id) => (format!("/api/v1/artist/{id}"), Vec::new()),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EncyclopediaMusicInfo {
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    pub language: Option<String>,
    pub bpm: Option<u32>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EncyclopediaAward {
    pub title: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EncyclopediaCreditRole {
    pub role: String,
    pub names: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EncyclopediaCredits {
    pub lyricists: Vec<String>,
    pub composers: Vec<String>,
    pub arrangers: Vec<String>,
    pub producers: Vec<String>,
    /// 作词、作曲、编曲、制作人之外的角色（混音、录音、乐器等）
    pub other_roles: Vec<EncyclopediaCreditRole>,
}

/// 粉丝数没有可用的匿名来源，不提供这个字段
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EncyclopediaArtist {
    pub artist_id: u64,
    pub name: String,
    pub pic_url: Option<String>,
    pub brief_desc: Option<String>,
    pub album_size: Option<u32>,
    pub music_size: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct SongDetail {
    album_id: Option<u64>,
    album_name: Option<String>,
    album_pic_url: Option<String>,
    album_company: Option<String>,
    publish_time_ms: Option<u64>,
    artist_id: Option<u64>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SongEncyclopedia {
    pub song_id: u64,
    pub music_info: EncyclopediaMusicInfo,
    pub awards: Vec<EncyclopediaAward>,
    pub appearances: Vec<String>,
    pub credits: Option<EncyclopediaCredits>,
    pub album_id: Option<u64>,
    pub album_name: Option<String>,
    pub album_pic_url: Option<String>,
    pub album_company: Option<String>,
    pub publish_time_ms: Option<u64>,
    pub artist: Option<EncyclopediaArtist>,
}

/// 基础板块是主数据：请求或解析失败都要报错，让前端可以重试。
/// 歌曲不存在时接口同样返回 200，只是没有基础板块，此时返回 `Ok(None)` 表示「暂无资料」；
/// 歌曲详情、艺人与创作团队是加分项，单独失败只让对应字段留空
pub async fn load_song_encyclopedia<F, Fut>(
    song_id: u64,
    fetch: F,
) -> AppResult<Option<SongEncyclopedia>>
where
    F: Fn(EncyclopediaRequest) -> Fut,
    Fut: Future<Output = AppResult<Value>>,
{
    let summary = fetch(EncyclopediaRequest::Summary(song_id)).await?;
    let Some((music_info, awards, appearances)) = parse_summary(&summary)? else {
        return Ok(None);
    };
    let detail = optional(
        &fetch,
        EncyclopediaRequest::SongDetail(song_id),
        parse_song_detail,
    )
    .await
    .unwrap_or_default();
    let artist = match detail.artist_id {
        Some(id) => optional(&fetch, EncyclopediaRequest::Artist(id), parse_artist).await,
        None => None,
    };
    let credits = optional(&fetch, EncyclopediaRequest::Creators(song_id), |body| {
        build_credits(parse_credit_roles(body))
    })
    .await;
    Ok(Some(SongEncyclopedia {
        song_id,
        music_info,
        awards,
        appearances,
        credits,
        album_id: detail.album_id,
        album_name: detail.album_name,
        album_pic_url: detail.album_pic_url,
        album_company: detail.album_company,
        publish_time_ms: detail.publish_time_ms,
        artist,
    }))
}

/// 只取基础板块里的曲风、标签与速度；`Ok(None)` 表示平台没有收录这首歌
pub async fn load_music_info<F, Fut>(
    song_id: u64,
    fetch: F,
) -> AppResult<Option<EncyclopediaMusicInfo>>
where
    F: Fn(EncyclopediaRequest) -> Fut,
    Fut: Future<Output = AppResult<Value>>,
{
    let summary = fetch(EncyclopediaRequest::Summary(song_id)).await?;
    Ok(parse_summary(&summary)?.map(|(music_info, _, _)| music_info))
}

/// 只有明确返回空曲目列表时，才能把这次查询记为平台没有收录
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SongDuration {
    MissingSong,
    Unknown,
    Millis(u64),
}

pub async fn load_song_duration_ms<F, Fut>(song_id: u64, fetch: F) -> AppResult<SongDuration>
where
    F: Fn(EncyclopediaRequest) -> Fut,
    Fut: Future<Output = AppResult<Value>>,
{
    let detail = fetch(EncyclopediaRequest::SongDetail(song_id)).await?;
    require_success(&detail, "NetEase song detail")?;
    if detail["songs"].as_array().is_some_and(Vec::is_empty) {
        return Ok(SongDuration::MissingSong);
    }
    Ok(positive(&detail["songs"][0]["duration"])
        .map_or(SongDuration::Unknown, SongDuration::Millis))
}

async fn optional<F, Fut, T>(
    fetch: &F,
    request: EncyclopediaRequest,
    parse: impl FnOnce(&Value) -> Option<T>,
) -> Option<T>
where
    F: Fn(EncyclopediaRequest) -> Fut,
    Fut: Future<Output = AppResult<Value>>,
{
    match fetch(request).await {
        Ok(body) => parse(&body),
        Err(error) => {
            log::warn!(target: "netease", "encyclopedia {request:?} failed: {error}");
            None
        }
    }
}

type Summary = (EncyclopediaMusicInfo, Vec<EncyclopediaAward>, Vec<String>);

fn parse_summary(body: &Value) -> AppResult<Option<Summary>> {
    require_success(body, "NetEase encyclopedia")?;
    let basic = body["data"]["blocks"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|block| non_blank(&block["code"]).as_deref() == Some(BASIC_BLOCK_CODE));
    let Some(creatives) = basic.and_then(|block| block["creatives"].as_array()) else {
        return Ok(None);
    };
    let of_type = |kind: &'static str| {
        creatives
            .iter()
            .filter(move |creative| non_blank(&creative["creativeType"]).as_deref() == Some(kind))
    };
    let titles =
        |kind: &'static str| -> Vec<String> { of_type(kind).flat_map(resource_titles).collect() };
    let first_text = |kind: &'static str| of_type(kind).next().and_then(first_text_link);
    let music_info = EncyclopediaMusicInfo {
        genres: titles("songTag"),
        tags: titles("songBizTag"),
        language: first_text("language"),
        bpm: first_text("bpm")
            .and_then(|text| text.parse::<u32>().ok())
            .filter(|bpm| *bpm > 0),
    };
    let awards = of_type("songAward").flat_map(award_entries).collect();
    Ok(Some((music_info, awards, titles("entertainment"))))
}

fn resources(creative: &Value) -> impl Iterator<Item = &Value> {
    creative["resources"].as_array().into_iter().flatten()
}

fn resource_titles(creative: &Value) -> Vec<String> {
    resources(creative)
        .filter_map(|resource| non_blank(&resource["uiElement"]["mainTitle"]["title"]))
        .collect()
}

fn award_entries(creative: &Value) -> Vec<EncyclopediaAward> {
    resources(creative)
        .filter_map(|resource| {
            let element = &resource["uiElement"];
            let title = non_blank(&element["mainTitle"]["title"])?;
            let detail = element["subTitles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|subtitle| non_blank(&subtitle["title"]))
                .collect::<Vec<_>>()
                .join(" ");
            Some(EncyclopediaAward {
                title,
                detail: (!detail.is_empty()).then_some(detail),
            })
        })
        .collect()
}

fn first_text_link(creative: &Value) -> Option<String> {
    creative["uiElement"]["textLinks"]
        .as_array()?
        .iter()
        .find_map(|link| non_blank(&link["text"]))
}

/// 没有角色数据时 songCreatorsRoleVos 为 null，按「没有创作团队」处理
fn parse_credit_roles(body: &Value) -> Vec<EncyclopediaCreditRole> {
    if json_i64(&body["code"]) != Some(CODE_OK) {
        return Vec::new();
    }
    body["data"]["songCreatorsRoleVos"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|role| {
            let name = non_blank(&role["roleName"])?;
            let names: Vec<_> = role["creatorMetaVOS"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|creator| non_blank(&creator["artistName"]))
                .collect();
            (!names.is_empty()).then_some(EncyclopediaCreditRole { role: name, names })
        })
        .collect()
}

fn build_credits(roles: Vec<EncyclopediaCreditRole>) -> Option<EncyclopediaCredits> {
    if roles.is_empty() {
        return None;
    }
    let mut credits = EncyclopediaCredits::default();
    for role in roles {
        let slot = match role.role.as_str() {
            ROLE_LYRICIST => &mut credits.lyricists,
            ROLE_COMPOSER => &mut credits.composers,
            ROLE_ARRANGER => &mut credits.arrangers,
            ROLE_PRODUCER => &mut credits.producers,
            _ => {
                credits.other_roles.push(role);
                continue;
            }
        };
        // 同名角色只认第一组，与 Android namesOf 一致
        if slot.is_empty() {
            *slot = role.names;
        }
    }
    Some(credits)
}

/// 只取第一首歌；code 不是 200 或没有歌曲时返回 None，专辑与发行信息全部留空
fn parse_song_detail(body: &Value) -> Option<SongDetail> {
    if json_i64(&body["code"]) != Some(CODE_OK) {
        return None;
    }
    let song = body["songs"].as_array()?.first()?;
    non_blank(&song["name"])?;
    let album = &song["album"];
    Some(SongDetail {
        album_id: positive(&album["id"]),
        album_name: non_blank(&album["name"]),
        album_pic_url: non_blank(&album["picUrl"]),
        album_company: non_blank(&album["company"]),
        publish_time_ms: positive(&song["publishTime"]),
        // 主歌手 id 为 0 表示没有有效艺人，不再请求艺人资料
        artist_id: song["artists"]
            .as_array()
            .and_then(|artists| artists.first())
            .and_then(|artist| positive(&artist["id"])),
    })
}

/// 艺人不存在时接口返回 404 且没有 artist 字段
fn parse_artist(body: &Value) -> Option<EncyclopediaArtist> {
    if json_i64(&body["code"]) != Some(CODE_OK) {
        return None;
    }
    let artist = &body["artist"];
    Some(EncyclopediaArtist {
        artist_id: positive(&artist["id"])?,
        name: non_blank(&artist["name"])?,
        pic_url: non_blank(&artist["picUrl"]),
        brief_desc: non_blank(&artist["briefDesc"]),
        album_size: count(&artist["albumSize"]),
        music_size: count(&artist["musicSize"]),
    })
}

fn positive(value: &Value) -> Option<u64> {
    json_i64(value).filter(|id| *id > 0).map(|id| id as u64)
}

/// 0 是合法值（艺人可能确实没有专辑），只丢掉缺失和负数
fn count(value: &Value) -> Option<u32> {
    json_i64(value).and_then(|count| u32::try_from(count).ok())
}

/// 进程内共享的百科缓存：十分钟 TTL、最多 32 首，反复打开百科页时不重复请求。
/// 只缓存成功结果，「暂无资料」和失败下次仍会重新请求
#[derive(Debug, Default)]
pub struct EncyclopediaCache {
    entries: Vec<(Instant, SongEncyclopedia)>,
}

impl EncyclopediaCache {
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn get(&mut self, song_id: u64, now: Instant) -> Option<SongEncyclopedia> {
        let index = self
            .entries
            .iter()
            .position(|(_, data)| data.song_id == song_id)?;
        let (saved_at, data) = self.entries.remove(index);
        if now.saturating_duration_since(saved_at) > CACHE_TTL {
            return None;
        }
        self.entries.push((saved_at, data.clone()));
        Some(data)
    }

    pub fn put(&mut self, data: SongEncyclopedia, now: Instant) {
        self.entries
            .retain(|(_, cached)| cached.song_id != data.song_id);
        self.entries.push((now, data));
        if self.entries.len() > CACHE_MAX_ENTRIES {
            self.entries.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neri_common::error::AppError;
    use serde_json::json;
    use std::cell::RefCell;

    fn basic_block() -> Value {
        json!({"code":200,"data":{"blocks":[
            {"code":"SONG_PLAY_ABOUT_MUSIC_MEMORY"},
            {"code":"SONG_PLAY_ABOUT_SONG_BASIC","creatives":[
                {"creativeType":"songTag","resources":[{"uiElement":{"mainTitle":{"title":"流行-华语流行"}}}]},
                {"creativeType":"songBizTag","resources":[
                    {"uiElement":{"mainTitle":{"title":"思念"}}},
                    {"uiElement":{"mainTitle":{"title":"浪漫"}}}
                ]},
                {"creativeType":"language","uiElement":{"textLinks":[{"text":"国语"}]}},
                {"creativeType":"bpm","uiElement":{"textLinks":[{"text":"61"}]}},
                {"creativeType":"songAward","resources":[
                    {"uiElement":{"mainTitle":{"title":"第2届网易云音乐原创盛典"},
                        "subTitles":[{"title":"获"},{"title":"年度十大歌曲"}]}}
                ]},
                {"creativeType":"entertainment","resources":[
                    {"uiElement":{"mainTitle":{"title":"综艺《舞蹈风暴 第一季》插曲"}}}
                ]}
            ]}
        ]}})
    }

    fn creators() -> Value {
        json!({"code":200,"data":{"songCreatorsRoleVos":[
            {"roleName":"作词","creatorMetaVOS":[{"artistName":"米果"}]},
            {"roleName":"作曲","creatorMetaVOS":[{"artistName":"Terence Teo"}]},
            {"roleName":"混音","creatorMetaVOS":[{"artistName":"周天澈"}]}
        ]}})
    }

    fn song_detail() -> Value {
        json!({"code":200,"songs":[{
            "id":186016,"name":"起风了","duration":325000,"publishTime":1530547200000_i64,
            "artists":[{"id":12138269,"name":"买辣椒也用券"}],
            "album":{"id":7255,"name":"起风了","picUrl":"http://p1.music.126.net/cover.jpg","company":"哇唧唧哇"}
        }]})
    }

    fn artist() -> Value {
        json!({"code":200,"artist":{
            "id":12138269,"name":"买辣椒也用券","picUrl":"https://p1.music.126.net/avatar.jpg",
            "briefDesc":"唱作音乐人。","albumSize":10,"musicSize":50,"fansCount":999999
        }})
    }

    struct FakeApi {
        responses: Box<dyn Fn(EncyclopediaRequest) -> AppResult<Value>>,
        calls: RefCell<Vec<EncyclopediaRequest>>,
    }

    impl FakeApi {
        fn new(responses: impl Fn(EncyclopediaRequest) -> AppResult<Value> + 'static) -> Self {
            Self {
                responses: Box::new(responses),
                calls: RefCell::new(Vec::new()),
            }
        }

        async fn load(&self, song_id: u64) -> AppResult<Option<SongEncyclopedia>> {
            load_song_encyclopedia(song_id, |request| self.fetch(request)).await
        }

        async fn fetch(&self, request: EncyclopediaRequest) -> AppResult<Value> {
            self.calls.borrow_mut().push(request);
            (self.responses)(request)
        }
    }

    fn unavailable() -> AppResult<Value> {
        Err(AppError::Api("unavailable".into()))
    }

    #[test]
    fn requests_use_the_anonymous_android_endpoints() {
        assert_eq!(
            EncyclopediaRequest::Summary(5).path_and_query(),
            (
                "/api/song/play/about/block/page".into(),
                vec![("songId", "5".into())]
            )
        );
        assert_eq!(
            EncyclopediaRequest::Creators(5).path_and_query(),
            ("/api/song/creators".into(), vec![("songId", "5".into())])
        );
        assert_eq!(
            EncyclopediaRequest::SongDetail(5).path_and_query(),
            ("/api/song/detail".into(), vec![("ids", "[5]".into())])
        );
        assert_eq!(
            EncyclopediaRequest::Artist(9).path_and_query(),
            ("/api/v1/artist/9".into(), Vec::new())
        );
    }

    #[test]
    fn basic_block_parses_genres_tags_language_bpm_awards_and_appearances() {
        let (music, awards, appearances) = parse_summary(&basic_block()).unwrap().unwrap();
        assert_eq!(music.genres, ["流行-华语流行"]);
        assert_eq!(music.tags, ["思念", "浪漫"]);
        assert_eq!(music.language.as_deref(), Some("国语"));
        assert_eq!(music.bpm, Some(61));
        assert_eq!(
            awards,
            [EncyclopediaAward {
                title: "第2届网易云音乐原创盛典".into(),
                detail: Some("获 年度十大歌曲".into()),
            }]
        );
        assert_eq!(appearances, ["综艺《舞蹈风暴 第一季》插曲"]);
    }

    #[test]
    fn missing_basic_block_or_data_means_no_encyclopedia_content() {
        let related_only =
            json!({"code":200,"data":{"blocks":[{"code":"SONG_PLAY_ABOUT_RELATED_PLAYLIST"}]}});
        assert_eq!(parse_summary(&related_only).unwrap(), None);
        assert_eq!(parse_summary(&json!({"code":200})).unwrap(), None);
    }

    #[test]
    fn business_errors_are_failures_instead_of_empty_data() {
        assert!(parse_summary(&json!({"code":500,"message":"busy","data":null})).is_err());
        assert!(parse_summary(&json!({})).is_err());
    }

    #[test]
    fn blank_and_non_positive_values_are_dropped_instead_of_invented() {
        let body = json!({"code":200,"data":{"blocks":[{"code":"SONG_PLAY_ABOUT_SONG_BASIC","creatives":[
            {"creativeType":"songTag","resources":[{"uiElement":{"mainTitle":{"title":"  "}}}]},
            {"creativeType":"language","uiElement":{"textLinks":[{"text":""}]}},
            {"creativeType":"bpm","uiElement":{"textLinks":[{"text":"0"}]}},
            {"creativeType":"songAward","resources":[{"uiElement":{"mainTitle":{"title":"奖"}}}]}
        ]}]}});
        let (music, awards, _) = parse_summary(&body).unwrap().unwrap();
        assert!(music.genres.is_empty());
        assert_eq!(music.language, None);
        assert_eq!(music.bpm, None);
        assert_eq!(awards[0].detail, None);
    }

    #[test]
    fn credits_keep_every_named_role_and_sort_the_standard_ones() {
        let roles = parse_credit_roles(&json!({"code":200,"data":{"songCreatorsRoleVos":[
            {"roleName":"作词","creatorMetaVOS":[{"artistName":"米果"}]},
            {"roleName":"编曲","creatorMetaVOS":[{"artistName":"  "},{"artistName":"Terence Teo"}]},
            {"roleName":"","creatorMetaVOS":[{"artistName":"ignored"}]},
            {"roleName":"混音","creatorMetaVOS":[{"artistName":"周天澈"}]},
            {"roleName":"制作人","creatorMetaVOS":[]}
        ]}}));
        let pairs: Vec<_> = roles
            .iter()
            .map(|role| (role.role.as_str(), role.names.clone()))
            .collect();
        assert_eq!(
            pairs,
            [
                ("作词", vec!["米果".to_string()]),
                ("编曲", vec!["Terence Teo".to_string()]),
                ("混音", vec!["周天澈".to_string()]),
            ]
        );
        let credits = build_credits(roles).unwrap();
        assert_eq!(credits.lyricists, ["米果"]);
        assert_eq!(credits.arrangers, ["Terence Teo"]);
        assert!(credits.composers.is_empty() && credits.producers.is_empty());
        assert_eq!(credits.other_roles.len(), 1);
        assert_eq!(build_credits(Vec::new()), None);
    }

    #[test]
    fn unusable_credit_responses_fall_back_to_no_roles() {
        for body in [
            json!({"code":400,"data":null}),
            json!({"code":200,"data":{}}),
            json!({"code":200,"data":{"songCreatorsRoleVos":[]}}),
        ] {
            assert!(parse_credit_roles(&body).is_empty());
        }
    }

    #[test]
    fn song_detail_reads_album_company_publish_time_and_primary_artist() {
        let detail = parse_song_detail(&song_detail()).unwrap();
        assert_eq!(
            detail,
            SongDetail {
                album_id: Some(7255),
                album_name: Some("起风了".into()),
                album_pic_url: Some("http://p1.music.126.net/cover.jpg".into()),
                album_company: Some("哇唧唧哇".into()),
                publish_time_ms: Some(1530547200000),
                artist_id: Some(12138269),
            }
        );
    }

    #[test]
    fn song_detail_treats_missing_zero_and_negative_values_as_unknown() {
        let zeroes = json!({"code":200,"songs":[{"name":"零值","artists":[{"id":0,"name":"无名"}],
            "album":{"id":0,"name":"","company":"  ","picUrl":""},"publishTime":0,"duration":-1}]});
        assert_eq!(parse_song_detail(&zeroes).unwrap(), SongDetail::default());
        let without_album =
            json!({"code":200,"songs":[{"name":"单曲","artists":[{"id":9,"name":"某人"}]}]});
        let detail = parse_song_detail(&without_album).unwrap();
        assert_eq!((detail.album_id, detail.artist_id), (None, Some(9)));
        for body in [
            json!({"code":404,"songs":[]}),
            json!({"code":200,"songs":[]}),
            json!({"code":200}),
            json!({"code":200,"songs":[{"name":" "}]}),
        ] {
            assert_eq!(parse_song_detail(&body), None);
        }
    }

    #[test]
    fn artist_info_reads_profile_but_never_a_fans_count() {
        let parsed = parse_artist(&artist()).unwrap();
        assert_eq!(
            parsed,
            EncyclopediaArtist {
                artist_id: 12138269,
                name: "买辣椒也用券".into(),
                pic_url: Some("https://p1.music.126.net/avatar.jpg".into()),
                brief_desc: Some("唱作音乐人。".into()),
                album_size: Some(10),
                music_size: Some(50),
            }
        );
        assert!(!serde_json::to_string(&parsed).unwrap().contains("fans"));
        let empty =
            json!({"code":200,"artist":{"id":1,"name":"新人","albumSize":0,"musicSize":-1}});
        let parsed = parse_artist(&empty).unwrap();
        assert_eq!((parsed.album_size, parsed.music_size), (Some(0), None));
        for body in [
            json!({"code":404}),
            json!({"code":200}),
            json!({"code":200,"artist":{"name":"没id"}}),
            json!({"code":200,"artist":{"id":1,"name":"  "}}),
        ] {
            assert_eq!(parse_artist(&body), None);
        }
    }

    #[tokio::test]
    async fn success_combines_summary_detail_artist_and_credits() {
        let api = FakeApi::new(|request| match request {
            EncyclopediaRequest::Summary(_) => Ok(basic_block()),
            EncyclopediaRequest::SongDetail(_) => Ok(song_detail()),
            EncyclopediaRequest::Artist(_) => Ok(artist()),
            EncyclopediaRequest::Creators(_) => Ok(creators()),
        });

        let data = api.load(1330348068).await.unwrap().unwrap();

        assert_eq!(
            *api.calls.borrow(),
            [
                EncyclopediaRequest::Summary(1330348068),
                EncyclopediaRequest::SongDetail(1330348068),
                EncyclopediaRequest::Artist(12138269),
                EncyclopediaRequest::Creators(1330348068),
            ]
        );
        assert_eq!(data.song_id, 1330348068);
        assert_eq!(data.music_info.bpm, Some(61));
        assert_eq!(data.album_name.as_deref(), Some("起风了"));
        assert_eq!(data.album_company.as_deref(), Some("哇唧唧哇"));
        assert_eq!(data.publish_time_ms, Some(1530547200000));
        assert_eq!(data.artist.unwrap().album_size, Some(10));
        let credits = data.credits.unwrap();
        assert_eq!(credits.lyricists, ["米果"]);
        assert_eq!(credits.composers, ["Terence Teo"]);
        assert_eq!(credits.other_roles[0].role, "混音");
    }

    #[tokio::test]
    async fn missing_basic_block_is_not_available_and_skips_the_extra_requests() {
        let api = FakeApi::new(|request| match request {
            EncyclopediaRequest::Summary(_) => Ok(json!({"code":200,"data":{"blocks":[]}})),
            _ => panic!("no extra request for a song without encyclopedia content"),
        });
        assert_eq!(api.load(77).await.unwrap(), None);
        assert_eq!(*api.calls.borrow(), [EncyclopediaRequest::Summary(77)]);
    }

    #[tokio::test]
    async fn music_info_and_duration_take_one_request_each() {
        let api = FakeApi::new(|request| match request {
            EncyclopediaRequest::Summary(_) => Ok(basic_block()),
            EncyclopediaRequest::SongDetail(_) => Ok(song_detail()),
            _ => panic!("mood lookup needs no other request"),
        });
        let info = load_music_info(5, |request| api.fetch(request))
            .await
            .unwrap()
            .unwrap();
        assert_eq!((info.bpm, info.genres.len()), (Some(61), 1));
        let duration = load_song_duration_ms(5, |request| api.fetch(request)).await;
        assert_eq!(duration.unwrap(), SongDuration::Millis(325_000));
        assert_eq!(api.calls.borrow().len(), 2);

        let busy = FakeApi::new(|_| Ok(json!({"code":500})));
        assert!(load_music_info(5, |request| busy.fetch(request))
            .await
            .is_err());
        assert!(load_song_duration_ms(5, |request| busy.fetch(request))
            .await
            .is_err());
        let missing = FakeApi::new(|_| Ok(json!({"code":200,"songs":[]})));
        let duration = load_song_duration_ms(5, |request| missing.fetch(request)).await;
        assert_eq!(duration.unwrap(), SongDuration::MissingSong);
        for body in [
            json!({"code":200}),
            json!({"code":200,"songs":[{}]}),
            json!({"code":200,"songs":[{"duration":0}]}),
        ] {
            let duration = load_song_duration_ms(5, |_| std::future::ready(Ok(body.clone()))).await;
            assert_eq!(duration.unwrap(), SongDuration::Unknown);
        }
    }

    #[tokio::test]
    async fn summary_failures_are_errors_so_the_page_can_retry() {
        let network = FakeApi::new(|_| unavailable());
        assert!(network.load(88).await.is_err());
        let busy = FakeApi::new(|_| Ok(json!({"code":500,"message":"busy"})));
        assert!(busy.load(88).await.is_err());
        assert_eq!(*busy.calls.borrow(), [EncyclopediaRequest::Summary(88)]);
    }

    #[tokio::test]
    async fn failing_extras_only_leave_their_own_fields_empty() {
        let api = FakeApi::new(|request| match request {
            EncyclopediaRequest::Summary(_) => Ok(basic_block()),
            _ => unavailable(),
        });

        let data = api.load(5).await.unwrap().unwrap();

        assert_eq!(data.music_info.genres, ["流行-华语流行"]);
        assert_eq!(
            (data.album_id, data.album_company, data.publish_time_ms),
            (None, None, None)
        );
        assert_eq!(data.artist, None);
        assert_eq!(data.credits, None);
        // 没有有效主歌手 id 时不请求艺人资料
        assert_eq!(
            *api.calls.borrow(),
            [
                EncyclopediaRequest::Summary(5),
                EncyclopediaRequest::SongDetail(5),
                EncyclopediaRequest::Creators(5),
            ]
        );
    }

    fn sample(song_id: u64) -> SongEncyclopedia {
        SongEncyclopedia {
            song_id,
            music_info: EncyclopediaMusicInfo::default(),
            awards: Vec::new(),
            appearances: Vec::new(),
            credits: None,
            album_id: None,
            album_name: None,
            album_pic_url: None,
            album_company: None,
            publish_time_ms: None,
            artist: None,
        }
    }

    #[test]
    fn cache_hits_until_the_ttl_boundary_and_is_keyed_by_song() {
        let start = Instant::now();
        let mut cache = EncyclopediaCache::new();
        cache.put(sample(5), start);

        assert_eq!(cache.get(6, start), None);
        assert_eq!(cache.get(5, start + CACHE_TTL), Some(sample(5)));
        assert_eq!(
            cache.get(5, start + CACHE_TTL + Duration::from_millis(1)),
            None
        );
        assert_eq!(cache.get(5, start), None, "expired entries are dropped");
    }

    #[test]
    fn cache_evicts_the_least_recently_used_song() {
        let now = Instant::now();
        let mut cache = EncyclopediaCache::new();
        for song_id in 1..=CACHE_MAX_ENTRIES as u64 {
            cache.put(sample(song_id), now);
        }
        assert!(cache.get(1, now).is_some());
        cache.put(sample(100), now);

        assert!(cache.get(1, now).is_some(), "recently read entry survives");
        assert_eq!(cache.get(2, now), None);
        assert!(cache.get(100, now).is_some());
        cache.put(sample(100), now);
        assert_eq!(cache.entries.len(), CACHE_MAX_ENTRIES);
    }
}
