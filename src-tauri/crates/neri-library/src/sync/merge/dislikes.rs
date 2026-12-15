//! 「不喜欢」名单合并：与 Android SyncDislikeMergePolicy 同一套规则
//!
//! 桌面端没有这份名单的界面，只负责在同步时保留并合并。排序和裁剪也必须与 Android 一致，
//! 否则两端会反复改写对方的结果

use std::cmp::Reverse;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::*;

const ENTRIES: &str = "dislikeEntries";
const DELETIONS: &str = "dislikeDeletions";
const KIND_SONG: &str = "SONG";
const KIND_ARTIST: &str = "ARTIST";
const MAX_SONG_ENTRIES: usize = 1_000;
const MAX_ARTIST_ENTRIES: usize = 200;
const MAX_DELETIONS: usize = 2_000;
const MAX_MERGE_DELETIONS: usize = 2 * (MAX_SONG_ENTRIES + MAX_ARTIST_ENTRIES);

/// （kind, key）
type Identity = (String, String);

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Entry {
    key: String,
    kind: String,
    suppress_count: Option<i32>,
    suppress_used: i32,
    block_until_ms: Option<i64>,
    permanent: bool,
    created_at_ms: i64,
    updated_at_ms: i64,
    title: Option<String>,
    subtitle: Option<String>,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            key: String::new(),
            kind: KIND_SONG.into(),
            suppress_count: None,
            suppress_used: 0,
            block_until_ms: None,
            permanent: false,
            created_at_ms: 0,
            updated_at_ms: 0,
            title: None,
            subtitle: None,
        }
    }
}

impl Entry {
    fn identity(&self) -> Identity {
        (self.kind.clone(), self.key.clone())
    }

    fn revision(&self) -> i64 {
        if self.updated_at_ms > 0 {
            self.updated_at_ms
        } else {
            self.created_at_ms
        }
    }

    fn policy(&self) -> (bool, Option<i32>, Option<i64>) {
        (self.permanent, self.suppress_count, self.block_until_ms)
    }

