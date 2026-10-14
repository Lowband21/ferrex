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
    val preparationJson: String? = null, val retirementJson: String? = null, val retirementReceiptJson: String? = null,
    val firstPrepared: ReceiverBoundaryFirstPrepared? = null, val retiredFacts: RetiredQueueBoundaryFacts? = null) {
    fun original() = connectedJson.decodeFromString<SubmitQueueBoundary>(originalJson)
    val operationId get() = original().operationId
    fun validate() {
        require(originalJson.toByteArray().size in 1..131072 && localMutationSequence >= 0)
        val original = original()
        require(original.hasFactualSourceEof() && sourceScope.endpoint == scope.endpoint && sourceScope.incarnation == scope.incarnation &&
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
        firstPrepared?.validate(this)
        require((retirementJson == null) == (retirementReceiptJson == null))
        retirementJson?.let { validateBoundaryMetadataRetirement(this, it, requireNotNull(retirementReceiptJson)) }
        retiredFacts?.let { validateBoundaryMetadataRetiredFacts(this, it) }
    }
}

/** Exact first response before asynchronous content lookup. Saved bytes are factual and cannot recreate Fresh authority. */
@Serializable
internal data class ReceiverBoundaryFirstPrepared(val permitJson: String, val receiptJson: String) {
    fun validate(request: ReceiverQueueBoundaryRequest) {
        require(permitJson.toByteArray().size in 1..131072 && receiptJson.toByteArray().size in 1..131072)
        val permit = connectedJson.decodeFromString<QueueBoundaryPermit>(permitJson)
        val receipt = connectedJson.decodeFromString<QueueBoundaryReceipt>(receiptJson)
        val original = request.original()
        receipt.validateFor(original)
        val decision = connectedJson.decodeFromString<QueueBoundaryReceipt>(requireNotNull(request.decisionReceiptJson))
        val preparation = connectedJson.decodeFromString<PrepareQueueBoundary>(requireNotNull(request.preparationJson))
        require(permit.operationId == original.operationId && permit.expected == preparation.runtime.expected() &&
            receipt.executionId == permit.executionId && receipt.state == QueueBoundaryState.LoadAuthorized && receipt.eofAccepted &&
            receipt.observed == null && receipt.targetFailedBeforeEffect == null && receipt.choice == decision.choice &&
            java.time.Instant.parse(permit.expiresAt) <= java.time.Instant.parse(original.expiresAt))
        permit.prepared.validateIssued()
        when (val choice = decision.choice) {
            is QueueBoundaryChoice.StartEntry -> require(permit.prepared is PreparedPlayback.Ordinary &&
                (choice.entry.target as? StartTarget.OrdinaryMedia)?.mediaId == permit.prepared.binding.mediaId)
            is QueueBoundaryChoice.ResumeContinuation -> require(permit.prepared.issuedContext().contextKind() == choice.context)
            QueueBoundaryChoice.AdvanceNormally -> error("Normal delegation has no Prepared target")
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
    require(old.copy(decisionReceiptJson = next.decisionReceiptJson, preparationJson = next.preparationJson,
        retirementJson = next.retirementJson, retirementReceiptJson = next.retirementReceiptJson, firstPrepared = next.firstPrepared, retiredFacts = next.retiredFacts) == next)
    require(old.decisionReceiptJson == null || old.decisionReceiptJson == next.decisionReceiptJson)
    require(old.preparationJson == null || old.preparationJson == next.preparationJson)
    require(old.firstPrepared == null || old.firstPrepared == next.firstPrepared)
    require(old.retirementJson == null || old.retirementJson == next.retirementJson && old.retirementReceiptJson == next.retirementReceiptJson)
    old.retiredFacts?.let { require(next.retiredFacts != null && mergeBoundaryMetadataRetiredFacts(next, it, next.retiredFacts) == next.retiredFacts) }
    return next
}
