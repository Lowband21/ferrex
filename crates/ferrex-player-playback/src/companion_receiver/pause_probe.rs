//! Correlates native replies only; unsolicited properties never enter this chain.
use ferrex_player_mpv::{MpvAsyncReply, MpvNode, MpvRequestId, MpvRequestKind};
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Debug, Clone, Copy)]
enum Phase {
    Deferred,
    Setter(MpvRequestId),
    Pause(MpvRequestId),
    Position(MpvRequestId),
}

#[derive(Debug)]
pub(crate) struct PauseProbe {
    pub correlation: Uuid,
    paused: bool,
    deadline: Instant,
    phase: Phase,
}

#[derive(Debug, PartialEq)]
pub(crate) enum ProbeStep {
    Ignore,
    QueryPause,
    QueryPosition,
    Confirmed(Duration),
    Unknown,
}

impl PauseProbe {
    pub fn new(
        correlation: Uuid,
        paused: bool,
        deadline: Instant,
        setter: MpvRequestId,
    ) -> Self {
        Self {
            correlation,
            paused,
            deadline,
            phase: Phase::Setter(setter),
        }
    }
    /// A startup gate has accepted the intent but has not submitted a setter.
    pub fn deferred(
        correlation: Uuid,
        paused: bool,
        deadline: Instant,
    ) -> Self {
        Self {
            correlation,
            paused,
            deadline,
            phase: Phase::Deferred,
        }
    }
    pub fn deferred_request(&self) -> Option<(bool, Instant)> {
        matches!(self.phase, Phase::Deferred)
            .then_some((self.paused, self.deadline))
    }
    pub fn pause_query(&mut self, id: MpvRequestId) {
        self.phase = Phase::Pause(id);
    }
    pub fn position_query(&mut self, id: MpvRequestId) {
        self.phase = Phase::Position(id);
    }
    pub fn advance(&self, reply: &MpvAsyncReply, now: Instant) -> ProbeStep {
        let (id, kind) = match self.phase {
            Phase::Deferred => return ProbeStep::Ignore,
            Phase::Setter(id) => (id, MpvRequestKind::SetProperty),
            Phase::Pause(id) | Phase::Position(id) => {
                (id, MpvRequestKind::GetProperty)
            }
        };
        if reply.id != id {
            return ProbeStep::Ignore;
        }
        if now >= self.deadline
            || reply.kind != kind
            || reply.cancellation_requested
        {
            return ProbeStep::Unknown;
        }
        let Ok(value) = &reply.result else {
            return ProbeStep::Unknown;
        };
        match self.phase {
            Phase::Setter(_) => ProbeStep::QueryPause,
            Phase::Pause(_) if value == &Some(MpvNode::Bool(self.paused)) => {
                ProbeStep::QueryPosition
            }
            Phase::Position(_) => match value {
                Some(MpvNode::Double(seconds))
                    if seconds.is_finite() && *seconds >= 0.0 =>
                {
                    Duration::try_from_secs_f64(*seconds)
                        .map(ProbeStep::Confirmed)
                        .unwrap_or(ProbeStep::Unknown)
                }
                _ => ProbeStep::Unknown,
            },
            _ => ProbeStep::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reply(
        id: u64,
        kind: MpvRequestKind,
        value: Option<MpvNode>,
    ) -> MpvAsyncReply {
        MpvAsyncReply {
            id: MpvRequestId::new(id),
            kind,
            cancellation_requested: false,
            result: Ok(value),
            received_at: std::time::Instant::now(),
        }
    }
    #[test]
    fn deferred_startup_command_cannot_confirm_from_unrelated_replies() {
        let now = Instant::now();
        let probe = PauseProbe::deferred(
            Uuid::new_v4(),
            false,
            now + Duration::from_secs(1),
        );
        for kind in [MpvRequestKind::SetProperty, MpvRequestKind::GetProperty] {
            assert_eq!(
                probe.advance(&reply(1, kind, Some(MpvNode::Bool(false))), now),
                ProbeStep::Ignore
            );
        }
    }

    #[test]
    fn only_ordered_correlated_reads_confirm() {
        let now = Instant::now();
        let mut probe = PauseProbe::new(
            Uuid::new_v4(),
            true,
            now + Duration::from_secs(1),
            MpvRequestId::new(1),
        );
        assert_eq!(
            probe.advance(
                &reply(
                    9,
                    MpvRequestKind::GetProperty,
                    Some(MpvNode::Bool(true))
                ),
                now
            ),
            ProbeStep::Ignore
        );
        assert_eq!(
            probe.advance(&reply(1, MpvRequestKind::SetProperty, None), now),
            ProbeStep::QueryPause
        );
        probe.pause_query(MpvRequestId::new(2));
        assert_eq!(
            probe.advance(
                &reply(
                    3,
                    MpvRequestKind::GetProperty,
                    Some(MpvNode::Double(10.0))
                ),
                now
            ),
            ProbeStep::Ignore
        );
        assert_eq!(
            probe.advance(
                &reply(
                    2,
                    MpvRequestKind::GetProperty,
                    Some(MpvNode::Bool(true))
                ),
                now
            ),
            ProbeStep::QueryPosition
        );
        probe.position_query(MpvRequestId::new(3));
        assert_eq!(
            probe.advance(
                &reply(
                    2,
                    MpvRequestKind::GetProperty,
                    Some(MpvNode::Bool(true))
                ),
                now
            ),
            ProbeStep::Ignore
        );
        assert_eq!(
            probe.advance(
                &reply(
                    3,
                    MpvRequestKind::GetProperty,
                    Some(MpvNode::Double(10.0))
                ),
                now
            ),
            ProbeStep::Confirmed(Duration::from_secs(10))
        );
    }
    #[test]
    fn wrong_kind_cancel_expiry_and_unconfirmed_pause_are_unknown() {
        let now = Instant::now();
        let mut probe = PauseProbe::new(
            Uuid::new_v4(),
            false,
            now + Duration::from_secs(1),
            MpvRequestId::new(1),
        );
        assert_eq!(
            probe.advance(&reply(1, MpvRequestKind::GetProperty, None), now),
            ProbeStep::Unknown
        );
        let mut cancelled = reply(1, MpvRequestKind::SetProperty, None);
        cancelled.cancellation_requested = true;
        assert_eq!(probe.advance(&cancelled, now), ProbeStep::Unknown);
        assert_eq!(
            probe.advance(
                &reply(1, MpvRequestKind::SetProperty, None),
                now + Duration::from_secs(1)
            ),
            ProbeStep::Unknown
        );
        probe.pause_query(MpvRequestId::new(2));
        assert_eq!(
            probe.advance(
                &reply(
                    2,
                    MpvRequestKind::GetProperty,
                    Some(MpvNode::Bool(true))
                ),
                now
            ),
            ProbeStep::Unknown
        );
        probe.position_query(MpvRequestId::new(3));
        for value in [f64::NAN, f64::INFINITY, -1.0, f64::MAX] {
            assert_eq!(
                probe.advance(
                    &reply(
                        3,
                        MpvRequestKind::GetProperty,
                        Some(MpvNode::Double(value))
                    ),
                    now
                ),
                ProbeStep::Unknown
            );
        }
    }
}
