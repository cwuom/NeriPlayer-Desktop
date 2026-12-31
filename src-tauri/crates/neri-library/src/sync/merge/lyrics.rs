//! 歌词覆盖记录的规整、选取与收敛

use super::*;
use crate::sync::archive::MAX_EXPANDED_BYTES;

pub fn converge_lyrics(
    data: &mut SyncData,
    validate_references: bool,
) -> neri_common::error::AppResult<()> {
    let mut overrides: HashMap<String, SyncSong> = HashMap::new();
    let mut legacy_states = Vec::new();
    if let Some(values) = data
        .extensions
        .get("lyricOverrides")
        .and_then(serde_json::Value::as_array)
    {
        for value in values {
            let song: SyncSong = serde_json::from_value(value.clone()).map_err(|error| {
                neri_common::error::AppError::Other(format!("Invalid lyric override: {error}"))
            })?;
            let song = normalize_lyric_state(&song);
            if holds_legacy_state(&song) {
                legacy_states.push(song.clone());
            }
            select_lyric_override(&mut overrides, song);
        }
    }
    if validate_references {
        for song in data
            .playlists
            .iter()
            .flat_map(|playlist| playlist.songs.iter())
            .chain(
                data.favorite_playlists
                    .iter()
                    .flat_map(|playlist| playlist.songs.iter()),
            )
            .chain(data.recent_plays.iter().map(|play| &play.song))
        {
            if song.lyric_sync_edited.is_some()
                && (song.lyric_sync_revision > 0 || song.lyric_sync_edited == Some(true))
                && overrides
                    .get(&song.identity().stable_key())
                    .is_none_or(|item| item.lyric_sync_revision < song.lyric_sync_revision)
            {
                return Err(neri_common::error::AppError::Other(
                    "Sync lyric reference has no committed override".into(),
                ));
            }
        }
    }
    for song in data
        .playlists
        .iter()
        .flat_map(|playlist| playlist.songs.iter())
        .chain(
            data.favorite_playlists
                .iter()
                .flat_map(|playlist| playlist.songs.iter()),
        )
        .chain(data.recent_plays.iter().map(|play| &play.song))
    {
        select_lyric_override(&mut overrides, normalize_lyric_state(song));
    }
    if validate_references {
        require_lyric_capacity(data, &overrides, MAX_EXPANDED_BYTES)?;
    }
    for song in data
        .playlists
        .iter_mut()
        .flat_map(|playlist| playlist.songs.iter_mut())
        .chain(
            data.favorite_playlists
                .iter_mut()
                .flat_map(|playlist| playlist.songs.iter_mut()),
        )
        .chain(data.recent_plays.iter_mut().map(|play| &mut play.song))
    {
        let mut normalized = normalize_lyric_state(song);
        if let Some(latest) = overrides.get(&song.identity().stable_key()) {
            copy_lyric_state(&mut normalized, latest);
        }
        *song = normalized;
    }
    retain_displaced_lyrics(data, legacy_states, &overrides)?;
    let mut values: Vec<_> = overrides.into_iter().collect();
    values.sort_by(|left, right| left.0.cmp(&right.0));
    let values = values
        .into_iter()
        .map(|(_, song)| serde_json::to_value(lyric_override_record(&song)))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            neri_common::error::AppError::Other(format!("Serialize lyric overrides: {error}"))
        })?;
    if !values.is_empty() || data.extensions.contains_key("lyricOverrides") {
        data.extensions
            .insert("lyricOverrides".into(), serde_json::Value::Array(values));
    }
    Ok(())
}

/// 归档里每首歌的歌词只有一份，还原后每个歌单、收藏和播放记录条目各有一份全文。
/// 复制之前先算好总量，一首很长的歌词配上几千条播放记录也不会占满内存
pub(super) fn require_lyric_capacity(
    data: &SyncData,
    overrides: &HashMap<String, SyncSong>,
    maximum: usize,
) -> neri_common::error::AppResult<()> {
    let mut remaining = maximum;
    for song in data
        .playlists
        .iter()
        .flat_map(|playlist| playlist.songs.iter())
        .chain(
            data.favorite_playlists
                .iter()
                .flat_map(|playlist| playlist.songs.iter()),
        )
        .chain(data.recent_plays.iter().map(|play| &play.song))
    {
        let bytes = overrides
            .get(&song.identity().stable_key())
            .map_or(0, |latest| {
                lyric_texts(latest)
                    .into_iter()
                    .flatten()
                    .map(String::len)
                    .sum()
            });
        remaining = remaining.checked_sub(bytes).ok_or_else(|| {
            neri_common::error::AppError::Other(
                "Sync lyrics expand beyond the sync capacity".into(),
            )
        })?;
    }
    Ok(())
}

