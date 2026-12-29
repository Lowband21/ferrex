package com.ferrex.android.core.library

import com.ferrex.android.core.contentaccess.lapse

import com.ferrex.android.core.contentaccess.observe
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.image.ImageCacheClearer
import com.ferrex.android.core.image.ImageRequestKey

import com.google.flatbuffers.FlatBufferBuilder
import ferrex.common.LibraryType
import ferrex.library.BatchFetchResponse
import ferrex.library.Library
import ferrex.library.LibraryList
import ferrex.library.MediaBatchData
import ferrex.library.SeriesBundleData
import ferrex.library.SeriesBundleFetchRequest
import ferrex.library.SeriesBundleFetchResponse
import ferrex.library.SeriesBundleSyncRequest
import ferrex.media.Media
import ferrex.media.MediaVariant
import ferrex.media.MovieReference
import ferrex.media.SeriesReference
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.assertSame
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.util.UUID

@OptIn(ExperimentalUnsignedTypes::class, ExperimentalCoroutinesApi::class)
class LibraryRepositoryTest {
    @get:Rule
    val temporaryFolder = TemporaryFolder()

    @Test
    fun movieSyncSendsCachedVersionsFetchesStaleAndPrunesDeletedBatches() = runTest {
        val fixture = Fixture()
        val library = movieLibrary()
        fixture.cache.writeMovieBatch(fixture.scope, library.id, 1, 10L, movieBatchResponse(batchId = 1, version = 10L, movieCount = 1))
        fixture.cache.writeMovieBatch(fixture.scope, library.id, 9, 1L, movieBatchResponse(batchId = 9, version = 1L, movieCount = 1))
        fixture.transport.movieSync = { cached ->
            fixture.capturedMovieVersions = cached
            LibrarySyncResult.Success(
                MovieBatchSyncPlan(
                    staleBatchIds = listOf(2),
                    deletedBatchIds = listOf(9),
                    serverVersions = mapOf(2 to 20L),
                ),
            )
        }
        fixture.transport.movieFetches[2] = LibrarySyncResult.Success(movieBatchResponse(batchId = 2, version = 20L, movieCount = 2))

        val state = fixture.repository.syncMovieLibrary(fixture.scope, library)

        assertEquals(mapOf(1 to 10L, 9 to 1L), fixture.capturedMovieVersions)
        assertEquals(listOf(2), fixture.transport.requestedMovieBatches)
        assertEquals(mapOf(1 to 10L, 2 to 20L), fixture.cache.cachedMovieBatchVersions(fixture.scope, library.id))
        assertEquals(listOf(1, 2), state.movieAccessor?.batchIds)
        assertEquals(3, state.movieAccessor?.movieCount)
        assertTrue(state.freshness is LibraryFreshness.Fresh)
    }

    @Test
    fun movieAccessorExposesEveryCachedBatchInSortedBatchOrderWhenOffline() = runTest {
        val fixture = Fixture()
        val library = movieLibrary()
        fixture.cache.writeMovieBatch(fixture.scope, library.id, 2, 2L, movieBatchResponse(batchId = 2, version = 2L, movieCount = 2))
        fixture.cache.writeMovieBatch(fixture.scope, library.id, 1, 1L, movieBatchResponse(batchId = 1, version = 1L, movieCount = 1))
        fixture.transport.movieSync = { LibrarySyncResult.Failure(LibrarySyncFailure.Network("offline")) }

        val state = fixture.repository.syncMovieLibrary(fixture.scope, library)

        assertTrue(state.freshness is LibraryFreshness.StaleOffline)
        assertEquals(listOf(1, 2), state.movieAccessor?.batchIds)
        assertEquals(3, state.movieAccessor?.movieCount)
    }

    @Test
    fun seriesBundleParserAcceptsSingleBundleRoot() {
        val seriesId = uuid(30).toString()
        val parsed = LibraryFlatBuffers.parseSeriesPayload(
            singleSeriesBundleRoot(seriesId = seriesId, version = 7L, itemCount = 1).wrap(),
            expectedSeriesId = seriesId,
        ).getOrThrow()

        val accessor = SeriesLibraryAccessor(parsed)
        assertEquals(SeriesPayloadRoot.SeriesBundleData, parsed.single().root)
        assertEquals(listOf(seriesId), accessor.seriesIds)
        assertEquals(1, accessor.bundleCount)
        assertEquals(1, accessor.seriesReferenceCount)
    }

    @Test
    fun seriesSyncCachesEveryKnownSeriesBundle() = runTest {
        val fixture = Fixture()
        val library = seriesLibrary()
        val first = uuid(41).toString()
        val second = uuid(42).toString()
        fixture.transport.seriesSync = { cached ->
            fixture.capturedSeriesVersions = cached
            LibrarySyncResult.Success(
                SeriesBundleSyncPlan(
                    staleSeriesIds = listOf(second, first),
                    deletedSeriesIds = emptyList(),
                    serverVersions = mapOf(first to 11L, second to 12L),
                ),
            )
        }
        val chunk = listOf(first, second).sorted()
        fixture.transport.seriesChunkFetches[chunk] = LibrarySyncResult.Success(
            seriesBundleFetchResponse(chunk.map { SeriesBundleSpec(it, if (it == first) 11L else 12L, itemCount = 1) }),
        )

        val state = fixture.repository.syncSeriesLibrary(fixture.scope, library)

        assertEquals(emptyMap<String, Long>(), fixture.capturedSeriesVersions)
        assertEquals(listOf(first, second), fixture.transport.requestedSeriesBundles.sorted())
        assertEquals(listOf(first, second), state.seriesAccessor?.seriesIds)
        assertEquals(2, state.seriesAccessor?.bundleCount)
        assertTrue(state.freshness is LibraryFreshness.Fresh)
    }

