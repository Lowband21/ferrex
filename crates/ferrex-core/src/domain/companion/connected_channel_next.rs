//! Manual Next consumes a real closed source and preserves canonical Skip intent.
use super::*;
use crate::api::types::channels::PersonalChannelCommand;

impl ConnectedOperation {
    pub(crate) fn channel_next_replay(
        &self,
        packet: &AuthorizeChannelNext,
    ) -> Result<bool> {
        match self.channel_next.as_deref() {
            Some(saved) if saved == packet => Ok(true),
            Some(_) => Err(ConnectedError::CommandIdReused),
            None => Ok(false),
        }
    }

    pub(crate) fn is_channel_next(&self) -> bool {
        matches!(self.request.action, Action::NextItem | Action::NextTurn)
    }

    pub(crate) fn validate_channel_next_closed(
        &self,
        packet: &AuthorizeChannelNext,
        now: DateTime<Utc>,
    ) -> Result<()> {
        require(
            self.is_channel_next()
                && self.prepared_start.is_none()
                && self.channel_next.is_none()
                && matches!(
                    self.receipt.execution,
                    Execution::Authorized | Execution::Unknown
                )
                && self.receipt.execution_id
                    == Some(packet.source_execution_id),
        )?;
        boundary::fresh_id(packet.request_id, packet.issued_at, now)?;
        require(
            packet.version == VERSION
                && now < self.request.expires_at
                && packet.expected_queue_revision > 0
                && number(packet.expected_queue_revision)
                && packet.closed_executor.witness_id.get_version_num() == 7
                && !packet.closed_executor.executor_instance_id.is_nil()
                && number(packet.closed_executor.dispatch_barrier)
                && packet.closed_executor.dispatch_barrier
                    == packet.closed_executor.drained_through,
        )?;
        let baseline = self
            .authorization_snapshot
            .as_ref()
            .ok_or(ConnectedError::ObservationMismatch)?;
        packet.source_snapshot.admit_after(baseline)?;
        require(
            packet.source_snapshot.fence == baseline.fence
                && packet.source_snapshot.context == baseline.context
                && packet
                    .source_snapshot
                    .observed_for_quiescence_after(baseline)
                && packet.source_snapshot.state == RuntimeState::Paused,
        )?;
        match (
            &self.request.action,
            &packet.source_snapshot.context,
            &packet.observation,
        ) {
            (
                Action::NextItem,
                Some(PlaybackContext::FiniteChannel { .. }),
                IdentifiedObservation::FiniteChannel { .. },
            ) => {
                transfer::validate_heartbeat(
                    &packet.source_snapshot,
                    &packet.observation,
                )?;
            }
            (
                Action::NextTurn,
                Some(PlaybackContext::PersonalChannel {
                    ticket,
                    mode_revision,
                    session_revision,
                }),
                IdentifiedObservation::PersonalChannel { request },
            ) => {
                let PersonalChannelCommand::SkipTurn {
                    ticket: raw,
                    observation: Some(observation),
                } = &request.command
                else {
                    return Err(ConnectedError::ObservationMismatch);
                };
                let sample = packet
                    .source_snapshot
                    .position
                    .as_ref()
                    .ok_or(ConnectedError::ObservationMismatch)?;
                require(
                    raw == ticket
                        && observation.ticket == *ticket
                        && request.expected_mode_revision == *mode_revision
                        && request.expected_session_revision
                            == Some(*session_revision)
                        && observation.local_engine_generation > 0
                        && number(observation.local_engine_generation)
                        && observation.event_sequence > 0
                        && number(observation.event_sequence)
                        && sample.position_ms == observation.position_ms
                        && sample.duration_ms == observation.duration_ms,
                )?;
            }
            _ => return Err(ConnectedError::UnsupportedContext),
        }
        packet.runtime.admit_after(&packet.source_snapshot)?;
        require(
            packet.runtime.context.is_none()
                && packet.runtime.state == RuntimeState::Idle
                && packet.runtime.fence.control_epoch
                    == baseline.fence.control_epoch
                && packet.runtime.fence.local_generation
                    > baseline.fence.local_generation
                && packet.runtime.observed_after(&packet.source_snapshot),
        )
    }

    pub(crate) fn record_channel_next(
        &mut self,
        packet: AuthorizeChannelNext,
        prepared: Option<PreparedPlayback>,
        outcome: ChannelStartOutcome,
        service: &ReceiverCapabilities,
        now: DateTime<Utc>,
        expires: DateTime<Utc>,
    ) -> Result<Option<ExecutionPermit>> {
        self.validate_channel_next_closed(&packet, now)?;
        admit_action(&self.request.action, &packet.source_snapshot, service)?;
        let permit = if let Some(prepared) = prepared {
            let context = prepared.context();
            context.validate()?;
            let same_channel = match (&packet.source_snapshot.context, &context)
            {
                (
                    Some(PlaybackContext::FiniteChannel { ticket: a, .. }),
                    PlaybackContext::FiniteChannel { ticket: b, .. },
                ) => {
                    a.channel_id == b.channel_id
                        && a.directive_id != b.directive_id
                }
                (
                    Some(PlaybackContext::PersonalChannel {
                        ticket: a, ..
                    }),
                    PlaybackContext::PersonalChannel { ticket: b, .. },
                ) => {
                    a.ticket.channel_id == b.ticket.channel_id
                        && a.ticket.directive_id != b.ticket.directive_id
                }
                _ => false,
            };
            require(
                same_channel
                    && outcome == ChannelStartOutcome::Prepared
                    && packet
                        .runtime
                        .capabilities
                        .contexts
                        .contains(&context.kind())
                    && packet
                        .runtime
                        .capabilities
                        .actions
                        .contains(&self.request.action.kind()),
            )?;
            let deadline = (now + Duration::seconds(EXECUTION_SECONDS))
                .min(self.request.expires_at)
                .min(expires);
            if deadline <= now {
                return Err(ConnectedError::Expired);
            }
            let execution = Uuid::now_v7();
            self.advance(Execution::Authorized)?;
            self.receipt.execution_id = Some(execution);
            self.authorization_snapshot = Some(packet.runtime.clone());
            self.execution_deadline = Some(deadline);
            self.prepared_start = Some(prepared.clone());
            Some(ExecutionPermit {
                execution_id: execution,
                operation_id: self.request.operation_id,
                expires_at: deadline,
                expected: packet.runtime.expected(),
                action: self.request.action.clone(),
                prepared: Some(prepared),
            })
        } else {
            require(outcome != ChannelStartOutcome::Prepared)?;
            self.advance(Execution::Observed)?;
            None
        };
        self.receipt.reason =
            Some("canonical_channel_next_after_native_closure".into());
        self.channel_start_outcome = Some(outcome);
        self.channel_next = Some(Box::new(packet));
        Ok(permit)
    }
}
