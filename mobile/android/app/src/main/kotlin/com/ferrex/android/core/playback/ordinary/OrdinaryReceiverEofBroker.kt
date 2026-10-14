package com.ferrex.android.core.playback.ordinary

import com.ferrex.android.core.companion.*
import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.receiver.*
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import java.time.Instant

/** One installed ordinary EOF port around the existing client/supervisor/service session. No actor or writer is created. */
internal class OrdinaryReceiverEofBroker(
    override val endpoint: ReceiverEndpointIdentity,
    private val client: ConnectedCompanionClient,
    private val supervisor: ReceiverAuthoritySupervisor,
    private val currentSession: () -> ServiceReceiverSession?,
    private val clock: CompanionServiceClock,
    private val nowMillis: () -> Long,
) : OrdinaryServiceEofPort {
    private val serial = Mutex()
    private val identity by lazy { CompanionRequestIdentity.issue(clock, nowMillis()) }
    override val operationId get() = WireUuid(identity.id)
    private var original: SubmitQueueBoundary? = null
    private var originalJson: String? = null
    private var source: ReceiverEndedSourceClosure? = null
    private var sourceExecutor: ReceiverNativeExecutor? = null
    private var prepared: PreparedQueueBoundary? = null
    private var firstPosted = false
    private var pendingAllocation: ReceiverQueueBoundaryDecision? = null
    var lastReceipt: QueueBoundaryReceipt? = null
        private set
    var lastNativeRecord: ReceiverExecutionRecord? = null
        private set
    var lastFailure: OrdinaryHttpResult.Failure? = null
        private set
    init {
        require(client.authority.serverOrigin.trimEnd('/') == endpoint.serverOrigin.trimEnd('/') &&
            client.authority.accountId == endpoint.accountId.value && client.authority.serverAuthSessionId == endpoint.serverAuthSessionId.value &&
            client.authority.controllerDeviceSessionId == endpoint.deviceSessionId.value && client.authority.controllerClientDeviceId == endpoint.clientDeviceId.value)
    }
    override fun current() = client.isCurrent()
    override suspend fun submit(original: OrdinaryViewingObservationRequest): OrdinaryHttpResult<JsonObject> =
        fail(CompanionDelivery.NotDispatched, "receiver_eof_typed_decision_required")

    override suspend fun decide(original: OrdinaryViewingObservationRequest): OrdinaryHttpResult<OrdinaryServiceEofDecision> = serial.withLock {
        if (!current()) return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_authority_changed")
        val eof = buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(OrdinaryViewingObservationRequest.serializer(), original)) }
        if (this.original?.eof?.let { it != eof } == true) return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_original_changed")
        if (firstPosted) return@withLock factsOnly()
        if (this.original == null) {
            val session = currentSession() ?: return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_session_unavailable")
            val executor = supervisor.currentExecutor() ?: return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_executor_unavailable")
            if (session.executor !== executor || session.scope.endpoint != endpoint) return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_scope_changed")
            val before = session.authorizationSnapshot()?.snapshot ?: return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_source_unavailable")
            if ((before.context as? PlaybackContext.Ordinary)?.binding != original.binding || original.terminal != OrdinaryTerminal.Eof)
                return@withLock fail(CompanionDelivery.NotDispatched, "receiver_eof_original_context_changed")
            val receiver = ReceiverKey(endpoint.deviceSessionId.value, session.scope.incarnation.value)
            val queue = client.ownQueue(receiver)
            if (queue is CompanionHttpResult.Failure) return@withLock httpFailure(queue)
            val closed = supervisor.closeEndedSource(before.expected()) ?: return@withLock fail(CompanionDelivery.Uncertain, "receiver_eof_source_not_closed")
            val actual = closed.snapshot
            val sample = actual.position ?: return@withLock fail(CompanionDelivery.Uncertain, "receiver_eof_original_sample_unavailable")
            if (sample.positionMs != original.positionMs || sample.durationMs != original.durationMs ||
                (actual.context as? PlaybackContext.Ordinary)?.binding != original.binding)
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
                    OrdinaryHttpResult.Success(OrdinaryServiceEofDecision.CanonicalFact(value.receipt.receiptObject()))
                }
                is QueueBoundaryDecisionResult.AdvanceNormally -> {
                    lastReceipt = value.receipt
                    val decision = requireNotNull(sourceExecutor).consumeQueueBoundaryDecision(closed, value.decision, clock.deadline(request.expiresAt))
                        ?: return@withLock fail(CompanionDelivery.Uncertain, "receiver_eof_first_decision_not_admitted")
                    OrdinaryHttpResult.Success(OrdinaryServiceEofDecision.FirstNormalOwner(decision))
                }
                is QueueBoundaryDecisionResult.AwaitRuntime -> {
                    lastReceipt = value.receipt
                    pendingAllocation = requireNotNull(sourceExecutor).consumeQueueBoundaryDecision(closed, value.decision, clock.deadline(request.expiresAt))
                    // Canonical EOF remains known even when original fresh allocation authority was lost.
                    OrdinaryHttpResult.Success(OrdinaryServiceEofDecision.CanonicalFact(value.receipt.receiptObject()))
                }
            }
        }
    }

    /** The normal producer invokes only after forcing canonical source EOF closure. Facts alone supply no pending decision. */
    override suspend fun canonicalEofCommitted(fact: JsonObject) = serial.withLock {
        val decision = pendingAllocation ?: return@withLock
        pendingAllocation = null
        withContext(NonCancellable) {
            if (!current() || nowMillis() >= decision.deadlineMonotonicMillis || !fact.acceptedServiceEof(operationId)) return@withContext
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
                    val record = successor.enqueueFreshBoundary(value.authorization, captured, clock.deadline(value.authorization.permit.expiresAt)).await()
                    lastNativeRecord = record
                    if (record?.observedPacketJson == null) { fail(CompanionDelivery.Uncertain, "receiver_eof_target_unconfirmed"); return@withContext }
                    val recovered = recovered() ?: return@withContext
                    val observed = client.observeQueueBoundary(recovered, value.authorization.permit, record.observedPacketJson)
                    if (observed is CompanionHttpResult.Failure) { httpFailure(observed); return@withContext }
                    val receipt = (observed as CompanionHttpResult.Success).value
                    lastReceipt = receipt
                    if (!successor.confirmBoundaryStarted(record, receipt)) fail(CompanionDelivery.Uncertain, "receiver_eof_started_not_published")
                }
            }
        }
    }
    private suspend fun recovered(): RecoveredCompanionBoundary? {
        val result = client.recoverQueueBoundaries()
        if (result is CompanionHttpResult.Failure) { httpFailure(result); return null }
        return (result as CompanionHttpResult.Success).value.singleOrNull { it.operationId == operationId && it.original == original &&
            it.originalBytes().toString(Charsets.UTF_8) == originalJson } ?: run { fail(CompanionDelivery.Uncertain, "receiver_eof_original_facts_unavailable"); null }
    }
    private suspend fun factsOnly(): OrdinaryHttpResult<OrdinaryServiceEofDecision> {
        val recovered = recovered() ?: return fail(CompanionDelivery.Uncertain, "receiver_eof_original_facts_unavailable")
        return when (val result = client.queueBoundaryFacts(recovered)) {
            is CompanionHttpResult.Failure -> httpFailure(result)
            is CompanionHttpResult.Success -> { lastReceipt = result.value; OrdinaryHttpResult.Success(OrdinaryServiceEofDecision.CanonicalFact(result.value.receiptObject())) }
        }
    }
    private fun fail(delivery: CompanionDelivery, code: String): OrdinaryHttpResult.Failure = OrdinaryHttpResult.Failure(delivery, code = code).also { lastFailure = it }
    private fun httpFailure(value: CompanionHttpResult.Failure): OrdinaryHttpResult.Failure =
        OrdinaryHttpResult.Failure(value.delivery, value.status, value.code ?: value.reason.name).also { lastFailure = it }
}
