//! First-response-only selected start authority, distinct from delivery facts.
use super::super::projection::ProjectedEmptyRuntime;
use super::*;
use ferrex_player_playback::{
    companion_receiver::{
        AllocatedNativeRuntime, ConfirmedNativeChannelStart,
        ConfirmedNativeStart, NativeChannelStartReadback, NativeStartReadback,
        PendingNativeChannelStart, PendingNativeStart,
        ReceiverPlaybackContext as NativeContext,
    },
    contract::PlaybackSource,
};
#[derive(Debug)]
pub struct AuthorizedSelectedStart {
    pub(super) permit: ExecutionPermit,
    pub(super) allocation: AllocatedNativeRuntime,
    pub(super) context: PlaybackContext,
    pub(super) initial_viewing_revision: u64,
    pub(super) resume_position_ms: u64,
    pub(super) deadline: Instant,
    pub(super) run: Uuid,
    pub(super) epoch: u64,
}
#[derive(Debug)]
pub struct PendingSelectedStart {
    permit: ExecutionPermit,
    initial_viewing_revision: u64,
    native: SelectedNativePending,
    run: Uuid,
    epoch: u64,
}
#[derive(Debug)]
pub struct SelectedStartedReport {
    witness: SelectedNativeWitness,
    initial_viewing_revision: u64,
    report: PendingObservedReport,
}
#[derive(Debug)]
pub enum SelectedExecutionReadback {
    Pending(PendingSelectedStart),
    Started(SelectedStartedReport),
    Unknown { operation: Uuid },
}
#[derive(Debug)]
pub struct SelectedReportReturn {
    pub witness: SelectedNativeWitness,
    pub initial_viewing_revision: u64,
    pub result: Result<CommandReceipt, DriverError>,
}
#[derive(Debug)]
pub struct SelectedFailureReturn {
    pub allocation: AllocatedNativeRuntime,
    pub result: Result<CommandReceipt, DriverError>,
}
#[derive(Debug)]
pub enum SelectedPreparation {
    Load(AuthorizedSelectedStart),
    Facts {
        allocation: AllocatedNativeRuntime,
        reply: ChannelStartReply,
    },
}
#[derive(Debug)]
enum SelectedNativePending {
    Ordinary(PendingNativeStart),
    Channel(PendingNativeChannelStart),
}
#[derive(Debug)]
pub enum SelectedNativeWitness {
    Ordinary(ConfirmedNativeStart),
    Channel {
        native: ConfirmedNativeChannelStart,
        context: PlaybackContext,
    },
}
impl SelectedNativeWitness {
    pub fn owner(&self) -> NativeOwnerIdentity {
        match self {
            Self::Ordinary(witness) => witness.owner(),
            Self::Channel { native, .. } => native.owner(),
        }
    }
    pub fn context(&self) -> PlaybackContext {
        match self {
            Self::Ordinary(w) => PlaybackContext::Ordinary {
                binding: w.binding().clone(),
            },
            Self::Channel { context, .. } => context.clone(),
        }
    }
    pub fn correlation(&self) -> Uuid {
        match self {
            Self::Ordinary(w) => w.correlation(),
            Self::Channel { native, .. } => native.correlation(),
        }
    }
}
impl PendingSelectedStart {
    pub fn abandon(self, player: &mut PlayerDomainState) {
        match self.native {
            SelectedNativePending::Ordinary(p) => {
                player.abandon_companion_start(p)
            }
            SelectedNativePending::Channel(p) => {
                player.abandon_companion_channel_start(p)
            }
        }
    }
}
impl AuthorizedSelectedStart {
    pub fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }
    pub fn operation(&self) -> Uuid {
        self.permit.operation_id
    }
}
impl Driver {
    pub async fn read_connected_capabilities(
        &self,
    ) -> Result<ConnectedServiceCapabilities, DriverError> {
        self.current()?;
        self.session
            .connected_capabilities()
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)
    }
    pub fn is_idle_selection(&self, received: &ReceivedOperation) -> bool {
        received.run == self.identity.run_id
            && self.durable.records.get(&received.operation).is_some_and(
                |record| {
                    record.delivery.receipt.expected.context.is_none()
                        && matches!(
                            record.delivery.receipt.action,
                            Action::PlaySelected {
                                target: StartTarget::OrdinaryMedia { .. }
                                    | StartTarget::FiniteChannel { .. }
                                    | StartTarget::PersonalChannel { .. },
                                placement: Placement::Now
                            }
                        )
                },
            )
    }
    pub(crate) fn admits_pending_selection(
        &self,
        received: &ReceivedOperation,
    ) -> bool {
        self.current().is_ok()
            && self.active_transfer.is_none()
            && self.is_idle_selection(received)
            && self.durable.records.get(&received.operation).is_some_and(
                |record| {
                    record.authorization.is_none()
                        && !record.unknown
                        && record.permit.is_none()
                        && record
                            .delivery
                            .receipt
                            .expires_at
                            .signed_duration_since(self.clock_server)
                            .to_std()
                            .ok()
                            .and_then(|remaining| {
                                self.clock_started.checked_add(remaining)
                            })
                            .is_some_and(|deadline| Instant::now() < deadline)
                },
            )
    }
    pub async fn acknowledge_selection(
        &mut self,
        received: ReceivedOperation,
    ) -> Result<ReceivedOperation, DriverError> {
        if !self.is_idle_selection(&received) {
            return Err(DriverError::Invalid);
        }
        self.acknowledge(&received).await?;
        Ok(received)
    }
    pub async fn authorize_selected(
        &mut self,
        received: ReceivedOperation,
        allocation: AllocatedNativeRuntime,
        projected: ProjectedEmptyRuntime,
    ) -> Result<SelectedPreparation, DriverError> {
        self.current()?;
        let epoch = self.fence.local_gate();
        if self.active.is_some()
            || self.active_transfer.is_some()
            || self.has_unresolved_recovery()
            || !self.is_idle_selection(&received)
            || !self.acknowledged.contains(&received.operation)
        {
            return Err(DriverError::RecoveryRequired);
        }
        let record = self
            .durable
            .records
            .get(&received.operation)
            .ok_or(DriverError::Invalid)?;
        let original = &record.delivery.receipt.expected;
        let snapshot = projected.snapshot;
        if record.unknown
            || record.authorization.is_some()
            || record.permit.is_some()
            || allocation.owner() != projected.native.owner()
            || snapshot.fence.local_generation
                != allocation.owner().generation().get()
            || snapshot.fence.incarnation != original.fence.incarnation
            || snapshot.fence.control_epoch != original.fence.control_epoch
            || snapshot.fence.local_generation
                <= original.fence.local_generation
            || snapshot.sequence <= original.snapshot_sequence
            || snapshot.context.is_some()
            || snapshot.position.is_some()
            || snapshot.state != RuntimeState::Idle
        {
            return Err(DriverError::Fenced);
        }
        let action = record.delivery.receipt.action.clone();
        let selected_kind = match &action {
            Action::PlaySelected {
                target: StartTarget::OrdinaryMedia { .. },
                ..
            } => ContextKind::Ordinary,
            Action::PlaySelected {
                target: StartTarget::FiniteChannel { .. },
                ..
            } => ContextKind::FiniteChannel,
            Action::PlaySelected {
                target: StartTarget::PersonalChannel { .. },
                ..
            } => ContextKind::PersonalChannel,
            _ => return Err(DriverError::Invalid),
        };
        let capabilities = self
            .session
            .connected_capabilities()
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        if capabilities.version != 1
            || !capabilities.target_state
            || !capabilities.command_lifecycle
            || !capabilities.actions.contains(&ActionKind::PlaySelected)
            || !capabilities.contexts.contains(&selected_kind)
        {
            return Err(DriverError::Unavailable);
        }
        let request = AuthorizeCommand {
            payload_digest: record.delivery.payload_digest.clone(),
            snapshot: snapshot.clone(),
        };
        // Both routes persist their original exact body before their first POST.
        let (bytes, ordinary, channel) = if selected_kind
            == ContextKind::Ordinary
        {
            let p = self
                .session
                .connected_authorize(received.operation, &request)
                .map_err(DriverError::Transport)?;
            (
                p.body().ok_or(DriverError::Invalid)?.to_vec(),
                Some(p),
                None,
            )
        } else {
            let p = self
                .session
                .connected_authorize_channel_start(received.operation, &request)
                .map_err(DriverError::Transport)?;
            (
                p.body().ok_or(DriverError::Invalid)?.to_vec(),
                None,
                Some(p),
            )
        };
        let stored = StoredRequest { request, bytes };
        self.bind_executor(allocation.owner()).await?;
        self.current()?;
        self.fence.check(received.run, epoch)?;
        self.active = Some(received.operation);
        self.write(Transition::Authorization {
            operation: received.operation,
            request: stored,
        })
        .await?;
        self.current()?;
        self.fence.check(received.run, epoch)?;
        let response: Result<ExecutionPermit, DriverError> = if let Some(p) =
            ordinary
        {
            p.send().await.map_err(DriverError::Transport)
        } else {
            match channel.unwrap().send().await {
                Ok(ChannelStartReply::Prepare { receipt, permit }) => {
                    if receipt.execution != Execution::Authorized
                        || receipt.execution_id != Some(permit.execution_id)
                        || receipt.observed.is_some()
                    {
                        self.write(Transition::Unknown(received.operation))
                            .await?;
                        return Err(DriverError::Invalid);
                    }
                    self.write(Transition::Receipt(receipt)).await?;
                    Ok(permit)
                }
                Ok(reply @ ChannelStartReply::Facts { .. }) => {
                    self.write(Transition::ChannelFacts(reply.clone())).await?;
                    // A no-load outcome retires the operation, never the allocation.
                    let ChannelStartReply::Facts {
                        ref receipt,
                        outcome,
                        ..
                    } = reply
                    else {
                        unreachable!()
                    };
                    if receipt.execution == Execution::Observed
                        && receipt.execution_id.is_none()
                        && receipt.observed.is_none()
                        && matches!(
                            outcome,
                            Some(
                                ChannelStartOutcome::Waiting
                                    | ChannelStartOutcome::Exhausted
                                    | ChannelStartOutcome::NeedsAttention
                            )
                        )
                    {
                        self.active = None;
                    }
                    self.current()?;
                    self.fence.check(received.run, epoch)?;
                    return Ok(SelectedPreparation::Facts {
                        allocation,
                        reply,
                    });
                }
                Err(e) => Err(DriverError::Transport(e)),
            }
        };
        let permit = match response {
            Ok(p) => p,
            Err(e) => {
                self.write(Transition::Unknown(received.operation)).await?;
                return Err(e);
            }
        };
        if permit.operation_id != received.operation
            || permit.execution_id.is_nil()
            || permit.action != action
            || permit.expected != snapshot.expected()
        {
            self.write(Transition::Unknown(received.operation)).await?;
            return Err(DriverError::Invalid);
        }
        let prepared = permit.prepared.as_ref().and_then(|p| {
            admit_prepared_selection(p, &action, self.identity.client_device_id)
                .ok()
        });
        let Some((context, initial_viewing_revision, resume_position_ms)) =
            prepared
        else {
            self.write(Transition::Unknown(received.operation)).await?;
            return Err(DriverError::Invalid);
        };
        let remaining = permit
            .expires_at
            .signed_duration_since(self.clock_server)
            .to_std()
            .map_err(|_| DriverError::Expired)?;
        let deadline = self
            .clock_started
            .checked_add(remaining)
            .ok_or(DriverError::Expired)?
            .min(Instant::now() + Duration::from_secs(15));
        self.write(Transition::Permit(permit.clone())).await?;
        self.current()?;
        self.fence.check(received.run, epoch)?;
        if Instant::now() >= deadline {
            return Err(DriverError::Expired);
        }
        self.write(Transition::Dispatch {
            operation: received.operation,
            execution: permit.execution_id,
        })
        .await?;
        self.current()?;
        self.fence.check(received.run, epoch)?;
        Ok(SelectedPreparation::Load(AuthorizedSelectedStart {
            permit,
            allocation,
            context,
            initial_viewing_revision,
            resume_position_ms,
            deadline,
            run: received.run,
            epoch,
        }))
    }
    pub async fn resolve_selected_source(
        &self,
        authorization: &AuthorizedSelectedStart,
        api: Arc<dyn ferrex_player_api::services::api::ApiService>,
    ) -> Result<PlaybackSource, DriverError> {
        self.resolve_prepared_source(
            authorization.context.media_id(),
            authorization.run,
            authorization.epoch,
            authorization.deadline,
            api,
        )
        .await
    }
    pub(super) async fn resolve_prepared_source(
        &self,
        media_id: ferrex_core::player_prelude::MediaID,
        run: Uuid,
        epoch: u64,
        deadline: Instant,
        api: Arc<dyn ferrex_player_api::services::api::ApiService>,
    ) -> Result<PlaybackSource, DriverError> {
        self.current()?;
        self.fence.check(run, epoch)?;
        let server_url = api.base_url().to_owned();
        if url::Url::parse(&server_url)
            .map_err(|_| DriverError::Fenced)?
            .origin()
            .ascii_serialization()
            != self.identity.credentials.origin
        {
            return Err(DriverError::Fenced);
        }
        let token = api.get_token().await.ok_or(DriverError::Fenced)?;
        if token.session_id != Some(self.identity.credentials.auth_session_id)
            || token.user_id != Some(self.identity.credentials.account_id)
            || token.device_session_id
                != Some(self.identity.credentials.device_session_id)
        {
            return Err(DriverError::Fenced);
        }
        // The command identifies a logical movie/episode. Stream tickets are
        // scoped to its media file, which can have a different UUID.
        let authority = api
            .fetch_content_access_snapshot()
            .await
            .map_err(|_| DriverError::Unavailable)?;
        if authority.account_id != self.identity.credentials.account_id
            || authority.server_id != self.identity.server_id
        {
            return Err(DriverError::Fenced);
        }
        let request =
            ferrex_player_api::media_references::ReferenceHydrationRequest {
                request_id: Uuid::new_v4(),
                authority,
                media_ids: vec![media_id],
            };
        let references = api
            .hydrate_media_references(request.clone())
            .await
            .map_err(|_| DriverError::Unavailable)?;
        request
            .validate_response(&references)
            .map_err(|_| DriverError::Fenced)?;
        let file = match references
            .items
            .into_iter()
            .next()
            .and_then(|item| item.media)
        {
            Some(ferrex_core::player_prelude::Media::Movie(movie)) => {
                movie.file
            }
            Some(ferrex_core::player_prelude::Media::Episode(episode)) => {
                episode.file
            }
            _ => return Err(DriverError::Unavailable),
        };
        self.current()?;
        self.fence.check(run, epoch)?;
        if Instant::now() >= deadline {
            return Err(DriverError::Expired);
        }
        let token = api.get_token().await.ok_or(DriverError::Fenced)?;
        if token.session_id != Some(self.identity.credentials.auth_session_id)
            || token.user_id != Some(self.identity.credentials.account_id)
            || token.device_session_id
                != Some(self.identity.credentials.device_session_id)
        {
            return Err(DriverError::Fenced);
        }
        let source =
            ferrex_player_playback::update::resolve_playback_stream_source(
                api.clone(),
                server_url,
                file.id,
            )
            .await
            .map_err(|_| DriverError::Unavailable)?;
        self.current()?;
        self.fence.check(run, epoch)?;
        if Instant::now() >= deadline {
            return Err(DriverError::Expired);
        }
        let token = api.get_token().await.ok_or(DriverError::Fenced)?;
        if token.session_id != Some(self.identity.credentials.auth_session_id)
            || token.user_id != Some(self.identity.credentials.account_id)
            || token.device_session_id
                != Some(self.identity.credentials.device_session_id)
        {
            return Err(DriverError::Fenced);
        }
        self.current()?;
        self.fence.check(run, epoch)?;
        Ok(source.with_title(file.filename))
    }
    pub fn dispatch_selected(
        &self,
        authorization: AuthorizedSelectedStart,
        source: PlaybackSource,
        player: &mut PlayerDomainState,
    ) -> Result<PendingSelectedStart, DriverError> {
        self.current()?;
        self.fence.check(authorization.run, authorization.epoch)?;
        if self.active != Some(authorization.permit.operation_id)
            || Instant::now() >= authorization.deadline
        {
            return Err(DriverError::Fenced);
        }
        let native = match authorization.context {
            PlaybackContext::Ordinary { binding } => {
                SelectedNativePending::Ordinary(
                    player
                        .submit_companion_ordinary_start(
                            authorization.allocation,
                            authorization.permit.execution_id,
                            binding,
                            source,
                            Duration::from_millis(
                                authorization.resume_position_ms,
                            ),
                            authorization.deadline,
                        )
                        .map_err(|_| DriverError::Unknown)?,
                )
            }
            context => SelectedNativePending::Channel(
                player
                    .submit_companion_channel_start(
                        authorization.allocation,
                        authorization.permit.execution_id,
                        native_channel_context(&context)?,
                        source,
                        Duration::from_millis(authorization.resume_position_ms),
                        authorization.deadline,
                    )
                    .map_err(|_| DriverError::Unknown)?,
            ),
        };
        Ok(PendingSelectedStart {
            permit: authorization.permit,
            initial_viewing_revision: authorization.initial_viewing_revision,
            native,
            run: authorization.run,
            epoch: authorization.epoch,
        })
    }
    pub fn observe_selected(
        &self,
        pending: PendingSelectedStart,
        player: &mut PlayerDomainState,
        projector: &mut SnapshotProjector,
    ) -> SelectedExecutionReadback {
        let operation = pending.permit.operation_id;
        if self.current().is_err()
            || self.fence.check(pending.run, pending.epoch).is_err()
        {
            pending.abandon(player);
            return SelectedExecutionReadback::Unknown { operation };
        }
        let (witness, snapshot) = match pending.native {
            SelectedNativePending::Ordinary(p) => {
                match player.read_companion_start(p) {
                    NativeStartReadback::Pending(p) => {
                        return SelectedExecutionReadback::Pending(
                            PendingSelectedStart {
                                native: SelectedNativePending::Ordinary(p),
                                ..pending
                            },
                        );
                    }
                    NativeStartReadback::Unknown => {
                        return SelectedExecutionReadback::Unknown {
                            operation,
                        };
                    }
                    NativeStartReadback::Started(w) => {
                        let snapshot = projector
                            .project_started(&w, &pending.permit.expected);
                        (SelectedNativeWitness::Ordinary(w), snapshot)
                    }
                }
            }
            SelectedNativePending::Channel(p) => match player
                .read_companion_channel_start(p)
            {
                NativeChannelStartReadback::Pending(p) => {
                    return SelectedExecutionReadback::Pending(
                        PendingSelectedStart {
                            native: SelectedNativePending::Channel(p),
                            ..pending
                        },
                    );
                }
                NativeChannelStartReadback::Unknown => {
                    return SelectedExecutionReadback::Unknown { operation };
                }
                NativeChannelStartReadback::Started(w) => {
                    let Some(prepared) = pending.permit.prepared.as_ref()
                    else {
                        return SelectedExecutionReadback::Unknown {
                            operation,
                        };
                    };
                    let context = prepared.context();
                    let snapshot = projector.project_channel_started(
                        &w,
                        context.clone(),
                        &pending.permit.expected,
                    );
                    (
                        SelectedNativeWitness::Channel { native: w, context },
                        snapshot,
                    )
                }
            },
        };
        let report = (|| {
            self.current()?;
            self.fence.check(pending.run, pending.epoch)?;
            let snapshot = snapshot?;
            if witness.correlation() != pending.permit.execution_id
                || pending
                    .permit
                    .prepared
                    .as_ref()
                    .map(PreparedPlayback::context)
                    != Some(witness.context())
            {
                return Err(DriverError::Invalid);
            }
            let request = ObservedCommand {
                execution_id: pending.permit.execution_id,
                progress: None,
                effect: ObservedEffect::Started {
                    context: witness.context(),
                    first_position: snapshot.position.clone(),
                },
                snapshot,
            };
            let prepared = self
                .session
                .connected_observed(operation, &request)
                .map_err(DriverError::Transport)?;
            Ok(PendingObservedReport {
                operation,
                run: pending.run,
                epoch: pending.epoch,
                request,
                prepared,
            })
        })();
        match report {
            Ok(report) => {
                SelectedExecutionReadback::Started(SelectedStartedReport {
                    witness,
                    initial_viewing_revision: pending.initial_viewing_revision,
                    report,
                })
            }
            Err(_) => SelectedExecutionReadback::Unknown { operation },
        }
    }
    pub async fn report_selected(
        &mut self,
        report: SelectedStartedReport,
    ) -> SelectedReportReturn {
        let SelectedStartedReport {
            witness,
            initial_viewing_revision,
            report,
        } = report;
        let operation = report.operation;
        let result=self.report(report).await.and_then(|receipt|{
            let original=&self.durable.records[&operation].delivery.receipt;
            if receipt.execution!=Execution::Observed || receipt.expected!=original.expected
                || receipt.execution_id!=Some(witness.correlation()) || !matches!(receipt.observed.as_ref(),Some(ObservedEffect::Started {context,..}) if *context==witness.context()) {
                return Err(DriverError::Invalid);
            }
            Ok(receipt)
        });
        SelectedReportReturn {
            witness,
            initial_viewing_revision,
            result,
        }
    }
    pub async fn retry_selected_report(
        &mut self,
        operation: Uuid,
        witness: &SelectedNativeWitness,
    ) -> Result<CommandReceipt, DriverError> {
        if self.live_owner != Some(witness.owner()) {
            return Err(DriverError::Fenced);
        }
        let stored = self
            .durable
            .records
            .get(&operation)
            .and_then(|r| r.observation.as_ref())
            .ok_or(DriverError::Invalid)?;
        if stored.request.execution_id != witness.correlation()
            || !matches!(&stored.request.effect, ObservedEffect::Started {context,..} if *context==witness.context())
        {
            return Err(DriverError::Fenced);
        }
        let receipt = self.reconcile_report(operation).await?;
        if receipt.execution != Execution::Observed
            || receipt.execution_id != Some(witness.correlation())
            || !matches!(&receipt.observed, Some(ObservedEffect::Started {context,..}) if *context==witness.context())
        {
            return Err(DriverError::Invalid);
        }
        Ok(receipt)
    }
    /// Dispatch consumes the fresh authorization. While it is still owned here,
    /// no native load was submitted, so resolution failure has positive evidence.
    pub async fn fail_selected_without_native(
        &mut self,
        authorization: AuthorizedSelectedStart,
    ) -> SelectedFailureReturn {
        let operation = authorization.permit.operation_id;
        let result = async {
            self.current()?;
            self.fence.check(authorization.run, authorization.epoch)?;
            let request = ReportFailure {
                execution_id: authorization.permit.execution_id,
                kind: FailureKind::BeforeEffect,
            };
            let prepared = self
                .session
                .connected_failure(operation, &request)
                .map_err(DriverError::Transport)?;
            self.write(Transition::Failure {
                operation,
                request: StoredRequest {
                    request,
                    bytes: prepared
                        .body()
                        .ok_or(DriverError::Invalid)?
                        .to_vec(),
                },
            })
            .await?;
            let receipt = match prepared.send().await {
                Ok(receipt) => receipt,
                Err(error) => {
                    self.write(Transition::Unknown(operation)).await?;
                    return Err(DriverError::Transport(error));
                }
            };
            self.write(Transition::Receipt(receipt.clone())).await?;
            let replacement =
                self.durable.records[&operation].replacement.is_some();
            if replacement
                || authorization.context.kind() != ContextKind::Ordinary
            {
                let facts = self
                    .session
                    .connected_selected_facts(operation)
                    .map_err(DriverError::Transport)?
                    .send()
                    .await
                    .map_err(DriverError::Transport)?;
                let ChannelStartReply::Facts {
                    target_failed_before_effect: Some(ref fact),
                    ..
                } = facts
                else {
                    return Err(DriverError::Unknown);
                };
                if fact.execution_id != authorization.permit.execution_id
                    || fact.expected != authorization.permit.expected.fence
                {
                    return Err(DriverError::Invalid);
                }
                self.write(Transition::ChannelFacts(facts)).await?;
            }
            if receipt.execution != Execution::FailedBeforeEffect
                && !((replacement
                    || authorization.context.kind() != ContextKind::Ordinary)
                    && receipt.execution == Execution::Unknown)
            {
                return Err(DriverError::Invalid);
            }
            if terminal(receipt.execution) {
                self.active = None;
            }
            Ok(receipt)
        }
        .await;
        SelectedFailureReturn {
            allocation: authorization.allocation,
            result,
        }
    }
}

