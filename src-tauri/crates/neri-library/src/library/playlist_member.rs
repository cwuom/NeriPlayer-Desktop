//! 单首歌的加入、移出和信息更新：只读写那一行
//!
//! 走整份读写的话，每点一次红心都要把所有歌单连同歌词重新打包一遍，收藏几百首时要等一两秒，
//! 期间别的读取全在排队。写完把 `members_hash` 清零：内容摘要不再可信，
//! 下次整份保存会把这个歌单重写一遍，不会误判成没有变化。
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use super::lyric_offsets::{self, OffsetChange};
use super::playlist::{
    clamp_u64, clear_song_deletions, insert_member, load_song_deletions, lock_io, mark_io_changed,
    parse_member, record_song_deletions, save_song_deletions_into,
};
use crate::db::{self, UserDatabase};
use crate::sync::manager::{
    are_different_video_parts, playlist_track_identity_key_pub, recognize_synced_track,
    track_to_sync_song, tracks_to_sync_songs_pub, video_part,
};
use crate::sync::models::{normalize_sync_causal_tokens, SyncPlaylistSongDeletion};
use neri_common::error::{AppError, AppResult};
use neri_model::{TrackInfo, TrackSource};

/// 新增一种能同步的来源时换一个标记名，让旧版存成本地歌曲的那些再认一遍
const SYNCED_SOURCES_KEY: &str = "migration.local_playlist_synced_sources";

struct StoredMember {
    playlist_id: i64,
    position: i64,
    track: TrackInfo,
}

/// 新加入的歌排在最前，加入时间要晚于歌单里已有的每一首
pub fn next_added_at(existing_max: i64, count: usize) -> i64 {
    chrono::Utc::now()
        .timestamp_millis()
        .max(existing_max.saturating_add(count as i64))
        .max(1)
}

/// 加到歌单最前面；歌单里已有同一首时返回 false。`stamp` 写入加入时间和同步令牌
pub fn add_member(
    playlist_id: i64,
    track: TrackInfo,
    stamp: impl FnOnce(TrackInfo, i64) -> AppResult<TrackInfo>,
) -> AppResult<bool> {
    let _guard = lock_io();
    let added = add_member_in(db::user_db()?, playlist_id, track, stamp)?;
    if added {
        mark_io_changed();
    }
    Ok(added)
}

/// 移出一首歌并记下删除；`key` 先当歌单内的键找，找不到再当曲目 id
pub fn remove_member(
    playlist_id: i64,
    key: &str,
    deletion: impl FnOnce(&TrackInfo) -> SyncPlaylistSongDeletion,
) -> AppResult<bool> {
    let _guard = lock_io();
    let removed = remove_member_in(db::user_db()?, playlist_id, key, deletion)?;
    if removed {
        mark_io_changed();
    }
    Ok(removed)
}

/// 更新各歌单（或指定歌单）里的同一首歌，返回改了几行
pub fn update_members(
    playlist_id: Option<i64>,
    track: &TrackInfo,
    now: u64,
    update: impl Fn(&TrackInfo) -> AppResult<TrackInfo>,
) -> AppResult<usize> {
    let _guard = lock_io();
    let updated = update_members_in(db::user_db()?, playlist_id, track, now, update)?;
    if updated > 0 {
        mark_io_changed();
    }
    Ok(updated)
}

/// 改了来源的默认偏移：换算逐曲偏移的记录，歌单里和旧记录一样的也跟着换，
/// 否则下次同步又会拿旧的盖回来（对齐 Android rebaseLyricOffsetsForSource）。返回歌单改了没有。
/// 要在持有歌单锁时调用
pub fn rebase_lyric_offsets(
    transaction: &Transaction<'_>,
    changes: &BTreeMap<String, OffsetChange>,
) -> AppResult<bool> {
    let before = lyric_offsets::load_from(transaction)?;
    lyric_offsets::rebase(transaction, &before, changes)?;
    let after = lyric_offsets::load_from(transaction)?;
    // 只读调过的那几行：没调过的占绝大多数，又带着整份歌词。
    // 手动调的那次没写进歌单的，歌单里可能还是没调过的样子，这时都要看
    let mut members = if changes.values().any(|change| change.from.is_none()) {
        readable_members(transaction, "1")?.0
    } else {
        readable_members(
            transaction,
            r#"instr(member_payload_json, '"userLyricOffsetMs":') > 0
               AND instr(member_payload_json, '"userLyricOffsetMs":0') = 0"#,
        )?
        .0
    };
    let mut playlists = BTreeSet::new();
    for member in &mut members {
        let key = lyric_offsets::track_key(&member.track);
        let [old, new] = [&before, &after].map(|offsets| lyric_offsets::recorded(offsets, &key));
        let (Some(new), Some(song)) = (new, member.track.sync_payload.as_mut()) else {
            continue;
        };
        // 手动调的那次没记上时，歌单里可能已经是调过的，和记录对不上也要换
        let is_forced = changes
            .get(&key)
            .is_some_and(|change| change.from.is_none());
        let is_followed = is_forced || old == Some(song.user_lyric_offset_ms);
        if !is_followed || song.user_lyric_offset_ms == new {
            continue;
        }
        song.user_lyric_offset_ms = new;
        write_member(transaction, member)?;
        playlists.insert(member.playlist_id);
    }
    for playlist_id in &playlists {
        // 不是用户改的歌单，时间只比上次的改动晚一点：记成现在的话，
        // 别的设备刚改、还没同步过来的歌名会被这边整组盖掉
        refresh_playlist_row(transaction, *playlist_id, Some(0))?;
    }
    Ok(!playlists.is_empty())
}

