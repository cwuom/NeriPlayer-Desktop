//! 归档的字段表和 prost 模型都是手写的，编号以 NeriPlayer-Core 的 `protocol/sync_data.proto` 为准

use std::collections::BTreeMap;
use std::fmt::Debug;

use prost::Message;

use super::wire::{self, Kind};
use crate::sync::models::{sync_action_from_code, sync_action_to_code};
use crate::sync::proto_models::*;

struct Field {
    /// 类型连同 optional、repeated，例如 `repeated SyncSong`
    kind: String,
    name: String,
    number: usize,
}

/// 消息和枚举都读成名字到字段的表。那份文件每个字段占一行，枚举值没有类型
fn protocol() -> BTreeMap<String, Vec<Field>> {
    let path = std::path::Path::new(env!("NERI_CORE_DIR")).join("protocol/sync_data.proto");
    let mut messages = BTreeMap::<String, Vec<Field>>::new();
    let mut current = String::new();
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let line = line.split("//").next().unwrap().trim();
        if let Some(name) = line
            .strip_prefix("message ")
            .or_else(|| line.strip_prefix("enum "))
        {
            current = name.trim_end_matches(" {").into();
            messages.insert(current.clone(), Vec::new());
        } else if let (false, Some((declaration, number))) =
            (current.is_empty(), line.split_once(" = "))
        {
            let (kind, name) = declaration.rsplit_once(' ').unwrap_or(("", declaration));
            messages.get_mut(&current).unwrap().push(Field {
                kind: kind.into(),
                name: name.into(),
                number: number.trim_end_matches(';').parse().unwrap(),
            });
        }
    }
    messages
}

/// 从 `context` 起逐个字段核对，嵌套的消息顺着往下走
fn compare(
    context: &str,
    message: &str,
    protocol: &BTreeMap<String, Vec<Field>>,
    seen: &mut BTreeMap<String, String>,
) {
    if let Some(known) = seen.insert(message.into(), context.into()) {
        assert_eq!(known, context, "{message} is read with two tables");
        return;
    }
    let schema = wire::schema(context).unwrap();
    let expected = &protocol[message];
    assert_eq!(schema.len(), expected.len(), "{message}");
    for (index, ((name, kind), field)) in schema.iter().zip(expected).enumerate() {
        let place = format!("{message}.{name}");
        assert_eq!(
            (*name, index + 1),
            (field.name.as_str(), field.number),
            "{place}"
        );
        let integer = if wire::narrow_integer(context, name) {
            "int32"
        } else {
            "int64"
        };
        let child = field.kind.rsplit(' ').next().unwrap();
        let expected_kind = match kind {
            Kind::Int => integer.into(),
            Kind::OptionalInt => format!("optional {integer}"),
            Kind::Bool => "bool".into(),
            Kind::OptionalBool => "optional bool".into(),
            Kind::Text => "string".into(),
            Kind::OptionalText => "optional string".into(),
            Kind::Action => "SyncAction".into(),
            Kind::Message(context) => {
                compare(context, child, protocol, seen);
                child.into()
            }
            Kind::List(context) => {
                compare(context, child, protocol, seen);
                format!("repeated {child}")
            }
        };
        assert_eq!(field.kind, expected_kind, "{place}");
    }
}

#[test]
fn the_archive_table_has_the_shared_field_numbers() {
    let protocol = protocol();
    let mut seen = BTreeMap::new();
    compare("data", "SyncData", &protocol, &mut seen);
    seen.insert("SyncAction".into(), String::new());
    assert!(seen.keys().eq(protocol.keys()));
}

#[test]
fn actions_have_the_shared_numbers() {
    let actions = &protocol()["SyncAction"];
    assert_eq!(wire::ACTIONS.len(), actions.len());
    for (index, action) in actions.iter().enumerate() {
        assert_eq!(
            (index, wire::ACTIONS[index]),
            (action.number, action.name.as_str())
        );
        assert_eq!(sync_action_to_code(&action.name), action.number as i32);
        assert_eq!(sync_action_from_code(action.number as i32), action.name);
    }
}

/// 只写出一个字段再解码，看模型里变了的是哪一个
fn decoded_field<M: Message + Default + Debug>(field: &Field) -> Option<String> {
    let mut bytes = Vec::new();
    let number = (field.number as u64) << 3;
    match field.kind.rsplit(' ').next().unwrap() {
        "string" => wire::field(&mut bytes, number | 2, b"x"),
        "int32" | "int64" | "bool" | "SyncAction" => wire::field(&mut bytes, number, &[1]),
        _ => wire::field(&mut bytes, number | 2, &[]),
    }
    let decoded = format!("{:#?}", M::decode(bytes.as_slice()).unwrap());
    let changed = format!("{:#?}", M::default());
    let line = decoded
        .lines()
        .zip(changed.lines())
        .find_map(|(line, before)| (line != before).then_some(line))?;
    Some(line.trim().split(':').next().unwrap().to_owned())
}

fn snake_case(name: &str) -> String {
    name.chars().fold(String::new(), |mut result, letter| {
        if letter.is_ascii_uppercase() {
            result.push('_');
        }
        result.push(letter.to_ascii_lowercase());
        result
    })
}

/// 单文件备份用的模型比归档少几个列表，`absent` 写明是哪些，其余必须一个不差
fn assert_model<M: Message + Default + Debug>(message: &str, absent: &[&str]) {
    for field in &protocol()[message] {
        let expected = (!absent.contains(&field.name.as_str())).then(|| snake_case(&field.name));
        assert_eq!(
            decoded_field::<M>(field),
            expected,
            "{message}.{}",
            field.name
        );
    }
}

#[test]
fn the_backup_models_have_the_shared_field_numbers() {
    assert_model::<ProtoSyncData>(
        "SyncData",
        &[
            "playlistUsageStats",
            "localPlaylistPlaybackStats",
            "localPlaylistPlaybackBuckets",
            "biliVideoSkipRules",
            "lyricOverrides",
            "playlistUsageDeletions",
            "dislikeEntries",
            "dislikeDeletions",
        ],
    );
    assert_model::<ProtoSyncPlaylist>("SyncPlaylist", &[]);
    assert_model::<ProtoSyncSong>("SyncSong", &[]);
    assert_model::<ProtoSyncRecentPlay>("SyncRecentPlay", &[]);
    assert_model::<ProtoSyncRecentPlayDeletion>("SyncRecentPlayDeletion", &[]);
    assert_model::<ProtoSyncFavoritePlaylist>("SyncFavoritePlaylist", &[]);
    assert_model::<ProtoSyncLogEntry>("SyncLogEntry", &[]);
    assert_model::<ProtoSyncCausalToken>("SyncCausalToken", &[]);
    assert_model::<ProtoSyncTrackStat>("SyncTrackStat", &[]);
    assert_model::<ProtoSyncTrackMood>("SyncTrackMood", &[]);
    assert_model::<ProtoSyncPlaybackCounterShard>("SyncPlaybackCounterShard", &[]);
    assert_model::<ProtoSyncPlaybackHourTotal>("SyncPlaybackHourTotal", &[]);
    assert_model::<ProtoSyncPlaybackStatBucket>("SyncPlaybackStatBucket", &[]);
    assert_model::<ProtoSyncPlaylistSongDeletion>("SyncPlaylistSongDeletion", &[]);
}
