use neri_lanltw::{
    model::{LanMessage, LanPermissions, LanPlayback, LanTrack},
    ntp::{Estimate, LanNtpEstimator},
    policy::LanRoomPolicy,
    schedule::LanSchedule,
    timing::{
        LanAudioDuration, LanAudioTransferBudget, LanPeerLiveness, LanPeerStatus, LanPeerTiming,
    },
};
use sha2::{Digest, Sha256};

fn track() -> LanTrack {
    LanTrack {
        stable_key: "netease:1".into(),
        channel_id: "netease".into(),
        audio_id: "1".into(),
        name: "Song".into(),
        artist: "Artist".into(),
        duration_ms: 10_000,
        ..LanTrack::default()
    }
}

#[test]
fn identity_and_metadata_cannot_be_spoofed_or_unbounded() {
    let track = track();
    assert!(LanRoomPolicy::valid_identity(&track));
    for invalid in [
        LanTrack {
            stable_key: "netease:2".into(),
            ..track.clone()
        },
        LanTrack {
            channel_id: "local".into(),
            ..track.clone()
        },
    ] {
        assert!(!LanRoomPolicy::valid_identity(&invalid));
    }
    assert!(LanRoomPolicy::valid_metadata(&track));
    for invalid in [
        LanTrack {
            stable_key: String::new(),
            ..track.clone()
        },
        LanTrack {
            stable_key: "x".repeat(513),
            ..track.clone()
        },
        LanTrack {
            audio_id: String::new(),
            ..track.clone()
        },
        LanTrack {
            audio_id: "x".repeat(257),
            ..track.clone()
        },
        LanTrack {
            name: "🔥".repeat(257),
            ..track.clone()
        },
        LanTrack {
            duration_ms: -1,
            ..track.clone()
        },
    ] {
        assert!(!LanRoomPolicy::valid_metadata(&invalid));
    }
}

#[test]
fn intent_permission_matrix_and_changed_source_are_independent() {
    let all = LanPermissions::default();
    let play_only = LanPermissions { seek: false, ..all };
    let progress_only = LanPermissions {
        play_pause: false,
        ..all
    };
    for intent in ["NEXT", "SEEK", "PLAY_PAUSE"] {
        assert!(LanRoomPolicy::allowed(
            true,
            LanPermissions {
                play_pause: false,
                seek: false,
                ..all
            },
            intent,
            false
        ));
        assert!(LanRoomPolicy::allowed(false, all, intent, false));
        assert_eq!(
            LanRoomPolicy::allowed(false, play_only, intent, false),
            intent == "PLAY_PAUSE"
        );
        assert_eq!(
            LanRoomPolicy::allowed(false, progress_only, intent, false),
            intent != "PLAY_PAUSE"
        );
    }
    assert!(!LanRoomPolicy::allowed(true, all, "UNKNOWN", false));
    assert!(!LanRoomPolicy::allowed(true, all, "PLAY_PAUSE", true));
    assert!(LanRoomPolicy::allowed(false, all, "NEXT", true));
}

#[test]
fn request_position_is_authoritative_except_explicit_seek() {
    let track = track();
    let state = LanPlayback {
        track: Some(track.clone()),
        position_seconds: 4.0,
        ..LanPlayback::default()
    };
    let play = LanMessage::new("PLAY");
    let decide = |message: &LanMessage| {
        LanRoomPolicy::play(true, LanPermissions::default(), &state, 4.0, message)
    };
    assert_eq!(
        LanRoomPolicy::play(
            true,
            LanPermissions::default(),
            &LanPlayback::default(),
            4.0,
            &play
        )
        .error,
        Some("SOURCE")
    );
    for invalid in [
        LanTrack {
            channel_id: "local".into(),
            ..track.clone()
        },
        LanTrack {
            name: "x".repeat(513),
            ..track.clone()
        },
    ] {
        assert_eq!(
            decide(&LanMessage {
                track: Some(invalid),
                ..play.clone()
            })
            .error,
            Some("SOURCE")
        );
    }
    assert_eq!(
        decide(&LanMessage {
            intent: Some("BAD".into()),
            ..play.clone()
        })
        .error,
        Some("DENIED")
    );
    assert_eq!(
        decide(&LanMessage {
            track_time_seconds: Some(999.0),
            ..play.clone()
        })
        .position,
        4.0
    );
    assert_eq!(
        LanRoomPolicy::play(true, LanPermissions::default(), &state, 10.4, &play).position,
        0.0
    );
    let unknown_duration = LanTrack {
        duration_ms: 0,
        ..track.clone()
    };
    assert_eq!(
        decide(&LanMessage {
            track: Some(unknown_duration.clone()),
            ..play.clone()
        })
        .position,
        4.0
    );
    assert_eq!(
        decide(&LanMessage {
            intent: Some("NEXT".into()),
            ..play.clone()
        })
        .position,
        0.0
    );
    let seek = LanMessage {
        intent: Some("SEEK".into()),
        ..play
    };
    for invalid in [None, Some(-1.0), Some(f64::NAN), Some(f64::INFINITY)] {
        assert_eq!(
            decide(&LanMessage {
                track_time_seconds: invalid,
                ..seek.clone()
            })
            .error,
            Some("INVALID")
        );
    }
    assert_eq!(
        decide(&LanMessage {
            track_time_seconds: Some(500.0),
            ..seek.clone()
        })
        .position,
        10.0
    );
    assert_eq!(
        decide(&LanMessage {
            track: Some(unknown_duration),
            track_time_seconds: Some(30.0),
            ..seek
        })
        .position,
        30.0
    );
}

