use neri_lanltw::model::{LanQueueEdit, LanQueueEntry, LanQueueState, LanTrack};
use neri_lanltw::room_queue::{LanQueueChange, LanRoomQueue};

#[path = "room_queue/engine_cases.rs"]
mod engine_cases;

fn track(id: i32) -> LanTrack {
    LanTrack {
        stable_key: format!("netease:{id}"),
        channel_id: "netease".into(),
        audio_id: id.to_string(),
        name: format!("Song {id}"),
        artist: "Artist".into(),
        duration_ms: 120_000,
        ..LanTrack::default()
    }
}

fn tracks(ids: &[i32]) -> Vec<LanTrack> {
    ids.iter().copied().map(track).collect()
}

fn queue(ids: &[i32], index: i32) -> LanRoomQueue {
    let mut queue = LanRoomQueue::default();
    let change = queue.edit(
        &LanQueueEdit {
            tracks: tracks(ids),
            current_index: Some(if ids.is_empty() { -1 } else { index }),
            ..LanQueueEdit::new("INITIAL")
        },
        true,
        true,
    );
    assert_eq!(change.error, None);
    queue
}

fn state(queue: &LanRoomQueue) -> &LanQueueState {
    queue.state().unwrap()
}

fn edit(queue: &mut LanRoomQueue, mut edit: LanQueueEdit) -> LanQueueChange {
    edit.base_revision = state(queue).revision;
    queue.edit(&edit, true, true)
}

fn selected_key(queue: &LanRoomQueue) -> Option<&str> {
    queue
        .current_entry()
        .map(|entry| entry.track.stable_key.as_str())
}

fn entry_ids(entries: &[LanQueueEntry]) -> Vec<String> {
    entries.iter().map(|entry| entry.id.clone()).collect()
}

fn entry_keys(entries: &[LanQueueEntry]) -> Vec<&str> {
    entries
        .iter()
        .map(|entry| entry.track.stable_key.as_str())
        .collect()
}

fn keys(queue: &LanRoomQueue) -> Vec<&str> {
    entry_keys(&state(queue).entries)
}

#[test]
fn replacing_current_reuses_existing_ids_without_duplicating_or_dropping_unrelated_entries() {
    let expected = [
        (1, vec![1, 3]),
        (2, vec![1, 2, 3]),
        (3, vec![1, 3]),
        (4, vec![1, 4, 3]),
    ];
    for (replacement, order) in expected {
        let mut queue = queue(&[1, 2, 3], 1);
        let old = state(&queue).clone();
        let change = edit(
            &mut queue,
            LanQueueEdit {
                tracks: tracks(&[replacement]),
                ..LanQueueEdit::new("REPLACE_CURRENT")
            },
        );
        let expected_keys: Vec<_> = order.iter().map(|id| format!("netease:{id}")).collect();
        assert_eq!(keys(&queue), expected_keys);
        assert!(change.play);
        let replacement_key = format!("netease:{replacement}");
        assert_eq!(selected_key(&queue), Some(replacement_key.as_str()));
        if let Some(entry) = old
            .entries
            .iter()
            .find(|entry| entry.track.stable_key == replacement_key)
        {
            assert_eq!(state(&queue).current_id.as_ref(), Some(&entry.id));
        }
    }
    let mut empty = queue(&[], 0);
    assert!(
        edit(
            &mut empty,
            LanQueueEdit {
                tracks: tracks(&[4]),
                ..LanQueueEdit::new("REPLACE_CURRENT")
            }
        )
        .play
    );
    assert_eq!(keys(&empty), ["netease:4"]);
    for ids in [&[][..], &[1, 2]] {
        assert_eq!(
            edit(
                &mut empty,
                LanQueueEdit {
                    tracks: tracks(ids),
                    ..LanQueueEdit::new("REPLACE_CURRENT")
                }
            )
            .error,
            Some("INVALID")
        );
    }
}

