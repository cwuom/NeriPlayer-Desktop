//! 情绪跟着收听统计同步：带上这台设备认出来的，记下其他设备认出来的（对齐 Android TrackMoodExchange）。
//! 这里只搬运库里的原文，不解码：这一版不认识的情绪也要完整地留住

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection};

use super::platform_subject;
use crate::sync::manager::sync_song_to_track_pub;
use crate::sync::merge::{mood_lessons, normalize_moods};
use neri_common::error::AppResult;
use neri_model::insight::InsightSource;
use neri_model::sync::models::{SyncData, SyncTrackMood, SyncTrackStat};

/// 这台设备认出来的情绪，按统计身份键取用
pub(crate) fn known_moods(
    connection: &Connection,
) -> AppResult<HashMap<String, Vec<SyncTrackMood>>> {
    let mut known = stored_answers(connection)?;
    known.retain(|_, moods| {
        *moods = normalize_moods(moods);
        !moods.is_empty()
    });
    Ok(known)
}

/// 记下同步来的情绪，返回有没有新的
pub fn learn_moods(database: &crate::db::UserDatabase, merged: &SyncData) -> AppResult<bool> {
    let stats = &merged.playback_stats;
    // 多数时候没有新的，不必为此翻找歌曲、开写事务
    let mut offered = database.read(|connection| pending(connection, stats))?;
    let matches = current_matches(merged, &offered);
    let fits = |key: &str, mood: &SyncTrackMood| fits_match(matches.get(key), mood);
    offered.retain(|(key, mood)| fits(key, mood));
    if offered.is_empty() {
        return Ok(false);
    }
    let now = chrono::Utc::now().timestamp_millis();
    database.write(|transaction| {
        let mut lessons = pending(transaction, stats)?;
        lessons.retain(|(key, mood)| fits(key, mood));
        // 已有的行保留录音时长和写入时间，空答案的有效期不能因此延长
        let mut upsert = transaction.prepare_cached(
            "INSERT INTO track_insight
             (identity_key, source, moods, tags, bpm, subject, audio_ms, revision, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, ?7, ?8)
             ON CONFLICT(identity_key, source) DO UPDATE SET moods = excluded.moods,
                 tags = excluded.tags, bpm = excluded.bpm, revision = excluded.revision",
        )?;
        for (identity_key, mood) in &lessons {
            upsert.execute(params![
                identity_key,
                mood.source,
                mood.moods,
                mood.tags,
                mood.bpm,
                mood.subject,
                mood.revision,
                now,
            ])?;
        }
        Ok(!lessons.is_empty())
    })
}

/// 待写入的平台情绪所属的歌，现在各自对应哪首网易云歌曲。
///
/// 歌词匹配和情绪各自合并，归档里可能是新匹配配着旧匹配的情绪；本机还没问过这首歌时，
/// 只有歌曲自己带着的匹配能认出来。同一首歌可能在几个歌单里，都算
fn current_matches(
    merged: &SyncData,
    offered: &[(&str, SyncTrackMood)],
) -> HashMap<String, HashSet<u64>> {
    let mut matches: HashMap<String, HashSet<u64>> = offered
        .iter()
        .filter(|(_, mood)| is_platform(mood))
        .map(|(key, _)| (key.to_string(), HashSet::new()))
        .collect();
    if matches.is_empty() {
        return matches;
    }
    let playlists = merged.playlists.iter().filter(|list| !list.is_deleted);
    let favorites = (merged.favorite_playlists.iter()).filter(|list| !list.is_deleted);
    let songs = (playlists.flat_map(|list| &list.songs))
        .chain(favorites.flat_map(|list| &list.songs))
        .chain(merged.recent_plays.iter().map(|play| &play.song));
    for song in songs {
        if let Some(found) = matches.get_mut(&song.identity().stable_key()) {
            found.extend(platform_subject(&sync_song_to_track_pub(song)).map(|it| it.song_id));
        }
    }
    matches
}

/// 不知道现在的匹配时无从核对，照收；下次播放发现对不上会重新询问
fn fits_match(current: Option<&HashSet<u64>>, mood: &SyncTrackMood) -> bool {
    let Some(current) = current.filter(|found| is_platform(mood) && !found.is_empty()) else {
        return true;
    };
    let subject = mood
        .subject
        .as_deref()
        .and_then(|id| id.trim().parse().ok());
    subject.is_some_and(|id: u64| current.contains(&id))
}

