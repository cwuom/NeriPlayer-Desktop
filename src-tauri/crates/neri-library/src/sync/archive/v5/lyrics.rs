//! 歌词字段的线上形式和正文池
//!
//! 空串原样保留，`#哈希` 指向正文池，`=全文` 只用于超过单组上限的歌词。
//! 正文池按组存放，一组就是一个归档对象；远端已有的组原样引用，只有新歌词会编码和上传。

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::super::{compact, valid_hash, wire::invalid, ObjectRef, WriteError, WriteResult};
use super::{PoolStream, MAX_BODIES, MAX_EXPANDED_BYTES, SHARED_POOL_BYTES};
use neri_common::error::AppResult;

const SHARED: char = '#';
const INLINE: char = '=';
/// 一组正文的上限，也是单段正文能进池的上限；编码后仍放得进一个归档对象
const GROUP_BYTES: usize = 1024 * 1024;
const GROUP_BODIES: usize = 4096;
const LYRIC_FIELDS: [&str; 6] = [
    "matchedLyric",
    "matchedTranslatedLyric",
    "matchedRomanizedLyric",
    "originalLyric",
    "originalTranslatedLyric",
    "originalRomanizedLyric",
];

/// 正文的内容哈希
pub(crate) type Key = [u8; 32];

fn key_of(body: &[u8]) -> Key {
    Sha256::digest(body).into()
}

/// 统计不重复的歌词正文：V4 的正文池有条数上限，写入前就要知道对方读不读得回来
pub(crate) fn count_bodies(
    song: &Value,
    seen: &mut HashSet<Key>,
    maximum: usize,
) -> WriteResult<()> {
    for text in LYRIC_FIELDS
        .iter()
        .filter_map(|field| song[*field].as_str())
    {
        seen.insert(key_of(text.as_bytes()));
    }
    if seen.len() > maximum {
        return Err(WriteError::Capacity);
    }
    Ok(())
}

/// 空文本和缺失是两种不同的歌词状态，空文本也算有歌词
pub(super) fn has_lyric_text(song: &Value) -> bool {
    LYRIC_FIELDS.iter().any(|field| song[*field].is_string())
}

fn shared_key(reference: &str) -> AppResult<Key> {
    let mut key = Key::default();
    reference
        .strip_prefix(SHARED)
        .filter(|hash| valid_hash(hash))
        .and_then(|hash| hex::decode_to_slice(hash, &mut key).ok())
        .ok_or_else(|| invalid("invalid lyric reference"))?;
    Ok(key)
}

/// 正文池里的一组歌词，恰好是一个归档对象
#[derive(Clone)]
struct Group {
    reference: ObjectRef,
    bodies: Vec<(Key, usize)>,
}

impl Group {
    fn bytes(&self) -> usize {
        self.bodies.iter().map(|(_, size)| size).sum()
    }
}

/// 远端正文池的目录：哪段正文在哪一组
#[derive(Default)]
pub(super) struct RemotePool {
    groups: Vec<Group>,
    sizes: HashMap<Key, usize>,
}

/// 不可变的旧歌词来源引用的正文：只要来源还在，这些正文就要留在池里
#[derive(Default)]
pub(super) struct LegacyLyrics {
    pub bodies: HashSet<Key>,
    /// 这些引用全部展开后的大小
    pub expanded: usize,
}

/// 读取端：按哈希取回正文，引用必须指向池里实际存在的内容
pub(super) struct PoolReader {
    bodies: HashMap<Key, String>,
    expanded: usize,
}

