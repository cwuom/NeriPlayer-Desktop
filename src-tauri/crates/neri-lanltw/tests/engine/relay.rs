use neri_lanltw::model::LanFileResource;

use super::*;

fn publication(generation: i64, stream: &LanStreamResource) -> LanMessage {
    LanMessage {
        load_generation: Some(generation),
        stream_resource: Some(stream.clone()),
        ..LanMessage::new("LAN_STREAM_PUBLISHED")
    }
}

fn failure(generation: i64, code: &str) -> LanMessage {
    LanMessage {
        load_generation: Some(generation),
        code: Some(code.to_owned()),
        ..LanMessage::new("LAN_STREAM_FAILED")
    }
}

fn renewal(media_id: &str) -> LanMessage {
    LanMessage {
        media_id: Some(media_id.to_owned()),
        ..LanMessage::new("LAN_RENEW_STREAM")
    }
}

fn presentation() -> LanFileResource {
    LanFileResource {
        media_id: "a".repeat(36),
        sha256: "b".repeat(64),
        byte_length: 96_000,
        mime_type: "application/json".to_owned(),
    }
}

fn finished(f: &Fixture, generation: i64) -> LanMessage {
    LanMessage {
        audio_source: Some(f.song.stable_key.clone()),
        media_id: Some(MEDIA_ID.to_owned()),
        revision: Some(generation),
        ..LanMessage::new("LAN_TRACK_FINISHED")
    }
}

fn ready_for_media(f: &mut Fixture, generation: i64, media_id: &str, output: bool) {
    for peer in ["host", "member"] {
        f.request(
            peer,
            LanMessage {
                media_id: Some(media_id.to_owned()),
                ..media_message("AUDIO_SOURCE_READY", generation)
            },
        );
    }
    if output {
        for peer in ["host", "member"] {
            f.request(
                peer,
                LanMessage {
                    media_id: Some(media_id.to_owned()),
                    ..output_message(generation)
                },
            );
        }
    }
}

fn last_scheduled_kind(f: &Fixture) -> &str {
    &f.messages("SCHEDULED_ACTION")
        .last()
        .unwrap()
        .1
        .scheduled_action
        .as_ref()
        .unwrap()
        .r#type
}

#[test]
fn outgoing_metadata_never_leaks_playback_links() {
    let mut f = Fixture::new();
    let source = LanTrack {
        stream_url: Some("https://secret".to_owned()),
        stream_urls: vec!["https://secret".to_owned()],
        media_uri: Some("content://private".to_owned()),
        cover_url: Some("https://private/cover".to_owned()),
        ..f.song.clone()
    };
    let generation = f.start_source(source);
    f.publish(generation, Some(f.stream.clone()));
    assert_eq!(
        f.messages("LAN_HOST_PLAY")[0].1.track.as_ref(),
        Some(&f.song)
    );
    assert_eq!(
        f.loads()[0].1.event.as_ref().unwrap().track.as_ref(),
        Some(&f.song)
    );
}

#[test]
fn late_join_receives_the_canonical_relay_identity_without_a_file_hash() {
    let mut f = Fixture::new();
    f.playing();
    f.join("late", "Late", false, 1.0);
    f.request("late", LanMessage::new("SYNC"));
    let loads = f.loads();
    let &(id, message) = loads.last().unwrap();
    assert_eq!(id, "late");
    let stream = message
        .event
        .as_ref()
        .unwrap()
        .stream_resource
        .as_ref()
        .unwrap();
    assert_eq!(stream, &f.stream);
    assert!(stream.byte_length.is_none());
    assert!(!f.room.snapshot().playback.playing);
}

#[test]
fn invalid_stream_publications_cannot_start_playback() {
    let relay = Fixture::new().stream;
    for resource in [
        None,
        Some(LanStreamResource {
            media_id: "https://private/audio".to_owned(),
            ..relay.clone()
        }),
        Some(LanStreamResource {
            mime_type: "text/html".to_owned(),
            ..relay.clone()
        }),
        Some(LanStreamResource {
            byte_length: Some(0),
            ..relay.clone()
        }),
        Some(LanStreamResource {
            sha256: Some("a".repeat(64)),
            ..relay.clone()
        }),
        Some(LanStreamResource {
            sha256: Some("a".repeat(64)),
            byte_length: Some(1_100_000_000),
            ..relay.clone()
        }),
    ] {
        let mut f = Fixture::new();
        let generation = f.start_source(f.song.clone());
        f.publish(generation, resource);
        assert!(f.error("FULL_AUDIO_REQUIRED"));
        assert!(!f.room.snapshot().playback.playing);
    }
}

