package com.ferrex.android.core.playback

import com.ferrex.android.core.browse.BrowseMediaType
import kotlin.math.roundToLong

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
) {
    val initialStartPositionMs: Long
        get() = if (startOver) {
            0L
        } else {
            ((startPositionSeconds ?: 0.0) * 1000.0).roundToLong().coerceAtLeast(0L)
        }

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
