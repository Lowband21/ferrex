package com.ferrex.android.core.detail

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.playback.PlaybackResumeProgressProvider
import com.ferrex.android.core.playback.StoryMark
import com.ferrex.android.core.playback.StoryPlace
import com.ferrex.android.core.playback.StoryPlaces
import com.ferrex.android.core.watch.WatchEpisodeKey
import com.ferrex.android.core.watch.WatchEpisodeState
import com.ferrex.android.core.watch.WatchEpisodeStatus
import com.ferrex.android.core.watch.WatchMediaProgress
import com.ferrex.android.core.watch.WatchNextEpisode
import com.ferrex.android.core.watch.WatchParentResumePhase
import com.ferrex.android.core.watch.WatchParentResumeRead
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.core.watch.WatchSeasonStatus
import com.ferrex.android.core.watch.WatchSeriesStatus
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test

class StoryPlacePlanTest {
    private val series = SeriesDetail("series", "library", "Name", null, null, null, 1, 4, 1, 4, null, null, null,
        emptyList(), null, null, false, 1234, DetailImageSet())
    private val route = MediaRouteArgs(BrowseMediaType.Series, "series", "library", BrowseSourceSurface.LibraryGrid)
    private fun file(n: Int) = "10000000-0000-4000-8000-00000000000$n"
    private fun episode(n: Int) = EpisodeDetail("episode$n", "library", "series", 1, n, "Unseen title",
        "Unseen plot", null, 42, 1234, file(n), "Unseen file name", DetailImageSet())
    private fun series(items: List<EpisodeDetail> = listOf(episode(4), episode(3), episode(2), episode(1))) =
        DetailLoadResult.Series(route, SeriesBundleDetail(series, emptyList(),
            items.groupBy { it.seasonNumber }, EpisodesAvailability.Available(items.size)))
    private val target = requireNotNull(DetailRouteContracts.episodeStartOver(episode(3), route))

    private fun DetailPageModel.picker(loaded: DetailLoadResult): StoryPlacePlan? {
        val action = actions.firstOrNull { it.kind == DetailPageActionKind.Resume }
            ?: actions.firstOrNull { it.kind == DetailPageActionKind.Play } ?: return null
        return findPlacePlan(loaded, action)
    }

    @Test fun aWatchedEpisodeElsewhereDoesNotTurnPlayAtThePilotIntoAResume() {
        val detail = series((1..4).map(::episode))
        val watched = WatchSeasonStatus(1, 4, 1, 0, false, mapOf(4 to WatchEpisodeStatus(WatchEpisodeState.Completed)))
        val pilot = WatchNextEpisode(WatchEpisodeKey(1234, 1, 1), episode(1).id, "next_unwatched")
        val status = WatchSeriesStatus(1234, 4, 1, 0, mapOf(1 to watched), pilot)
        fun page(row: WatchSeriesStatus) = DetailPageMapper.toPage(detail,
            WatchRepositoryState(series = mapOf(1234L to row)))
        assertNull(DetailPageMapper.toPage(detail).picker(detail))
        val active = page(status)
        assertEquals(DetailWatchStateKind.InProgress, active.watchState?.state)
        val cold = requireNotNull(active.picker(detail))
        assertFalse(cold.returning)
        assertEquals(file(1), cold.target.targetMediaId)
        assertEquals(PlaceCursor(0, episodes = true), cold.first)
        assertEquals(4, cold.titles.size)

        val next = WatchNextEpisode(WatchEpisodeKey(1234, 1, 3), episode(3).id, "next_unwatched")
        val later = requireNotNull(page(status.copy(nextEpisode = next)).picker(detail))
        assertEquals(listOf("S1 E1", "S1 E2"), later.titles.map { it.label })
        val resume = requireNotNull(page(status.copy(nextEpisode = pilot.copy(reason = "resume_in_progress"))).picker(detail))
        assertTrue(resume.returning)
        assertEquals("S1 E1", resume.titles.single().label)
        assertFalse(resume.target.startOver)
    }

    @Test fun onlyACompletedSeasonReadMayStartAColdScan() {
        val season = SeasonDetail("season", 1, "Season one", null, null, 4, null, DetailImageSet())
        val detail = DetailLoadResult.Season(route, series, season, (1..4).map(::episode))
        val demand = seasonResumeDemand(route, detail.episodes)
        fun picker(read: WatchParentResumeRead) = DetailPageMapper.toPage(detail,
            WatchRepositoryState(parentResume = read)).picker(detail)
        assertNull(picker(WatchParentResumeRead(demand, WatchParentResumePhase.Loading)))
        assertNull(picker(WatchParentResumeRead(demand, WatchParentResumePhase.Unavailable, message = "Offline")))
        val ready = WatchParentResumeRead(demand, WatchParentResumePhase.Ready, demand.episodes.map { it.mediaId })
        assertEquals(PlaceCursor(0, episodes = true), requireNotNull(picker(ready)).first)
    }

