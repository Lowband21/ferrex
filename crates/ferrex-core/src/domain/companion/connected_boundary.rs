//! EOF decision and one-time load authority are distinct durable stages.
use super::*;
use crate::api::types::channels::{
    ChannelAdvanceReason, ChannelCommand, PersonalChannelCommand,
    PersonalCompletionReason,
};
use crate::domain::watch::OrdinaryViewingTerminal;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BoundaryOperation {
    pub request: SubmitQueueBoundary,
    pub receipt: QueueBoundaryReceipt,
    preparation: Option<PrepareQueueBoundary>,
    prepared: Option<PreparedPlayback>,
    report: Option<ObservedCommand>,
    deadline: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_cancellation: Option<OrdinaryStartCancellation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retirement: Option<RetireQueueBoundary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    pub channel_no_dispatch: Option<ChannelNoDispatchHold>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg(feature = "database")]
    pub queued_recovery_successor: Option<Uuid>,
}

pub(crate) fn fresh_id(
    id: Uuid,
    issued: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<()> {
    validate_id_time(id, issued, now)?;
    require(issued >= now - Duration::seconds(COMMAND_SECONDS))
}

/// Validate identity and clock consistency without expiring factual recovery.
pub(crate) fn validate_id_time(
    id: Uuid,
    issued: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<()> {
    let stamp = id
        .get_timestamp()
        .filter(|_| id.get_version_num() == 7)
        .and_then(|t| {
            let (s, n) = t.to_unix();
            DateTime::from_timestamp(i64::try_from(s).ok()?, n)
        })
        .ok_or(ConnectedError::Invalid)?;
    require(
        (stamp - issued).num_milliseconds().unsigned_abs() <= 1000
            && issued <= now + Duration::seconds(5),
    )
}

impl BoundaryOperation {
    pub fn load_effect_unknown(&self) -> bool {
        self.receipt.execution_id.is_some()
            && self.receipt.observed.is_none()
            && self.receipt.target_failed_before_effect.is_none()
    }
    pub fn retire(&mut self, request: RetireQueueBoundary) -> Result<bool> {
        if let Some(old) = &self.retirement {
            return if old == &request {
                Ok(false)
            } else {
                Err(ConnectedError::ObservationMismatch)
            };
        }
        let expected = self
            .runtime()
            .map(|r| &r.fence)
            .unwrap_or(&self.request.snapshot.fence);
        // The EOF proof closed the source executor only. Once a fresh target
        // runtime has been authorized, its separate executor must actually join.
        if self.receipt.execution_id.is_some()
            && (request.quiescence.witness_id
                == self.request.closed_executor.witness_id
                || request.quiescence.executor_instance_id
                    == self.request.closed_executor.executor_instance_id)
        {
            return Err(ConnectedError::ObservationMismatch);
        }
        require(
            request.version == VERSION
                && request.execution_id == self.receipt.execution_id
                && request.execution_id.is_none_or(|id| !id.is_nil())
                && &request.expected == expected
                && request.quiescence.witness_id.get_version_num() == 7
                && !request.quiescence.executor_instance_id.is_nil()
                && number(request.quiescence.dispatch_barrier)
                && request.quiescence.dispatch_barrier
                    == request.quiescence.drained_through,
        )?;
        if matches!(
            self.receipt.state,
            QueueBoundaryState::Selected
                | QueueBoundaryState::LoadAuthorized
                | QueueBoundaryState::LoadUnknown
        ) {
            self.advance(QueueBoundaryState::Superseded)?;
            self.receipt.reason =
                Some("boundary_receiver_authority_retired".into());
        }
        self.retirement = Some(request);
        Ok(true)
    }
    pub fn prepared(&self) -> Option<&PreparedPlayback> {
        self.prepared.as_ref()
    }
    pub fn fail(&mut self, report: &ReportFailure) -> Result<bool> {
        require(self.receipt.execution_id == Some(report.execution_id))?;
        if self.receipt.state == QueueBoundaryState::LoadFailedBeforeEffect {
            return if report.kind == FailureKind::BeforeEffect {
                Ok(false)
            } else {
                Err(ConnectedError::ObservationMismatch)
            };
        }
        require(
            matches!(
                self.receipt.state,
                QueueBoundaryState::LoadAuthorized
                    | QueueBoundaryState::LoadUnknown
            ) && self.report.is_none(),
        )?;
        let state = match report.kind {
            FailureKind::Unknown => QueueBoundaryState::LoadUnknown,
            FailureKind::BeforeEffect => {
                self.receipt.target_failed_before_effect =
                    Some(ReplacementTargetBeforeEffect {
                        execution_id: report.execution_id,
                        expected: self
                            .preparation
                            .as_ref()
                            .ok_or(ConnectedError::ObservationMismatch)?
                            .runtime
                            .fence
                            .clone(),
                    });
                QueueBoundaryState::LoadFailedBeforeEffect
            }
        };
        if self.receipt.state == state {
            return Ok(false);
        }
        self.advance(state)?;
        self.receipt.reason = Some(
            match report.kind {
                FailureKind::Unknown => "eof_accepted_load_unconfirmed",
                FailureKind::BeforeEffect => {
                    "eof_accepted_load_failed_before_effect"
                }
            }
            .into(),
        );
        Ok(true)
    }
    pub fn runtime(&self) -> Option<&ReceiverSnapshot> {
        self.preparation.as_ref().map(|p| &p.runtime)
    }
    pub fn scope_lost(&mut self) -> Result<bool> {
        if matches!(
            self.receipt.state,
            QueueBoundaryState::Selected
                | QueueBoundaryState::LoadAuthorized
                | QueueBoundaryState::LoadUnknown
                | QueueBoundaryState::LoadFailedBeforeEffect
        ) {
            self.advance(QueueBoundaryState::Superseded)?;
            self.receipt.reason =
                Some("boundary_scope_retired_effect_unknown".into());
            return Ok(true);
        }
        Ok(false)
    }
    pub fn accept(
        request: SubmitQueueBoundary,
        latest: &ReceiverSnapshot,
        choice: QueueBoundaryChoice,
        queue_revision: u64,
        now: DateTime<Utc>,
    ) -> Result<Self> {
        fresh_id(request.operation_id, request.issued_at, now)?;
        let source = request
            .snapshot
            .context
            .as_ref()
            .ok_or(ConnectedError::UnsupportedContext)?;
        // QueueMove/QueueRemove are the installed boundary signal in v1. A
        // factual channel EOF does not imply ordinary or selected-start support.
        if !request
            .snapshot
            .capabilities
            .contexts
            .contains(&source.kind())
            || [ActionKind::QueueMove, ActionKind::QueueRemove].iter().any(
                |action| {
                    !request.snapshot.capabilities.actions.contains(action)
                },
            )
        {
            return Err(ConnectedError::UnsupportedAction);
        }
        require(
            request.version == VERSION
                && request.expires_at > now
                && request.expires_at > request.issued_at
                && request.expires_at - request.issued_at
                    <= Duration::seconds(COMMAND_SECONDS)
                && request.snapshot.state == RuntimeState::Ended
                && request.snapshot.context.is_some()
                && request.closed_executor.witness_id.get_version_num() == 7
                && !request.closed_executor.executor_instance_id.is_nil()
                && number(request.closed_executor.dispatch_barrier)
                && request.closed_executor.dispatch_barrier
                    == request.closed_executor.drained_through,
        )?;
        request.snapshot.admit_after(latest)?;
        require(
            request.snapshot.fence.control_epoch == latest.fence.control_epoch,
        )?;
        require(compatible_expected(&request.expected, &request.snapshot))?;
        Self::validate_eof(&request)?;
        let receipt = QueueBoundaryReceipt {
            version: VERSION,
            operation_id: request.operation_id,
            sequence: 1,
            accepted_at: now,
            expires_at: request.expires_at,
            expected: request.expected.clone(),
            queue_revision,
            state: if matches!(choice, QueueBoundaryChoice::AdvanceNormally) {
                QueueBoundaryState::NormalAdvanceSelected
            } else {
                QueueBoundaryState::Selected
            },
            choice,
            eof_accepted: false,
            execution_id: None,
            observed: None,
            reason: None,
            target_failed_before_effect: None,
        };
        Ok(Self {
            request,
            receipt,
            preparation: None,
            prepared: None,
            report: None,
            deadline: None,
            start_cancellation: None,
            retirement: None,
            #[cfg(feature = "database")]
            channel_no_dispatch: None,
            #[cfg(feature = "database")]
            queued_recovery_successor: None,
        })
    }
    fn validate_eof(request: &SubmitQueueBoundary) -> Result<()> {
        let snapshot = &request.snapshot;
        let sample = snapshot
            .position
            .as_ref()
            .ok_or(ConnectedError::ObservationMismatch)?;
        let matches_sample = |generation, sequence, position, duration| {
            generation > 0
                && number(generation)
                && sequence > 0
                && number(sequence)
                && position == sample.position_ms
                && duration == sample.duration_ms
        };
        let valid = match (&snapshot.context, &request.eof) {
            (
                Some(PlaybackContext::Ordinary { binding }),
                IdentifiedObservation::Ordinary { request },
            ) => {
                request.binding == *binding
                    && request.terminal == OrdinaryViewingTerminal::Eof
                    && matches_sample(
                        request.local_engine_generation,
                        request.event_sequence,
                        request.position_ms,
                        request.duration_ms,
                    )
            }
            (
                Some(PlaybackContext::FiniteChannel { ticket, .. }),
                IdentifiedObservation::FiniteChannel { request },
            ) => {
                matches!(&request.command, ChannelCommand::Advance { ticket: t, reason: ChannelAdvanceReason::Eof, observation: Some(o) }
                    if t == ticket && &o.ticket == ticket && matches_sample(o.local_engine_generation, o.event_sequence, o.position_ms, o.duration_ms))
            }
            (
                Some(PlaybackContext::PersonalChannel { ticket, .. }),
                IdentifiedObservation::PersonalChannel { request },
            ) => {
                matches!(&request.command, PersonalChannelCommand::CompleteItem { ticket: t, reason: PersonalCompletionReason::Eof, observation: o }
                    if t == ticket && &o.ticket == ticket && matches_sample(o.local_engine_generation, o.event_sequence, o.position_ms, o.duration_ms))
            }
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(ConnectedError::ObservationMismatch)
        }
    }
    pub fn replay(&self, request: &SubmitQueueBoundary) -> Result<()> {
        if &self.request == request {
            Ok(())
        } else {
            Err(ConnectedError::CommandIdReused)
        }
    }
    fn advance(&mut self, state: QueueBoundaryState) -> Result<()> {
        self.receipt.sequence = self
            .receipt
            .sequence
            .checked_add(1)
            .filter(|n| number(*n))
            .ok_or(ConnectedError::Invalid)?;
        self.receipt.state = state;
        Ok(())
    }
    pub fn finished(&mut self, queue_revision: u64) -> Result<()> {
        require(
            self.receipt.state == QueueBoundaryState::Selected
                && !self.receipt.eof_accepted,
        )?;
        self.advance(QueueBoundaryState::Selected)?;
        self.receipt.eof_accepted = true;
        self.receipt.queue_revision = queue_revision;
        Ok(())
    }
    pub fn prepare_replay(
        &self,
        request: &PrepareQueueBoundary,
    ) -> Result<bool> {
        match &self.preparation {
            Some(old) if old == request => Ok(true),
            Some(_) => Err(ConnectedError::CommandIdReused),
            None => Ok(false),
        }
    }
    pub fn authorize(
        &mut self,
        request: PrepareQueueBoundary,
        prepared: Option<PreparedPlayback>,
        terminal: Option<QueueBoundaryState>,
        queue_revision: u64,
        execution_id: Uuid,
        now: DateTime<Utc>,
        authority_expires: DateTime<Utc>,
    ) -> Result<Option<QueueBoundaryPermit>> {
        fresh_id(request.request_id, request.issued_at, now)?;
        require(
            request.version == VERSION
                && self.preparation.is_none()
                && self.receipt.state == QueueBoundaryState::Selected
                && self.receipt.eof_accepted,
        )?;
        if self.request.expires_at <= now {
            return Err(ConnectedError::Expired);
        }
        request.runtime.admit_after(&self.request.snapshot)?;
        require(
            request.runtime.context.is_none()
                && request.runtime.state == RuntimeState::Idle
                && request.runtime.fence.control_epoch
                    == self.request.snapshot.fence.control_epoch
                && request.runtime.fence.local_generation
                    > self.request.snapshot.fence.local_generation
                && request.runtime.sequence > self.request.snapshot.sequence,
        )?;
        self.receipt.queue_revision = queue_revision;
        if let Some(prepared) = prepared {
            let context = prepared.context();
            context.validate()?;
            require(
                !execution_id.is_nil()
                    && request
                        .runtime
                        .capabilities
                        .contexts
                        .contains(&context.kind())
                    && terminal.is_none(),
            )?;
            let deadline = (now + Duration::seconds(EXECUTION_SECONDS))
                .min(self.request.expires_at)
                .min(authority_expires);
            if deadline <= now {
                return Err(ConnectedError::Expired);
            }
            self.advance(QueueBoundaryState::LoadAuthorized)?;
            self.receipt.execution_id = Some(execution_id);
            self.prepared = Some(prepared.clone());
            self.deadline = Some(deadline);
            let expected = request.runtime.expected();
            self.preparation = Some(request);
            Ok(Some(QueueBoundaryPermit {
                execution_id,
                operation_id: self.request.operation_id,
                expires_at: deadline,
                expected,
                prepared,
            }))
        } else {
            let state = terminal.ok_or(ConnectedError::Invalid)?;
            require(matches!(
                state,
                QueueBoundaryState::Waiting | QueueBoundaryState::Exhausted
            ))?;
            self.advance(state)?;
            self.preparation = Some(request);
            Ok(None)
        }
    }
    pub fn observe(&mut self, report: ObservedCommand) -> Result<bool> {
        if let Some(old) = &self.report {
            return if old == &report {
                Ok(false)
            } else {
                Err(ConnectedError::ObservationMismatch)
            };
        }
        require(
            self.receipt.target_failed_before_effect.is_none()
                && matches!(
                    self.receipt.state,
                    QueueBoundaryState::LoadAuthorized
                        | QueueBoundaryState::LoadUnknown
                )
                && self.receipt.execution_id == Some(report.execution_id),
        )?;
        let baseline = &self
            .preparation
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
            report.snapshot.fence == baseline.fence
                && report.snapshot.sequence > baseline.sequence
                && report.snapshot.context.as_ref() == Some(&context)
                && matches!(
                    report.snapshot.state,
                    RuntimeState::Playing | RuntimeState::Paused
                )
                && matches!(&report.effect, ObservedEffect::Started { context: c, first_position } if c == &context && first_position == &report.snapshot.position),
        )?;
        self.advance(QueueBoundaryState::Started)?;
        self.receipt.observed = Some(report.effect.clone());
        self.report = Some(report);
        Ok(true)
    }
    pub fn refresh(
        &mut self,
        latest: &ReceiverSnapshot,
        now: DateTime<Utc>,
    ) -> Result<bool> {
        let expected = self
            .preparation
            .as_ref()
            .map(|p| &p.runtime.fence)
            .unwrap_or(&self.request.snapshot.fence);
        let state = if matches!(
            self.receipt.state,
            QueueBoundaryState::Selected
                | QueueBoundaryState::LoadAuthorized
                | QueueBoundaryState::LoadUnknown
        ) && &latest.fence != expected
        {
            Some(QueueBoundaryState::Superseded)
        } else if self.receipt.state == QueueBoundaryState::LoadAuthorized
            && now >= self.deadline.unwrap_or(self.request.expires_at)
        {
            Some(QueueBoundaryState::LoadUnknown)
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
