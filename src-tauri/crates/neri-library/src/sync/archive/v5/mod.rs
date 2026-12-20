//! V5 归档：只发布相对远端的改动，上传量跟着改动走，不跟着曲库走
//!
//! - 记录是一份基线加一个补丁，补丁够小就一直复用基线；
//! - 歌词正文分组存放，每段正文整份归档只存一次，新歌词只追加新的一组；
//! - 旧歌词来源不可变，原样沿用远端那一份。
//!
//! 清单字段以 Android 的 SyncArchiveV5Format 为准。归档对象、索引树和紧凑记录流沿用 V4 的格式，
//! 缓存与上传去重也继续按内容哈希复用。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::path::Path;
use std::sync::LazyLock;

use prost::Message;
use serde_json::Value;

use super::{
    compact, content_chunks, decompress, digest, encode_header, index_root,
    legacy_candidate_values, object_path, proto_decode, read_leaves, read_legacy_records,
    read_records, store_object, tree_of, valid_hash, validate_archive_wire, validate_header,
    validate_stream, wire, write_envelope, write_legacy_records, write_records, Fetched,
    LoadedArchive, ObjectRef, PreparedArchive, Records, Stream, WriteBudget, WriteResult,
    LEGACY_CANDIDATES, LYRIC_RECORD, MAX_LEAF_BYTES, MIN_CHUNK_BYTES, OBJECT_FORMAT,
    RECORD_FRAME_BYTES, V5_MAGIC,
};
use crate::sync::merge;
use crate::sync::models::SyncData;
use neri_common::error::AppResult;
use wire::{invalid, ObjectBudget};

mod lyrics;
mod patch;
use lyrics::{has_lyric_text, LegacyLyrics, PoolReader, PoolWriter, RemotePool};

const PROTOCOL: i32 = 5;
const SCHEMA: i32 = 1;
const MIB: i64 = 1024 * 1024;

// 桌面端把整份归档放进内存，所以上限按内存占用取值，同时不低于 Android 能写出的规模：
// 它的元数据最多 128 MiB / 1,048,576 个对象，播放统计按页读写、不计入总量，主记录要为统计留余量
const MAX_MAIN_BYTES: i64 = 512 * MIB;
const MAX_RECORDS: i64 = 2_097_152;
const MAX_OBJECTS: usize = 4_194_304;
/// 一条紧凑流解压后的大小，正常写出的流不会比原始记录大多少
const MAX_PACKED_BYTES: i64 = 1024 * MIB;
const POOL_SLACK_BYTES: i64 = 4 * MIB;
const RECORD_SLACK_BYTES: i64 = 8 * POOL_SLACK_BYTES;
/// 补丁里每个操作最多占用的字节
const OPERATION_BYTES: i64 = 10;

// 以下与 Android SyncArchiveV5Format 相同：旧歌词来源不可变，写出去就要保证各端都能读取
const MAX_LEGACY_BYTES: i64 = 256 * MIB;
const MAX_POOL_BYTES: i64 = 256 * MIB;
const MAX_BODIES: i64 = 524_288;
/// 手机最多读取 128 MiB 歌词正文（Android SyncArchiveExpandedLimits），写得更多手机就无法同步
const SHARED_POOL_BYTES: usize = 128 * MIB as usize;

/// 基线的分块至少这么大：块越小，歌名和封面地址越难共用压缩字典
const BASE_CHUNK_BYTES: usize = MIB as usize;
const MIN_PATCH_LIMIT: u64 = 8 * 1024;
const PATCH_UNIT: u64 = 2 * 1024;
/// 记录压缩后通常只剩三分之一到五分之一，原始补丁超出这个倍数就不必再压缩比较
const MAX_PATCH_RATIO: u64 = 16;

static EMPTY_POOL: LazyLock<RemotePool> = LazyLock::new(RemotePool::default);

