use crate::wire::{PlaybackTimeline, Session};
use std::collections::VecDeque;
use uuid::Uuid;

/// A native player's position estimated through the upper envelope of its
/// recent samples. mpv reports the presented frame's timestamp, at or behind
/// the true position by up to a frame (42 ms at 24 fps); projecting the last
/// few frames forward recovers the true one, so a published timeline does not
/// jitter by a frame.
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

/// Four-timestamp, bounded minimum-RTT estimate. Inputs are monotonic microseconds;
/// these estimates describe clock mapping, never physical audio/display latency.
#[derive(Clone, Copy, Debug)]
struct ClockSample {
    client_us: u64,
    offset_us: i128,
    rtt_us: u64,
}
#[derive(Default, Debug)]
pub struct ClockSync {
    boot: Option<Uuid>,
    samples: std::collections::VecDeque<ClockSample>,
    drift_ppm: i128,
}
impl ClockSync {
    pub fn reset(&mut self, boot: Uuid) {
        self.boot = Some(boot);
        self.samples.clear();
        self.drift_ppm = 0;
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
        let previous = self.best();
        if self.samples.len() == 16 {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
        if let Some(old) = previous
            && let Some(best) = self.best()
            && best.client_us > old.client_us
        {
            let measured = (best.offset_us - old.offset_us) * 1_000_000
                / i128::from(best.client_us - old.client_us);
            self.drift_ppm += (measured - self.drift_ppm) / 8;
        }
        true
    }
    fn best(&self) -> Option<ClockSample> {
        self.samples.iter().min_by_key(|s| s.rtt_us).copied()
    }
    pub fn server_us(&self, client_us: u64) -> Option<u64> {
        let best = self.best()?;
        Some(
            (i128::from(client_us) + best.offset_us)
                .saturating_add(
                    (i128::from(client_us) - i128::from(best.client_us))
                        .saturating_mul(self.drift_ppm)
                        / 1_000_000,
                )
                .clamp(0, i128::from(u64::MAX)) as u64,
        )
    }
    pub fn uncertainty_us(&self) -> Option<u64> {
        Some(self.best()?.rtt_us.div_ceil(2))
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
        let anchor_us = self
            .server_us(client_us)?
            .saturating_add(self.best()?.rtt_us);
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
