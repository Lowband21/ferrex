package com.ferrex.android.core.companion.wire

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

@Serializable data class AuthorizeChannelNext(val version: Int,
    @SerialName("request_id") val requestId: WireUuid, @SerialName("issued_at") val issuedAt: String,
    @SerialName("source_execution_id") val sourceExecutionId: WireUuid,
    @SerialName("expected_queue_revision") val expectedQueueRevision: Long,
    @SerialName("source_snapshot") val sourceSnapshot: ReceiverSnapshot,
    @SerialName("closed_executor") val closedExecutor: RetiredExecutorQuiescence,
    val observation: JsonElement, val runtime: ReceiverSnapshot)
internal fun Action.channelNextContext(expected: PlaybackContext?): ContextKind? = when {
    this == Action.NextItem && expected is PlaybackContext.FiniteChannel -> ContextKind.FiniteChannel
    this == Action.NextTurn && expected is PlaybackContext.PersonalChannel -> ContextKind.PersonalChannel
    else -> null
}
internal fun AuthorizeChannelNext.validFor(source: ExecutionPermit): Boolean = runCatching {
    val kind = source.action.channelNextContext(source.expected.context) ?: error("Channel Next source absent")
    require(version == 1 && sourceExecutionId == source.executionId && source.prepared == null && expectedQueueRevision > 0 && boundaryIdentityValid(requestId, issuedAt))
    sourceSnapshot.validate(); runtime.validate()
    require(sourceSnapshot.fence == source.expected.fence && sourceSnapshot.context == source.expected.context &&
        sourceSnapshot.sequence > source.expected.snapshotSequence && sourceSnapshot.state == RuntimeState.Paused &&
        runtime.context == null && runtime.state == RuntimeState.Idle && runtime.position == null &&
        runtime.fence.incarnation == sourceSnapshot.fence.incarnation && runtime.fence.controlEpoch == sourceSnapshot.fence.controlEpoch &&
        runtime.fence.localGeneration > sourceSnapshot.fence.localGeneration && runtime.sequence > sourceSnapshot.sequence &&
        kind in runtime.capabilities.contexts && source.action.actionKind() in runtime.capabilities.actions &&
        closedExecutor.dispatchBarrier >= 0 && closedExecutor.dispatchBarrier == closedExecutor.drainedThrough &&
        java.util.UUID.fromString(closedExecutor.witnessId.value).version() == 7)
    val node = observation.jsonObject
    require(node.getValue("kind").jsonPrimitive.content == if (kind == ContextKind.FiniteChannel) "finite_channel" else "personal_channel")
    val request = node.getValue("request").jsonObject
    WireUuid(request.getValue("command_id").jsonPrimitive.content); WireUuid(request.getValue("device_id").jsonPrimitive.content)
    val command = request.getValue("command").jsonObject
    require(command.getValue("kind").jsonPrimitive.content == if (kind == ContextKind.FiniteChannel) "checkpoint" else "skip_turn")
    val sample = requireNotNull(sourceSnapshot.position)
    val actual = command.getValue("observation").jsonObject
    when (val context = sourceSnapshot.context) {
        is PlaybackContext.FiniteChannel -> require(connectedJson.decodeFromJsonElement<ChannelPlaybackTicket>(actual.getValue("ticket")) == context.ticket)
        is PlaybackContext.PersonalChannel -> require(
            connectedJson.decodeFromJsonElement<PersonalChannelPlaybackTicket>(command.getValue("ticket")) == context.ticket &&
            connectedJson.decodeFromJsonElement<PersonalChannelPlaybackTicket>(actual.getValue("ticket")) == context.ticket &&
            request.getValue("expected_mode_revision").jsonPrimitive.long == context.modeRevision &&
            request.getValue("expected_session_revision").jsonPrimitive.long == context.sessionRevision)
        else -> error("Channel context absent")
    }
    require(actual.getValue("local_engine_generation").jsonPrimitive.long > 0 && actual.getValue("event_sequence").jsonPrimitive.long > 0 &&
        actual.getValue("position_ms").jsonPrimitive.long == sample.positionMs && actual["duration_ms"]?.jsonPrimitive?.longOrNull == sample.durationMs)
}.isSuccess
internal fun PreparedPlayback.validForChannelNext(source: PlaybackContext?): Boolean = runCatching {
    boundaryContext().validate()
    when {
        this is PreparedPlayback.FiniteChannel && source is PlaybackContext.FiniteChannel -> require(ticket.channelId == source.ticket.channelId && ticket.directiveId != source.ticket.directiveId && initialViewingRevision > 0 && resumePositionMs >= 0)
        this is PreparedPlayback.PersonalChannel && source is PlaybackContext.PersonalChannel -> require(ticket.channelId == source.ticket.channelId && ticket.directiveId != source.ticket.directiveId && initialViewingRevision > 0 && resumePositionMs >= 0)
        else -> error("Next target kind changed")
    }
}.isSuccess
internal fun CommandReceipt.advancesChannelNext(prior: CommandReceipt): Boolean =
    action.channelNextContext(expected.context) != null && expected == prior.expected && action == prior.action && operationId == prior.operationId &&
        prior.executionId != null && executionId != null && executionId != prior.executionId && prior.observed == null &&
        prior.execution in setOf(Execution.Authorized, Execution.Unknown) && prior.reason != "canonical_channel_next_after_native_closure" &&
        reason == "canonical_channel_next_after_native_closure" && execution in setOf(Execution.Authorized, Execution.Observed, Execution.Unknown)
