pub mod approval;
mod cache;
mod compact;
mod v5;
mod wire;

pub use v5::RemoteArchive;
pub(super) use wire::encode_section_record;

use std::collections::{hash_map::Entry, BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::io::{Read, Write};

use futures_util::{stream, StreamExt, TryStreamExt};
use prost::Message;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::models::{SyncData, SyncSong};
use neri_common::error::{AppError, AppResult};
use wire::{invalid, ObjectBudget};

pub const MANIFEST_FILE: &str = "neriplayer-sync-v3.manifest";
pub const MAX_OBJECT_BYTES: usize = 2 * 1024 * 1024;
const MAX_METADATA_BYTES: usize = 32 * 1024 * 1024;
const MAX_RECORDS: u64 = 131_072;
const MAX_PARALLEL_DOWNLOADS: usize = 4;
const RECORD_FRAME_BYTES: usize = 5;
/// V5 沿用 V4 的归档对象、索引树和压缩窗口，两个协议可以复用同一批对象
const OBJECT_FORMAT: u8 = 4;
const COMPACT_WINDOW: u32 = 22;
const MAX_LEAF_BYTES: usize = 4 * 1024 * 1024;
const MIN_CHUNK_BYTES: usize = 64 * 1024;
const V4_MAGIC: &[u8; 8] = b"NPSYNC04";
const V5_MAGIC: &[u8; 8] = b"NPSYNC05";
const LYRIC_RECORD: u8 = 15;
const LEGACY_CANDIDATES: &str = "_legacyLyricCandidates";
/// Android 把「不喜欢」名单直接放在清单头里，没有对应的记录类型
const HEADER_LISTS: [&str; 2] = ["dislikeEntries", "dislikeDeletions"];

#[derive(Clone, PartialEq, Message, serde::Serialize, serde::Deserialize)]
struct ObjectRef {
    #[prost(string, tag = "1")]
    hash: String,
    #[prost(string, tag = "2")]
    raw_hash: String,
    #[prost(int32, tag = "3")]
    raw_bytes: i32,
    #[prost(int32, tag = "4")]
    compressed_bytes: i32,
    #[prost(bool, tag = "5")]
    index: bool,
}
#[derive(Clone, PartialEq, Message)]
struct ObjectIndex {
    #[prost(message, repeated, tag = "1")]
    children: Vec<ObjectRef>,
}
#[derive(Clone, PartialEq, Message)]
struct LegacySource {
    #[prost(message, optional, tag = "1")]
    root: Option<ObjectRef>,
    #[prost(int64, tag = "2")]
    records: i64,
    #[prost(int64, tag = "3")]
    raw_bytes: i64,
    #[prost(int64, tag = "4")]
    chunks: i64,
}
#[derive(Clone, PartialEq, Message)]
struct OriginalManifest {
    #[prost(int32, tag = "1", default = "3")]
    protocol: i32,
    #[prost(bytes = "vec", tag = "2")]
    header: Vec<u8>,
    #[prost(message, optional, tag = "3")]
    root: Option<ObjectRef>,
    #[prost(int64, tag = "4")]
    records: i64,
    #[prost(int64, tag = "5")]
    raw_bytes: i64,
    #[prost(int64, tag = "6")]
    chunks: i64,
    #[prost(message, optional, tag = "7")]
    legacy: Option<LegacySource>,
}
#[derive(Clone, PartialEq, Message)]
struct Stream {
    #[prost(message, optional, tag = "1")]
    root: Option<ObjectRef>,
    // Kotlin 将没有默认值的计数字段视为必填，空流也要写出零
    #[prost(int64, required, tag = "2")]
    raw_bytes: i64,
    #[prost(int64, required, tag = "3")]
    chunks: i64,
}
#[derive(Clone, PartialEq, Message)]
struct V4Manifest {
    #[prost(int32, tag = "1")]
    protocol: i32,
    #[prost(int32, tag = "2")]
    schema: i32,
    #[prost(message, optional, tag = "3")]
    original: Option<OriginalManifest>,
    #[prost(message, optional, tag = "4")]
    main: Option<Stream>,
    #[prost(message, optional, tag = "5")]
    legacy: Option<Stream>,
    #[prost(message, optional, tag = "6")]
    pool: Option<Stream>,
    #[prost(string, tag = "7")]
    main_raw_hash: String,
    #[prost(string, tag = "8")]
    legacy_raw_hash: String,
    #[prost(string, optional, tag = "9")]
    publication_id: Option<String>,
}

pub struct PreparedArchive {
    pub content: Vec<u8>,
    pub objects: BTreeMap<String, Vec<u8>>,
}

pub struct LoadedArchive {
    pub data: SyncData,
    pub paths: HashSet<String>,
    pub protocol: u8,
    /// 远端已经是 V5 时，再次发布只写相对它的改动；旧协议没有这一份
    pub remote: Option<RemoteArchive>,
}

/// 数据本身有效、只是放不进当前协议的情况要单独区分，只有它允许改用容量更大的协议
enum WriteError {
    Capacity,
    Invalid(AppError),
}

impl From<AppError> for WriteError {
    fn from(error: AppError) -> Self {
        Self::Invalid(error)
    }
}

type WriteResult<T> = Result<T, WriteError>;

/// 一份归档还能写入多少内容
struct WriteBudget {
    bytes: usize,
    records: u64,
    objects: usize,
}

impl WriteBudget {
    fn objects(&mut self, count: usize) -> WriteResult<()> {
        self.objects = self
            .objects
            .checked_sub(count)
            .ok_or(WriteError::Capacity)?;
        Ok(())
    }
}

/// 未压缩的记录流
#[derive(Default)]
struct Records {
    bytes: Vec<u8>,
    count: u64,
}

impl Records {
    fn append(&mut self, kind: u8, value: &Value, budget: &mut WriteBudget) -> WriteResult<()> {
        let context = wire::context(kind)?;
        budget.objects(wire::object_count(context, value)?)?;
        let payload = wire::encode(context, value)?;
        budget.records = budget.records.checked_sub(1).ok_or(WriteError::Capacity)?;
        budget.bytes = budget
            .bytes
            .checked_sub(payload.len() + RECORD_FRAME_BYTES)
            .ok_or(WriteError::Capacity)?;
        self.bytes.push(kind);
        self.bytes
            .extend_from_slice(&(payload.len() as u32).to_be_bytes());
        self.bytes.extend_from_slice(&payload);
        self.count += 1;
        Ok(())
    }
}

/// 已经编码、尚未压缩的归档：先确定要用哪个协议，需要升级确认时就不必白压缩一遍
pub struct Draft<'a>(EncodedDraft<'a>);

enum EncodedDraft<'a> {
    /// 记录直接内嵌歌词全文
    V4 {
        header: Vec<u8>,
        main: Records,
        legacy: Records,
    },
    V5(v5::Draft<'a>),
}

impl Draft<'_> {
    pub fn protocol(&self) -> u8 {
        match self.0 {
            EncodedDraft::V4 { .. } => 4,
            EncodedDraft::V5(_) => 5,
        }
    }

    pub fn prepare(self, publication_id: Option<String>) -> AppResult<PreparedArchive> {
        match self.0 {
            EncodedDraft::V4 {
                header,
                main,
                legacy,
            } => publish_v4(header, &main, &legacy, publication_id),
            EncodedDraft::V5(draft) => draft.publish(publication_id),
        }
    }
}

pub fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn compress(bytes: &[u8], window: u32) -> AppResult<Vec<u8>> {
    let mut encoder =
        zstd::stream::Encoder::new(Vec::new(), 19).map_err(|e| invalid(&e.to_string()))?;
    encoder
        .window_log(window)
        .map_err(|e| invalid(&e.to_string()))?;
    encoder
        .include_checksum(true)
        .map_err(|e| invalid(&e.to_string()))?;
    encoder
        .write_all(bytes)
        .map_err(|e| invalid(&e.to_string()))?;
    encoder.finish().map_err(|e| invalid(&e.to_string()))
}

fn decompress(bytes: &[u8], expected: usize, maximum: usize, window: u32) -> AppResult<Vec<u8>> {
    if bytes.is_empty() || bytes.len() > MAX_OBJECT_BYTES || expected == 0 || expected > maximum {
        return Err(invalid("object exceeds budget"));
    }
    let mut decoder =
        zstd::stream::read::Decoder::new(bytes).map_err(|e| invalid(&e.to_string()))?;
    decoder
        .window_log_max(window)
        .map_err(|e| invalid(&e.to_string()))?;
    let mut output = Vec::with_capacity(expected);
    decoder
        .take(expected as u64 + 1)
        .read_to_end(&mut output)
        .map_err(|e| invalid(&e.to_string()))?;
    if output.len() != expected {
        return Err(invalid("decoded object size mismatch"));
    }
    Ok(output)
}

pub fn is_manifest(bytes: &[u8]) -> bool {
    bytes.starts_with(b"NPSYNC")
}

fn envelope(content: &[u8]) -> AppResult<(u8, Vec<u8>)> {
    if content.len() < 44 || content.len() > MAX_OBJECT_BYTES {
        return Err(invalid("invalid manifest envelope"));
    }
    let protocol = match &content[..8] {
        b"NPSYNC03" => 3,
        magic if magic == V4_MAGIC => 4,
        magic if magic == V5_MAGIC => 5,
        _ => return Err(invalid("unsupported future protocol")),
    };
    let expected = u32::from_be_bytes(content[8..12].try_into().unwrap()) as usize;
    if Sha256::digest(&content[44..]).as_slice() != &content[12..44] {
        return Err(invalid("manifest checksum mismatch"));
    }
    let raw = decompress(&content[44..], expected, 1024 * 1024, 20)?;
    Ok((protocol, raw))
}

