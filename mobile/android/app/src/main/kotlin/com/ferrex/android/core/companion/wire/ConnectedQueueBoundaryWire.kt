package com.ferrex.android.core.companion.wire

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

/** Frozen queue declarations. No guessed route or execution installation is provided here. */
@Serializable data class SubmitQueueBoundary(val version: Int,
    @SerialName("operation_id") val operationId: WireUuid, @SerialName("issued_at") val issuedAt: String,
    @SerialName("expires_at") val expiresAt: String, @SerialName("expected_queue_revision") val expectedQueueRevision: Long,
    val expected: ExpectedPlayback, val snapshot: ReceiverSnapshot, val eof: JsonElement)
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
    @SerialName("execution_id") val executionId: WireUuid?, val observed: ObservedEffect?, val reason: String?) {
    /** Runtime OrdinaryServiceEofPort takes THIS receipt object, not the tagged outer reply. */
    fun receiptObject(): JsonObject = connectedJson.encodeToJsonElement(serializer(), this).jsonObject
    fun validateFor(original: SubmitQueueBoundary) {
        require(version == 1 && operationId == original.operationId && sequence > 0 && expected == original.expected && queueRevision >= 0)
        expected.fence.validate(); expected.context?.validate()
        if (choice is QueueBoundaryChoice.StartEntry) require(choice.entry.target is StartTarget.OrdinaryMedia && choice.entry.target.mediaId.playable)
    }
}
@Serializable data class QueueBoundaryPermit(@SerialName("execution_id") val executionId: WireUuid,
    @SerialName("operation_id") val operationId: WireUuid, @SerialName("expires_at") val expiresAt: String,
    val expected: ExpectedPlayback, val prepared: PreparedPlayback)
@Serializable sealed class QueueBoundaryReply {
    @Serializable @SerialName("prepare") data class Prepare(val receipt: QueueBoundaryReceipt, val permit: QueueBoundaryPermit) : QueueBoundaryReply()
    @Serializable @SerialName("advance_normally") data class AdvanceNormally(val receipt: QueueBoundaryReceipt) : QueueBoundaryReply()
    @Serializable @SerialName("facts") data class Facts(val receipt: QueueBoundaryReceipt) : QueueBoundaryReply()
    fun factualReceipt(): QueueBoundaryReceipt = when (this) { is Prepare -> receipt; is AdvanceNormally -> receipt; is Facts -> receipt }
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
