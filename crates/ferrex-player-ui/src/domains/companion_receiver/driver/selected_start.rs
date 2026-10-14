//! First-response-only ordinary start authority, distinct from delivery facts.
use super::super::projection::ProjectedEmptyRuntime;
use super::*;
use ferrex_core::domain::watch::OrdinaryViewingBinding;
use ferrex_player_playback::{
    companion_receiver::{
        AllocatedNativeRuntime, ConfirmedNativeStart, NativeStartReadback,
        PendingNativeStart,
    },
    contract::PlaybackSource,
};
#[derive(Debug)]
pub struct AuthorizedSelectedStart {
    permit: ExecutionPermit,
    allocation: AllocatedNativeRuntime,
    binding: OrdinaryViewingBinding,
    initial_viewing_revision: u64,
    resume_position_ms: u64,
    deadline: Instant,
    run: Uuid,
    epoch: u64,
}
#[derive(Debug)]
pub struct PendingSelectedStart {
    permit: ExecutionPermit,
    initial_viewing_revision: u64,
    native: PendingNativeStart,
    run: Uuid,
    epoch: u64,
}
#[derive(Debug)]
pub struct SelectedStartedReport {
    witness: ConfirmedNativeStart,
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
    pub witness: ConfirmedNativeStart,
    pub initial_viewing_revision: u64,
    pub result: Result<CommandReceipt, DriverError>,
}
#[derive(Debug)]
pub struct SelectedFailureReturn {
    pub allocation: AllocatedNativeRuntime,
    pub result: Result<CommandReceipt, DriverError>,
}
impl PendingSelectedStart {
    pub fn into_native(self) -> PendingNativeStart {
        self.native
    }
}
impl AuthorizedSelectedStart {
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
    pub fn is_idle_ordinary_selection(
        &self,
        received: &ReceivedOperation,
    ) -> bool {
        received.run == self.identity.run_id
            && self.durable.records.get(&received.operation).is_some_and(
                |record| {
                    record.delivery.receipt.expected.context.is_none()
                        && matches!(
                            record.delivery.receipt.action,
                            Action::PlaySelected {
                                target: StartTarget::OrdinaryMedia { .. },
                                placement: Placement::Now
                            }
                        )
                },
            )
    }
    pub async fn acknowledge_selection(
        &mut self,
        received: ReceivedOperation,
    ) -> Result<ReceivedOperation, DriverError> {
        if !self.is_idle_ordinary_selection(&received) {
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
    ) -> Result<AuthorizedSelectedStart, DriverError> {
        self.current()?;
        let epoch = self.fence.local_gate();
        if self.active.is_some()
            || self.has_unresolved_recovery()
            || !self.is_idle_ordinary_selection(&received)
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
        let capabilities = self
            .session
            .connected_capabilities()
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        if capabilities.version != 1
            || !capabilities.command_lifecycle
            || !capabilities.actions.contains(&ActionKind::PlaySelected)
            || !capabilities.contexts.contains(&ContextKind::Ordinary)
        {
            return Err(DriverError::Unavailable);
        }
        let request = AuthorizeCommand {
            payload_digest: record.delivery.payload_digest.clone(),
            snapshot: snapshot.clone(),
        };
        let prepared = self
            .session
            .connected_authorize(received.operation, &request)
            .map_err(DriverError::Transport)?;
        let stored = StoredRequest {
            request,
            bytes: prepared.body().ok_or(DriverError::Invalid)?.to_vec(),
        };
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
        let permit = match prepared.send().await {
            Ok(permit) => permit,
            Err(error) => {
                self.write(Transition::Unknown(received.operation)).await?;
                return Err(DriverError::Transport(error));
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
        let Some(PreparedPlayback::Ordinary {
            binding,
            initial_viewing_revision,
            resume_position_ms,
        }) = permit.prepared.as_ref()
        else {
            self.write(Transition::Unknown(received.operation)).await?;
            return Err(DriverError::Invalid);
        };
        let Action::PlaySelected {
            target: StartTarget::OrdinaryMedia { media_id, .. },
            placement: Placement::Now,
        } = &action
        else {
            return Err(DriverError::Invalid);
        };
        if binding.media_id != *media_id
            || binding.device_id != self.identity.client_device_id
            || binding.version != 1
            || binding.viewing_id.is_nil()
            || binding.delivery_id.is_nil()
            || binding.server_generation == 0
            || binding.server_generation>i64::MAX as u64 || binding.revision>i64::MAX as u64
            || !binding.canonical_media_key.is_valid()
            || binding.progress_policy!=ferrex_core::api::types::channels::ChannelProgressPolicy::Ordinary
            || *initial_viewing_revision < binding.revision
            || *initial_viewing_revision > i64::MAX as u64
            || *resume_position_ms > i64::MAX as u64
        {
            self.write(Transition::Unknown(received.operation)).await?;
            return Err(DriverError::Invalid);
        }
        let binding = binding.clone();
        let initial_viewing_revision = *initial_viewing_revision;
        let resume_position_ms = *resume_position_ms;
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
        Ok(AuthorizedSelectedStart {
            permit,
            allocation,
            binding,
            initial_viewing_revision,
            resume_position_ms,
            deadline,
            run: received.run,
            epoch,
        })
    }
    pub async fn resolve_selected_source(
        &self,
        authorization: &AuthorizedSelectedStart,
        api: Arc<dyn ferrex_player_api::services::api::ApiService>,
    ) -> Result<PlaybackSource, DriverError> {
        self.current()?;
        self.fence.check(authorization.run, authorization.epoch)?;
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
        let source =
            ferrex_player_playback::update::resolve_playback_stream_source(
                api,
                server_url,
                authorization.binding.media_id.to_string(),
            )
            .await
            .map_err(|_| DriverError::Unavailable)?;
        self.current()?;
        self.fence.check(authorization.run, authorization.epoch)?;
        if Instant::now() >= authorization.deadline {
            return Err(DriverError::Expired);
        }
        Ok(source.with_title("Ferrex playback"))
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
        let native = player
            .submit_companion_ordinary_start(
                authorization.allocation,
                authorization.permit.execution_id,
                authorization.binding,
                source,
                Duration::from_millis(authorization.resume_position_ms),
                authorization.deadline,
            )
            .map_err(|_| DriverError::Unknown)?;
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
            player.abandon_companion_start(pending.native);
            return SelectedExecutionReadback::Unknown { operation };
        }
        match player.read_companion_start(pending.native) {
            NativeStartReadback::Pending(native) => {
                SelectedExecutionReadback::Pending(PendingSelectedStart {
                    native,
                    ..pending
                })
            }
            NativeStartReadback::Unknown => {
                SelectedExecutionReadback::Unknown { operation }
            }
            NativeStartReadback::Started(witness) => {
                let prepared = self
                    .current()
                    .and_then(|_| self.fence.check(pending.run, pending.epoch))
                    .and_then(|_| {
                        projector
                            .project_started(&witness, &pending.permit.expected)
                    })
                    .and_then(|snapshot| {
                        if witness.correlation() != pending.permit.execution_id
                            || witness.binding()
                                != match pending.permit.prepared.as_ref() {
                                    Some(PreparedPlayback::Ordinary {
                                        binding,
                                        ..
                                    }) => binding,
                                    _ => return Err(DriverError::Invalid),
                                }
                        {
                            return Err(DriverError::Invalid);
                        }
                        let request = ObservedCommand {
                            execution_id: pending.permit.execution_id,
                            progress: None,
                            effect: ObservedEffect::Started {
                                context: snapshot
                                    .context
                                    .clone()
                                    .ok_or(DriverError::Invalid)?,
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
                    });
                match prepared {
                    Ok(report) => SelectedExecutionReadback::Started(
                        SelectedStartedReport {
                            witness,
                            initial_viewing_revision: pending
                                .initial_viewing_revision,
                            report,
                        },
                    ),
                    Err(_) => SelectedExecutionReadback::Unknown { operation },
                }
            }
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
                || receipt.execution_id!=Some(witness.correlation()) || !matches!(receipt.observed.as_ref(),Some(ObservedEffect::Started {context:PlaybackContext::Ordinary {binding},..}) if binding==witness.binding()) {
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
            if receipt.execution != Execution::FailedBeforeEffect {
                return Err(DriverError::Invalid);
            }
            self.active = None;
            Ok(receipt)
        }
        .await;
        SelectedFailureReturn {
            allocation: authorization.allocation,
            result,
        }
    }
}