#[test]
fn complete_reorder_preserves_duplicate_occurrence_and_rejects_ambiguous_sets() {
    let mut queue = queue(&[1, 2, 2, 3], 2);
    let ids = entry_ids(&state(&queue).entries);
    let order = vec![
        ids[3].clone(),
        ids[2].clone(),
        ids[0].clone(),
        ids[1].clone(),
    ];
    assert_eq!(
        edit(
            &mut queue,
            LanQueueEdit {
                ids: order.clone(),
                ..LanQueueEdit::new("REORDER")
            }
        )
        .error,
        None
    );
    assert_eq!(entry_ids(&state(&queue).entries), order);
    assert_eq!(state(&queue).current_id.as_ref(), Some(&ids[2]));
    for invalid in [
        order[1..].to_vec(),
        [&order[..3], &order[..1]].concat(),
        [&order[..3], &["zz".into()]].concat(),
    ] {
        let confirmed = state(&queue).clone();
        assert_eq!(
            edit(
                &mut queue,
                LanQueueEdit {
                    ids: invalid,
                    ..LanQueueEdit::new("REORDER")
                }
            )
            .error,
            Some("STALE")
        );
        assert_eq!(state(&queue), &confirmed);
    }
}

#[test]
fn replacing_the_current_song_updates_only_its_occurrence() {
    let mut queue = queue(&[1, 2, 1, 3], 2);
    let before = state(&queue).clone();
    let change = edit(
        &mut queue,
        LanQueueEdit {
            tracks: vec![LanTrack {
                name: "Updated".into(),
                ..track(1)
            }],
            ..LanQueueEdit::new("REPLACE_CURRENT")
        },
    );
    let after = state(&queue);
    assert_eq!(change.error, None);
    assert!(!change.current_changed);
    assert_eq!(after.current_id, before.current_id);
    assert_eq!(entry_ids(&after.entries), entry_ids(&before.entries));
    let names: Vec<_> = after
        .entries
        .iter()
        .map(|entry| entry.track.name.as_str())
        .collect();
    assert_eq!(names, ["Song 1", "Song 2", "Updated", "Song 3"]);
}

fn step(queue: &mut LanRoomQueue, placement: &str) -> LanQueueChange {
    edit(
        queue,
        LanQueueEdit {
            placement: Some(placement.into()),
            ..LanQueueEdit::new("STEP")
        },
    )
}

fn set_repeat(queue: &mut LanRoomQueue, repeat: i32) {
    assert_eq!(
        edit(
            queue,
            LanQueueEdit {
                repeat_mode: Some(repeat),
                ..LanQueueEdit::new("MODE")
            }
        )
        .error,
        None
    );
}

#[test]
fn step_boundaries_respect_repeat_all_and_force_while_natural_completion_respects_repeat_one() {
    let mut queued = queue(&[1, 2, 3], 1);
    assert_eq!(step(&mut queued, "previous").error, None);
    assert_eq!(selected_key(&queued), Some("netease:1"));
    assert!(step(&mut queued, "previous").pause);
    set_repeat(&mut queued, 2);
    step(&mut queued, "previous");
    assert_eq!(selected_key(&queued), Some("netease:3"));
    assert_eq!(
        queued.next_after_end().unwrap().track.stable_key,
        "netease:1"
    );
    step(&mut queued, "next");
    assert_eq!(selected_key(&queued), Some("netease:1"));
    let target = state(&queued).entries.last().unwrap().id.clone();
    edit(
        &mut queued,
        LanQueueEdit {
            target_id: Some(target),
            ..LanQueueEdit::new("SELECT")
        },
    );
    set_repeat(&mut queued, 0);
    assert!(queued.next_after_end().is_none());
    set_repeat(&mut queued, 1);
    assert_eq!(queued.next_after_end(), queued.current_entry());
    step(&mut queued, "next_force");
    assert_eq!(selected_key(&queued), Some("netease:1"));
    assert_eq!(step(&mut queued, "unknown").error, Some("INVALID"));
    assert!(LanRoomQueue::default().next_after_end().is_none());
    assert!(queue(&[], 0).next_after_end().is_none());
    assert!(step(&mut queue(&[], 0), "next").pause);
}

