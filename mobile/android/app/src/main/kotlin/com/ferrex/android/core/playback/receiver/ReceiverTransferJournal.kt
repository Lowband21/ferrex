package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.serialization.Serializable
import java.time.Instant

/** Distinct immutable transfer endpoint and exact HTTP phases in the existing native inventory. */
@Serializable
internal data class ReceiverTransferRequest(val scope: ReceiverExecutionScope, val role: TransferEndpointRole,
    val deliveryJson: String, val authorizationJson: String, val localMutationSequence: Long,
    val sourceProofJson: String? = null, val retirementJson: String? = null, val retirementReceiptJson: String? = null,
    val retiredFacts: RetiredTransferFacts? = null) {
    fun delivery() = connectedJson.decodeFromString<TransferDelivery>(deliveryJson)
    val endpointOperationId get() = delivery().endpointOperationId
    fun baseline(): ReceiverSnapshot = when (role) {
        TransferEndpointRole.Source -> connectedJson.decodeFromString<AuthorizeTransferSource>(authorizationJson).snapshot
        TransferEndpointRole.Destination -> connectedJson.decodeFromString<PrepareTransferDestination>(authorizationJson).runtime
        TransferEndpointRole.Controller -> error("Native endpoint role is required")
    }
    fun validate() {
        require(deliveryJson.toByteArray().size in 1..131072 && authorizationJson.toByteArray().size in 1..65536 && localMutationSequence >= 0)
        val delivery = delivery(); val snapshot = baseline().also { it.validate() }
        require(role != TransferEndpointRole.Controller)
        delivery.validateFor(snapshot.fence, role == TransferEndpointRole.Destination)
        require(snapshot.fence.incarnation == scope.incarnation && snapshot.fence.controlEpoch == scope.controlEpoch &&
            ActionKind.Transfer in snapshot.capabilities.actions)
        val expected = if (role == TransferEndpointRole.Source) delivery.request.source.expected else delivery.request.destination.expected
        require(snapshot.reachesExpectedCursor(expected.snapshotSequence) && snapshot.fence.incarnation == expected.fence.incarnation &&
            snapshot.fence.controlEpoch == expected.fence.controlEpoch)
        val id: WireUuid; val issued: String
        if (role == TransferEndpointRole.Source) {
            val body = connectedJson.decodeFromString<AuthorizeTransferSource>(authorizationJson)
            id = body.requestId; issued = body.issuedAt
            require(snapshot.fence == expected.fence && transferContextCompatible(expected.context, snapshot.context) &&
                snapshot.state in setOf(RuntimeState.Playing, RuntimeState.Paused))
        } else {
            val body = connectedJson.decodeFromString<PrepareTransferDestination>(authorizationJson)
            id = body.requestId; issued = body.issuedAt
            require(snapshot.context == null && snapshot.position == null && snapshot.state == RuntimeState.Idle &&
                snapshot.fence.localGeneration > expected.fence.localGeneration && snapshot.advancesExpectedCursor(expected.snapshotSequence))
        }
        require(boundaryIdentityValid(id, issued))
        sourceProofJson?.let {
            require(role == TransferEndpointRole.Source && it.toByteArray().size in 1..131072)
            val proof = connectedJson.decodeFromString<QuiescedTransferSource>(it)
            require(boundaryIdentityValid(proof.requestId, proof.issuedAt) && proof.validHeartbeat() && proof.snapshot.state == RuntimeState.Paused &&
                proof.snapshot.fence == snapshot.fence && transferContextCompatible(snapshot.context, proof.snapshot.context) &&
                proof.snapshot.sequence > snapshot.sequence && proof.sourceQueueRevision == delivery.request.source.expectedQueueRevision &&
                proof.closedExecutor.dispatchBarrier == proof.closedExecutor.drainedThrough)
        }
        require((retirementJson == null) == (retirementReceiptJson == null))
        retirementJson?.let { validateTransferMetadataRetirement(this, it, requireNotNull(retirementReceiptJson)) }
        retiredFacts?.let { validateTransferMetadataRetiredFacts(this, it) }
    }
}
internal fun mergeTransferRequest(old: ReceiverTransferRequest?, next: ReceiverTransferRequest): ReceiverTransferRequest {
    next.validate()
    if (old == null) return next
    require(old.copy(sourceProofJson = next.sourceProofJson, retirementJson = next.retirementJson, retirementReceiptJson = next.retirementReceiptJson,
        retiredFacts = next.retiredFacts) == next)
    require(old.sourceProofJson == null || old.sourceProofJson == next.sourceProofJson)
    require(old.retirementJson == null || old.retirementJson == next.retirementJson && old.retirementReceiptJson == next.retirementReceiptJson)
    old.retiredFacts?.let { require(next.retiredFacts != null && mergeTransferMetadataRetiredFacts(next, it, next.retiredFacts) == next.retiredFacts) }
    return next
}
@Serializable
internal data class ReceiverTransferSourceClosure(val executionId: WireUuid, val snapshot: ReceiverSnapshot,
    val heartbeat: kotlinx.serialization.json.JsonElement)
internal class ReceiverTransferClosedSource internal constructor(val closed: ReceiverExecutorDrain,
    val record: ReceiverExecutionRecord, val source: ReceiverTransferSourceClosure)

