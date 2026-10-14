package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import java.util.UUID

internal data class ReceiverProtocolRetirement(val record: ReceiverExecutionRecord, val body: String)
internal fun validateProtocolFailure(record: ReceiverExecutionRecord, body: String): ReportFailure {
    require(body.toByteArray().size in 1..65536)
    val request = connectedJson.decodeFromString<ReportFailure>(body)
    require(request.executionId == record.executionId && record.observedPacketJson == null && record.sourceClosureJson == null)
    if (request.kind == FailureKind.BeforeEffect) require(record.stage == ReceiverExecutionStage.RetiredBeforeDispatch)
    else require(record.stage == ReceiverExecutionStage.Unknown)
    return request
}
internal fun validateProtocolRetirement(record: ReceiverExecutionRecord, body: String): RetiredExecutorQuiescence {
    require(body.toByteArray().size in 1..65536)
    val quiescence = when (record.authorizationKind) {
        ReceiverAuthorizationKind.QueueBoundary -> {
            val request = connectedJson.decodeFromString<RetireQueueBoundary>(body)
            require(request.version == 1 && boundaryIdentityValid(request.requestId, request.issuedAt) &&
                request.originalAuthSessionId == record.scope.endpoint.serverAuthSessionId && request.executionId == record.executionId &&
                request.expected == record.allocatedExpected().fence)
            val source = requireNotNull(record.boundaryRequest).original().closedExecutor!!
            require(request.quiescence.witnessId != source.witnessId && request.quiescence.executorInstanceId != source.executorInstanceId)
            request.quiescence
        }
        ReceiverAuthorizationKind.TransferSource, ReceiverAuthorizationKind.TransferDestination -> {
            val request = connectedJson.decodeFromString<RetireTransferEndpoint>(body)
            require(request.version == 1 && boundaryIdentityValid(request.requestId, request.issuedAt) &&
                request.originalAuthSessionId == record.scope.endpoint.serverAuthSessionId && request.executionId == record.executionId &&
                request.expected == record.allocatedExpected().fence)
            request.quiescence
        }
        else -> error("Original command uses its own retirement protocol")
    }
    require(UUID.fromString(quiescence.witnessId.value).version() == 7 && quiescence.executorInstanceId == record.executorInstanceId &&
        quiescence.dispatchBarrier >= record.dispatchSequence && quiescence.dispatchBarrier == quiescence.drainedThrough)
    return quiescence
}
internal fun validateProtocolMetadata(record: ReceiverExecutionRecord) {
    record.failureBodyJson?.let { validateProtocolFailure(record, it) }
    record.retirementBodyJson?.let { validateProtocolRetirement(record, it) }
}