pub(super) fn native_channel_context(
    context: &PlaybackContext,
) -> Result<NativeContext, DriverError> {
    match context {
        PlaybackContext::FiniteChannel { ticket, .. } => {
            Ok(NativeContext::FiniteChannel(ticket.clone().into()))
        }
        PlaybackContext::PersonalChannel { ticket, .. } => {
            Ok(NativeContext::PersonalChannel(ticket.clone()))
        }
        _ => Err(DriverError::Invalid),
    }
}
pub(super) fn admit_prepared_selection(
    prepared: &PreparedPlayback,
    action: &Action,
    device: Uuid,
) -> Result<(PlaybackContext, u64, u64), DriverError> {
    let Action::PlaySelected {
        target,
        placement: Placement::Now,
    } = action
    else {
        return Err(DriverError::Invalid);
    };
    let (context, initial, resume) = admit_prepared_context(prepared, device)?;
    let matches = match (&context, target) {
        (
            PlaybackContext::Ordinary { binding },
            StartTarget::OrdinaryMedia { media_id, .. },
        ) => binding.media_id == *media_id,
        (
            PlaybackContext::FiniteChannel { ticket, .. },
            StartTarget::FiniteChannel { channel_id },
        ) => ticket.channel_id == *channel_id,
        (
            PlaybackContext::PersonalChannel { ticket, .. },
            StartTarget::PersonalChannel { channel_id },
        ) => ticket.ticket.channel_id == *channel_id,
        _ => false,
    };
    if !matches {
        return Err(DriverError::Invalid);
    }
    Ok((context, initial, resume))
}
pub(super) fn admit_prepared_context(
    prepared: &PreparedPlayback,
    device: Uuid,
) -> Result<(PlaybackContext, u64, u64), DriverError> {
    let context = prepared.context();
    let (initial, resume) = match prepared {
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
    let valid=match &context {
        PlaybackContext::Ordinary {binding}=>binding.device_id==device && binding.version==1
            && !binding.viewing_id.is_nil() && !binding.delivery_id.is_nil() && binding.server_generation>0
            && binding.server_generation<=i64::MAX as u64 && binding.revision>0 && binding.revision<=i64::MAX as u64
            && initial>=binding.revision
            && binding.canonical_media_key.is_valid() && binding.progress_policy==ferrex_core::api::types::channels::ChannelProgressPolicy::Ordinary,
        PlaybackContext::FiniteChannel {ticket,mode_revision,session_revision}=>valid_channel_ticket(ticket,ticket.channel_id,*mode_revision,*session_revision,resume),
        PlaybackContext::PersonalChannel {ticket,mode_revision,session_revision}=>valid_channel_ticket(&ticket.ticket,ticket.ticket.channel_id,*mode_revision,*session_revision,resume)
            && ticket.viewing_binding.version==1 && !ticket.viewing_binding.turn_id.is_nil()
            && !ticket.viewing_binding.source_id.is_nil() && !ticket.viewing_binding.viewing_id.is_nil()
            && ticket.viewing_binding.canonical_media_key.is_valid(),
    };
    if !valid
        || initial > i64::MAX as u64
        || resume > i64::MAX as u64
        || !matches!(
            context.media_id(),
            ferrex_core::player_prelude::MediaID::Movie(_)
                | ferrex_core::player_prelude::MediaID::Episode(_)
        )
    {
        return Err(DriverError::Invalid);
    }
    Ok((context, initial, resume))
}
fn valid_channel_ticket(
    ticket: &ferrex_core::api::types::channels::ChannelPlaybackTicket,
    channel: Uuid,
    mode: u64,
    session: u64,
    resume: u64,
) -> bool {
    ticket.channel_id == channel
        && !channel.is_nil()
        && !ticket.directive_id.is_nil()
        && !ticket.session_id.is_nil()
        && !ticket.occurrence_id.is_nil()
        && ticket.server_generation > 0
        && ticket.server_generation <= i64::MAX as u64
        && ticket
            .lease_epoch
            .is_none_or(|epoch| epoch > 0 && epoch <= i64::MAX as u64)
        && mode > 0
        && mode <= i64::MAX as u64
        && session > 0
        && session <= i64::MAX as u64
        && ticket.resume_position_ms == resume
}

#[cfg(test)]
mod tests;