#[test]
fn manual_steps_wrap_in_repeat_one_like_the_local_queue() {
    let mut queue = queue(&[1, 2, 3], 2);
    set_repeat(&mut queue, 1);
    let next = step(&mut queue, "next");
    assert!(!next.pause);
    assert!(next.play);
    assert_eq!(selected_key(&queue), Some("netease:1"));
    assert_eq!(queue.next_after_end(), queue.current_entry());
    assert!(!step(&mut queue, "previous").pause);
    assert_eq!(selected_key(&queue), Some("netease:3"));
    set_repeat(&mut queue, 0);
    assert!(step(&mut queue, "next").pause);
    assert_eq!(selected_key(&queue), Some("netease:3"));
}

fn move_entry(target: &str, anchor: Option<&str>, placement: &str) -> LanQueueEdit {
    LanQueueEdit {
        target_id: Some(target.into()),
        anchor_id: anchor.map(str::to_owned),
        placement: Some(placement.into()),
        ..LanQueueEdit::new("MOVE")
    }
}

#[test]
fn move_placements_and_missing_anchors_never_change_the_selected_entry() {
    let mut queue = queue(&[1, 2, 3], 1);
    let ids = entry_ids(&state(&queue).entries);
    edit(&mut queue, move_entry(&ids[0], Some(&ids[2]), "after"));
    assert_eq!(
        entry_ids(&state(&queue).entries),
        [&ids[1], &ids[2], &ids[0]]
            .into_iter()
            .cloned()
            .collect::<Vec<_>>()
    );
    edit(&mut queue, move_entry(&ids[0], None, "prepend"));
    assert_eq!(entry_ids(&state(&queue).entries), ids);
    edit(&mut queue, move_entry(&ids[0], Some(&ids[0]), "before"));
    assert_eq!(entry_ids(&state(&queue).entries), ids);
    for command in [
        move_entry("zz", None, "end"),
        move_entry(&ids[0], Some("zz"), "before"),
        move_entry(&ids[0], None, "unknown"),
    ] {
        assert_eq!(edit(&mut queue, command).error, Some("STALE"));
    }
    assert_eq!(state(&queue).current_id.as_ref(), Some(&ids[1]));
}

fn insert(ids: &[i32], placement: &str) -> LanQueueEdit {
    LanQueueEdit {
        tracks: tracks(ids),
        placement: Some(placement.into()),
        ..LanQueueEdit::new("INSERT")
    }
}

fn replace(ids: &[i32], index: i32) -> LanQueueEdit {
    LanQueueEdit {
        tracks: tracks(ids),
        current_index: Some(index),
        ..LanQueueEdit::new("REPLACE")
    }
}

#[test]
fn insert_moves_existing_songs_and_replacement_retains_their_entry_identities() {
    let mut queue = queue(&[1, 2, 3], 0);
    let before = state(&queue).clone();
    edit(&mut queue, insert(&[3], "next"));
    assert_eq!(keys(&queue), ["netease:1", "netease:3", "netease:2"]);
    edit(&mut queue, insert(&[3], "end"));
    assert_eq!(keys(&queue), ["netease:1", "netease:2", "netease:3"]);
    edit(&mut queue, replace(&[3, 4, 1], 1));
    assert_eq!(
        state(&queue).entries.first().unwrap().id,
        before.entries[2].id
    );
    assert_eq!(
        state(&queue).entries.last().unwrap().id,
        before.entries[0].id
    );
    assert_eq!(edit(&mut queue, insert(&[1], "bad")).error, Some("INVALID"));
    assert_eq!(edit(&mut queue, insert(&[], "next")).error, Some("INVALID"));
    assert_eq!(edit(&mut queue, replace(&[1], 5)).error, Some("INVALID"));
    edit(&mut queue, replace(&[], -1));
    assert!(state(&queue).entries.is_empty());
}

