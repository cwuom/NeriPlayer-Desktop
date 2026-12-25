// 本地歌单：SQLite 持久化（对齐 Android LocalPlaylistRoomStore）
//
// 歌单、成员、删除墓碑与 next_id 全部落在用户数据库。保存按成员载荷摘要做
// 增量写入：成员未变化的歌单只更新元数据行，不重写成员
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex, MutexGuard, OnceLock,
};

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};

use crate::db::{self, UserDatabase};
use crate::sync::models::{normalize_sync_causal_tokens, SyncPlaylistSongDeletion, SyncSong};
use neri_common::error::{AppError, AppResult};
use neri_model::{TrackInfo, TrackSource};

const MAX_SAFE_PLAYLIST_ID: i64 = (1_i64 << 53) - 1;
const NEXT_ID_KEY: &str = "local_playlist.next_id";
const SONG_DELETIONS_HASH_KEY: &str = "local_playlist.song_deletions_hash";
pub(crate) const LEGACY_IMPORT_KEY: &str = "legacy_import.playlists";
pub(crate) const SYSTEM_IDS_KEY: &str = "migration.local_playlist_system_ids";
pub(crate) const SYNCED_SOURCES_KEY: &str = "migration.local_playlist_synced_sources";
const LEGACY_FILE: &str = "playlists.json";

static PLAYLIST_IO_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static PLAYLIST_EPOCH: AtomicU64 = AtomicU64::new(0);

/// 串行化歌单读改写与同步应用，避免并发命令互相覆盖
pub fn lock_io() -> MutexGuard<'static, ()> {
    PLAYLIST_IO_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 返回进程内歌单写入版本，用于检测同步网络窗口中的本地编辑
pub fn io_epoch() -> u64 {
    PLAYLIST_EPOCH.load(Ordering::Acquire)
}

pub fn mark_io_changed() {
    PLAYLIST_EPOCH.fetch_add(1, Ordering::AcqRel);
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub tracks: Vec<TrackInfo>,
    pub modified_at: u64,
}

