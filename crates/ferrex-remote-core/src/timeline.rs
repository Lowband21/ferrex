use crate::wire::{PlaybackTimeline, Session};
use std::{cmp::Reverse, collections::VecDeque};
use uuid::Uuid;

/// A native player's position estimated through the upper envelope of its
/// recent samples. Players report the position of their sound, but a film
/// without any is reported by its pictures, which step by up to 42 ms at 24 a
/// second. Projecting the last few forward keeps a published timeline from
/// jittering by one.
#[derive(Clone, Debug, Default)]
pub struct Envelope {
    points: VecDeque<(u64, u64)>,
    rate_ppm: i32,
}
impl Envelope {
    /// Samples older than this no longer shape the estimate.
    const SPAN_US: u64 = 300_000;
    /// A sample this far from the estimate is a discontinuity (seek), not a frame step.
    const JUMP_US: i128 = 100_000;

    /// Records a sample at `rate_ppm` and returns the position at `server_us`.
    pub fn observe(
        &mut self,
        server_us: u64,
        position_us: u64,
        rate_ppm: i32,
    ) -> u64 {
        let project = |&(at, position): &(u64, u64)| {
            i128::from(position)
                + (i128::from(server_us) - i128::from(at))
                    * i128::from(rate_ppm)
                    / 1_000_000
        };
        let ordered = self.points.back().is_none_or(|&(at, _)| at < server_us);
        let estimate = self.points.iter().map(project).max();
        if rate_ppm != self.rate_ppm
            || !ordered
            || estimate.is_some_and(|e| {
                (e - i128::from(position_us)).abs() > Self::JUMP_US
            })
        {
            self.reset();
            self.rate_ppm = rate_ppm;
        }
        let estimate = self
            .points
            .iter()
            .map(project)
            .max()
            .unwrap_or(0)
            .max(i128::from(position_us));
        self.points.push_back((server_us, position_us));
        while self.points.front().is_some_and(|&(at, _)| {
            at.saturating_add(Self::SPAN_US) < server_us
        }) {
            self.points.pop_front();
        }
        estimate.clamp(0, i128::from(u64::MAX)) as u64
    }

    /// Forget the samples (a seek or other known discontinuity).
    pub fn reset(&mut self) {
        self.points.clear();
    }
}
impl PlaybackTimeline {
    /// Saturating arithmetic also handles reverse playback and future anchors.
    pub fn position_at(self, server_us: u64) -> u64 {
        let elapsed = i128::from(server_us) - i128::from(self.anchor_us);
        (i128::from(self.position_us)
            + elapsed * i128::from(self.rate_ppm) / 1_000_000)
            .clamp(0, i128::from(u64::MAX)) as u64
    }
    pub fn reanchor(self, clock_id: Uuid, server_us: u64) -> Self {
        // An old boot's anchor cannot be extrapolated against a new clock.
        let position_us = if self.clock_id == clock_id {
            self.position_at(server_us)
        } else {
            self.position_us
        };
        Self {
            clock_id,
            anchor_us: server_us,
            position_us,
            rate_ppm: self.rate_ppm,
        }
    }
}
/// Adapter helper: discontinuities publish immediately; ordinary progression does not.
/// The caller supplies the complete player snapshot in the current server clock.
pub fn needs_state(previous: &Session, current: &Session, now_us: u64) -> bool {
    previous.role != current.role
        || previous.id != current.id
        || previous.owner_rev != current.owner_rev
        || previous.item != current.item
        || previous.rendering != current.rendering
        || previous.queue != current.queue
        || previous.outputs != current.outputs
        || previous.members != current.members
        || previous.duration_us != current.duration_us
        || timeline_needs_state(
            previous.timeline,
            current.timeline,
            now_us,
            false,
        )
}

/// The timeline part of `needs_state` (`shared`: of `shared_needs_state`): a
/// changed clock or rate, or drift past the publication bound. Native
/// adapters compare the rest of a session themselves and get this part per
/// sample from `RemoteClockHandle::sample`.
pub fn timeline_needs_state(
    previous: PlaybackTimeline,
    current: PlaybackTimeline,
    now_us: u64,
    shared: bool,
) -> bool {
    let drift = previous
        .position_at(now_us)
        .abs_diff(current.position_at(now_us));
    previous.clock_id != current.clock_id
        || previous.rate_ppm != current.rate_ppm
        || drift > 500_000
        || (shared && drift >= 15_000)
}

pub fn state_changed(
    previous: &crate::wire::DeviceState,
    current: &crate::wire::DeviceState,
    now_us: u64,
) -> bool {
    previous.name != current.name
        || previous.accepts_remote_start != current.accepts_remote_start
        || previous.background != current.background
        || previous.volume_ppm != current.volume_ppm
        || previous.last_intents != current.last_intents
        || match (&previous.session, &current.session) {
            (Some(a), Some(b)) => needs_state(a, b, now_us),
            (None, None) => false,
            _ => true,
        }
}

/// One ping, by the two clocks that it met.
#[derive(Clone, Copy, Debug)]
struct ClockSample {
    client_us: u64,
    offset_us: i128,
    rtt_us: u64,
}

/// A line through the quickest round trips. One on its own is wrong by half of
/// what its two ways differ by, and two that are close in time say nothing of
/// how fast the clocks part.
#[derive(Clone, Copy, Debug)]
struct ClockFit {
    client_us: f64,
    /// Relative to `base_us`, which keeps the large part in whole numbers.
    offset_us: f64,
    base_us: i128,
    drift: f64,
    rtt_us: u64,
}
impl ClockFit {
    const QUICKEST: usize = 12;
    /// Of a round trip that takes longer than the quickest by this much, its
    /// offset counts for a quarter.
    const SLOWER_US: f64 = 1_000.0;
    /// Two clocks usually part by about this much. What looks like more may
    /// be the network, if the quickest differ a lot or lie close together.
    const USUAL_DRIFT: f64 = 30e-6;
    /// No network is steadier than this.
    const STEADY_US: f64 = 20.0;
    /// More than any two working clocks part by.
    const MAX_DRIFT: f64 = 500e-6;

