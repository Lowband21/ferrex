//! Acquisition against simulated native players with variable latency.
use ferrex_remote_core::follow::{
    Acquisition, Act, BEST_EFFORT_US, Lead, MAX_ALIGNMENT_US, SYNC_US, Sample,
};
use ferrex_remote_core::wire::{PlaybackTimeline, Rendering};
use uuid::Uuid;

const MS: u64 = 1_000;
const SECOND: u64 = 1_000_000;

#[derive(Clone, Copy)]
struct Native {
    seek: (u64, u64),
    start: (u64, u64),
    /// After a start: advance for .0, then freeze for .1 (Media3 start plateau).
    plateau: Option<(u64, u64)>,
    rate_lag: u64,
    /// Lag before returning to the nominal rate takes effect (asymmetric players).
    withdraw_lag: u64,
    noise: u64,
    uncertainty: u64,
    /// Reported position is the presented frame's timestamp (mpv), at or behind truth.
    frame: u64,
    /// Reported position runs ahead after a start or seek by .0, ramping back to
    /// the truth over .1 (Media3's mode-switch smoothing).
    start_report: ((u64, u64), u64),
    /// Each rate change resets Media3's timestamp poller: the report jumps ahead
    /// by .0, holds there (playhead mode) for up to `rate_hold`, then ramps back over .1.
    rate_report: ((u64, u64), u64),
    rate_hold: (u64, u64),
}

const DESKTOP: Native = Native {
    seek: (20 * MS, 60 * MS),
    start: (10 * MS, 30 * MS),
    plateau: None,
    rate_lag: 0,
    withdraw_lag: 0,
    noise: 300,
    uncertainty: 100,
    frame: 16_667,
    start_report: ((0, 0), 0),
    rate_report: ((0, 0), 0),
    rate_hold: (0, 0),
};
/// 24 fps media on the desktop: coarser presented-frame timestamps.
const DESKTOP_24: Native = Native {
    frame: 41_667,
    ..DESKTOP
};
const PHONE: Native = Native {
    // Measured on the phone: a start lands 446-478 ms after the request.
    seek: (250 * MS, 300 * MS),
    start: (270 * MS, 300 * MS),
    plateau: Some((120 * MS, 180 * MS)),
    // AudioTrack playback params apply to queued audio: a short, symmetric lag.
    rate_lag: 80 * MS,
    withdraw_lag: 80 * MS,
    noise: 2 * MS,
    uncertainty: 5 * MS,
    frame: 1_000,
    start_report: ((100 * MS, 160 * MS), SECOND),
    rate_report: ((20 * MS, 80 * MS), SECOND),
    rate_hold: (0, 500 * MS),
};

