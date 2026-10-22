package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.serialization.Serializable
import java.time.Instant

@Serializable internal data class ReceiverTransferReturnRequest(val scope: ReceiverExecutionScope, val deliveryJson: String,
    val body: String, val localMutationSequence: Long) {
    fun delivery() = connectedJson.decodeFromString<TransferDelivery>(deliveryJson)
    fun packet() = connectedJson.decodeFromString<RestoreTransferSource>(body)
    val operationId get() = delivery().request.operationId
    fun validate() {
        val delivery = delivery(); val packet = packet(); packet.runtime.validate()
        require(delivery.request.version == 2 && localMutationSequence >= 0 && body.toByteArray().size <= 65536 &&
            packet.runtime.fence.incarnation == scope.incarnation && packet.runtime.fence.controlEpoch == scope.controlEpoch &&
            packet.runtime.context == null && packet.runtime.state == RuntimeState.Idle && boundaryIdentityValid(packet.requestId, packet.issuedAt) &&
            packet.expectedSequence >= delivery.receipt.sequence)
        delivery.request.validate(); delivery.receipt.validateFor(delivery.request)
    }
}
internal data class ReceiverAuthorizedTransferReturn(val scope: ReceiverExecutionScope, val permit: TransferSourceReturnPermit,
    val permitJson: String, val request: ReceiverTransferReturnRequest, val expiresAtMonotonicMillis: Long, val receipt: TransferReceipt)
internal fun returnStartedMatches(permit: TransferSourceReturnPermit, packet: ReceiverObservedPacket): Boolean {
    val context = permit.prepared.issuedContext(); val started = packet.effect as? ObservedEffect.Started ?: return false
    return packet.execution_id == permit.executionId && packet.snapshot.fence == permit.expected.fence &&
        packet.snapshot.advancesExpectedCursor(permit.expected.snapshotSequence) && packet.snapshot.context == context && started.context == context &&
        started.firstPosition == packet.snapshot.position && packet.snapshot.state == permit.reliable.desiredState &&
        (context is PlaybackContext.Ordinary || packet.progress == null)
}
internal fun validateTransferReturnExecution(record: ReceiverExecutionRecord) {
    val request = requireNotNull(record.returnRequest).also { it.validate() }
    val permit = connectedJson.decodeFromString<TransferSourceReturnPermit>(record.permitJson)
    require(request.scope == record.scope && permit.operationId == request.operationId && permit.successorOperationId == record.operationId &&
        permit.executionId == record.executionId && record.authorizationJson == request.body && permit.expected == request.packet().runtime.expected() &&
        record.sourceClosureJson == null && record.serverFacts == null && record.boundaryFacts == null && record.transferRequest == null &&
        record.originalExpected == request.delivery().request.source.expected && record.payloadDigest == request.delivery().payloadDigest &&
        Instant.parse(permit.expiresAt) <= Instant.parse(request.delivery().request.expiresAt))
    permit.reliable.validate(); permit.prepared.validateIssued()
    require(permit.reliable.session.ownerIncarnation == record.scope.incarnation &&
        permit.prepared.validForTransfer(request.delivery().request.source.expected.context, record.scope.endpoint.clientDeviceId.value))
    record.transferFacts?.let { it.validateFor(request.delivery().request); require(it.reliable?.compensation?.executionId == record.executionId) }
    record.observedPacketJson?.let { require(returnStartedMatches(permit, connectedJson.decodeFromString(it))) }
    require(record.stage != ReceiverExecutionStage.Observed || record.observedPacketJson != null)
}
