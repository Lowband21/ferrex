//! Only typed server events are facts. Replay never completes an operation.
use super::RunBinding;
use ferrex_core::api::types::{
    intelligence::{IntelligenceRunEventKind as Kind, IntelligenceRunStatus},
    lab::ProposalStatus,
};
use ferrex_player_api::discovery_events::{DiscoveryEventReplay, ReplayEnd};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityFact {
    Status(IntelligenceRunStatus),
    ToolStarted,
    ToolFinished,
    CancellationRequested,
    TerminalObserved(IntelligenceRunStatus),
}

#[derive(Debug, Default)]
pub struct ActivityState {
    pub binding: Option<RunBinding>,
    pub last_sequence: Option<i32>,
    pub fact: Option<ActivityFact>,
    pub replay_end: Option<ReplayEnd>,
    pub replay_unavailable: bool,
    pub readback_required: bool,
    /// Only the existing operation readback may populate this field.
    pub confirmed_status: Option<ProposalStatus>,
}
impl ActivityState {
    pub(crate) fn observe_operation(
        &mut self,
        binding: RunBinding,
        status: ProposalStatus,
    ) {
        if self.binding.as_ref() != Some(&binding) {
            *self = Self {
                binding: Some(binding),
                ..Default::default()
            };
        }
        self.confirmed_status = Some(status);
        self.readback_required = false;
    }

    pub(super) fn admit(
        &mut self,
        binding: &RunBinding,
        after: Option<i32>,
        result: Result<DiscoveryEventReplay, ()>,
    ) -> bool {
        if self.binding.as_ref() != Some(binding) || self.last_sequence != after
        {
            return false;
        }
        let Ok(replay) = result else {
            self.fact = None;
            self.replay_unavailable = true;
            self.readback_required = true;
            return true;
        };
        let mut last = after;
        if replay.run_id != binding.run_id || replay.events.len() > 64 {
            return false;
        }
        for event in &replay.events {
            if event.run_id != binding.run_id
                || event.sequence < 0
                || last.is_some_and(|last| event.sequence <= last)
            {
                return false;
            }
            last = Some(event.sequence);
        }
        if replay.last_sequence != last {
            return false;
        }
        if let Some(event) = replay.events.last() {
            self.fact = match event.event_kind {
                Kind::Queued => {
                    Some(ActivityFact::Status(IntelligenceRunStatus::Queued))
                }
                Kind::Started => {
                    Some(ActivityFact::Status(IntelligenceRunStatus::Running))
                }
                Kind::StatusChanged => {
                    event.status.map(|status| match status {
                        IntelligenceRunStatus::Succeeded
                        | IntelligenceRunStatus::Failed
                        | IntelligenceRunStatus::Cancelled => {
                            ActivityFact::TerminalObserved(status)
                        }
                        _ => ActivityFact::Status(status),
                    })
                }
                Kind::ToolCallStarted => Some(ActivityFact::ToolStarted),
                Kind::ToolCallFinished => Some(ActivityFact::ToolFinished),
                Kind::CancelRequested => {
                    Some(ActivityFact::CancellationRequested)
                }
                Kind::Completed => Some(ActivityFact::TerminalObserved(
                    IntelligenceRunStatus::Succeeded,
                )),
                Kind::Cancelled => Some(ActivityFact::TerminalObserved(
                    IntelligenceRunStatus::Cancelled,
                )),
                Kind::Failed => Some(ActivityFact::TerminalObserved(
                    IntelligenceRunStatus::Failed,
                )),
                // Tokens, artifact events, heartbeats and arbitrary payloads do
                // not establish a Discovery phase, percentage or title count.
                _ => None,
            };
        }
        self.last_sequence = last;
        self.replay_end = Some(replay.end);
        self.replay_unavailable = false;
        self.readback_required = true;
        true
    }
}
