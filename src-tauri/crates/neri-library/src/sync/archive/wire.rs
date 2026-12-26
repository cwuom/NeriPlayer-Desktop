use serde_json::{Map, Value};

use neri_common::error::{AppError, AppResult};

pub(super) const MAX_RECORD_BYTES: usize = 32 * 1024 * 1024;
pub(super) const MAX_DECODED_OBJECTS: usize = 131_072;
const DISLIKE_KIND_SONG: &str = "SONG";
/// Android 的收藏歌单里，这两个字段缺省时取 `addedTime`，相等就不写出
const FAVORITE_TIMES: [&str; 2] = ["modifiedAt", "sortOrder"];

pub(super) fn invalid(message: &str) -> AppError {
    AppError::Other(format!("Sync archive: {message}"))
}

/// 还能解码多少个对象；嵌套消息和补出来的缺省消息都计入，因为它们同样占用内存
pub(super) struct ObjectBudget(usize);

impl ObjectBudget {
    pub fn new(maximum: usize) -> Self {
        Self(maximum)
    }
    pub fn remaining(&self) -> usize {
        self.0
    }
    fn take(&mut self) -> AppResult<()> {
        self.0 = self
            .0
            .checked_sub(1)
            .ok_or_else(|| invalid("decoded object budget exceeded"))?;
        Ok(())
    }
}

pub(super) struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }
    pub fn remaining(&self) -> usize {
        self.bytes.len() - self.position
    }
    pub fn byte(&mut self) -> AppResult<u8> {
        Ok(self.bytes(1)?[0])
    }
    pub fn bytes(&mut self, count: usize) -> AppResult<&'a [u8]> {
        if count > self.remaining() {
            return Err(invalid("truncated payload"));
        }
        let result = &self.bytes[self.position..self.position + count];
        self.position += count;
        Ok(result)
    }
    /// 看一眼后面的字节，不移动位置
    pub fn peek(&self, count: usize) -> AppResult<&'a [u8]> {
        self.bytes
            .get(self.position..self.position + count)
            .ok_or_else(|| invalid("truncated payload"))
    }
    pub fn number(&mut self) -> AppResult<u64> {
        let mut result = 0;
        for index in 0..10 {
            let byte = self.byte()?;
            if index == 9 && byte > 1 {
                return Err(invalid("integer overflow"));
            }
            result |= u64::from(byte & 127) << (index * 7);
            if byte < 128 {
                if index > 0 && byte == 0 {
                    return Err(invalid("noncanonical integer"));
                }
                return Ok(result);
            }
        }
        Err(invalid("integer overflow"))
    }
    pub fn count(&mut self, maximum: usize) -> AppResult<usize> {
        let value = self.number()?;
        if value > maximum as u64 {
            return Err(invalid("size exceeds budget"));
        }
        Ok(value as usize)
    }
    pub fn part(&mut self, maximum: usize) -> AppResult<&'a [u8]> {
        let count = self.count(maximum)?;
        self.bytes(count)
    }
    pub fn finish(&self) -> AppResult<()> {
        if self.remaining() != 0 {
            return Err(invalid("unexpected trailing bytes"));
        }
        Ok(())
    }
}

pub(super) fn number(output: &mut Vec<u8>, mut value: u64) {
    while value > 127 {
        output.push(value as u8 | 128);
        value >>= 7;
    }
    output.push(value as u8);
}

pub(super) fn part(output: &mut Vec<u8>, bytes: &[u8]) {
    number(output, bytes.len() as u64);
    output.extend_from_slice(bytes);
}

#[derive(Clone)]
pub(super) struct Field {
    pub key: u64,
    pub body: Vec<u8>,
}

pub(super) fn fields(bytes: &[u8]) -> AppResult<Vec<Field>> {
    let mut input = Cursor::new(bytes);
    let mut result = Vec::new();
    while input.remaining() > 0 {
        if result.len() >= 262_144 {
            return Err(invalid("field budget exceeded"));
        }
        let key = input.number()?;
        if key >> 3 == 0 || key >> 3 > 536_870_911 {
            return Err(invalid("invalid protobuf tag"));
        }
        let body = match key & 7 {
            0 => {
                let mut body = Vec::new();
                number(&mut body, input.number()?);
                body
            }
            1 => input.bytes(8)?.to_vec(),
            2 => input.part(MAX_RECORD_BYTES)?.to_vec(),
            5 => input.bytes(4)?.to_vec(),
            _ => return Err(invalid("unsupported protobuf wire type")),
        };
        result.push(Field { key, body });
    }
    Ok(result)
}

