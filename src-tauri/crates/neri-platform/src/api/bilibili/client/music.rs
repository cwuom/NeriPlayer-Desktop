//! 首页 B 站音乐：版权音乐榜与音乐分区热门（对齐 Android BiliClient 音乐接口与 BiliMusicHomeRepository）

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::OnceLock;

use serde::Serialize;
use serde_json::Value;

use super::{json_u64, BiliClient, BiliFavoriteVideo, BiliVideoInfo};
use crate::api::bilibili::search::{aid_to_bvid, normalize_cover_url};
use neri_common::error::{AppError, AppResult};

const MUSIC_RANK_PERIOD_URL: &str =
    "https://api.bilibili.com/x/copyright-music-publicity/toplist/all_period";
const MUSIC_RANK_SONGS_URL: &str =
    "https://api.bilibili.com/x/copyright-music-publicity/toplist/music_list";
/// Web 端 ranking/v2 的音乐分区榜已停止更新，只能用移动端分区榜，它的 data 直接是数组
const MUSIC_HOT_RANK_URL: &str = "https://app.bilibili.com/x/v2/rank/region";
const MUSIC_ZONE_RID: u32 = 3;
const MUSIC_HOT_RANK_PAGE_SIZE: u32 = 100;
/// 官方 MV 补全要逐条请求 view：每批并发 4 条，避免一次打出几十个请求触发风控
const MV_ENRICH_PARALLELISM: usize = 4;

/// 榜单类型对应接口的 list_type：1 热门榜，2 原创榜
const MUSIC_RANK_LIST_TYPES: [u32; 2] = [1, 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BiliMusicRankPeriod {
    pub id: u64,
    pub period_number: u64,
    pub publish_time_sec: u64,
}

/// 最新一期榜单，videos 是按名次排列的可播放视频
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BiliMusicRank {
    pub period: BiliMusicRankPeriod,
    pub videos: Vec<BiliFavoriteVideo>,
}

/// 版权音乐榜曲目本身不带音频：播放优先用官方 MV（mv_*），缺失时回退榜单授权投稿（creation_*）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct BiliMusicRankSong {
    title: String,
    album: String,
    creation_aid: u64,
    creation_bvid: String,
    creation_cover: String,
    creation_duration_sec: u64,
    uploader: String,
    uploader_mid: u64,
    mv_aid: u64,
    mv_bvid: String,
    mv_duration_sec: u64,
    mv_uploader: String,
    mv_uploader_mid: u64,
    mv_cover: String,
}

impl BiliMusicRankSong {
    fn has_official_mv(&self) -> bool {
        self.mv_aid > 0 && !self.mv_bvid.is_empty()
    }

    /// 榜单只给 MV 的 bvid（有时带 aid），时长、账号和封面都要按 bvid 补全，不能借用授权投稿的
    fn needs_mv_enrichment(&self) -> bool {
        !self.mv_bvid.is_empty()
            && (self.mv_aid == 0
                || self.mv_duration_sec == 0
                || self.mv_uploader.is_empty()
                || self.mv_cover.is_empty()
                || self.mv_uploader_mid == 0)
    }

    /// 上传者、封面和时长都取实际播放的那支视频，避免「原唱名 + 别人视频」的错配
    fn playable_video(&self) -> Option<BiliFavoriteVideo> {
        let title = if self.title.is_empty() {
            self.album.clone()
        } else {
            self.title.clone()
        };
        if self.has_official_mv() {
            return Some(BiliFavoriteVideo {
                aid: self.mv_aid,
                bvid: self.mv_bvid.clone(),
                title,
                uploader: non_empty_or(&self.mv_uploader, &self.uploader),
                uploader_mid: self.mv_uploader_mid,
                cover: non_empty_or(&self.mv_cover, &self.creation_cover),
                duration_sec: if self.mv_duration_sec > 0 {
                    self.mv_duration_sec
                } else {
                    self.creation_duration_sec
                },
            });
        }
        (self.creation_aid > 0 && !self.creation_bvid.is_empty()).then(|| BiliFavoriteVideo {
            aid: self.creation_aid,
            bvid: self.creation_bvid.clone(),
            title,
            uploader: self.uploader.clone(),
            uploader_mid: self.uploader_mid,
            cover: self.creation_cover.clone(),
            duration_sec: self.creation_duration_sec,
        })
    }
}