#[test]
fn inserting_many_songs_keeps_their_order_and_moves_the_ones_already_queued() {
    for (placement, order) in [("next", [1, 2, 5, 3, 6, 4]), ("end", [1, 2, 4, 5, 3, 6])] {
        let mut queue = queue(&[1, 2, 3, 4], 1);
        let before = state(&queue).clone();
        assert_eq!(
            serde_json::to_value(&before).unwrap()["acceptsBatch"],
            serde_json::json!(true)
        );
        let change = edit(&mut queue, insert(&[5, 3, 2, 6, 5], placement));
        assert_eq!(change.error, None, "{placement}");
        assert_eq!(keys(&queue), order.map(|id| format!("netease:{id}")));
        assert_eq!(state(&queue).revision, before.revision + 1);
        assert_eq!(state(&queue).current_id, before.current_id);
        let moved = state(&queue)
            .entries
            .iter()
            .find(|entry| entry.track.stable_key == "netease:3");
        assert_eq!(moved.unwrap().id, before.entries[2].id);
        assert!(!change.play && !change.current_changed && !change.pause);
    }
}

#[test]
fn inserting_many_songs_leaves_other_copies_in_the_queue_as_single_inserts_do() {
    for placement in ["next", "end"] {
        let mut batch = queue(&[1, 2, 2, 3], 0);
        let mut single = queue(&[1, 2, 2, 3], 0);
        let mut copies = entry_ids(&state(&batch).entries);
        assert_eq!(edit(&mut batch, insert(&[2, 3], placement)).error, None);
        let one_by_one = if placement == "next" { [3, 2] } else { [2, 3] };
        for id in one_by_one {
            edit(&mut single, insert(&[id], placement));
        }
        assert_eq!(keys(&batch), keys(&single), "{placement}");
        let mut kept = entry_ids(&state(&batch).entries);
        copies.sort();
        kept.sort();
        assert_eq!(kept, copies);
    }
}

#[test]
fn inserting_many_songs_into_an_empty_queue_starts_with_the_first() {
    for placement in ["next", "end"] {
        let mut queue = queue(&[], 0);
        assert!(edit(&mut queue, insert(&[4, 5, 6], placement)).play);
        assert_eq!(keys(&queue), ["netease:4", "netease:5", "netease:6"]);
        assert_eq!(selected_key(&queue), Some("netease:4"));
    }
}

#[test]
fn many_songs_are_taken_or_refused_together() {
    let mut full = queue(&(1..=1999).collect::<Vec<_>>(), 0);
    let before = state(&full).clone();
    let refused = edit(&mut full, insert(&[2001, 2002], "end"));
    assert_eq!(refused.error, Some("QUEUE_LIMIT"));
    assert_eq!(state(&full), &before);
    assert_eq!(edit(&mut full, insert(&[2001, 7], "end")).error, None);
    assert_eq!(state(&full).entries.len(), 2000);

    let mut mixed = insert(&[1, 2], "end");
    mixed.tracks[1].stable_key = "netease:mismatch".into();
    assert_eq!(edit(&mut queue(&[3], 0), mixed).error, Some("SOURCE"));
    let misplaced = edit(&mut queue(&[3], 0), insert(&[1, 2], "bad"));
    assert_eq!(misplaced.error, Some("INVALID"));
}

#[test]
fn moving_a_repeated_song_takes_the_copy_that_is_not_playing() {
    let mut queue = queue(&[1, 2, 1, 3], 0);
    let ids = entry_ids(&state(&queue).entries);
    edit(&mut queue, insert(&[1], "end"));
    assert_eq!(
        entry_ids(&state(&queue).entries),
        [&ids[0], &ids[1], &ids[3], &ids[2]].map(String::clone)
    );
    assert_eq!(state(&queue).current_id.as_ref(), Some(&ids[0]));
}

