use ferrex_remote_core::{
    follow::{Act, Lead, PartyFollower, Sample},
    party::PartyHealth,
    timeline::ClockSync,
    wire::{PlaybackTimeline, Rendering},
};
use std::collections::VecDeque;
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
                    Act::Pace { .. } | Act::Done { .. } => unreachable!(),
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
    let mut restored = Vec::new();
    for t in (200_000..6_100_000).step_by(10_000) {
        let step = follower.advance(t, Some(old));
        if !step.actions.is_empty() {
            assert!(
                t <= 1_100_000,
                "unverified acquisition must give up quickly"
            );
            restored.extend(step.actions);
        }
        assert!(!matches!(
            step.report,
            Some(PartyHealth::Ready | PartyHealth::BestEffort)
        ));
    }
    assert_eq!(restored, [Act::Rate { ppm: 1_000_000 }, Act::Unmute]);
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
fn repeated_stalls_and_unreliable_clocks_never_chase_the_live_position() {
    let timeline = target(20_000_000, true);
    let mut follower = PartyFollower::new(timeline, Lead::default(), true);
    let mut position = timeline.position_us;
    let mut health = None;
    for t in (50_000..=20_000_000u64).step_by(50_000) {
        // Alternating short bursts of playback, starvation with and without
        // a position, and a decoder which says Playing on a frozen frame.
        let starved = t <= 10_000_000 && t % 2_000_000 >= 1_300_000;
        if !starved && !(10_000_000..13_000_000).contains(&t) {
            position += 50_000;
        }
        let step = if starved && t % 100_000 == 0 {
            follower.buffering(t, t - 2_000)
        } else {
            let mut read = sample(
                t,
                position,
                if starved {
                    Rendering::Buffering
                } else {
                    Rendering::Playing
                },
                1_000_000,
            );
            if t >= 13_000_000 {
                read.uncertainty_us = 260_000;
            }
            follower.advance(t, Some(read))
        };
        assert!(
            step.actions.is_empty(),
            "interruption at {t}: {:?}",
            step.actions
        );
        health = step.report.or(health);
    }
    assert_eq!(health, Some(PartyHealth::BestEffort));
    assert!(timeline.position_at(20_000_000) > position + 5_000_000);

    // Travel returns but only two seconds are buffered. Wait for a real
    // refill, then simulate the decoder's 200 ms seek cost.
    let mut jumps = 0;
    let mut resume_at = 0;
    for t in (20_050_000..=32_000_000u64).step_by(50_000) {
        let state = if t <= resume_at {
            Rendering::Buffering
        } else {
            position += 50_000;
            Rendering::Playing
        };
        let buffered = if t < 25_000_000 { 2_000_000 } else { 8_000_000 };
        let step = follower.advance_with_buffer(
            t,
            Some(sample(t, position, state, 1_000_000)),
            Some(buffered),
        );
        for action in step.actions {
            let Act::Seek { position_us } = action else {
                panic!("interrupted: {action:?}")
            };
            assert!(t >= 25_000_000);
            jumps += 1;
            position = position_us;
            resume_at = t + 200_000;
        }
        health = step.report.or(health);
    }
    assert_eq!(jumps, 1);
    assert_eq!(position, timeline.position_at(32_000_000));
    assert_eq!(health, Some(PartyHealth::Ready));
}

#[test]
fn a_struggling_output_drops_its_rate_trim_then_recovers_without_a_jump() {
    let timeline = target(5_000_000, true);
    let mut follower = PartyFollower::new(timeline, Lead::default(), true);
    let mut position = 4_900_000;
    let mut rate = 1_000_000;
    let mut trims = 0;
    for t in (50_000..=36_000_000u64).step_by(50_000) {
        let step = if t == 1_000_000 {
            // Stop borrowing from the dwindling buffer before it runs dry.
            assert!(rate > 1_000_000);
            position += rate as u64 / 20;
            follower.advance_with_buffer(
                t,
                Some(sample(t, position, Rendering::Playing, rate)),
                Some(200_000),
            )
        } else if (1_050_000..1_450_000).contains(&t) {
            follower.buffering(t, t - 1_000)
        } else {
            position += rate as u64 / 20;
            follower
                .advance(t, Some(sample(t, position, Rendering::Playing, rate)))
        };
        for action in step.actions {
            let Act::Rate { ppm } = action else {
                panic!("audible interruption: {action:?}")
            };
            assert!((1_000_000..=1_030_000).contains(&ppm));
            if ppm > 1_000_000 {
                trims += 1;
            }
            rate = ppm;
        }
        if (1_000_000..4_450_000).contains(&t) {
            assert_eq!(rate, 1_000_000);
        }
    }
    assert!(trims >= 2);
    assert!(timeline.position_at(36_000_000).abs_diff(position) < 40_000);
    assert_eq!(rate, 1_000_000);
}

