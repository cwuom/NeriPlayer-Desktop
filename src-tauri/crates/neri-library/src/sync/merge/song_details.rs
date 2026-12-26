//! 自定义歌名、歌手、封面和歌词偏移听哪一边的，规则与 Android SyncSongDetails 相同，要改就两端一起改
//!
//! 拖动歌单会刷新全部歌单的修改时间，看歌单时间选，会把另一台设备刚改的歌名换回去。
//! 所以每个同步目标都记着改过信息的歌上次同步后是什么样子，和它不一样的那一边才是真的改过

use super::*;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;

/// 歌曲的指纹 -> 这首歌的信息先后是什么样子，最后一个是现在的；没改过信息的歌不在里面
pub(super) type SongDetails = BTreeMap<String, Vec<String>>;

/// 现在的样子，加上换成它之前的 4 个
const VERSION_LIMIT: usize = 5;
/// 和任何指纹都不相等，两边都会算作改过
const UNKNOWN: &str = "?";

/// 先让两边的歌曲信息一致，后面不管歌单听哪边、歌曲用哪一份，结果都相同。
/// 没有记录（更新后第一次同步）或本来就一样时返回 None，仍按原来的规则合并。
/// `publishing` 是上传过、还不知道远端有没有收到的样子
pub(super) fn agree_on_details(
    local: &SyncPlaylist,
    remote: &SyncPlaylist,
    recorded: Option<&SongDetails>,
    publishing: Option<&SongDetails>,
) -> Option<(SyncPlaylist, SyncPlaylist)> {
    let recorded = recorded?;
    let others = first_copies(&remote.songs);
    let later = local.modified_at.cmp(&remote.modified_at);
    let mut from_local = HashMap::new();
    let mut from_remote = HashMap::new();
    for (key, own) in first_copies(&local.songs) {
        let Some(&other) = others.get(&key).filter(|other| disputed(own, other)) else {
            continue;
        };
        let theirs = fingerprint(other);
        let versions = recorded.get(&key).map_or(&[][..], Vec::as_slice);
        let order = details_key(own).cmp(&details_key(other));
        // 远端正是本机上传过的样子：那次其实成功了，本机和它不同就是后来又改过，听本机的。
        // 这里不看歌单时间，别的设备收到以后只要拖动过歌单，时间就会更晚
        let sent = publishing.and_then(|publishing| publishing.get(&key));
        let received = sent.is_some_and(|sent| sent.contains(&theirs));
        if !received && takes_remote(&fingerprint(own), &theirs, versions, later, order) {
            from_remote.insert(key, other);
        } else {
            from_local.insert(key, own);
        }
    }
    if from_local.is_empty() && from_remote.is_empty() {
        return None;
    }
    Some((
        with_details(local, &from_remote),
        with_details(remote, &from_local),
    ))
}

/// 旧版写出的歌曲没有这些字段，空着不等于去掉，留给补全旧字段的规则
fn disputed(own: &SyncSong, other: &SyncSong) -> bool {
    let current = |song: &SyncSong| song.sync_metadata_version >= CURRENT_SYNC_METADATA_VERSION;
    current(own) && current(other) && fingerprint(own) != fingerprint(other)
}

/// 只有一边改过就听那一边；两边都改过时歌单时间较晚的赢，时间相同就按固定的次序 `order` 选，各设备才会选出同一个。
/// 旧版在时间相同时也按这个次序选，和它混用才不会来回上传
fn takes_remote(
    own: &str,
    other: &str,
    versions: &[String],
    later: Ordering,
    order: Ordering,
) -> bool {
    let (current, earlier) = versions
        .split_last()
        .map_or(("", versions), |(current, earlier)| {
            (current.as_str(), earlier)
        });
    if own == current {
        return true;
    }
    // 这个目标现在的样子和本机的样子都轮到过，两边时间又相同：本机没有新的改动，
    // 只是同时开着的两个同步目标在互相覆盖，不能再听本机的
    let seen = |version: &str| earlier.iter().any(|known| known == version);
    let alternates = later == Ordering::Equal && seen(current) && seen(own);
    if other == current && !alternates {
        return false;
    }
    later.then(order) == Ordering::Less
}

