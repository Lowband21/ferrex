//! Follower acquisition for synchronized handoff and shared viewing.
//!
//! The joining output is muted while it converges, so corrections may be
//! aggressive: a future-anchored seek whose lead is learned from the measured
//! error, then a timed muted rate burst sized to the residual, with the share
//! of a burst this output actually delivers learned per output. It fades in
//! only once aligned.
//!
//! Native players report position imperfectly, so every judgement uses a
//! window of samples rather than one:
//! - mpv reports the position of the sound, and for a film without any the
//!   picture that it hands over, which steps by a frame (42 ms at 24 fps). The
//!   window's upper envelope of position (its smallest error) rides the steps.
//! - Media3 ramps its reported position for a second after a start or seek and
//!   jumps it on a rate change, then converges at a few percent. Progression is
//!   judged by comparing the envelopes of two consecutive windows, which must
//!   agree within `SETTLE_TOLERANCE_US`, so a converging report is never taken
//!   for alignment.
//!
//! The controller is pure. Adapters feed fresh native samples (in server time)
//! and execute the returned actions. `Lead` belongs to the output and survives
//! across commands, so latency learned on one move seeds the next while every
//! new measurement keeps adapting it (different hardware, media, conditions).
mod lock;
mod party;
use crate::wire::{PlaybackTimeline, Rendering};
pub use party::{PartyFollower, PartySyncStep};
use std::collections::VecDeque;

/// Alignment the output can prove from settled samples.
pub const SYNC_US: u64 = 15_000;
/// Initial relaxed alignment when proof is unavailable (an imprecise clock).
pub const BEST_EFFORT_US: u64 = 50_000;
/// Maximum measured error accepted after repeated corrections.
pub const MAX_ALIGNMENT_US: u64 = 500_000;
/// The minimum hub acquisition budget. Relax before it expires, leaving time
/// for a fresh settled measurement and fade; this never extends that budget.
pub const BEST_EFFORT_AFTER_US: u64 = 4_000_000;
const FINAL_ATTEMPT_AFTER_US: u64 = BEST_EFFORT_AFTER_US - 1_000_000;
/// Fade-in once aligned; both outputs are audible together during it.
pub const FADE_US: u64 = 300_000;
/// Residual errors up to this may be corrected by rate, which lands exactly
/// where a seek lands within the output's start jitter: by rate unless this
/// output settles after a seek sooner than the burst would take. Larger ones
/// re-seek. A leader refresh that moves less than this keeps acquisition progress.
const RATE_RANGE_US: u64 = 300_000;
/// A muted rate burst aims to close the error in about this long...
const BURST_US: u64 = 400_000;
/// ...within these bounds (ppm of nominal).
const MIN_OFFSET_PPM: u64 = 50_000;
const MAX_OFFSET_PPM: u64 = 250_000;
/// Acting this long without settled progression re-seeks, never completes.
const STALL_US: u64 = 3_000_000;
/// A paused output is asked to play again at most this often.
const RETRY_PLAY_US: u64 = 500_000;
/// Progression compares two consecutive windows of at least this long...
const SETTLE_WINDOW_US: u64 = 150_000;
/// ...widened to span this many steps of a frame-stepped position, whose true
/// phase only shows across several frames...
const SETTLE_FRAMES: u64 = 6;
/// ...up to this.
const MAX_SETTLE_WINDOW_US: u64 = 300_000;
/// The windows' envelopes may differ by at most this (1.3% of 150 ms).
const SETTLE_TOLERANCE_US: i128 = 2_000;
/// Samples less certain than the window's best by more than this are not judged.
const UNCERTAINTY_SLACK_US: u64 = 2_000;
const MAX_SAMPLES: usize = 256;
const MAX_LEAD_US: u64 = 3_000_000;
/// Learned share of a burst that a player actually delivers (ppm), bounded.
const MIN_RATE_GAIN_PPM: u64 = 400_000;
const MAX_RATE_GAIN_PPM: u64 = 1_600_000;

