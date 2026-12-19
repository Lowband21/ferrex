use ferrex_remote_core::{
    follow::{Act, Lead, PartyFollower, Sample},
    party::PartyHealth,
    wire::{PlaybackTimeline, Rendering},
};
use uuid::Uuid;

fn target(position_us: u64, play: bool) -> PlaybackTimeline {
    PlaybackTimeline {
        clock_id: Uuid::from_u128(1),
        anchor_us: 0,
        position_us,
        rate_ppm: if play { 1_000_000 } else { 0 },
    }
}

fn sample(
    t: u64,
    position_us: u64,
    rendering: Rendering,
    rate_ppm: i32,
) -> Sample {
    Sample {
        requested_us: t.saturating_sub(2_000),
        server_us: t,
        position_us,
        rendering,
        rate_ppm,
        uncertainty_us: 1_000,
    }
}

#[test]
fn four_clocks_catch_a_running_party_then_hold_alignment_through_drift_pause_and_seek()
 {
    // Independent renderers with unlike seek latency, clock phase, rate error
    // and frame cadence. Samples are taken from the simulated decoder, never
    // from the target. Count actual corrections over two minutes of playback.
    for (latency, drift, frame) in [
        (60_000, 0, 41_667),
        (210_000, -850, 1_000),
        (430_000, 950, 1_000),
        (120_000, -250, 20_000),
    ] {
        let mut timeline = target(50_000_000, true);
        let mut follower =
            PartyFollower::new(timeline, Lead::seed(100_000, 80_000), true);
        let mut position = 0.0f64;
        let mut playing = false;
        let mut speed = 1_000_000;
        let mut muted = false;
        let mut ready_at = 0;
        let mut seeks = 0;
        let mut health = PartyHealth::Loading;
        let mut worst = 0;
        for t in (10_000..=130_000_000u64).step_by(10_000) {
            if playing && t > ready_at {
                position +=
                    10_000.0 * speed as f64 / 1e6 * (1.0 + drift as f64 / 1e6);
            }
            match t {
                55_000_000 => {
                    timeline = target(105_000_000, false);
                    follower.retarget(timeline);
                }
                60_000_000 => {
                    timeline = target(340_000_000, false);
                    follower.retarget(timeline);
                }
                65_000_000 => {
                    timeline = target(275_000_000, true);
                    follower.retarget(timeline);
                }
                _ => {}
            }
            let rendered = if t < ready_at {
                Rendering::Buffering
            } else if playing {
                Rendering::Playing
            } else {
                Rendering::Paused
            };
            let step = follower.advance(
                t,
                Some(sample(
                    t,
                    position as u64 / frame * frame,
                    rendered,
                    speed,
                )),
            );
            for act in step.actions {
                match act {
                    Act::Pause => playing = false,
                    Act::Play => playing = true,
                    Act::Rate { ppm } => {
                        if !muted {
                            assert!((970_000..=1_030_000).contains(&ppm));
                        }
                        speed = ppm;
                    }
                    Act::Mute => muted = true,
                    Act::Unmute => muted = false,
                    Act::Seek { position_us } => {
                        seeks += 1;
                        position = position_us as f64;
                        ready_at = t + latency;
                    }
                    Act::Done { .. } => unreachable!(),
                }
            }
            if let Some(value) = step.report {
                health = value;
            }
            if (10_000_000..55_000_000).contains(&t) || t >= 70_000_000 {
                assert!(!muted && playing);
                worst = worst
                    .max((position as u64).abs_diff(timeline.position_at(t)));
            }
            if (62_000_000..65_000_000).contains(&t) {
                assert!(!playing && !muted && position as u64 == 340_000_000);
            }
        }
        assert!(
            worst < 100_000,
            "latency {latency}, worst {worst}, seeks {seeks}"
        );
        assert!(seeks <= 6, "latency {latency} issued {seeks} seeks");
        assert!(matches!(
            health,
            PartyHealth::Ready
                | PartyHealth::BestEffort
                | PartyHealth::Aligning
        ));
    }
}

