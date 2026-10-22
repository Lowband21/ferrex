package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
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
    private val preflight: suspend (TransferDelivery, () -> Boolean, Long) -> WireUuid? = { _, _, _ -> null },
    private val destinationSuccessor: suspend (ReceiverClosedTransferDestination) -> ServiceReceiverSession? = { null },
    private val authorityCommitted: (ReceiverPlaybackAuthority, ReceiverSnapshot) -> Unit = { _, _ -> },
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
        var readinessAttempted = false
        var readinessPreparationId: WireUuid? = null
        var readinessCaptured: ReceiverAuthorizationSnapshot? = null
        var readinessBody: String? = null
        var destinationClosure: ReceiverClosedTransferDestination? = null
        var displacedSession: ServiceReceiverSession? = null
        var displacedParked = false
        var returnAttempted = false
        var returnBody: String? = null
        var returnCaptured: ReceiverAuthorizationSnapshot? = null
        var returnPermit: TransferSourceReturnPermit? = null
        var returnSession: ServiceReceiverSession? = null
        var returnRecord: ReceiverExecutionRecord? = null
        var returnObservedBody: String? = null
        var returnReported = false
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

    /** First original endpoint event only may start native work. Repeated events/readback remain factual. */
    suspend fun onDelivery(delivery: TransferDelivery): TransferReceipt? = serial.withLock {
        if (!current()) { failure("transfer_binding_changed", CompanionDelivery.NotDispatched); return@withLock null }
        val session = currentSession() ?: return@withLock null
        if (session.scope.endpoint != endpoint) return@withLock null
        val destination = delivery.endpointOperationId == delivery.receipt.destinationOperationId
        if (runCatching { delivery.validateFor(ReceiverFence(session.scope.incarnation, session.scope.controlEpoch, 1), destination) }.isFailure) {
            failure("transfer_delivery_identity_changed", CompanionDelivery.NotDispatched); return@withLock null
        }
        val role = if (destination) TransferEndpointRole.Destination else TransferEndpointRole.Source
        val value = live[delivery.endpointOperationId] ?: run {
            if (live.size >= 256) { failure("transfer_live_capacity", CompanionDelivery.NotDispatched); return@withLock null }
            Live(delivery, role, ReceiverKey(endpoint.deviceSessionId.value, session.scope.incarnation.value)).also { live[delivery.endpointOperationId] = it }
        }
        if (value.role != role || value.original.request != delivery.request || value.original.payloadDigest != delivery.payloadDigest) {
            failure("transfer_original_delivery_changed", CompanionDelivery.NotDispatched); return@withLock null
        }
        if (!admit(value, delivery.receipt)) return@withLock null
        if (!value.acknowledged) {
            when (val result = client.acknowledgeTransferDelivery(value.receiver, value.original)) {
                is CompanionHttpResult.Failure -> { lastFailure = result; return@withLock null }
                is CompanionHttpResult.Success -> if (!admit(value, result.value)) return@withLock null
            }
            value.acknowledged = true
        }
        if (value.original.request.version == 2 && value.role == TransferEndpointRole.Destination &&
            value.latest.state == TransferState.Accepted && value.latest.reliable?.destinationReady != true) {
            readyDestination(value, session)
            return@withLock value.latest.also { lastReceipt = it }
        }
        if (!value.started && nowMillis() < deadline(value)) {
            when {
                value.role == TransferEndpointRole.Source && value.latest.state == TransferState.Accepted &&
                    (value.original.request.version == 1 || value.latest.reliable?.destinationReady == true) -> startSource(value, session)
                value.role == TransferEndpointRole.Destination && value.latest.state == TransferState.SourcePausedObserved -> startDestination(value, session)
                else -> readFacts(value)
            }
        } else if (value.role == TransferEndpointRole.Source && value.nativeRecord != null && value.sourceClosed != null && !value.reportStarted) {
            reportSource(value)
        } else readFacts(value)
        if (value.role == TransferEndpointRole.Source && value.original.request.version == 2) restoreSource(value)
        value.latest.also { lastReceipt = it }
    }
    private suspend fun readyDestination(value: Live, session: ServiceReceiverSession) {
        if (value.readinessAttempted && (value.readinessPreparationId == null || value.destinationClosure != null ||
                session.executor.preparationWasDispatched(value.original.request.operationId))) { readFacts(value); return }
        value.readinessAttempted = true
        if (nowMillis() >= deadline(value) || supervisor.currentExecutor() !== session.executor) return
        val captured = value.readinessCaptured ?: session.authorizationSnapshot()?.also { value.readinessCaptured = it } ?: return
        if (captured.snapshot.fence != value.original.request.destination.expected.fence ||
            !transferContextCompatible(value.original.request.destination.expected.context, captured.snapshot.context)) {
            failure("replacement_consent_changed", CompanionDelivery.NotDispatched); return
        }
        val current = { current() && supervisor.currentExecutor() === session.executor &&
            session.authorizationSnapshot()?.snapshot?.fence == captured.snapshot.fence && nowMillis() < deadline(value) }
        val preparation = value.readinessPreparationId ?: preflight(value.original.copy(receipt = value.latest), current, deadline(value))?.also { value.readinessPreparationId = it }
        if (preparation == null || !current()) {
            failure("destination_media_preparation_failed", CompanionDelivery.NotDispatched)
            if (current()) when (val cancelled = client.cancelUnpreparedTransfer(value.receiver, value.original, value.latest)) {
                is CompanionHttpResult.Success -> admit(value, cancelled.value)
                is CompanionHttpResult.Failure -> lastFailure = cancelled
            }
            return
        }
        val actual = if (captured.snapshot.context != null) {
            val prepared = session.quiesceTransferDestination(value.original, preparation, deadline(value))
                ?: run { failure("replacement_pause_unconfirmed"); return }
            val closed = supervisor.closeTransferDestination(prepared.operationId)
                ?: run { failure("replacement_drain_unconfirmed"); return }
            value.destinationClosure = closed; value.displacedSession = session
            if (!session.releasePreparedDestination(closed)) { failure("replacement_release_unconfirmed"); return }
            val successor = destinationSuccessor(closed) ?: run { failure("replacement_successor_unavailable"); return }
            successor.allocateClosedDestination(closed) ?: run { failure("replacement_allocation_unavailable"); return }
        } else session.authorizationSnapshot()?.snapshot ?: return
        val issue = CompanionRequestIdentity.issue(clock, nowMillis())
        val replaced = value.destinationClosure?.let { closed -> ClosedTransferDestination(requireNotNull(closed.preparation.closure).snapshot,
            RetiredExecutorQuiescence(closed.closed.witnessId, closed.closed.executorInstanceId, closed.closed.dispatchBarrier, closed.closed.drainedThrough),
            requireNotNull(closed.preparation.closure).heartbeat) }
        val body = connectedJson.encodeToString(ReadyTransferDestination(WireUuid(issue.id), issue.issuedAt, preparation, actual, replaced))
        value.destinationClosure?.let { closed ->
            if (session.executor.captureTransferReadiness(closed, body) == null) { failure("replacement_readiness_not_forced", CompanionDelivery.NotDispatched); return }
        }
        value.readinessBody = body
        when (val reply = client.readyTransferDestination(value.receiver, value.original, body)) {
            is CompanionHttpResult.Success -> if (admit(value, reply.value)) {
                value.destinationClosure?.let { closed ->
                    if (session.confirmParkedDestination(closed, reply.value) != true) { failure("replacement_park_unconfirmed"); return }
                }
                lastFailure = null
            }
            is CompanionHttpResult.Failure -> lastFailure = reply
        }
    }

    private suspend fun admit(value: Live, receipt: TransferReceipt): Boolean = try {
        value.latest = mergeTransferReceipt(value.original.request, value.latest, receipt)
        if (!value.displacedParked && value.latest.reliable?.destinationReady == true) value.destinationClosure?.let { closed ->
            if (value.displacedSession?.confirmParkedDestination(closed, value.latest) != true) { failure("replacement_park_unconfirmed"); return false }
            value.displacedParked = true
        }
        if (value.latest.reliable?.compensation?.state == CompensationState.Observed) value.returnRecord?.let { record ->
            if (value.returnSession?.confirmSourceReturned(record, value.latest) != true) { failure("source_return_observation_unconfirmed"); return false }
        }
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
            } else if (value.role == TransferEndpointRole.Source && !value.sourceReleased && value.latest.controllerAuthorityRetired()) {
                if (!releaseRetainedSource(value)) { failure("retired_transfer_source_rejoin_unconfirmed"); return false }
            }
        }
        lastReceipt = value.latest
        true
    } catch (_: Exception) { failure("transfer_fact_identity_changed"); false }

    private suspend fun startSource(value: Live, session: ServiceReceiverSession) {
        if (session.executor !== supervisor.currentExecutor()) { failure("transfer_source_executor_changed"); return }
        if (value.authorizationBody == null) {
            if (session.refreshPosition() == null) { failure("transfer_source_sample_unavailable", CompanionDelivery.NotDispatched); return }
            val captured = session.authorizationSnapshot() ?: return
            if (ActionKind.Transfer !in captured.snapshot.capabilities.actions) { failure("transfer_source_not_ready", CompanionDelivery.NotDispatched); return }
            val identity = CompanionRequestIdentity.issue(clock, nowMillis())
            value.authorizationBody = connectedJson.encodeToString(AuthorizeTransferSource(WireUuid(identity.id), identity.issuedAt, captured.snapshot))
            value.captured = captured; value.session = session
        }
        val captured = requireNotNull(value.captured)
        val body = requireNotNull(value.authorizationBody)
        if (session.executor.captureTransferAuthorization(TransferEndpointRole.Source, connectedJson.encodeToString(value.original), body, captured) == null) {
            failure("transfer_source_authorization_not_forced", CompanionDelivery.NotDispatched); return
        }
        value.started = true
        when (val result = client.authorizeTransferSource(value.receiver, value.original, body)) {
            is CompanionHttpResult.Failure -> lastFailure = result
            is CompanionHttpResult.Success -> when (val result = result.value) {
                is TransferSourceAuthorizationResult.Facts -> admit(value, result.receipt)
                is TransferSourceAuthorizationResult.Quiesce -> {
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
        if (!session.executor.transferSourceProofCurrent(source)) { failure("transfer_source_local_input_changed", CompanionDelivery.NotDispatched); return }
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
        if (!session.executor.transferSourceProofCurrent(source)) { failure("transfer_source_local_input_changed", CompanionDelivery.NotDispatched); return }
        value.reportStarted = true
        when (val result = client.quiesceTransferSource(value.receiver, value.original, requireNotNull(value.sourcePermit), body)) {
            is CompanionHttpResult.Failure -> lastFailure = result
            is CompanionHttpResult.Success -> if (admit(value, result.value)) lastFailure = null
        }
    }
    private suspend fun startDestination(value: Live, session: ServiceReceiverSession) {
        if (session.executor !== supervisor.currentExecutor()) { failure("transfer_destination_executor_changed"); return }
        if (value.authorizationBody == null) {
            if (value.destinationClosure == null && session.allocateTransferDestination(value.original) == null) { failure("transfer_destination_allocation_unavailable", CompanionDelivery.NotDispatched); return }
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
                    result.authorization.permit.reliable?.let { reliable -> authorityCommitted(ReceiverPlaybackAuthority(session.scope.incarnation,
                        result.authorization.permit.expected.fence.controlEpoch, reliable.session.fence(), result.authorization.permit.prepared.boundaryContext()), captured.snapshot) }
                    val record = session.enqueueFreshTransferDestination(result.authorization, captured, clock.deadline(result.authorization.permit.expiresAt)).await()
                    value.nativeRecord = record
                    if (record?.observedPacketJson == null) { failure("transfer_destination_native_unknown"); return }
                    value.reportBody = record.observedPacketJson
                    reportDestination(value)
                }
            }
        }
    }
    private suspend fun restoreSource(value: Live) {
        val closed = value.sourceClosed ?: return
        if (!current() || nowMillis() >= deadline(value) || value.latest.observed != null) return
        if (value.returnRecord != null) {
            if (!value.returnReported && value.returnObservedBody != null) reportReturnedSource(value)
            return
        }
        if (value.returnAttempted || value.latest.reliable?.compensation != null ||
            value.latest.targetFailedBeforeEffect == null && value.latest.state !in setOf(TransferState.Cancelled, TransferState.Superseded)) return
        val session = currentSession() ?: return
        if (session.executor !== supervisor.currentExecutor() || session.scope.predecessorClosureWitness != closed.closed.witnessId) return
        val captured = value.returnCaptured ?: run {
            val runtime = session.allocateTransferReturn(closed) ?: return
            val frame = session.authorizationSnapshot() ?: return
            if (runtime.fence != frame.snapshot.fence) return
            value.returnCaptured = frame; value.returnSession = session
            frame
        }
        val body = value.returnBody ?: run {
            val issue = CompanionRequestIdentity.issue(clock, nowMillis())
            connectedJson.encodeToString(RestoreTransferSource(WireUuid(issue.id), issue.issuedAt, value.latest.sequence, captured.snapshot))
                .also { value.returnBody = it }
        }
        if (session.executor.captureTransferReturn(value.original, body, captured) == null) { failure("source_return_intent_not_forced", CompanionDelivery.NotDispatched); return }
        value.returnAttempted = true
        when (val reply = client.restoreTransferSource(value.receiver, value.original, body)) {
            is CompanionHttpResult.Failure -> lastFailure = reply
            is CompanionHttpResult.Success -> when (val response = reply.value) {
                is TransferReturnAuthorizationResult.Facts -> admit(value, response.receipt)
                is TransferReturnAuthorizationResult.Prepared -> {
                    if (!admit(value, response.receipt) || !session.confirmReturnOwnership(closed, response.receipt)) return
                    value.sourceReleased = true; value.returnPermit = response.authorization.permit
                    val permit = response.authorization.permit
                    authorityCommitted(ReceiverPlaybackAuthority(session.scope.incarnation, permit.expected.fence.controlEpoch,
                        permit.reliable.session.fence(), permit.prepared.boundaryContext()), captured.snapshot)
                    val record = session.enqueueFreshTransferReturn(response.authorization, captured, clock.deadline(permit.expiresAt)).await()
                    value.returnRecord = record
                    if (record?.observedPacketJson == null) { failure("source_return_native_unknown"); return }
                    value.returnObservedBody = record.observedPacketJson
                    reportReturnedSource(value)
                }
            }
        }
    }
    private suspend fun reportReturnedSource(value: Live) {
        val permit = value.returnPermit ?: return
        val record = value.returnRecord ?: return
        val session = value.returnSession ?: return
        val body = value.returnObservedBody ?: return
        value.returnReported = true
        when (val result = client.observeTransferSourceReturn(value.receiver, value.original, permit, body)) {
            is CompanionHttpResult.Failure -> lastFailure = result
            is CompanionHttpResult.Success -> {
                if (admit(value, result.value) && session.confirmSourceReturned(record, value.latest)) {
                    authorityCommitted(ReceiverPlaybackAuthority(session.scope.incarnation, permit.expected.fence.controlEpoch,
                        permit.reliable.session.fence(), permit.prepared.boundaryContext()), connectedJson.decodeFromString<ReceiverObservedPacket>(body).snapshot)
                    lastFailure = null
                } else failure("source_return_observation_unconfirmed")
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
        it.role == TransferEndpointRole.Source && (it.returnAttempted && it.latest.reliable?.compensation?.state != CompensationState.Observed || !it.sourceReleased &&
            (it.nativeRecord != null || it.latest.state !in setOf(TransferState.Cancelled, TransferState.Superseded, TransferState.Expired, TransferState.DestinationStarted)))
    }

    /** Join the already admitted source work, request cancellation, then read the
     * canonical outcome. An uncertain response never releases a suspended source. */
    suspend fun resolveSourceInput(): Boolean = serial.withLock {
        if (!current()) return@withLock false
        for (value in live.values.filter { it.role == TransferEndpointRole.Source && !it.sourceReleased }) {
            readFacts(value)
            if (value.sourceReleased) continue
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
            if (!releaseRetainedSource(value)) return@withLock false
        }
        true
    }
    private suspend fun releaseRetainedSource(value: Live): Boolean {
        val record = value.nativeRecord
        if (record != null) {
            val originalSession = value.session ?: return false
            if (value.sourceClosed == null || !originalSession.confirmSourceTransferRetained(record, value.latest)) return false
            val successor = currentSession()
            if (successor != null && successor !== originalSession && !successor.confirmRetainedSource(record)) return false
        }
        value.sourceReleased = true
        return true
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
