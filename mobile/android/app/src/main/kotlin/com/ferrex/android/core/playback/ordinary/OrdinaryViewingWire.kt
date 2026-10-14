package com.ferrex.android.core.playback.ordinary

import com.ferrex.android.core.companion.wire.*
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

/** Existing watch endpoint DTOs; complete issued binding is shared with Companion. */
@Serializable internal data class BeginOrdinaryViewingRequest(
    val intent: StartIntent,
    @SerialName("command_id") val commandId: WireUuid,
    @SerialName("media_id") val mediaId: MediaId,
    @SerialName("resume_viewing_id") val resumeViewingId: WireUuid?,
)
@Serializable internal enum class OrdinaryTerminal {
    @SerialName("heartbeat") Heartbeat, @SerialName("eof") Eof, @SerialName("stop") Stop,
}
@Serializable internal data class OrdinaryViewingObservationRequest(
    @SerialName("command_id") val commandId: WireUuid,
    val binding: OrdinaryViewingBinding,
    @SerialName("local_engine_generation") val localEngineGeneration: Long,
    @SerialName("event_sequence") val eventSequence: Long,
    @SerialName("position_ms") val positionMs: Long,
    @SerialName("duration_ms") val durationMs: Long?,
    val terminal: OrdinaryTerminal,
    @SerialName("expected_viewing_revision") val expectedViewingRevision: Long,
)
@Serializable internal data class OrdinaryViewingReceipt(
    @SerialName("command_id") val commandId: WireUuid,
    @SerialName("viewing_id") val viewingId: WireUuid,
    @SerialName("accepted_event_sequence") val acceptedEventSequence: Long,
    @SerialName("viewing_revision") val viewingRevision: Long,
    @SerialName("ordinary_watch_revision") val ordinaryWatchRevision: Long,
    @SerialName("global_watch_revision") val globalWatchRevision: Long,
    @SerialName("completion_applied") val completionApplied: Boolean,
    @SerialName("playback_closed") val playbackClosed: Boolean,
)
