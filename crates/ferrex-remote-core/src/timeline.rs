use crate::wire::{PlaybackTimeline, Session};
use uuid::Uuid;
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
        || previous.timeline.clock_id != current.timeline.clock_id
        || previous.timeline.rate_ppm != current.timeline.rate_ppm
        || previous
            .timeline
            .position_at(now_us)
            .abs_diff(current.timeline.position_at(now_us))
            > 500_000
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
#[derive(Debug, PartialEq, Eq)]
pub enum Correction {
    None,
    Rate { ppm: i32 },
    Seek { us: u64 },
}
pub fn correction(
    leader: PlaybackTimeline,
    follower: PlaybackTimeline,
    now_us: u64,
) -> Option<Correction> {
    if leader.clock_id != follower.clock_id {
        return None;
    }
    let position = leader.position_at(now_us);
    let error = i128::from(position) - i128::from(follower.position_at(now_us));
    let abs = error.unsigned_abs();
    Some(if abs < 15_000 {
        Correction::None
    } else if abs > 300_000 || leader.rate_ppm == 0 {
        Correction::Seek { us: position }
    } else {
        // Native50ms drift otherwise sits at the0.5% floor for seconds.
        // One-second proportional response stays within the approved bounds.
        let delta = abs.clamp(5_000, 30_000) as i128;
        Correction::Rate {
            ppm: (i128::from(leader.rate_ppm)
                + i128::from(leader.rate_ppm).abs() * delta * error.signum()
                    / 1_000_000)
                .clamp(i128::from(i32::MIN), i128::from(i32::MAX))
                as i32,
        }
    })
}
/// Device-side native observation barrier for the current Follow. Start a fresh
/// instance for each command; send factual State before its successful Result.
#[derive(Default)]
pub struct Alignment {
    previous: Option<PlaybackTimeline>,
}
impl Alignment {
    pub fn observe(
        &mut self,
        leader: &Session,
        native: &Session,
        uncertainty_us: u64,
    ) -> bool {
        let sample = native.timeline;
        if leader.id != native.id
            || leader.item != native.item
            || native.role != crate::wire::Role::Follower
            || leader.timeline.clock_id != sample.clock_id
            || leader.rendering != native.rendering
            || !matches!(
                native.rendering,
                crate::wire::Rendering::Playing
                    | crate::wire::Rendering::Paused
            )
            || sample.rate_ppm != leader.timeline.rate_ppm
            || sample
                .position_us
                .abs_diff(leader.timeline.position_at(sample.anchor_us))
                .saturating_add(uncertainty_us)
                >= 15_000
        {
            self.previous = None;
            return false;
        }
        let previous = self.previous.replace(sample);
        previous.is_some_and(|p| {
            p.clock_id == sample.clock_id
                && sample.anchor_us > p.anchor_us
                && if native.rendering == crate::wire::Rendering::Paused {
                    sample.position_us == p.position_us
                } else {
                    sample.position_us != p.position_us
                        && (i128::from(sample.position_us)
                            - i128::from(p.position_us))
                        .signum()
                            == i128::from(sample.rate_ppm).signum()
                }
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
        || previous
            .timeline
            .position_at(now_us)
            .abs_diff(current.timeline.position_at(now_us))
            >= 15_000
}
