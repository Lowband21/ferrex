//! Failure gates consume engine observations, never reducer/UI resume hints.
use std::time::Duration;

pub(super) const TOTAL: Duration = Duration::from_secs(180);
pub(super) const PHASE: Duration = Duration::from_secs(30);
pub(super) const PLAY: Duration = Duration::from_secs(5);
pub(super) const QUIET: Duration = Duration::from_secs(3);

pub(super) fn observed_resume(position: f64) -> bool {
    position.is_finite() && (2.5..=4.5).contains(&position)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Engine {
    pub generation: u64,
    pub position_sequence: u64,
    pub position: f64,
    pub duration: f64,
    pub playing: bool,
    pub normal_target: bool,
    pub failed_or_ended: bool,
    pub surface_generation: u64,
    pub presented: u64,
}

#[derive(Default)]
pub(super) struct Progress {
    first: Option<(Engine, Duration)>,
    last: Option<Engine>,
}

impl Progress {
    /// None/zero sequence is never an observed resume. The first native cursor
    /// must be 3s +/- 0.5s (up to 1.5s normal advancement is allowed), followed
    /// by five seconds of actual engine progress at approximately normal speed.
    pub fn sample(
        &mut self,
        engine: Engine,
        now: Duration,
    ) -> Result<bool, &'static str> {
        if !engine.normal_target || engine.failed_or_ended || !engine.playing {
            return Err("wrong target or terminal/nonplaying engine");
        }
        if !engine.position.is_finite()
            || !engine.duration.is_finite()
            || !(29.5..=30.5).contains(&engine.duration)
        {
            return Err("unobserved/wrong real clip duration");
        }
        if engine.position_sequence == 0 {
            return Ok(false);
        }
        let Some((first, started)) = self.first else {
            if !observed_resume(engine.position) {
                return Err("missed genuine 3s resume observation");
            }
            self.first = Some((engine, now));
            self.last = Some(engine);
            return Ok(false);
        };
        if engine.generation != first.generation
            || engine.surface_generation != first.surface_generation
        {
            return Err("playback/session surface generation changed");
        }
        let last = self.last.expect("first has last");
        if engine.position_sequence < last.position_sequence
            || engine.position < last.position - 0.05
        {
            return Err("engine observation regressed");
        }
        if engine.position_sequence == last.position_sequence {
            return Ok(false);
        }
        self.last = Some(engine);
        let elapsed = now
            .checked_sub(started)
            .ok_or("observation time regressed")?;
        let advance = engine.position - first.position;
        if elapsed >= PLAY {
            if advance < elapsed.as_secs_f64() * 0.8
                || advance > elapsed.as_secs_f64() * 1.3
            {
                return Err("engine did not advance at normal speed");
            }
            return Ok(engine.presented.saturating_sub(first.presented) >= 3);
        }
        Ok(false)
    }
}