    fn of(samples: &VecDeque<ClockSample>) -> Option<Self> {
        let mut quick: Vec<_> = samples.iter().collect();
        quick.sort_by_key(|s| (s.rtt_us, Reverse(s.client_us)));
        quick.truncate((quick.len() / 2).clamp(1, Self::QUICKEST));
        let best = **quick.first()?;
        let points: Vec<_> = quick
            .iter()
            .map(|s| {
                let slower = (s.rtt_us - best.rtt_us) as f64;
                let weight = (1.0 + slower / Self::SLOWER_US).powi(-2);
                let at = s.client_us as f64 - best.client_us as f64;
                let offset = (s.offset_us - best.offset_us) as f64;
                (weight, at, offset, slower / 2.0)
            })
            .collect();
        let weight: f64 = points.iter().map(|(w, ..)| w).sum();
        let mean = |f: &dyn Fn(f64, f64, f64) -> f64| {
            let sum: f64 =
                points.iter().map(|(w, t, o, s)| w * f(*t, *o, *s)).sum();
            sum / weight
        };
        let at = mean(&|t, _, _| t);
        let offset = mean(&|_, o, _| o);
        let noise = mean(&|_, _, slower| slower).max(Self::STEADY_US);
        let doubt = (noise / Self::USUAL_DRIFT).powi(2) / points.len() as f64;
        let drift = mean(&|t, o, _| (t - at) * (o - offset))
            / (mean(&|t, _, _| (t - at) * (t - at)) + doubt);
        Some(Self {
            client_us: best.client_us as f64 + at,
            offset_us: offset,
            base_us: best.offset_us,
            drift: drift.clamp(-Self::MAX_DRIFT, Self::MAX_DRIFT),
            rtt_us: best.rtt_us,
        })
    }

    fn offset_at(&self, client_us: u64) -> i128 {
        let since = client_us as f64 - self.client_us;
        self.base_us + (self.offset_us + since * self.drift).round() as i128
    }
}

/// What the clock of the server says, from four timestamps of each ping over
/// about a minute. Inputs are monotonic microseconds; these estimates describe
/// clock mapping, never physical audio/display latency.
#[derive(Default, Debug)]
pub struct ClockSync {
    boot: Option<Uuid>,
    samples: VecDeque<ClockSample>,
    fit: Option<ClockFit>,
}
impl ClockSync {
    const SAMPLES: usize = 64;
    /// Beyond what its round trip allows, a sample may miss the line by this.
    const SLACK_US: u128 = 5_000;

    pub fn reset(&mut self, boot: Uuid) {
        self.boot = Some(boot);
        self.samples.clear();
        self.fit = None;
    }
    pub fn observe(
        &mut self,
        boot: Uuid,
        c0: u64,
        s1: u64,
        s2: u64,
        c3: u64,
    ) -> bool {
        if self.boot != Some(boot) {
            self.reset(boot);
        }
        let Some(client_elapsed) = c3.checked_sub(c0) else {
            return false;
        };
        let Some(server_elapsed) = s2.checked_sub(s1) else {
            return false;
        };
        let Some(rtt_us) = client_elapsed.checked_sub(server_elapsed) else {
            return false;
        };
        let sample = ClockSample {
            client_us: c0 + client_elapsed / 2,
            offset_us: ((i128::from(s1) - i128::from(c0))
                + (i128::from(s2) - i128::from(c3)))
                / 2,
            rtt_us,
        };
        // No network can put the offset off by more than half the round trip.
        // A clock that stood still while its computer slept can.
        if self.fit.is_some_and(|fit| {
            fit.offset_at(sample.client_us).abs_diff(sample.offset_us)
                > u128::from(rtt_us / 2 + fit.rtt_us / 2) + Self::SLACK_US
        }) {
            self.samples.clear();
        }
        if self.samples.len() == Self::SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
        self.fit = ClockFit::of(&self.samples);
        true
    }
    pub fn server_us(&self, client_us: u64) -> Option<u64> {
        let offset = self.fit?.offset_at(client_us);
        Some(
            (i128::from(client_us) + offset).clamp(0, i128::from(u64::MAX))
                as u64,
        )
    }
    pub fn uncertainty_us(&self) -> Option<u64> {
        Some(self.fit?.rtt_us.div_ceil(2))
    }
    /// Use measured RTT as scheduling lead; it is neither another timeout nor proof
    /// that a native decoder presents a frame at this instant.
    pub fn future(
        &self,
        timeline: PlaybackTimeline,
        client_us: u64,
    ) -> Option<PlaybackTimeline> {
        if Some(timeline.clock_id) != self.boot {
            return None;
        }
        let anchor_us =
            self.server_us(client_us)?.saturating_add(self.fit?.rtt_us);
        Some(PlaybackTimeline {
            anchor_us,
            position_us: timeline.position_at(anchor_us),
            ..timeline
        })
    }
}
/// Shared sessions publish discontinuities (including explicit same-item seek)
/// or >=15ms drift; stable progression still produces no State stream.
pub fn shared_needs_state(
    previous: &Session,
    current: &Session,
    now_us: u64,
    discontinuity: bool,
) -> bool {
    discontinuity
        || needs_state(previous, current, now_us)
        || timeline_needs_state(
            previous.timeline,
            current.timeline,
            now_us,
            true,
        )
}
