package com.ferrex.android.core.companion.wire

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*
import java.time.Instant
import java.util.UUID

/** Services c36ea253 receiver-owned EOF interface. Installation remains Runtime-owned. */
@Serializable data class SubmitQueueBoundary(val version: Int,
    @SerialName("operation_id") val operationId: WireUuid, @SerialName("issued_at") val issuedAt: String,
    @SerialName("expires_at") val expiresAt: String, @SerialName("expected_queue_revision") val expectedQueueRevision: Long,
    val expected: ExpectedPlayback, val snapshot: ReceiverSnapshot, val eof: JsonElement,
    // Null reads legacy declaration-only journals; no fresh dispatch may omit actual closure.
    @SerialName("closed_executor") val closedExecutor: RetiredExecutorQuiescence? = null)
@Serializable data class PrepareQueueBoundary(val version: Int,
    @SerialName("request_id") val requestId: WireUuid, @SerialName("issued_at") val issuedAt: String,
    val runtime: ReceiverSnapshot)
@Serializable sealed class QueueBoundaryChoice {
    @Serializable @SerialName("advance_normally") data object AdvanceNormally : QueueBoundaryChoice()
    @Serializable @SerialName("start_entry") data class StartEntry(val entry: QueueEntry) : QueueBoundaryChoice()
    @Serializable @SerialName("resume_continuation") data class ResumeContinuation(val context: ContextKind) : QueueBoundaryChoice()
}
@Serializable enum class QueueBoundaryState {
    @SerialName("selected") Selected, @SerialName("normal_advance_selected") NormalAdvanceSelected,
    @SerialName("completed_normally") CompletedNormally, @SerialName("load_authorized") LoadAuthorized,
    @SerialName("started") Started, @SerialName("waiting") Waiting, @SerialName("exhausted") Exhausted,
    @SerialName("load_unknown") LoadUnknown, @SerialName("load_failed_before_effect") LoadFailedBeforeEffect,
    @SerialName("superseded") Superseded,
}
@Serializable data class QueueBoundaryReceipt(val version: Int, @SerialName("operation_id") val operationId: WireUuid,
    val sequence: Long, @SerialName("accepted_at") val acceptedAt: String, @SerialName("expires_at") val expiresAt: String,
    val expected: ExpectedPlayback, @SerialName("queue_revision") val queueRevision: Long, val choice: QueueBoundaryChoice,
    val state: QueueBoundaryState, @SerialName("eof_accepted") val eofAccepted: Boolean,
    @SerialName("execution_id") val executionId: WireUuid?, val observed: ObservedEffect?, val reason: String?,
    @SerialName("target_failed_before_effect") val targetFailedBeforeEffect: ReplacementTargetBeforeEffect? = null) {
    /** Runtime OrdinaryServiceEofPort takes THIS receipt object, not the tagged outer reply. */
    fun receiptObject(): JsonObject = connectedJson.encodeToJsonElement(serializer(), this).jsonObject
    fun validateFor(original: SubmitQueueBoundary) {
        require(version == 1 && operationId == original.operationId && sequence > 0 && expected == original.expected && queueRevision >= 0)
        require(Instant.parse(expiresAt) > Instant.parse(acceptedAt))
        expected.fence.validate(); expected.context?.validate()
        if (choice is QueueBoundaryChoice.StartEntry) require(choice.entry.target is StartTarget.OrdinaryMedia && choice.entry.target.mediaId.playable)
        targetFailedBeforeEffect?.let { fact ->
            fact.expected.validate()
            require(eofAccepted && executionId == fact.executionId && observed == null && state != QueueBoundaryState.Started &&
                fact.expected.incarnation == expected.fence.incarnation && fact.expected.controlEpoch == expected.fence.controlEpoch &&
                fact.expected.localGeneration > expected.fence.localGeneration)
        }
        if (state == QueueBoundaryState.Started) require(eofAccepted && executionId != null && observed is ObservedEffect.Started)
    }
}

