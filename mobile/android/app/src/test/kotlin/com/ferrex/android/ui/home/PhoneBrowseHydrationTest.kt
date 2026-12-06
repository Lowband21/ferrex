package com.ferrex.android.ui.home

import com.ferrex.android.core.contentaccess.lapse

import android.app.Application
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.library.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Real query-owner recomposition and controllers; the index and summary transports are controlled. */
@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
@OptIn(ExperimentalCoroutinesApi::class)
class PhoneBrowseHydrationTest {
    private val adventure = LibraryBrowseQuery(BrowseSortField.Runtime, BrowseSortDirection.Ascending, genres = listOf("adventure"))

    @After fun revokeFixtureAuthority() { ContentAccessAuthority.lapse() }

    @Test fun completeIndexWithOneMissingCachedMovieAppliesAndHydratesWithoutChangingMembershipOrCache() = runTest {
        Fixture(this).use { f ->
            f.start()
            val cache = f.movieCache!!
            assertNull(cache.accessor.movieById(indexMovie(6)))
            assertNotNull(f.ui.admittedOrder)
            assertEquals(listOf(3, 6, 5, 4).map(::indexMovie), f.ui.cards.map { it.route.mediaId })
            f.ui.controls!!.editDraft(adventure); f.ui.controls!!.apply(); f.drain()
            val order = f.ui.admittedOrder!!
            val keys = f.ui.cards.map { it.stableKey }
            assertEquals(adventure, f.ui.state.applied)
            assertNull(f.ui.state.error)
            assertEquals(4, order.counts.matched)
            f.ui.loadVisible(listOf(keys[1])); f.drain()
            assertEquals("Current ${indexMovie(6)}", f.ui.cards[1].title)
            assertEquals(keys, f.ui.cards.map { it.stableKey })
            assertSame(order, f.ui.admittedOrder)
            assertSame(cache.accessor, f.movieCache!!.accessor)
            assertNull(cache.accessor.movieById(indexMovie(6)))
            assertEquals(2, f.transport.requests.size)
            assertEquals(1, f.resolver.reads.size)
        }
    }

    @Test fun cacheReplacementDuringApplyCannotSupersedeTheQueryOrLaterDraftAndBackDoesNotReadAgain() = runTest {
        Fixture(this).use { f ->
            f.start()
            val release = f.gate()
            f.transport.read = { b, request ->
                if (request.filters.genres.isNotEmpty()) release.await()
                LibraryIndexResult.Success(response(b, request))
            }
            f.ui.controls!!.editDraft(adventure)
            val pending = async { f.ui.controls!!.apply() }; f.drain()
            assertTrue(f.ui.state.loading)
            f.movieCache = index039Library(); f.drain()
            f.ui.controls!!.editDraft(adventure.copy(search = "later draft")); f.drain()
            assertEquals(2, f.transport.requests.size)
            release.complete(Unit); pending.await(); f.drain()
            val accepted = f.ui.admittedOrder!!
            assertEquals(adventure, f.ui.state.applied)
            assertEquals("later draft", f.ui.state.draft.search)
            f.visible = false; f.drain(); f.visible = true; f.drain()
            assertSame(accepted, f.ui.admittedOrder)
            assertEquals(2, f.transport.requests.size)
        }
    }

    @Test fun lateSummaryFromPreviousQueryCannotReplaceTheNewQueryPresentation() = runTest {
        Fixture(this).use { f ->
            f.start()
            val release = f.gate()
            var first = true
            f.resolver.respond = { ids ->
                if (first) { first = false; withContext(NonCancellable) { release.await() }; summaries(ids, "Old") }
                else summaries(ids, "New")
            }
            val oldRead = async { f.ui.loadVisible(emptyList()) }; f.drain()
            f.ui.controls!!.editDraft(adventure); f.ui.controls!!.apply(); f.drain()
            f.ui.loadVisible(emptyList()); f.drain()
            val accepted = f.ui.admittedOrder!!
            val cards = f.ui.cards
            release.complete(Unit); oldRead.await(); f.drain()
            assertSame(accepted, f.ui.admittedOrder)
            assertEquals(cards, f.ui.cards)
            assertTrue(f.ui.cards.all { it.title.startsWith("New ") })
            assertEquals(adventure, f.ui.state.applied)
        }
    }

