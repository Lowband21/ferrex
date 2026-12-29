//! Engine-side channel bindings. These values carry no authentication secret;
//! the channel service owns authorization, receipts and durable advancement.
use ferrex_core::player_prelude::MediaID;
use std::collections::VecDeque;
use uuid::Uuid;

pub use ferrex_core::{
    api::types::channels::{
        PersonalChannelCommand, PersonalChannelPlaybackObservation,
        PersonalChannelPlaybackTicket, PersonalCompletionReason,
    },
    domain::watch::{
        OrdinaryViewingBinding, OrdinaryViewingObservationRequest,
        OrdinaryViewingReceipt, OrdinaryViewingTerminal,
    },
};

/// Full identified authority is retained separately from the compatibility
/// engine context. A personal ticket must never enter the finite command port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentifiedPlaybackBinding {
    PersonalChannel(PersonalChannelPlaybackTicket),
    Ordinary(OrdinaryViewingBinding),
}

impl From<ferrex_core::api::types::channels::ChannelPlaybackTicket>
    for ChannelPlaybackTicket
{
    fn from(
        t: ferrex_core::api::types::channels::ChannelPlaybackTicket,
    ) -> Self {
        Self {
            directive_id: t.directive_id,
            channel_id: t.channel_id,
            session_id: t.session_id,
            occurrence_id: t.occurrence_id,
            server_generation: t.server_generation,
            lease_epoch: t.lease_epoch,
            media_id: t.media_id,
            resume_position_ms: t.resume_position_ms,
        }
    }
}

/// Captured before suspension/reset. No UI offset or later player state is
/// consulted when the shell dispatches or retries this observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrdinaryEngineObservation {
    pub local_engine_generation: u64,
    pub event_sequence: u64,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub terminal: OrdinaryViewingTerminal,
}

/// One serialized writer per acknowledged delivery. The in-flight request is
/// immutable; only unsent heartbeat samples can be coalesced. The shell owns
/// HTTP, durable recovery, account fencing and user-visible retry decisions.
#[derive(Debug, Clone)]
pub struct OrdinaryObservationQueue {
    binding: OrdinaryViewingBinding,
    viewing_revision: u64,
    pending: Option<OrdinaryViewingObservationRequest>,
    queued: VecDeque<OrdinaryEngineObservation>,
    last_observed: Option<(u64, u64, OrdinaryViewingTerminal)>,
    last_sample: Option<OrdinaryEngineObservation>,
    terminal_captured: bool,
    closed: bool,
}