/// 歌单列表摘要：曲目数与封面在写入时预先计算，列表页无需解析成员
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistSummary {
    pub id: i64,
    pub name: String,
    pub track_count: usize,
    pub modified_at: u64,
    pub cover_url: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct PlaylistStore {
    pub playlists: Vec<Playlist>,
    #[serde(default)]
    pub deleted_playlist_ids: Vec<i64>,
    /// 墓碑的删除时间：首次删除时记下，同步时取各端较晚的那个（对齐 Android SyncPlaylistDeletionStore）
    #[serde(skip)]
    pub deleted_playlist_times: HashMap<i64, i64>,
    #[serde(default)]
    pub playlist_song_deletions: Vec<SyncPlaylistSongDeletion>,
    #[serde(default)]
    next_id: i64,
}

impl PlaylistStore {
    /// 读取完整歌单库；数据库不可用时报错，绝不返回空库
    ///
    /// 以空库继续会被后续保存或同步放大成全量删除
    pub fn load() -> AppResult<Self> {
        db::user_db()?.read(Self::load_from)
    }

    pub fn load_from(connection: &Connection) -> AppResult<Self> {
        let mut playlists = Vec::new();
        let mut positions = HashMap::new();
        {
            let mut statement = connection.prepare(
                "SELECT playlist_id, name, modified_at FROM local_playlist
                 ORDER BY display_position, playlist_id",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (id, name, modified_at) = row?;
                positions.insert(id, playlists.len());
                playlists.push(Playlist {
                    id,
                    name,
                    tracks: Vec::new(),
                    modified_at: modified_at.max(0) as u64,
                });
            }
        }
        {
            let mut statement = connection.prepare(
                "SELECT playlist_id, member_payload_json FROM playlist_member
                 ORDER BY playlist_id, display_position",
            )?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let playlist_id: i64 = row.get(0)?;
                let Some(&position) = positions.get(&playlist_id) else {
                    continue;
                };
                playlists[position]
                    .tracks
                    .push(parse_member(&row.get::<_, String>(1)?)?);
            }
        }
        let deletions = connection
            .prepare(
                "SELECT playlist_id, deleted_at FROM local_playlist_deletion
                 ORDER BY deleted_at, playlist_id",
            )?
            .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        let deleted_playlist_ids = deletions.iter().map(|(id, _)| *id).collect();
        let deleted_playlist_times = deletions.into_iter().collect();
        let playlist_song_deletions = load_song_deletions(connection)?;
        let mut store = Self {
            playlists,
            deleted_playlist_ids,
            deleted_playlist_times,
            playlist_song_deletions,
            next_id: db::meta::get_i64(connection, NEXT_ID_KEY)?.unwrap_or(0),
        };
        store.fix_next_id();
        Ok(store)
    }

    pub fn save(&self) -> AppResult<()> {
        let _guard = lock_io();
        self.save_locked()
    }

    /// 在已持有 `lock_io` 时写入，避免同步应用检查 epoch 后再次获取同一把锁
    pub(crate) fn save_locked(&self) -> AppResult<()> {
        self.save_with(db::user_db()?)
    }

    fn save_with(&self, database: &UserDatabase) -> AppResult<()> {
        // 几百首歌连同歌词要打包十几兆文本，占着连接做会让别的读取一起等
        let payloads = self.member_payloads()?;
        database.write(|transaction| self.save_payloads_into(transaction, &payloads))?;
        mark_io_changed();
        Ok(())
    }

    /// 持有歌单锁完成「读取 → 修改 → 写入」，闭包返回 (结果, 是否需要保存)
    ///
    /// 读和写之间不放锁，两个并发命令不会各自基于旧快照互相覆盖
    pub fn update<T>(mutation: impl FnOnce(&mut Self) -> AppResult<(T, bool)>) -> AppResult<T> {
        let _guard = lock_io();
        let mut store = Self::load()?;
        let (value, changed) = mutation(&mut store)?;
        if changed {
            store.save_locked()?;
        }
        Ok(value)
    }

    pub fn save_into(&self, transaction: &Transaction<'_>) -> AppResult<()> {
        self.save_payloads_into(transaction, &self.member_payloads()?)
    }

    /// 每个歌单的成员原文，与 `playlists` 一一对应
    fn member_payloads(&self) -> AppResult<Vec<Vec<String>>> {
        self.playlists
            .iter()
            .map(|playlist| {
                playlist
                    .tracks
                    .iter()
                    .map(|track| Ok(serde_json::to_string(track)?))
                    .collect()
            })
            .collect()
    }

    fn save_payloads_into(
        &self,
        transaction: &Transaction<'_>,
        member_payloads: &[Vec<String>],
    ) -> AppResult<()> {
        let stored_hashes: HashMap<i64, i64> = transaction
            .prepare("SELECT playlist_id, members_hash FROM local_playlist")?
            .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut kept = HashSet::new();
        for (position, (playlist, payloads)) in
            self.playlists.iter().zip(member_payloads).enumerate()
        {
            if !kept.insert(playlist.id) {
                return Err(AppError::Other(format!(
                    "Duplicate local playlist id {} cannot be stored",
                    playlist.id
                )));
            }
            let hash = payload_hash(payloads);
            let is_system = crate::sync::manager::is_system_playlist(playlist.id, &playlist.name);
            if stored_hashes.get(&playlist.id) == Some(&hash) {
                transaction.execute(
                    "UPDATE local_playlist SET name = ?2, display_position = ?3, modified_at = ?4,
                     is_system = ?5 WHERE playlist_id = ?1",
                    params![
                        playlist.id,
                        playlist.name,
                        position as i64,
                        clamp_u64(playlist.modified_at),
                        is_system,
                    ],
                )?;
                continue;
            }
            let (track_count, cover_url) = summarize_tracks(&playlist.tracks);
            transaction.execute(
                "INSERT INTO local_playlist (playlist_id, name, display_position, modified_at,
                     is_system, track_count, cover_url, members_hash)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(playlist_id) DO UPDATE SET name = excluded.name,
                     display_position = excluded.display_position,
                     modified_at = excluded.modified_at, is_system = excluded.is_system,
                     track_count = excluded.track_count, cover_url = excluded.cover_url,
                     members_hash = excluded.members_hash",
                params![
                    playlist.id,
                    playlist.name,
                    position as i64,
                    clamp_u64(playlist.modified_at),
                    is_system,
                    track_count as i64,
                    cover_url,
                    hash,
                ],
            )?;
            transaction.execute(
                "DELETE FROM playlist_member WHERE playlist_id = ?1",
                [playlist.id],
            )?;
            for (member_position, (track, payload)) in
                playlist.tracks.iter().zip(payloads).enumerate()
            {
                insert_member(
                    transaction,
                    playlist.id,
                    member_position as i64,
                    track,
                    payload,
                )?;
            }
        }
        for id in stored_hashes.keys().filter(|id| !kept.contains(id)) {
            transaction.execute("DELETE FROM local_playlist WHERE playlist_id = ?1", [id])?;
        }
        self.save_deletions_into(transaction)?;
        db::meta::set_i64(transaction, NEXT_ID_KEY, self.next_id)?;
        Ok(())
    }

    fn save_deletions_into(&self, transaction: &Transaction<'_>) -> AppResult<()> {
        // 墓碑时间只在首次删除时记录，后续保存沿用原值
        let stored: HashMap<i64, i64> = transaction
            .prepare("SELECT playlist_id, deleted_at FROM local_playlist_deletion")?
            .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))?
            .collect::<Result<_, _>>()?;
        let now = chrono::Utc::now().timestamp_millis();
        transaction.execute("DELETE FROM local_playlist_deletion", [])?;
        for id in &self.deleted_playlist_ids {
            let deleted_at = self
                .deleted_playlist_times
                .get(id)
                .copied()
                .into_iter()
                .chain(stored.get(id).copied())
                .max()
                .unwrap_or(now);
            transaction.execute(
                "INSERT OR IGNORE INTO local_playlist_deletion (playlist_id, deleted_at) VALUES (?1, ?2)",
                params![id, deleted_at],
            )?;
        }

        save_song_deletions_into(transaction, &self.playlist_song_deletions)
    }

    pub fn create(&mut self, name: String) -> &Playlist {
        let id = self.allocate_id();
        self.next_id = self.next_id.max(id.saturating_add(1));
        self.playlists.push(Playlist {
            id,
            name,
            tracks: Vec::new(),
            modified_at: chrono::Utc::now().timestamp_millis() as u64,
        });
        self.forget_deletion(id);
        self.playlists.last().unwrap()
    }

    pub fn deletion_time(&self, id: i64) -> Option<i64> {
        self.deleted_playlist_times.get(&id).copied()
    }

    fn forget_deletion(&mut self, id: i64) {
        self.deleted_playlist_ids
            .retain(|deleted_id| *deleted_id != id);
        self.deleted_playlist_times.remove(&id);
    }

    /// 记下（远端带来的）墓碑；已有墓碑时保留较晚的删除时间
    pub fn record_playlist_deletion(&mut self, id: i64, deleted_at: i64) {
        if !self.deleted_playlist_ids.contains(&id) {
            self.deleted_playlist_ids.push(id);
        }
        let time = self.deleted_playlist_times.entry(id).or_insert(deleted_at);
        *time = (*time).max(deleted_at);
    }

    /// 53 位随机 ID 可被 JavaScript 精确表示，并避免多台设备从同一序号开始
    pub fn allocate_id(&self) -> i64 {
        loop {
            let bytes = uuid::Uuid::new_v4().into_bytes();
            let candidate = (u64::from_be_bytes(bytes[..8].try_into().expect("UUID prefix"))
                & MAX_SAFE_PLAYLIST_ID as u64) as i64;
            if candidate > 0
                && self
                    .playlists
                    .iter()
                    .all(|playlist| playlist.id != candidate)
            {
                break candidate;
            }
        }
    }

    /// 对齐 Android sanitizePlaylistName：去掉首尾空白；占用系统歌单名或与其它歌单（忽略大小写）
    /// 重名时追加 `_2`、`_3`…。Android 另把名字截到 10 个字符，那是手机界面的限制，桌面端不截断
    pub fn sanitized_name(&self, name: &str, excluded: Option<i64>) -> AppResult<String> {
        let base = name.trim();
        if base.is_empty() {
            return Err(AppError::Other("Playlist name is required".into()));
        }
        let occupied: HashSet<String> = self
            .playlists
            .iter()
            .filter(|playlist| Some(playlist.id) != excluded)
            .map(|playlist| playlist.name.to_lowercase())
            .collect();
        let mut candidate = base.to_string();
        let mut index = 2;
        while crate::sync::manager::is_reserved_playlist_name(&candidate)
            || occupied.contains(&candidate.to_lowercase())
        {
            candidate = format!("{base}_{index}");
            index += 1;
        }
        Ok(candidate)
    }

    /// 取固定 id 的系统歌单，不存在时用给定名字创建；返回 (歌单, 是否新建)
    pub fn ensure_system_playlist(&mut self, id: i64, name: &str) -> (&Playlist, bool) {
        if let Some(index) = self.playlists.iter().position(|playlist| playlist.id == id) {
            return (&self.playlists[index], false);
        }
        // 重新出现的系统歌单修改时间比旧墓碑新，同步时会按 Android 规则复活而不是再被删掉
        self.forget_deletion(id);
        let playlist = Playlist {
            id,
            name: name.trim().to_string(),
            tracks: Vec::new(),
            modified_at: chrono::Utc::now().timestamp_millis() as u64,
        };
        let index = if id == crate::sync::manager::SYSTEM_FAVORITES_ID {
            self.playlists.insert(0, playlist);
            0
        } else {
            self.playlists.push(playlist);
            self.playlists.len() - 1
        };
        (&self.playlists[index], true)
    }

    /// 旧版桌面端按名字认系统歌单，自己的"我喜欢的音乐"是随机正数 id。改成 Android 的固定 id，
    /// 之后只有固定 id 才算系统歌单；同名的其余歌单保持普通歌单
    fn adopt_system_playlist_ids(&mut self) -> bool {
        use crate::sync::manager::{
            is_favorites_name, is_local_name, SYSTEM_FAVORITES_ID, SYSTEM_LOCAL_ID,
        };
        let mut changed = false;
        for (system_id, matches) in [
            (SYSTEM_FAVORITES_ID, is_favorites_name as fn(&str) -> bool),
            (SYSTEM_LOCAL_ID, is_local_name as fn(&str) -> bool),
        ] {
            if self
                .playlists
                .iter()
                .any(|playlist| playlist.id == system_id)
            {
                continue;
            }
            let Some(playlist) = self
                .playlists
                .iter_mut()
                .find(|playlist| playlist.id > 0 && matches(&playlist.name))
            else {
                continue;
            };
            let previous = playlist.id.to_string();
            playlist.id = system_id;
            for deletion in &mut self.playlist_song_deletions {
                if deletion.playlist_id == previous {
                    deletion.playlist_id = system_id.to_string();
                }
            }
            self.forget_deletion(system_id);
            changed = true;
        }
        changed
    }

    pub fn delete(&mut self, id: i64) -> bool {
        // 系统歌单的墓碑会传到所有设备，把各端的收藏一起清空（对齐 Android 删除时跳过系统歌单）
        if matches!(
            id,
            crate::sync::manager::SYSTEM_FAVORITES_ID | crate::sync::manager::SYSTEM_LOCAL_ID
        ) {
            return false;
        }
        let modified_at = self
            .playlists
            .iter()
            .filter(|playlist| playlist.id == id)
            .map(|playlist| clamp_u64(playlist.modified_at))
            .max();
        let Some(modified_at) = modified_at else {
            return false;
        };
        self.playlists.retain(|p| p.id != id);
        if !self.deleted_playlist_ids.contains(&id) {
            self.deleted_playlist_ids.push(id);
        }
        // 删除时间只在第一次删除时记下，再删一次不会把它往后推。
        // 歌单可能由时钟偏快的设备改过，删除不能早于最后修改，否则同步时会输给云端那份而复活
        self.deleted_playlist_times
            .entry(id)
            .or_insert_with(|| chrono::Utc::now().timestamp_millis().max(modified_at));
        true
    }

    pub fn record_playlist_song_deletion(&mut self, deletion: SyncPlaylistSongDeletion) {
        self.record_playlist_song_deletions([deletion]);
    }

    pub fn record_playlist_song_deletions(
        &mut self,
        deletions: impl IntoIterator<Item = SyncPlaylistSongDeletion>,
    ) {
        record_song_deletions(&mut self.playlist_song_deletions, deletions);
    }

    pub fn clear_playlist_song_deletion(&mut self, playlist_id: &str, song: &SyncSong) {
        self.clear_playlist_song_deletions(playlist_id, std::slice::from_ref(song));
    }

    pub fn clear_playlist_song_deletions(&mut self, playlist_id: &str, songs: &[SyncSong]) {
        clear_song_deletions(&mut self.playlist_song_deletions, playlist_id, songs);
    }

    /// 确保 next_id 大于所有正数歌单 ID
    pub fn fix_next_id(&mut self) {
        let max = self
            .playlists
            .iter()
            .map(|p| p.id)
            .filter(|&id| id > 0)
            .max()
            .unwrap_or(0);
        if self.next_id <= max {
            self.next_id = max + 1;
        }
        if self.next_id < 1 {
            self.next_id = 1;
        }
    }

    /// 旧文件或外部导入可能带入重复 ID，后出现的歌单换发新 ID 而不是被覆盖
    fn reassign_duplicate_ids(&mut self) -> usize {
        let mut seen = HashSet::new();
        let mut reassigned = 0;
        for index in 0..self.playlists.len() {
            if seen.insert(self.playlists[index].id) {
                continue;
            }
            let id = self.allocate_id();
            seen.insert(id);
            self.playlists[index].id = id;
            reassigned += 1;
        }
        reassigned
    }
}