#[test]
fn volume_and_timing_reject_non_finite_inputs_and_can_return_to_zero() {
    for invalid in [
        None,
        Some(-1.0),
        Some(1.1),
        Some(f32::NAN),
        Some(f32::INFINITY),
    ] {
        assert_eq!(LanRoomPolicy::volume(invalid), None);
    }
    assert_eq!(LanRoomPolicy::volume(Some(0.0)), Some(0.0));
    assert_eq!(LanRoomPolicy::volume(Some(1.0)), Some(1.0));
    let mut timing = LanPeerTiming::default();
    for invalid in [None, Some(f64::NAN), Some(-1.0), Some(10_001.0)] {
        timing.report_rtt(invalid);
    }
    assert_eq!(timing.rtt(), 0.0);
    timing.report_rtt(Some(10.0));
    timing.report_rtt(Some(20.0));
    assert_eq!(timing.rtt(), 12.0);
    timing.report_compensation(None);
    timing.report_compensation(Some(f64::NAN));
    assert_eq!(timing.compensation(), 0.0);
    timing.report_compensation(Some(9000.0));
    assert_eq!(timing.compensation(), 5000.0);
    timing.report_compensation(Some(0.0));
    assert_eq!(timing.compensation(), 0.0);
}

#[test]
fn upstream_delay_and_compensation_order() {
    assert_eq!(LanSchedule::execution_delay(0.0, 0.0, 0.0), 400.0);
    assert_eq!(LanSchedule::execution_delay(500.0, 0.0, 0.0), 950.0);
    assert_eq!(LanSchedule::execution_delay(9000.0, 0.0, 0.0), 3000.0);
    assert_eq!(LanSchedule::execution_delay(0.0, 4000.0, 1500.0), 5700.0);
}

#[test]
fn positive_nudge_advances_only_the_deadline() {
    let plan = LanSchedule::play(1000.0, 50.0, 100, 40.0, 2000.0, 10.0);
    assert_eq!(plan.delay_ms, 810);
    assert_eq!(plan.position_seconds, 10.0);
    assert_eq!(
        LanSchedule::pause_delay(1000.0, 50.0, 100, 40.0, 2000.0),
        810
    );
}

#[test]
fn double_threshold_and_full_lateness_are_preserved() {
    let late = LanSchedule::play(1200.0, 0.0, 0, 40.0, 1000.0, 10.0);
    assert_eq!(late.delay_ms, 250);
    assert_eq!(late.position_seconds, 10.45);
    let compensated = LanSchedule::play(1000.0, 0.0, 100, 40.0, 1100.0, 10.0);
    assert_eq!(compensated.delay_ms, 0);
    assert_eq!(compensated.position_seconds, 10.0);
    assert_eq!(
        LanSchedule::play(1000.0, 0.0, 0, 0.0, 1050.0, 10.0).delay_ms,
        50
    );
}

#[test]
fn only_an_unanswered_probe_during_regular_checks_expires() {
    let mut peer = LanPeerLiveness::new(15_000.0);
    assert_eq!(peer.check(2500.0, 0.0), LanPeerStatus::Healthy);
    assert_eq!(peer.check(90_000.0, 0.0), LanPeerStatus::Probe);
    assert_eq!(peer.check(92_500.0, 0.0), LanPeerStatus::Healthy);
    assert_eq!(peer.check(95_000.0, 0.0), LanPeerStatus::Expired);
}

