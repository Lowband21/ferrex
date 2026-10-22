package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.companion.CompanionChannelSourceTargetCapture
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*
import java.time.Instant

/** Actual nonterminal Channel reporter packet, distinct from Ordinary Stop and paired transfer. */
@Serializable
internal data class ReceiverChannelSourceClosure(val sourceExecutionId: WireUuid, val sourceSnapshot: ReceiverSnapshot,
    val checkpoint: JsonElement)
internal class ReceiverClosedChannelSource internal constructor(val closed: ReceiverExecutorDrain, val record: ReceiverExecutionRecord,
    val source: ReceiverChannelSourceClosure)
internal enum class ReceiverChannelCheckpointPurpose { Transfer, SelectedNow, ManualNext }

internal fun Action.channelManualNextContext(context: PlaybackContext?): ContextKind? = when {
    this == Action.NextItem && context is PlaybackContext.FiniteChannel -> ContextKind.FiniteChannel
    this == Action.NextTurn && context is PlaybackContext.PersonalChannel -> ContextKind.PersonalChannel
    else -> null
}

internal fun ExecutionPermit.channelSourceQuiesce(): Boolean = prepared == null && expected.context.isChannelSource() &&
    ((action as? Action.PlaySelected)?.placement == Placement.Now || action.channelManualNextContext(expected.context) != null)

/** Read-only common fields; the exact purpose-specific wire body is retained and validated separately. */
internal data class ReceiverChannelReplacementPacket(val version: Int, val requestId: WireUuid, val issuedAt: String,
    val sourceExecutionId: WireUuid, val expectedQueueRevision: Long, val sourceSnapshot: ReceiverSnapshot,
    val closedExecutor: RetiredExecutorQuiescence, val checkpoint: JsonElement, val runtime: ReceiverSnapshot)
internal fun readChannelReplacementPacket(action: Action, body: String): ReceiverChannelReplacementPacket =
    if (action == Action.NextItem || action == Action.NextTurn) connectedJson.decodeFromString<AuthorizeChannelNext>(body).let {
        ReceiverChannelReplacementPacket(it.version, it.requestId, it.issuedAt, it.sourceExecutionId, it.expectedQueueRevision,
            it.sourceSnapshot, it.closedExecutor, it.observation, it.runtime)
    } else connectedJson.decodeFromString<AuthorizeChannelSourceReplacement>(body).let {
        ReceiverChannelReplacementPacket(it.version, it.requestId, it.issuedAt, it.sourceExecutionId, it.expectedQueueRevision,
            it.sourceSnapshot, it.closedExecutor, it.checkpoint, it.runtime)
    }
private fun validChannelReplacementPacket(source: ExecutionPermit, body: String): Boolean =
    if (source.action.channelManualNextContext(source.expected.context) != null) connectedJson.decodeFromString<AuthorizeChannelNext>(body).validFor(source)
    else connectedJson.decodeFromString<AuthorizeChannelSourceReplacement>(body).validFor(source)

