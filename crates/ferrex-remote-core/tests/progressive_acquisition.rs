use ferrex_remote_core::follow::{
    Acquisition, Act, Lead, MAX_ALIGNMENT_US, SYNC_US, Sample,
};
use ferrex_remote_core::wire::{PlaybackTimeline, Rendering};
use uuid::Uuid;

fn leader() -> PlaybackTimeline {
    PlaybackTimeline {
        clock_id: Uuid::nil(),
        anchor_us: 0,
        position_us: 30_000_000,
        rate_ppm: 1_000_000,
    }
}

fn sample(now: u64, error: i64) -> Sample {
    Sample {
        requested_us: now,
        server_us: now,
        position_us: (leader().position_at(now) as i64 - error) as u64,
        rendering: Rendering::Playing,
        rate_ppm: 1_000_000,
        uncertainty_us: 100,
    }
}

#[test]
fn passthrough_moves_wait_for_evidence_without_gain_or_rate() {
    for (rate, rendering) in
        [(1_000_000, Rendering::Playing), (0, Rendering::Paused)]
    {
        for delta in [-500_001i64, -500_000, 0, 350_000, 500_001] {
            let target = PlaybackTimeline {
                rate_ppm: rate,
                ..leader()
            };
            let mut a = Acquisition::jumps_only(target, 0);
            let mut lead = Lead::default();
            let initial = a.step(0, None, &mut lead);
            assert!(initial.iter().all(|act| matches!(
                act,
                Act::Play | Act::Pause | Act::Seek { .. }
            )));
            assert!(initial.iter().any(|act| matches!(act, Act::Seek { .. })));
            assert!(a.step(100_000, None, &mut lead).is_empty());
            let mut jumps = 0;
            for now in (125_000..=5_000_000).step_by(25_000) {
                let s = Sample {
                    position_us: target
                        .position_at(now)
                        .checked_add_signed(-delta)
                        .unwrap(),
                    rendering,
                    rate_ppm: rate,
                    ..sample(now, 0)
                };
                let acts = a.step(now, Some(s), &mut lead);
                for act in acts {
                    match act {
                        Act::Seek { .. } => jumps += 1,
                        Act::Done { proven: false } => {
                            assert!(now > 125_000);
                            let measured = a.measured_timeline(now).unwrap();
                            assert_eq!(
                                measured.position_at(now),
                                s.position_us
                            );
                        }
                        _ => panic!("unexpected passthrough action: {act:?}"),
                    }
                }
            }
            assert_eq!(a.is_done(), delta.unsigned_abs() <= MAX_ALIGNMENT_US);
            assert_eq!(jumps > 0, !a.is_done());
            assert!(!lead.rate_measured);
        }
    }
}

#[test]
fn measured_residuals_relax_after_real_corrections_and_preserve_refresh_history()
 {
    // A native output that keeps progressing but whose correction never quite
    // lands. Both signs matter; no synthetic planned result may hide the error.
    for error in [
        -500_000i64,
        -250_000,
        -100_000,
        -30_000,
        30_000,
        100_000,
        250_000,
        500_000,
    ] {
        let mut a = Acquisition::new(leader(), 0);
        let mut lead = Lead::default();
        let mut done = false;
        let mut corrections = 0;
        assert_eq!(a.alignment_bound_us(0), SYNC_US);
        for now in (0..4_000_000).step_by(10_000) {
            let bound = a.alignment_bound_us(now);
            a.retarget(leader(), now); // A fresh Follow ID must keep the original attempt.
            assert_eq!(a.alignment_bound_us(now), bound);
            for act in a.step(now, Some(sample(now, error)), &mut lead) {
                if now > 0
                    && (matches!(act, Act::Seek { .. })
                        || matches!(act, Act::Rate { ppm } if ppm != 1_000_000))
                {
                    corrections += 1;
                }
                if let Act::Done { proven } = act {
                    assert!(!proven);
                    assert!(corrections > 0);
                    let measured = a.measured_timeline(now).unwrap();
                    assert_eq!(
                        leader()
                            .position_at(now)
                            .abs_diff(measured.position_at(now)),
                        error.unsigned_abs()
                    );
                    assert!(error.unsigned_abs() <= a.alignment_bound_us(now));
                    done = true;
                }
            }
            if done {
                break;
            }
        }
        assert!(
            done,
            "residual {error} did not finish inside the fallback budget"
        );
        let fresh = Acquisition::new(leader(), 4_000_000);
        assert_eq!(fresh.alignment_bound_us(5_000_000), SYNC_US);
    }
}

