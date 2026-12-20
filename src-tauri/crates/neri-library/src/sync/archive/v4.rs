//! 旧版应用写出 V4 归档的方式。应用只写 V5，这里只为升级和兼容性测试生成 V4 归档

use std::collections::BTreeMap;

use super::*;

/// 旧版应用发布的归档
pub(crate) fn prepare(
    data: &SyncData,
    publication_id: Option<String>,
) -> AppResult<PreparedArchive> {
    let data = publishable(data)?;
    let mut budget = WriteBudget {
        bytes: MAX_METADATA_BYTES,
        records: MAX_RECORDS,
        objects: wire::MAX_DECODED_OBJECTS,
    };
    let fits = |result: WriteResult<Records>| result.map_err(|_| invalid("library exceeds V4"));
    let header = encode_header(&data, &mut budget).map_err(|_| invalid("library exceeds V4"))?;
    let main = fits(write_records(&data, &mut budget, &mut |_| Ok(())))?;
    let legacy = fits(write_legacy_records(&data, &mut budget, &mut |_| Ok(())))?;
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
