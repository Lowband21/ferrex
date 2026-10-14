package com.ferrex.android.core.companion.wire

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** Exact Services b1139e61 idle channel Start response; no-load is a canonical fact, not native Started. */
@Serializable enum class ChannelStartOutcome {
    @SerialName("prepared") Prepared, @SerialName("waiting") Waiting,
    @SerialName("exhausted") Exhausted, @SerialName("needs_attention") NeedsAttention,
}
@Serializable sealed class ChannelStartReply {
    @Serializable @SerialName("prepare") data class Prepare(val receipt: CommandReceipt, val permit: ExecutionPermit) : ChannelStartReply()
    @Serializable @SerialName("facts") data class Facts(val receipt: CommandReceipt, val outcome: ChannelStartOutcome?,
        @SerialName("target_failed_before_effect") val targetFailedBeforeEffect: ReplacementTargetBeforeEffect? = null) : ChannelStartReply()
}
/** Services337 separate explicit recovery, using a fresh ordinary command row and original known fact. */
@Serializable data class SubmitChannelRecovery(val command: SubmitCommand,
    @SerialName("origin_operation_id") val originOperationId: WireUuid,
    @SerialName("expected_origin_sequence") val expectedOriginSequence: Long,
    @SerialName("expected_queue_revision") val expectedQueueRevision: Long)
@OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
@Serializable data class SubmitQueueReturnResume(val command: SubmitCommand,
    @SerialName("expected_queue_revision") val expectedQueueRevision: Long,
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    @SerialName("retired_queue") val retiredQueue: RetiredWaitingQueue? = null)
@Serializable data class RetiredWaitingQueue(@SerialName("origin_operation_id") val originOperationId: WireUuid,
    @SerialName("expected_queue_revision") val expectedQueueRevision: Long)
@OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
@Serializable data class QueueReturnTargetFacts(val version: Int, @SerialName("queue_revision") val queueRevision: Long,
    val target: StartTarget,
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    @SerialName("retired_queue") val retiredQueue: RetiredWaitingQueue? = null)
@OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
@Serializable data class SubmitQueuedPlaybackRecovery(val command: SubmitCommand,
    @SerialName("origin_operation_id") val originOperationId: WireUuid,
    @SerialName("expected_origin_sequence") val expectedOriginSequence: Long,
    @SerialName("expected_queue_revision") val expectedQueueRevision: Long,
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    @SerialName("retired_queue_revision") val retiredQueueRevision: Long? = null)
internal fun Action.channelStartContext(): ContextKind? = when (val target = (this as? Action.PlaySelected)?.takeIf { it.placement == Placement.Now }?.target) {
    is StartTarget.FiniteChannel -> ContextKind.FiniteChannel
    is StartTarget.PersonalChannel -> ContextKind.PersonalChannel
    else -> null
}
internal fun ChannelStartReply.Facts.validFor(id: WireUuid, expected: ExpectedPlayback, action: Action): Boolean = runCatching {
    val selected = action as? Action.PlaySelected
    val next = action.channelNextContext(expected.context) != null
    require((next || selected?.placement == Placement.Now) && receipt.version == 1 && receipt.sequence > 0 &&
        receipt.operationId == id && receipt.expected == expected && receipt.action == action)
    if (outcome in setOf(ChannelStartOutcome.Waiting, ChannelStartOutcome.Exhausted, ChannelStartOutcome.NeedsAttention)) {
        require((next || action.channelStartContext() != null) && receipt.execution == Execution.Observed &&
            (receipt.executionId == null || expected.context.isChannelSource() || expected.context is PlaybackContext.Ordinary && action.channelStartContext() != null) &&
            receipt.observed == null && targetFailedBeforeEffect == null)
    } else require(receipt.observedWitnessPresent())
    require(selected?.target !is StartTarget.OrdinaryMedia || outcome == null)
    targetFailedBeforeEffect?.validateFor(receipt)
}.isSuccess
internal fun PreparedPlayback.validForChannel(target: StartTarget): Boolean = runCatching {
    boundaryContext().validate()
    when (this) {
        is PreparedPlayback.FiniteChannel -> require(target is StartTarget.FiniteChannel && ticket.channelId == target.channelId && initialViewingRevision > 0 && resumePositionMs >= 0)
        is PreparedPlayback.PersonalChannel -> require(target is StartTarget.PersonalChannel && ticket.channelId == target.channelId && initialViewingRevision > 0 && resumePositionMs >= 0)
        is PreparedPlayback.Ordinary -> error("Channel endpoint cannot authorize an ordinary target")
    }
}.isSuccess