/// As a TV did with a surround film: Android put the sound on an output that
/// ignores speed. The player only believed that it ran faster during a trim,
/// and then waited for the sound. Its clock was 38 ppm slow.
#[test]
fn an_output_that_ignores_its_speed_is_not_nudged_all_through_a_film() {
    for behind in [72_000, 160_000] {
        let timeline = target(5_000_000, true);
        let mut follower = PartyFollower::new(timeline, Lead::default(), true);
        let mut sound = (5_000_000 - behind) as f64;
        let mut reported = sound;
        let mut rate = 1_000_000;
        let mut trims = Vec::new();
        for t in (20_000..=1_200_000_000u64).step_by(20_000) {
            sound += 20_000.0 * (1.0 - 38e-6);
            reported = if rate == 1_000_000 {
                reported.max(sound)
            } else {
                reported + 20_000.0 * rate as f64 / 1e6
            };
            let read = sample(t, reported as u64, Rendering::Playing, rate);
            let step = follower.advance(t, Some(read));
            for action in step.actions {
                let Act::Rate { ppm } = action else {
                    panic!("audible interruption: {action:?}")
                };
                if ppm != 1_000_000 {
                    trims.push(t);
                }
                rate = ppm;
            }
        }
        assert_eq!(trims.len(), 2, "{behind} behind: {trims:?}");
        assert!(trims[1] < 12_000_000, "{behind} behind: {trims:?}");
        assert_eq!(rate, 1_000_000);
    }
}

