//! Two distinct native authorizations for busy ordinary Play now. Source
//! quiescence never authorizes a load; a saved load fact never reissues one.
use super::*;
#[cfg(feature = "database")]
use crate::{
    api::types::channels::ChannelNegotiation,
    database::repositories::channels::continuation::{
        StartChannelRequest, SupersedeChannelReturnRequest,
    },
};

/// Acceptance-time target fences, before any domain attempt has begun.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg(feature = "database")]
pub(crate) struct ChannelSelection {
    pub request: StartChannelRequest,
    pub negotiation: ChannelNegotiation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg(feature = "database")]
pub(crate) struct NowReturn {
    pub request: SupersedeChannelReturnRequest,
    pub negotiation: ChannelNegotiation,
}
#[cfg(feature = "database")]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NextEpisodeSelection {
    pub source_episode: MediaID,
    pub source_key: ferrex_model::channels::CanonicalMediaKey,
    pub target: StartTarget,
    pub target_key: ferrex_model::channels::CanonicalMediaKey,
    pub policy_revision: i64,
    pub corpus_revision: i64,
}
use crate::domain::watch::{
    CancelUnobservedOrdinaryViewingReceipt,
    CancelUnobservedOrdinaryViewingRequest, OrdinaryStartDispatchEvidence,
    OrdinaryViewingTerminal,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OrdinaryStartCancellation {
    pub execution_id: Uuid,
    pub request: CancelUnobservedOrdinaryViewingRequest,
    pub receipt: Option<CancelUnobservedOrdinaryViewingReceipt>,
}

impl ConnectedOperation {
    #[cfg(feature = "database")]
    pub(crate) fn capture_next_episode(
        &mut self,
        selection: NextEpisodeSelection,
    ) -> Result<()> {
        require(
            self.request.action == Action::NextEpisode
                && self.receipt.execution == Execution::Pending
                && self.next_episode.is_none(),
        )?;
        self.next_episode = Some(selection);
        Ok(())
    }
    #[cfg(feature = "database")]
    pub(crate) fn next_episode(&self) -> Option<&NextEpisodeSelection> {
        self.next_episode.as_ref()
    }
    pub(crate) fn selected_target(&self) -> Option<StartTarget> {
        match &self.request.action {
            Action::PlaySelected {
                target,
                placement: Placement::Now,
            } => Some(target.clone()),
            #[cfg(feature = "database")]
            Action::NextEpisode => {
                self.next_episode.as_ref().map(|s| s.target.clone())
            }
            _ => None,
        }
    }
    fn admit_selected_runtime(
        &self,
        snapshot: &ReceiverSnapshot,
        service: &ReceiverCapabilities,
    ) -> Result<()> {
        if self.request.action == Action::NextEpisode {
            require(
                snapshot
                    .capabilities
                    .actions
                    .contains(&ActionKind::NextEpisode)
                    && service.actions.contains(&ActionKind::NextEpisode),
            )?;
        }
        let target = self
            .selected_target()
            .ok_or(ConnectedError::UnsupportedAction)?;
        admit_action(
            &Action::PlaySelected {
                target,
                placement: Placement::Now,
            },
            snapshot,
            service,
        )
    }

    #[cfg(feature = "database")]
    pub(crate) fn capture_now_return(
        &mut self,
        request: NowReturn,
    ) -> Result<()> {
        require(
            self.now_return.is_none()
                && self.receipt.execution == Execution::Pending,
        )?;
        self.now_return = Some(request);
        Ok(())
    }
    #[cfg(feature = "database")]
    pub(crate) fn now_return(&self) -> Option<&NowReturn> {
        self.now_return.as_ref()
    }
    #[cfg(feature = "database")]
    pub(crate) fn capture_channel_selection(
        &mut self,
        selection: ChannelSelection,
    ) -> Result<()> {
        require(
            self.channel_selection.is_none()
                && self.receipt.execution == Execution::Pending,
        )?;
        self.channel_selection = Some(selection);
        Ok(())
    }
    #[cfg(feature = "database")]
    pub(crate) fn channel_selection(&self) -> Option<&ChannelSelection> {
        self.channel_selection.as_ref()
    }
    pub(crate) fn channel_start_outcome(&self) -> Option<ChannelStartOutcome> {
        self.channel_start_outcome
    }

    pub(crate) fn channel_start_replay(
        &self,
        packet: &AuthorizeCommand,
    ) -> Result<bool> {
        match &self.channel_start {
            Some(saved) if saved == packet => Ok(true),
            Some(_) => Err(ConnectedError::ObservationMismatch),
            None => Ok(false),
        }
    }

    pub(crate) fn record_channel_start(
        &mut self,
        packet: AuthorizeCommand,
        outcome: ChannelStartOutcome,
    ) -> Result<()> {
        require(self.channel_start.is_none())?;
        if outcome != ChannelStartOutcome::Prepared {
            if self.receipt.execution != Execution::Pending {
                return Err(ConnectedError::NotPending);
            }
            self.advance(Execution::Observed)?;
            // This is a canonical domain result, not a native Started sample.
            self.receipt.reason = Some(
                match outcome {
                    ChannelStartOutcome::Waiting => "channel_waiting",
                    ChannelStartOutcome::Exhausted => "channel_exhausted",
                    ChannelStartOutcome::NeedsAttention => {
                        "channel_needs_attention"
                    }
                    ChannelStartOutcome::Prepared => unreachable!(),
                }
                .into(),
            );
        }
        self.channel_start = Some(packet);
        self.channel_start_outcome = Some(outcome);
        Ok(())
    }

    pub(crate) fn start_cancellation(
        &self,
    ) -> Option<&OrdinaryStartCancellation> {
        self.start_cancellation.as_ref()
    }

    pub(crate) fn capture_start_cancellation(
        &mut self,
        execution_id: Uuid,
        request: CancelUnobservedOrdinaryViewingRequest,
    ) -> Result<()> {
        if self.receipt.execution_id != Some(execution_id)
            || !(self.receipt.execution == Execution::FailedBeforeEffect
                || self
                    .replacement_target_before_effect
                    .as_ref()
                    .is_some_and(|f| f.execution_id == execution_id))
            || request.dispatch_evidence
                != OrdinaryStartDispatchEvidence::NoDispatchProven
        {
            return Err(ConnectedError::ObservationMismatch);
        }
        let Some(PreparedPlayback::Ordinary {
            binding,
            initial_viewing_revision,
            ..
        }) = &self.prepared_start
        else {
            return Err(ConnectedError::UnsupportedContext);
        };
        require(
            binding == &request.binding
                && *initial_viewing_revision
                    == request.initial_viewing_revision
                && request.device_id == binding.device_id,
        )?;
        if let Some(old) = &self.start_cancellation {
            return if old.execution_id == execution_id && old.request == request
            {
                Ok(())
            } else {
                Err(ConnectedError::CommandIdReused)
            };
        }
        self.advance(self.receipt.execution)?;
        self.start_cancellation = Some(OrdinaryStartCancellation {
            execution_id,
            request,
            receipt: None,
        });
        Ok(())
    }

    pub(crate) fn complete_start_cancellation(
        &mut self,
        receipt: CancelUnobservedOrdinaryViewingReceipt,
    ) -> Result<()> {
        let saved = self
            .start_cancellation
            .as_ref()
            .ok_or(ConnectedError::ObservationMismatch)?;
        let request = &saved.request;
        require(
            receipt.command_id == request.command_id
                && receipt.start_command_id == request.start_command_id
                && receipt.viewing_id == request.binding.viewing_id
                && receipt.device_id == request.device_id
                && receipt.delivery_id == request.binding.delivery_id
                && receipt.server_generation
                    == request.binding.server_generation
                && receipt.delivery_revision == request.binding.revision
                && receipt.closed_viewing_revision
                    > request.initial_viewing_revision,
        )?;
        if let Some(old) = &saved.receipt {
            return if old == &receipt {
                Ok(())
            } else {
                Err(ConnectedError::ObservationMismatch)
            };
        }
        self.advance(self.receipt.execution)?;
        self.start_cancellation
            .as_mut()
            .ok_or(ConnectedError::ObservationMismatch)?
            .receipt = Some(receipt);
        Ok(())
    }

    pub(crate) fn replacement_replay(
        &self,
        request: &AuthorizeOrdinaryReplacement,
    ) -> Result<Option<&CommandReceipt>> {
        match &self.replacement {
            Some(old) if old == request => Ok(Some(&self.receipt)),
            Some(_) => Err(ConnectedError::CommandIdReused),
            None => Ok(None),
        }
    }

    pub(crate) fn authorize_selected_quiesce(
        &mut self,
        execution_id: Uuid,
        snapshot: &ReceiverSnapshot,
        service: &ReceiverCapabilities,
        now: DateTime<Utc>,
        authority_expires_at: DateTime<Utc>,
    ) -> Result<ExecutionPermit> {
        if self.receipt.execution_id.is_some() {
            return Err(ConnectedError::AlreadyAuthorized);
        }
        if self.receipt.execution != Execution::Pending {
            return Err(ConnectedError::NotPending);
        }
        if !matches!(
            self.request.action,
            Action::NextEpisode
                | Action::NextItem
                | Action::NextTurn
                | Action::PlaySelected {
                    placement: Placement::Now,
                    ..
                }
        ) {
            return Err(ConnectedError::UnsupportedAction);
        }
        if !compatible_expected(&self.request.expected, snapshot)
            || !matches!(
                snapshot.context,
                Some(
                    PlaybackContext::Ordinary { .. }
                        | PlaybackContext::FiniteChannel { .. }
                        | PlaybackContext::PersonalChannel { .. }
                )
            )
            || !matches!(
                snapshot.state,
                RuntimeState::Playing | RuntimeState::Paused
            )
        {
            return Err(ConnectedError::ContextChanged);
        }
        admit_action(&self.request.action, snapshot, service)?;
        require(!execution_id.is_nil())?;
        let deadline = (now + Duration::seconds(EXECUTION_SECONDS))
            .min(self.request.expires_at)
            .min(authority_expires_at);
        if deadline <= now {
            return Err(ConnectedError::Expired);
        }
        self.advance(Execution::Authorized)?;
        self.receipt.execution_id = Some(execution_id);
        self.authorization_snapshot = Some(snapshot.clone());
        self.execution_deadline = Some(deadline);
        Ok(ExecutionPermit {
            execution_id,
            operation_id: self.request.operation_id,
            expires_at: deadline,
            expected: snapshot.expected(),
            action: self.request.action.clone(),
            prepared: None,
        })
    }

    pub(crate) fn validate_ordinary_source_closed(
        &self,
        request: &AuthorizeOrdinaryReplacement,
        now: DateTime<Utc>,
    ) -> Result<()> {
        if self.prepared_start.is_some()
            || self.replacement.is_some()
            || !matches!(
                self.receipt.execution,
                Execution::Authorized | Execution::Unknown
            )
            || self.receipt.execution_id != Some(request.source_execution_id)
        {
            return Err(ConnectedError::NotPending);
        }
        let baseline = self
            .authorization_snapshot
            .as_ref()
            .ok_or(ConnectedError::ObservationMismatch)?;
        let Some(PlaybackContext::Ordinary { binding }) = &baseline.context
        else {
            return Err(ConnectedError::UnsupportedContext);
        };
        require(matches!(
            self.request.action,
            Action::NextEpisode
                | Action::PlaySelected {
                    placement: Placement::Now,
                    ..
                }
        ))?;
        let stamp = request
            .request_id
            .get_timestamp()
            .filter(|_| request.request_id.get_version_num() == 7)
            .and_then(|t| {
                let (seconds, nanos) = t.to_unix();
                DateTime::from_timestamp(i64::try_from(seconds).ok()?, nanos)
            })
            .ok_or(ConnectedError::Invalid)?;
        require(
            request.version == VERSION
                && (stamp - request.issued_at)
                    .num_milliseconds()
                    .unsigned_abs()
                    <= 1000
                && request.issued_at <= now + Duration::seconds(5)
                && request.issued_at
                    >= now - Duration::seconds(COMMAND_SECONDS)
                && request.closed_executor.witness_id.get_version_num() == 7
                && !request.closed_executor.executor_instance_id.is_nil()
                && number(request.closed_executor.dispatch_barrier)
                && request.closed_executor.dispatch_barrier
                    == request.closed_executor.drained_through,
        )?;
        if now >= self.request.expires_at {
            return Err(ConnectedError::Expired);
        }
        let source = &request.source_snapshot;
        source.admit_after(baseline)?;
        require(
            source.fence == baseline.fence
                && matches!(
                    source.state,
                    RuntimeState::Paused | RuntimeState::Ended
                ),
        )?;
        let IdentifiedObservation::Ordinary { request: stopped } =
            &request.stopped
        else {
            return Err(ConnectedError::UnsupportedContext);
        };
        require(
            &stopped.binding == binding
                && stopped.local_engine_generation > 0
                && number(stopped.local_engine_generation)
                && stopped.event_sequence > 0
                && number(stopped.event_sequence)
                && stopped.terminal == OrdinaryViewingTerminal::Stop
                && source.position.as_ref().is_some_and(|p| {
                    p.position_ms == stopped.position_ms
                        && p.duration_ms == stopped.duration_ms
                }),
        )?;
        let runtime = &request.runtime;
        runtime.admit_after(source)?;
        require(
            runtime.context.is_none()
                && runtime.state == RuntimeState::Idle
                && runtime.fence.control_epoch == source.fence.control_epoch
                && runtime.fence.local_generation
                    > source.fence.local_generation
                && runtime.sequence > source.sequence
                && runtime
                    .capabilities
                    .contexts
                    .contains(&ContextKind::Ordinary),
        )?;
        Ok(())
    }

    pub(crate) fn authorize_ordinary_replacement_load(
        &mut self,
        execution_id: Uuid,
        request: AuthorizeOrdinaryReplacement,
        prepared: PreparedPlayback,
        service: &ReceiverCapabilities,
        now: DateTime<Utc>,
        authority_expires_at: DateTime<Utc>,
    ) -> Result<ExecutionPermit> {
        self.validate_ordinary_source_closed(&request, now)?;
        let matches = match (self.selected_target(), &prepared) {
            (
                Some(StartTarget::OrdinaryMedia { media_id, .. }),
                PreparedPlayback::Ordinary { binding, .. },
            ) => media_id == binding.media_id,
            (
                Some(StartTarget::FiniteChannel { channel_id }),
                PreparedPlayback::FiniteChannel { ticket, .. },
            ) => channel_id == ticket.channel_id,
            (
                Some(StartTarget::PersonalChannel { channel_id }),
                PreparedPlayback::PersonalChannel { ticket, .. },
            ) => channel_id == ticket.ticket.channel_id,
            _ => false,
        };
        let (initial_viewing_revision, resume_position_ms) = match &prepared {
            PreparedPlayback::Ordinary {
                initial_viewing_revision,
                resume_position_ms,
                ..
            }
            | PreparedPlayback::FiniteChannel {
                initial_viewing_revision,
                resume_position_ms,
                ..
            }
            | PreparedPlayback::PersonalChannel {
                initial_viewing_revision,
                resume_position_ms,
                ..
            } => (*initial_viewing_revision, *resume_position_ms),
        };
        let context = prepared.context();
        context.validate()?;
        require(
            matches
                && initial_viewing_revision > 0
                && number(initial_viewing_revision)
                && number(resume_position_ms)
                && !execution_id.is_nil()
                && execution_id != request.source_execution_id
                && request
                    .runtime
                    .capabilities
                    .contexts
                    .contains(&context.kind()),
        )?;
        self.admit_selected_runtime(&request.runtime, service)?;
        let deadline = (now + Duration::seconds(EXECUTION_SECONDS))
            .min(self.request.expires_at)
            .min(authority_expires_at);
        if deadline <= now {
            return Err(ConnectedError::Expired);
        }
        self.advance(Execution::Authorized)?;
        self.receipt.execution_id = Some(execution_id);
        self.receipt.reason =
            Some("replacement_source_closed_before_load".into());
        self.authorization_snapshot = Some(request.runtime.clone());
        self.execution_deadline = Some(deadline);
        self.prepared_start = Some(prepared.clone());
        let expected = request.runtime.expected();
        self.replacement = Some(request);
        Ok(ExecutionPermit {
            execution_id,
            operation_id: self.request.operation_id,
            expires_at: deadline,
            expected,
            action: self.request.action.clone(),
            prepared: Some(prepared),
        })
    }
    pub(crate) fn record_channel_replacement_outcome(
        &mut self,
        outcome: ChannelStartOutcome,
    ) -> Result<()> {
        require(
            self.replacement.is_some() && self.channel_start_outcome.is_none(),
        )?;
        self.channel_start_outcome = Some(outcome);
        Ok(())
    }
    #[cfg(feature = "database")]
    pub(crate) fn record_empty_channel_replacement(
        &mut self,
        packet: AuthorizeOrdinaryReplacement,
        outcome: ChannelStartOutcome,
        now: DateTime<Utc>,
    ) -> Result<()> {
        self.validate_ordinary_source_closed(&packet, now)?;
        require(
            outcome != ChannelStartOutcome::Prepared
                && self.channel_selection.is_some(),
        )?;
        self.advance(Execution::Observed)?;
        self.receipt.reason = Some(
            match outcome {
                ChannelStartOutcome::Waiting => {
                    "replacement_source_closed_channel_waiting"
                }
                ChannelStartOutcome::Exhausted => {
                    "replacement_source_closed_channel_exhausted"
                }
                ChannelStartOutcome::NeedsAttention => {
                    "replacement_source_closed_channel_needs_attention"
                }
                ChannelStartOutcome::Prepared => unreachable!(),
            }
            .into(),
        );
        self.replacement = Some(packet);
        self.channel_start_outcome = Some(outcome);
        Ok(())
    }
}
