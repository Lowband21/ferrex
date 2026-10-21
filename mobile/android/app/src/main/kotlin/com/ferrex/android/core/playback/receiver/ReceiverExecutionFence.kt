package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*
import kotlinx.serialization.Serializable
import java.security.SecureRandom
import java.util.UUID

/** Factual captured completion packet. Never rebuild it from a later passive snapshot. */
@Serializable
internal data class ReceiverObservedPacket(
    val execution_id: WireUuid,
    val progress: kotlinx.serialization.json.JsonElement? = null,
    val effect: ObservedEffect,
    val snapshot: ReceiverSnapshot,
)

/** A runtime task's join is positive completion, not dropping/cancelling its awaiter. */
internal interface ReceiverNativeTask {
    suspend fun join(): ReceiverObservedPacket?
    fun sourceClosure(): ReceiverOrdinarySourceClosure? = null
    fun transferSourceClosure(): ReceiverTransferSourceClosure? = null
    fun channelSourceClosure(): ReceiverChannelSourceClosure? = null
    suspend fun repairChannelSourceCapture(current: () -> Boolean): ReceiverChannelSourceClosure? = null
}
/** Process-only completion of the original already joined source task; never serialized or made from GET. */
internal class ReceiverChannelSourceCaptureCompletion(
    val original: ReceiverExecutionRecord,
    val completed: ReceiverExecutionRecord,
    private val task: ReceiverNativeTask,
    private val owner: ReceiverNativeExecutor,
) {
    fun ownsTask(actual: ReceiverNativeTask) = actual === task
    fun validateCurrent() {
        require(owner.ownsChannelSourceCaptureCompletion(this) && original.authorizationKind == ReceiverAuthorizationKind.ChannelSource &&
            original.stage == ReceiverExecutionStage.Unknown && original.sourceClosureJson == null && original.observedPacketJson == null &&
            original.channelSourceFact == null && original.channelRetiredSource == null && !original.authorityRetired &&
            original.retirementBodyJson == null && original.failureBodyJson == null &&
            completed.copy(sourceClosureJson = null) == original)
        completed.validate()
        require(connectedJson.decodeFromString<ReceiverChannelSourceClosure>(requireNotNull(completed.sourceClosureJson)) == task.channelSourceClosure())
    }
}
@Serializable
internal data class ReceiverOrdinarySourceClosure(
    val source_execution_id: WireUuid,
    val source_snapshot: ReceiverSnapshot,
    val stopped: com.ferrex.android.core.playback.ordinary.OrdinaryViewingObservationRequest,
)
internal interface ReceiverNativePort {
    fun snapshot(): ReceiverSnapshot?
    fun localMutationSequence(): Long = 0
    /** Called once after durable DispatchIntent. Every native subtask belongs to this returned handle. */
    fun dispatch(permit: ExecutionPermit): ReceiverNativeTask
    fun dispatchAuthorized(envelope: ReceiverAuthorizedPermit, beforeEffectCurrent: () -> Boolean): ReceiverNativeTask = dispatch(envelope.permit)
    fun dispatchBoundary(envelope: ReceiverAuthorizedBoundary, beforeEffectCurrent: () -> Boolean): ReceiverNativeTask =
        object : ReceiverNativeTask { override suspend fun join(): ReceiverObservedPacket? = null }
    fun dispatchTransferReturn(envelope: ReceiverAuthorizedTransferReturn, beforeEffectCurrent: () -> Boolean): ReceiverNativeTask =
        object : ReceiverNativeTask { override suspend fun join(): ReceiverObservedPacket? = null }
    suspend fun quiesceTransferDestination(delivery: TransferDelivery, preparationId: WireUuid,
        beforeEffectCurrent: () -> Boolean): ReceiverTransferSourceClosure? = null
    fun dispatchTransferSource(envelope: ReceiverAuthorizedTransferSource, beforeEffectCurrent: () -> Boolean): ReceiverNativeTask =
        object : ReceiverNativeTask { override suspend fun join(): ReceiverObservedPacket? = null }
    fun dispatchTransferDestination(envelope: ReceiverAuthorizedTransferDestination, beforeEffectCurrent: () -> Boolean): ReceiverNativeTask =
        object : ReceiverNativeTask { override suspend fun join(): ReceiverObservedPacket? = null }
    suspend fun captureEndedSource(expected: ExpectedPlayback): ReceiverSnapshot? = null
    fun endedSourceCurrent(source: ReceiverSnapshot): Boolean = snapshot()?.let {
        it.fence == source.fence && it.context == source.context && it.state == RuntimeState.Ended
    } == true
    /** Must join native queue work; a requested pause or a coroutine future cancellation is insufficient. */
    suspend fun joinDispatchBarrier()
}
internal data class ReceiverAuthorizedPermit(
    val scope: ReceiverExecutionScope,
    val permit: ExecutionPermit,
    val originalJson: String,
    val payloadDigest: String,
    val authorizationJson: String,
    val expiresAtMonotonicMillis: Long,
    val localMutationSequence: Long = 0,
    val originalExpected: ExpectedPlayback? = null,
    val authorizationKind: ReceiverAuthorizationKind = ReceiverAuthorizationKind.Standard,
)
internal data class ReceiverAuthorizationSnapshot(val snapshot: ReceiverSnapshot, val localMutationSequence: Long)
internal data class ReceiverAuthorizedBoundary(val scope: ReceiverExecutionScope, val permit: QueueBoundaryPermit,
    val permitJson: String, val request: ReceiverQueueBoundaryRequest, val expiresAtMonotonicMillis: Long, val receipt: QueueBoundaryReceipt)