#[test]
fn only_host_can_publish_and_retried_preparation_ignores_the_old_generation() {
    let mut f = Fixture::with_permissions(LanPermissions {
        play_pause: false,
        seek: false,
        volume: false,
    });
    let first = f.start_source(f.song.clone());
    f.request("member", publication(first, &f.stream));
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    f.request("host", failure(first, "SOURCE"));
    let retry = play_message("RETRY", &f.song, None);
    f.request("member", retry.clone());
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    f.request("host", retry);
    let second = f.last().load_generation.unwrap();
    f.publish(first, Some(f.stream.clone()));
    assert!(f.loads().is_empty());
    let replacement = LanStreamResource {
        media_id: "87654321-1234-1234-1234-123456789abc".to_owned(),
        ..f.stream.clone()
    };
    f.publish(second, Some(replacement.clone()));
    f.ready("host", second);
    assert!(f.messages("SCHEDULED_ACTION").is_empty());
    ready_for_media(&mut f, second, &replacement.media_id, true);
    assert_eq!(
        f.messages("SCHEDULED_ACTION")
            .last()
            .unwrap()
            .1
            .stream_resource
            .as_ref(),
        Some(&replacement)
    );
}

#[test]
fn slow_metadata_is_broadcast_independently_and_included_when_a_late_member_syncs() {
    let mut f = Fixture::new();
    f.playing();
    assert!(f.room.snapshot().playback.playing);
    assert!(f
        .messages("SCHEDULED_ACTION")
        .last()
        .unwrap()
        .1
        .presentation_resource
        .is_none());
    let resource = presentation();
    let published = LanMessage {
        media_id: Some(MEDIA_ID.to_owned()),
        presentation_resource: Some(resource.clone()),
        ..LanMessage::new("LAN_PRESENTATION_PUBLISHED")
    };
    for invalid in [
        LanMessage {
            media_id: Some("wrong".to_owned()),
            ..published.clone()
        },
        LanMessage {
            presentation_resource: None,
            ..published.clone()
        },
        LanMessage {
            presentation_resource: Some(LanFileResource {
                byte_length: 0,
                ..resource.clone()
            }),
            ..published.clone()
        },
    ] {
        f.request("host", invalid);
    }
    assert!(f.messages("LAN_PRESENTATION").is_empty());
    f.request("host", published.clone());
    assert_eq!(f.last().r#type, "LAN_PRESENTATION");
    assert_eq!(f.last().media_id.as_deref(), Some(MEDIA_ID));
    assert_eq!(f.last().track.as_ref(), Some(&f.song));
    let late_cover = LanFileResource {
        media_id: "c".repeat(36),
        sha256: "d".repeat(64),
        ..resource
    };
    f.request(
        "host",
        LanMessage {
            presentation_resource: Some(late_cover.clone()),
            ..published
        },
    );
    assert_eq!(f.last().presentation_resource.as_ref(), Some(&late_cover));
    f.join("late", "Late", false, 1.0);
    f.request("late", LanMessage::new("SYNC"));
    assert_eq!(
        f.loads().last().unwrap().1.presentation_resource.as_ref(),
        Some(&late_cover)
    );
    f.request("host", LanMessage::new("PAUSE"));
    f.join("late-paused", "Late while paused", false, 1.0);
    f.request("late-paused", LanMessage::new("SYNC"));
    assert_eq!(f.last().r#type, "LAN_PAUSED_STATE");
    assert_eq!(f.last().presentation_resource.as_ref(), Some(&late_cover));
}

#[test]
fn invalid_presentation_descriptor_does_not_block_online_audio() {
    let valid = presentation();
    for invalid in [
        LanFileResource {
            mime_type: "image/png".to_owned(),
            ..valid.clone()
        },
        LanFileResource {
            byte_length: 0,
            ..valid
        },
    ] {
        let mut f = Fixture::new();
        let generation = f.start_source(f.song.clone());
        f.publish(
            generation,
            Some(LanStreamResource {
                presentation: Some(invalid),
                ..f.stream.clone()
            }),
        );
        assert!(f.loads()[0].1.presentation_resource.is_none());
        assert_eq!(
            f.loads()[0]
                .1
                .event
                .as_ref()
                .unwrap()
                .stream_resource
                .as_ref(),
            Some(&f.stream)
        );
        f.finish(generation);
        assert!(f.room.snapshot().playback.playing);
    }
}

#[test]
fn only_host_can_renew_an_expired_relay_and_renewal_preserves_paused_position() {
    let mut f = Fixture::new();
    f.request("host", play_message("START_PAUSED", &f.song, Some(27.0)));
    let first = f.last().load_generation.unwrap();
    f.publish(first, Some(f.stream.clone()));
    f.sources_ready(first);
    f.sent.clear();
    f.request("member", renewal(MEDIA_ID));
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    f.request("host", renewal("stale"));
    assert!(f.messages("LAN_HOST_PLAY").is_empty());
    f.request("host", renewal(MEDIA_ID));
    f.request("host", renewal(MEDIA_ID));
    let requests = f.messages("LAN_HOST_PLAY");
    assert_eq!(requests.len(), 1);
    let next = requests[0].1.load_generation.unwrap();
    let replacement = LanStreamResource {
        media_id: "12345678-1234-1234-1234-123456789abd".to_owned(),
        ..f.stream.clone()
    };
    f.publish(next, Some(replacement.clone()));
    ready_for_media(&mut f, next, &replacement.media_id, false);
    let state = f.room.snapshot();
    assert!(!state.playback.playing);
    assert_eq!(state.playback.position_seconds, 27.0);
    f.request("host", renewal(MEDIA_ID));
    f.request("host", renewal(&replacement.media_id));
    assert_eq!(f.messages("LAN_HOST_PLAY").len(), 1);
    assert!(f.error("SOURCE_CHANGED"));
}

#[test]
fn expiring_while_preparing_keeps_play_intent_and_can_renew_again_after_cooldown() {
    let mut f = Fixture::new();
    f.start();
    f.request("host", renewal(MEDIA_ID));
    let generation = f.last().load_generation.unwrap();
    f.publish(generation, Some(f.stream.clone()));
    f.finish(generation);
    assert!(f.room.snapshot().playback.playing);
    f.set_time(62_000.0);
    f.request("host", renewal(MEDIA_ID));
    assert_eq!(f.last().r#type, "LAN_HOST_PLAY");
    assert!(f.room.snapshot().playback.position_seconds > 50.0);
}

#[test]
fn active_host_stream_failure_releases_room_for_retry() {
    let mut f = Fixture::new();
    f.playing();
    let report = LanMessage {
        media_id: Some(MEDIA_ID.to_owned()),
        code: Some("LOCAL_TRANSFER".to_owned()),
        ..LanMessage::new("LAN_STREAM_FAILED")
    };
    f.request(
        "host",
        LanMessage {
            media_id: Some("wrong".to_owned()),
            ..report.clone()
        },
    );
    assert!(f.room.snapshot().playback.playing);
    f.request("host", report);
    assert!(!f.room.snapshot().playback.playing);
    assert!(f.error("LOCAL_TRANSFER"));
}

#[test]
fn callbacks_for_old_relay_do_not_interrupt_resolution_of_the_next_track() {
    let mut f = Fixture::new();
    let previous = f.playing();
    let next = track("netease", "2");
    let generation = f.start_source(next.clone());
    f.request(
        "host",
        LanMessage {
            media_id: Some(MEDIA_ID.to_owned()),
            ..failure(previous, "SOURCE")
        },
    );
    f.request(
        "host",
        LanMessage {
            media_id: Some(MEDIA_ID.to_owned()),
            ..LanMessage::new("LAN_PRESENTATION_PUBLISHED")
        },
    );
    assert!(f.room.snapshot().playback.preparing);
    assert_eq!(f.room.snapshot().playback.track.as_ref(), Some(&next));
    f.publish(generation, Some(f.stream.clone()));
    f.finish(generation);
    assert!(f.room.snapshot().playback.playing);
}

#[test]
fn ordinary_play_after_failure_requests_a_new_relay() {
    let mut f = Fixture::new();
    let initial = f.start_source(f.song.clone());
    f.request("host", failure(initial, "SOURCE"));
    f.request(
        "host",
        LanMessage {
            track: Some(f.song.clone()),
            ..LanMessage::new("PLAY")
        },
    );
    assert_eq!(f.last().r#type, "LAN_HOST_PLAY");
    assert!(f.room.snapshot().playback.preparing);
}

#[test]
fn host_natural_end_resets_the_next_play_even_when_catalog_duration_is_longer() {
    let mut f = Fixture::new();
    let generation = f.playing();
    f.set_time(31_000.0);
    f.request("host", finished(&f, generation));
    let state = f.room.snapshot();
    assert!(!state.playback.playing);
    assert_eq!(state.playback.position_seconds, 0.0);
    assert!(state
        .members
        .iter()
        .all(|peer| !peer.ready && !peer.output_ready));
    assert_eq!(last_scheduled_kind(&f), "PAUSE");
    f.request("host", play_message("PLAY_PAUSE", &f.song, None));
    let playback = f.room.snapshot().playback;
    assert_eq!(playback.position_seconds, 0.0);
    f.finish(playback.revision);
    assert_eq!(last_scheduled_kind(&f), "PLAY");
}

#[test]
fn natural_advance_notifies_guest_timers_before_loading_and_rejects_old_boundaries() {
    let mut f = Fixture::new();
    let generation = f.playing();
    let next = track("netease", "2");
    let end = LanMessage {
        track: Some(LanTrack {
            media_uri: Some("/local/path".to_owned()),
            ..next.clone()
        }),
        last_in_playlist: Some(false),
        ..finished(&f, generation)
    };
    f.sent.clear();
    f.request("member", end.clone());
    f.request(
        "host",
        LanMessage {
            revision: Some(0),
            ..end.clone()
        },
    );
    f.request(
        "host",
        LanMessage {
            revision: None,
            ..end.clone()
        },
    );
    assert!(f.messages("LAN_TRACK_BOUNDARY").is_empty());
    f.request("host", end.clone());
    let boundary = f
        .sent
        .iter()
        .position(|(peer, message)| peer == "member" && message.r#type == "LAN_TRACK_BOUNDARY")
        .unwrap();
    let publish = f
        .sent
        .iter()
        .position(|(_, message)| message.r#type == "LAN_HOST_PLAY")
        .unwrap();
    assert_eq!(f.sent[boundary].1.last_in_playlist, Some(false));
    assert!(boundary < publish);
    assert_eq!(f.room.snapshot().playback.track.as_ref(), Some(&next));
    f.request("host", end);
    assert_eq!(f.recipients("LAN_TRACK_BOUNDARY"), ["host", "member"]);
}

#[test]
fn invalid_next_at_an_accepted_boundary_stops_on_the_finished_song() {
    let mut f = Fixture::new();
    let generation = f.playing();
    f.sent.clear();
    f.request(
        "host",
        LanMessage {
            track: Some(LanTrack {
                audio_id: "different".to_owned(),
                ..f.song.clone()
            }),
            last_in_playlist: Some(true),
            ..finished(&f, generation)
        },
    );
    let stopped = f.room.snapshot().playback;
    assert!(!stopped.playing);
    assert_eq!(stopped.track.as_ref(), Some(&f.song));
    assert!(f.messages("LAN_HOST_PLAY").is_empty());
    assert_eq!(
        f.messages("LAN_TRACK_BOUNDARY")[1].1.last_in_playlist,
        Some(true)
    );
}

#[test]
fn guest_and_stale_finished_reports_leave_the_current_playback_intact() {
    let mut f = Fixture::new();
    let generation = f.playing();
    let report = finished(&f, generation);
    f.request("member", report.clone());
    assert_eq!(f.last().code.as_deref(), Some("DENIED"));
    for invalid in [
        LanMessage {
            audio_source: Some("old-track".to_owned()),
            ..report.clone()
        },
        LanMessage {
            media_id: Some("old-media".to_owned()),
            ..report.clone()
        },
        LanMessage {
            revision: Some(0),
            ..report.clone()
        },
    ] {
        f.request("host", invalid);
    }
    assert!(f.room.snapshot().playback.playing);
    f.set_time(6000.0);
    f.request("host", LanMessage::new("PAUSE"));
    let paused = f.room.snapshot().playback;
    f.request(
        "host",
        LanMessage {
            revision: Some(paused.revision),
            ..report
        },
    );
    assert!(paused.position_seconds > 0.0);
    assert_eq!(f.room.snapshot().playback, paused);
}

#[test]
fn subsonic_requires_an_opaque_alias_before_it_can_publish_relay_audio() {
    let mut f = Fixture::new();
    f.start_source(track("subsonic", "private-media-id"));
    assert_eq!(f.last().code.as_deref(), Some("SOURCE"));
    let alias = "a".repeat(64);
    let generation = f.start_source(track("subsonic", &alias));
    f.publish(generation, Some(f.stream.clone()));
    f.finish(generation);
    let playback = f.room.snapshot().playback;
    assert_eq!(playback.track.unwrap().audio_id, alias);
    assert!(playback.playing);
}
