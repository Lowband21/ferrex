package com.ferrex.android.navigation

import androidx.compose.runtime.mutableStateOf
import com.ferrex.android.core.browse.*
import com.ferrex.presentation.core.BackSource
import org.junit.Assert.*
import org.junit.Test

/** Nested details through the phone's controller host: each Back returns to its caller frame, and
 * a token taken on a frame that was left stays dropped (I2). */
class PhoneNestedDetailTest {
    private val identity = RouteRestoreIdentity("http://server", "user", "login", "server-id")
    private val series = MediaRouteArgs(BrowseMediaType.Series, "series", "library", BrowseSourceSurface.LibraryGrid)
    private val season = series.copy(mediaType = BrowseMediaType.Season, mediaId = "season")
    private val episode = series.copy(mediaType = BrowseMediaType.Episode, mediaId = "episode")

    @Test fun nestedReturnRestoresEachCallerAndALateOpenFromALeftFrameOpensNothing() {
        val state = mutableStateOf(PhoneShellRestoreEnvelope(identity))
        val routes = phoneRoutes({ state.value }, { state.value = it(state.value) })
        routes.selectDestination(PhoneShellDestination.Libraries)
        assertTrue(routes.openDetail(series))
        val seriesVisit = routes.caller
        assertTrue(routes.openDetail(season))
        val seasonVisit = routes.caller
        assertTrue(routes.openDetail(episode))
        assertEquals(season, routes.selectedDetailCaller)
        assertFalse(routes.isCurrent(seriesVisit)); assertFalse(routes.isCurrent(seasonVisit))
        routes.navigation.back(BackSource.SYSTEM); assertEquals(season, routes.selectedDetailRoute)
        assertEquals(seasonVisit, routes.caller)
        routes.navigation.back(BackSource.SYSTEM); assertEquals(series, routes.selectedDetailRoute)
        // A late open taken on the season visit, after Back left it, opens nothing.
        assertFalse(routes.openDetail(episode, seasonVisit))
        assertEquals(series, routes.selectedDetailRoute)
        routes.navigation.back(BackSource.EXPLICIT); assertNull(routes.selectedDetailRoute)
        assertEquals(PhoneShellDestination.Libraries, routes.selectedDestination)
    }

    @Test fun aDestinationChoiceDropsTheFramesAboveItsRoot() {
        val state = mutableStateOf(PhoneShellRestoreEnvelope(identity))
        val routes = phoneRoutes({ state.value }, { state.value = it(state.value) })
        routes.selectDestination(PhoneShellDestination.Libraries)
        routes.openDetail(series); routes.openDetail(season)
        routes.selectDestination(PhoneShellDestination.Search)
        assertNull(routes.selectedDetailRoute)
        assertEquals(1u, routes.navigation.view.depth)
        // D14: Back at a non-Home root goes Home.
        routes.navigation.back(BackSource.SYSTEM)
        assertEquals(PhoneShellDestination.Home, routes.selectedDestination)
    }

    /** A collection's members are a frame over its caller: a detail opened from it returns to it,
     * Back from it returns to the caller frame, and a late open from a left frame opens nothing. */
    @Test fun aCollectionFrameReturnsToItsCallerAndItsDetailReturnsToIt() {
        val state = mutableStateOf(PhoneShellRestoreEnvelope(identity))
        val routes = phoneRoutes({ state.value }, { state.value = it(state.value) })
        val collection = "00000000-0000-4000-8000-0000000000c1"
        val home = routes.caller
        assertTrue(routes.navigation.openCollection(home, collection, "Favourites"))
        assertEquals(collection, routes.navigation.collection)
        assertEquals("Favourites", routes.navigation.title(routes.navigation.view.top))
        assertEquals(PhoneShellDestination.Collections, routes.selectedDestination)
        val members = routes.caller
        assertTrue(routes.openDetail(series))
        assertNull(routes.navigation.collection)
        routes.navigation.back(BackSource.SYSTEM)
        assertEquals(members, routes.caller)
        assertEquals(collection, routes.navigation.collection)
        assertFalse("a late open from Home opens nothing", routes.navigation.openCollection(home, collection, "Favourites"))
        routes.navigation.back(BackSource.SYSTEM)
        assertEquals(home, routes.caller)
        assertNull(routes.navigation.collection)
        assertEquals(PhoneShellDestination.Home, routes.selectedDestination)
    }
}
