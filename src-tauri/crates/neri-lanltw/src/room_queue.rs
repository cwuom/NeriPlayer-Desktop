use std::collections::{HashMap, HashSet, VecDeque};

use rand::seq::SliceRandom;

use crate::artwork::lan_shared_cover_url;
use crate::codec::{encode, valid_entry_id, valid_queue_request_id};
use crate::model::{
    base36, kotlin_len, LanMessage, LanQueueEdit, LanQueueEntry, LanQueueState, LanTrack,
};
use crate::policy::LanRoomPolicy;
use crate::queue_transfer::{MAX_BYTES, MAX_ENTRIES};

#[derive(Debug, Default, PartialEq)]
pub struct LanQueueChange {
    pub state: Option<LanQueueState>,
    pub error: Option<&'static str>,
    pub play: bool,
    pub current_changed: bool,
    pub pause: bool,
    pub source_issue: Option<String>,
}

#[derive(Default)]
pub struct LanRoomQueue {
    state: Option<LanQueueState>,
    next_id: i64,
    shuffle_restore: Option<Vec<String>>,
}

impl LanRoomQueue {
    pub fn state(&self) -> Option<&LanQueueState> {
        self.state.as_ref()
    }

    pub fn edit(&mut self, edit: &LanQueueEdit, host: bool, allowed: bool) -> LanQueueChange {
        let empty = empty_queue();
        let before = self.state.as_ref().unwrap_or(&empty);
        if let Some(error) = admission_error(edit, host, allowed, before) {
            return rejected(error);
        }
        if let Some(source_issue) = source_issue(&edit.tracks, host, before) {
            return LanQueueChange {
                error: Some("SOURCE"),
                source_issue: Some(source_issue),
                ..LanQueueChange::default()
            };
        }

        let kind = edit.r#type.as_str();
        let tracks = edit.tracks.iter().map(clean_track).collect();
        let pause = kind == "STEP" && step_target(edit, before).is_none();
        let play = matches!(kind, "REPLACE" | "REPLACE_CURRENT" | "SELECT")
            || (kind == "STEP" && !pause)
            || (kind == "INSERT" && before.entries.is_empty());
        let old_current = before.current_id.clone();
        let revision = before.revision.wrapping_add(1);
        let restore = self.shuffle_restore.clone();
        let Some(mut committed) = self.mutate(edit, tracks, before.clone()) else {
            let error = if matches!(kind, "SELECT" | "MOVE" | "REORDER") {
                "STALE"
            } else {
                "INVALID"
            };
            return rejected(error);
        };
        committed.revision = revision;
        // 只换当前曲目的操作不再预留余量；其它修改要为之后的切歌留出空间
        let reserve = !matches!(kind, "SELECT" | "STEP");
        if !fits_snapshot(&committed, reserve) {
            self.shuffle_restore = restore;
            return rejected("QUEUE_LIMIT");
        }

        let current_changed = old_current != committed.current_id;
        self.state = Some(committed.clone());
        LanQueueChange {
            state: Some(committed),
            current_changed,
            play,
            pause,
            ..LanQueueChange::default()
        }
    }

    pub fn select_track(&mut self, track: &LanTrack, allow_append: bool) -> bool {
        let empty = empty_queue();
        let before = self.state.as_ref().unwrap_or(&empty);
        if matching_current(before, track).is_some() {
            return true;
        }

        let existing = find_track(before, &track.stable_key);
        if existing.is_none() && (!allow_append || before.entries.len() >= MAX_ENTRIES) {
            return false;
        }
        let previous_id = self.next_id;
        let mut committed = before.clone();
        let reserve = existing.is_none();
        let selected = if let Some(existing) = existing {
            existing.id.clone()
        } else {
            // 追加进共享队列的条目同样不能带本机路径和直链
            let entry = self.entry(clean_track(track));
            let id = entry.id.clone();
            committed.entries.push(entry);
            id
        };
        committed.current_id = Some(selected);
        committed.revision = committed.revision.wrapping_add(1);
        if !fits_snapshot(&committed, reserve) {
            self.next_id = previous_id;
            return false;
        }
        self.state = Some(committed);
        true
    }