pub(super) fn in_time(now: Duration, phase_started: Duration) -> bool {
    now < TOTAL
        && now
            .checked_sub(phase_started)
            .is_some_and(|elapsed| elapsed < PHASE)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StopEvent {
    Other,
    Stop,
    Reset(u64),
    Return { attempt: u64, home: bool },
}

#[derive(Clone, Copy, Debug)]
pub(super) struct StopState {
    pub generation: u64,
    pub attempt: u64,
    pub finished: Option<u64>,
    pub live_or_pending: bool,
    pub selected_target: bool,
    pub resume_bits: Option<u32>,
    pub idle: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StopStage {
    AwaitStop,
    Released,
    Reset,
    Returned,
}

/// Bind stop/return to the playing identity before Stop is dispatched. Each
/// update must preserve that identity or perform exactly one normal transition.
pub(super) struct StopGuard {
    generation: u64,
    playing_attempt: u64,
    stop_attempt: u64,
    idle_attempt: u64,
    resume_bits: Option<u32>,
    stage: StopStage,
}

impl StopGuard {
    pub fn new(
        generation: u64,
        attempt: u64,
        resume_bits: Option<u32>,
    ) -> Result<Self, &'static str> {
        let stop_attempt =
            attempt.checked_add(1).ok_or("stop attempt overflow")?;
        let idle_attempt = stop_attempt
            .checked_add(1)
            .ok_or("reset attempt overflow")?;
        Ok(Self {
            generation,
            playing_attempt: attempt,
            stop_attempt,
            idle_attempt,
            resume_bits,
            stage: StopStage::AwaitStop,
        })
    }

    pub fn validate(&self, state: StopState) -> Result<(), &'static str> {
        let (attempt, finished) = match self.stage {
            StopStage::AwaitStop => (self.playing_attempt, None),
            StopStage::Released => (self.stop_attempt, None),
            StopStage::Reset => (self.idle_attempt, Some(self.stop_attempt)),
            StopStage::Returned => (self.idle_attempt, None),
        };
        if state.generation != self.generation
            || state.attempt != attempt
            || state.finished != finished
        {
            return Err(
                "unexpected playback generation/attempt/terminal receipt during stop",
            );
        }
        let valid_owner = match self.stage {
            StopStage::AwaitStop => {
                state.live_or_pending
                    && state.selected_target
                    && state.resume_bits == self.resume_bits
            }
            StopStage::Released => {
                !state.live_or_pending
                    && state.selected_target
                    && state.resume_bits == self.resume_bits
            }
            StopStage::Reset | StopStage::Returned => state.idle,
        };
        if !valid_owner {
            return Err("unexpected playback owner/source/target during stop");
        }
        Ok(())
    }

    pub fn after(
        &mut self,
        event: StopEvent,
        state: StopState,
    ) -> Result<(), &'static str> {
        self.stage = match (self.stage, event) {
            (stage, StopEvent::Other) => stage,
            (StopStage::AwaitStop, StopEvent::Stop) => StopStage::Released,
            (StopStage::Released, StopEvent::Reset(attempt))
                if attempt == self.stop_attempt =>
            {
                StopStage::Reset
            }
            (
                StopStage::Reset,
                StopEvent::Return {
                    attempt,
                    home: false,
                },
            ) if attempt == self.stop_attempt => StopStage::Returned,
            _ => return Err("unexpected or repeated stop/return message"),
        };
        self.validate(state)
    }

    pub fn quiet(&self, started: Duration) -> Result<Quiet, &'static str> {
        if self.stage != StopStage::Returned {
            return Err("normal stop/reset/return lifecycle incomplete");
        }
        Ok(Quiet {
            started,
            generation: self.generation,
            attempt: self.idle_attempt,
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Quiet {
    pub started: Duration,
    pub generation: u64,
    pub attempt: u64,
}
impl Quiet {
    pub fn sample(
        &self,
        now: Duration,
        generation: u64,
        attempt: u64,
        any_owner_or_pending: bool,
        origin_matches: bool,
    ) -> Result<bool, &'static str> {
        if now >= TOTAL {
            return Err("absolute deadline expired");
        }
        if any_owner_or_pending
            || generation != self.generation
            || attempt != self.attempt
        {
            return Err("playback restarted or pending after return");
        }
        if !origin_matches {
            return Err("exact Home origin changed after return");
        }
        Ok(now
            .checked_sub(self.started)
            .ok_or("quiet time regressed")?
            >= QUIET)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn engine() -> Engine {
        Engine {
            generation: 9,
            position_sequence: 1,
            position: 3.0,
            duration: 30.0,
            playing: true,
            normal_target: true,
            failed_or_ended: false,
            surface_generation: 2,
            presented: 10,
        }
    }
    #[test]
    fn seeded_cursor_and_ui_transition_cannot_establish_resume() {
        let mut p = Progress::default();
        let mut e = engine();
        e.position_sequence = 0;
        assert!(!p.sample(e, Duration::ZERO).unwrap());
        e.position_sequence = 2;
        e.position = 8.0;
        assert!(p.sample(e, Duration::from_secs(5)).is_err());
        // Ordinary playback from zero must not become a "resume" merely by
        // waiting until the clip naturally reaches three seconds.
        let mut from_zero = engine();
        from_zero.position = 0.0;
        assert!(
            Progress::default()
                .sample(from_zero, Duration::ZERO)
                .is_err()
        );
    }
    #[test]
    fn genuine_progress_needs_same_generation_fresh_cursor_and_present_submissions()
     {
        let mut p = Progress::default();
        let e = engine();
        assert!(!p.sample(e, Duration::ZERO).unwrap());
        let mut next = e;
        next.position = 8.0;
        assert!(!p.sample(next, PLAY).unwrap());
        next.position_sequence = 2;
        assert!(!p.sample(next, PLAY).unwrap());
        next.position_sequence = 3;
        next.presented = 13;
        assert!(p.sample(next, PLAY).unwrap());
        next.generation += 1;
        assert!(p.sample(next, PLAY).is_err());
    }
    #[test]
    fn wrong_duration_target_or_terminal_engine_fails() {
        for field in 0..3 {
            let mut e = engine();
            match field {
                0 => e.duration = 300.0,
                1 => e.normal_target = false,
                _ => e.failed_or_ended = true,
            };
            assert!(Progress::default().sample(e, Duration::ZERO).is_err());
        }
    }
    #[test]
    fn quiet_dwell_rejects_any_late_start_or_wrong_origin_and_late_success() {
        let q = Quiet {
            started: Duration::from_secs(10),
            generation: 9,
            attempt: 4,
        };
        assert!(
            !q.sample(Duration::from_secs(12), 9, 4, false, true)
                .unwrap()
        );
        assert!(
            q.sample(Duration::from_secs(13), 9, 4, false, true)
                .unwrap()
        );
        for (g, a, p, o) in [
            (10, 4, false, true),
            (9, 5, false, true),
            (9, 4, true, true),
            (9, 4, false, false),
        ] {
            assert!(q.sample(Duration::from_secs(11), g, a, p, o).is_err());
        }
        assert!(q.sample(TOTAL, 9, 4, false, true).is_err());
        assert!(!in_time(TOTAL, Duration::from_secs(179)));
        assert!(!in_time(PHASE, Duration::ZERO));
    }

    fn stopped(
        attempt: u64,
        finished: Option<u64>,
        selected_target: bool,
    ) -> StopState {
        StopState {
            generation: 9,
            attempt,
            finished,
            live_or_pending: false,
            selected_target,
            resume_bits: None,
            idle: !selected_target,
        }
    }
    #[test]
    fn stop_guard_requires_exact_stop_reset_return_before_quiet() {
        let mut guard = StopGuard::new(9, 4, None).unwrap();
        let mut playing = stopped(4, None, true);
        playing.live_or_pending = true;
        guard.validate(playing).unwrap();
        assert!(guard.quiet(Duration::ZERO).is_err());
        guard
            .after(StopEvent::Stop, stopped(5, None, true))
            .unwrap();
        guard
            .after(StopEvent::Other, stopped(5, None, true))
            .unwrap();
        guard
            .after(StopEvent::Reset(5), stopped(6, Some(5), false))
            .unwrap();
        assert!(guard.quiet(Duration::ZERO).is_err());
        guard
            .after(
                StopEvent::Return {
                    attempt: 5,
                    home: false,
                },
                stopped(6, None, false),
            )
            .unwrap();
        let quiet = guard.quiet(Duration::ZERO).unwrap();
        assert_eq!((quiet.generation, quiet.attempt), (9, 6));
    }
    #[test]
    fn stop_guard_rejects_transient_restart_cleanup_and_unverified_reset() {
        // A restart plus cleanup between timer ticks cannot rebase the guard.
        let mut guard = StopGuard::new(9, 4, None).unwrap();
        guard
            .after(StopEvent::Stop, stopped(5, None, true))
            .unwrap();
        let mut restarted = stopped(7, Some(6), false);
        restarted.generation = 10;
        assert!(guard.after(StopEvent::Other, restarted).is_err());
        let mut guard = StopGuard::new(9, 4, None).unwrap();
        guard
            .after(StopEvent::Stop, stopped(5, None, true))
            .unwrap();
        assert!(
            guard
                .after(StopEvent::Other, stopped(6, Some(5), false))
                .is_err()
        );
        let mut guard = StopGuard::new(9, 4, None).unwrap();
        guard
            .after(StopEvent::Stop, stopped(5, None, true))
            .unwrap();
        let mut pending = stopped(5, None, true);
        pending.live_or_pending = true;
        assert!(guard.after(StopEvent::Other, pending).is_err());
    }
    #[test]
    fn stop_guard_rejects_wrong_or_duplicate_navigation_and_missing_receipt() {
        for event in [
            StopEvent::Stop,
            StopEvent::Reset(4),
            StopEvent::Return {
                attempt: 5,
                home: false,
            },
        ] {
            let mut guard = StopGuard::new(9, 4, None).unwrap();
            guard
                .after(StopEvent::Stop, stopped(5, None, true))
                .unwrap();
            assert!(guard.after(event, stopped(5, None, true)).is_err());
        }
        let mut guard = StopGuard::new(9, 4, None).unwrap();
        guard
            .after(StopEvent::Stop, stopped(5, None, true))
            .unwrap();
        assert!(
            guard
                .after(StopEvent::Reset(5), stopped(6, None, false))
                .is_err()
        );
    }
}