/// Such an output, and a film that takes long to load after a jump. The first
/// jump lands as late as it took longer than expected. The next one knows.
#[test]
fn a_jump_that_lands_late_is_not_repeated_all_through_a_film() {
    for fine in [true, false] {
        let timeline = target(5_000_000, true);
        let mut follower = PartyFollower::new(timeline, Lead::default(), fine);
        let mut sound = 4_100_000.0f64;
        let mut ready_at = 0;
        let mut jumps = Vec::new();
        for t in (20_000..=1_200_000_000u64).step_by(20_000) {
            let playing = t >= ready_at;
            if playing {
                sound += 20_000.0;
            }
            let rendering = if playing {
                Rendering::Playing
            } else {
                Rendering::Buffering
            };
            let read = sample(t, sound as u64, rendering, 1_000_000);
            for action in follower.advance(t, Some(read)).actions {
                if let Act::Seek { position_us } = action {
                    sound = position_us as f64;
                    ready_at = t + 1_400_000;
                    jumps.push(t);
                }
            }
        }
        assert_eq!(jumps.len(), 2, "fine {fine}: {jumps:?}");
        let off = timeline.position_at(1_200_000_000) as f64 - sound;
        assert!(off.abs() < 100_000.0, "fine {fine}: {off} us off");
    }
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

#[test]
fn forward_keyframes_wait_for_the_room_and_resume_once_on_the_actual_frame() {
    // The requested time falls between random access points. Model two
    // demuxers and the cost of reloading a decoder, including fresh samples
    // arriving during preroll and a short delay before sound starts.
    for (gop, reload, playing) in [
        (1_000_000u64, 140_000, false),
        (6_000_000, 620_000, true),
        (10_000_000, 1_200_000, false),
    ] {
        let timeline = target(15_500_000, true);
        let mut follower = PartyFollower::keyframes(timeline);
        let mut position = 12_000_000u64;
        let mut moving = playing;
        let mut ready = 0;
        let mut health = PartyHealth::Loading;
        let (mut jumps, mut pauses, mut starts) = (0, 0, 0);
        for t in (20_000..=45_000_000u64).step_by(20_000) {
            let state = if t < ready {
                Rendering::Buffering
            } else if moving {
                position += 20_000;
                Rendering::Playing
            } else {
                Rendering::Paused
            };
            let step = follower.advance_with_buffer(
                t,
                Some(sample(t, position, state, 1_000_000)),
                Some(8_000_000),
            );
            if let Some(h) = step.report {
                assert_ne!(h, PartyHealth::Ready);
                health = h;
            }
            for a in step.actions {
                match a {
                    Act::Pause => {
                        assert!(moving);
                        moving = false;
                        pauses += 1;
                    }
                    Act::Seek { position_us } => {
                        assert!(!moving && position_us > position);
                        position = position_us.div_ceil(gop) * gop;
                        ready = t + reload;
                        jumps += 1;
                    }
                    Act::Play => {
                        assert!(!moving);
                        assert!(
                            position.abs_diff(timeline.position_at(t + 80_000))
                                <= 100_000
                        );
                        starts += 1;
                        moving = true;
                        ready = t + 80_000;
                    }
                    _ => panic!("unsupported keyframe correction {a:?}"),
                }
            }
            if t >= 6_000_000 {
                assert!(
                    moving
                        && position.abs_diff(timeline.position_at(t))
                            <= 100_000
                );
            }
        }
        assert_eq!((jumps, starts, pauses), (1, 1, i32::from(playing)));
        assert_eq!(health, PartyHealth::BestEffort);
    }
}

#[test]
fn a_new_room_pause_cancels_a_hold_and_does_not_chase_the_same_keyframe() {
    let mut follower = PartyFollower::keyframes(target(15_500_000, true));
    let step = follower.advance(
        20_000,
        Some(sample(20_000, 12_000_000, Rendering::Paused, 0)),
    );
    assert!(matches!(step.actions.as_slice(), [Act::Seek { .. }]));
    // Stale reads crossing the seek cannot trigger an early start.
    assert!(
        follower
            .advance(
                100_000,
                Some(sample(21_000, 12_000_000, Rendering::Paused, 0))
            )
            .actions
            .is_empty()
    );
    assert!(
        follower
            .advance(
                500_000,
                Some(sample(500_000, 18_000_000, Rendering::Paused, 0))
            )
            .actions
            .is_empty()
    );
    follower.retarget(target(7_100_000, false));
    let paused = follower.advance(
        520_000,
        Some(sample(520_000, 18_000_000, Rendering::Paused, 0)),
    );
    assert_eq!(
        paused.actions,
        [Act::Seek {
            position_us: 7_100_000
        }]
    );
    for t in (600_000..=20_000_000).step_by(20_000) {
        let step = follower
            .advance(t, Some(sample(t, 6_000_000, Rendering::Paused, 0)));
        assert!(step.actions.is_empty(), "{step:?}");
        assert_ne!(step.report, Some(PartyHealth::Ready));
    }
    follower.retarget(target(30_000_000, true));
    let step = follower.advance(
        20_020_000,
        Some(sample(20_020_000, 6_000_000, Rendering::Paused, 0)),
    );
    assert!(
        matches!(step.actions.as_slice(), [Act::Seek { position_us }] if *position_us >= 50_000_000)
    );
}

#[test]
fn keyframe_alignment_ignores_small_jitter_and_recovers_from_a_late_decoder() {
    let timeline = target(12_000_000, true);
    let mut follower = PartyFollower::keyframes(timeline);
    let mut jumps = 0;
    for now in (20_000..=12_000_000).step_by(20_000) {
        let (state, gap) = match now {
            ..=2_000_000 => (Rendering::Playing, 180_000),
            ..=4_000_000 => (Rendering::Buffering, 0),
            _ => (Rendering::Playing, 2_180_000),
        };
        let pos = timeline.position_at(now) - gap;
        let step = follower.advance_with_buffer(
            now,
            Some(sample(now, pos, state, 1_000_000)),
            Some(if now < 9_000_000 { 800_000 } else { 9_000_000 }),
        );
        if !step.actions.is_empty() {
            assert!(now >= 9_000_000);
            assert!(matches!(
                step.actions.as_slice(),
                [Act::Pause, Act::Seek { position_us }] if *position_us > timeline.position_at(now)
            ));
            jumps += 1;
            break;
        }
    }
    assert_eq!(jumps, 1);
}

/// A device in a home: its crystals, its own view of the server's clock over
/// Wi-Fi, and a player that hears of a change of speed as late as Android's.
struct AtHome {
    follower: PartyFollower,
    clock: ClockSync,
    random: u64,
    /// Its clock, and the crystal of its sound, in parts of a million.
    clock_ppm: f64,
    sound_ppm: f64,
    position: f64,
    lag: u64,
    pace: VecDeque<(u64, i32)>,
    playing_at: i32,
    changes: Vec<(u64, i32)>,
    health: Option<PartyHealth>,
}

const BOOT: Uuid = Uuid::from_u128(1);

impl AtHome {
    fn new(
        seed: u64,
        error_us: i64,
        lag: u64,
        timeline: PlaybackTimeline,
    ) -> Self {
        let mut follower = PartyFollower::new(timeline, Lead::default(), true);
        follower.near(true);
        let mut home = Self {
            follower,
            clock: ClockSync::default(),
            random: seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1,
            clock_ppm: 0.0,
            sound_ppm: 0.0,
            position: (timeline.position_us as i64 - error_us) as f64,
            lag,
            pace: VecDeque::new(),
            playing_at: 0,
            changes: Vec::new(),
            health: None,
        };
        home.clock_ppm = (home.chance() - 0.5) * 100.0;
        home.sound_ppm = (home.chance() - 0.5) * 120.0;
        home
    }

    fn chance(&mut self) -> f64 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random >> 11) as f64 / (1u64 << 53) as f64
    }

    fn own_time(&self, t: u64) -> u64 {
        (t as f64 * (1.0 + self.clock_ppm / 1e6)) as u64 + 7_000_000
    }

    /// One way through a home network that others use as well.
    fn way(&mut self) -> u64 {
        let wait = -2_500.0 * (1.0 - self.chance()).ln();
        let busy = if self.chance() < 0.05 { 25_000.0 } else { 0.0 };
        (1_200.0 + wait + busy * self.chance()) as u64
    }

    /// Plays for 25 ms until `t` and steps the follower, as every client does.
    fn step(&mut self, t: u64) {
        while self.pace.front().is_some_and(|(at, _)| *at <= t) {
            self.playing_at = self.pace.pop_front().unwrap().1;
        }
        self.position += 25_000.0
            * (1.0 + (self.sound_ppm + f64::from(self.playing_at)) / 1e6);
        if t.is_multiple_of(1_000_000) {
            let (up, down) = (self.way(), self.way());
            let sent = self.own_time(t);
            let back = self.own_time(t + up + down + 50);
            self.clock.observe(BOOT, sent, t + up, t + up + 50, back);
        }
        let now = self.own_time(t);
        let Some(server) = self.clock.server_us(now) else {
            return;
        };
        let noise = (self.chance() - 0.5) * 1_500.0;
        // In whole milliseconds, as Media3 says it.
        let position = (self.position + noise) as u64 / 1_000 * 1_000;
        let step = self.follower.advance(
            server,
            Some(Sample {
                uncertainty_us: self.clock.uncertainty_us().unwrap() + 500,
                ..sample(server, position, Rendering::Playing, 1_000_000)
            }),
        );
        for action in step.actions {
            let Act::Pace { ppm } = action else {
                panic!("heard at {t}: {action:?}")
            };
            assert!(ppm.abs() <= 1_000);
            self.changes.push((t, ppm));
            self.pace.push_back((t + self.lag, ppm));
        }
        self.health = step.report.or(self.health);
    }
}