#[test]
fn invalid_requests_are_rejected_without_changing_confirmed_queue_or_modes() {
    let mut queue = queue(&[1, 2], 0);
    let before = state(&queue).clone();
    assert_eq!(
        queue.edit(&LanQueueEdit::new("INITIAL"), false, true).error,
        Some("DENIED")
    );
    assert_eq!(
        queue.edit(&LanQueueEdit::new("MODE"), false, false).error,
        Some("DENIED")
    );
    for revision in [-1, before.revision + 1] {
        assert_eq!(
            queue
                .edit(
                    &LanQueueEdit {
                        base_revision: revision,
                        ..LanQueueEdit::new("MODE")
                    },
                    true,
                    true
                )
                .error,
            Some("STALE")
        );
    }
    for id in ["", "A", "!", "zzzzzzzzzzzzzz"] {
        assert_eq!(
            edit(
                &mut queue,
                LanQueueEdit {
                    target_id: Some(id.into()),
                    ..LanQueueEdit::new("SELECT")
                }
            )
            .error,
            Some("INVALID")
        );
        assert_eq!(
            edit(
                &mut queue,
                LanQueueEdit {
                    anchor_id: Some(id.into()),
                    ..LanQueueEdit::new("MOVE")
                }
            )
            .error,
            Some("INVALID")
        );
    }
    for command in [
        LanQueueEdit {
            repeat_mode: Some(3),
            ..LanQueueEdit::new("MODE")
        },
        LanQueueEdit::new("UNSUPPORTED"),
        LanQueueEdit {
            tracks: tracks(&[1]),
            ..LanQueueEdit::new("INITIAL")
        },
    ] {
        assert_eq!(edit(&mut queue, command).error, Some("INVALID"));
    }
    assert_eq!(
        edit(&mut queue, replace(&vec![1; 2001], 0)).error,
        Some("QUEUE_LIMIT")
    );
    assert_eq!(state(&queue), &before);
    set_repeat(&mut queue, 2);
    edit(
        &mut queue,
        LanQueueEdit {
            shuffle_enabled: Some(false),
            ..LanQueueEdit::new("MODE")
        },
    );
    assert_eq!(state(&queue).repeat_mode, 2);
}

#[test]
fn private_existing_sources_can_be_reused_but_new_private_and_malformed_tracks_are_rejected() {
    let local = LanTrack {
        stable_key: "local:one".into(),
        channel_id: "local".into(),
        audio_id: "one".into(),
        name: "Local".into(),
        artist: "Artist".into(),
        ..LanTrack::default()
    };
    let server_id = "a".repeat(64);
    let server = LanTrack {
        stable_key: format!("subsonic:{server_id}"),
        channel_id: "subsonic".into(),
        audio_id: server_id,
        name: "Server".into(),
        artist: "Artist".into(),
        ..LanTrack::default()
    };
    let mut queue = LanRoomQueue::default();
    assert_eq!(
        queue
            .edit(
                &LanQueueEdit {
                    tracks: vec![local.clone(), server.clone()],
                    ..LanQueueEdit::new("INITIAL")
                },
                true,
                true
            )
            .error,
        None
    );
    let existing = |queue: &LanRoomQueue, track| LanQueueEdit {
        base_revision: state(queue).revision,
        tracks: vec![track],
        placement: Some("end".into()),
        ..LanQueueEdit::new("INSERT")
    };
    assert_eq!(
        queue
            .edit(&existing(&queue, local.clone()), false, true)
            .error,
        None
    );
    let other_server = "b".repeat(64);
    for (invalid, reason) in [
        (
            LanTrack {
                stable_key: "local:two".into(),
                audio_id: "two".into(),
                ..local
            },
            "private-source",
        ),
        (
            LanTrack {
                stable_key: format!("subsonic:{other_server}"),
                audio_id: other_server,
                ..server
            },
            "private-source",
        ),
        (
            LanTrack {
                stable_key: "netease:mismatch".into(),
                ..track(1)
            },
            "identity",
        ),
        (
            LanTrack {
                artist: "x".repeat(513),
                ..track(1)
            },
            "artist-length",
        ),
        (
            LanTrack {
                album: Some("x".repeat(513)),
                ..track(1)
            },
            "album-length",
        ),
    ] {
        let change = queue.edit(&existing(&queue, invalid), false, true);
        assert_eq!(change.error, Some("SOURCE"));
        assert_eq!(
            change.source_issue,
            Some(format!("reason={reason} index=0 tracks=1"))
        );
    }
}