    pub fn next_after_end(&self) -> Option<&LanQueueEntry> {
        let queue = self.state.as_ref()?;
        let index = current_index(queue)?;
        if queue.repeat_mode == 1 {
            return queue.entries.get(index);
        }
        queue
            .entries
            .get(index + 1)
            .or_else(|| wrapped_entry(queue, false, false))
    }

    pub fn current_entry(&self) -> Option<&LanQueueEntry> {
        let queue = self.state.as_ref()?;
        find_entry(queue, queue.current_id.as_deref())
    }

    fn mutate(
        &mut self,
        edit: &LanQueueEdit,
        tracks: Vec<LanTrack>,
        before: LanQueueState,
    ) -> Option<LanQueueState> {
        match edit.r#type.as_str() {
            "INITIAL" | "REPLACE" => self.replacement(edit, tracks, before),
            "SELECT" => select(edit, before),
            "STEP" => step(edit, before),
            "REPLACE_CURRENT" => self.replace_current(tracks, before),
            "INSERT" => self.insert(edit, tracks, before),
            "MOVE" => move_entry(edit, before),
            "REMOVE" => Some(remove(edit, before)),
            "REORDER" => reorder(edit, before),
            "MODE" => Some(self.mode(edit, before)),
            _ => None,
        }
    }

    fn replacement(
        &mut self,
        edit: &LanQueueEdit,
        tracks: Vec<LanTrack>,
        mut before: LanQueueState,
    ) -> Option<LanQueueState> {
        if edit.r#type == "INITIAL" && self.state.is_some() {
            return None;
        }
        let index = edit
            .current_index
            .unwrap_or(if tracks.is_empty() { -1 } else { 0 });
        let selected = if tracks.is_empty() && index == -1 {
            None
        } else {
            let index = usize::try_from(index).ok()?;
            tracks.get(index)?;
            Some(index)
        };

        let mut available = HashMap::<_, VecDeque<_>>::new();
        for entry in before.entries.drain(..) {
            available
                .entry(entry.track.stable_key)
                .or_default()
                .push_back(entry.id);
        }
        before.entries = tracks
            .into_iter()
            .map(|track| {
                let reused_id = available
                    .get_mut(&track.stable_key)
                    .and_then(VecDeque::pop_front);
                match reused_id {
                    Some(id) => LanQueueEntry { id, track },
                    None => self.entry(track),
                }
            })
            .collect();
        before.current_id = selected.map(|index| before.entries[index].id.clone());
        before.repeat_mode = edit.repeat_mode.unwrap_or(before.repeat_mode);
        before.shuffle_enabled = edit.shuffle_enabled.unwrap_or(before.shuffle_enabled);
        self.shuffle_restore = None;
        if edit.r#type == "REPLACE" && before.shuffle_enabled && before.current_id.is_some() {
            self.shuffle_entries(&mut before);
        }
        Some(before)
    }

    fn replace_current(
        &mut self,
        tracks: Vec<LanTrack>,
        mut before: LanQueueState,
    ) -> Option<LanQueueState> {
        let [track] = <[_; 1]>::try_from(tracks).ok()?;
        let existing =
            matching_current(&before, &track).or_else(|| find_track(&before, &track.stable_key));
        let selected = match existing {
            Some(entry) => LanQueueEntry {
                id: entry.id.clone(),
                track,
            },
            None => self.entry(track),
        };
        let id = selected.id.clone();
        if before.entries.is_empty() {
            before.entries.push(selected);
        } else {
            let current = current_index(&before)?;
            let target = match entry_index(&before, Some(&id)) {
                Some(index) if index != current => {
                    before.entries.remove(index);
                    current - usize::from(index < current)
                }
                _ => current,
            };
            before.entries[target] = selected;
        }
        before.current_id = Some(id);
        Some(before)
    }

    fn insert(
        &mut self,
        edit: &LanQueueEdit,
        tracks: Vec<LanTrack>,
        mut before: LanQueueState,
    ) -> Option<LanQueueState> {
        let placement = edit.placement.as_deref();
        if !matches!(placement, Some("next" | "end")) {
            return None;
        }
        let track = match <[_; 1]>::try_from(tracks) {
            Ok([track]) => track,
            Err(tracks) => return self.insert_all(edit, tracks, before),
        };

        let existing = copy_to_move(&before, &track.stable_key);
        let added = if let Some(entry) = existing {
            if placement == Some("next") && before.current_id.as_ref() == Some(&entry.id) {
                return Some(before);
            }
            let id = entry.id.clone();
            before.entries.retain(|entry| entry.id != id);
            LanQueueEntry { id, track }
        } else if before.entries.len() < MAX_ENTRIES {
            self.entry(track)
        } else {
            return None;
        };

        let index = insertion_index(edit, &before);
        before.current_id.get_or_insert_with(|| added.id.clone());
        before.entries.insert(index, added);
        Some(before)
    }

    /// 一次插入很多首，先后与 `tracks` 一致。正在播放的歌留在原处，队列里已经有的挪到新位置，编号不变。
    /// 队列里原来就重复的歌只挪第一份，与一首一首插入的结果相同
    fn insert_all(
        &mut self,
        edit: &LanQueueEdit,
        tracks: Vec<LanTrack>,
        mut before: LanQueueState,
    ) -> Option<LanQueueState> {
        if tracks.is_empty() {
            return None;
        }
        let playing = find_entry(&before, before.current_id.as_deref())
            .map(|entry| entry.track.stable_key.clone());
        let mut wanted: Vec<LanTrack> = Vec::new();
        let mut places = HashMap::new();
        for track in tracks {
            if playing.as_ref() == Some(&track.stable_key) {
                continue;
            }
            match places.get(&track.stable_key) {
                Some(&place) => wanted[place] = track,
                None => {
                    places.insert(track.stable_key.clone(), wanted.len());
                    wanted.push(track);
                }
            }
        }

        let mut moved = HashMap::new();
        before.entries.retain(|entry| {
            let key = &entry.track.stable_key;
            let moves = places.contains_key(key) && !moved.contains_key(key);
            if moves {
                moved.insert(key.clone(), entry.id.clone());
            }
            !moves
        });
        let added: Vec<_> = wanted
            .into_iter()
            .map(|track| match moved.remove(&track.stable_key) {
                Some(id) => LanQueueEntry { id, track },
                None => self.entry(track),
            })
            .collect();
        let index = insertion_index(edit, &before);
        if before.current_id.is_none() {
            before.current_id = added.first().map(|entry| entry.id.clone());
        }
        before.entries.splice(index..index, added);
        Some(before)
    }

    fn mode(&mut self, edit: &LanQueueEdit, mut before: LanQueueState) -> LanQueueState {
        let shuffle = edit.shuffle_enabled.unwrap_or(before.shuffle_enabled);
        if shuffle != before.shuffle_enabled {
            if shuffle {
                self.shuffle_entries(&mut before);
            } else {
                self.restore_entries(&mut before.entries);
            }
        }
        before.shuffle_enabled = shuffle;
        before.repeat_mode = edit.repeat_mode.unwrap_or(before.repeat_mode);
        before
    }

    fn shuffle_entries(&mut self, queue: &mut LanQueueState) {
        self.shuffle_restore = Some(queue.entries.iter().map(|entry| entry.id.clone()).collect());
        let current = current_index(queue).map(|index| queue.entries.remove(index));
        queue.entries.shuffle(&mut rand::thread_rng());
        if let Some(entry) = current {
            queue.entries.insert(0, entry);
        }
    }

    fn restore_entries(&mut self, entries: &mut [LanQueueEntry]) {
        if let Some(order) = self.shuffle_restore.take() {
            let indices: HashMap<_, _> = order
                .iter()
                .enumerate()
                .map(|(index, id)| (id.as_str(), index))
                .collect();
            // 新增条目排在原队列条目之后，并保留彼此的顺序
            entries.sort_by_key(|entry| {
                indices
                    .get(entry.id.as_str())
                    .copied()
                    .unwrap_or(usize::MAX)
            });
        }
    }

    fn entry(&mut self, track: LanTrack) -> LanQueueEntry {
        self.next_id = self.next_id.wrapping_add(1);
        let mut id = base36(self.next_id.unsigned_abs());
        if self.next_id < 0 {
            id.insert(0, '-');
        }
        LanQueueEntry { id, track }
    }
}