#[test]
fn screens_in_one_room_come_together_without_anything_to_hear() {
    let timeline = target(5_000_000, true);
    let mut apart = Vec::new();
    let mut changes = 0;
    for seed in 0..8 {
        // Both are within what is left alone between homes.
        let mut screens = [
            AtHome::new(2 * seed + 1, 34_000, 200_000, timeline),
            AtHome::new(2 * seed + 2, -31_000, 750_000, timeline),
        ];
        for t in (25_000..=3_600_000_000u64).step_by(25_000) {
            screens.iter_mut().for_each(|s| s.step(t));
            let [a, b] = &screens;
            let now = (a.position - b.position).abs() / 1e3;
            // They start 65 ms apart and close a millisecond a second each.
            if t == 75_000_000 {
                assert!(now < 3.0, "still {now} ms apart");
            }
            if t >= 120_000_000 && t.is_multiple_of(1_000_000) {
                apart.push(now);
            }
        }
        for screen in &screens {
            assert_eq!(screen.health, Some(PartyHealth::Ready));
            changes += screen.changes.len();
        }
    }
    apart.sort_by(f64::total_cmp);
    let at = |share: f64| apart[(apart.len() as f64 * share) as usize];
    let an_hour = changes / 16;
    eprintln!(
        "apart by {:.2} ms, 95 % within {:.2}, 99.9 % within {:.2}; {an_hour} changes of speed an hour",
        at(0.5),
        at(0.95),
        at(0.999)
    );
    assert!(at(0.5) < 1.0 && at(0.95) < 2.5 && at(0.999) < 5.0);
    assert!(an_hour < 240, "{an_hour} changes an hour");
}

