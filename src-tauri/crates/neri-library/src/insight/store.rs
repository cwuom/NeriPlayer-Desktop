//! `track_insight` 表的读写。文本格式与 Android `TrackInsightCodec` 相同；
//! 无法识别的片段逐个跳过，旧版本读到新情绪、或数据被外部改坏时都不会整行作废

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension, Row, Transaction};

use neri_common::error::AppResult;
use neri_model::insight::{InsightSource, MoodShare, MusicMood, TrackMood};

use super::{fusion, PlatformSubject};

const PERMILLE: f32 = 1_000.0;

/// 某个来源对一首歌的答案；`moods` 与 `tags` 都为空表示该来源确认没有
#[derive(Debug, Clone, PartialEq)]
pub struct InsightRecord {
    pub moods: Vec<MoodShare>,
    pub tags: Vec<String>,
    pub bpm: Option<u32>,
    /// 平台结论取自哪首曲目，本地分析为 None
    pub subject: Option<String>,
    /// 结论对应的录音时长
    pub audio_ms: Option<u64>,
    pub revision: i64,
    pub updated_at: i64,
}

impl InsightRecord {
    pub fn has_content(&self) -> bool {
        !self.moods.is_empty() || !self.tags.is_empty()
    }

    fn conflicts_with(&self, subject: &PlatformSubject, duration_ms: u64) -> bool {
        self.subject
            .as_deref()
            .and_then(|id| id.parse::<u64>().ok())
            .is_some_and(|id| id != subject.song_id)
            || !InsightSource::Netease.covers_audio(self.audio_ms, Some(duration_ms))
    }
}

pub fn find(
    connection: &Connection,
    identity_key: &str,
    source: InsightSource,
) -> AppResult<Option<InsightRecord>> {
    let record = connection
        .prepare_cached(
            "SELECT moods, tags, bpm, subject, audio_ms, revision, updated_at
             FROM track_insight WHERE identity_key = ?1 AND source = ?2",
        )?
        .query_row(params![identity_key, source.key()], |row| {
            Ok(InsightRecord {
                moods: decode_moods(&row.get::<_, String>(0)?),
                tags: decode_tags(&row.get::<_, String>(1)?),
                bpm: row.get(2)?,
                subject: row.get(3)?,
                audio_ms: unsigned(row, 4)?,
                revision: row.get(5)?,
                updated_at: row.get(6)?,
            })
        })
        .optional()?;
    Ok(record)
}

pub fn save(
    connection: &Connection,
    identity_key: &str,
    source: InsightSource,
    record: &InsightRecord,
) -> AppResult<()> {
    connection.execute(
        "INSERT OR REPLACE INTO track_insight
         (identity_key, source, moods, tags, bpm, subject, audio_ms, revision, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            identity_key,
            source.key(),
            encode_moods(&record.moods),
            encode_tags(&record.tags),
            record.bpm,
            record.subject,
            record
                .audio_ms
                .map(|value| i64::try_from(value).unwrap_or(i64::MAX)),
            record.revision,
            record.updated_at,
        ],
    )?;
    Ok(())
}

/// 歌词匹配可能在等待平台期间改变，只替换请求发起时看到的那份答案
pub fn save_matched_lookup(
    transaction: &Transaction<'_>,
    identity_key: &str,
    subject: &PlatformSubject,
    duration_ms: u64,
    known: Option<&InsightRecord>,
    answer: Option<&InsightRecord>,
) -> AppResult<bool> {
    let source = InsightSource::Netease;
    if find(transaction, identity_key, source)?.as_ref() != known {
        return Ok(false);
    }
    if let Some(record) = answer {
        save(transaction, identity_key, source, record)?;
    } else if known.is_some_and(|old| old.conflicts_with(subject, duration_ms)) {
        // 旧录音已不适用，新录音还没核实。留一行记着现在对应的曲目：其他设备上旧匹配的情绪
        // 同步过来时，靠它认出说的不是这首；写入时间记为 0，下次照样重查
        let unasked = InsightRecord {
            moods: Vec::new(),
            tags: Vec::new(),
            bpm: None,
            subject: Some(subject.song_id.to_string()),
            audio_ms: known.and_then(|old| old.audio_ms),
            revision: super::revision(source),
            updated_at: 0,
        };
        save(transaction, identity_key, source, &unasked)?;
    } else {
        return Ok(false);
    }
    Ok(answer.is_some_and(InsightRecord::has_content)
        || known.is_some_and(InsightRecord::has_content))
}

