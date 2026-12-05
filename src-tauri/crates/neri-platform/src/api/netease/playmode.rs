//! 网易云「心动模式」（`/eapi/playmode/intelligence/list`），对齐 Android
//! `NeteasePlaymodeIntelligenceRepository` 与 `PlaymodeIntelligenceResponseParser`。
//!
//! 只负责「拿到一批推荐歌曲」，队列插入、熔断等播放逻辑在前端。

use std::collections::HashSet;
use std::future::Future;

use serde::Serialize;
use serde_json::Value;

use neri_common::error::AppResult;

/// 接口单次最多返回的歌曲数（客户端校验上限）
pub const PLAYMODE_PAGE_SIZE: u32 = 10;
/// 一次批量取歌最多翻几页：接口每页可能只给几首，不能为凑满数量无限请求
pub const PLAYMODE_MAX_ROUNDS: usize = 6;

const CODE_OK: i64 = 200;
const CODE_REQUIRES_LOGIN: i64 = 301;
/// `data[]` 元素中歌曲对象可能出现的键，按实测优先级排列
const SONG_CONTAINER_KEYS: [&str; 4] = ["songInfo", "song", "songDetail", "data"];

/// 单页响应的解析结果。未登录与「已登录但没有推荐」都是预期情况，调用方静默降级
#[derive(Debug, Clone, PartialEq)]
pub enum PlaymodePage {
    Songs(Vec<Value>),
    RequiresLogin,
    Empty,
    Failure(i64),
}

/// 返回给前端的批量结果；`status` 让前端区分「未登录」与「暂时拿不到」
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum PlaymodeBatchStatus {
    Ok,
    LoginRequired,
    Empty,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlaymodeBatch {
    pub status: PlaymodeBatchStatus,
    /// 歌曲对象与 `/api/song/detail` 的 `songs[]` 同构（id/name/ar/al/dt）
    pub songs: Vec<Value>,
}

impl PlaymodeBatch {
    pub fn with_status(status: PlaymodeBatchStatus) -> Self {
        Self {
            status,
            songs: Vec::new(),
        }
    }
}

fn json_i64(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|value| value.trim().parse().ok()))
}

fn song_id(song: &Value) -> Option<u64> {
    json_i64(&song["id"])
        .filter(|id| *id > 0)
        .map(|id| id as u64)
}

/// 实测 `data[]` 元素是包装对象（`id`/`alg`/`recommended` + `songInfo`），
/// 先找歌曲容器，找不到再把带 `name` 的元素本身当歌曲（结构变更前的直传形状）
fn resolve_song(element: &Value) -> Option<Value> {
    let mut song = SONG_CONTAINER_KEYS
        .iter()
        .map(|key| &element[*key])
        .find(|candidate| candidate.is_object())
        .cloned()
        .or_else(|| element.get("name").map(|_| element.clone()))?;
    if song_id(&song).is_none() {
        // songInfo 理论上自带 id；缺失时用外层 id 兜底，否则这首歌会被丢掉
        let outer = song_id(element)?;
        song["id"] = Value::from(outer);
    }
    song["name"]
        .as_str()
        .filter(|name| !name.trim().is_empty())?;
    Some(song)
}

pub fn parse_playmode_page(body: &Value) -> PlaymodePage {
    let code = json_i64(&body["code"]).unwrap_or(-1);
    if code == CODE_REQUIRES_LOGIN {
        return PlaymodePage::RequiresLogin;
    }
    if code != CODE_OK {
        return PlaymodePage::Failure(code);
    }
    let data = match &body["data"] {
        Value::Null => return PlaymodePage::Empty,
        Value::Array(items) => items,
        Value::Object(object) => match object.get("songs") {
            Some(Value::Array(items)) => items,
            _ => return PlaymodePage::Failure(-1),
        },
        _ => return PlaymodePage::Failure(-1),
    };
    if data.is_empty() {
        return PlaymodePage::Empty;
    }
    let songs: Vec<Value> = data.iter().filter_map(resolve_song).collect();
    if songs.is_empty() {
        return PlaymodePage::Failure(-1);
    }
    PlaymodePage::Songs(songs)
}

/// 「我喜欢的音乐」歌单的查找结果；歌单接口的业务错误要和「确实没有红心歌单」分开
#[derive(Debug, Clone, PartialEq)]
pub enum LikedPlaylist {
    Found(u64),
    Missing,
    Unavailable(PlaymodeBatchStatus),
}

