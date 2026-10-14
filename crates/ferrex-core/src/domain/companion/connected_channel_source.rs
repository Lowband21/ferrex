//! Native channel quiescence joins its original Checkpoint without inventing a
//! channel terminal. Its private OpenItem evidence never becomes automatic Next.
use super::*;
impl ConnectedOperation {
    pub(crate) fn channel_source_replay(
        &self,
        packet: &AuthorizeChannelSourceReplacement,
    ) -> Result<bool> {
        match &self.channel_source_replacement {
            Some(saved) if saved == packet => Ok(true),
            Some(_) => Err(ConnectedError::CommandIdReused),
            None => Ok(false),
        }
    }
    pub(crate) fn validate_channel_source_closed(
        &self,
        packet: &AuthorizeChannelSourceReplacement,
        now: DateTime<Utc>,
    ) -> Result<()> {
        require(
            self.prepared_start.is_none()
                && self.channel_source_replacement.is_none()
                && matches!(
                    self.receipt.execution,
                    Execution::Authorized | Execution::Unknown
                )
                && self.receipt.execution_id
                    == Some(packet.source_execution_id)
                && packet.expected_queue_revision > 0
                && number(packet.expected_queue_revision),
        )?;
        let baseline = self
            .authorization_snapshot
            .as_ref()
            .ok_or(ConnectedError::ObservationMismatch)?;
        require(matches!(
            baseline.context,
            Some(
                PlaybackContext::FiniteChannel { .. }
                    | PlaybackContext::PersonalChannel { .. }
            )
        ))?;
        boundary::fresh_id(packet.request_id, packet.issued_at, now)?;
        require(
            packet.version == VERSION
                && now < self.request.expires_at
                && packet.closed_executor.witness_id.get_version_num() == 7
                && !packet.closed_executor.executor_instance_id.is_nil()
                && number(packet.closed_executor.dispatch_barrier)
                && packet.closed_executor.dispatch_barrier
                    == packet.closed_executor.drained_through,
        )?;
        packet.source_snapshot.admit_after(baseline)?;
        require(
            packet.source_snapshot.fence == baseline.fence
                && packet.source_snapshot.context == baseline.context
                && packet.source_snapshot.state == RuntimeState::Paused,
        )?;
        transfer::validate_heartbeat(
            &packet.source_snapshot,
            &packet.checkpoint,
        )?;
        packet.runtime.admit_after(&packet.source_snapshot)?;
        require(
            packet.runtime.context.is_none()
                && packet.runtime.state == RuntimeState::Idle
                && packet.runtime.fence.control_epoch
                    == baseline.fence.control_epoch
                && packet.runtime.fence.local_generation
                    > baseline.fence.local_generation
                && packet.runtime.sequence > packet.source_snapshot.sequence,
        )?;
        Ok(())
    }
    pub(crate) fn authorize_channel_source_load(
        &mut self,
        packet: AuthorizeChannelSourceReplacement,
        prepared: PreparedPlayback,
        execution: Uuid,
        service: &ReceiverCapabilities,
        now: DateTime<Utc>,
        authority_expires: DateTime<Utc>,
    ) -> Result<ExecutionPermit> {
        self.validate_channel_source_closed(&packet, now)?;
        let valid = match (&self.request.action, &prepared) {
            (
                Action::PlaySelected {
                    target: StartTarget::OrdinaryMedia { media_id, .. },
                    ..
                },
                PreparedPlayback::Ordinary { binding, .. },
            ) => *media_id == binding.media_id,
            (
                Action::PlaySelected {
                    target: StartTarget::FiniteChannel { channel_id },
                    ..
                },
                PreparedPlayback::FiniteChannel { ticket, .. },
            ) => *channel_id == ticket.channel_id,
            (
                Action::PlaySelected {
                    target: StartTarget::PersonalChannel { channel_id },
                    ..
                },
                PreparedPlayback::PersonalChannel { ticket, .. },
            ) => *channel_id == ticket.ticket.channel_id,
            _ => false,
        };
        let context = prepared.context();
        context.validate()?;
        require(
            valid
                && !execution.is_nil()
                && execution != packet.source_execution_id
                && packet
                    .runtime
                    .capabilities
                    .contexts
                    .contains(&context.kind()),
        )?;
        admit_action(&self.request.action, &packet.runtime, service)?;
        let deadline = (now + Duration::seconds(EXECUTION_SECONDS))
            .min(self.request.expires_at)
            .min(authority_expires);
        if deadline <= now {
            return Err(ConnectedError::Expired);
        }
        self.advance(Execution::Authorized)?;
        self.receipt.execution_id = Some(execution);
        self.receipt.reason =
            Some("channel_source_suspended_before_load".into());
        self.authorization_snapshot = Some(packet.runtime.clone());
        self.execution_deadline = Some(deadline);
        self.prepared_start = Some(prepared.clone());
        if context.kind() != ContextKind::Ordinary {
            self.channel_start_outcome = Some(ChannelStartOutcome::Prepared);
        }
        let expected = packet.runtime.expected();
        self.channel_source_replacement = Some(packet);
        Ok(ExecutionPermit {
            execution_id: execution,
            operation_id: self.request.operation_id,
            expires_at: deadline,
            expected,
            action: self.request.action.clone(),
            prepared: Some(prepared),
        })
    }
    pub(crate) fn record_empty_channel_source(
        &mut self,
        packet: AuthorizeChannelSourceReplacement,
        outcome: ChannelStartOutcome,
        now: DateTime<Utc>,
    ) -> Result<()> {
        self.validate_channel_source_closed(&packet, now)?;
        require(outcome != ChannelStartOutcome::Prepared)?;
        self.advance(Execution::Observed)?;
        self.receipt.reason =
            Some("channel_source_suspended_target_no_load".into());
        self.channel_source_replacement = Some(packet);
        self.channel_start_outcome = Some(outcome);
        Ok(())
    }
}
