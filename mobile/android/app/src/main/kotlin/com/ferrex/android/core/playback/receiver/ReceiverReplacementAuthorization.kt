package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.playback.ordinary.OrdinaryTerminal
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*
import java.time.Duration
import java.time.Instant
import java.util.UUID

/** Original coupled HTTP body in the same journal; never a native permit or a cold replay capability. */
@Serializable
internal data class ReceiverReplacementAuthorizationRequest(
    val scope: ReceiverExecutionScope,
    val sourceScope: ReceiverExecutionScope,
    val operationId: WireUuid,
    val sourceExecutionId: WireUuid,
    val sourcePermitJson: String,
    val sourceClosureJson: String,
    val payloadDigest: String,
    val originalExpected: ExpectedPlayback,
    val body: String,
    val localMutationSequence: Long,
    val firstResult: ReceiverReplacementFirstResult? = null,
    val retirement: ReceiverReplacementMetadataRetirement? = null,
) {
    fun request() = connectedJson.decodeFromString<AuthorizeOrdinaryReplacement>(body)
    fun validate() {
        require(body.toByteArray().size in 1..131072 && sourcePermitJson.toByteArray().size in 1..131072 &&
            sourceClosureJson.toByteArray().size in 1..131072 && payloadDigest.isNotBlank() && payloadDigest.length <= 256 && localMutationSequence >= 0)
        require(sourceScope.endpoint == scope.endpoint && sourceScope.incarnation == scope.incarnation && sourceScope.controlEpoch == scope.controlEpoch)
        val permit = connectedJson.decodeFromString<ExecutionPermit>(sourcePermitJson)
        val closure = connectedJson.decodeFromString<ReceiverOrdinarySourceClosure>(sourceClosureJson)
        val request = request()
        require(permit.operationId == operationId && permit.executionId == sourceExecutionId && permit.ordinarySourceQuiesce())
        require(originalExpected.fence == permit.expected.fence && originalExpected.context == permit.expected.context &&
            originalExpected.snapshotSequence in 1..permit.expected.snapshotSequence)
        require(request.version == 1 && request.sourceExecutionId == sourceExecutionId && closure.source_execution_id == sourceExecutionId &&
            request.sourceSnapshot == closure.source_snapshot && request.sourceSnapshot.fence == permit.expected.fence &&
            request.sourceSnapshot.context == permit.expected.context && request.sourceSnapshot.sequence > permit.expected.snapshotSequence &&
            request.sourceSnapshot.state in setOf(RuntimeState.Paused, RuntimeState.Ended))
        request.sourceSnapshot.validate(); request.runtime.validate()
        val sample = requireNotNull(request.sourceSnapshot.position)
        require(closure.stopped.binding == (permit.expected.context as PlaybackContext.Ordinary).binding &&
            closure.stopped.terminal == OrdinaryTerminal.Stop && closure.stopped.localEngineGeneration > 0 && closure.stopped.eventSequence > 0 &&
            closure.stopped.positionMs == sample.positionMs && closure.stopped.durationMs == sample.durationMs)
        // The original watch reporter counters and native sample watermark have distinct owners.
        require(request.stopped == buildJsonObject { put("kind", "ordinary"); put("request", connectedJson.encodeToJsonElement(closure.stopped)) })
        require(request.closedExecutor.witnessId == scope.predecessorClosureWitness && request.closedExecutor.dispatchBarrier > 0 &&
            request.closedExecutor.dispatchBarrier == request.closedExecutor.drainedThrough && UUID.fromString(request.closedExecutor.witnessId.value).version() == 7)
        val stamp = UUID.fromString(request.requestId.value)
        require(stamp.version() == 7 && stamp.variant() == 2 && Duration.between(Instant.ofEpochMilli(stamp.mostSignificantBits ushr 16),
            Instant.parse(request.issuedAt)).toMillis() in -1000..1000)
        require(request.runtime.context == null && request.runtime.position == null && request.runtime.state == RuntimeState.Idle &&
            request.runtime.fence.incarnation == scope.incarnation && request.runtime.fence.controlEpoch == scope.controlEpoch &&
            request.runtime.fence.localGeneration > request.sourceSnapshot.fence.localGeneration && request.runtime.sequence > request.sourceSnapshot.sequence &&
            ContextKind.Ordinary in request.runtime.capabilities.contexts && ActionKind.PlaySelected in request.runtime.capabilities.actions)
        require(request.validFor(permit)) // The admitted Companion predicate consumes these same retained native/watch facts.
        firstResult?.validate(this, permit)
        retirement?.validate(this)
    }
}