    @Test fun replacementAccountCannotUseTheOldCacheOrLateSummaries() = runTest {
        Fixture(this).use { f ->
            f.start()
            val release = f.gate()
            f.resolver.respond = { ids -> withContext(NonCancellable) { release.await() }; summaries(ids, "Old account") }
            val oldRead = async { f.ui.loadVisible(emptyList()) }; f.drain()
            val nextScope = verifiedTestScope("http://server", INDEX_SERVER, listOf(INDEX039_LIBRARY))
            val next = f.binding!!.let { old -> old.copy(route = old.route.copy(
                identity = old.route.identity.copy(accountId = INDEX_SERVER, loginGeneration = "next-login"),
                sessionKey = "next-session", grantKey = requireNotNull(nextScope.authorizationKey), epoch = nextScope.authorizationEpoch)) }
            f.transport.current = next; f.binding = next; f.drain()
            assertEquals(next, f.ui.admittedOrder!!.binding)
            assertTrue(f.ui.cards.none { it.title == f.movieCache!!.accessor.movieById(it.route.mediaId)?.title })
            assertTrue(f.ui.summaries.cards.isEmpty())
            release.complete(Unit); oldRead.await(); f.drain()
            assertTrue(f.ui.summaries.cards.isEmpty())
            f.resolver.respond = { ids -> summaries(ids, "New account") }
            f.ui.loadVisible(emptyList()); f.drain()
            assertTrue(f.ui.cards.all { it.title.startsWith("New account ") })
            assertEquals(next, f.ui.admittedOrder!!.binding)
        }
    }

    @Test fun cancelPendingApplyRestoresTheAppliedQueryDespiteMissingCacheAndRejectsTheLateResponse() = runTest {
        Fixture(this).use { f ->
            f.start()
            val release = f.gate()
            f.transport.read = { b, request ->
                if (request.filters.genres.isNotEmpty()) withContext(NonCancellable) { release.await() }
                LibraryIndexResult.Success(response(b, request))
            }
            f.ui.controls!!.editDraft(adventure)
            val pending = async { f.ui.controls!!.apply() }; f.drain()
            assertTrue(f.ui.state.loading)
            f.ui.controls!!.cancelDraft(); f.drain()
            val restored = f.ui.admittedOrder!!
            assertEquals(LibraryBrowseQuery(), f.ui.state.applied)
            assertEquals(f.ui.state.applied, f.ui.state.draft)
            assertNull(f.ui.state.error)
            release.complete(Unit); pending.await(); f.drain()
            assertSame(restored, f.ui.admittedOrder)
            assertEquals(4, f.ui.cards.size)
            assertEquals(3, f.transport.requests.size)
        }
    }

    @Test fun anActuallyIncompleteIndexIsStillRejectedBeforePresentationHydration() = runTest {
        Fixture(this).use { f ->
            f.transport.read = { b, request -> LibraryIndexResult.Success(response(b, request).copy(complete = false)) }
            f.start()
            assertNull(f.ui.admittedOrder)
            assertTrue(f.ui.cards.isEmpty())
            assertNotNull(f.ui.state.error)
            assertTrue(f.resolver.reads.isEmpty())
            assertEquals(LibraryBrowseQuery(), f.ui.state.applied)
        }
    }

    @Test fun wrongLibraryAndUnavailableSummariesCannotRerouteOrRemoveAnIndexedMovie() = runTest {
        Fixture(this).use { f ->
            f.start()
            val order = f.ui.admittedOrder!!
            val routes = f.ui.cards.map { it.route }
            f.resolver.respond = { ids -> ApiResult.Success(ids.mapIndexed { i, id ->
                if (i % 2 == 0) CollectionCardSummary(id, INDEX_SERVER, CardSummaryFacts("Wrong library"))
                else CollectionCardSummary(id)
            }) }
            f.ui.loadVisible(emptyList()); f.drain()
            assertSame(order, f.ui.admittedOrder)
            assertEquals(routes, f.ui.cards.map { it.route })
            assertTrue(f.ui.cards.none { it.title == "Wrong library" })
            assertTrue(f.ui.cards.all { it.imageKey == null && it.backdropKey == null })
            assertEquals(4, f.ui.cards.size)
        }
    }

    @Test fun aFailedSummaryReadRetainsEveryIndexedIdentityAndAnExplicitQueryRefreshRetriesIt() = runTest {
        Fixture(this).use { f ->
            f.start()
            f.resolver.respond = { ApiResult.NetworkError("controlled unavailable") }
            val order = f.ui.admittedOrder!!
            val keys = f.ui.cards.map { it.stableKey }
            f.ui.loadVisible(emptyList()); f.drain()
            assertNotNull(f.ui.summaries.error)
            assertSame(order, f.ui.admittedOrder)
            assertEquals(keys, f.ui.cards.map { it.stableKey })
            f.resolver.respond = { ids -> summaries(ids, "Retried") }
            f.ui.controls!!.refreshApplied(); f.drain()
            f.ui.loadVisible(emptyList()); f.drain()
            assertNull(f.ui.summaries.error)
            assertEquals(keys, f.ui.cards.map { it.stableKey })
            assertTrue(f.ui.cards.all { it.title.startsWith("Retried ") })
            assertEquals(2, f.transport.requests.size)
        }
    }

