//! 每个同步目标上次同步后，各歌单的名字和歌曲是什么样子，规则与 Android SyncPlaylistBaseline 相同
//!
//! 拖动歌单会刷新全部歌单的修改时间，歌单时间较晚不等于名字或歌曲改过。
//! 和这份记录不一样的那一边才是真的改过

use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// 两边都改了名、等用户处理的歌单，以及它在远端的名字
pub(in crate::sync) type PendingRenames = BTreeMap<String, String>;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistRecord {
    name: String,
    /// 等用户处理的改名里远端的那个；两边同名时为 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote_name: Option<String>,
    /// 歌曲、先后和加入时间的指纹；上传后本机还没写回过时为 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    members: Option<String>,
    /// 正要上传的名字，还不知道远端有没有收到
    #[serde(default, skip_serializing_if = "Option::is_none")]
    publishing: Option<String>,
    /// 换成现在这样之前的几个名字和歌曲指纹，最近的在最后，写成“换掉时歌单的修改时间:内容”
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    earlier_names: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    earlier_members: Vec<String>,
    /// 改过信息的歌是什么样子；还没为这个歌单记过时为 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    details: Option<SongDetails>,
    /// 正要上传的歌曲信息，还不知道远端有没有收到；连着几次没等到结果时都留着
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    publishing_details: SongDetails,
}

/// 循环里有几个不同的版本，就要记住几个才认得出来；几台设备同时改同一个歌单很少超过这个数
const EARLIER_LIMIT: usize = 4;

impl PlaylistRecord {
    fn named(name: &str, remote_name: Option<&String>) -> Self {
        Self {
            name: name.into(),
            remote_name: remote_name.cloned(),
            ..Default::default()
        }
    }

    /// 上次同步后远端的名字
    fn target(&self) -> &str {
        self.remote_name.as_ref().unwrap_or(&self.name)
    }

    /// 上次同步后本机和远端的名字。上传没等到结果，远端却已经是那个名字，本机之后又改过，说明远端收到过；
    /// 远端改得更晚，就可能是别的设备自己改成了同一个名字
    fn synced_names(&self, local: &SyncPlaylist, remote: &SyncPlaylist) -> [&str; 2] {
        let received = self
            .publishing
            .as_deref()
            .filter(|name| *name == remote.name && local.modified_at > remote.modified_at);
        received.map_or([&self.name, self.target()], |name| [name; 2])
    }

    fn rename(&mut self, name: &str, remote_name: Option<&String>, modified_at: i64) {
        self.publishing = None;
        let earlier = self.target().to_string();
        self.name = name.into();
        self.remote_name = remote_name.cloned();
        if self.target() != earlier {
            remember(&mut self.earlier_names, &earlier, modified_at);
        }
    }

    fn replace_members(&mut self, members: String, modified_at: i64) {
        if self.members.as_ref() != Some(&members) {
            if let Some(earlier) = self.members.replace(members) {
                remember(&mut self.earlier_members, &earlier, modified_at);
            }
        }
    }
}

fn remember(earlier: &mut Vec<String>, value: &str, modified_at: i64) {
    if earlier.len() == EARLIER_LIMIT {
        earlier.remove(0);
    }
    earlier.push(replaced_at(value, modified_at));
}

/// 拖动歌单会抬高两端时间，不带上时间的话，很早以前的交替会否决用户这次改回旧名
fn replaced_at(value: &str, modified_at: i64) -> String {
    format!("{modified_at}:{value}")
}

/// 本机和远端各自有没有改过
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Changed {
    pub local: bool,
    pub remote: bool,
}

impl Changed {
    /// 没有记录可比时只能看歌单时间
    pub(super) fn since(last_sync_time: i64, local: &SyncPlaylist, remote: &SyncPlaylist) -> Self {
        Self {
            local: local.modified_at > last_sync_time,
            remote: remote.modified_at > last_sync_time,
        }
    }
}

