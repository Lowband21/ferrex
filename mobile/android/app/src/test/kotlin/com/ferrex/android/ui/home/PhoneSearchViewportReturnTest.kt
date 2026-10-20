package com.ferrex.android.ui.home

import com.ferrex.android.navigation.PhoneViewport
import com.ferrex.android.navigation.*
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.search.PhoneSearchResultTab
import androidx.compose.runtime.mutableStateOf
import org.junit.Assert.*
import org.junit.Test

class PhoneSearchViewportReturnTest {
    @Test fun portraitHeaderRestoreCompletesWithoutWaitingForAnOffscreenLandscapeResult() {
        val saved = PhoneViewport("query:Good Old Boy:Movies", "search:query", 0, 0)
        val target = phoneSearchRestoreTarget(saved, 4,
            listOf("search:query" to 0, "search:tabs" to 1, "search:actions" to 2),
            mapOf("movie:opaque-result" to 0))
        assertEquals("Chrome restoration must finish before a later user scroll/title return", saved, target)
    }

    @Test fun nonzeroChromeAnchorDoesNotDependOnAVisiblePoster() {
        val saved = PhoneViewport("query:Good Old Boy:Movies", "search:actions", 2, 37)
        assertEquals(saved, phoneSearchRestoreTarget(saved, 4,
            listOf("search:actions" to 2), mapOf("movie:opaque-result" to 0)))
    }

    @Test fun stableResultKeyAndPixelOffsetSurviveAChangedLeadingItemCount() {
        val saved = PhoneViewport("query:12 Monkeys:Series", "series:opaque-result", 4, 83)
        val restored = phoneSearchRestoreTarget(saved, 9,
            listOf("search:notice" to 5, "series:opaque-result" to 6), mapOf("series:opaque-result" to 0))
        assertEquals(saved.copy(index = 6), restored)
    }

    @Test fun movieTitleBackUsesTheClickedNonzeroCallerInsteadOfTheOldPortraitTop() {
        val key = "query:Good Old Boy:Movies"
        var envelope = PhoneShellRestoreEnvelope(RouteRestoreIdentity("http://server", "account", "login", "server"),
            destination = PhoneShellDestination.Search.name, searchQuery = "Good Old Boy",
            searchResultTab = PhoneSearchResultTab.Movies.name,
            viewports = listOf(PhoneViewport(key, "search:query", 0, 0)))
        val route = PhoneRouteState({ envelope }, { change -> envelope = change(envelope) }, mutableStateOf<PlaybackRouteContract?>(null))
        val click = requireNotNull(phoneSearchCaptureViewport(key, 2, 37,
            listOf("search:actions" to 2, "movie:opaque-result" to 3), setOf("movie:opaque-result")))
        // The production owner records this synchronously before its admitted open callback.
        envelope = envelope.copy(viewports = envelope.viewports.filterNot { it.key == key } + click)
        route.selectDetail(MediaRouteArgs(BrowseMediaType.Movie, "opaque-movie", "library", BrowseSourceSurface.Search))
        route.backFromDetail()
        assertEquals(PhoneShellDestination.Search, route.selectedDestination)
        assertEquals("Good Old Boy", route.searchQuery)
        assertEquals(PhoneSearchResultTab.Movies, route.selectedSearchResultTab)
        val saved = envelope.viewports.single { it.key == key }
        assertEquals(click, phoneSearchRestoreTarget(saved, 4,
            listOf("search:actions" to 2), mapOf("movie:opaque-result" to 0)))
    }

    @Test fun staleUnownedLayoutItemsCannotBecomeASearchCaller() {
        assertNull(phoneSearchCaptureViewport("search", 4, 18, listOf("detail:other" to 4), setOf("movie:owned")))
        assertNull(phoneSearchCaptureViewport("search", 4, 18, emptyList(), setOf("movie:owned")))
    }
}
