package com.ferrex.android.core.browse

import com.ferrex.android.core.contentaccess.lapse

import com.ferrex.android.core.connection.testSession
import com.ferrex.android.core.contentaccess.beginSession
import com.ferrex.android.core.contentaccess.observe
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.collections.CardSummaryFacts
import com.ferrex.android.core.collections.CollectionCardSummary
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import com.ferrex.android.core.library.*
import com.ferrex.android.navigation.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.time.Instant

internal const val INDEX039_LIBRARY = "560a93a4-1098-54e1-a98b-a2a34a4c19be"
internal const val INDEX_ACCOUNT = "10000000-0000-0000-0000-000000000001"
internal const val INDEX_SERVER = "20000000-0000-0000-0000-000000000001"
internal fun indexMovie(number: Int) = "00000000-0000-0000-0000-${number.toString().padStart(12, '0')}"
internal fun indexBinding(origin: String = "http://server", account: String = INDEX_ACCOUNT, login: String = "login") = LibraryIndexBinding(
    RouteRestoreBinding(RouteRestoreIdentity(origin.trimEnd('/'), account, login, INDEX_SERVER),
        login, "grant", 1, setOf(INDEX039_LIBRARY)), 1, 1)
internal fun index039Bytes(name: String) = requireNotNull(LibraryCatalogIndexTest::class.java.getResourceAsStream("/library-index039/$name")).use { it.readBytes() }
internal fun index039Library(): CachedMovieLibrary {
    val batches = LibraryFlatBuffers.parseMoviePayload(ByteBuffer.wrap(index039Bytes("movie-fetch.fb")).order(ByteOrder.LITTLE_ENDIAN), 1).getOrThrow()
    return CachedMovieLibrary(LibraryInfo(INDEX039_LIBRARY, "039 Phone Movies", LibraryKind.Movies), MovieLibraryAccessor(batches))
}
internal fun indexCapabilities() = LibraryIndexCapabilities(true, true,
    listOf(BrowseSortField.Title, BrowseSortField.DateAdded, BrowseSortField.ReleaseDate, BrowseSortField.Rating),
    listOf(BrowseFilterField.MediaType, BrowseFilterField.Rating), 100000)
/** What client-core makes of a capabilities answer: [LibraryIndexCapabilitiesWire]'s defaults are [indexCapabilities]. */
internal fun indexCapabilities(wire: LibraryIndexCapabilitiesWire) =
    (decodeLibraryIndexCapabilities(200, null, indexBody(wire)) as LibraryIndexResult.Success).value
internal fun scopedIndexRequest(sort: MovieSortMode = MovieSortMode.TitleAsc, filter: MovieFilterMode = MovieFilterMode.All) =
    (LibraryCatalogRequest.create(INDEX039_LIBRARY, BrowseMediaType.Movie, LibraryBrowseQuery.from(sort, filter), indexCapabilities())
        as LibraryIndexResult.Success).value
/** The server's answer to [request]'s body (see the wire overload). */
internal fun indexResponse(binding: LibraryIndexBinding, request: LibraryCatalogRequest, ids: List<Int> = listOf(3, 5, 4), total: Int = 3) =
    indexResponse(binding, request.wire, ids, total)
/** What client-core admits of [indexResponse]. */
internal fun indexAdmitted(binding: LibraryIndexBinding, request: LibraryCatalogRequest, ids: List<Int> = listOf(3, 5, 4), total: Int = 3) =
    indexResponse(binding, request, ids, total).let { LibraryCatalogIndex(it.request_id, it.stamp, it.items, it.counts) }