fn write_envelope(magic: &[u8; 8], raw: &[u8]) -> AppResult<Vec<u8>> {
    if raw.len() > 1024 * 1024 {
        return Err(invalid("manifest exceeds raw budget"));
    }
    let compressed = compress(raw, 20)?;
    let mut output = magic.to_vec();
    output.extend_from_slice(&(raw.len() as u32).to_be_bytes());
    output.extend_from_slice(&Sha256::digest(&compressed));
    output.extend_from_slice(&compressed);
    if output.len() > MAX_OBJECT_BYTES {
        return Err(invalid("manifest exceeds wire budget"));
    }
    Ok(output)
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn validate_ref(reference: &ObjectRef, protocol: u8) -> AppResult<()> {
    let maximum = if reference.index {
        128 * 1024
    } else if protocol == 4 {
        4 * 1024 * 1024
    } else {
        1024 * 1024
    };
    if !valid_hash(&reference.hash)
        || !valid_hash(&reference.raw_hash)
        || reference.raw_bytes <= 0
        || reference.raw_bytes as usize > maximum
        || reference.compressed_bytes <= 0
        || reference.compressed_bytes as usize > MAX_OBJECT_BYTES
    {
        return Err(invalid("invalid object reference"));
    }
    Ok(())
}

fn validate_stream(stream: &Stream) -> AppResult<()> {
    if stream.raw_bytes < 0
        || stream.chunks < 0
        || stream.chunks > stream.raw_bytes
        || (stream.root.is_none() && (stream.raw_bytes != 0 || stream.chunks != 0))
        || (stream.root.is_some() && stream.chunks == 0)
    {
        return Err(invalid("invalid stream totals"));
    }
    Ok(())
}

fn validate_original(value: &OriginalManifest) -> AppResult<()> {
    if value.protocol != 3
        || value.records < 0
        || value.raw_bytes < 0
        || value.records as u64 > MAX_RECORDS
        || value.records > value.raw_bytes / 5
    {
        return Err(invalid("invalid original manifest"));
    }
    validate_stream(&Stream {
        root: value.root.clone(),
        raw_bytes: value.raw_bytes,
        chunks: value.chunks,
    })?;
    if let Some(root) = &value.root {
        validate_ref(root, 3)?;
    }
    let mut raw_total = value.raw_bytes;
    if let Some(legacy) = &value.legacy {
        if legacy.records <= 0
            || legacy.records > legacy.raw_bytes / 5
            || legacy.records as u64 > MAX_RECORDS
            || legacy.chunks > 1024
            || legacy.root.is_none()
        {
            return Err(invalid("invalid legacy lyric source"));
        }
        validate_stream(&Stream {
            root: legacy.root.clone(),
            raw_bytes: legacy.raw_bytes,
            chunks: legacy.chunks,
        })?;
        validate_ref(legacy.root.as_ref().unwrap(), 3)?;
        raw_total = raw_total
            .checked_add(legacy.raw_bytes)
            .ok_or_else(|| invalid("original budget overflow"))?;
    }
    if raw_total as usize > MAX_METADATA_BYTES {
        return Err(invalid("retained metadata exceeds 32 MiB budget"));
    }
    validate_header(&value.header)
}

fn validate_header(header: &[u8]) -> AppResult<()> {
    let header = wire::decode("data", header)?;
    if header.as_object().unwrap().iter().any(|(name, value)| {
        !HEADER_LISTS.contains(&name.as_str())
            && value.as_array().is_some_and(|items| !items.is_empty())
    }) {
        return Err(invalid("manifest embeds unexpected records"));
    }
    Ok(())
}

fn proto_decode<T: Message + Default>(bytes: &[u8]) -> AppResult<T> {
    T::decode(bytes).map_err(|e| invalid(&format!("protobuf decode: {e}")))
}

fn validate_archive_wire(bytes: &[u8], context: &str) -> AppResult<()> {
    let definitions: &[(u64, u64, Option<&str>)] = match context {
        "v4" => &[
            (1, 0, None),
            (2, 0, None),
            (3, 2, Some("original")),
            (4, 2, Some("stream")),
            (5, 2, Some("stream")),
            (6, 2, Some("stream")),
            (7, 2, None),
            (8, 2, None),
            (9, 2, None),
        ],
        "v5" => &[
            (1, 0, None),
            (2, 0, None),
            (3, 2, None),
            (4, 2, Some("main")),
            (5, 2, Some("records")),
            (6, 2, Some("pool")),
            (7, 2, None),
        ],
        "main" => &[
            (1, 2, Some("records")),
            (2, 2, Some("stream")),
            (3, 0, None),
            (4, 0, None),
            (5, 2, None),
        ],
        "records" => &[
            (1, 2, Some("stream")),
            (2, 0, None),
            (3, 0, None),
            (4, 2, None),
        ],
        "pool" => &[(1, 2, Some("stream")), (2, 0, None), (3, 0, None)],
        "original" => &[
            (1, 0, None),
            (2, 2, None),
            (3, 2, Some("ref")),
            (4, 0, None),
            (5, 0, None),
            (6, 0, None),
            (7, 2, Some("legacy")),
        ],
        "ref" => &[
            (1, 2, None),
            (2, 2, None),
            (3, 0, None),
            (4, 0, None),
            (5, 0, None),
        ],
        "stream" => &[(1, 2, Some("ref")), (2, 0, None), (3, 0, None)],
        "legacy" => &[
            (1, 2, Some("ref")),
            (2, 0, None),
            (3, 0, None),
            (4, 0, None),
        ],
        "index" => &[(1, 2, Some("ref"))],
        _ => return Err(invalid("unknown archive schema")),
    };
    let mut seen = HashSet::new();
    for field in wire::fields(bytes)? {
        let tag = field.key >> 3;
        let (_, kind, child) = definitions
            .iter()
            .find(|(known, _, _)| *known == tag)
            .ok_or_else(|| invalid("archive contains unsupported future fields"))?;
        if field.key & 7 != *kind {
            return Err(invalid("archive field has invalid wire type"));
        }
        if !seen.insert(tag) && context != "index" {
            return Err(invalid("archive contains duplicate fields"));
        }
        if let Some(child) = child {
            validate_archive_wire(&field.body, child)?;
        }
    }
    let required: &[u64] = match context {
        "v4" => &[1, 2, 3, 4, 5, 6, 7, 8],
        // 计数字段在 Kotlin 端有默认值，零值可以省略
        "v5" => &[1, 2, 3, 4, 5, 6],
        "main" => &[1, 2, 5],
        "records" => &[1, 4],
        "pool" => &[1],
        "original" => &[2, 4, 5, 6],
        "ref" => &[1, 2, 3, 4],
        "stream" => &[2, 3],
        "legacy" => &[1, 2, 3, 4],
        "index" => &[1],
        _ => &[],
    };
    if required.iter().any(|tag| !seen.contains(tag)) {
        return Err(invalid("archive is missing Android required fields"));
    }
    Ok(())
}

fn object_path(reference: &ObjectRef, protocol: u8) -> String {
    format!("neriplayer-sync-v{protocol}-{}.zst", reference.hash)
}

/// 下载或从缓存取到、已经核对过哈希的归档对象
struct Fetched {
    reference: ObjectRef,
    raw: Vec<u8>,
    compressed: Vec<u8>,
}

async fn read_stream<F, Fut, V>(
    stream: &Stream,
    protocol: u8,
    fetch: &F,
    objects: &mut HashMap<String, Fetched>,
    paths: &mut HashSet<String>,
    directory: Option<&std::path::Path>,
    verify_cached: &V,
) -> AppResult<Vec<u8>>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = AppResult<Vec<u8>>>,
    V: Fn(&str, &[u8]) -> AppResult<bool>,
{
    let leaves = read_leaves(
        stream,
        protocol,
        fetch,
        objects,
        paths,
        directory,
        verify_cached,
    )
    .await?;
    let mut output = Vec::with_capacity(stream.raw_bytes as usize);
    for path in leaves {
        output.extend_from_slice(&objects[&path].raw);
    }
    Ok(output)
}

/// 下载一条流的整棵树，返回按顺序排列的叶子，内容留在 `objects` 里
async fn read_leaves<F, Fut, V>(
    stream: &Stream,
    protocol: u8,
    fetch: &F,
    objects: &mut HashMap<String, Fetched>,
    paths: &mut HashSet<String>,
    directory: Option<&std::path::Path>,
    verify_cached: &V,
) -> AppResult<Vec<String>>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = AppResult<Vec<u8>>>,
    V: Fn(&str, &[u8]) -> AppResult<bool>,
{
    validate_stream(stream)?;
    let mut pending = stream
        .root
        .clone()
        .map(|root| vec![(root, 0)])
        .unwrap_or_default();
    let mut leaves = Vec::new();
    let mut descriptors = HashMap::new();
    let mut remaining = stream.raw_bytes;
    let mut visits = 0_i64;
    while let Some((reference, depth)) = pending.pop() {
        visits += 1;
        if depth > 8 || visits > stream.chunks.saturating_mul(9) {
            return Err(invalid("Merkle nesting or visit budget exceeded"));
        }
        validate_ref(&reference, protocol)?;
        let path = object_path(&reference, protocol);
        if let Some(descriptor) = descriptors.insert(path.clone(), reference.clone()) {
            if descriptor != reference {
                return Err(invalid(
                    "conflicting descriptors for content addressed object",
                ));
            }
        }
        if objects
            .get(&path)
            .is_some_and(|object| object.reference != reference)
        {
            return Err(invalid(
                "conflicting descriptors for content addressed object",
            ));
        }
        if reference.index {
            if !objects.contains_key(&path) {
                let object =
                    read_object(reference.clone(), protocol, fetch, directory, verify_cached)
                        .await?;
                objects.insert(path.clone(), object);
            }
            let raw = &objects[&path].raw;
            paths.insert(path);
            validate_archive_wire(raw, "index")?;
            let index: ObjectIndex = proto_decode(raw)?;
            if index.children.is_empty() || index.children.len() > 512 {
                return Err(invalid("invalid index fanout"));
            }
            pending.extend(
                index
                    .children
                    .into_iter()
                    .rev()
                    .map(|child| (child, depth + 1)),
            );
        } else {
            if leaves.len() as i64 >= stream.chunks || reference.raw_bytes as i64 > remaining {
                return Err(invalid("stream exceeds declared budget"));
            }
            remaining -= reference.raw_bytes as i64;
            leaves.push((path, reference));
        }
    }
    if leaves.len() as i64 != stream.chunks || remaining != 0 {
        return Err(invalid("stream chunk or byte count mismatch"));
    }

    // 先验证整棵树，再按 Android 的上限下载叶子，避免异常清单放大请求和解压缓冲
    for batch in leaves.chunks(MAX_PARALLEL_DOWNLOADS) {
        let mut scheduled = HashSet::new();
        let mut missing = Vec::new();
        for (path, reference) in batch {
            if !objects.contains_key(path) && scheduled.insert(path.clone()) {
                missing.push((path.clone(), reference.clone()));
            }
        }
        let downloaded: Vec<_> = stream::iter(missing)
            .map(|(path, reference)| async move {
                let object =
                    read_object(reference, protocol, fetch, directory, verify_cached).await?;
                Ok::<_, neri_common::error::AppError>((path, object))
            })
            .buffer_unordered(MAX_PARALLEL_DOWNLOADS)
            .try_collect()
            .await?;
        objects.extend(downloaded);
        paths.extend(batch.iter().map(|(path, _)| path.clone()));
    }
    Ok(leaves.into_iter().map(|(path, _)| path).collect())
}

async fn read_object<F, Fut, V>(
    reference: ObjectRef,
    protocol: u8,
    fetch: &F,
    directory: Option<&std::path::Path>,
    verify_cached: &V,
) -> AppResult<Fetched>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = AppResult<Vec<u8>>>,
    V: Fn(&str, &[u8]) -> AppResult<bool>,
{
    let path = object_path(&reference, protocol);
    let cached =
        directory.and_then(|directory| cache::read_downloaded(directory, &reference, protocol));
    let (compressed, downloaded) = if let Some(compressed) = cached {
        if verify_cached(&path, &compressed)? {
            (compressed, false)
        } else {
            (fetch(path).await?, true)
        }
    } else {
        (fetch(path).await?, true)
    };
    if compressed.len() != reference.compressed_bytes as usize
        || digest(&compressed) != reference.hash
    {
        return Err(invalid("object checksum mismatch"));
    }
    let maximum = if reference.index {
        128 * 1024
    } else if protocol == 4 {
        4 * 1024 * 1024
    } else {
        1024 * 1024
    };
    let raw = decompress(
        &compressed,
        reference.raw_bytes as usize,
        maximum,
        if protocol == 4 { 22 } else { 20 },
    )?;
    if digest(&raw) != reference.raw_hash {
        return Err(invalid("raw checksum mismatch"));
    }
    if let Some(directory) = directory.filter(|_| downloaded) {
        cache::write_downloaded(directory, &reference, &compressed, protocol);
    }
    Ok(Fetched {
        reference,
        raw,
        compressed,
    })
}

pub async fn load<F, Fut>(content: &[u8], fetch: F) -> AppResult<LoadedArchive>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = AppResult<Vec<u8>>>,
{
    load_cached_at(content, fetch, |_, _| Ok(false), None).await
}

async fn load_cached_at<F, Fut, V>(
    content: &[u8],
    fetch: F,
    verify_cached: V,
    directory: Option<&std::path::Path>,
) -> AppResult<LoadedArchive>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = AppResult<Vec<u8>>>,
    V: Fn(&str, &[u8]) -> AppResult<bool>,
{
    let _cache_trim = cache::TrimOnDrop(directory);
    let (protocol, raw) = envelope(content)?;
    if protocol == 5 {
        return v5::load(&raw, &fetch, &verify_cached, directory).await;
    }
    let mut objects = HashMap::new();
    let mut paths = HashSet::new();
    let (original, main, legacy) = if protocol == 3 {
        validate_archive_wire(&raw, "original")?;
        let original: OriginalManifest = proto_decode(&raw)?;
        validate_original(&original)?;
        let main = read_stream(
            &Stream {
                root: original.root.clone(),
                raw_bytes: original.raw_bytes,
                chunks: original.chunks,
            },
            3,
            &fetch,
            &mut objects,
            &mut paths,
            directory,
            &verify_cached,
        )
        .await?;
        let legacy = if let Some(source) = &original.legacy {
            read_stream(
                &Stream {
                    root: source.root.clone(),
                    raw_bytes: source.raw_bytes,
                    chunks: source.chunks,
                },
                3,
                &fetch,
                &mut objects,
                &mut paths,
                directory,
                &verify_cached,
            )
            .await?
        } else {
            Vec::new()
        };
        (original, main, legacy)
    } else {
        let value = read_v4_manifest(&raw)?;
        let original = value
            .original
            .ok_or_else(|| invalid("missing original manifest"))?;
        validate_original(&original)?;
        if !valid_hash(&value.main_raw_hash) || !valid_hash(&value.legacy_raw_hash) {
            return Err(invalid("invalid original stream hash"));
        }
        let main = value.main.ok_or_else(|| invalid("missing main stream"))?;
        let legacy = value
            .legacy
            .ok_or_else(|| invalid("missing legacy stream"))?;
        let pool = value.pool.ok_or_else(|| invalid("missing pool stream"))?;
        let original_legacy = original.legacy.as_ref().map_or(0, |value| value.raw_bytes);
        let budget = (original.raw_bytes + original_legacy) * 8 + 32 * 1024 * 1024;
        let compact_bytes = main
            .raw_bytes
            .checked_add(legacy.raw_bytes)
            .and_then(|size| size.checked_add(pool.raw_bytes))
            .ok_or_else(|| invalid("compact budget overflow"))?;
        if compact_bytes < 0 || compact_bytes > budget {
            return Err(invalid("compact streams exceed budget"));
        }
        let main = read_stream(
            &main,
            4,
            &fetch,
            &mut objects,
            &mut paths,
            directory,
            &verify_cached,
        )
        .await?;
        let legacy = read_stream(
            &legacy,
            4,
            &fetch,
            &mut objects,
            &mut paths,
            directory,
            &verify_cached,
        )
        .await?;
        let pool = read_stream(
            &pool,
            4,
            &fetch,
            &mut objects,
            &mut paths,
            directory,
            &verify_cached,
        )
        .await?;
        let (main, legacy) = compact::unpack(
            &main,
            &legacy,
            &pool,
            original.raw_bytes as usize,
            original_legacy as usize,
        )?;
        if digest(&main) != value.main_raw_hash || digest(&legacy) != value.legacy_raw_hash {
            return Err(invalid("unpacked stream checksum mismatch"));
        }
        (original, main, legacy)
    };
    let mut budget = ObjectBudget::new(wire::MAX_DECODED_OBJECTS);
    let mut data = read_records(
        &original.header,
        &main,
        original.records as u64,
        &mut budget,
        &mut |_, _| Ok(()),
    )?;
    if let Some(source) = &original.legacy {
        let candidates =
            read_legacy_records(&legacy, source.records as u64, &mut budget, &mut |_| Ok(()))?;
        data.extensions.insert(
            LEGACY_CANDIDATES.into(),
            Value::Array(legacy_candidate_values(candidates.iter())?),
        );
    } else if !legacy.is_empty() {
        return Err(invalid("unexpected legacy bytes"));
    }
    super::merge::converge_lyrics(&mut data, true)?;
    Ok(LoadedArchive {
        data,
        paths,
        protocol,
        remote: None,
    })
}

pub(crate) async fn load_cached<F, Fut, V>(
    content: &[u8],
    fetch: F,
    verify_cached: V,
) -> AppResult<LoadedArchive>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = AppResult<Vec<u8>>>,
    V: Fn(&str, &[u8]) -> AppResult<bool>,
{
    let directory = (!cfg!(test)).then(cache::directory);
    load_cached_at(content, fetch, verify_cached, directory.as_deref()).await
}

/// 逐条切出记录，正文仍借用原始字节；总量由清单校验限制
fn frames(bytes: &[u8], expected: u64) -> AppResult<Vec<(u8, &[u8])>> {
    let mut input = wire::Cursor::new(bytes);
    let mut records = Vec::new();
    while input.remaining() > 0 {
        if records.len() as u64 >= expected {
            return Err(invalid("unexpected sync record"));
        }
        let kind = input.byte()?;
        wire::context(kind)?;
        let size = u32::from_be_bytes(input.bytes(4)?.try_into().unwrap()) as usize;
        if size > wire::MAX_RECORD_BYTES {
            return Err(invalid("record exceeds budget"));
        }
        records.push((kind, input.bytes(size)?));
    }
    if records.len() as u64 != expected {
        return Err(invalid("record count mismatch"));
    }
    Ok(records)
}

fn typed<T: serde::de::DeserializeOwned>(value: Value) -> AppResult<T> {
    serde_json::from_value(value).map_err(|error| invalid(&error.to_string()))
}

fn untyped<T: serde::Serialize>(value: &T) -> AppResult<Value> {
    serde_json::to_value(value).map_err(|error| invalid(&error.to_string()))
}

/// 每条记录解码后立即转成模型；一条通用 JSON 值比模型大几倍，整份归档不能同时以这种形式停留在内存里
fn read_records(
    header: &[u8],
    bytes: &[u8],
    count: u64,
    budget: &mut ObjectBudget,
    restore_lyrics: &mut dyn FnMut(u8, &mut Value) -> AppResult<()>,
) -> AppResult<SyncData> {
    let mut data: SyncData = typed(wire::decode_budgeted("data", header, budget)?)?;
    let mut phase = 0;
    for (kind, bytes) in frames(bytes, count)? {
        let next = match kind {
            1 | 2 => 1,
            3 | 4 => 3,
            other => other,
        };
        if next < phase {
            return Err(invalid("record sections are out of order"));
        }
        phase = next;
        let mut value = wire::decode_budgeted(wire::context(kind)?, bytes, budget)?;
        if matches!(kind, 1 | 3) && !value["songs"].as_array().unwrap().is_empty() {
            return Err(invalid("playlist header embeds songs"));
        }
        restore_lyrics(kind, &mut value)?;
        match kind {
            1 => data.playlists.push(typed(value)?),
            2 => data
                .playlists
                .last_mut()
                .ok_or_else(|| invalid("song has no playlist"))?
                .songs
                .push(typed(value)?),
            3 => data.favorite_playlists.push(typed(value)?),
            4 => data
                .favorite_playlists
                .last_mut()
                .ok_or_else(|| invalid("song has no playlist"))?
                .songs
                .push(typed(value)?),
            5 => data.recent_plays.push(typed(value)?),
            6 => data.sync_log.push(typed(value)?),
            7 => data.recent_play_deletions.push(typed(value)?),
            8 => data.playback_stats.push(typed(value)?),
            9 => data.playback_stat_buckets.push(typed(value)?),
            10 => data.playlist_song_deletions.push(typed(value)?),
            _ => data.extensions[wire::section(kind)?]
                .as_array_mut()
                .unwrap()
                .push(value),
        }
    }
    Ok(data)
}

/// 旧歌词来源里的候选：只有身份和歌词，编辑状态未知
fn read_legacy_records(
    bytes: &[u8],
    count: u64,
    budget: &mut ObjectBudget,
    restore_lyrics: &mut dyn FnMut(&mut Value) -> AppResult<()>,
) -> AppResult<Vec<SyncSong>> {
    let mut candidates = Vec::new();
    for (kind, payload) in frames(bytes, count)? {
        if kind != LYRIC_RECORD {
            return Err(invalid("unrelated legacy lyric record"));
        }
        let mut song = wire::decode_budgeted("song", payload, budget)?;
        if !song["lyricSyncEdited"].is_null() || song["lyricSyncRevision"].as_i64() != Some(0) {
            return Err(invalid("invalid legacy lyric candidate"));
        }
        restore_lyrics(&mut song)?;
        candidates.push(typed(song)?);
    }
    Ok(candidates)
}

/// 记录按类型升序写出，歌单和收藏后面紧跟它们的歌曲
fn write_records(
    data: &SyncData,
    budget: &mut WriteBudget,
    share_lyrics: &mut dyn FnMut(&mut Value) -> WriteResult<()>,
) -> WriteResult<Records> {
    fn section<T: serde::Serialize>(
        output: &mut Records,
        budget: &mut WriteBudget,
        kind: u8,
        items: &[T],
    ) -> WriteResult<()> {
        for item in items {
            output.append(kind, &untyped(item)?, budget)?;
        }
        Ok(())
    }
    let mut output = Records::default();
    for playlist in &data.playlists {
        let header = super::models::SyncPlaylist {
            songs: Vec::new(),
            ..playlist.clone()
        };
        output.append(1, &untyped(&header)?, budget)?;
        section(&mut output, budget, 2, &playlist.songs)?;
    }
    for playlist in &data.favorite_playlists {
        let header = super::models::SyncFavoritePlaylist {
            songs: Vec::new(),
            ..playlist.clone()
        };
        output.append(3, &untyped(&header)?, budget)?;
        section(&mut output, budget, 4, &playlist.songs)?;
    }
    section(&mut output, budget, 5, &data.recent_plays)?;
    section(&mut output, budget, 6, &data.sync_log)?;
    section(&mut output, budget, 7, &data.recent_play_deletions)?;
    section(&mut output, budget, 8, &data.playback_stats)?;
    section(&mut output, budget, 9, &data.playback_stat_buckets)?;
    section(&mut output, budget, 10, &data.playlist_song_deletions)?;
    for kind in 11..=16 {
        for item in extension_records(data, wire::section(kind)?)? {
            if kind == LYRIC_RECORD {
                let mut song = item.clone();
                share_lyrics(&mut song)?;
                output.append(kind, &song, budget)?;
            } else {
                output.append(kind, item, budget)?;
            }
        }
    }
    Ok(output)
}

fn extension_records<'a>(data: &'a SyncData, section: &str) -> AppResult<&'a [Value]> {
    match data.extensions.get(section) {
        None => Ok(&[]),
        Some(items) => items
            .as_array()
            .map(Vec::as_slice)
            .ok_or_else(|| invalid("record list expected")),
    }
}