pub(super) fn field(output: &mut Vec<u8>, key: u64, body: &[u8]) {
    number(output, key);
    if key & 7 == 2 {
        part(output, body);
    } else {
        output.extend_from_slice(body);
    }
}

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Int,
    OptionalInt,
    Bool,
    OptionalBool,
    Text,
    OptionalText,
    Action,
    Message(&'static str),
    List(&'static str),
}
use Kind::*;
pub(super) type Schema = &'static [(&'static str, Kind)];

/// 字段的编号就是它在表里的位置加一，与 NeriPlayer-Core 的 `protocol/sync_data.proto` 一致
pub(super) fn schema(context: &str) -> AppResult<Schema> {
    Ok(match context {
        "data" => &[
            ("version", Text),
            ("deviceId", Text),
            ("deviceName", Text),
            ("lastModified", Int),
            ("playlists", List("playlist")),
            ("favoritePlaylists", List("favorite")),
            ("recentPlays", List("recent")),
            ("syncLog", List("log")),
            ("recentPlayDeletions", List("recentDeletion")),
            ("playbackStats", List("stat")),
            ("playbackStatsClearedAt", Int),
            ("playbackStatBuckets", List("bucket")),
            ("playlistSongDeletions", List("songDeletion")),
            ("playlistUsageStats", List("usage")),
            ("localPlaylistPlaybackStats", List("localStat")),
            ("localPlaylistPlaybackBuckets", List("localBucket")),
            ("biliVideoSkipRules", List("skip")),
            ("lyricOverrides", List("song")),
            ("playlistUsageDeletions", List("usageDeletion")),
            ("dislikeEntries", List("dislike")),
            ("dislikeDeletions", List("dislikeDeletion")),
        ],
        "playlist" => &[
            ("id", Int),
            ("name", Text),
            ("songs", List("song")),
            ("createdAt", Int),
            ("modifiedAt", Int),
            ("isDeleted", Bool),
            ("songOrderVersion", Int),
        ],
        "favorite" => &[
            ("id", Int),
            ("name", Text),
            ("coverUrl", OptionalText),
            ("trackCount", Int),
            ("source", Text),
            ("songs", List("song")),
            ("addedTime", Int),
            ("modifiedAt", Int),
            ("isDeleted", Bool),
            ("sortOrder", Int),
            ("browseId", OptionalText),
            ("playlistId", OptionalText),
            ("subtitle", OptionalText),
        ],
        "song" => &[
            ("id", Int),
            ("name", Text),
            ("artist", Text),
            ("album", Text),
            ("albumId", Int),
            ("durationMs", Int),
            ("coverUrl", OptionalText),
            ("mediaUri", OptionalText),
            ("addedAt", Int),
            ("matchedLyric", OptionalText),
            ("matchedTranslatedLyric", OptionalText),
            ("matchedLyricSource", OptionalText),
            ("matchedSongId", OptionalText),
            ("userLyricOffsetMs", Int),
            ("customCoverUrl", OptionalText),
            ("customName", OptionalText),
            ("customArtist", OptionalText),
            ("originalName", OptionalText),
            ("originalArtist", OptionalText),
            ("originalCoverUrl", OptionalText),
            ("originalLyric", OptionalText),
            ("originalTranslatedLyric", OptionalText),
            ("channelId", OptionalText),
            ("audioId", OptionalText),
            ("subAudioId", OptionalText),
            ("playlistContextId", OptionalText),
            ("syncMembershipTokens", List("token")),
            ("syncMetadataVersion", Int),
            ("legacyAddedAt", OptionalInt),
            ("lyricSyncRevision", Int),
            ("lyricSyncEdited", OptionalBool),
            ("matchedRomanizedLyric", OptionalText),
            ("originalRomanizedLyric", OptionalText),
        ],
        "recent" => &[
            ("songId", Int),
            ("song", Message("song")),
            ("playedAt", Int),
            ("deviceId", Text),
            ("resumePositionMs", Int),
        ],
        "recentDeletion" => &[
            ("songId", Int),
            ("album", Text),
            ("mediaUri", OptionalText),
            ("deletedAt", Int),
            ("deviceId", Text),
        ],
        "log" => &[
            ("timestamp", Int),
            ("deviceId", Text),
            ("action", Action),
            ("playlistId", OptionalInt),
            ("songId", OptionalInt),
            ("details", OptionalText),
        ],
        "token" => &[("deviceId", Text), ("counter", Int)],
        "shard" => &[
            ("deviceId", Text),
            ("epochStartedAt", Int),
            ("totalListenMs", Int),
            ("playCount", Int),
            ("firstPlayedAt", Int),
            ("lastPlayedAt", Int),
            ("recordedLocalDate", OptionalText),
        ],
        "hour" => &[
            ("deviceId", Text),
            ("epochStartedAt", Int),
            ("hourStartAt", Int),
            ("localHour", Int),
            ("totalListenMs", Int),
        ],
        "stat" => &[
            ("identityKey", Text),
            ("name", Text),
            ("artist", Text),
            ("album", Text),
            ("totalListenMs", Int),
            ("playCount", Int),
            ("lastPlayedAt", Int),
            ("firstPlayedAt", Int),
            ("coverUrl", OptionalText),
            ("durationMs", Int),
            ("mediaUri", OptionalText),
            ("id", Int),
            ("albumId", Int),
            ("counterBaseListenMs", Int),
            ("counterBasePlayCount", Int),
            ("counterShards", List("shard")),
            ("moods", List("mood")),
        ],
        "mood" => &[
            ("source", Text),
            ("moods", Text),
            ("tags", Text),
            ("bpm", OptionalInt),
            ("subject", OptionalText),
            ("revision", Int),
        ],
        "bucket" => &[
            ("dayStartAt", Int),
            ("identityKey", Text),
            ("name", Text),
            ("artist", Text),
            ("album", Text),
            ("totalListenMs", Int),
            ("playCount", Int),
            ("lastPlayedAt", Int),
            ("firstPlayedAt", Int),
            ("coverUrl", OptionalText),
            ("durationMs", Int),
            ("mediaUri", OptionalText),
            ("id", Int),
            ("albumId", Int),
            ("counterBaseListenMs", Int),
            ("counterBasePlayCount", Int),
            ("counterShards", List("shard")),
            ("recordedLocalDate", OptionalText),
            ("hourlyTotals", List("hour")),
        ],
        "songDeletion" => &[
            ("playlistId", Int),
            ("songId", Int),
            ("album", Text),
            ("mediaUri", OptionalText),
            ("deletedAt", Int),
            ("deviceId", Text),
            ("removedMembershipTokens", List("token")),
        ],
        "usage" => &[
            ("playlistKey", Text),
            ("source", Text),
            ("id", Int),
            ("subtype", OptionalText),
            ("name", Text),
            ("coverUrl", OptionalText),
            ("trackCount", Int),
            ("lastOpenedAt", Int),
            ("firstOpenedAt", Int),
            ("openCount", Int),
            ("counterBaseOpenCount", Int),
            ("counterShards", List("shard")),
            ("fid", Int),
            ("mid", Int),
            ("browseId", OptionalText),
            ("playlistId", OptionalText),
            ("subtitle", OptionalText),
            ("observedDeletionTokens", List("token")),
        ],
        "localStat" => &[
            ("playlistId", Int),
            ("totalPlayCount", Int),
            ("lastPlayedAt", Int),
            ("firstPlayedAt", Int),
            ("counterBasePlayCount", Int),
            ("counterShards", List("shard")),
        ],
        "localBucket" => &[
            ("dayStartAt", Int),
            ("playlistId", Int),
            ("playCount", Int),
            ("lastPlayedAt", Int),
            ("firstPlayedAt", Int),
            ("counterBasePlayCount", Int),
            ("counterShards", List("shard")),
        ],
        "skip" => &[
            ("bvid", Text),
            ("cid", Int),
            ("intervals", List("interval")),
            ("modifiedAt", Int),
            ("isDeleted", Bool),
        ],
        "interval" => &[("startMs", Int), ("endMs", Int)],
        "usageDeletion" => &[
            ("playlistKey", Text),
            ("deletionTokens", List("token")),
            ("deletedAt", Int),
        ],
        "dislike" => &[
            ("key", Text),
            ("kind", Text),
            ("suppressCount", OptionalInt),
            ("suppressUsed", Int),
            ("blockUntilMs", OptionalInt),
            ("permanent", Bool),
            ("createdAtMs", Int),
            ("updatedAtMs", Int),
            ("title", OptionalText),
            ("subtitle", OptionalText),
        ],
        "dislikeDeletion" => &[("key", Text), ("kind", Text), ("deletedAt", Int)],
        _ => return Err(invalid("unknown record schema")),
    })
}

