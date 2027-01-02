//! Use handoff acquisition for a deliberate jump or a new paused renderer.
//! Once a screen is running, correct only measured drift during sustained
//! progress. Waiting for the network is never a reason to mute or seek.
use super::{
    Acquisition, Act, Lead, MAX_LEAD_US, SYNC_US, Sample, Window, lock::Lock,
};
use crate::{
    party::PartyHealth,
    wire::{PlaybackTimeline, Rendering},
};

const NOMINAL: i32 = 1_000_000;
const TRIM_LIMIT_US: u64 = 1_000_000;
/// From here on a trim is worth being heard. Between screens that are close
/// to each other, a lock takes care of what is less.
const TRIM_FROM_US: u64 = 40_000;
/// A clock that may be off by more says too little about a room.
const LOCK_CLOCK_US: u64 = 10_000;
/// Where trims are no use, a screen this close is left alone.
const COARSE_LIMIT_US: u64 = 350_000;
/// An output can ignore its speed without saying so, as Android's direct
/// output for surround sound does. After this many trims in a row that
/// removed next to nothing, no other one follows until the party moves.
const IDLE_TRIMS: u8 = 2;
/// The same for jumps, unless the screen is a long way off.
const VAIN_JUMPS: u8 = 2;
// A positive keyframe seek can land several seconds in front of the
// party. Leave time for a reload, then release the parked decoder just
// before its actual first frame falls due.
const FRAME_LEAD_US: u64 = 450_000;
const RESUME_LEAD_US: u64 = 80_000;
const MAX_FRAME_WAIT_US: u64 = 15_000_000;
const SEEK_QUIET_US: u64 = 1_500_000;
const FOLLOW_LIMIT_US: u64 = 3_000_000;
const MISSING_US: u64 = 2_000_000;
// A seek can briefly report buffering during normal preroll. A longer
// gap, or clock error comparable to a noticeable slip, needs fresh proof.
const PREROLL_US: u64 = 650_000;
const CLOCK_LIMIT_US: u64 = 125_000;
const RECOVERY_US: u64 = 3_000_000;
const JUMP_QUIET_US: u64 = 30_000_000;
// Leave enough video after a skip for the decoder to refill. A long
// outage may exceed the entire cache, even on a healthy connection.
const BUFFER_RESERVE_US: u64 = 1_000_000;
const REFILLED_US: u64 = 5_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refresh {
    Join,
    Command,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PartySyncStep {
    pub actions: Vec<Act>,
    /// Edge-triggered. The server never needs a stream of positions.
    pub report: Option<PartyHealth>,
}

#[derive(Debug)]
pub struct PartyFollower {
    target: PlaybackTimeline,
    lead: Lead,
    fine: bool,
    keyframes: bool,
    acquisition: Option<(u64, Acquisition)>,
    window: Window,
    last_sample: Option<u64>,
    last_report: Option<PartyHealth>,
    ready_after: u64,
    after: u64,
    seek_after: u64,
    rate_until: Option<u64>,
    /// The error that the last trim started from, and how much of it the trim
    /// was to remove.
    trim: Option<(i64, u64)>,
    idle_trims: u8,
    /// How long the last jump of a running screen was expected to take.
    jump: Option<u64>,
    vain_jumps: u8,
    refresh: Option<Refresh>,
    recovering: bool,
    moving_since: Option<u64>,
    jump_after: u64,
    near: bool,
    lock: Lock,
}

impl PartyFollower {
    /// `fine` means that the output supports temporary rate and gain and
    /// supplies continuous observations. A coarse output uses pause and seek
    /// and never asserts frame-accurate alignment.
    pub fn new(target: PlaybackTimeline, lead: Lead, fine: bool) -> Self {
        Self {
            target,
            lead,
            fine,
            keyframes: false,
            acquisition: None,
            window: Window::default(),
            last_sample: None,
            last_report: None,
            ready_after: 0,
            after: 0,
            seek_after: 0,
            rate_until: None,
            trim: None,
            idle_trims: 0,
            jump: None,
            vain_jumps: 0,
            refresh: Some(Refresh::Join),
            recovering: false,
            moving_since: None,
            jump_after: 0,
            near: false,
            lock: Lock::default(),
        }
    }

    /// Whether another screen that plays along can be heard from here. Only
    /// then is an error closed that nobody notices on a screen of its own.
    pub fn near(&mut self, near: bool) {
        self.near = near;
    }

    fn let_go(&mut self, out: &mut PartySyncStep) {
        if let Some(ppm) = self.lock.release() {
            out.actions.push(Act::Pace { ppm });
        }
    }

    /// A decoder that starts only on a random access point. The adapter
    /// must use the following keyframe for forward seeks while the room
    /// plays and report where the decoder actually landed, even on pause.
    pub fn keyframes(target: PlaybackTimeline) -> Self {
        Self {
            keyframes: true,
            ..Self::new(target, Lead::default(), false)
        }
    }

    /// Called for each newer transport revision (including a permission
    /// change which kept the anchor). Each revision gets its own report.
    pub fn retarget(&mut self, target: PlaybackTimeline) {
        self.last_report = None;
        if self.target != target {
            self.target = target;
            self.resync();
        }
    }

    pub fn resync(&mut self) {
        self.window = Window::default();
        self.moving_since = None;
        self.seek_after = 0;
        self.idle_trims = 0;
        self.jump = None;
        self.vain_jumps = 0;
        self.refresh = Some(Refresh::Command);
        self.last_report = None;
        self.ready_after = 0;
    }

    fn report(&mut self, health: PartyHealth, out: &mut PartySyncStep) {
        // A single uncertain read demotes immediately. Require sustained
        // evidence to upgrade again so a frame near the proof boundary
        // cannot flash the roster or fan out a report on every sample.
        let observed = self.last_sample.unwrap_or_default();
        if health == PartyHealth::BestEffort {
            self.ready_after = observed.saturating_add(750_000);
        } else if health == PartyHealth::Ready
            && self.last_report == Some(PartyHealth::BestEffort)
            && observed < self.ready_after
        {
            return;
        }
        if self.last_report != Some(health) {
            out.report = Some(health);
            self.last_report = Some(health);
        }
    }

    fn invalidate(&mut self, now: u64) {
        self.after = now;
        self.window = Window::default();
        self.moving_since = None;
    }

    fn cancel_correction(&mut self, now: u64, out: &mut PartySyncStep) {
        self.let_go(out);
        let acquiring = self.acquisition.take();
        self.trim = None;
        if self.rate_until.take().is_some() || acquiring.is_some() {
            self.invalidate(now);
            out.actions.push(Act::Rate { ppm: NOMINAL });
        }
        if acquiring.is_some_and(|(_, a)| a.muted) {
            out.actions.push(Act::Unmute);
        }
    }

    /// Expected seek time. A keyframe decoder can wait at its next frame
    /// while the room catches up. Other audible outputs need measured latency.
    fn jump_lead(&self) -> u64 {
        if self.keyframes {
            // A forward keyframe can overshoot by an entire GOP. Its wait
            // is not evidence of negative seek latency.
            self.lead.seek_us.max(FRAME_LEAD_US)
        } else if self.fine || self.lead.seek_measured {
            self.lead.seek_delay_us(false)
        } else {
            0
        }
    }

    fn acquire(&mut self, now: u64, out: &mut PartySyncStep) {
        self.let_go(out);
        self.invalidate(now);
        self.seek_after = now.saturating_add(SEEK_QUIET_US);
        self.rate_until = None;
        self.trim = None;
        self.jump = None;
        if self.fine && self.target.rate_ppm > 0 {
            let mut follower = Acquisition::new(self.target, now);
            out.actions.extend(follower.step(now, None, &mut self.lead));
            self.acquisition = Some((now, follower));
        } else {
            let lead = self.jump_lead();
            self.jump = (self.target.rate_ppm > 0).then_some(lead);
            out.actions.push(Act::Seek {
                position_us: self.target.position_at(now.saturating_add(lead)),
            });
        }
        self.report(PartyHealth::Aligning, out);
    }

    /// A native starvation event can lack a position. It still invalidates
    /// progression, but must never be counted as an alignment sample.
    pub fn buffering(&mut self, now: u64, requested: u64) -> PartySyncStep {
        self.observe(now, None, Some(requested), None)
    }

    pub fn advance(
        &mut self,
        now: u64,
        sample: Option<Sample>,
    ) -> PartySyncStep {
        self.advance_with_buffer(now, sample, None)
    }

    /// Contiguous playable time ahead of this observation, when the native
    /// engine exposes it. An unknown buffer still requires measured travel.
    pub fn advance_with_buffer(
        &mut self,
        now: u64,
        sample: Option<Sample>,
        buffered_us: Option<u64>,
    ) -> PartySyncStep {
        let mut step = self.observe(now, sample, None, buffered_us);
        // Park before a forward jump. Play is issued from the first fresh
        // observation of the landed frame, never from the requested time.
        if self.keyframes && self.target.rate_ppm > 0
            && let Some(s) = sample
            && step.actions.iter().any(|a| matches!(a, Act::Seek { position_us } if *position_us > s.position_us))
        {
            if s.rendering == Rendering::Playing {
                step.actions.insert(0, Act::Pause);
            }
            self.after = now.saturating_add(150_000);
        }
        step
    }

    fn observe(
        &mut self,
        now: u64,
        sample: Option<Sample>,
        starvation: Option<u64>,
        buffered_us: Option<u64>,
    ) -> PartySyncStep {
        let mut out = PartySyncStep::default();
        if !self.near || self.target.rate_ppm == 0 {
            self.let_go(&mut out);
        }
        if self.refresh == Some(Refresh::Command) {
            self.cancel_correction(now, &mut out);
        }
        if self.rate_until.is_some_and(|until| now >= until) {
            self.rate_until = None;
            out.actions.push(Act::Rate { ppm: NOMINAL });
            self.invalidate(now);
        }
        let sample = sample.filter(|s| {
            s.requested_us >= self.after
                && s.requested_us <= s.server_us
                && s.server_us <= now
                && now.saturating_sub(s.server_us) < MISSING_US
                && self.last_sample.is_none_or(|last| s.server_us > last)
        });
        let missing = self
            .last_sample
            .is_some_and(|last| now.saturating_sub(last) >= MISSING_US);
        let gap = self
            .last_sample
            .is_some_and(|last| now.saturating_sub(last) >= PREROLL_US);
        let waiting = starvation.is_some_and(|requested| {
            requested >= self.after
                && requested <= now
                && now - requested < MISSING_US
                && self.last_sample.is_none_or(|last| requested >= last)
        }) || sample.is_some_and(|s| {
            matches!(s.rendering, Rendering::Loading | Rendering::Buffering)
        });
        let playing = self.target.rate_ppm > 0;
        let uncertain =
            sample.is_some_and(|s| s.uncertainty_us > CLOCK_LIMIT_US);
        let preroll = self
            .acquisition
            .as_ref()
            .is_some_and(|(start, _)| now.saturating_sub(*start) < PREROLL_US);
        let timed_out = self.acquisition.as_ref().is_some_and(|(start, _)| {
            now.saturating_sub(*start) >= FOLLOW_LIMIT_US
        });
        if let Some(s) = sample {
            self.last_sample = Some(s.server_us);
        }
        let low_buffer = sample
            .is_some_and(|s| s.rendering == Rendering::Playing)
            && buffered_us.is_some_and(|ahead| ahead < BUFFER_RESERVE_US)
            && !preroll;
        if playing
            && (uncertain
                || low_buffer
                || gap
                || timed_out
                || (waiting && !preroll && self.refresh.is_none()))
        {
            self.recovering = true;
            self.moving_since = None;
            self.window = Window::default();
            self.cancel_correction(now, &mut out);
        }
        if waiting || missing && sample.is_none() {
            self.window = Window::default();
            self.moving_since = None;
            let loading =
                sample.is_some_and(|s| s.rendering == Rendering::Loading);
            self.report(
                if loading {
                    PartyHealth::Loading
                } else {
                    PartyHealth::Buffering
                },
                &mut out,
            );
            return out;
        }
        if let Some((start, mut follower)) = self.acquisition.take() {
            let acts = follower.step(now, sample, &mut self.lead);
            let mut health = PartyHealth::Aligning;
            for act in acts {
                match act {
                    Act::Done { proven } => {
                        health = if proven {
                            PartyHealth::Ready
                        } else {
                            PartyHealth::BestEffort
                        }
                    }
                    _ => out.actions.push(act),
                }
            }
            if !follower.is_done() {
                self.acquisition = Some((start, follower));
            }
            if sample.is_some() || self.acquisition.is_none() {
                self.report(health, &mut out);
            }
            return out;
        }
        let Some(s) = sample else {
            return out;
        };

        let delta =
            self.target.position_at(s.server_us).abs_diff(s.position_us);
        let changed = playing != (s.rendering == Rendering::Playing);
        let initial = self.refresh.take();
        if self.keyframes && playing && !uncertain {
            let ahead =
                s.position_us.saturating_sub(self.target.position_at(now));
            let release = if changed {
                RESUME_LEAD_US
            } else {
                COARSE_LIMIT_US
            };
            // An explicit backward jump must still take effect. During a
            // hold compare against the moving room clock on each fresh
            // sample. A local pause must never pause the rest of the room.
            if initial != Some(Refresh::Command)
                && (release..=MAX_FRAME_WAIT_US).contains(&ahead)
            {
                if !changed {
                    out.actions.push(Act::Pause);
                    self.invalidate(now);
                    self.after = now.saturating_add(150_000);
                }
                self.jump = None;
                self.report(PartyHealth::Aligning, &mut out);
                return out;
            }
        }
        // A pause crosses the network while the decoder is still moving.
        // Correct that travel once on a confirmed paused read. Subsequent
        // reads may land one frame early (e.g. 42 ms at 24 fps) and must
        // not repeatedly seek to a timestamp between frames.
        let correct_pause = !playing
            && !changed
            && self.fine
            && initial.is_some()
            && delta > 30_000;
        // A new link may already have an audible player. In that case
        // measure drift first. Explicit seeks and paused joins are different.
        let jump = initial == Some(Refresh::Command)
            || initial == Some(Refresh::Join)
                && (changed || !playing || !self.fine);
        // A small mismatch at join is preferable to skipping several
        // seconds and then waiting at the next keyframe.
        let threshold = if self.keyframes && playing {
            COARSE_LIMIT_US
        } else {
            100_000
        };
        let needs_seek = now >= self.seek_after
            && (correct_pause
                || (jump && delta > threshold)
                // A paused keyframe cannot get any closer by repeating
                // the same seek between random access points.
                || (!playing && !self.keyframes && delta > 75_000));
        if !playing && changed && !needs_seek {
            self.refresh = initial;
        }
        if changed
            && !(needs_seek
                && playing
                && (self.keyframes || self.fine && !self.recovering))
        {
            out.actions
                .push(if playing { Act::Play } else { Act::Pause });
            self.invalidate(now);
            self.after = now.saturating_add(250_000);
            self.report(PartyHealth::Aligning, &mut out);
        }
        if self.fine
            && self.rate_until.is_none()
            && playing
            && s.rate_ppm != NOMINAL
            && out.actions.is_empty()
            && s.rendering == Rendering::Playing
        {
            out.actions.push(Act::Rate { ppm: NOMINAL });
            self.invalidate(now);
        }
        if needs_seek {
            if playing && self.recovering && !self.keyframes {
                // Honour the requested position once, without starting a
                // muted acquisition loop on a link already under strain.
                self.let_go(&mut out);
                out.actions.push(Act::Seek {
                    position_us: self.target.position_at(now),
                });
                self.jump = Some(0);
                self.invalidate(now);
                self.seek_after = now.saturating_add(SEEK_QUIET_US);
                self.report(PartyHealth::BestEffort, &mut out);
            } else {
                self.acquire(now, &mut out);
            }
            return out;
        }
        if changed {
            return out;
        }
        if playing && (uncertain || low_buffer) {
            self.report(PartyHealth::BestEffort, &mut out);
            return out;
        }
        self.follow(now, s, buffered_us, out)
    }

    fn follow(
        &mut self,
        now: u64,
        s: Sample,
        buffered_us: Option<u64>,
        mut out: PartySyncStep,
    ) -> PartySyncStep {
        let playing = self.target.rate_ppm > 0;
        if !self.window.push(&s) {
            return out;
        }
        let settled = self.window.steady(self.target.rate_ppm);
        let steady = settled.is_some();
        let span = self
            .window
            .points
            .front()
            .map_or(0, |p| s.server_us.saturating_sub(p.server_us));
        if !steady && span < 500_000 {
            if self.last_report.is_none() {
                self.report(
                    if self.recovering {
                        PartyHealth::BestEffort
                    } else {
                        PartyHealth::Aligning
                    },
                    &mut out,
                );
            }
            return out;
        }
        // A renderer may keep reporting Playing while its frame is frozen.
        // Check actual travel, allowing for two 24 fps frame boundaries. A
        // quiet timer alone, or a series of repeated frames, cannot reopen
        // correction after a stall.
        let moving_for = if playing {
            let first = self.window.points.front().unwrap();
            let travelled = s.position_us.saturating_sub(first.position_us);
            if travelled.abs_diff(span) > 90_000 {
                // Right after a trim that the output ignored, the report has
                // to wait for the sound.
                if self.rate_until.is_none() && self.trim.is_some() {
                    self.idle_trims = self.idle_trims.saturating_add(1);
                }
                self.recovering = true;
                self.moving_since = None;
                self.cancel_correction(now, &mut out);
                self.report(PartyHealth::BestEffort, &mut out);
                return out;
            }
            let since = *self.moving_since.get_or_insert(first.server_us);
            let elapsed = s.server_us.saturating_sub(since);
            if self.recovering && elapsed < RECOVERY_US {
                self.report(PartyHealth::BestEffort, &mut out);
                return out;
            }
            self.recovering = false;
            elapsed
        } else {
            0
        };
        if self.rate_until.is_some() {
            return out;
        }
        let Some(error) = self.window.error(&self.target) else {
            return out;
        };
        if steady && let Some((from, planned)) = self.trim.take() {
            let removed = (i128::from(from) - i128::from(error))
                * i128::from(from.signum());
            self.idle_trims = if removed * 4 < i128::from(planned) {
                self.idle_trims.saturating_add(1)
            } else {
                0
            };
        }
        let trims = self.fine && self.idle_trims < IDLE_TRIMS;
        let limit = if trims {
            TRIM_LIMIT_US
        } else {
            COARSE_LIMIT_US
        };
        let magnitude = error.unsigned_abs();
        if steady && let Some(expected) = self.jump.take() {
            // It landed off by as much as it took longer than expected.
            let took = i128::from(expected) + i128::from(error);
            self.lead.seek_us = took.clamp(0, i128::from(MAX_LEAD_US)) as u64;
            self.lead.seek_measured = true;
            self.vain_jumps = if magnitude > limit {
                self.vain_jumps.saturating_add(1)
            } else {
                0
            };
        }
        let precise = magnitude > self.window.uncertainty();
        let lead = self.jump_lead();
        let refill = magnitude
            .saturating_add(lead)
            .saturating_add(BUFFER_RESERVE_US)
            .min(REFILLED_US);
        if playing
            && precise
            && moving_for >= SEEK_QUIET_US
            && now >= self.jump_after.max(self.seek_after)
            && buffered_us.is_none_or(|ahead| ahead >= refill)
            && magnitude > limit
            && (magnitude > TRIM_LIMIT_US || self.vain_jumps < VAIN_JUMPS)
        {
            // A multi-second miss cannot be closed promptly at 3%. One
            // audible jump, then a long cooldown even if the seek buffers.
            self.let_go(&mut out);
            out.actions.push(Act::Seek {
                position_us: self.target.position_at(now.saturating_add(lead)),
            });
            self.trim = None;
            self.jump = Some(lead);
            self.jump_after = now.saturating_add(JUMP_QUIET_US);
            self.seek_after = now.saturating_add(SEEK_QUIET_US);
            self.invalidate(now);
            self.report(PartyHealth::Aligning, &mut out);
        } else if trims
            && playing
            && steady
            && precise
            && magnitude >= TRIM_FROM_US
            && (magnitude <= TRIM_LIMIT_US || now < self.jump_after)
            && now >= self.seek_after
        {
            // An audible trim is deliberately much gentler than the muted
            // handoff burst. Re-measure at normal rate before another trim.
            self.let_go(&mut out);
            let offset = (magnitude / 2).clamp(10_000, 30_000);
            let duration =
                (magnitude.saturating_mul(1_000_000) / offset).min(4_000_000);
            out.actions.push(Act::Rate {
                ppm: NOMINAL + error.signum() as i32 * offset as i32,
            });
            self.trim =
                Some((error, offset.saturating_mul(duration) / 1_000_000));
            self.rate_until = Some(now.saturating_add(duration));
            self.seek_after =
                now.saturating_add(duration).saturating_add(500_000);
            self.invalidate(now);
            self.report(PartyHealth::Aligning, &mut out);
        } else {
            if !trims || !playing || self.window.uncertainty() > LOCK_CLOCK_US {
                self.let_go(&mut out);
            } else if self.near
                && steady
                && self.lock.due(now)
                && let Some(error) = self.window.middle(&self.target)
                && let Some(ppm) = self.lock.judge(now, error)
            {
                out.actions.push(Act::Pace { ppm });
            }
            let health = if self.fine
                && settled.is_some_and(|span| span >= 150_000)
                && magnitude < SYNC_US
                && self.window.uncertainty() <= SYNC_US
            {
                PartyHealth::Ready
            } else {
                PartyHealth::BestEffort
            };
            self.report(health, &mut out);
        }
        out
    }
}