struct Player {
    model: Native,
    rng: u64,
    position: f64,
    playing: bool,
    ready_at: u64,
    started_at: Option<u64>,
    rate_cmd: i32,
    rate_eff: f64,
    rate_changes: Vec<(u64, f64)>,
    seeking: bool,
    muted: bool,
    /// Reported minus true position, and how fast reporting converges (per us).
    report_offset: f64,
    report_decay: f64,
    report_hold_until: u64,
}
impl Player {
    fn new(model: Native, seed: u64, position: u64) -> Self {
        Self {
            model,
            rng: seed | 1,
            position: position as f64,
            playing: false,
            ready_at: 0,
            started_at: None,
            rate_cmd: 1_000_000,
            rate_eff: 1.0,
            rate_changes: Vec::new(),
            seeking: false,
            muted: false,
            report_offset: 0.0,
            report_decay: 0.0,
            report_hold_until: 0,
        }
    }
    fn report(&mut self, (range, ramp): ((u64, u64), u64), add: bool) {
        let jump = if range.1 == 0 {
            0.0
        } else {
            self.random(range) as f64
        };
        self.report_offset = if add { self.report_offset + jump } else { jump };
        self.report_decay = if ramp == 0 {
            0.0
        } else {
            self.report_offset.abs() / ramp as f64
        };
    }
    fn random(&mut self, (low, high): (u64, u64)) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        low + self.rng % (high - low + 1)
    }
    fn advance(&mut self, now: u64, dt: u64) {
        self.rate_changes.retain(|&(at, rate)| {
            if at <= now {
                self.rate_eff = rate;
                false
            } else {
                true
            }
        });
        if now >= self.ready_at {
            self.seeking = false;
        }
        if !self.playing || now < self.ready_at {
            return;
        }
        if let (Some(started), Some((run, freeze))) =
            (self.started_at, self.model.plateau)
        {
            let since = now.saturating_sub(started);
            if since >= run && since < run + freeze {
                return;
            }
        }
        self.position += dt as f64 * self.rate_eff;
        let step = if now < self.report_hold_until {
            0.0
        } else {
            self.report_decay * dt as f64
        };
        self.report_offset = if self.report_offset > 0.0 {
            (self.report_offset - step).max(0.0)
        } else {
            (self.report_offset + step).min(0.0)
        };
    }
    fn apply(&mut self, now: u64, act: Act) {
        match act {
            Act::Mute => self.muted = true,
            Act::Unmute => self.muted = false,
            Act::Seek { position_us } => {
                self.position = position_us as f64;
                self.seeking = true;
                self.ready_at = now + self.random(self.model.seek);
                self.started_at = self.playing.then_some(self.ready_at);
                // A paused seek reports exactly; a seek while playing ramps.
                if self.playing {
                    self.report(self.model.start_report, false);
                } else {
                    self.report(((0, 0), 0), false);
                }
            }
            Act::Play if !self.playing => {
                self.playing = true;
                self.ready_at =
                    self.ready_at.max(now + self.random(self.model.start));
                self.started_at = Some(self.ready_at);
                self.report(self.model.start_report, false);
            }
            Act::Play => {}
            Act::Pause => self.playing = false,
            Act::Rate { ppm } => {
                self.rate_cmd = ppm;
                let lag = if ppm == 1_000_000 {
                    self.model.withdraw_lag
                } else {
                    self.model.rate_lag
                };
                self.rate_changes.push((now + lag, ppm as f64 / 1e6));
                self.report(self.model.rate_report, true);
                self.report_hold_until = if self.model.rate_hold.1 == 0 {
                    0
                } else {
                    now + self.random(self.model.rate_hold)
                };
            }
            Act::Pace { .. } => unreachable!("only a party keeps a pace"),
            Act::Done { .. } => {}
        }
    }
    fn sample(&mut self, now: u64) -> Sample {
        let noise = self.random((0, 2 * self.model.noise)) as f64
            - self.model.noise as f64;
        // A seek buffers; a start from pause reports Playing before it advances.
        let rendering = if !self.playing {
            Rendering::Paused
        } else if self.seeking && now < self.ready_at {
            Rendering::Buffering
        } else {
            Rendering::Playing
        };
        Sample {
            requested_us: now,
            server_us: now,
            position_us: {
                let reported = (self.position + self.report_offset + noise)
                    .max(0.0) as u64;
                reported - reported % self.model.frame
            },
            rendering,
            rate_ppm: self.rate_cmd,
            uncertainty_us: self.model.uncertainty,
        }
    }
}

struct Outcome {
    done_at: u64,
    proven: bool,
    error: u64,
}

fn leader(rate_ppm: i32) -> PlaybackTimeline {
    PlaybackTimeline {
        clock_id: Uuid::nil(),
        anchor_us: 0,
        position_us: 30 * SECOND,
        rate_ppm,
    }
}