pub(super) const ACTIONS: &[&str] = &[
    "CREATE_PLAYLIST",
    "DELETE_PLAYLIST",
    "RENAME_PLAYLIST",
    "ADD_SONG",
    "REMOVE_SONG",
    "REORDER_SONGS",
    "PLAY_SONG",
];

pub(super) fn narrow_integer(context: &str, name: &str) -> bool {
    matches!(
        (context, name),
        ("playlist", "songOrderVersion")
            | ("song", "syncMetadataVersion")
            | ("favorite", "trackCount")
            | ("stat" | "bucket", "playCount" | "counterBasePlayCount")
            | ("shard", "playCount")
            | ("hour", "localHour")
            | ("mood", "bpm" | "revision")
            | ("usage", "trackCount" | "openCount")
            | ("dislike", "suppressCount" | "suppressUsed")
    )
}

/// 旧 JSON 备份允许把整数写成字符串
fn integer(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_str()?.parse().ok())
}

pub(super) fn validate_json(context: &str, value: &Value) -> AppResult<()> {
    let object = value
        .as_object()
        .ok_or_else(|| invalid("record must be an object"))?;
    let definitions = schema(context)?;
    for (name, value) in object {
        if context == "data" && name == "_legacyLyricCandidates" {
            for candidate in value
                .as_array()
                .ok_or_else(|| invalid("legacy lyric candidates must be a list"))?
            {
                validate_json("song", candidate)?;
            }
            continue;
        }
        let alias = if context == "song" {
            match name.as_str() {
                "lyric" => "matchedLyric",
                "translatedLyric" => "matchedTranslatedLyric",
                "lyricSource" => "matchedLyricSource",
                "lyricSongId" => "matchedSongId",
                other => other,
            }
        } else {
            name.as_str()
        };
        let (_, kind) = definitions
            .iter()
            .find(|(key, _)| *key == alias)
            .ok_or_else(|| invalid("record contains unsupported future JSON fields"))?;
        match kind {
            List(child) => {
                for item in value
                    .as_array()
                    .ok_or_else(|| invalid("record list expected"))?
                {
                    validate_json(child, item)?;
                }
            }
            Message(child) => validate_json(child, value)?,
            OptionalInt if value.is_null() => {}
            Int | OptionalInt => {
                let integer = integer(value).ok_or_else(|| invalid("integer expected"))?;
                if narrow_integer(context, alias) {
                    i32::try_from(integer).map_err(|_| invalid("Android integer overflow"))?;
                }
            }
            Text if !value.is_string() => return Err(invalid("text expected")),
            OptionalText
                if !(value.is_null()
                    || value.is_string()
                    || (context == "song"
                        && alias == "matchedSongId"
                        && value.as_i64().is_some())) =>
            {
                return Err(invalid("nullable text expected"))
            }
            Bool if !value.is_boolean() => return Err(invalid("boolean expected")),
            OptionalBool if !value.is_null() && !value.is_boolean() => {
                return Err(invalid("nullable boolean expected"))
            }
            Action if !ACTIONS.iter().any(|action| value.as_str() == Some(*action)) => {
                return Err(invalid("invalid action"))
            }
            _ => {}
        }
    }
    Ok(())
}