/// 由旧歌词归一化而来的登记条目被替换时，把它保存的全文交还候选名单，
/// 否则这份来源未知的文本会随登记表一起消失（对齐 Android SyncLyricCandidates.displaced）
fn retain_displaced_lyrics(
    data: &mut SyncData,
    before: Vec<SyncSong>,
    after: &HashMap<String, SyncSong>,
) -> neri_common::error::AppResult<()> {
    let displaced: Vec<SyncSong> = before
        .into_iter()
        .filter(|song| {
            after
                .get(&song.identity().stable_key())
                .filter(|current| holds_legacy_state(current))
                .is_none_or(|current| lyric_state_key(current) != lyric_state_key(song))
        })
        .map(|mut song| {
            song.lyric_sync_edited = None;
            song.lyric_sync_revision = 0;
            song
        })
        .collect();
    if displaced.is_empty() {
        return Ok(());
    }
    crate::sync::archive::retain_legacy_lyrics(&mut data.extensions, displaced.iter())
}

fn holds_legacy_state(song: &SyncSong) -> bool {
    song.lyric_sync_edited == Some(true) && song.lyric_sync_revision == 1 && has_lyric_text(song)
}

/// 一次编辑里可以单独不动的部分
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LyricPart {
    Original,
    Translated,
    Romanized,
}

/// 一次编辑没有动的部分
#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct UntouchedLyrics {
    /// 播放中的那份里存着的，别的设备后来改了、清空了都听存着的最新一份
    pub keeps: Vec<LyricPart>,
    /// 只是取来显示的，没有存着更新的就跟着这次一起存
    pub shown: Vec<LyricPart>,
}

fn lyric_part(song: &SyncSong, part: LyricPart) -> &Option<String> {
    match part {
        LyricPart::Original => &song.matched_lyric,
        LyricPart::Translated => &song.matched_translated_lyric,
        LyricPart::Romanized => &song.matched_romanized_lyric,
    }
}

fn copy_lyric_part(target: &mut SyncSong, source: &SyncSong, part: LyricPart) {
    match part {
        LyricPart::Original => {
            target.matched_lyric = source.matched_lyric.clone();
            target.original_lyric = source.original_lyric.clone();
            target.matched_lyric_source = source.matched_lyric_source.clone();
        }
        LyricPart::Translated => {
            target.matched_translated_lyric = source.matched_translated_lyric.clone();
            target.original_translated_lyric = source.original_translated_lyric.clone();
        }
        LyricPart::Romanized => {
            target.matched_romanized_lyric = source.matched_romanized_lyric.clone();
            target.original_romanized_lyric = source.original_romanized_lyric.clone();
        }
    }
}

/// 正在播放的那份可能是同步之前的，不知道别的设备（时钟还可能更快）改过歌词，
/// 它的修订号比存着的小，这次编辑就会在同步时被旧歌词盖掉
fn newer_than_stored(
    extensions: &serde_json::Map<String, serde_json::Value>,
    song: &SyncSong,
    untouched: &UntouchedLyrics,
) -> SyncSong {
    let mut song = normalize_lyric_state(song);
    let key = song.identity().stable_key();
    let stored = extensions
        .get("lyricOverrides")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| serde_json::from_value::<SyncSong>(value.clone()).ok())
        .filter(|stored| stored.identity().stable_key() == key)
        .max_by_key(|stored| stored.lyric_sync_revision);
    let Some(stored) = stored else {
        return song;
    };
    // 用户没动的部分，播放中的那份又可能还没收到别的设备改的，用存着的
    for part in &untouched.keeps {
        copy_lyric_part(&mut song, &stored, *part);
    }
    for part in &untouched.shown {
        if lyric_part(&stored, *part).is_some() {
            copy_lyric_part(&mut song, &stored, *part);
        }
    }
    if lyric_payload_key(&stored) != lyric_payload_key(&song) {
        song.lyric_sync_revision = song
            .lyric_sync_revision
            .max(stored.lyric_sync_revision.saturating_add(1));
    }
    song
}