impl PoolReader {
    /// `leaves` 是正文池的全部叶子；哈希由正文重新算出，清单和记录里的引用都不能冒充它
    pub fn read<'a>(
        declared: &PoolStream,
        leaves: impl Iterator<Item = (&'a ObjectRef, &'a [u8])>,
    ) -> AppResult<(Self, RemotePool)> {
        let mut pool = RemotePool::default();
        let mut bodies = HashMap::new();
        let mut remaining = declared.body_bytes as usize;
        for (reference, raw) in leaves {
            let mut group = Group {
                reference: reference.clone(),
                bodies: Vec::new(),
            };
            for body in compact::decode_bodies(raw)? {
                remaining = remaining
                    .checked_sub(body.len())
                    .ok_or_else(|| invalid("lyric pool size mismatch"))?;
                let key = key_of(&body);
                group.bodies.push((key, body.len()));
                if pool.sizes.insert(key, body.len()).is_some() {
                    return Err(invalid("duplicate lyric body"));
                }
                // 替换损坏字节会让内容与引用的哈希不符，再次发布时歌词就变了
                let text =
                    String::from_utf8(body).map_err(|_| invalid("invalid lyric body UTF-8"))?;
                bodies.insert(key, text);
            }
            if group.bodies.is_empty() {
                return Err(invalid("empty lyric group"));
            }
            pool.groups.push(group);
        }
        if remaining != 0 || bodies.len() as i64 != declared.bodies {
            return Err(invalid("lyric pool size mismatch"));
        }
        let reader = Self {
            bodies,
            expanded: 0,
        };
        Ok((reader, pool))
    }

    /// 把一条歌词记录的引用换回全文；同一段正文每引用一次都按全文大小计入展开总量
    pub fn restore(&mut self, song: &mut Value) -> AppResult<()> {
        for field in LYRIC_FIELDS {
            let Some(Value::String(value)) = song.get_mut(field) else {
                continue;
            };
            if value.is_empty() {
                continue;
            }
            if let Some(text) = value.strip_prefix(INLINE) {
                *value = text.into();
                continue;
            }
            let text = self
                .bodies
                .get(&shared_key(value)?)
                .ok_or_else(|| invalid("missing shared lyric body"))?;
            if text.len() > MAX_EXPANDED_BYTES - self.expanded {
                return Err(invalid("lyrics expand beyond the sync capacity"));
            }
            self.expanded += text.len();
            *value = text.clone();
        }
        Ok(())
    }

    /// 还原一条旧来源记录，同时记下它占用的正文
    pub fn restore_legacy(&mut self, song: &mut Value, legacy: &mut LegacyLyrics) -> AppResult<()> {
        for field in LYRIC_FIELDS {
            if let Some(reference) = song[field].as_str().filter(|text| text.starts_with(SHARED)) {
                legacy.bodies.insert(shared_key(reference)?);
            }
        }
        let before = self.expanded;
        self.restore(song)?;
        legacy.expanded += self.expanded - before;
        Ok(())
    }
}

/// 写入端：同一段文本只进池一次，远端已有的正文不再编码
pub(crate) struct PoolWriter<'a> {
    remote: &'a RemotePool,
    /// 远端没有的正文，按第一次出现的顺序
    fresh: Vec<(Key, String)>,
    used: HashSet<Key>,
    bytes: usize,
    expanded: usize,
}

impl<'a> PoolWriter<'a> {
    pub fn new(remote: &'a RemotePool) -> Self {
        Self {
            remote,
            fresh: Vec::new(),
            used: HashSet::new(),
            bytes: 0,
            expanded: 0,
        }
    }

    /// 把一首歌的歌词全文换成引用
    pub fn share(&mut self, song: &mut Value) -> WriteResult<()> {
        for field in LYRIC_FIELDS {
            let Some(Value::String(text)) = song.get_mut(field) else {
                continue;
            };
            if text.is_empty() {
                continue;
            }
            if text.len() > GROUP_BYTES {
                text.insert(0, INLINE);
                continue;
            }
            self.expand(text.len())?;
            let key = key_of(text.as_bytes());
            if self.mark(key, text.len())? && !self.remote.sizes.contains_key(&key) {
                self.fresh.push((key, std::mem::take(text)));
            }
            *text = format!("{SHARED}{}", hex::encode(key));
        }
        Ok(())
    }

    /// 旧来源的记录原样沿用，只需要保证它指向的正文仍在池里
    pub fn retain(&mut self, legacy: &LegacyLyrics) -> WriteResult<()> {
        for key in &legacy.bodies {
            self.mark(*key, self.remote.sizes[key])?;
        }
        self.expand(legacy.expanded)
    }

    /// 读取端会按引用次数累计展开后的大小，写出前就要保证对方读得回来
    fn expand(&mut self, bytes: usize) -> WriteResult<()> {
        if bytes > MAX_EXPANDED_BYTES - self.expanded {
            return Err(WriteError::Capacity);
        }
        self.expanded += bytes;
        Ok(())
    }

    /// 返回这段正文是不是第一次用到
    fn mark(&mut self, key: Key, size: usize) -> WriteResult<bool> {
        if !self.used.insert(key) {
            return Ok(false);
        }
        if size > SHARED_POOL_BYTES - self.bytes || self.used.len() > MAX_BODIES as usize {
            return Err(WriteError::Capacity);
        }
        self.bytes += size;
        Ok(true)
    }

    fn live_bytes(&self, group: &Group) -> usize {
        group
            .bodies
            .iter()
            .filter(|(key, _)| self.used.contains(key))
            .map(|(_, size)| size)
            .sum()
    }