/// 一条自成一体的紧凑记录流。
/// `required` 字段即使是零也会写出，Kotlin 端把没有默认值的字段视为必填
#[derive(Clone, PartialEq, Message)]
struct RecordStream {
    #[prost(message, required, tag = "1")]
    stream: Stream,
    #[prost(int64, required, tag = "2")]
    records: i64,
    #[prost(int64, required, tag = "3")]
    raw_bytes: i64,
    #[prost(string, required, tag = "4")]
    raw_hash: String,
}

/// 基线加补丁；总数和哈希描述打完补丁之后的记录
#[derive(Clone, PartialEq, Message)]
struct MainRecords {
    #[prost(message, required, tag = "1")]
    base: RecordStream,
    #[prost(message, required, tag = "2")]
    patch: Stream,
    #[prost(int64, required, tag = "3")]
    records: i64,
    #[prost(int64, required, tag = "4")]
    raw_bytes: i64,
    #[prost(string, required, tag = "5")]
    raw_hash: String,
}

#[derive(Clone, PartialEq, Message)]
struct PoolStream {
    #[prost(message, required, tag = "1")]
    stream: Stream,
    #[prost(int64, required, tag = "2")]
    bodies: i64,
    #[prost(int64, required, tag = "3")]
    body_bytes: i64,
}

#[derive(Clone, PartialEq, Message)]
struct Manifest {
    #[prost(int32, required, tag = "1")]
    protocol: i32,
    #[prost(int32, required, tag = "2")]
    schema: i32,
    #[prost(bytes = "vec", required, tag = "3")]
    header: Vec<u8>,
    #[prost(message, required, tag = "4")]
    main: MainRecords,
    #[prost(message, required, tag = "5")]
    legacy: RecordStream,
    #[prost(message, required, tag = "6")]
    pool: PoolStream,
    #[prost(string, optional, tag = "7")]
    publication_id: Option<String>,
}

fn validate_totals(records: i64, raw_bytes: i64, raw_hash: &str, maximum: i64) -> AppResult<()> {
    if !(0..=maximum).contains(&raw_bytes) {
        return Err(invalid("record stream exceeds budget"));
    }
    let most_records = MAX_RECORDS.min(raw_bytes / RECORD_FRAME_BYTES as i64);
    if !(0..=most_records).contains(&records) || !valid_hash(raw_hash) {
        return Err(invalid("invalid record stream"));
    }
    // 声明零条却带着内容的来源会被当成空来源丢弃
    if records == 0 && (raw_bytes != 0 || raw_hash != digest(&[])) {
        return Err(invalid("invalid empty record stream"));
    }
    Ok(())
}

/// 紧凑流最坏情况只比原始数据多出字典和帧头，声明更大的流说明清单不可信
fn validate_packed(packed: i64, original: i64, slack: i64) -> AppResult<()> {
    if packed > (original * 8 + slack).min(MAX_PACKED_BYTES) {
        return Err(invalid("compact streams exceed budget"));
    }
    Ok(())
}

impl RecordStream {
    fn validate(&self, maximum: i64) -> AppResult<()> {
        validate_totals(self.records, self.raw_bytes, &self.raw_hash, maximum)?;
        validate_stream(&self.stream)?;
        validate_packed(self.stream.raw_bytes, self.raw_bytes, RECORD_SLACK_BYTES)
    }
}

impl MainRecords {
    fn validate(&self) -> AppResult<()> {
        self.base.validate(MAX_MAIN_BYTES)?;
        validate_totals(self.records, self.raw_bytes, &self.raw_hash, MAX_MAIN_BYTES)?;
        validate_stream(&self.patch)?;
        if self.patch.root.is_none() && !self.is_base() {
            return Err(invalid("records differ from the base without a patch"));
        }
        // 结果只能来自基线和补丁，补丁只含操作和插入的记录，两个方向都能在下载前算出上界
        let operations = (self.base.records + self.records + 1) * OPERATION_BYTES;
        if self.patch.raw_bytes > operations + self.raw_bytes
            || self.raw_bytes > self.base.raw_bytes + self.patch.raw_bytes
        {
            return Err(invalid("patch does not match its records"));
        }
        Ok(())
    }