/// 同一份内容必须与 Android 编码出相同的字节：字段按编号升序，等于默认值的字段不写。
/// V5 按整条记录的字节比较改动，多写一个零也会被当成改过
pub(super) fn encode(context: &str, value: &Value) -> AppResult<Vec<u8>> {
    validate_json(context, value)?;
    let object = value
        .as_object()
        .ok_or_else(|| invalid("record must be an object"))?;
    let mut output = Vec::new();
    for (index, (name, kind)) in schema(context)?.iter().enumerate() {
        let Some(value) = object.get(*name).filter(|value| !value.is_null()) else {
            continue;
        };
        let key = ((index + 1) as u64) << 3;
        match kind {
            List(child) => {
                let values = value.as_array().ok_or_else(|| invalid("list expected"))?;
                for item in values {
                    field(&mut output, key | 2, &encode(child, item)?);
                }
            }
            Message(child) => {
                let message = encode(child, value)?;
                if !message.is_empty() {
                    field(&mut output, key | 2, &message);
                }
            }
            Text | OptionalText => {
                let text = value.as_str().ok_or_else(|| invalid("text expected"))?;
                if !text.is_empty() || matches!(kind, OptionalText) {
                    field(&mut output, key | 2, text.as_bytes());
                }
            }
            Bool | OptionalBool => {
                let boolean = value.as_bool().ok_or_else(|| invalid("boolean expected"))?;
                if boolean || matches!(kind, OptionalBool) {
                    number(&mut output, key);
                    number(&mut output, u64::from(boolean));
                }
            }
            Int | OptionalInt | Action => {
                let integer = if matches!(kind, Action) {
                    ACTIONS
                        .iter()
                        .position(|action| value.as_str() == Some(*action))
                        .ok_or_else(|| invalid("invalid action"))? as i64
                } else {
                    integer(value).ok_or_else(|| invalid("integer expected"))?
                };
                if narrow_integer(context, name) {
                    i32::try_from(integer).map_err(|_| invalid("Android integer overflow"))?;
                }
                let default = if context == "favorite" && FAVORITE_TIMES.contains(name) {
                    self::integer(&object["addedTime"]).unwrap_or(0)
                } else {
                    0
                };
                if integer != default || matches!(kind, OptionalInt) {
                    number(&mut output, key);
                    number(&mut output, integer as u64);
                }
            }
        }
        if output.len() > MAX_RECORD_BYTES {
            return Err(invalid("record exceeds budget"));
        }
    }
    Ok(output)
}