impl SyncBase {
    pub(super) fn name_changes(
        &self,
        local: &SyncPlaylist,
        remote: &SyncPlaylist,
    ) -> Option<Changed> {
        let [own, other] = self.records.get(&local.id)?.synced_names(local, remote);
        Some(Changed {
            local: local.name != own,
            remote: remote.name != other,
        })
    }

    pub(super) fn member_changes(
        &self,
        local: &SyncPlaylist,
        remote: &SyncPlaylist,
    ) -> Option<Changed> {
        let members = self.records.get(&local.id)?.members.as_ref()?;
        Some(Changed {
            local: member_fingerprint(&local.songs) != *members,
            remote: member_fingerprint(&remote.songs) != *members,
        })
    }

    pub(super) fn song_details(&self, playlist_id: &str) -> Option<&SongDetails> {
        self.records.get(playlist_id)?.details.as_ref()
    }

    pub(super) fn song_details_sent(&self, playlist_id: &str) -> Option<&SongDetails> {
        Some(&self.records.get(playlist_id)?.publishing_details)
    }

    /// 同时开着两个同步目标时，本机的改动可能只是刚从另一个目标收到的。几台设备带着不同的改动时，
    /// 会沿着两个目标互相覆盖，每轮都上传。这个目标现在的样子和本机的样子都已经轮到过一次，
    /// 并且两次替换都发生在当前这个修改时间下，说明没有新的改动，这时不能再听本机的，要按固定的规则选
    pub(super) fn names_alternate(&self, local: &SyncPlaylist, remote: &SyncPlaylist) -> bool {
        self.records.get(&local.id).is_some_and(|record| {
            alternate(
                &record.earlier_names,
                [record.target(), &local.name],
                local,
                remote,
            )
        })
    }

    /// 和 [`Self::names_alternate`] 相同，看的是歌单里的歌和先后。返回的两份在每台设备上都是同样的先后：
    /// 加入时间相同的歌按谁先出现排，各自把本机的放前面就永远合不到一起
    pub(super) fn alternating_members<'a>(
        &self,
        local: &'a SyncPlaylist,
        remote: &'a SyncPlaylist,
    ) -> Option<[&'a SyncPlaylist; 2]> {
        let record = self.records.get(&local.id)?;
        let here = member_fingerprint(&local.songs);
        let versions = [record.members.as_deref()?, &here];
        alternate(&record.earlier_members, versions, local, remote).then(|| {
            let mut settled = [local, remote];
            settled.sort_by_cached_key(|playlist| shared_member_fingerprint(&playlist.songs));
            settled
        })
    }
}

fn alternate(
    earlier: &[String],
    versions: [&str; 2],
    local: &SyncPlaylist,
    remote: &SyncPlaylist,
) -> bool {
    local.modified_at == remote.modified_at
        && versions
            .iter()
            .all(|version| earlier.contains(&replaced_at(version, local.modified_at)))
}

pub(in crate::sync) fn record_playlists(
    playlists: &[SyncPlaylist],
    pending: &PendingRenames,
    mut previous: BTreeMap<String, PlaylistRecord>,
) -> BTreeMap<String, PlaylistRecord> {
    playlists
        .iter()
        .filter(|playlist| !playlist.is_deleted)
        .map(|playlist| {
            let remote_name = pending.get(&playlist.id);
            let mut record = previous
                .remove(&playlist.id)
                .unwrap_or_else(|| PlaylistRecord::named(&playlist.name, remote_name));
            record.rename(&playlist.name, remote_name, playlist.modified_at);
            record.replace_members(member_fingerprint(&playlist.songs), playlist.modified_at);
            record.details = Some(record_details(&playlist.songs, record.details.as_ref()));
            record.publishing_details.clear();
            (playlist.id.clone(), record)
        })
        .collect()
}

