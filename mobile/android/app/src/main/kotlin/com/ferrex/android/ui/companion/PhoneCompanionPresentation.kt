package com.ferrex.android.ui.companion

import com.ferrex.android.core.companion.*

/** Observed presentation for the approved phone leaves; requested values never replace readback. */
data class PhoneCompanionPresentation(
    val destination: String,
    val destinationStatus: DestinationStatus,
    val title: String?,
    val subtitle: String?,
    val status: String,
    val observedPositionMillis: Long?,
    val observationAgeMillis: Long?,
    val controls: Set<CompanionCapability>,
    val nextLabel: String?,
    val oneOffs: List<CompanionOneOff>,
    val audioTracks: List<CompanionTrack>,
    val subtitleTracks: List<CompanionTrack>,
    val operationStatus: CompanionOperationStatus?,
    val problem: String?,
    val continuation: CompanionContinuation? = null,
    val queueBoundaryPending: Boolean = false,
    val supportedControls: Set<CompanionCapability> = controls,
    val playbackStatus: CompanionPlaybackStatus? = null,
    val durationMillis: Long? = null,
    val volume: Float? = null,
    val muted: Boolean? = null,
    val sessionId: String? = null,
    val next: CompanionNext? = null,
    val operationId: String? = null,
    val platform: CompanionPlatform? = null,
    val actionFence: CompanionActionFence? = null,
) {
    companion object {
        fun from(state: CompanionState, now: Long): PhoneCompanionPresentation {
            val o = state.observation
            val commands = listOf(CompanionCommand.Play, CompanionCommand.Pause,
                CompanionCommand.Seek(o?.positionMillis ?: 0), CompanionCommand.Next(CompanionNext.Episode),
                CompanionCommand.Next(CompanionNext.Item), CompanionCommand.Next(CompanionNext.Turn), CompanionCommand.Volume(o?.volume ?: 1f),
                CompanionCommand.Mute(o?.muted ?: false))
            val names = listOf(CompanionCapability.Play, CompanionCapability.Pause, CompanionCapability.Seek,
                CompanionCapability.NextEpisode, CompanionCapability.NextItem, CompanionCapability.NextTurn, CompanionCapability.Volume, CompanionCapability.Mute)
            val controls = commands.zip(names).filter { CompanionController.canRequest(state, it.first, now) }.map { it.second }.toMutableSet()
            if (o?.audioTracks?.any { CompanionController.canRequest(state, CompanionCommand.AudioTrack(it.id), now) } == true) controls += CompanionCapability.AudioTrack
            if (CompanionController.canRequest(state, CompanionCommand.SubtitleTrack(null), now)) controls += CompanionCapability.SubtitleTrack
            if (o?.oneOffs?.any { CompanionController.canRequest(state, CompanionCommand.RemoveOneOff(it.id), now) } == true) controls += CompanionCapability.RemoveOneOff
            if (o?.oneOffs?.any { CompanionController.canRequest(state, CompanionCommand.MoveOneOff(it.id, null), now) } == true) controls += CompanionCapability.MoveOneOff
            val reported = o?.capabilities.orEmpty() intersect (state.selection?.allowed ?: o?.capabilities.orEmpty())
            val supported = reported.filterTo(mutableSetOf()) { capability -> when (capability) {
                CompanionCapability.NextEpisode -> o?.next == CompanionNext.Episode
                CompanionCapability.NextItem -> o?.next == CompanionNext.Item
                CompanionCapability.NextTurn -> o?.next == CompanionNext.Turn
                else -> true
            } }
            val stale = o != null && (!state.observationFresh || o.freshUntilMillis <= now || state.selection == null)
            return PhoneCompanionPresentation(state.destination?.label ?: "Choose destination", state.destinationStatus,
                o?.title?.takeIf { it.isNotBlank() }, o?.subtitle, if (stale) "Last observed" else when (o?.status) {
                    CompanionPlaybackStatus.Idle -> "Nothing playing"
                    CompanionPlaybackStatus.Loading -> "Starting"
                    CompanionPlaybackStatus.Seeking -> "Seeking"
                    CompanionPlaybackStatus.Playing -> "Playing"
                    CompanionPlaybackStatus.Paused -> "Paused"
                    CompanionPlaybackStatus.Ended -> "Finished"
                    CompanionPlaybackStatus.Failed -> "Playback unavailable"
                    null -> if (state.destination == null) "Choose a running device to see playback." else "No playback observed"
                },
                o?.positionMillis, o?.let { (now - it.observedAtMillis).coerceAtLeast(0) }, controls,
                when (o?.next) { CompanionNext.Episode -> "Next episode"; CompanionNext.Item -> "Next item"; CompanionNext.Turn -> "Next turn"; null -> null },
                o?.oneOffs.orEmpty(), o?.audioTracks.orEmpty(), o?.subtitleTracks.orEmpty(), state.operation?.status,
                if (state.problem == null) null else if (state.destinationStatus == DestinationStatus.Unavailable) "Destination unavailable" else "Check status before another request",
                o?.continuation, o?.queueBoundaryPending ?: false, supported, o?.status, o?.durationMillis, o?.volume, o?.muted,
                o?.sessionId, o?.next, state.operation?.operation?.id,
                state.targets.firstOrNull { it.key == state.destination?.key }?.platform ?: state.selection?.target?.platform,
                CompanionActionFence.capture(state))
        }
    }
}

internal fun CompanionOperationStatus.phoneStatus(): String = when (this) {
    CompanionOperationStatus.Sending -> "Sending"
    CompanionOperationStatus.Accepted -> "Waiting for destination"
    CompanionOperationStatus.Unknown -> "Status unknown"
    CompanionOperationStatus.Observed -> "Updated"
    CompanionOperationStatus.Rejected -> "Request unavailable"
    CompanionOperationStatus.Superseded -> "Request no longer current"
}
internal fun CompanionContinuation.phoneLabel(): String = when (this) {
    CompanionContinuation.Ordinary -> "Return to playback"
    CompanionContinuation.FiniteChannel -> "Then the channel"
    CompanionContinuation.PersonalChannel -> "Then the personal channel"
}
internal fun Long?.phoneTime(): String {
    if (this == null) return "—:—"
    val seconds = (this / 1000).coerceAtLeast(0)
    return if (seconds >= 3600) "%d:%02d:%02d".format(seconds / 3600, seconds / 60 % 60, seconds % 60)
        else "%d:%02d".format(seconds / 60, seconds % 60)
}
