//! Long-lived follower. Reuse handoff's muted acquisition for a hard jump,
//! then keep measuring. Correct a small persistent lead without repeatedly
//! seeking or muting audible playback. Only fresh samples establish readiness.
use super::{Acquisition, Act, Lead, SYNC_US, Sample, Window};
use crate::{
    party::PartyHealth,
    wire::{PlaybackTimeline, Rendering},
};

const NOMINAL: i32 = 1_000_000;
const HARD_US: u64 = 350_000;
const SEEK_QUIET_US: u64 = 1_500_000;
const FOLLOW_LIMIT_US: u64 = 6_000_000;
const MISSING_US: u64 = 2_000_000;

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
    acquisition: Option<(u64, Acquisition)>,
    window: Window,
    last_sample: Option<u64>,
    last_report: Option<PartyHealth>,
    ready_after: u64,
    after: u64,
    seek_after: u64,
    rate_until: Option<u64>,
    refresh: bool,
    reset: bool,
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
            acquisition: None,
            window: Window::default(),
            last_sample: None,
            last_report: None,
            ready_after: 0,
            after: 0,
            seek_after: 0,
            rate_until: None,
            refresh: true,
            reset: false,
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
        self.reset |= self.acquisition.take().is_some()
            || self.rate_until.take().is_some();
        self.rate_until = None;
        self.window = Window::default();
        self.seek_after = 0;
        self.refresh = true;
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
    }

    fn restore(&mut self, now: u64, out: &mut PartySyncStep) {
        self.invalidate(now);
        out.actions.push(Act::Rate { ppm: NOMINAL });
        out.actions.push(Act::Unmute);
    }

    fn acquire(&mut self, now: u64, out: &mut PartySyncStep) {
        self.invalidate(now);
        self.seek_after = now.saturating_add(SEEK_QUIET_US);
        self.rate_until = None;
        if self.fine && self.target.rate_ppm > 0 {
            let mut follower = Acquisition::new(self.target, now);
            out.actions.extend(follower.step(now, None, &mut self.lead));
            self.acquisition = Some((now, follower));
        } else {
            out.actions.push(Act::Seek {
                position_us: self.target.position_at(now),
            });
        }
        self.report(PartyHealth::Aligning, out);
    }

    /// Some queues explicitly report starvation without a position. That
    /// is useful evidence for the hold timer, never an alignment sample.
    pub fn buffering(&mut self, now: u64, requested: u64) -> PartySyncStep {
        let mut out = self.advance(now, None);
        if requested >= self.after && requested <= now {
            self.window = Window::default();
            self.report(PartyHealth::Buffering, &mut out);
        }
        out
    }

    pub fn advance(
        &mut self,
        now: u64,
        sample: Option<Sample>,
    ) -> PartySyncStep {
        let mut out = PartySyncStep::default();
        if self.reset {
            self.reset = false;
            self.restore(now, &mut out);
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
        if let Some(s) = sample {
            self.last_sample = Some(s.server_us);
        }
        let missing = self
            .last_sample
            .is_some_and(|last| now.saturating_sub(last) >= MISSING_US);
        if let Some((start, mut follower)) = self.acquisition.take() {
            if now.saturating_sub(start) >= FOLLOW_LIMIT_US {
                // No native proof within budget: never leave a real output
                // muted or accelerated indefinitely.
                self.restore(now, &mut out);
                self.seek_after = now.saturating_add(SEEK_QUIET_US);
                self.report(
                    if missing {
                        PartyHealth::Buffering
                    } else {
                        PartyHealth::Aligning
                    },
                    &mut out,
                );
                return out;
            }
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
            if missing
                || sample.is_some_and(|s| s.rendering == Rendering::Buffering)
            {
                health = PartyHealth::Buffering;
            }
            if sample.is_some() || missing || self.acquisition.is_none() {
                self.report(health, &mut out);
            }
            return out;
        }
        let Some(s) = sample else {
            if missing {
                self.report(PartyHealth::Buffering, &mut out);
            }
            return out;
        };
        if matches!(s.rendering, Rendering::Loading | Rendering::Buffering) {
            self.window = Window::default();
            self.report(
                if s.rendering == Rendering::Loading {
                    PartyHealth::Loading
                } else {
                    PartyHealth::Buffering
                },
                &mut out,
            );
            return out;
        }

        let playing = self.target.rate_ppm > 0;
        let delta =
            self.target.position_at(s.server_us).abs_diff(s.position_us);
        let changed = playing != (s.rendering == Rendering::Playing);
        let initial = std::mem::take(&mut self.refresh);
        // A pause crosses the network while the decoder is still moving.
        // Correct that travel once on a confirmed paused read. Subsequent
        // reads may land one frame early (e.g. 42 ms at 24 fps) and must
        // not repeatedly seek to a timestamp between frames.
        let correct_pause =
            !playing && !changed && self.fine && initial && delta > 30_000;
        let needs_seek = now >= self.seek_after
            && (correct_pause
                || (initial && delta > 100_000)
                || (!playing && delta > 75_000));
        if !playing && changed && !needs_seek {
            self.refresh = initial;
        }
        if changed && !(needs_seek && self.fine && playing) {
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
            && s.rendering == Rendering::Playing
        {
            out.actions.push(Act::Rate { ppm: NOMINAL });
            self.invalidate(now);
        }
        if needs_seek {
            self.acquire(now, &mut out);
            return out;
        }
        if changed || self.rate_until.is_some() {
            return out;
        }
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
                self.report(PartyHealth::Aligning, &mut out);
            }
            return out;
        }
        let Some(error) = self.window.error(&self.target) else {
            return out;
        };
        let magnitude = error.unsigned_abs();
        if now >= self.seek_after
            && magnitude > if self.fine { HARD_US } else { 200_000 }
        {
            self.acquire(now, &mut out);
        } else if self.fine
            && playing
            && steady
            && magnitude >= 40_000
            && magnitude <= HARD_US
            && now >= self.seek_after
        {
            // An audible trim is deliberately much gentler than the muted
            // handoff burst. Re-measure at normal rate before another trim.
            let offset = (magnitude / 2).clamp(10_000, 30_000);
            let duration = (magnitude * 1_000_000 / offset).min(4_000_000);
            out.actions.push(Act::Rate {
                ppm: NOMINAL + error.signum() as i32 * offset as i32,
            });
            self.rate_until = Some(now.saturating_add(duration));
            self.seek_after =
                now.saturating_add(duration).saturating_add(500_000);
            self.invalidate(now);
            self.report(PartyHealth::Aligning, &mut out);
        } else {
            let health = if self.fine
                && settled.is_some_and(|span| span >= 150_000)
                && magnitude < SYNC_US
                && self.window.uncertainty() <= SYNC_US
            {
                PartyHealth::Ready
            } else if magnitude <= HARD_US {
                PartyHealth::BestEffort
            } else {
                PartyHealth::Aligning
            };
            self.report(health, &mut out);
        }
        out
    }
}