/// Native latency learned per output: from a seek-then-play while paused
/// (`start_us`) and from a seek while playing (`seek_us`) until nominal
/// progression from the requested target, how long after a seek its position
/// can be judged (`settle_us`), and the share of a rate burst the player
/// actually delivers (`rate_gain_ppm`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Lead {
    pub start_us: u64,
    pub seek_us: u64,
    pub settle_us: u64,
    pub rate_gain_ppm: u64,
    /// Whether `start_us` / `seek_us` / `rate_gain_ppm` have been measured yet.
    pub start_measured: bool,
    pub seek_measured: bool,
    pub rate_measured: bool,
}
impl Lead {
    // A measured start or seek on this output beats a platform seed,
    // even if the other kind of jump has not been measured yet.
    fn seek_delay_us(&self, from_pause: bool) -> u64 {
        match (self.start_measured, self.seek_measured) {
            (true, false) => self.start_us,
            (false, true) => self.seek_us,
            _ if from_pause => self.start_us,
            _ => self.seek_us,
        }
    }

    /// Seeds for an output whose latency has not been measured yet. Adapters
    /// pass their platform's typical values; measurement replaces them.
    pub const fn seed(start_us: u64, seek_us: u64) -> Self {
        Self {
            start_us,
            seek_us,
            settle_us: 1_000_000,
            rate_gain_ppm: 1_000_000,
            start_measured: false,
            seek_measured: false,
            rate_measured: false,
        }
    }
}
impl Default for Lead {
    fn default() -> Self {
        Self::seed(300_000, 200_000)
    }
}

