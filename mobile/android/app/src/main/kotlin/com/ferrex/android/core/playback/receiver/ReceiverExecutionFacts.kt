package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.serialization.Serializable
import java.time.Duration
import java.time.Instant
import java.util.UUID

/** Server certainty remains distinct from this record's native dispatch/completion inventory. */
@Serializable
internal data class ReceiverServerExecutionFacts(val receipt: CommandReceipt,
    val targetFailedBeforeEffect: ReplacementTargetBeforeEffect? = null, val authorityRetired: Boolean = false)

internal data class ReceiverRetirementSubmission(val endpoint: ReceiverEndpointIdentity, val permit: ExecutionPermit,
    val originalExpected: ExpectedPlayback, val body: String, val nativeBeforeEffect: Boolean)

internal fun validateReceiverFacts(record: ReceiverExecutionRecord, facts: ReceiverServerExecutionFacts) {
    require(record.authorizationKind in setOf(ReceiverAuthorizationKind.Standard, ReceiverAuthorizationKind.OrdinaryReplacement,
        ReceiverAuthorizationKind.ChannelSource, ReceiverAuthorizationKind.ChannelReplacement))
    val permit = connectedJson.decodeFromString<ExecutionPermit>(record.permitJson)
    val originalExpected = requireNotNull(record.originalExpected) { "Original delivery identity is unavailable" }
    val receipt = facts.receipt
    require(receipt.version == 1 && receipt.sequence > 0 && receipt.operationId == record.operationId && receipt.executionId == record.executionId &&
        receipt.action == permit.action && receipt.expected == originalExpected && receipt.observedWitnessPresent())
    if (record.stage == ReceiverExecutionStage.RetiredBeforeDispatch) require(receipt.execution != Execution.Observed)
    record.observedPacketJson?.let { captured ->
        require(receipt.execution != Execution.FailedBeforeEffect)
        if (receipt.execution == Execution.Observed) require(receipt.observed == connectedJson.decodeFromString<ReceiverObservedPacket>(captured).effect)
    }
    if (record.authorizationKind in setOf(ReceiverAuthorizationKind.OrdinaryReplacement, ReceiverAuthorizationKind.ChannelReplacement)) require(receipt.execution != Execution.FailedBeforeEffect)
    facts.targetFailedBeforeEffect?.let { target ->
        target.validateFor(receipt)
        val canonicalTarget = record.authorizationKind == ReceiverAuthorizationKind.Standard && permit.prepared != null &&
            (permit.action as? Action.PlaySelected)?.let { selected -> selected.placement == Placement.Now &&
                (selected.channelStartContext() != null || selected.target is StartTarget.OrdinaryMedia && selected.target.intent == StartIntent.Resume) } == true
        require((record.authorizationKind in setOf(ReceiverAuthorizationKind.OrdinaryReplacement, ReceiverAuthorizationKind.ChannelReplacement) || canonicalTarget) &&
            receipt.execution != Execution.FailedBeforeEffect && target.executionId == record.executionId &&
            target.expected == permit.expected.fence && record.observedPacketJson == null)
    }
}
internal fun mergeReceiverFacts(record: ReceiverExecutionRecord, old: ReceiverServerExecutionFacts?, incoming: ReceiverServerExecutionFacts): ReceiverServerExecutionFacts {
    validateReceiverFacts(record, incoming)
    if (old == null) return incoming
    validateReceiverFacts(record, old)
    if (incoming.receipt.sequence == old.receipt.sequence) require(incoming.receipt == old.receipt) { "Same receipt sequence changed" }
    if (old.targetFailedBeforeEffect != null && incoming.targetFailedBeforeEffect != null)
        require(old.targetFailedBeforeEffect == incoming.targetFailedBeforeEffect) { "Target before-effect identity changed" }
    val merged = ReceiverServerExecutionFacts(if (incoming.receipt.sequence > old.receipt.sequence) incoming.receipt else old.receipt,
        old.targetFailedBeforeEffect ?: incoming.targetFailedBeforeEffect, old.authorityRetired || incoming.authorityRetired)
    validateReceiverFacts(record, merged)
    return merged
}
internal fun validateReceiverRetirementBody(record: ReceiverExecutionRecord, body: String): RetireReceiverCommand {
    require(record.authorizationKind in setOf(ReceiverAuthorizationKind.Standard, ReceiverAuthorizationKind.OrdinaryReplacement,
        ReceiverAuthorizationKind.ChannelSource, ReceiverAuthorizationKind.ChannelReplacement)) { "Distinct endpoint retirement protocol is required" }
    require(body.toByteArray().size in 1..65536 && record.originalExpected != null)
    val permit = connectedJson.decodeFromString<ExecutionPermit>(record.permitJson)
    val request = connectedJson.decodeFromString<RetireReceiverCommand>(body)
    require(request.version == 1 && request.originalAuthSessionId == record.scope.endpoint.serverAuthSessionId &&
        request.executionId == record.executionId && request.expected == permit.expected.fence &&
        request.quiescence.dispatchBarrier >= record.dispatchSequence && request.quiescence.dispatchBarrier == request.quiescence.drainedThrough &&
        request.quiescence.executorInstanceId == record.executorInstanceId && UUID.fromString(request.quiescence.witnessId.value).version() == 7)
    val stamp = UUID.fromString(request.requestId.value)
    require(stamp.version() == 7 && stamp.variant() == 2 && Duration.between(Instant.ofEpochMilli(stamp.mostSignificantBits ushr 16),
        Instant.parse(request.issuedAt)).toMillis() in -1000..1000)
    return request
}