/// Runs one acquisition; asserts the destination is only ever corrected while muted.
fn run(
    model: Native,
    seed: u64,
    lead: &mut Lead,
    mut timeline: PlaybackTimeline,
    retarget: Option<(u64, PlaybackTimeline)>,
    drift: Option<(u64, Native)>,
) -> Outcome {
    let mut player = Player::new(model, seed, 29 * SECOND);
    let mut acquisition = Acquisition::new(timeline, 0);
    let mut now = 0;
    while now < 20 * SECOND {
        if let Some((at, next)) = drift
            && now == at
        {
            player.model = next;
        }
        if let Some((at, next)) = retarget
            && now == at
        {
            timeline = next;
            acquisition.retarget(next, now);
        }
        player.advance(now, 10 * MS);
        let sample = player.sample(now);
        for act in acquisition.step(now, Some(sample), lead) {
            if std::env::var_os("ACQ_TRACE").is_some() {
                eprintln!(
                    "{:>6}ms act {act:?} err={}us pos={} rendering={:?} lead={lead:?}",
                    now / MS,
                    timeline.position_at(now) as i64 - player.position as i64,
                    sample.position_us,
                    sample.rendering
                );
            }
            if timeline.rate_ppm != 0
                && matches!(act, Act::Seek { .. } | Act::Rate { .. })
            {
                assert!(player.muted, "audible correction {act:?} at {now}");
            }
            if let Act::Done { proven } = act {
                assert!(!player.muted || timeline.rate_ppm == 0);
                let error = (timeline.position_at(now) as f64 - player.position)
                    .abs() as u64;
                return Outcome {
                    done_at: now,
                    proven,
                    error,
                };
            }
            player.apply(now, act);
        }
        now += 10 * MS;
    }
    panic!("acquisition did not finish (seed {seed})");
}

/// `budget`: (p90, max) completion time over 40 seeded runs.
fn sweep(model: Native, seed_lead: Lead, budget: (u64, u64)) -> Vec<Outcome> {
    let outcomes: Vec<_> = (1..=40)
        .map(|seed| {
            let mut lead = seed_lead;
            run(model, seed * 7919, &mut lead, leader(1_000_000), None, None)
        })
        .collect();
    let mut times: Vec<_> = outcomes.iter().map(|o| o.done_at / MS).collect();
    times.sort_unstable();
    let proven = outcomes.iter().filter(|o| o.proven).count();
    let mut errors: Vec<_> = outcomes.iter().map(|o| o.error / MS).collect();
    errors.sort_unstable();
    let summary = format!(
        "done ms p50={} p90={} max={}; proven {proven}/{}; error ms p50={} p90={} max={}",
        times[times.len() / 2],
        times[times.len() * 9 / 10],
        times[times.len() - 1],
        times.len(),
        errors[errors.len() / 2],
        errors[errors.len() * 9 / 10],
        errors[errors.len() - 1]
    );
    eprintln!("{summary}");
    assert!(times[times.len() * 9 / 10] * MS <= budget.0, "{summary}");
    for (index, outcome) in outcomes.iter().enumerate() {
        assert!(outcome.done_at <= budget.1, "seed {}: {summary}", index + 1);
        let bound = if outcome.proven {
            SYNC_US
        } else {
            MAX_ALIGNMENT_US
        };
        // Proof is judged on noisy samples; allow the sampling noise on top.
        assert!(
            outcome.error <= bound + 2 * model.noise,
            "seed {}: actual error {}us (proven {})",
            index + 1,
            outcome.error,
            outcome.proven
        );
    }
    outcomes
}

#[test]
fn desktop_like_output_keeps_close_alignment_quickly() {
    let outcomes = sweep(DESKTOP, Lead::default(), (2_500 * MS, 2_500 * MS));
    assert!(
        outcomes
            .iter()
            .all(|o| o.error <= BEST_EFFORT_US + 2 * DESKTOP.noise)
    );
    // Seeded with the platform's typical latency, the first move is quicker
    // still; seek jitter leaves some needing one short burst.
    let seeded = sweep(
        DESKTOP,
        Lead::seed(40 * MS, 40 * MS),
        (1_700 * MS, 1_700 * MS),
    );
    assert!(
        seeded
            .iter()
            .all(|o| o.error <= BEST_EFFORT_US + 2 * DESKTOP.noise)
    );
    // Film frame rates step the reported position by 42 ms, well above SYNC_US;
    // resolving the frame phase takes wider windows.
    let film = sweep(
        DESKTOP_24,
        Lead::seed(40 * MS, 40 * MS),
        (2_200 * MS, 2_500 * MS),
    );
    assert!(
        film.iter()
            .all(|o| o.error <= BEST_EFFORT_US + 2 * DESKTOP_24.noise)
    );
}

