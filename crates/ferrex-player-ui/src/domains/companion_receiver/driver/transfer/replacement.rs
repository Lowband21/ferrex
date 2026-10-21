//! Consume the exact accepted busy-destination consent. This can only pause and
//! close that captured playback; it grants no destination/source Play authority.
use super::*;

#[derive(Debug)]
pub struct TransferReplacementAuthorization {
    received: ReceivedTransfer,
    descriptor: TransferPreflightDescriptor,
    binding: NativeBinding,
    owner: NativeOwnerIdentity,
    run: Uuid,
    epoch: u64,
    deadline: Instant,
}
#[derive(Debug)]
pub struct PendingTransferReplacement {
    authorization: TransferReplacementAuthorization,
    native: PendingNativeControl,
}
impl PendingTransferReplacement {
    pub fn abandon(self, player: &mut PlayerDomainState) {
        player.abandon_companion_control(self.native);
    }
}
#[derive(Debug)]
pub struct PausedTransferReplacement {
    authorization: TransferReplacementAuthorization,
    projected: ProjectedSnapshot,
}
impl TransferCheckpoint for PausedTransferReplacement {
    fn operation(&self) -> Uuid {
        self.authorization.received.operation()
    }
    fn snapshot(&self) -> &ReceiverSnapshot {
        self.projected.snapshot()
    }
    fn native_binding(&self) -> &NativeBinding {
        &self.projected.native.binding
    }
    fn native_owner(&self) -> NativeOwnerIdentity {
        self.authorization.owner
    }
}
impl PausedTransferReplacement {
    pub fn into_received(self) -> ReceivedTransfer {
        self.authorization.received
    }
}
#[derive(Debug)]
pub enum TransferReplacementReadback {
    Pending(PendingTransferReplacement),
    Paused(PausedTransferReplacement),
    Unknown(Uuid),
}
impl Driver {
    pub async fn authorize_transfer_replacement(
        &mut self,
        received: ReceivedTransfer,
        projected: ProjectedSnapshot,
        owner: NativeOwnerIdentity,
    ) -> Result<TransferReplacementAuthorization, DriverError> {
        self.current()?;
        let run = self.identity.run_id;
        let epoch = self.fence.local_gate();
        let record = self
            .transfer_record(received.operation)
            .ok_or(DriverError::Invalid)?;
        if !self.reliable_enabled
            || self.active.is_some()
            || self
                .active_transfer
                .is_some_and(|id| id != received.operation)
            || self.has_unresolved_recovery()
            || received.run != run
            || record.role != TransferEndpointRole::Destination
            || !record.delivered
            || record.delivery.request.version != RELIABLE_TRANSFER_VERSION
            || record.replacement_preflight.is_some()
            || record.unknown
            || record
                .delivery
                .request
                .destination
                .expected
                .context
                .is_none()
            || !compatible(
                &record.delivery.request.destination.expected,
                &projected.snapshot,
            )
            || !projected.native.correlated_pause
            || projected.snapshot.position.is_none()
            || owner.generation() != projected.native.snapshot.generation
        {
            return Err(DriverError::Fenced);
        }
        self.bind_transfer_endpoint(&received, owner).await?;
        let descriptor = self
            .session
            .connected_transfer_preflight(received.operation)
            .map_err(DriverError::Transport)?
            .send()
            .await
            .map_err(DriverError::Transport)?;
        let deadline = self.transfer_deadline(descriptor.expires_at)?;
        if descriptor.operation_id != received.operation
            || descriptor.preparation_id.is_nil()
            || self
                .transfer_record(received.operation)
                .and_then(|r| {
                    r.delivery.request.source.expected.context.as_ref()
                })
                .is_none_or(|c| c.media_id() != descriptor.media_id)
        {
            return Err(DriverError::Invalid);
        }
        self.write(Transition::Transfer(T::ReplacementPreflight {
            operation: received.operation,
            descriptor: descriptor.clone(),
        }))
        .await?;
        self.current()?;
        self.fence.check(run, epoch)?;
        self.write(Transition::Transfer(T::ReplacementDispatch(
            received.operation,
        )))
        .await?;
        self.current()?;
        self.fence.check(run, epoch)?;
        self.active_transfer = Some(received.operation);
        Ok(TransferReplacementAuthorization {
            received,
            descriptor,
            binding: projected.native.binding,
            owner,
            run,
            epoch,
            deadline,
        })
    }
    pub fn dispatch_transfer_replacement(
        &self,
        authorization: TransferReplacementAuthorization,
        player: &mut PlayerDomainState,
        projector: &mut SnapshotProjector,
    ) -> Result<PendingTransferReplacement, DriverError> {
        self.current()?;
        self.fence.check(authorization.run, authorization.epoch)?;
        if Instant::now() >= authorization.deadline
            || player.native_owner_identity() != Some(authorization.owner)
        {
            return Err(DriverError::Fenced);
        }
        let native = player
            .submit_companion_control(
                authorization.binding.clone(),
                authorization.descriptor.preparation_id,
                NativeAction::Paused(true),
                authorization.deadline,
            )
            .map_err(|_| DriverError::Unknown)?;
        if let Err(error) = projector
            .expect_native_transfer(authorization.run, native.binding())
        {
            player.abandon_companion_control(native);
            return Err(error);
        }
        Ok(PendingTransferReplacement {
            authorization,
            native,
        })
    }
    pub fn observe_transfer_replacement(
        &self,
        pending: PendingTransferReplacement,
        player: &mut PlayerDomainState,
        projector: &mut SnapshotProjector,
    ) -> TransferReplacementReadback {
        let operation = pending.authorization.received.operation;
        if self.current().is_err()
            || self
                .fence
                .check(pending.authorization.run, pending.authorization.epoch)
                .is_err()
        {
            pending.abandon(player);
            return TransferReplacementReadback::Unknown(operation);
        }
        match player.read_companion_control(pending.native) {
            NativeControlReadback::Pending(native) => {
                TransferReplacementReadback::Pending(
                    PendingTransferReplacement { native, ..pending },
                )
            }
            NativeControlReadback::Confirmed(witness) => {
                let context = self.transfer_record(operation).and_then(|r| {
                    r.delivery.request.destination.expected.context.clone()
                });
                let projected =
                    context.ok_or(DriverError::Invalid).and_then(|context| {
                        projector.project_observation(&witness, context)
                    });
                match projected {
                    Ok(projected)
                        if witness.correlation
                            == pending
                                .authorization
                                .descriptor
                                .preparation_id
                            && witness.effect == NativeEffect::Paused(true)
                            && witness.observed_at
                                < pending.authorization.deadline
                            && projected.snapshot.position.is_some()
                            && projected.snapshot.state
                                == RuntimeState::Paused =>
                    {
                        TransferReplacementReadback::Paused(
                            PausedTransferReplacement {
                                authorization: pending.authorization,
                                projected,
                            },
                        )
                    }
                    _ => TransferReplacementReadback::Unknown(operation),
                }
            }
            NativeControlReadback::Unknown => {
                TransferReplacementReadback::Unknown(operation)
            }
        }
    }
}
