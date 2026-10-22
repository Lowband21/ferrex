package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.serialization.Serializable

/** Busy destination consent, actual pause and readiness packet share the sole receiver inventory. */
@Serializable internal enum class TransferPreparationStage { Captured, DispatchIntent, Quiesced }
@Serializable internal data class ReceiverTransferPreparation(val scope: ReceiverExecutionScope, val deliveryJson: String,
    val preparationId: WireUuid, val baseline: ReceiverSnapshot, val localMutationSequence: Long,
    val stage: TransferPreparationStage = TransferPreparationStage.Captured,
    val closure: ReceiverTransferSourceClosure? = null, val readinessJson: String? = null) {
    fun delivery() = connectedJson.decodeFromString<TransferDelivery>(deliveryJson)
    val operationId get() = delivery().request.operationId
    fun validate() {
        val delivery = delivery(); val expected = delivery.request.destination.expected
        delivery.validateFor(baseline.fence, true); baseline.validate()
        require(delivery.request.version == 2 && expected.context != null && baseline.fence == expected.fence &&
            baseline.reachesExpectedCursor(expected.snapshotSequence) && transferContextCompatible(expected.context, baseline.context) &&
            baseline.state in setOf(RuntimeState.Playing, RuntimeState.Paused) && localMutationSequence >= 0 &&
            scope.incarnation == baseline.fence.incarnation && scope.controlEpoch == baseline.fence.controlEpoch)
        closure?.let { require(stage == TransferPreparationStage.Quiesced && it.executionId == preparationId &&
            it.snapshot.fence == baseline.fence && transferContextCompatible(baseline.context, it.snapshot.context) &&
            it.snapshot.sequence > baseline.sequence && it.snapshot.state == RuntimeState.Paused && it.snapshot.position != null) }
        require(stage != TransferPreparationStage.Quiesced || closure != null)
        readinessJson?.let {
            val ready = connectedJson.decodeFromString<ReadyTransferDestination>(it)
            val replaced = requireNotNull(ready.replaced)
            require(ready.preparationId == preparationId && ready.replaced?.snapshot == closure?.snapshot &&
                ready.runtime.fence.incarnation == scope.incarnation && ready.runtime.fence.controlEpoch == scope.controlEpoch &&
                ready.runtime.fence.localGeneration > baseline.fence.localGeneration && ready.runtime.state == RuntimeState.Idle &&
                ready.runtime.context == null && replaced.closedExecutor.dispatchBarrier == replaced.closedExecutor.drainedThrough)
        }
    }
}
internal fun mergeTransferPreparation(old: ReceiverTransferPreparation?, next: ReceiverTransferPreparation): ReceiverTransferPreparation {
    next.validate(); if (old == null) { require(next.stage == TransferPreparationStage.Captured); return next }
    require(old.copy(stage = next.stage, closure = next.closure, readinessJson = next.readinessJson) == next && next.stage.ordinal >= old.stage.ordinal)
    require(old.closure == null || old.closure == next.closure)
    require(old.readinessJson == null || old.readinessJson == next.readinessJson)
    require(old.stage != next.stage || old.closure == next.closure)
    return next
}
internal class ReceiverClosedTransferDestination(val closed: ReceiverExecutorDrain, val preparation: ReceiverTransferPreparation)