impl OrdinaryObservationQueue {
    /// Fresh ordinary issuance creates its initial row at the delivery revision.
    /// Prepared starts supply their separately acknowledged row explicitly.
    pub fn new(binding: OrdinaryViewingBinding) -> Self {
        let viewing_revision = binding.revision;
        Self {
            binding,
            viewing_revision,
            pending: None,
            queued: VecDeque::new(),
            last_observed: None,
            last_sample: None,
            terminal_captured: false,
            closed: false,
        }
    }
    pub fn with_viewing_revision(
        binding: OrdinaryViewingBinding,
        viewing_revision: u64,
    ) -> Option<Self> {
        if !ordinary_binding_ledger_ranges(&binding)
            || viewing_revision < binding.revision
            || viewing_revision > i64::MAX as u64
        {
            return None;
        }
        let mut queue = Self::new(binding);
        queue.viewing_revision = viewing_revision;
        Some(queue)
    }
    pub fn viewing_revision(&self) -> u64 {
        self.viewing_revision
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn binding(&self) -> &OrdinaryViewingBinding {
        &self.binding
    }
    pub fn pending(&self) -> Option<&OrdinaryViewingObservationRequest> {
        self.pending.as_ref()
    }

    pub fn last_sample(&self) -> Option<&OrdinaryEngineObservation> {
        self.last_sample.as_ref()
    }

    /// On quit the terminal sample supersedes unsent heartbeats. The one
    /// immutable in-flight command must still be reconciled before it.
    pub(crate) fn terminal_drain(&self) -> Option<Self> {
        if self.closed || !self.terminal_captured {
            return None;
        }
        let mut drain = self.clone();
        drain.queued.retain(|sample| {
            sample.terminal != OrdinaryViewingTerminal::Heartbeat
        });
        Some(drain)
    }

    pub fn capture(&mut self, sample: OrdinaryEngineObservation) -> bool {
        if !ordinary_binding_ledger_ranges(&self.binding)
            || self.viewing_revision < self.binding.revision
            || self.viewing_revision > i64::MAX as u64
            || self.closed
            || self.terminal_captured
            || sample.local_engine_generation == 0
            || sample.event_sequence == 0
            || self.last_observed.is_some_and(|(g, s, terminal)| {
                let incoming =
                    (sample.local_engine_generation, sample.event_sequence);
                incoming < (g, s)
                    || (incoming == (g, s)
                        && !(sample.terminal == OrdinaryViewingTerminal::Stop
                            && terminal == OrdinaryViewingTerminal::Heartbeat))
            })
        {
            return false;
        }
        self.last_observed = Some((
            sample.local_engine_generation,
            sample.event_sequence,
            sample.terminal,
        ));
        self.last_sample = Some(sample.clone());
        self.terminal_captured =
            sample.terminal != OrdinaryViewingTerminal::Heartbeat;
        if sample.terminal == OrdinaryViewingTerminal::Heartbeat
            && self.queued.back().is_some_and(|last| {
                last.terminal == OrdinaryViewingTerminal::Heartbeat
                    && last.local_engine_generation
                        == sample.local_engine_generation
            })
        {
            self.queued.pop_back();
        }
        self.queued.push_back(sample);
        true
    }

    /// Freeze the next request once. Calling again is an exact retry, not a
    /// new command ID or a sample reconstructed from current playback.
    pub fn dispatch(&mut self) -> Option<OrdinaryViewingObservationRequest> {
        if self.pending.is_none() && !self.closed {
            if !ordinary_binding_ledger_ranges(&self.binding)
                || self.viewing_revision < self.binding.revision
                || self.viewing_revision > i64::MAX as u64
            {
                return None;
            }
            let sample = self.queued.pop_front()?;
            self.pending = Some(OrdinaryViewingObservationRequest {
                command_id: Uuid::new_v4(),
                binding: self.binding.clone(),
                local_engine_generation: sample.local_engine_generation,
                event_sequence: sample.event_sequence,
                position_ms: sample.position_ms,
                duration_ms: sample.duration_ms,
                terminal: sample.terminal,
                expected_viewing_revision: self.viewing_revision,
            });
        }
        self.pending.clone()
    }

    /// Both the exact dispatched request and receipt must match. A late receipt
    /// can retire its old delivery without changing a replacement's binding.
    pub fn acknowledge(
        &mut self,
        request: &OrdinaryViewingObservationRequest,
        receipt: &OrdinaryViewingReceipt,
    ) -> bool {
        if self.pending.as_ref() != Some(request)
            || receipt.command_id != request.command_id
            || receipt.viewing_id != self.binding.viewing_id
            || receipt.accepted_event_sequence != request.event_sequence
            || receipt.viewing_revision <= request.expected_viewing_revision
        {
            return false;
        }
        self.viewing_revision = receipt.viewing_revision;
        self.pending = None;
        self.closed = receipt.playback_closed;
        if self.closed {
            self.queued.clear();
        }
        true
    }
}

pub(crate) fn ordinary_binding_ledger_ranges(
    binding: &OrdinaryViewingBinding,
) -> bool {
    binding.revision > 0
        && binding.revision <= i64::MAX as u64
        && binding.server_generation > 0
        && binding.server_generation <= i64::MAX as u64
}

/// Immutable identity of an acknowledged server playback directive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelPlaybackTicket {
    pub directive_id: Uuid,
    pub channel_id: Uuid,
    pub session_id: Uuid,
    pub occurrence_id: Uuid,
    pub server_generation: u64,
    pub lease_epoch: Option<u64>,
    pub media_id: MediaID,
    pub resume_position_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PlaybackContext {
    #[default]
    Ordinary,
    Channel(ChannelPlaybackTicket),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelObservationKind {
    ConfirmedPosition,
    Eof,
    LoadFailed,
}

/// Actual engine observation, never a requested seek position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelObservation {
    pub ticket: ChannelPlaybackTicket,
    pub local_engine_generation: u64,
    pub event_sequence: u64,
    pub kind: ChannelObservationKind,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
}

/// Requests to the authoritative channel controller. It assigns a stable
/// command ID once and preserves it when retrying the HTTP operation.
/// The controller resolves the adjacent delivery. No local queue index or
/// guessed media ID may authorize a jump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelStep {
    Previous,
    Next,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelCommand {
    Navigate {
        step: ChannelStep,
        ticket: ChannelPlaybackTicket,
        observation: Option<ChannelObservation>,
    },
    Observation(ChannelObservation),
    Skip {
        ticket: ChannelPlaybackTicket,
        /// Captured before local suspension; never reconstructed from a requested offset.
        observation: Option<ChannelObservation>,
    },
    Pause {
        ticket: ChannelPlaybackTicket,
        /// Captured before local suspension; never reconstructed from a requested offset.
        observation: Option<ChannelObservation>,
    },
    Resume {
        ticket: ChannelPlaybackTicket,
    },
    Exit {
        ticket: ChannelPlaybackTicket,
        /// Captured before local suspension; never reconstructed from a requested offset.
        observation: Option<ChannelObservation>,
    },
    /// Local recoverable failure; does not authorize a server cursor update.
    NeedsAttention {
        ticket: ChannelPlaybackTicket,
        reason: String,
    },
}
