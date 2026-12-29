package com.ferrex.android.core.watch

import com.ferrex.android.core.api.ApiResult
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.take
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class WatchRepositoryTest {
    @Test
    fun optimisticMovieMutationRollsBackOnFailure() = runTest {
        val transport = FakeWatchStateTransport()
        val bus = WatchStateInvalidationBus()
        val repository = WatchRepository(transport, bus, UnconfinedTestDispatcher(testScheduler))
        transport.mediaProgress = ApiResult.Success(WatchMediaProgress("movie-id", positionSeconds = 30.0, durationSeconds = 300.0))
        repository.refreshMediaProgress("movie-id")
        transport.movieMutation = ApiResult.NetworkError("offline")

        val result = repository.markMovieWatched("movie-id", watched = true)

        assertTrue(result is ApiResult.NetworkError)
        val progress = repository.state.value.media["movie-id"]!!
        assertFalse(progress.isCompleted)
        assertEquals(30.0, progress.positionSeconds, 0.0)
        assertTrue(repository.state.value.lastError!!.contains("offline"))
    }

    @Test
    fun refreshFailureKeepsPreviousProgressAndPublishesRetryableStatus() = runTest {
        val transport = FakeWatchStateTransport()
        val repository = WatchRepository(
            transport,
            WatchStateInvalidationBus(),
            UnconfinedTestDispatcher(testScheduler),
        )
        transport.mediaProgress = ApiResult.Success(WatchMediaProgress("movie-id", positionSeconds = 30.0, durationSeconds = 300.0))
        repository.refreshMediaProgress("movie-id")
        transport.mediaProgress = ApiResult.NetworkError("offline")

        repository.refreshMediaProgress("movie-id")

        val state = repository.state.value
        assertEquals(30.0, state.media["movie-id"]!!.positionSeconds, 0.0)
        assertTrue(state.lastError!!.contains("offline"))
    }

    @Test
    fun successfulClearProgressCommitsUnwatchedStateAndInvalidatesWatchState() = runTest {
        val transport = FakeWatchStateTransport()
        val bus = WatchStateInvalidationBus()
        val repository = WatchRepository(transport, bus, UnconfinedTestDispatcher(testScheduler))
        val events = mutableListOf<WatchStateInvalidation>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) {
            bus.events.take(1).toList(events)
        }
        transport.mediaProgress = ApiResult.Success(WatchMediaProgress("movie-id", positionSeconds = 30.0, durationSeconds = 300.0))
        repository.refreshMediaProgress("movie-id")

        val result = repository.clearProgress("movie-id")

        assertTrue(result is ApiResult.Success)
        val progress = repository.state.value.media["movie-id"]!!
        assertFalse(progress.isStarted)
        assertFalse(progress.isCompleted)
        assertFalse(progress.pendingMutation)
        assertEquals("progress cleared:movie-id", events.single().reason)
    }

    @Test
    fun successfulEpisodeMutationCommitsOptimisticStateAndInvalidatesWatchState() = runTest {
        val transport = FakeWatchStateTransport()
        val bus = WatchStateInvalidationBus()
        val repository = WatchRepository(transport, bus, UnconfinedTestDispatcher(testScheduler))
        val events = mutableListOf<WatchStateInvalidation>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) {
            bus.events.take(1).toList(events)
        }

        val result = repository.markEpisodeWatched("episode-id", watched = true)

        assertTrue(result is ApiResult.Success)
        val progress = repository.state.value.media["episode-id"]!!
        assertTrue(progress.isCompleted)
        assertFalse(progress.pendingMutation)
        assertEquals("episode watched:episode-id", events.single().reason)
    }

    @Test
    fun successfulSeriesMutationUpdatesAggregateState() = runTest {
        val transport = FakeWatchStateTransport()
        val bus = WatchStateInvalidationBus()
        val repository = WatchRepository(transport, bus, UnconfinedTestDispatcher(testScheduler))
        transport.seriesStatus = ApiResult.Success(
            WatchSeriesStatus(
                tmdbSeriesId = 42,
                totalEpisodes = 2,
                watched = 0,
                inProgress = 1,
                seasons = mapOf(
                    1 to WatchSeasonStatus(
                        seasonNumber = 1,
                        total = 2,
                        watched = 0,
                        inProgress = 1,
                        isCompleted = false,
                        episodes = mapOf(1 to WatchEpisodeStatus(WatchEpisodeState.InProgress, 0.5f)),
                    ),
                ),
                nextEpisode = null,
            ),
        )
        repository.refreshSeries(42)

        val result = repository.markSeriesWatched(42, watched = true)

        assertTrue(result is ApiResult.Success)
        val status = repository.state.value.series[42]!!
        assertEquals(2, status.watched)
        assertEquals(0, status.inProgress)
        assertTrue(status.isCompleted)
        assertFalse(status.pendingMutation)
    }

    @Test
    fun successfulSeriesStatusSuppliesNextEpisodeWithoutASecondRequest() = runTest {
        val next = WatchNextEpisode(WatchEpisodeKey(42, 1, 2), "file-2", "next_unwatched")
        for (carried in listOf(next, null)) {
            val transport = FakeWatchStateTransport()
            val repository = WatchRepository(transport, WatchStateInvalidationBus(), UnconfinedTestDispatcher(testScheduler))
            transport.seriesStatus = ApiResult.Success(WatchSeriesStatus(42, 2, 1, 0, emptyMap(), carried))
            transport.nextEpisode = ApiResult.Success(WatchNextEpisode(WatchEpisodeKey(42, 9, 9), null, "must_not_be_read"))

            val state = repository.refreshSeries(42)

            assertEquals(1, transport.statusReads)
            assertEquals(0, transport.nextReads)
            assertEquals(carried, state.series[42]!!.nextEpisode)
            assertTrue(state.nextEpisodes.containsKey(42))
            assertEquals(state.series[42]!!.nextEpisode, state.nextEpisodes[42])
            assertNull(state.lastError)
        }
    }

    @Test
    fun seriesNextFallsBackToItsOwnRequestOnlyWhenStatusCannotAnswer() = runTest {
        val next = WatchNextEpisode(WatchEpisodeKey(42, 1, 2), "file-2", "next_unwatched")
        val failed = FakeWatchStateTransport().apply {
            seriesStatus = ApiResult.NetworkError("offline")
            nextEpisode = ApiResult.Success(next)
        }
        val failedState = WatchRepository(failed, WatchStateInvalidationBus(), UnconfinedTestDispatcher(testScheduler)).refreshSeries(42)
        assertEquals(1, failed.nextReads)
        assertEquals(next, failedState.nextEpisodes[42])
        assertFalse(failedState.series.containsKey(42))
        assertTrue(failedState.lastError!!.contains("offline"))

        val mismatched = FakeWatchStateTransport().apply {
            seriesStatus = ApiResult.Success(WatchSeriesStatus(7, 2, 1, 0, emptyMap(), null))
            nextEpisode = ApiResult.Success(next)
        }
        val mismatchedState = WatchRepository(mismatched, WatchStateInvalidationBus(), UnconfinedTestDispatcher(testScheduler)).refreshSeries(42)
        assertEquals(1, mismatched.nextReads)
        assertEquals(next, mismatchedState.nextEpisodes[42])
        assertFalse(mismatchedState.series.containsKey(42))
        assertEquals("Series watch identity changed", mismatchedState.lastError)

        // A carried episode for another series is rejected exactly as a mismatched /next reply was.
        val foreign = WatchNextEpisode(WatchEpisodeKey(7, 1, 1), null, "next_unwatched")
        val carriedMismatch = FakeWatchStateTransport().apply {
            seriesStatus = ApiResult.Success(WatchSeriesStatus(42, 2, 1, 0, emptyMap(), foreign))
        }
        val carriedState = WatchRepository(carriedMismatch, WatchStateInvalidationBus(), UnconfinedTestDispatcher(testScheduler)).refreshSeries(42)
        assertEquals(0, carriedMismatch.nextReads)
        assertFalse(carriedState.nextEpisodes.containsKey(42))
        assertEquals(foreign, carriedState.series[42]!!.nextEpisode)
        assertEquals("Next episode identity changed", carriedState.lastError)
    }

    @Test
    fun logoutBeforeLocalDispatchCancelsTheRead() = runTest {
        val transport = FakeWatchStateTransport()
        val repository = WatchRepository(transport, WatchStateInvalidationBus(),
            kotlinx.coroutines.test.StandardTestDispatcher(testScheduler))
        val id = "caa13377-6042-4243-8669-51130e438529"
        var calls = 0
        transport.onLocalRead = { calls++ }
        val read = launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) {
            repository.refreshSeriesCopy(id, null) { true }
        }
        repository.clearResidentAuthority()
        read.join()
        assertEquals(0, calls)
        assertTrue(repository.state.value.localSeries.isEmpty())
    }

    @Test
    fun localSeriesAreScopedToTheCopyAndClearedWithTheAccount() = runTest {
        val transport = FakeWatchStateTransport()
        val repository = WatchRepository(transport, WatchStateInvalidationBus(), UnconfinedTestDispatcher(testScheduler))
        val first = "caa13377-6042-4243-8669-51130e438529"
        val second = "caa13377-6042-4243-8669-51130e438530"
        val status = WatchSeriesStatus(0, 2, 1, 0, emptyMap(), null, localSeriesId = first)
        transport.seriesStatus = ApiResult.Success(status)
        val loaded = repository.refreshSeriesCopy(first.uppercase(), null) { true }
        assertEquals(status, loaded.seriesStatus(0, first))
        assertNull(loaded.seriesStatus(0))
        assertNull(loaded.seriesStatus(null, second))
        val refused = repository.refreshSeriesCopy(second, 0) { true }
        assertNull(refused.seriesStatus(0, second))
        assertEquals("Series watch identity changed", refused.lastError)
        transport.seriesStatus = ApiResult.Success(status.copy(localSeriesId = second, watched = 2))
        val both = repository.refreshSeriesCopy(second, 0) { true }
        assertEquals(2, both.seriesStatus(null, second)?.watched)
        assertEquals(1, both.seriesStatus(null, first)?.watched)
        assertTrue(both.series.isEmpty())
        repository.clearResidentAuthority()
        assertTrue(repository.state.value.localSeries.isEmpty())
        transport.onLocalRead = { repository.clearResidentAuthority() }
        val stale = repository.refreshSeriesCopy(second, null) { true }
        assertTrue(stale.localSeries.isEmpty())
    }

    private class FakeWatchStateTransport : WatchStateTransport {
        var onLocalRead: () -> Unit = {}
        override suspend fun fetchLocalSeriesWatchStatus(seriesId: String): ApiResult<WatchSeriesStatus> {
            onLocalRead()
            return seriesStatus
        }
        var mediaProgress: ApiResult<WatchMediaProgress?> = ApiResult.Success(null)
        var watchState: ApiResult<WatchStateSnapshot> = ApiResult.Success(WatchStateSnapshot())
        var seriesStatus: ApiResult<WatchSeriesStatus> = ApiResult.Success(
            WatchSeriesStatus(0, 0, 0, 0, emptyMap(), null),
        )
        var nextEpisode: ApiResult<WatchNextEpisode?> = ApiResult.Success(null)
        var clearProgressMutation: ApiResult<Unit> = ApiResult.Success(Unit)
        var movieMutation: ApiResult<Unit> = ApiResult.Success(Unit)
        var episodeMutation: ApiResult<Unit> = ApiResult.Success(Unit)
        var seriesMutation: ApiResult<Unit> = ApiResult.Success(Unit)

        override suspend fun fetchMediaProgress(mediaId: String): ApiResult<WatchMediaProgress?> = mediaProgress
        override suspend fun fetchWatchState(): ApiResult<WatchStateSnapshot> = watchState
        var statusReads = 0
        var nextReads = 0

        override suspend fun fetchSeriesWatchStatus(tmdbSeriesId: Long): ApiResult<WatchSeriesStatus> { statusReads++; return seriesStatus }
        override suspend fun fetchSeriesNextEpisode(tmdbSeriesId: Long): ApiResult<WatchNextEpisode?> { nextReads++; return nextEpisode }
        override suspend fun clearProgress(mediaId: String): ApiResult<Unit> = clearProgressMutation
        override suspend fun markMovieWatched(mediaId: String, watched: Boolean): ApiResult<Unit> = movieMutation
        override suspend fun markEpisodeWatched(mediaId: String, watched: Boolean): ApiResult<Unit> = episodeMutation
        override suspend fun markSeriesWatched(tmdbSeriesId: Long, watched: Boolean): ApiResult<Unit> = seriesMutation
    }
}