impl BiliClient {
    /// 最新一期的版权音乐榜：期数不写死，按发布时间和期数 ID 取最新，再补全官方 MV
    pub async fn get_latest_music_rank(&self, list_type: u32) -> AppResult<BiliMusicRank> {
        if !MUSIC_RANK_LIST_TYPES.contains(&list_type) {
            return Err(AppError::Api(format!(
                "Unknown Bilibili music rank type: {list_type}"
            )));
        }
        let params = BTreeMap::from([("list_type".to_string(), list_type.to_string())]);
        let periods =
            parse_music_rank_periods(&self.api_get(MUSIC_RANK_PERIOD_URL, &params).await?["data"]);
        let period = latest_music_rank_period(&periods).ok_or_else(|| {
            AppError::Api(format!(
                "Bilibili music rank has no period, listType={list_type}"
            ))
        })?;
        let params = BTreeMap::from([("list_id".to_string(), period.id.to_string())]);
        let songs =
            parse_music_rank_songs(&self.api_get(MUSIC_RANK_SONGS_URL, &params).await?["data"]);
        let songs =
            resolve_official_mv_ids(
                songs,
                |bvid| async move { self.get_video_info(&bvid).await },
            )
            .await;
        Ok(BiliMusicRank {
            period,
            videos: songs
                .iter()
                .filter_map(BiliMusicRankSong::playable_video)
                .collect(),
        })
    }

    /// 音乐分区（rid=3）热门视频榜
    pub async fn get_music_hot_rank_videos(&self) -> AppResult<Vec<BiliFavoriteVideo>> {
        let params = BTreeMap::from([
            ("rid".to_string(), MUSIC_ZONE_RID.to_string()),
            ("type".to_string(), "all".to_string()),
            ("pn".to_string(), "1".to_string()),
            ("ps".to_string(), MUSIC_HOT_RANK_PAGE_SIZE.to_string()),
        ]);
        let body = self.api_get(MUSIC_HOT_RANK_URL, &params).await?;
        Ok(parse_music_hot_videos(&body["data"]))
    }
}

fn latest_music_rank_period(periods: &[BiliMusicRankPeriod]) -> Option<BiliMusicRankPeriod> {
    periods
        .iter()
        .max_by_key(|period| (period.publish_time_sec, period.id))
        .copied()
}

/// data.list 是「年份 → 期数数组」
fn parse_music_rank_periods(data: &Value) -> Vec<BiliMusicRankPeriod> {
    data["list"]
        .as_object()
        .into_iter()
        .flat_map(|years| years.values())
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|item| {
            let id = json_u64(&item["ID"]).filter(|id| *id > 0)?;
            Some(BiliMusicRankPeriod {
                id,
                period_number: json_u64(&item["priod"]).unwrap_or(0),
                publish_time_sec: json_u64(&item["publish_time"]).unwrap_or(0),
            })
        })
        .collect()
}

fn parse_music_rank_songs(data: &Value) -> Vec<BiliMusicRankSong> {
    data["list"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item.is_object())
        .map(|item| {
            let title = strip_html(text(&item["music_title"]));
            BiliMusicRankSong {
                title: if title.is_empty() {
                    strip_html(text(&item["creation_title"]))
                } else {
                    title
                },
                album: strip_html(text(&item["album"])),
                creation_aid: json_u64(&item["creation_aid"]).unwrap_or(0),
                creation_bvid: text(&item["creation_bvid"]).trim().to_string(),
                creation_cover: cover(text(&item["creation_cover"])),
                creation_duration_sec: json_u64(&item["creation_duration"]).unwrap_or(0),
                uploader: strip_html(text(&item["creation_nickname"])),
                uploader_mid: json_u64(&item["creation_up"]).unwrap_or(0),
                mv_aid: json_u64(&item["mv_aid"]).unwrap_or(0),
                mv_bvid: text(&item["mv_bvid"]).trim().to_string(),
                ..BiliMusicRankSong::default()
            }
        })
        .collect()
}

