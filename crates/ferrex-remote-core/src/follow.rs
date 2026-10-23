//! Follower acquisition for synchronized handoff and, later, shared-session join.
//!
//! The joining output is muted while it converges, so corrections may be
//! aggressive: a future-anchored seek whose lead is learned from the measured
//! error, then a timed muted rate burst sized to the residual. A burst of
//! `offset x duration` corrects that amount even when the native player applies
//! rate changes late, as long as it withdraws them equally late. The controller
//! watches for the burst's effect to appear in native progression, which
//! measures that lag, and verifies only after the effect has ended. Some players
//! deliver only part of a burst (smoothed position reporting, buffered audio at
//! the old rate); the achieved share is learned and later bursts are lengthened
//! to match. Any residual is measured and corrected again. It fades in only once
//! aligned.
//!
//! The controller is pure. Adapters feed fresh native samples (in server time)
//! and execute the returned actions. `Lead` belongs to the output and survives
//! across commands, so latency learned on one move seeds the next while every
//! new measurement keeps adapting it (different hardware, media, conditions).
use crate::wire::{PlaybackTimeline, Rendering};

/// Alignment the output can prove from settled samples.
pub const SYNC_US: u64 = 15_000;
/// Alignment accepted once proof is unavailable (slow output, imprecise clock).
pub const BEST_EFFORT_US: u64 = 50_000;
/// Acquisition time after which best-effort alignment completes the handoff.
pub const BEST_EFFORT_AFTER_US: u64 = 4_000_000;
/// Fade-in once aligned; both outputs are audible together during it.
pub const FADE_US: u64 = 300_000;
/// Residual errors up to this are corrected by rate; larger ones re-seek.
const RATE_RANGE_US: u64 = 300_000;
/// After a seek whose lead was not yet measured on this output, a residual
/// above this re-seeks with the now-measured lead.
const RESEEK_US: u64 = 60_000;
/// A muted rate burst aims to close the error in about this long...
const BURST_US: u64 = 400_000;
/// ...within these bounds (ppm of nominal).
/// Large enough that a burst shows in a settle window above sampling noise.
const MIN_OFFSET_PPM: u64 = 50_000;
const MAX_OFFSET_PPM: u64 = 250_000;
/// Playing this long without settling (or correcting this long) re-seeks.
const STALL_US: u64 = 3_000_000;
/// A paused output is asked to play again at most this often.
const RETRY_PLAY_US: u64 = 500_000;
/// Two samples this far apart establish progression.
const SETTLE_WINDOW_US: u64 = 150_000;
/// Progression tolerance: 3% of the window, so a correction still coasting fails it.
const SETTLE_PERCENT: i128 = 3;
const SETTLE_FLOOR_US: i128 = 4_000;
const MAX_LEAD_US: u64 = 3_000_000;
const MAX_RATE_LAG_US: u64 = 2_000_000;
/// Learned share of a burst that a player actually delivers (ppm), bounded.
const MIN_RATE_GAIN_PPM: u64 = 400_000;
const MAX_RATE_GAIN_PPM: u64 = 1_600_000;

/// Native latency learned per output: from a seek-then-play while paused
/// (`start_us`) and from a seek while playing (`seek_us`) until nominal
/// progression from the requested target, from a rate request until it shows
/// in progression (`rate_lag_us`), and the share of a rate burst the player
/// actually delivers (`rate_gain_ppm`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lead {
    pub start_us: u64,
    pub seek_us: u64,
    pub rate_lag_us: u64,
    pub rate_gain_ppm: u64,
    /// Whether `start_us` / `seek_us` / `rate_gain_ppm` have been measured yet.
    pub start_measured: bool,
    pub seek_measured: bool,
    pub rate_measured: bool,
}
impl Lead {
    /// Seeds for an output whose latency has not been measured yet. Adapters
    /// pass their platform's typical values; measurement replaces them.
    pub const fn seed(start_us: u64, seek_us: u64, rate_lag_us: u64) -> Self {
        Self {
            start_us,
            seek_us,
            rate_lag_us,
            rate_gain_ppm: 1_000_000,
            start_measured: false,
            seek_measured: false,
            rate_measured: false,
        }
    }
}
impl Default for Lead {
    fn default() -> Self {
        Self::seed(300_000, 200_000, 1_000_000)
    }
}