/// 把一首歌当前的歌词状态并入覆盖记录，修订号更高才替换（对齐 Android SyncLyricOverrideStore）。
/// `untouched` 是这次编辑没有动的部分，返回最后记下的歌词
pub fn record_lyric_override(
    extensions: &mut serde_json::Map<String, serde_json::Value>,
    song: &SyncSong,
    untouched: &UntouchedLyrics,
) -> neri_common::error::AppResult<SyncSong> {
    let song = newer_than_stored(extensions, song, untouched);
    let mut data = SyncData {
        extensions: std::mem::take(extensions),
        playlists: vec![SyncPlaylist {
            id: String::new(),
            name: String::new(),
            songs: vec![song.clone()],
            created_at: 0,
            modified_at: 0,
            is_deleted: false,
            song_order_version: DISPLAY_ORDER_SONG_ORDER_VERSION,
        }],
        ..Default::default()
    };
    let result = converge_lyrics(&mut data, false);
    *extensions = data.extensions;
    result.map(|()| song)
}

/// 歌单、收藏和最近播放里的歌曲只留歌词版本标记，正文由 `lyricOverrides` 保存一份
///（对齐 Android SyncArchiveLyricProjection.reference），读取时再由 `converge_lyrics` 还原。
/// 必须在 `converge_lyrics` 之后调用，此时每份正文都已有覆盖记录
pub(crate) fn strip_container_lyrics(data: &mut SyncData) {
    for song in data
        .playlists
        .iter_mut()
        .flat_map(|playlist| playlist.songs.iter_mut())
        .chain(
            data.favorite_playlists
                .iter_mut()
                .flat_map(|playlist| playlist.songs.iter_mut()),
        )
        .chain(data.recent_plays.iter_mut().map(|play| &mut play.song))
    {
        clear_lyric_text(song);
    }
}

/// 来源未知的旧歌词候选，只保留曲目身份和歌词（对齐 Android SyncLegacyLyricArchive.candidates），
/// 否则封面、加入时间等展示字段不同就会让同一份歌词重复保存
pub(crate) fn legacy_lyric_candidate(song: &SyncSong) -> Option<SyncSong> {
    if song.lyric_sync_edited.is_some() || !has_lyric_text(song) {
        return None;
    }
    let mut candidate = lyric_override_record(song);
    candidate.lyric_sync_revision = 0;
    Some(candidate)
}

fn lyric_texts(song: &SyncSong) -> [&Option<String>; 6] {
    [
        &song.matched_lyric,
        &song.matched_translated_lyric,
        &song.matched_romanized_lyric,
        &song.original_lyric,
        &song.original_translated_lyric,
        &song.original_romanized_lyric,
    ]
}

fn has_lyric_text(song: &SyncSong) -> bool {
    lyric_texts(song).iter().any(|value| value.is_some())
}

fn clear_lyric_text(song: &mut SyncSong) {
    song.matched_lyric = None;
    song.matched_translated_lyric = None;
    song.matched_romanized_lyric = None;
    song.original_lyric = None;
    song.original_translated_lyric = None;
    song.original_romanized_lyric = None;
}

pub(super) fn normalize_lyric_state(song: &SyncSong) -> SyncSong {
    let mut song = song.clone();
    let has_text = has_lyric_text(&song);
    let channel = song.channel_id.as_deref().unwrap_or_default().trim();
    let bilibili = if channel.is_empty() {
        song.identity()
            .album
            .to_ascii_lowercase()
            .starts_with("bilibili")
    } else {
        channel.eq_ignore_ascii_case("bilibili")
    };
    if has_text
        && (song.lyric_sync_edited.is_none()
            || (song.lyric_sync_edited == Some(false) && song.lyric_sync_revision <= 0 && bilibili))
    {
        song.lyric_sync_edited = Some(true);
        song.lyric_sync_revision = 1;
        if song.matched_lyric.is_none() {
            song.matched_lyric = song.original_lyric.clone();
        }
        if song.matched_translated_lyric.is_none() {
            song.matched_translated_lyric = song.original_translated_lyric.clone();
        }
        if song.matched_romanized_lyric.is_none() {
            song.matched_romanized_lyric = song.original_romanized_lyric.clone();
        }
    } else if song.lyric_sync_edited == Some(true) {
        song.lyric_sync_revision = song.lyric_sync_revision.max(1);
    } else if song.lyric_sync_edited == Some(false) || song.lyric_sync_revision != 0 {
        if song.lyric_sync_edited.is_none() {
            song.lyric_sync_revision = 0;
        } else {
            song.lyric_sync_revision = song.lyric_sync_revision.max(0);
        }
        song.lyric_sync_edited = Some(false);
        clear_lyric_text(&mut song);
    }
    song
}