    @Test
    fun queueHydrationCoalescesFailureThenRecoversThroughRealLibraryOwnerWithoutNewSource() = runTest {
        val fixture=Fixture(StandardTestDispatcher(testScheduler));val library=seriesLibrary()
        val series=uuid(41).toString();val season=uuid(42).toString();val first=uuid(43).toString();val next=uuid(44).toString()
        fixture.transport.libraries=LibrarySyncResult.Success(libraryListBytes(library))
        fixture.repository.refreshLibraries(fixture.scope,library.id,syncSelected=false,syncSeriesSelected=false)
        val release=CompletableDeferred<Unit>();var syncs=0
        fixture.transport.seriesSync={
            syncs++
            if(syncs<=2) {if(syncs==1) release.await();LibrarySyncResult.Failure(LibrarySyncFailure.Network("first queue sync"))}
            else LibrarySyncResult.Success(SeriesBundleSyncPlan(listOf(series),emptyList(),mapOf(series to 1L)))
        }
        fixture.transport.seriesFetches[series]=LibrarySyncResult.Success(queueEpisodeBundle(library.id,series,season,listOf(first,next)))
        val route=com.ferrex.android.core.playback.PlaybackRouteContract(uuid(143).toString(),first,
            com.ferrex.android.core.browse.BrowseMediaType.Episode,0.0,false,
            com.ferrex.android.core.browse.MediaRouteArgs(com.ferrex.android.core.browse.BrowseMediaType.Episode,first,library.id,
                com.ferrex.android.core.browse.BrowseSourceSurface.HomeContinueWatching).toRouteString())
        val source=com.ferrex.android.core.playback.SeriesPlaybackQueueSource()
        var snapshot=source.read(route,fixture.repository.state.value,com.ferrex.android.core.watch.WatchRepositoryState())
        assertEquals(com.ferrex.presentation.core.QueueSource.ONE_OFF,snapshot!!.facts.source)
        val hydration=com.ferrex.android.core.playback.SeriesQueueHydration()
        fun request(force:Boolean=false)=hydration.request(backgroundScope,
            com.ferrex.android.core.channels.channelBinding(fixture.scope.canonicalServerUrl),route,{fixture.repository.state.value},
            current={com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(fixture.scope)},force=force,
            load={fixture.repository.syncSeriesLibrary(fixture.scope,library,listOf(library))},
            loaded={snapshot=source.read(route,fixture.repository.state.value,com.ferrex.android.core.watch.WatchRepositoryState())})
        assertTrue(request());runCurrent();assertEquals(1,syncs)
        assertFalse(request());assertEquals(1,syncs)
        release.complete(Unit);runCurrent()
        assertEquals(com.ferrex.presentation.core.QueueSource.ONE_OFF,snapshot!!.facts.source)
        assertFalse(request());assertEquals(1,syncs)
        assertTrue(request(force=true));runCurrent()
        assertEquals(2,syncs);assertFalse(request())
        fixture.repository.refreshLibraries(fixture.scope,library.id,syncSelected=false,syncSeriesSelected=false)
        assertTrue(request());runCurrent();assertEquals(3,syncs)
        val hydrated=fixture.repository.state.value
        assertTrue(hydrated.freshness.toString(),hydrated.freshness is LibraryFreshness.Fresh)
        val resolved=com.ferrex.android.core.detail.DetailCache.resolve(hydrated,
            requireNotNull(com.ferrex.android.core.playback.ordinaryPlaybackTarget(route)))
        assertTrue(resolved.toString(),resolved is com.ferrex.android.core.detail.DetailLoadResult.Episode)
        assertEquals(resolved.toString(),com.ferrex.presentation.core.QueueSource.SERIES,snapshot!!.facts.source)
        assertEquals(first,snapshot!!.facts.currentKey);assertEquals(next,snapshot!!.facts.next!!.mediaId)
        assertTrue(com.ferrex.presentation.ffi.queueWindow(snapshot!!.facts,0u,snapshot!!.items).canNext)
        assertEquals(route.targetMediaId,snapshot!!.routes[first]!!.targetMediaId)
        val watch = com.ferrex.android.core.watch.WatchRepositoryState()
        val publication = fixture.repository.state.value
        val reverse = com.ferrex.android.core.playback.EpisodeSequence(listOf(next, first))
        val custom = source.read(route, publication, watch, reverse)!!
        assertEquals(next, custom.facts.previous?.mediaId)
        assertNull(custom.facts.next)
        val missing = reverse.copy(episodes = listOf(first, uuid(999).toString(), next))
        assertNull(source.read(route, publication, watch, missing)!!.facts.next)
        assertEquals(next, source.read(route, publication, watch)!!.facts.next?.mediaId)
    }

    @Test
    fun largeSeriesSyncFetchesBundlesInBoundedMultiFetchChunks() = runTest {
        val fixture = Fixture()
        val library = seriesLibrary()
        val ids = (0 until LibraryRepository.SERIES_BUNDLE_FETCH_CHUNK_SIZE * 2 + 3).map { uuid(100 + it).toString() }
        val sortedIds = ids.sorted()
        val versions = sortedIds.withIndex().associate { (index, id) -> id to 1000L + index }
        val expectedChunks = sortedIds.chunked(LibraryRepository.SERIES_BUNDLE_FETCH_CHUNK_SIZE)
        fixture.transport.seriesSync = { cached ->
            fixture.capturedSeriesVersions = cached
            LibrarySyncResult.Success(
                SeriesBundleSyncPlan(
                    staleSeriesIds = ids.reversed(),
                    deletedSeriesIds = emptyList(),
                    serverVersions = versions,
                ),
            )
        }
        expectedChunks.forEach { chunk ->
            fixture.transport.seriesChunkFetches[chunk] = LibrarySyncResult.Success(
                seriesBundleFetchResponse(chunk.map { SeriesBundleSpec(it, versions.getValue(it), itemCount = 1) }),
            )
        }

        val listingsBefore = fixture.cache.ioCounters.payloadListings.get()
        val versionsWritesBefore = fixture.cache.ioCounters.versionsWrites.get()

        val state = fixture.repository.syncSeriesLibrary(fixture.scope, library)

        assertEquals(emptyMap<String, Long>(), fixture.capturedSeriesVersions)
        assertEquals(expectedChunks, fixture.transport.requestedSeriesBundleChunks)
        assertTrue(fixture.transport.requestedSeriesBundleChunks.all { it.size <= LibraryRepository.SERIES_BUNDLE_FETCH_CHUNK_SIZE })
        // One accessor build per written chunk plus the initial and final completeness reads, and one
        // versions rewrite per chunk, instead of a rebuild per publish and a rewrite per bundle.
        assertTrue(fixture.cache.ioCounters.payloadListings.get() - listingsBefore <= expectedChunks.size + 3)
        assertEquals(expectedChunks.size, fixture.cache.ioCounters.versionsWrites.get() - versionsWritesBefore)
        assertEquals(versions, fixture.cache.cachedSeriesBundleVersions(fixture.scope, library.id))
        assertEquals(sortedIds, state.seriesAccessor?.seriesIds)
        assertEquals(sortedIds.size, state.seriesAccessor?.bundleCount)
        assertTrue(state.freshness is LibraryFreshness.Fresh)
    }

    @Test
    fun transientSeriesChunkParseFailurePreservesProgressAndRetriesOnlyMissingBundles() = runTest {
        val fixture = Fixture()
        val library = seriesLibrary()
        val ids = (0 until LibraryRepository.SERIES_BUNDLE_FETCH_CHUNK_SIZE + 2).map { uuid(150 + it).toString() }
        val sortedIds = ids.sorted()
        val versions = sortedIds.withIndex().associate { (index, id) -> id to 2000L + index }
        val expectedChunks = sortedIds.chunked(LibraryRepository.SERIES_BUNDLE_FETCH_CHUNK_SIZE)
        val firstChunk = expectedChunks[0]
        val secondChunk = expectedChunks[1]
        fixture.transport.seriesSync = { cached ->
            LibrarySyncResult.Success(
                SeriesBundleSyncPlan(
                    staleSeriesIds = sortedIds.filter { cached[it] != versions.getValue(it) },
                    deletedSeriesIds = emptyList(),
                    serverVersions = versions,
                ),
            )
        }
        fixture.transport.seriesChunkFetches[firstChunk] = LibrarySyncResult.Success(
            seriesBundleFetchResponse(firstChunk.map { SeriesBundleSpec(it, versions.getValue(it), itemCount = 1) }),
        )
        fixture.transport.seriesChunkFetches[secondChunk] = LibrarySyncResult.Success(
            seriesBundleFetchResponse(listOf(SeriesBundleSpec(secondChunk.first(), versions.getValue(secondChunk.first()), itemCount = 1))),
        )

        val incompleteState = fixture.repository.syncSeriesLibrary(fixture.scope, library)

        val incomplete = incompleteState.freshness as LibraryFreshness.SeriesCacheIncomplete
        assertEquals(firstChunk.size, incomplete.completedBundles)
        assertEquals(sortedIds.size, incomplete.expectedBundles)
        assertEquals(secondChunk, incomplete.remainingBundleIds)
        assertFalse(incomplete.syncInProgress)
        assertFalse(incomplete.paused)
        assertEquals(RetryClassification.InvalidResponse, incomplete.classification)
        assertEquals(secondChunk.size, incomplete.failedBundleCount)
        assertEquals(firstChunk.toSet(), fixture.cache.cachedSeriesBundleVersions(fixture.scope, library.id).keys)

        fixture.transport.requestedSeriesBundles.clear()
        fixture.transport.requestedSeriesBundleChunks.clear()
        fixture.transport.seriesChunkFetches[secondChunk] = LibrarySyncResult.Success(
            seriesBundleFetchResponse(secondChunk.map { SeriesBundleSpec(it, versions.getValue(it), itemCount = 1) }),
        )

        val resumedState = fixture.repository.syncSeriesLibrary(fixture.scope, library)

        assertEquals(listOf(secondChunk), fixture.transport.requestedSeriesBundleChunks)
        assertEquals(sortedIds, resumedState.seriesAccessor?.seriesIds)
        assertTrue(resumedState.freshness is LibraryFreshness.Fresh)
    }

