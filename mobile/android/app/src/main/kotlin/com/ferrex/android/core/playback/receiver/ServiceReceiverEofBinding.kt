package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import java.time.Instant

/** Original source EOF transaction shared by the existing ordinary and channel producers. No actor or writer is created. */
internal class ServiceReceiverEofBinding(
    val endpoint: ReceiverEndpointIdentity,
    private val client: ConnectedCompanionClient,
    private val supervisor: ReceiverAuthoritySupervisor,
    private val currentSession: () -> ServiceReceiverSession?,
    private val clock: CompanionServiceClock,
    private val nowMillis: () -> Long,
) {
    private val serial = Mutex()
    private val identity by lazy { CompanionRequestIdentity.issue(clock, nowMillis()) }
    val operationId get() = WireUuid(identity.id)
    private var original: SubmitQueueBoundary? = null
    /** Exact captured factual packet only; it cannot reconstruct either first-decision capability. */
    val originalSourceRequest: SubmitQueueBoundary? get() = original
    private var originalJson: String? = null
    private var source: ReceiverEndedSourceClosure? = null
    private var sourceExecutor: ReceiverNativeExecutor? = null
    private var prepared: PreparedQueueBoundary? = null
    private var firstPosted = false
    private var pendingAllocation: ReceiverQueueBoundaryDecision? = null
    private class PendingPrepared(val session: ServiceReceiverSession, val captured: ReceiverAuthorizationSnapshot,
        val authorization: FreshQueueBoundaryAuthorization)
    private var pendingPrepared: PendingPrepared? = null
    var lastReceipt: QueueBoundaryReceipt? = null
        private set
    var lastNativeRecord: ReceiverExecutionRecord? = null
        private set
    var lastFailure: CompanionHttpResult.Failure? = null
        private set
    init {
        require(client.authority.serverOrigin.trimEnd('/') == endpoint.serverOrigin.trimEnd('/') &&
            client.authority.accountId == endpoint.accountId.value && client.authority.serverAuthSessionId == endpoint.serverAuthSessionId.value &&
            client.authority.controllerDeviceSessionId == endpoint.deviceSessionId.value && client.authority.controllerClientDeviceId == endpoint.clientDeviceId.value)
    }
    fun current() = client.isCurrent()
    suspend fun decide(eof: JsonObject, expectedContext: PlaybackContext, positionMs: Long, durationMs: Long?): CompanionHttpResult<ReceiverServiceEofDecision> = serial.withLock {
        if (!current()) return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_authority_changed")
        if (this.original?.eof?.let { it != eof } == true) return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_original_changed")
        if (firstPosted) return@withLock factsOnly()
        if (this.original == null) {
            val session = currentSession() ?: return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_session_unavailable")
            val executor = supervisor.currentExecutor() ?: return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_executor_unavailable")
            if (session.executor !== executor || session.scope.endpoint != endpoint) return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_scope_changed")
            val before = session.authorizationSnapshot()?.snapshot ?: return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_source_unavailable")
            if (before.context != expectedContext)
                return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_original_context_changed")
            val receiver = ReceiverKey(endpoint.deviceSessionId.value, session.scope.incarnation.value)
            val queue = client.ownQueue(receiver)
            if (queue is CompanionHttpResult.Failure) return@withLock httpFailure(queue)
            val closed = supervisor.closeEndedSource(before.expected()) ?: return@withLock fail(CompanionDelivery.Uncertain, "receiver_eof_source_not_closed")
            val actual = closed.snapshot
            val sample = actual.position ?: return@withLock fail(CompanionDelivery.Uncertain, "receiver_eof_original_sample_unavailable")
            if (sample.positionMs != positionMs || sample.durationMs != durationMs || actual.context != expectedContext)
                return@withLock fail(CompanionDelivery.Uncertain, "receiver_eof_original_sample_changed")
            val request = SubmitQueueBoundary(1, operationId, identity.issuedAt, Instant.parse(identity.issuedAt).plusSeconds(30).toString(),
                (queue as CompanionHttpResult.Success).value.revision, before.expected(), actual,
                eof,
                RetiredExecutorQuiescence(closed.closed.witnessId, closed.closed.executorInstanceId, closed.closed.dispatchBarrier, closed.closed.drainedThrough))
            this.original = request; originalJson = connectedJson.encodeToString(request); source = closed; sourceExecutor = executor
        }
        val request = requireNotNull(this.original)
        val originalBody = requireNotNull(originalJson)
        val closed = requireNotNull(source)
        if (nowMillis() >= clock.deadline(request.expiresAt)) return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_original_expired")
        if (requireNotNull(sourceExecutor).captureQueueBoundary(closed, originalBody) == null)
            return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_capture_unconfirmed")
        val receiver = ReceiverKey(endpoint.deviceSessionId.value, closed.closed.scope.incarnation.value)
        if (prepared == null) {
            val captured = client.prepareQueueBoundary(receiver, request)
            if (captured is CompanionHttpResult.Failure) return@withLock httpFailure(captured)
            val token = (captured as CompanionHttpResult.Success).value
            if (token.originalBytes().toString(Charsets.UTF_8) != originalBody) return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_capture_changed")
            prepared = token
        }
        firstPosted = true // Conservative after entering the first submission; no second first POST/decision is generated.
        when (val result = client.submitQueueBoundary(requireNotNull(prepared))) {
            is CompanionHttpResult.Failure -> httpFailure(result)
            is CompanionHttpResult.Success -> when (val value = result.value) {
                is QueueBoundaryDecisionResult.Facts -> {
                    lastReceipt = value.receipt
                    CompanionHttpResult.Success(ReceiverServiceEofDecision.CanonicalFact(value.receipt))
                }
                is QueueBoundaryDecisionResult.AdvanceNormally -> {
                    lastReceipt = value.receipt
                    val decision = requireNotNull(sourceExecutor).consumeQueueBoundaryDecision(closed, value.decision, clock.deadline(request.expiresAt))
                        ?: return@withLock fail(CompanionDelivery.Uncertain, "receiver_eof_first_decision_not_admitted")
                    CompanionHttpResult.Success(ReceiverServiceEofDecision.FirstNormalOwner(decision))
                }
                is QueueBoundaryDecisionResult.AwaitRuntime -> {
                    lastReceipt = value.receipt
                    pendingAllocation = requireNotNull(sourceExecutor).consumeQueueBoundaryDecision(closed, value.decision, clock.deadline(request.expiresAt))
                    // Canonical EOF remains known even when original fresh allocation authority was lost.
                    CompanionHttpResult.Success(ReceiverServiceEofDecision.CanonicalFact(value.receipt))
                }
            }
        }
    }

    /** The normal producer invokes only after forcing canonical source EOF closure. Facts alone supply no pending decision. */
    suspend fun canonicalEofCommitted(fact: QueueBoundaryReceipt) = serial.withLock {
        val decision = pendingAllocation ?: return@withLock
        pendingAllocation = null
        withContext(NonCancellable) {
            if (!current() || nowMillis() >= decision.deadlineMonotonicMillis || !(fact.operationId == operationId && fact.eofAccepted && fact.expected == decision.request.original().expected)) return@withContext
            val closed = decision.source.closed
            val nextScope = closed.scope.copy(predecessorClosureWitness = closed.witnessId)
            var session = currentSession()?.takeIf { it.scope == nextScope && it.executor === supervisor.currentExecutor() && it.executor.acceptsFreshScope(nextScope) }
            if (session == null) {
                val enrollment = client.enrollment(nextScope.incarnation)
                if (enrollment is CompanionHttpResult.Failure) { httpFailure(enrollment); return@withContext }
                val facts = ReceiverEnrollmentFacts.captured(endpoint, (enrollment as CompanionHttpResult.Success).value)
                if (!supervisor.enroll(facts)) { fail(CompanionDelivery.Uncertain, "receiver_eof_successor_not_enrolled"); return@withContext }
                session = currentSession()?.takeIf { it.scope == nextScope && it.executor === supervisor.currentExecutor() && it.executor.acceptsFreshScope(nextScope) }
            }
            val successor = session ?: run { fail(CompanionDelivery.Uncertain, "receiver_eof_successor_session_unavailable"); return@withContext }
            if (successor.allocateQueueBoundary(decision) == null) { fail(CompanionDelivery.Uncertain, "receiver_eof_allocation_unavailable"); return@withContext }
            val captured = successor.authorizationSnapshot() ?: run { fail(CompanionDelivery.Uncertain, "receiver_eof_allocation_changed"); return@withContext }
            val issued = CompanionRequestIdentity.issue(clock, nowMillis())
            val preparation = PrepareQueueBoundary(1, WireUuid(issued.id), issued.issuedAt, captured.snapshot)
            val body = connectedJson.encodeToString(preparation)
            if (successor.executor.captureQueueBoundaryPreparation(decision, captured, body) == null) {
                fail(CompanionDelivery.Uncertain, "receiver_eof_preparation_unconfirmed"); return@withContext
            }
            val result = client.prepareQueueBoundaryRuntime(decision.fresh, body)
            if (result is CompanionHttpResult.Failure) { httpFailure(result); return@withContext }
            when (val value = (result as CompanionHttpResult.Success).value) {
                is QueueBoundaryPreparationResult.Facts -> lastReceipt = value.receipt
                is QueueBoundaryPreparationResult.Prepared -> {
                    lastReceipt = value.receipt
                    pendingPrepared = PendingPrepared(successor, captured, value.authorization)
                    loadOriginalPrepared()
                }
            }
        }
    }
    /** Content preparation precedes native enqueue; only the original still-unconsumed first response can continue. */
    private suspend fun loadOriginalPrepared() {
        val original = pendingPrepared ?: return
        val successor = original.session
        val fresh = original.authorization
        val deadline = clock.deadline(fresh.permit.expiresAt)
        if (!current() || nowMillis() >= deadline || successor !== currentSession() || successor.executor !== supervisor.currentExecutor()) {
            fail(CompanionDelivery.Uncertain, "receiver_eof_original_prepared_no_longer_current"); return
        }
        val ready = runCatching { successor.prepareBoundaryTarget(fresh, original.captured, deadline) }.getOrDefault(false)
        if (!ready || !current() || successor !== currentSession() || successor.executor !== supervisor.currentExecutor()) {
            fail(CompanionDelivery.Uncertain, "receiver_eof_target_metadata_unconfirmed"); return
        }
        pendingPrepared = null // No HTTP replay, cold/readback or consumed object can supply another native enqueue.
        val record = successor.enqueueFreshBoundary(fresh, original.captured, deadline).await()
        lastNativeRecord = record
        if (record?.observedPacketJson == null) { fail(CompanionDelivery.Uncertain, "receiver_eof_target_unconfirmed"); return }
        val recovered = recovered() ?: return
        val observed = client.observeQueueBoundary(recovered, fresh.permit, record.observedPacketJson)
        if (observed is CompanionHttpResult.Failure) { httpFailure(observed); return }
        val receipt = (observed as CompanionHttpResult.Success).value
        lastReceipt = receipt
        if (successor.confirmBoundaryStarted(record, receipt)) lastFailure = null
        else fail(CompanionDelivery.Uncertain, "receiver_eof_started_not_published")
    }
    suspend fun retryOriginalPreparedTarget(): Boolean = serial.withLock {
        if (pendingPrepared == null || !current()) return@withLock false
        withContext(NonCancellable) { loadOriginalPrepared() }
        lastNativeRecord?.observedPacketJson != null && lastReceipt?.state == QueueBoundaryState.Started
    }
    private suspend fun recovered(): RecoveredCompanionBoundary? {
        val result = client.recoverQueueBoundaries()
        if (result is CompanionHttpResult.Failure) { httpFailure(result); return null }
        return (result as CompanionHttpResult.Success).value.singleOrNull { it.operationId == operationId && it.original == original &&
            it.originalBytes().toString(Charsets.UTF_8) == originalJson } ?: run { fail(CompanionDelivery.Uncertain, "receiver_eof_original_facts_unavailable"); null }
    }
    private suspend fun factsOnly(): CompanionHttpResult<ReceiverServiceEofDecision> {
        val recovered = recovered() ?: return fail(CompanionDelivery.Uncertain, "receiver_eof_original_facts_unavailable")
        return when (val result = client.queueBoundaryFacts(recovered)) {
            is CompanionHttpResult.Failure -> httpFailure(result)
            is CompanionHttpResult.Success -> { lastReceipt = result.value; CompanionHttpResult.Success(ReceiverServiceEofDecision.CanonicalFact(result.value)) }
        }
    }
    private fun fail(delivery: CompanionDelivery, code: String): CompanionHttpResult.Failure =
        CompanionHttpResult.Failure(CompanionHttpFailure.Unavailable, delivery, code = code).also { lastFailure = it }
    private fun httpFailure(value: CompanionHttpResult.Failure): CompanionHttpResult.Failure = value.also { lastFailure = it }
}

internal sealed interface ReceiverServiceEofDecision {
    data class CanonicalFact(val receipt: QueueBoundaryReceipt) : ReceiverServiceEofDecision
    data class FirstNormalOwner(val decision: ReceiverQueueBoundaryDecision) : ReceiverServiceEofDecision
}
