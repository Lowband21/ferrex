//! Actual source pause precedes any busy selected or canonical Next load.
use super::super::{
    journal::{ReplacementRequest, ReplacementTransition},
    projection::ProjectedEmptyRuntime,
};
use super::*;
use ferrex_player_playback::companion_receiver::AllocatedNativeRuntime;

pub(super) fn is_source_boundary(
    action: &Action,
    context: Option<&PlaybackContext>,
) -> bool {
    matches!(
        (action, context),
        (
            Action::PlaySelected {
                placement: Placement::Now,
                ..
            },
            Some(_)
        ) | (Action::NextEpisode, Some(PlaybackContext::Ordinary { .. }))
            | (
                Action::NextItem,
                Some(PlaybackContext::FiniteChannel { .. })
            )
            | (
                Action::NextTurn,
                Some(PlaybackContext::PersonalChannel { .. })
            )
    )
}
#[derive(Debug)]
pub struct PausedSource {
    pub(super) authorization: AuthorizedExecution,
    pub(super) projected: ProjectedSnapshot,
}
impl PausedSource {
    pub fn operation(&self) -> Uuid {
        self.authorization.permit.operation_id
    }
    pub fn action(&self) -> &Action {
        &self.authorization.permit.action
    }
    pub fn snapshot(&self) -> &ReceiverSnapshot {
        &self.projected.snapshot
    }
    pub fn native_binding(&self) -> &NativeBinding {
        &self.projected.native.binding
    }
    pub fn native_owner(&self) -> NativeOwnerIdentity {
        self.authorization.owner
    }
    pub fn target_kind(&self) -> ContextKind {
        match self.action() {
            Action::PlaySelected {
                target: StartTarget::OrdinaryMedia { .. },
                ..
            }
            | Action::NextEpisode => ContextKind::Ordinary,
            Action::PlaySelected {
                target: StartTarget::FiniteChannel { .. },
                ..
            }
            | Action::NextItem => ContextKind::FiniteChannel,
            Action::PlaySelected {
                target: StartTarget::PersonalChannel { .. },
                ..
            }
            | Action::NextTurn => ContextKind::PersonalChannel,
            _ => self
                .snapshot()
                .context
                .as_ref()
                .map_or(ContextKind::Ordinary, PlaybackContext::kind),
        }
    }
}
impl AuthorizedExecution {
    pub fn is_source_boundary(&self) -> bool {
        is_source_boundary(
            &self.permit.action,
            self.permit.expected.context.as_ref(),
        )
    }
}
impl Driver {
    pub async fn acknowledge_source_observation(
        &mut self,
        operation: Uuid,
        receipt: journal::NormalEofReceipt,
    ) -> Result<(), DriverError> {
        self.write(Transition::Replacement(
            ReplacementTransition::NormalAcknowledged { operation, receipt },
        ))
        .await
    }
    pub fn capture_paused_source(
        &self,
        authorization: AuthorizedExecution,
        witness: ConfirmedNativeControl,
        projector: &mut SnapshotProjector,
        context: PlaybackContext,
    ) -> Result<PausedSource, DriverError> {
        self.current()?;
        self.fence.check(authorization.run, authorization.epoch)?;
        if !authorization.is_source_boundary()
            || witness.correlation != authorization.permit.execution_id
            || witness.effect != NativeEffect::Paused(true)
            || witness.observed_at >= authorization.deadline
        {
            return Err(DriverError::Fenced);
        }
        let projected = projector.project_observation(&witness, context)?;
        validate_native_snapshot(
            &self.identity,
            &projected.native,
            &projected.snapshot,
        )?;
        if projected.snapshot.state != RuntimeState::Paused
            || projected.snapshot.position.is_none()
            || !advances_expected(
                &projected.snapshot,
                authorization.permit.expected.snapshot_sequence,
            )
            || !compatible(&authorization.permit.expected, &projected.snapshot)
        {
            return Err(DriverError::Invalid);
        }
        Ok(PausedSource {
            authorization,
            projected,
        })
    }
    pub fn admits_source_observation(
        &self,
        source: &PausedSource,
        observation: &IdentifiedObservation,
    ) -> bool {
        admit_source_observation(
            source,
            observation,
            self.identity.client_device_id,
        )
        .is_ok()
    }
    pub async fn authorize_replacement(
        &mut self,
        source: PausedSource,
        proof: &RetiredExecutor,
        observation: IdentifiedObservation,
        normal_request_bytes: Vec<u8>,
        allocation: AllocatedNativeRuntime,
        projected: ProjectedEmptyRuntime,
    ) -> Result<SelectedPreparation, DriverError> {
        self.current()?;
        let epoch = self.fence.local_gate();
        let run = self.identity.run_id;
        let operation = source.operation();
        admit_source_observation(
            &source,
            &observation,
            self.identity.client_device_id,
        )?;
        if self.active != Some(operation)
            || source.native_owner() != proof.native_owner()
            || allocation.owner() != projected.native.owner()
            || self.live_owner != Some(allocation.owner())
            || Instant::now() >= source.authorization.deadline
        {
            return Err(DriverError::Fenced);
        }
        let closed_executor = self
            .closed_boundary_packet(proof, &source.projected.snapshot.fence)?;
        let action = source.authorization.permit.action.clone();
        let source_execution_id = source.authorization.permit.execution_id;
        let source_snapshot = source.projected.snapshot.clone();
        let runtime = projected.snapshot;
        let issued_at = chrono::Utc::now();
        let request_id = Uuid::now_v7();
        let needs_queue = !matches!(
            source_snapshot.context,
            Some(PlaybackContext::Ordinary { .. })
        );
        let expected_queue_revision = if needs_queue {
            let queue = self
                .session
                .connected_receiver_queue(self.identity.incarnation)
                .map_err(DriverError::Transport)?
                .send()
                .await
                .map_err(DriverError::Transport)?;
            self.current()?;
            self.fence.check(run, epoch)?;
            if queue.version != 1 || queue.boundary_pending {
                return Err(DriverError::RecoveryRequired);
            }
            queue.revision
        } else {
            0
        };
        let next = matches!(action, Action::NextItem | Action::NextTurn);
        let (request, ordinary, channel) = if next {
            let r = AuthorizeChannelNext {
                version: 1,
                request_id,
                issued_at,
                source_execution_id,
                expected_queue_revision,
                source_snapshot,
                closed_executor,
                observation,
                runtime: runtime.clone(),
            };
            let p = self
                .session
                .connected_authorize_channel_next(operation, &r)
                .map_err(DriverError::Transport)?;
            (
                ReplacementRequest::Next(StoredRequest {
                    request: r,
                    bytes: p.body().ok_or(DriverError::Invalid)?.to_vec(),
                }),
                None,
                Some(p),
            )
        } else if needs_queue {
            let r = AuthorizeChannelSourceReplacement {
                version: 1,
                request_id,
                issued_at,
                source_execution_id,
                expected_queue_revision,
                source_snapshot,
                closed_executor,
                checkpoint: observation,
                runtime: runtime.clone(),
            };
            let p = self
                .session
                .connected_authorize_channel_source_replacement(operation, &r)
                .map_err(DriverError::Transport)?;
            (
                ReplacementRequest::Channel(StoredRequest {
                    request: r,
                    bytes: p.body().ok_or(DriverError::Invalid)?.to_vec(),
                }),
                None,
                Some(p),
            )
        } else {
            let r = AuthorizeOrdinaryReplacement {
                version: 1,
                request_id,
                issued_at,
                source_execution_id,
                source_snapshot,
                closed_executor,
                stopped: observation,
                runtime: runtime.clone(),
            };
            let channel_target = matches!(
                action,
                Action::PlaySelected {
                    target: StartTarget::FiniteChannel { .. }
                        | StartTarget::PersonalChannel { .. },
                    ..
                }
            );
            if channel_target {
                let p = self
                    .session
                    .connected_authorize_channel_replacement(operation, &r)
                    .map_err(DriverError::Transport)?;
                (
                    ReplacementRequest::Ordinary(StoredRequest {
                        request: r,
                        bytes: p.body().ok_or(DriverError::Invalid)?.to_vec(),
                    }),
                    None,
                    Some(p),
                )
            } else {
                let p = self
                    .session
                    .connected_authorize_ordinary_replacement(operation, &r)
                    .map_err(DriverError::Transport)?;
                (
                    ReplacementRequest::Ordinary(StoredRequest {
                        request: r,
                        bytes: p.body().ok_or(DriverError::Invalid)?.to_vec(),
                    }),
                    Some(p),
                    None,
                )
            }
        };
        self.write(Transition::Replacement(ReplacementTransition::Prepared {
            operation,
            request,
            normal_request_bytes,
        }))
        .await?;
        self.current()?;
        self.fence.check(run, epoch)?;
        let reply = if let Some(p) = ordinary {
            p.send().await.map(|r| match r {
                OrdinaryReplacementReply::Prepare { receipt, permit } => {
                    ChannelStartReply::Prepare { receipt, permit }
                }
                OrdinaryReplacementReply::Facts {
                    receipt,
                    target_failed_before_effect,
                } => ChannelStartReply::Facts {
                    receipt,
                    outcome: None,
                    target_failed_before_effect,
                },
            })
        } else {
            channel.ok_or(DriverError::Invalid)?.send().await
        };
        let reply = match reply {
            Ok(reply) => reply,
            Err(e) => {
                self.write(Transition::Unknown(operation)).await?;
                return Err(DriverError::Transport(e));
            }
        };
        let (receipt, permit) = match reply {
            ChannelStartReply::Prepare { receipt, permit } => (receipt, permit),
            facts @ ChannelStartReply::Facts { .. } => {
                self.write(Transition::ChannelFacts(facts.clone())).await?;
                if self.durable.records[&operation].channel_no_load_known() {
                    self.active = None;
                }
                self.current()?;
                self.fence.check(run, epoch)?;
                return Ok(SelectedPreparation::Facts {
                    allocation,
                    reply: facts,
                });
            }
        };
        if receipt.execution != Execution::Authorized
            || receipt.execution_id != Some(permit.execution_id)
            || permit.expected != runtime.expected()
            || permit.action != action
            || permit.operation_id != operation
        {
            self.write(Transition::Unknown(operation)).await?;
            return Err(DriverError::Invalid);
        }
        let prepared = permit.prepared.as_ref().ok_or(DriverError::Invalid)?;
        let (context, initial_viewing_revision, resume_position_ms) =
            admit_replacement_target(
                prepared,
                &action,
                source
                    .snapshot()
                    .context
                    .as_ref()
                    .ok_or(DriverError::Invalid)?,
                self.identity.client_device_id,
            )?;
        if !runtime.capabilities.contexts.contains(&context.kind()) {
            return Err(DriverError::Unavailable);
        }
        let deadline = self
            .clock_started
            .checked_add(
                permit
                    .expires_at
                    .signed_duration_since(self.clock_server)
                    .to_std()
                    .map_err(|_| DriverError::Expired)?,
            )
            .ok_or(DriverError::Expired)?
            .min(Instant::now() + Duration::from_secs(15));
        self.write(Transition::Replacement(ReplacementTransition::Permit(
            permit.clone(),
        )))
        .await?;
        self.write(Transition::Receipt(receipt)).await?;
        self.current()?;
        self.fence.check(run, epoch)?;
        if Instant::now() >= deadline {
            return Err(DriverError::Expired);
        }
        self.write(Transition::Replacement(ReplacementTransition::Dispatch {
            operation,
            execution: permit.execution_id,
        }))
        .await?;
        self.current()?;
        self.fence.check(run, epoch)?;
        Ok(SelectedPreparation::Load(AuthorizedSelectedStart {
            permit,
            allocation,
            context,
            initial_viewing_revision,
            resume_position_ms,
            deadline,
            run,
            epoch,
        }))
    }
}