    @Test
    fun phoneMetadataRefreshDoesNotStartFullSeriesArchiveSyncWhenSeriesIsTheFirstLibrary() = runTest {
        val fixture = Fixture(StandardTestDispatcher(testScheduler))
        val library = seriesLibrary()
        fixture.transport.libraries = LibrarySyncResult.Success(libraryListBytes(library))
        fixture.transport.seriesSync = { error("Phone metadata admission must not fetch all series archives") }
        val state = fixture.repository.refreshLibraries(fixture.scope, syncSeriesSelected = false)
        assertEquals(listOf(library), state.libraries)
        assertTrue(fixture.transport.requestedSeriesBundleChunks.isEmpty())
    }

    @Test
    fun completedSeriesVersionsSurviveRepositoryRecreationAndSameAuthorityRenewalWithoutRefetch() = runTest {
        val fixture = Fixture(StandardTestDispatcher(testScheduler))
        val library = seriesLibrary()
        val seriesId = uuid(250).toString()
        fixture.transport.seriesSync = { cached ->
            LibrarySyncResult.Success(SeriesBundleSyncPlan(if (cached[seriesId] == 7L) emptyList() else listOf(seriesId), emptyList(), mapOf(seriesId to 7L)))
        }
        fixture.transport.seriesFetches[seriesId] = LibrarySyncResult.Success(seriesBundleFetchResponse(seriesId, 7L, 1))
        assertTrue(fixture.repository.syncSeriesLibrary(fixture.scope, library).freshness is LibraryFreshness.Fresh)
        val grant = com.ferrex.android.core.contentaccess.ContentAccessAuthority.snapshot(fixture.scope)!!
        assertTrue(com.ferrex.android.core.contentaccess.ContentAccessAuthority.observe(fixture.scope.canonicalServerUrl, fixture.scope.userId!!,
            grant.copy(verifiedAt = java.time.Instant.now().toString(), expiresAt = java.time.Instant.now().plusSeconds(600).toString())))
        val renewed = ServerCacheScope.from(fixture.scope.canonicalServerUrl, fixture.scope.userId)
        assertEquals(fixture.scope, renewed)
        fixture.transport.requestedSeriesBundleChunks.clear()
        val recreated = LibraryRepository(fixture.transport, LibraryDiskCache(fixture.cacheRoot), StandardTestDispatcher(testScheduler))
        assertTrue(recreated.syncSeriesLibrary(renewed, library).freshness is LibraryFreshness.Fresh)
        assertTrue(fixture.transport.requestedSeriesBundleChunks.isEmpty())
        assertEquals(mapOf(seriesId to 7L), fixture.cache.cachedSeriesBundleVersions(renewed, library.id))
        assertTrue(com.ferrex.android.core.contentaccess.ContentAccessAuthority.observe(renewed.canonicalServerUrl, renewed.userId!!,
            grant.copy(corpusRevision = grant.corpusRevision + 1, verifiedAt = java.time.Instant.now().toString(), expiresAt = java.time.Instant.now().plusSeconds(600).toString())))
        val newCorpus = ServerCacheScope.from(renewed.canonicalServerUrl, renewed.userId)
        assertFalse(newCorpus.directoryName == renewed.directoryName)
        assertTrue(fixture.cache.cachedSeriesBundleVersions(newCorpus, library.id).isEmpty())
    }

    @Test
    fun cancelledViewAfterTwoChunksRetains32Of414BundlesWithoutReportingFailureOrCapacity() = runTest {
        val fixture = Fixture(StandardTestDispatcher(testScheduler))
        val library = seriesLibrary()
        val ids = (0 until 414).map { uuid(300 + it).toString() }.sorted()
        val versions = ids.associateWith { 1L }
        fixture.transport.seriesSync = { LibrarySyncResult.Success(SeriesBundleSyncPlan(ids, emptyList(), versions)) }
        val thirdChunk = CompletableDeferred<Unit>()
        fixture.transport.seriesChunkFetch = { requested ->
            if (fixture.transport.requestedSeriesBundleChunks.size == 3) thirdChunk.await()
            LibrarySyncResult.Success(seriesBundleFetchResponse(requested.map { SeriesBundleSpec(it, 1L, 1) }))
        }
        val job = async { fixture.repository.syncSeriesLibrary(fixture.scope, library) }
        runCurrent()
        val progress = fixture.repository.state.value.freshness as LibraryFreshness.SeriesCacheIncomplete
        assertEquals(32, progress.completedBundles)
        assertEquals(414, progress.expectedBundles)
        assertEquals(382, progress.remainingBundleIds.size)
        assertEquals(0, progress.failedBundleCount)
        assertTrue(progress.syncInProgress)
        assertFalse(com.ferrex.android.core.browse.LibraryBrowseModels.libraryStatusCopy(progress).isStale)
        job.cancelAndJoin()
        val paused = fixture.repository.state.value.freshness as LibraryFreshness.SeriesCacheIncomplete
        assertTrue(paused.paused)
        assertFalse(paused.syncInProgress)
        assertEquals(32, fixture.cache.cachedSeriesBundleVersions(fixture.scope, library.id).size)
        assertEquals(0, paused.failedBundleCount)
        assertFalse(com.ferrex.android.core.browse.LibraryBrowseModels.libraryStatusCopy(paused).isStale)
    }

    @Test
    fun fullSyncOf414BundlesReportsCacheWorkAlongsideAnUntouchedMovieLibrary() = runTest {
        val fixture = Fixture(StandardTestDispatcher(testScheduler))
        val movies = movieLibrary()
        val library = seriesLibrary()
        fixture.cache.writeMovieBatch(fixture.scope, movies.id, 1, 1L, movieBatchResponse(batchId = 1, version = 1L, movieCount = 3))
        val ids = (0 until 414).map { uuid(300 + it).toString() }.sorted()
        fixture.transport.seriesSync = { LibrarySyncResult.Success(SeriesBundleSyncPlan(ids, emptyList(), ids.associateWith { 1L })) }
        // Sampled after every progress publish; identical identities mean the untouched library was not rebuilt.
        val movieAccessors = java.util.Collections.newSetFromMap(java.util.IdentityHashMap<MovieLibraryAccessor, Boolean>())
        fixture.transport.seriesChunkFetch = { requested ->
            fixture.repository.state.value.movieLibraries.single().accessor.let(movieAccessors::add)
            LibrarySyncResult.Success(seriesBundleFetchResponse(requested.map { SeriesBundleSpec(it, 1L, 1) }))
        }
        val counters = fixture.cache.ioCounters
        val listingsBefore = counters.payloadListings.get()
        val mappedBefore = counters.payloadFilesMapped.get()
        val versionsBefore = counters.versionsWrites.get()
        val started = System.nanoTime()

        val state = fixture.repository.syncSeriesLibrary(fixture.scope, library, listOf(movies, library))

        val elapsedMillis = (System.nanoTime() - started) / 1_000_000
        val chunks = fixture.transport.requestedSeriesBundleChunks.size
        val listings = counters.payloadListings.get() - listingsBefore
        val mapped = counters.payloadFilesMapped.get() - mappedBefore
        val versionsWrites = counters.versionsWrites.get() - versionsBefore
        println("library-cache-sync-profile bundles=414 chunks=$chunks payloadListings=$listings payloadFilesMapped=$mapped " +
            "versionsWrites=$versionsWrites distinctUntouchedMovieAccessors=${movieAccessors.size} wallMillis=$elapsedMillis")
        assertTrue(state.freshness is LibraryFreshness.Fresh)
        assertEquals(ids, state.seriesAccessor?.seriesIds)
        assertEquals(3, state.movieLibraries.single().accessor.movieCount)
        assertEquals(1, movieAccessors.size)
        assertEquals(chunks, versionsWrites)
        assertTrue(listings <= chunks + 3)
    }

