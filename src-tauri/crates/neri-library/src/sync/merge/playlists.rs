//! 歌单合并：删除墓碑与单歌单三方合并，以及歌单内歌曲删除记录

use super::*;

pub(super) fn merge_playlists(
    local_data: &SyncData,
    remote_data: &SyncData,
    last_sync_time: i64,
    base: &SyncBase,
    deletions: &[SyncPlaylistSongDeletion],
) -> Vec<SyncPlaylist> {
    let (local, remote) = (&local_data.playlists, &remote_data.playlists);
    let local_map: HashMap<&str, &SyncPlaylist> = local
        .iter()
        .map(|playlist| (playlist.id.as_str(), playlist))
        .collect();
    let remote_map: HashMap<&str, &SyncPlaylist> = remote
        .iter()
        .map(|playlist| (playlist.id.as_str(), playlist))
        .collect();
    let all_ids: HashSet<&str> = local_map.keys().chain(remote_map.keys()).copied().collect();
    let mut merged = BTreeMap::new();

    for id in all_ids {
        let result = match (local_map.get(id).copied(), remote_map.get(id).copied()) {
            (Some(local_playlist), None) => apply_deletions_to_playlist(local_playlist, deletions),
            (None, Some(remote_playlist)) => {
                apply_deletions_to_playlist(remote_playlist, deletions)
            }
            (Some(local_playlist), Some(remote_playlist)) => {
                if should_keep_playlist_deleted(local_playlist, remote_playlist) {
                    merge_deleted_playlist(local_playlist, remote_playlist)
                } else if local_playlist.is_deleted || remote_playlist.is_deleted {
                    // 另一端在删除之后又改过（或 Android 撤销了删除），活着的那份赢
                    let active = if local_playlist.is_deleted {
                        remote_playlist
                    } else {
                        local_playlist
                    };
                    apply_deletions_to_playlist(active, deletions)
                } else {
                    let clear_recorded = [
                        (local_playlist, &local_data.playlist_song_deletions),
                        (remote_playlist, &remote_data.playlist_song_deletions),
                    ]
                    .into_iter()
                    .any(|(playlist, deletions)| {
                        clear_recorded(playlist, deletions, last_sync_time)
                    });
                    merge_single_playlist(
                        local_playlist,
                        remote_playlist,
                        last_sync_time,
                        base,
                        deletions,
                        clear_recorded,
                    )
                }
            }
            (None, None) => continue,
        };
        merged.insert(id.to_string(), result);
    }

    order_merged_playlists(&merged, local, remote, base.playlist_order.as_deref())
        .into_iter()
        .map(|playlist| playlist.normalized_for_display_order())
        .collect()
}

fn apply_deletions_to_playlist(
    playlist: &SyncPlaylist,
    deletions: &[SyncPlaylistSongDeletion],
) -> SyncPlaylist {
    if playlist.is_deleted {
        return playlist.clone();
    }
    let mut merged = playlist.clone();
    merged.songs = apply_playlist_song_deletions(&playlist.id, &playlist.songs, deletions);
    merged
}

/// 对齐 Android SyncPlaylistDeletionPolicy.shouldKeepPlaylistDeleted：
/// 一端删除、另一端还在时，只有删除不早于那份歌单的最后修改才保留墓碑
fn should_keep_playlist_deleted(left: &SyncPlaylist, right: &SyncPlaylist) -> bool {
    match (left.is_deleted, right.is_deleted) {
        (false, false) => false,
        (true, true) => true,
        _ => {
            let (deleted, active) = if left.is_deleted {
                (left, right)
            } else {
                (right, left)
            };
            deleted.modified_at >= active.modified_at
        }
    }
}

fn merge_deleted_playlist(local: &SyncPlaylist, remote: &SyncPlaylist) -> SyncPlaylist {
    SyncPlaylist {
        id: local.id.clone(),
        name: if !local.name.trim().is_empty() {
            local.name.clone()
        } else {
            remote.name.clone()
        },
        songs: Vec::new(),
        created_at: min_positive(local.created_at, remote.created_at),
        modified_at: local.modified_at.max(remote.modified_at),
        is_deleted: true,
        song_order_version: DISPLAY_ORDER_SONG_ORDER_VERSION,
    }
}

/// 清空歌单时留下了删除记录：删了哪些歌听删除记录，清空的人没见过的歌要留下（对齐 Android recordedClears）
fn clear_recorded(
    playlist: &SyncPlaylist,
    deletions: &[SyncPlaylistSongDeletion],
    last_sync_time: i64,
) -> bool {
    playlist.songs.is_empty()
        && deletions.iter().any(|deletion| {
            deletion.playlist_id == playlist.id
                && deletion.deleted_at > last_sync_time
                && deletion.deleted_at <= playlist.modified_at
        })
}

