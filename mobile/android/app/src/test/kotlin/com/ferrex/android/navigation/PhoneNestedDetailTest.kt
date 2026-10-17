package com.ferrex.android.navigation

import androidx.compose.runtime.mutableStateOf
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.playback.MediaRoutePersistence
import org.junit.Assert.*
import org.junit.Test

class PhoneNestedDetailTest {
    private val identity = RouteRestoreIdentity("http://server", "user", "login", "server-id")
    private val series = MediaRouteArgs(BrowseMediaType.Series, "series", "library", BrowseSourceSurface.LibraryGrid)
    private val season = series.copy(mediaType = BrowseMediaType.Season, mediaId = "season")
    private val episode = series.copy(mediaType = BrowseMediaType.Episode, mediaId = "episode")

    @Test fun nestedReturnRestoresEachCallerWithoutRevivingOldCallbacks() {
        val state = mutableStateOf(PhoneShellRestoreEnvelope(identity, destination = PhoneShellDestination.Libraries.name))
        val routes = PhoneRouteState({ state.value }, { state.value = it(state.value) }, mutableStateOf(null))
        routes.selectDetail(series)
        val originalSeries = routes.captureDetailCaller()
        routes.openNestedDetail(season)
        val originalSeason = routes.captureDetailCaller()
        routes.openNestedDetail(episode)
        assertFalse(originalSeries()); assertFalse(originalSeason())
        routes.backFromDetail(); assertEquals(season, routes.selectedDetailRoute)
        assertFalse(originalSeason())
        routes.backFromDetail(); assertEquals(series, routes.selectedDetailRoute)
        assertFalse(originalSeries())
        routes.backFromDetail(); assertNull(routes.selectedDetailRoute)
        assertEquals(PhoneShellDestination.Libraries, routes.selectedDestination)
    }

    @Test fun serializedNestedRouteRetainsCallersAndRootReplacementClearsThem() {
        val state = mutableStateOf(PhoneShellRestoreEnvelope(identity, detail = MediaRoutePersistence.encode(series)))
        val routes = PhoneRouteState({ state.value }, { state.value = it(state.value) }, mutableStateOf(null))
        routes.openNestedDetail(season); routes.openNestedDetail(episode)
        state.value = requireNotNull(PhoneShellRestoreEnvelope.decode(PhoneShellRestoreEnvelope.encode(state.value)))
        routes.backFromDetail(); assertEquals(season, routes.selectedDetailRoute)
        routes.selectDetail(series.copy(mediaId = "other"))
        routes.backFromDetail(); assertNull(routes.selectedDetailRoute)
        // Old envelopes have no detailCallers field and keep their single-route behavior.
        val old = PhoneShellRestoreEnvelope(identity, detail = MediaRoutePersistence.encode(series))
        assertTrue(requireNotNull(PhoneShellRestoreEnvelope.decode(PhoneShellRestoreEnvelope.encode(old))).detailCallers.isEmpty())
    }
}