/// 按归档格式编码某个列表段里的一条记录；空值与默认值不写出，同样内容的字节必然相同
pub(in crate::sync) fn encode_section_record(section: &str, value: &Value) -> AppResult<Vec<u8>> {
    match schema("data")?.iter().find(|(name, _)| *name == section) {
        Some((_, List(child))) => encode(child, value),
        _ => Err(invalid("unknown record section")),
    }
}

/// 读取端解码这条记录时会计入预算的对象数，写入前据此判断对方读不读得回来
pub(super) fn object_count(context: &str, value: &Value) -> AppResult<usize> {
    let mut count = 1;
    for (name, kind) in schema(context)? {
        let value = &value[*name];
        match kind {
            // 解码时先补一份缺省消息，再被实际内容替换，两份都计入
            Message(child) => {
                count += object_count(child, &Value::Null)?;
                if value.is_object() {
                    count += object_count(child, value)?;
                }
            }
            List(child) => {
                for item in value.as_array().into_iter().flatten() {
                    count += object_count(child, item)?;
                }
            }
            _ => {}
        }
    }
    Ok(count)
}

pub(super) fn decode(context: &str, bytes: &[u8]) -> AppResult<Value> {
    decode_budgeted(context, bytes, &mut ObjectBudget::new(MAX_DECODED_OBJECTS))
}

pub(super) fn decode_budgeted(
    context: &str,
    bytes: &[u8],
    objects: &mut ObjectBudget,
) -> AppResult<Value> {
    decode_inner(context, bytes, objects, 0)
}