    fn is_base(&self) -> bool {
        self.records == self.base.records
            && self.raw_bytes == self.base.raw_bytes
            && self.raw_hash == self.base.raw_hash
    }
}

impl PoolStream {
    fn validate(&self) -> AppResult<()> {
        validate_stream(&self.stream)?;
        if !(0..=MAX_POOL_BYTES).contains(&self.body_bytes)
            || !(self.stream.chunks..=MAX_BODIES.min(self.body_bytes)).contains(&self.bodies)
        {
            return Err(invalid("lyric pool exceeds budget"));
        }
        validate_packed(self.stream.raw_bytes, self.body_bytes, POOL_SLACK_BYTES)
    }
}

fn validate(manifest: &Manifest) -> AppResult<()> {
    if manifest.protocol != PROTOCOL || manifest.schema != SCHEMA {
        return Err(invalid("unsupported or missing protocol/schema version"));
    }
    validate_header(&manifest.header)?;
    manifest.main.validate()?;
    manifest.legacy.validate(MAX_LEGACY_BYTES)?;
    manifest.pool.validate()
}

fn read_manifest(raw: &[u8]) -> AppResult<Manifest> {
    validate_archive_wire(raw, "v5")?;
    let manifest: Manifest = proto_decode(raw)?;
    validate(&manifest)?;
    Ok(manifest)
}

fn write_manifest(manifest: &Manifest) -> AppResult<Vec<u8>> {
    validate(manifest)?;
    write_envelope(V5_MAGIC, &manifest.encode_to_vec())
}

/// 读到的远端 V5 归档，是下一次发布的基准：没有变化的部分直接引用它已有的对象
pub struct RemoteArchive {
    manifest: Manifest,
    /// 全部归档对象，保持压缩状态；再次发布时不重新编码，字节也不会因压缩库版本而改变
    objects: HashMap<String, (ObjectRef, Vec<u8>)>,
    /// 按原始内容查对象，内容相同就不必再压缩
    originals: HashMap<(String, bool), String>,
    /// 基线的叶子，按顺序排列；只在比较时解开，两次同步之间不占内存
    base: Vec<String>,
    base_paths: HashSet<String>,
    patch_paths: HashSet<String>,
    legacy_paths: HashSet<String>,
    legacy_lyrics: LegacyLyrics,
    /// 旧歌词来源解码出的对象数；它每次都随归档重新发布，与主记录共用读取端的上限
    legacy_objects: usize,
    pool: RemotePool,
}

impl RemoteArchive {
    /// 补丁压缩后超过这个大小就重写基线。补丁每次都要整份重传，基线越大越值得多留一阵，
    /// 取两者乘积的平方根，长期平均下来的上传量最小
    fn patch_limit(&self) -> u64 {
        let base: usize = self
            .base_paths
            .iter()
            .map(|path| self.objects[path].1.len())
            .sum();
        (base as u64 * PATCH_UNIT).isqrt().max(MIN_PATCH_LIMIT)
    }

    fn base(&self) -> AppResult<Vec<u8>> {
        let mut packed = Vec::with_capacity(self.manifest.main.base.stream.raw_bytes as usize);
        for path in &self.base {
            packed.extend(self.raw(path)?);
        }
        unpack(&self.manifest.main.base, &packed)
    }

    fn raw(&self, path: &str) -> AppResult<Vec<u8>> {
        let (reference, compressed) = &self.objects[path];
        decompress(
            compressed,
            reference.raw_bytes as usize,
            MAX_LEAF_BYTES,
            super::COMPACT_WINDOW,
        )
    }
}

/// 已经编码、尚未压缩的一份 V5 归档
pub(super) struct Draft<'a> {
    remote: Option<&'a RemoteArchive>,
    header: Vec<u8>,
    main: Records,
    /// 第一次写成 V5 时由本次的候选生成；远端已有来源时为空，直接沿用那一份
    legacy: Records,
    pool: PoolWriter<'a>,
}

