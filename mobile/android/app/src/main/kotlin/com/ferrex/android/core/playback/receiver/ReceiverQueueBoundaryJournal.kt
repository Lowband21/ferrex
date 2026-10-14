package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.FreshQueueBoundaryDecision
import com.ferrex.android.core.companion.QueueBoundaryDecisionPurpose
import com.ferrex.android.core.companion.wire.*
import kotlinx.serialization.Serializable
import java.util.concurrent.atomic.AtomicBoolean

/** Original process's actual Ended sample and positively joined executor, including a zero-dispatch source. */
internal class ReceiverEndedSourceClosure internal constructor(val closed: ReceiverExecutorDrain,
    val snapshot: ReceiverSnapshot, val localMutationSequence: Long)

/** Metadata in the same native journal. Capturing HTTP phases allocates no native dispatch counter. */
@Serializable
internal data class ReceiverQueueBoundaryRequest(val scope: ReceiverExecutionScope, val sourceScope: ReceiverExecutionScope,
    val originalJson: String, val localMutationSequence: Long, val decisionReceiptJson: String? = null,
    val preparationJson: String? = null) {
    fun original() = connectedJson.decodeFromString<SubmitQueueBoundary>(originalJson)
    val operationId get() = original().operationId
    fun validate() {
        require(originalJson.toByteArray().size in 1..131072 && localMutationSequence >= 0)
        val original = original()
        require(original.validForDispatch() && sourceScope.endpoint == scope.endpoint && sourceScope.incarnation == scope.incarnation &&
            sourceScope.controlEpoch == scope.controlEpoch && original.snapshot.fence.incarnation == sourceScope.incarnation &&
            original.snapshot.fence.controlEpoch == sourceScope.controlEpoch)
        require(scope == sourceScope || scope.predecessorClosureWitness == original.closedExecutor!!.witnessId)
        decisionReceiptJson?.let {
            require(it.toByteArray().size in 1..131072)
            val receipt = connectedJson.decodeFromString<QueueBoundaryReceipt>(it).also { value -> value.validateFor(original) }
            require(receipt.executionId == null && receipt.observed == null &&
                (receipt.state == QueueBoundaryState.NormalAdvanceSelected && receipt.choice == QueueBoundaryChoice.AdvanceNormally && !receipt.eofAccepted ||
                    receipt.state == QueueBoundaryState.Selected && receipt.choice != QueueBoundaryChoice.AdvanceNormally && receipt.eofAccepted))
        }
        preparationJson?.let {
            require(it.toByteArray().size in 1..131072 && scope != sourceScope && decisionReceiptJson != null)
            require(connectedJson.decodeFromString<QueueBoundaryReceipt>(decisionReceiptJson).state == QueueBoundaryState.Selected)
            require(connectedJson.decodeFromString<PrepareQueueBoundary>(it).validFor(original))
        }
    }
}

/** Once-only fresh first decision after its exact source/request/fact has been forced. Cold metadata cannot construct it. */
internal class ReceiverQueueBoundaryDecision internal constructor(val source: ReceiverEndedSourceClosure,
    val request: ReceiverQueueBoundaryRequest, val fresh: FreshQueueBoundaryDecision, val deadlineMonotonicMillis: Long,
    private val stillCurrent: () -> Boolean) {
    val purpose get() = fresh.purpose
    private val claimed = AtomicBoolean()
    var allocatedGeneration: Long? = null
        internal set
    fun claimNormalOwner(originalEofJson: String, current: () -> Boolean): Boolean = purpose == QueueBoundaryDecisionPurpose.NormalOwner &&
        request.original().eof.toString() == originalEofJson && fresh.current() && stillCurrent() && current() && claimed.compareAndSet(false, true)
    fun claimAllocation(current: () -> Boolean): Boolean = purpose == QueueBoundaryDecisionPurpose.AllocateRuntime &&
        fresh.current() && stillCurrent() && current() && claimed.compareAndSet(false, true)
}

internal fun mergeBoundaryRequest(old: ReceiverQueueBoundaryRequest?, next: ReceiverQueueBoundaryRequest): ReceiverQueueBoundaryRequest {
    next.validate()
    if (old == null) return next
    require(old.copy(decisionReceiptJson = next.decisionReceiptJson, preparationJson = next.preparationJson) == next)
    require(old.decisionReceiptJson == null || old.decisionReceiptJson == next.decisionReceiptJson)
    require(old.preparationJson == null || old.preparationJson == next.preparationJson)
    return next
}
