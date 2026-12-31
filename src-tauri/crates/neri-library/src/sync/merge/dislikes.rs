//! 「不喜欢」名单合并：与 Android SyncDislikeMergePolicy 同一套规则
//!
//! 排序和裁剪也必须与 Android 一致，否则两端会反复改写对方的结果

use std::cmp::Reverse;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use neri_common::error::{AppError, AppResult};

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

/// 名单条目，字段与 Android SyncDislikeEntry 一致
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DislikeEntry {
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

impl Default for DislikeEntry {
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

impl DislikeEntry {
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

    /// 三项策略都没有的旧条目按永久屏蔽处理
    fn is_blocking_at(&self, now: i64) -> bool {
        self.permanent
            || (self
                .suppress_count
                .is_none_or(|count| self.suppress_used < count)
                && self.block_until_ms.is_none_or(|until| now < until))
    }

    /// 计次期间对方可能改过处理方式，修订不同就不是同一条规则
    fn same_revision(&self, other: &Self) -> bool {
        self.identity() == other.identity()
            && self.revision() == other.revision()
            && self.policy() == other.policy()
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

impl Deletion {
    fn identity(&self) -> Identity {
        (self.kind.clone(), self.key.clone())
    }
}

/// 名单里的歌曲和歌手条目。读不懂的单条跳过，不影响其余条目
pub fn dislikes(extensions: &Map<String, Value>) -> Vec<DislikeEntry> {
    extensions
        .get(ENTRIES)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| DislikeEntry::deserialize(entry).ok())
        .filter(|entry| valid_identity(&entry.identity()))
        .collect()
}

/// 把一位歌手加进名单。返回名单是否有变化
pub fn mark_disliked_artist(
    extensions: &mut Map<String, Value>,
    key: &str,
    name: &str,
    now: i64,
) -> AppResult<bool> {
    mark(extensions, new_entry(KIND_ARTIST, key, name, "", now))
}

/// 把一首歌加进名单，歌名和歌手只用来在手机的名单页里显示。返回名单是否有变化
pub fn mark_disliked_song(
    extensions: &mut Map<String, Value>,
    key: &str,
    title: &str,
    artist: &str,
    now: i64,
) -> AppResult<bool> {
    mark(extensions, new_entry(KIND_SONG, key, title, artist, now))
}

/// 旧版只存在本机的歌曲名单并进来，`keys` 从旧到新。旧名单没有歌名，也没有标记时间
pub fn import_disliked_songs(
    extensions: &mut Map<String, Value>,
    keys: &[String],
    now: i64,
) -> AppResult<bool> {
    edit(extensions, |entries, deletions| {
        let mut changed = false;
        for (age, key) in (0_i64..).zip(keys.iter().rev()) {
            // 名单超出容量时淘汰最早标记的，先后顺序要留住
            let entry = new_entry(KIND_SONG, key, "", "", now.saturating_sub(age));
            changed |= push_mark(entries, deletions, entry);
        }
        changed
    })
}

/// 桌面端新标记的一律永久屏蔽
fn new_entry(kind: &str, key: &str, title: &str, subtitle: &str, now: i64) -> DislikeEntry {
    let text = |value: &str| Some(value.trim().to_string()).filter(|value| !value.is_empty());
    DislikeEntry {
        key: key.trim().into(),
        kind: kind.into(),
        permanent: true,
        created_at_ms: now,
        updated_at_ms: now,
        title: text(title),
        subtitle: text(subtitle),
        ..Default::default()
    }
}

fn mark(extensions: &mut Map<String, Value>, entry: DislikeEntry) -> AppResult<bool> {
    if !valid_identity(&entry.identity()) {
        return Err(AppError::Other("Dislike key is empty".into()));
    }
    edit(extensions, |entries, deletions| {
        push_mark(entries, deletions, entry)
    })
}

/// 对齐 Android DislikedSongRepository.toggle，已经在名单里的保持原样
fn push_mark(
    entries: &mut Vec<DislikeEntry>,
    deletions: &[Deletion],
    mut entry: DislikeEntry,
) -> bool {
    let identity = entry.identity();
    if !valid_identity(&identity) || entries.iter().any(|item| item.identity() == identity) {
        return false;
    }
    // 墓碑可能来自时钟更快的设备，重新标记要比它新，否则下次同步又会被删掉
    entry.updated_at_ms = deletions
        .iter()
        .filter(|deletion| deletion.identity() == identity)
        .map(|deletion| deletion.deleted_at.saturating_add(1))
        .fold(entry.updated_at_ms, i64::max);
    entries.push(entry);
    true
}

/// 把歌手移出名单。返回名单是否有变化
pub fn unmark_disliked_artists(
    extensions: &mut Map<String, Value>,
    keys: &[String],
    now: i64,
) -> AppResult<bool> {
    unmark(extensions, KIND_ARTIST, keys, now)
}

/// 把歌曲移出名单。返回名单是否有变化
pub fn unmark_disliked_songs(
    extensions: &mut Map<String, Value>,
    keys: &[String],
    now: i64,
) -> AppResult<bool> {
    unmark(extensions, KIND_SONG, keys, now)
}

/// 移出名单时留下墓碑，否则会从另一台设备复活
fn unmark(
    extensions: &mut Map<String, Value>,
    kind: &str,
    keys: &[String],
    now: i64,
) -> AppResult<bool> {
    edit(extensions, |entries, deletions| {
        let (removed, kept): (Vec<_>, Vec<_>) = std::mem::take(entries)
            .into_iter()
            .partition(|entry| entry.kind == kind && keys.contains(&entry.key));
        *entries = kept;
        let changed = !removed.is_empty();
        deletions.extend(removed.into_iter().map(|entry| Deletion {
            deleted_at: now.max(entry.revision().saturating_add(1)),
            key: entry.key,
            kind: entry.kind,
        }));
        changed
    })
}

/// 一批歌被采用后记一次跳过（对齐 Android DislikedSongRepository.recordBatchOutcome）。
/// `rejected` 是这批里拦下过歌的计次条目；`released` 是次数已用完、这次放行了歌的条目，
/// 已用次数记到上限 + 1 表示提示过。返回需要提示的条目；计次不刷新修改时间
pub fn record_dislike_outcome(
    extensions: &mut Map<String, Value>,
    rejected: &[DislikeEntry],
    released: &[DislikeEntry],
    now: i64,
) -> AppResult<(bool, Vec<DislikeEntry>)> {
    let mut announced = Vec::new();
    let changed = edit(extensions, |entries, _| {
        let mut changed = false;
        for entry in entries.iter_mut() {
            let Some(count) = entry.suppress_count else {
                continue;
            };
            let listed = |list: &[DislikeEntry]| list.iter().any(|item| item.same_revision(entry));
            if listed(rejected) && entry.is_blocking_at(now) {
                entry.suppress_used = entry.suppress_used.saturating_add(1);
                changed = true;
            } else if listed(released) && entry.suppress_used == count {
                entry.suppress_used = count.saturating_add(1);
                announced.push(entry.clone());
                changed = true;
            }
        }
        changed
    })?;
    Ok((changed, announced))
}

/// 本机修改名单；名单读不懂时报错而不是覆盖，免得丢掉别的设备写的条目
fn edit(
    extensions: &mut Map<String, Value>,
    update: impl FnOnce(&mut Vec<DislikeEntry>, &mut Vec<Deletion>) -> bool,
) -> AppResult<bool> {
    let (Some(mut entries), Some(mut deletions)) = (
        section::<DislikeEntry>(extensions, ENTRIES),
        section::<Deletion>(extensions, DELETIONS),
    ) else {
        return Err(AppError::Other("Dislike list is not readable".into()));
    };
    if !update(&mut entries, &mut deletions) {
        return Ok(false);
    }
    store(extensions, merge(entries, deletions));
    Ok(true)
}

/// 收敛扩展段里的「不喜欢」名单；两端的条目与墓碑须已拼接在同一段内
///
/// 无法识别的内容原样留给归档校验拒绝，不在这里丢弃
pub(super) fn converge_dislikes(extensions: &mut Map<String, Value>) {
    if !extensions.contains_key(ENTRIES) && !extensions.contains_key(DELETIONS) {
        return;
    }
    let (Some(entries), Some(deletions)) = (
        section::<DislikeEntry>(extensions, ENTRIES),
        section::<Deletion>(extensions, DELETIONS),
    ) else {
        return;
    };
    store(extensions, merge(entries, deletions));
}

fn store(
    extensions: &mut Map<String, Value>,
    (entries, deletions): (Vec<DislikeEntry>, Vec<Deletion>),
) {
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

fn merge(
    entries: Vec<DislikeEntry>,
    deletions: Vec<Deletion>,
) -> (Vec<DislikeEntry>, Vec<Deletion>) {
    let input_keys: HashSet<Identity> = entries.iter().map(DislikeEntry::identity).collect();
    let mut tombstones = BTreeMap::new();
    for deletion in deletions {
        bury(&mut tombstones, deletion);
    }

    let mut groups: HashMap<Identity, Vec<DislikeEntry>> = HashMap::new();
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
fn merge_revisions(group: Vec<DislikeEntry>) -> Option<DislikeEntry> {
    let winner = group.iter().max_by_key(|entry| entry.order())?.clone();
    let same_revision = || {
        group
            .iter()
            .filter(|entry| entry.revision() == winner.revision())
    };
    let largest_text = |text: fn(&DislikeEntry) -> &Option<String>| {
        same_revision()
            .filter_map(|entry| text(entry).clone())
            .max_by_key(|value| utf16(value))
    };
    Some(DislikeEntry {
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
fn partition_by_capacity(mut entries: Vec<DislikeEntry>) -> (Vec<DislikeEntry>, Vec<DislikeEntry>) {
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
    entries: &[DislikeEntry],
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
