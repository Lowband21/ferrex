package com.ferrex.android.ui.companion

import com.ferrex.android.core.companion.*

/** Neutral presentation data only. New production composition awaits concrete human visual review. */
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
            val stale = o != null && (!state.observationFresh || o.freshUntilMillis <= now || state.selection == null)
            return PhoneCompanionPresentation(state.destination?.label ?: "Choose destination", state.destinationStatus,
                o?.title, o?.subtitle, if (stale) "Last observed" else o?.status?.name ?: "No playback observed",
                o?.positionMillis, o?.let { (now - it.observedAtMillis).coerceAtLeast(0) }, controls,
                when (o?.next) { CompanionNext.Episode -> "Next episode"; CompanionNext.Item -> "Next item"; CompanionNext.Turn -> "Next turn"; null -> null },
                o?.oneOffs.orEmpty(), o?.audioTracks.orEmpty(), o?.subtitleTracks.orEmpty(), state.operation?.status, state.problem, o?.continuation, o?.queueBoundaryPending ?: false)
        }
    }
}