fn write_legacy_records(
    data: &SyncData,
    budget: &mut WriteBudget,
    share_lyrics: &mut dyn FnMut(&mut Value) -> WriteResult<()>,
) -> WriteResult<Records> {
    let mut output = Records::default();
    for candidate in extension_records(data, LEGACY_CANDIDATES)? {
        let mut song = candidate.clone();
        share_lyrics(&mut song)?;
        output.append(LYRIC_RECORD, &song, budget)?;
    }
    Ok(output)
}

/// 清单头：去掉所有逐条写成记录的列表，只留「不喜欢」名单和标量字段
fn encode_header(data: &SyncData, budget: &mut WriteBudget) -> WriteResult<Vec<u8>> {
    let mut header = SyncData {
        version: data.version.clone(),
        device_id: data.device_id.clone(),
        device_name: data.device_name.clone(),
        last_modified: data.last_modified,
        playback_stats_cleared_at: data.playback_stats_cleared_at,
        ..Default::default()
    };
    for (name, value) in &data.extensions {
        let value = if value.is_array() && !HEADER_LISTS.contains(&name.as_str()) {
            Value::Array(Vec::new())
        } else {
            value.clone()
        };
        header.extensions.insert(name.clone(), value);
    }
    let header = untyped(&header)?;
    budget.objects(wire::object_count("data", &header)?)?;
    Ok(wire::encode("data", &header)?)
}

