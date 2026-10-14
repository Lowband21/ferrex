package com.ferrex.android.core.playback.receiver

import com.ferrex.android.core.companion.wire.*

/** Descriptive issued data only. Fresh authority remains in the original executor envelope. */
internal fun PreparedPlayback.issuedContext(): PlaybackContext = when (this) {
    is PreparedPlayback.Ordinary -> PlaybackContext.Ordinary(binding)
    is PreparedPlayback.FiniteChannel -> PlaybackContext.FiniteChannel(modeRevision, sessionRevision, ticket)
    is PreparedPlayback.PersonalChannel -> PlaybackContext.PersonalChannel(modeRevision, sessionRevision, ticket)
}
internal fun PreparedPlayback.validateIssued() {
    issuedContext().validate()
    val seed: Long
    val hint: Long
    when (this) {
        is PreparedPlayback.Ordinary -> { seed = initialViewingRevision; hint = resumePositionMs }
        is PreparedPlayback.FiniteChannel -> { seed = initialViewingRevision; hint = resumePositionMs }
        is PreparedPlayback.PersonalChannel -> { seed = initialViewingRevision; hint = resumePositionMs }
    }
    require(seed > 0 && hint >= 0)
}
internal fun PreparedPlayback.matchesSelected(action: Action.PlaySelected): Boolean = action.placement == Placement.Now && when (this) {
    is PreparedPlayback.Ordinary -> (action.target as? StartTarget.OrdinaryMedia)?.mediaId == binding.mediaId
    is PreparedPlayback.FiniteChannel -> (action.target as? StartTarget.FiniteChannel)?.channelId == ticket.channelId
    is PreparedPlayback.PersonalChannel -> (action.target as? StartTarget.PersonalChannel)?.channelId == ticket.channelId
}
internal fun StartTarget.contextKind(): ContextKind = when (this) {
    is StartTarget.OrdinaryMedia -> ContextKind.Ordinary
    is StartTarget.FiniteChannel -> ContextKind.FiniteChannel
    is StartTarget.PersonalChannel -> ContextKind.PersonalChannel
}
