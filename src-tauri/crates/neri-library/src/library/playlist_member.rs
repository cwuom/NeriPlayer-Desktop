//! 单首歌的加入、移出和信息更新：只读写那一行
//!
//! 走整份读写的话，每点一次红心都要把所有歌单连同歌词重新打包一遍，收藏几百首时要等一两秒，
//! 期间别的读取全在排队。写完把 `members_hash` 清零：内容摘要不再可信，
//! 下次整份保存会把这个歌单重写一遍，不会误判成没有变化。
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use super::playlist::{
    clamp_u64, clear_song_deletions, insert_member, load_song_deletions, lock_io, mark_io_changed,
    parse_member, record_song_deletions, save_song_deletions_into,
};
use crate::db::{self, UserDatabase};
use crate::sync::manager::{
    are_different_video_parts, playlist_track_identity_key_pub, tracks_to_sync_songs_pub,
};
use crate::sync::models::SyncPlaylistSongDeletion;
use neri_common::error::{AppError, AppResult};
use neri_model::TrackInfo;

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
        refresh_playlist_row(transaction, playlist_id, added_at)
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
            transaction.execute(
                "DELETE FROM playlist_member WHERE playlist_id = ?1 AND display_position = ?2",
                [playlist_id, member.position],
            )?;
        }
        let mut deletions = load_song_deletions(transaction)?;
        record_song_deletions(&mut deletions, [deletion]);
        save_song_deletions_into(transaction, &deletions)?;
        refresh_playlist_row(
            transaction,
            playlist_id,
            chrono::Utc::now().timestamp_millis(),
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
    if members.is_empty() {
        return Ok(0);
    }
    for member in &mut members {
        member.track = update(&member.track)?;
    }
    database.write(|transaction| {
        for member in &members {
            let payload = serde_json::to_string(&member.track)?;
            insert_member(
                transaction,
                member.playlist_id,
                member.position,
                &member.track,
                &payload,
            )?;
        }
        // 按歌单排好序取出，同一个歌单只刷新一次
        let mut previous = None;
        for member in &members {
            if previous.replace(member.playlist_id) != Some(member.playlist_id) {
                refresh_playlist_row(transaction, member.playlist_id, clamp_u64(now))?;
            }
        }
        Ok(())
    })?;
    Ok(members.len())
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
    let mut statement = connection.prepare_cached(&format!(
        "SELECT playlist_id, display_position, member_payload_json FROM playlist_member
         WHERE {condition} ORDER BY playlist_id, display_position"
    ))?;
    let mut rows = statement.query(values)?;
    let mut members = Vec::new();
    while let Some(row) = rows.next()? {
        members.push(StoredMember {
            playlist_id: row.get(0)?,
            position: row.get(1)?,
            track: parse_member(&row.get::<_, String>(2)?)?,
        });
    }
    Ok(members)
}

/// 列表页直接读这一行：曲目数按不重复的歌算，封面取第一张非空的，与 `summarize_tracks` 相同
fn refresh_playlist_row(
    transaction: &Transaction<'_>,
    playlist_id: i64,
    modified_at: i64,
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
        "UPDATE local_playlist SET modified_at = ?2, cover_url = ?3, members_hash = 0,
             track_count = (SELECT COUNT(DISTINCT identity_key) FROM playlist_member
                            WHERE playlist_id = ?1 AND track_id <> '')
         WHERE playlist_id = ?1",
        params![playlist_id, modified_at, cover_url],
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "playlist_member_tests.rs"]
mod tests;
