package com.ferrex.android.core.channels

import com.ferrex.android.core.contentaccess.lapse

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.seriesFixtureBundle
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.library.*
import java.nio.ByteBuffer
import kotlin.coroutines.ContinuationInterceptor
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Test

private val noSeriesCollectionReads = object : CollectionTransport {
    override suspend fun destinations(authority: CollectionAuthority): ApiResult<List<CollectionSummary>> = error("No collection directory read")
    override suspend fun snapshot(authority: CollectionAuthority, collectionId: String): ApiResult<CollectionSnapshot> = error("No membership read")
    override suspend fun add(authority: CollectionAuthority, collectionId: String, request: CollectionAddRequest): ApiResult<CollectionAddResponse> = error("No write")
    override suspend fun remove(authority: CollectionAuthority, collectionId: String, request: CollectionRemoveRequest): ApiResult<CollectionRemoveResponse> = error("No write")
}

@OptIn(ExperimentalCoroutinesApi::class)
private class SeriesCatalogRig(scheduler: TestCoroutineScheduler) {
    val library = LibraryInfo(CH_SOURCE, "Series", LibraryKind.Series)
    private val original = channelBinding()
    val scope = verifiedTestScope(original.origin, original.route.identity.accountId, listOf(library.id))
    var active = admitted(scope)
    var state = LibraryRepositoryState(scope, listOf(library), selectedLibraryId = library.id)
    val io = StandardTestDispatcher(scheduler, "series-source-io")
    var preparations = 0
    var prepare: suspend (ChannelBinding, String) -> ChannelResult<LibraryRepositoryState> = { _, _ -> channelLocalFailure("not_prepared") }
    val reader = ReadOnlyChannelSources(noSeriesCollectionReads, { state }, { it == active }, io,
        prepareSeries = { binding, id ->
            preparations++
            assertSame(io, currentCoroutineContext()[ContinuationInterceptor])
            assertEquals(active, binding); assertEquals(library.id, id)
            prepare(binding, id)
        }, preparationTimeoutMillis = 1_000)
    val query = ChannelSourceQuery(ChannelSourceCatalogKind.Series, library.id, limit = 1)
    fun admitted(scope: ServerCacheScope): ChannelBinding {
        val grant = requireNotNull(ContentAccessAuthority.state.value.snapshot)
        return original.copy(route = original.route.copy(grantKey = scope.authorizationKey!!, epoch = scope.authorizationEpoch,
            permittedLibraries = setOf(library.id)), policyRevision = grant.policyRevision, corpusRevision = grant.corpusRevision)
    }
    fun populate(ids: List<String>): LibraryRepositoryState {
        val accessor = SeriesLibraryAccessor(LibraryFlatBuffers.parseSeriesPayload(ByteBuffer.wrap(seriesFixtureBundle(library.id, ids))).getOrThrow())
        state = state.copy(seriesAccessor = accessor, seriesLibraries = listOf(CachedSeriesLibrary(library, accessor)),
            freshness = LibraryFreshness.Fresh(ids.size, 1))
        return state
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class ChannelSourceCatalogTest {
    @After fun revoke() { ContentAccessAuthority.lapse() }

    @Test fun missingResidentCatalogueWaitsForItsIoOwnerThenPagesWithoutReloadingAndInvalidatesOnNewState() = runTest {
        val rig = SeriesCatalogRig(testScheduler)
        val ready = CompletableDeferred<Unit>()
        rig.prepare = { _, _ -> ready.await(); ChannelResult.Success(rig.populate(listOf(CH_MEDIA, CH_TURN, CH_OPERATION))) }
        val pending = async { rig.reader.read(rig.active, rig.query) }
        runCurrent()
        assertFalse(pending.isCompleted); assertEquals(1, rig.preparations)
        ready.complete(Unit)
        val first = (pending.await() as ChannelResult.Success).value
        assertEquals(ChannelSourceCoverage.CachedOnly, first.coverage)
        assertEquals(3, first.matchingCount); assertEquals(1, first.items.size); assertEquals(1, first.nextOffset)
        val rest = (rig.reader.read(rig.active, rig.query.copy(offset = 1, limit = 2)) as ChannelResult.Success).value
        assertEquals(setOf(CH_MEDIA, CH_TURN, CH_OPERATION), (first.items + rest.items).map { (it.reference as PersonalSource.Series).media_id.id }.toSet())
        assertEquals(1, rig.preparations)
        rig.populate(listOf(CH_VIEWING))
        val changed = (rig.reader.read(rig.active, rig.query) as ChannelResult.Success).value
        assertEquals(CH_VIEWING, (changed.items.single().reference as PersonalSource.Series).media_id.id)
        assertEquals(1, rig.preparations)
    }

    @Test fun timedOutOrFailedPreparationIsNotAnEmptyCatalogueButConfirmedEmptyIsMemoized() = runTest {
        val rig = SeriesCatalogRig(testScheduler)
        rig.prepare = { _, _ -> awaitCancellation() }
        val pending = async { rig.reader.read(rig.active, rig.query) }
        runCurrent(); advanceTimeBy(1_000); runCurrent()
        assertEquals("channel_source_cache_loading_timeout", (pending.await() as ChannelResult.Failure).error.code)
        rig.prepare = { _, _ ->
            rig.state = rig.state.copy(freshness = LibraryFreshness.ErrorRetryable("Could not load", RetryClassification.Retryable))
            ChannelResult.Success(rig.state)
        }
        assertEquals("channel_source_cache_unavailable", (rig.reader.read(rig.active, rig.query) as ChannelResult.Failure).error.code)
        rig.prepare = { _, _ -> rig.state = rig.state.copy(freshness = LibraryFreshness.Empty); ChannelResult.Success(rig.state) }
        val empty = (rig.reader.read(rig.active, rig.query) as ChannelResult.Success).value
        assertTrue(empty.items.isEmpty()); assertEquals(0, empty.matchingCount)
        assertEquals(3, rig.preparations)
        assertTrue(rig.reader.read(rig.active, rig.query.copy(text = "nothing")) is ChannelResult.Success)
        assertEquals(3, rig.preparations)
    }

    @Test fun cancelingPreparationReleasesTheReaderWithoutPublishingAnEmptyPageOrPoisoningTheNextRead() = runTest {
        val rig = SeriesCatalogRig(testScheduler)
        var canceled = false
        rig.prepare = { _, _ -> try { awaitCancellation() } finally { canceled = true } }
        val pending = async { rig.reader.read(rig.active, rig.query) }
        runCurrent(); pending.cancelAndJoin()
        assertTrue(canceled); assertTrue(pending.isCancelled)
        rig.prepare = { _, _ -> ChannelResult.Success(rig.populate(listOf(CH_MEDIA))) }
        val retry = (rig.reader.read(rig.active, rig.query) as ChannelResult.Success).value
        assertEquals(CH_MEDIA, (retry.items.single().reference as PersonalSource.Series).media_id.id)
    }

    @Test fun sameNamespaceEpochReplacementRejectsLatePreparedMetadataAndCannotReuseOldOptions() = runTest {
        val rig = SeriesCatalogRig(testScheduler)
        val release = CompletableDeferred<Unit>()
        val old = rig.active
        rig.prepare = { _, _ -> release.await(); ChannelResult.Success(rig.state) }
        val pending = async { rig.reader.read(old, rig.query) }
        runCurrent()
        // Re-verifying the same grant preserves its epoch; revoke it to replace this visit.
        ContentAccessAuthority.lapse()
        val next = verifiedTestScope(old.origin, old.route.identity.accountId, listOf(rig.library.id))
        assertEquals(rig.scope.directoryName, next.directoryName)
        assertNotEquals(rig.scope.authorizationEpoch, next.authorizationEpoch)
        rig.active = rig.admitted(next)
        rig.state = rig.state.copy(scope = next)
        rig.populate(listOf(CH_VIEWING))
        release.complete(Unit)
        assertEquals("channel_authority_changed", (pending.await() as ChannelResult.Failure).error.code)
        val admitted = (rig.reader.read(rig.active, rig.query) as ChannelResult.Success).value
        assertEquals(CH_VIEWING, (admitted.items.single().reference as PersonalSource.Series).media_id.id)
        assertTrue(rig.reader.read(old, rig.query) is ChannelResult.Failure)
    }
}