internal data class ReceiverAuthorizedTransferSource(val scope: ReceiverExecutionScope, val permit: TransferQuiescePermit,
    val permitJson: String, val request: ReceiverTransferRequest, val expiresAtMonotonicMillis: Long, val receipt: TransferReceipt)
internal data class ReceiverAuthorizedTransferDestination(val scope: ReceiverExecutionScope, val permit: TransferDestinationPermit,
    val permitJson: String, val request: ReceiverTransferRequest, val expiresAtMonotonicMillis: Long, val receipt: TransferReceipt)

/** Native retirement inventory. None of these counters comes from an inferred enrollment default. */
internal data class ReceiverExecutorDrain(
    val scope: ReceiverExecutionScope,
    val executorInstanceId: WireUuid,
    val witnessId: WireUuid,
    val dispatchBarrier: Long,
    val drainedThrough: Long,
    val journalSequence: Long,
    val journalSha256: String,
    val records: List<ReceiverExecutionRecord>,
) {
    fun witnessFor(executionId: WireUuid): ReceiverRetirementWitness {
        val record = records.single { it.executionId == executionId }
        return ReceiverRetirementWitness(executionId, record.scope.incarnation,
            record.allocatedExpected().fence,
            witnessId, executorInstanceId, dispatchBarrier, drainedThrough)
    }
}
internal data class ReceiverRetirementWitness(
    val executionId: WireUuid,
    val incarnation: WireUuid,
    val expected: ReceiverFence,
    val witnessId: WireUuid,
    val executorInstanceId: WireUuid,
    val dispatchBarrier: Long,
    val drainedThrough: Long,
)
internal fun receiverUuidV7(nowMillis: Long = System.currentTimeMillis()): WireUuid {
    require(nowMillis in 0..0xffffffffffffL)
    val bytes = ByteArray(16).also { SecureRandom().nextBytes(it) }
    for (i in 0..5) bytes[i] = (nowMillis ushr (40 - i * 8)).toByte()
    bytes[6] = ((bytes[6].toInt() and 0x0f) or 0x70).toByte()
    bytes[8] = ((bytes[8].toInt() and 0x3f) or 0x80).toByte()
    val buffer = java.nio.ByteBuffer.wrap(bytes)
    return WireUuid(UUID(buffer.long, buffer.long).toString())
}