internal fun validateTransferSourceExecution(record: ReceiverExecutionRecord) {
    require(record.permitJson.toByteArray().size in 1..131072)
    val request = requireNotNull(record.transferRequest).also { it.validate() }
    val delivery = request.delivery()
    val permit = connectedJson.decodeFromString<TransferQuiescePermit>(record.permitJson)
    require(Instant.parse(permit.expiresAt) <= Instant.parse(delivery.request.expiresAt))
    require(request.scope == record.scope && request.role == TransferEndpointRole.Source && request.endpointOperationId == record.operationId &&
        record.payloadDigest == delivery.payloadDigest && record.authorizationJson == request.authorizationJson && permit.operationId == delivery.request.operationId &&
        permit.executionId == record.executionId && record.originalExpected == delivery.request.source.expected &&
        permit.expected.fence == request.baseline().fence && transferContextCompatible(permit.expected.context, request.baseline().context) &&
        request.baseline().reachesExpectedCursor(permit.expected.snapshotSequence) && record.serverFacts == null && record.boundaryFacts == null && record.boundaryRequest == null)
    record.transferFacts?.let {
        it.validateFor(delivery.request)
        require(it.sourceExecutionId == record.executionId)
        record.observedPacketJson?.let { _ -> require(it.sourceFailedBeforeEffect == null) }
    }
    record.sourceClosureJson?.let {
        require(it.toByteArray().size in 1..131072)
        val closure = connectedJson.decodeFromString<ReceiverTransferSourceClosure>(it)
        require(closure.executionId == record.executionId && closure.snapshot.fence == permit.expected.fence &&
            transferContextCompatible(permit.expected.context, closure.snapshot.context) && closure.snapshot.sequence > request.baseline().sequence &&
            closure.snapshot.state == RuntimeState.Paused && closure.snapshot.position != null)
    }
    record.observedPacketJson?.let {
        require(it.toByteArray().size in 1..131072)
        val packet = connectedJson.decodeFromString<ReceiverObservedPacket>(it)
        require(packet.execution_id == record.executionId && packet.effect == ObservedEffect.PlaybackState(false) && packet.snapshot.state == RuntimeState.Paused &&
            packet.snapshot == connectedJson.decodeFromString<ReceiverTransferSourceClosure>(requireNotNull(record.sourceClosureJson)).snapshot)
    }
    require(record.stage != ReceiverExecutionStage.Observed || record.observedPacketJson != null && record.sourceClosureJson != null)
    validateProtocolMetadata(record)
}
internal fun validateTransferDestinationExecution(record: ReceiverExecutionRecord) {
    require(record.permitJson.toByteArray().size in 1..131072 && record.sourceClosureJson == null &&
        record.serverFacts == null && record.boundaryFacts == null && record.boundaryRequest == null)
    val request = requireNotNull(record.transferRequest).also { it.validate() }
    val delivery = request.delivery()
    val permit = connectedJson.decodeFromString<TransferDestinationPermit>(record.permitJson)
    require(request.scope == record.scope && request.role == TransferEndpointRole.Destination && request.endpointOperationId == record.operationId &&
        record.payloadDigest == delivery.payloadDigest && record.authorizationJson == request.authorizationJson &&
        permit.operationId == delivery.request.operationId && permit.destinationOperationId == record.operationId && permit.executionId == record.executionId &&
        permit.expected == request.baseline().expected() && record.originalExpected == delivery.request.destination.expected &&
        permit.prepared.validForTransfer(delivery.request.source.expected.context, record.scope.endpoint.clientDeviceId.value) &&
        permit.prepared.issuedContext().contextKind() in request.baseline().capabilities.contexts &&
        Instant.parse(permit.expiresAt) <= Instant.parse(delivery.request.expiresAt))
    permit.prepared.validateIssued()
    record.transferFacts?.let {
        it.validateFor(delivery.request)
        require(it.ownershipCommitted && it.destinationOperationId == record.operationId && it.destinationExecutionId == record.executionId)
        it.targetFailedBeforeEffect?.let { target -> require(target.expected == permit.expected.fence && record.observedPacketJson == null) }
        if (record.stage == ReceiverExecutionStage.RetiredBeforeDispatch) require(it.observed == null)
        record.observedPacketJson?.let { packet ->
            require(it.targetFailedBeforeEffect == null)
            if (it.observed != null) require(it.observed == connectedJson.decodeFromString<ReceiverObservedPacket>(packet).effect)
        }
    }
    record.observedPacketJson?.let {
        require(it.toByteArray().size in 1..131072)
        val packet = connectedJson.decodeFromString<ReceiverObservedPacket>(it)
        packet.snapshot.validate()
        require(packet.execution_id == record.executionId && transferStartedMatches(permit, request.baseline(), packet))
    }
    require(record.stage != ReceiverExecutionStage.Observed || record.observedPacketJson != null)
    validateProtocolMetadata(record)
}
internal fun transferStartedMatches(permit: TransferDestinationPermit, baseline: ReceiverSnapshot, packet: ReceiverObservedPacket): Boolean {
    val started = packet.effect as? ObservedEffect.Started ?: return false
    val context = permit.prepared.issuedContext()
    return baseline.context == null && baseline.state == RuntimeState.Idle && packet.snapshot.fence == baseline.fence &&
        packet.snapshot.sequence > baseline.sequence && packet.snapshot.context == context && started.context == context &&
        started.firstPosition == packet.snapshot.position && packet.snapshot.state in setOf(RuntimeState.Playing, RuntimeState.Paused) &&
        (permit.reliable == null || packet.snapshot.state == permit.reliable.desiredState) &&
        (context is PlaybackContext.Ordinary || packet.progress == null)
}
