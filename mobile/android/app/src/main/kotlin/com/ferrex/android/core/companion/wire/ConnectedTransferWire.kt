package com.ferrex.android.core.companion.wire

import java.time.Instant
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

/** Released 11f paired-transfer DTOs with 3c source-reservation correction. */
@Serializable data class TransferEndpoint(@SerialName("grant_id") val grantId: WireUuid,
    @SerialName("grant_revision") val grantRevision: Long, val expected: ExpectedPlayback,
    @SerialName("expected_queue_revision") val expectedQueueRevision: Long)
@Serializable data class SubmitTransfer(val version: Int, @SerialName("operation_id") val operationId: WireUuid,
    @SerialName("issued_at") val issuedAt: String, @SerialName("expires_at") val expiresAt: String,
    val source: TransferEndpoint, val destination: TransferEndpoint,
    @SerialName("destination_placement") val destinationPlacement: Placement) {
    fun validate() {
        require(version in 1..2 && boundaryIdentityValid(operationId, issuedAt) && destinationPlacement == Placement.Now)
        val issued = Instant.parse(issuedAt); val expires = Instant.parse(expiresAt)
        require(expires > issued && expires <= issued.plusSeconds(30))
        for (endpoint in listOf(source, destination)) {
            endpoint.expected.fence.validate(); endpoint.expected.context?.validate()
            require(endpoint.grantRevision > 0 && endpoint.expectedQueueRevision > 0 && endpoint.expected.snapshotSequence > 0)
        }
        require(source.expected.fence.incarnation != destination.expected.fence.incarnation && source.expected.context != null && (version == 2 || destination.expected.context == null))
    }
}
@Serializable enum class TransferState {
    @SerialName("accepted") Accepted, @SerialName("source_pause_authorized") SourcePauseAuthorized,
    @SerialName("source_pause_unknown") SourcePauseUnknown, @SerialName("source_paused_observed") SourcePausedObserved,
    @SerialName("destination_start_authorized") DestinationStartAuthorized, @SerialName("destination_start_unknown") DestinationStartUnknown,
    @SerialName("destination_started") DestinationStarted, @SerialName("cancelled") Cancelled,
    @SerialName("superseded") Superseded, @SerialName("expired") Expired,
}
@OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
@Serializable data class TransferReceipt(val version: Int, @SerialName("operation_id") val operationId: WireUuid,
    @SerialName("destination_operation_id") val destinationOperationId: WireUuid, val sequence: Long,
    @SerialName("accepted_at") val acceptedAt: String, @SerialName("expires_at") val expiresAt: String,
    @SerialName("source_incarnation") val sourceIncarnation: WireUuid, @SerialName("destination_incarnation") val destinationIncarnation: WireUuid,
    @SerialName("source_queue_revision") val sourceQueueRevision: Long, @SerialName("destination_queue_revision") val destinationQueueRevision: Long,
    val state: TransferState, @SerialName("ownership_committed") val ownershipCommitted: Boolean,
    @SerialName("source_ownership_verified_at_close") val sourceOwnershipVerifiedAtClose: Boolean,
    @SerialName("source_execution_id") val sourceExecutionId: WireUuid?,
    @SerialName("source_failed_before_effect") val sourceFailedBeforeEffect: ReplacementTargetBeforeEffect?,
    @SerialName("destination_execution_id") val destinationExecutionId: WireUuid?, val observed: ObservedEffect?,
    @SerialName("target_failed_before_effect") val targetFailedBeforeEffect: ReplacementTargetBeforeEffect?, val reason: String?,
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER) val reliable: ReliableTransferFacts? = null) {
    fun validateFor(original: SubmitTransfer) {
        require(version in 1..2 && sequence > 0 && operationId == original.operationId && destinationOperationId != operationId &&
            sourceIncarnation == original.source.expected.fence.incarnation && destinationIncarnation == original.destination.expected.fence.incarnation &&
            sourceQueueRevision > 0 && destinationQueueRevision > 0 && Instant.parse(expiresAt) > Instant.parse(acceptedAt))
        if (original.version == 2) require(reliable != null)
        reliable?.let { it.validate() }
        if (observed != null) require(observed is ObservedEffect.Started && state == TransferState.DestinationStarted && ownershipCommitted && destinationExecutionId != null)
        if (state == TransferState.DestinationStarted) require(observed is ObservedEffect.Started)
        if (ownershipCommitted) require(sourceExecutionId != null && destinationExecutionId != null && sourceFailedBeforeEffect == null)
        if (state in setOf(TransferState.DestinationStartAuthorized, TransferState.DestinationStartUnknown, TransferState.DestinationStarted)) require(ownershipCommitted)
        if (sourceOwnershipVerifiedAtClose) require(!ownershipCommitted && state in setOf(TransferState.Cancelled, TransferState.Superseded))
        sourceFailedBeforeEffect?.let {
            it.expected.validate()
            require(!ownershipCommitted && it.executionId == sourceExecutionId && it.expected == original.source.expected.fence && observed == null)
        }
        targetFailedBeforeEffect?.let {
            it.expected.validate()
            require(ownershipCommitted && it.executionId == destinationExecutionId && observed == null &&
                it.expected.incarnation == destinationIncarnation && it.expected.controlEpoch == original.destination.expected.fence.controlEpoch &&
                it.expected.localGeneration > original.destination.expected.fence.localGeneration)
        }
    }
}
@Serializable data class AuthorizeTransferSource(@SerialName("request_id") val requestId: WireUuid,
    @SerialName("issued_at") val issuedAt: String, val snapshot: ReceiverSnapshot)