/// 成员行的身份键与展示列都从这首歌现算，写入只有这一处
pub(super) fn insert_member(
    transaction: &Transaction<'_>,
    playlist_id: i64,
    position: i64,
    track: &TrackInfo,
    payload: &str,
) -> AppResult<()> {
    transaction
        .prepare_cached(
            "INSERT OR REPLACE INTO playlist_member (playlist_id, display_position, identity_key,
                 track_id, source, name, artist, album, duration_ms, cover_url, media_uri, added_at,
                 member_payload_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        )?
        .execute(params![
            playlist_id,
            position,
            crate::sync::manager::playlist_track_identity_key_pub(track),
            track.id,
            source_key(&track.source),
            track.title,
            track.artist,
            track.album,
            clamp_u64(track.duration_ms),
            track.cover_url,
            (!track.url.is_empty()).then_some(track.url.as_str()),
            track.added_at,
            payload,
        ])?;
    Ok(())
}

pub(super) fn load_song_deletions(
    connection: &Connection,
) -> AppResult<Vec<SyncPlaylistSongDeletion>> {
    connection
        .prepare("SELECT deletion_payload_json FROM playlist_song_deletion ORDER BY position")?
        .query_map([], |row| row.get::<_, String>(0))?
        .map(|payload| Ok(serde_json::from_str(&payload?)?))
        .collect()
}