/// 创建者是本人且 `specialType == 5` 的歌单；`code` 非 200 时按登录失效或请求失败处理
pub fn parse_liked_playlist(body: &Value, uid: u64) -> LikedPlaylist {
    match json_i64(&body["code"]) {
        Some(CODE_OK) => {}
        Some(CODE_REQUIRES_LOGIN) => {
            return LikedPlaylist::Unavailable(PlaymodeBatchStatus::LoginRequired)
        }
        _ => return LikedPlaylist::Unavailable(PlaymodeBatchStatus::Failed),
    }
    let found = body["playlist"].as_array().and_then(|playlists| {
        playlists.iter().find_map(|playlist| {
            let creator = json_i64(&playlist["creator"]["userId"])?;
            let special = json_i64(&playlist["specialType"]).unwrap_or(0);
            let id = song_id(playlist)?;
            (creator == uid as i64 && special == 5).then_some(id)
        })
    });
    found.map_or(LikedPlaylist::Missing, LikedPlaylist::Found)
}

/// 以上一页最后一首为起点往后翻页，直到凑够 `limit` 首、某页没有新歌或达到翻页上限。
/// `excluded` 是队列里已有的歌和用户标记过「不喜欢」的歌；失败时返回已经拿到的部分
pub async fn collect_playmode_batch<F, Fut>(
    seed_song_id: u64,
    limit: usize,
    excluded: &HashSet<u64>,
    mut fetch_page: F,
) -> PlaymodeBatch
where
    F: FnMut(u64) -> Fut,
    Fut: Future<Output = AppResult<Value>>,
{
    let mut picked = Vec::new();
    let mut seen = HashSet::from([seed_song_id]);
    let mut seed = seed_song_id;
    let mut failure = None;
    for _ in 0..PLAYMODE_MAX_ROUNDS {
        let page = match fetch_page(seed).await {
            Ok(body) => parse_playmode_page(&body),
            Err(error) => {
                log::warn!(target: "netease", "heartbeat page request failed: {error}");
                PlaymodePage::Failure(-1)
            }
        };
        let songs = match page {
            PlaymodePage::Songs(songs) => songs,
            PlaymodePage::Empty => break,
            PlaymodePage::RequiresLogin => {
                failure = Some(PlaymodeBatchStatus::LoginRequired);
                break;
            }
            PlaymodePage::Failure(code) => {
                log::info!(target: "netease", "heartbeat page rejected: code={code}");
                failure = Some(PlaymodeBatchStatus::Failed);
                break;
            }
        };
        let Some(last) = songs.last().and_then(song_id) else {
            break;
        };
        let before = picked.len();
        for song in songs {
            let Some(id) = song_id(&song) else { continue };
            if excluded.contains(&id) || !seen.insert(id) {
                continue;
            }
            picked.push(song);
            if picked.len() >= limit {
                return PlaymodeBatch {
                    status: PlaymodeBatchStatus::Ok,
                    songs: picked,
                };
            }
        }
        if picked.len() == before {
            break;
        }
        seed = last;
    }
    let status = match (picked.is_empty(), failure) {
        (false, _) => PlaymodeBatchStatus::Ok,
        (true, Some(status)) => status,
        (true, None) => PlaymodeBatchStatus::Empty,
    };
    PlaymodeBatch {
        status,
        songs: picked,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neri_common::error::AppError;
    use serde_json::json;
    use std::cell::RefCell;

    fn wrapped(id: u64) -> Value {
        json!({"id": id, "alg": "alg", "recommended": false, "songInfo": {
            "id": id, "name": format!("song {id}"), "ar": [{"name": "A"}], "al": {"name": "B"}, "dt": 1000
        }})
    }

    fn page(ids: &[u64]) -> Value {
        json!({"code": 200, "data": ids.iter().map(|id| wrapped(*id)).collect::<Vec<_>>()})
    }

    #[test]
    fn parses_wrapped_song_info_shape() {
        let PlaymodePage::Songs(songs) = parse_playmode_page(&page(&[7, 8])) else {
            panic!("expected songs");
        };
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0]["name"], "song 7");
        assert_eq!(songs[1]["id"], 8);
    }

    #[test]
    fn parses_direct_song_shape_and_fills_missing_inner_id() {
        let body = json!({"code": 200, "data": [
            {"id": 3, "name": "direct", "ar": [], "al": {}},
            {"id": 4, "songInfo": {"name": "inner without id"}},
            {"id": 5, "alg": "only wrapper"}
        ]});
        let PlaymodePage::Songs(songs) = parse_playmode_page(&body) else {
            panic!("expected songs");
        };
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0]["name"], "direct");
        assert_eq!(songs[1]["id"], 4);
    }

    #[test]
    fn classifies_login_empty_and_failures() {
        assert_eq!(
            parse_playmode_page(&json!({"code": 301, "message": null})),
            PlaymodePage::RequiresLogin
        );
        assert_eq!(
            parse_playmode_page(&json!({"code": 200, "data": []})),
            PlaymodePage::Empty
        );
        assert_eq!(
            parse_playmode_page(&json!({"code": 200})),
            PlaymodePage::Empty
        );
        assert_eq!(
            parse_playmode_page(&json!({"code": 400})),
            PlaymodePage::Failure(400)
        );
        assert_eq!(
            parse_playmode_page(&json!({"code": 200, "data": [{"alg": "x"}]})),
            PlaymodePage::Failure(-1)
        );
        assert_eq!(
            parse_playmode_page(&json!({"code": 200, "data": "oops"})),
            PlaymodePage::Failure(-1)
        );
    }

    #[test]
    fn finds_owned_liked_playlist_only() {
        let body = json!({"code": 200, "playlist": [
            {"id": 1, "specialType": 5, "creator": {"userId": 99}},
            {"id": 2, "specialType": 0, "creator": {"userId": 42}},
            {"id": 3, "specialType": 5, "creator": {"userId": 42}}
        ]});
        assert_eq!(parse_liked_playlist(&body, 42), LikedPlaylist::Found(3));
        assert_eq!(parse_liked_playlist(&body, 7), LikedPlaylist::Missing);
        assert_eq!(
            parse_liked_playlist(&json!({"code": 200}), 42),
            LikedPlaylist::Missing
        );
    }

    #[test]
    fn liked_playlist_business_errors_are_not_reported_as_missing() {
        assert_eq!(
            parse_liked_playlist(&json!({"code": 301}), 42),
            LikedPlaylist::Unavailable(PlaymodeBatchStatus::LoginRequired)
        );
        assert_eq!(
            parse_liked_playlist(&json!({"code": 500, "playlist": []}), 42),
            LikedPlaylist::Unavailable(PlaymodeBatchStatus::Failed)
        );
        assert_eq!(
            parse_liked_playlist(&json!({"msg": "oops"}), 42),
            LikedPlaylist::Unavailable(PlaymodeBatchStatus::Failed)
        );
    }

    #[tokio::test]
    async fn batch_pages_from_last_song_and_skips_excluded() {
        let seeds = RefCell::new(Vec::new());
        let excluded = HashSet::from([12]);
        let batch = collect_playmode_batch(1, 4, &excluded, |seed| {
            seeds.borrow_mut().push(seed);
            let body = match seed {
                1 => page(&[11, 1, 12]),
                _ => page(&[13, 11, 14, 15]),
            };
            async move { Ok(body) }
        })
        .await;
        let ids: Vec<_> = batch.songs.iter().map(|song| song["id"].clone()).collect();
        assert_eq!(batch.status, PlaymodeBatchStatus::Ok);
        assert_eq!(ids, vec![json!(11), json!(13), json!(14), json!(15)]);
        // 第二页以上一页最后一首（即便它被排除）为起点
        assert_eq!(*seeds.borrow(), vec![1, 12]);
    }

    #[tokio::test]
    async fn batch_stops_when_a_page_adds_nothing() {
        let calls = RefCell::new(0);
        let batch = collect_playmode_batch(1, 30, &HashSet::new(), |_| {
            *calls.borrow_mut() += 1;
            async { Ok(page(&[2, 3])) }
        })
        .await;
        assert_eq!(batch.songs.len(), 2);
        assert_eq!(*calls.borrow(), 2);
    }

    #[tokio::test]
    async fn batch_respects_round_limit() {
        let calls = RefCell::new(0u64);
        let batch = collect_playmode_batch(1, 1000, &HashSet::new(), |_| {
            let base = {
                let mut calls = calls.borrow_mut();
                *calls += 1;
                *calls * 100
            };
            async move { Ok(page(&[base, base + 1])) }
        })
        .await;
        assert_eq!(*calls.borrow() as usize, PLAYMODE_MAX_ROUNDS);
        assert_eq!(batch.songs.len(), PLAYMODE_MAX_ROUNDS * 2);
    }

    #[tokio::test]
    async fn batch_reports_login_and_failure_only_when_nothing_was_picked() {
        let login = collect_playmode_batch(1, 5, &HashSet::new(), |_| async {
            Ok(json!({"code": 301}))
        })
        .await;
        assert_eq!(login.status, PlaymodeBatchStatus::LoginRequired);

        let failed = collect_playmode_batch(1, 5, &HashSet::new(), |_| async {
            Err(AppError::Api("boom".into()))
        })
        .await;
        assert_eq!(failed.status, PlaymodeBatchStatus::Failed);

        let first = RefCell::new(true);
        let partial = collect_playmode_batch(1, 5, &HashSet::new(), |_| {
            let body = if first.replace(false) {
                Ok(page(&[2]))
            } else {
                Err(AppError::Api("boom".into()))
            };
            async move { body }
        })
        .await;
        assert_eq!(partial.status, PlaymodeBatchStatus::Ok);
        assert_eq!(partial.songs.len(), 1);

        let empty = collect_playmode_batch(1, 5, &HashSet::new(), |_| async {
            Ok(json!({"code": 200, "data": []}))
        })
        .await;
        assert_eq!(empty.status, PlaymodeBatchStatus::Empty);
    }
}