@Serializable data class QuiescedTransferSource(@SerialName("request_id") val requestId: WireUuid,
    @SerialName("issued_at") val issuedAt: String, @SerialName("execution_id") val executionId: WireUuid,
    @SerialName("source_queue_revision") val sourceQueueRevision: Long, val snapshot: ReceiverSnapshot,
    @SerialName("closed_executor") val closedExecutor: RetiredExecutorQuiescence, val heartbeat: JsonElement)
@Serializable data class PrepareTransferDestination(@SerialName("request_id") val requestId: WireUuid,
    @SerialName("issued_at") val issuedAt: String, val runtime: ReceiverSnapshot)
@Serializable data class TransferQuiescePermit(@SerialName("operation_id") val operationId: WireUuid,
    @SerialName("execution_id") val executionId: WireUuid, @SerialName("expires_at") val expiresAt: String, val expected: ExpectedPlayback)
@OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
@Serializable data class TransferDestinationPermit(@SerialName("operation_id") val operationId: WireUuid,
    @SerialName("destination_operation_id") val destinationOperationId: WireUuid,
    @SerialName("execution_id") val executionId: WireUuid, @SerialName("expires_at") val expiresAt: String,
    val expected: ExpectedPlayback, val prepared: PreparedPlayback,
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER) val reliable: ReliableTransferFacts? = null)
@Serializable sealed class TransferReply {
    @Serializable @SerialName("quiesce") data class Quiesce(val receipt: TransferReceipt, val permit: TransferQuiescePermit) : TransferReply()
    @Serializable @SerialName("prepare") data class Prepare(val receipt: TransferReceipt, val permit: TransferDestinationPermit) : TransferReply()
    @Serializable @SerialName("facts") data class Facts(val receipt: TransferReceipt) : TransferReply()
    fun receipt(): TransferReceipt = when (this) { is Quiesce -> receipt; is Prepare -> receipt; is Facts -> receipt }
}
@Serializable data class TransferDelivery(@SerialName("endpoint_operation_id") val endpointOperationId: WireUuid,
    @SerialName("payload_digest") val payloadDigest: String, val request: SubmitTransfer, val receipt: TransferReceipt)
@Serializable data class TransferEvent(val sequence: Long, val delivery: TransferDelivery)
@Serializable data class TransferEventPage(val events: List<TransferEvent>, @SerialName("next_sequence") val nextSequence: Long, val more: Boolean)
@Serializable enum class TransferEndpointRole { @SerialName("controller") Controller, @SerialName("source") Source, @SerialName("destination") Destination }
@Serializable data class RetireTransferEndpoint(val version: Int, @SerialName("request_id") val requestId: WireUuid,
    @SerialName("issued_at") val issuedAt: String, @SerialName("original_auth_session_id") val originalAuthSessionId: WireUuid,
    @SerialName("execution_id") val executionId: WireUuid?, val expected: ReceiverFence, val quiescence: RetiredExecutorQuiescence)