#[test]
fn no_fresh_steady_evidence_and_out_of_bound_errors_never_complete() {
    for kind in ["outside", "frozen", "stale", "missing", "buffering"] {
        let mut a = Acquisition::new(leader(), 0);
        let mut lead = Lead::default();
        for now in (0..12_000_000).step_by(10_000) {
            let mut s = sample(now, MAX_ALIGNMENT_US as i64 + 1);
            match kind {
                "frozen" => s.position_us = leader().position_us,
                "stale" => {
                    s = sample(0, 0);
                }
                "buffering" => s.rendering = Rendering::Buffering,
                _ => {}
            }
            let acts = a.step(now, (kind != "missing").then_some(s), &mut lead);
            assert!(
                !acts
                    .iter()
                    .any(|a| matches!(a, Act::Unmute | Act::Done { .. })),
                "{kind} at {now}"
            );
        }
        assert!(!a.is_done());
    }
}

#[test]
fn burst_timer_cannot_complete_without_measuring_the_outcome() {
    let mut a = Acquisition::new(leader(), 0);
    let mut lead = Lead::default();
    let mut burst = false;
    for now in (0..3_000_000).step_by(10_000) {
        let acts = a.step(now, Some(sample(now, 30_000)), &mut lead);
        if acts.iter().any(|a| matches!(a, Act::Rate { .. })) {
            burst = true;
            break;
        }
    }
    assert!(burst);
    for now in (3_000_000..10_000_000).step_by(100_000) {
        let acts = a.step(now, None, &mut lead);
        assert!(
            !acts
                .iter()
                .any(|a| matches!(a, Act::Unmute | Act::Done { .. }))
        );
    }
    assert!(!a.is_done());
}

#[test]
fn slow_settlement_keeps_nominal_samples_instead_of_an_unverifiable_late_burst()
{
    for samples in ["missing", "stale", "fresh"] {
        let mut a = Acquisition::new(leader(), 0);
        let mut lead = Lead::default();
        a.step(0, None, &mut lead);
        let mut done = false;
        for now in (1_400_000..4_000_000).step_by(10_000) {
            let observation = if now <= 2_000_000 || samples == "fresh" {
                Some(sample(now, 100_000))
            } else if samples == "stale" {
                Some(sample(2_000_000, 100_000))
            } else {
                None
            };
            let acts = a.step(now, observation, &mut lead);
            assert!(
                !acts
                    .iter()
                    .any(|a| matches!(a, Act::Rate { .. } | Act::Seek { .. })),
                "late correction at {now}"
            );
            if acts
                .iter()
                .any(|a| matches!(a, Act::Done { proven: false }))
            {
                assert_eq!(
                    a.measured_timeline(now).unwrap().position_at(now),
                    leader().position_at(now) - 100_000
                );
                done = true;
                break;
            }
        }
        assert_eq!(
            done,
            samples == "fresh",
            "timer alone never earns alignment ({samples})"
        );
    }
}

#[test]
fn small_refreshes_cannot_accumulate_past_the_accepted_error() {
    let mut a = Acquisition::new(leader(), 0);
    let mut lead = Lead::default();
    for now in (0..4_000_000).step_by(10_000) {
        a.step(now, Some(sample(now, 500_000)), &mut lead);
        if a.is_done() {
            break;
        }
    }
    assert!(a.is_done());
    let mut next = leader();
    next.position_us += 1;
    a.retarget(next, 4_000_000);
    assert!(
        !a.is_done(),
        "already at the cap: even a 1us worsening needs acquisition again"
    );
}