/// One fresh native observation, mapped to the server clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// When the native query was issued; queries older than the last action are ignored.
    pub requested_us: u64,
    /// When the position was observed.
    pub server_us: u64,
    pub position_us: u64,
    pub rendering: Rendering,
    /// Rate currently requested from the native player.
    pub rate_ppm: i32,
    /// Clock mapping plus native sampling uncertainty.
    pub uncertainty_us: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// Silence this output now (acquisition gain, never the user's volume).
    Mute,
    /// Restore the acquisition gain over `FADE_US`.
    Unmute,
    Seek { position_us: u64 },
    Play,
    Pause,
    Rate { ppm: i32 },
    Done { proven: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Start,
    /// `from_pause`: a seek-then-play, which learns `Lead::start_us`.
    Seeking { applied_us: u64, from_pause: bool },
    /// A muted rate burst until `until_us`; `seen_us` once it shows in progression.
    /// `from_error`: the error the burst set out to remove.
    Correcting {
        applied_us: u64,
        until_us: u64,
        ppm: i32,
        seen_us: Option<u64>,
        from_error: i64,
    },
    /// Withdrawn burst: wait until its (possibly late) effect has ended.
    Draining {
        applied_us: u64,
        withdrawn_us: u64,
        ppm: i32,
        seen_us: Option<u64>,
        from_error: i64,
    },
    /// `burst`: the error a just-finished burst set out to remove, to learn its gain.
    Verify { burst: Option<i64> },
    Fading { until_us: u64, proven: bool },
    Done,
}

#[derive(Clone, Debug)]
pub struct Acquisition {
    leader: PlaybackTimeline,
    started_us: u64,
    phase: Phase,
    muted: bool,
    last_action_us: u64,
    previous: Option<Sample>,
    steady: u8,
    good: u8,
}

impl Acquisition {
    pub fn new(leader: PlaybackTimeline, now_us: u64) -> Self {
        Self {
            leader,
            started_us: now_us,
            phase: Phase::Start,
            muted: false,
            last_action_us: 0,
            previous: None,
            steady: 0,
            good: 0,
        }
    }

    pub fn leader(&self) -> PlaybackTimeline {
        self.leader
    }

    pub fn is_done(&self) -> bool {
        self.phase == Phase::Done
    }

    /// A refreshed leader timeline. An equivalent timeline keeps progress
    /// (including a finished acquisition); a play/pause change or a position
    /// discontinuity restarts it, keeping learned lead and the start time.
    pub fn retarget(&mut self, leader: PlaybackTimeline, now_us: u64) {
        let discontinuous = leader.clock_id != self.leader.clock_id
            || leader.rate_ppm != self.leader.rate_ppm
            || leader
                .position_at(now_us)
                .abs_diff(self.leader.position_at(now_us))
                >= SYNC_US;
        self.leader = leader;
        if discontinuous {
            self.phase = Phase::Start;
            self.reset_observation();
        }
    }

    /// Advance at server time `now_us` with an optional fresh native sample.
    pub fn step(
        &mut self,
        now_us: u64,
        sample: Option<Sample>,
        lead: &mut Lead,
    ) -> Vec<Act> {
        let mut acts = Vec::new();
        if let Phase::Correcting {
            applied_us,
            until_us,
            ppm,
            seen_us,
            from_error,
        } = self.phase
            && now_us >= until_us
        {
            self.act(now_us, &mut acts, Act::Rate { ppm: self.leader.rate_ppm });
            self.phase = Phase::Draining {
                applied_us,
                withdrawn_us: now_us,
                ppm,
                seen_us,
                from_error,
            };
            return acts;
        }
        if let Phase::Draining {
            applied_us,
            withdrawn_us,
            seen_us,
            from_error,
            ..
        } = self.phase
        {
            let lag = match seen_us {
                Some(seen) => seen.saturating_sub(applied_us),
                None => lead.rate_lag_us,
            };
            if now_us >= withdrawn_us.saturating_add(lag) {
                if let Some(seen) = seen_us {
                    lead.rate_lag_us = (seen.saturating_sub(applied_us)).min(MAX_RATE_LAG_US);
                }
                self.phase = Phase::Verify {
                    burst: Some(from_error),
                };
                self.reset_observation();
            }
        }
        match self.phase {
            Phase::Done => return acts,
            Phase::Fading { until_us, proven } => {
                if now_us >= until_us {
                    self.phase = Phase::Done;
                    acts.push(Act::Done { proven });
                }
                return acts;
            }
            Phase::Start => {
                self.start(now_us, lead, &mut acts);
                return acts;
            }
            _ => {}
        }
        let Some(s) = sample.filter(|s| s.requested_us >= self.last_action_us)
        else {
            return acts;
        };
        if self.leader.rate_ppm == 0 {
            self.paused_step(now_us, s, &mut acts);
        } else {
            self.playing_step(now_us, s, lead, &mut acts);
        }
        acts
    }

    fn reset_observation(&mut self) {
        self.previous = None;
        self.steady = 0;
        self.good = 0;
    }

    fn act(&mut self, now_us: u64, acts: &mut Vec<Act>, act: Act) {
        self.last_action_us = now_us;
        self.reset_observation();
        acts.push(act);
    }

