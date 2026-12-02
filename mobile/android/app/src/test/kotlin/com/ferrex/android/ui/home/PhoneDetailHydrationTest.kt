package com.ferrex.android.ui.home

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.detail.DetailImageSet
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.detail.DetailPageKind
import com.ferrex.android.core.detail.DetailPageMapper
import com.ferrex.android.core.detail.DetailRailKind
import com.ferrex.android.core.detail.EpisodeDetail
import com.ferrex.android.core.detail.EpisodesAvailability
import com.ferrex.android.core.detail.SeasonDetail
import com.ferrex.android.core.detail.SeriesBundleDetail
import com.ferrex.android.core.detail.SeriesDetail
import com.ferrex.android.core.detail.withSourceSurface
import com.ferrex.android.navigation.AndroidNavigation
import com.ferrex.presentation.core.FormFactor
import com.ferrex.presentation.core.Now
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * A detail page the phone hydrates through the targeted resolver, then leaves inside its series
 * (sibling episode, Up, season chip), with the real route producers and the real frame owner.
 */
class PhoneDetailHydrationTest {
    private fun id(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
    private val library = id(100)
    private val permits: (String) -> Boolean = { it == library }

    private val series = SeriesDetail(id(1), library, "Signal", null, null, null, 2, 3, 2, 3, null, null, null,
        emptyList(), null, null, false, 1234, DetailImageSet())
    private val season1 = SeasonDetail(id(2), 1, "Season 1", null, null, 2, null, DetailImageSet())
    private val season2 = SeasonDetail(id(3), 2, "Season 2", null, null, 1, null, DetailImageSet())
    private val e1 = episode(id(11), season1, 1)
    private val e2 = episode(id(12), season1, 2)
    private val e3 = episode(id(21), season2, 1)

    private fun episode(id: String, season: SeasonDetail, number: Int) = EpisodeDetail(id, library, series.id, season.seasonNumber, number,
        "Episode $number", null, null, 42, 1234, "file-$id", "$id.mkv", DetailImageSet(), seasonId = season.id)

    /** The route OkHttpCollectionOccurrenceResolver answers with: bare, whatever route asked. */
    private fun canonical(type: BrowseMediaType, media: String) = MediaRouteArgs(type, media, library, BrowseSourceSurface.LibraryGrid)
    private fun episodeReply(episode: EpisodeDetail) = DetailLoadResult.Episode(canonical(BrowseMediaType.Episode, episode.id), episode, series,
        listOf(e1, e2, e3).filter { it.seasonNumber == episode.seasonNumber })
    private fun seriesReply() = DetailLoadResult.Series(canonical(BrowseMediaType.Series, series.id),
        SeriesBundleDetail(series, listOf(season1, season2), mapOf(1 to listOf(e1, e2), 2 to listOf(e3)), EpisodesAvailability.Available(3)))

    @Test fun anEpisodeOpenedFromHomeThenItsSiblingAndSeriesKeepTheirResolvedDetails() {
        val nav = AndroidNavigation(FormFactor.PHONE) { Now(0uL, 0L) }
        // openHomeDetails: the resolver's reply, opened on its own route with the Home surface.
        val home = episodeReply(e1).withSourceSurface(BrowseSourceSurface.HomeContinueWatching)
        assertTrue(nav.openDetail(nav.caller, home.route))

        val sibling = requireNotNull(DetailPageMapper.toPage(home).rail(DetailRailKind.SiblingEpisodes)!!.items.single { it.stableId == e2.id }.route)
        assertTrue(nav.openDetail(nav.caller, sibling))
        val target = requireNotNull(nav.detailRoute)
        val caller = requireNotNull(nav.belowRoute)
        assertEquals(e2.id, target.mediaId)
        assertEquals(BrowseMediaType.Series, caller.mediaType)
        assertEquals(season1.id, caller.selectedSeasonId)
        // Both frames carry their series selection, which the resolver's reply never does, even
        // with the caller's source surface restored (the route the phone used to require).
        assertNotEquals(target, episodeReply(e2).withSourceSurface(target.sourceSurface).route)
        assertNotEquals(caller, seriesReply().withSourceSurface(caller.sourceSurface).route)

        val shown = admitHydratedDetail(target, ApiResult.Success(episodeReply(e2)), permits)
        assertTrue(shown is DetailLoadResult.Episode)
        assertEquals(target, shown.route)
        val page = DetailPageMapper.toPage(shown)
        assertEquals(DetailPageKind.Episode, page.kind)
        assertEquals(e2.id, page.rail(DetailRailKind.SiblingEpisodes)?.items?.single { it.selected }?.stableId)

        val callerShown = admitHydratedDetail(caller, ApiResult.Success(seriesReply()), permits)
        assertTrue(callerShown is DetailLoadResult.Series)
        assertEquals(caller, callerShown.route)
        assertEquals(season1.id, DetailPageMapper.toPage(callerShown).seasonSelector?.selectedSeasonId)
    }

    @Test fun upAndASeasonChipReuseTheLoadedSeriesOnTheirNewRoutes() {
        val nav = AndroidNavigation(FormFactor.PHONE) { Now(0uL, 0L) }
        val home = episodeReply(e1).withSourceSurface(BrowseSourceSurface.HomeContinueWatching)
        nav.openDetail(nav.caller, home.route)
        nav.openDetail(nav.caller, requireNotNull(DetailPageMapper.toPage(home).rail(DetailRailKind.SiblingEpisodes)!!.items.single { it.stableId == e2.id }.route))
        val target = requireNotNull(nav.detailRoute)
        val caller = requireNotNull(nav.belowRoute)
        val hydrations = DetailHydrations()
        val shown = admitHydratedDetail(target, ApiResult.Success(episodeReply(e2)), permits)
        hydrations.put(target, shown, target, caller)
        hydrations.put(caller, admitHydratedDetail(caller, ApiResult.Success(seriesReply()), permits), target, caller)

        // Up from an episode reached as a sibling returns to its series frame, not to itself.
        assertTrue(nav.openDetail(nav.caller, DetailPageMapper.toPage(shown).parentLinks.first().route))
        assertEquals(2u, nav.view.depth)
        val up = requireNotNull(nav.detailRoute)
        assertEquals(BrowseMediaType.Series, up.mediaType)
        assertEquals(e2.id, up.selectedEpisodeId)
        val back = requireNotNull(hydrations.adopt(up))
        assertTrue(back is DetailLoadResult.Series)
        assertEquals(up, back.route)

        val chip = requireNotNull(DetailPageMapper.toPage(back).seasonSelector!!.entries.single { it.stableId == season2.id }.route)
        assertTrue(nav.openDetail(nav.caller, chip))
        val chosen = requireNotNull(nav.detailRoute)
        assertEquals(season2.id, chosen.selectedSeasonId)
        val season = requireNotNull(hydrations.adopt(chosen))
        assertEquals(chosen, season.route)
        assertEquals(season2.id, DetailPageMapper.toPage(season).seasonSelector?.selectedSeasonId)
    }

    @Test fun aReplyForOtherMediaOrAnUnreadableLibraryStaysUnavailable() {
        val target = canonical(BrowseMediaType.Episode, e2.id).copy(sourceSurface = BrowseSourceSurface.HomeShelf,
            seriesId = series.id, selectedSeasonId = season1.id, selectedEpisodeId = e2.id, replaceEpisode = true)
        val otherOwner = episodeReply(e2).copy(route = canonical(BrowseMediaType.Episode, e2.id).copy(libraryId = id(101)))
        val replies: List<ApiResult<DetailLoadResult>?> = listOf(
            ApiResult.Success(episodeReply(e1)),
            ApiResult.Success(otherOwner),
            ApiResult.Success(DetailLoadResult.Missing(canonical(BrowseMediaType.Episode, e2.id), "Details unavailable", "gone", library)),
            ApiResult.HttpError(503, "HTTP 503"),
            null,
        )
        for (reply in replies) {
            val shown = admitHydratedDetail(target, reply, permits)
            assertTrue("$reply", shown is DetailLoadResult.Missing && shown.title == "Details unavailable")
            assertEquals(target, shown.route)
        }
        assertTrue(admitHydratedDetail(target, ApiResult.Success(episodeReply(e2))) { false } is DetailLoadResult.Missing)

        val hydrations = DetailHydrations()
        hydrations.put(target, DetailLoadResult.Missing(target, "Loading details…", "Loading media information.", library))
        assertNull(hydrations.adopt(target.copy(selectedSeasonId = season2.id)))
    }
}
