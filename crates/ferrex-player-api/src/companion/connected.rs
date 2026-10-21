//! Immutable transport for the checked connected-playback-v1 DTO release.
use super::*;
use ferrex_core::api::types::companion::connected::*;
const ROOT: &str = "/api/v1/companion/connected";
impl CompanionSession {
    pub fn connected_reconcile_previous_executor(
        &self,
        incarnation: Uuid,
        request: &ReconcileExecutorClosure,
    ) -> Result<PreparedCompanion<ExecutorClosureReconciliation>> {
        self.connected_write(
            Method::POST,
            format!(
                "{ROOT}/receivers/{incarnation}/reconcile-previous-executor"
            ),
            request,
        )
    }
    pub fn connected_separate_start(
        &self,
        request: &SubmitSeparatePlayback,
    ) -> Result<PreparedCompanion<CommandReceipt>> {
        if !request.acknowledge_previous_output_may_continue
            || request.blocker_operation_id.is_nil()
            || request.expected_blocker_sequence == 0
            || !matches!(
                request.command.action,
                Action::PlaySelected {
                    placement: Placement::Now,
                    ..
                }
            )
        {
            return Err(CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            ));
        }
        self.connected_write(
            Method::POST,
            format!("{ROOT}/separate-starts"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", request.command.operation_id))
    }
    /// Session support is negotiated over HTTP, independently of live transport.
    pub fn connected_playback_capabilities(
        &self,
    ) -> Result<PreparedCompanion<ConnectedServiceCapabilities>> {
        self.read(format!("{ROOT}/capabilities?reliable_transfer_version=2&playback_session_version=1&native_observation_version=1"))
    }
    pub fn connected_own_playback(
        &self,
        incarnation: Uuid,
    ) -> Result<PreparedCompanion<SessionPlaybackProjection>> {
        self.read(format!(
            "{ROOT}/receivers/{incarnation}/playback?playback_session_version=1"
        ))
        .map(|p| {
            p.expect_id("/output/incarnation", incarnation)
                .expect_id("/observation/fence/incarnation", incarnation)
        })
    }
    pub fn connected_grant_playback(
        &self,
        grant: Uuid,
    ) -> Result<PreparedCompanion<SessionPlaybackProjection>> {
        self.read(format!(
            "{ROOT}/grants/{grant}/playback?playback_session_version=1"
        ))
    }
    pub fn connected_own_authority(
        &self,
        incarnation: Uuid,
    ) -> Result<PreparedCompanion<ReceiverPlaybackAuthority>> {
        self.read(format!("{ROOT}/receivers/{incarnation}/authority"))
            .map(|p| p.expect_id("/incarnation", incarnation))
    }
    pub fn connected_stopped(
        &self,
        incarnation: Uuid,
        request: &StoppedReceiverPlayback,
    ) -> Result<PreparedCompanion<ReceiverPlaybackAuthority>> {
        if request.expected.incarnation != incarnation
            || request.snapshot.fence.incarnation != incarnation
        {
            return Err(CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            ));
        }
        self.connected_write(
            Method::POST,
            format!("{ROOT}/receivers/{incarnation}/stopped"),
            request,
        )
        .map(|p| p.expect_id("/incarnation", incarnation))
    }
    pub fn connected_reliable_capabilities(
        &self,
    ) -> Result<PreparedCompanion<ConnectedServiceCapabilities>> {
        self.read(format!("{ROOT}/capabilities?reliable_transfer_version=2"))
    }
    pub fn connected_transfer_preflight(
        &self,
        operation: Uuid,
    ) -> Result<PreparedCompanion<TransferPreflightDescriptor>> {
        self.read(format!("{ROOT}/transfers/{operation}/preflight"))
            .map(|p| p.expect_id("/operation_id", operation))
    }
    pub fn connected_register_executor(
        &self,
        incarnation: Uuid,
        request: &RegisterReceiverExecutor,
    ) -> Result<PreparedCompanion<RegisterReceiverExecutor>> {
        if incarnation.is_nil()
            || request.executor_instance_id.is_nil()
            || request.reliable_transfer_version != RELIABLE_TRANSFER_VERSION
        {
            return Err(CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            ));
        }
        self.connected_write(
            Method::POST,
            format!("{ROOT}/receivers/{incarnation}/executor"),
            request,
        )
        .map(|p| {
            p.expect_id("/request_id", request.request_id).expect_id(
                "/executor_instance_id",
                request.executor_instance_id,
            )
        })
    }
    pub fn connected_playback_session(
        &self,
        grant: Uuid,
    ) -> Result<PreparedCompanion<Option<PlaybackSession>>> {
        self.read(format!("{ROOT}/grants/{grant}/session"))
            .map(|p| p.optional())
    }
    pub fn connected_submit_move(
        &self,
        request: &SubmitReliableTransfer,
    ) -> Result<PreparedCompanion<TransferReceipt>> {
        self.connected_write(Method::POST, format!("{ROOT}/moves"), request)
            .map(|p| {
                p.expect_id("/operation_id", request.transfer.operation_id)
            })
    }
    pub fn connected_destination_ready(
        &self,
        operation: Uuid,
        request: &ReadyTransferDestination,
    ) -> Result<PreparedCompanion<TransferReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/transfers/{operation}/destination-ready"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", operation))
    }
    pub fn connected_close_previous_executor(
        &self,
        incarnation: Uuid,
        request: &ClosePreviousExecutor,
    ) -> Result<PreparedCompanion<ExecutorClosureFacts>> {
        if incarnation.is_nil()
            || request.previous_incarnation == incarnation
            || request.previous_incarnation != request.expected.incarnation
        {
            return Err(CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            ));
        }
        self.connected_write(
            Method::POST,
            format!("{ROOT}/receivers/{incarnation}/close-previous-executor"),
            request,
        )
    }
    pub fn connected_restore_transfer_source(
        &self,
        operation: Uuid,
        request: &RestoreTransferSource,
    ) -> Result<PreparedCompanion<TransferSourceReturnReply>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/transfers/{operation}/restore-source"),
            request,
        )
        .map(|p| p.expect_id("/receipt/operation_id", operation))
    }
    pub fn connected_transfer_source_returned(
        &self,
        operation: Uuid,
        request: &ObservedCommand,
    ) -> Result<PreparedCompanion<TransferReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/transfers/{operation}/source-returned"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", operation))
    }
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
        self.connected_recovery_facts(
            operation,
            &ReadRetiredCommandFacts {
                original_auth_session_id,
                channel_start_outcome_version: None,
            },
        )
    }
    pub fn connected_recovery_facts(
        &self,
        operation: Uuid,
        query: &ReadRetiredCommandFacts,
    ) -> Result<PreparedCompanion<RetiredCommandFacts>> {
        let original_auth_session_id = query.original_auth_session_id;
        if operation.is_nil()
            || original_auth_session_id.is_nil()
            || original_auth_session_id == self.identity().auth_session_id
            || query
                .channel_start_outcome_version
                .is_some_and(|version| version != 1)
        {
            return Err(CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            ));
        }
        let mut path = format!(
            "{ROOT}/commands/{operation}/recovery?original_auth_session_id={original_auth_session_id}"
        );
        if query.channel_start_outcome_version == Some(1) {
            path.push_str("&channel_start_outcome_version=1");
        }
        self.read(path).map(|p| {
            p.expect_id("/original_auth_session_id", original_auth_session_id)
                .expect_id("/last_receipt/operation_id", operation)
        })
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
            format!(
                "{ROOT}/receivers/{incarnation}/state{}",
                if request.native_observation_revision.is_some() {
                    "?native_observation_version=1"
                } else {
                    ""
                }
            ),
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
    /// Explicit selected-grant facts only. This read never carries an old queue
    /// or returns a Prepared playback directive.
    pub fn connected_queue_return_target(
        &self,
        grant: Uuid,
        query: &ReadQueueReturnTarget,
    ) -> Result<PreparedCompanion<Option<QueueReturnTargetFacts>>> {
        if grant.is_nil()
            || query.origin_operation_id.is_some_and(|id| id.is_nil())
        {
            return Err(CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            ));
        }
        let path = format!("{ROOT}/grants/{grant}/queue/return-target");
        self.read(match query.origin_operation_id {
            Some(id) => format!("{path}?origin_operation_id={id}"),
            None => path,
        })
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
    pub fn connected_failed_queue_boundary(
        &self,
        operation: Uuid,
        request: &ReportFailure,
    ) -> Result<PreparedCompanion<QueueBoundaryReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/queue-boundaries/{operation}/failed"),
            request,
        )
        .map(|p| {
            p.expect_id("/operation_id", operation)
                .expect_id("/execution_id", request.execution_id)
        })
    }
    pub fn connected_retired_queue_boundary(
        &self,
        operation: Uuid,
        original_auth: Uuid,
    ) -> Result<PreparedCompanion<RetiredQueueBoundaryFacts>> {
        if original_auth.is_nil() {
            return Err(CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            ));
        }
        self.read(format!("{ROOT}/queue-boundaries/{operation}/retired?original_auth_session_id={original_auth}"))
            .map(|p|p.expect_id("/original_auth_session_id",original_auth).expect_id("/last_receipt/operation_id",operation))
    }
    pub fn connected_retire_queue_boundary(
        &self,
        operation: Uuid,
        request: &RetireQueueBoundary,
    ) -> Result<PreparedCompanion<RetiredQueueBoundaryFacts>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/queue-boundaries/{operation}/retire"),
            request,
        )
        .map(|p| {
            p.expect_id(
                "/original_auth_session_id",
                request.original_auth_session_id,
            )
            .expect_id("/last_receipt/operation_id", operation)
            .expect_id("/retirement_request_id", request.request_id)
            .expect_id("/witness_id", request.quiescence.witness_id)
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
    pub fn connected_authorize_channel_start(
        &self,
        operation: Uuid,
        request: &AuthorizeCommand,
    ) -> Result<PreparedCompanion<ChannelStartReply>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/commands/{operation}/authorize-channel-start"),
            request,
        )
        .map(|p| p.expect_id("/receipt/operation_id", operation))
    }
    pub fn connected_authorize_ordinary_replacement(
        &self,
        operation: Uuid,
        request: &AuthorizeOrdinaryReplacement,
    ) -> Result<PreparedCompanion<OrdinaryReplacementReply>> {
        self.connected_write(
            Method::POST,
            format!(
                "{ROOT}/commands/{operation}/authorize-ordinary-replacement"
            ),
            request,
        )
        .map(|p| p.expect_id("/receipt/operation_id", operation))
    }
    pub fn connected_authorize_channel_replacement(
        &self,
        operation: Uuid,
        request: &AuthorizeOrdinaryReplacement,
    ) -> Result<PreparedCompanion<ChannelStartReply>> {
        self.connected_write(
            Method::POST,
            format!(
                "{ROOT}/commands/{operation}/authorize-channel-replacement"
            ),
            request,
        )
        .map(|p| p.expect_id("/receipt/operation_id", operation))
    }
    pub fn connected_authorize_channel_source_replacement(
        &self,
        operation: Uuid,
        request: &AuthorizeChannelSourceReplacement,
    ) -> Result<PreparedCompanion<ChannelStartReply>> {
        self.connected_write(Method::POST, format!("{ROOT}/commands/{operation}/authorize-channel-source-replacement"), request)
            .map(|p| p.expect_id("/receipt/operation_id", operation))
    }
    pub fn connected_authorize_channel_next(
        &self,
        operation: Uuid,
        request: &AuthorizeChannelNext,
    ) -> Result<PreparedCompanion<ChannelStartReply>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/commands/{operation}/authorize-channel-next"),
            request,
        )
        .map(|p| p.expect_id("/receipt/operation_id", operation))
    }
    pub fn connected_selected_facts(
        &self,
        operation: Uuid,
    ) -> Result<PreparedCompanion<ChannelStartReply>> {
        self.read(format!("{ROOT}/commands/{operation}/selected"))
            .map(|p| p.expect_id("/receipt/operation_id", operation))
    }
    pub fn connected_resume_queue(
        &self,
        request: &SubmitQueuePlaybackResume,
    ) -> Result<PreparedCompanion<CommandReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/queue-playback-resumes"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", request.command.operation_id))
    }
    pub fn connected_recover_playback(
        &self,
        request: &SubmitPlaybackRecovery,
    ) -> Result<PreparedCompanion<CommandReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/playback-recoveries"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", request.command.operation_id))
    }
    pub fn connected_recover_transfer(
        &self,
        request: &SubmitTransferRecovery,
    ) -> Result<PreparedCompanion<CommandReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/transfer-recoveries"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", request.command.operation_id))
    }
    pub fn connected_channel_start(
        &self,
        operation: Uuid,
    ) -> Result<PreparedCompanion<ChannelStartReply>> {
        self.read(format!("{ROOT}/commands/{operation}/channel-start"))
            .map(|p| p.expect_id("/receipt/operation_id", operation))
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

impl CompanionSession {
    pub fn connected_transfer_events(
        &self,
        incarnation: Uuid,
        after: u64,
    ) -> Result<PreparedCompanion<TransferEventPage>> {
        self.read(format!(
            "{ROOT}/receivers/{incarnation}/transfers?after={after}"
        ))
    }
    pub fn connected_transfer(
        &self,
        operation: Uuid,
    ) -> Result<PreparedCompanion<TransferReceipt>> {
        self.read(format!("{ROOT}/transfers/{operation}"))
            .map(|p| p.expect_id("/operation_id", operation))
    }
    pub fn connected_cancel_transfer(
        &self,
        operation: Uuid,
        request: &CancelCommand,
    ) -> Result<PreparedCompanion<TransferReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/transfers/{operation}/cancel"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", operation))
    }
    pub fn connected_transfer_delivered(
        &self,
        endpoint_operation: Uuid,
        request: &AcknowledgeDelivery,
    ) -> Result<PreparedCompanion<TransferReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/transfers/{endpoint_operation}/delivered"),
            request,
        )
    }
    pub fn connected_authorize_transfer_source(
        &self,
        operation: Uuid,
        request: &AuthorizeTransferSource,
    ) -> Result<PreparedCompanion<TransferReply>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/transfers/{operation}/authorize-source"),
            request,
        )
        .map(|p| p.expect_id("/receipt/operation_id", operation))
    }
    pub fn connected_transfer_source_quiesced(
        &self,
        operation: Uuid,
        request: &QuiescedTransferSource,
    ) -> Result<PreparedCompanion<TransferReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/transfers/{operation}/source-quiesced"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", operation))
    }
    pub fn connected_prepare_transfer_destination(
        &self,
        operation: Uuid,
        request: &PrepareTransferDestination,
    ) -> Result<PreparedCompanion<TransferReply>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/transfers/{operation}/prepare-destination"),
            request,
        )
        .map(|p| p.expect_id("/receipt/operation_id", operation))
    }
    pub fn connected_observed_transfer(
        &self,
        operation: Uuid,
        request: &ObservedCommand,
    ) -> Result<PreparedCompanion<TransferReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/transfers/{operation}/observed"),
            request,
        )
        .map(|p| {
            p.expect_id("/operation_id", operation)
                .expect_id("/destination_execution_id", request.execution_id)
        })
    }
    pub fn connected_transfer_source_failed(
        &self,
        operation: Uuid,
        request: &ReportFailure,
    ) -> Result<PreparedCompanion<TransferReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/transfers/{operation}/source-failed"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", operation))
    }
    pub fn connected_transfer_destination_failed(
        &self,
        operation: Uuid,
        request: &ReportFailure,
    ) -> Result<PreparedCompanion<TransferReceipt>> {
        self.connected_write(
            Method::POST,
            format!("{ROOT}/transfers/{operation}/destination-failed"),
            request,
        )
        .map(|p| p.expect_id("/operation_id", operation))
    }
    pub fn connected_retired_transfer(
        &self,
        operation: Uuid,
        original_auth_session_id: Uuid,
    ) -> Result<PreparedCompanion<RetiredTransferFacts>> {
        if original_auth_session_id.is_nil()
            || original_auth_session_id == self.identity().auth_session_id
        {
            return Err(CompanionError::new(
                Failure::InvalidRequest,
                Delivery::NotDispatched,
            ));
        }
        self.read(format!("{ROOT}/transfers/{operation}/recovery?original_auth_session_id={original_auth_session_id}"))
            .map(|p| p.expect_id("/original_auth_session_id", original_auth_session_id).expect_id("/receipt/operation_id", operation))
    }
    pub fn connected_retire_transfer(
        &self,
        operation: Uuid,
        request: &RetireTransferEndpoint,
    ) -> Result<PreparedCompanion<RetiredTransferFacts>> {
        if request.version != 1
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
            format!("{ROOT}/transfers/{operation}/retire"),
            request,
        )
        .map(|p| {
            p.expect_id(
                "/original_auth_session_id",
                request.original_auth_session_id,
            )
            .expect_id("/receipt/operation_id", operation)
        })
    }
}