/// 取这些歌的合成情绪；没有记录、或两个来源都确认没有的歌不出现在结果里
pub fn read_moods(
    connection: &Connection,
    identity_keys: &[String],
    preferred: InsightSource,
) -> AppResult<HashMap<String, TrackMood>> {
    let wanted: HashSet<&str> = identity_keys.iter().map(String::as_str).collect();
    let mut candidates: HashMap<String, Vec<TrackMood>> = HashMap::new();
    let mut statement = connection
        .prepare_cached("SELECT identity_key, source, moods, tags, bpm FROM track_insight")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let key: String = row.get(0)?;
        let Some(source) = InsightSource::from_key(&row.get::<_, String>(1)?) else {
            continue;
        };
        if wanted.contains(key.as_str()) {
            candidates.entry(key).or_default().push(TrackMood {
                moods: decode_moods(&row.get::<_, String>(2)?),
                tags: decode_tags(&row.get::<_, String>(3)?),
                bpm: row.get(4)?,
                source,
                supplement: None,
            });
        }
    }
    Ok(candidates
        .into_iter()
        .filter_map(|(key, moods)| Some((key, fusion::fuse(moods, preferred)?)))
        .collect())
}

fn unsigned(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<u64>> {
    Ok(row
        .get::<_, Option<i64>>(index)?
        .and_then(|value| u64::try_from(value).ok()))
}

fn encode_moods(moods: &[MoodShare]) -> String {
    moods
        .iter()
        .map(|share| {
            let permille = (share.weight * PERMILLE).round() as i32;
            format!("{},{permille}", share.mood.key())
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// 跳过不认识的情绪后重新归一，占比之和始终为 1
fn decode_moods(text: &str) -> Vec<MoodShare> {
    let mut shares = text
        .split(';')
        .filter_map(|record| {
            let (key, permille) = record.split_once(',')?;
            Some(MoodShare {
                mood: MusicMood::from_key(key)?,
                weight: permille.parse::<i32>().ok().filter(|value| *value > 0)? as f32 / PERMILLE,
            })
        })
        .collect();
    fusion::normalize(&mut shares);
    shares
}

fn encode_tags(tags: &[String]) -> String {
    let mut kept: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.replace('\n', " ").trim().to_string();
        if !tag.is_empty() && !kept.contains(&tag) {
            kept.push(tag);
        }
    }
    kept.join("\n")
}

fn decode_tags(text: &str) -> Vec<String> {
    text.split('\n')
        .filter(|tag| !tag.trim().is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::UserDatabase;

    fn record(moods: &str, tags: &[&str]) -> InsightRecord {
        InsightRecord {
            moods: decode_moods(moods),
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            bpm: Some(137),
            subject: Some("186016".into()),
            audio_ms: Some(269_000),
            revision: 1,
            updated_at: 5,
        }
    }

    #[test]
    fn damaged_or_unknown_fragments_do_not_invalidate_the_row() {
        let shares = decode_moods("sad,300;from_the_future,500;calm,oops;;happy,100;tense,-4");
        let moods: Vec<_> = shares.iter().map(|share| share.mood).collect();
        assert_eq!(moods, [MusicMood::Sad, MusicMood::Happy]);
        assert!((shares[0].weight - 0.75).abs() < 1e-5);
        assert!(decode_moods("").is_empty());
        assert_eq!(encode_moods(&shares), "sad,750;happy,250");
        let tags = [
            "流行".to_string(),
            " a\nb ".into(),
            "流行".into(),
            " ".into(),
        ];
        assert_eq!(decode_tags(&encode_tags(&tags)), ["流行", "a b"]);
    }

    #[test]
    fn unverified_matches_discard_only_an_incompatible_platform_answer() {
        let database = UserDatabase::open_in_memory().unwrap();
        let old = record("sad,1000", &["心碎"]);
        let source = InsightSource::Netease;
        let same = PlatformSubject {
            song_id: 186016,
            direct: false,
        };
        let other = PlatformSubject {
            song_id: 7,
            direct: false,
        };
        database
            .write(|tx| {
                let check = |subject, duration| {
                    save_matched_lookup(tx, "a", subject, duration, Some(&old), None)
                };
                save(tx, "a", source, &old)?;
                save(tx, "a", InsightSource::Local, &record("happy,1000", &[]))?;
                assert!(!check(&same, 0)?);
                assert!(!check(&same, 270_500)?);
                assert_eq!(find(tx, "a", source)?.as_ref(), Some(&old));
                assert!(check(&other, 269_000)?);
                let found = read_moods(tx, &["a".into()], source)?;
                assert_eq!(found["a"].source, InsightSource::Local);
                assert!(found["a"].tags.is_empty());
                assert!(crate::insight::needs_platform_lookup(
                    find(tx, "a", source)?.as_ref(),
                    &other,
                    269_000,
                    crate::insight::EMPTY_ANSWER_TTL_MS + 1
                ));
                save(tx, "a", source, &old)?;
                assert!(check(&same, 270_501)?);
                let unasked = find(tx, "a", source)?.unwrap();
                assert!(!unasked.has_content());
                assert!(crate::insight::needs_platform_lookup(
                    Some(&unasked),
                    &same,
                    270_501,
                    crate::insight::EMPTY_ANSWER_TTL_MS + 1
                ));
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn a_late_lookup_does_not_clear_or_replace_a_concurrent_answer() {
        let database = UserDatabase::open_in_memory().unwrap();
        let old = record("sad,1000", &["心碎"]);
        let updated = record("happy,1000", &["流行"]);
        let source = InsightSource::Netease;
        let other = PlatformSubject {
            song_id: 7,
            direct: false,
        };
        let missing = InsightRecord {
            subject: Some("7".into()),
            revision: crate::insight::revision(source),
            ..record("", &[])
        };
        database
            .write(|tx| {
                save(tx, "a", source, &updated)?;
                for answer in [None, Some(&missing)] {
                    assert!(!save_matched_lookup(
                        tx,
                        "a",
                        &other,
                        269_000,
                        Some(&old),
                        answer
                    )?);
                    assert_eq!(find(tx, "a", source)?.as_ref(), Some(&updated));
                }
                assert!(save_matched_lookup(
                    tx,
                    "a",
                    &other,
                    269_000,
                    Some(&updated),
                    Some(&missing)
                )?);
                assert!(!crate::insight::needs_platform_lookup(
                    find(tx, "a", source)?.as_ref(),
                    &other,
                    269_000,
                    6
                ));
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn each_source_keeps_its_own_row_and_reading_merges_them() {
        let database = UserDatabase::open_in_memory().unwrap();
        let platform = record("sad,1000", &["流行"]);
        database
            .write(|transaction| {
                save(transaction, "a", InsightSource::Netease, &platform)?;
                save(
                    transaction,
                    "a",
                    InsightSource::Local,
                    &record("longing,1000", &[]),
                )?;
                // 再写一次覆盖，不留重复行
                save(transaction, "a", InsightSource::Netease, &platform)?;
                let nothing = InsightRecord {
                    bpm: None,
                    ..record("", &[])
                };
                save(transaction, "empty", InsightSource::Netease, &nothing)
            })
            .unwrap();
        database
            .read(|connection| {
                let stored = find(connection, "a", InsightSource::Netease)?;
                assert_eq!(stored, Some(platform));
                assert_eq!(find(connection, "b", InsightSource::Netease)?, None);
                let keys = ["a".to_string(), "empty".into(), "b".into()];
                let moods = read_moods(connection, &keys, InsightSource::Netease)?;
                assert_eq!(moods.len(), 1);
                assert_eq!(moods["a"].moods.len(), 2);
                assert!(read_moods(connection, &[], InsightSource::Netease)?.is_empty());
                Ok(())
            })
            .unwrap();
    }
}
