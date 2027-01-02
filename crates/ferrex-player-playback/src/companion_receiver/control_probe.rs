//! A setter acknowledgement only permits a fresh correlated native getter.
use super::{NativeAction, NativeEffect};
use ferrex_player_mpv::{
    MpvAsyncReply, MpvFormat, MpvNode, MpvRequestId, MpvRequestKind,
};
use std::time::Instant;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Query {
    Volume,
    Muted,
    Audio,
    Subtitle,
}
impl Query {
    pub fn property(self) -> (&'static str, MpvFormat) {
        match self {
            Self::Volume => ("volume", MpvFormat::Double),
            Self::Muted => ("mute", MpvFormat::Flag),
            Self::Audio => ("aid", MpvFormat::Node),
            Self::Subtitle => ("sid", MpvFormat::Node),
        }
    }
}
#[derive(Debug)]
pub(crate) struct PropertyProbe {
    pub correlation: Uuid,
    pub action: NativeAction,
    deadline: Instant,
    request: MpvRequestId,
    query: Option<Query>,
    native_track: Option<i64>,
    volume: Option<f64>,
    muted: Option<bool>,
}
#[derive(Debug, PartialEq)]
pub(crate) enum PropertyStep {
    Ignore,
    Query(Query),
    Confirmed(NativeEffect),
    Unknown,
}
impl PropertyProbe {
    pub fn new(
        correlation: Uuid,
        action: NativeAction,
        deadline: Instant,
        request: MpvRequestId,
        native_track: Option<i64>,
    ) -> Self {
        Self {
            correlation,
            action,
            deadline,
            request,
            query: None,
            native_track,
            volume: None,
            muted: None,
        }
    }
    pub fn queried(&mut self, query: Query, request: MpvRequestId) {
        self.query = Some(query);
        self.request = request;
    }
    pub fn advance(
        &mut self,
        reply: &MpvAsyncReply,
        now: Instant,
    ) -> PropertyStep {
        if reply.id != self.request {
            return PropertyStep::Ignore;
        }
        let kind = if self.query.is_some() {
            MpvRequestKind::GetProperty
        } else {
            MpvRequestKind::SetProperty
        };
        if now >= self.deadline
            || reply.kind != kind
            || reply.cancellation_requested
        {
            return PropertyStep::Unknown;
        }
        let Ok(value) = &reply.result else {
            return PropertyStep::Unknown;
        };
        match self.query {
            None => PropertyStep::Query(match self.action {
                NativeAction::Volume(_) => Query::Volume,
                NativeAction::Muted(_) => Query::Muted,
                NativeAction::Audio(_) => Query::Audio,
                NativeAction::Subtitle(_) => Query::Subtitle,
                _ => return PropertyStep::Unknown,
            }),
            Some(Query::Volume) => {
                let Some(MpvNode::Double(volume)) = value else {
                    return PropertyStep::Unknown;
                };
                let level = volume / 100.0;
                if !level.is_finite() || !(0.0..=1.0).contains(&level) {
                    return PropertyStep::Unknown;
                }
                if let NativeAction::Volume(expected) = self.action
                    && (level - expected).abs() > 0.000_001
                {
                    return PropertyStep::Unknown;
                }
                self.volume = Some(level);
                self.volume_effect()
                    .unwrap_or(PropertyStep::Query(Query::Muted))
            }
            Some(Query::Muted) => {
                let Some(MpvNode::Bool(muted)) = value else {
                    return PropertyStep::Unknown;
                };
                if let NativeAction::Muted(expected) = self.action
                    && *muted != expected
                {
                    return PropertyStep::Unknown;
                }
                self.muted = Some(*muted);
                self.volume_effect()
                    .unwrap_or(PropertyStep::Query(Query::Volume))
            }
            Some(Query::Audio) => match &self.action {
                NativeAction::Audio(id)
                    if native_selection(value.as_ref())
                        == Some(self.native_track) =>
                {
                    PropertyStep::Confirmed(NativeEffect::Audio(id.clone()))
                }
                _ => PropertyStep::Unknown,
            },
            Some(Query::Subtitle) => match &self.action {
                NativeAction::Subtitle(id)
                    if native_selection(value.as_ref())
                        == Some(self.native_track) =>
                {
                    PropertyStep::Confirmed(NativeEffect::Subtitle(id.clone()))
                }
                _ => PropertyStep::Unknown,
            },
        }
    }
    fn volume_effect(&self) -> Option<PropertyStep> {
        Some(PropertyStep::Confirmed(NativeEffect::Volume {
            level: self.volume?,
            muted: self.muted?,
        }))
    }
}
fn native_selection(node: Option<&MpvNode>) -> Option<Option<i64>> {
    match node {
        Some(MpvNode::Int(id)) if *id > 0 => Some(Some(*id)),
        Some(MpvNode::Bool(false)) => Some(None),
        Some(MpvNode::String(value)) if value == "no" => Some(None),
        Some(MpvNode::String(value)) => {
            value.parse::<i64>().ok().filter(|id| *id > 0).map(Some)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contract::TrackId;
    use std::time::Duration;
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
    fn volume_needs_fresh_value_and_mute_reads_after_correlated_setter() {
        let now = Instant::now();
        let mut probe = PropertyProbe::new(
            Uuid::new_v4(),
            NativeAction::Volume(0.35),
            now + Duration::from_secs(1),
            MpvRequestId::new(1),
            None,
        );
        assert_eq!(
            probe.advance(
                &reply(
                    9,
                    MpvRequestKind::GetProperty,
                    Some(MpvNode::Double(35.0))
                ),
                now
            ),
            PropertyStep::Ignore
        );
        assert_eq!(
            probe.advance(&reply(1, MpvRequestKind::SetProperty, None), now),
            PropertyStep::Query(Query::Volume)
        );
        probe.queried(Query::Volume, MpvRequestId::new(2));
        assert_eq!(
            probe.advance(
                &reply(
                    2,
                    MpvRequestKind::GetProperty,
                    Some(MpvNode::Double(35.0))
                ),
                now
            ),
            PropertyStep::Query(Query::Muted)
        );
        probe.queried(Query::Muted, MpvRequestId::new(3));
        assert_eq!(
            probe.advance(
                &reply(
                    2,
                    MpvRequestKind::GetProperty,
                    Some(MpvNode::Double(35.0))
                ),
                now
            ),
            PropertyStep::Ignore
        );
        assert_eq!(
            probe.advance(
                &reply(
                    3,
                    MpvRequestKind::GetProperty,
                    Some(MpvNode::Bool(true))
                ),
                now
            ),
            PropertyStep::Confirmed(NativeEffect::Volume {
                level: 0.35,
                muted: true
            })
        );
    }
    #[test]
    fn track_off_exact_identity_cancel_and_expiry_are_checked() {
        let now = Instant::now();
        let mut probe = PropertyProbe::new(
            Uuid::new_v4(),
            NativeAction::Audio(TrackId::new("opaque")),
            now + Duration::from_secs(1),
            MpvRequestId::new(1),
            Some(4),
        );
        probe.queried(Query::Audio, MpvRequestId::new(2));
        assert_eq!(
            probe.advance(
                &reply(2, MpvRequestKind::GetProperty, Some(MpvNode::Int(5))),
                now
            ),
            PropertyStep::Unknown
        );
        assert_eq!(
            probe.advance(
                &reply(2, MpvRequestKind::GetProperty, Some(MpvNode::Int(4))),
                now
            ),
            PropertyStep::Confirmed(NativeEffect::Audio(TrackId::new(
                "opaque"
            )))
        );
        assert_eq!(
            probe.advance(
                &reply(2, MpvRequestKind::GetProperty, Some(MpvNode::Int(4))),
                now + Duration::from_secs(1)
            ),
            PropertyStep::Unknown
        );
        let mut cancelled =
            reply(2, MpvRequestKind::GetProperty, Some(MpvNode::Int(4)));
        cancelled.cancellation_requested = true;
        assert_eq!(probe.advance(&cancelled, now), PropertyStep::Unknown);
        let mut off = PropertyProbe::new(
            Uuid::new_v4(),
            NativeAction::Subtitle(None),
            now + Duration::from_secs(1),
            MpvRequestId::new(1),
            None,
        );
        off.queried(Query::Subtitle, MpvRequestId::new(2));
        assert_eq!(
            off.advance(
                &reply(
                    2,
                    MpvRequestKind::GetProperty,
                    Some(MpvNode::String("no".into()))
                ),
                now
            ),
            PropertyStep::Confirmed(NativeEffect::Subtitle(None))
        );
        assert_eq!(
            off.advance(
                &reply(
                    2,
                    MpvRequestKind::GetProperty,
                    Some(MpvNode::String("auto".into()))
                ),
                now
            ),
            PropertyStep::Unknown
        );
    }
}