pub(super) fn save_song_deletions_into(
    transaction: &Transaction<'_>,
    deletions: &[SyncPlaylistSongDeletion],
) -> AppResult<()> {
    let payloads = deletions
        .iter()
        .map(serde_json::to_string)
        .collect::<Result<Vec<_>, _>>()?;
    let hash = payload_hash(&payloads);
    if db::meta::get_i64(transaction, SONG_DELETIONS_HASH_KEY)? == Some(hash) {
        return Ok(());
    }
    transaction.execute("DELETE FROM playlist_song_deletion", [])?;
    let mut insert = transaction.prepare_cached(
        "INSERT INTO playlist_song_deletion (position, playlist_id, song_identity_key,
             deleted_at, device_id, deletion_payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for (position, (deletion, payload)) in deletions.iter().zip(&payloads).enumerate() {
        insert.execute(params![
            position as i64,
            deletion.playlist_id,
            deletion.song_identity_key(),
            deletion.deleted_at,
            deletion.device_id,
            payload,
        ])?;
    }
    db::meta::set_i64(transaction, SONG_DELETIONS_HASH_KEY, hash)
}

/// 依次记下删除：同一首歌不带令牌的墓碑留较新的一条，带令牌的合并成一条
pub(super) fn record_song_deletions(
    stored: &mut Vec<SyncPlaylistSongDeletion>,
    deletions: impl IntoIterator<Item = SyncPlaylistSongDeletion>,
) {
    #[derive(Default)]
    struct Slots {
        legacy: Option<usize>,
        causal: Vec<usize>,
    }
    let mut slots: Vec<Option<SyncPlaylistSongDeletion>> =
        std::mem::take(stored).into_iter().map(Some).collect();
    let mut index: HashMap<String, Slots> = HashMap::new();
    for (position, existing) in slots.iter().flatten().enumerate() {
        let known = index.entry(existing.identity()).or_default();
        if !existing.removed_membership_tokens.is_empty() {
            known.causal.push(position);
        } else if known.legacy.is_none() {
            known.legacy = Some(position);
        }
    }
    for mut deletion in deletions {
        deletion.removed_membership_tokens =
            normalize_sync_causal_tokens(&deletion.removed_membership_tokens);
        let known = index.entry(deletion.identity()).or_default();
        if deletion.removed_membership_tokens.is_empty() {
            match known.legacy {
                Some(position) => {
                    if slots[position]
                        .as_ref()
                        .is_none_or(|existing| deletion_snapshot_cmp(&deletion, existing).is_ge())
                    {
                        slots[position] = Some(deletion);
                    }
                }
                None => {
                    known.legacy = Some(slots.len());
                    slots.push(Some(deletion));
                }
            }
            continue;
        }
        let mut tokens = deletion.removed_membership_tokens.clone();
        let mut merged = deletion;
        for position in known.causal.drain(..).rev() {
            let Some(existing) = slots[position].take() else {
                continue;
            };
            tokens.extend_from_slice(&existing.removed_membership_tokens);
            if deletion_snapshot_cmp(&existing, &merged).is_gt() {
                merged = existing;
            }
        }
        merged.removed_membership_tokens = normalize_sync_causal_tokens(&tokens);
        known.causal.push(slots.len());
        slots.push(Some(merged));
    }
    *stored = slots.into_iter().flatten().collect();
}

/// 重新加入歌曲时撤掉不带令牌的墓碑；带令牌的只作用于被删的那次加入，继续保留
pub(super) fn clear_song_deletions(
    stored: &mut Vec<SyncPlaylistSongDeletion>,
    playlist_id: &str,
    songs: &[SyncSong],
) {
    let keys: HashSet<String> = songs.iter().flat_map(SyncSong::identity_keys).collect();
    stored.retain(|deletion| {
        deletion.playlist_id != playlist_id
            || !deletion.removed_membership_tokens.is_empty()
            || !keys.contains(&deletion.song_identity_key())
    });
}

/// 歌单列表摘要（按展示顺序）
pub fn list_summaries() -> AppResult<Vec<PlaylistSummary>> {
    db::user_db()?.read(list_summaries_from)
}

fn list_summaries_from(connection: &Connection) -> AppResult<Vec<PlaylistSummary>> {
    let mut statement = connection.prepare(
        "SELECT playlist_id, name, track_count, modified_at, cover_url FROM local_playlist
         ORDER BY display_position, playlist_id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(PlaylistSummary {
            id: row.get(0)?,
            name: row.get(1)?,
            track_count: row.get::<_, i64>(2)?.max(0) as usize,
            modified_at: row.get::<_, i64>(3)?.max(0) as u64,
            cover_url: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// 单个歌单的成员；歌单不存在时返回 None
pub fn load_playlist_tracks(playlist_id: i64) -> AppResult<Option<Vec<TrackInfo>>> {
    // 占着连接时只把原文读出来，几百首歌的 JSON 放到外面解析，不挡住别的读写
    db::user_db()?
        .read(|connection| load_member_payloads(connection, playlist_id))?
        .map(|payloads| {
            payloads
                .iter()
                .map(|payload| parse_member(payload))
                .collect()
        })
        .transpose()
}

/// 给界面的歌单内容：去掉重复成员、补上歌单内的键，直接转成 JSON 文本
pub fn playlist_tracks_json(playlist_id: i64) -> AppResult<(usize, String)> {
    let tracks = displayed_tracks(require_playlist_tracks(playlist_id)?);
    Ok((tracks.len(), serde_json::to_string(&tracks)?))
}

/// 只用来认歌的内容：判断收没收藏用不到歌名、封面和歌词，几百首歌从几兆减到几十 KB
pub fn playlist_identities_json(playlist_id: i64) -> AppResult<(usize, String)> {
    let tracks = displayed_tracks(require_playlist_tracks(playlist_id)?);
    let identities: Vec<_> = tracks.iter().map(track_identity).collect();
    Ok((identities.len(), serde_json::to_string(&identities)?))
}

fn require_playlist_tracks(playlist_id: i64) -> AppResult<Vec<TrackInfo>> {
    load_playlist_tracks(playlist_id)?
        .ok_or_else(|| AppError::NotFound("Playlist not found".into()))
}

fn displayed_tracks(stored: Vec<TrackInfo>) -> Vec<TrackInfo> {
    let mut seen = HashSet::new();
    stored
        .into_iter()
        .filter_map(|mut track| {
            let key = crate::sync::manager::playlist_track_identity_key_pub(&track);
            if track.id.is_empty() || !seen.insert(key.clone()) {
                return None;
            }
            track.playlist_key = Some(key);
            Some(track)
        })
        .collect()
}

#[derive(Serialize)]
struct TrackIdentity<'a> {
    id: &'a str,
    album: &'a str,
    source: &'a TrackSource,
    playlist_key: Option<&'a str>,
    /// 只有 B 站的分 P 要靠它认：视频号和 cid 可能只记在这里
    #[serde(skip_serializing_if = "Option::is_none")]
    sync_payload: Option<VideoIdentity<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VideoIdentity<'a> {
    album: &'a str,
    channel_id: Option<&'a str>,
    audio_id: Option<&'a str>,
    sub_audio_id: Option<&'a str>,
}

fn track_identity(track: &TrackInfo) -> TrackIdentity<'_> {
    let is_bilibili = |text: &str| {
        text.get(..8)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("bilibili"))
    };
    let sync_payload = track.sync_payload.as_ref().filter(|song| {
        track.source == TrackSource::Bilibili
            || is_bilibili(&track.id)
            || is_bilibili(&track.album)
            || is_bilibili(&song.album)
            || song.channel_id.as_deref().is_some_and(is_bilibili)
    });
    TrackIdentity {
        id: &track.id,
        album: &track.album,
        source: &track.source,
        playlist_key: track.playlist_key.as_deref(),
        sync_payload: sync_payload.map(|song| VideoIdentity {
            album: &song.album,
            channel_id: song.channel_id.as_deref(),
            audio_id: song.audio_id.as_deref(),
            sub_audio_id: song.sub_audio_id.as_deref(),
        }),
    }
}

fn load_member_payloads(
    connection: &Connection,
    playlist_id: i64,
) -> AppResult<Option<Vec<String>>> {
    let exists = connection
        .query_row(
            "SELECT 1 FROM local_playlist WHERE playlist_id = ?1",
            [playlist_id],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if !exists {
        return Ok(None);
    }
    let mut statement = connection.prepare(
        "SELECT member_payload_json FROM playlist_member WHERE playlist_id = ?1
         ORDER BY display_position",
    )?;
    let payloads = statement
        .query_map([playlist_id], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(payloads))
}

/// 全部歌单成员（按歌单展示顺序拼接），可选按来源过滤
pub fn load_all_tracks(source: Option<TrackSource>) -> AppResult<Vec<TrackInfo>> {
    db::user_db()?.read(|connection| load_all_tracks_from(connection, source.as_ref()))
}

fn load_all_tracks_from(
    connection: &Connection,
    source: Option<&TrackSource>,
) -> AppResult<Vec<TrackInfo>> {
    let mut statement = connection.prepare(
        "SELECT member.member_payload_json FROM playlist_member AS member
         JOIN local_playlist AS playlist ON playlist.playlist_id = member.playlist_id
         WHERE ?1 IS NULL OR member.source = ?1
         ORDER BY playlist.display_position, playlist.playlist_id, member.display_position",
    )?;
    let payloads = statement
        .query_map([source.map(source_key)], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    payloads
        .iter()
        .map(|payload| parse_member(payload))
        .collect()
}

/// 旧版 playlists.json 一次性导入
pub(crate) fn import_legacy_json(
    transaction: &Transaction<'_>,
    directory: &Path,
) -> AppResult<Vec<PathBuf>> {
    let path = directory.join(LEGACY_FILE);
    let Some(mut store) = db::legacy::read_json::<PlaylistStore>(&path)? else {
        return Ok(Vec::new());
    };
    let reassigned = store.reassign_duplicate_ids();
    if reassigned > 0 {
        log::warn!(target: "playlist-io", "旧版歌单存在 {reassigned} 个重复 ID, 已换发新 ID 保留");
    }
    store.fix_next_id();
    store.save_into(transaction)?;
    log::info!(
        target: "playlist-io",
        "旧版歌单已导入数据库: playlists={}, tracks={}",
        store.playlists.len(),
        store.playlists.iter().map(|playlist| playlist.tracks.len()).sum::<usize>(),
    );
    Ok(vec![path])
}

/// 一次性把按名字识别的系统歌单改用 Android 固定 id（在数据库打开时、任何同步之前执行）
pub(crate) fn adopt_system_playlist_ids_once(
    transaction: &Transaction<'_>,
    _directory: &Path,
) -> AppResult<Vec<PathBuf>> {
    let mut store = PlaylistStore::load_from(transaction)?;
    if store.adopt_system_playlist_ids() {
        store.save_into(transaction)?;
        log::info!(target: "playlist-io", "系统歌单已改用固定 id");
    }
    Ok(Vec::new())
}

/// 一次性把旧版存成本地歌曲的模组和服务器歌曲换回本来的来源
///
/// 新版同步时已经另加过一份的，去掉旧的那份：两份是同一次收藏，删掉一份，同步后另一份也会消失。
/// 这里只是整理，有歌读不出来时跳过，不能让整个资料库打不开
pub(crate) fn recognize_synced_tracks_once(
    transaction: &Transaction<'_>,
    _directory: &Path,
) -> AppResult<Vec<PathBuf>> {
    let mut store = match PlaylistStore::load_from(transaction) {
        Ok(store) => store,
        Err(error) => {
            log::warn!(target: "playlist-io", "歌单读不出来, 跳过认回来源: {error}");
            return Ok(Vec::new());
        }
    };
    let recognized: usize = store
        .playlists
        .iter_mut()
        .map(|playlist| recognize_synced_tracks(&mut playlist.tracks))
        .sum();
    if recognized > 0 {
        store.save_into(transaction)?;
        log::info!(target: "playlist-io", "存成本地歌曲的模组和服务器歌曲已认回来源: {recognized}");
    }
    Ok(Vec::new())
}

fn recognize_synced_tracks(tracks: &mut Vec<TrackInfo>) -> usize {
    use crate::sync::manager::{playlist_track_identity_key_pub, recognize_synced_track};
    if !tracks
        .iter()
        .any(|track| recognize_synced_track(track).is_some())
    {
        return 0;
    }
    let mut known: HashSet<String> = tracks
        .iter()
        .filter(|track| track.source != TrackSource::Local)
        .map(playlist_track_identity_key_pub)
        .collect();
    let mut recognized = 0;
    let stored = std::mem::take(tracks);
    tracks.extend(stored.into_iter().filter_map(|track| {
        let Some(found) = recognize_synced_track(&track) else {
            return Some(track);
        };
        recognized += 1;
        known
            .insert(playlist_track_identity_key_pub(&found))
            .then_some(found)
    }));
    recognized
}

pub(super) fn parse_member(payload: &str) -> AppResult<TrackInfo> {
    serde_json::from_str(payload)
        .map_err(|error| AppError::Other(format!("Stored playlist member is invalid: {error}")))
}

pub fn summarize_tracks(tracks: &[TrackInfo]) -> (usize, Option<String>) {
    let mut seen = HashSet::new();
    let track_count = tracks
        .iter()
        .filter(|track| {
            !track.id.is_empty()
                && seen.insert(crate::sync::manager::playlist_track_identity_key_pub(track))
        })
        .count();
    let cover_url = tracks.iter().find_map(|track| {
        track
            .cover_url
            .as_ref()
            .filter(|url| !url.trim().is_empty())
            .cloned()
    });
    (track_count, cover_url)
}

pub(crate) fn source_key(source: &TrackSource) -> &'static str {
    match source {
        TrackSource::Local => "local",
        TrackSource::Netease => "netease",
        TrackSource::Qq => "qq",
        TrackSource::Bilibili => "bilibili",
        TrackSource::Youtube => "youtube",
        TrackSource::Subsonic => "subsonic",
        TrackSource::Mod => "mod",
    }
}

/// 成员载荷摘要，只用于判断是否需要重写成员，不参与任何身份计算
pub(crate) fn payload_hash(payloads: &[String]) -> i64 {
    let mut hasher = std::hash::DefaultHasher::new();
    payloads.len().hash(&mut hasher);
    for payload in payloads {
        payload.hash(&mut hasher);
    }
    hasher.finish() as i64
}

pub(super) fn clamp_u64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn deletion_snapshot_cmp(
    left: &SyncPlaylistSongDeletion,
    right: &SyncPlaylistSongDeletion,
) -> std::cmp::Ordering {
    left.deleted_at
        .cmp(&right.deleted_at)
        .then_with(|| left.device_id.cmp(&right.device_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::models::SyncCausalToken;

    #[test]
    fn new_playlist_ids_are_cross_device_safe_and_javascript_exact() {
        let mut store = PlaylistStore::default();
        let first = store.create("First".into()).id;
        let second = store.create("Second".into()).id;

        assert!(first > 0);
        assert!(first <= MAX_SAFE_PLAYLIST_ID);
        assert!(second > 0);
        assert!(second <= MAX_SAFE_PLAYLIST_ID);
        assert_ne!(second, first);
    }

    #[test]
    fn store_round_trips_tracks_tombstones_and_next_id() {
        let database = UserDatabase::open_in_memory().unwrap();
        let mut store = PlaylistStore::default();
        let id = store.create("Mix".into()).id;
        store.playlists[0].tracks =
            vec![track("netease:1", "Cover"), local_track("C:/Music/a.flac")];
        store.deleted_playlist_ids.push(77);
        store.record_playlist_song_deletion(deletion(100, "phone", vec![token("phone", 2)]));

        store.save_with(&database).unwrap();
        let restored = database.read(PlaylistStore::load_from).unwrap();

        assert_eq!(restored.playlists.len(), 1);
        assert_eq!(restored.playlists[0].id, id);
        assert_eq!(restored.playlists[0].name, "Mix");
        assert_eq!(
            serde_json::to_value(&restored.playlists[0].tracks).unwrap(),
            serde_json::to_value(&store.playlists[0].tracks).unwrap(),
        );
        assert_eq!(restored.deleted_playlist_ids, vec![77]);
        assert_eq!(restored.playlist_song_deletions.len(), 1);
        assert_eq!(restored.next_id, store.next_id);
    }

    #[test]
    fn unchanged_playlists_keep_their_member_rows() {
        let database = UserDatabase::open_in_memory().unwrap();
        let mut store = PlaylistStore::default();
        store.create("Stable".into());
        store.create("Edited".into());
        store.playlists[0].tracks = vec![track("netease:1", "")];
        store.playlists[1].tracks = vec![track("netease:2", "")];
        store.save_with(&database).unwrap();

        // 篡改一行成员：未变化的歌单不会被重写，篡改结果应当保留
        database
            .write(|transaction| {
                transaction.execute(
                    "UPDATE playlist_member SET name = 'untouched' WHERE playlist_id = ?1",
                    [store.playlists[0].id],
                )?;
                Ok(())
            })
            .unwrap();
        store.playlists[1].tracks.push(track("netease:3", ""));
        store.save_with(&database).unwrap();

        let names: Vec<String> = database
            .read(|connection| {
                Ok(connection
                    .prepare("SELECT name FROM playlist_member ORDER BY playlist_id = ?1 DESC, display_position")?
                    .query_map([store.playlists[0].id], |row| row.get(0))?
                    .collect::<Result<_, _>>()?)
            })
            .unwrap();
        assert_eq!(names[0], "untouched");
        assert_eq!(names.len(), 3);
    }

    #[test]
    fn summaries_count_unique_tracks_and_pick_first_cover() {
        let database = UserDatabase::open_in_memory().unwrap();
        let mut store = PlaylistStore::default();
        store.create("Covers".into());
        store.playlists[0].tracks = vec![
            track("netease:1", " "),
            track("netease:1", "https://dup"),
            track("netease:2", "https://second"),
        ];
        store.save_with(&database).unwrap();

        let summaries = database.read(list_summaries_from).unwrap();
        assert_eq!(summaries[0].track_count, 2);
        assert_eq!(summaries[0].cover_url.as_deref(), Some("https://dup"));
    }

    #[test]
    fn displayed_tracks_drop_duplicates_and_carry_their_key() {
        let shown = displayed_tracks(vec![
            track("netease:1", ""),
            track("netease:1", ""),
            track("", ""),
        ]);
        assert_eq!(shown.len(), 1);
        assert!(shown[0].playlist_key.is_some());
    }

    #[test]
    fn identities_keep_the_video_part_and_leave_out_the_rest() {
        let with_payload = |id: &str, channel: &str| {
            let mut item = track(id, "https://cover");
            item.sync_payload = Some(SyncSong {
                album: item.album.clone(),
                channel_id: Some(channel.into()),
                audio_id: Some("170001".into()),
                sub_audio_id: Some("200".into()),
                matched_lyric: Some("[00:01]词".into()),
                ..Default::default()
            });
            item
        };
        let shown = displayed_tracks(vec![
            with_payload("netease:1", "netease"),
            with_payload("video", "bilibili"),
        ]);
        let json =
            serde_json::to_value(shown.iter().map(track_identity).collect::<Vec<_>>()).unwrap();

        assert_eq!(
            json,
            serde_json::json!([
                {
                    "id": "netease:1", "album": "Album", "source": "netease",
                    "playlist_key": shown[0].playlist_key,
                },
                {
                    "id": "video", "album": "Album", "source": "netease",
                    "playlist_key": shown[1].playlist_key,
                    "sync_payload": {
                        "album": "Album", "channelId": "bilibili",
                        "audioId": "170001", "subAudioId": "200",
                    },
                },
            ])
        );
    }

    #[test]
    fn removed_playlists_cascade_their_members() {
        let database = UserDatabase::open_in_memory().unwrap();
        let mut store = PlaylistStore::default();
        let id = store.create("Gone".into()).id;
        store.playlists[0].tracks = vec![track("netease:1", "")];
        store.save_with(&database).unwrap();
        assert!(store.delete(id));
        store.save_with(&database).unwrap();

        let members: i64 = database
            .read(|connection| {
                Ok(connection
                    .query_row("SELECT COUNT(*) FROM playlist_member", [], |row| row.get(0))?)
            })
            .unwrap();
        assert_eq!(members, 0);
        assert_eq!(
            database
                .read(PlaylistStore::load_from)
                .unwrap()
                .deleted_playlist_ids,
            vec![id]
        );
    }

    #[test]
    fn source_queries_follow_playlist_display_order() {
        let database = UserDatabase::open_in_memory().unwrap();
        let mut store = PlaylistStore::default();
        store.create("First".into());
        store.create("Second".into());
        store.playlists[0].tracks = vec![local_track("C:/a.flac"), track("netease:9", "")];
        store.playlists[1].tracks = vec![local_track("C:/b.flac")];
        store.playlists.swap(0, 1);
        store.save_with(&database).unwrap();

        let local = database
            .read(|connection| load_all_tracks_from(connection, Some(&TrackSource::Local)))
            .unwrap();
        assert_eq!(
            local
                .iter()
                .map(|track| track.id.as_str())
                .collect::<Vec<_>>(),
            ["C:/b.flac", "C:/a.flac"]
        );
        let all = database
            .read(|connection| load_all_tracks_from(connection, None))
            .unwrap();
        assert_eq!(all.len(), 3);
        let first = store.playlists[0].id;
        assert_eq!(
            database
                .read(|connection| load_member_payloads(connection, first))
                .unwrap()
                .unwrap()
                .len(),
            1
        );
        assert!(database
            .read(|connection| load_member_payloads(connection, 404))
            .unwrap()
            .is_none());
    }

    #[test]
    fn legacy_json_is_imported_with_duplicate_ids_preserved() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join(LEGACY_FILE),
            serde_json::to_vec(&serde_json::json!({
                "playlists": [
                    {"id": 5, "name": "A", "tracks": [serde_json::to_value(track("netease:1", "")).unwrap()], "modified_at": 10},
                    {"id": 5, "name": "B", "tracks": [], "modified_at": 11}
                ],
                "deleted_playlist_ids": [9],
                "playlist_song_deletions": [],
                "next_id": 6
            }))
            .unwrap(),
        )
        .unwrap();
        let database = UserDatabase::open_in_memory().unwrap();

        assert!(db::legacy::run_once(
            &database,
            directory.path(),
            LEGACY_IMPORT_KEY,
            import_legacy_json
        )
        .unwrap());
        let store = database.read(PlaylistStore::load_from).unwrap();
        assert_eq!(store.playlists.len(), 2);
        assert_eq!(store.playlists[0].id, 5);
        assert_ne!(store.playlists[1].id, 5);
        assert_eq!(store.playlists[1].name, "B");
        assert_eq!(store.playlists[0].tracks[0].id, "netease:1");
        assert_eq!(store.deleted_playlist_ids, vec![9]);
        assert!(!directory.path().join(LEGACY_FILE).exists());
    }

    #[test]
    fn deletion_times_are_stamped_once_and_only_move_forward_from_sync() {
        let database = UserDatabase::open_in_memory().unwrap();
        let mut store = PlaylistStore::default();
        let id = store.create("Gone".into()).id;
        assert!(store.delete(id));
        let first = store.deletion_time(id).unwrap();
        store.record_playlist_deletion(id, first - 1_000);
        assert_eq!(
            store.deletion_time(id),
            Some(first),
            "an older remote time never rewinds it"
        );
        store.record_playlist_deletion(id, first + 1_000);
        assert_eq!(store.deletion_time(id), Some(first + 1_000));
        store.save_with(&database).unwrap();
        let reloaded = database.read(PlaylistStore::load_from).unwrap();
        assert_eq!(reloaded.deletion_time(id), Some(first + 1_000));
        assert_eq!(reloaded.deleted_playlist_ids, vec![id]);
    }

    #[test]
    fn name_matched_favorites_adopt_the_fixed_id_once_and_keep_their_members() {
        let directory = tempfile::tempdir().unwrap();
        let database = UserDatabase::open_in_memory().unwrap();
        let mut store = PlaylistStore::default();
        let favorites = store.create("我喜欢的音乐".into()).id;
        store.playlists[0].tracks = vec![track("netease:1", "")];
        let lookalike = store.create("Liked Songs".into()).id;
        store
            .playlist_song_deletions
            .push(SyncPlaylistSongDeletion {
                playlist_id: favorites.to_string(),
                ..Default::default()
            });
        store.save_with(&database).unwrap();

        assert!(db::legacy::run_once(
            &database,
            directory.path(),
            SYSTEM_IDS_KEY,
            adopt_system_playlist_ids_once
        )
        .unwrap());
        let migrated = database.read(PlaylistStore::load_from).unwrap();
        let ids: Vec<_> = migrated
            .playlists
            .iter()
            .map(|playlist| playlist.id)
            .collect();
        assert_eq!(
            ids,
            vec![crate::sync::manager::SYSTEM_FAVORITES_ID, lookalike]
        );
        assert_eq!(migrated.playlists[0].tracks[0].id, "netease:1");
        assert_eq!(migrated.playlist_song_deletions[0].playlist_id, "-1001");
        assert!(!db::legacy::run_once(
            &database,
            directory.path(),
            SYSTEM_IDS_KEY,
            adopt_system_playlist_ids_once
        )
        .unwrap());
    }

    /// 回归：旧版把同步来的模组歌曲存成本地歌曲，更新后同一首歌有两行，删掉一行另一行也没了
    #[test]
    fn synced_songs_stored_as_local_files_get_their_source_back_once() {
        let directory = tempfile::tempdir().unwrap();
        let database = UserDatabase::open_in_memory().unwrap();
        let synced = |id: &str, source: TrackSource| {
            let known = TrackInfo {
                source,
                ..track(id, "")
            };
            let song = crate::sync::manager::track_to_sync_song(&known);
            crate::sync::manager::sync_song_to_track_pub(&song)
        };
        let as_local = |song: &TrackInfo| TrackInfo {
            id: song.sync_payload.as_ref().unwrap().id.clone(),
            source: TrackSource::Local,
            playlist_key: Some("1|mod|".into()),
            ..song.clone()
        };
        let doubled = synced("mod:v1:com.example.radio:U29uZw", TrackSource::Mod);
        let alone = synced("mod:v1:com.example.radio:T3RoZXI", TrackSource::Mod);
        let server = synced(
            "subsonic:v1:0f5a9f0e-3c52-4f0b-9a36-0b6c1b6f0c11:QWJDZA",
            TrackSource::Subsonic,
        );
        let local_file = TrackInfo {
            source: TrackSource::Local,
            ..track("local:song", "")
        };
        let mut store = PlaylistStore::default();
        store.create("Mix".into());
        store.playlists[0].tracks = vec![
            as_local(&doubled),
            doubled.clone(),
            local_file,
            as_local(&alone),
            as_local(&server),
        ];
        store.create("Untouched".into());
        store.playlists[1].tracks = vec![track("netease:1", ""), track("netease:1", "")];
        store.save_with(&database).unwrap();

        let run = || {
            db::legacy::run_once(
                &database,
                directory.path(),
                SYNCED_SOURCES_KEY,
                recognize_synced_tracks_once,
            )
            .unwrap()
        };
        assert!(run());
        let migrated = database.read(PlaylistStore::load_from).unwrap();
        let ids = |position: usize| -> Vec<&str> {
            migrated.playlists[position]
                .tracks
                .iter()
                .map(|track| track.id.as_str())
                .collect()
        };
        assert_eq!(ids(0), [&doubled.id, "local:song", &alone.id, &server.id]);
        assert_eq!(ids(1), ["netease:1", "netease:1"]);
        assert_eq!(migrated.playlists[0].tracks[2].source, TrackSource::Mod);
        assert_eq!(
            migrated.playlists[0].tracks[3].source,
            TrackSource::Subsonic
        );
        let keys: Vec<String> = database
            .read(|connection| {
                Ok(connection
                    .prepare("SELECT identity_key FROM playlist_member WHERE source = 'mod'")?
                    .query_map([], |row| row.get(0))?
                    .collect::<Result<_, _>>()?)
            })
            .unwrap();
        assert!(keys.iter().all(|key| key.contains("|mod|neri-mod://")));
        assert_eq!(keys.len(), 2);
        assert!(!run());
    }

    #[test]
    fn a_song_that_cannot_be_read_does_not_keep_the_library_from_opening() {
        let directory = tempfile::tempdir().unwrap();
        let database = UserDatabase::open_in_memory().unwrap();
        let mut store = PlaylistStore::default();
        store.create("Mix".into());
        store.playlists[0].tracks = vec![track("netease:1", "")];
        store.save_with(&database).unwrap();
        database
            .write(|transaction| {
                Ok(transaction.execute(
                    "UPDATE playlist_member SET member_payload_json = '{\"source\":\"later\"}'",
                    [],
                )?)
            })
            .unwrap();

        db::legacy::run_once(
            &database,
            directory.path(),
            SYNCED_SOURCES_KEY,
            recognize_synced_tracks_once,
        )
        .unwrap();
        assert_eq!(
            database.read(list_summaries_from).unwrap()[0].track_count,
            1
        );
    }

    #[test]
    fn system_playlists_cannot_be_deleted_and_reserved_or_duplicate_names_get_a_suffix() {
        let mut store = PlaylistStore::default();
        let (favorites, created) = store
            .ensure_system_playlist(crate::sync::manager::SYSTEM_FAVORITES_ID, " 我喜欢的音乐 ");
        assert!(created);
        assert_eq!(
            (favorites.id, favorites.name.as_str()),
            (-1001, "我喜欢的音乐")
        );
        assert!(!store.ensure_system_playlist(-1001, "ignored").1);
        assert!(
            !store.delete(-1001),
            "deleting favorites would wipe them on every device"
        );
        assert_eq!(store.playlists.len(), 1);

        let rock = store.create("Rock".into()).id;
        assert_eq!(store.sanitized_name("  rock ", None).unwrap(), "rock_2");
        assert_eq!(
            store.sanitized_name("Rock", Some(rock)).unwrap(),
            "Rock",
            "keeping its own name is not a duplicate"
        );
        assert_eq!(
            store.sanitized_name("my favorite music", None).unwrap(),
            "my favorite music_2"
        );
        assert_eq!(
            store.sanitized_name("Local Files", None).unwrap(),
            "Local Files_2"
        );
        assert!(store.sanitized_name("   ", None).is_err());
        assert!(store.delete(rock));
    }

    #[test]
    fn corrupt_legacy_json_is_quarantined_and_never_silently_reimported() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join(LEGACY_FILE), b"{ this is not json").unwrap();
        let database = UserDatabase::open_in_memory().unwrap();

        db::legacy::run_once(
            &database,
            directory.path(),
            LEGACY_IMPORT_KEY,
            import_legacy_json,
        )
        .unwrap();
        assert!(database
            .read(PlaylistStore::load_from)
            .unwrap()
            .playlists
            .is_empty());
        let quarantined = std::fs::read_dir(directory.path())
            .unwrap()
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"));
        assert!(quarantined, "a .corrupt-* file must be preserved");
    }

    #[test]
    fn duplicate_ids_are_rejected_instead_of_overwriting() {
        let database = UserDatabase::open_in_memory().unwrap();
        let mut store = PlaylistStore::default();
        store.create("One".into());
        let duplicate = Playlist {
            name: "Two".into(),
            ..store.playlists[0].clone()
        };
        store.playlists.push(duplicate);
        assert!(store.save_with(&database).is_err());
        assert!(database
            .read(PlaylistStore::load_from)
            .unwrap()
            .playlists
            .is_empty());
    }

    #[test]
    fn causal_deletion_snapshots_union_all_observed_tokens() {
        let mut store = PlaylistStore::default();
        store.record_playlist_song_deletion(deletion(100, "a", vec![token("phone", 1)]));
        store.record_playlist_song_deletion(deletion(200, "b", vec![token("desktop", 1)]));

        let merged = &store.playlist_song_deletions[0];
        assert_eq!(merged.deleted_at, 200);
        assert_eq!(merged.device_id, "b");
        assert_eq!(
            merged.removed_membership_tokens,
            vec![token("desktop", 1), token("phone", 1)]
        );
    }

    /// 逐条记录、逐首清理的原有做法，用来核对批量版本
    fn record_one_by_one(
        known: &mut Vec<SyncPlaylistSongDeletion>,
        mut deletion: SyncPlaylistSongDeletion,
    ) {
        deletion.removed_membership_tokens =
            normalize_sync_causal_tokens(&deletion.removed_membership_tokens);
        let identity = deletion.identity();
        if deletion.removed_membership_tokens.is_empty() {
            let existing = known.iter_mut().find(|existing| {
                existing.identity() == identity && existing.removed_membership_tokens.is_empty()
            });
            match existing {
                Some(existing) if deletion_snapshot_cmp(&deletion, existing).is_ge() => {
                    *existing = deletion;
                }
                Some(_) => {}
                None => known.push(deletion),
            }
            return;
        }
        let same = |existing: &SyncPlaylistSongDeletion| {
            existing.identity() == identity && !existing.removed_membership_tokens.is_empty()
        };
        let mut snapshots: Vec<_> = known.iter().filter(|e| same(e)).cloned().collect();
        snapshots.push(deletion);
        let latest = snapshots.iter().max_by(|a, b| deletion_snapshot_cmp(a, b));
        let mut merged = latest.unwrap().clone();
        let tokens: Vec<_> = snapshots
            .iter()
            .flat_map(|snapshot| snapshot.removed_membership_tokens.clone())
            .collect();
        merged.removed_membership_tokens = normalize_sync_causal_tokens(&tokens);
        known.retain(|existing| !same(existing));
        known.push(merged);
    }

    #[test]
    fn batched_song_deletions_match_recording_them_one_by_one() {
        let deletions: Vec<SyncPlaylistSongDeletion> = (0..300_i64)
            .map(|index| {
                let tokens = (0..index % 3)
                    .map(|offset| token("phone", index * 7 % 11 + offset))
                    .collect();
                SyncPlaylistSongDeletion {
                    playlist_id: (1 + index % 2).to_string(),
                    song_id: (index * 5 % 13).to_string(),
                    ..deletion(index * 17 % 40, ["a", "b"][index as usize % 2], tokens)
                }
            })
            .collect();
        let (earlier, added) = deletions.split_at(100);
        let mut expected = Vec::new();
        for deletion in &deletions {
            record_one_by_one(&mut expected, deletion.clone());
        }
        let mut store = PlaylistStore::default();
        store.record_playlist_song_deletions(earlier.iter().cloned());
        store.record_playlist_song_deletions(added.iter().cloned());
        let json =
            |deletions: &[SyncPlaylistSongDeletion]| serde_json::to_value(deletions).unwrap();
        assert_eq!(json(&store.playlist_song_deletions), json(&expected));

        let songs: Vec<SyncSong> = [2, 3, 5, 40]
            .iter()
            .map(|id| SyncSong {
                id: id.to_string(),
                album: "netease".into(),
                ..Default::default()
            })
            .collect();
        for song in &songs {
            expected.retain(|deletion| {
                !deletion.matches_song("1", song) || !deletion.removed_membership_tokens.is_empty()
            });
        }
        let before = store.playlist_song_deletions.len();
        store.clear_playlist_song_deletions("1", &songs);
        assert!(store.playlist_song_deletions.len() < before);
        assert_eq!(json(&store.playlist_song_deletions), json(&expected));
    }

    /// 时钟偏快的设备刚改过的歌单，在本机看来修改时间在未来；删除必须不早于它才能在同步时成立
    #[test]
    fn deleting_a_playlist_edited_by_a_fast_clock_is_not_older_than_the_edit() {
        let mut store = PlaylistStore::default();
        let id = store.create("Mix".into()).id;
        let future = chrono::Utc::now().timestamp_millis() + 600_000;
        store.playlists[0].modified_at = future as u64;
        assert!(store.delete(id));
        assert_eq!(store.deletion_time(id), Some(future));

        let id = store.create("Past".into()).id;
        store.playlists[0].modified_at = 1;
        let before = chrono::Utc::now().timestamp_millis();
        assert!(store.delete(id));
        assert!(store.deletion_time(id).unwrap() >= before);
        assert!(!store.delete(id));
    }

    #[test]
    fn readd_clears_only_legacy_deletion_snapshot() {
        let mut store = PlaylistStore::default();
        store.record_playlist_song_deletion(deletion(100, "legacy", Vec::new()));
        store.record_playlist_song_deletion(deletion(200, "phone", vec![token("phone", 1)]));
        let song = SyncSong {
            id: "42".into(),
            album: "netease".into(),
            ..Default::default()
        };

        store.clear_playlist_song_deletion("1", &song);

        assert_eq!(store.playlist_song_deletions.len(), 1);
        assert_eq!(
            store.playlist_song_deletions[0].removed_membership_tokens,
            vec![token("phone", 1)]
        );
    }

    #[test]
    fn save_advances_io_epoch() {
        let database = UserDatabase::open_in_memory().unwrap();
        let before = io_epoch();
        PlaylistStore::default().save_with(&database).unwrap();
        assert!(io_epoch() > before);
    }

    fn deletion(
        deleted_at: i64,
        device_id: &str,
        removed_membership_tokens: Vec<SyncCausalToken>,
    ) -> SyncPlaylistSongDeletion {
        SyncPlaylistSongDeletion {
            playlist_id: "1".into(),
            song_id: "42".into(),
            album: "netease".into(),
            deleted_at,
            device_id: device_id.into(),
            removed_membership_tokens,
            ..Default::default()
        }
    }

    fn token(device_id: &str, counter: i64) -> SyncCausalToken {
        SyncCausalToken {
            device_id: device_id.into(),
            counter,
        }
    }

    fn track(id: &str, cover: &str) -> TrackInfo {
        TrackInfo {
            id: id.into(),
            title: format!("Title {id}"),
            artist: "Artist".into(),
            album: "Album".into(),
            duration_ms: 1_000,
            source: TrackSource::Netease,
            url: String::new(),
            cover_url: (!cover.is_empty()).then(|| cover.to_string()),
            added_at: 5,
            sync_payload: None,
            playlist_key: None,
        }
    }

    fn local_track(path: &str) -> TrackInfo {
        TrackInfo {
            id: path.into(),
            source: TrackSource::Local,
            url: path.into(),
            ..track(path, "")
        }
    }
}