fn empty_queue() -> LanQueueState {
    LanQueueState {
        accepts_batch: true,
        ..LanQueueState::default()
    }
}

fn insertion_index(edit: &LanQueueEdit, queue: &LanQueueState) -> usize {
    current_index(queue)
        .filter(|_| edit.placement.as_deref() == Some("next"))
        .map_or(queue.entries.len(), |index| index + 1)
}

/// 同一首歌有好几份时先挪没在播的那份，把在播的挪到队尾会跳过后面所有的歌
fn copy_to_move<'a>(queue: &'a LanQueueState, key: &str) -> Option<&'a LanQueueEntry> {
    queue
        .entries
        .iter()
        .find(|entry| entry.track.stable_key == key && queue.current_id.as_ref() != Some(&entry.id))
        .or_else(|| find_track(queue, key))
}

fn admission_error(
    edit: &LanQueueEdit,
    host: bool,
    allowed: bool,
    before: &LanQueueState,
) -> Option<&'static str> {
    let kind = edit.r#type.as_str();
    if !host && (!allowed || kind == "INITIAL") {
        return Some("DENIED");
    }
    if edit.tracks.len() > MAX_ENTRIES || edit.ids.len() > MAX_ENTRIES {
        return Some("QUEUE_LIMIT");
    }
    if !(0..=before.revision).contains(&edit.base_revision)
        || (matches!(kind, "INITIAL" | "REPLACE" | "REORDER")
            && edit.base_revision != before.revision)
    {
        return Some("STALE");
    }

    let mut references = edit
        .ids
        .iter()
        .chain(&edit.target_id)
        .chain(&edit.anchor_id);
    if !references.all(|id| valid_entry_id(id))
        || !matches!(edit.repeat_mode, None | Some(0..=2))
        || edit
            .request_id
            .as_deref()
            .is_some_and(|id| !valid_queue_request_id(id))
    {
        return Some("INVALID");
    }
    None
}