/** Same native journal, exact second POST and first response; descriptive bytes never reconstruct Fresh. */
@Serializable
internal data class ReceiverChannelReplacementRequest(val scope: ReceiverExecutionScope, val sourceScope: ReceiverExecutionScope,
    val operationId: WireUuid, val sourceExecutionId: WireUuid, val sourcePermitJson: String, val sourceClosureJson: String,
    val payloadDigest: String, val originalExpected: ExpectedPlayback, val body: String, val localMutationSequence: Long,
    val firstResult: ReceiverChannelReplacementFirstResult? = null, val sourceSettledReceipt: CommandReceipt? = null,
    val retirement: ReceiverChannelReplacementRetirement? = null, val queueRejected: Boolean = false,
    val rejectedBodies: List<String> = emptyList(), val currentFacts: ChannelStartReply.Facts? = null,
    val retiredFacts: ReceiverRetiredChannelReplacementFacts? = null, val retiredSourceSettled: Boolean = false) {
    fun request() = readChannelReplacementPacket(connectedJson.decodeFromString<ExecutionPermit>(sourcePermitJson).action, body)
    fun factualCapture(): CompanionChannelSourceTargetCapture? = CompanionChannelSourceTargetCapture.fromCaptured(scope.endpoint.serverOrigin,
        scope.endpoint.serverAuthSessionId, originalExpected, sourcePermitJson, body)
    fun sameIntent(other: ReceiverChannelReplacementRequest): Boolean = copy(firstResult = other.firstResult,
        sourceSettledReceipt = other.sourceSettledReceipt, retirement = other.retirement, queueRejected = other.queueRejected,
        currentFacts = other.currentFacts, retiredFacts = other.retiredFacts, retiredSourceSettled = other.retiredSourceSettled) == other
    fun refreshSelectedQueueCas(requestId: WireUuid, issuedAt: String, revision: Long): String {
        require(connectedJson.decodeFromString<ExecutionPermit>(sourcePermitJson).action is Action.PlaySelected)
        return connectedJson.encodeToString(AuthorizeChannelSourceReplacement.serializer(),
            connectedJson.decodeFromString<AuthorizeChannelSourceReplacement>(body).copy(requestId = requestId, issuedAt = issuedAt, expectedQueueRevision = revision))
    }
    fun validate() {
        require(body.toByteArray().size in 1..131072 && sourcePermitJson.toByteArray().size in 1..131072 &&
            sourceClosureJson.toByteArray().size in 1..131072 && payloadDigest.isNotBlank() && payloadDigest.length <= 256 && localMutationSequence >= 0)
        require(sourceScope.endpoint == scope.endpoint && sourceScope.incarnation == scope.incarnation && sourceScope.controlEpoch == scope.controlEpoch)
        val source = connectedJson.decodeFromString<ExecutionPermit>(sourcePermitJson)
        val closure = connectedJson.decodeFromString<ReceiverChannelSourceClosure>(sourceClosureJson)
        val packet = request()
        require(source.operationId == operationId && source.executionId == sourceExecutionId && source.channelSourceQuiesce() &&
            source.expected.fence == originalExpected.fence && source.expected.context == originalExpected.context &&
            packet.sourceSnapshot.reachesExpectedCursor(originalExpected.snapshotSequence, source.expected.snapshotSequence))
        require(validChannelReplacementPacket(source, body) && packet.sourceSnapshot == closure.sourceSnapshot && packet.checkpoint == closure.checkpoint &&
            closure.sourceExecutionId == sourceExecutionId && packet.sourceSnapshot.advancesExpectedCursor(source.expected.snapshotSequence) &&
            packet.closedExecutor.witnessId == scope.predecessorClosureWitness && packet.closedExecutor.dispatchBarrier > 0 &&
            packet.runtime.fence.incarnation == scope.incarnation && packet.runtime.fence.controlEpoch == scope.controlEpoch)
        firstResult?.validate(this)
        require(rejectedBodies.size <= 32 && rejectedBodies.distinct().size == rejectedBodies.size && body !in rejectedBodies &&
            (!queueRejected || firstResult == null && sourceSettledReceipt == null && retirement == null))
        rejectedBodies.forEach { raw ->
            require(raw.toByteArray().size in 1..131072)
            val rejected = readChannelReplacementPacket(source.action, raw)
            require(validChannelReplacementPacket(source, raw) && rejected.requestId != packet.requestId &&
                rejected.copy(requestId = packet.requestId, issuedAt = packet.issuedAt, expectedQueueRevision = packet.expectedQueueRevision) == packet)
        }
        sourceSettledReceipt?.let { receipt ->
            validateChannelSourceSuspension(source, originalExpected, closure, receipt)
            require(firstResult != null && firstResult.receipt() == receipt)
        }
        retirement?.validate(this)
        currentFacts?.let { validateChannelReplacementCurrentFacts(this, it) }
        retiredFacts?.validate(this)
        require(!retiredSourceSettled || retiredFacts != null)
    }
}