    @Test
    fun untouchedLibraryKeepsAccessorIdentityUntilItsPayloadsChange() = runTest {
        val fixture = Fixture()
        val movies = movieLibrary()
        val series = seriesLibrary()
        val known = listOf(movies, series)
        fixture.cache.writeMovieBatch(fixture.scope, movies.id, 1, 1L, movieBatchResponse(batchId = 1, version = 1L, movieCount = 1))
        val seriesIds = (0 until LibraryRepository.SERIES_BUNDLE_FETCH_CHUNK_SIZE + 4).map { uuid(500 + it).toString() }.sorted()
        var serverVersion = 1L
        fixture.transport.seriesSync = { cached ->
            LibrarySyncResult.Success(SeriesBundleSyncPlan(seriesIds.filter { cached[it] != serverVersion }, emptyList(), seriesIds.associateWith { serverVersion }))
        }
        fixture.transport.seriesChunkFetch = { requested ->
            LibrarySyncResult.Success(seriesBundleFetchResponse(requested.map { SeriesBundleSpec(it, serverVersion, itemCount = 1) }))
        }
        fun movieAccessor() = fixture.repository.state.value.movieLibraries.single().accessor

        val first = fixture.repository.syncSeriesLibrary(fixture.scope, series, known)
        val untouched = movieAccessor()
        serverVersion = 2L
        val resynced = fixture.repository.syncSeriesLibrary(fixture.scope, series, known)

        assertEquals(4, fixture.transport.requestedSeriesBundleChunks.size)
        assertSame(untouched, movieAccessor())
        assertNotSame(first.seriesAccessor, resynced.seriesAccessor)
        assertEquals(seriesIds.associateWith { 2L }, fixture.cache.cachedSeriesBundleVersions(fixture.scope, series.id))

        fixture.cache.writeMovieBatch(fixture.scope, movies.id, 2, 1L, movieBatchResponse(batchId = 2, version = 1L, movieCount = 1))
        fixture.repository.syncSeriesLibrary(fixture.scope, series, known)
        val afterWrite = movieAccessor()
        assertNotSame(untouched, afterWrite)
        assertEquals(2, afterWrite.movieCount)

        assertNotNull(fixture.cache.quarantineMovieBatch(fixture.scope, movies.id, 2, "test quarantine"))
        fixture.repository.syncSeriesLibrary(fixture.scope, series, known)
        val afterQuarantine = movieAccessor()
        assertNotSame(afterWrite, afterQuarantine)
        assertEquals(1, afterQuarantine.movieCount)

        assertTrue(fixture.cache.clearSelectedLibrary(fixture.scope, movies.id).complete)
        fixture.cache.writeMovieBatch(fixture.scope, movies.id, 1, 1L, movieBatchResponse(batchId = 1, version = 1L, movieCount = 1))
        fixture.repository.syncSeriesLibrary(fixture.scope, series, known)
        assertNotSame(afterQuarantine, movieAccessor())
    }

    @Test
    fun scopeClearCalledDirectlyOnTheCacheIsSeenByTheNextPublish() = runTest {
        val fixture = Fixture()
        val movies = movieLibrary()
        val series = seriesLibrary()
        fixture.cache.writeMovieBatch(fixture.scope, movies.id, 1, 1L, movieBatchResponse(batchId = 1, version = 1L, movieCount = 1))
        fixture.transport.seriesSync = { LibrarySyncResult.Success(SeriesBundleSyncPlan(emptyList(), emptyList(), emptyMap())) }
        assertEquals(1, fixture.repository.syncSeriesLibrary(fixture.scope, series, listOf(movies, series)).movieLibraries.size)

        // The connection-reset path clears the scope on the cache without going through the repository.
        assertTrue(fixture.cache.clearAllForScope(fixture.scope).complete)

        assertTrue(fixture.repository.syncSeriesLibrary(fixture.scope, series, listOf(movies, series)).movieLibraries.isEmpty())
    }

    @Test
    fun revokedScopeGetsNoMemoizedAccessors() = runTest {
        val fixture = Fixture()
        val movies = movieLibrary()
        val series = seriesLibrary()
        fixture.cache.writeMovieBatch(fixture.scope, movies.id, 1, 1L, movieBatchResponse(batchId = 1, version = 1L, movieCount = 1))
        fixture.transport.seriesSync = { LibrarySyncResult.Success(SeriesBundleSyncPlan(emptyList(), emptyList(), emptyMap())) }
        fixture.repository.syncSeriesLibrary(fixture.scope, series, listOf(movies, series))
        val key = CachedMediaLookupKey(CachedMediaType.Movie, uuid(100).toString())
        assertNotNull(fixture.repository.resolveCachedMedia(fixture.scope, key))

        com.ferrex.android.core.contentaccess.ContentAccessAuthority.lapse()

        assertNull(fixture.repository.resolveCachedMedia(fixture.scope, key))
        assertEquals(LibraryRepositoryState(), fixture.repository.syncMovieLibrary(fixture.scope, movies))
    }

    @Test
    fun corruptBundleWrittenAfterAMemoHitIsStillQuarantinedAndRefetched() = runTest {
        val fixture = Fixture()
        val library = seriesLibrary()
        val good = uuid(220).toString()
        val corrupt = uuid(221).toString()
        fixture.cache.writeSeriesBundle(fixture.scope, library.id, good, 5L, seriesBundleFetchResponse(good, version = 5L, itemCount = 1))
        var serverVersions = mapOf(good to 5L)
        fixture.transport.seriesSync = { LibrarySyncResult.Success(SeriesBundleSyncPlan(emptyList(), emptyList(), serverVersions)) }
        val warm = fixture.repository.syncSeriesLibrary(fixture.scope, library)
        assertSame(warm.seriesAccessor, fixture.repository.syncSeriesLibrary(fixture.scope, library).seriesAccessor)

        fixture.cache.writeSeriesBundle(fixture.scope, library.id, corrupt, 5L, byteArrayOf(1, 2, 3, 4, 5))
        serverVersions = mapOf(good to 5L, corrupt to 5L)
        fixture.transport.seriesFetches[corrupt] = LibrarySyncResult.Success(seriesBundleFetchResponse(corrupt, version = 5L, itemCount = 1))
        val state = fixture.repository.syncSeriesLibrary(fixture.scope, library)

        assertEquals(1, fixture.cache.quarantinedFiles(fixture.scope).size)
        assertEquals(listOf(corrupt), fixture.transport.requestedSeriesBundles)
        assertEquals(listOf(good, corrupt).sorted(), state.seriesAccessor?.seriesIds)
        assertTrue(state.freshness is LibraryFreshness.Fresh)
    }

    @Test
    fun refetchWithAChangedServerVersionReplacesTheMemoizedBundleAndItsVersion() = runTest {
        val fixture = Fixture()
        val library = seriesLibrary()
        val seriesId = uuid(240).toString()
        fixture.cache.writeSeriesBundle(fixture.scope, library.id, seriesId, 1L, seriesBundleFetchResponse(seriesId, version = 1L, itemCount = 1))
        var plan = SeriesBundleSyncPlan(emptyList(), emptyList(), mapOf(seriesId to 1L))
        fixture.transport.seriesSync = { LibrarySyncResult.Success(plan) }
        assertEquals(1, fixture.repository.syncSeriesLibrary(fixture.scope, library).seriesAccessor?.itemCount)

        plan = SeriesBundleSyncPlan(listOf(seriesId), emptyList(), mapOf(seriesId to 2L))
        fixture.transport.seriesFetches[seriesId] = LibrarySyncResult.Success(seriesBundleFetchResponse(seriesId, version = 2L, itemCount = 3))
        val state = fixture.repository.syncSeriesLibrary(fixture.scope, library)

        assertEquals(mapOf(seriesId to 2L), fixture.cache.cachedSeriesBundleVersions(fixture.scope, library.id))
        assertEquals(3, state.seriesAccessor?.itemCount)
        assertTrue(state.freshness is LibraryFreshness.Fresh)
    }

