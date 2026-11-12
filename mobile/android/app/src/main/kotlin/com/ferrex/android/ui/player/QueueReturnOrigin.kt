package com.ferrex.android.ui.player

/** Correlates a late queue return with the actual caller and installed playback layer. */
internal data class QueueReturnOrigin(val launchId: Long,
    val caller: com.ferrex.presentation.core.CallerToken, val layer: ULong?)

/** The same event bridge is used by phone and TV; only the captured Parent may navigate. */
internal fun completeQueueReturn(nav: com.ferrex.android.navigation.AndroidNavigation,
    origin: QueueReturnOrigin?, request: com.ferrex.android.core.playback.QueueReturnRequest,
    host: com.ferrex.android.core.playback.PlaybackSessionHost): Boolean {
    if(host.launchId != request.launchId || host.activeRoute != null && host.activeRoute != request.route) {
        host.consumeQueueReturn(request);return false
    }
    val captured=origin?.takeIf {it.launchId==request.launchId} ?: return false
    val target=request.target
    val applied=nav.returnToSeriesFrom(captured.caller,captured.layer,target.seriesId,target.seasonId,target.episodeId,target.libraryId)
    host.consumeQueueReturn(request)
    return applied
}
