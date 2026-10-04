package com.ferrex.android.core.handoff

import com.ferrex.android.core.playback.PlaybackRouteContract

/** No transport implementation: these are fenced UI intents for a future service adapter. */
data class HandoffAuthority(val serverUrl: String, val accountId: String, val authSession: String)
data class RoomFence(val roomId: String, val sessionId: String, val revision: Long, val currentOccurrenceId: String)
data class SelectedRoom(val authority: HandoffAuthority, val name: String, val fence: RoomFence)
enum class SendTiming { Now, Next }
enum class ChannelTime { Resumable, Broadcast }
data class AcceptedProgramEntry(val occurrenceId: String, val route: PlaybackRouteContract, val title: String)
data class ChannelViewingPosition(
    val channelId: String, val mode: ChannelTime, val programRevision: Long,
    val cursorOccurrenceId: String, val cursorPositionMs: Long,
    val stationEpochMs: Long? = null, val behindLiveMs: Long = 0,
) {
    init { require(cursorPositionMs >= 0 && behindLiveMs >= 0); require(mode != ChannelTime.Broadcast || stationEpochMs != null) }
}
data class ViewingSessionSnapshot(
    val sessionId: String, val revision: Long, val route: PlaybackRouteContract,
    val positionMs: Long, val acceptedQueue: List<AcceptedProgramEntry>,
    val channel: ChannelViewingPosition? = null,
) { init { require(positionMs >= 0) } }
sealed interface HandoffDestination {
    data class Room(val selected: SelectedRoom) : HandoffDestination
    data class Phone(val deviceId: String) : HandoffDestination
}
sealed interface HandoffPayload {
    data class Browsed(val route: PlaybackRouteContract, val title: String, val timing: SendTiming) : HandoffPayload
    data class MovingSession(val snapshot: ViewingSessionSnapshot, val sourceDeviceId: String) : HandoffPayload
}
data class HandoffRequest(
    val commandId: String, val authority: HandoffAuthority, val observedRoom: RoomFence,
    val destination: HandoffDestination, val payload: HandoffPayload,
) {
    init {
        require(commandId.isNotBlank())
        require(payload !is HandoffPayload.Browsed || destination is HandoffDestination.Room)
        if (destination is HandoffDestination.Phone && payload is HandoffPayload.MovingSession) {
            require(payload.sourceDeviceId == observedRoom.roomId)
            require(payload.snapshot.sessionId == observedRoom.sessionId)
            require(payload.snapshot.revision == observedRoom.revision)
        }
        if (destination is HandoffDestination.Room) {
            require(destination.selected.authority == authority)
            require(destination.selected.fence == observedRoom)
        }
    }
}
enum class HandoffPhase { Pending, Unknown, NeedsReview, Confirmed }
enum class DestinationResult { Playing, Queued }
/** An adapter must obtain this from authoritative readback, never the artwork animation. */
data class DestinationObservation(
    val commandId: String, val authority: HandoffAuthority, val acceptedFence: RoomFence,
    val destination: HandoffDestination, val acceptedPayload: HandoffPayload,
    val result: DestinationResult,
)
data class HandoffOperation(val request: HandoffRequest, val phase: HandoffPhase = HandoffPhase.Pending) {
    val mayStopSourcePlayback: Boolean get() = phase == HandoffPhase.Confirmed && request.payload is HandoffPayload.MovingSession
    val readbackCommandId: String get() = request.commandId
    fun responseLost() = if (phase == HandoffPhase.Pending) copy(phase = HandoffPhase.Unknown) else this
    fun targetChanged(actual: RoomFence): HandoffOperation = if (actual != request.observedRoom && phase != HandoffPhase.Confirmed) copy(phase = HandoffPhase.NeedsReview) else this
    fun observe(observation: DestinationObservation): HandoffOperation {
        if (phase == HandoffPhase.NeedsReview || phase == HandoffPhase.Confirmed) return this
        val matches = observation.commandId == request.commandId && observation.authority == request.authority &&
            observation.acceptedFence == request.observedRoom && observation.destination == request.destination && observation.acceptedPayload == request.payload
        val resultMatches = when (val payload = request.payload) {
            is HandoffPayload.MovingSession -> observation.result == DestinationResult.Playing
            is HandoffPayload.Browsed -> observation.result == if (payload.timing == SendTiming.Next) DestinationResult.Queued else DestinationResult.Playing
        }
        return if (matches && resultMatches) copy(phase = HandoffPhase.Confirmed) else copy(phase = HandoffPhase.Unknown)
    }
}
/** Next is immediately after current, leaving the prior queue's relative order intact. */
fun previewNextQueue(newOneOff: AcceptedProgramEntry, priorQueue: List<AcceptedProgramEntry>): List<AcceptedProgramEntry> = listOf(newOneOff) + priorQueue
