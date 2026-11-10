package com.ferrex.android.core.detail

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.watch.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class SeasonResumeHydrationTest {
    @Test fun parentFindsExistingProgressBeforeChildDetailsAndReturnsToTheSameExactTarget() = runTest {
        val parent = parent()
        val transport = Transport().apply {
            facts["e1"] = ApiResult.Success(progress("e1", 48.0))
            facts["e2"] = ApiResult.Success(progress("e2", 0.1))
        }
        val repository = repository(transport)
        assertNoResume(primary(parent, repository))
        repository.refreshDetailProgress(parent)
        val before = primary(parent, repository)
        assertEquals(DetailPageActionKind.Resume, before.kind)
        assertEquals("e1", before.targetId)
        assertEquals("file-e1", before.playbackContract!!.targetMediaId)
        assertEquals(48.0, before.playbackContract.startPositionSeconds!!, 0.0)
        assertEquals(parent.route.toRouteString(), before.playbackContract.sourceDetailRoute)
        repository.refreshDetailProgress(child(parent, 1))
        assertEquals(before, primary(parent, repository))
        repository.refreshDetailProgress(parent)
        assertEquals(before, primary(parent, repository))
        assertEquals(before.playbackContract, DetailRouteContracts.continuePlayback(parent, repository.state.value))
        assertEquals(0, transport.commands)
        assertEquals(0, transport.wholeAccountReads)
    }

    @Test fun absentZeroCompletedAndSmallPositiveFactsKeepTheirMeaningAcrossTheChildVisit() = runTest {
        val values = listOf<WatchMediaProgress?>(null, WatchMediaProgress.unwatched("e2"),
            WatchMediaProgress.completed("e2"), progress("e2", 0.1))
        for (value in values) {
            val parent = parent(); val transport = Transport()
            transport.facts["e2"] = ApiResult.Success(value)
            val repository = repository(transport)
            repository.refreshDetailProgress(parent)
            val before = primary(parent, repository)
            if (value?.hasResumePosition == true) {
                assertEquals(DetailPageActionKind.Resume, before.kind)
                assertEquals("e2", before.targetId)
                assertEquals(0.1, before.playbackContract!!.startPositionSeconds!!, 0.0)
                val page = DetailPageMapper.toPage(parent, repository.state.value)
                assertEquals("<1% watched", page.rails.single { it.kind == DetailRailKind.Episodes }.items[1].badge)
                val detail = DetailPageMapper.toPage(child(parent, 1), repository.state.value)
                assertTrue(detail.metadata.any { it.label == "<1% watched" })
                assertFalse(detail.watchState!!.message.contains("(0% watched)"))
            } else {
                assertEquals(DetailPageActionKind.Play, before.kind)
                assertTrue(before.playbackContract!!.startOver)
                assertEquals("e1", before.targetId)
            }
            repository.refreshDetailProgress(child(parent, 1))
            assertEquals(before, primary(parent, repository))
            assertEquals(0, transport.commands)
        }
    }

    @Test fun anUnknownEarlierFactBlocksResumeAndDoesNotConvertFailureToZero() = runTest {
        val parent = parent(); val transport = Transport(); val repository = repository(transport)
        transport.facts["e1"] = ApiResult.Success(progress("e1", 25.0))
        repository.refreshMediaProgress("e1")
        transport.facts["e1"] = ApiResult.NetworkError("offline")
        transport.facts["e2"] = ApiResult.Success(progress("e2", 60.0))
        repository.refreshDetailProgress(parent)
        // D12: an unreadable earlier fact never resumes; the explicit restart starts at zero.
        val failed = primary(parent, repository)
        assertNoResume(failed)
        assertEquals("Play from beginning", failed.label)
        assertNull(DetailRouteContracts.continuePlayback(parent, repository.state.value))
        assertEquals(25.0, repository.state.value.media["e1"]!!.positionSeconds, 0.0)
        assertTrue(DetailPageMapper.toPage(parent, repository.state.value).actions.any { it.kind == DetailPageActionKind.RetryWatch })
        transport.facts["e1"] = ApiResult.Success(null)
        repository.refreshDetailProgress(parent)
        assertEquals("e2", primary(parent, repository).targetId)
        transport.facts["e2"] = ApiResult.Success(null)
        repository.refreshDetailProgress(parent)
        assertEquals(DetailPageActionKind.Play, primary(parent, repository).kind)
        assertNull(DetailPageMapper.toPage(parent, repository.state.value).rails.single { it.kind == DetailRailKind.Episodes }.items[1].badge)
        assertEquals(0, transport.commands)
    }

    @Test fun loadingDemandsOnlyOneBoundedBatchAndStopsAfterTheFirstProvenResume() = runTest {
        val parent = parent(count = 20); val transport = Transport(); val gate = CompletableDeferred<Unit>()
        // 600 of 2400 s clears the server's resume thresholds (D9).
        transport.fetch = { id -> gate.await(); ApiResult.Success(if (id == "e2") progress(id, 600.0) else null) }
        val repository = repository(transport)
        val job = launch { repository.refreshDetailProgress(parent) }
        runCurrent()
        assertEquals(listOf("e1", "e2", "e3", "e4"), transport.mediaReads)
        assertEquals(4, transport.maximumConcurrent)
        assertNoResume(primary(parent, repository))
        assertEquals("Checking watch progress…", primary(parent, repository).label)
        gate.complete(Unit); job.join()
        assertEquals(listOf("e1", "e2", "e3", "e4"), transport.mediaReads)
        assertEquals(listOf("e1", "e2"), repository.state.value.parentResume!!.checkedIds)
        assertEquals("e2", primary(parent, repository).targetId)
        assertEquals(0, transport.wholeAccountReads)
        assertEquals(0, transport.commands)
    }

    /** D7: with nothing resumable, Play season starts the next unwatched episode, not E1. */
    @Test fun nothingResumablePlaysTheNextUnwatchedEpisodeFromItsStart() = runTest {
        val cases = listOf(
            // E1 and E2 watched: E3 is the next unwatched.
            mapOf("e1" to WatchMediaProgress.completed("e1"), "e2" to WatchMediaProgress.completed("e2")) to "e3",
            // E1 watched and E2 at 10 s, under the 30 s floor (D9): E2 counts as unwatched.
            mapOf("e1" to WatchMediaProgress.completed("e1"), "e2" to progress("e2", 10.0)) to "e2",
            // E1 at its full duration counts as watched (D16).
            mapOf("e1" to progress("e1", 2400.0)) to "e2",
            // Everything watched: the season restarts at E1.
            (1..3).associate { "e$it" to WatchMediaProgress.completed("e$it") } to "e1",
        )
        for ((facts, expected) in cases) {
            val parent = parent(count = 3); val transport = Transport()
            facts.forEach { (id, fact) -> transport.facts[id] = ApiResult.Success(fact) }
            val repository = repository(transport)
            repository.refreshDetailProgress(parent)
            val play = primary(parent, repository)
            assertEquals(facts.toString(), DetailPageActionKind.Play, play.kind)
            assertEquals(facts.toString(), expected, play.targetId)
            assertTrue(play.playbackContract!!.startOver)
            assertEquals(play.playbackContract, DetailRouteContracts.continuePlayback(parent, repository.state.value))
            assertEquals(3, repository.state.value.parentResume!!.checkedIds.size)
        }
    }

    @Test fun supersededParentOrAuthorityCannotReplaceCurrentFacts() = runTest {
        for (clearAuthority in listOf(false, true)) {
            val old = parent(); val next = parent(prefix = "new-", count = 1)
            val gate = CompletableDeferred<Unit>(); val transport = Transport()
            transport.fetch = { id -> if (id.startsWith("new-")) ApiResult.Success(progress(id, 45.0)) else {
                gate.await(); ApiResult.Success(progress(id, 1.0))
            } }
            val repository = repository(transport)
            val previous = launch { repository.refreshDetailProgress(old) }; runCurrent()
            if (clearAuthority) repository.clearResidentAuthority()
            repository.refreshDetailProgress(next)
            val admitted = repository.state.value
            gate.complete(Unit); previous.join()
            assertEquals(admitted, repository.state.value)
            assertEquals("new-e1", primary(next, repository).targetId)
            assertFalse(repository.state.value.media.containsKey("e1"))
            assertNoResume(primary(old, repository))
        }
    }

    @Test fun aNewerChildReadWinsAndInvalidatesAnOlderParentCheck() = runTest {
        val gate = CompletableDeferred<Unit>(); val transport = Transport()
        var first = true
        transport.fetch = { id -> if (id == "e1" && first) {
            first = false; gate.await(); ApiResult.Success(progress(id, 10.0))
        } else ApiResult.Success(progress(id, 60.0)) }
        val repository = repository(transport); val parent = parent(count = 1)
        val old = launch { repository.refreshDetailProgress(parent) }; runCurrent()
        repository.refreshMediaProgress("e1")
        gate.complete(Unit); old.join()
        assertEquals(60.0, repository.state.value.media["e1"]!!.positionSeconds, 0.0)
        assertNoResume(primary(parent, repository))
        repository.refreshDetailProgress(parent)
        assertEquals(60.0, primary(parent, repository).playbackContract!!.startPositionSeconds!!, 0.0)
    }

    @Test fun changedVisitOrPlaybackIdentityCannotReuseAnEarlierResumeProof() = runTest {
        val gate = CompletableDeferred<Unit>(); val transport = Transport()
        transport.fetch = { id -> gate.await(); ApiResult.Success(progress(id, 20.0)) }
        val repository = repository(transport); val parent = parent(count = 1)
        var current = true
        val old = launch { repository.refreshDetailProgress(parent) { current } }; runCurrent()
        current = false; gate.complete(Unit); old.join()
        assertFalse(repository.state.value.parentResume!!.complete)
        assertTrue(repository.state.value.media.isEmpty())
        repository.refreshDetailProgress(parent)
        assertTrue(primary(parent, repository).enabled)
        val replaced = parent.copy(episodes = parent.episodes.map { it.copy(fileId = "replacement-file") })
        assertNoResume(primary(replaced, repository))
        assertNull(DetailRouteContracts.continuePlayback(replaced, repository.state.value))
        repository.refreshDetailProgress(replaced)
        assertEquals("replacement-file", primary(replaced, repository).playbackContract!!.targetMediaId)
        assertEquals(0, transport.commands)
    }

    @Test fun changedAuthoritativeChildFactsInvalidateProofRatherThanFreezeTheOldPosition() = runTest {
        val parent = parent(count = 1); val transport = Transport(); val repository = repository(transport)
        transport.facts["e1"] = ApiResult.Success(progress("e1", 20.0))
        repository.refreshDetailProgress(parent)
        assertTrue(primary(parent, repository).enabled)
        transport.facts["e1"] = ApiResult.Success(null)
        repository.refreshDetailProgress(child(parent, 0))
        assertNoResume(primary(parent, repository))
        repository.refreshDetailProgress(parent)
        assertEquals(DetailPageActionKind.Play, primary(parent, repository).kind)
        transport.facts["e1"] = ApiResult.Success(progress("wrong-id", 20.0))
        repository.refreshDetailProgress(parent)
        assertNoResume(primary(parent, repository))
        assertNull(DetailRouteContracts.continuePlayback(parent, repository.state.value))
        assertEquals(0, transport.commands)
    }

    @Test fun supersededSeriesReadCannotReplaceNewerParentMetadataOrDemandNextEpisode() = runTest {
        val gate = CompletableDeferred<Unit>(); val transport = Transport(); var reads = 0
        transport.statusFetch = { id ->
            val watched = if (++reads == 1) { gate.await(); 0 } else 1
            ApiResult.Success(WatchSeriesStatus(id, 2, watched, 0, emptyMap(), null))
        }
        val repository = repository(transport)
        val old = launch { repository.refreshSeries(42) }; runCurrent()
        repository.refreshSeries(42)
        gate.complete(Unit); old.join()
        assertEquals(1, repository.state.value.series[42]!!.watched)
        // The newer status carries next_episode, so neither read issues /next.
        assertEquals(0, transport.nextReads)
        assertEquals(0, transport.commands)
    }

    private fun TestScope.repository(transport: Transport) = WatchRepository(transport, WatchStateInvalidationBus(), StandardTestDispatcher(testScheduler))
    /** D12: without confirmed progress no Season start resumes. While the read is pending Play is
     * disabled; once it is unavailable the explicit Play from beginning starts at zero. */
    private fun assertNoResume(action: DetailPageAction) {
        assertNotEquals(DetailPageActionKind.Resume, action.kind)
        if (action.enabled) {
            assertTrue(action.playbackContract!!.startOver)
            assertNull(action.playbackContract!!.startPositionSeconds)
        }
    }

    private fun primary(parent: DetailLoadResult.Season, repository: WatchRepository) =
        DetailPageMapper.toPage(parent, repository.state.value).actions.first { it.role == DetailActionRole.Primary }

    private class Transport : WatchStateTransport {
        val facts = mutableMapOf<String, ApiResult<WatchMediaProgress?>>()
        val mediaReads = mutableListOf<String>()
        var fetch: (suspend (String) -> ApiResult<WatchMediaProgress?>)? = null
        var statusFetch: (suspend (Long) -> ApiResult<WatchSeriesStatus>)? = null
        var nextReads = 0
        var active = 0; var maximumConcurrent = 0; var commands = 0; var wholeAccountReads = 0
        override suspend fun fetchMediaProgress(mediaId: String): ApiResult<WatchMediaProgress?> {
            mediaReads += mediaId; active++; maximumConcurrent = maxOf(maximumConcurrent, active)
            return try { fetch?.invoke(mediaId) ?: facts[mediaId] ?: ApiResult.Success(null) } finally { active-- }
        }
        override suspend fun fetchWatchState(): ApiResult<WatchStateSnapshot> { wholeAccountReads++; return ApiResult.Success(WatchStateSnapshot()) }
        override suspend fun fetchSeriesWatchStatus(tmdbSeriesId: Long) = statusFetch?.invoke(tmdbSeriesId) ?: ApiResult.Success(WatchSeriesStatus(tmdbSeriesId, 2, 0, 1,
            mapOf(1 to WatchSeasonStatus(1, 2, 0, 1, false, mapOf(1 to WatchEpisodeStatus(WatchEpisodeState.InProgress, 0.02f)))), null))
        override suspend fun fetchSeriesNextEpisode(tmdbSeriesId: Long): ApiResult<WatchNextEpisode?> { nextReads++; return ApiResult.Success(null) }
        private fun command(): ApiResult<Unit> { commands++; return ApiResult.Success(Unit) }
        override suspend fun clearProgress(mediaId: String) = command()
        override suspend fun markMovieWatched(mediaId: String, watched: Boolean) = command()
        override suspend fun markEpisodeWatched(mediaId: String, watched: Boolean) = command()
        override suspend fun markSeriesWatched(tmdbSeriesId: Long, watched: Boolean) = command()
    }
    companion object {
        private fun progress(id: String, position: Double) = WatchMediaProgress(id, positionSeconds = position, durationSeconds = 2400.0)
        private fun parent(prefix: String = "", count: Int = 2): DetailLoadResult.Season {
            val series = SeriesDetail("${prefix}series", "library", "Series", null, null, null, 1, count, 1, count,
                null, null, null, emptyList(), null, null, false, 42, DetailImageSet())
            val season = SeasonDetail("${prefix}season", 1, "Season 1", null, null, count, null, DetailImageSet())
            val episodes = (1..count).map { n -> EpisodeDetail("${prefix}e$n", "library", series.id, 1, n, "Episode $n",
                null, null, 40, 42, "${prefix}file-e$n", "episode.mkv", DetailImageSet()) }
            return DetailLoadResult.Season(MediaRouteArgs(BrowseMediaType.Season, season.id, "library", BrowseSourceSurface.LibraryGrid), series, season, episodes)
        }
        private fun child(parent: DetailLoadResult.Season, index: Int) = parent.episodes[index].let {
            DetailLoadResult.Episode(MediaRouteArgs(BrowseMediaType.Episode, it.id, it.libraryId, parent.route.sourceSurface), it, parent.series, parent.episodes)
        }
    }
}