    fn order(&self) -> impl Ord {
        (
            self.revision(),
            self.created_at_ms,
            self.permanent,
            self.block_until_ms.unwrap_or(-1),
            self.suppress_count.unwrap_or(-1),
            // 缺失值和显式写入的兜底值相同时仍需确定顺序
            self.block_until_ms,
            self.suppress_count,
            self.updated_at_ms,
        )
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Deletion {
    key: String,
    kind: String,
    deleted_at: i64,
}

impl Default for Deletion {
    fn default() -> Self {
        Self {
            key: String::new(),
            kind: KIND_SONG.into(),
            deleted_at: 0,
        }
    }
}

/// 收敛扩展段里的「不喜欢」名单；两端的条目与墓碑须已拼接在同一段内
///
/// 无法识别的内容原样留给归档校验拒绝，不在这里丢弃
pub(super) fn converge_dislikes(extensions: &mut Map<String, Value>) {
    if !extensions.contains_key(ENTRIES) && !extensions.contains_key(DELETIONS) {
        return;
    }
    let (Some(entries), Some(deletions)) = (
        section::<Entry>(extensions, ENTRIES),
        section::<Deletion>(extensions, DELETIONS),
    ) else {
        return;
    };
    let (entries, deletions) = merge(entries, deletions);
    extensions.insert(ENTRIES.into(), serde_json::json!(entries));
    extensions.insert(DELETIONS.into(), serde_json::json!(deletions));
}

fn section<T: serde::de::DeserializeOwned>(
    extensions: &Map<String, Value>,
    name: &str,
) -> Option<Vec<T>> {
    match extensions.get(name) {
        Some(value) => serde_json::from_value(value.clone()).ok(),
        None => Some(Vec::new()),
    }
}

fn merge(entries: Vec<Entry>, deletions: Vec<Deletion>) -> (Vec<Entry>, Vec<Deletion>) {
    let input_keys: HashSet<Identity> = entries.iter().map(Entry::identity).collect();
    let mut tombstones = BTreeMap::new();
    for deletion in deletions {
        bury(&mut tombstones, deletion);
    }

    let mut groups: HashMap<Identity, Vec<Entry>> = HashMap::new();
    for entry in entries {
        let identity = entry.identity();
        let deleted = tombstones
            .get(&identity)
            .is_some_and(|deleted_at| entry.revision() < *deleted_at);
        if valid_identity(&identity) && !deleted {
            groups.entry(identity).or_default().push(entry);
        }
    }
    let merged = groups.into_values().filter_map(merge_revisions).collect();
    let (entries, evicted) = partition_by_capacity(merged);

    // 超出容量被挤掉的条目也要留下墓碑，否则下次会从另一端复活
    for entry in evicted {
        let deleted_at = entry.revision().saturating_add(1);
        bury(
            &mut tombstones,
            Deletion {
                key: entry.key,
                kind: entry.kind,
                deleted_at,
            },
        );
    }
    let deletions = prune_tombstones(tombstones, &entries, &input_keys);
    (entries, deletions)
}

fn valid_identity((kind, key): &Identity) -> bool {
    !key.trim().is_empty() && matches!(kind.as_str(), KIND_SONG | KIND_ARTIST)
}

fn bury(tombstones: &mut BTreeMap<Identity, i64>, deletion: Deletion) {
    let identity = (deletion.kind, deletion.key);
    if valid_identity(&identity) {
        tombstones
            .entry(identity)
            .and_modify(|deleted_at| *deleted_at = (*deleted_at).max(deletion.deleted_at))
            .or_insert(deletion.deleted_at);
    }
}

/// 同一条目取最新修订；修订时间相同时已用次数与展示文字取较大者
fn merge_revisions(group: Vec<Entry>) -> Option<Entry> {
    let winner = group.iter().max_by_key(|entry| entry.order())?.clone();
    let same_revision = || {
        group
            .iter()
            .filter(|entry| entry.revision() == winner.revision())
    };
    let largest_text = |text: fn(&Entry) -> &Option<String>| {
        same_revision()
            .filter_map(|entry| text(entry).clone())
            .max_by_key(|value| utf16(value))
    };
    Some(Entry {
        suppress_used: same_revision()
            .filter(|entry| entry.policy() == winner.policy())
            .map(|entry| entry.suppress_used)
            .max()
            .unwrap_or(winner.suppress_used),
        title: largest_text(|entry| &entry.title),
        subtitle: largest_text(|entry| &entry.subtitle),
        ..winner.clone()
    })
}

/// 按类型、标记时间排序，每类只保留最近标记的条目
fn partition_by_capacity(mut entries: Vec<Entry>) -> (Vec<Entry>, Vec<Entry>) {
    entries
        .sort_by_cached_key(|entry| (entry.kind.clone(), entry.created_at_ms, utf16(&entry.key)));
    let (artists, songs): (Vec<_>, Vec<_>) = entries
        .into_iter()
        .partition(|entry| entry.kind == KIND_ARTIST);
    let mut retained = Vec::new();
    let mut evicted = Vec::new();
    for (mut items, capacity) in [(artists, MAX_ARTIST_ENTRIES), (songs, MAX_SONG_ENTRIES)] {
        let kept = items.split_off(items.len().saturating_sub(capacity));
        evicted.append(&mut items);
        retained.extend(kept);
    }
    (retained, evicted)
}

/// 去掉已被重新标记的墓碑，超出上限时优先保留本次合并用得到的
fn prune_tombstones(
    tombstones: BTreeMap<Identity, i64>,
    entries: &[Entry],
    input_keys: &HashSet<Identity>,
) -> Vec<Deletion> {
    let revisions: HashMap<Identity, i64> = entries
        .iter()
        .map(|entry| (entry.identity(), entry.revision()))
        .collect();
    let relevant = tombstones
        .keys()
        .filter(|identity| input_keys.contains(identity))
        .count();
    let mut kept: Vec<_> = tombstones
        .into_iter()
        .filter(|(identity, deleted_at)| {
            revisions
                .get(identity)
                .is_none_or(|revision| revision <= deleted_at)
        })
        .collect();
    kept.sort_by_cached_key(|(identity, deleted_at)| {
        let (kind, key) = identity;
        (
            !input_keys.contains(identity),
            Reverse(*deleted_at),
            utf16(key),
            kind.clone(),
        )
    });
    kept.truncate(relevant.clamp(MAX_DELETIONS, MAX_MERGE_DELETIONS));
    kept.sort_by_cached_key(|((kind, key), _)| (kind.clone(), utf16(key)));
    kept.into_iter()
        .map(|((kind, key), deleted_at)| Deletion {
            key,
            kind,
            deleted_at,
        })
        .collect()
}

/// Kotlin 按 UTF-16 码元比较字符串，含 emoji 的 key 与 Rust 的码点顺序不同
fn utf16(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}