fn merge_single_playlist(
    local: &SyncPlaylist,
    remote: &SyncPlaylist,
    last_sync_time: i64,
    base: &SyncBase,
    deletions: &[SyncPlaylistSongDeletion],
    clear_recorded: bool,
) -> SyncPlaylist {
    let agreed = agree_on_details(
        local,
        remote,
        base.song_details(&local.id),
        base.song_details_sent(&local.id),
    );
    let (local, remote) = agreed
        .as_ref()
        .map_or((local, remote), |(local, remote)| (local, remote));
    SyncPlaylist {
        id: local.id.clone(),
        name: match name_source(local, remote, last_sync_time, base) {
            NameSource::Remote => remote.name.clone(),
            NameSource::Local | NameSource::Pending => local.name.clone(),
        },
        songs: merge_members(
            local,
            remote,
            last_sync_time,
            base,
            deletions,
            clear_recorded,
        ),
        created_at: min_positive(local.created_at, remote.created_at),
        modified_at: local.modified_at.max(remote.modified_at),
        is_deleted: false,
        song_order_version: DISPLAY_ORDER_SONG_ORDER_VERSION,
    }
}

enum NameSource {
    Local,
    Remote,
    /// 两边各改了一个名字：本机和远端各留各的，等用户改其中一个
    Pending,
}

/// 只有一边改过名就听那一边。两边都改过时按修改时间裁决会让快钟设备永远赢，
/// 听本机的又会盖掉另一台设备先同步上去的名字（对齐 Android SyncPlaylistNamePolicy）
fn name_source(
    local: &SyncPlaylist,
    remote: &SyncPlaylist,
    last_sync_time: i64,
    base: &SyncBase,
) -> NameSource {
    if local.name == remote.name || is_system(local) || is_system(remote) {
        return NameSource::Local;
    }
    let recorded = base.name_changes(local, remote);
    let takes_remote =
        match recorded.unwrap_or_else(|| Changed::since(last_sync_time, local, remote)) {
            Changed {
                local: true,
                remote: true,
            } => return NameSource::Pending,
            Changed { local: true, .. } => {
                base.names_alternate(local, remote) && remote.name > local.name
            }
            Changed { remote: true, .. } => true,
            // 上次就在等用户处理，之后谁都没再改
            _ if recorded.is_some() => return NameSource::Pending,
            // 没有记录、看时间又都没改过：本机的名字早就同步过，多半是对方晚上传的改名。坚持本机的话，
            // 两台设备会轮流上传；本机时间更晚则是刚从另一个同步目标收到的
            _ => remote.modified_at >= local.modified_at,
        };
    if takes_remote {
        NameSource::Remote
    } else {
        NameSource::Local
    }
}

/// 系统歌单的名字由各端自己定，不是用户改的
fn is_system(playlist: &SyncPlaylist) -> bool {
    let id = playlist.id.parse();
    id.is_ok_and(|id| crate::sync::manager::is_system_playlist(id, &playlist.name))
}

/// 合并结果里留着本机名字、上传时要换成远端名字的歌单
pub(in crate::sync) fn pending_renames(
    local: &SyncData,
    remote: &SyncData,
    last_sync_time: i64,
    base: &SyncBase,
) -> PendingRenames {
    shared_playlists(&local.playlists, &remote.playlists)
        .filter(|(local, remote)| {
            matches!(
                name_source(local, remote, last_sync_time, base),
                NameSource::Pending
            )
        })
        .map(|(local, remote)| (local.id.clone(), remote.name.clone()))
        .collect()
}

/// 系统歌单在云端的名字。各端按自己的语言或旧数据起名，上传时沿用云端的，
/// 否则两台设备会轮流把它改成自己的
pub(in crate::sync) fn system_names(local: &SyncData, remote: &SyncData) -> PendingRenames {
    shared_playlists(&local.playlists, &remote.playlists)
        .filter(|(local, remote)| is_system(local) && !remote.name.trim().is_empty())
        .map(|(local, remote)| (local.id.clone(), remote.name.clone()))
        .collect()
}