    @Test fun cold934MovieBrowseRetainsAllIdentitiesWhileSummaryDemandAndRetentionStayBounded() = runTest {
        Fixture(this).use { f ->
            f.movieCache = null
            f.transport.read = { b, request -> LibraryIndexResult.Success(response(b, request, (1..934).toList())) }
            f.start()
            val order = f.ui.admittedOrder!!
            val keys = f.ui.cards.map { it.stableKey }
            assertEquals(934, keys.size)
            f.ui.loadVisible(emptyList()); f.drain()
            assertEquals(24, f.resolver.reads.single().size)
            for (position in 60 until 934 step 60) {
                f.ui.loadVisible(listOf(keys[position])); f.drain()
                assertTrue(f.ui.summaries.cards.size <= 256)
            }
            assertTrue(f.resolver.reads.all { it.size <= 50 })
            assertTrue(f.resolver.reads.flatten().distinct().size < 934)
            assertEquals(keys, f.ui.cards.map { it.stableKey })
            assertSame(order, f.ui.admittedOrder)
            assertEquals(1, f.transport.requests.size)
        }
    }

    private fun summaries(ids: List<CollectionMediaId>, prefix: String) = ApiResult.Success(ids.map {
        CollectionCardSummary(it, INDEX039_LIBRARY, CardSummaryFacts("$prefix ${it.id}"))
    })

    private fun response(binding: LibraryIndexBinding, request: LibraryCatalogRequest, ids: List<Int> = listOf(3, 6, 5, 4)) =
        indexResponse(binding, request, ids, ids.size).copy(normalized_query =
            request.filters.query().normalizedQuery(requireNotNull(request.library_id), BrowseMediaType.Movie))

    private inner class Fixture(private val test: TestScope) : AutoCloseable {
        val scope = verifiedTestScope("http://server", INDEX_ACCOUNT, listOf(INDEX039_LIBRARY))
        private val initial = indexBinding().let { b -> b.copy(route = b.route.copy(
            identity = b.route.identity.copy(serverId = ContentAccessAuthority.state.value.snapshot!!.serverId),
            grantKey = requireNotNull(scope.authorizationKey), epoch = scope.authorizationEpoch)) }
        var binding by mutableStateOf<LibraryIndexBinding?>(initial)
        val transport = FakeScopedIndexTransport(initial).apply {
            capability = LibraryIndexResult.Success(indexCapabilities(LibraryIndexCapabilitiesWire(supported_sorts = listOf("title", "runtime", "rating"),
                supported_filter_modes = listOf("media_type", "genres_any", "rating_range"))))
            read = { b, request -> LibraryIndexResult.Success(response(b, request)) }
        }
        val resolver = RecordingResolver()
        var movieCache by mutableStateOf<CachedMovieLibrary?>(index039Library())
        var visible by mutableStateOf(true)
        private var selection by mutableStateOf(LibraryBrowseSelection())
        lateinit var ui: PhoneBrowseQueryBinding
        private lateinit var runtime: Runtime
        private val gates = mutableListOf<CompletableDeferred<Unit>>()
        fun gate() = CompletableDeferred<Unit>().also(gates::add)
        fun start() {
            val dispatcher = StandardTestDispatcher(test.testScheduler)
            runtime = Runtime(test) {
                val projected = rememberPhoneBrowseQuery(transport, resolver, binding,
                    LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies), selection,
                    movieCache, null, scope, null, online = true, visible = visible, queryDispatcher = dispatcher) { _, _, value -> selection = value }
                SideEffect { ui = projected }
            }
            drain()
        }
        fun drain() = runtime.drain()
        override fun close() {
            gates.forEach { it.complete(Unit) }
            if (::runtime.isInitialized) runtime.close()
        }
    }

    private inner class RecordingResolver : CollectionOccurrenceResolver {
        val reads = mutableListOf<List<CollectionMediaId>>()
        var respond: suspend (List<CollectionMediaId>) -> ApiResult<List<CollectionCardSummary>> = { summaries(it, "Current") }
        override suspend fun resolve(authority: CollectionAuthority, id: CollectionMediaId): ApiResult<DetailLoadResult> =
            error("Browse rendering must not hydrate full references or archives")
        override suspend fun resolveCards(authority: CollectionAuthority, ids: List<CollectionMediaId>): ApiResult<List<CollectionCardSummary>> {
            reads += ids
            return respond(ids)
        }
    }

    private class Runtime(private val scope: TestScope, content: @Composable () -> Unit) : AutoCloseable {
        private val clock = BroadcastFrameClock()
        private val recomposer = Recomposer(scope.backgroundScope.coroutineContext)
        private val composition = Composition(NoNodes(), recomposer)
        private var frame = 0L
        init {
            scope.backgroundScope.launch(clock) { recomposer.runRecomposeAndApplyChanges() }
            composition.setContent(content)
        }
        fun drain() = repeat(6) {
            scope.runCurrent(); Snapshot.sendApplyNotifications(); scope.runCurrent()
            clock.sendFrame(++frame * 16_666_667L); scope.runCurrent()
        }
        override fun close() { composition.dispose(); recomposer.close(); scope.runCurrent() }
    }
    private class NoNodes : AbstractApplier<Unit>(Unit) {
        override fun insertTopDown(index: Int, instance: Unit) = Unit
        override fun insertBottomUp(index: Int, instance: Unit) = Unit
        override fun remove(index: Int, count: Int) = Unit
        override fun move(from: Int, to: Int, count: Int) = Unit
        override fun onClear() = Unit
    }
}
