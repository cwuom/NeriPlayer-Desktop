//! 歌单之间的先后，规则与 Android SyncPlaylistOrder 相同
//!
//! 先后没有单独的时间记录，只能从歌单的修改时间推断。分不出先后时不能坚持本机的顺序，
//! 否则几台设备会各自改回自己的样子，轮流上传，永远停不下来

use super::super::manager::is_system_playlist;
use super::*;

pub(super) fn order_merged_playlists(
    merged: &BTreeMap<String, SyncPlaylist>,
    local: &[SyncPlaylist],
    remote: &[SyncPlaylist],
    previous_order: Option<&[String]>,
) -> Vec<SyncPlaylist> {
    let local_active = active(local, merged);
    let remote_active = active(remote, merged);
    let (first, second) = if local_leads(
        &movable(&local_active),
        &movable(&remote_active),
        previous_order,
    ) {
        (local_active, remote_active)
    } else {
        (remote_active, local_active)
    };
    let mut seen = HashSet::new();
    // 已删歌单统一排在最后，按编号的文字排序；BTreeMap 的键本来就是这个顺序
    ids(&first)
        .into_iter()
        .chain(ids(&second))
        .chain(merged.keys().map(String::as_str))
        .filter(|id| seen.insert(*id))
        .filter_map(|id| merged.get(id).cloned())
        .collect()
}

/// 用户看得见、也拖得动的先后。系统歌单的位置由各端自己固定，已删歌单没有位置，
/// 比较它们的先后会让几台设备轮流上传
pub(super) fn visible_order(playlists: &[SyncPlaylist]) -> Vec<&str> {
    let active: Vec<&SyncPlaylist> = playlists
        .iter()
        .filter(|playlist| !playlist.is_deleted)
        .collect();
    ids(&movable(&active))
}

fn local_leads(
    local: &[&SyncPlaylist],
    remote: &[&SyncPlaylist],
    previous_order: Option<&[String]>,
) -> bool {
    let remote_ids: HashSet<&str> = ids(remote).into_iter().collect();
    let shared: HashSet<&str> = ids(local)
        .into_iter()
        .filter(|id| remote_ids.contains(id))
        .collect();
    let local_shared = only(&shared, local);
    let remote_shared = only(&shared, remote);
    // 完全没有共有歌单时是第一次合到一起，本机的排在前面
    let (Some(local_moved_at), Some(remote_moved_at)) =
        (moved_at(&local_shared), moved_at(&remote_shared))
    else {
        return true;
    };
    let local_order = ids(&local_shared);
    let remote_order = ids(&remote_shared);
    let local_has_more = local.len() > shared.len();
    let remote_has_more = remote.len() > shared.len();
    // 先后一致、只有一边多出歌单时跟着多的一边，新歌单才会留在创建时的位置
    if local_order == remote_order && local_has_more != remote_has_more {
        return local_has_more;
    }
    if local_moved_at != remote_moved_at {
        return local_moved_at > remote_moved_at;
    }
    // 同时开着两个同步目标时，本机顺序可能刚被另一个目标改过。两个目标要靠固定的规则选出同一份，
    // 只往一个方向改，才不会来回换；没有这种情况就跟随远端，也不会和旧版本互相纠正
    moved_by_another_target(&local_order, previous_order)
        && comes_first(&local_order, &remote_order)
}

/// 拖动会把所有歌单的修改时间一起更新，单独改一个歌单只动它自己，
/// 所以最早的那个时间不会早于最后一次拖动
fn moved_at(playlists: &[&SyncPlaylist]) -> Option<i64> {
    playlists.iter().map(|playlist| playlist.modified_at).min()
}

/// 本机的先后和这个目标上次同步后留下的不一样；没有记录时不算
fn moved_by_another_target(local_order: &[&str], previous_order: Option<&[String]>) -> bool {
    let Some(previous) = previous_order else {
        return false;
    };
    let previous: Vec<&str> = previous.iter().map(String::as_str).collect();
    let before = previous.iter().filter(|id| local_order.contains(id));
    let now = local_order.iter().filter(|id| previous.contains(id));
    !before.eq(now)
}

fn comes_first(left: &[&str], right: &[&str]) -> bool {
    left.iter()
        .zip(right)
        .find(|(left, right)| left != right)
        .is_some_and(|(left, right)| left < right)
}

fn ids<'a>(playlists: &[&'a SyncPlaylist]) -> Vec<&'a str> {
    playlists
        .iter()
        .map(|playlist| playlist.id.as_str())
        .collect()
}

fn only<'a>(ids: &HashSet<&str>, playlists: &[&'a SyncPlaylist]) -> Vec<&'a SyncPlaylist> {
    playlists
        .iter()
        .copied()
        .filter(|playlist| ids.contains(playlist.id.as_str()))
        .collect()
}

/// 删除记录没有显示位置，歌单被另一端留下时，位置只能来自还留着它的那一端
fn active<'a>(
    playlists: &'a [SyncPlaylist],
    merged: &BTreeMap<String, SyncPlaylist>,
) -> Vec<&'a SyncPlaylist> {
    playlists
        .iter()
        .filter(|playlist| !playlist.is_deleted)
        .filter(|playlist| {
            merged
                .get(&playlist.id)
                .is_some_and(|merged| !merged.is_deleted)
        })
        .collect()
}

/// 系统歌单的位置由各端自己固定，不是用户拖出来的
fn movable<'a>(playlists: &[&'a SyncPlaylist]) -> Vec<&'a SyncPlaylist> {
    playlists
        .iter()
        .copied()
        .filter(|playlist| {
            let id = playlist.id.parse::<i64>();
            !id.is_ok_and(|id| is_system_playlist(id, &playlist.name))
        })
        .collect()
}

#[cfg(test)]
mod tests;