fn add_member_in(
    database: &UserDatabase,
    playlist_id: i64,
    track: TrackInfo,
    stamp: impl FnOnce(TrackInfo, i64) -> AppResult<TrackInfo>,
) -> AppResult<bool> {
    let key = playlist_track_identity_key_pub(&track);
    let newest = database.read(|connection| {
        require_playlist(connection, playlist_id)?;
        let known = find_members(connection, Some(playlist_id), &key, &track.id)?;
        if known.iter().any(|member| has_key(&member.track, &key)) {
            return Ok(None);
        }
        Ok(Some(connection.query_row(
            "SELECT COALESCE(MAX(added_at), 0) FROM playlist_member WHERE playlist_id = ?1",
            [playlist_id],
            |row| row.get::<_, i64>(0),
        )?))
    })?;
    let Some(newest) = newest else {
        return Ok(false);
    };
    let added_at = next_added_at(newest, 1);
    let stamped = stamp(track, added_at)?;
    let payload = serde_json::to_string(&stamped)?;
    let songs = tracks_to_sync_songs_pub(std::slice::from_ref(&stamped));
    database.write(|transaction| {
        // 成员只按位置排序读取，位置不要求从 0 开始，插到最前不用挪动后面的几百行
        let position: i64 = transaction.query_row(
            "SELECT COALESCE(MIN(display_position), 1) - 1 FROM playlist_member
             WHERE playlist_id = ?1",
            [playlist_id],
            |row| row.get(0),
        )?;
        insert_member(transaction, playlist_id, position, &stamped, &payload)?;
        let mut deletions = load_song_deletions(transaction)?;
        clear_song_deletions(&mut deletions, &playlist_id.to_string(), &songs);
        save_song_deletions_into(transaction, &deletions)?;
        refresh_playlist_row(transaction, playlist_id, Some(added_at))
    })?;
    Ok(true)
}

fn remove_member_in(
    database: &UserDatabase,
    playlist_id: i64,
    key: &str,
    deletion: impl FnOnce(&TrackInfo) -> SyncPlaylistSongDeletion,
) -> AppResult<bool> {
    let mut members = database.read(|connection| {
        require_playlist(connection, playlist_id)?;
        let found = find_members(connection, Some(playlist_id), key, key)?;
        if let Some(first) = found.first() {
            // 同一首歌可能另有一行存着旧键，只删一行的话它还在歌单里
            return find_members(connection, Some(playlist_id), key, &first.track.id);
        }
        // 存下的键可能是旧版本算的，和界面现算的对不上时逐首比一遍
        members_where(connection, "playlist_id = ?1", params![playlist_id])
    })?;
    let by_key = members.iter().any(|member| has_key(&member.track, key));
    members.retain(|member| {
        if by_key {
            has_key(&member.track, key)
        } else {
            member.track.id == key
        }
    });
    let Some(first) = members.first() else {
        return Ok(false);
    };
    let mut deletion = deletion(&first.track);
    // 每一行是单独的一次加入，漏记一个令牌，同步时这首歌就会带着它回来
    deletion.removed_membership_tokens = members
        .iter()
        .filter_map(|member| member.track.sync_payload.as_ref())
        .flat_map(|song| song.sync_membership_tokens.iter().cloned())
        .collect();
    database.write(|transaction| {
        for member in &members {
            delete_member(transaction, member)?;
        }
        let mut deletions = load_song_deletions(transaction)?;
        record_song_deletions(&mut deletions, [deletion]);
        save_song_deletions_into(transaction, &deletions)?;
        refresh_playlist_row(
            transaction,
            playlist_id,
            Some(chrono::Utc::now().timestamp_millis()),
        )
    })?;
    Ok(true)
}