fn store_object(
    raw: &[u8],
    index: bool,
    protocol: u8,
    objects: &mut BTreeMap<String, Vec<u8>>,
) -> AppResult<ObjectRef> {
    if let Some((reference, compressed)) = cache::read(raw, index, protocol) {
        objects.insert(object_path(&reference, protocol), compressed);
        return Ok(reference);
    }
    let compressed = compress(raw, if protocol == 4 { 22 } else { 20 })?;
    if compressed.len() > MAX_OBJECT_BYTES {
        return Err(invalid("object exceeds wire budget"));
    }
    let reference = ObjectRef {
        hash: digest(&compressed),
        raw_hash: digest(raw),
        raw_bytes: raw.len() as i32,
        compressed_bytes: compressed.len() as i32,
        index,
    };
    validate_ref(&reference, protocol)?;
    cache::write(&reference, &compressed, protocol);
    objects.insert(object_path(&reference, protocol), compressed);
    Ok(reference)
}

/// 写出一个对象；第二个参数表示是不是索引
type StoreObject<'a> = dyn FnMut(&[u8], bool) -> AppResult<ObjectRef> + 'a;

fn tree(raw: &[u8], protocol: u8, objects: &mut BTreeMap<String, Vec<u8>>) -> AppResult<Stream> {
    let maximum = if protocol == 4 {
        MAX_LEAF_BYTES
    } else {
        1024 * 1024
    };
    tree_of(
        &content_chunks(raw, MIN_CHUNK_BYTES, maximum),
        &mut |raw, index| store_object(raw, index, protocol, objects),
    )
}

/// 把切好的块依次存成叶子，再在上面建立索引
fn tree_of(chunks: &[&[u8]], store: &mut StoreObject<'_>) -> AppResult<Stream> {
    let mut leaves = Vec::new();
    for chunk in chunks {
        append_leaf(chunk, store, &mut leaves)?;
    }
    Ok(Stream {
        raw_bytes: chunks.iter().map(|chunk| chunk.len() as i64).sum(),
        chunks: leaves.len() as i64,
        root: index_root(leaves, &mut |raw| store(raw, true))?,
    })
}

/// 在叶子之上逐级建立索引；只有一个叶子时它就是根
fn index_root(
    mut level: Vec<ObjectRef>,
    store: &mut dyn FnMut(&[u8]) -> AppResult<ObjectRef>,
) -> AppResult<Option<ObjectRef>> {
    while level.len() > 1 {
        let mut next = Vec::new();
        for children in level.chunks(512) {
            let children = children.to_vec();
            next.push(store(&ObjectIndex { children }.encode_to_vec())?);
        }
        level = next;
    }
    Ok(level.pop())
}

fn append_leaf(
    raw: &[u8],
    store: &mut StoreObject<'_>,
    leaves: &mut Vec<ObjectRef>,
) -> AppResult<()> {
    match store(raw, false) {
        Ok(reference) => {
            leaves.push(reference);
            Ok(())
        }
        Err(error) if raw.len() > 1 && error.to_string().contains("object exceeds wire budget") => {
            let middle = raw.len() / 2;
            append_leaf(&raw[..middle], store, leaves)?;
            append_leaf(&raw[middle..], store, leaves)
        }
        Err(error) => Err(error),
    }
}

/// 按内容切块：块的边界只取决于附近的字节，中间插入或删除内容不会让后面的块全部改变
fn content_chunks(raw: &[u8], minimum: usize, maximum: usize) -> Vec<&[u8]> {
    let gear: [u64; 256] = std::array::from_fn(|index| {
        let mut value = (index as u64).wrapping_add(-7046029254386353131_i64 as u64);
        value = (value ^ (value >> 30)).wrapping_mul(-4658895280553007687_i64 as u64);
        value = (value ^ (value >> 27)).wrapping_mul(-7723592293110705685_i64 as u64);
        value ^ (value >> 31)
    });
    let mut rolling = 0_u64;
    let mut start = 0;
    let mut parts = Vec::new();
    for (index, byte) in raw.iter().enumerate() {
        rolling = rolling.wrapping_shl(1).wrapping_add(gear[*byte as usize]);
        let length = index + 1 - start;
        if length == maximum || (length >= minimum && rolling & ((1 << 18) - 1) == 0) {
            parts.push(&raw[start..index + 1]);
            start = index + 1;
        }
    }
    if start < raw.len() {
        parts.push(&raw[start..]);
    }
    parts
}

/// 只含归档能表达的内容、歌词已经收敛成一份的数据
fn publishable(data: &SyncData) -> AppResult<SyncData> {
    for key in data.extensions.keys() {
        if !matches!(
            key.as_str(),
            "playlistUsageStats"
                | "localPlaylistPlaybackStats"
                | "localPlaylistPlaybackBuckets"
                | "biliVideoSkipRules"
                | "lyricOverrides"
                | "playlistUsageDeletions"
                | LEGACY_CANDIDATES
        ) && !HEADER_LISTS.contains(&key.as_str())
        {
            return Err(invalid("unsupported future metadata cannot be rewritten"));
        }
    }
    let mut data = data.normalized_for_sync();
    capture_legacy_lyrics(&mut data)?;
    super::merge::converge_lyrics(&mut data, false)?;
    super::merge::strip_container_lyrics(&mut data);
    Ok(data)
}

/// 放得下时继续写 V4，其它设备不必升级。放不下、用户已经确认每台设备都能读 V5（`expand`），
/// 或者远端已经是 V5 时写 V5（对齐 Android SyncArchiveRepository.prepareAdaptive）
pub fn draft<'a>(
    data: &SyncData,
    remote: Option<&'a RemoteArchive>,
    expand: bool,
) -> AppResult<Draft<'a>> {
    let data = publishable(data)?;
    if remote.is_none() && !expand {
        match encode_v4(&data) {
            Ok(draft) => return Ok(Draft(draft)),
            Err(WriteError::Capacity) => {}
            Err(WriteError::Invalid(error)) => return Err(error),
        }
    }
    match v5::encode(&data, remote) {
        Ok(draft) => Ok(Draft(EncodedDraft::V5(draft))),
        Err(WriteError::Capacity) => Err(invalid("library exceeds the sync capacity")),
        Err(WriteError::Invalid(error)) => Err(error),
    }
}

/// V4 的两端读取器都把主记录和旧歌词来源合并计量，写入时就要同时放得进两边
fn encode_v4(data: &SyncData) -> WriteResult<EncodedDraft<'static>> {
    let mut budget = WriteBudget {
        bytes: MAX_METADATA_BYTES,
        records: MAX_RECORDS,
        objects: wire::MAX_DECODED_OBJECTS,
    };
    let mut bodies = HashSet::new();
    let mut count =
        |song: &mut Value| v5::count_bodies(song, &mut bodies, compact::MAX_POOL_BODIES);
    Ok(EncodedDraft::V4 {
        header: encode_header(data, &mut budget)?,
        main: write_records(data, &mut budget, &mut count)?,
        legacy: write_legacy_records(data, &mut budget, &mut count)?,
    })
}

#[cfg(test)]
pub(super) fn prepare(
    data: &SyncData,
    publication_id: Option<String>,
) -> AppResult<PreparedArchive> {
    draft(data, None, false)?.prepare(publication_id)
}

fn publish_v4(
    header: Vec<u8>,
    main: &Records,
    legacy: &Records,
    publication_id: Option<String>,
) -> AppResult<PreparedArchive> {
    let mut v3_objects = BTreeMap::new();
    let main_original = tree(&main.bytes, 3, &mut v3_objects)?;
    let legacy_original = tree(&legacy.bytes, 3, &mut v3_objects)?;
    let original = OriginalManifest {
        protocol: 3,
        header,
        root: main_original.root,
        records: main.count as i64,
        raw_bytes: main.bytes.len() as i64,
        chunks: main_original.chunks,
        legacy: if legacy.count == 0 {
            None
        } else {
            Some(LegacySource {
                root: legacy_original.root,
                records: legacy.count as i64,
                raw_bytes: legacy.bytes.len() as i64,
                chunks: legacy_original.chunks,
            })
        },
    };
    validate_original(&original)?;
    let (main_compact, legacy_compact, pool) = compact::pack_literal(&main.bytes, &legacy.bytes)?;
    let mut objects = BTreeMap::new();
    let manifest = V4Manifest {
        protocol: 4,
        schema: 1,
        original: Some(original),
        main: Some(tree(&main_compact, OBJECT_FORMAT, &mut objects)?),
        legacy: Some(tree(&legacy_compact, OBJECT_FORMAT, &mut objects)?),
        pool: Some(tree(&pool, OBJECT_FORMAT, &mut objects)?),
        main_raw_hash: digest(&main.bytes),
        legacy_raw_hash: digest(&legacy.bytes),
        publication_id,
    };
    Ok(PreparedArchive {
        content: write_envelope(V4_MAGIC, &encode_manifest(&manifest)?)?,
        objects,
    })
}

