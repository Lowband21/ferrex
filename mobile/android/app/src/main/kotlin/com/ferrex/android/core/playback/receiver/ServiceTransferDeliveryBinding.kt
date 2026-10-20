package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.diagnostics.DiagnosticLog
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.encodeToString

/** Invoked by the existing receiver loop. Owns no actor, player, HTTP client, journal or selection controller. */
internal class ServiceTransferDeliveryBinding(
    private val endpoint: ReceiverEndpointIdentity,
    private val client: ConnectedCompanionClient,
    private val supervisor: ReceiverAuthoritySupervisor,
    private val currentSession: () -> ServiceReceiverSession?,
    private val clock: CompanionServiceClock,
    private val nowMillis: () -> Long,
) {
    private val serial = Mutex()
    private class Live(val original: TransferDelivery, val role: TransferEndpointRole, val receiver: ReceiverKey) {
        var latest = original.receipt
        var acknowledged = false
        var started = false
        var session: ServiceReceiverSession? = null
        var captured: ReceiverAuthorizationSnapshot? = null
        var authorizationBody: String? = null
        var sourcePermit: TransferQuiescePermit? = null
        var destinationPermit: TransferDestinationPermit? = null
        var nativeRecord: ReceiverExecutionRecord? = null
        var sourceClosed: ReceiverTransferClosedSource? = null
        var sourceReleased = false
        var reportBody: String? = null
        var reportStarted = false
    }
    private val live = linkedMapOf<WireUuid, Live>()
    var lastFailure: CompanionHttpResult.Failure? = null
        private set
    var lastReceipt: TransferReceipt? = null
        private set
    init {
        val authority = client.authority
        require(authority.serverOrigin.trimEnd('/') == endpoint.serverOrigin.trimEnd('/') && authority.accountId == endpoint.accountId.value &&
            authority.serverAuthSessionId == endpoint.serverAuthSessionId.value && authority.controllerDeviceSessionId == endpoint.deviceSessionId.value &&
            authority.controllerClientDeviceId == endpoint.clientDeviceId.value)
    }
    private fun failure(code: String, delivery: CompanionDelivery = CompanionDelivery.Uncertain) =
        CompanionHttpResult.Failure(CompanionHttpFailure.Unavailable, delivery, code = code).also { lastFailure = it }
    private fun current() = client.isCurrent()
    private fun deadline(value: Live) = clock.deadline(value.original.request.expiresAt)

    // Temporary debug capture of admission decisions, never snapshots, bodies, permits or credentials.
    private enum class TraceStage { Delivery, Ack, Gate, Snapshot, Journal, SourceAuthorization }
    private enum class TraceReason { Received, Begin, Success, BindingChanged, SessionUnavailable, EndpointChanged,
        InvalidDelivery, Capacity, OriginalChanged, FactRejected, HttpFailure, Eligible, StateNotReady,
        AlreadyStarted, DeadlineElapsed, ExecutorChanged, PositionUnavailable, Sampled, SnapshotUnavailable,
        TransferUnavailable, Captured, NotForced, Facts, Permit, Cancelled, Exception }
    private enum class TraceDenial { None, DeliveryRequired, SelectionChanged, QueueChanged, ContextChanged,
        ObservationMismatch, OperationExpired, OperationNotPending, DomainPhaseSuperseded, ContinuationConsumed,
        InvalidRequest, InvalidDomainRequest, UnsupportedProtocol, UnsupportedAction, UnsupportedContext, Other }
    private val traceBudget = AtomicInteger(128)
    private fun trace(delivery: TransferDelivery, stage: TraceStage, reason: TraceReason,
        receipt: TransferReceipt = delivery.receipt, failure: CompanionHttpResult.Failure? = null) {
        if (!com.ferrex.android.BuildConfig.DEBUG || traceBudget.getAndDecrement() <= 0) return
        runCatching {
            val denial = when (failure?.code) {
                null -> TraceDenial.None
                "delivery_required" -> TraceDenial.DeliveryRequired
                "selection_changed" -> TraceDenial.SelectionChanged
                "queue_changed" -> TraceDenial.QueueChanged
                "context_changed" -> TraceDenial.ContextChanged
                "observation_mismatch" -> TraceDenial.ObservationMismatch
                "operation_expired" -> TraceDenial.OperationExpired
                "operation_not_pending" -> TraceDenial.OperationNotPending
                "domain_phase_superseded" -> TraceDenial.DomainPhaseSuperseded
                "continuation_consumed" -> TraceDenial.ContinuationConsumed
                "invalid_request" -> TraceDenial.InvalidRequest
                "invalid_domain_request" -> TraceDenial.InvalidDomainRequest
                "unsupported_protocol" -> TraceDenial.UnsupportedProtocol
                "unsupported_action" -> TraceDenial.UnsupportedAction
                "unsupported_context" -> TraceDenial.UnsupportedContext
                else -> TraceDenial.Other
            }
            val at = nowMillis()
            val remaining = runCatching { clock.deadline(delivery.request.expiresAt) - at }.getOrNull()
            val role = if (delivery.endpointOperationId == receipt.destinationOperationId) TransferEndpointRole.Destination else TransferEndpointRole.Source
            val message = "stage=$stage reason=$reason operation_id=${delivery.request.operationId.value} endpoint=$role " +
                "at_ms=$at remaining_ms=$remaining state=${receipt.state} sequence=${receipt.sequence} " +
                "http_reason=${failure?.reason} delivery=${failure?.delivery} status=${failure?.status?.takeIf { it in 100..599 }} denial=$denial"
            DiagnosticLog.info("ReceiverTransfer", message)
            android.util.Log.d("FerrexReceiverTransfer", message)
        }
    }

    /** First original endpoint event only may start native work. Repeated events/readback remain factual. */
    suspend fun onDelivery(delivery: TransferDelivery): TransferReceipt? {
        trace(delivery, TraceStage.Delivery, TraceReason.Received)
        return deliver(delivery)
    }
    private suspend fun deliver(delivery: TransferDelivery): TransferReceipt? = serial.withLock {
        trace(delivery, TraceStage.Gate, TraceReason.Begin)
        if (!current()) { trace(delivery, TraceStage.Gate, TraceReason.BindingChanged); failure("transfer_binding_changed", CompanionDelivery.NotDispatched); return@withLock null }
        val session = currentSession() ?: run { trace(delivery, TraceStage.Gate, TraceReason.SessionUnavailable); return@withLock null }
        if (session.scope.endpoint != endpoint) { trace(delivery, TraceStage.Gate, TraceReason.EndpointChanged); return@withLock null }
        val destination = delivery.endpointOperationId == delivery.receipt.destinationOperationId
        if (runCatching { delivery.validateFor(ReceiverFence(session.scope.incarnation, session.scope.controlEpoch, 1), destination) }.isFailure) {
            trace(delivery, TraceStage.Gate, TraceReason.InvalidDelivery)
            failure("transfer_delivery_identity_changed", CompanionDelivery.NotDispatched); return@withLock null
        }
        val role = if (destination) TransferEndpointRole.Destination else TransferEndpointRole.Source
        val value = live[delivery.endpointOperationId] ?: run {
            if (live.size >= 256) { trace(delivery, TraceStage.Gate, TraceReason.Capacity); failure("transfer_live_capacity", CompanionDelivery.NotDispatched); return@withLock null }
            Live(delivery, role, ReceiverKey(endpoint.deviceSessionId.value, session.scope.incarnation.value)).also { live[delivery.endpointOperationId] = it }
        }
        if (value.role != role || value.original.request != delivery.request || value.original.payloadDigest != delivery.payloadDigest) {
            trace(delivery, TraceStage.Gate, TraceReason.OriginalChanged)
            failure("transfer_original_delivery_changed", CompanionDelivery.NotDispatched); return@withLock null
        }
        if (!admit(value, delivery.receipt)) { trace(delivery, TraceStage.Gate, TraceReason.FactRejected); return@withLock null }
        if (!value.acknowledged) {
            trace(delivery, TraceStage.Ack, TraceReason.Begin, value.latest)
            when (val result = client.acknowledgeTransferDelivery(value.receiver, value.original)) {
                is CompanionHttpResult.Failure -> { trace(delivery, TraceStage.Ack, TraceReason.HttpFailure, value.latest, result); lastFailure = result; return@withLock null }
                is CompanionHttpResult.Success -> {
                    trace(delivery, TraceStage.Ack, TraceReason.Success, result.value)
                    if (!admit(value, result.value)) { trace(delivery, TraceStage.Gate, TraceReason.FactRejected, result.value); return@withLock null }
                }
            }
            value.acknowledged = true
        }
        if (!value.started && nowMillis() < deadline(value)) {
            when {
                value.role == TransferEndpointRole.Source && value.latest.state == TransferState.Accepted -> {
                    trace(delivery, TraceStage.Gate, TraceReason.Eligible, value.latest)
                    try { startSource(value, session) }
                    catch (cancelled: CancellationException) { trace(delivery, TraceStage.Gate, TraceReason.Cancelled, value.latest); throw cancelled }
                    catch (error: Exception) { trace(delivery, TraceStage.Gate, TraceReason.Exception, value.latest); throw error }
                }
                value.role == TransferEndpointRole.Destination && value.latest.state == TransferState.SourcePausedObserved -> startDestination(value, session)
                else -> { trace(delivery, TraceStage.Gate, TraceReason.StateNotReady, value.latest); readFacts(value) }
            }
        } else if (value.role == TransferEndpointRole.Source && value.nativeRecord != null && value.sourceClosed != null && !value.reportStarted) {
            reportSource(value)
        } else {
            trace(delivery, TraceStage.Gate, if (value.started) TraceReason.AlreadyStarted else TraceReason.DeadlineElapsed, value.latest)
            readFacts(value)
        }
        value.latest.also { lastReceipt = it }
    }
    private suspend fun admit(value: Live, receipt: TransferReceipt): Boolean = try {
        value.latest = mergeTransferReceipt(value.original.request, value.latest, receipt)
        value.nativeRecord?.let { original ->
            val session = requireNotNull(value.session)
            val record = session.executor.mergeFactualTransferReceipt(original.executionId, value.latest)
                ?: run { failure("transfer_native_fact_not_forced"); return false }
            value.nativeRecord = record
            if (value.role == TransferEndpointRole.Source && value.latest.ownershipCommitted && !value.sourceReleased) {
                if (!session.confirmSourceOwnershipMoved(record, value.latest)) {
                    failure("transfer_source_release_unconfirmed"); return false
                }
                value.sourceReleased = true
                currentSession()?.takeIf { it !== session && it.scope.predecessorClosureWitness == value.sourceClosed?.closed?.witnessId }
                    ?.confirmTransferredSourceIdle(requireNotNull(value.nativeRecord))
            }
        }
        lastReceipt = value.latest
        true
    } catch (_: Exception) { failure("transfer_fact_identity_changed"); false }

    private suspend fun startSource(value: Live, session: ServiceReceiverSession) {
        if (session.executor !== supervisor.currentExecutor()) { trace(value.original, TraceStage.Gate, TraceReason.ExecutorChanged, value.latest); failure("transfer_source_executor_changed"); return }
        if (value.authorizationBody == null) {
            trace(value.original, TraceStage.Snapshot, TraceReason.Begin, value.latest)
            if (session.refreshPosition() == null) { trace(value.original, TraceStage.Snapshot, TraceReason.PositionUnavailable, value.latest); failure("transfer_source_sample_unavailable", CompanionDelivery.NotDispatched); return }
            trace(value.original, TraceStage.Snapshot, TraceReason.Sampled, value.latest)
            val captured = session.authorizationSnapshot() ?: run { trace(value.original, TraceStage.Snapshot, TraceReason.SnapshotUnavailable, value.latest); return }
            if (ActionKind.Transfer !in captured.snapshot.capabilities.actions) { trace(value.original, TraceStage.Snapshot, TraceReason.TransferUnavailable, value.latest); failure("transfer_source_not_ready", CompanionDelivery.NotDispatched); return }
            trace(value.original, TraceStage.Snapshot, TraceReason.Captured, value.latest)
            val identity = CompanionRequestIdentity.issue(clock, nowMillis())
            value.authorizationBody = connectedJson.encodeToString(AuthorizeTransferSource(WireUuid(identity.id), identity.issuedAt, captured.snapshot))
            value.captured = captured; value.session = session
        }
        val captured = requireNotNull(value.captured)
        val body = requireNotNull(value.authorizationBody)
        trace(value.original, TraceStage.Journal, TraceReason.Begin, value.latest)
        if (session.executor.captureTransferAuthorization(TransferEndpointRole.Source, connectedJson.encodeToString(value.original), body, captured) == null) {
            trace(value.original, TraceStage.Journal, TraceReason.NotForced, value.latest)
            failure("transfer_source_authorization_not_forced", CompanionDelivery.NotDispatched); return
        }
        trace(value.original, TraceStage.Journal, TraceReason.Captured, value.latest)
        value.started = true
        trace(value.original, TraceStage.SourceAuthorization, TraceReason.Begin, value.latest)
        when (val result = client.authorizeTransferSource(value.receiver, value.original, body)) {
            is CompanionHttpResult.Failure -> { trace(value.original, TraceStage.SourceAuthorization, TraceReason.HttpFailure, value.latest, result); lastFailure = result }
            is CompanionHttpResult.Success -> when (val result = result.value) {
                is TransferSourceAuthorizationResult.Facts -> { trace(value.original, TraceStage.SourceAuthorization, TraceReason.Facts, result.receipt); admit(value, result.receipt) }
                is TransferSourceAuthorizationResult.Quiesce -> {
                    trace(value.original, TraceStage.SourceAuthorization, TraceReason.Permit, result.receipt)
                    value.latest = mergeTransferReceipt(value.original.request, value.latest, result.receipt)
                    value.sourcePermit = result.authorization.permit
                    val record = session.enqueueFreshTransferSource(result.authorization, captured, clock.deadline(result.authorization.permit.expiresAt)).await()
                    value.nativeRecord = record
                    if (record?.sourceClosureJson == null) { failure("transfer_source_native_unknown"); return }
                    value.sourceClosed = supervisor.closeTransferSource(record.executionId)
                    if (value.sourceClosed == null) { failure("transfer_source_drain_unconfirmed"); return }
                    reportSource(value)
                }
            }
        }
    }
    private suspend fun reportSource(value: Live) {
        if (!current() || nowMillis() >= deadline(value)) return
        val source = value.sourceClosed ?: return
        val session = value.session ?: return
        if (value.reportBody == null) {
            val queue = client.ownQueue(value.receiver)
            if (queue is CompanionHttpResult.Failure) { lastFailure = queue; return }
            val revision = (queue as CompanionHttpResult.Success).value.revision
            if (revision != value.original.request.source.expectedQueueRevision) { failure("transfer_source_queue_changed"); return }
            val identity = CompanionRequestIdentity.issue(clock, nowMillis())
            value.reportBody = connectedJson.encodeToString(QuiescedTransferSource(WireUuid(identity.id), identity.issuedAt, source.record.executionId,
                revision, source.source.snapshot, RetiredExecutorQuiescence(source.closed.witnessId, source.closed.executorInstanceId,
                    source.closed.dispatchBarrier, source.closed.drainedThrough), source.source.heartbeat))
        }
        val body = requireNotNull(value.reportBody)
        if (session.executor.captureTransferSourceProof(source.closed, source.record.executionId, body) == null) {
            failure("transfer_source_proof_not_forced", CompanionDelivery.NotDispatched); return
        }
        value.reportStarted = true
        when (val result = client.quiesceTransferSource(value.receiver, value.original, requireNotNull(value.sourcePermit), body)) {
            is CompanionHttpResult.Failure -> lastFailure = result
            is CompanionHttpResult.Success -> if (admit(value, result.value)) lastFailure = null
        }
    }
    private suspend fun startDestination(value: Live, session: ServiceReceiverSession) {
        if (session.executor !== supervisor.currentExecutor()) { failure("transfer_destination_executor_changed"); return }
        if (value.authorizationBody == null) {
            if (session.allocateTransferDestination(value.original) == null) { failure("transfer_destination_allocation_unavailable", CompanionDelivery.NotDispatched); return }
            val captured = session.authorizationSnapshot() ?: return
            val identity = CompanionRequestIdentity.issue(clock, nowMillis())
            value.authorizationBody = connectedJson.encodeToString(PrepareTransferDestination(WireUuid(identity.id), identity.issuedAt, captured.snapshot))
            value.captured = captured; value.session = session
        }
        val captured = requireNotNull(value.captured)
        val body = requireNotNull(value.authorizationBody)
        if (session.executor.captureTransferAuthorization(TransferEndpointRole.Destination, connectedJson.encodeToString(value.original), body, captured) == null) {
            failure("transfer_destination_preparation_not_forced", CompanionDelivery.NotDispatched); return
        }
        value.started = true
        when (val result = client.prepareTransferDestination(value.receiver, value.original, body)) {
            is CompanionHttpResult.Failure -> lastFailure = result
            is CompanionHttpResult.Success -> when (val result = result.value) {
                is TransferDestinationAuthorizationResult.Facts -> admit(value, result.receipt)
                is TransferDestinationAuthorizationResult.Prepared -> {
                    value.latest = mergeTransferReceipt(value.original.request, value.latest, result.receipt)
                    value.destinationPermit = result.authorization.permit
                    val record = session.enqueueFreshTransferDestination(result.authorization, captured, clock.deadline(result.authorization.permit.expiresAt)).await()
                    value.nativeRecord = record
                    if (record?.observedPacketJson == null) { failure("transfer_destination_native_unknown"); return }
                    value.reportBody = record.observedPacketJson
                    reportDestination(value)
                }
            }
        }
    }
    private suspend fun reportDestination(value: Live) {
        val session = value.session ?: return
        val record = value.nativeRecord ?: return
        val permit = value.destinationPermit ?: return
        value.reportStarted = true
        when (val result = client.observeTransferDestination(value.receiver, value.original, permit, requireNotNull(value.reportBody))) {
            is CompanionHttpResult.Failure -> lastFailure = result
            is CompanionHttpResult.Success -> {
                if (admit(value, result.value) && !session.confirmTransferStarted(record, value.latest)) failure("transfer_destination_started_not_published")
            }
        }
    }
    fun hasTransferringSource(): Boolean = current() && live.values.any {
        it.role == TransferEndpointRole.Source && !it.sourceReleased &&
            (it.nativeRecord != null || it.latest.state !in setOf(TransferState.Cancelled, TransferState.Superseded, TransferState.Expired, TransferState.DestinationStarted))
    }

    /** Join the already admitted source work, request cancellation, then read the
     * canonical outcome. An uncertain response never releases a suspended source. */
    suspend fun resolveSourceInput(): Boolean = serial.withLock {
        if (!current()) return@withLock false
        for (value in live.values.filter { it.role == TransferEndpointRole.Source && !it.sourceReleased }) {
            readFacts(value)
            // Terminal facts before any native pause have no source to release.
            if (value.nativeRecord == null && value.latest.state in setOf(TransferState.Cancelled, TransferState.Superseded, TransferState.Expired)) {
                value.sourceReleased = true
                continue
            }
            if (value.latest.state == TransferState.SourcePausedObserved && !value.latest.ownershipCommitted) {
                when (val reply = client.cancelReceiverTransfer(value.original, value.latest)) {
                    is CompanionHttpResult.Success -> if (!admit(value, reply.value)) return@withLock false
                    is CompanionHttpResult.Failure -> { lastFailure = reply; readFacts(value) }
                }
            }
            if (value.latest.ownershipCommitted) return@withLock false
            if (value.latest.state != TransferState.Cancelled || !value.latest.sourceOwnershipVerifiedAtClose) return@withLock false
            val record = value.nativeRecord
            if (record != null) {
                val originalSession = value.session ?: return@withLock false
                if (value.sourceClosed == null || !originalSession.confirmSourceTransferCancelled(record, value.latest)) return@withLock false
                val successor = currentSession()
                if (successor != null && successor !== originalSession && !successor.confirmCancelledSource(record)) return@withLock false
            }
            value.sourceReleased = true
        }
        true
    }
    private suspend fun readFacts(value: Live) {
        when (val result = client.receiverTransferFacts(endpoint.serverOrigin, endpoint.serverAuthSessionId, value.original)) {
            is CompanionHttpResult.Failure -> lastFailure = result
            is CompanionHttpResult.Success -> admit(value, result.value)
        }
    }
    /** Explicit original-operation repair only. Reuses forced original packet; performs no new native pause/load or authorization. */
    suspend fun retryOriginalObservation(endpointOperationId: WireUuid): TransferReceipt? = serial.withLock {
        val value = live[endpointOperationId] ?: return@withLock null
        if (!current()) return@withLock null
        if (value.role == TransferEndpointRole.Source && value.sourceReleased) return@withLock value.latest
        if (value.role == TransferEndpointRole.Destination && value.latest.state == TransferState.DestinationStarted &&
            value.session?.publicationSnapshot()?.context == value.destinationPermit?.prepared?.issuedContext()) return@withLock value.latest
        withContext(NonCancellable) {
            if (value.role == TransferEndpointRole.Source && value.latest.ownershipCommitted) {
                if (admit(value, value.latest) && value.sourceReleased) lastFailure = null
            } else if (value.role == TransferEndpointRole.Source && value.sourceClosed != null && value.reportBody != null) reportSource(value)
            else if (value.role == TransferEndpointRole.Destination && value.nativeRecord?.observedPacketJson != null) reportDestination(value)
        }
        value.latest
    }
}