#[test]
fn phone_like_output_converges_within_the_move_budget() {
    // A slow initial settlement must leave room for fade before the minimum
    // fallback budget; measured best effort is preferable to an unverified burst.
    sweep(PHONE, Lead::default(), (3_500 * MS, 4 * SECOND));
    let seeded = sweep(
        PHONE,
        Lead::seed(460 * MS, 460 * MS),
        (3_500 * MS, 4 * SECOND),
    );
    let mut times: Vec<_> = seeded.iter().map(|o| o.done_at).collect();
    times.sort_unstable();
    assert!(times[times.len() / 2] <= 3 * SECOND, "{times:?}");
    // Measured start jitter on the phone (438-482 ms, with outliers) leaves most
    // first settles 15-50 ms out: keep measuring when another burst cannot fit.
    let jittery = Native {
        start: (250 * MS, 330 * MS),
        ..PHONE
    };
    let outcomes = sweep(
        jittery,
        Lead::seed(460 * MS, 460 * MS),
        (3_500 * MS, 4 * SECOND),
    );
    let mut errors: Vec<_> = outcomes.iter().map(|o| o.error).collect();
    errors.sort_unstable();
    assert!(
        errors[errors.len() * 9 / 10] <= BEST_EFFORT_US,
        "{errors:?}"
    );
}

#[test]
fn learned_lead_speeds_up_the_next_move_on_the_same_output() {
    let mut lead = Lead::default();
    let first = run(PHONE, 11, &mut lead, leader(1_000_000), None, None);
    let mut total = 0;
    for seed in 12..22 {
        total +=
            run(PHONE, seed, &mut lead, leader(1_000_000), None, None).done_at;
    }
    assert!(
        lead.start_us > 400 * MS && lead.settle_us > SECOND,
        "lead {lead:?}"
    );
    assert!(
        total / 10 <= first.done_at.max(3 * SECOND),
        "mean {}",
        total / 10
    );
}

#[test]
fn partial_rate_delivery_is_learned_across_moves() {
    // Observed on the phone: a rate change lands ~400 ms late but is withdrawn
    // ~140 ms late, so a timed burst delivers well under its plan.
    let asymmetric = Native {
        rate_lag: 400 * MS,
        withdraw_lag: 140 * MS,
        // Quicker reporting leaves room to measure an actual burst. Slower
        // reports now hold nominal playback inside the live-sync budget.
        start_report: ((10 * MS, 20 * MS), 200 * MS),
        rate_report: ((20 * MS, 80 * MS), 200 * MS),
        rate_hold: (0, 0),
        ..PHONE
    };
    let mut lead = Lead::seed(500 * MS, 300 * MS);
    let mut later = Vec::new();
    for seed in 1..=12u64 {
        let outcome = run(
            asymmetric,
            seed * 31,
            &mut lead,
            leader(1_000_000),
            None,
            None,
        );
        assert!(outcome.error <= MAX_ALIGNMENT_US + 2 * PHONE.noise);
        if seed > 2 {
            later.push(outcome.done_at);
        }
    }
    assert!(
        lead.rate_measured && lead.rate_gain_ppm < 900_000,
        "{lead:?}"
    );
    later.sort_unstable();
    assert!(
        later[later.len() * 9 / 10] <= 5 * SECOND,
        "later moves {later:?}"
    );
}

#[test]
fn latency_that_changes_during_acquisition_still_converges() {
    let faster = Native {
        seek: (80 * MS, 140 * MS),
        start: (40 * MS, 80 * MS),
        ..PHONE
    };
    for seed in 1..=20 {
        // Seeded from a slower medium: the lead must adapt downwards.
        let mut lead = Lead::seed(900 * MS, 600 * MS);
        let outcome = run(
            PHONE,
            seed * 104_729,
            &mut lead,
            leader(1_000_000),
            None,
            Some((SECOND, faster)),
        );
        // Two wrong latencies cost an extra correction cycle each on a smoothing player.
        assert!(
            outcome.done_at <= 8 * SECOND,
            "seed {seed}: {}",
            outcome.done_at
        );
        assert!(outcome.error <= MAX_ALIGNMENT_US + 2 * PHONE.noise);
    }
}