    @Test fun seasonShortcutsOnlyVisitAvailableOpeningsInsideTheActivePass() {
        val detail = series(listOf(episode(6).copy(seasonNumber = 4), episode(5).copy(seasonNumber = 4),
            episode(4).copy(seasonNumber = 2), episode(3), episode(2), episode(1)))
        val plan = requireNotNull(storyPlacePlan(detail, target, returning = false))
        assertNull(plan.adjacentSeason(plan.first, forward = false))
        val second = requireNotNull(plan.adjacentSeason(plan.first, forward = true))
        assertEquals(PlaceCursor(3, episodes = true), second)
        val fourth = requireNotNull(plan.adjacentSeason(second, forward = true))
        assertEquals(PlaceCursor(4, episodes = true), fourth)
        assertNull(plan.adjacentSeason(fourth, forward = true))
        assertEquals(second, plan.adjacentSeason(fourth, forward = false))
        assertEquals(plan.first, plan.adjacentSeason(second, forward = false))
        assertNull(plan.adjacentSeason(PlaceCursor(0), forward = true))
        val limited = requireNotNull(storyPlacePlan(detail, target, returning = true))
        assertNull(limited.adjacentSeason(PlaceCursor(0, episodes = true), forward = true))
    }

    @Test fun aColdStartUsesOneStillPerPlayableEpisodeThenNarrowsToThePreviousOne() {
        val detail = series(listOf(episode(4), episode(3), episode(2), episode(1),
            episode(5).copy(seasonNumber = 0), episode(6).copy(fileId = null),
            episode(7).copy(libraryId = "foreign"), episode(8).copy(seriesId = "other")))
        val plan = requireNotNull(storyPlacePlan(detail, target, returning = false))
        assertEquals(listOf("S1 E1", "S1 E2", "S1 E3", "S1 E4"), plan.titles.map { it.label })
        assertEquals(PlaceCursor(0, episodes = true), plan.first)
        assertNull(plan.anchorIndex(StoryPlace(file(2), "cut", 20_000), null))
        assertNull(plan.returnPoint(null, plan.titles[2].starting(800)))
        val second = requireNotNull(plan.first.step(3, 120))
        assertEquals(PlaceCursor(1, episodes = true), second)
        val third = requireNotNull(second.step(3, 120))
        assertEquals(PlaceCursor(1), third.newHere())
        assertEquals(PlaceCursor(0), plan.first.newHere())
        assertNull(PlaceCursor(3, episodes = true).step(3, 120))
    }

    @Test fun warmPicturesPrioritizeTheNextAndStayInsideTheActivePass() {
        assertEquals(listOf(5, 3, 6, 7), PlaceCursor(1, 4).nearby(6, 10).map { it.mark })
        assertEquals(listOf(1, 2), PlaceCursor(1).nearby(5, 2).map { it.mark })
        assertTrue(PlaceCursor(1).nearby(5, 0).isEmpty())
        assertTrue(PlaceCursor(1, 4, confirm = true).nearby(5, 9).isEmpty())
        assertEquals(listOf(4, 2, 5), PlaceCursor(3, episodes = true).nearby(5, 100).map { it.title })
    }

    @Test fun returningStopsAtTheActualResumeAndPlayNextDoesNotExposeAnUnstartedEpisode() = runBlocking {
        val resume = target.copy(startOver = false, startPositionSeconds = 1160.0)
        val plan = requireNotNull(storyPlacePlan(series(), resume, true))
        assertEquals(listOf("S1 E1", "S1 E2", "S1 E3"), plan.titles.map { it.label })
        assertEquals(PlaceCursor(1), plan.first)
        val limit = plan.limit(null)
        assertEquals(1_160_000L, limit)
        val prior = requireNotNull(plan.returnPoint(limit, plan.titles[1].starting(800)))
        assertEquals("S1 E3", prior.episode)
        assertEquals(resume, prior.route)
        assertEquals(1_160_000L, prior.at)
        assertNull(plan.returnPoint(limit, resume))
        assertEquals(1, plan.anchorIndex(StoryPlace(file(2), "cut", 492_000), limit))
        assertNull(plan.anchorIndex(StoryPlace(file(3), "cut", 1_160_000), limit))
        assertNull(plan.anchorIndex(StoryPlace(file(4), "cut", 0), limit))
        val beginning = requireNotNull(storyPlacePlan(series(), target, true))
        assertEquals(listOf("S1 E1", "S1 E2"), beginning.titles.map { it.label })
        assertEquals(PlaceCursor(1), beginning.first)
        val next = requireNotNull(beginning.returnPoint(null, beginning.titles.last().starting(3000)))
        assertEquals("S1 E3", next.episode)
        assertEquals(0L, next.at)
        assertTrue(next.route.startOver)
        val selected = beginning.titles.last().starting(1_351_125)
        assertEquals("episode2", selected.logicalMediaId)
        assertEquals(file(2), selected.targetMediaId)
        assertEquals(route.toRouteString(), selected.sourceDetailRoute)
        assertEquals(1351.125, requireNotNull(selected.startPositionSeconds), .0001)
        assertFalse(selected.startOver)
        assertTrue(beginning.titles.last().starting(0).startOver)
    }

