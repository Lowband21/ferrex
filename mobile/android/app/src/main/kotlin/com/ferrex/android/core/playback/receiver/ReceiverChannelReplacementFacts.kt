package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import com.ferrex.android.core.companion.RetiredChannelSourceReplacementFacts
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable

/** Both fields are forced in the same ORIGINAL metadata row; the legacy facts DTO has no outcome. */
@Serializable
internal data class ReceiverRetiredChannelReplacementFacts(val facts: RetiredCommandFacts, val outcome: ChannelStartOutcome?) {
    fun validate(original: ReceiverChannelReplacementRequest) {
        val capture = requireNotNull(original.factualCapture())
        require(facts.version == 1 && facts.authorityRetired && facts.requiresFreshSelection && facts.endpoint == RecoveredEndpoint.Receiver &&
            facts.originalAuthSessionId == original.scope.endpoint.serverAuthSessionId)
        if (outcome != null) require(outcome in channelNoLoadOutcomes && !facts.effectUnknown && facts.targetFailedBeforeEffect == null &&
            capture.matches(ChannelStartReply.Facts(facts.lastReceipt, outcome)))
        else {
            facts.validate()
            require(capture.matchesRetiredTarget(facts.lastReceipt, facts.targetFailedBeforeEffect))
        }
        validateKnownChannelTarget(original, facts.lastReceipt, outcome)
    }
    fun validate(original: ReceiverReplacementAuthorizationRequest) {
        val capture = requireNotNull(original.factualCapture())
        require(facts.version == 1 && facts.authorityRetired && facts.requiresFreshSelection && facts.endpoint == RecoveredEndpoint.Receiver &&
            facts.originalAuthSessionId == original.scope.endpoint.serverAuthSessionId)
        if (outcome != null) require(outcome in channelNoLoadOutcomes && !facts.effectUnknown && facts.targetFailedBeforeEffect == null &&
            capture.matches(ChannelStartReply.Facts(facts.lastReceipt, outcome)))
        else { facts.validate(); require(capture.matchesRetiredTarget(facts.lastReceipt, facts.targetFailedBeforeEffect)) }
        validateKnownOrdinaryReplacement(original, facts.lastReceipt, outcome)
    }

}
internal val channelNoLoadOutcomes = setOf(ChannelStartOutcome.Waiting, ChannelStartOutcome.Exhausted, ChannelStartOutcome.NeedsAttention)

/** Factual cold inventory path: no executable session or reconstructed predecessor is needed. */
internal suspend fun persistRetiredChannelReplacementFacts(store: ReceiverExecutionStore, scope: ReceiverExecutionScope,
    operationId: WireUuid, reply: RetiredChannelSourceReplacementFacts): ReceiverChannelReplacementRequest? = try {
    val original = store.read(scope).channelReplacements.single { it.operationId == operationId }
    val incoming = ReceiverRetiredChannelReplacementFacts(reply.facts, reply.outcome)
    val next = original.copy(retiredFacts = mergeRetiredChannelReplacementFacts(original, original.retiredFacts, incoming)).also { it.validate() }
    withContext(NonCancellable) { store.captureChannelReplacement(next) }
    next
} catch (_: Exception) { null }

