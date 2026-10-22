//! Native quiescence, ownership and destination load are distinct facts.
use super::*;
use crate::{
    api::types::channels::{ChannelCommand, PersonalChannelCommand},
    domain::watch::OrdinaryViewingTerminal,
};

#[cfg(feature = "database")]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TransferNoDispatchHold {
    pub request: crate::database::repositories::channels::continuation::RetainNoDispatchTransferRequest,
    pub negotiation: crate::api::types::channels::ChannelNegotiation,
    pub retained: crate::database::repositories::channels::continuation::DomainReceipt,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TransferOperation {
    pub request: SubmitTransfer,
    pub receipt: TransferReceipt,
    pub source_authorization: Option<AuthorizeTransferSource>,
    pub source_quiescence: Option<QuiescedTransferSource>,
    pub destination_preparation: Option<PrepareTransferDestination>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reliable_intent: Option<SubmitReliableTransfer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logical_session: Option<PlaybackSession>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_readiness: Option<ReadyTransferDestination>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_preflight: Option<TransferPreflightDescriptor>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed_executor_incarnations: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compensation_request: Option<RestoreTransferSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compensation_permit: Option<TransferSourceReturnPermit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compensation_report: Option<ObservedCommand>,
    #[serde(default)]
    pub automatic_resume_revoked: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withdrawn_executor_incarnations: Vec<Uuid>,
    prepared: Option<PreparedPlayback>,
    report: Option<ObservedCommand>,
    deadline: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_retirement: Option<RetireTransferEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destination_retirement: Option<RetireTransferEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    pub no_dispatch_hold: Option<Box<TransferNoDispatchHold>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    pub recovery_successor: Option<Uuid>,
}

pub(crate) fn validate_heartbeat(
    snapshot: &ReceiverSnapshot,
    heartbeat: &IdentifiedObservation,
) -> Result<()> {
    let sample = snapshot
        .position
        .as_ref()
        .ok_or(ConnectedError::ObservationMismatch)?;
    let (generation, sequence, position, duration, matches) =
        match (&snapshot.context, heartbeat) {
            (
                Some(PlaybackContext::Ordinary { binding }),
                IdentifiedObservation::Ordinary { request },
            ) => (
                request.local_engine_generation,
                request.event_sequence,
                request.position_ms,
                request.duration_ms,
                &request.binding == binding
                    && request.terminal == OrdinaryViewingTerminal::Heartbeat
                    && number(request.expected_viewing_revision)
                    && request.expected_viewing_revision > 0,
            ),
            (
                Some(PlaybackContext::FiniteChannel { ticket, .. }),
                IdentifiedObservation::FiniteChannel { request },
            ) => {
                let ChannelCommand::Checkpoint { observation } =
                    &request.command
                else {
                    return Err(ConnectedError::ObservationMismatch);
                };
                (
                    observation.local_engine_generation,
                    observation.event_sequence,
                    observation.position_ms,
                    observation.duration_ms,
                    &observation.ticket == ticket,
                )
            }
            (
                Some(PlaybackContext::PersonalChannel { ticket, .. }),
                IdentifiedObservation::PersonalChannel { request },
            ) => {
                let PersonalChannelCommand::Checkpoint { observation } =
                    &request.command
                else {
                    return Err(ConnectedError::ObservationMismatch);
                };
                (
                    observation.local_engine_generation,
                    observation.event_sequence,
                    observation.position_ms,
                    observation.duration_ms,
                    &observation.ticket == ticket,
                )
            }
            _ => return Err(ConnectedError::ObservationMismatch),
        };
    // Native and normal reporter counters remain independent streams.
    require(
        matches
            && generation > 0
            && number(generation)
            && sequence > 0
            && number(sequence)
            && sample.position_ms == position
            && sample.duration_ms == duration,
    )
}

