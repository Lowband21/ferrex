//! Exact retirement-v1 mapping. Only the live linear native/durable proof creates
//! a first request; historical reconciliation repeats its original factual bytes.
use super::super::journal::Record;
use super::*;
use std::sync::atomic::Ordering;
#[derive(Debug)]
pub struct PendingRetirement {
    operation: Uuid,
    scope: journal::Scope,
    current: CompanionSession,
    request: StoredRequest<RetireReceiverCommand>,
    prepared: PreparedCompanion<RetiredReceiverFacts>,
}
impl Driver {
    pub fn prepare_retirement(
        &self,
        proof: &RetiredExecutor,
        current: CompanionSession,
        operation: Uuid,
    ) -> Result<PendingRetirement, DriverError> {
        check_current_receiver(&self.durable.scope, &current)?;
        if !self.fence.revoked.load(Ordering::SeqCst)
            || proof.scope() != &self.durable.scope
        {
            return Err(DriverError::Fenced);
        }
        let record = self
            .durable
            .records
            .get(&operation)
            .ok_or(DriverError::Invalid)?;
        let executor = self
            .durable
            .original_executor(record)
            .ok_or(DriverError::RecoveryRequired)?;
        if record.retirement.is_some()
            || executor.instance_id != proof.executor_instance_id()
            || executor.closed_at != Some(proof.dispatch_barrier())
            || executor.dispatch_sequence != proof.dispatch_barrier()
            || executor.native_owner_id != proof.native_owner().instance_id()
            || executor.run_id != self.identity.run_id
            || (self.durable.executor.as_ref().is_some_and(|current| {
                current.instance_id == executor.instance_id
            }) && self.live_owner != Some(proof.native_owner()))
        {
            return Err(DriverError::RecoveryRequired);
        }
        let (execution_id, expected) = original_authorization(record)?;
        if expected.local_generation != proof.native_owner().generation().get()
            || Some(expected.incarnation) != proof.scope().incarnation
        {
            return Err(DriverError::Fenced);
        }
        let request = RetireReceiverCommand {
            version: 1,
            request_id: Uuid::now_v7(),
            issued_at: chrono::Utc::now(),
            original_auth_session_id: proof.scope().auth_session_id,
            execution_id,
            expected,
            quiescence: RetiredExecutorQuiescence {
                witness_id: proof.witness_id(),
                executor_instance_id: proof.executor_instance_id(),
                dispatch_barrier: proof.dispatch_barrier(),
                drained_through: proof.drained_through(),
            },
        };
        prepare(&self.durable.scope, current, operation, request)
    }
    pub async fn retire_receiver(
        &mut self,
        pending: PendingRetirement,
    ) -> Result<RetiredReceiverFacts, DriverError> {
        if pending.scope != self.durable.scope
            || !self.fence.revoked.load(Ordering::SeqCst)
        {
            return Err(DriverError::Fenced);
        }
        check_current_receiver(&pending.scope, &pending.current)?;
        verify_server(&pending.current, pending.scope.server_id).await?;
        self.write(Transition::RetirementPrepared {
            operation: pending.operation,
            request: pending.request,
        })
        .await?;
        self.write(Transition::RetirementDispatched(pending.operation))
            .await?;
        // Prepared publication/bytes cannot be exchanged for a new session or a
        // resampled player while disk/HTTP work is pending.
        let facts = pending
            .prepared
            .send()
            .await
            .map_err(DriverError::Transport)?;
        self.write(Transition::ReceiverRetired(facts.clone()))
            .await?;
        Ok(facts)
    }
    /// Explicit exact historical replay is factual/idempotent at this route.
    /// It creates no new request ID/witness/permit, even after the fresh window.
    pub async fn reconcile_retirement(
        &mut self,
        current: CompanionSession,
        operation: Uuid,
    ) -> Result<RetiredReceiverFacts, DriverError> {
        if !self.fence.revoked.load(Ordering::SeqCst) {
            return Err(DriverError::Fenced);
        }
        check_current_receiver(&self.durable.scope, &current)?;
        let saved = self
            .durable
            .records
            .get(&operation)
            .and_then(|record| record.retirement.as_ref())
            .ok_or(DriverError::Invalid)?;
        if !saved.dispatched {
            return Err(DriverError::RecoveryRequired);
        }
        let pending = prepare(
            &self.durable.scope,
            current,
            operation,
            saved.request.request.clone(),
        )?;
        if pending.request.bytes != saved.request.bytes {
            return Err(DriverError::Invalid);
        }
        verify_server(&pending.current, pending.scope.server_id).await?;
        let facts = pending
            .prepared
            .send()
            .await
            .map_err(DriverError::Transport)?;
        self.write(Transition::ReceiverRetired(facts.clone()))
            .await?;
        Ok(facts)
    }
}
fn prepare(
    scope: &journal::Scope,
    current: CompanionSession,
    operation: Uuid,
    request: RetireReceiverCommand,
) -> Result<PendingRetirement, DriverError> {
    let prepared = current
        .connected_retire_receiver(operation, &request)
        .map_err(DriverError::Transport)?;
    let bytes = prepared.body().ok_or(DriverError::Invalid)?.to_vec();
    Ok(PendingRetirement {
        operation,
        scope: scope.clone(),
        current,
        request: StoredRequest { request, bytes },
        prepared,
    })
}
fn original_authorization(
    record: &Record,
) -> Result<(Uuid, ReceiverFence), DriverError> {
    if record.replacement_target_known() {
        let expected = record
            .retirement_fence()
            .ok_or(DriverError::RecoveryRequired)?;
        let execution = record
            .retirement_execution()
            .filter(|id| !id.is_nil())
            .ok_or(DriverError::RecoveryRequired)?;
        return Ok((execution, expected));
    }
    let original = record
        .authorization
        .as_ref()
        .ok_or(DriverError::RecoveryRequired)?;
    let expected = original.request.snapshot.fence.clone();
    if let Some(permit) = record.permit.as_ref() {
        if permit.expected.fence != expected {
            return Err(DriverError::Invalid);
        }
        return Ok((permit.execution_id, expected));
    }
    // Lost authorize ACK may use the server's factual original execution ID;
    // its fence is still the exact durable original POST, never a new permit.
    let facts = record
        .retired_facts
        .as_ref()
        .ok_or(DriverError::RecoveryRequired)?;
    if facts.endpoint != RecoveredEndpoint::Receiver
        || !facts.authority_retired
        || !facts.requires_fresh_selection
    {
        return Err(DriverError::Invalid);
    }
    let execution = facts
        .last_receipt
        .execution_id
        .filter(|id| !id.is_nil())
        .ok_or(DriverError::RecoveryRequired)?;
    Ok((execution, expected))
}
pub(super) fn check_current_receiver(
    scope: &journal::Scope,
    current: &CompanionSession,
) -> Result<(), DriverError> {
    let identity = current.identity();
    if identity.origin != scope.origin
        || identity.account_id != scope.account_id
        || identity.device_session_id != scope.device_session_id
        || identity.auth_session_id == scope.auth_session_id
    {
        return Err(DriverError::Fenced);
    }
    current.check_current().map_err(DriverError::Transport)
}
pub(super) async fn verify_server(
    current: &CompanionSession,
    server_id: Uuid,
) -> Result<(), DriverError> {
    let native = current
        .native_capabilities()
        .map_err(DriverError::Transport)?
        .send()
        .await
        .map_err(DriverError::Transport)?;
    if native.schema_version != 1 || native.server_id != server_id {
        return Err(DriverError::Fenced);
    }
    current.check_current().map_err(DriverError::Transport)
}
#[cfg(test)]
mod tests;
