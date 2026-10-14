package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import java.util.UUID

internal fun validateBoundaryMetadataRetirement(original: ReceiverQueueBoundaryRequest, body: String, receiptJson: String): RetiredExecutorQuiescence {
    require(body.toByteArray().size in 1..65536 && receiptJson.toByteArray().size in 1..131072)
    val request = connectedJson.decodeFromString<RetireQueueBoundary>(body)
    val receipt = connectedJson.decodeFromString<QueueBoundaryReceipt>(receiptJson)
    receipt.validateFor(original.original())
    val expected = original.preparationJson?.let { connectedJson.decodeFromString<PrepareQueueBoundary>(it).runtime.fence }
        ?: original.original().snapshot.fence
    require(receipt.observed == null && request.version == 1 &&
        request.originalAuthSessionId == original.scope.endpoint.serverAuthSessionId && boundaryIdentityValid(request.requestId, request.issuedAt) && request.expected == expected)
    val received = original.firstPrepared?.let { connectedJson.decodeFromString<QueueBoundaryPermit>(it.permitJson) }
    if (receipt.executionId == null) {
        require(received == null)
        require(request.executionId == null)
        require(receipt.state !in setOf(QueueBoundaryState.LoadAuthorized, QueueBoundaryState.LoadUnknown, QueueBoundaryState.LoadFailedBeforeEffect, QueueBoundaryState.Started))
    } else {
        require(original.preparationJson != null && request.executionId == receipt.executionId && receipt.eofAccepted &&
            receipt.state in setOf(QueueBoundaryState.LoadAuthorized, QueueBoundaryState.LoadUnknown,
                QueueBoundaryState.LoadFailedBeforeEffect, QueueBoundaryState.Superseded))
        received?.let { require(receipt.executionId == it.executionId && request.expected == it.expected.fence) }
    }
    original.decisionReceiptJson?.let { require(connectedJson.decodeFromString<QueueBoundaryReceipt>(it).choice == receipt.choice) }
    if (original.preparationJson != null) {
        val source = requireNotNull(original.original().closedExecutor)
        require(request.quiescence.witnessId != source.witnessId && request.quiescence.executorInstanceId != source.executorInstanceId)
    }
    return request.quiescence.also(::validateClosedMetadataProof)
}
internal fun validateBoundaryMetadataRetiredFacts(original: ReceiverQueueBoundaryRequest, facts: RetiredQueueBoundaryFacts) {
    facts.validateFor(original.original())
    val request = connectedJson.decodeFromString<RetireQueueBoundary>(requireNotNull(original.retirementJson))
    val prior = connectedJson.decodeFromString<QueueBoundaryReceipt>(requireNotNull(original.retirementReceiptJson))
    require(facts.originalAuthSessionId == original.scope.endpoint.serverAuthSessionId && facts.retirementRequestId == request.requestId &&
        facts.witnessId == request.quiescence.witnessId && facts.lastReceipt.executionId == request.executionId && facts.lastReceipt.choice == prior.choice &&
        facts.lastReceipt.observed == null && facts.lastReceipt.state != QueueBoundaryState.Started)
    facts.lastReceipt.targetFailedBeforeEffect?.let { require(it.executionId == request.executionId && it.expected == request.expected) }
}
internal fun mergeBoundaryMetadataRetiredFacts(original: ReceiverQueueBoundaryRequest, old: RetiredQueueBoundaryFacts?, incoming: RetiredQueueBoundaryFacts): RetiredQueueBoundaryFacts {
    validateBoundaryMetadataRetiredFacts(original, incoming)
    if (old == null) return incoming
    validateBoundaryMetadataRetiredFacts(original, old)
    if (old.lastReceipt.sequence == incoming.lastReceipt.sequence) require(old.lastReceipt == incoming.lastReceipt)
    val priorTarget = old.lastReceipt.targetFailedBeforeEffect
    val target = incoming.lastReceipt.targetFailedBeforeEffect
    if (priorTarget != null && target != null) require(priorTarget == target)
    val receipt = (if (incoming.lastReceipt.sequence > old.lastReceipt.sequence) incoming.lastReceipt else old.lastReceipt)
        .copy(targetFailedBeforeEffect = priorTarget ?: target)
    return incoming.copy(lastReceipt = receipt, queue = if (incoming.queue.revision > old.queue.revision) incoming.queue else old.queue,
        loadEffectUnknown = receipt.executionId != null && receipt.observed == null && receipt.targetFailedBeforeEffect == null)
        .also { validateBoundaryMetadataRetiredFacts(original, it) }
}
internal fun validateTransferMetadataRetirement(original: ReceiverTransferRequest, body: String, receiptJson: String): RetiredExecutorQuiescence {
    require(body.toByteArray().size in 1..65536 && receiptJson.toByteArray().size in 1..131072 && original.sourceProofJson == null)
    val request = connectedJson.decodeFromString<RetireTransferEndpoint>(body)
    val receipt = connectedJson.decodeFromString<TransferReceipt>(receiptJson)
    val delivery = original.delivery()
    receipt.validateFor(delivery.request)
    val destination = original.role == TransferEndpointRole.Destination
    val executionId = if (destination) receipt.destinationExecutionId else receipt.sourceExecutionId
    require(receipt.destinationOperationId == delivery.receipt.destinationOperationId && request.executionId == executionId &&
        request.version == 1 && receipt.observed == null && request.originalAuthSessionId == original.scope.endpoint.serverAuthSessionId &&
        boundaryIdentityValid(request.requestId, request.issuedAt))
    if (executionId == null) require(request.expected == (if (destination) delivery.request.destination else delivery.request.source).expected.fence)
    else {
        require(request.expected == original.baseline().fence)
        if (destination) require(receipt.ownershipCommitted && receipt.state in setOf(TransferState.DestinationStartAuthorized,
            TransferState.DestinationStartUnknown, TransferState.Cancelled, TransferState.Superseded, TransferState.Expired))
        else require(!receipt.ownershipCommitted && receipt.state in setOf(TransferState.SourcePauseAuthorized, TransferState.SourcePauseUnknown,
            TransferState.Cancelled, TransferState.Superseded, TransferState.Expired))
    }
    if (destination && executionId == null && receipt.sourceExecutionId != null && receipt.sourceFailedBeforeEffect == null)
        require(!receipt.ownershipCommitted && receipt.state == TransferState.SourcePausedObserved)
    return request.quiescence.also(::validateClosedMetadataProof)
}
internal fun validateTransferMetadataRetiredFacts(original: ReceiverTransferRequest, facts: RetiredTransferFacts) {
    val delivery = original.delivery()
    facts.validateFor(delivery.request)
    val request = connectedJson.decodeFromString<RetireTransferEndpoint>(requireNotNull(original.retirementJson))
    val prior = connectedJson.decodeFromString<TransferReceipt>(requireNotNull(original.retirementReceiptJson))
    val destination = original.role == TransferEndpointRole.Destination
    require(facts.originalAuthSessionId == original.scope.endpoint.serverAuthSessionId && facts.endpoint == original.role &&
        facts.receipt.destinationOperationId == delivery.receipt.destinationOperationId && facts.receipt.observed == null &&
        (if (destination) facts.receipt.destinationExecutionId else facts.receipt.sourceExecutionId) == request.executionId &&
        (if (destination) facts.destinationRetirementWitnessId else facts.sourceRetirementWitnessId) == request.quiescence.witnessId)
    require(com.ferrex.android.core.companion.mergeTransferReceipt(delivery.request, prior, facts.receipt) == facts.receipt)
    (if (destination) facts.receipt.targetFailedBeforeEffect else facts.receipt.sourceFailedBeforeEffect)?.let {
        require(it.executionId == request.executionId && it.expected == request.expected)
    }
}
internal fun mergeTransferMetadataRetiredFacts(original: ReceiverTransferRequest, old: RetiredTransferFacts?, incoming: RetiredTransferFacts): RetiredTransferFacts {
    validateTransferMetadataRetiredFacts(original, incoming)
    if (old == null) return incoming
    validateTransferMetadataRetiredFacts(original, old)
    fun witness(prior: WireUuid?, next: WireUuid?): WireUuid? {
        require(prior == null || next == null || prior == next)
        return prior ?: next
    }
    val receipt = com.ferrex.android.core.companion.mergeTransferReceipt(original.delivery().request, old.receipt, incoming.receipt)
    return incoming.copy(receipt = receipt,
        sourceQueue = if (incoming.sourceQueue.revision > old.sourceQueue.revision) incoming.sourceQueue else old.sourceQueue,
        destinationQueue = if (incoming.destinationQueue.revision > old.destinationQueue.revision) incoming.destinationQueue else old.destinationQueue,
        sourceRetirementWitnessId = witness(old.sourceRetirementWitnessId, incoming.sourceRetirementWitnessId),
        destinationRetirementWitnessId = witness(old.destinationRetirementWitnessId, incoming.destinationRetirementWitnessId),
        sourcePauseEffectUnknown = old.sourcePauseEffectUnknown && incoming.sourcePauseEffectUnknown && receipt.sourceFailedBeforeEffect == null &&
            !receipt.ownershipCommitted && receipt.state != TransferState.SourcePausedObserved,
        destinationLoadEffectUnknown = receipt.destinationExecutionId != null && receipt.observed == null && receipt.targetFailedBeforeEffect == null)
        .also { validateTransferMetadataRetiredFacts(original, it) }
}
private fun validateClosedMetadataProof(proof: RetiredExecutorQuiescence) {
    require(UUID.fromString(proof.witnessId.value).version() == 7 && proof.dispatchBarrier >= 0 && proof.dispatchBarrier == proof.drainedThrough)
}
