//! 情绪跟着收听统计同步：带上这台设备认出来的，记下其他设备认出来的（对齐 Android TrackMoodExchange）。
//! 这里只搬运库里的原文，不解码：这一版不认识的情绪也要完整地留住

use std::collections::HashMap;

use rusqlite::{params, Connection};

use crate::sync::merge::{mood_lessons, normalize_moods};
use neri_common::error::AppResult;
use neri_model::sync::models::{SyncTrackMood, SyncTrackStat};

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
pub fn learn_moods(database: &crate::db::UserDatabase, stats: &[SyncTrackStat]) -> AppResult<bool> {
    // 多数时候没有新的，不必为此开写事务
    if database
        .read(|connection| pending(connection, stats))?
        .is_empty()
    {
        return Ok(false);
    }
    let now = chrono::Utc::now().timestamp_millis();
    database.write(|transaction| {
        let lessons = pending(transaction, stats)?;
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
    use crate::insight::{find, save_matched_lookup, InsightRecord, PlatformSubject};
    use neri_model::insight::InsightSource;

    fn mood(source: &str, moods: &str, subject: Option<&str>) -> SyncTrackMood {
        SyncTrackMood {
            source: source.into(),
            moods: moods.into(),
            tags: "流行".into(),
            bpm: Some(120),
            subject: subject.map(str::to_string),
            revision: if source == "local" { 6 } else { 2 },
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
        assert!(learn_moods(&database, &stats).unwrap());
        assert_eq!(
            known(&database),
            HashMap::from([("a".to_string(), vec![local, platform])])
        );
        assert!(!learn_moods(&database, &stats).unwrap());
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
        assert!(learn_moods(&database, &offered).unwrap());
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
        assert!(learn_moods(&database, &former).unwrap());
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
        assert!(!learn_moods(&database, &former).unwrap());
        assert!(known(&database).is_empty());
        let current = [stat("a", vec![mood("netease", "happy,1000", Some("7"))])];
        assert!(learn_moods(&database, &current).unwrap());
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
            revision: 7,
            updated_at: 5,
        };
        database
            .write(|transaction| {
                crate::insight::save(transaction, "a", InsightSource::Local, &unsure)
            })
            .unwrap();
        let offered = [stat("a", vec![mood("local", "sad,1000", None)])];
        assert!(!learn_moods(&database, &offered).unwrap());
    }
}