fn decode_inner(
    context: &str,
    bytes: &[u8],
    objects: &mut ObjectBudget,
    depth: usize,
) -> AppResult<Value> {
    if depth > 8 {
        return Err(invalid("decoded nesting budget exceeded"));
    }
    objects.take()?;
    let definitions = schema(context)?;
    let mut object = Map::new();
    for (name, kind) in definitions {
        let default = match kind {
            List(_) => Value::Array(Vec::new()),
            Int => Value::from(0),
            Bool => Value::Bool(false),
            Text => Value::String(String::new()),
            Action => Value::String(ACTIONS[0].into()),
            Message(child) => decode_inner(child, &[], objects, depth + 1)?,
            OptionalText | OptionalBool | OptionalInt => Value::Null,
        };
        object.insert((*name).into(), default);
    }
    // Android 不写出等于默认值的字段，「不喜欢」条目的 kind 默认是 SONG 而不是空串
    if matches!(context, "dislike" | "dislikeDeletion") {
        object.insert("kind".into(), Value::String(DISLIKE_KIND_SONG.into()));
    }
    let mut favorite_times: Vec<_> = FAVORITE_TIMES.to_vec();
    for entry in fields(bytes)? {
        let Some((name, kind)) = definitions.get((entry.key >> 3) as usize - 1) else {
            return Err(invalid("record contains unsupported future fields"));
        };
        let length_delimited = matches!(kind, Text | OptionalText | Message(_) | List(_));
        if (entry.key & 7 == 2) != length_delimited || (!length_delimited && entry.key & 7 != 0) {
            return Err(invalid("record wire type mismatch"));
        }
        let value = match kind {
            Text | OptionalText => Value::String(
                std::str::from_utf8(&entry.body)
                    .map_err(|_| invalid("invalid UTF-8"))?
                    .into(),
            ),
            Message(child) | List(child) => decode_inner(child, &entry.body, objects, depth + 1)?,
            Int | OptionalInt | Bool | OptionalBool | Action => {
                let mut cursor = Cursor::new(&entry.body);
                let integer = cursor.number()?;
                cursor.finish()?;
                if matches!(kind, Int | OptionalInt) && narrow_integer(context, name) {
                    i32::try_from(integer as i64)
                        .map_err(|_| invalid("Android integer overflow"))?;
                }
                match kind {
                    Bool | OptionalBool => {
                        if integer > 1 {
                            return Err(invalid("invalid boolean"));
                        }
                        Value::Bool(integer == 1)
                    }
                    Action => Value::String(
                        ACTIONS
                            .get(integer as usize)
                            .ok_or_else(|| invalid("invalid action"))?
                            .to_string(),
                    ),
                    _ => Value::from(integer as i64),
                }
            }
        };
        favorite_times.retain(|time| time != name);
        if matches!(kind, List(_)) {
            object
                .get_mut(*name)
                .unwrap()
                .as_array_mut()
                .unwrap()
                .push(value);
        } else {
            object.insert((*name).into(), value);
        }
    }
    if context == "favorite" {
        for name in favorite_times {
            object.insert(name.into(), object["addedTime"].clone());
        }
    }
    Ok(Value::Object(object))
}

/// 每个字段都不等于默认值的一条记录，按 Android 的字段顺序和类型写出
#[cfg(test)]
pub(super) fn populated(context: &str) -> Vec<u8> {
    let mut output = Vec::new();
    for (index, (name, kind)) in schema(context).unwrap().iter().enumerate() {
        let key = ((index + 1) as u64) << 3;
        match kind {
            // 歌单头不内嵌歌曲
            List("song") => {}
            Message(child) | List(child) => field(&mut output, key | 2, &populated(child)),
            Text | OptionalText => field(&mut output, key | 2, format!(" {name} ").as_bytes()),
            Bool | OptionalBool | Action => {
                number(&mut output, key);
                number(&mut output, 1);
            }
            Int | OptionalInt => {
                number(&mut output, key);
                number(&mut output, index as u64 + 100);
            }
        }
    }
    output
}

pub(super) fn context(kind: u8) -> AppResult<&'static str> {
    Ok(match kind {
        1 => "playlist",
        2 | 4 | 15 => "song",
        3 => "favorite",
        5 => "recent",
        6 => "log",
        7 => "recentDeletion",
        8 => "stat",
        9 => "bucket",
        10 => "songDeletion",
        11 => "usage",
        12 => "localStat",
        13 => "localBucket",
        14 => "skip",
        16 => "usageDeletion",
        _ => return Err(invalid("invalid record kind")),
    })
}

pub(super) fn section(kind: u8) -> AppResult<&'static str> {
    Ok(match kind {
        1 | 2 => "playlists",
        3 | 4 => "favoritePlaylists",
        5 => "recentPlays",
        6 => "syncLog",
        7 => "recentPlayDeletions",
        8 => "playbackStats",
        9 => "playbackStatBuckets",
        10 => "playlistSongDeletions",
        11 => "playlistUsageStats",
        12 => "localPlaylistPlaybackStats",
        13 => "localPlaylistPlaybackBuckets",
        14 => "biliVideoSkipRules",
        15 => "lyricOverrides",
        16 => "playlistUsageDeletions",
        _ => return Err(invalid("invalid record section")),
    })
}