    fn start(&mut self, now_us: u64, lead: &Lead, acts: &mut Vec<Act>) {
        if self.leader.rate_ppm == 0 {
            if self.muted {
                self.muted = false;
                acts.push(Act::Unmute);
            }
            self.act(now_us, acts, Act::Pause);
            acts.push(Act::Seek {
                position_us: self.leader.position_us,
            });
            self.phase = Phase::Seeking {
                applied_us: now_us,
                from_pause: false,
            };
        } else {
            if !self.muted {
                self.muted = true;
                acts.push(Act::Mute);
            }
            // A Play after Pause/Prepare starts from rest; an already-playing
            // output (refresh while tracking) only seeks.
            let from_pause = true;
            self.seek(now_us, lead, from_pause, acts);
            acts.push(Act::Play);
        }
    }

    fn seek(
        &mut self,
        now_us: u64,
        lead: &Lead,
        from_pause: bool,
        acts: &mut Vec<Act>,
    ) {
        let ahead = if from_pause { lead.start_us } else { lead.seek_us };
        let target = self.leader.position_at(now_us.saturating_add(ahead));
        self.act(now_us, acts, Act::Seek { position_us: target });
        self.phase = Phase::Seeking {
            applied_us: now_us,
            from_pause,
        };
    }

    /// Positive when the follower is behind the leader.
    fn error(&self, s: &Sample) -> i64 {
        (i128::from(self.leader.position_at(s.server_us))
            - i128::from(s.position_us))
        .clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
    }

    /// Whether the window since the previous sample progressed at `rate_ppm`
    /// (paused: not moving). `None` until a full window has elapsed.
    fn settled(&mut self, s: Sample, rate_ppm: i32) -> Option<bool> {
        let previous = match self.previous {
            Some(p)
                if s.server_us.saturating_sub(p.server_us)
                    >= SETTLE_WINDOW_US =>
            {
                p
            }
            Some(_) => return None,
            None => {
                self.previous = Some(s);
                return None;
            }
        };
        self.previous = Some(s);
        let elapsed = i128::from(s.server_us - previous.server_us);
        let moved =
            i128::from(s.position_us) - i128::from(previous.position_us);
        let expected = elapsed * i128::from(rate_ppm) / 1_000_000;
        let tolerance =
            (elapsed * SETTLE_PERCENT / 100).max(SETTLE_FLOOR_US);
        let steady = previous.rendering == s.rendering
            && (moved - expected).abs() <= tolerance;
        self.steady = if steady {
            self.steady.saturating_add(1)
        } else {
            0
        };
        Some(steady)
    }

    fn best_effort(&self, now_us: u64) -> bool {
        now_us.saturating_sub(self.started_us) >= BEST_EFFORT_AFTER_US
    }

    fn paused_step(&mut self, now_us: u64, s: Sample, acts: &mut Vec<Act>) {
        if s.rendering != Rendering::Paused
            || self.settled(s, 0) != Some(true)
        {
            return;
        }
        let error = self.error(&s).unsigned_abs();
        let bound = if self.best_effort(now_us) {
            BEST_EFFORT_US
        } else {
            SYNC_US
        };
        if error < bound {
            self.phase = Phase::Done;
            acts.push(Act::Done {
                proven: error < SYNC_US,
            });
        } else {
            // Keyframe-snapped or stale seek: request the exact position again.
            self.act(
                now_us,
                acts,
                Act::Seek {
                    position_us: self.leader.position_us,
                },
            );
            self.phase = Phase::Seeking {
                applied_us: now_us,
                from_pause: false,
            };
        }
    }