/// One fresh native observation, mapped to the server clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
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
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum Act {
    /// Silence this output now (acquisition gain, never the user's volume).
    Mute,
    /// Restore the acquisition gain over `FADE_US`.
    Unmute,
    Seek {
        position_us: u64,
    },
    Play,
    Pause,
    Rate {
        ppm: i32,
    },
    /// Play this many parts in a million faster than `Rate` says, and on.
    /// Resample for it, and change nothing that a viewer sees: at a
    /// thousandth at most it is too little to hear. 0 ends it.
    Pace {
        ppm: i32,
    },
    Done {
        proven: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Start,
    /// `from_pause`: a seek-then-play, which learns `Lead::start_us`.
    /// `ahead_us`: the lead it used.
    Seeking {
        from_pause: bool,
        ahead_us: u64,
    },
    /// A muted rate burst until `until_us`; `from_error` is what it set out to
    /// remove. Its outcome must be measured after nominal rate is restored.
    Correcting {
        until_us: u64,
        from_error: i64,
    },
    /// `burst`: the error a just-finished burst set out to remove, to learn its gain.
    Verify {
        burst: Option<i64>,
    },
    Fading {
        until_us: u64,
        proven: bool,
    },
    Done,
}

#[derive(Clone, Copy, Debug)]
struct Point {
    server_us: u64,
    position_us: u64,
    uncertainty_us: u64,
}

/// Fresh samples since the last action, up to two maximal settle windows.
#[derive(Clone, Debug, Default)]
struct Window {
    points: VecDeque<Point>,
    /// Newest sample time since which progression has been continuously steady.
    steady_since: Option<u64>,
}
impl Window {
    fn push(&mut self, s: &Sample) -> bool {
        if self
            .points
            .back()
            .is_some_and(|p| s.server_us <= p.server_us)
        {
            return false;
        }
        self.points.push_back(Point {
            server_us: s.server_us,
            position_us: s.position_us,
            uncertainty_us: s.uncertainty_us,
        });
        let horizon = s.server_us.saturating_sub(2 * MAX_SETTLE_WINDOW_US);
        while self.points.len() > MAX_SAMPLES
            || self.points.front().is_some_and(|p| p.server_us < horizon)
        {
            self.points.pop_front();
        }
        true
    }

    fn newest(&self) -> u64 {
        self.points.back().map_or(0, |p| p.server_us)
    }

    fn uncertainty(&self) -> u64 {
        self.points
            .iter()
            .map(|p| p.uncertainty_us)
            .min()
            .unwrap_or(u64::MAX)
    }

    /// Judged samples newer than `after_us`.
    fn usable(&self, after_us: u64) -> impl Iterator<Item = &Point> {
        let limit = self.uncertainty().saturating_add(UNCERTAINTY_SLACK_US);
        self.points.iter().filter(move |p| {
            p.server_us > after_us && p.uncertainty_us <= limit
        })
    }

    /// `position - rate * t`, relative to the oldest sample.
    fn residual(&self, p: &Point, rate_ppm: i32) -> i128 {
        let base = self.points.front().map_or(0, |f| f.server_us);
        i128::from(p.position_us)
            - i128::from(p.server_us - base) * i128::from(rate_ppm) / 1_000_000
    }

    /// The settle window for this output: residuals of a frame-stepped position
    /// span about one frame, so `SETTLE_FRAMES` of them set the width.
    fn half(&self, rate_ppm: i32) -> u64 {
        let recent = self.newest().saturating_sub(MAX_SETTLE_WINDOW_US);
        let (mut low, mut high) = (i128::MAX, i128::MIN);
        for p in self.usable(recent) {
            let r = self.residual(p, rate_ppm);
            (low, high) = (low.min(r), high.max(r));
        }
        let step = high
            .checked_sub(low)
            .and_then(|d| u64::try_from(d).ok())
            .unwrap_or(0);
        step.saturating_mul(SETTLE_FRAMES)
            .clamp(SETTLE_WINDOW_US, MAX_SETTLE_WINDOW_US)
    }

    /// Change of the envelope of `position - rate * t` from the older window
    /// to the newer one (zero when progressing at `rate_ppm`, positive when
    /// faster), once samples span both.
    fn progression(&self, rate_ppm: i32) -> Option<i128> {
        let half = self.half(rate_ppm);
        let newest = self.newest();
        if newest - self.points.front()?.server_us < 2 * half {
            return None;
        }
        let split = newest - half;
        let (mut older, mut newer) = (None::<i128>, None::<i128>);
        for p in self.usable(newest - 2 * half) {
            let residual = self.residual(p, rate_ppm);
            let slot = if p.server_us > split {
                &mut newer
            } else {
                &mut older
            };
            *slot = Some(slot.map_or(residual, |v: i128| v.max(residual)));
        }
        Some(newer? - older?)
    }

    /// How long progression at `rate_ppm` has been continuously steady.
    fn steady(&mut self, rate_ppm: i32) -> Option<u64> {
        let steady = self
            .progression(rate_ppm)
            .is_some_and(|d| d.abs() <= SETTLE_TOLERANCE_US);
        if !steady {
            self.steady_since = None;
            return None;
        }
        let newest = self.newest();
        Some(newest - *self.steady_since.get_or_insert(newest))
    }

    /// The error in the middle of both windows, for a position that runs
    /// evenly. Unlike `error` it does not lean to one side of the noise.
    fn middle(&self, leader: &PlaybackTimeline) -> Option<i64> {
        let mut errors: Vec<_> = self
            .usable(0)
            .map(|p| {
                i128::from(leader.position_at(p.server_us))
                    - i128::from(p.position_us)
            })
            .collect();
        errors.sort_unstable();
        errors
            .get(errors.len() / 2)
            .and_then(|e| i64::try_from(*e).ok())
    }

    /// Positive when the follower is behind: the smallest error over both
    /// windows, so that a position in steps counts by their upper edge.
    fn error(&self, leader: &PlaybackTimeline) -> Option<i64> {
        let from = self.newest().saturating_sub(2 * self.half(leader.rate_ppm));
        self.usable(from)
            .map(|p| {
                i128::from(leader.position_at(p.server_us))
                    - i128::from(p.position_us)
            })
            .min()
            .map(|e| e.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64)
    }
}

#[derive(Clone, Debug)]
pub struct Acquisition {
    leader: PlaybackTimeline,
    started_us: u64,
    phase: Phase,
    muted: bool,
    jumps_only: bool,
    last_action_us: u64,
    window: Window,
    /// False once the leader moved under the current measurement: it may still
    /// correct, but must not teach the lead or the burst gain.
    trusted: bool,
    /// Last measured error; a planned correction is never completion evidence.
    expected: Option<i64>,
    corrections: u8,
}

impl Acquisition {
    pub fn new(leader: PlaybackTimeline, now_us: u64) -> Self {
        Self {
            leader,
            started_us: now_us,
            phase: Phase::Start,
            muted: false,
            jumps_only: false,
            last_action_us: 0,
            window: Window::default(),
            trusted: true,
            expected: None,
            corrections: 0,
        }
    }

    /// A passthrough decoder has neither independent gain nor fine rate.
    /// Keep the fresh, settled measurements and the hub's alignment limit.
    /// An audible jump never counts as proof of frame-accurate sync.
    pub fn jumps_only(leader: PlaybackTimeline, now_us: u64) -> Self {
        Self {
            jumps_only: true,
            ..Self::new(leader, now_us)
        }
    }

    pub fn leader(&self) -> PlaybackTimeline {
        self.leader
    }

    pub fn is_done(&self) -> bool {
        self.phase == Phase::Done
    }

    /// Correction cycles widen acceptance; refreshes and polls do not count as
    /// attempts. Near the fallback budget even a slow initial seek may use the
    /// maximum, but only a fresh settled measurement can complete acquisition.
    pub fn alignment_bound_us(&self, now_us: u64) -> u64 {
        if self.jumps_only
            || now_us.saturating_sub(self.started_us) >= FINAL_ATTEMPT_AFTER_US
        {
            return MAX_ALIGNMENT_US;
        }
        match self.corrections {
            0 => SYNC_US,
            1 => BEST_EFFORT_US,
            2 => 100_000,
            3 => 250_000,
            _ => MAX_ALIGNMENT_US,
        }
    }

    fn correction(&mut self) {
        self.corrections = self.corrections.saturating_add(1);
    }

    /// This output's timeline as acquisition measured it: the leader's, offset
    /// by the windowed error estimate. Published on completion, so alignment is
    /// judged by that estimate rather than by one (possibly frame-stepped) sample.
    pub fn measured_timeline(&self, now_us: u64) -> Option<PlaybackTimeline> {
        let error = self.window.error(&self.leader).or(self.expected)?;
        Some(PlaybackTimeline {
            anchor_us: now_us,
            position_us: (i128::from(self.leader.position_at(now_us))
                - i128::from(error))
            .clamp(0, i128::from(u64::MAX)) as u64,
            ..self.leader
        })
    }

    /// A refreshed leader timeline. A play/pause or rate change, or a jump of at
    /// least `RATE_RANGE_US`, restarts acquisition (keeping the learned lead and
    /// the start time). A smaller move is the leader re-estimating itself: the
    /// error is measured against the new timeline from here on, and a finished
    /// acquisition stays finished only while its measured error remains within
    /// the applicable bound. Small refreshes cannot accumulate unchecked drift.
    pub fn retarget(&mut self, leader: PlaybackTimeline, now_us: u64) {
        let moved = leader
            .position_at(now_us)
            .abs_diff(self.leader.position_at(now_us));
        let restart = leader.clock_id != self.leader.clock_id
            || leader.rate_ppm != self.leader.rate_ppm
            || moved >= RATE_RANGE_US
            || (matches!(self.phase, Phase::Done | Phase::Fading { .. })
                && self.window.error(&leader).is_none_or(|error| {
                    error.unsigned_abs()
                        > self.alignment_bound_us(now_us).max(BEST_EFFORT_US)
                }));
        self.leader = leader;
        if restart {
            self.phase = Phase::Start;
            self.window = Window::default();
        } else if moved >= SYNC_US {
            self.trusted = false;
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
            Phase::Correcting {
                until_us,
                from_error,
            } => {
                if now_us >= until_us {
                    // Withdrawing is part of the burst: a leader move during it still
                    // keeps the outcome from teaching the gain.
                    let trusted = self.trusted;
                    self.act(
                        now_us,
                        &mut acts,
                        Act::Rate {
                            ppm: self.leader.rate_ppm,
                        },
                    );
                    self.trusted = trusted;
                    self.phase = Phase::Verify {
                        burst: Some(from_error),
                    };
                }
                // Positions during a burst are not judged; Verify measures its outcome.
                return acts;
            }
            Phase::Seeking { .. } | Phase::Verify { .. } => {}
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

    fn act(&mut self, now_us: u64, acts: &mut Vec<Act>, act: Act) {
        self.last_action_us = now_us;
        self.window = Window::default();
        self.trusted = true;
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
                from_pause: false,
                ahead_us: 0,
            };
        } else {
            if !self.muted && !self.jumps_only {
                self.muted = true;
                acts.push(Act::Mute);
            }
            // Play follows the seek; from Pause/Prepare it starts from rest.
            self.seek(now_us, lead, true, acts);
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
        let ahead = lead.seek_delay_us(from_pause);
        let target = self.leader.position_at(now_us.saturating_add(ahead));
        self.act(
            now_us,
            acts,
            Act::Seek {
                position_us: target,
            },
        );
        self.phase = Phase::Seeking {
            from_pause,
            ahead_us: ahead,
        };
    }

    fn paused_step(&mut self, now_us: u64, s: Sample, acts: &mut Vec<Act>) {
        if s.rendering != Rendering::Paused {
            self.window = Window::default();
            return;
        }
        if !self.window.push(&s) {
            return;
        }
        if self.window.steady(0).is_none() {
            return;
        }
        let Some(error) = self.window.error(&self.leader) else {
            return;
        };
        let error = error.unsigned_abs();
        let bound = self.alignment_bound_us(now_us);
        if error < SYNC_US || (bound > SYNC_US && error <= bound) {
            self.phase = Phase::Done;
            acts.push(Act::Done {
                proven: !self.jumps_only && error < SYNC_US,
            });
        } else {
            // Keyframe-snapped or stale seek: request the exact position again.
            self.correction();
            self.act(
                now_us,
                acts,
                Act::Seek {
                    position_us: self.leader.position_us,
                },
            );
            self.phase = Phase::Seeking {
                from_pause: false,
                ahead_us: 0,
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
            self.window = Window::default();
            if s.rendering == Rendering::Paused
                && now_us.saturating_sub(self.last_action_us) >= RETRY_PLAY_US
            {
                self.act(now_us, acts, Act::Play);
            }
            return;
        }
        if s.rate_ppm != nominal {
            // The withdrawn burst is not yet reflected natively.
            return;
        }
        if !self.window.push(&s) {
            return;
        }
        // Two windows and one more of steady progression: a native start can
        // advance briefly, stall, then resume before progression is real.
        if self
            .window
            .steady(nominal)
            .is_none_or(|d| d < SETTLE_WINDOW_US)
        {
            if now_us.saturating_sub(self.last_action_us) >= STALL_US {
                self.correction();
                self.seek(now_us, lead, false, acts);
            }
            return;
        }
        // A rate change can leave the report flat at a wrong offset before it
        // converges (Media3 falls back to its playhead estimate until a new audio
        // timestamp arrives), which looks steady. Judge a burst's outcome no
        // sooner than this output takes to settle after a seek.
        if matches!(self.phase, Phase::Verify { burst: Some(_) })
            && now_us.saturating_sub(self.last_action_us) < lead.settle_us
        {
            return;
        }
        let Some(error) = self.window.error(&self.leader) else {
            return;
        };
        match self.phase {
            Phase::Seeking {
                from_pause,
                ahead_us,
            } => {
                let first = !lead.start_measured && !lead.seek_measured;
                let (learned, measured) = if from_pause {
                    (&mut lead.start_us, &mut lead.start_measured)
                } else {
                    (&mut lead.seek_us, &mut lead.seek_measured)
                };
                if self.trusted {
                    // A seek to position_at(now + lead) lands (latency - lead) * rate behind.
                    let latency = (i128::from(ahead_us)
                        + i128::from(error) * 1_000_000 / i128::from(nominal))
                    .clamp(0, i128::from(MAX_LEAD_US));
                    // The first measurement replaces the seed; later ones blend in,
                    // so jittery native seeks neither stick nor oscillate.
                    *learned = if *measured {
                        ((i128::from(*learned) + latency) / 2) as u64
                    } else {
                        latency as u64
                    };
                    *measured = true;
                    let settle = now_us.saturating_sub(self.last_action_us);
                    lead.settle_us = if first {
                        settle
                    } else {
                        (lead.settle_us + settle) / 2
                    };
                }
            }
            Phase::Verify { burst: Some(from) } if self.trusted => {
                // Achieved share of the planned correction (it planned to remove `from`).
                let achieved = (i128::from(from) - i128::from(error))
                    * i128::from(from.signum());
                let share = (achieved * 1_000_000
                    / i128::from(from.unsigned_abs().max(1)))
                .clamp(
                    i128::from(MIN_RATE_GAIN_PPM),
                    i128::from(MAX_RATE_GAIN_PPM),
                ) as u64;
                // Blended, never replaced: one noisy burst cannot swing the next.
                lead.rate_gain_ppm = (lead.rate_gain_ppm + share) / 2;
                lead.rate_measured = true;
            }
            _ => {}
        }
        self.phase = Phase::Verify { burst: None };
        self.evaluate(now_us, error, lead, acts);
    }

    fn complete(&mut self, now_us: u64, proven: bool, acts: &mut Vec<Act>) {
        self.muted = false;
        acts.push(Act::Unmute);
        self.phase = Phase::Fading {
            until_us: now_us.saturating_add(FADE_US),
            proven,
        };
    }

    fn evaluate(
        &mut self,
        now_us: u64,
        error: i64,
        lead: &Lead,
        acts: &mut Vec<Act>,
    ) {
        let magnitude = error.unsigned_abs();
        self.expected = Some(error);
        if self.jumps_only {
            if magnitude <= MAX_ALIGNMENT_US {
                self.phase = Phase::Done;
                acts.push(Act::Done { proven: false });
            } else {
                self.correction();
                self.seek(now_us, lead, false, acts);
            }
            return;
        }
        // Proof needs samples certain to SYNC_US (clock mapping plus the output's
        // own latency reporting, e.g. a Bluetooth route). Where proof is out of
        // reach, waiting cannot earn it: best alignment completes at once.
        let provable = self.window.uncertainty() <= SYNC_US;
        let proven = provable && magnitude < SYNC_US;
        let bound = self.alignment_bound_us(now_us);
        let offset_ppm = (magnitude.saturating_mul(1_000_000) / BURST_US)
            .clamp(MIN_OFFSET_PPM, MAX_OFFSET_PPM);
        let duration = (u128::from(magnitude) * 1_000_000 * 1_000_000
            / (u128::from(offset_ppm) * u128::from(lead.rate_gain_ppm.max(1))))
        .min(u128::from(STALL_US)) as u64;
        let burst_time =
            if magnitude <= RATE_RANGE_US && duration <= lead.settle_us {
                duration
            } else {
                0
            };
        if proven
            || (bound > SYNC_US && magnitude <= bound)
            || (!provable && magnitude <= BEST_EFFORT_US)
        {
            self.complete(now_us, proven, acts);
        } else if magnitude <= MAX_ALIGNMENT_US
            && now_us
                .saturating_add(burst_time)
                .saturating_add(lead.settle_us)
                .saturating_add(FADE_US)
                >= self.started_us.saturating_add(BEST_EFFORT_AFTER_US)
        {
            // Another correction cannot be measured before fallback. Keep
            // nominal playback and sample it until the final bound applies;
            // do not start a burst then guess that it landed at timer expiry.
        } else if magnitude > RATE_RANGE_US {
            self.correction();
            self.seek(now_us, lead, false, acts);
        } else {
            self.correction();
            let nominal = i128::from(self.leader.rate_ppm);
            let ppm = (nominal
                + nominal.abs() * i128::from(offset_ppm) / 1_000_000
                    * i128::from(error.signum()))
            .clamp(i128::from(i32::MIN), i128::from(i32::MAX))
                as i32;
            // Removes offset * duration of error, scaled by the share of a
            // burst this output actually delivers.
            if lead.settle_us < duration {
                // This output settles after a seek sooner than the burst would take.
                self.seek(now_us, lead, false, acts);
                return;
            }
            let until_us = now_us.saturating_add(duration);
            self.act(now_us, acts, Act::Rate { ppm });
            self.phase = Phase::Correcting {
                until_us,
                from_error: error,
            };
        }
    }
}