fn source_issue(tracks: &[LanTrack], host: bool, before: &LanQueueState) -> Option<String> {
    for (index, track) in tracks.iter().enumerate() {
        let reason = track_issue(track).or_else(|| {
            (!host
                && matches!(track.channel_id.as_str(), "local" | "subsonic")
                && find_track(before, &track.stable_key).is_none())
            .then_some("private-source")
        });
        if let Some(reason) = reason {
            return Some(format!(
                "reason={reason} index={index} tracks={}",
                tracks.len()
            ));
        }
    }
    None
}

fn track_issue(track: &LanTrack) -> Option<&'static str> {
    if !LanRoomPolicy::valid_identity(track) {
        Some("identity")
    } else if !LanRoomPolicy::valid_metadata(track) {
        Some("metadata")
    } else if kotlin_len(&track.artist) > 512 {
        Some("artist-length")
    } else if track
        .album
        .as_deref()
        .is_some_and(|album| kotlin_len(album) > 512)
    {
        Some("album-length")
    } else {
        None
    }
}

fn clean_track(track: &LanTrack) -> LanTrack {
    LanTrack {
        media_uri: None,
        stream_url: None,
        stream_urls: Vec::new(),
        cover_url: lan_shared_cover_url(track),
        ..track.clone()
    }
}

/// 切歌只改 currentId（条目号最多 13 位）和版本号：接纳队列时为它们预留空间，
/// 否则恰好贴着上限的队列会在自然切歌时因超限无法提交
const SELECTION_HEADROOM: usize = 64;

fn fits_snapshot(queue: &LanQueueState, reserve: bool) -> bool {
    if queue.entries.len() > MAX_ENTRIES {
        return false;
    }
    let message = LanMessage {
        queue_state: Some(queue.clone()),
        ..LanMessage::new("LAN_QUEUE_STATE")
    };
    let limit = if reserve {
        MAX_BYTES - SELECTION_HEADROOM
    } else {
        MAX_BYTES
    };
    encode(&message).is_ok_and(|text| text.len() <= limit)
}

fn select(edit: &LanQueueEdit, mut before: LanQueueState) -> Option<LanQueueState> {
    let selected = find_entry(&before, edit.target_id.as_deref())?;
    before.current_id = Some(selected.id.clone());
    Some(before)
}

