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
    val failure: CompanionProblem? = null,
) {
    companion object {
        fun from(state: CompanionState, now: Long): PhoneCompanionPresentation {
            val o = state.observation
            val retained = state.pendingMoveSource()
            val identity = o?.takeIf { it.sessionId != null } ?: retained ?: o
            val move = state.operation?.operation?.command as? CompanionCommand.Transfer
            val commands = listOf(CompanionCommand.Play, CompanionCommand.Pause, CompanionCommand.Stop,
                CompanionCommand.Seek(o?.positionMillis ?: 0), CompanionCommand.Next(CompanionNext.Episode),
                CompanionCommand.Next(CompanionNext.Item), CompanionCommand.Next(CompanionNext.Turn), CompanionCommand.Volume(o?.volume ?: 1f),
                CompanionCommand.Mute(o?.muted ?: false))
            val names = listOf(CompanionCapability.Play, CompanionCapability.Pause, CompanionCapability.Stop, CompanionCapability.Seek,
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
            if (state.activeMoveOwner() != null) supported += CompanionCapability.Stop
            val stale = o != null && (!state.observationFresh || o.freshUntilMillis <= now || state.selection == null)
            return PhoneCompanionPresentation(state.destination?.label ?: "Choose destination", state.destinationStatus,
                identity?.title?.takeIf { it.isNotBlank() }, identity?.subtitle, if (retained != null && move != null) {
                    if (state.operation?.moveOwner?.restoringSource == true) "Restoring on ${state.destination?.label ?: "source"}"
                    else "Moving to ${move.destination.target.label}"
                } else if (stale) "Last observed" else when (o?.status) {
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
                state.controlFailure?.phoneMessage() ?: state.operation?.failure?.phoneMessage() ?: if (state.destinationStatus == DestinationStatus.Unavailable)
                    "Source unreachable. Playback may continue there. Reconnect before moving it." else state.problem,
                o?.continuation, o?.queueBoundaryPending ?: false, supported, o?.status, o?.durationMillis, o?.volume, o?.muted,
                o?.sessionId, o?.next, state.operation?.operation?.id,
                state.targets.firstOrNull { it.key == state.destination?.key }?.platform ?: state.selection?.target?.platform,
                CompanionActionFence.capture(state), state.controlFailure ?: state.operation?.failure)
        }
    }
}

internal fun CompanionOperationStatus.phoneStatus(): String = when (this) {
    CompanionOperationStatus.Sending -> "Sending"
    CompanionOperationStatus.Accepted -> "Waiting for destination"
    CompanionOperationStatus.Unknown -> "Status unknown"
    CompanionOperationStatus.Observed -> "Updated"
    CompanionOperationStatus.Rejected -> "Request stopped"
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

internal fun CompanionProblem.phoneMessage(): String = when (reasonCode) {
    "receiver_read_pending" -> "Checking the selected device. Refresh playback if it stays unavailable."
    "receiver_read_failed" -> "Couldn't check playback on the selected device. Refresh playback to reconnect."
    "receiver_read_invalid_response", "receiver_read_too_large" -> "The server returned invalid playback information. Refresh playback or check that the server is up to date."
    "receiver_read_redirect_refused" -> "Playback information was redirected to another address. Check the server address and reconnect."
    "receiver_not_ready" -> "The selected device isn't ready to start playback. View its controls and refresh playback."
    else -> when (kind) {
    CompanionProblemKind.SourceUnreachable -> "Source unreachable. Playback may continue there. Reconnect before moving it."
    CompanionProblemKind.DestinationUnavailable -> "Destination unavailable. Check devices or choose another device."
    CompanionProblemKind.SourcePauseUnknown -> "Source pause unconfirmed. Check the original move; playback may still be running there."
    CompanionProblemKind.DestinationStartUnknown -> "Destination start unconfirmed. Check the original move before any new playback."
    CompanionProblemKind.MoveCancelled -> "Move cancelled. Check the destination or choose another device."
    CompanionProblemKind.Expired -> "Request expired. Check playback before trying again."
    CompanionProblemKind.PlaybackChanged -> "Playback changed. Refresh the devices before trying again."
    CompanionProblemKind.QueueUnavailable -> "Upcoming playback could not be confirmed. View the device controls to check its queue."
    CompanionProblemKind.AuthenticationChanged -> "Device authorization changed. Reconnect or sign in again."
    CompanionProblemKind.NotSupported -> "This action is unavailable on the selected device. Check devices before trying again."
    CompanionProblemKind.FailedBeforeEffect -> "Playback could not start. Check the selected device before trying again."
    CompanionProblemKind.ConnectionLost -> "Connection lost. Playback may continue. Reconnect to check the original request."
    CompanionProblemKind.UpgradeRequired -> "This device needs an update before it can move playback safely. Update it or choose another device."
    CompanionProblemKind.PreviousPlaybackUnresolved -> "Previous playback could not be confirmed stopped. It may still be playing."
    CompanionProblemKind.DeviceRestarted -> "The device restarted. Check its current playback before choosing an action."
    CompanionProblemKind.ReceiverBusy -> "This device is still resolving another playback request. Playback may continue there. Refresh playback to check the device."
    CompanionProblemKind.Unclassified -> "The request was rejected${reasonCode?.let { ": ${it.replace('_', ' ')}" } ?: ""}. Check the selected device."
    CompanionProblemKind.Unconfirmed -> "Playback is unconfirmed. Check the original request before starting anything else."
}
}
