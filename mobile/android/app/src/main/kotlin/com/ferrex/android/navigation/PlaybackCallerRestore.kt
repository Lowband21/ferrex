package com.ferrex.android.navigation

import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.core.playback.MediaRoutePersistence
import com.ferrex.android.core.playback.PlaybackPlace
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.presentation.core.RestoreState

/** Both native shells restore the logical caller before installing an already-admitted player
 * layer. A surviving navigation stack keeps its own frames, anchors and focus. */
internal fun AndroidNavigation.restorePlaybackCallerFrame(place: PlaybackPlace, playback: PlaybackRouteContract,
    restoreLibrary: (HomeLibraryTab, String?) -> Unit): Boolean {
    if (restore != RestoreState.IDLE) return false
    if (installedLayer != null || detailRoute != null) return true
    val detail = place.callerFrame?.let(MediaRoutePersistence::decodeRouteString)
    val library = place.callerLibraryId ?: detail?.libraryId
        ?: MediaRoutePersistence.decodeRouteString(playback.sourceDetailRoute)?.libraryId
    val destination = when (place.caller) {
        "Movies" -> { restoreLibrary(HomeLibraryTab.Movies, library); PhoneShellDestination.Libraries }
        "Series" -> { restoreLibrary(HomeLibraryTab.Series, library); PhoneShellDestination.Libraries }
        "Search" -> PhoneShellDestination.Search
        "Collections" -> PhoneShellDestination.Collections
        else -> PhoneShellDestination.Home
    }
    selectDestination(destination)
    return detail == null || openDetail(caller, detail)
}