pub(super) fn encode<'a>(
    data: &SyncData,
    remote: Option<&'a RemoteArchive>,
) -> WriteResult<Draft<'a>> {
    let mut pool = PoolWriter::new(remote.map_or(&EMPTY_POOL, |remote| &remote.pool));
    let mut budget = WriteBudget {
        bytes: MAX_MAIN_BYTES as usize,
        records: MAX_RECORDS as u64,
        objects: MAX_OBJECTS,
    };
    budget.objects(remote.map_or(0, |remote| remote.legacy_objects))?;
    let header = encode_header(data, &mut budget)?;
    let main = write_records(data, &mut budget, &mut |song| pool.share(song))?;
    let legacy = match remote {
        Some(remote) => {
            pool.retain(&remote.legacy_lyrics)?;
            Records::default()
        }
        None => {
            budget.bytes = MAX_LEGACY_BYTES as usize;
            write_legacy_records(data, &mut budget, &mut |song| pool.share(song))?
        }
    };
    Ok(Draft {
        remote,
        header,
        main,
        legacy,
        pool,
    })
}

impl Draft<'_> {
    pub fn publish(self, publication_id: Option<String>) -> AppResult<PreparedArchive> {
        let mut publication = Publication {
            remote: self.remote,
            objects: BTreeMap::new(),
        };
        let manifest = Manifest {
            protocol: PROTOCOL,
            schema: SCHEMA,
            header: self.header,
            main: publication.main(&self.main)?,
            legacy: publication.legacy(&self.legacy)?,
            pool: publication.pool(self.pool)?,
            publication_id,
        };
        Ok(PreparedArchive {
            content: write_manifest(&manifest)?,
            objects: publication.objects,
        })
    }
}

/// 正在组装的归档对象，包括沿用远端的那些
struct Publication<'a> {
    remote: Option<&'a RemoteArchive>,
    objects: BTreeMap<String, Vec<u8>>,
}