@Serializable
internal data class ReceiverChannelReplacementFirstResult(val receiptJson: String, val permitJson: String? = null,
    val noLoadOutcome: ChannelStartOutcome? = null, val targetFailedBeforeEffect: ReplacementTargetBeforeEffect? = null) {
    fun receipt() = connectedJson.decodeFromString<CommandReceipt>(receiptJson)
    fun validate(original: ReceiverChannelReplacementRequest) {
        require(receiptJson.toByteArray().size in 1..131072)
        val receipt = receipt()
        val source = connectedJson.decodeFromString<ExecutionPermit>(original.sourcePermitJson)
        val closure = connectedJson.decodeFromString<ReceiverChannelSourceClosure>(original.sourceClosureJson)
        validateChannelSourceSuspension(source, original.originalExpected, closure, receipt)
        if (permitJson == null) require(ChannelStartReply.Facts(receipt, noLoadOutcome, targetFailedBeforeEffect).validFor(original.operationId,
            original.originalExpected, source.action))
        else {
            require(permitJson.toByteArray().size in 1..131072 && noLoadOutcome == null && targetFailedBeforeEffect == null)
            val permit = connectedJson.decodeFromString<ExecutionPermit>(permitJson)
            val selected = source.action as? Action.PlaySelected
            val next = source.action.channelManualNextContext(source.expected.context) != null
            require(permit.operationId == original.operationId && permit.executionId != source.executionId && permit.action == source.action &&
                permit.expected == original.request().runtime.expected() && receipt.executionId == permit.executionId &&
                receipt.execution == Execution.Authorized && receipt.observed == null && receipt.reason ==
                if (next) "canonical_channel_next_after_native_closure" else "channel_source_suspended_before_load")
            requireNotNull(permit.prepared).also {
                it.validateIssued()
                if (next) require(it.validForChannelNext(source.expected.context)) else {
                    require(it.matchesSelected(requireNotNull(selected)))
                    if (it is PreparedPlayback.Ordinary) require(it.validFor(selected.target as StartTarget.OrdinaryMedia, original.scope.endpoint.clientDeviceId.value))
                }
            }
            require(Instant.parse(permit.expiresAt) > Instant.parse(original.request().issuedAt))
        }
    }
}

internal fun validateChannelSourceSuspension(source: ExecutionPermit, original: ExpectedPlayback, closure: ReceiverChannelSourceClosure,
    receipt: CommandReceipt) {
    require(source.channelSourceQuiesce() && closure.sourceExecutionId == source.executionId &&
        closure.sourceSnapshot.fence == source.expected.fence && closure.sourceSnapshot.context == source.expected.context &&
        closure.sourceSnapshot.state == RuntimeState.Paused && closure.sourceSnapshot.position != null &&
        receipt.version == 1 && receipt.sequence > 0 && receipt.operationId == source.operationId && receipt.expected == original && receipt.action == source.action)
    val next = source.action.channelManualNextContext(source.expected.context) != null
    val accepted = if (next) setOf("canonical_channel_next_after_native_closure", "channel_started_load_failed_before_effect", "channel_started_load_unconfirmed")
        else channelSourceReplacementReasons
    val noLoadReason = if (next) "canonical_channel_next_after_native_closure" else "channel_source_suspended_target_no_load"
    require((receipt.reason in accepted && receipt.execution in setOf(Execution.Authorized, Execution.Unknown, Execution.Observed) &&
        receipt.executionId != null && receipt.executionId != source.executionId) ||
        (receipt.reason == noLoadReason && receipt.execution == Execution.Observed && receipt.observed == null &&
            (receipt.executionId == null || receipt.executionId == source.executionId)))
}