private fun validateKnownChannelTarget(original: ReceiverChannelReplacementRequest, receipt: CommandReceipt, outcome: ChannelStartOutcome?) {
    original.firstResult?.let { first ->
        if (first.permitJson != null) require(receipt.executionId == connectedJson.decodeFromString<ExecutionPermit>(first.permitJson).executionId && outcome !in channelNoLoadOutcomes)
        else if (first.noLoadOutcome != null) require(outcome == first.noLoadOutcome && receipt.executionId == first.receipt().executionId)
        require(receipt.acceptedAt == first.receipt().acceptedAt && receipt.expiresAt == first.receipt().expiresAt)
    }
}
internal fun validateChannelReplacementCurrentFacts(original: ReceiverChannelReplacementRequest, facts: ChannelStartReply.Facts) {
    val source = connectedJson.decodeFromString<ExecutionPermit>(original.sourcePermitJson)
    if (source.action.channelManualNextContext(source.expected.context) != null) {
        require(facts.validFor(original.operationId, original.originalExpected, source.action))
        validateChannelSourceSuspension(source, original.originalExpected,
            connectedJson.decodeFromString(original.sourceClosureJson), facts.receipt)
        facts.targetFailedBeforeEffect?.let { require(it.expected == original.request().runtime.fence) }
    } else require(requireNotNull(original.factualCapture()).matches(facts))
    validateKnownChannelTarget(original, facts.receipt, facts.outcome)
}
internal fun mergeChannelReplacementCurrentFacts(original: ReceiverChannelReplacementRequest, old: ChannelStartReply.Facts?, incoming: ChannelStartReply.Facts): ChannelStartReply.Facts {
    validateChannelReplacementCurrentFacts(original, incoming)
    if (old == null) return incoming
    validateChannelReplacementCurrentFacts(original, old)
    require(old.receipt.executionId == incoming.receipt.executionId && old.receipt.acceptedAt == incoming.receipt.acceptedAt && old.receipt.expiresAt == incoming.receipt.expiresAt)
    if (old.receipt.sequence == incoming.receipt.sequence) require(old.receipt == incoming.receipt)
    if (old.outcome != null && incoming.outcome != null) require(old.outcome == incoming.outcome)
    if (old.targetFailedBeforeEffect != null && incoming.targetFailedBeforeEffect != null) require(old.targetFailedBeforeEffect == incoming.targetFailedBeforeEffect)
    return (if (incoming.receipt.sequence > old.receipt.sequence) incoming else old).copy(outcome = old.outcome ?: incoming.outcome,
        targetFailedBeforeEffect = old.targetFailedBeforeEffect ?: incoming.targetFailedBeforeEffect).also { validateChannelReplacementCurrentFacts(original, it) }
}
internal fun mergeRetiredChannelReplacementFacts(original: ReceiverChannelReplacementRequest, old: ReceiverRetiredChannelReplacementFacts?, incoming: ReceiverRetiredChannelReplacementFacts): ReceiverRetiredChannelReplacementFacts {
    incoming.validate(original)
    if (old == null) return incoming
    old.validate(original)
    require(old.facts.lastReceipt.executionId == incoming.facts.lastReceipt.executionId && old.facts.lastReceipt.acceptedAt == incoming.facts.lastReceipt.acceptedAt &&
        old.facts.lastReceipt.expiresAt == incoming.facts.lastReceipt.expiresAt)
    if (old.facts.lastReceipt.sequence == incoming.facts.lastReceipt.sequence) require(old.facts.lastReceipt == incoming.facts.lastReceipt)
    if (old.outcome != null && incoming.outcome != null) require(old.outcome == incoming.outcome)
    if (old.facts.targetFailedBeforeEffect != null && incoming.facts.targetFailedBeforeEffect != null) require(old.facts.targetFailedBeforeEffect == incoming.facts.targetFailedBeforeEffect)
    val latest = if (incoming.facts.lastReceipt.sequence > old.facts.lastReceipt.sequence) incoming.facts else old.facts
    return ReceiverRetiredChannelReplacementFacts(latest.copy(targetFailedBeforeEffect = old.facts.targetFailedBeforeEffect ?: incoming.facts.targetFailedBeforeEffect),
        old.outcome ?: incoming.outcome).also { it.validate(original) }
}