    @Test
    fun cachedMediaLookupResolvesNonSelectedLibrariesLikeTheDiskPathWithoutRereadingThem() = runTest {
        val fixture = Fixture()
        val firstMovies = movieLibrary()
        val secondMovies = movieLibrary(id = uuid(11).toString())
        val series = seriesLibrary()
        val scope = verifiedTestScope("http://ferrex.local/", fixture.scope.userId!!, listOf(firstMovies.id, secondMovies.id, series.id))
        // Both libraries hold the same movie id; lookups keep the first library in state order.
        fixture.cache.writeMovieBatch(scope, firstMovies.id, 1, 1L, movieBatchResponse(batchId = 1, version = 1L, movieCount = 2, titlePrefix = "First"))
        fixture.cache.writeMovieBatch(scope, secondMovies.id, 1, 1L, movieBatchResponse(batchId = 1, version = 1L, movieCount = 1, titlePrefix = "Second"))
        fixture.cache.writeLibraryList(scope, libraryListBytes(firstMovies, secondMovies, series))
        fixture.transport.seriesSync = { LibrarySyncResult.Success(SeriesBundleSyncPlan(emptyList(), emptyList(), emptyMap())) }
        fixture.repository.syncSeriesLibrary(scope, series, listOf(firstMovies, secondMovies, series))
        val movieId = uuid(100).toString()
        val key = CachedMediaLookupKey(CachedMediaType.Movie, movieId)
        val counters = fixture.cache.ioCounters
        val listingsBefore = counters.payloadListings.get()
        val mappedBefore = counters.payloadFilesMapped.get()

        val fromState = fixture.repository.resolveCachedMedia(scope, key)
        val variant = fixture.repository.resolveCachedMedia(scope, key.copy(id = "  ${movieId.uppercase()}\t"))
        val onlyInFirst = fixture.repository.resolveCachedMedia(scope, key.copy(id = uuid(101).toString()))
        val missing = fixture.repository.resolveCachedMedia(scope, key.copy(id = uuid(999).toString()))
        val wrongType = fixture.repository.resolveCachedMedia(scope, CachedMediaLookupKey(CachedMediaType.Series, movieId))

        assertEquals(listingsBefore, counters.payloadListings.get())
        assertEquals(mappedBefore, counters.payloadFilesMapped.get())
        val fromDisk = LibraryRepository(fixture.transport, LibraryDiskCache(fixture.cacheRoot)).resolveCachedMedia(scope, key)
        assertEquals("First 1-0", fromState?.title)
        assertEquals(fromDisk, fromState)
        assertEquals(fromState, variant)
        assertEquals("First 1-1", onlyInFirst?.title)
        assertNull(missing)
        assertNull(wrongType)

        fixture.repository.syncSeriesLibrary(scope, series, listOf(secondMovies, firstMovies, series))
        assertEquals("Second 1-0", fixture.repository.resolveCachedMedia(scope, key)?.title)

        val otherUser = verifiedTestScope("http://ferrex.local/", "user-${UUID.randomUUID()}", listOf(firstMovies.id, secondMovies.id, series.id))
        assertNull(fixture.repository.resolveCachedMedia(otherUser, key))
        assertNull(fixture.repository.resolveCachedMedia(scope, key))
        com.ferrex.android.core.contentaccess.ContentAccessAuthority.lapse()
        assertNull(fixture.repository.resolveCachedMedia(otherUser, key))
    }

    @Test
    fun seriesSyncPrunesDeletedBundlesAndKeepsExpectedManifestFreshOnlyWhenComplete() = runTest {
        val fixture = Fixture()
        val library = seriesLibrary()
        val first = uuid(190).toString()
        val second = uuid(191).toString()
        val deleted = uuid(192).toString()
        val added = uuid(193).toString()
        fixture.cache.writeSeriesBundle(fixture.scope, library.id, first, 1L, seriesBundleFetchResponse(first, version = 1L, itemCount = 1))
        fixture.cache.writeSeriesBundle(fixture.scope, library.id, second, 2L, seriesBundleFetchResponse(second, version = 2L, itemCount = 1))
        fixture.cache.writeSeriesBundle(fixture.scope, library.id, deleted, 9L, seriesBundleFetchResponse(deleted, version = 9L, itemCount = 1))
        val versions = mapOf(first to 1L, second to 2L, added to 3L)
        fixture.transport.seriesSync = { cached ->
            fixture.capturedSeriesVersions = cached
            LibrarySyncResult.Success(
                SeriesBundleSyncPlan(
                    staleSeriesIds = listOf(added),
                    deletedSeriesIds = listOf(deleted),
                    serverVersions = versions,
                ),
            )
        }
        fixture.transport.seriesFetches[added] = LibrarySyncResult.Success(seriesBundleFetchResponse(added, version = 3L, itemCount = 1))

        val state = fixture.repository.syncSeriesLibrary(fixture.scope, library)

        assertEquals(mapOf(first to 1L, second to 2L, deleted to 9L), fixture.capturedSeriesVersions)
        assertEquals(listOf(added), fixture.transport.requestedSeriesBundles)
        assertEquals(versions, fixture.cache.cachedSeriesBundleVersions(fixture.scope, library.id))
        assertEquals(listOf(added, first, second).sorted(), state.seriesAccessor?.seriesIds)
        assertTrue(state.freshness is LibraryFreshness.Fresh)
    }

    @Test
    fun corruptCachedSeriesBundleIsQuarantinedAndRebuiltDuringSync() = runTest {
        val fixture = Fixture()
        val library = seriesLibrary()
        val seriesId = uuid(210).toString()
        fixture.cache.writeSeriesBundle(fixture.scope, library.id, seriesId, 5L, byteArrayOf(1, 2, 3, 4, 5))
        fixture.transport.seriesSync = { cached ->
            fixture.capturedSeriesVersions = cached
            LibrarySyncResult.Success(
                SeriesBundleSyncPlan(
                    staleSeriesIds = emptyList(),
                    deletedSeriesIds = emptyList(),
                    serverVersions = mapOf(seriesId to 5L),
                ),
            )
        }
        fixture.transport.seriesFetches[seriesId] = LibrarySyncResult.Success(seriesBundleFetchResponse(seriesId, version = 5L, itemCount = 1))

        val state = fixture.repository.syncSeriesLibrary(fixture.scope, library)

        assertEquals(mapOf(seriesId to 5L), fixture.capturedSeriesVersions)
        assertEquals(listOf(seriesId), fixture.transport.requestedSeriesBundles)
        assertEquals(1, fixture.cache.quarantinedFiles(fixture.scope).size)
        assertEquals(mapOf(seriesId to 5L), fixture.cache.cachedSeriesBundleVersions(fixture.scope, library.id))
        assertEquals(listOf(seriesId), state.seriesAccessor?.seriesIds)
        assertTrue(state.freshness is LibraryFreshness.Fresh)
    }

    @Test
    fun seriesSyncKeepsCachedGridMountedWhileBackgroundRepairRuns() = runTest {
        val fixture = Fixture(StandardTestDispatcher(testScheduler))
        val library = seriesLibrary()
        val seriesId = uuid(230).toString()
        fixture.cache.writeSeriesBundle(fixture.scope, library.id, seriesId, 5L, seriesBundleFetchResponse(seriesId, version = 5L, itemCount = 1))
        val releaseSync = CompletableDeferred<Unit>()
        fixture.transport.seriesSync = { cached ->
            fixture.capturedSeriesVersions = cached
            releaseSync.await()
            LibrarySyncResult.Success(
                SeriesBundleSyncPlan(
                    staleSeriesIds = emptyList(),
                    deletedSeriesIds = emptyList(),
                    serverVersions = mapOf(seriesId to 5L),
                ),
            )
        }

        val syncing = async { fixture.repository.syncSeriesLibrary(fixture.scope, library) }
        runCurrent()

        val syncingState = fixture.repository.state.value
        assertTrue(syncingState.freshness is LibraryFreshness.Syncing)
        assertEquals(listOf(seriesId), syncingState.seriesAccessor?.seriesIds)
        assertEquals(mapOf(seriesId to 5L), fixture.capturedSeriesVersions)

        releaseSync.complete(Unit)
        val finalState = syncing.await()

        assertEquals(listOf(seriesId), finalState.seriesAccessor?.seriesIds)
        assertTrue(finalState.freshness is LibraryFreshness.Fresh)
    }