/// 移动端分区榜只给 avid（param），bvid 在本地换算；UP 主和统计是平铺字段
fn parse_music_hot_videos(data: &Value) -> Vec<BiliFavoriteVideo> {
    data.as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let aid = json_u64(&item["param"]).filter(|aid| *aid > 0)?;
            Some(BiliFavoriteVideo {
                aid,
                bvid: aid_to_bvid(aid),
                title: strip_html(text(&item["title"])),
                uploader: strip_html(text(&item["name"])),
                uploader_mid: json_u64(&item["mid"]).unwrap_or(0),
                cover: cover(text(&item["cover"])),
                duration_sec: json_u64(&item["duration"]).unwrap_or(0),
            })
        })
        .collect()
}

/// 按 4 条一批补全官方 MV；某一批要补的全失败（多半是风控或超时）就停下，
/// 剩下的原样返回，让榜单先回退到授权投稿显示出来
async fn resolve_official_mv_ids<F, Fut>(
    songs: Vec<BiliMusicRankSong>,
    load_video: F,
) -> Vec<BiliMusicRankSong>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = AppResult<BiliVideoInfo>>,
{
    if !songs.iter().any(BiliMusicRankSong::needs_mv_enrichment) {
        return songs;
    }
    let mut resolved = Vec::with_capacity(songs.len());
    for (index, chunk) in songs.chunks(MV_ENRICH_PARALLELISM).enumerate() {
        let outcomes = futures_util::future::join_all(
            chunk
                .iter()
                .map(|song| enrich_official_mv(song, &load_video)),
        )
        .await;
        let attempted = chunk
            .iter()
            .filter(|song| song.needs_mv_enrichment())
            .count();
        let enriched = outcomes.iter().filter(|outcome| outcome.is_some()).count();
        resolved.extend(
            chunk
                .iter()
                .zip(outcomes)
                .map(|(song, outcome)| outcome.unwrap_or_else(|| song.clone())),
        );
        if attempted > 0 && enriched == 0 {
            resolved.extend_from_slice(
                &songs[((index + 1) * MV_ENRICH_PARALLELISM).min(songs.len())..],
            );
            break;
        }
    }
    resolved
}