fn lyric_payload_key(song: &SyncSong) -> Vec<u16> {
    lyric_payload([
        &song.matched_lyric,
        &song.matched_translated_lyric,
        &song.matched_romanized_lyric,
        &song.original_lyric,
        &song.original_translated_lyric,
        &song.original_romanized_lyric,
        &song.matched_lyric_source,
        &song.matched_song_id,
    ])
    .encode_utf16()
    .collect()
}

/// 每个字段带上长度，缺失与空文本、字段之间的边界都不会混淆
fn lyric_payload(fields: [&Option<String>; 8]) -> String {
    fields
        .iter()
        .map(|value| match value {
            Some(value) => format!("{}:{value}", value.encode_utf16().count()),
            None => "-1:".into(),
        })
        .collect()
}

/// 旧歌词的等价键：曲目身份加完整的歌词状态（对齐 Android SyncLyricCandidates）。
/// 来源和匹配歌曲也参与同版本裁决，歌名、添加时间等展示字段不影响歌词
#[derive(PartialEq, Eq, Hash)]
pub(crate) struct LyricStateKey {
    identity: String,
    state: String,
}

/// 来源未知的候选先按旧歌词规则补全匹配歌词再比较；登记表条目按实际保存的内容比较，
/// 空缺的字段可能是用户确认过的，不能当成可以补全
pub(crate) fn lyric_state_key(song: &SyncSong) -> LyricStateKey {
    let unconfirmed = song.lyric_sync_edited.is_none();
    let matched = |matched, original| match matched {
        &None if unconfirmed => original,
        matched => matched,
    };
    let state = lyric_payload([
        matched(&song.matched_lyric, &song.original_lyric),
        matched(
            &song.matched_translated_lyric,
            &song.original_translated_lyric,
        ),
        matched(
            &song.matched_romanized_lyric,
            &song.original_romanized_lyric,
        ),
        &song.original_lyric,
        &song.original_translated_lyric,
        &song.original_romanized_lyric,
        &song.matched_lyric_source,
        &song.matched_song_id,
    ]);
    LyricStateKey {
        identity: song.identity().stable_key(),
        state: crate::sync::archive::digest(state.as_bytes()),
    }
}

fn lyric_override_record(song: &SyncSong) -> SyncSong {
    let mut record = SyncSong {
        id: song.id.clone(),
        album: song.album.clone(),
        media_uri: song.media_uri.clone(),
        channel_id: song.channel_id.clone(),
        audio_id: song.audio_id.clone(),
        sub_audio_id: song.sub_audio_id.clone(),
        ..Default::default()
    };
    copy_lyric_state(&mut record, song);
    record
}

pub(super) fn select_lyric_override(overrides: &mut HashMap<String, SyncSong>, song: SyncSong) {
    if song.lyric_sync_revision <= 0 {
        return;
    }
    let key = song.identity().stable_key();
    let incoming = (
        song.lyric_sync_revision,
        song.lyric_sync_edited == Some(false),
        lyric_payload_key(&song),
    );
    let replace = overrides.get(&key).is_none_or(|previous| {
        incoming
            > (
                previous.lyric_sync_revision,
                previous.lyric_sync_edited == Some(false),
                lyric_payload_key(previous),
            )
    });
    if replace {
        overrides.insert(key, song);
    }
}

fn copy_lyric_state(target: &mut SyncSong, source: &SyncSong) {
    target.matched_lyric = source.matched_lyric.clone();
    target.matched_translated_lyric = source.matched_translated_lyric.clone();
    target.matched_romanized_lyric = source.matched_romanized_lyric.clone();
    target.original_lyric = source.original_lyric.clone();
    target.original_translated_lyric = source.original_translated_lyric.clone();
    target.original_romanized_lyric = source.original_romanized_lyric.clone();
    target.matched_lyric_source = source.matched_lyric_source.clone();
    target.matched_song_id = source.matched_song_id.clone();
    target.lyric_sync_revision = source.lyric_sync_revision;
    target.lyric_sync_edited = source.lyric_sync_edited;
}