#[test]
fn restoring_shuffle_preserves_songs_added_and_removed_while_shuffle_was_enabled() {
    let mut queue = queue(&[1, 2, 3], 0);
    let removed = state(&queue).entries[1].id.clone();
    edit(
        &mut queue,
        LanQueueEdit {
            shuffle_enabled: Some(true),
            ..LanQueueEdit::new("MODE")
        },
    );
    edit(&mut queue, insert(&[4], "end"));
    edit(
        &mut queue,
        LanQueueEdit {
            ids: vec![removed],
            ..LanQueueEdit::new("REMOVE")
        },
    );
    edit(
        &mut queue,
        LanQueueEdit {
            shuffle_enabled: Some(false),
            ..LanQueueEdit::new("MODE")
        },
    );
    assert_eq!(keys(&queue), ["netease:1", "netease:3", "netease:4"]);
}

#[test]
fn legacy_selection_can_populate_an_empty_queue_but_cannot_exceed_its_entry_limit() {
    let mut empty = LanRoomQueue::default();
    assert!(empty.select_track(&track(1), true));
    assert!(!empty.select_track(&track(2), false));
    assert_eq!(keys(&empty), ["netease:1"]);
    let ids: Vec<_> = (1..=2000).collect();
    let mut full = queue(&ids, 0);
    assert!(!full.select_track(&track(2001), true));
    assert!(full.select_track(&track(2000), false));
    assert_eq!(state(&full).entries.len(), 2000);
}

fn padded(total: usize) -> Vec<LanTrack> {
    (0..2_000usize)
        .map(|index| LanTrack {
            artist: "a".repeat(400),
            album: Some("b".repeat(total.saturating_sub(index * 512).min(512))),
            ..track(index as i32)
        })
        .collect()
}

fn initial(total: usize) -> (LanRoomQueue, LanQueueChange) {
    let mut queue = LanRoomQueue::default();
    let change = queue.edit(
        &LanQueueEdit {
            tracks: padded(total),
            current_index: Some(0),
            ..LanQueueEdit::new("INITIAL")
        },
        true,
        true,
    );
    (queue, change)
}

#[test]
fn queues_accepted_at_the_size_limit_can_still_advance() {
    // 找出刚好能被接纳的最大队列：每加一个字节快照就多一个字节
    let (mut low, mut high) = (0usize, 2_000 * 512);
    assert!(initial(low).1.error.is_none());
    assert_eq!(initial(high).1.error, Some("QUEUE_LIMIT"));
    while high - low > 1 {
        let middle = (low + high) / 2;
        if initial(middle).1.error.is_none() {
            low = middle;
        } else {
            high = middle;
        }
    }
    let (mut queue, _) = initial(low);
    // 从最短的条目号选到最长的条目号，再连续切几次让版本号变长，都不能因超限失败
    let last = state(&queue).entries.last().unwrap().id.clone();
    for target in [last, state(&queue).entries[0].id.clone()]
        .into_iter()
        .cycle()
        .take(20)
    {
        let change = edit(
            &mut queue,
            LanQueueEdit {
                target_id: Some(target.clone()),
                ..LanQueueEdit::new("SELECT")
            },
        );
        assert_eq!(change.error, None);
        assert_eq!(state(&queue).current_id.as_deref(), Some(target.as_str()));
    }
    assert!(queue.select_track(&state(&queue).entries[1].track.clone(), false));
}

#[test]
fn appended_selection_never_carries_local_paths_or_direct_links() {
    let mut queue = LanRoomQueue::default();
    let local = LanTrack {
        media_uri: Some("/Users/me/Music/a.flac".into()),
        stream_url: Some("https://cdn.example/a.mp3?token=1".into()),
        stream_urls: vec!["https://cdn.example/a.mp3?token=1".into()],
        ..track(7)
    };
    assert!(queue.select_track(&local, true));
    let shared = &state(&queue).entries[0].track;
    assert_eq!(shared.media_uri, None);
    assert_eq!(shared.stream_url, None);
    assert!(shared.stream_urls.is_empty());
    assert_eq!(shared.stable_key, "netease:7");
}