fn update_members_in(
    database: &UserDatabase,
    playlist_id: Option<i64>,
    track: &TrackInfo,
    now: u64,
    update: impl Fn(&TrackInfo) -> AppResult<TrackInfo>,
) -> AppResult<usize> {
    let key = playlist_track_identity_key_pub(track);
    let mut members =
        database.read(|connection| find_members(connection, playlist_id, &key, &track.id))?;
    members.retain(|member| {
        let same_id = !track.id.is_empty() && member.track.id == track.id;
        has_key(&member.track, &key)
            || (same_id && !are_different_video_parts(&member.track, track))
    });
    // 有的行不知道是哪一个分 P：有说得准的那一行就只认它，还有正在播放的那一行
    let part = video_part(track);
    let parts: BTreeSet<_> = members.iter().map(|it| video_part(&it.track)).collect();
    if parts.len() > 1 {
        let playing = track.playlist_key.as_deref().unwrap_or(&key);
        members.retain(|member| match part {
            Some(_) => video_part(&member.track) == part || has_key(&member.track, playing),
            None => has_key(&member.track, &key),
        });
    }
    if members.is_empty() {
        return Ok(0);
    }
    for member in &mut members {
        member.track = update(&member.track)?;
    }
    database.write(|transaction| {
        for member in &members {
            write_member(transaction, member)?;
        }
        // 按歌单排好序取出，同一个歌单只刷新一次
        let mut previous = None;
        for member in &members {
            if previous.replace(member.playlist_id) != Some(member.playlist_id) {
                refresh_playlist_row(transaction, member.playlist_id, Some(clamp_u64(now)))?;
            }
        }
        Ok(())
    })?;
    Ok(members.len())
}

/// 一次性把旧版存成本地歌曲的模组和服务器歌曲换回本来的来源
///
/// 新版同步时已经另加过一份的，只留那一份：两份是同一首歌，删掉一份，同步后另一份也会消失。
/// 这里只是整理，不算用户改过歌单。读不出来的行原样留着，不能让整个资料库打不开，下次启动再试
pub(crate) fn recognize_synced_tracks_once(database: &UserDatabase) -> AppResult<()> {
    database.write(|transaction| {
        if db::meta::is_flag_set(transaction, SYNCED_SOURCES_KEY)? {
            return Ok(());
        }
        let (members, unreadable) =
            readable_members(transaction, "source IN ('local', 'mod', 'subsonic')")?;
        recognize_synced_tracks(transaction, members)?;
        if unreadable == 0 {
            let now = chrono::Utc::now().timestamp_millis();
            db::meta::set_i64(transaction, SYNCED_SOURCES_KEY, now)?;
        }
        Ok(())
    })
}

fn recognize_synced_tracks(
    transaction: &Transaction<'_>,
    mut members: Vec<StoredMember>,
) -> AppResult<()> {
    let mut kept: HashMap<(i64, String), usize> = members
        .iter()
        .enumerate()
        .filter(|(_, member)| member.track.source != TrackSource::Local)
        .map(|(index, member)| (song_in_playlist(member, &member.track), index))
        .collect();
    let (mut changed, mut doubled) = (BTreeSet::new(), Vec::new());
    for index in 0..members.len() {
        let Some(found) = recognize_synced_track(&members[index].track) else {
            continue;
        };
        match kept.entry(song_in_playlist(&members[index], &found)) {
            Entry::Occupied(other) => {
                let other = *other.get();
                join_membership(&mut members[other].track, &found);
                changed.insert(other);
                doubled.push(index);
            }
            Entry::Vacant(free) => {
                free.insert(index);
                members[index].track = found;
                changed.insert(index);
            }
        }
    }
    for index in &changed {
        write_member(transaction, &members[*index])?;
    }
    for index in &doubled {
        delete_member(transaction, &members[*index])?;
    }
    let playlists: BTreeSet<i64> = changed
        .iter()
        .map(|index| members[*index].playlist_id)
        .collect();
    for playlist_id in playlists {
        refresh_playlist_row(transaction, playlist_id, None)?;
    }
    if !changed.is_empty() {
        log::info!(
            target: "playlist-io",
            "存成本地歌曲的模组和服务器歌曲已认回来源: kept={}, doubled={}",
            changed.len(),
            doubled.len(),
        );
    }
    Ok(())
}

fn song_in_playlist(member: &StoredMember, track: &TrackInfo) -> (i64, String) {
    (member.playlist_id, playlist_track_identity_key_pub(track))
}

/// 两行各是一次加入：少留一个令牌，删掉这首歌后，云端没删到的那次加入会让它回来
fn join_membership(kept: &mut TrackInfo, dropped: &TrackInfo) {
    let mut song = track_to_sync_song(kept);
    song.sync_membership_tokens
        .extend(track_to_sync_song(dropped).sync_membership_tokens);
    song.sync_membership_tokens = normalize_sync_causal_tokens(&song.sync_membership_tokens);
    kept.sync_payload = Some(song);
}