    @Test fun anUnreadOrMismatchedResumeNeverOpensAnUnboundedScan() = runBlocking {
        val resume = target.copy(startOver = false, startPositionSeconds = null)
        val plan = requireNotNull(storyPlacePlan(series(), resume, true))
        var row: WatchMediaProgress? = null
        val provider = object : PlaybackResumeProgressProvider {
            override suspend fun fetchResumeProgress(logicalMediaId: String): ApiResult<WatchMediaProgress?> {
                assertEquals(target.logicalMediaId, logicalMediaId)
                return ApiResult.Success(row)
            }
        }
        assertTrue(runCatching { plan.limit(null) }.isFailure)
        assertTrue(runCatching { plan.limit(provider) }.isFailure)
        row = WatchMediaProgress("other", 600.0, 2500.0)
        assertTrue(runCatching { plan.limit(provider) }.isFailure)
        row = WatchMediaProgress(target.logicalMediaId, 600.0, 2500.0)
        assertEquals(600_000L, plan.limit(provider))
        val old = requireNotNull(plan.returnPoint(600_000, plan.titles.first().starting(200)))
        assertEquals(600.0, requireNotNull(old.route.startPositionSeconds), 0.0)
        assertFalse(old.route.startOver)
    }

    @Test fun anEpisodeVisitIsScopedToItsOwnFileAndAmbiguousSeriesEntrancesAreRejected() {
        val page = DetailLoadResult.Episode(route.copy(mediaType = BrowseMediaType.Episode, mediaId = "episode3"),
            episode(3), series, listOf(episode(1), episode(2)))
        val episodeTarget = requireNotNull(DetailRouteContracts.episodeStartOver(episode(3), page.route))
        val plan = requireNotNull(storyPlacePlan(page, episodeTarget, false))
        assertEquals("S1 E3", plan.titles.single().label)
        assertEquals(PlaceCursor(0), plan.first)
        assertNull(storyPlacePlan(page, episodeTarget.copy(targetMediaId = file(1)), false))
        assertNull(storyPlacePlan(page, episodeTarget.copy(channelOccurrence = "live"), false))
        assertNull(storyPlacePlan(series(listOf(episode(1).copy(fileId = file(3)), episode(3))), target, false))
        assertNull(storyPlacePlan(series(listOf(episode(1), episode(3), episode(4).copy(fileId = file(1)))), target, true))
        assertNull(storyPlacePlan(series(listOf(episode(1), episode(3), episode(4).copy(id = "episode1"))), target, true))
    }

    @Test fun unfamiliarMeansOneMomentEarlierAndNeverSeeksOrCrossesEpisodesByItself() {
        val picked = PlaceCursor(1, 3).newHere()
        assertEquals(PlaceCursor(1, 2, confirm = true, backedUp = true), picked)
        assertNull(picked.step(4, 8))
        assertEquals(PlaceCursor(1, 1, confirm = true), picked.earlier())
        assertEquals(PlaceCursor(0, confirm = true), PlaceCursor(0).newHere())
        assertEquals(PlaceCursor(0), PlaceCursor(1).earlier())
        assertNull(PlaceCursor(0).earlier())
        assertNull(PlaceCursor(1, 3).step(4, 3))
    }

    @Test fun rejectCrossingStillsAndChooseAnAnchorOnlyAfterAVisibleFrame() {
        val first = StoryMark(0, 200, "chapter")
        val second = StoryMark(3200, 3500, "dialogue")
        fun row(vararg marks: StoryMark) = StoryPlaces(file(1), "cut", 4000, marks.toList())
        val valid = row(first, second)
        assertTrue(valid.valid(file(1), null))
        assertFalse(valid.valid(file(2), null))
        assertFalse(valid.valid(file(1), 3500))
        assertTrue(valid.valid(file(1), 3501))
        assertFalse(row().valid(file(1), null))
        assertFalse(row(second).valid(file(1), null))
        assertFalse(row(first, first).valid(file(1), null))
        assertFalse(row(StoryMark(0, 3200, "interval"), second).valid(file(1), null))
        assertFalse(row(first, StoryMark(3100, 3099, "dialogue")).valid(file(1), null))
        assertFalse(row(first, StoryMark(3100, 3500, "unknown")).valid(file(1), null))
        val cursor = PlaceCursor(2)
        assertNull(cursor.withAnchor(StoryPlace(file(1), "old", 3700), valid))
        assertNull(cursor.withAnchor(StoryPlace(file(2), "cut", 3700), valid))
        assertNull(cursor.withAnchor(StoryPlace(file(1), "cut", 100), valid))
        assertEquals(cursor, cursor.withAnchor(StoryPlace(file(1), "cut", 3300), valid))
        assertEquals(PlaceCursor(2, 1), cursor.withAnchor(StoryPlace(file(1), "cut", 3500), valid))
    }
}