internal fun validateKnownOrdinaryReplacement(original: ReceiverReplacementAuthorizationRequest, receipt: CommandReceipt, outcome: ChannelStartOutcome?) {
    original.firstResult?.let { first ->
        require(receipt.acceptedAt == first.receipt().acceptedAt && receipt.expiresAt == first.receipt().expiresAt)
        if (first.permitJson != null) require(receipt.executionId == connectedJson.decodeFromString<ExecutionPermit>(first.permitJson).executionId && outcome !in channelNoLoadOutcomes)
        else require(outcome == first.noLoadOutcome && receipt.executionId == first.receipt().executionId)
    }
}
internal fun validateOrdinaryReplacementFacts(original: ReceiverReplacementAuthorizationRequest, facts: ChannelStartReply.Facts) {
    require(requireNotNull(original.factualCapture()).matches(facts))
    validateKnownOrdinaryReplacement(original, facts.receipt, facts.outcome)
}
internal fun mergeOrdinaryReplacementFacts(original: ReceiverReplacementAuthorizationRequest, old: ChannelStartReply.Facts?, incoming: ChannelStartReply.Facts): ChannelStartReply.Facts {
    validateOrdinaryReplacementFacts(original, incoming)
    if (old == null) return incoming
    validateOrdinaryReplacementFacts(original, old)
    require(old.receipt.executionId == incoming.receipt.executionId && old.receipt.acceptedAt == incoming.receipt.acceptedAt && old.receipt.expiresAt == incoming.receipt.expiresAt)
    if (old.receipt.sequence == incoming.receipt.sequence) require(old.receipt == incoming.receipt)
    if (old.outcome != null && incoming.outcome != null) require(old.outcome == incoming.outcome)
    if (old.targetFailedBeforeEffect != null && incoming.targetFailedBeforeEffect != null) require(old.targetFailedBeforeEffect == incoming.targetFailedBeforeEffect)
    return (if (incoming.receipt.sequence > old.receipt.sequence) incoming else old).copy(outcome = old.outcome ?: incoming.outcome,
        targetFailedBeforeEffect = old.targetFailedBeforeEffect ?: incoming.targetFailedBeforeEffect).also { validateOrdinaryReplacementFacts(original, it) }
}
/** A retired GET records facts in its original ordinary-Stop row; it never creates a target permit. */
internal suspend fun persistRetiredOrdinaryChannelReplacementFacts(store: ReceiverExecutionStore, scope: ReceiverExecutionScope,
    operationId: WireUuid, reply: RetiredChannelSourceReplacementFacts): ReceiverReplacementAuthorizationRequest? = try {
    val original = store.read(scope).replacementRequests.single { it.operationId == operationId }
    val incoming = ReceiverRetiredChannelReplacementFacts(reply.facts, reply.outcome).also { it.validate(original) }
    val previous = original.retiredFacts
    val merged = if (previous == null) incoming else {
        previous.validate(original)
        require(previous.facts.lastReceipt.executionId == incoming.facts.lastReceipt.executionId &&
            previous.facts.lastReceipt.acceptedAt == incoming.facts.lastReceipt.acceptedAt && previous.facts.lastReceipt.expiresAt == incoming.facts.lastReceipt.expiresAt)
        if (previous.facts.lastReceipt.sequence == incoming.facts.lastReceipt.sequence) require(previous.facts.lastReceipt == incoming.facts.lastReceipt)
        if (previous.outcome != null && incoming.outcome != null) require(previous.outcome == incoming.outcome)
        if (previous.facts.targetFailedBeforeEffect != null && incoming.facts.targetFailedBeforeEffect != null)
            require(previous.facts.targetFailedBeforeEffect == incoming.facts.targetFailedBeforeEffect)
        val latest = if (incoming.facts.lastReceipt.sequence > previous.facts.lastReceipt.sequence) incoming.facts else previous.facts
        ReceiverRetiredChannelReplacementFacts(latest.copy(targetFailedBeforeEffect = previous.facts.targetFailedBeforeEffect ?: incoming.facts.targetFailedBeforeEffect),
            previous.outcome ?: incoming.outcome).also { it.validate(original) }
    }
    val next = original.copy(retiredFacts = merged).also { it.validate() }
    withContext(NonCancellable) { store.captureReplacement(next) }
    next
} catch (_: Exception) { null }