    @Test
    fun concurrentRepositoryJobsCoalescePerScopeLibrary() = runTest {
        val fixture = Fixture(StandardTestDispatcher(testScheduler))
        val library = seriesLibrary()
        val releaseSync = CompletableDeferred<Unit>()
        var syncCalls = 0
        fixture.transport.seriesSync = {
            syncCalls += 1
            releaseSync.await()
            LibrarySyncResult.Success(
                SeriesBundleSyncPlan(
                    staleSeriesIds = emptyList(),
                    deletedSeriesIds = emptyList(),
                    serverVersions = emptyMap(),
                ),
            )
        }

        val first = async { fixture.repository.syncSeriesLibrary(fixture.scope, library) }
        val second = async { fixture.repository.syncSeriesLibrary(fixture.scope, library) }
        runCurrent()
        assertEquals(1, syncCalls)

        releaseSync.complete(Unit)
        val states = awaitAll(first, second)

        assertEquals(1, syncCalls)
        assertTrue(states.all { it.freshness == LibraryFreshness.Empty })
    }

    @Test
    fun cacheScopesSeparateAuthenticatedUsersOnTheSameServer() {
        val root = temporaryFolder.newFolder("cache")
        val cache = LibraryDiskCache(root)
        val server = "HTTP://Ferrex.Local/"
        val library = movieLibrary()
        val scopeA = verifiedTestScope(server, "user-a", listOf(library.id))
        cache.writeMovieBatch(scopeA, library.id, 1, 1L, movieBatchResponse(batchId = 1, version = 1L, movieCount = 1))
        val scopeB = verifiedTestScope("http://ferrex.local", "user-b", listOf(library.id))
        cache.writeMovieBatch(scopeB, library.id, 1, 2L, movieBatchResponse(batchId = 1, version = 2L, movieCount = 1))
        assertTrue(cache.clearSelectedLibrary(scopeA, library.id).complete)

        assertTrue(cache.cachedMovieBatchVersions(scopeA, library.id).isEmpty())
        assertEquals(mapOf(1 to 2L), cache.cachedMovieBatchVersions(scopeB, library.id))
        assertFalse(scopeA.directoryName == scopeB.directoryName)
    }

    @Test
    fun selectedAndAllCacheClearStayInsideCurrentScope() {
        val root = temporaryFolder.newFolder("cache")
        val cache = LibraryDiskCache(root)
        val firstLibrary = movieLibrary(id = uuid(60).toString())
        val secondLibrary = movieLibrary(id = uuid(61).toString())
        val grants = listOf(firstLibrary.id, secondLibrary.id)
        var scopeA = verifiedTestScope("http://ferrex.local", "user-a", grants)

        cache.writeMovieBatch(scopeA, firstLibrary.id, 1, 1L, movieBatchResponse(batchId = 1, version = 1L, movieCount = 1))
        cache.writeMovieBatch(scopeA, secondLibrary.id, 2, 1L, movieBatchResponse(batchId = 2, version = 1L, movieCount = 1))
        var scopeB = verifiedTestScope("http://other.local", "user-a", grants)
        cache.writeMovieBatch(scopeB, firstLibrary.id, 1, 1L, movieBatchResponse(batchId = 1, version = 1L, movieCount = 1))
        scopeA = verifiedTestScope("http://ferrex.local", "user-a", grants)
        val imageMetadata = cache.debugScopeDir(scopeA).resolve("images/manifest.properties")
        imageMetadata.parentFile?.mkdirs()
        imageMetadata.writeText("image=true")
        val searchMetadata = cache.debugScopeDir(scopeA).resolve("search/index.properties")
        searchMetadata.parentFile?.mkdirs()
        searchMetadata.writeText("search=true")

        assertTrue(cache.clearSelectedLibrary(scopeA, firstLibrary.id).complete)

        assertTrue(cache.cachedMovieBatchVersions(scopeA, firstLibrary.id).isEmpty())
        assertEquals(mapOf(2 to 1L), cache.cachedMovieBatchVersions(scopeA, secondLibrary.id))
        assertTrue(imageMetadata.exists())
        assertTrue(searchMetadata.exists())

        assertTrue(cache.clearAllForScope(scopeA).rechecked().complete)

        assertTrue(cache.cachedMovieBatchVersions(scopeA, secondLibrary.id).isEmpty())
        assertFalse(imageMetadata.exists())
        assertFalse(searchMetadata.exists())
        scopeB = verifiedTestScope("http://other.local", "user-a", grants)
        assertEquals(mapOf(1 to 1L), cache.cachedMovieBatchVersions(scopeB, firstLibrary.id))
    }

    @Test
    fun failedLibraryDeletionKeepsItsRealFailureAndDoesNotPublishEmptySuccess() = runTest {
        val fixture = Fixture()
        val library = movieLibrary()
        fixture.cache.writeMovieBatch(fixture.scope, library.id, 1, 1L, movieBatchResponse(1, 1L, 1))
        val before = fixture.repository.syncMovieLibrary(fixture.scope, library)
        val batches = fixture.cache.debugScopeDir(fixture.scope).walkTopDown().first { it.isDirectory && it.name == "batches" }
        assertTrue(batches.setWritable(false))
        try {
            assertFalse(batches.canWrite())
            val result = fixture.repository.clearSelectedCache(fixture.scope, library.id)
            assertFalse(result.complete)
            assertTrue(result.failedDeletes > 0)
            assertTrue(batches.listFiles().orEmpty().any { it.isFile })
            assertSame(before, fixture.repository.state.value)
        } finally {
            assertTrue(batches.setWritable(true))
        }
        assertTrue(fixture.repository.clearSelectedCache(fixture.scope, library.id).complete)
        assertEquals(LibraryFreshness.Empty, fixture.repository.state.value.freshness)
    }

    @Test
    fun clearReadbackRejectsPayloadRepopulatedDuringTheExistingImageReset() = runTest {
        val fixture = Fixture()
        val library = movieLibrary()
        fixture.cache.writeMovieBatch(fixture.scope, library.id, 1, 1L, movieBatchResponse(1, 1L, 1))
        val repository = LibraryRepository(fixture.transport, fixture.cache, imageCacheClearer = object : ImageCacheClearer {
            override fun clearSelectedImages(scope: ServerCacheScope, keys: Collection<ImageRequestKey>): CacheClearReadback {
                fixture.cache.writeMovieBatch(scope, library.id, 2, 2L, movieBatchResponse(2, 2L, 1))
                return CacheClearReadback(scope)
            }
            override fun clearAllImages(scope: ServerCacheScope): CacheClearReadback = CacheClearReadback(scope)
        })
        val before = repository.syncMovieLibrary(fixture.scope, library)
        val result = repository.clearSelectedCache(fixture.scope, library.id)
        assertFalse(result.complete)
        assertTrue(result.remainingTargets > 0)
        assertEquals(mapOf(2 to 2L), fixture.cache.cachedMovieBatchVersions(fixture.scope, library.id))
        assertSame(before, repository.state.value)
    }

    @Test
    fun obsoleteClearCannotDeleteThePreviousUsersCachedFiles() {
        val fixture = Fixture()
        val library = movieLibrary()
        fixture.cache.writeMovieBatch(fixture.scope, library.id, 1, 1L, movieBatchResponse(1, 1L, 1))
        val file = fixture.cache.debugScopeDir(fixture.scope).walkTopDown().first { it.extension == "fb" }
        val before = file.readBytes()
        verifiedTestScope("http://ferrex.local", "different-user", listOf(library.id))
        assertTrue(fixture.repository.clearSelectedCache(fixture.scope, library.id).rejected)
        assertTrue(fixture.repository.clearAllCache(fixture.scope).rejected)
        assertTrue(file.exists())
        assertTrue(before.contentEquals(file.readBytes()))
    }

