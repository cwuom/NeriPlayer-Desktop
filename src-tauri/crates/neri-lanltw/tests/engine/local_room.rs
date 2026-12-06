use super::*;

#[test]
fn long_local_track_starts_when_both_devices_can_play_the_same_relay_stream() {
    let mut f = Fixture::new();
    f.leave("member");
    let song = LanTrack {
        duration_ms: 7_200_000,
        media_uri: Some("/private/audio".to_owned()),
        ..track("local", "local-song")
    };
    f.stream.mime_type = "application/octet-stream".to_owned();
    f.stream.byte_length = Some(1_100_000_000);
    let generation = f.start_source(song);
    f.publish(generation, Some(f.stream.clone()));
    let loads = f.loads();
    let original = loads.last().unwrap().1.event.as_ref().unwrap();
    assert!(original.track.as_ref().unwrap().media_uri.is_none());
    assert_eq!(original.stream_resource.as_ref(), Some(&f.stream));
    f.join("member", "Member", false, 1.0);
    f.request("member", LanMessage::new("SYNC"));
    assert_eq!(
        f.loads()
            .last()
            .unwrap()
            .1
            .event
            .as_ref()
            .unwrap()
            .stream_resource
            .as_ref(),
        Some(&f.stream)
    );
    let generation = f.room.snapshot().playback.revision;
    f.sources_ready(generation);
    f.output_ready("host", generation);
    f.output_ready("member", generation);
    assert!(f.room.snapshot().playback.playing);
    f.sent.clear();
    f.request("member", LanMessage::new("SYNC"));
    let new_loads = f.loads();
    let playback = f.room.snapshot().playback;
    assert_eq!(new_loads.len(), 2);
    assert!(new_loads.iter().all(|(_, message)| {
        let event = message.event.as_ref().unwrap();
        event.stream_resource.as_ref() == Some(&f.stream)
            && event.load_generation == Some(playback.revision)
    }));
    assert!(playback.revision > generation);
    assert!(!playback.playing);
}

#[test]
fn local_track_with_inconsistent_stable_identity_never_starts_preparation() {
    let mut f = Fixture::new();
    f.start_source(LanTrack {
        stable_key: "local:other".to_owned(),
        ..track("local", "local-song")
    });
    assert!(f.error("SOURCE"));
    assert!(!f.room.snapshot().playback.preparing);
}
