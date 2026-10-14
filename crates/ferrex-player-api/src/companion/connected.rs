//! Immutable transport for the checked connected-playback-v1 DTO release.
use super::*;
use ferrex_core::api::types::companion::connected::*;
const ROOT: &str = "/api/v1/companion/connected";
impl CompanionSession {
    fn connected_write<T: DeserializeOwned>(
        &self,
        method: Method,
        path: String,
        request: &impl Serialize,
    ) -> Result<PreparedCompanion<T>> {
        let body = serde_json::to_vec(request).map_err(|_| {
            CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            )
        })?;
        self.prepare_with_limit(method, path, Some(body), 64 * 1024)
    }
    pub fn connected_capabilities(
        &self,
    ) -> Result<PreparedCompanion<ConnectedServiceCapabilities>> {
        self.read(format!("{ROOT}/capabilities"))
    }
    pub fn connected_enrollment(
        &self,
        incarnation: Uuid,
    ) -> Result<PreparedCompanion<ReceiverEnrollment>> {
        self.read(format!("{ROOT}/receivers/{incarnation}/enrollment"))
            .map(|p| {
                p.expect_id("/receiver/incarnation", incarnation).expect_id(
                    "/receiver/device_session_id",
                    self.identity().device_session_id,
                )
            })
    }
    /// Current Full authority reads original immutable facts. The old session
    /// UUID is only a locator, never a restored permit or grant.
    pub fn connected_recovery(
        &self,
        operation: Uuid,
        original_auth_session_id: Uuid,
    ) -> Result<PreparedCompanion<RetiredCommandFacts>> {
        if operation.is_nil()
            || original_auth_session_id.is_nil()
            || original_auth_session_id == self.identity().auth_session_id
        {
            return Err(CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            ));
        }
        self.read(format!("{ROOT}/commands/{operation}/recovery?original_auth_session_id={original_auth_session_id}"))
            .map(|p| p.expect_id("/original_auth_session_id", original_auth_session_id)
                .expect_id("/last_receipt/operation_id", operation))
    }
    pub fn connected_retire_receiver(
        &self,
        operation: Uuid,
        request: &RetireReceiverCommand,
    ) -> Result<PreparedCompanion<RetiredReceiverFacts>> {
        if operation.is_nil()
            || request.version != 1
            || request.original_auth_session_id.is_nil()
            || request.original_auth_session_id
                == self.identity().auth_session_id
        {
            return Err(CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            ));
        }
        self.connected_write(
            Method::POST,
            format!("{ROOT}/commands/{operation}/retire-receiver"),
            request,
        )
        .map(|p| {
            p.expect_id("/operation_id", operation)
                .expect_id("/receipt/operation_id", operation)
                .expect_id("/request_id", request.request_id)
                .expect_id("/witness_id", request.quiescence.witness_id)
        })
    }
    pub fn connected_publish(
        &self,
        incarnation: Uuid,
        request: &ReceiverSnapshot,
    ) -> Result<PreparedCompanion<ReceiverSnapshot>> {
        if request.fence.incarnation != incarnation {
            return Err(CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            ));
        }
        self.connected_write(
            Method::PUT,
            format!("{ROOT}/receivers/{incarnation}/state"),
            request,
        )
        .map(|p| p.expect_id("/fence/incarnation", incarnation))
    }
    pub fn connected_events(
        &self,
        incarnation: Uuid,
        after: u64,
    ) -> Result<PreparedCompanion<CommandEventPage>> {
        self.read(format!(
            "{ROOT}/receivers/{incarnation}/commands?after={after}"
        ))
    }
    /// Original receiver-owned queue read; it carries no selected phone grant.
    pub fn connected_receiver_queue(
        &self,
        incarnation: Uuid,
    ) -> Result<PreparedCompanion<QueueSnapshot>> {
        self.read(format!("{ROOT}/receivers/{incarnation}/queue"))
    }
    pub fn connected_queue_eof(
        &self,
        incarnation: Uuid,
        request: &SubmitQueueBoundary,
    ) -> Result<PreparedCompanion<QueueBoundaryReply>> {
        if incarnation.is_nil()
            || request.expected.fence.incarnation != incarnation
            || request.snapshot.fence.incarnation != incarnation
        {
            return Err(CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            ));
        }
        self.connected_write(
            Method::POST,
            format!("{ROOT}/receivers/{incarnation}/queue/eof"),
            request,
        )
        .map(|p| p.expect_id("/receipt/operation_id", request.operation_id))
    }
    pub fn connected_queue_boundary(
        &self,
        operation: Uuid,
    ) -> Result<PreparedCompanion<QueueBoundaryReceipt>> {
        self.read(format!("{ROOT}/queue-boundaries/{operation}"))
            .map(|p| p.expect_id("/operation_id", operation))
    }
    pub fn connected_prepare_queue_boundary(
        &self,
        operation: Uuid,
        request: &PrepareQueueBoundary,
    ) -> Result<PreparedCompanion<QueueBoundaryReply>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/queue-boundaries/{operation}/prepare"),
            request,
        )
        .map(|p| p.expect_id("/receipt/operation_id", operation))
    }
    pub fn connected_observed_queue_boundary(
        &self,
        operation: Uuid,
        request: &ObservedCommand,
    ) -> Result<PreparedCompanion<QueueBoundaryReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/queue-boundaries/{operation}/observed"),
            request,
        )
        .map(|p| {
            p.expect_id("/operation_id", operation)
                .expect_id("/execution_id", request.execution_id)
        })
    }
    pub fn connected_receipt(
        &self,
        operation: Uuid,
    ) -> Result<PreparedCompanion<CommandReceipt>> {
        self.read(format!("{ROOT}/commands/{operation}"))
            .map(|p| p.expect_id("/operation_id", operation))
    }
    pub fn connected_delivered(
        &self,
        operation: Uuid,
        request: &AcknowledgeDelivery,
    ) -> Result<PreparedCompanion<CommandReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/commands/{operation}/delivered"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", operation))
    }
    pub fn connected_authorize(
        &self,
        operation: Uuid,
        request: &AuthorizeCommand,
    ) -> Result<PreparedCompanion<ExecutionPermit>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/commands/{operation}/authorize"),
            request,
        )
        .map(|p| {
            p.expect_id("/operation_id", operation).expect_id(
                "/expected/fence/incarnation",
                request.snapshot.fence.incarnation,
            )
        })
    }
    pub fn connected_observed(
        &self,
        operation: Uuid,
        request: &ObservedCommand,
    ) -> Result<PreparedCompanion<CommandReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/commands/{operation}/observed"),
            request,
        )
        .map(|p| {
            p.expect_id("/operation_id", operation)
                .expect_id("/execution_id", request.execution_id)
        })
    }
    pub fn connected_failure(
        &self,
        operation: Uuid,
        request: &ReportFailure,
    ) -> Result<PreparedCompanion<CommandReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/commands/{operation}/failure"),
            request,
        )
        .map(|p| {
            p.expect_id("/operation_id", operation)
                .expect_id("/execution_id", request.execution_id)
        })
    }
    pub fn connected_local_events(
        &self,
        incarnation: Uuid,
        request: &LocalSupersession,
    ) -> Result<PreparedCompanion<i64>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/receivers/{incarnation}/local-events"),
            request,
        )
    }
}