    @Test
    fun inaccessibleCacheTargetCannotBeReportedAbsentByTheClearReadback() {
        val fixture = Fixture()
        val library = movieLibrary()
        fixture.cache.writeMovieBatch(fixture.scope, library.id, 1, 1L, movieBatchResponse(1, 1L, 1))
        val libraries = fixture.cache.debugScopeDir(fixture.scope).resolve("libraries")
        assertTrue(libraries.setExecutable(false))
        try {
            assertFalse(libraries.canExecute())
            val result = fixture.repository.clearSelectedCache(fixture.scope, library.id)
            assertFalse(result.complete)
            assertTrue(result.remainingTargets > 0)
        } finally {
            assertTrue(libraries.setExecutable(true))
        }
        assertFalse(fixture.cache.cachedMovieBatchVersions(fixture.scope, library.id).isEmpty())
    }

    @Test
    fun corruptCachedMoviePayloadIsQuarantinedAndReportedAsRebuildable() = runTest {
        val fixture = Fixture()
        val library = movieLibrary()
        fixture.cache.writeMovieBatch(fixture.scope, library.id, 1, 1L, byteArrayOf(1, 2, 3, 4, 5))
        fixture.transport.movieSync = { LibrarySyncResult.Failure(LibrarySyncFailure.Network("offline")) }

        val state = fixture.repository.syncMovieLibrary(fixture.scope, library)

        assertTrue(state.freshness is LibraryFreshness.CorruptRebuilding)
        assertEquals(1, fixture.cache.quarantinedFiles(fixture.scope).size)
        assertTrue(fixture.cache.cachedMovieBatchVersions(fixture.scope, library.id).isEmpty())
    }

    @Test
    fun offlineFailureUsesStaleCacheAndWritesStaleMetadata() = runTest {
        val fixture = Fixture()
        val library = movieLibrary()
        fixture.cache.writeMovieBatch(fixture.scope, library.id, 1, 1L, movieBatchResponse(batchId = 1, version = 1L, movieCount = 1))
        fixture.transport.movieSync = { LibrarySyncResult.Failure(LibrarySyncFailure.Network("offline")) }

        val state = fixture.repository.syncMovieLibrary(fixture.scope, library)

        assertTrue(state.freshness is LibraryFreshness.StaleOffline)
        assertEquals(1, state.movieAccessor?.movieCount)
        assertTrue(fixture.cache.staleOfflineMetadataExists(fixture.scope))
    }

    @Test
    fun flatBufferRequestBuildersUseCurrentSeriesUuidSchema() {
        val seriesId = uuid(90).toString()

        val syncRequest = SeriesBundleSyncRequest.getRootAsSeriesBundleSyncRequest(
            LibraryFlatBuffers.buildSeriesBundleSyncRequest(mapOf(seriesId to 77L)).wrap(),
        )
        val version = syncRequest.cachedVersions(0)!!
        assertEquals(seriesId, version.seriesId.toUuidString())
        assertEquals(77L, version.version.toLong())

        val fetchRequest = SeriesBundleFetchRequest.getRootAsSeriesBundleFetchRequest(
            LibraryFlatBuffers.buildSeriesBundleFetchRequest(listOf(seriesId)).wrap(),
        )
        assertEquals(seriesId, fetchRequest.seriesIds(0)?.toUuidString())
    }

    @Test
    fun retryClassificationIsExact() {
        assertEquals(RetryClassification.Retryable, LibrarySyncFailure.Network("offline").classification)
        assertEquals(RetryClassification.Retryable, LibrarySyncFailure.Http(503, "unavailable").classification)
        assertEquals(RetryClassification.Retryable, LibrarySyncFailure.Http(429, "slow down").classification)
        assertEquals(RetryClassification.AuthRequired, LibrarySyncFailure.Http(401, "unauthorized").classification)
        assertEquals(RetryClassification.NotFound, LibrarySyncFailure.Http(404, "missing").classification)
        assertEquals(RetryClassification.NotRetryable, LibrarySyncFailure.Http(400, "bad request").classification)
        assertEquals(RetryClassification.InvalidResponse, LibrarySyncFailure.EmptyBody.classification)
        assertEquals(RetryClassification.InvalidResponse, LibrarySyncFailure.Parse("bad flatbuffer").classification)
    }

    private inner class Fixture(ioDispatcher: CoroutineDispatcher = Dispatchers.IO) {
        val cacheRoot = temporaryFolder.newFolder("cache-${System.nanoTime()}")
        val cache = LibraryDiskCache(cacheRoot)
        // A fresh account per fixture: ContentAccessAuthority remembers the newest revision it admitted
        // per account, so a test that renews its grant must not fence later fixtures' revision-1 grants.
        val scope = verifiedTestScope("http://ferrex.local/", "user-${UUID.randomUUID()}", listOf(movieLibrary().id, seriesLibrary().id))
        val transport = FakeLibrarySyncTransport()
        val repository = LibraryRepository(transport, cache, ioDispatcher)
        var capturedMovieVersions: Map<Int, Long> = emptyMap()
        var capturedSeriesVersions: Map<String, Long> = emptyMap()
    }

    private class FakeLibrarySyncTransport : LibrarySyncTransport {
        val movieFetches = mutableMapOf<Int, LibrarySyncResult<ByteArray>>()
        val seriesFetches = mutableMapOf<String, LibrarySyncResult<ByteArray>>()
        val seriesChunkFetches = mutableMapOf<List<String>, LibrarySyncResult<ByteArray>>()
        val requestedMovieBatches = mutableListOf<Int>()
        val requestedSeriesBundles = mutableListOf<String>()
        val requestedSeriesBundleChunks = mutableListOf<List<String>>()
        var libraries: LibrarySyncResult<ByteArray> = LibrarySyncResult.Failure(LibrarySyncFailure.Network("not configured"))
        var movieSync: (Map<Int, Long>) -> LibrarySyncResult<MovieBatchSyncPlan> = {
            LibrarySyncResult.Failure(LibrarySyncFailure.Network("not configured"))
        }
        var seriesChunkFetch: (suspend (List<String>) -> LibrarySyncResult<ByteArray>)? = null
        var seriesSync: suspend (Map<String, Long>) -> LibrarySyncResult<SeriesBundleSyncPlan> = {
            LibrarySyncResult.Failure(LibrarySyncFailure.Network("not configured"))
        }

        override suspend fun fetchLibraries(): LibrarySyncResult<ByteArray> = libraries

        override suspend fun syncMovieBatches(libraryId: String, cachedVersions: Map<Int, Long>): LibrarySyncResult<MovieBatchSyncPlan> =
            movieSync(cachedVersions)

        override suspend fun fetchMovieBatch(libraryId: String, batchId: Int): LibrarySyncResult<ByteArray> {
            requestedMovieBatches += batchId
            return movieFetches[batchId] ?: LibrarySyncResult.Failure(LibrarySyncFailure.Network("missing batch"))
        }

        override suspend fun syncSeriesBundles(libraryId: String, cachedVersions: Map<String, Long>): LibrarySyncResult<SeriesBundleSyncPlan> =
            seriesSync(cachedVersions)

        override suspend fun fetchSeriesBundles(libraryId: String, seriesIds: List<String>): LibrarySyncResult<ByteArray> {
            requestedSeriesBundleChunks += seriesIds
            requestedSeriesBundles += seriesIds
            seriesChunkFetch?.let { return it(seriesIds) }
            seriesChunkFetches[seriesIds]?.let { return it }
            if (seriesIds.size == 1) {
                return seriesFetches[seriesIds.single()] ?: LibrarySyncResult.Failure(LibrarySyncFailure.Network("missing bundle"))
            }
            return LibrarySyncResult.Failure(LibrarySyncFailure.Network("missing bundle chunk"))
        }
    }

