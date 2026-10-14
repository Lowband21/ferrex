package com.ferrex.android.core.companion.wire

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

/** Exact e518 selected replacement input. stopped is the existing Runtime reporter's original JSON. */
@Serializable data class AuthorizeOrdinaryReplacement(val version: Int,
    @SerialName("request_id") val requestId: WireUuid, @SerialName("issued_at") val issuedAt: String,
    @SerialName("source_execution_id") val sourceExecutionId: WireUuid,
    @SerialName("source_snapshot") val sourceSnapshot: ReceiverSnapshot,
    @SerialName("closed_executor") val closedExecutor: RetiredExecutorQuiescence,
    val stopped: JsonElement, val runtime: ReceiverSnapshot)
@Serializable data class ReplacementTargetBeforeEffect(@SerialName("execution_id") val executionId: WireUuid, val expected: ReceiverFence) {
    fun validateFor(receipt: CommandReceipt) {
        expected.validate()
        require(receipt.execution != Execution.Observed && receipt.executionId == executionId &&
            receipt.expected.fence.incarnation == expected.incarnation && receipt.expected.fence.controlEpoch == expected.controlEpoch &&
            receipt.expected.fence.localGeneration < expected.localGeneration)
        val action = receipt.action as? Action.PlaySelected
        require(receipt.action.channelNextContext(receipt.expected.context) != null ||
            receipt.action == Action.NextEpisode && (receipt.expected.context as? PlaybackContext.Ordinary)?.binding?.mediaId?.kind == MediaId.Kind.Episode ||
            action?.placement == Placement.Now && (action.channelStartContext() != null ||
                action.target is StartTarget.OrdinaryMedia))
    }
}
@Serializable sealed class OrdinaryReplacementReply {
    @Serializable @SerialName("prepare") data class Prepare(val receipt: CommandReceipt, val permit: ExecutionPermit) : OrdinaryReplacementReply()
    @Serializable @SerialName("facts") data class Facts(val receipt: CommandReceipt,
        @SerialName("target_failed_before_effect") val targetFailedBeforeEffect: ReplacementTargetBeforeEffect? = null) : OrdinaryReplacementReply()
}