/// 同步后记下每首歌的信息；`previous` 是这个目标上一次的记录
pub(super) fn record_details(songs: &[SyncSong], previous: Option<&SongDetails>) -> SongDetails {
    let mut details = SongDetails::new();
    for (key, song) in first_copies(songs) {
        let version = fingerprint(song);
        let versions = previous.and_then(|details| details.get(&key));
        if versions.is_some() || !version.is_empty() {
            details.insert(key, followed_by(versions, &version));
        }
    }
    details
}

/// 上传已经生效、本机却没有写回时，两边一样的歌曲信息先记下。
/// 以前没有记录时，不一样的只能记成不清楚，下次仍看歌单时间
pub(super) fn confirm_details(
    recorded: Option<&SongDetails>,
    local: &[SyncSong],
    published: &[SyncSong],
) -> SongDetails {
    let mut details = recorded.cloned().unwrap_or_default();
    for (key, shared) in shared_versions(&details, local, published) {
        let current = match &shared {
            Some(version) => version,
            None if recorded.is_none() => UNKNOWN,
            None => continue,
        };
        let versions = followed_by(details.get(&key), current);
        details.insert(key, versions);
    }
    details
}

/// 上传前把和上次同步后不一样的歌曲信息记进 `publishing`，返回有没有新记下的
pub(super) fn note_details(
    recorded: Option<&SongDetails>,
    publishing: &mut SongDetails,
    local: &[SyncSong],
    published: &[SyncSong],
) -> bool {
    let Some(recorded) = recorded else {
        return false;
    };
    let mut noted = false;
    for (key, shared) in shared_versions(recorded, local, published) {
        let synced = recorded.get(&key).and_then(|versions| versions.last());
        let Some(version) = shared.filter(|version| version != synced.map_or("", String::as_str))
        else {
            continue;
        };
        let versions = followed_by(publishing.get(&key), &version);
        noted |= publishing.get(&key) != Some(&versions);
        publishing.insert(key, versions);
    }
    noted
}

/// 每首改过信息的歌在本机和要上传的两份里是不是同一个样子；
/// 不一样时为 None，要上传的来自远端，本机还没有写回
fn shared_versions(
    recorded: &SongDetails,
    local: &[SyncSong],
    published: &[SyncSong],
) -> BTreeMap<String, Option<String>> {
    let own = record_details(local, None);
    let sent = record_details(published, None);
    let keys = recorded.keys().chain(own.keys()).chain(sent.keys());
    keys.map(|key| {
        let versions = own.get(key);
        let version = versions.map_or_else(String::new, |versions| versions[0].clone());
        (key.clone(), (versions == sent.get(key)).then_some(version))
    })
    .collect()
}

fn followed_by(versions: Option<&Vec<String>>, version: &str) -> Vec<String> {
    let mut versions = versions.cloned().unwrap_or_default();
    if versions.last().is_none_or(|current| current != version) {
        versions.push(version.into());
    }
    let excess = versions.len().saturating_sub(VERSION_LIMIT);
    versions.split_off(excess)
}

/// 同一首歌有两份时以第一份为准，与合并时去重、写回本机一致
fn first_copies(songs: &[SyncSong]) -> HashMap<String, &SyncSong> {
    let mut found = HashMap::with_capacity(songs.len());
    for song in songs {
        found.entry(song_key(song)).or_insert(song);
    }
    found
}

fn with_details(playlist: &SyncPlaylist, sources: &HashMap<String, &SyncSong>) -> SyncPlaylist {
    let mut playlist = playlist.clone();
    if sources.is_empty() {
        return playlist;
    }
    for song in &mut playlist.songs {
        if let Some(source) = sources.get(&song_key(song)) {
            song.custom_name.clone_from(&source.custom_name);
            song.custom_artist.clone_from(&source.custom_artist);
            song.custom_cover_url.clone_from(&source.custom_cover_url);
            song.original_name.clone_from(&source.original_name);
            song.original_artist.clone_from(&source.original_artist);
            song.original_cover_url
                .clone_from(&source.original_cover_url);
            song.user_lyric_offset_ms = source.user_lyric_offset_ms;
        }
    }
    playlist
}