fn merge_members(
    local: &SyncPlaylist,
    remote: &SyncPlaylist,
    last_sync_time: i64,
    base: &SyncBase,
    deletions: &[SyncPlaylistSongDeletion],
    clear_recorded: bool,
) -> Vec<SyncSong> {
    let is_favorites = local.id == "-1001" || remote.id == "-1001";
    // 断开后重新连上同一个目标，本机的收藏歌单是空的：照第一次同步处理，不能当成刚清空
    let restores_favorites = is_favorites && last_sync_time <= 0 && local.songs.is_empty();
    let changed = base
        .member_changes(local, remote)
        .filter(|_| !restores_favorites);
    let one_sided = changed.filter(|changed| changed.local != changed.remote && !clear_recorded);
    if let Some(changed) = one_sided {
        let merged = if !changed.local {
            merge_member_edit(remote, local)
        } else if let Some([first, second]) = base.alternating_members(local, remote) {
            merge_songs_with_deterministic_payload(&first.songs, &second.songs)
        } else {
            merge_member_edit(local, remote)
        };
        return apply_playlist_song_deletions(&local.id, &merged, deletions);
    }
    // 只有一边有、上次同步时却在的歌是被另一边删掉的。清空时留了删除记录就只认这次的删除记录：
    // 清空的人可能还没收到其他歌。重排会改写加入时间，所以这里不比较时间
    let deleted_songs: HashSet<String> = if restores_favorites {
        HashSet::new()
    } else if clear_recorded {
        let recent = deletions
            .iter()
            .filter(|deletion| deletion.deleted_at > last_sync_time);
        latest_song_deletions(&local.id, recent)
            .into_keys()
            .collect()
    } else {
        base.songs.get(&local.id).cloned().unwrap_or_default()
    };
    // 没有这份记录时，只有一边有的歌要靠上次同步过的歌曲判断是不是被删掉的；
    // 从没和这个目标同步过，就分不清空歌单是不是刚被清空，只能看时间
    let retain_without_record = !base.songs.is_empty()
        || base.playlist_order.is_some()
        || (!local.songs.is_empty() && !remote.songs.is_empty());
    let edited = Changed::since(last_sync_time, local, remote);
    merge_songs(
        &local.songs,
        &remote.songs,
        local.modified_at,
        remote.modified_at,
        edited.local,
        edited.remote,
        last_sync_time,
        is_favorites,
        clear_recorded || changed.map_or(retain_without_record, |changed| changed.local),
        &deleted_songs,
        &local.id,
        deletions,
    )
}

pub(super) fn apply_playlist_song_deletions(
    playlist_id: &str,
    songs: &[SyncSong],
    deletions: &[SyncPlaylistSongDeletion],
) -> Vec<SyncSong> {
    let left = members_left(playlist_id, songs, deletions);
    left.into_iter().flatten().collect()
}

/// 歌单里哪些位置的歌会被删除记录删掉
pub fn deleted_members(
    playlist_id: &str,
    songs: &[SyncSong],
    deletions: &[SyncPlaylistSongDeletion],
) -> Vec<usize> {
    let left = members_left(playlist_id, songs, deletions);
    let deleted = left.iter().enumerate().filter(|(_, song)| song.is_none());
    deleted.map(|(index, _)| index).collect()
}

/// 逐首算出删除记录之后还剩什么，被删掉的是 None
fn members_left(
    playlist_id: &str,
    songs: &[SyncSong],
    deletions: &[SyncPlaylistSongDeletion],
) -> Vec<Option<SyncSong>> {
    let relevant: Vec<&SyncPlaylistSongDeletion> = deletions
        .iter()
        .filter(|deletion| deletion.playlist_id == playlist_id)
        .collect();
    if relevant.is_empty() {
        return songs.iter().cloned().map(Some).collect();
    }
    let causal_tokens: HashSet<SyncCausalToken> = relevant
        .iter()
        .flat_map(|deletion| deletion.removed_membership_tokens.iter().cloned())
        .collect();
    let deleted_at = latest_song_deletions(playlist_id, deletions);
    songs
        .iter()
        .map(|song| {
            let song_tokens = normalize_sync_causal_tokens(&song.sync_membership_tokens);
            if song_tokens.is_empty() {
                return (!deleted_since_added(song, &deleted_at)).then(|| song.clone());
            }
            let remaining: Vec<SyncCausalToken> = song_tokens
                .into_iter()
                .filter(|token| !causal_tokens.contains(token))
                .collect();
            if remaining.is_empty() {
                None
            } else {
                let mut surviving = song.clone();
                surviving.sync_membership_tokens = remaining;
                Some(surviving)
            }
        })
        .collect()
}

/// 歌单里每个歌曲身份最后一次被删除的时间
fn latest_song_deletions<'a>(
    playlist_id: &str,
    deletions: impl IntoIterator<Item = &'a SyncPlaylistSongDeletion>,
) -> HashMap<String, i64> {
    let mut latest = HashMap::new();
    for deletion in deletions
        .into_iter()
        .filter(|deletion| deletion.playlist_id == playlist_id)
    {
        let time = latest
            .entry(deletion.song_identity_key())
            .or_insert(deletion.deleted_at);
        *time = deletion.deleted_at.max(*time);
    }
    latest
}

fn deleted_since_added(song: &SyncSong, deleted_at: &HashMap<String, i64>) -> bool {
    if deleted_at.is_empty() {
        return false;
    }
    let added_at = effective_added_at(song);
    song.identity_keys()
        .iter()
        .any(|key| deleted_at.get(key).is_some_and(|time| added_at <= *time))
}