fn encode_manifest(manifest: &V4Manifest) -> AppResult<Vec<u8>> {
    let original = manifest
        .original
        .as_ref()
        .ok_or_else(|| invalid("missing original manifest"))?;
    let mut original_bytes = original.encode_to_vec();
    // Kotlin 将没有默认值的计数字段视为必填，零值也必须写入 protobuf
    for (tag, value) in [
        (4, original.records),
        (5, original.raw_bytes),
        (6, original.chunks),
    ] {
        if value == 0 {
            wire::number(&mut original_bytes, tag << 3);
            wire::number(&mut original_bytes, 0);
        }
    }
    let mut output = Vec::new();
    for field in wire::fields(&manifest.encode_to_vec())? {
        wire::field(
            &mut output,
            field.key,
            if field.key == 26 {
                &original_bytes
            } else {
                &field.body
            },
        );
    }
    Ok(output)
}

pub(crate) fn capture_legacy_lyrics(data: &mut SyncData) -> AppResult<()> {
    let songs = data
        .playlists
        .iter()
        .flat_map(|playlist| playlist.songs.iter())
        .chain(
            data.favorite_playlists
                .iter()
                .flat_map(|playlist| playlist.songs.iter()),
        )
        .chain(data.recent_plays.iter().map(|play| &play.song));
    retain_legacy_lyrics(&mut data.extensions, songs)
}

/// 把来源未知的旧歌词并入候选名单，已经等价保存过的不再重复
pub(crate) fn retain_legacy_lyrics<'a>(
    extensions: &mut serde_json::Map<String, Value>,
    songs: impl Iterator<Item = &'a SyncSong>,
) -> AppResult<()> {
    // 已有候选也要重新规整，旧版桌面端写入的候选带着整首歌的元数据
    let stored: Vec<SyncSong> = extensions
        .get(LEGACY_CANDIDATES)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(stored_candidate)
        .collect::<AppResult<_>>()?;
    let songs: Vec<&SyncSong> = songs.collect();
    let candidates = legacy_candidate_values(stored.iter().chain(songs))?;
    if !candidates.is_empty() {
        extensions.insert(LEGACY_CANDIDATES.into(), Value::Array(candidates));
    }
    Ok(())
}

/// V5 的旧歌词来源不可变。上传副本沿用远端那一份，本机独有的候选只留在本地，
/// 不会每一轮都被当成需要上传的改动
pub fn replace_legacy_candidates(target: &mut SyncData, source: &SyncData) {
    match source.extensions.get(LEGACY_CANDIDATES) {
        Some(candidates) => target
            .extensions
            .insert(LEGACY_CANDIDATES.into(), candidates.clone()),
        None => target.extensions.remove(LEGACY_CANDIDATES),
    };
}

/// 旧 JSON 备份允许整数写成字符串，先去掉会被丢弃的展示字段再反序列化，
/// 避免它们的形状让整次迁移失败
fn stored_candidate(value: &Value) -> AppResult<SyncSong> {
    wire::validate_json("song", value)?;
    let mut value = value.clone();
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|name, _| {
            matches!(
                name.as_str(),
                "id" | "album"
                    | "mediaUri"
                    | "channelId"
                    | "audioId"
                    | "subAudioId"
                    | "matchedLyric"
                    | "lyric"
                    | "matchedTranslatedLyric"
                    | "translatedLyric"
                    | "matchedRomanizedLyric"
                    | "matchedLyricSource"
                    | "lyricSource"
                    | "matchedSongId"
                    | "lyricSongId"
                    | "originalLyric"
                    | "originalTranslatedLyric"
                    | "originalRomanizedLyric"
                    | "lyricSyncEdited"
            )
        });
    }
    serde_json::from_value(value).map_err(|error| invalid(&error.to_string()))
}

/// 读取、合并和写入共用同一种候选形状与顺序，避免内容没变却被判定为需要上传
///
/// 旧歌词没有可靠的先后关系，只去掉对合并结果完全等价的重复项（对齐 Android SyncLyricCandidates）；
/// 等价的几份里总是留下序列化后最小的那份，结果与输入顺序无关
fn legacy_candidate_values<'a>(songs: impl Iterator<Item = &'a SyncSong>) -> AppResult<Vec<Value>> {
    let mut candidates: HashMap<super::merge::LyricStateKey, (String, Value)> = HashMap::new();
    for song in songs.filter_map(super::merge::legacy_lyric_candidate) {
        let value = untyped(&song)?;
        let text = value.to_string();
        match candidates.entry(super::merge::lyric_state_key(&song)) {
            Entry::Vacant(entry) => {
                entry.insert((text, value));
            }
            Entry::Occupied(mut entry) if text < entry.get().0 => {
                entry.insert((text, value));
            }
            Entry::Occupied(_) => {}
        }
    }
    let mut candidates: Vec<_> = candidates.into_values().collect();
    candidates.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(candidates.into_iter().map(|(_, value)| value).collect())
}

pub fn encode_legacy_proto(data: &SyncData) -> AppResult<Vec<u8>> {
    wire::encode(
        "data",
        &serde_json::to_value(data).map_err(|e| invalid(&e.to_string()))?,
    )
}
pub fn decode_legacy_proto(bytes: &[u8]) -> AppResult<SyncData> {
    serde_json::from_value(wire::decode("data", bytes)?).map_err(|e| invalid(&e.to_string()))
}
pub fn decode_legacy_json(value: Value) -> AppResult<SyncData> {
    wire::validate_json("data", &value)?;
    serde_json::from_value(value).map_err(|e| invalid(&e.to_string()))
}

pub fn canonical_object_path(path: &str) -> bool {
    ["neriplayer-sync-v3-", "neriplayer-sync-v4-"]
        .iter()
        .any(|prefix| {
            path.strip_prefix(prefix)
                .and_then(|rest| rest.strip_suffix(".zst"))
                .is_some_and(valid_hash)
        })
}

pub fn renew_publication_id(content: &[u8]) -> AppResult<Vec<u8>> {
    let publication_id = Some(uuid::Uuid::new_v4().to_string());
    let (protocol, raw) = envelope(content)?;
    match protocol {
        4 => {
            let mut manifest = read_v4_manifest(&raw)?;
            manifest.publication_id = publication_id;
            write_envelope(V4_MAGIC, &encode_manifest(&manifest)?)
        }
        5 => v5::renew_publication_id(&raw, publication_id),
        _ => Err(invalid("maintenance requires v4 or v5")),
    }
}

fn read_v4_manifest(raw: &[u8]) -> AppResult<V4Manifest> {
    validate_archive_wire(raw, "v4")?;
    let manifest: V4Manifest = proto_decode(raw)?;
    if manifest.protocol != 4 || manifest.schema != 1 {
        return Err(invalid("unsupported or missing protocol/schema version"));
    }
    Ok(manifest)
}

/// 两份清单除了发布编号以外是否引用完全相同的内容
pub fn same_closure(left: &[u8], right: &[u8]) -> AppResult<bool> {
    let (left_protocol, left) = envelope(left)?;
    let (right_protocol, right) = envelope(right)?;
    match (left_protocol, right_protocol) {
        (4, 4) => {
            let mut left = read_v4_manifest(&left)?;
            let mut right = read_v4_manifest(&right)?;
            left.publication_id = None;
            right.publication_id = None;
            Ok(left == right)
        }
        (5, 5) => v5::same_closure(&left, &right),
        _ => Ok(false),
    }
}

#[cfg(test)]
pub(super) fn test_manifest(content: &[u8]) -> (u8, Vec<u8>) {
    envelope(content).unwrap()
}
#[cfg(test)]
pub(super) fn test_object_paths(raw: &[u8]) -> Vec<String> {
    let manifest: V4Manifest = proto_decode(raw).unwrap();
    [manifest.main, manifest.legacy, manifest.pool]
        .into_iter()
        .flatten()
        .filter_map(|stream| stream.root)
        .map(|root| {
            assert!(!root.index);
            format!("neriplayer-sync-v4-{}.zst", root.hash)
        })
        .collect()
}