impl Publication<'_> {
    fn main(&mut self, next: &Records) -> AppResult<MainRecords> {
        let raw_hash = digest(&next.bytes);
        if let Some(remote) = self.remote {
            let main = &remote.manifest.main;
            if raw_hash == main.raw_hash {
                self.reuse(remote.base_paths.iter().chain(&remote.patch_paths));
                return Ok(main.clone());
            }
            let patch = if raw_hash == main.base.raw_hash {
                Some(Stream::default())
            } else {
                self.patch(remote, next)?
            };
            if let Some(patch) = patch {
                self.reuse(remote.base_paths.iter());
                return Ok(MainRecords {
                    base: main.base.clone(),
                    patch,
                    records: next.count as i64,
                    raw_bytes: next.bytes.len() as i64,
                    raw_hash,
                });
            }
        }
        let base = self.records(next)?;
        Ok(MainRecords {
            patch: Stream::default(),
            records: base.records,
            raw_bytes: base.raw_bytes,
            raw_hash,
            base,
        })
    }

    /// 相对远端基线的补丁；改动太大时返回空值，改写一份新的基线
    fn patch(&mut self, remote: &RemoteArchive, next: &Records) -> AppResult<Option<Stream>> {
        let limit = remote.patch_limit();
        let Some(patch) = patch::diff(
            &remote.base()?,
            &next.bytes,
            (limit * MAX_PATCH_RATIO) as usize,
        )?
        else {
            return Ok(None);
        };
        let mut attempt = Publication {
            remote: self.remote,
            objects: BTreeMap::new(),
        };
        let stream = attempt.stream(&patch, MIN_CHUNK_BYTES)?;
        let size: usize = attempt.objects.values().map(Vec::len).sum();
        if size as u64 > limit {
            return Ok(None);
        }
        self.objects.append(&mut attempt.objects);
        Ok(Some(stream))
    }

    fn legacy(&mut self, first: &Records) -> AppResult<RecordStream> {
        let Some(remote) = self.remote else {
            return self.records(first);
        };
        self.reuse(remote.legacy_paths.iter());
        Ok(remote.manifest.legacy.clone())
    }

    fn pool(&mut self, pool: PoolWriter<'_>) -> AppResult<PoolStream> {
        let remote = self.remote;
        let leaves = pool.publish(
            &mut |reference| match remote {
                Some(remote) => remote.raw(&object_path(reference, OBJECT_FORMAT)),
                None => Err(invalid("lyric group has no remote archive")),
            },
            &mut |raw| self.store(raw, false),
        )?;
        let mut result = PoolStream {
            stream: Stream {
                chunks: leaves.len() as i64,
                ..Stream::default()
            },
            ..PoolStream::default()
        };
        let mut references = Vec::with_capacity(leaves.len());
        for (reference, size) in leaves {
            let path = object_path(&reference, OBJECT_FORMAT);
            if !self.objects.contains_key(&path) {
                self.reuse([&path].into_iter());
            }
            result.stream.raw_bytes += i64::from(reference.raw_bytes);
            result.bodies += size.bodies as i64;
            result.body_bytes += size.bytes as i64;
            references.push(reference);
        }
        result.stream.root = index_root(references, &mut |raw| self.store(raw, true))?;
        Ok(result)
    }

    fn records(&mut self, records: &Records) -> AppResult<RecordStream> {
        Ok(RecordStream {
            stream: self.stream(&compact::pack_records(&records.bytes)?, BASE_CHUNK_BYTES)?,
            records: records.count as i64,
            raw_bytes: records.bytes.len() as i64,
            raw_hash: digest(&records.bytes),
        })
    }

    /// 按内容切块，重写时没有变化的块仍是原来的对象
    fn stream(&mut self, raw: &[u8], minimum: usize) -> AppResult<Stream> {
        let chunks = content_chunks(raw, minimum, MAX_LEAF_BYTES);
        tree_of(&chunks, &mut |raw, index| self.store(raw, index))
    }

    fn store(&mut self, raw: &[u8], index: bool) -> AppResult<ObjectRef> {
        let known = self.remote.and_then(|remote| {
            let path = remote.originals.get(&(digest(raw), index))?;
            Some((path, &remote.objects[path]))
        });
        if let Some((path, (reference, compressed))) = known {
            self.objects.insert(path.clone(), compressed.clone());
            return Ok(reference.clone());
        }
        store_object(raw, index, OBJECT_FORMAT, &mut self.objects)
    }

    fn reuse<'p>(&mut self, paths: impl Iterator<Item = &'p String>) {
        for path in paths {
            if let Some((_, compressed)) = self.remote.and_then(|remote| remote.objects.get(path)) {
                self.objects.insert(path.clone(), compressed.clone());
            }
        }
    }
}