fn song_key(song: &SyncSong) -> String {
    short_digest(&song.identity().stable_key())
}

/// 只看用户自己能改的几项，都没改过时为空；算法与 Android 相同
fn fingerprint(song: &SyncSong) -> String {
    let text = |value: &Option<String>| {
        value
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_default()
    };
    let name = text(&song.custom_name);
    let artist = text(&song.custom_artist);
    let cover = shareable_cover(song);
    let offset = song.user_lyric_offset_ms;
    if offset == 0
        && [name.as_str(), &artist, cover]
            .iter()
            .all(|value| value.is_empty())
    {
        return String::new();
    }
    short_digest(&format!("{name}\0{artist}\0{cover}\0{offset}"))
}

/// 这几项的先后与 [`canonical_payload_key`] 相同：旧版比较整首歌，别的都一样时才会和它选出同一个
fn details_key(song: &SyncSong) -> Vec<u16> {
    let text = |value: &Option<String>| value.clone().unwrap_or_default();
    canonical_key(&[
        song.user_lyric_offset_ms.to_string(),
        shareable_cover(song).to_string(),
        text(&song.custom_name),
        text(&song.custom_artist),
    ])
}

/// 只在本机有效的封面不会上传，云端没有它不算改动
fn shareable_cover(song: &SyncSong) -> &str {
    let cover = song.custom_cover_url.as_deref();
    cover
        .filter(|url| is_shareable_cover_url(url))
        .unwrap_or_default()
}