internal fun PreparedPlayback.Ordinary.validFor(target: StartTarget.OrdinaryMedia, receiverClientId: String?): Boolean = runCatching {
    PlaybackContext.Ordinary(binding).validate()
    require(binding.mediaId == target.mediaId && binding.deviceId.value == receiverClientId && initialViewingRevision > 0 && resumePositionMs >= 0)
    require((binding.mediaId.kind == MediaId.Kind.Movie && binding.canonicalMediaKey is CanonicalMediaKey.Movie) ||
        (binding.mediaId.kind == MediaId.Kind.Episode && binding.canonicalMediaKey is CanonicalMediaKey.Episode))
}.isSuccess
/** The server chose and captured the exact successor; this checks its identity geometry, never selects one. */
internal fun PreparedPlayback.Ordinary.validForNextEpisode(source: PlaybackContext?, receiverClientId: String?): Boolean = runCatching {
    val original = (source as? PlaybackContext.Ordinary)?.binding ?: error("Ordinary source absent")
    val oldKey = original.canonicalMediaKey as? CanonicalMediaKey.Episode ?: error("Episode source absent")
    val newKey = binding.canonicalMediaKey as? CanonicalMediaKey.Episode ?: error("Episode target absent")
    PlaybackContext.Ordinary(binding).validate()
    require(original.mediaId.kind == MediaId.Kind.Episode && binding.mediaId.kind == MediaId.Kind.Episode && binding.mediaId != original.mediaId &&
        binding.deviceId.value == receiverClientId && binding.viewingId != original.viewingId && binding.progressPolicy == ProgressPolicy.Ordinary &&
        initialViewingRevision > 0 && resumePositionMs >= 0 && newKey.provider == oldKey.provider && newKey.seriesId == oldKey.seriesId &&
        (newKey.seasonNumber > oldKey.seasonNumber || newKey.seasonNumber == oldKey.seasonNumber && newKey.episodeNumber > oldKey.episodeNumber))
}.isSuccess
internal fun AuthorizeOrdinaryReplacement.validFor(source: ExecutionPermit): Boolean = runCatching {
    require(version == 1 && sourceExecutionId == source.executionId && source.prepared == null)
    sourceSnapshot.validate(); runtime.validate()
    require(sourceSnapshot.fence == source.expected.fence && sourceSnapshot.context == source.expected.context &&
        sourceSnapshot.context is PlaybackContext.Ordinary && sourceSnapshot.sequence >= source.expected.snapshotSequence &&
        sourceSnapshot.state in setOf(RuntimeState.Paused, RuntimeState.Ended))
    require(runtime.context == null && runtime.state == RuntimeState.Idle && runtime.position == null &&
        runtime.fence.incarnation == sourceSnapshot.fence.incarnation && runtime.fence.controlEpoch == sourceSnapshot.fence.controlEpoch &&
        runtime.fence.localGeneration > sourceSnapshot.fence.localGeneration && runtime.sequence > sourceSnapshot.sequence &&
        ((source.action as? Action.PlaySelected)?.target?.contextKind() ?: ContextKind.Ordinary) in runtime.capabilities.contexts && ActionKind.PlaySelected in runtime.capabilities.actions)
    require(closedExecutor.dispatchBarrier >= 0 && closedExecutor.dispatchBarrier == closedExecutor.drainedThrough &&
        java.util.UUID.fromString(closedExecutor.witnessId.value).version() == 7)
    val stamp = java.util.UUID.fromString(requestId.value)
    require(stamp.version() == 7 && stamp.variant() == 2 && java.time.Duration.between(java.time.Instant.ofEpochMilli(stamp.mostSignificantBits ushr 16),
        java.time.Instant.parse(issuedAt)).toMillis() in -1000..1000)
    val observation = stopped.jsonObject
    require(observation.getValue("kind").jsonPrimitive.content == "ordinary")
    val request = observation.getValue("request").jsonObject
    WireUuid(request.getValue("command_id").jsonPrimitive.content)
    require(connectedJson.decodeFromJsonElement<OrdinaryViewingBinding>(request.getValue("binding")) == (sourceSnapshot.context as PlaybackContext.Ordinary).binding)
    val actual = requireNotNull(sourceSnapshot.position)
    require(request.getValue("terminal").jsonPrimitive.content == "stop" &&
        request.getValue("local_engine_generation").jsonPrimitive.long > 0 &&
        request.getValue("event_sequence").jsonPrimitive.long > 0 &&
        request.getValue("position_ms").jsonPrimitive.long == actual.positionMs &&
        request.getValue("duration_ms").jsonPrimitive.longOrNull == actual.durationMs &&
        request.getValue("expected_viewing_revision").jsonPrimitive.long >= 0)
}.isSuccess

internal val ordinaryReplacementReasons = setOf("replacement_source_closed_before_load",
    "replacement_source_closed_load_failed_before_effect", "replacement_source_closed_load_unconfirmed")
/** One reviewed source-quiesce -> target-load ID transition, never an arbitrary execution replacement. */
internal fun CommandReceipt.advancesOrdinaryReplacement(prior: CommandReceipt): Boolean =
    (action == Action.NextEpisode && (expected.context as? PlaybackContext.Ordinary)?.binding?.mediaId?.kind == MediaId.Kind.Episode ||
        action is Action.PlaySelected && action.placement == Placement.Now && (action.target is StartTarget.OrdinaryMedia || action.channelStartContext() != null)) &&
        expected.context is PlaybackContext.Ordinary && expected == prior.expected && action == prior.action && operationId == prior.operationId &&
        prior.executionId != null && executionId != null && prior.executionId != executionId && prior.observed == null &&
        prior.execution in setOf(Execution.Authorized, Execution.Unknown) && prior.reason !in ordinaryReplacementReasons &&
        reason in ordinaryReplacementReasons && execution in setOf(Execution.Authorized, Execution.Unknown, Execution.Observed)

internal fun ChannelStartOutcome?.ordinaryReplacementNoLoadReason(): String? = when (this) {
    ChannelStartOutcome.Waiting -> "replacement_source_closed_channel_waiting"
    ChannelStartOutcome.Exhausted -> "replacement_source_closed_channel_exhausted"
    ChannelStartOutcome.NeedsAttention -> "replacement_source_closed_channel_needs_attention"
    else -> null
}