pub(super) async fn load<F, Fut, V>(
    raw: &[u8],
    fetch: &F,
    verify_cached: &V,
    directory: Option<&Path>,
) -> AppResult<LoadedArchive>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = AppResult<Vec<u8>>>,
    V: Fn(&str, &[u8]) -> AppResult<bool>,
{
    let manifest = read_manifest(raw)?;
    let mut objects = HashMap::new();
    let mut parts = Vec::with_capacity(4);
    for stream in [
        &manifest.main.base.stream,
        &manifest.main.patch,
        &manifest.legacy.stream,
        &manifest.pool.stream,
    ] {
        let mut paths = HashSet::new();
        let leaves = read_leaves(
            stream,
            OBJECT_FORMAT,
            fetch,
            &mut objects,
            &mut paths,
            directory,
            verify_cached,
        )
        .await?;
        parts.push((leaves, paths));
    }
    let [(base, base_paths), (patch, patch_paths), (legacy, legacy_paths), (groups, pool_paths)]: [_;
        4] = parts.try_into().expect("four streams were read");
    let concat = |leaves: &[String]| {
        let parts: Vec<_> = leaves
            .iter()
            .map(|path| objects[path].raw.as_slice())
            .collect();
        parts.concat()
    };
    let mut main = unpack(&manifest.main.base, &concat(&base))?;
    if manifest.main.patch.root.is_some() {
        main = apply_patch(&manifest.main, &main, &concat(&patch))?;
    }
    let legacy = unpack(&manifest.legacy, &concat(&legacy))?;
    let (mut reader, pool) = PoolReader::read(
        &manifest.pool,
        groups.iter().map(|path| {
            let object: &Fetched = &objects[path];
            (&object.reference, object.raw.as_slice())
        }),
    )?;

    // 内容都已核对并取出，后面只留压缩的对象
    let mut originals = HashMap::with_capacity(objects.len());
    let objects: HashMap<_, _> = objects
        .into_iter()
        .map(|(path, object)| {
            let original = (object.reference.raw_hash.clone(), object.reference.index);
            originals.insert(original, path.clone());
            (path, (object.reference, object.compressed))
        })
        .collect();

    let mut budget = ObjectBudget::new(MAX_OBJECTS);
    let mut data = read_records(
        &manifest.header,
        &main,
        manifest.main.records as u64,
        &mut budget,
        &mut |kind, value| match kind {
            LYRIC_RECORD => reader.restore(value),
            2 | 4 => reject_lyric_text(value),
            5 => reject_lyric_text(&value["song"]),
            _ => Ok(()),
        },
    )?;
    drop(main);
    let mut legacy_lyrics = LegacyLyrics::default();
    let unused_objects = budget.remaining();
    let candidates = read_legacy_records(
        &legacy,
        manifest.legacy.records as u64,
        &mut budget,
        &mut |song| {
            if !has_lyric_text(song) {
                return Err(invalid("invalid legacy lyric candidate"));
            }
            reader.restore_legacy(song, &mut legacy_lyrics)
        },
    )?;
    let legacy_objects = unused_objects - budget.remaining();
    if !candidates.is_empty() {
        data.extensions.insert(
            LEGACY_CANDIDATES.into(),
            Value::Array(legacy_candidate_values(candidates.iter())?),
        );
    }
    merge::converge_lyrics(&mut data, true)?;

    let paths = [&base_paths, &patch_paths, &legacy_paths, &pool_paths];
    Ok(LoadedArchive {
        data,
        paths: paths.into_iter().flatten().cloned().collect(),
        protocol: PROTOCOL as u8,
        remote: Some(RemoteArchive {
            objects,
            originals,
            manifest,
            base,
            base_paths,
            patch_paths,
            legacy_paths,
            legacy_lyrics,
            legacy_objects,
            pool,
        }),
    })
}

fn unpack(declared: &RecordStream, packed: &[u8]) -> AppResult<Vec<u8>> {
    let records = compact::unpack_records(packed, declared.raw_bytes as usize)?;
    if digest(&records) != declared.raw_hash {
        return Err(invalid("unpacked stream checksum mismatch"));
    }
    Ok(records)
}

fn apply_patch(declared: &MainRecords, base: &[u8], patch: &[u8]) -> AppResult<Vec<u8>> {
    let records = patch::apply(
        base,
        declared.base.records as u64,
        patch,
        declared.raw_bytes as usize,
    )?;
    if records.len() as i64 != declared.raw_bytes || digest(&records) != declared.raw_hash {
        return Err(invalid("patched stream checksum mismatch"));
    }
    Ok(records)
}

/// 歌单、收藏和最近播放里的歌曲只带版本标记，正文只能出现在歌词登记表里
fn reject_lyric_text(song: &Value) -> AppResult<()> {
    if has_lyric_text(song) {
        return Err(invalid("song container embeds lyrics"));
    }
    Ok(())
}

pub(super) fn renew_publication_id(
    raw: &[u8],
    publication_id: Option<String>,
) -> AppResult<Vec<u8>> {
    let mut manifest = read_manifest(raw)?;
    manifest.publication_id = publication_id;
    write_manifest(&manifest)
}

pub(super) fn same_closure(left: &[u8], right: &[u8]) -> AppResult<bool> {
    let mut left = read_manifest(left)?;
    let mut right = read_manifest(right)?;
    left.publication_id = None;
    right.publication_id = None;
    Ok(left == right)
}

#[cfg(test)]
mod tests;