    private companion object {
        private fun movieLibrary(id: String = uuid(10).toString()) = LibraryInfo(id, "Movies", LibraryKind.Movies)

        private fun seriesLibrary(id: String = uuid(20).toString()) = LibraryInfo(id, "Series", LibraryKind.Series)

        private fun uuid(seed: Int): UUID = UUID(0x018f5f8d00007000L + seed, 0x8000000000000000UL.toLong() + seed)

        private fun ByteArray.wrap() = java.nio.ByteBuffer.wrap(this).order(java.nio.ByteOrder.LITTLE_ENDIAN)

        private fun movieBatchResponse(batchId: Int, version: Long, movieCount: Int, titlePrefix: String = "Movie"): ByteArray {
            val builder = FlatBufferBuilder(512)
            val mediaOffsets = (0 until movieCount).map { index ->
                val title = builder.createString("$titlePrefix $batchId-$index")
                MovieReference.startMovieReference(builder)
                MovieReference.addBatchId(builder, batchId.toUInt())
                MovieReference.addTitle(builder, title)
                MovieReference.addLibraryId(builder, uuid(10).toFlatBufferUuid(builder))
                MovieReference.addId(builder, uuid(batchId * 100 + index).toFlatBufferUuid(builder))
                val movie = MovieReference.endMovieReference(builder)
                Media.createMedia(builder, MediaVariant.MovieReference, movie)
            }.toIntArray()
            val items = MediaBatchData.createItemsVector(builder, mediaOffsets)
            val batch = MediaBatchData.createMediaBatchData(builder, batchId.toUInt(), version.toULong(), items)
            val batches = BatchFetchResponse.createBatchesVector(builder, intArrayOf(batch))
            val root = BatchFetchResponse.createBatchFetchResponse(builder, batches)
            builder.finish(root)
            return builder.sizedByteArray()
        }

        private fun singleSeriesBundleRoot(seriesId: String, version: Long, itemCount: Int): ByteArray {
            val builder = FlatBufferBuilder(512)
            val media = seriesMediaOffsets(builder, seriesId, itemCount)
            val items = SeriesBundleData.createItemsVector(builder, media)
            SeriesBundleData.startSeriesBundleData(builder)
            SeriesBundleData.addVersion(builder, version.toULong())
            SeriesBundleData.addItems(builder, items)
            SeriesBundleData.addSeriesId(builder, UUID.fromString(seriesId).toFlatBufferUuid(builder))
            val root = SeriesBundleData.endSeriesBundleData(builder)
            builder.finish(root)
            return builder.sizedByteArray()
        }

        private fun queueEpisodeBundle(library:String,series:String,season:String,episodes:List<String>):ByteArray {
            val b=FlatBufferBuilder(2048);val title=b.createString("Queue series")
            SeriesReference.startSeriesReference(b);SeriesReference.addTitle(b,title)
            SeriesReference.addLibraryId(b,UUID.fromString(library).toFlatBufferUuid(b));SeriesReference.addId(b,UUID.fromString(series).toFlatBufferUuid(b))
            val parent=Media.createMedia(b,MediaVariant.SeriesReference,SeriesReference.endSeriesReference(b))
            ferrex.media.SeasonReference.startSeasonReference(b);ferrex.media.SeasonReference.addSeasonNumber(b,1u)
            ferrex.media.SeasonReference.addLibraryId(b,UUID.fromString(library).toFlatBufferUuid(b));ferrex.media.SeasonReference.addSeriesId(b,UUID.fromString(series).toFlatBufferUuid(b))
            ferrex.media.SeasonReference.addId(b,UUID.fromString(season).toFlatBufferUuid(b))
            val seasonMedia=Media.createMedia(b,MediaVariant.SeasonReference,ferrex.media.SeasonReference.endSeasonReference(b))
            val episodeMedia=episodes.mapIndexed {index,id ->
                val name=b.createString("Episode ${index+1}")
                ferrex.details.EpisodeDetails.startEpisodeDetails(b);ferrex.details.EpisodeDetails.addName(b,name)
                val details=ferrex.details.EpisodeDetails.endEpisodeDetails(b)
                val filename=b.createString("episode-${index+1}.mkv")
                ferrex.files.MediaFile.startMediaFile(b);ferrex.files.MediaFile.addFilename(b,filename)
                ferrex.files.MediaFile.addId(b,uuid(143+index).toFlatBufferUuid(b))
                val file=ferrex.files.MediaFile.endMediaFile(b)
                ferrex.media.EpisodeReference.startEpisodeReference(b);ferrex.media.EpisodeReference.addDetails(b,details);ferrex.media.EpisodeReference.addFile(b,file)
                ferrex.media.EpisodeReference.addSeasonNumber(b,1u);ferrex.media.EpisodeReference.addEpisodeNumber(b,(index+1).toUShort())
                ferrex.media.EpisodeReference.addLibraryId(b,UUID.fromString(library).toFlatBufferUuid(b));ferrex.media.EpisodeReference.addSeriesId(b,UUID.fromString(series).toFlatBufferUuid(b))
                ferrex.media.EpisodeReference.addSeasonId(b,UUID.fromString(season).toFlatBufferUuid(b));ferrex.media.EpisodeReference.addId(b,UUID.fromString(id).toFlatBufferUuid(b))
                Media.createMedia(b,MediaVariant.EpisodeReference,ferrex.media.EpisodeReference.endEpisodeReference(b))
            }
            val items=SeriesBundleData.createItemsVector(b,(listOf(parent,seasonMedia)+episodeMedia).toIntArray())
            SeriesBundleData.startSeriesBundleData(b);SeriesBundleData.addItems(b,items);SeriesBundleData.addVersion(b,1uL)
            SeriesBundleData.addSeriesId(b,UUID.fromString(series).toFlatBufferUuid(b));b.finish(SeriesBundleData.endSeriesBundleData(b))
            return b.sizedByteArray()
        }

        private data class SeriesBundleSpec(val seriesId: String, val version: Long, val itemCount: Int)

        private fun seriesBundleFetchResponse(seriesId: String, version: Long, itemCount: Int): ByteArray =
            seriesBundleFetchResponse(listOf(SeriesBundleSpec(seriesId, version, itemCount)))

        private fun seriesBundleFetchResponse(specs: List<SeriesBundleSpec>): ByteArray {
            val builder = FlatBufferBuilder(512 * specs.size.coerceAtLeast(1))
            val bundleOffsets = specs.map { spec ->
                val media = seriesMediaOffsets(builder, spec.seriesId, spec.itemCount)
                val items = SeriesBundleData.createItemsVector(builder, media)
                SeriesBundleData.startSeriesBundleData(builder)
                SeriesBundleData.addVersion(builder, spec.version.toULong())
                SeriesBundleData.addItems(builder, items)
                SeriesBundleData.addSeriesId(builder, UUID.fromString(spec.seriesId).toFlatBufferUuid(builder))
                SeriesBundleData.endSeriesBundleData(builder)
            }.toIntArray()
            val bundles = SeriesBundleFetchResponse.createBundlesVector(builder, bundleOffsets)
            val root = SeriesBundleFetchResponse.createSeriesBundleFetchResponse(builder, bundles)
            builder.finish(root)
            return builder.sizedByteArray()
        }

        private fun seriesMediaOffsets(builder: FlatBufferBuilder, seriesId: String, itemCount: Int): IntArray =
            (0 until itemCount).map { index ->
                val title = builder.createString("Series $index")
                SeriesReference.startSeriesReference(builder)
                SeriesReference.addTitle(builder, title)
                SeriesReference.addLibraryId(builder, uuid(20).toFlatBufferUuid(builder))
                SeriesReference.addId(builder, UUID.fromString(seriesId).toFlatBufferUuid(builder))
                val series = SeriesReference.endSeriesReference(builder)
                Media.createMedia(builder, MediaVariant.SeriesReference, series)
            }.toIntArray()

        @Suppress("unused")
        private fun libraryListBytes(vararg libraries: LibraryInfo): ByteArray {
            val builder = FlatBufferBuilder(256)
            val offsets = libraries.map { info ->
                val name = builder.createString(info.name)
                Library.startLibrary(builder)
                Library.addName(builder, name)
                Library.addLibraryType(builder, if (info.kind == LibraryKind.Series) LibraryType.Series else LibraryType.Movies)
                Library.addId(builder, UUID.fromString(info.id).toFlatBufferUuid(builder))
                Library.endLibrary(builder)
            }.toIntArray()
            val items = LibraryList.createItemsVector(builder, offsets)
            val root = LibraryList.createLibraryList(builder, items)
            builder.finish(root)
            return builder.sizedByteArray()
        }
    }
}
