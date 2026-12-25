//! 按天的收听明细。统计页只要几个区间的合计，这里给出每首歌每天各一条

use chrono::NaiveDate;
use serde::Serialize;

use super::{day_start_at, StatsStore};
use crate::sync::models::{SyncPlaybackStatBucket, SyncTrackStat};

/// 一首歌在一段时间里听了多少，不带同步用的计数分片
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryRow {
    pub identity_key: String,
    pub name: String,
    pub artist: String,
    pub album: String,
    pub album_id: String,
    pub cover_url: Option<String>,
    pub total_listen_ms: i64,
    pub play_count: i32,
    pub last_played_at: i64,
    pub first_played_at: i64,
    /// 本地时区当天零点，总数里没有
    #[serde(skip_serializing_if = "Option::is_none")]
    pub day_start_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackHistory {
    /// 从装上到现在每首歌的总数，和查的是哪几天无关
    pub stats: Vec<HistoryRow>,
    /// 还留着的那些天
    pub days: Vec<HistoryRow>,
    pub hour_listen_ms: Vec<i64>,
}

impl From<&SyncTrackStat> for HistoryRow {
    fn from(stat: &SyncTrackStat) -> Self {
        Self {
            identity_key: stat.identity_key.clone(),
            name: stat.name.clone(),
            artist: stat.artist.clone(),
            album: stat.album.clone(),
            album_id: stat.album_id.clone(),
            cover_url: stat.cover_url.clone(),
            total_listen_ms: stat.total_listen_ms.max(0),
            play_count: stat.play_count.max(0),
            last_played_at: stat.last_played_at,
            first_played_at: stat.first_played_at,
            day_start_at: None,
        }
    }
}

impl From<&SyncPlaybackStatBucket> for HistoryRow {
    fn from(bucket: &SyncPlaybackStatBucket) -> Self {
        Self {
            identity_key: bucket.identity_key.clone(),
            name: bucket.name.clone(),
            artist: bucket.artist.clone(),
            album: bucket.album.clone(),
            album_id: bucket.album_id.clone(),
            cover_url: bucket.cover_url.clone(),
            total_listen_ms: bucket.total_listen_ms.max(0),
            play_count: bucket.play_count.max(0),
            last_played_at: bucket.last_played_at,
            first_played_at: bucket.first_played_at,
            day_start_at: Some(bucket.day_start_at),
        }
    }
}

/// 有的地方夏令时从零点开始，那天没有零点，取当天的第一刻
fn starts_at(day: NaiveDate) -> Option<i64> {
    use chrono::{Local, TimeZone};
    let midnight = day.and_hms_opt(0, 0, 0)?;
    (0..=180).step_by(30).find_map(|minutes| {
        let moment = midnight + chrono::Duration::minutes(minutes);
        let local = Local.from_local_datetime(&moment).earliest()?;
        Some(day_start_at(local.timestamp_millis()))
    })
}

impl StatsStore {
    /// 头尾两天都算在内，空着表示不限
    pub fn history(&self, from: Option<NaiveDate>, to: Option<NaiveDate>) -> PlaybackHistory {
        let start = from.and_then(starts_at).unwrap_or(i64::MIN);
        let end = to
            .and_then(|day| starts_at(day.succ_opt()?))
            .unwrap_or(i64::MAX);
        let wanted = |moment: i64| (start..end).contains(&moment);
        PlaybackHistory {
            stats: self.stats.iter().map(HistoryRow::from).collect(),
            days: self
                .buckets
                .iter()
                .filter(|bucket| wanted(bucket.day_start_at))
                .map(HistoryRow::from)
                .collect(),
            hour_listen_ms: self.hours_where(wanted),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(text: &str) -> NaiveDate {
        text.parse().unwrap()
    }

    fn bucket(date: &str, hour: i64, listen_ms: i64) -> SyncPlaybackStatBucket {
        let day_start_at = starts_at(day(date)).unwrap();
        SyncPlaybackStatBucket {
            identity_key: "a".into(),
            day_start_at,
            total_listen_ms: listen_ms,
            hourly_totals: vec![crate::sync::models::SyncPlaybackHourTotal {
                hour_start_at: day_start_at + hour * 3_600_000,
                local_hour: hour as i32,
                total_listen_ms: listen_ms,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn both_ends_are_counted_and_the_totals_stay_whole() {
        let store = StatsStore {
            stats: vec![SyncTrackStat {
                identity_key: "a".into(),
                total_listen_ms: 60,
                play_count: 3,
                ..Default::default()
            }],
            buckets: vec![
                bucket("2026-12-01", 9, 10),
                bucket("2026-12-02", 9, 20),
                bucket("2026-12-03", 22, 30),
            ],
            ..Default::default()
        };
        let listened = |history: &PlaybackHistory| -> Vec<i64> {
            history.days.iter().map(|row| row.total_listen_ms).collect()
        };

        let some = store.history(Some(day("2026-12-02")), Some(day("2026-12-03")));
        assert_eq!(listened(&some), [20, 30]);
        assert_eq!((some.hour_listen_ms[9], some.hour_listen_ms[22]), (20, 30));
        assert_eq!(some.stats[0].total_listen_ms, 60);

        let one = store.history(None, Some(day("2026-12-01")));
        assert_eq!(listened(&one), [10]);
        let all = store.history(None, None);
        assert_eq!(listened(&all), [10, 20, 30]);
        assert_eq!(all.hour_listen_ms[9], 30);
    }
}