#[test]
fn imprecise_clock_completes_at_best_alignment_without_proof() {
    let cellular = Native {
        uncertainty: 35 * MS,
        ..PHONE
    };
    // Waiting cannot earn proof: best alignment completes as soon as it is
    // measured, and `sweep` bounds each unproven outcome by MAX_ALIGNMENT_US.
    for outcome in sweep(
        cellular,
        Lead::seed(460 * MS, 460 * MS),
        (3 * SECOND, 5 * SECOND),
    ) {
        assert!(!outcome.proven);
    }
}

#[test]
fn paused_leader_is_matched_exactly_without_muting() {
    for seed in 1..=20 {
        let mut lead = Lead::default();
        let outcome = run(PHONE, seed, &mut lead, leader(0), None, None);
        assert!(outcome.proven && outcome.error <= SYNC_US + 2 * PHONE.noise);
        assert!(outcome.done_at <= 2 * SECOND);
    }
}

#[test]
fn leader_pausing_mid_acquisition_restarts_and_restores_audio() {
    let mut lead = Lead::default();
    let paused = PlaybackTimeline {
        anchor_us: 700 * MS,
        position_us: leader(1_000_000).position_at(700 * MS),
        rate_ppm: 0,
        ..leader(1_000_000)
    };
    let outcome = run(
        PHONE,
        3,
        &mut lead,
        leader(1_000_000),
        Some((700 * MS, paused)),
        None,
    );
    assert!(outcome.proven);
}

#[test]
fn equivalent_refresh_keeps_a_finished_acquisition() {
    let timeline = leader(1_000_000);
    let mut lead = Lead::default();
    let mut acquisition = Acquisition::new(timeline, 0);
    let mut player = Player::new(DESKTOP, 5, 29 * SECOND);
    let mut now = 0;
    while !acquisition.is_done() {
        player.advance(now, 10 * MS);
        let sample = player.sample(now);
        for act in acquisition.step(now, Some(sample), &mut lead) {
            player.apply(now, act);
        }
        now += 10 * MS;
    }
    // The leader re-anchors the same timeline: no restart, no new Mute.
    acquisition.retarget(
        PlaybackTimeline {
            anchor_us: now,
            position_us: timeline.position_at(now),
            ..timeline
        },
        now,
    );
    assert!(acquisition.is_done());
    acquisition.retarget(
        PlaybackTimeline {
            anchor_us: now,
            position_us: timeline.position_at(now) + 400 * MS,
            ..timeline
        },
        now,
    );
    assert!(!acquisition.is_done());
    assert_eq!(acquisition.step(now, None, &mut lead)[0], Act::Mute);
}