    /// 决定哪些旧组原样保留，其余的取出仍在用的正文重排
    ///
    /// 不再引用的正文先留在旧组里，过半时才重排那一组。小组按大小翻倍合并，
    /// 每段正文只会被重写很少几次，组数也不会随同步次数一直增长。
    fn plan(&self) -> (Vec<&'a Group>, Vec<&'a Group>) {
        let fresh: usize = self.fresh.iter().map(|(_, body)| body.len()).sum();
        let (mut kept, mut repacked): (Vec<_>, Vec<_>) = self
            .remote
            .groups
            .iter()
            .partition(|group| self.live_bytes(group) * 2 >= group.bytes());
        let dead = |group: &Group| group.bytes() - self.live_bytes(group);

        // 无用正文也占对方的读取容量，放不下时从浪费最多的组开始整理
        let mut bytes = self.bytes + kept.iter().map(|group| dead(group)).sum::<usize>();
        let dead_bodies = |group: &Group| {
            let used = |(key, _): &&(Key, usize)| !self.used.contains(key);
            group.bodies.iter().filter(used).count()
        };
        let mut bodies =
            self.used.len() + kept.iter().map(|group| dead_bodies(group)).sum::<usize>();
        let mut wasteful = kept.clone();
        wasteful.sort_by_key(|group| std::cmp::Reverse(dead(group)));
        let mut moved = HashSet::new();
        for group in wasteful {
            if bytes <= SHARED_POOL_BYTES && bodies <= MAX_BODIES as usize {
                break;
            }
            bytes -= dead(group);
            bodies -= dead_bodies(group);
            moved.insert(group.reference.hash.as_str());
            repacked.push(group);
        }

        let live: usize = repacked.iter().map(|group| self.live_bytes(group)).sum();
        let mut tail = (live + fresh) % GROUP_BYTES;
        let mut smallest = kept.clone();
        smallest.retain(|group| !moved.contains(group.reference.hash.as_str()));
        smallest.sort_by_key(|group| group.bytes());
        for group in smallest {
            if group.bytes() > 2 * tail || tail + group.bytes() > GROUP_BYTES {
                break;
            }
            tail += self.live_bytes(group);
            moved.insert(group.reference.hash.as_str());
            repacked.push(group);
        }
        kept.retain(|group| !moved.contains(group.reference.hash.as_str()));
        (kept, repacked)
    }

    /// 写出正文池的全部叶子；`read` 取回远端一组的原始字节，`store` 写出新的一组
    pub fn publish(
        self,
        read: &mut dyn FnMut(&ObjectRef) -> AppResult<Vec<u8>>,
        store: &mut dyn FnMut(&[u8]) -> AppResult<ObjectRef>,
    ) -> AppResult<Vec<(ObjectRef, PoolSize)>> {
        let (kept, repacked) = self.plan();
        let mut moved = Vec::new();
        for group in repacked {
            for (body, (key, _)) in compact::decode_bodies(&read(&group.reference)?)?
                .into_iter()
                .zip(&group.bodies)
            {
                if self.used.contains(key) {
                    moved.push(body);
                }
            }
        }
        let mut leaves: Vec<_> = kept
            .into_iter()
            .map(|group| {
                let size = PoolSize {
                    bodies: group.bodies.len(),
                    bytes: group.bytes(),
                };
                (group.reference.clone(), size)
            })
            .collect();
        let bodies = moved
            .iter()
            .map(Vec::as_slice)
            .chain(self.fresh.iter().map(|(_, body)| body.as_bytes()));
        for group in grouped(bodies) {
            let size = PoolSize {
                bodies: group.len(),
                bytes: group.iter().map(|body| body.len()).sum(),
            };
            leaves.push((store(&compact::encode_bodies(&group))?, size));
        }
        Ok(leaves)
    }
}

/// 一组正文的数量和大小，清单里记的是全部组的总和
pub(super) struct PoolSize {
    pub bodies: usize,
    pub bytes: usize,
}

fn grouped<'a>(bodies: impl Iterator<Item = &'a [u8]>) -> Vec<Vec<&'a [u8]>> {
    let mut groups: Vec<Vec<&[u8]>> = Vec::new();
    let mut bytes = 0;
    for body in bodies {
        match groups.last_mut() {
            Some(group) if bytes + body.len() <= GROUP_BYTES && group.len() < GROUP_BODIES => {
                group.push(body);
                bytes += body.len();
            }
            _ => {
                groups.push(vec![body]);
                bytes = body.len();
            }
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_distinct_bodies_count_towards_the_v4_pool() {
        let mut seen = HashSet::new();
        let song =
            json!({"matchedLyric": "一", "originalLyric": "二", "matchedTranslatedLyric": null});
        for _ in 0..3 {
            assert!(count_bodies(&song, &mut seen, 2).is_ok());
        }
        assert!(matches!(
            count_bodies(&json!({"originalLyric": "三"}), &mut seen, 2),
            Err(WriteError::Capacity)
        ));
    }

    /// 读取时仍接受 256 MiB，写入只到手机读得了的 128 MiB
    #[test]
    fn the_pool_never_outgrows_what_a_phone_can_read() {
        let remote = RemotePool::default();
        let mut pool = PoolWriter::new(&remote);
        pool.bytes = SHARED_POOL_BYTES - 3;
        assert!(pool.share(&mut json!({"matchedLyric": "歌"})).is_ok());
        assert!(pool.share(&mut json!({"originalLyric": "歌"})).is_ok());
        assert!(matches!(
            pool.share(&mut json!({"matchedLyric": "词"})),
            Err(WriteError::Capacity)
        ));
    }
}