#[test]
fn sleep_during_an_outstanding_probe_starts_a_fresh_response_window() {
    let mut peer = LanPeerLiveness::new(15_000.0);
    assert_eq!(peer.check(20_000.0, 0.0), LanPeerStatus::Probe);
    assert_eq!(peer.check(90_000.0, 0.0), LanPeerStatus::Probe);
    assert_eq!(peer.check(92_500.0, 90_010.0), LanPeerStatus::Healthy);
    assert_eq!(peer.check(110_000.0, 90_010.0), LanPeerStatus::Probe);
    assert_eq!(peer.check(112_500.0, 110_500.0), LanPeerStatus::Healthy);
}

#[test]
fn only_new_valid_bytes_advance_the_active_peers_idle_budget() {
    let mut budget = LanAudioTransferBudget::new(0.0, ["a".into(), "b".into()]);
    for (id, bytes, total) in [
        ("a", -1, 100),
        ("a", 1, -1),
        ("a", 101, 100),
        ("other", 1, 100),
    ] {
        assert!(!budget.report(id, bytes, total, 1000.0));
    }
    assert!(budget.report("a", 10, 0, 20_000.0));
    assert_eq!(budget.deadline(), 30_000.0);
    budget.ready("b");
    assert_eq!(budget.deadline(), 50_000.0);
    assert!(!budget.report("a", 10, 100, 40_000.0));
    assert!(budget.report("a", 11, 100, 49_000.0));
    assert_eq!(budget.deadline(), 79_000.0);
    budget.ready("a");
    assert_eq!(budget.deadline(), 300_000.0);
}

#[test]
fn late_progress_cannot_revive_an_expired_transfer() {
    let mut budget = LanAudioTransferBudget::new(0.0, ["a".into()]);
    assert!(!budget.report("a", 10, 100, 30_000.0));
    assert_eq!(budget.deadline(), 30_000.0);
}

#[test]
fn rejects_thirty_second_preview_and_wrong_version() {
    for (expected, actual, matches) in [
        (279_000, 30_000, false),
        (279_000, 193_097, false),
        (193_000, 193_097, true),
        (0, 193_097, true),
        (193_000, 0, false),
        (10_000, 10_500, true),
    ] {
        assert_eq!(LanAudioDuration::matches(expected, actual), matches);
    }
}

fn probe(group: i32, index: i32, t0: f64, t1: f64, t2: f64) -> LanMessage {
    LanMessage {
        probe_group_id: Some(group),
        probe_group_index: Some(index),
        t0: Some(t0),
        t1: Some(t1),
        t2: Some(t2),
        ..LanMessage::new("NTP_RESPONSE")
    }
}

#[test]
fn matches_every_probe_in_the_seeded_beatsync_corpus() {
    let mut estimator = LanNtpEstimator::default();
    let mut digest = Sha256::new();
    let mut hashes = include_str!(concat!(
        env!("NERI_CORE_DIR"),
        "/fixtures/clock/ntp-corpus.tsv"
    ))
    .lines()
    .skip(1);
    let mut seed = 0x4c414e34u32;
    let mut draw = |bound: u32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from((seed >> 8) % bound)
    };
    for group in 0..2048 {
        if group % 257 == 0 {
            estimator.reset();
        }
        let transit = (draw(3201) - 1600.0) / 8.0;
        let drift = (draw(97) - 48.0) / 8.0;
        let first_rtt = draw(241) / 8.0;
        let second_rtt = if group % 13 == 0 {
            first_rtt
        } else {
            draw(241) / 8.0
        };
        for (index, (transit, rtt)) in [(transit, first_rtt), (transit + drift, second_rtt)]
            .into_iter()
            .enumerate()
        {
            let t0 = 1000.0 + f64::from(group) * 60.0 + index as f64 * 25.0;
            let t1 = t0 + transit;
            match estimator.response(
                &probe(group, index as i32, t0, t1, t1 + 1.0),
                t0 + rtt + 1.0,
            ) {
                None => digest.update([0]),
                Some(result) => {
                    digest.update([if result.synced { 2 } else { 1 }]);
                    digest.update(result.offset.to_be_bytes());
                    digest.update(result.rtt.to_be_bytes());
                }
            }
        }
        if (group + 1) % 256 == 0 {
            assert_eq!(
                format!("{group}\t{:x}", digest.finalize_reset()),
                hashes.next().unwrap()
            );
        }
    }
    assert!(hashes.next().is_none());
}