/// `ACQ_TRACE=1 ACQ_MODEL=desktop|film|phone ACQ_SEED=n cargo test ... trace -- --ignored`
#[test]
#[ignore]
fn trace() {
    let model = match std::env::var("ACQ_MODEL").as_deref() {
        Ok("desktop") => DESKTOP,
        Ok("film") => DESKTOP_24,
        _ => PHONE,
    };
    let seed: u64 = std::env::var("ACQ_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3);
    let mut lead = Lead::default();
    for n in 0..3 {
        let outcome = run(
            model,
            (seed + n) * 7919,
            &mut lead,
            leader(1_000_000),
            None,
            None,
        );
        eprintln!(
            "--- done at {}ms proven {} error {}us; learned {lead:?}",
            outcome.done_at / MS,
            outcome.proven,
            outcome.error
        );
    }
}

/// Records every controller input and output for the Kotlin port's parity test.
fn recorded(
    model: Native,
    seed: u64,
    mut lead: Lead,
    mut timeline: PlaybackTimeline,
    retarget: Option<(u64, PlaybackTimeline)>,
) -> serde_json::Value {
    use serde_json::json;
    let lead_json = |l: &Lead| {
        json!({"start_us": l.start_us, "seek_us": l.seek_us,
            "settle_us": l.settle_us, "rate_gain_ppm": l.rate_gain_ppm, "start_measured": l.start_measured,
            "seek_measured": l.seek_measured, "rate_measured": l.rate_measured})
    };
    let initial = lead_json(&lead);
    let mut player = Player::new(model, seed, 29 * SECOND);
    let mut acquisition = Acquisition::new(timeline, 0);
    let mut steps = Vec::new();
    let mut now = 0;
    while now < 20 * SECOND {
        let mut step = serde_json::Map::new();
        step.insert("now_us".into(), json!(now));
        if let Some((at, next)) = retarget
            && now == at
        {
            timeline = next;
            acquisition.retarget(next, now);
            step.insert("retarget".into(), serde_json::to_value(next).unwrap());
        }
        player.advance(now, 20 * MS);
        let sample = player.sample(now);
        step.insert(
            "sample".into(),
            json!({"requested_us": sample.requested_us, "server_us": sample.server_us,
                "position_us": sample.position_us, "rendering": sample.rendering,
                "rate_ppm": sample.rate_ppm, "uncertainty_us": sample.uncertainty_us}),
        );
        let acts = acquisition.step(now, Some(sample), &mut lead);
        let done = acts.iter().any(|a| matches!(a, Act::Done { .. }));
        step.insert(
            "acts".into(),
            acts.iter()
                .map(|act| match *act {
                    Act::Mute => json!("Mute"),
                    Act::Unmute => json!("Unmute"),
                    Act::Play => json!("Play"),
                    Act::Pause => json!("Pause"),
                    Act::Seek { position_us } => json!({"Seek": position_us}),
                    Act::Rate { ppm } => json!({"Rate": ppm}),
                    Act::Pace { ppm } => json!({"Pace": ppm}),
                    Act::Done { proven } => json!({"Done": proven}),
                })
                .collect(),
        );
        for act in acts {
            player.apply(now, act);
        }
        steps.push(serde_json::Value::Object(step));
        if done {
            break;
        }
        now += 20 * MS;
    }
    json!({"lead": initial, "leader": timeline_at_start(retarget, timeline), "steps": steps, "final_lead": lead_json(&lead)})
}
fn timeline_at_start(
    retarget: Option<(u64, PlaybackTimeline)>,
    current: PlaybackTimeline,
) -> serde_json::Value {
    // The initial leader is the one constructed before any retarget.
    match retarget {
        Some(_) => serde_json::to_value(leader(1_000_000)).unwrap(),
        None => serde_json::to_value(current).unwrap(),
    }
}

// Correction-resistant native output: retain the actual measured offset in
// both ports, including the cap and a late hold whose samples disappear.
fn recorded_residual(
    error: i64,
    late: bool,
    lose_samples: bool,
) -> serde_json::Value {
    use serde_json::json;
    let timeline = leader(1_000_000);
    let mut acquisition = Acquisition::new(timeline, 0);
    let mut lead = Lead::default();
    let lead_json = |l: &Lead| {
        json!({"start_us": l.start_us, "seek_us": l.seek_us,
        "settle_us": l.settle_us, "rate_gain_ppm": l.rate_gain_ppm,
        "start_measured": l.start_measured, "seek_measured": l.seek_measured, "rate_measured": l.rate_measured})
    };
    let initial = lead_json(&lead);
    let mut steps = Vec::new();
    for now in (0..4 * SECOND).step_by(20_000) {
        if late && now > 0 && now < 1_400_000 {
            continue;
        }
        let observed = if lose_samples && now > 2 * SECOND {
            0
        } else {
            now
        };
        let s = Sample {
            requested_us: observed,
            server_us: observed,
            position_us: (timeline.position_at(observed) as i64 - error) as u64,
            rendering: Rendering::Playing,
            rate_ppm: 1_000_000,
            uncertainty_us: 100,
        };
        acquisition.retarget(timeline, now);
        let acts = acquisition.step(now, Some(s), &mut lead);
        let encoded: Vec<_> = acts
            .iter()
            .map(|a| match *a {
                Act::Mute => json!("Mute"),
                Act::Unmute => json!("Unmute"),
                Act::Play => json!("Play"),
                Act::Pause => json!("Pause"),
                Act::Seek { position_us } => json!({"Seek": position_us}),
                Act::Rate { ppm } => json!({"Rate": ppm}),
                Act::Pace { ppm } => json!({"Pace": ppm}),
                Act::Done { proven } => json!({"Done": proven}),
            })
            .collect();
        steps.push(json!({"now_us": now, "retarget": timeline,
            "sample": {"requested_us": s.requested_us, "server_us": s.server_us,
                "position_us": s.position_us, "rendering": s.rendering,
                "rate_ppm": s.rate_ppm, "uncertainty_us": s.uncertainty_us}, "acts": encoded}));
        if acquisition.is_done() {
            break;
        }
    }
    json!({"lead": initial, "leader": timeline, "steps": steps, "final_lead": lead_json(&lead)})
}

#[test]
fn kotlin_parity_fixture_is_current() {
    let paused = PlaybackTimeline {
        anchor_us: 700 * MS,
        position_us: leader(1_000_000).position_at(700 * MS),
        rate_ppm: 0,
        ..leader(1_000_000)
    };
    let cellular = Native {
        uncertainty: 35 * MS,
        ..PHONE
    };
    let fixture = serde_json::json!({
        "version": 1,
        "scenarios": {
            "desktop_default": recorded(DESKTOP, 7919, Lead::default(), leader(1_000_000), None),
            "phone_seeded": recorded(PHONE, 15_838, Lead::seed(500 * MS, 300 * MS), leader(1_000_000), None),
            "cellular_best_effort": recorded(cellular, 23_757, Lead::default(), leader(1_000_000), None),
            "cellular_seeded": recorded(cellular, 23_757, Lead::seed(460 * MS, 460 * MS), leader(1_000_000), None),
            "paused_retarget": recorded(PHONE, 3, Lead::default(), leader(1_000_000), Some((700 * MS, paused))),
            "phone_late_correction": recorded(Native { start: (250 * MS, 330 * MS), ..PHONE }, 37, Lead::seed(460 * MS, 460 * MS), leader(1_000_000), None),
            "half_second_behind": recorded_residual(500_000, false, false),
            "half_second_ahead": recorded_residual(-500_000, false, false),
            "outside_cap": recorded_residual(500_001, false, false),
            "slow_settlement": recorded_residual(100_000, true, false),
            "slow_settlement_loses_samples": recorded_residual(100_000, true, true),
        }
    });
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/remote/acquisition-v1.json"
    );
    let rendered = serde_json::to_string(&fixture).unwrap() + "\n";
    if std::env::var_os("REMOTE_FIXTURES_WRITE").is_some() {
        std::fs::write(path, &rendered).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(path).unwrap_or_default(),
        rendered,
        "regenerate with REMOTE_FIXTURES_WRITE=1"
    );
}

#[test]
fn envelope_removes_frame_steps_and_resets_on_seek() {
    use ferrex_remote_core::timeline::Envelope;
    let mut envelope = Envelope::default();
    let frame = 41_667;
    let mut worst = 0;
    for step in 0..60u64 {
        let now = step * 10 * MS;
        let truth = 30 * SECOND + now;
        let presented = truth - truth % frame;
        let estimate = envelope.observe(now, presented, 1_000_000);
        if now >= 200 * MS {
            worst = worst.max(truth.abs_diff(estimate));
        }
    }
    assert!(worst <= 10 * MS, "a published position lags by {worst}us");
    // A seek back is followed at once, not held at the old envelope.
    assert_eq!(
        envelope.observe(610 * MS, 10 * SECOND, 1_000_000),
        10 * SECOND
    );
}
