//! Only typed server events are facts. Replay never completes an operation.
use super::{RunBinding, progress::ProgressObservation};
use ferrex_core::api::types::{
    intelligence::{IntelligenceRunEventKind as Kind, IntelligenceRunStatus},
    lab::ProposalStatus,
    semantic_discovery::DiscoveryProgressReadback,
};
use ferrex_player_api::discovery_events::{DiscoveryEventReplay, ReplayEnd};
use std::time::Instant;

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
    pub progress: Option<ProgressObservation>,
    pub connection_uncertain: bool,
    pub(super) clock_generation: Option<uuid::Uuid>,
}
impl ActivityState {
    pub(crate) fn observe_operation(
        &mut self,
        binding: RunBinding,
        status: ProposalStatus,
        progress: Option<&DiscoveryProgressReadback>,
    ) {
        if self.binding.as_ref() != Some(&binding) {
            *self = Self {
                binding: Some(binding),
                ..Default::default()
            };
        }
        self.confirmed_status = Some(status);
        self.readback_required = false;
        self.connection_uncertain = false;
        match progress {
            Some(progress)
                if self.progress.as_ref().is_none_or(|current| {
                    progress.sequence >= current.sequence
                }) =>
            {
                // Equal sequence is intentional: readback can reconcile terminal
                // recovery/cancellation without a new durable event.
                self.progress = ProgressObservation::admit(
                    self.binding.as_ref().unwrap(),
                    progress,
                    Instant::now(),
                    matches!(status, ProposalStatus::Running),
                );
            }
            None => self.progress = None,
            _ => {}
        }
        if !matches!(status, ProposalStatus::Running) {
            if let Some(progress) = &mut self.progress {
                progress.freeze();
            }
        }
        if self.progress.as_ref().is_none_or(|p| !p.interpolating()) {
            self.clock_generation = None;
        }
    }

    pub(crate) fn connection_uncertain(&mut self) {
        self.clock_generation = None;
        self.connection_uncertain = true;
        self.readback_required = true;
        if let Some(progress) = &mut self.progress {
            progress.freeze();
        }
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
            self.connection_uncertain();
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
        for event in &replay.events {
            if matches!(
                event.event_kind,
                Kind::StatusChanged
                    | Kind::Completed
                    | Kind::Failed
                    | Kind::Cancelled
            ) && let Some(value) = event.payload.get("discovery_progress_v1")
                && self
                    .progress
                    .as_ref()
                    .is_none_or(|current| event.sequence > current.sequence)
            {
                self.progress = serde_json::from_value(value.clone())
                    .ok()
                    .and_then(|snapshot| {
                        ProgressObservation::admit(
                            binding,
                            &DiscoveryProgressReadback {
                                sequence: event.sequence,
                                server_observed_at_epoch_ms: None,
                                snapshot,
                            },
                            Instant::now(),
                            false,
                        )
                    });
            }
            if matches!(
                event.event_kind,
                Kind::Completed | Kind::Failed | Kind::Cancelled
            ) && let Some(progress) = &mut self.progress
            {
                progress.freeze();
            }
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
        if self.progress.as_ref().is_none_or(|p| !p.interpolating()) {
            self.clock_generation = None;
        }
        self.replay_end = Some(replay.end);
        self.replay_unavailable = false;
        self.readback_required = true;
        true
    }
}
