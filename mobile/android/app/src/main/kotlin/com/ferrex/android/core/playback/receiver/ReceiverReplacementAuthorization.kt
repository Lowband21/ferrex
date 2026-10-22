package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.companion.CompanionChannelSourceTargetCapture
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
    val sourceSettledReceipt: CommandReceipt? = null,
    val currentFacts: ChannelStartReply.Facts? = null,
    val retiredFacts: ReceiverRetiredChannelReplacementFacts? = null,
) {
    fun sameIntent(other: ReceiverReplacementAuthorizationRequest) = copy(firstResult = other.firstResult, retirement = other.retirement,
        sourceSettledReceipt = other.sourceSettledReceipt, currentFacts = other.currentFacts, retiredFacts = other.retiredFacts) == other
    fun factualCapture(): CompanionChannelSourceTargetCapture? = CompanionChannelSourceTargetCapture.fromOrdinaryCaptured(
        scope.endpoint.serverOrigin, scope.endpoint.serverAuthSessionId, originalExpected, sourcePermitJson, body)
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
            request.sourceSnapshot.reachesExpectedCursor(originalExpected.snapshotSequence, permit.expected.snapshotSequence))
        require(request.version == 1 && request.sourceExecutionId == sourceExecutionId && closure.source_execution_id == sourceExecutionId &&
            request.sourceSnapshot == closure.source_snapshot && request.sourceSnapshot.fence == permit.expected.fence &&
            request.sourceSnapshot.context == permit.expected.context && request.sourceSnapshot.advancesExpectedCursor(permit.expected.snapshotSequence) &&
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
            ((permit.action as? Action.PlaySelected)?.target?.contextKind() ?: ContextKind.Ordinary) in request.runtime.capabilities.contexts && ActionKind.PlaySelected in request.runtime.capabilities.actions)
        require(request.validFor(permit)) // The admitted Companion predicate consumes these same retained native/watch facts.
        firstResult?.validate(this, permit)
        sourceSettledReceipt?.let { require(firstResult?.receipt() == it || currentFacts?.receipt == it || retiredFacts?.facts?.lastReceipt == it)
            validateOrdinarySourceSettlement(sourceExecutionId, originalExpected, it,
                if (firstResult?.receipt() == it) firstResult.noLoadOutcome else if (currentFacts?.receipt == it) currentFacts.outcome.takeIf { outcome -> outcome in channelNoLoadOutcomes }
                else retiredFacts?.outcome) }
        currentFacts?.let { validateOrdinaryReplacementFacts(this, it) }
        retiredFacts?.validate(this)
        retirement?.validate(this)
    }
}

/** Original first response retained as facts, never a constructor for a fresh/cold execution capability. */
@Serializable
internal data class ReceiverReplacementFirstResult(val permitJson: String?, val receiptJson: String,
    val noLoadOutcome: ChannelStartOutcome? = null) {
    fun receipt() = connectedJson.decodeFromString<CommandReceipt>(receiptJson)
    fun validate(original: ReceiverReplacementAuthorizationRequest, source: ExecutionPermit) {
        require(receiptJson.toByteArray().size in 1..131072)
        val receipt = receipt()
        require(receipt.operationId == original.operationId && receipt.action == source.action)
        validateOrdinarySourceSettlement(source.executionId, original.originalExpected, receipt, noLoadOutcome)
        if (permitJson == null) {
            require(source.action.channelStartContext() != null && noLoadOutcome.ordinaryReplacementNoLoadReason() != null &&
                ChannelStartReply.Facts(receipt, noLoadOutcome).validFor(original.operationId, original.originalExpected, source.action))
            return
        }
        require(permitJson.toByteArray().size in 1..131072 && noLoadOutcome == null)
        val permit = connectedJson.decodeFromString<ExecutionPermit>(permitJson)
        val prepared = requireNotNull(permit.prepared)
        prepared.validateIssued()
        require(permit.operationId == original.operationId && permit.executionId != source.executionId && permit.action == source.action &&
            permit.expected == original.request().runtime.expected() && prepared.matchesCommand(permit.action, ReceiverAuthorizationKind.OrdinaryReplacement,
                original.originalExpected, original.scope.endpoint))
        require(receipt.executionId == permit.executionId && receipt.action == permit.action && receipt.execution == Execution.Authorized &&
            receipt.reason == "replacement_source_closed_before_load" && receipt.observed == null)
        Instant.parse(permit.expiresAt)
    }
}

