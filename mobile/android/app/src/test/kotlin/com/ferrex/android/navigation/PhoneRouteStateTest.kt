package com.ferrex.android.navigation

import androidx.compose.runtime.mutableStateOf
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.playback.*
import org.junit.Assert.*
import org.junit.Test

class PhoneRouteStateTest {
    private val detail = MediaRouteArgs(BrowseMediaType.Movie, "movie", "library", BrowseSourceSurface.LibraryGrid)
    private val playback = PlaybackRouteContract(
        targetMediaId = "movie", logicalMediaId = "movie", mediaType = BrowseMediaType.Movie,
        startPositionSeconds = 42.0, startOver = false, sourceDetailRoute = detail.toRouteString(),
    )

    @Test
    fun restoredCodecValuesRemainTheSingleMutableSourceForCallbacks() {
        val savedDetail = mutableStateOf(MediaRoutePersistence.decode(MediaRoutePersistence.encode(detail)))
        val savedPlayback = mutableStateOf(PlaybackRoutePersistence.decode(PlaybackRoutePersistence.encode(playback)))
        val routes = PhoneRouteState(selectedDetailRouteState = savedDetail, activePlaybackContractState = savedPlayback)
        // Same delegated read used by the shell: a callback must see changes before recomposition.
        val currentDetail by routes::selectedDetailRoute
        val callback = { currentDetail }
        assertEquals(detail, callback())
        assertEquals(playback, routes.activePlaybackContract)
        routes.selectPlayback(null)
        assertNull(savedPlayback.value)
        assertEquals(detail, callback())
        routes.selectDetail(null)
        assertNull(savedDetail.value)
        assertNull(callback())
    }
}
