package com.ferrex.android.navigation

import androidx.compose.runtime.mutableStateOf
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.library.*
import org.junit.Assert.*
import org.junit.Test

class ConcreteLibrarySelectionTest {
    private val identity = RouteRestoreIdentity("http://server", "user", "login", "server")
    @Test fun oneConcreteChoiceKeepsIndependentControlsLayoutsAndScrollAcrossColdRestore() {
        var envelope = PhoneShellRestoreEnvelope(identity)
        val routes = PhoneRouteState({ envelope }, { envelope = it(envelope) }, mutableStateOf(null))
        routes.reconcileLibraries(listOf(LibraryInfo("movies", "Shared name", LibraryKind.Movies), LibraryInfo("series", "Shared name", LibraryKind.Series)))
        routes.selectMovieSort(MovieSortMode.ReleaseDateDesc)
        routes.selectMovieFilter(MovieFilterMode.HighRated)
        routes.selectBrowseLayout("Wide")
        val movieKey = concreteBrowseViewportKey(routes.selectedTab, routes.selectedMovieLibraryId, BrowseViewMode.Wide, routes.movieFilter.name, routes.movieSort.name)
        envelope = envelope.copy(viewports = listOf(PhoneViewport(movieKey, "movie:identity", 43, 27)))
        routes.selectSeriesLibrary("series")
        assertEquals(HomeLibraryTab.Series, routes.selectedTab)
        assertEquals(SeriesSortMode.TitleAsc, routes.seriesSort)
        assertEquals(SeriesFilterMode.All, routes.seriesFilter)
        routes.selectSeriesSort(SeriesSortMode.FirstAirDateDesc)
        routes.selectSeriesFilter(SeriesFilterMode.HighRated)
        routes.selectBrowseLayout("Posters")
        val seriesKey = concreteBrowseViewportKey(routes.selectedTab, routes.selectedSeriesLibraryId, BrowseViewMode.Posters, routes.seriesFilter.name, routes.seriesSort.name)
        envelope = envelope.copy(viewports = envelope.viewports + PhoneViewport(seriesKey, "series:identity", 12, 9))
        envelope = PhoneShellRestoreEnvelope.decode(PhoneShellRestoreEnvelope.encode(envelope))!!
        assertEquals("Posters", routes.selectedView!!.layout)
        assertEquals(SeriesSortMode.FirstAirDateDesc, routes.seriesSort)
        routes.selectMovieLibrary("movies")
        assertEquals(HomeLibraryTab.Movies, routes.selectedTab)
        assertEquals(MovieSortMode.ReleaseDateDesc, routes.movieSort)
        assertEquals(MovieFilterMode.HighRated, routes.movieFilter)
        assertEquals("Wide", routes.selectedView!!.layout)
        assertEquals(43, envelope.viewports.single { it.key == movieKey }.index)
        assertEquals(12, envelope.viewports.single { it.key == seriesKey }.index)
    }
    @Test fun legacyAllAndRemovedChoicesFallBackToAnAvailableConcreteTypeWithoutResettingRetainedData() {
        val before = PhoneShellRestoreEnvelope(identity, movieLibraryId = "all", seriesLibraryId = "old-series",
            libraries = listOf(PhoneLibraryView("other", "Movies", MovieSortMode.RatingDesc.name)),
            viewports = listOf(PhoneViewport("home", index = 7)))
        val available = listOf(LibraryInfo("series", "Only library", LibraryKind.Series))
        val after = before.withConcreteLibraries(available + available)
        assertNull(after.movieLibraryId)
        assertEquals("series", after.selectedLibraryId)
        assertEquals(HomeLibraryTab.Series, after.selectedTab)
        assertEquals(before.viewports, after.viewports)
        assertEquals(before.libraries, after.libraries)
        val empty = after.withConcreteLibraries(emptyList())
        assertNull(empty.selectedLibraryId)
        assertEquals(before.viewports, empty.viewports)
    }
}