internal fun boundaryIdentityValid(id: WireUuid, issuedAt: String): Boolean = runCatching {
    val uuid = UUID.fromString(id.value)
    require(uuid.version() == 7 && uuid.variant() == 2)
    val stamp = uuid.mostSignificantBits ushr 16
    require(java.time.Duration.between(Instant.ofEpochMilli(stamp), Instant.parse(issuedAt)).toMillis() in -1000..1000)
}.isSuccess
/** Runtime's factual source gate. It neither grants a target load nor publishes queue capabilities. */
fun SubmitQueueBoundary.hasFactualSourceEof(): Boolean = runCatching {
    require(version == 1 && expectedQueueRevision >= 0 && boundaryIdentityValid(operationId, issuedAt))
    val issued = Instant.parse(issuedAt); val expires = Instant.parse(expiresAt)
    require(expires > issued && expires <= issued.plusSeconds(30))
    expected.fence.validate(); expected.context?.validate(); snapshot.validate()
    require(expected.snapshotSequence > 0 && snapshot.fence == expected.fence && snapshot.context == expected.context &&
        snapshot.sequence >= expected.snapshotSequence && snapshot.state == RuntimeState.Ended && snapshot.position != null)
    val closed = requireNotNull(closedExecutor)
    require(UUID.fromString(closed.witnessId.value).version() == 7 && closed.dispatchBarrier >= 0 && closed.drainedThrough == closed.dispatchBarrier)
    val node = eof.jsonObject
    val expectedKind = when (snapshot.context) {
        is PlaybackContext.Ordinary -> "ordinary"; is PlaybackContext.FiniteChannel -> "finite_channel"
        is PlaybackContext.PersonalChannel -> "personal_channel"; null -> error("EOF context missing")
    }
    require(node["kind"]?.jsonPrimitive?.content == expectedKind && node["request"] is JsonObject)
    // Preserve the original SDK request; validate its exact EOF ticket/sample without rebuilding it.
    if (snapshot.context is PlaybackContext.Ordinary) {
        val request = node.getValue("request").jsonObject
        require(request["terminal"]?.jsonPrimitive?.content == "eof")
        require(connectedJson.decodeFromJsonElement<OrdinaryViewingBinding>(request.getValue("binding")) == snapshot.context.binding)
        require((request["local_engine_generation"]?.jsonPrimitive?.longOrNull ?: 0) > 0 &&
            (request["event_sequence"]?.jsonPrimitive?.longOrNull ?: 0) > 0)
        require(request["position_ms"]?.jsonPrimitive?.longOrNull == snapshot.position.positionMs)
        val duration = request["duration_ms"]?.takeIf { it != JsonNull }?.jsonPrimitive?.longOrNull
        require(duration == snapshot.position.durationMs)
    } else {
        val request = node.getValue("request").jsonObject
        WireUuid(request.getValue("command_id").jsonPrimitive.content)
        WireUuid(request.getValue("device_id").jsonPrimitive.content)
        val command = request.getValue("command").jsonObject
        require(command.getValue("kind").jsonPrimitive.content ==
            if (snapshot.context is PlaybackContext.FiniteChannel) "advance" else "complete_item")
        require(command.getValue("reason").jsonPrimitive.content == "eof")
        val observation = command.getValue("observation").jsonObject
        when (val source = snapshot.context) {
            is PlaybackContext.FiniteChannel -> require(
                connectedJson.decodeFromJsonElement<ChannelPlaybackTicket>(command.getValue("ticket")) == source.ticket &&
                connectedJson.decodeFromJsonElement<ChannelPlaybackTicket>(observation.getValue("ticket")) == source.ticket)
            is PlaybackContext.PersonalChannel -> require(
                connectedJson.decodeFromJsonElement<PersonalChannelPlaybackTicket>(command.getValue("ticket")) == source.ticket &&
                connectedJson.decodeFromJsonElement<PersonalChannelPlaybackTicket>(observation.getValue("ticket")) == source.ticket)
            else -> error("Channel EOF source absent")
        }
        require(observation.getValue("local_engine_generation").jsonPrimitive.long > 0 &&
            observation.getValue("event_sequence").jsonPrimitive.long > 0 &&
            observation.getValue("position_ms").jsonPrimitive.long == snapshot.position.positionMs &&
            observation["duration_ms"]?.takeIf { it != JsonNull }?.jsonPrimitive?.longOrNull == snapshot.position.durationMs)
    }
}.isSuccess
/** Services95a9: actual source kind plus installed boundary signals, separate from target preparation. */
internal fun SubmitQueueBoundary.validForDispatch(): Boolean = hasFactualSourceEof() &&
    snapshot.context?.contextKind()?.let { it in snapshot.capabilities.contexts } == true &&
    setOf(ActionKind.QueueMove, ActionKind.QueueRemove).all { it in snapshot.capabilities.actions }