/** Serves [LibraryCatalogResponse] renderings through client-core's decode, as the OkHttp transport does. */
internal class FakeScopedIndexTransport(var current: LibraryIndexBinding) : LibraryIndexTransport {
    var capability: LibraryIndexResult<LibraryIndexCapabilities> = LibraryIndexResult.Success(indexCapabilities())
    val requests = mutableListOf<LibraryCatalogRequest>()
    var read: (suspend (LibraryIndexBinding, LibraryCatalogRequest) -> LibraryIndexResult<LibraryCatalogResponse>)? = null
    override fun isCurrent(binding: LibraryIndexBinding) = current == binding
    var capabilityCalls = 0
    override suspend fun capabilities(binding: LibraryIndexBinding) = capability.also { capabilityCalls++ }
    override suspend fun read(binding: LibraryIndexBinding, request: LibraryCatalogRequest): LibraryIndexResult<LibraryCatalogIndex> {
        requests += request
        return (read?.invoke(binding, request) ?: LibraryIndexResult.Success(indexResponse(binding, request))).decodedFor(request)
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class LibraryCatalogIndexTest {
    private fun TestScope.controller(transport: LibraryIndexTransport) = LibraryIndexController(transport, StandardTestDispatcher(testScheduler))

    @Test fun previousAccountOrGrantCacheCannotBeAdoptedByTheCurrentOrdering() {
        val session = testSession("https://index-cache.invalid", CurrentUser(INDEX_ACCOUNT, "index"), loginGeneration = "login")
        fun grant(account: String, policy: Long): LibraryIndexBinding {
            val now = Instant.now()
            ContentAccessAuthority.beginSession(session.serverUrl, account)
            check(ContentAccessAuthority.observe(session.serverUrl, account, ContentAccessSnapshot(account, INDEX_SERVER,
                policy, 1, listOf(INDEX039_LIBRARY), now.toString(), now.plusSeconds(3600).toString())))
            return requireNotNull(LibraryIndexBinding.current(testSession(session.serverUrl, CurrentUser(account, "index"), loginGeneration = "login"), ContentAccessAuthority.state.value))
        }
        try {
            val initial = grant(INDEX_ACCOUNT, 1); val cache = ServerCacheScope.from(session.serverUrl, INDEX_ACCOUNT)
            assertTrue(initial.matchesCache(cache))
            assertFalse(grant(INDEX_SERVER, 1).matchesCache(cache))
            val newerGrant = grant(INDEX_ACCOUNT, 2)
            assertFalse(newerGrant.matchesCache(cache))
            assertTrue(newerGrant.matchesCache(ServerCacheScope.from(session.serverUrl, INDEX_ACCOUNT)))
        } finally { ContentAccessAuthority.lapse() }
    }

    @Test fun saved039PositionalMismatchResolvesByIdentityWithoutChangingRawMeasurementIndices() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding); val library = index039Library()
        val raw = LibraryBrowseModels.movieGridCards(library)
        val legacy = OkHttpLibraryIndexTransport.decodeArchivedIndices(index039Bytes("title-indices.rkyv")).getOrThrow()
        assertEquals(listOf(indexMovie(3), indexMovie(4), indexMovie(5)), LibraryBrowseModels.applyMovieIndices(raw, legacy, false).cards.map { it.route.mediaId })
        val order = (controller(transport).load(binding, library, MovieSortMode.TitleAsc, MovieFilterMode.All, null) as LibraryIndexResult.Success).value
        assertEquals(listOf(indexMovie(3), indexMovie(5), indexMovie(4)), order.cards.map { it.route.mediaId })
        assertEquals("039 Poster only", library.accessor.movieAt(1)!!.title)
        assertEquals("039 No usable color", library.accessor.movieAt(2)!!.title)
    }