/** A typed canonical no-load is the only source Stop fact allowed without a native Started witness. */
internal fun validateOrdinarySourceSettlement(sourceExecutionId: WireUuid, expected: ExpectedPlayback, receipt: CommandReceipt,
    noLoadOutcome: ChannelStartOutcome? = null) {
    require(receipt.version == 1 && receipt.sequence > 0 && receipt.expected == expected && expected.context is PlaybackContext.Ordinary)
    if (noLoadOutcome != null) {
        require(receipt.action.channelStartContext() != null && noLoadOutcome.ordinaryReplacementNoLoadReason() != null &&
            receipt.reason == noLoadOutcome.ordinaryReplacementNoLoadReason() && receipt.executionId in setOf(null, sourceExecutionId) &&
            ChannelStartReply.Facts(receipt, noLoadOutcome).validFor(receipt.operationId, expected, receipt.action))
    } else require(receipt.executionId != null && receipt.executionId != sourceExecutionId && receipt.reason in ordinaryReplacementReasons &&
        receipt.execution in setOf(Execution.Authorized, Execution.Unknown, Execution.Observed) && receipt.observedWitnessPresent())
}

/** Original target never admitted to this native inventory; its own positive closure remains distinct from the source. */
@Serializable
internal data class ReceiverReplacementMetadataRetirement(val body: String, val facts: RetiredReceiverFacts? = null,
    val knownReceiptJson: String? = null) {
    fun request() = connectedJson.decodeFromString<RetireReceiverCommand>(body)
    private fun target(original: ReceiverReplacementAuthorizationRequest): Pair<WireUuid, ReceiverFence> {
        require(original.firstResult?.noLoadOutcome !in channelNoLoadOutcomes && original.currentFacts?.outcome !in channelNoLoadOutcomes &&
            original.retiredFacts?.outcome !in channelNoLoadOutcomes)
        val permit = original.firstResult?.permitJson?.let { connectedJson.decodeFromString<ExecutionPermit>(it) }
        val anchors = listOfNotNull(original.currentFacts?.receipt, original.retiredFacts?.facts?.lastReceipt, original.firstResult?.receipt())
        require(anchors.none { it.execution == Execution.Observed || it.observed != null })
        val known = knownReceiptJson?.let { raw ->
            require(raw.toByteArray().size in 1..131072)
            connectedJson.decodeFromString<CommandReceipt>(raw).also { receipt ->
                require(receipt.version == 1 && receipt.sequence > 0 && receipt.observed == null &&
                    receipt.execution !in setOf(Execution.Observed, Execution.FailedBeforeEffect) && anchors.any { anchor ->
                    receipt.operationId == anchor.operationId && receipt.executionId == anchor.executionId && receipt.expected == anchor.expected &&
                        receipt.action == anchor.action && receipt.acceptedAt == anchor.acceptedAt && receipt.expiresAt == anchor.expiresAt &&
                        receipt.sequence <= anchor.sequence
                })
            }
        }
        val execution = permit?.executionId ?: requireNotNull(known?.executionId)
        require(execution != original.sourceExecutionId && (known == null || known.executionId == execution))
        return execution to original.request().runtime.fence
    }
    fun validate(original: ReceiverReplacementAuthorizationRequest) {
        require(body.toByteArray().size in 1..65536)
        val (executionId, expected) = target(original)
        val packet = request(); val source = original.request().closedExecutor
        require(packet.version == 1 && boundaryIdentityValid(packet.requestId, packet.issuedAt) &&
            packet.originalAuthSessionId == original.scope.endpoint.serverAuthSessionId && packet.executionId == executionId &&
            packet.expected == expected && packet.quiescence.witnessId != source.witnessId &&
            packet.quiescence.executorInstanceId != source.executorInstanceId && java.util.UUID.fromString(packet.quiescence.witnessId.value).version() == 7 &&
            packet.quiescence.dispatchBarrier >= 0 && packet.quiescence.dispatchBarrier == packet.quiescence.drainedThrough)
        facts?.let { validateFacts(original, it) }
    }
    fun validateFacts(original: ReceiverReplacementAuthorizationRequest, facts: RetiredReceiverFacts) {
        facts.validate(); val packet = request()
        val (executionId, expected) = target(original)
        val action = connectedJson.decodeFromString<ExecutionPermit>(original.sourcePermitJson).action
        require(facts.operationId == original.operationId && facts.requestId == packet.requestId && facts.witnessId == packet.quiescence.witnessId &&
            facts.receipt.expected == original.originalExpected && facts.receipt.action == action && facts.receipt.executionId == executionId &&
            facts.receipt.execution !in setOf(Execution.Observed, Execution.FailedBeforeEffect))
        facts.targetFailedBeforeEffect?.let { require(it.executionId == executionId && it.expected == expected) }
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
