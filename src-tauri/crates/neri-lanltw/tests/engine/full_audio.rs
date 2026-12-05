use neri_lanltw::codec::decode;

use super::*;

struct CompleteAudio {
    fixture: Fixture,
    generation: i64,
}

impl CompleteAudio {
    fn new() -> Self {
        let mut fixture = Fixture::new();
        fixture.set_time(0.0);
        fixture.stream.byte_length = Some(4_000_000);
        fixture.stream.sha256 = Some("a".repeat(64));
        let generation = fixture.start_source(fixture.song.clone());
        Self {
            fixture,
            generation,
        }
    }

    fn start_complete_source(&mut self) {
        let generation = self.generation;
        let message = decode(&format!(r#"{{"type":"LAN_SOURCE_PREPARING","loadGeneration":{generation},"completeAudio":true}}"#)).unwrap();
        self.fixture.request("host", message);
    }

    fn publish_complete(&mut self) {
        self.start_complete_source();
        self.fixture
            .publish(self.generation, Some(self.fixture.stream.clone()));
    }

    fn progress(
        &mut self,
        peer: &str,
        time: f64,
        bytes: i64,
        media_id: Option<&str>,
        generation: i64,
    ) {
        self.fixture.set_time(time);
        let media = media_id.map_or_else(String::new, |id| format!(r#""mediaId":"{id}","#));
        let message = decode(&format!(
            r#"{{"type":"LAN_TRANSFER_PROGRESS",{media}"loadGeneration":{generation},"receivedBytes":{bytes},"totalBytes":4000000}}"#
        )).unwrap();
        self.fixture.request(peer, message);
    }

    fn ready(&mut self, peer: &str) {
        self.fixture.ready(peer, self.generation);
    }

    fn tick(&mut self, time: f64) {
        self.fixture.set_time(time);
        for peer in ["host", "member"] {
            self.fixture.room.observe(peer, Some(0.0), Some(0.0));
        }
        self.fixture.tick(time);
    }

    fn preparing(&self) -> bool {
        self.fixture.room.snapshot().playback.preparing
    }

    fn timed_out(&self) -> bool {
        self.fixture.error("LOAD_TIMEOUT")
    }
}

#[test]
fn complete_host_preparation_keeps_making_progress_beyond_the_legacy_source_timeout() {
    let mut f = CompleteAudio::new();
    f.start_complete_source();
    f.progress("host", 20_000.0, 1000, None, f.generation);
    f.progress("host", 40_000.0, 2000, None, f.generation);
    f.tick(46_000.0);
    assert!(f.preparing());
    assert!(!f.timed_out());
    f.tick(70_001.0);
    assert!(!f.preparing());
    assert!(f.timed_out());
}

#[test]
fn repeated_byte_counts_do_not_keep_a_stalled_source_alive() {
    let mut f = CompleteAudio::new();
    f.start_complete_source();
    f.progress("host", 10_000.0, 1000, None, f.generation);
    f.progress("host", 30_000.0, 1000, None, f.generation);
    f.tick(40_001.0);
    assert!(!f.preparing());
    assert!(f.timed_out());
}

#[test]
fn continuous_new_bytes_cannot_extend_the_five_minute_total_preparation_budget() {
    let mut f = CompleteAudio::new();
    f.start_complete_source();
    for step in 1..=14 {
        f.progress(
            "host",
            f64::from(step) * 20_000.0,
            i64::from(step) * 1000,
            None,
            f.generation,
        );
    }
    f.tick(299_000.0);
    assert!(f.preparing());
    f.tick(300_001.0);
    assert!(!f.preparing());
    assert!(f.timed_out());
}

#[test]
fn complete_member_downloads_can_advance_past_the_legacy_buffering_timeout() {
    let mut f = CompleteAudio::new();
    f.publish_complete();
    f.ready("host");
    f.progress("member", 20_000.0, 1000, Some(MEDIA_ID), f.generation);
    f.progress("member", 40_000.0, 2000, Some(MEDIA_ID), f.generation);
    f.tick(46_000.0);
    assert!(f.preparing());
    f.ready("member");
    assert_eq!(f.fixture.recipients("LAN_ARM_PLAYBACK"), ["host", "member"]);
    assert!(!f.timed_out());
}

#[test]
fn output_arming_keeps_its_thirty_second_timeout_despite_further_transfer_reports() {
    let mut f = CompleteAudio::new();
    f.publish_complete();
    f.ready("host");
    f.ready("member");
    assert_eq!(f.fixture.recipients("LAN_ARM_PLAYBACK"), ["host", "member"]);
    f.progress("member", 29_000.0, 1000, Some(MEDIA_ID), f.generation);
    f.tick(30_001.0);
    assert!(!f.preparing());
    assert!(f.timed_out());
}

#[test]
fn legacy_descriptors_retain_their_existing_buffering_timeout() {
    let mut f = CompleteAudio::new();
    f.fixture.publish(
        f.generation,
        Some(LanStreamResource {
            sha256: None,
            ..f.fixture.stream.clone()
        }),
    );
    f.progress("member", 20_000.0, 1000, Some(MEDIA_ID), f.generation);
    f.tick(30_001.0);
    assert!(!f.preparing());
    assert!(f.timed_out());
}

#[test]
fn stale_generations_and_wrong_media_cannot_keep_a_complete_download_alive() {
    let mut f = CompleteAudio::new();
    f.publish_complete();
    f.ready("host");
    f.progress("member", 20_000.0, 1000, Some("wrong-media"), f.generation);
    f.progress("member", 25_000.0, 2000, Some(MEDIA_ID), f.generation - 1);
    f.tick(30_001.0);
    assert!(!f.preparing());
}

#[test]
fn late_ready_cannot_revive_an_expired_complete_download_before_the_next_tick() {
    let mut f = CompleteAudio::new();
    f.publish_complete();
    f.ready("host");
    f.fixture.set_time(30_001.0);
    f.ready("member");
    assert!(!f.preparing());
    assert!(f.timed_out());
    assert!(f.fixture.messages("LAN_ARM_PLAYBACK").is_empty());
}

#[test]
fn a_late_source_publication_cannot_start_a_new_budget_after_the_source_budget_expired() {
    let mut f = CompleteAudio::new();
    f.start_complete_source();
    f.fixture.set_time(30_001.0);
    f.fixture
        .publish(f.generation, Some(f.fixture.stream.clone()));
    assert!(!f.preparing());
    assert!(f.timed_out());
    assert!(f.fixture.loads().is_empty());
}

#[test]
fn duplicate_source_markers_cannot_restart_the_idle_budget() {
    let mut f = CompleteAudio::new();
    f.start_complete_source();
    f.fixture.set_time(25_000.0);
    f.start_complete_source();
    f.tick(30_001.0);
    assert!(!f.preparing());
}

#[test]
fn missing_counters_and_foreign_source_progress_do_not_advance_the_source_budget() {
    let mut f = CompleteAudio::new();
    f.start_complete_source();
    f.progress("member", 1000.0, 1000, None, f.generation);
    f.progress("host", 2000.0, 1000, Some("foreign-media"), f.generation);
    for (received_bytes, total_bytes) in [(None, Some(4_000_000)), (Some(1_000), None)] {
        f.fixture.request(
            "host",
            LanMessage {
                load_generation: Some(f.generation),
                received_bytes,
                total_bytes,
                ..LanMessage::new("LAN_TRANSFER_PROGRESS")
            },
        );
    }
    f.tick(30_001.0);
    assert!(!f.preparing());
    assert!(f
        .fixture
        .room
        .snapshot()
        .members
        .iter()
        .all(|peer| peer.received_bytes == 0));
}

#[test]
fn invalid_source_preparation_markers_leave_the_legacy_timeout_intact() {
    let mut f = CompleteAudio::new();
    for (generation, complete) in [(f.generation - 1, true), (f.generation, false)] {
        f.fixture.request(
            "host",
            LanMessage {
                load_generation: Some(generation),
                complete_audio: Some(complete),
                ..LanMessage::new("LAN_SOURCE_PREPARING")
            },
        );
    }
    f.tick(31_000.0);
    assert!(f.preparing());
    f.tick(45_001.0);
    assert!(!f.preparing());
}