impl TransferOperation {
    pub fn source_execution_unresolved(&self) -> bool {
        self.receipt.source_execution_id.is_some()
            && self.source_quiescence.is_none()
            && self.receipt.source_failed_before_effect.is_none()
            && self.source_retirement.is_none()
            && !self
                .closed_executor_incarnations
                .contains(&self.receipt.source_incarnation)
    }
    pub fn source_pause_effect_unknown(&self) -> bool {
        self.receipt.source_execution_id.is_some()
            && self.source_quiescence.is_none()
            && self.receipt.source_failed_before_effect.is_none()
    }
    pub fn fail_source(
        &mut self,
        report: &ReportFailure,
        ownership_verified: bool,
    ) -> Result<bool> {
        require(
            !self.receipt.ownership_committed
                && self.receipt.source_execution_id
                    == Some(report.execution_id),
        )?;
        if self.receipt.source_failed_before_effect.is_some() {
            return if report.kind == FailureKind::BeforeEffect {
                Ok(false)
            } else {
                Err(ConnectedError::ObservationMismatch)
            };
        }
        require(
            matches!(
                self.receipt.state,
                TransferState::SourcePauseAuthorized
                    | TransferState::SourcePauseUnknown
            ) && self.source_quiescence.is_none(),
        )?;
        if report.kind == FailureKind::BeforeEffect {
            self.receipt.source_failed_before_effect =
                Some(ReplacementTargetBeforeEffect {
                    execution_id: report.execution_id,
                    expected: self
                        .source_authorization
                        .as_ref()
                        .ok_or(ConnectedError::ObservationMismatch)?
                        .snapshot
                        .fence
                        .clone(),
                });
            self.advance(if ownership_verified {
                TransferState::Cancelled
            } else {
                TransferState::Superseded
            })?;
            self.receipt.source_ownership_verified_at_close =
                ownership_verified;
            self.receipt.reason =
                Some("source_pause_failed_before_effect".into());
        } else {
            if self.receipt.state == TransferState::SourcePauseUnknown {
                return Ok(false);
            }
            self.advance(TransferState::SourcePauseUnknown)?;
            self.receipt.reason = Some("source_pause_unconfirmed".into());
        }
        Ok(true)
    }
    pub fn destination_load_effect_unknown(&self) -> bool {
        self.receipt.destination_execution_id.is_some()
            && self.report.is_none()
            && self.receipt.target_failed_before_effect.is_none()
    }
    pub fn cancel(
        &mut self,
        expected_sequence: u64,
        ownership_verified: bool,
    ) -> Result<bool> {
        if matches!(
            self.receipt.state,
            TransferState::Cancelled | TransferState::Superseded
        ) {
            return Ok(false);
        }
        require(
            !self.receipt.ownership_committed
                && !self.source_execution_unresolved()
                && self.receipt.sequence == expected_sequence,
        )?;
        self.advance(if ownership_verified {
            TransferState::Cancelled
        } else {
            TransferState::Superseded
        })?;
        self.receipt.source_ownership_verified_at_close = ownership_verified;
        self.receipt.reason =
            Some("transfer_closed_before_ownership_commit".into());
        Ok(true)
    }
    #[cfg(feature = "database")]
    pub(crate) fn prepared_target(&self) -> Option<&PreparedPlayback> {
        self.prepared.as_ref()
    }
    #[cfg(feature = "database")]
    pub(crate) fn select_explicit_recovery(&mut self) -> Result<bool> {
        require(
            self.receipt.ownership_committed
                && self.source_quiescence.is_some()
                && self.receipt.target_failed_before_effect.is_some()
                && self.no_dispatch_hold.is_some()
                && self.report.is_none(),
        )?;
        if self.receipt.state == TransferState::Superseded {
            return Ok(false);
        }
        require(self.receipt.state == TransferState::DestinationStartUnknown)?;
        self.advance(TransferState::Superseded)?;
        self.receipt.reason =
            Some("explicit_destination_recovery_selected".into());
        Ok(true)
    }
    pub fn fail_destination(&mut self, report: &ReportFailure) -> Result<bool> {
        require(
            self.receipt.ownership_committed
                && self.receipt.destination_execution_id
                    == Some(report.execution_id)
                && matches!(
                    self.receipt.state,
                    TransferState::DestinationStartAuthorized
                        | TransferState::DestinationStartUnknown
                )
                && self.report.is_none(),
        )?;
        let positive = report.kind == FailureKind::BeforeEffect
            && self.receipt.target_failed_before_effect.is_none();
        if positive {
            self.receipt.target_failed_before_effect =
                Some(ReplacementTargetBeforeEffect {
                    execution_id: report.execution_id,
                    expected: self
                        .destination_preparation
                        .as_ref()
                        .ok_or(ConnectedError::ObservationMismatch)?
                        .runtime
                        .fence
                        .clone(),
                });
        }
        if self.receipt.state == TransferState::DestinationStartUnknown
            && !positive
        {
            return Ok(false);
        }
        self.advance(TransferState::DestinationStartUnknown)?;
        self.receipt.reason = Some(
            if self.receipt.target_failed_before_effect.is_some() {
                "ownership_committed_destination_load_failed_before_effect"
            } else {
                "ownership_committed_destination_load_unconfirmed"
            }
            .into(),
        );
        Ok(true)
    }
    pub fn retire(
        &mut self,
        destination: bool,
        request: RetireTransferEndpoint,
        ownership_verified: bool,
    ) -> Result<bool> {
        let saved = if destination {
            &self.destination_retirement
        } else {
            &self.source_retirement
        };
        if let Some(saved) = saved {
            return if saved == &request {
                Ok(false)
            } else {
                Err(ConnectedError::ObservationMismatch)
            };
        }
        require(
            !destination
                || self.receipt.ownership_committed
                || !self.source_execution_unresolved(),
        )?;
        let (execution, expected) = if destination {
            (
                self.receipt.destination_execution_id,
                self.destination_preparation
                    .as_ref()
                    .map(|p| &p.runtime.fence)
                    .unwrap_or(&self.request.destination.expected.fence),
            )
        } else {
            (
                self.receipt.source_execution_id,
                self.source_authorization
                    .as_ref()
                    .map(|p| &p.snapshot.fence)
                    .unwrap_or(&self.request.source.expected.fence),
            )
        };
        require(
            request.version == VERSION
                && request.execution_id == execution
                && execution.is_none_or(|id| !id.is_nil())
                && &request.expected == expected
                && request.quiescence.witness_id.get_version_num() == 7
                && !request.quiescence.executor_instance_id.is_nil()
                && number(request.quiescence.dispatch_barrier)
                && request.quiescence.dispatch_barrier
                    == request.quiescence.drained_through,
        )?;
        if destination
            && self.source_quiescence.as_ref().is_some_and(|s| {
                s.closed_executor.witness_id == request.quiescence.witness_id
                    || s.closed_executor.executor_instance_id
                        == request.quiescence.executor_instance_id
            })
        {
            return Err(ConnectedError::ObservationMismatch);
        }
        if !self.receipt.ownership_committed
            || destination && self.receipt.observed.is_none()
        {
            self.advance(TransferState::Superseded)?;
            self.receipt.source_ownership_verified_at_close =
                !self.receipt.ownership_committed && ownership_verified;
            self.receipt.reason =
                Some("transfer_original_receiver_authority_retired".into());
        }
        if destination {
            self.destination_retirement = Some(request);
        } else {
            self.source_retirement = Some(request);
        }
        Ok(true)
    }
    pub fn accept(
        request: SubmitTransfer,
        destination_operation_id: Uuid,
        source: &ReceiverSnapshot,
        destination: &ReceiverSnapshot,
        now: DateTime<Utc>,
    ) -> Result<Self> {
        boundary::fresh_id(request.operation_id, request.issued_at, now)?;
        require(
            matches!(request.version, VERSION | RELIABLE_TRANSFER_VERSION)
                && !destination_operation_id.is_nil()
                && request.expires_at > now
                && request.expires_at > request.issued_at
                && request.expires_at - request.issued_at
                    <= Duration::seconds(COMMAND_SECONDS)
                && !request.source.grant_id.is_nil()
                && request.source.grant_revision > 0
                && number(request.source.grant_revision)
                && !request.destination.grant_id.is_nil()
                && request.destination.grant_revision > 0
                && number(request.destination.grant_revision)
                && request.destination_placement == Placement::Now
                && request.source.expected_queue_revision > 0
                && number(request.source.expected_queue_revision)
                && request.destination.expected_queue_revision > 0
                && number(request.destination.expected_queue_revision)
                && source.fence.incarnation != destination.fence.incarnation
                && source.context.is_some()
                && matches!(
                    source.state,
                    RuntimeState::Playing | RuntimeState::Paused
                )
                && compatible_expected(&request.source.expected, source)
                && compatible_expected(
                    &request.destination.expected,
                    destination,
                )
                && source.capabilities.actions.contains(&ActionKind::Transfer)
                && destination
                    .capabilities
                    .actions
                    .contains(&ActionKind::Transfer),
        )?;
        source.validate()?;
        destination.validate()?;
        require(
            request.version == RELIABLE_TRANSFER_VERSION
                || destination.context.is_none()
                    && destination.state == RuntimeState::Idle,
        )?;
        let receipt = TransferReceipt {
            version: VERSION,
            operation_id: request.operation_id,
            destination_operation_id,
            sequence: 1,
            accepted_at: now,
            expires_at: request.expires_at,
            source_incarnation: source.fence.incarnation,
            destination_incarnation: destination.fence.incarnation,
            source_queue_revision: request.source.expected_queue_revision,
            destination_queue_revision: request
                .destination
                .expected_queue_revision,
            state: TransferState::Accepted,
            ownership_committed: false,
            source_ownership_verified_at_close: false,
            source_execution_id: None,
            source_failed_before_effect: None,
            destination_execution_id: None,
            observed: None,
            target_failed_before_effect: None,
            reason: None,
            reliable: None,
        };
        Ok(Self {
            request,
            receipt,
            source_authorization: None,
            source_quiescence: None,
            destination_preparation: None,
            reliable_intent: None,
            logical_session: None,
            destination_readiness: None,
            destination_preflight: None,
            closed_executor_incarnations: vec![],
            compensation_request: None,
            compensation_permit: None,
            compensation_report: None,
            automatic_resume_revoked: false,
            withdrawn_executor_incarnations: vec![],
            prepared: None,
            report: None,
            deadline: None,
            source_retirement: None,
            destination_retirement: None,
            #[cfg(feature = "database")]
            no_dispatch_hold: None,
            #[cfg(feature = "database")]
            recovery_successor: None,
        })
    }
    fn advance(&mut self, state: TransferState) -> Result<()> {
        self.receipt.sequence = self
            .receipt
            .sequence
            .checked_add(1)
            .filter(|n| number(*n))
            .ok_or(ConnectedError::Invalid)?;
        self.receipt.state = state;
        if let Some(facts) = &mut self.receipt.reliable {
            facts.recovery = match state {
                TransferState::SourcePauseUnknown => {
                    TransferRecovery::WaitForSourceClosure
                }
                TransferState::DestinationStartUnknown => {
                    TransferRecovery::WaitForDestinationClosure
                }
                TransferState::Cancelled
                | TransferState::Superseded
                | TransferState::Expired => {
                    TransferRecovery::ChooseFreshPlayback
                }
                _ => TransferRecovery::None,
            };
        }
        Ok(())
    }
    pub fn authorize_source_return(
        &mut self,
        request: RestoreTransferSource,
        prepared: PreparedPlayback,
        session: PlaybackSession,
        successor_operation_id: Uuid,
        execution_id: Uuid,
        now: DateTime<Utc>,
        authority_expires: DateTime<Utc>,
    ) -> Result<TransferSourceReturnPermit> {
        require(
            self.compensation_request.is_none()
                && self.compensation_permit.is_none()
                && self.source_quiescence.is_some()
                && self.receipt.observed.is_none()
                && self
                    .reliable_intent
                    .as_ref()
                    .is_some_and(|i| i.automatic_source_resume)
                && !self.automatic_resume_revoked
                && request.expected_sequence == self.receipt.sequence,
        )?;
        boundary::fresh_id(request.request_id, request.issued_at, now)?;
        request.runtime.validate()?;
        require(
            request.runtime.context.is_none()
                && request.runtime.state == RuntimeState::Idle
                && request
                    .runtime
                    .capabilities
                    .actions
                    .contains(&ActionKind::Transfer),
        )?;
        let expires = (now + Duration::seconds(EXECUTION_SECONDS))
            .min(authority_expires)
            .min(self.request.expires_at);
        if expires <= now {
            return Err(ConnectedError::Expired);
        }
        self.advance(TransferState::Superseded)?;
        let facts = self
            .receipt
            .reliable
            .as_mut()
            .ok_or(ConnectedError::Invalid)?;
        facts.session = session;
        facts.recovery = TransferRecovery::SourceResumeAvailable;
        facts.compensation = Some(TransferCompensationReceipt {
            operation_id: successor_operation_id,
            execution_id,
            state: CompensationState::Authorized,
            ownership_revision: facts.session.ownership_revision,
            expires_at: expires,
        });
        let permit = TransferSourceReturnPermit {
            operation_id: self.request.operation_id,
            successor_operation_id,
            execution_id,
            expires_at: expires,
            expected: request.runtime.expected(),
            prepared,
            reliable: facts.clone(),
        };
        self.compensation_request = Some(request);
        self.compensation_permit = Some(permit.clone());
        self.receipt.reason =
            Some("destination_fenced_source_ownership_restored".into());
        Ok(permit)
    }
    pub fn observe_source_return(
        &mut self,
        report: ObservedCommand,
    ) -> Result<bool> {
        if let Some(old) = &self.compensation_report {
            return if *old == report {
                Ok(false)
            } else {
                Err(ConnectedError::ObservationMismatch)
            };
        }
        let permit = self
            .compensation_permit
            .as_ref()
            .ok_or(ConnectedError::ObservationMismatch)?;
        let baseline = &self
            .compensation_request
            .as_ref()
            .ok_or(ConnectedError::ObservationMismatch)?
            .runtime;
        report.snapshot.validate()?;
        require(
            report.execution_id == permit.execution_id
                && report.snapshot.fence == permit.expected.fence
                && report.snapshot.observed_after(baseline)
                && report.snapshot.context.as_ref()
                    == Some(&permit.prepared.context())
                && report.snapshot.state == permit.reliable.desired_state
                && matches!(&report.effect, ObservedEffect::Started { context, first_position }
                if *context == permit.prepared.context() && first_position == &report.snapshot.position),
        )?;
        self.advance(TransferState::Superseded)?;
        let facts = self
            .receipt
            .reliable
            .as_mut()
            .ok_or(ConnectedError::Invalid)?;
        facts
            .compensation
            .as_mut()
            .ok_or(ConnectedError::Invalid)?
            .state = CompensationState::Observed;
        facts.recovery = TransferRecovery::None;
        self.compensation_report = Some(report);
        self.receipt.reason = Some("source_return_observed".into());
        Ok(true)
    }
    pub fn withdraw_for_separate_playback(
        &mut self,
        incarnation: Uuid,
    ) -> Result<()> {
        require(
            incarnation == self.receipt.source_incarnation
                || incarnation == self.receipt.destination_incarnation,
        )?;
        if !self.withdrawn_executor_incarnations.contains(&incarnation) {
            self.withdrawn_executor_incarnations.push(incarnation);
        }
        self.automatic_resume_revoked = true;
        self.advance(TransferState::Superseded)?;
        self.receipt.reason = Some(
            "separate_playback_selected_previous_output_may_continue".into(),
        );
        Ok(())
    }
    pub fn close_executor(&mut self, incarnation: Uuid) -> Result<bool> {
        require(
            incarnation == self.receipt.source_incarnation
                || incarnation == self.receipt.destination_incarnation,
        )?;
        if self.closed_executor_incarnations.contains(&incarnation) {
            return Ok(false);
        }
        self.closed_executor_incarnations.push(incarnation);
        if !self.receipt.ownership_committed
            && incarnation == self.receipt.destination_incarnation
            && self.source_execution_unresolved()
        {
            self.advance(self.receipt.state)?;
            self.receipt.reason =
                Some("destination_closed_source_execution_unresolved".into());
            if let Some(facts) = &mut self.receipt.reliable {
                facts.recovery = TransferRecovery::WaitForSourceClosure;
            }
        } else if !self.receipt.ownership_committed
            || incarnation == self.receipt.destination_incarnation
                && self.receipt.observed.is_none()
        {
            self.advance(TransferState::Superseded)?;
            self.receipt.reason = Some(
                "executor_authority_retired_effect_history_preserved".into(),
            );
        } else {
            self.advance(self.receipt.state)?;
        }
        Ok(true)
    }
    pub fn capture_reliable_intent(
        &mut self,
        intent: SubmitReliableTransfer,
        session: PlaybackSession,
        source: &ReceiverSnapshot,
    ) -> Result<()> {
        require(
            intent.transfer == self.request
                && self.request.version == RELIABLE_TRANSFER_VERSION
                && intent.source_session.id == session.id
                && intent.source_session.ownership_revision
                    == session.ownership_revision
                && source.state == intent.desired_state
                && matches!(
                    intent.desired_state,
                    RuntimeState::Playing | RuntimeState::Paused
                )
                && intent.track_preferences
                    == SemanticTrackPreferences::from_snapshot(source),
        )?;
        self.receipt.reliable = Some(ReliableTransferFacts {
            session,
            destination_ready: false,
            desired_state: intent.desired_state,
            track_preferences: intent.track_preferences.clone(),
            recovery: TransferRecovery::None,
            compensation: None,
        });
        self.reliable_intent = Some(intent);
        Ok(())
    }
    pub fn ready_destination(
        &mut self,
        packet: ReadyTransferDestination,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        if let Some(old) = &self.destination_readiness {
            return if old == &packet {
                Ok(false)
            } else {
                Err(ConnectedError::ObservationMismatch)
            };
        }
        boundary::fresh_id(packet.request_id, packet.issued_at, now)?;
        require(
            self.receipt.state == TransferState::Accepted
                && now < self.request.expires_at
                && packet.preparation_id.get_version_num() == 7
                && self.destination_preflight.as_ref().is_some_and(|p| {
                    p.preparation_id == packet.preparation_id
                        && now < p.expires_at
                }),
        )?;
        let intent = self
            .reliable_intent
            .as_ref()
            .ok_or(ConnectedError::Invalid)?;
        packet.runtime.validate()?;
        let expected = &self.request.destination.expected;
        require(
            packet.runtime.state == RuntimeState::Idle
                && packet.runtime.context.is_none()
                && packet.runtime.fence.incarnation
                    == expected.fence.incarnation
                && packet.runtime.fence.control_epoch
                    == expected.fence.control_epoch
                && packet
                    .runtime
                    .capabilities
                    .actions
                    .contains(&ActionKind::Transfer)
                && packet.runtime.capabilities.contexts.contains(
                    &self
                        .request
                        .source
                        .expected
                        .context
                        .as_ref()
                        .ok_or(ConnectedError::Invalid)?
                        .kind(),
                ),
        )?;
        if let Some(consent) = &intent.replacement {
            let closed =
                packet.replaced.as_ref().ok_or(ConnectedError::Invalid)?;
            closed.snapshot.validate()?;
            require(
                consent.expected == *expected
                    && compatible_expected(expected, &closed.snapshot)
                    && closed.snapshot.state == RuntimeState::Paused
                    && packet.runtime.fence.local_generation
                        > closed.snapshot.fence.local_generation
                    && packet.runtime.observed_after(&closed.snapshot)
                    && closed.closed_executor.witness_id.get_version_num() == 7
                    && !closed.closed_executor.executor_instance_id.is_nil()
                    && number(closed.closed_executor.dispatch_barrier)
                    && closed.closed_executor.dispatch_barrier
                        == closed.closed_executor.drained_through,
            )?;
            validate_heartbeat(&closed.snapshot, &closed.heartbeat)?;
        } else {
            require(
                packet.replaced.is_none()
                    && packet.runtime.fence == expected.fence
                    && packet
                        .runtime
                        .reaches_expected_cursor(expected.snapshot_sequence),
            )?;
        }
        self.advance(TransferState::Accepted)?;
        self.receipt
            .reliable
            .as_mut()
            .ok_or(ConnectedError::Invalid)?
            .destination_ready = true;
        self.destination_readiness = Some(packet);
        Ok(true)
    }
    pub fn authorize_source(
        &mut self,
        packet: AuthorizeTransferSource,
        execution: Uuid,
        now: DateTime<Utc>,
        authority_expires: DateTime<Utc>,
    ) -> Result<Option<TransferQuiescePermit>> {
        if let Some(old) = &self.source_authorization {
            return if old == &packet {
                Ok(None)
            } else {
                Err(ConnectedError::ObservationMismatch)
            };
        }
        boundary::fresh_id(packet.request_id, packet.issued_at, now)?;
        require(
            self.receipt.state == TransferState::Accepted
                && !execution.is_nil(),
        )?;
        packet.snapshot.validate()?;
        require(
            compatible_expected(
                &self.request.source.expected,
                &packet.snapshot,
            ) && matches!(
                packet.snapshot.state,
                RuntimeState::Playing | RuntimeState::Paused
            ) && packet
                .snapshot
                .capabilities
                .actions
                .contains(&ActionKind::Transfer),
        )?;
        let expires = (now + Duration::seconds(EXECUTION_SECONDS))
            .min(self.request.expires_at)
            .min(authority_expires);
        if expires <= now {
            return Err(ConnectedError::Expired);
        }
        if self.request.version == RELIABLE_TRANSFER_VERSION {
            let facts = self
                .receipt
                .reliable
                .as_ref()
                .ok_or(ConnectedError::Invalid)?;
            require(
                facts.destination_ready
                    && packet.snapshot.state == facts.desired_state,
            )?;
        }
        let expected = packet.snapshot.expected();
        self.advance(TransferState::SourcePauseAuthorized)?;
        self.receipt.source_execution_id = Some(execution);
        self.deadline = Some(expires);
        self.source_authorization = Some(packet);
        Ok(Some(TransferQuiescePermit {
            operation_id: self.request.operation_id,
            execution_id: execution,
            expires_at: expires,
            expected,
        }))
    }
    pub fn observe_source(
        &mut self,
        packet: QuiescedTransferSource,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        if let Some(old) = &self.source_quiescence {
            return if old == &packet {
                Ok(false)
            } else {
                Err(ConnectedError::ObservationMismatch)
            };
        }
        boundary::fresh_id(packet.request_id, packet.issued_at, now)?;
        let baseline = &self
            .source_authorization
            .as_ref()
            .ok_or(ConnectedError::ObservationMismatch)?
            .snapshot;
        packet.snapshot.validate()?;
        require(
            matches!(
                self.receipt.state,
                TransferState::SourcePauseAuthorized
                    | TransferState::SourcePauseUnknown
            ) && self.receipt.source_execution_id == Some(packet.execution_id)
                && packet.source_queue_revision
                    == self.request.source.expected_queue_revision
                && packet.snapshot.fence == baseline.fence
                && packet.snapshot.observed_for_quiescence_after(baseline)
                && compatible_context(
                    &baseline.context,
                    &packet.snapshot.context,
                )
                && packet.snapshot.state == RuntimeState::Paused
                && packet.closed_executor.witness_id.get_version_num() == 7
                && !packet.closed_executor.executor_instance_id.is_nil()
                && number(packet.closed_executor.dispatch_barrier)
                && packet.closed_executor.dispatch_barrier
                    == packet.closed_executor.drained_through,
        )?;
        validate_heartbeat(&packet.snapshot, &packet.heartbeat)?;
        self.advance(TransferState::SourcePausedObserved)?;
        self.source_quiescence = Some(packet);
        self.deadline = None;
        Ok(true)
    }
    pub fn prepare_destination(
        &mut self,
        packet: PrepareTransferDestination,
        prepared: PreparedPlayback,
        execution: Uuid,
        source_revision: u64,
        destination_revision: u64,
        now: DateTime<Utc>,
        authority_expires: DateTime<Utc>,
    ) -> Result<TransferDestinationPermit> {
        require(
            self.destination_preparation.is_none()
                && self.receipt.state == TransferState::SourcePausedObserved
                && !execution.is_nil(),
        )?;
        boundary::fresh_id(packet.request_id, packet.issued_at, now)?;
        packet.runtime.validate()?;
        let context = prepared.context();
        context.validate()?;
        let old = self
            .destination_readiness
            .as_ref()
            .map(|r| r.runtime.expected())
            .unwrap_or_else(|| self.request.destination.expected.clone());
        require(
            packet.runtime.context.is_none()
                && packet.runtime.state == RuntimeState::Idle
                && packet.runtime.fence.incarnation == old.fence.incarnation
                && packet.runtime.fence.control_epoch
                    == old.fence.control_epoch
                && packet.runtime.fence.local_generation
                    > old.fence.local_generation
                && packet
                    .runtime
                    .advances_expected_cursor(old.snapshot_sequence)
                && packet
                    .runtime
                    .capabilities
                    .actions
                    .contains(&ActionKind::Transfer)
                && packet
                    .runtime
                    .capabilities
                    .contexts
                    .contains(&context.kind()),
        )?;
        let expires = (now + Duration::seconds(EXECUTION_SECONDS))
            .min(self.request.expires_at)
            .min(authority_expires);
        if expires <= now {
            return Err(ConnectedError::Expired);
        }
        self.advance(TransferState::DestinationStartAuthorized)?;
        self.receipt.ownership_committed = true;
        self.receipt.destination_execution_id = Some(execution);
        self.receipt.source_queue_revision = source_revision;
        self.receipt.destination_queue_revision = destination_revision;
        let expected = packet.runtime.expected();
        self.destination_preparation = Some(packet);
        self.prepared = Some(prepared.clone());
        self.deadline = Some(expires);
        Ok(TransferDestinationPermit {
            operation_id: self.request.operation_id,
            destination_operation_id: self.receipt.destination_operation_id,
            execution_id: execution,
            expires_at: expires,
            expected,
            prepared,
            reliable: self.receipt.reliable.clone(),
        })
    }
    pub fn observe_destination(
        &mut self,
        report: ObservedCommand,
    ) -> Result<bool> {
        if let Some(old) = &self.report {
            return if old == &report {
                Ok(false)
            } else {
                Err(ConnectedError::ObservationMismatch)
            };
        }
        let baseline = &self
            .destination_preparation
            .as_ref()
            .ok_or(ConnectedError::ObservationMismatch)?
            .runtime;
        let context = self
            .prepared
            .as_ref()
            .ok_or(ConnectedError::ObservationMismatch)?
            .context();
        report.snapshot.validate()?;
        require(
            matches!(
                self.receipt.state,
                TransferState::DestinationStartAuthorized
                    | TransferState::DestinationStartUnknown
            ) && self.receipt.target_failed_before_effect.is_none()
                && self.receipt.destination_execution_id
                    == Some(report.execution_id)
                && report.snapshot.fence == baseline.fence
                && report.snapshot.observed_after(baseline)
                && report.snapshot.context.as_ref() == Some(&context)
                && matches!(
                    report.snapshot.state,
                    RuntimeState::Playing | RuntimeState::Paused
                )
                && matches!(&report.effect, ObservedEffect::Started { context: c, first_position } if c == &context && first_position == &report.snapshot.position),
        )?;
        if let Some(facts) = &self.receipt.reliable {
            require(report.snapshot.state == facts.desired_state)?;
        }
        self.advance(TransferState::DestinationStarted)?;
        self.receipt.observed = Some(report.effect.clone());
        self.report = Some(report);
        Ok(true)
    }
    pub fn expire(&mut self, now: DateTime<Utc>) -> Result<bool> {
        if let Some(compensation) = self
            .receipt
            .reliable
            .as_mut()
            .and_then(|r| r.compensation.as_mut())
        {
            if compensation.state == CompensationState::Authorized
                && now >= compensation.expires_at
            {
                compensation.state = CompensationState::Unknown;
                self.advance(TransferState::Superseded)?;
                self.receipt.reason = Some("source_return_unconfirmed".into());
                return Ok(true);
            }
            return Ok(false);
        }
        let state = if matches!(
            self.receipt.state,
            TransferState::Accepted | TransferState::SourcePausedObserved
        ) && now >= self.request.expires_at
        {
            Some(TransferState::Expired)
        } else if self.deadline.is_some_and(|d| now >= d) {
            match self.receipt.state {
                TransferState::SourcePauseAuthorized => {
                    Some(TransferState::SourcePauseUnknown)
                }
                TransferState::DestinationStartAuthorized => {
                    Some(TransferState::DestinationStartUnknown)
                }
                _ => None,
            }
        } else {
            None
        };
        if let Some(state) = state {
            self.advance(state)?;
            return Ok(true);
        }
        Ok(false)
    }
}