/// 列出 ProtoBuf 字节里的（字段号, wire type），供跨模块的线格式测试使用
#[cfg(test)]
pub(crate) fn test_proto_fields(bytes: &[u8]) -> Vec<(u64, u64)> {
    wire::fields(bytes)
        .unwrap()
        .into_iter()
        .map(|field| (field.key >> 3, field.key & 7))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::models::SyncPlaylist;
    use serde_json::Map;

    #[test]
    fn export_android_interop_fixtures_when_requested() {
        let Some(destination) = std::env::var_os("NERI_CODEC_FIXTURE_DIR") else {
            return;
        };
        for (name, data) in [
            ("desktop-empty", SyncData::default()),
            (
                "desktop-nonempty",
                SyncData {
                    playlists: vec![SyncPlaylist {
                        id: "123".into(),
                        name: "互通".into(),
                        songs: vec![SyncSong {
                            id: "456".into(),
                            name: "曲目".into(),
                            matched_lyric: Some("[00:01.20]歌词\n".into()),
                            ..Default::default()
                        }],
                        created_at: 0,
                        modified_at: 0,
                        is_deleted: false,
                        song_order_version: 0,
                    }],
                    extensions: Map::from_iter([(
                        "biliVideoSkipRules".into(),
                        serde_json::json!([
                            {"bvid":"BVinterop","cid":99,"intervals":[{"startMs":1000,"endMs":2000},{"startMs":5000,"endMs":7000}],"modifiedAt":10,"isDeleted":false},
                            {"bvid":"BVinterop","cid":100,"intervals":[],"modifiedAt":11,"isDeleted":true}
                        ]),
                    )]),
                    ..Default::default()
                },
            ),
        ] {
            let prepared = prepare(&data, Some("desktop-interop-test".into())).unwrap();
            let path = std::path::PathBuf::from(&destination).join(name);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join(MANIFEST_FILE), &prepared.content).unwrap();
            let (_, raw) = envelope(&prepared.content).unwrap();
            std::fs::write(path.join("manifest.pb"), raw).unwrap();
            for (filename, content) in prepared.objects {
                std::fs::write(path.join(filename), content).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn duplicate_content_hash_cannot_use_conflicting_ref_descriptor() {
        let mut objects = BTreeMap::new();
        let reference = store_object(b"test", false, 4, &mut objects).unwrap();
        let mut conflicting = reference.clone();
        conflicting.raw_hash = "a".repeat(64);
        let index = ObjectIndex {
            children: vec![reference, conflicting],
        };
        let parent = store_object(&index.encode_to_vec(), true, 4, &mut objects).unwrap();
        let stream = Stream {
            root: Some(parent),
            raw_bytes: 8,
            chunks: 2,
        };
        let error = read_stream(
            &stream,
            4,
            &|path| std::future::ready(Ok(objects[&path].clone())),
            &mut HashMap::new(),
            &mut HashSet::new(),
            None,
            &|_, _| Ok(false),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("conflicting descriptors"));
    }

    #[tokio::test]
    async fn leaf_downloads_overlap_in_bounded_batches_and_keep_stream_order() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let mut remote = BTreeMap::new();
        let children: Vec<_> = (0..12)
            .map(|value| store_object(&[value], false, 4, &mut remote).unwrap())
            .collect();
        let root = store_object(
            &ObjectIndex { children }.encode_to_vec(),
            true,
            4,
            &mut remote,
        )
        .unwrap();
        let root_path = format!("neriplayer-sync-v4-{}.zst", root.hash);
        let stream = Stream {
            root: Some(root),
            raw_bytes: 12,
            chunks: 12,
        };
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let rendezvous = tokio::sync::Barrier::new(4);
        let fetch = |path: String| {
            let remote = &remote;
            let root_path = &root_path;
            let active = &active;
            let peak = &peak;
            let rendezvous = &rendezvous;
            async move {
                if &path != root_path {
                    let count = active.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(count, Ordering::SeqCst);
                    let met =
                        tokio::time::timeout(std::time::Duration::from_secs(2), rendezvous.wait())
                            .await
                            .is_ok();
                    active.fetch_sub(1, Ordering::SeqCst);
                    if !met {
                        return Err(invalid("leaf requests were serialized"));
                    }
                }
                Ok(remote[&path].clone())
            }
        };
        let decoded = read_stream(
            &stream,
            4,
            &fetch,
            &mut HashMap::new(),
            &mut HashSet::new(),
            None,
            &|_, _| Ok(false),
        )
        .await
        .unwrap();
        assert_eq!(decoded, (0..12).collect::<Vec<u8>>());
        assert_eq!(peak.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn invalid_leaf_budget_fails_before_downloading_any_leaves() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let mut remote = BTreeMap::new();
        let leaf = store_object(b"large", false, 4, &mut remote).unwrap();
        let root = store_object(
            &ObjectIndex {
                children: vec![leaf.clone(), leaf],
            }
            .encode_to_vec(),
            true,
            4,
            &mut remote,
        )
        .unwrap();
        let root_path = format!("neriplayer-sync-v4-{}.zst", root.hash);
        let stream = Stream {
            root: Some(root),
            raw_bytes: 5,
            chunks: 2,
        };
        let leaf_fetches = AtomicUsize::new(0);
        let result = read_stream(
            &stream,
            4,
            &|path: String| {
                if path != root_path {
                    leaf_fetches.fetch_add(1, Ordering::SeqCst);
                }
                std::future::ready(Ok(remote[&path].clone()))
            },
            &mut HashMap::new(),
            &mut HashSet::new(),
            None,
            &|_, _| Ok(false),
        )
        .await;
        assert!(result.is_err());
        assert_eq!(leaf_fetches.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn later_leaf_failure_cancels_an_earlier_stalled_download() {
        let mut remote = BTreeMap::new();
        let first = store_object(b"first", false, 4, &mut remote).unwrap();
        let first_path = format!("neriplayer-sync-v4-{}.zst", first.hash);
        let second = store_object(b"second", false, 4, &mut remote).unwrap();
        let second_path = format!("neriplayer-sync-v4-{}.zst", second.hash);
        let root = store_object(
            &ObjectIndex {
                children: vec![first, second],
            }
            .encode_to_vec(),
            true,
            4,
            &mut remote,
        )
        .unwrap();
        let stream = Stream {
            root: Some(root),
            raw_bytes: 11,
            chunks: 2,
        };
        let fetch = |path: String| {
            let remote = &remote;
            let first_path = &first_path;
            let second_path = &second_path;
            async move {
                if &path == first_path {
                    std::future::pending::<()>().await;
                }
                if &path == second_path {
                    return Err(invalid("leaf transport failed"));
                }
                Ok(remote[&path].clone())
            }
        };
        let mut objects = HashMap::new();
        let mut paths = HashSet::new();
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            read_stream(
                &stream,
                4,
                &fetch,
                &mut objects,
                &mut paths,
                None,
                &|_, _| Ok(false),
            ),
        )
        .await
        .expect("a later failure must not wait for a stalled earlier request");
        assert!(result
            .err()
            .unwrap()
            .to_string()
            .contains("leaf transport failed"));
        assert!(!paths.contains(&first_path));
        assert!(!paths.contains(&second_path));
    }

    #[tokio::test]
    async fn downloaded_objects_are_reused_only_with_current_remote_proof() {
        let directory = tempfile::tempdir().unwrap();
        let prepared = prepare(&SyncData::default(), None).unwrap();
        let fetched = std::sync::atomic::AtomicUsize::new(0);
        let fetch = |path: String| {
            fetched.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::future::ready(Ok(prepared.objects[&path].clone()))
        };
        let first = load_cached_at(
            &prepared.content,
            &fetch,
            |_, _| Ok(false),
            Some(directory.path()),
        )
        .await
        .unwrap();
        assert_eq!(
            fetched.load(std::sync::atomic::Ordering::SeqCst),
            prepared.objects.len()
        );
        fetched.store(0, std::sync::atomic::Ordering::SeqCst);
        let reused = load_cached_at(
            &prepared.content,
            &fetch,
            |path, compressed| {
                Ok(prepared
                    .objects
                    .get(path)
                    .is_some_and(|known| known == compressed))
            },
            Some(directory.path()),
        )
        .await
        .unwrap();
        assert_eq!(
            fetched.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "proven cache should avoid object downloads"
        );
        assert_eq!(first.paths, reused.paths);
        fetched.store(0, std::sync::atomic::Ordering::SeqCst);
        load_cached_at(
            &prepared.content,
            &fetch,
            |_, _| Ok(false),
            Some(directory.path()),
        )
        .await
        .unwrap();
        assert_eq!(
            fetched.load(std::sync::atomic::Ordering::SeqCst),
            prepared.objects.len(),
            "unproven cache must still verify the remote closure"
        );
    }

    #[tokio::test]
    async fn corrupt_cached_objects_are_refetched_before_remote_proof_is_consulted() {
        let directory = tempfile::tempdir().unwrap();
        let prepared = prepare(&SyncData::default(), None).unwrap();
        let fetch = |path: String| std::future::ready(Ok(prepared.objects[&path].clone()));
        load_cached_at(
            &prepared.content,
            &fetch,
            |_, _| Ok(false),
            Some(directory.path()),
        )
        .await
        .unwrap();
        let damaged = prepared.objects.keys().next().unwrap();
        std::fs::write(
            directory.path().join(damaged),
            vec![0; prepared.objects[damaged].len()],
        )
        .unwrap();
        let fetched = std::sync::atomic::AtomicUsize::new(0);
        load_cached_at(
            &prepared.content,
            |path: String| {
                assert_eq!(&path, damaged);
                fetched.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::future::ready(Ok(prepared.objects[&path].clone()))
            },
            |path, _| {
                assert_ne!(path, damaged);
                Ok(true)
            },
            Some(directory.path()),
        )
        .await
        .unwrap();
        assert_eq!(fetched.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn rejected_cache_proof_cannot_mask_missing_remote_objects() {
        let directory = tempfile::tempdir().unwrap();
        let prepared = prepare(&SyncData::default(), None).unwrap();
        load_cached_at(
            &prepared.content,
            |path: String| std::future::ready(Ok(prepared.objects[&path].clone())),
            |_, _| Ok(false),
            Some(directory.path()),
        )
        .await
        .unwrap();
        let result = load_cached_at(
            &prepared.content,
            |_| std::future::ready(Err(invalid("remote object is missing"))),
            |_, _| Ok(false),
            Some(directory.path()),
        )
        .await;
        assert!(result
            .err()
            .unwrap()
            .to_string()
            .contains("remote object is missing"));
        let result = load_cached_at(
            &prepared.content,
            |_| std::future::ready(Err(invalid("must not download after proof failure"))),
            |_, _| Err(invalid("fixed commit proof is invalid")),
            Some(directory.path()),
        )
        .await;
        assert!(result
            .err()
            .unwrap()
            .to_string()
            .contains("fixed commit proof is invalid"));
    }

    #[tokio::test]
    async fn failed_and_cancelled_reads_still_enforce_the_cache_capacity() {
        for cancel in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let obsolete = directory
                .path()
                .join(format!("neriplayer-sync-v4-{}.zst", "0".repeat(64)));
            let file = std::fs::File::create(&obsolete).unwrap();
            file.set_len(257 * 1024 * 1024).unwrap();
            drop(file);
            let prepared = prepare(&SyncData::default(), None).unwrap();
            if cancel {
                let result = tokio::time::timeout(
                    std::time::Duration::from_millis(20),
                    load_cached_at(
                        &prepared.content,
                        |_| std::future::pending::<AppResult<Vec<u8>>>(),
                        |_, _| Ok(false),
                        Some(directory.path()),
                    ),
                )
                .await;
                assert!(result.is_err());
            } else {
                assert!(load_cached_at(
                    b"invalid manifest",
                    |_| std::future::ready(Ok(Vec::new())),
                    |_, _| Ok(false),
                    Some(directory.path())
                )
                .await
                .is_err());
            }
            assert!(
                !obsolete.exists(),
                "failed and cancelled loads must trim oversized cache files"
            );
        }
    }

    #[test]
    fn unknown_json_fields_and_android_int_overflow_are_rejected_before_rewriting() {
        assert!(decode_legacy_json(
            serde_json::json!({"playlists":[{"id":1,"songs":[{"id":2,"futureLyricRule":1}]}]})
        )
        .is_err());
        assert!(decode_legacy_json(serde_json::json!({"playlistUsageStats":[{"playlistKey":"key","openCount":2147483648_i64}]})).is_err());
        assert!(decode_legacy_json(serde_json::json!({"playlists":[{"id":1.5}]})).is_err());
        assert!(decode_legacy_json(serde_json::json!({"localPlaylistPlaybackStats":[{"playlistId":1,"totalPlayCount":"invalid"}]})).is_err());
        assert!(
            decode_legacy_json(serde_json::json!({"_legacyLyricCandidates":"invalid"})).is_err()
        );
        let valid=decode_legacy_json(serde_json::json!({"playlists":[{"id":1,"name":"legacy","songs":[{"id":2,"lyric":"old\n"}]}]})).unwrap();
        assert_eq!(
            valid.playlists[0].songs[0].matched_lyric.as_deref(),
            Some("old\n")
        );
    }

    #[tokio::test]
    async fn unknown_or_duplicate_archive_fields_fail_before_fetch_or_maintenance() {
        let prepared = prepare(&SyncData::default(), None).unwrap();
        let (_, raw) = envelope(&prepared.content).unwrap();
        for (tag, value) in [(10, 1), (1, 4)] {
            let mut changed = raw.clone();
            wire::number(&mut changed, tag << 3);
            wire::number(&mut changed, value);
            let content = write_envelope(V4_MAGIC, &changed).unwrap();
            assert!(load(&content, |_| std::future::ready(Err(invalid(
                "must not fetch"
            ))))
            .await
            .err()
            .unwrap()
            .to_string()
            .contains(if tag == 10 {
                "future fields"
            } else {
                "duplicate fields"
            }));
            assert!(renew_publication_id(&content).is_err());
            assert!(same_closure(&content, &prepared.content).is_err());
        }
        let mut malformed = Vec::new();
        assert!(validate_archive_wire(&malformed, "stream").is_err());
        for tag in [2, 3] {
            wire::number(&mut malformed, tag << 3);
            wire::number(&mut malformed, 0);
        }
        validate_archive_wire(&malformed, "stream").unwrap();
    }

    #[tokio::test]
    async fn android_frozen_v3_and_v4_archives_preserve_both_historical_variants() {
        for version in ["v3-frozen", "v4-frozen"] {
            let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/sync/archive/fixtures")
                .join(version);
            let manifest = std::fs::read(directory.join(MANIFEST_FILE)).unwrap();
            let restored = load(&manifest, |path| {
                std::future::ready(
                    std::fs::read(directory.join(path))
                        .map_err(|error| invalid(&error.to_string())),
                )
            })
            .await
            .unwrap();
            assert_eq!(
                restored.data.playback_stat_buckets[0].name,
                "different historical metadata"
            );
            let candidates = restored.data.extensions[LEGACY_CANDIDATES]
                .as_array()
                .unwrap();
            assert_eq!(candidates.len(), 2);
            assert_ne!(candidates[0]["matchedLyric"], candidates[1]["matchedLyric"]);
            let migrated = prepare(&restored.data, None).unwrap();
            let reread = load(&migrated.content, |path| {
                std::future::ready(
                    migrated
                        .objects
                        .get(&path)
                        .cloned()
                        .ok_or_else(|| invalid("missing object")),
                )
            })
            .await
            .unwrap();
            assert_eq!(
                reread.data.extensions[LEGACY_CANDIDATES]
                    .as_array()
                    .unwrap()
                    .len(),
                2
            );
            assert_eq!(
                reread.data.playback_stat_buckets[0].name,
                "different historical metadata"
            );
        }
    }

    /// V5 按整条记录的字节比较改动，所以两端对同一条记录必须编码出相同的字节
    #[tokio::test]
    async fn android_records_keep_their_bytes_after_passing_through_the_models() {
        async fn android_records(version: &str) -> Vec<u8> {
            let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/sync/archive/fixtures")
                .join(version);
            let content = std::fs::read(directory.join(MANIFEST_FILE)).unwrap();
            let manifest = read_v4_manifest(&envelope(&content).unwrap().1).unwrap();
            let original = manifest.original.unwrap();
            let mut streams = Vec::new();
            for stream in [manifest.main, manifest.legacy, manifest.pool] {
                let bytes = read_stream(
                    &stream.unwrap(),
                    4,
                    &|path: String| {
                        std::future::ready(Ok(std::fs::read(directory.join(path)).unwrap()))
                    },
                    &mut HashMap::new(),
                    &mut HashSet::new(),
                    None,
                    &|_, _| Ok(false),
                )
                .await
                .unwrap();
                streams.push(bytes);
            }
            compact::unpack(
                &streams[0],
                &streams[1],
                &streams[2],
                original.raw_bytes as usize,
                original.legacy.map_or(0, |legacy| legacy.raw_bytes) as usize,
            )
            .unwrap()
            .0
        }
        fn through_model(kind: u8, value: Value) -> Value {
            use super::super::models as model;
            match kind {
                1 => untyped(&typed::<model::SyncPlaylist>(value).unwrap()),
                2 | 4 => untyped(&typed::<model::SyncSong>(value).unwrap()),
                3 => untyped(&typed::<model::SyncFavoritePlaylist>(value).unwrap()),
                5 => untyped(&typed::<model::SyncRecentPlay>(value).unwrap()),
                6 => untyped(&typed::<model::SyncLogEntry>(value).unwrap()),
                7 => untyped(&typed::<model::SyncRecentPlayDeletion>(value).unwrap()),
                8 => untyped(&typed::<model::SyncTrackStat>(value).unwrap()),
                9 => untyped(&typed::<model::SyncPlaybackStatBucket>(value).unwrap()),
                10 => untyped(&typed::<model::SyncPlaylistSongDeletion>(value).unwrap()),
                _ => Ok(value),
            }
            .unwrap()
        }
        let assert_stable = |source: &str, kind: u8, payload: &[u8]| {
            let context = wire::context(kind).unwrap();
            let value = through_model(kind, wire::decode(context, payload).unwrap());
            assert_eq!(
                wire::encode(context, &value).unwrap(),
                payload,
                "{source} {context}: {value}"
            );
        };
        for version in ["v4-frozen", "v4-dislikes"] {
            let records = android_records(version).await;
            let mut input = wire::Cursor::new(&records);
            while input.remaining() > 0 {
                let kind = input.byte().unwrap();
                let size = u32::from_be_bytes(input.bytes(4).unwrap().try_into().unwrap());
                assert_stable(version, kind, input.bytes(size as usize).unwrap());
            }
        }
        // 样本没有用到的记录类型：全部取默认值时一个字段也不写，全部填满时逐字段写回
        for kind in 1..=16 {
            assert_stable("defaults", kind, &[]);
            assert_stable(
                "populated",
                kind,
                &wire::populated(wire::context(kind).unwrap()),
            );
        }
    }

    /// 夹具由 Android 编码器生成：名单放在清单头里，等于默认值的字段不会写出
    #[tokio::test]
    async fn android_dislike_lists_survive_reading_and_republishing() {
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/sync/archive/fixtures/v4-dislikes");
        let entries = serde_json::json!([
            {"key":"artist:逃跑计划","kind":"ARTIST","suppressCount":null,"suppressUsed":0,"blockUntilMs":null,"permanent":true,"createdAtMs":1_764_000_000_000_i64,"updatedAtMs":1_764_000_000_500_i64,"title":"逃跑计划","subtitle":"歌手"},
            {"key":"netease:1","kind":"SONG","suppressCount":0,"suppressUsed":0,"blockUntilMs":null,"permanent":false,"createdAtMs":1_764_000_001_000_i64,"updatedAtMs":1_764_000_001_000_i64,"title":null,"subtitle":null},
            {"key":"netease:2","kind":"SONG","suppressCount":4,"suppressUsed":2,"blockUntilMs":1_764_900_000_000_i64,"permanent":false,"createdAtMs":1_764_000_002_000_i64,"updatedAtMs":1_764_000_003_000_i64,"title":"夜空中最亮的星","subtitle":null},
        ]);
        let deletions = serde_json::json!([
            {"key":"artist:旧歌手","kind":"ARTIST","deletedAt":1_764_000_004_000_i64},
            {"key":"netease:3","kind":"SONG","deletedAt":1_764_000_005_000_i64},
        ]);
        let assert_lists = |data: &SyncData| {
            assert_eq!(data.extensions["dislikeEntries"], entries);
            assert_eq!(data.extensions["dislikeDeletions"], deletions);
        };

        let manifest = std::fs::read(directory.join(MANIFEST_FILE)).unwrap();
        let remote = load(&manifest, |path| {
            std::future::ready(
                std::fs::read(directory.join(path)).map_err(|error| invalid(&error.to_string())),
            )
        })
        .await
        .unwrap()
        .data;
        assert_lists(&remote);

        // 桌面端自己没有名单，合并后既不能丢条目，也不能因为顺序不同反复上传
        let merged = crate::sync::merge::three_way_merge(
            &SyncData::default(),
            &remote,
            0,
            &Default::default(),
        );
        assert_lists(&merged);
        assert_eq!(merged.extensions, remote.extensions);

        let republished = prepare(&merged, None).unwrap();
        let reread = load(&republished.content, |path| {
            std::future::ready(
                republished
                    .objects
                    .get(&path)
                    .cloned()
                    .ok_or_else(|| invalid("missing object")),
            )
        })
        .await
        .unwrap();
        assert_lists(&reread.data);

        for name in ["legacy.bin", "legacy.json"] {
            let content = std::fs::read(directory.join(name)).unwrap();
            let legacy = crate::sync::serializer::deserialize(&content).unwrap();
            let merged = crate::sync::merge::three_way_merge(
                &SyncData::default(),
                &legacy,
                0,
                &Default::default(),
            );
            assert_lists(&merged);
        }
    }

    #[tokio::test]
    async fn v4_round_trip_preserves_lyrics_identity_extensions_and_nullables() {
        let data = SyncData {
            playlists: vec![SyncPlaylist {
                id: "123".into(),
                name: "跨端歌单".into(),
                songs: vec![SyncSong {
                    id: "456".into(),
                    matched_lyric: Some("[00:01.20]原词".into()),
                    original_lyric: Some(String::new()),
                    matched_romanized_lyric: Some("gen shi".into()),
                    channel_id: Some("youtube_music".into()),
                    audio_id: Some("video".into()),
                    ..Default::default()
                }],
                created_at: 1,
                modified_at: 2,
                is_deleted: false,
                song_order_version: 1,
            }],
            extensions: Map::from_iter([(
                "biliVideoSkipRules".into(),
                serde_json::json!([{"bvid":"BV123","cid":9,"intervals":[{"startMs":1,"endMs":2}],"modifiedAt":3,"isDeleted":false}]),
            )]),
            ..Default::default()
        };
        let prepared = prepare(&data, None).unwrap();
        let loaded = load(&prepared.content, |path| {
            std::future::ready(
                prepared
                    .objects
                    .get(&path)
                    .cloned()
                    .ok_or_else(|| invalid("missing test object")),
            )
        })
        .await
        .unwrap();
        assert_eq!(loaded.protocol, 4);
        assert_eq!(
            loaded.data.playlists[0].songs[0].matched_lyric,
            data.playlists[0].songs[0].matched_lyric
        );
        assert_eq!(
            loaded.data.playlists[0].songs[0].original_lyric,
            Some(String::new())
        );
        assert_eq!(
            loaded.data.extensions["biliVideoSkipRules"],
            data.extensions["biliVideoSkipRules"]
        );
        assert!(loaded.data.extensions[LEGACY_CANDIDATES]
            .as_array()
            .is_some_and(|items| !items.is_empty()));
    }

    async fn reload(prepared: &PreparedArchive) -> SyncData {
        load(&prepared.content, |path| {
            std::future::ready(
                prepared
                    .objects
                    .get(&path)
                    .cloned()
                    .ok_or_else(|| invalid("missing test object")),
            )
        })
        .await
        .unwrap()
        .data
    }

    fn playlist(id: usize, song: SyncSong) -> SyncPlaylist {
        SyncPlaylist {
            id: id.to_string(),
            name: format!("playlist {id}"),
            songs: vec![song],
            created_at: 0,
            modified_at: 0,
            is_deleted: false,
            song_order_version: 1,
        }
    }

    /// 同一首歌出现在很多歌单里时，归档只存一份歌词；按份展开会超过 32 MiB 预算
    #[tokio::test]
    async fn lyrics_shared_by_many_containers_are_archived_once() {
        let lyric = "[00:01.00]line\n".repeat(70_000);
        let song = SyncSong {
            id: "1".into(),
            album: "netease".into(),
            matched_lyric: Some(lyric.clone()),
            original_lyric: Some(String::new()),
            lyric_sync_edited: Some(true),
            lyric_sync_revision: 5,
            ..Default::default()
        };
        let copies = MAX_METADATA_BYTES / lyric.len() + 1;
        let data = SyncData {
            playlists: (1..=copies).map(|id| playlist(id, song.clone())).collect(),
            favorite_playlists: vec![serde_json::from_value(serde_json::json!({
                "id": "9", "name": "favorite", "source": "netease", "songs": [song]
            }))
            .unwrap()],
            recent_plays: vec![serde_json::from_value(serde_json::json!({
                "songId": 1, "song": song, "playedAt": 1, "deviceId": "desktop"
            }))
            .unwrap()],
            ..Default::default()
        };

        let prepared = prepare(&data, None).unwrap();
        let manifest: V4Manifest = proto_decode(&envelope(&prepared.content).unwrap().1).unwrap();
        assert!((manifest.original.unwrap().raw_bytes as usize) < lyric.len() * 2);

        let restored = reload(&prepared).await;
        assert_eq!(restored.playlists.len(), copies);
        for song in restored
            .playlists
            .iter()
            .flat_map(|playlist| &playlist.songs)
            .chain(&restored.favorite_playlists[0].songs)
            .chain([&restored.recent_plays[0].song])
        {
            assert_eq!(song.matched_lyric.as_ref(), Some(&lyric));
            assert_eq!(song.original_lyric.as_deref(), Some(""));
            assert_eq!(song.lyric_sync_revision, 5);
        }
    }

    /// 旧歌词候选只保留身份和歌词；旧版桌面端写入的完整元数据也收敛成同一份
    #[tokio::test]
    async fn legacy_lyric_candidates_ignore_display_metadata() {
        let song = |name: &str, added_at: i64, lyric: &str| SyncSong {
            id: "1".into(),
            album: "netease".into(),
            name: name.into(),
            added_at,
            cover_url: format!("https://example.com/{added_at}.jpg"),
            matched_lyric: Some(lyric.into()),
            sync_metadata_version: 1,
            ..Default::default()
        };
        let data = SyncData {
            playlists: vec![
                playlist(1, song("first", 1, "same")),
                playlist(2, song("second", 2, "same")),
                playlist(3, song("third", 3, "different")),
            ],
            extensions: Map::from_iter([(
                LEGACY_CANDIDATES.into(),
                serde_json::json!([song("stored by an older desktop", 4, "same")]),
            )]),
            ..Default::default()
        };

        let restored = reload(&prepare(&data, None).unwrap()).await;
        let candidates = restored.extensions[LEGACY_CANDIDATES].as_array().unwrap();
        assert_eq!(candidates.len(), 2);
        assert!(candidates.iter().all(|candidate| candidate["name"] == ""));

        // 候选形状在读取和合并之间保持一致，否则没有改动也会重新上传
        let merged = crate::sync::merge::three_way_merge(&data, &restored, 0, &Default::default());
        assert_eq!(
            merged.extensions[LEGACY_CANDIDATES],
            restored.extensions[LEGACY_CANDIDATES]
        );
        assert!(!crate::sync::merge::has_data_changed(
            &restored,
            &crate::sync::merge::three_way_merge(&restored, &restored, 0, &Default::default())
        ));
    }

    /// 旧 JSON 备份里的整数可能是字符串，候选仍要能迁移进归档
    #[tokio::test]
    async fn legacy_json_candidates_with_string_integers_still_migrate() {
        let data = decode_legacy_json(serde_json::json!({
            LEGACY_CANDIDATES: [{
                "id": "1",
                "album": "netease",
                "durationMs": "215000",
                "addedAt": "1764000000000",
                "syncMetadataVersion": "1",
                "lyricSyncRevision": "0",
                "matchedSongId": 42,
                "matchedLyric": "kept"
            }]
        }))
        .unwrap();

        let restored = reload(&prepare(&data, None).unwrap()).await;
        let candidates = restored.extensions[LEGACY_CANDIDATES].as_array().unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0]["id"], 1);
        assert_eq!(candidates[0]["matchedSongId"], "42");
        assert_eq!(candidates[0]["matchedLyric"], "kept");
    }

    #[tokio::test]
    async fn legacy_bilibili_lyric_archive_round_trip_restores_the_latest_body() {
        let committed = SyncSong {
            id: "1".into(),
            album: "Bilibili|123|BVtest".into(),
            channel_id: Some("bilibili".into()),
            audio_id: Some("BVtest".into()),
            lyric_sync_edited: Some(true),
            lyric_sync_revision: 10,
            matched_lyric: Some("committed\n".into()),
            ..Default::default()
        };
        let mut data = SyncData::default();
        data.playlists.push(SyncPlaylist {
            id: "1".into(),
            name: "legacy".into(),
            songs: vec![SyncSong {
                sub_audio_id: Some("123".into()),
                matched_lyric: None,
                lyric_sync_revision: 9,
                ..committed.clone()
            }],
            created_at: 0,
            modified_at: 0,
            is_deleted: false,
            song_order_version: 1,
        });
        data.extensions
            .insert("lyricOverrides".into(), serde_json::json!([committed]));
        let prepared = prepare(&data, None).unwrap();
        let restored = load(&prepared.content, |path| {
            std::future::ready(
                prepared
                    .objects
                    .get(&path)
                    .cloned()
                    .ok_or_else(|| invalid("missing test object")),
            )
        })
        .await
        .unwrap();
        assert_eq!(
            restored.data.playlists[0].songs[0].matched_lyric.as_deref(),
            Some("committed\n")
        );
        assert_eq!(restored.data.playlists[0].songs[0].lyric_sync_revision, 10);
        assert_eq!(
            restored.data.extensions["lyricOverrides"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn corrupted_or_missing_remote_object_never_applies_partial_data() {
        let prepared = prepare(&SyncData::default(), None).unwrap();
        assert!(load(&prepared.content, |_| std::future::ready(Ok(vec![0])))
            .await
            .is_err());
        assert!(load(&prepared.content, |_| std::future::ready(Err(invalid(
            "remote missing"
        ))))
        .await
        .is_err());
    }

    #[test]
    fn rejects_missing_and_future_v4_versions() {
        for (protocol, schema) in [(0, 1), (4, 0), (5, 1), (4, 2)] {
            let content = write_envelope(
                V4_MAGIC,
                &V4Manifest {
                    protocol,
                    schema,
                    ..Default::default()
                }
                .encode_to_vec(),
            )
            .unwrap();
            let (version, raw) = envelope(&content).unwrap();
            assert_eq!(version, 4);
            let value: V4Manifest = proto_decode(&raw).unwrap();
            assert!(value.protocol != 4 || value.schema != 1);
        }
        assert!(canonical_object_path(&format!(
            "neriplayer-sync-v4-{}.zst",
            "a".repeat(64)
        )));
        assert!(!canonical_object_path("../neriplayer-sync-v4-evil.zst"));
    }

    /// 按 Android #719 的 ProtoNumber 手工拼出日分桶，wire 与 prost 两套解码都要读出同样的值
    #[test]
    fn android_bucket_hours_decode_through_archive_wire_and_round_trip() {
        fn text(output: &mut Vec<u8>, tag: u64, value: &str) {
            wire::number(output, tag << 3 | 2);
            wire::part(output, value.as_bytes());
        }
        fn int(output: &mut Vec<u8>, tag: u64, value: i64) {
            wire::number(output, tag << 3);
            wire::number(output, value as u64);
        }
        let mut hour = Vec::new();
        text(&mut hour, 1, "phone");
        int(&mut hour, 2, 3);
        int(&mut hour, 3, 1_800_000);
        int(&mut hour, 4, 6);
        int(&mut hour, 5, 45);
        let mut shard = Vec::new();
        text(&mut shard, 1, "phone");
        int(&mut shard, 4, 1);
        text(&mut shard, 7, "2026-11-24");
        let mut bucket = Vec::new();
        text(&mut bucket, 2, "b-new");
        int(&mut bucket, 6, 75);
        wire::number(&mut bucket, 17 << 3 | 2);
        wire::part(&mut bucket, &shard);
        text(&mut bucket, 18, "2026-11-24");
        wire::number(&mut bucket, 19 << 3 | 2);
        wire::part(&mut bucket, &hour);

        let decoded = wire::decode("bucket", &bucket).unwrap();
        assert_eq!(decoded["recordedLocalDate"], "2026-11-24");
        assert_eq!(
            decoded["counterShards"][0]["recordedLocalDate"],
            "2026-11-24"
        );
        assert_eq!(
            decoded["hourlyTotals"],
            serde_json::json!([{"deviceId": "phone", "epochStartedAt": 3, "hourStartAt": 1_800_000, "localHour": 6, "totalListenMs": 45}])
        );
        let model: crate::sync::models::SyncPlaybackStatBucket =
            serde_json::from_value(decoded.clone()).unwrap();
        assert_eq!(model.hourly_totals[0].total_listen_ms, 45);
        assert_eq!(
            wire::decode("bucket", &wire::encode("bucket", &decoded).unwrap()).unwrap(),
            decoded
        );

        let proto =
            crate::sync::proto_models::ProtoSyncPlaybackStatBucket::decode(bucket.as_slice())
                .unwrap();
        assert_eq!(proto.recorded_local_date.as_deref(), Some("2026-11-24"));
        assert_eq!(proto.hourly_totals[0].local_hour, 6);
        assert_eq!(
            proto.counter_shards[0].recorded_local_date.as_deref(),
            Some("2026-11-24")
        );
    }

    #[tokio::test]
    async fn v4_round_trip_preserves_hourly_totals_and_recorded_dates() {
        use crate::sync::models::{
            SyncPlaybackCounterShard, SyncPlaybackHourTotal, SyncPlaybackStatBucket,
        };
        let bucket = SyncPlaybackStatBucket {
            identity_key: "song".into(),
            play_count: 1,
            total_listen_ms: 75,
            recorded_local_date: Some("2026-11-24".into()),
            counter_shards: vec![SyncPlaybackCounterShard {
                device_id: "phone".into(),
                play_count: 1,
                total_listen_ms: 75,
                recorded_local_date: Some("2026-11-24".into()),
                ..Default::default()
            }],
            hourly_totals: vec![SyncPlaybackHourTotal {
                device_id: "phone".into(),
                epoch_started_at: 0,
                hour_start_at: 0,
                local_hour: 0,
                total_listen_ms: 75,
            }],
            ..Default::default()
        };
        let data = SyncData {
            playback_stat_buckets: vec![
                bucket.clone(),
                SyncPlaybackStatBucket {
                    identity_key: "legacy".into(),
                    play_count: 1,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let prepared = prepare(&data, None).unwrap();
        let restored = load(&prepared.content, |path| {
            std::future::ready(
                prepared
                    .objects
                    .get(&path)
                    .cloned()
                    .ok_or_else(|| invalid("missing object")),
            )
        })
        .await
        .unwrap();
        let buckets = &restored.data.playback_stat_buckets;
        let restored_bucket = buckets
            .iter()
            .find(|item| item.identity_key == "song")
            .unwrap();
        assert_eq!(restored_bucket.hourly_totals, bucket.hourly_totals);
        assert_eq!(
            restored_bucket.recorded_local_date,
            bucket.recorded_local_date
        );
        assert_eq!(restored_bucket.counter_shards, bucket.counter_shards);
        let legacy = buckets
            .iter()
            .find(|item| item.identity_key == "legacy")
            .unwrap();
        assert!(legacy.hourly_totals.is_empty() && legacy.recorded_local_date.is_none());
    }
}