#[test]
fn matches_frozen_beatsync_response_trace() {
    let mut estimator = LanNtpEstimator::default();
    for (index, row) in include_str!(concat!(
        env!("NERI_CORE_DIR"),
        "/fixtures/clock/ntp-trace.tsv"
    ))
    .lines()
    .skip(1)
    .enumerate()
    {
        if row == "reset" {
            estimator.reset();
            continue;
        }
        let fields: Vec<_> = row.split('\t').collect();
        let number = |i: usize| fields[i].parse::<f64>().unwrap();
        let packet = probe(
            fields[0].parse().unwrap(),
            fields[1].parse().unwrap(),
            number(2),
            number(3),
            number(4),
        );
        let result = estimator.response(&packet, number(5));
        if fields.len() == 6 {
            assert!(result.is_none(), "trace line {}", index + 2);
        } else {
            let result = result.unwrap();
            assert!(
                (result.offset - number(6)).abs() <= 1e-6,
                "trace line {}",
                index + 2
            );
            assert!(
                (result.rtt - number(7)).abs() <= 1e-6,
                "trace line {}",
                index + 2
            );
            assert_eq!(result.synced, fields[8].parse::<bool>().unwrap());
        }
    }
}

#[test]
fn only_a_second_probe_with_the_expected_index_completes_the_pair() {
    let mut estimator = LanNtpEstimator::default();
    let first = probe(9, 0, 100.0, 123.0, 124.0);
    let second = probe(9, 1, 125.0, 148.0, 149.0);
    assert_eq!(estimator.response(&first, 111.0), None);
    for invalid in [
        LanMessage {
            probe_group_index: Some(2),
            ..second.clone()
        },
        LanMessage {
            probe_group_id: None,
            ..second.clone()
        },
        LanMessage {
            probe_group_index: None,
            ..second.clone()
        },
        LanMessage {
            t0: None,
            ..second.clone()
        },
        LanMessage {
            t1: None,
            ..second.clone()
        },
        LanMessage {
            t1: Some(f64::NAN),
            ..second.clone()
        },
        LanMessage {
            t2: None,
            ..second.clone()
        },
        LanMessage {
            t2: Some(147.0),
            ..second.clone()
        },
    ] {
        assert_eq!(estimator.response(&invalid, 136.0), None);
    }
    assert_eq!(estimator.response(&second, f64::INFINITY), None);
    assert_eq!(
        estimator.response(&second, 136.0),
        Some(Estimate {
            offset: 18.0,
            rtt: 10.0,
            synced: false
        })
    );
    estimator.close();
    assert_eq!(estimator.response(&first, 111.0), None);
    assert_eq!(estimator.response(&second, 136.0), None);
}

#[test]
fn finite_rtts_still_have_a_finite_mean_when_their_sum_overflows() {
    let mut estimator = LanNtpEstimator::default();
    for group in 0..3 {
        assert_eq!(
            estimator.response(&probe(group, 0, 0.0, 0.0, 0.0), 1e308),
            None
        );
        assert_eq!(
            estimator
                .response(&probe(group, 1, 25.0, 25.0, 25.0), 1e308)
                .unwrap()
                .rtt,
            1e308
        );
    }
}

#[test]
fn converges_after_sixteen_valid_pairs_and_drops_negative_rtt() {
    let mut estimator = LanNtpEstimator::default();
    for group in 0..20 {
        let t0 = f64::from(group) * 50.0 + 1000.0;
        assert_eq!(
            estimator.response(&probe(group, 0, t0, t0 + 55.0, t0 + 56.0), t0 + 11.0),
            None
        );
        assert_eq!(
            estimator.response(&probe(group, 1, t0 + 25.0, t0 + 80.0, t0 + 81.0), t0 + 36.0),
            Some(Estimate {
                offset: 50.0,
                rtt: 10.0,
                synced: group >= 15
            })
        );
    }
    estimator.reset();
    assert_eq!(
        estimator.response(&probe(30, 0, 1000.0, 1055.0, 1065.0), 1008.0),
        None
    );
    assert_eq!(
        estimator.response(&probe(30, 1, 1025.0, 1080.0, 1090.0), 1033.0),
        None
    );
    assert_eq!(estimator.response(&probe(99, 1, 0.0, 1.0, 2.0), 3.0), None);
}
