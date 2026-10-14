package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.serialization.Serializable
import java.time.Instant

/** Boundary facts remain separate from native stage/completion and the generic command protocol. */
@Serializable
internal data class ReceiverBoundaryExecutionFacts(val receipt: QueueBoundaryReceipt,
    val targetFailedBeforeEffect: ReplacementTargetBeforeEffect? = receipt.targetFailedBeforeEffect,
    val started: ObservedEffect.Started? = receipt.observed as? ObservedEffect.Started)

internal fun validateBoundaryExecution(record: ReceiverExecutionRecord) {
    require(record.payloadDigest == null && record.sourceClosureJson == null && record.serverFacts == null &&
        record.transferRequest == null && record.transferFacts == null)
    require(record.permitJson.toByteArray().size in 1..131072)
    val request = requireNotNull(record.boundaryRequest).also { it.validate() }
    val original = request.original()
    val preparation = connectedJson.decodeFromString<PrepareQueueBoundary>(requireNotNull(request.preparationJson))
    val permit = connectedJson.decodeFromString<QueueBoundaryPermit>(record.permitJson)
    request.firstPrepared?.let { require(it.permitJson == record.permitJson) }
    require(Instant.parse(permit.expiresAt) <= Instant.parse(original.expiresAt))
    require(request.scope == record.scope && request.operationId == record.operationId && request.preparationJson == record.authorizationJson &&
        permit.operationId == record.operationId && permit.executionId == record.executionId && permit.expected == preparation.runtime.expected() &&
        record.originalExpected == original.expected && permit.expected.fence.incarnation == record.scope.incarnation &&
        permit.expected.fence.controlEpoch == record.scope.controlEpoch && permit.prepared.issuedContext().contextKind() in preparation.runtime.capabilities.contexts)
    permit.prepared.validateIssued()
    val decision = connectedJson.decodeFromString<QueueBoundaryReceipt>(requireNotNull(request.decisionReceiptJson))
    when (val choice = decision.choice) {
        is QueueBoundaryChoice.StartEntry -> require(permit.prepared is PreparedPlayback.Ordinary &&
            (choice.entry.target as? StartTarget.OrdinaryMedia)?.mediaId == permit.prepared.binding.mediaId)
        is QueueBoundaryChoice.ResumeContinuation -> require(permit.prepared.issuedContext().contextKind() == choice.context)
        QueueBoundaryChoice.AdvanceNormally -> error("Normal delegation has no boundary load permit")
    }
    record.observedPacketJson?.let { json ->
        require(json.toByteArray().size in 1..131072)
        val packet = connectedJson.decodeFromString<ReceiverObservedPacket>(json)
        packet.snapshot.validate()
        require(packet.execution_id == record.executionId && boundaryStartedMatches(permit, preparation.runtime, packet))
    }
    require(record.stage != ReceiverExecutionStage.Observed || record.observedPacketJson != null)
    record.boundaryFacts?.let { validateBoundaryFacts(record, it) }
    validateProtocolMetadata(record)
}
internal fun boundaryStartedMatches(permit: QueueBoundaryPermit, baseline: ReceiverSnapshot, packet: ReceiverObservedPacket): Boolean {
    val started = packet.effect as? ObservedEffect.Started ?: return false
    val context = permit.prepared.issuedContext()
    return baseline.context == null && baseline.state == RuntimeState.Idle && packet.snapshot.fence == baseline.fence &&
        packet.snapshot.sequence > baseline.sequence && packet.snapshot.context == context && started.context == context &&
        started.firstPosition == packet.snapshot.position && packet.snapshot.state in setOf(RuntimeState.Playing, RuntimeState.Paused) &&
        (context is PlaybackContext.Ordinary || packet.progress == null)
}
internal fun validateBoundaryFacts(record: ReceiverExecutionRecord, facts: ReceiverBoundaryExecutionFacts) {
    require(record.authorizationKind == ReceiverAuthorizationKind.QueueBoundary)
    val original = requireNotNull(record.boundaryRequest).original()
    facts.receipt.validateFor(original)
    val firstDecision = connectedJson.decodeFromString<QueueBoundaryReceipt>(requireNotNull(record.boundaryRequest.decisionReceiptJson))
    require(facts.receipt.choice == firstDecision.choice)
    require(facts.receipt.executionId == record.executionId && facts.receipt.eofAccepted)
    val permit = connectedJson.decodeFromString<QueueBoundaryPermit>(record.permitJson)
    facts.targetFailedBeforeEffect?.let {
        require(it.executionId == record.executionId && it.expected == permit.expected.fence && record.observedPacketJson == null && facts.started == null)
    }
    if (record.stage == ReceiverExecutionStage.RetiredBeforeDispatch) require(facts.started == null)
    facts.started?.let { started ->
        require(started.context == permit.prepared.issuedContext() && facts.targetFailedBeforeEffect == null)
        record.observedPacketJson?.let { require(started == connectedJson.decodeFromString<ReceiverObservedPacket>(it).effect) }
    }
    record.observedPacketJson?.let { require(facts.receipt.state != QueueBoundaryState.LoadFailedBeforeEffect && facts.targetFailedBeforeEffect == null) }
}
internal fun mergeBoundaryFacts(record: ReceiverExecutionRecord, old: ReceiverBoundaryExecutionFacts?, incoming: ReceiverBoundaryExecutionFacts): ReceiverBoundaryExecutionFacts {
    validateBoundaryFacts(record, incoming)
    if (old == null) return incoming
    validateBoundaryFacts(record, old)
    if (old.receipt.sequence == incoming.receipt.sequence) require(old.receipt == incoming.receipt)
    if (old.targetFailedBeforeEffect != null && incoming.targetFailedBeforeEffect != null) require(old.targetFailedBeforeEffect == incoming.targetFailedBeforeEffect)
    if (old.started != null && incoming.started != null) require(old.started == incoming.started)
    return ReceiverBoundaryExecutionFacts(if (incoming.receipt.sequence > old.receipt.sequence) incoming.receipt else old.receipt,
        old.targetFailedBeforeEffect ?: incoming.targetFailedBeforeEffect, old.started ?: incoming.started).also { validateBoundaryFacts(record, it) }
}