fn is_platform(mood: &SyncTrackMood) -> bool {
    mood.source == InsightSource::Netease.key()
}

/// 要写入的每一条。换过匹配、或者已经更新的那一行不动，哪怕它还没有答案
fn pending<'a>(
    connection: &Connection,
    stats: &'a [SyncTrackStat],
) -> AppResult<Vec<(&'a str, SyncTrackMood)>> {
    let mut offered = stats
        .iter()
        .filter(|stat| !stat.moods.is_empty() && !stat.identity_key.trim().is_empty())
        .peekable();
    if offered.peek().is_none() {
        return Ok(Vec::new());
    }
    let rows = stored_answers(connection)?;
    Ok(offered
        .flat_map(|stat| {
            let rows = rows.get(&stat.identity_key).map_or(&[][..], Vec::as_slice);
            let mut lessons = mood_lessons(&normalize_moods(rows), &stat.moods);
            lessons.retain(|mood| {
                rows.iter()
                    .find(|row| row.source == mood.source)
                    .is_none_or(|row| row.subject == mood.subject && row.revision <= mood.revision)
            });
            lessons
                .into_iter()
                .map(|mood| (stat.identity_key.as_str(), mood))
        })
        .collect())
}

/// 库里的每一行，问过但没有的也在内
fn stored_answers(connection: &Connection) -> AppResult<HashMap<String, Vec<SyncTrackMood>>> {
    let mut answers: HashMap<String, Vec<SyncTrackMood>> = HashMap::new();
    let mut statement = connection.prepare_cached(
        "SELECT identity_key, source, moods, tags, bpm, subject, revision FROM track_insight",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        answers.entry(row.get(0)?).or_default().push(SyncTrackMood {
            source: row.get(1)?,
            moods: row.get(2)?,
            tags: row.get(3)?,
            bpm: row.get(4)?,
            subject: row.get(5)?,
            revision: row.get(6)?,
        });
    }
    Ok(answers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::UserDatabase;
    use crate::insight::{find, revision, save_matched_lookup, InsightRecord, PlatformSubject};
    use neri_model::sync::models::SyncSong;
    use serde_json::json;

    fn learn(database: &UserDatabase, stats: &[SyncTrackStat]) -> bool {
        let merged = SyncData {
            playback_stats: stats.to_vec(),
            ..Default::default()
        };
        learn_moods(database, &merged).unwrap()
    }

    fn mood(source: &str, moods: &str, subject: Option<&str>) -> SyncTrackMood {
        SyncTrackMood {
            source: source.into(),
            moods: moods.into(),
            tags: "流行".into(),
            bpm: Some(120),
            subject: subject.map(str::to_string),
            revision: revision(InsightSource::from_key(source).unwrap()) as i32,
        }
    }

    fn stat(key: &str, moods: Vec<SyncTrackMood>) -> SyncTrackStat {
        SyncTrackStat {
            identity_key: key.into(),
            moods,
            ..Default::default()
        }
    }

    fn known(database: &UserDatabase) -> HashMap<String, Vec<SyncTrackMood>> {
        database.read(known_moods).unwrap()
    }

    /// 另一台设备用更新的词表认出的情绪，经过这台设备再同步出去时一个字都不能少
    #[test]
    fn synced_moods_are_stored_once_and_offered_back_word_for_word() {
        let database = UserDatabase::open_in_memory().unwrap();
        let platform = mood("netease", "from_the_future,600;happy,400", Some("9"));
        let local = mood("local", "sad,1000", None);
        let stats = [
            stat("a", vec![local.clone(), platform.clone()]),
            stat("b", vec![]),
        ];
        assert!(learn(&database, &stats));
        assert_eq!(
            known(&database),
            HashMap::from([("a".to_string(), vec![local, platform])])
        );
        assert!(!learn(&database, &stats));
    }

    #[test]
    fn an_empty_answer_is_filled_in_without_forgetting_the_recording() {
        let database = UserDatabase::open_in_memory().unwrap();
        let empty = InsightRecord {
            moods: Vec::new(),
            tags: Vec::new(),
            bpm: None,
            subject: Some("9".into()),
            audio_ms: Some(180_000),
            revision: 2,
            updated_at: 5,
        };
        let source = InsightSource::Netease;
        database
            .write(|transaction| crate::insight::save(transaction, "a", source, &empty))
            .unwrap();
        assert!(known(&database).is_empty());
        let offered = [stat("a", vec![mood("netease", "happy,1000", Some("9"))])];
        assert!(learn(&database, &offered));
        let filled = database
            .read(|connection| find(connection, "a", source))
            .unwrap()
            .unwrap();
        assert!(filled.has_content());
        assert_eq!((filled.audio_ms, filled.updated_at), (Some(180_000), 5));
    }

    /// 换过匹配的歌：归档里还留着旧匹配的情绪，不能随着下一次同步回来
    #[test]
    fn the_mood_of_a_former_match_does_not_come_back() {
        let database = UserDatabase::open_in_memory().unwrap();
        let former = [stat("a", vec![mood("netease", "sad,1000", Some("9"))])];
        assert!(learn(&database, &former));
        let other = PlatformSubject {
            song_id: 7,
            direct: false,
        };
        database
            .write(|transaction| {
                let old = find(transaction, "a", InsightSource::Netease)?;
                save_matched_lookup(transaction, "a", &other, 180_000, old.as_ref(), None)
            })
            .unwrap();
        assert!(!learn(&database, &former));
        assert!(known(&database).is_empty());
        let current = [stat("a", vec![mood("netease", "happy,1000", Some("7"))])];
        assert!(learn(&database, &current));
    }

    /// 本机从没问过这首歌，归档里却是新匹配配着旧匹配的情绪
    #[test]
    fn a_device_without_an_answer_only_takes_the_mood_of_the_current_match() {
        let matched = |song: &str| SyncSong {
            id: "123".into(),
            channel_id: Some("qq".into()),
            audio_id: Some("001".into()),
            matched_lyric_source: Some("CLOUD_MUSIC".into()),
            matched_song_id: Some(song.into()),
            ..Default::default()
        };
        let direct = SyncSong {
            id: "9".into(),
            channel_id: Some("netease".into()),
            audio_id: Some("9".into()),
            ..matched("7")
        };
        let learned_from = |place: &str, song: &SyncSong, moods: Vec<SyncTrackMood>| {
            let database = UserDatabase::open_in_memory().unwrap();
            let entry = json!({ "id": 7, "name": "歌单", "songs": [song], "song": song });
            let mut merged: SyncData = serde_json::from_value(json!({ place: [entry] })).unwrap();
            merged.playback_stats = vec![stat(&song.identity().stable_key(), moods)];
            let changed = learn_moods(&database, &merged).unwrap();
            let kept: Vec<_> = known(&database).into_values().flatten().collect();
            assert_eq!(changed, !kept.is_empty());
            kept
        };
        let learned = |song: SyncSong, moods| learned_from("playlists", &song, moods);
        let platform = mood("netease", "sad,1000", Some("9"));
        let local = mood("local", "calm,1000", None);
        for place in ["playlists", "favoritePlaylists", "recentPlays"] {
            let kept = |song: &str| learned_from(place, &matched(song), vec![platform.clone()]);
            assert!(kept("7").is_empty(), "{place}");
            assert_eq!(kept("9").len(), 1, "{place}");
        }
        // 本地分析听的是录音本身，与匹配无关
        assert_eq!(
            learned(matched("7"), vec![local.clone(), platform.clone()]),
            [local]
        );
        for song in [matched("9"), direct] {
            assert_eq!(
                learned(song, vec![platform.clone()]),
                std::slice::from_ref(&platform)
            );
        }
    }

    #[test]
    fn an_answer_from_a_newer_version_already_stored_is_left_alone() {
        let database = UserDatabase::open_in_memory().unwrap();
        let unsure = InsightRecord {
            moods: Vec::new(),
            tags: Vec::new(),
            bpm: None,
            subject: None,
            audio_ms: None,
            revision: revision(InsightSource::Local) + 1,
            updated_at: 5,
        };
        database
            .write(|transaction| {
                crate::insight::save(transaction, "a", InsightSource::Local, &unsure)
            })
            .unwrap();
        let offered = [stat("a", vec![mood("local", "sad,1000", None)])];
        assert!(!learn(&database, &offered));
    }
}