    @Test fun allFourSortsPreserveServerIdentityOrderAndUseTheExistingScopedWire() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding); val owner = controller(transport)
        val expected = mapOf("title" to listOf(3, 5, 4), "release_date" to listOf(4, 3, 5), "date_added" to listOf(5, 4, 3), "rating" to listOf(4, 5, 3))
        transport.read = { b, request -> LibraryIndexResult.Success(indexResponse(b, request, expected.getValue(request.filters.sort))) }
        for (sort in MovieSortMode.entries) {
            val result = (owner.load(binding, index039Library(), sort, MovieFilterMode.All, null) as LibraryIndexResult.Success).value
            val request = transport.requests.last()
            assertEquals(INDEX039_LIBRARY, request.library_id); assertEquals("movie", request.filters.media_type)
            assertEquals(if (sort == MovieSortMode.TitleAsc) "ascending" else "descending", request.filters.order)
            assertEquals(expected.getValue(sort.endpointSort).map(::indexMovie), result.cards.map { it.route.mediaId })
        }
    }

    @Test fun sortValuesBelongToTheOrderEvenWithMissingAndReplacedSummaries() {
        val request = scopedIndexRequest(MovieSortMode.RatingDesc)
        val response = indexResponse(indexBinding(), request).copy(sort_values = listOf(8750L, 8100L, null))
        fun decode(input: LibraryCatalogResponse) =
            (decodeLibraryIndexAnswer(request, 200, null, indexBody(input)) as LibraryIndexResult.Success).value
        val index = decode(response)
        val library = index039Library()
        val cards = movieIndexCards(library.library, index.items, emptyMap(), library, null)
        assertEquals(listOf(8750L, 8100L, null), index.items.map { requireNotNull(it.cardSort).value })
        assertTrue(cards.all { it.cardSort != null })
        cards.forEachIndexed { i, card ->
            assertEquals(libraryEntryKey(index.items[i]), card.stableKey)
            assertEquals(index.items[i].cardSort, card.cardSort)
        }
        val second = index.items[1]
        val replacement = CollectionCardSummary(second.media_id, second.library_id, Json.decodeFromString(
            CardSummaryFacts.serializer(), """{"title":"Updated","year":2022,"facts":{"runtime_minutes":110,"file_size":5640000000,"genres":["Drama"]}}"""))
        val updated = movieIndexCards(library.library, index.items, mapOf(second.media_id to replacement), null, null)
        val projection = CachedBrowseProjection(null)
        val mapped = mapOf(second.media_id to replacement)
        assertEquals(BrowseVideoFacts(runtimeMinutes = 110, fileSize = 5_640_000_000, genres = listOf("Drama")),
            projection.presentation(updated[1], mapped)?.video)
        assertNull(projection.presentation(updated[1], mapOf(second.media_id to replacement.copy(library_id = "other"))))
        assertEquals("Updated", updated[1].title)
        assertEquals(8100L, updated[1].cardSort?.value)
        assertNull(updated[0].cardSort)
        assertNull(updated[2].cardSort)
        val older = decode(response.copy(sort_values = emptyList()))
        val short = decode(response.copy(sort_values = listOf(8750L)))
        assertEquals(older.items, short.items)
        assertEquals(older.items.map(::libraryEntryKey), index.items.map(::libraryEntryKey))
    }

    @Test fun highRatedUsesTenthsAndNeverAppendsTheOtherCachedMovies() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.read = { b, request -> LibraryIndexResult.Success(indexResponse(b, request, listOf(4))) }
        val result = (controller(transport).load(binding, index039Library(), MovieSortMode.RatingDesc, MovieFilterMode.HighRated, null) as LibraryIndexResult.Success).value
        assertEquals(ScalarRange(70, 100), transport.requests.single().filters.rating_range)
        assertEquals(listOf(indexMovie(4)), result.cards.map { it.route.mediaId })
    }

    @Test fun unknownIdentityStaysIncompleteRatherThanDroppingItOrAppendingCacheExtras() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.read = { b, request -> LibraryIndexResult.Success(indexResponse(b, request, listOf(3, 6, 4))) }
        assertEquals(LibraryIndexResult.Incomplete(3, 2, 1), controller(transport).load(binding, index039Library(), MovieSortMode.TitleAsc, MovieFilterMode.All, null))
    }

    @Test fun duplicateForeignOrUnstampedIdentityVectorsCannotApply() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding); val owner = controller(transport)
        val mutations: List<(LibraryCatalogResponse) -> LibraryCatalogResponse> = listOf(
            { it.copy(items = listOf(it.items[0], it.items[0], it.items[2])) },
            { it.copy(items = it.items.mapIndexed { i, item -> if (i == 0) item.copy(library_id = INDEX_SERVER) else item }) },
            { it.copy(items = it.items.mapIndexed { i, item -> if (i == 0) item.copy(media_id = CollectionMediaId("series", item.media_id.id)) else item }) },
            { it.copy(request_id = INDEX_SERVER) }, { it.copy(schema_version = 2) }, { it.copy(complete = false) },
            { it.copy(stamp = it.stamp.copy(account_id = INDEX_SERVER)) },
            { it.copy(stamp = it.stamp.copy(server_id = INDEX_ACCOUNT)) },
            { it.copy(stamp = it.stamp.copy(policy_revision = 2)) },
            { it.copy(stamp = it.stamp.copy(corpus_revision = 2)) },
            { it.copy(stamp = it.stamp.copy(catalog_sequence = -1)) },
            { it.copy(stamp = it.stamp.copy(watch_sequence = -1)) },
            { it.copy(movies = listOf(0, 1, 1)) }, { it.copy(movies = listOf(0, 1, 9)) },
            { it.copy(counts = it.counts.copy(movies = LibraryPartitionCount(3, 2))) },
            { it.copy(normalized_query = null) },
            { it.copy(normalized_query = JsonObject(it.normalized_query!! + ("search" to buildJsonObject { put("text", "wrong query") }))) },
            { it.copy(normalized_query = JsonObject(it.normalized_query!! + ("filters" to JsonObject(it.normalized_query.getValue("filters").jsonObject + ("genres" to buildJsonArray { add("Drama") }))))) },
            { it.copy(normalized_query = JsonObject(it.normalized_query!! + ("sort" to JsonObject(it.normalized_query.getValue("sort").jsonObject + ("order" to JsonPrimitive("descending")))))) },
        )
        for (mutate in mutations) {
            transport.read = { b, request -> LibraryIndexResult.Success(mutate(indexResponse(b, request))) }
            assertTrue(owner.load(binding, index039Library(), MovieSortMode.TitleAsc, MovieFilterMode.All, null) is LibraryIndexResult.Failure)
        }
    }

    @Test fun advertisedMemberLimitAndCurrentLibraryScopeAreEnforcedBeforeAdoption() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding); val owner = controller(transport)
        transport.capability = LibraryIndexResult.Success(indexCapabilities().copy(maxMembers = 2))
        assertTrue(owner.load(binding, index039Library(), MovieSortMode.TitleAsc, MovieFilterMode.All, null) is LibraryIndexResult.Failure)
        val reads = transport.requests.size
        val forbidden = binding.copy(route = binding.route.copy(permittedLibraries = emptySet()))
        transport.current = forbidden
        assertTrue(owner.load(forbidden, index039Library(), MovieSortMode.TitleAsc, MovieFilterMode.All, null) is LibraryIndexResult.Failure)
        assertEquals(reads, transport.requests.size)
    }

    @Test fun duplicateCachedIdentitiesCannotBeSilentlyOverwrittenByTheLookupMap() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        val parsed = LibraryFlatBuffers.parseMoviePayload(ByteBuffer.wrap(index039Bytes("movie-fetch.fb")).order(ByteOrder.LITTLE_ENDIAN), 1).getOrThrow()
        val library = index039Library().copy(accessor = MovieLibraryAccessor(parsed + parsed))
        assertTrue(controller(transport).load(binding, library, MovieSortMode.TitleAsc, MovieFilterMode.All, null) is LibraryIndexResult.Failure)
    }

    @Test fun validEmptyResultIsAppliedWithoutRestoringUnfilteredCachedMovies() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        transport.read = { b, request -> LibraryIndexResult.Success(indexResponse(b, request, emptyList())) }
        val result = (controller(transport).load(binding, index039Library(), MovieSortMode.TitleAsc, MovieFilterMode.HighRated, null) as LibraryIndexResult.Success).value
        assertTrue(result.cards.isEmpty())
    }

    @Test fun missingCapabilitiesAndUnsupportedControlsNeverReadLegacyPositions() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        val wire = LibraryIndexCapabilitiesWire()
        for (capability in listOf(wire.copy(library_scoped_indices_v1 = false), wire.copy(schema_version = 2),
            wire.copy(supported_sorts = listOf("title")), wire.copy(supported_filter_modes = listOf("media_type"))).map(::indexCapabilities)) {
            transport.capability = LibraryIndexResult.Success(capability)
            // A fresh controller per advertised capability, so no negotiation is reused from the previous iteration.
            assertTrue(controller(transport).load(binding, index039Library(), MovieSortMode.RatingDesc, MovieFilterMode.HighRated, null) is LibraryIndexResult.Unsupported)
        }
        assertTrue(transport.requests.isEmpty())
    }

    @Test fun delayedOldQueryCannotReplaceTheNewerAppliedQueryOrBecomeAdmittedAgain() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding); val owner = controller(transport)
        val release = CompletableDeferred<Unit>(); var captured: LibraryCatalogRequest? = null
        transport.read = { b, request -> captured = request; withContext(NonCancellable) { release.await() }; LibraryIndexResult.Success(indexResponse(b, request)) }
        val old = async { owner.load(binding, index039Library(), MovieSortMode.TitleAsc, MovieFilterMode.All, null) }; runCurrent()
        assertNotNull(captured); transport.read = null
        val latest = (owner.load(binding, index039Library(), MovieSortMode.RatingDesc, MovieFilterMode.All, null) as LibraryIndexResult.Success).value
        release.complete(Unit); assertNull(old.await()); assertTrue(owner.admitted(latest))
        owner.invalidate(); assertFalse(owner.admitted(latest))
    }

    @Test fun accountReloginServerAndGrantChangesDiscardAnUncancellableOldRead() = runTest {
        val binding = indexBinding()
        val replacements = listOf(indexBinding(account = INDEX_SERVER), indexBinding(login = "new-login"),
            binding.copy(route = binding.route.copy(identity = binding.route.identity.copy(serverId = INDEX_ACCOUNT))),
            binding.copy(route = binding.route.copy(epoch = 2), policy = 2))
        for (replacement in replacements) {
            val transport = FakeScopedIndexTransport(binding); val owner = controller(transport); val release = CompletableDeferred<Unit>()
            transport.read = { b, request -> withContext(NonCancellable) { release.await() }; LibraryIndexResult.Success(indexResponse(b, request)) }
            val old = async { owner.load(binding, index039Library(), MovieSortMode.TitleAsc, MovieFilterMode.All, null) }; runCurrent()
            transport.current = replacement; release.complete(Unit); assertNull(old.await())
        }
    }

    @Test fun replacingTheCacheWithTheSameQueryDiscardsThePendingRead() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding); val owner = controller(transport)
        val firstCache = index039Library(); val replacement = index039Library(); val release = CompletableDeferred<Unit>()
        transport.read = { b, request -> withContext(NonCancellable) { release.await() }; LibraryIndexResult.Success(indexResponse(b, request)) }
        val pending = async { owner.load(binding, firstCache, MovieSortMode.TitleAsc, MovieFilterMode.All, null) }; runCurrent()
        transport.read = null
        val latest = (owner.load(binding, replacement, MovieSortMode.TitleAsc, MovieFilterMode.All, null) as LibraryIndexResult.Success).value
        assertSame(replacement.accessor, latest.library.accessor); assertNotSame(firstCache.accessor, latest.library.accessor)
        release.complete(Unit); assertNull(pending.await()); assertTrue(owner.admitted(latest))
    }

    @Test fun closingDiscardsThePendingReadAndRefusesFurtherLoads() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding); val owner = controller(transport)
        val release = CompletableDeferred<Unit>()
        transport.read = { b, request -> withContext(NonCancellable) { release.await() }; LibraryIndexResult.Success(indexResponse(b, request)) }
        val pending = async { owner.load(binding, index039Library(), MovieSortMode.TitleAsc, MovieFilterMode.All, null) }; runCurrent()
        owner.close(); release.complete(Unit); assertNull(pending.await())
        assertNull(owner.load(binding, index039Library(), MovieSortMode.TitleAsc, MovieFilterMode.All, null))
    }

    @Test fun anIndexOfManyWindowsKeepsTheServerOrderAndADuplicateKeyIsRefused() = runTest {
        // Past one 256-key window and Home's 2,048-element bound, which the index no longer applies.
        val binding = indexBinding(); val ids = (1..2_600).reversed().toList()
        val request = scopedIndexRequest()
        val read = decodeLibraryIndexAnswer(request, 200, null, indexBody(indexResponse(binding, request, ids, ids.size)))
        assertEquals(ids.map(::indexMovie), (read as LibraryIndexResult.Success).value.items.map { it.media_id.id })
        val duplicated = indexJson.encodeToString(indexResponse(binding, request)).replaceFirst("\"complete\":true", "\"complete\":true,\"complete\":true")
        assertEquals(LibraryIndexResult.Failure("Library index response was not understood"),
            decodeLibraryIndexAnswer(request, 200, null, indexBody(duplicated)))
    }

    @Test fun capabilityNegotiationIsReusedPerBindingButNeverPastFailureTtlOrClose() = runTest {
        val binding = indexBinding(); val transport = FakeScopedIndexTransport(binding)
        var now = 0L
        val owner = LibraryIndexController(transport, StandardTestDispatcher(testScheduler)) { now }
        val library = LibraryInfo(INDEX039_LIBRARY, "Movies", LibraryKind.Movies)
        val adopted = mutableListOf<LibraryIndexCapabilities>()
        suspend fun load(b: LibraryIndexBinding = binding, query: LibraryBrowseQuery = LibraryBrowseQuery()) =
            owner.load(b, library, query) { adopted += it }
        assertTrue(load() is LibraryIndexResult.Success); assertTrue(load() is LibraryIndexResult.Success)
        assertEquals(1, transport.capabilityCalls); assertEquals(2, transport.requests.size)
        assertEquals(listOf(indexCapabilities(), indexCapabilities()), adopted) // Still reported on every load.
        owner.invalidate(); assertTrue(load() is LibraryIndexResult.Success); assertEquals(1, transport.capabilityCalls)
        // Still validated per call: a cached capability cannot admit a query it does not advertise.
        assertTrue(load(query = LibraryBrowseQuery(sort = BrowseSortField.Runtime)) is LibraryIndexResult.Unsupported)
        assertEquals(1, transport.capabilityCalls); assertEquals(3, transport.requests.size)
        // ...and an unsupported outcome forgets it.
        assertTrue(load() is LibraryIndexResult.Success); assertEquals(2, transport.capabilityCalls)

        val renewed = binding.copy(route = binding.route.copy(epoch = 2)); transport.current = renewed
        assertTrue(load(renewed) is LibraryIndexResult.Success); assertEquals(3, transport.capabilityCalls)
        now += 5L * 60 * 1_000_000_000 - 1; assertTrue(load(renewed) is LibraryIndexResult.Success); assertEquals(3, transport.capabilityCalls)
        now += 1; assertTrue(load(renewed) is LibraryIndexResult.Success); assertEquals(4, transport.capabilityCalls)

        // The public reader capability call is always a real negotiation, and a failed one drops the cached entry.
        transport.capability = LibraryIndexResult.Failure("offline")
        assertTrue(owner.capabilities(renewed) is LibraryIndexResult.Failure); assertEquals(5, transport.capabilityCalls)
        // Failures are never cached: each load negotiates again.
        assertTrue(load(renewed) is LibraryIndexResult.Failure); assertTrue(load(renewed) is LibraryIndexResult.Failure)
        assertEquals(7, transport.capabilityCalls)
        transport.capability = LibraryIndexResult.Success(indexCapabilities())
        assertTrue(load(renewed) is LibraryIndexResult.Success); assertEquals(8, transport.capabilityCalls)
        transport.read = { _, _ -> LibraryIndexResult.Preparing(1) }
        assertTrue(load(renewed) is LibraryIndexResult.Preparing); transport.read = null
        assertTrue(load(renewed) is LibraryIndexResult.Success); assertEquals(9, transport.capabilityCalls)
        transport.read = { b, request -> LibraryIndexResult.Success(indexResponse(b, request).copy(complete = false)) }
        assertTrue(load(renewed) is LibraryIndexResult.Failure); transport.read = null
        assertTrue(load(renewed) is LibraryIndexResult.Success); assertEquals(10, transport.capabilityCalls)
        // A successful public negotiation refreshes the entry that later loads reuse.
        assertTrue(owner.capabilities(renewed) is LibraryIndexResult.Success); assertEquals(11, transport.capabilityCalls)
        assertTrue(load(renewed) is LibraryIndexResult.Success); assertEquals(11, transport.capabilityCalls)
        owner.close(); assertNull(load(renewed)); assertEquals(11, transport.capabilityCalls)
    }
}
