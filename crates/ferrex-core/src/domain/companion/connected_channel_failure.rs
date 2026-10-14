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