internal fun PrepareQueueBoundary.validFor(original: SubmitQueueBoundary): Boolean = runCatching {
    require(version == 1 && boundaryIdentityValid(requestId, issuedAt))
    runtime.validate()
    require(runtime.state == RuntimeState.Idle && runtime.context == null && runtime.position == null &&
        runtime.fence.incarnation == original.snapshot.fence.incarnation && runtime.fence.controlEpoch == original.snapshot.fence.controlEpoch &&
        runtime.fence.localGeneration > original.snapshot.fence.localGeneration && runtime.sequence > original.snapshot.sequence &&
        ContextKind.Ordinary in runtime.capabilities.contexts && ActionKind.PlaySelected in runtime.capabilities.actions)
}.isSuccess
internal fun PreparedPlayback.boundaryContext(): PlaybackContext = when (this) {
    is PreparedPlayback.Ordinary -> PlaybackContext.Ordinary(binding)
    is PreparedPlayback.FiniteChannel -> PlaybackContext.FiniteChannel(modeRevision, sessionRevision, ticket)
    is PreparedPlayback.PersonalChannel -> PlaybackContext.PersonalChannel(modeRevision, sessionRevision, ticket)
}
@Serializable data class QueueBoundaryPermit(@SerialName("execution_id") val executionId: WireUuid,
    @SerialName("operation_id") val operationId: WireUuid, @SerialName("expires_at") val expiresAt: String,
    val expected: ExpectedPlayback, val prepared: PreparedPlayback)
/** Released b5 boundary recovery facts. They never contain renewed execution authority. */
@Serializable data class RetiredQueueBoundaryFacts(val version: Int,
    @SerialName("original_auth_session_id") val originalAuthSessionId: WireUuid,
    @SerialName("authority_retired") val authorityRetired: Boolean,
    @SerialName("requires_fresh_selection") val requiresFreshSelection: Boolean,
    @SerialName("last_receipt") val lastReceipt: QueueBoundaryReceipt, val queue: QueueSnapshot,
    @SerialName("load_effect_unknown") val loadEffectUnknown: Boolean,
    @SerialName("retirement_request_id") val retirementRequestId: WireUuid? = null,
    @SerialName("witness_id") val witnessId: WireUuid? = null) {
    fun validateFor(original: SubmitQueueBoundary) {
        require(version == 1 && authorityRetired && requiresFreshSelection)
        lastReceipt.validateFor(original); queue.validate(64)
        require(loadEffectUnknown == (lastReceipt.executionId != null && lastReceipt.observed == null && lastReceipt.targetFailedBeforeEffect == null))
        require((retirementRequestId == null) == (witnessId == null))
    }
}
@Serializable data class RetireQueueBoundary(val version: Int,
    @SerialName("request_id") val requestId: WireUuid, @SerialName("issued_at") val issuedAt: String,
    @SerialName("original_auth_session_id") val originalAuthSessionId: WireUuid,
    @SerialName("execution_id") val executionId: WireUuid?, val expected: ReceiverFence,
    val quiescence: RetiredExecutorQuiescence)
@Serializable sealed class QueueBoundaryReply {
    @Serializable @SerialName("await_runtime") data class AwaitRuntime(val receipt: QueueBoundaryReceipt) : QueueBoundaryReply()
    @Serializable @SerialName("prepare") data class Prepare(val receipt: QueueBoundaryReceipt, val permit: QueueBoundaryPermit) : QueueBoundaryReply()
    @Serializable @SerialName("advance_normally") data class AdvanceNormally(val receipt: QueueBoundaryReceipt) : QueueBoundaryReply()
    @Serializable @SerialName("facts") data class Facts(val receipt: QueueBoundaryReceipt) : QueueBoundaryReply()
    fun factualReceipt(): QueueBoundaryReceipt = when (this) { is AwaitRuntime -> receipt; is Prepare -> receipt; is AdvanceNormally -> receipt; is Facts -> receipt }
    /** Read/retry paths strip ALL directives before returning or persisting. */
    fun factsOnly(): Facts = Facts(factualReceipt())
    fun validateFor(original: SubmitQueueBoundary) {
        factualReceipt().validateFor(original)
        if (this is Prepare) {
            require(permit.operationId == original.operationId && receipt.executionId == permit.executionId)
            permit.expected.fence.validate(); permit.expected.context?.validate()
            require(permit.expected.snapshotSequence > 0)
            java.time.Instant.parse(permit.expiresAt)
            when (val p = permit.prepared) {
                is PreparedPlayback.Ordinary -> { PlaybackContext.Ordinary(p.binding).validate(); require(p.initialViewingRevision > 0 && p.resumePositionMs >= 0) }
                is PreparedPlayback.FiniteChannel -> { PlaybackContext.FiniteChannel(p.modeRevision, p.sessionRevision, p.ticket).validate(); require(p.initialViewingRevision > 0 && p.resumePositionMs >= 0) }
                is PreparedPlayback.PersonalChannel -> { PlaybackContext.PersonalChannel(p.modeRevision, p.sessionRevision, p.ticket).validate(); require(p.initialViewingRevision > 0 && p.resumePositionMs >= 0) }
            }
        }
    }
}
