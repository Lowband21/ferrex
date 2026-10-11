package com.ferrex.android.navigation

import androidx.compose.runtime.mutableStateOf
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.playback.*
import org.junit.Assert.*
import org.junit.Test

class PhoneRouteStateTest {
    @Test
    fun callbacksReadTheCurrentRetainedValueWhilePlaybackHasOneIndependentHolder() {
        val detail = MediaRouteArgs(BrowseMediaType.Movie, "movie", "library", BrowseSourceSurface.LibraryGrid)
        val current = mutableStateOf(PhoneShellRestoreEnvelope(RouteRestoreIdentity("http://server", "user", "login", "server-id"),
            detail = MediaRoutePersistence.encode(detail)))
        val player = mutableStateOf<PlaybackRouteContract?>(PlaybackRouteContract("movie", "movie", BrowseMediaType.Movie, 42.0, false, detail.toRouteString()))
        val routes = PhoneRouteState({ current.value }, { current.value = it(current.value) }, player)
        val selected by routes::selectedDetailRoute
        val callback = { selected }
        assertEquals(detail, callback())
        routes.selectPlayback(null)
        assertNull(player.value)
        assertEquals(detail, callback())
        routes.selectDetail(null)
        assertNull(current.value.detail)
        assertNull(callback())
    }
}