fn write_member(transaction: &Transaction<'_>, member: &StoredMember) -> AppResult<()> {
    let payload = serde_json::to_string(&member.track)?;
    insert_member(
        transaction,
        member.playlist_id,
        member.position,
        &member.track,
        &payload,
    )
}

fn delete_member(transaction: &Transaction<'_>, member: &StoredMember) -> AppResult<()> {
    transaction.execute(
        "DELETE FROM playlist_member WHERE playlist_id = ?1 AND display_position = ?2",
        [member.playlist_id, member.position],
    )?;
    Ok(())
}

fn has_key(track: &TrackInfo, key: &str) -> bool {
    playlist_track_identity_key_pub(track) == key
}

fn require_playlist(connection: &Connection, playlist_id: i64) -> AppResult<()> {
    connection
        .query_row(
            "SELECT 1 FROM local_playlist WHERE playlist_id = ?1",
            [playlist_id],
            |_| Ok(()),
        )
        .optional()?
        .ok_or_else(|| AppError::NotFound("Playlist not found".into()))
}

fn find_members(
    connection: &Connection,
    playlist_id: Option<i64>,
    key: &str,
    track_id: &str,
) -> AppResult<Vec<StoredMember>> {
    members_where(
        connection,
        "(?1 IS NULL OR playlist_id = ?1) AND (identity_key = ?2 OR track_id = ?3)",
        params![playlist_id, key, track_id],
    )
}

fn members_where(
    connection: &Connection,
    condition: &str,
    values: &[&dyn rusqlite::ToSql],
) -> AppResult<Vec<StoredMember>> {
    let mut members = Vec::new();
    each_member(connection, condition, values, |member| {
        members.push(member?);
        Ok(())
    })?;
    Ok(members)
}

/// 跳过读不出来的行，另外返回跳过了几行
fn readable_members(
    connection: &Connection,
    condition: &str,
) -> AppResult<(Vec<StoredMember>, usize)> {
    let (mut members, mut unreadable) = (Vec::new(), 0);
    each_member(connection, condition, &[], |member| {
        match member {
            Ok(member) => members.push(member),
            Err(error) => {
                unreadable += 1;
                log::warn!(target: "playlist-io", "跳过读不出来的歌: {error}");
            }
        }
        Ok(())
    })?;
    Ok((members, unreadable))
}

fn each_member(
    connection: &Connection,
    condition: &str,
    values: &[&dyn rusqlite::ToSql],
    mut visit: impl FnMut(AppResult<StoredMember>) -> AppResult<()>,
) -> AppResult<()> {
    let mut statement = connection.prepare_cached(&format!(
        "SELECT playlist_id, display_position, member_payload_json FROM playlist_member
         WHERE {condition} ORDER BY playlist_id, display_position"
    ))?;
    let mut rows = statement.query(values)?;
    while let Some(row) = rows.next()? {
        let (playlist_id, position) = (row.get(0)?, row.get(1)?);
        let track = parse_member(&row.get::<_, String>(2)?);
        visit(track.map(|track| StoredMember {
            playlist_id,
            position,
            track,
        }))?;
    }
    Ok(())
}

/// 列表页直接读这一行：曲目数按不重复的歌算，封面取第一张非空的，与 `summarize_tracks` 相同。
/// `edited_at` 是用户改动的时间，规则与 `Playlist::touch` 相同；None 时版本不变
fn refresh_playlist_row(
    transaction: &Transaction<'_>,
    playlist_id: i64,
    edited_at: Option<i64>,
) -> AppResult<()> {
    let mut cover_url = None;
    {
        let mut statement = transaction.prepare_cached(
            "SELECT cover_url FROM playlist_member
             WHERE playlist_id = ?1 AND cover_url IS NOT NULL ORDER BY display_position",
        )?;
        let mut rows = statement.query([playlist_id])?;
        while let Some(row) = rows.next()? {
            let url: String = row.get(0)?;
            if !url.trim().is_empty() {
                cover_url = Some(url);
                break;
            }
        }
    }
    transaction.execute(
        "UPDATE local_playlist SET cover_url = ?3, members_hash = 0,
             modified_at = COALESCE(MAX(modified_at + 1, ?2), modified_at),
             track_count = (SELECT COUNT(DISTINCT identity_key) FROM playlist_member
                            WHERE playlist_id = ?1 AND track_id <> '')
         WHERE playlist_id = ?1",
        params![playlist_id, edited_at, cover_url],
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "playlist_member_tests.rs"]
mod tests;
