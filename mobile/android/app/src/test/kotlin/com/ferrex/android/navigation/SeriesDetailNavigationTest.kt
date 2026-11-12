package com.ferrex.android.navigation

import com.ferrex.android.core.browse.*
import com.ferrex.presentation.core.*
import org.junit.Assert.*
import org.junit.Test

/** Exercises the actual Android route cache and Rust frame owner together. */
class SeriesDetailNavigationTest {
    private val series = "00000000-0000-4000-8000-000000000001"
    private val season = "00000000-0000-4000-8000-000000000002"
    private fun id(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
    private fun route(type: BrowseMediaType, media: String) = MediaRouteArgs(type, media, null, BrowseSourceSurface.HomeContinueWatching)
    private fun nav(form: FormFactor) = AndroidNavigation(form) { Now(0uL, 0L) }

    @Test fun directEpisodeUpThenBackReturnsHomeOnPhoneAndTv() {
        for (form in listOf(FormFactor.PHONE, FormFactor.TV)) {
            val nav = nav(form)
            val home = nav.caller
            nav.openDetail(home, route(BrowseMediaType.Episode, id(3)))
            nav.openDetail(nav.caller, route(BrowseMediaType.Series, series).copy(seriesId = series,
                selectedSeasonId = season, selectedEpisodeId = id(3), navigateUp = true))
            assertEquals(2u, nav.view.depth)
            assertEquals(season, nav.detailRoute?.selectedSeasonId)
            nav.back(BackSource.EXPLICIT)
            assertEquals(home, nav.caller)
            assertNull(nav.detailRoute)
        }
    }

    @Test fun selectorChangesInPlaceAndSiblingsKeepOnlyOneEpisodeFrame() {
        val nav = nav(FormFactor.PHONE)
        nav.openDetail(nav.caller, route(BrowseMediaType.Series, series).copy(seriesId = series, selectedSeasonId = season))
        val seriesFrame = nav.view.top.id
        val laterSeason = id(20)
        nav.openDetail(nav.caller, route(BrowseMediaType.Season, laterSeason).copy(seriesId = series, selectedSeasonId = laterSeason))
        assertEquals(seriesFrame, nav.view.top.id)
        assertEquals(laterSeason, nav.detailRoute?.selectedSeasonId)
        nav.openDetail(nav.caller, route(BrowseMediaType.Episode, id(3)).copy(seriesId = series, selectedSeasonId = laterSeason, selectedEpisodeId = id(3)))
        val oldCaller = nav.caller
        for (n in listOf(4, 5)) {
            assertTrue(nav.openDetail(nav.caller, route(BrowseMediaType.Episode, id(n)).copy(seriesId = series,
                selectedSeasonId = laterSeason, selectedEpisodeId = id(n), replaceEpisode = true)))
            assertEquals(3u, nav.view.depth)
        }
        assertFalse(nav.openDetail(oldCaller, route(BrowseMediaType.Episode, id(6))))
        nav.back(BackSource.EXPLICIT)
        assertEquals(seriesFrame, nav.view.top.id)
        assertEquals(laterSeason, nav.detailRoute?.selectedSeasonId)
        assertEquals(id(5), nav.detailRoute?.selectedEpisodeId)
    }
}