@Serializable data class RetiredTransferFacts(val version: Int, @SerialName("original_auth_session_id") val originalAuthSessionId: WireUuid,
    val endpoint: TransferEndpointRole, @SerialName("authority_retired") val authorityRetired: Boolean,
    @SerialName("requires_fresh_selection") val requiresFreshSelection: Boolean, val receipt: TransferReceipt,
    @SerialName("source_queue") val sourceQueue: QueueSnapshot, @SerialName("destination_queue") val destinationQueue: QueueSnapshot,
    @SerialName("source_pause_effect_unknown") val sourcePauseEffectUnknown: Boolean,
    @SerialName("destination_load_effect_unknown") val destinationLoadEffectUnknown: Boolean,
    @SerialName("source_retirement_witness_id") val sourceRetirementWitnessId: WireUuid?,
    @SerialName("destination_retirement_witness_id") val destinationRetirementWitnessId: WireUuid?) {
    fun validateFor(original: SubmitTransfer) {
        require(version == 1 && authorityRetired && requiresFreshSelection)
        receipt.validateFor(original); sourceQueue.validate(64); destinationQueue.validate(64)
        require(destinationLoadEffectUnknown == (receipt.destinationExecutionId != null && receipt.observed == null && receipt.targetFailedBeforeEffect == null))
        // Public receipts omit original source-quiescence packet; only eliminate impossible uncertainty.
        if (receipt.sourceExecutionId == null || receipt.sourceFailedBeforeEffect != null || receipt.ownershipCommitted ||
            receipt.state == TransferState.SourcePausedObserved) require(!sourcePauseEffectUnknown)
    }
}
internal fun TransferDelivery.validateFor(receiver: ReceiverFence, destination: Boolean) {
    request.validate(); receipt.validateFor(request)
    require(payloadDigest.length == 64 && payloadDigest.all { it in "0123456789abcdef" })
    val endpoint = if (destination) request.destination else request.source
    require(receiver.incarnation == endpoint.expected.fence.incarnation && endpointOperationId ==
        if (destination) receipt.destinationOperationId else request.operationId)
}
internal fun QuiescedTransferSource.validHeartbeat(): Boolean = runCatching {
    val sample = requireNotNull(snapshot.position)
    val node = heartbeat.jsonObject; val request = node.getValue("request").jsonObject
    val kind = when (snapshot.context) {
        is PlaybackContext.Ordinary -> "ordinary"; is PlaybackContext.FiniteChannel -> "finite_channel"
        is PlaybackContext.PersonalChannel -> "personal_channel"; null -> error("Source context absent")
    }
    require(node["kind"]?.jsonPrimitive?.content == kind)
    if (snapshot.context is PlaybackContext.Ordinary) {
        require(request["terminal"]?.jsonPrimitive?.content == "heartbeat" &&
            connectedJson.decodeFromJsonElement<OrdinaryViewingBinding>(request.getValue("binding")) == snapshot.context.binding)
        require((request["local_engine_generation"]?.jsonPrimitive?.longOrNull ?: 0) > 0 &&
            (request["event_sequence"]?.jsonPrimitive?.longOrNull ?: 0) > 0 &&
            (request["expected_viewing_revision"]?.jsonPrimitive?.longOrNull ?: 0) > 0 &&
            request["position_ms"]?.jsonPrimitive?.longOrNull == sample.positionMs)
        require(request["duration_ms"]?.takeIf { it != JsonNull }?.jsonPrimitive?.longOrNull == sample.durationMs)
    } // Channel SDK Checkpoint JSON remains unchanged; canonical server validates its exact ticket/sample.
}.isSuccess
@Serializable data class CancelCommand(@SerialName("expected_sequence") val expectedSequence: Long)
@OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
@Serializable data class SubmitTransferRecovery(val command: SubmitCommand,
    @SerialName("origin_operation_id") val originOperationId: WireUuid,
    @SerialName("expected_origin_sequence") val expectedOriginSequence: Long,
    @SerialName("expected_queue_revision") val expectedQueueRevision: Long,
    @kotlinx.serialization.EncodeDefault(kotlinx.serialization.EncodeDefault.Mode.NEVER)
    @SerialName("retired_queue_revision") val retiredQueueRevision: Long? = null)
typealias SubmitPlaybackRecovery = SubmitTransferRecovery
internal fun PreparedPlayback.validForTransfer(source: PlaybackContext?, clientDeviceId: String?): Boolean = runCatching {
    val context = boundaryContext(); context.validate()
    when (this) {
        is PreparedPlayback.Ordinary -> {
            val old = source as? PlaybackContext.Ordinary ?: error("Wrong source kind")
            require(initialViewingRevision > 0 && resumePositionMs >= 0 && binding.deviceId.value == clientDeviceId &&
                binding.viewingId == old.binding.viewingId && binding.mediaId == old.binding.mediaId && binding.canonicalMediaKey == old.binding.canonicalMediaKey &&
                binding.progressPolicy == old.binding.progressPolicy && binding.deliveryId != old.binding.deliveryId)
        }
        is PreparedPlayback.FiniteChannel -> {
            val old = source as? PlaybackContext.FiniteChannel ?: error("Wrong source kind")
            require(initialViewingRevision > 0 && resumePositionMs >= 0 && ticket.channelId == old.ticket.channelId &&
                ticket.sessionId == old.ticket.sessionId && ticket.occurrenceId == old.ticket.occurrenceId && ticket.mediaId == old.ticket.mediaId)
        }
        is PreparedPlayback.PersonalChannel -> {
            val old = source as? PlaybackContext.PersonalChannel ?: error("Wrong source kind")
            require(initialViewingRevision > 0 && resumePositionMs >= 0 && ticket.channelId == old.ticket.channelId &&
                ticket.sessionId == old.ticket.sessionId && ticket.occurrenceId == old.ticket.occurrenceId && ticket.mediaId == old.ticket.mediaId &&
                ticket.viewingBinding == old.ticket.viewingBinding)
        }
    }
}.isSuccess
internal fun transferContextCompatible(old: PlaybackContext?, next: PlaybackContext?): Boolean = when {
    old is PlaybackContext.FiniteChannel && next is PlaybackContext.FiniteChannel ->
        next.modeRevision >= old.modeRevision && next.sessionRevision >= old.sessionRevision && old.copy(modeRevision = next.modeRevision, sessionRevision = next.sessionRevision) == next
    old is PlaybackContext.PersonalChannel && next is PlaybackContext.PersonalChannel ->
        next.modeRevision >= old.modeRevision && next.sessionRevision >= old.sessionRevision && old.copy(modeRevision = next.modeRevision, sessionRevision = next.sessionRevision) == next
    else -> old == next
}