@Serializable
internal data class ReceiverChannelReplacementRetirement(val body: String, val facts: RetiredReceiverFacts? = null,
    val knownReceiptJson: String? = null) {
    fun request() = connectedJson.decodeFromString<RetireReceiverCommand>(body)
    private fun target(original: ReceiverChannelReplacementRequest): Pair<WireUuid, ReceiverFence> {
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
    fun validate(original: ReceiverChannelReplacementRequest) {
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
    fun validateFacts(original: ReceiverChannelReplacementRequest, facts: RetiredReceiverFacts) {
        facts.validate(); val packet = request()
        val (executionId, expected) = target(original)
        val action = connectedJson.decodeFromString<ExecutionPermit>(original.sourcePermitJson).action
        require(facts.operationId == original.operationId && facts.requestId == packet.requestId && facts.witnessId == packet.quiescence.witnessId &&
            facts.receipt.expected == original.originalExpected && facts.receipt.action == action && facts.receipt.executionId == executionId &&
            facts.receipt.execution !in setOf(Execution.Observed, Execution.FailedBeforeEffect))
        facts.targetFailedBeforeEffect?.let { require(it.executionId == executionId && it.expected == expected) }
    }
}

internal fun mergeChannelReplacement(old: ReceiverChannelReplacementRequest?, next: ReceiverChannelReplacementRequest): ReceiverChannelReplacementRequest {
    next.validate(); if (old == null) return next
    if (old.body != next.body) {
        require(old.queueRejected && old.firstResult == null && old.sourceSettledReceipt == null && old.retirement == null &&
            !next.queueRejected && next.firstResult == null && next.sourceSettledReceipt == null && next.retirement == null &&
            next.rejectedBodies == old.rejectedBodies + old.body &&
            old.copy(body = next.body, queueRejected = false, rejectedBodies = next.rejectedBodies) == next)
        return next
    }
    require(old.copy(firstResult = next.firstResult, sourceSettledReceipt = next.sourceSettledReceipt, retirement = next.retirement,
        queueRejected = next.queueRejected, currentFacts = next.currentFacts, retiredFacts = next.retiredFacts,
        retiredSourceSettled = next.retiredSourceSettled) == next && (!old.queueRejected || next.queueRejected) &&
        (!old.retiredSourceSettled || next.retiredSourceSettled))
    require(old.firstResult == null || old.firstResult == next.firstResult)
    require(old.sourceSettledReceipt == null || old.sourceSettledReceipt == next.sourceSettledReceipt)
    old.currentFacts?.let { require(next.currentFacts != null && mergeChannelReplacementCurrentFacts(next, it, next.currentFacts) == next.currentFacts) }
    old.retiredFacts?.let { require(next.retiredFacts != null && mergeRetiredChannelReplacementFacts(next, it, next.retiredFacts) == next.retiredFacts) }
    old.retirement?.let { prior ->
        require(next.retirement != null && prior.body == next.retirement.body && prior.knownReceiptJson == next.retirement.knownReceiptJson)
        prior.facts?.let { require(next.retirement.facts != null && mergeChannelReplacementRetiredFacts(next, it, next.retirement.facts) == next.retirement.facts) }
    }
    return next
}
internal fun mergeChannelReplacementRetiredFacts(original: ReceiverChannelReplacementRequest, old: RetiredReceiverFacts?, incoming: RetiredReceiverFacts): RetiredReceiverFacts {
    val retirement = requireNotNull(original.retirement); retirement.validateFacts(original, incoming)
    if (old == null) return incoming
    retirement.validateFacts(original, old)
    if (incoming.receipt.sequence == old.receipt.sequence) require(incoming.receipt == old.receipt)
    if (old.targetFailedBeforeEffect != null && incoming.targetFailedBeforeEffect != null) require(old.targetFailedBeforeEffect == incoming.targetFailedBeforeEffect)
    return incoming.copy(receipt = if (incoming.receipt.sequence > old.receipt.sequence) incoming.receipt else old.receipt,
        targetFailedBeforeEffect = old.targetFailedBeforeEffect ?: incoming.targetFailedBeforeEffect).also { retirement.validateFacts(original, it) }
}
