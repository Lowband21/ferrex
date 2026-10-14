package com.ferrex.android.core.companion.wire

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

/** Services2c: Runtime supplies original SDK Checkpoint and its joined native closure verbatim. */
@Serializable data class AuthorizeChannelSourceReplacement(val version: Int,
    @SerialName("request_id") val requestId: WireUuid, @SerialName("issued_at") val issuedAt: String,
    @SerialName("source_execution_id") val sourceExecutionId: WireUuid,
    @SerialName("expected_queue_revision") val expectedQueueRevision: Long,
    @SerialName("source_snapshot") val sourceSnapshot: ReceiverSnapshot,
    @SerialName("closed_executor") val closedExecutor: RetiredExecutorQuiescence,
    val checkpoint: JsonElement, val runtime: ReceiverSnapshot)

internal fun PlaybackContext?.isChannelSource(): Boolean = this is PlaybackContext.FiniteChannel || this is PlaybackContext.PersonalChannel
internal fun StartTarget.contextKind(): ContextKind = when (this) {
    is StartTarget.OrdinaryMedia -> ContextKind.Ordinary
    is StartTarget.FiniteChannel -> ContextKind.FiniteChannel
    is StartTarget.PersonalChannel -> ContextKind.PersonalChannel
}
internal fun AuthorizeChannelSourceReplacement.validFor(source: ExecutionPermit): Boolean = runCatching {
    require(version == 1 && expectedQueueRevision > 0 && boundaryIdentityValid(requestId, issuedAt) &&
        sourceExecutionId == source.executionId && source.prepared == null && source.expected.context.isChannelSource())
    val selected = source.action as? Action.PlaySelected ?: error("Selected Now absent")
    require(selected.placement == Placement.Now)
    sourceSnapshot.validate(); runtime.validate()
    require(sourceSnapshot.fence == source.expected.fence && sourceSnapshot.context == source.expected.context &&
        sourceSnapshot.sequence >= source.expected.snapshotSequence && sourceSnapshot.state == RuntimeState.Paused)
    require(runtime.context == null && runtime.state == RuntimeState.Idle && runtime.position == null &&
        runtime.fence.incarnation == sourceSnapshot.fence.incarnation && runtime.fence.controlEpoch == sourceSnapshot.fence.controlEpoch &&
        runtime.fence.localGeneration > sourceSnapshot.fence.localGeneration && runtime.sequence > sourceSnapshot.sequence &&
        selected.target.contextKind() in runtime.capabilities.contexts && ActionKind.PlaySelected in runtime.capabilities.actions)
    require(closedExecutor.dispatchBarrier >= 0 && closedExecutor.dispatchBarrier == closedExecutor.drainedThrough &&
        java.util.UUID.fromString(closedExecutor.witnessId.value).version() == 7 &&
        java.util.UUID.fromString(closedExecutor.executorInstanceId.value) != java.util.UUID(0, 0))
    val node = checkpoint.jsonObject
    val kind = if (sourceSnapshot.context is PlaybackContext.FiniteChannel) "finite_channel" else "personal_channel"
    require(node.getValue("kind").jsonPrimitive.content == kind)
    val request = node.getValue("request").jsonObject
    WireUuid(request.getValue("command_id").jsonPrimitive.content)
    WireUuid(request.getValue("device_id").jsonPrimitive.content)
    val command = request.getValue("command").jsonObject
    require(command.getValue("kind").jsonPrimitive.content == "checkpoint")
    val observation = command.getValue("observation").jsonObject
    when (val context = sourceSnapshot.context) {
        is PlaybackContext.FiniteChannel -> require(connectedJson.decodeFromJsonElement<ChannelPlaybackTicket>(observation.getValue("ticket")) == context.ticket)
        is PlaybackContext.PersonalChannel -> require(connectedJson.decodeFromJsonElement<PersonalChannelPlaybackTicket>(observation.getValue("ticket")) == context.ticket)
        else -> error("Channel source absent")
    }
    val sample = requireNotNull(sourceSnapshot.position)
    require(observation.getValue("local_engine_generation").jsonPrimitive.long > 0 &&
        observation.getValue("event_sequence").jsonPrimitive.long > 0 &&
        observation.getValue("position_ms").jsonPrimitive.long == sample.positionMs &&
        observation.getValue("duration_ms").jsonPrimitive.longOrNull == sample.durationMs)
    // SDK request revisions and independent counters remain original; the server performs canonical admission.
}.isSuccess

internal val channelSourceReplacementReasons = setOf("channel_source_suspended_before_load",
    "channel_source_suspended_target_load_failed_before_effect", "channel_source_suspended_target_load_unconfirmed")
internal fun CommandReceipt.advancesChannelSourceReplacement(prior: CommandReceipt): Boolean =
    action is Action.PlaySelected && action.placement == Placement.Now && expected.context.isChannelSource() &&
        expected == prior.expected && action == prior.action && operationId == prior.operationId &&
        prior.executionId != null && executionId != null && prior.executionId != executionId && prior.observed == null &&
        prior.execution in setOf(Execution.Authorized, Execution.Unknown) && prior.reason !in channelSourceReplacementReasons &&
        reason in channelSourceReplacementReasons && execution in setOf(Execution.Authorized, Execution.Unknown, Execution.Observed)