fn short_digest(text: &str) -> String {
    hex::encode(&Sha256::digest(text)[..6])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 与 Android SyncSongDetailsTest 用同一组数据：两端算出的指纹不一样，时间相同时就会各选各的
    #[test]
    fn fingerprints_match_android() {
        let song = SyncSong {
            custom_name: Some("晴天".into()),
            custom_artist: Some(" ".into()),
            custom_cover_url: Some("https://example.com/cover.jpg".into()),
            user_lyric_offset_ms: -500,
            ..Default::default()
        };
        assert_eq!(fingerprint(&song), "15a3279c9a1a");
        let offset_only = SyncSong {
            user_lyric_offset_ms: 250,
            ..Default::default()
        };
        assert_eq!(fingerprint(&offset_only), "921267d826fc");
        assert_eq!(fingerprint(&SyncSong::default()), "");
    }

    /// 与 Android SyncSongDetailsTest 用同一张表
    #[test]
    fn the_side_that_changed_wins() {
        let cases: [(&str, &str, &[&str], Ordering, bool); 10] = [
            // 只有远端改过、只有本机改过，都不看时间
            ("", "b", &[], Ordering::Greater, true),
            ("a", "b", &["a"], Ordering::Greater, true),
            ("a", "", &[], Ordering::Less, false),
            ("b", "a", &["a"], Ordering::Less, false),
            // 两边都改过：先看时间，再按固定的次序
            ("b", "c", &["a"], Ordering::Less, true),
            ("b", "c", &["a"], Ordering::Greater, false),
            ("b", "c", &["a"], Ordering::Equal, true),
            ("c", "b", &["a"], Ordering::Equal, false),
            // 两个样子都轮到过又没有新的改动：按固定的次序，不听本机的
            ("a", "b", &["b", "a", "b"], Ordering::Equal, true),
            ("a", "b", &["b", "a", "b"], Ordering::Greater, false),
        ];
        for (own, other, versions, later, remote) in cases {
            let versions: Vec<String> = versions.iter().map(ToString::to_string).collect();
            assert_eq!(
                takes_remote(own, other, &versions, later, own.cmp(other)),
                remote,
                "{own} {other} {versions:?} {later:?}"
            );
        }
    }

    fn titled(title: &str) -> SyncSong {
        SyncSong {
            id: "1".into(),
            custom_name: Some(title.into()),
            sync_metadata_version: CURRENT_SYNC_METADATA_VERSION,
            ..Default::default()
        }
    }

    /// 旧版按整首歌裁决，只有这几项不同时必须和它选出同一个，否则会和旧版来回上传
    #[test]
    fn a_tie_is_decided_like_in_older_versions() {
        let songs = [
            titled(""),
            titled("new"),
            titled("longer title"),
            SyncSong {
                custom_artist: Some("singer".into()),
                ..titled("")
            },
            SyncSong {
                custom_cover_url: Some("https://example.com/a.jpg".into()),
                ..titled("old")
            },
            SyncSong {
                user_lyric_offset_ms: -5,
                ..titled("")
            },
            SyncSong {
                user_lyric_offset_ms: 20,
                ..titled("")
            },
        ];
        for left in &songs {
            for right in &songs {
                assert_eq!(
                    details_key(left).cmp(&details_key(right)),
                    canonical_payload_key(left).cmp(&canonical_payload_key(right)),
                    "{left:?} {right:?}"
                );
            }
        }
    }

    /// 只去重不合并的新歌单里，同一首歌的两份可能不一样，本机留下的是第一份
    #[test]
    fn the_first_copy_of_a_song_counts() {
        let copies = [titled(""), titled("edited")];
        assert!(record_details(&copies, None).is_empty());
        let known = record_details(&copies[1..], None);
        let recorded = record_details(&copies, Some(&known));
        assert_eq!(recorded.values().next().unwrap().last().unwrap(), "");
    }

    /// 远端是本机上传过的样子时听本机的，歌单时间一样、两个样子又都轮到过也不例外；与 Android 用同一组情形
    #[test]
    fn a_value_that_was_sent_never_beats_a_later_edit() {
        let playlist = |title: &str, modified_at| SyncPlaylist {
            id: "1".into(),
            name: "playlist".into(),
            songs: vec![titled(title)],
            created_at: 1,
            modified_at,
            is_deleted: false,
            song_order_version: 0,
        };
        let mut known = SongDetails::new();
        for title in ["title", "", "title", ""] {
            known = record_details(&[titled(title)], Some(&known));
        }
        let mut sent = SongDetails::new();
        let uploaded = [titled("title")];
        note_details(Some(&known), &mut sent, &uploaded, &uploaded);
        for own in ["", "zzz"] {
            for remote_time in [200, 300, 400] {
                let (own, other) = (playlist(own, 300), playlist("title", remote_time));
                let agreed = agree_on_details(&own, &other, Some(&known), Some(&sent));
                let (_, remote) = agreed.unwrap();
                assert_eq!(remote.songs[0].custom_name, own.songs[0].custom_name);
            }
        }
    }

    /// 与 Android SyncSongDetailsTest 用同一组情形
    #[test]
    fn only_new_values_are_noted_before_an_upload() {
        let other = |title: &str| SyncSong {
            id: "2".into(),
            ..titled(title)
        };
        let known = record_details(&[titled("before")], None);
        let key = known.keys().next().unwrap();
        let mut noted = SongDetails::new();
        assert!(note_details(
            Some(&known),
            &mut noted,
            &[titled("sent"), other("pending")],
            &[titled("sent"), other("elsewhere")],
        ));
        let sent = fingerprint(&titled("sent"));
        assert_eq!(noted, BTreeMap::from([(key.clone(), vec![sent.clone()])]));
        // 再试一次还是同一个歌名，或者改回了上次同步后的样子，记下的都不变
        for title in ["sent", "before"] {
            let again = [titled(title)];
            assert!(!note_details(Some(&known), &mut noted, &again, &again));
        }
        let cleared = [titled("")];
        assert!(note_details(Some(&known), &mut noted, &cleared, &cleared));
        assert_eq!(noted[key], [sent, String::new()]);
        assert!(!note_details(None, &mut noted, &cleared, &cleared));
    }

    #[test]
    fn only_a_few_earlier_versions_are_kept() {
        let mut versions = Vec::new();
        for version in ["a", "b", "b", "c", "d", "e", "f"] {
            versions = followed_by(Some(&versions), version);
        }
        assert_eq!(versions, ["b", "c", "d", "e", "f"]);
    }
}