fn admit_replacement_target(
    prepared: &PreparedPlayback,
    action: &Action,
    source: &PlaybackContext,
    device: Uuid,
) -> Result<(PlaybackContext, u64, u64), DriverError> {
    if matches!(action, Action::PlaySelected { .. }) {
        return super::selected_start::admit_prepared_selection(
            prepared, action, device,
        );
    }
    let result =
        super::selected_start::admit_prepared_context(prepared, device)?;
    let valid = match (action, source, &result.0) {
        (
            Action::NextEpisode,
            PlaybackContext::Ordinary { .. },
            PlaybackContext::Ordinary { binding },
        ) => matches!(
            binding.media_id,
            ferrex_core::player_prelude::MediaID::Episode(_)
        ),
        (
            Action::NextItem,
            PlaybackContext::FiniteChannel { ticket: old, .. },
            PlaybackContext::FiniteChannel { ticket: new, .. },
        ) => {
            old.channel_id == new.channel_id
                && old.directive_id != new.directive_id
        }
        (
            Action::NextTurn,
            PlaybackContext::PersonalChannel { ticket: old, .. },
            PlaybackContext::PersonalChannel { ticket: new, .. },
        ) => {
            old.ticket.channel_id == new.ticket.channel_id
                && old.ticket.directive_id != new.ticket.directive_id
        }
        _ => false,
    };
    if valid {
        Ok(result)
    } else {
        Err(DriverError::Invalid)
    }
}
fn admit_source_observation(
    source: &PausedSource,
    observation: &IdentifiedObservation,
    device: Uuid,
) -> Result<(), DriverError> {
    use ferrex_core::{
        api::types::channels::*, domain::watch::OrdinaryViewingTerminal,
    };
    let sample = source
        .snapshot()
        .position
        .as_ref()
        .ok_or(DriverError::Invalid)?;
    let matches_sample = |position, duration, generation, sequence| {
        position == sample.position_ms
            && duration == sample.duration_ms
            && generation > 0
            && sequence > 0
    };
    let valid = match (source.snapshot().context.as_ref(), observation) {
        (
            Some(PlaybackContext::Ordinary { binding }),
            IdentifiedObservation::Ordinary { request },
        ) => {
            request.binding == *binding
                && request.binding.device_id == device
                && request.terminal == OrdinaryViewingTerminal::Stop
                && request.expected_viewing_revision >= binding.revision
                && request.expected_viewing_revision <= i64::MAX as u64
                && source
                    .native_binding()
                    .ordinary_viewing_revision()
                    .is_some_and(|row| request.expected_viewing_revision >= row)
                && !request.command_id.is_nil()
                && matches_sample(
                    request.position_ms,
                    request.duration_ms,
                    request.local_engine_generation,
                    request.event_sequence,
                )
        }
        (
            Some(PlaybackContext::FiniteChannel {
                ticket,
                mode_revision,
                session_revision,
            }),
            IdentifiedObservation::FiniteChannel { request },
        ) => {
            request.device_id == device
                && !request.command_id.is_nil()
                && request.expected_mode_revision >= *mode_revision
                && request
                    .expected_session_revision
                    .is_some_and(|row| row >= *session_revision)
                && matches!(&request.command,ChannelCommand::Checkpoint {observation:o} if o.ticket==*ticket && matches_sample(o.position_ms,o.duration_ms,o.local_engine_generation,o.event_sequence))
        }
        (
            Some(PlaybackContext::PersonalChannel {
                ticket,
                mode_revision,
                session_revision,
            }),
            IdentifiedObservation::PersonalChannel { request },
        ) => {
            request.device_id == device
                && !request.command_id.is_nil()
                && request.expected_mode_revision >= *mode_revision
                && request
                    .expected_session_revision
                    .is_some_and(|row| row >= *session_revision)
                && match &request.command {
                    PersonalChannelCommand::Checkpoint { observation: o }
                        if !matches!(source.action(), Action::NextTurn) =>
                    {
                        o.ticket == *ticket
                            && matches_sample(
                                o.position_ms,
                                o.duration_ms,
                                o.local_engine_generation,
                                o.event_sequence,
                            )
                    }
                    PersonalChannelCommand::SkipTurn {
                        ticket: actual,
                        observation: Some(o),
                    } if matches!(source.action(), Action::NextTurn) => {
                        actual == ticket
                            && o.ticket == *ticket
                            && matches_sample(
                                o.position_ms,
                                o.duration_ms,
                                o.local_engine_generation,
                                o.event_sequence,
                            )
                    }
                    _ => false,
                }
        }
        _ => false,
    };
    if valid {
        Ok(())
    } else {
        Err(DriverError::Invalid)
    }
}