/** Original first response retained as facts, never a constructor for a fresh/cold execution capability. */
@Serializable
internal data class ReceiverReplacementFirstResult(val permitJson: String, val receiptJson: String) {
    fun validate(original: ReceiverReplacementAuthorizationRequest, source: ExecutionPermit) {
        require(permitJson.toByteArray().size in 1..131072 && receiptJson.toByteArray().size in 1..131072)
        val permit = connectedJson.decodeFromString<ExecutionPermit>(permitJson)
        val receipt = connectedJson.decodeFromString<CommandReceipt>(receiptJson)
        val prepared = permit.prepared as? PreparedPlayback.Ordinary ?: error("Original Prepared is required")
        prepared.validateIssued()
        require(permit.operationId == original.operationId && permit.executionId != source.executionId && permit.action == source.action &&
            permit.expected == original.request().runtime.expected() && prepared.matchesCommand(permit.action, ReceiverAuthorizationKind.OrdinaryReplacement,
                original.originalExpected, original.scope.endpoint))
        require(receipt.version == 1 && receipt.sequence > 0 && receipt.operationId == permit.operationId && receipt.executionId == permit.executionId &&
            receipt.expected == original.originalExpected && receipt.action == permit.action && receipt.execution == Execution.Authorized &&
            receipt.reason == "replacement_source_closed_before_load" && receipt.observed == null)
        Instant.parse(permit.expiresAt)
    }
}

/** Original target never admitted to this native inventory; its own positive closure remains distinct from the source. */
@Serializable
internal data class ReceiverReplacementMetadataRetirement(val body: String, val facts: RetiredReceiverFacts? = null) {
    fun request() = connectedJson.decodeFromString<RetireReceiverCommand>(body)
    fun validate(original: ReceiverReplacementAuthorizationRequest) {
        require(body.toByteArray().size in 1..65536)
        val permit = connectedJson.decodeFromString<ExecutionPermit>(requireNotNull(original.firstResult).permitJson)
        val request = request()
        val source = original.request().closedExecutor
        require(request.version == 1 && boundaryIdentityValid(request.requestId, request.issuedAt) &&
            request.originalAuthSessionId == original.scope.endpoint.serverAuthSessionId && request.executionId == permit.executionId && request.expected == permit.expected.fence &&
            UUID.fromString(request.quiescence.witnessId.value).version() == 7 && request.quiescence.dispatchBarrier >= 0 &&
            request.quiescence.dispatchBarrier == request.quiescence.drainedThrough && request.quiescence.witnessId != source.witnessId &&
            request.quiescence.executorInstanceId != source.executorInstanceId)
        facts?.let { validateFacts(original, it) }
    }
    fun validateFacts(original: ReceiverReplacementAuthorizationRequest, value: RetiredReceiverFacts) {
        value.validate()
        val permit = connectedJson.decodeFromString<ExecutionPermit>(requireNotNull(original.firstResult).permitJson)
        val request = request()
        val receipt = value.receipt
        require(value.operationId == original.operationId && value.requestId == request.requestId && value.witnessId == request.quiescence.witnessId &&
            receipt.version == 1 && receipt.sequence > 0 && receipt.executionId == permit.executionId && receipt.expected == original.originalExpected && receipt.action == permit.action &&
            receipt.execution !in setOf(Execution.Observed, Execution.FailedBeforeEffect))
        value.targetFailedBeforeEffect?.let { require(it.executionId == permit.executionId && it.expected == permit.expected.fence) }
    }
}

internal fun mergeReplacementMetadataFacts(original: ReceiverReplacementAuthorizationRequest, old: RetiredReceiverFacts?, incoming: RetiredReceiverFacts): RetiredReceiverFacts {
    val retirement = requireNotNull(original.retirement)
    retirement.validateFacts(original, incoming)
    if (old == null) return incoming
    retirement.validateFacts(original, old)
    if (old.receipt.sequence == incoming.receipt.sequence) require(old.receipt == incoming.receipt)
    if (old.targetFailedBeforeEffect != null && incoming.targetFailedBeforeEffect != null) require(old.targetFailedBeforeEffect == incoming.targetFailedBeforeEffect)
    return incoming.copy(receipt = if (incoming.receipt.sequence > old.receipt.sequence) incoming.receipt else old.receipt,
        targetFailedBeforeEffect = old.targetFailedBeforeEffect ?: incoming.targetFailedBeforeEffect).also { retirement.validateFacts(original, it) }
}