fn step(edit: &LanQueueEdit, mut before: LanQueueState) -> Option<LanQueueState> {
    if !matches!(
        edit.placement.as_deref(),
        Some("next" | "previous" | "next_force")
    ) {
        return None;
    }
    if let Some(target) = step_target(edit, &before) {
        before.current_id = Some(target.id.clone());
    }
    Some(before)
}

fn step_target<'a>(edit: &LanQueueEdit, before: &'a LanQueueState) -> Option<&'a LanQueueEntry> {
    let index = current_index(before)?;
    let previous = edit.placement.as_deref() == Some("previous");
    let target = if previous {
        index.checked_sub(1)
    } else {
        Some(index + 1)
    };
    // 单曲循环只约束自然播放结束，手动切歌在两端回绕
    let wrap = edit.placement.as_deref() == Some("next_force") || before.repeat_mode == 1;
    target
        .and_then(|index| before.entries.get(index))
        .or_else(|| wrapped_entry(before, previous, wrap))
}

fn wrapped_entry(queue: &LanQueueState, previous: bool, force: bool) -> Option<&LanQueueEntry> {
    if !force && queue.repeat_mode != 2 {
        return None;
    }
    if previous {
        queue.entries.last()
    } else {
        queue.entries.first()
    }
}

fn move_entry(edit: &LanQueueEdit, mut before: LanQueueState) -> Option<LanQueueState> {
    let selected_index = entry_index(&before, edit.target_id.as_deref())?;
    let placement = edit.placement.as_deref()?;
    if edit.target_id == edit.anchor_id && matches!(placement, "before" | "after") {
        return Some(before);
    }
    let selected = before.entries.remove(selected_index);
    let index = match placement {
        "end" => before.entries.len(),
        "prepend" => 0,
        "before" | "after" => {
            entry_index(&before, edit.anchor_id.as_deref())? + usize::from(placement == "after")
        }
        _ => return None,
    };
    before.entries.insert(index, selected);
    Some(before)
}

fn remove(edit: &LanQueueEdit, mut before: LanQueueState) -> LanQueueState {
    let removed: HashSet<_> = edit.ids.iter().map(String::as_str).collect();
    let old_index = current_index(&before).unwrap_or_default();
    let before_count = before
        .entries
        .iter()
        .take(old_index)
        .filter(|entry| removed.contains(entry.id.as_str()))
        .count();
    before
        .entries
        .retain(|entry| !removed.contains(entry.id.as_str()));
    if find_entry(&before, before.current_id.as_deref()).is_none() {
        let index = (old_index - before_count).min(before.entries.len().saturating_sub(1));
        before.current_id = before.entries.get(index).map(|entry| entry.id.clone());
    }
    before
}

fn reorder(edit: &LanQueueEdit, mut before: LanQueueState) -> Option<LanQueueState> {
    if edit.ids.len() != before.entries.len() {
        return None;
    }
    let mut by_id: HashMap<_, _> = before
        .entries
        .drain(..)
        .map(|entry| (entry.id.clone(), entry))
        .collect();
    before.entries = edit
        .ids
        .iter()
        .map(|id| by_id.remove(id))
        .collect::<Option<_>>()?;
    Some(before)
}

fn current_index(queue: &LanQueueState) -> Option<usize> {
    entry_index(queue, queue.current_id.as_deref())
}

fn entry_index(queue: &LanQueueState, id: Option<&str>) -> Option<usize> {
    let id = id?;
    queue.entries.iter().position(|entry| entry.id == id)
}

fn find_entry<'a>(queue: &'a LanQueueState, id: Option<&str>) -> Option<&'a LanQueueEntry> {
    let id = id?;
    queue.entries.iter().find(|entry| entry.id == id)
}

fn matching_current<'a>(queue: &'a LanQueueState, track: &LanTrack) -> Option<&'a LanQueueEntry> {
    find_entry(queue, queue.current_id.as_deref())
        .filter(|entry| entry.track.stable_key == track.stable_key)
}

fn find_track<'a>(queue: &'a LanQueueState, key: &str) -> Option<&'a LanQueueEntry> {
    queue
        .entries
        .iter()
        .find(|entry| entry.track.stable_key == key)
}

fn rejected(error: &'static str) -> LanQueueChange {
    LanQueueChange {
        error: Some(error),
        ..LanQueueChange::default()
    }
}