/// 只返回成功取到的 MV 数据，批次是否停发只看请求成败；单个字段缺失不算失败
async fn enrich_official_mv<F, Fut>(
    song: &BiliMusicRankSong,
    load_video: &F,
) -> Option<BiliMusicRankSong>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = AppResult<BiliVideoInfo>>,
{
    if !song.needs_mv_enrichment() {
        return None;
    }
    let info = load_video(song.mv_bvid.clone()).await.ok()?;
    (info.aid > 0).then(|| BiliMusicRankSong {
        mv_aid: info.aid,
        mv_duration_sec: info.duration,
        mv_uploader: info.owner,
        mv_uploader_mid: info.owner_mid,
        mv_cover: cover(&info.cover),
        ..song.clone()
    })
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn cover(url: &str) -> String {
    normalize_cover_url(url).unwrap_or_default()
}

fn non_empty_or(value: &str, fallback: &str) -> String {
    if value.is_empty() { fallback } else { value }.to_string()
}

fn strip_html(raw: &str) -> String {
    static TAG: OnceLock<regex::Regex> = OnceLock::new();
    TAG.get_or_init(|| regex::Regex::new("<.*?>").expect("html tag regex"))
        .replace_all(raw, "")
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    fn complete_song() -> BiliMusicRankSong {
        BiliMusicRankSong {
            title: "歌曲".into(),
            album: "专辑".into(),
            creation_aid: 2,
            creation_bvid: "BV-upload".into(),
            creation_cover: "https://example.com/upload.jpg".into(),
            creation_duration_sec: 30,
            uploader: "投稿者".into(),
            uploader_mid: 4,
            mv_aid: 1,
            mv_bvid: "BV-official".into(),
            mv_duration_sec: 180,
            mv_uploader: "官方账号".into(),
            mv_uploader_mid: 6,
            mv_cover: "https://example.com/official.jpg".into(),
        }
    }

    fn incomplete_songs() -> Vec<BiliMusicRankSong> {
        (1..=5)
            .map(|aid| BiliMusicRankSong {
                mv_aid: aid,
                mv_bvid: format!("BV-official-{aid}"),
                mv_duration_sec: 0,
                mv_uploader: String::new(),
                mv_cover: String::new(),
                ..complete_song()
            })
            .collect()
    }

    fn video_info(bvid: &str) -> BiliVideoInfo {
        BiliVideoInfo {
            bvid: bvid.into(),
            aid: bvid.rsplit('-').next().unwrap().parse().unwrap(),
            title: "官方 MV".into(),
            owner: "官方账号".into(),
            owner_mid: 6,
            owner_face: String::new(),
            cover: "http://example.com/official.jpg".into(),
            cid: 0,
            duration: 180,
            pages: Vec::new(),
            ugc_season: None,
        }
    }

    /// 记录每次请求的 bvid，再交给 reply 决定返回什么
    async fn resolve_recording(
        songs: Vec<BiliMusicRankSong>,
        reply: impl Fn(&str) -> AppResult<BiliVideoInfo>,
    ) -> (Vec<BiliMusicRankSong>, Vec<String>) {
        let requests = Mutex::new(Vec::new());
        let resolved = resolve_official_mv_ids(songs, |bvid| {
            requests.lock().unwrap().push(bvid.clone());
            let result = reply(&bvid);
            async move { result }
        })
        .await;
        (resolved, requests.into_inner().unwrap())
    }

    async fn needs_enrichment(song: BiliMusicRankSong) -> bool {
        let mv_bvid = song.mv_bvid.clone();
        let (_, requests) =
            resolve_recording(vec![song], |_| Ok(video_info("BV-official-1"))).await;
        if !requests.is_empty() {
            assert_eq!(requests, [mv_bvid]);
        }
        !requests.is_empty()
    }

    #[tokio::test]
    async fn official_mv_metadata_gaps_each_require_enrichment() {
        let gaps = [
            BiliMusicRankSong {
                mv_duration_sec: 0,
                mv_uploader: String::new(),
                mv_cover: String::new(),
                ..complete_song()
            },
            BiliMusicRankSong {
                mv_duration_sec: 0,
                ..complete_song()
            },
            BiliMusicRankSong {
                mv_uploader: String::new(),
                ..complete_song()
            },
            BiliMusicRankSong {
                mv_cover: String::new(),
                ..complete_song()
            },
        ];
        for song in gaps {
            assert!(needs_enrichment(song).await);
        }
        assert!(!needs_enrichment(complete_song()).await);
        assert!(
            !needs_enrichment(BiliMusicRankSong {
                mv_bvid: String::new(),
                mv_aid: 0,
                ..complete_song()
            })
            .await
        );
    }

    #[tokio::test]
    async fn known_mv_ids_receive_their_own_metadata_across_multiple_batches() {
        let (resolved, requests) =
            resolve_recording(incomplete_songs(), |bvid| Ok(video_info(bvid))).await;
        let playback = resolved.last().unwrap().playable_video().unwrap();

        assert_eq!(resolved.len(), 5);
        assert_eq!(requests.len(), 5);
        assert_eq!(
            playback,
            BiliFavoriteVideo {
                aid: 5,
                bvid: "BV-official-5".into(),
                title: "歌曲".into(),
                uploader: "官方账号".into(),
                uploader_mid: 6,
                cover: "https://example.com/official.jpg".into(),
                duration_sec: 180,
            }
        );
    }

    #[tokio::test]
    async fn official_mv_owner_id_is_enriched_when_other_metadata_is_complete() {
        let song = BiliMusicRankSong {
            mv_bvid: "BV-official-1".into(),
            mv_uploader_mid: 0,
            ..complete_song()
        };

        let (resolved, _) = resolve_recording(vec![song], |bvid| Ok(video_info(bvid))).await;
        let playback = resolved[0].playable_video().unwrap();

        assert_eq!(playback.uploader, "官方账号");
        assert_eq!(playback.uploader_mid, 6);
    }

    #[tokio::test]
    async fn official_mv_with_unknown_owner_id_does_not_inherit_the_creation_account() {
        let (resolved, _) = resolve_recording(incomplete_songs(), |bvid| {
            Ok(BiliVideoInfo {
                owner_mid: 0,
                ..video_info(bvid)
            })
        })
        .await;
        let playback = resolved
            .iter()
            .find(|song| song.mv_aid == 1)
            .unwrap()
            .playable_video()
            .unwrap();

        assert_eq!(playback.uploader, "官方账号");
        assert_eq!(playback.uploader_mid, 0);
    }

    #[test]
    fn creation_fallback_keeps_its_own_uploader_identity() {
        for song in [
            BiliMusicRankSong {
                mv_aid: 0,
                mv_bvid: String::new(),
                ..complete_song()
            },
            BiliMusicRankSong {
                mv_aid: 0,
                ..complete_song()
            },
        ] {
            let playback = song.playable_video().unwrap();
            assert_eq!(playback.bvid, "BV-upload");
            assert_eq!(playback.uploader, "投稿者");
            assert_eq!(playback.uploader_mid, 4);
            assert_eq!(playback.cover, "https://example.com/upload.jpg");
            assert_eq!(playback.duration_sec, 30);
        }
    }

    #[test]
    fn songs_without_a_complete_video_identity_are_not_playable() {
        let song = BiliMusicRankSong {
            mv_aid: 0,
            creation_bvid: String::new(),
            ..complete_song()
        };
        assert_eq!(song.playable_video(), None);
        let untitled = BiliMusicRankSong {
            title: String::new(),
            ..complete_song()
        };
        assert_eq!(untitled.playable_video().unwrap().title, "专辑");
    }

    #[tokio::test]
    async fn successful_requests_with_an_unavailable_field_do_not_stop_later_batches() {
        let (resolved, _) = resolve_recording(incomplete_songs(), |bvid| {
            let info = video_info(bvid);
            Ok(if info.aid < 5 {
                BiliVideoInfo {
                    duration: 0,
                    ..info
                }
            } else {
                info
            })
        })
        .await;

        assert_eq!(resolved[0].mv_duration_sec, 0);
        assert_eq!(resolved[0].mv_uploader, "官方账号");
        assert_eq!(resolved[4].mv_duration_sec, 180);
    }

    #[tokio::test]
    async fn a_failed_batch_preserves_known_mv_identities_and_stops_later_requests() {
        let songs = incomplete_songs();

        let (resolved, requests) =
            resolve_recording(songs.clone(), |_| Err(AppError::Api("blocked".into()))).await;

        assert_eq!(resolved, songs);
        assert_eq!(requests.len(), 4);
    }

    #[tokio::test]
    async fn a_failed_final_batch_keeps_the_songs_already_enriched() {
        let (resolved, requests) = resolve_recording(incomplete_songs(), |bvid| {
            let info = video_info(bvid);
            if info.aid == 5 {
                Err(AppError::Api("blocked".into()))
            } else {
                Ok(info)
            }
        })
        .await;

        assert_eq!(requests.len(), 5);
        assert_eq!(resolved.len(), 5);
        assert_eq!(resolved[3].mv_uploader, "官方账号");
        assert_eq!(resolved[4], incomplete_songs()[4]);
    }

    #[tokio::test]
    async fn unknown_rank_types_are_rejected_before_any_request() {
        let client = BiliClient::new(&reqwest::Client::new());
        let error = client.get_latest_music_rank(3).await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "API error: Unknown Bilibili music rank type: 3"
        );
    }

    #[test]
    fn periods_are_flattened_across_years_and_the_latest_wins() {
        let periods = parse_music_rank_periods(&json!({ "list": {
            "2025": [{ "ID": 210, "priod": 52, "publish_time": 1_766_000_000 }],
            "2026": [
                { "ID": 260, "priod": 47, "publish_time": 1_795_000_000 },
                { "ID": "261", "priod": "48", "publish_time": "1795000000" },
                { "ID": 262, "priod": 48, "publish_time": 1_795_000_000 },
                { "ID": 0, "priod": 49, "publish_time": 1_799_000_000 },
                "broken"
            ]
        } }));

        assert_eq!(periods.len(), 4);
        assert_eq!(
            latest_music_rank_period(&periods),
            Some(BiliMusicRankPeriod {
                id: 262,
                period_number: 48,
                publish_time_sec: 1_795_000_000,
            })
        );
        assert_eq!(latest_music_rank_period(&[]), None);
        assert!(parse_music_rank_periods(&json!({ "list": [] })).is_empty());
    }

    #[test]
    fn rank_songs_keep_mv_and_upload_identities_and_strip_html() {
        let songs = parse_music_rank_songs(&json!({ "list": [
            {
                "music_title": "<em class=\"keyword\">晴天</em>", "creation_title": "【MV】晴天",
                "album": "<b>叶惠美</b>", "creation_aid": 2, "creation_bvid": " BV1upload ",
                "creation_cover": "http://i0.hdslb.com/upload.jpg", "creation_duration": 269,
                "creation_nickname": "投稿者", "creation_up": "4", "mv_aid": 0, "mv_bvid": "BV1official"
            },
            { "music_title": "", "creation_title": "只有投稿标题", "mv_bvid": null },
            "broken"
        ] }));

        assert_eq!(songs.len(), 2);
        assert_eq!(
            songs[0],
            BiliMusicRankSong {
                title: "晴天".into(),
                album: "叶惠美".into(),
                creation_aid: 2,
                creation_bvid: "BV1upload".into(),
                creation_cover: "https://i0.hdslb.com/upload.jpg".into(),
                creation_duration_sec: 269,
                uploader: "投稿者".into(),
                uploader_mid: 4,
                mv_bvid: "BV1official".into(),
                ..BiliMusicRankSong::default()
            }
        );
        assert!(songs[0].needs_mv_enrichment());
        assert_eq!(songs[1].title, "只有投稿标题");
        assert_eq!(songs[1].mv_bvid, "");
        assert_eq!(songs[1].playable_video(), None);
    }

    #[test]
    fn hot_videos_convert_the_avid_param_and_read_flat_fields() {
        let videos = parse_music_hot_videos(&json!([
            {
                "param": "170001", "title": "<em>Hot</em> MV", "cover": "//i0.hdslb.com/hot.jpg",
                "duration": 245, "name": "UP 主", "mid": 9, "play": 100, "rname": "原创音乐"
            },
            { "param": 2, "title": "numeric param" },
            { "param": "not-a-number", "title": "skipped" },
            { "param": "0", "title": "skipped" },
            "broken"
        ]));

        assert_eq!(
            videos,
            [
                BiliFavoriteVideo {
                    aid: 170_001,
                    bvid: "BV17x411w7KC".into(),
                    title: "Hot MV".into(),
                    uploader: "UP 主".into(),
                    uploader_mid: 9,
                    cover: "https://i0.hdslb.com/hot.jpg".into(),
                    duration_sec: 245,
                },
                BiliFavoriteVideo {
                    aid: 2,
                    bvid: aid_to_bvid(2),
                    title: "numeric param".into(),
                    uploader: String::new(),
                    uploader_mid: 0,
                    cover: String::new(),
                    duration_sec: 0,
                },
            ]
        );
        assert!(parse_music_hot_videos(&json!({ "list": [] })).is_empty());
    }
}