#[test]
fn a_screen_elsewhere_is_left_as_it_is() {
    let timeline = target(5_000_000, true);
    let mut screen = AtHome::new(3, 30_000, 200_000, timeline);
    screen.follower.near(false);
    screen.sound_ppm = 0.0;
    for t in (25_000..=600_000_000u64).step_by(25_000) {
        screen.step(t);
    }
    assert_eq!(screen.changes, []);
    assert_eq!(screen.health, Some(PartyHealth::BestEffort));
}

#[test]
fn a_lock_lets_go_whenever_it_cannot_know_or_must_not_matter() {
    let timeline = target(5_000_000, true);
    type Trouble = fn(&mut PartyFollower, u64, Sample) -> Vec<Act>;
    let troubles: [(&str, Trouble); 6] = [
        ("the cache runs dry", |f, t, _| {
            f.buffering(t, t - 500).actions
        }),
        ("little is left in it", |f, t, s| {
            f.advance_with_buffer(t, Some(s), Some(400_000)).actions
        }),
        ("the clock is vague", |f, t, s| {
            let vague = Sample {
                uncertainty_us: 200_000,
                ..s
            };
            f.advance(t, Some(vague)).actions
        }),
        ("the other screen left", |f, t, s| {
            f.near(false);
            f.advance(t, Some(s)).actions
        }),
        ("somebody paused", |f, t, s| {
            f.retarget(target(t + 5_000_000, false));
            f.advance(t, Some(s)).actions
        }),
        ("somebody jumped", |f, t, s| {
            f.retarget(target(900_000_000, true));
            f.advance(t, Some(s)).actions
        }),
    ];
    for (what, trouble) in troubles {
        let mut follower = PartyFollower::new(timeline, Lead::default(), true);
        follower.near(true);
        let mut position = 4_980_000;
        let mut pace = 0;
        let read =
            |t, position| sample(t, position, Rendering::Playing, 1_000_000);
        for t in (25_000..=9_000_000u64).step_by(25_000) {
            position += 25_000;
            for act in follower.advance(t, Some(read(t, position))).actions {
                let Act::Pace { ppm } = act else {
                    panic!("{act:?}")
                };
                pace = ppm;
            }
        }
        assert!(pace > 500, "{what}: {pace}");
        let t = 9_025_000;
        let acts = trouble(&mut follower, t, read(t, position + 25_000));
        assert_eq!(acts.first(), Some(&Act::Pace { ppm: 0 }), "{what}");
    }
}