#[test]
fn stale_and_timer_only_observations_cannot_earn_or_keep_readiness() {
    let mut follower =
        PartyFollower::new(target(20_000_000, true), Lead::default(), true);
    let old = sample(100_000, 0, Rendering::Paused, 1_000_000);
    let start = follower.advance(100_000, Some(old));
    assert!(start.actions.contains(&Act::Mute));
    assert_eq!(start.report, Some(PartyHealth::Aligning));
    for t in (200_000..6_100_000).step_by(10_000) {
        let step = follower.advance(t, Some(old));
        assert!(!matches!(
            step.report,
            Some(PartyHealth::Ready | PartyHealth::BestEffort)
        ));
    }
    let fallback = follower.advance(6_100_000, None);
    assert!(fallback.actions.contains(&Act::Unmute));
    assert!(fallback.actions.contains(&Act::Rate { ppm: 1_000_000 }));
    follower.retarget(target(0, false));
    let s = sample(6_300_000, 0, Rendering::Paused, 1_000_000);
    assert_ne!(
        follower.advance(s.server_us, Some(s)).report,
        Some(PartyHealth::Ready)
    );
    assert_eq!(
        follower.advance(8_500_000, None).report,
        Some(PartyHealth::Buffering)
    );
}

#[test]
fn coarse_player_uses_its_observed_position_without_speed_or_proof_claims() {
    let mut follower =
        PartyFollower::new(target(42_000_000, true), Lead::default(), false);
    let mut position = 0;
    let mut health = PartyHealth::Loading;
    for t in (100_000..2_000_000).step_by(100_000) {
        let step = follower.advance(
            t,
            Some(sample(t, position, Rendering::Playing, 1_000_000)),
        );
        for act in step.actions {
            let Act::Seek { position_us } = act else {
                panic!("unsupported {act:?}")
            };
            position = position_us;
        }
        if let Some(h) = step.report {
            health = h
        }
        position += 100_000;
    }
    assert_eq!(position, 44_000_000);
    assert_eq!(health, PartyHealth::BestEffort);
}

#[test]
fn a_delayed_pause_gets_one_precise_seek_without_chasing_frame_rounding() {
    let mut follower =
        PartyFollower::new(target(30_000_000, false), Lead::default(), true);
    let moving = sample(200_000, 30_020_000, Rendering::Playing, 1_000_000);
    let first = follower.advance(moving.server_us, Some(moving));
    assert_eq!(first.actions, [Act::Pause]);
    let parked = sample(500_000, 30_071_000, Rendering::Paused, 0);
    let landed = follower.advance(parked.server_us, Some(parked));
    assert_eq!(
        landed.actions,
        [Act::Seek {
            position_us: 30_000_000
        }]
    );
    // Simulate a 24 fps decoder parked on the preceding frame, for far
    // longer than the seek cooldown. A seek cannot improve that position.
    for t in (550_000..12_000_000u64).step_by(50_000) {
        let actual = sample(t, 29_959_000, Rendering::Paused, 0);
        assert!(follower.advance(t, Some(actual)).actions.is_empty());
    }
}

#[test]
fn unstable_precision_cannot_flood_the_room_or_hide_a_real_buffering_event() {
    let timeline = target(0, true);
    let mut follower = PartyFollower::new(timeline, Lead::default(), true);
    let mut changes = Vec::new();
    for t in (100_000..15_000_000u64).step_by(10_000) {
        // A stable frame clock within 1 ms of the proof boundary. Timing
        // alternates between provable and uncertain twice a second.
        let offset = if t >= 12_000_000 || (t / 450_000) % 2 == 0 {
            14_500
        } else {
            15_500
        };
        let read = sample(t, t - offset, Rendering::Playing, 1_000_000);
        let update = follower.advance(t, Some(read));
        if let Some(report) = update.report {
            changes.push(report);
        }
        assert!(update.actions.is_empty());
    }
    assert!(changes.len() <= 5, "status chatter: {changes:?}");
    assert_eq!(changes.last(), Some(&PartyHealth::Ready));
    assert_eq!(
        follower.buffering(15_000_000, 14_999_000).report,
        Some(PartyHealth::Buffering)
    );
    assert!(follower.buffering(15_020_000, 15_019_000).report.is_none());
    assert!(follower.advance(15_030_000, None).report.is_none());
}
