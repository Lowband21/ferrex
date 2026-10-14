//! Exact original issuance and positive native no-dispatch remain independent
//! from the already committed Start/Resume and any old return supersession.
use super::*;
use crate::{
    api::types::channels::ChannelNegotiation,
    database::repositories::channels::continuation::{
        DomainReceipt, ResumeRequest, RetainNoDispatchChannelRequest,
    },
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChannelNoDispatchHold {
    pub request: RetainNoDispatchChannelRequest,
    pub negotiation: ChannelNegotiation,
    pub retained: Option<DomainReceipt>,
}

impl ConnectedOperation {
    pub(crate) fn channel_no_dispatch(&self) -> Option<&ChannelNoDispatchHold> {
        self.channel_no_dispatch.as_ref()
    }
    pub(crate) fn record_channel_no_dispatch(
        &mut self,
        hold: ChannelNoDispatchHold,
    ) -> Result<bool> {
        require(self.target_failed_before_effect().is_some())?;
        if let Some(old) = &self.channel_no_dispatch {
            require(
                old.request == hold.request
                    && old.negotiation == hold.negotiation,
            )?;
            if old.retained.is_some() {
                require(old == &hold)?;
                return Ok(false);
            }
            if old == &hold {
                return Ok(false);
            }
        }
        self.advance(self.receipt.execution)?;
        self.channel_no_dispatch = Some(hold);
        Ok(true)
    }
}
impl boundary::BoundaryOperation {
    pub(crate) fn record_channel_no_dispatch(
        &mut self,
        hold: ChannelNoDispatchHold,
    ) -> Result<bool> {
        require(self.receipt.target_failed_before_effect.is_some())?;
        if let Some(old) = &self.channel_no_dispatch {
            require(
                old.request == hold.request
                    && old.negotiation == hold.negotiation,
            )?;
            if old.retained.is_some() {
                require(old == &hold)?;
                return Ok(false);
            }
            if old == &hold {
                return Ok(false);
            }
        }
        // Recording a hold adds evidence without changing the accepted EOF fact.
        self.receipt.sequence = self
            .receipt
            .sequence
            .checked_add(1)
            .filter(|n| number(*n))
            .ok_or(ConnectedError::Invalid)?;
        self.channel_no_dispatch = Some(hold);
        Ok(true)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ChannelRecoverySelection {
    pub intent: SubmitChannelRecovery,
    pub hold: ChannelNoDispatchHold,
    pub resume_command_id: Uuid,
    pub resume: Option<ResumeRequest>,
}
impl ConnectedOperation {
    pub(crate) fn channel_recovery(&self) -> Option<&ChannelRecoverySelection> {
        self.channel_recovery.as_ref()
    }
    pub(crate) fn capture_channel_recovery(
        &mut self,
        selection: ChannelRecoverySelection,
    ) -> Result<()> {
        require(
            self.receipt.execution == Execution::Pending
                && self.channel_recovery.is_none()
                && self.channel_selection.is_none()
                && self.now_return.is_none()
                && selection.intent.command == self.request
                && !selection.resume_command_id.is_nil()
                && selection.intent.origin_operation_id
                    != self.request.operation_id,
        )?;
        self.channel_recovery = Some(selection);
        Ok(())
    }
    pub(crate) fn record_channel_recovery(
        &mut self,
        selection: ChannelRecoverySelection,
    ) -> Result<()> {
        let old = self
            .channel_recovery
            .as_ref()
            .ok_or(ConnectedError::ObservationMismatch)?;
        require(
            old.intent == selection.intent
                && old.resume_command_id == selection.resume_command_id
                && old.hold.request == selection.hold.request
                && old.hold.negotiation == selection.hold.negotiation
                && old.hold.retained.as_ref().is_none_or(|r| {
                    selection.hold.retained.as_ref() == Some(r)
                })
                && old
                    .resume
                    .as_ref()
                    .is_none_or(|r| selection.resume.as_ref() == Some(r)),
        )?;
        self.channel_recovery = Some(selection);
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QueueReturnResumeSelection {
    pub intent: SubmitQueueReturnResume,
    pub request: ResumeRequest,
    pub negotiation: ChannelNegotiation,
    pub origin_operation_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_revision: Option<u64>,
}
impl ConnectedOperation {
    pub(crate) fn queue_return_resume(
        &self,
    ) -> Option<&QueueReturnResumeSelection> {
        self.queue_return_resume.as_ref()
    }
    pub(crate) fn capture_queue_return_resume(
        &mut self,
        selection: QueueReturnResumeSelection,
    ) -> Result<()> {
        require(
            self.receipt.execution == Execution::Pending
                && self.queue_return_resume.is_none()
                && self.channel_selection.is_none()
                && self.now_return.is_none()
                && self.channel_recovery.is_none()
                && selection.intent.command == self.request
                && !selection.origin_operation_id.is_nil()
                && selection.origin_operation_id != self.request.operation_id,
        )?;
        self.queue_return_resume = Some(selection);
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QueuedPlaybackRecoverySelection {
    pub intent: SubmitQueuedPlaybackRecovery,
    pub original_entry: QueueEntry,
    pub source_channels: Vec<Uuid>,
    pub retained_token_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_revision: Option<u64>,
    pub start: crate::domain::watch::BeginOrdinaryViewingRequest,
}
impl ConnectedOperation {
    pub(crate) fn queued_playback_recovery(
        &self,
    ) -> Option<&QueuedPlaybackRecoverySelection> {
        self.queued_playback_recovery.as_ref()
    }
    pub(crate) fn capture_queued_playback_recovery(
        &mut self,
        selection: QueuedPlaybackRecoverySelection,
    ) -> Result<()> {
        require(
            self.receipt.execution == Execution::Pending
                && self.queued_playback_recovery.is_none()
                && self.channel_selection.is_none()
                && self.now_return.is_none()
                && self.channel_recovery.is_none()
                && self.queue_return_resume.is_none()
                && selection.intent.command == self.request
                && selection.intent.origin_operation_id
                    != self.request.operation_id
                && matches!(&self.request.action, Action::PlaySelected { target, placement: Placement::Now } if target == &selection.original_entry.target),
        )?;
        self.queued_playback_recovery = Some(selection);
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QueuedEntryResumeSelection {
    pub intent: SubmitQueuePlaybackResume,
    pub entry: QueueEntry,
    pub retained_token_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_revision: Option<u64>,
    pub start: crate::domain::watch::BeginOrdinaryViewingRequest,
}
impl ConnectedOperation {
    pub(crate) fn queued_entry_resume(
        &self,
    ) -> Option<&QueuedEntryResumeSelection> {
        self.queued_entry_resume.as_ref()
    }
    pub(crate) fn capture_queued_entry_resume(
        &mut self,
        selection: QueuedEntryResumeSelection,
    ) -> Result<()> {
        require(
            self.receipt.execution == Execution::Pending
                && self.queued_entry_resume.is_none()
                && self.channel_selection.is_none()
                && self.now_return.is_none()
                && self.channel_recovery.is_none()
                && self.queue_return_resume.is_none()
                && self.queued_playback_recovery.is_none()
                && selection.intent.command == self.request
                && matches!(&self.request.action, Action::PlaySelected { target, placement: Placement::Now } if target == &selection.entry.target),
        )?;
        self.queued_entry_resume = Some(selection);
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TransferRecoverySelection {
    pub intent: SubmitTransferRecovery,
    pub request: ResumeRequest,
    pub negotiation: ChannelNegotiation,
    pub origin_operation_id: Uuid,
    pub queue_revision: u64,
    pub retained_token_id: Option<Uuid>,
    pub source_channels: Vec<Uuid>,
    pub held_ordinary_viewing: Option<Uuid>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub command_origin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PlaybackNoDispatchHold {
    pub request: crate::database::repositories::channels::continuation::RetainNoDispatchPlaybackRequest,
    pub negotiation: ChannelNegotiation,
    pub retained: crate::database::repositories::channels::continuation::DomainReceipt,
}
impl ConnectedOperation {
    pub(crate) fn playback_no_dispatch(
        &self,
    ) -> Option<&PlaybackNoDispatchHold> {
        self.playback_no_dispatch.as_deref()
    }
    pub(crate) fn record_playback_no_dispatch(
        &mut self,
        hold: PlaybackNoDispatchHold,
    ) -> Result<()> {
        require(self.target_failed_before_effect().is_some())?;
        self.playback_no_dispatch = Some(Box::new(hold));
        Ok(())
    }
    pub(crate) fn playback_recovery_consumed(&self) -> bool {
        self.playback_recovery_successor.is_some()
    }
    pub(crate) fn claim_playback_recovery(
        &mut self,
        successor: Uuid,
    ) -> Result<()> {
        require(
            !successor.is_nil()
                && self.playback_no_dispatch.is_some()
                && self.playback_recovery_successor.is_none(),
        )?;
        self.playback_recovery_successor = Some(successor);
        Ok(())
    }
}
impl ConnectedOperation {
    pub(crate) fn transfer_recovery(
        &self,
    ) -> Option<&TransferRecoverySelection> {
        self.transfer_recovery.as_deref()
    }
    pub(crate) fn capture_transfer_recovery(
        &mut self,
        selection: TransferRecoverySelection,
    ) -> Result<()> {
        require(
            self.receipt.execution == Execution::Pending
                && self.transfer_recovery.is_none()
                && self.channel_selection.is_none()
                && self.now_return.is_none()
                && self.channel_recovery.is_none()
                && self.queue_return_resume.is_none()
                && self.queued_entry_resume.is_none()
                && self.queued_playback_recovery.is_none()
                && selection.intent.command == self.request
                && selection.intent.origin_operation_id
                    != self.request.operation_id
                && !selection.origin_operation_id.is_nil(),
        )?;
        self.transfer_recovery = Some(Box::new(selection));
        Ok(())
    }
}
