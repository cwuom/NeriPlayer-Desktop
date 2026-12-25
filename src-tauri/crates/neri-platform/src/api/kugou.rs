//! 酷狗的歌曲搜索。只给洛雪音源找歌用：脚本按编号要地址，编号从这里来

use neri_common::error::{AppError, AppResult};
use serde_json::{Map, Value};

use crate::api::transport::{parse_json_response, FallbackHttp};

const SEARCH_URL: &str = "http://mobilecdn.kugou.com/api/v3/search/song";
const USER_AGENT: &str = "NeriPlayer/1.0 (https://github.com/cwuom/NeriPlayer)";
const PAGE_SIZE: u32 = 30;
const COVER_SIZE: &str = "480";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KugouSong {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub cover_url: Option<String>,
    pub hash: String,
    /// 高音质是另外的文件，没有时为空
    pub high_quality_hash: Option<String>,
    pub lossless_hash: Option<String>,
    pub audio_id: Option<String>,
    pub album_id: Option<String>,
    pub album_audio_id: String,
}

fn number(value: Option<&Value>) -> u64 {
    match value {
        Some(Value::Number(number)) => number.as_u64().unwrap_or(0),
        Some(Value::String(text)) => text.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

/// 没有这一项时接口会给 0 或者空文字
fn present(item: &Map<String, Value>, name: &str) -> Option<String> {
    let text = match item.get(name)? {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    (!text.is_empty() && text != "0").then_some(text)
}

fn cover_url(item: &Map<String, Value>) -> Option<String> {
    let template = present(item.get("trans_param")?.as_object()?, "union_cover")?;
    let sized = template.replace("{size}", COVER_SIZE);
    Some(sized.replacen("http://", "https://", 1))
}

fn song(item: &Value) -> Option<KugouSong> {
    let item = item.as_object()?;
    let numeric = number(item.get("album_audio_id"));
    let audio_id = present(item, "audio_id");
    Some(KugouSong {
        hash: present(item, "hash")?,
        title: present(item, "songname")?,
        artist: present(item, "singername")?.replace('、', " / "),
        album: present(item, "album_name").unwrap_or_default(),
        duration_ms: number(item.get("duration")).saturating_mul(1000),
        cover_url: cover_url(item),
        high_quality_hash: present(item, "320hash"),
        lossless_hash: present(item, "sqhash"),
        album_id: present(item, "album_id"),
        album_audio_id: if numeric > 0 {
            numeric.to_string()
        } else {
            audio_id.clone().unwrap_or_else(|| "0".to_owned())
        },
        audio_id,
    })
}

/// 被限流时回的也是合法 JSON，只是没有结果列表，不能当成“没有搜到”
fn songs(body: &Value) -> AppResult<Vec<KugouSong>> {
    let items = body["data"]["info"]
        .as_array()
        .ok_or_else(|| AppError::Api("Kugou search was refused".into()))?;
    Ok(items.iter().filter_map(song).collect())
}

/// `page` 从 1 开始，翻到头是空的
pub async fn search(http: &FallbackHttp, keyword: &str, page: u32) -> AppResult<Vec<KugouSong>> {
    let keyword = keyword.trim();
    if keyword.is_empty() {
        return Ok(Vec::new());
    }
    let (page, size) = (page.max(1).to_string(), PAGE_SIZE.to_string());
    let response = http
        .send(|client| {
            client
                .get(SEARCH_URL)
                .header("User-Agent", USER_AGENT)
                .query(&[
                    ("format", "json"),
                    ("keyword", keyword),
                    ("page", page.as_str()),
                    ("pagesize", size.as_str()),
                    ("showtype", "1"),
                ])
        })
        .await?;
    songs(&parse_json_response(response, "kugou search").await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_number_a_script_may_ask_for_is_kept() {
        let body = json!({"data": {"info": [{
            "hash": "AAA", "songname": "晴天", "singername": "甲、乙", "album_name": "专辑",
            "duration": 269, "album_audio_id": 32100650, "audio_id": 11, "album_id": "979856",
            "320hash": "BBB", "sqhash": "0",
            "trans_param": {"union_cover": "http://img.example.com/{size}/a.jpg"}
        }]}});
        assert_eq!(
            songs(&body).unwrap(),
            [KugouSong {
                title: "晴天".into(),
                artist: "甲 / 乙".into(),
                album: "专辑".into(),
                duration_ms: 269_000,
                cover_url: Some("https://img.example.com/480/a.jpg".into()),
                hash: "AAA".into(),
                high_quality_hash: Some("BBB".into()),
                lossless_hash: None,
                audio_id: Some("11".into()),
                album_id: Some("979856".into()),
                album_audio_id: "32100650".into(),
            }]
        );
    }

    #[test]
    fn an_answer_without_a_list_is_a_failure_and_broken_rows_are_dropped() {
        assert!(songs(&json!({"status": 0, "error": "too many requests"})).is_err());
        assert!(songs(&json!({"data": {"info": []}})).unwrap().is_empty());
        let mixed = json!({"data": {"info": [
            {"hash": "", "songname": "x", "singername": "y"}, null,
            {"hash": "H", "songname": "x", "singername": "y", "audio_id": 7}
        ]}});
        let found = songs(&mixed).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].album_audio_id, "7");
    }
}
