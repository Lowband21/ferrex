package com.ferrex.android.core.contentaccess

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.library.CachedMediaReference
import com.ferrex.android.core.library.CachedMediaResyncSummary
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.*
import org.junit.Test

class SearchAuthorityTest {
    private val library = "00000000-0000-0000-0000-000000000021"
    private val movie = SearchMediaId(SearchMediaType.Movie, "00000000-0000-0000-0000-000000000022")
    private fun page(revision: Long = 1) = GlobalSearchResponse(
        listOf(GlobalSearchGroup("movie:secret", GlobalSearchCard("movie:secret", movie, library, "Private title"))),
        totalGroups = 42, policyRevision = revision,
    )
    private val noCache = object : MediaSearchCache {
        override fun resolve(scope: ServerCacheScope, id: SearchMediaId): CachedMediaReference? = error("Server cards must not resolve from cache")
        override fun freshness(scope: ServerCacheScope): LibraryFreshness = error("Server cards must not inspect cache")
        override suspend fun resync(scope: ServerCacheScope, id: SearchMediaId): CachedMediaResyncSummary = error("Server cards must not resync")
    }

    @Test fun unverifiedColdStartDoesNotDispatchSearchOrDiscovery() = runTest {
        ContentAccessAuthority.beginSession("https://cold-search.example", "cold")
        ContentAccessAuthority.lapse()
        val scope = ServerCacheScope.from("https://cold-search.example", "cold")
        val transport = object : MediaSearchTransport {
            override val supportsGlobalSearch = true
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("Unverified dispatch")
            override suspend fun globalSearch(request: GlobalSearchRequest): ApiResult<GlobalSearchResponse> = error("Unverified dispatch")
            override suspend fun startDiscovery(request: DiscoveryRequest): ApiResult<DiscoveryStartResponse> = error("Unverified model dispatch")
        }
        val repository = MediaSearchRepository(transport, noCache)
        assertTrue(repository.search(scope, "private") is MediaSearchOutcome.Failure)
        assertTrue(repository.discover(scope, "private") is MediaSearchOutcome.Failure)
    }

    @Test fun delayedSearchCardsAndCountsCloseWithoutCoroutineCancellation() = runTest {
        val scope = verifiedTestScope("https://search-race.example", "search-race", listOf(library))
        val started = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        val transport = object : MediaSearchTransport {
            override val supportsGlobalSearch = true
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("legacy")
            override suspend fun globalSearch(request: GlobalSearchRequest): ApiResult<GlobalSearchResponse> {
                started.complete(Unit)
                release.await()
                return ApiResult.Success(page())
            }
        }
        val result = async { MediaSearchRepository(transport, noCache).search(scope, "private") }
        started.await()
        val revoked = ContentAccessAuthority.snapshot(scope)!!.copy(policyRevision = 2, permittedLibraryIds = emptyList())
        assertTrue(ContentAccessAuthority.observe(scope.canonicalServerUrl, scope.userId!!, revoked))
        release.complete(Unit)
        assertTrue(result.await() is MediaSearchOutcome.Failure)
        assertFalse(ContentAccessAuthority.isCurrent(scope))
    }

    /** An answer naming a newer policy than the grant's is AccessStale under the grant's epoch (D6); nothing closes natively. */
    @Test fun newerSearchPolicyReportsAccessStaleUnderTheGrantsEpoch() = runTest {
        val scope = verifiedTestScope("https://search-revision.example", "search-revision", listOf(library))
        val transport = object : MediaSearchTransport {
            override val supportsGlobalSearch = true
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("legacy")
            override suspend fun globalSearch(request: GlobalSearchRequest) = ApiResult.Success(page(revision = 2))
        }
        val stale = mutableListOf<Long>()
        ContentAccessAuthority.onStale = { stale += it }
        try {
            assertTrue(MediaSearchRepository(transport, noCache).search(scope, "private") is MediaSearchOutcome.Failure)
        } finally { ContentAccessAuthority.onStale = null }
        assertEquals(listOf(scope.authorizationEpoch), stale)
        assertTrue("the lifecycle's verification decides, not this answer", ContentAccessAuthority.isCurrent(scope))
    }

    @Test fun delayedDiscoveryEvidenceClosesWithoutCoroutineCancellation() = runTest {
        val scope = verifiedTestScope("https://discovery-race.example", "discovery-race", listOf(library))
        val started = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        val cancellations = mutableListOf<String>()
        val transport = object : MediaSearchTransport {
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("legacy")
            override suspend fun startDiscovery(request: DiscoveryRequest) = ApiResult.Success(DiscoveryStartResponse("private-proposal", "run"))
            override suspend fun readDiscovery(id: String): ApiResult<DiscoveryRunRecord> {
                started.complete(Unit)
                release.await()
                return ApiResult.Success(DiscoveryRunRecord("succeeded", DiscoveryProposal(
                    listOf(DiscoveryChoice(movie, "Private title", page().groups.single().card, listOf("Private catalog fact"), "Private model interpretation")),
                    DiscoveryCoverage(42, 21, true),
                )))
            }
            override suspend fun cancelDiscovery(id: String): ApiResult<JsonObject> {
                cancellations += id
                return ApiResult.Success(JsonObject(emptyMap()))
            }
        }
        val result = async { MediaSearchRepository(transport, noCache).discover(scope, "private") }
        started.await()
        ContentAccessAuthority.lapse()
        release.complete(Unit)
        assertTrue(result.await() is MediaSearchOutcome.Failure)
        assertEquals(listOf("private-proposal"), cancellations)
    }

    @Test fun lateLegacyCacheResyncCannotReturnRevokedMetadata() = runTest {
        val scope = verifiedTestScope("https://cache-search-race.example", "cache-search-race", listOf(library))
        val started = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        var reference: CachedMediaReference? = null
        val cache = object : MediaSearchCache {
            override fun resolve(scope: ServerCacheScope, id: SearchMediaId) = reference
            override fun freshness(scope: ServerCacheScope) = LibraryFreshness.Fresh(1, 1)
            override suspend fun resync(scope: ServerCacheScope, id: SearchMediaId): CachedMediaResyncSummary {
                started.complete(Unit)
                release.await()
                reference = CachedMediaReference.Movie(movie.id, library, "Private cached title", null, null)
                return CachedMediaResyncSummary(listOf(library), false)
            }
        }
        val transport = object : MediaSearchTransport {
            override suspend fun queryMedia(searchText: String, limit: Int) = ApiResult.Success(listOf(SearchMediaWithStatus(movie)))
        }
        val result = async { MediaSearchRepository(transport, cache).search(scope, "private") }
        started.await()
        ContentAccessAuthority.lapse()
        release.complete(Unit)
        assertTrue(result.await() is MediaSearchOutcome.Failure)
    }
}