    fn playing_step(
        &mut self,
        now_us: u64,
        s: Sample,
        lead: &mut Lead,
        acts: &mut Vec<Act>,
    ) {
        let nominal = self.leader.rate_ppm;
        if s.rendering != Rendering::Playing {
            // Buffering or loading: wait; the intent deadline bounds it.
            self.reset_observation();
            if s.rendering == Rendering::Paused
                && now_us.saturating_sub(self.last_action_us) >= RETRY_PLAY_US
            {
                self.act(now_us, acts, Act::Play);
            }
            return;
        }
        match self.phase {
            Phase::Seeking {
                applied_us,
                from_pause,
            } => {
                // Two consecutive nominal windows: a native start can advance
                // briefly, stall, then resume before progression is real.
                self.settled(s, nominal);
                if self.steady < 2 {
                    if now_us.saturating_sub(applied_us) >= STALL_US {
                        self.seek(now_us, lead, false, acts);
                    }
                    return;
                }
                let error = self.error(&s);
                // A seek to position_at(now + lead) lands (latency - lead) * rate behind.
                let correction =
                    i128::from(error) * 1_000_000 / i128::from(nominal);
                let (learned, measured) = if from_pause {
                    (&mut lead.start_us, &mut lead.start_measured)
                } else {
                    (&mut lead.seek_us, &mut lead.seek_measured)
                };
                // The first measurement replaces the seed; later ones blend in,
                // so jittery native seeks neither stick nor oscillate.
                let gain = if *measured { 2 } else { 1 };
                *learned = (i128::from(*learned) + correction / gain)
                    .clamp(0, i128::from(MAX_LEAD_US))
                    as u64;
                let informed = std::mem::replace(measured, true);
                self.evaluate(now_us, s, error, !informed, lead, acts);
            }
            Phase::Correcting { ppm, seen_us: None, .. }
            | Phase::Draining { ppm, seen_us: None, .. } => {
                // The burst's effect appearing in progression measures this output's rate lag.
                let window_start = self.previous.map(|p| p.server_us);
                if self.settled(s, ppm) == Some(true)
                    && let Some(start) = window_start
                {
                    match &mut self.phase {
                        Phase::Correcting { seen_us, .. }
                        | Phase::Draining { seen_us, .. } => *seen_us = Some(start),
                        _ => {}
                    }
                }
            }
            Phase::Verify { burst } => {
                if s.rate_ppm != nominal {
                    return;
                }
                match self.settled(s, nominal) {
                    Some(true) => {}
                    Some(false) => {
                        self.good = 0;
                        return;
                    }
                    None => return,
                }
                // After a burst, the player's position reporting may still be
                // settling (smoothing); measure only once it is steadily nominal.
                if burst.is_some() && self.steady < 2 {
                    return;
                }
                let error = self.error(&s);
                if let Some(from) = burst {
                    // Achieved share of the planned correction (it planned to remove `from`).
                    let achieved = (i128::from(from) - i128::from(error))
                        * i128::from(from.signum());
                    let share = (achieved * 1_000_000 / i128::from(from.unsigned_abs().max(1)))
                        .clamp(i128::from(MIN_RATE_GAIN_PPM), i128::from(MAX_RATE_GAIN_PPM))
                        as u64;
                    // Blended, never replaced: one noisy burst cannot swing the next.
                    lead.rate_gain_ppm = (lead.rate_gain_ppm + share) / 2;
                    lead.rate_measured = true;
                    self.phase = Phase::Verify { burst: None };
                }
                self.evaluate(now_us, s, error, false, lead, acts);
            }
            _ => {}
        }
    }

    fn evaluate(
        &mut self,
        now_us: u64,
        s: Sample,
        error: i64,
        uninformed_seek: bool,
        lead: &Lead,
        acts: &mut Vec<Act>,
    ) {
        let magnitude = error.unsigned_abs();
        let proven = magnitude < SYNC_US && s.uncertainty_us <= SYNC_US;
        let accepted = self.best_effort(now_us) && magnitude <= BEST_EFFORT_US;
        if proven || accepted {
            self.phase = Phase::Verify { burst: None };
            self.good += 1;
            if self.good >= 2 {
                self.muted = false;
                acts.push(Act::Unmute);
                self.phase = Phase::Fading {
                    until_us: now_us.saturating_add(FADE_US),
                    proven,
                };
            }
            return;
        }
        self.good = 0;
        if magnitude < SYNC_US {
            // Aligned but not provable yet (clock uncertainty); keep observing.
            self.phase = Phase::Verify { burst: None };
        } else if magnitude > RATE_RANGE_US
            || (uninformed_seek && magnitude > RESEEK_US)
        {
            // That seek used a default lead; now that this output's latency is
            // measured, seeking again is quicker than correcting by rate.
            self.seek(now_us, lead, false, acts);
        } else {
            let nominal = i128::from(self.leader.rate_ppm);
            let offset_ppm = (magnitude * 1_000_000 / BURST_US)
                .clamp(MIN_OFFSET_PPM, MAX_OFFSET_PPM);
            let ppm = (nominal
                + nominal.abs() * i128::from(offset_ppm) / 1_000_000
                    * i128::from(error.signum()))
            .clamp(i128::from(i32::MIN), i128::from(i32::MAX))
                as i32;
            // Removes offset * duration of error (lag delays but does not change
            // it), scaled by the share of a burst this output actually delivers.
            let duration = (u128::from(magnitude) * 1_000_000 * 1_000_000
                / (u128::from(offset_ppm) * u128::from(lead.rate_gain_ppm.max(1))))
                .min(u128::from(STALL_US)) as u64;
            self.act(now_us, acts, Act::Rate { ppm });
            self.phase = Phase::Correcting {
                applied_us: now_us,
                until_us: now_us.saturating_add(duration),
                ppm,
                seen_us: None,
                from_error: error,
            };
        }
    }
}