fn effective_added_at(song: &SyncSong) -> i64 {
    let timestamp = song.legacy_added_at.unwrap_or(song.added_at);
    if timestamp > 0 {
        timestamp
    } else {
        i64::MIN
    }
}

pub(super) fn merge_playlist_song_deletions(
    local: &[SyncPlaylistSongDeletion],
    remote: &[SyncPlaylistSongDeletion],
) -> Vec<SyncPlaylistSongDeletion> {
    let mut groups: BTreeMap<String, Vec<SyncPlaylistSongDeletion>> = BTreeMap::new();
    for deletion in local.iter().chain(remote.iter()) {
        let mut normalized = deletion.clone();
        normalized.removed_membership_tokens =
            normalize_sync_causal_tokens(&deletion.removed_membership_tokens);
        groups
            .entry(normalized.identity())
            .or_default()
            .push(normalized);
    }
    let mut result = Vec::new();
    for snapshots in groups.into_values() {
        let legacy = snapshots
            .iter()
            .filter(|deletion| deletion.removed_membership_tokens.is_empty())
            .max_by(|left, right| deletion_cmp(left, right))
            .cloned();
        let causal_snapshots: Vec<&SyncPlaylistSongDeletion> = snapshots
            .iter()
            .filter(|deletion| !deletion.removed_membership_tokens.is_empty())
            .collect();
        let causal = causal_snapshots
            .iter()
            .max_by(|left, right| deletion_cmp(left, right))
            .map(|deletion| {
                let mut merged = (*deletion).clone();
                let tokens: Vec<SyncCausalToken> = causal_snapshots
                    .iter()
                    .flat_map(|snapshot| snapshot.removed_membership_tokens.iter().cloned())
                    .collect();
                merged.removed_membership_tokens = normalize_sync_causal_tokens(&tokens);
                merged
            });
        if let Some(legacy) = legacy {
            result.push(legacy);
        }
        if let Some(causal) = causal {
            result.push(causal);
        }
    }
    result.sort_by(deletion_order_cmp);
    result
}

fn deletion_cmp(
    left: &SyncPlaylistSongDeletion,
    right: &SyncPlaylistSongDeletion,
) -> std::cmp::Ordering {
    left.deleted_at
        .cmp(&right.deleted_at)
        .then_with(|| left.device_id.cmp(&right.device_id))
}

fn deletion_order_cmp(
    left: &SyncPlaylistSongDeletion,
    right: &SyncPlaylistSongDeletion,
) -> std::cmp::Ordering {
    right
        .deleted_at
        .cmp(&left.deleted_at)
        .then_with(|| right.device_id.cmp(&left.device_id))
        .then_with(|| left.identity().cmp(&right.identity()))
        .then_with(|| {
            left.removed_membership_tokens
                .is_empty()
                .cmp(&right.removed_membership_tokens.is_empty())
        })
}

pub(super) fn prune_playlist_song_deletions(
    deletions: &[SyncPlaylistSongDeletion],
    playlists: &[SyncPlaylist],
) -> Vec<SyncPlaylistSongDeletion> {
    // 每个歌单里带 token 的活跃歌，按身份键记最晚的 added_at
    let mut readded_at: HashMap<(&str, String), i64> = HashMap::new();
    for playlist in playlists.iter().filter(|playlist| !playlist.is_deleted) {
        for song in &playlist.songs {
            if normalize_sync_causal_tokens(&song.sync_membership_tokens).is_empty() {
                continue;
            }
            let added_at = effective_added_at(song);
            for key in song.identity_keys() {
                let latest = readded_at
                    .entry((playlist.id.as_str(), key))
                    .or_insert(added_at);
                *latest = added_at.max(*latest);
            }
        }
    }
    let mut result: Vec<SyncPlaylistSongDeletion> = deletions
        .iter()
        .filter(|deletion| {
            if !deletion.removed_membership_tokens.is_empty() {
                return true;
            }
            // 仅当活跃歌带非空 membership token（identity 已由 causal token 接管、
            // 确实是新版本重新添加）且 added_at 晚于删除时刻才裁 legacy 墓碑。
            // legacy 迁移合成的 addedAt（无 token）不可据此判定重新添加，否则
            // 误裁墓碑会让已删歌在所有端复活（对齐 Android SyncPlaylistDeletionPolicy P1-1）
            readded_at
                .get(&(deletion.playlist_id.as_str(), deletion.song_identity_key()))
                .is_none_or(|added_at| *added_at <= deletion.deleted_at)
        })
        .cloned()
        .collect();
    result.sort_by(deletion_order_cmp);
    result
}
