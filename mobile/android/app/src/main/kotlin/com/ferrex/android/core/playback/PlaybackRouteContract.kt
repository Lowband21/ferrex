package com.ferrex.android.core.playback

import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.presentation.core.ProgressFact
import com.ferrex.presentation.ffi.startPositionMs

/**
 * Shared route contract used by detail surfaces to launch ticketed playback.
 *
 * [targetMediaId] is the playable media-file id when available; [logicalMediaId]
 * remains the movie/episode id used for watch-state refresh and progress UI.
 */
data class PlaybackRouteContract(
    val targetMediaId: String,
    val logicalMediaId: String,
    val mediaType: BrowseMediaType,
    val startPositionSeconds: Double?,
    val startOver: Boolean,
    val sourceDetailRoute: String,
    /** Only a screen admitted to this exact channel play may begin it. */
    val channelOccurrence: String? = null,
) {
    /**
     * Where this route starts, by the shared Rust start rule. A route resolved by
     * [PlayIntentSession] carries the controller's decision; one with no position starts at
     * zero, and a refused explicit position (negative or not a number) also starts at zero.
     */
    val initialStartPositionMs: Long
        get() = startPositionMs(startRequest(), ProgressFact.Absent, PlayIntentPolicy.resume)?.toLong() ?: 0L

    fun toDisplayString(): String = buildString {
        append(mediaType.routeValue)
        append(" target=")
        append(targetMediaId)
        append(" logical=")
        append(logicalMediaId)
        if (startOver) {
            append(" start-over")
        } else {
            append(" position=")
            append(startPositionSeconds ?: 0.0)
            append('s')
        }
        append(" source=")
        append(sourceDetailRoute)
    }
}

/** Resolve the selected target without changing the caller retained for Back.
 * Series and season controls launch an episode while remaining the return surface.
 * This is a lookup key only: the caller must still verify current library authority
 * and the exact logical/file identities against a resolved Details result.
 */
internal fun ordinaryPlaybackTarget(route: PlaybackRouteContract): com.ferrex.android.core.browse.MediaRouteArgs? {
    val caller = MediaRoutePersistence.decodeRouteString(route.sourceDetailRoute) ?: return null
    if (caller.libraryId == null) return null
    val validCaller = when (route.mediaType) {
        BrowseMediaType.Movie -> caller.mediaType == BrowseMediaType.Movie && caller.mediaId == route.logicalMediaId
        BrowseMediaType.Episode -> when (caller.mediaType) {
            BrowseMediaType.Series, BrowseMediaType.Season -> true
            BrowseMediaType.Episode -> caller.mediaId == route.logicalMediaId
            else -> false
        }
        else -> false
    }
    return caller.takeIf { validCaller }?.copy(mediaType = route.mediaType, mediaId = route.logicalMediaId)
}