/// 上传前先记下要发布的名字和歌曲信息，返回有没有新记下的。请求可能已经生效、本机却没等到结果，
/// 这时用户再改回去，不能当成本机没改过
pub(in crate::sync) fn note_publishing(
    records: &mut BTreeMap<String, PlaylistRecord>,
    local: &[SyncPlaylist],
    published: &[SyncPlaylist],
    pending: &PendingRenames,
) -> bool {
    let mut noted = false;
    for (local, published) in shared_playlists(local, published) {
        let Some(record) = records.get_mut(&local.id) else {
            continue;
        };
        let shares_name = local.name == published.name && !pending.contains_key(&local.id);
        if shares_name && record.name != published.name {
            record.publishing = Some(published.name.clone());
            noted = true;
        }
        noted |= note_details(
            record.details.as_ref(),
            &mut record.publishing_details,
            &local.songs,
            &published.songs,
        );
    }
    noted
}

/// 上传已经生效，本机却可能没有写回（后续步骤出错，或者刚好又有改动）：两边已经一致的名字和歌曲信息先记下，
/// 否则随后再改，下次会被当成两边都改过。歌曲的增减和先后要等写回本机才算数
pub(in crate::sync) fn confirm_published(
    records: &mut BTreeMap<String, PlaylistRecord>,
    local: &[SyncPlaylist],
    published: &[SyncPlaylist],
    pending: &PendingRenames,
) {
    for (local, published) in shared_playlists(local, published) {
        // 名字来自远端时本机还没写回，仍记本机的，下次才看得出是远端改过
        let remote_name = pending.get(&local.id);
        let record = records
            .entry(local.id.clone())
            .or_insert_with(|| PlaylistRecord::named(&local.name, remote_name));
        if local.name == published.name && remote_name.is_none() {
            record.rename(&published.name, None, published.modified_at);
        }
        let details = confirm_details(record.details.as_ref(), &local.songs, &published.songs);
        record.details = Some(details);
        record.publishing_details.clear();
    }
}

/// 两份里都有的歌单
pub(super) fn shared_playlists<'a>(
    local: &'a [SyncPlaylist],
    published: &'a [SyncPlaylist],
) -> impl Iterator<Item = (&'a SyncPlaylist, &'a SyncPlaylist)> {
    let own: HashMap<&str, &SyncPlaylist> = active_playlists(local).collect();
    active_playlists(published).filter_map(move |(id, published)| Some((*own.get(id)?, published)))
}

fn active_playlists(playlists: &[SyncPlaylist]) -> impl Iterator<Item = (&str, &SyncPlaylist)> {
    playlists
        .iter()
        .filter(|playlist| !playlist.is_deleted)
        .map(|playlist| (playlist.id.as_str(), playlist))
}

fn member_fingerprint(songs: &[SyncSong]) -> String {
    fingerprint(songs, |song| {
        let key = song.identity().stable_key();
        format!("{}:{key}{}:", key.len(), song.added_at)
    })
}

/// 与 Android SyncPlaylistBaseline.members 逐字节相同，手机和电脑才会选出同一个先后。
/// 记录里存的仍是 [`member_fingerprint`]，换掉的话更新后的第一次同步会把每个歌单都当成两边改过
fn shared_member_fingerprint(songs: &[SyncSong]) -> String {
    fingerprint(songs, |song| {
        let fields = [
            Some(song.album.as_str()),
            song.channel_id.as_deref(),
            song.audio_id.as_deref(),
            Some(song.media_uri.as_str()),
        ]
        .map(|field| {
            let text = field.unwrap_or_default();
            format!("{}:{text}", text.encode_utf16().count())
        });
        format!("{}:{}:{}", song.id, song.added_at, fields.concat())
    })
}

fn fingerprint(songs: &[SyncSong], describe: impl Fn(&SyncSong) -> String) -> String {
    // 先后由加入时间决定，写回本机时会按它重排
    let mut songs: Vec<&SyncSong> = songs.iter().collect();
    songs.sort_by_key(|song| std::cmp::Reverse(song.added_at));
    let mut digest = Sha256::new();
    for song in songs {
        digest.update(describe(song));
    }
    hex::encode(digest.finalize())
}

#[cfg(test)]
mod tests;
