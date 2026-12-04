package com.ferrex.android.core.search

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.ServerConfig
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.library.CachedMediaReference
import com.ferrex.android.core.library.CachedMediaResyncSummary
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.Assert.*
import org.junit.Test

class GlobalSearchTest {
    @Test fun titleEmphasisKeepsOriginalOffsetsAndRequiresVisibleQueryWords() {
        assertEquals(listOf(4..8), titleHighlightRanges("The Terminator", "termi"))
        assertEquals(listOf(4..13), titleHighlightRanges("The Terminator", "the terminator"))
        assertEquals(emptyList<IntRange>(), titleHighlightRanges("Été 20", "été 2"))
        assertEquals(listOf(0..2, 4..4), titleHighlightRanges("Été 2", "été 2"))
        assertEquals(emptyList<IntRange>(), titleHighlightRanges("The Terminator", "the matrix"))
        assertEquals(emptyList<IntRange>(), titleHighlightRanges("Interminable", "termi"))
        assertEquals(listOf(0..5), titleHighlightRanges("Amélie", "amelie"))
        assertEquals(listOf(0..3), titleHighlightRanges("Ame\u0301lie", "ame"))
        assertEquals(listOf(0..2), titleHighlightRanges("İstanbul", "ist"))
        assertEquals(emptyList<IntRange>(), titleHighlightRanges("ガラス", "カラス"))
        assertEquals(emptyList<IntRange>(), titleHighlightRanges("Model A20", "model a2"))
    }
    private val movie = SearchMediaId(SearchMediaType.Movie, "00000000-0000-0000-0000-000000000001")
    private val series = SearchMediaId(SearchMediaType.Series, "00000000-0000-0000-0000-000000000002")
    private val episode = SearchMediaId(SearchMediaType.Episode, "00000000-0000-0000-0000-000000000003")
    private val library = "00000000-0000-0000-0000-000000000010"
    private val scope = verifiedTestScope("https://server.example", "account-A", listOf(library))
    private val noCache = object : MediaSearchCache {
        override fun resolve(scope: ServerCacheScope, id: SearchMediaId): CachedMediaReference? = error("Server cards must not resolve through cache")
        override fun freshness(scope: ServerCacheScope): LibraryFreshness = error("Server cards must not inspect cache freshness")
        override suspend fun resync(scope: ServerCacheScope, id: SearchMediaId): CachedMediaResyncSummary = error("Server cards must not trigger resync")
    }
    private fun page() = GlobalSearchResponse(
        groups = listOf(
            GlobalSearchGroup("movie:1", GlobalSearchCard("movie:1", movie, library, "Signal"), GlobalSearchMatch("exact", "title", "Title match")),
            GlobalSearchGroup("series:2", GlobalSearchCard("series:2", series, library, "The Signal"), episodes = listOf(GlobalSearchEpisode(GlobalSearchCard("episode:3", episode, library, "Landing", "S01E02"), GlobalSearchMatch("exact", "title", "Episode number match")))),
        ), totalGroups = 3, nextCursor = "page-2", policyRevision = 1,
    )

    @Test fun personMatchesAndSimilarTitlesKeepTheServerOrderAndTheirOwnExplanation() = runTest {
        val first = page().groups.first()
        val groups = listOf(first,
            first.copy(id = "movie:credit", card = first.card.copy(mediaId = SearchMediaId(SearchMediaType.Movie, "00000000-0000-0000-0000-000000000004")),
                primaryMatch = GlobalSearchMatch("exact", "cast", "Cast: Sigourney Weaver")),
            first.copy(id = "movie:similar", card = first.card.copy(mediaId = SearchMediaId(SearchMediaType.Movie, "00000000-0000-0000-0000-000000000005")),
                primaryMatch = GlobalSearchMatch("strong_fuzzy", "title", "Title match")))
        val transport = object : MediaSearchTransport {
            override val supportsGlobalSearch = true
            override suspend fun globalSearch(request: GlobalSearchRequest) = ApiResult.Success(page().copy(groups = groups))
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("legacy")
        }
        val rows = (MediaSearchRepository(transport, noCache).search(scope, "Signal") as MediaSearchOutcome.Results).rows.filterIsInstance<SearchResultRow.Resolved>()
        assertEquals(groups.map { it.id }, rows.map { it.groupId })
        assertEquals(listOf(SearchResultSection.Titles, SearchResultSection.People, SearchResultSection.SimilarTitles), rows.map { it.searchSection })
        assertEquals(listOf(true, false, false), rows.map { it.highlightTitle })
        assertTrue(rows[1].subtitle.contains("Cast: Sigourney Weaver"))
    }

    @Test fun cardsWorkOnColdCacheAndEpisodesKeepTheirExactTarget() = runTest {
        val requests = mutableListOf<GlobalSearchRequest>()
        val transport = object : MediaSearchTransport {
            override val supportsGlobalSearch = true
            override suspend fun globalSearch(request: GlobalSearchRequest): ApiResult<GlobalSearchResponse> { requests += request; return ApiResult.Success(page()) }
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("Global search must use its dedicated endpoint")
        }
        val repository = MediaSearchRepository(transport, noCache)
        val results = repository.search(scope, "S01E02", cursor = "previous") as MediaSearchOutcome.Results
        val rows = results.rows.filterIsInstance<SearchResultRow.Resolved>()
        assertEquals(3, rows.size)
        assertEquals(SearchDetailTarget(SearchMediaType.Episode, episode.id, library), rows.last().target)
        assertTrue(rows.last().isEpisodeMatch)
        assertEquals(rows[1].groupId, rows[2].groupId)
        assertEquals("page-2", results.nextCursor)
        assertEquals("previous", requests.single().cursor)
        assertEquals(listOf(SearchResultSection.Titles, SearchResultSection.Titles, SearchResultSection.Titles), rows.map { it.searchSection })
        assertFalse("An episode anchor is not a title match", rows[1].highlightTitle)
        assertTrue(rows.last().highlightTitle)
        assertFalse(rows[0].subtitle.contains("Title match"))
    }

    @Test fun seriesGroupPagingPreservesEpisodeTargetsAndDeliberateFilters() = runTest {
        val requests = mutableListOf<GlobalSearchRequest>()
        val transport = object : MediaSearchTransport {
            override val supportsGlobalSearch = true
            override suspend fun globalSearch(request: GlobalSearchRequest): ApiResult<GlobalSearchResponse> {
                requests += request
                val group = if (request.groupType == "movie") page().groups.first() else page().groups.last()
                return ApiResult.Success(page().copy(groups = listOf(group), groupType = request.groupType))
            }
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("legacy")
        }
        val repository = MediaSearchRepository(transport, noCache)
        val filters = SearchMediaFilters(genres = listOf("Drama"), libraryIds = listOf(library), groupType = PhoneSearchResultTab.Movies)
        repository.search(scope, "Signal", filters = filters)
        val seriesFilters = filters.copy(groupType = PhoneSearchResultTab.Series)
        val first = repository.search(scope, "Signal", filters = seriesFilters) as MediaSearchOutcome.Results
        repository.search(scope, "Signal", cursor = first.nextCursor, filters = seriesFilters)

        assertEquals(listOf("movie", "series", "series"), requests.map { it.groupType })
        assertEquals(listOf(null, null, "page-2"), requests.map { it.cursor })
        assertEquals(seriesFilters, requests.last().filters)
        assertNull("Tab organization must not narrow away Episode matches", requests.last().filters.mediaType)
        val rows = first.rows.filterIsInstance<SearchResultRow.Resolved>()
        assertEquals(listOf(series, episode), rows.map { it.sourceId })
        assertEquals(SearchDetailTarget(SearchMediaType.Episode, episode.id, library), rows.last().target)
        assertEquals(3, first.totalGroups)
    }

    @Test fun typedRequestsRejectMissingEchoWrongGroupsAndBroadenedLibraryScope() = runTest {
        val scoped = page().copy(groups = listOf(page().groups.last()), groupType = "series")
        val responses = listOf(
            scoped.copy(groupType = null),
            scoped.copy(groupType = "movie"),
            scoped.copy(groups = listOf(page().groups.first())),
        )
        for (response in responses) {
            val transport = object : MediaSearchTransport {
                override val supportsGlobalSearch = true
                override suspend fun globalSearch(request: GlobalSearchRequest) = ApiResult.Success(response)
                override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("legacy")
            }
            val outcome = MediaSearchRepository(transport, noCache).search(scope, "Signal", filters = SearchMediaFilters(groupType = PhoneSearchResultTab.Series))
            assertTrue(outcome is MediaSearchOutcome.Failure && !outcome.retryable)
        }
        val transport = object : MediaSearchTransport {
            override val supportsGlobalSearch = true
            override suspend fun globalSearch(request: GlobalSearchRequest) = ApiResult.Success(scoped)
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("legacy")
        }
        val otherLibrary = "00000000-0000-0000-0000-000000000011"
        val broaderScope = verifiedTestScope("https://server.example", "account-A", listOf(library, otherLibrary))
        val outcome = MediaSearchRepository(transport, noCache).search(broaderScope, "Signal",
            filters = SearchMediaFilters(libraryIds = listOf(otherLibrary), groupType = PhoneSearchResultTab.Series))
        assertTrue(outcome is MediaSearchOutcome.Failure)
    }

    @Test fun typedGroupingIsEncodedOutsideHardFiltersAndEchoedByTransport() = runTest {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"groups":[],"total_groups":0,"policy_revision":1,"group_type":"series"}}"""))
            server.start()
            val transport = OkHttpMediaSearchTransport(OkHttpClient(), ServerConfig().apply { setUrl(server.url("/").toString()) })
            val filters = SearchMediaFilters(mediaType = "episode", libraryIds = listOf(library), groupType = PhoneSearchResultTab.Series)
            val response = transport.globalSearch(GlobalSearchRequest("Signal", filters = filters, groupType = filters.groupType?.mediaType))
            assertEquals("series", (response as ApiResult.Success).data.groupType)
            val body = Json.parseToJsonElement(server.takeRequest().body.readUtf8()).jsonObject
            assertEquals("series", body.getValue("group_type").jsonPrimitive.content)
            assertEquals("episode", body.getValue("filters").jsonObject.getValue("media_type").jsonPrimitive.content)
            assertFalse(body.getValue("filters").jsonObject.containsKey("group_type"))
        }
    }

    @Test fun cancelledAccountOrQueryRequestCannotPublishALateFailure() = runTest {
        val started = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        val transport = object : MediaSearchTransport {
            override val supportsGlobalSearch = true
            override suspend fun globalSearch(request: GlobalSearchRequest): ApiResult<GlobalSearchResponse> = withContext(NonCancellable) { started.complete(Unit); release.await(); ApiResult.NetworkError("old request failed") }
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("legacy")
        }
        var published: MediaSearchOutcome? = null
        val job = launch { published = MediaSearchRepository(transport, noCache).search(scope, "A") }
        started.await(); job.cancel(); release.complete(Unit); job.join()
        assertNull(published)
    }

    @Test fun discoveryIsExplicitPreservesExactFiltersAndRendersSeparateEvidence() = runTest {
        val requests = mutableListOf<DiscoveryRequest>()
        val transport = object : MediaSearchTransport {
            override val supportsGlobalSearch = true
            override suspend fun globalSearch(request: GlobalSearchRequest) = ApiResult.Success(page())
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("legacy")
            override suspend fun startDiscovery(request: DiscoveryRequest): ApiResult<DiscoveryStartResponse> {
                requests += request
                return ApiResult.Success(DiscoveryStartResponse("proposal", "run"))
            }
            override suspend fun readDiscovery(proposalId: String) = ApiResult.Success(DiscoveryRunRecord("succeeded", DiscoveryProposal(
                listOf(DiscoveryChoice(movie, "Signal", page().groups.first().card, listOf("Year: 2024"), "Catalog evidence used. Year: 2024")),
                DiscoveryCoverage(2001, 48, true), selectionContractVersion = 2,
            )))
        }
        val repository = MediaSearchRepository(transport, noCache)
        repository.search(scope, "quiet mysteries")
        assertTrue("Typing/Search must not dispatch Discovery", requests.isEmpty())
        val filters = SearchMediaFilters(mediaType = "movie", genres = listOf("Mystery"), yearRange = Json.parseToJsonElement("{\"min\":1990,\"max\":2024}"), libraryIds = listOf(library), groupType = PhoneSearchResultTab.Series)
        val outcome = repository.discover(scope, "quiet mysteries", filters) as MediaSearchOutcome.Results
        assertEquals(1, requests.size)
        assertFalse(requests.single().useWatchHistory)
        assertEquals(listOf(library), requests.single().libraryIds)
        assertEquals(listOf("movie"), requests.single().filters.mediaKinds)
        assertEquals(listOf("Mystery"), requests.single().filters.genresAny)
        assertEquals(1990, requests.single().filters.minYear)
        assertEquals(2024, requests.single().filters.maxYear)
        val row = outcome.rows.single() as SearchResultRow.Resolved
        assertEquals(listOf("Year: 2024"), row.discoveryFacts)
        assertEquals("Catalog evidence used. Year: 2024", row.discoveryInterpretation)
        assertTrue(outcome.discoveryCoverage!!.contains("2001"))
        val unsupported = repository.discover(scope, "quiet mysteries", filters.copy(ratingRange = JsonPrimitive(80))) as MediaSearchOutcome.Failure
        assertTrue(unsupported.message.contains("rating"))
        assertEquals("Unsupported filters must fail before model dispatch", 1, requests.size)
    }

    @Test fun discoveryRetainsCompleteMixedProposalWithoutInferringATabHardFilter() = runTest {
        val requests = mutableListOf<DiscoveryRequest>()
        val transport = object : MediaSearchTransport {
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("legacy")
            override suspend fun startDiscovery(request: DiscoveryRequest): ApiResult<DiscoveryStartResponse> {
                requests += request
                return ApiResult.Success(DiscoveryStartResponse("proposal", "run"))
            }
            override suspend fun readDiscovery(proposalId: String) = ApiResult.Success(DiscoveryRunRecord("succeeded", DiscoveryProposal(
                page().groups.map { group -> DiscoveryChoice(group.card.mediaId, group.card.title, group.card, emptyList(), "") },
                DiscoveryCoverage(20, 2, true), selectionContractVersion = 2,
            )))
        }
        val result = MediaSearchRepository(transport, noCache).discover(scope, "quiet mysteries",
            SearchMediaFilters(groupType = PhoneSearchResultTab.Movies)) as MediaSearchOutcome.Results
        assertTrue("Display tabs must not constrain inference", requests.single().filters.mediaKinds.isEmpty())
        assertEquals(listOf(movie, series), result.rows.map { it.sourceId })
        assertEquals(2, result.totalGroups)
        assertNull(result.nextCursor)
    }

    @Test fun currentDiscoveryRationaleRequiresSupportedSchemaAndExactChoice() = runTest {
        for ((contract, plan, evaluation, expected) in listOf(
            listOf(5, 3, 2, 1), listOf(5, 4, -1, 1), listOf(99, 4, 2, 0),
            listOf(5, 99, 2, 0), listOf(5, 4, 99, 0),
        )) {
            val rationale = DiscoverySelectionRationale(2, "A voyage beyond home", "Some intense scenes", listOf("model_knowledge"))
            val source = DiscoveryProposal(
                listOf(DiscoveryChoice(movie, "Signal", page().groups.first().card, listOf("Year: 2024"), "Legacy prose", rationale)),
                DiscoveryCoverage(20, 4, true), selectionContractVersion = contract.toLong(),
                queryPlan = Json.parseToJsonElement("{\"version\":$plan}").jsonObject,
                evaluation = if (evaluation == -1) null else Json.parseToJsonElement("{\"version\":$evaluation}").jsonObject,
            )
            val proposal = Json.decodeFromString(DiscoveryProposal.serializer(), Json.encodeToString(DiscoveryProposal.serializer(), source))
            val transport = object : MediaSearchTransport {
                override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("legacy search")
                override suspend fun startDiscovery(request: DiscoveryRequest) = ApiResult.Success(DiscoveryStartResponse("proposal", "run"))
                override suspend fun readDiscovery(proposalId: String) = ApiResult.Success(DiscoveryRunRecord("succeeded", proposal))
            }
            val result = MediaSearchRepository(transport, noCache).discover(scope, "space") as MediaSearchOutcome.Results
            val row = result.rows.single() as SearchResultRow.Resolved
            assertEquals(expected == 1, result.interpretationFor(row) != null)
            if (expected == 1) {
                assertTrue(result.interpretationFor(row)!!.contains("Model interpretation: A voyage beyond home"))
                assertTrue(result.interpretationFor(row)!!.contains("Includes model knowledge"))
                assertTrue(result.interpretationFor(row)!!.contains("Caveat: Some intense scenes"))
                assertFalse(result.interpretationFor(row)!!.contains("Legacy prose"))
            }
            assertNull(result.interpretationFor(row.copy(sourceId = series)))
            assertNull(result.interpretationFor(row.copy(discoveryInterpretation = "Another choice's explanation")))
        }
        assertNull(DiscoverySelectionRationale(99, "Unknown").displayText())
        assertNull(DiscoverySelectionRationale(2, "Reason", "Bad\nqualification").displayText())
    }

    @Test fun legacyAndUnknownDiscoveryKeepCardsAndFactsWithoutExplanationsOrImplicitRerun() = runTest {
        for (version in listOf<Long?>(null, 1L, 2L, 99L, 4_294_967_295L)) {
            val source = DiscoveryProposal(
                listOf(DiscoveryChoice(movie, "Signal", page().groups.first().card, listOf("Year: 2024"), "Retained historical text")),
                DiscoveryCoverage(20, 4, true), selectionContractVersion = version,
            )
            val encoded = Json.encodeToString(DiscoveryProposal.serializer(), source)
            val proposal = Json.decodeFromString(DiscoveryProposal.serializer(), encoded)
            if (version == null) assertFalse(encoded.contains("selection_contract_version"))
            val requests = mutableListOf<DiscoveryRequest>()
            val transport = object : MediaSearchTransport {
                override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("legacy search")
                override suspend fun startDiscovery(request: DiscoveryRequest): ApiResult<DiscoveryStartResponse> {
                    requests += request
                    return ApiResult.Success(DiscoveryStartResponse("proposal", "run"))
                }
                override suspend fun readDiscovery(proposalId: String) = ApiResult.Success(DiscoveryRunRecord("succeeded", proposal))
            }
            val repository = MediaSearchRepository(transport, noCache)
            val outcome = repository.discover(scope, "quiet mysteries") as MediaSearchOutcome.Results
            val row = outcome.rows.single() as SearchResultRow.Resolved
            assertEquals(movie, row.sourceId)
            assertEquals(listOf("Year: 2024"), row.discoveryFacts)
            assertEquals(version == 2L, row.discoveryInterpretation != null)
            assertEquals(version != 2L, outcome.discoveryExplanationNotice != null)
            // A retained row from an older client cannot bypass the view-time guard.
            val retainedRow = row.copy(discoveryInterpretation = "Old client prose")
            assertEquals(if (version == 2L) "Old client prose" else null, outcome.interpretationFor(retainedRow))
            assertEquals(encoded, Json.encodeToString(DiscoveryProposal.serializer(), proposal))
            assertEquals("Projection must not rerun Discover", 1, requests.size)
            repository.discover(scope, "quiet mysteries")
            assertEquals(2, requests.size)
            assertNotEquals("Explicit rerun needs a fresh operation identity", requests[0].requestId, requests[1].requestId)
        }
    }

    @Test fun eligibilityRetainsAndFiltersWithoutReinterpretingIntentOrCoverage() = runTest {
        for (version in listOf<Long?>(null, 1L, 99L)) {
            val source = DiscoveryProposal(
                listOf(DiscoveryChoice(movie, "Signal", page().groups.first().card, emptyList(), "")),
                DiscoveryCoverage(3210, 147, false, eligibleWorks = 438), selectionContractVersion = 2,
                eligibility = version?.let { DiscoveryEligibility(it, DiscoveryHardFilters(
                    genresAll = listOf("Science Fiction", "Mystery"), genresAny = listOf("Drama", "Adventure"),
                    minYear = 1970, maxYear = 1999,
                ), listOf("science fiction mysteries", "1970 through 1999")) },
            )
            val encoded = Json.encodeToString(DiscoveryProposal.serializer(), source)
            val proposal = Json.decodeFromString(DiscoveryProposal.serializer(), encoded)
            val requests = mutableListOf<DiscoveryRequest>()
            val transport = object : MediaSearchTransport {
                override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("legacy")
                override suspend fun startDiscovery(request: DiscoveryRequest): ApiResult<DiscoveryStartResponse> {
                    requests += request
                    return ApiResult.Success(DiscoveryStartResponse("proposal", "run"))
                }
                override suspend fun readDiscovery(proposalId: String) = ApiResult.Success(DiscoveryRunRecord("succeeded", proposal))
            }
            val outcome = MediaSearchRepository(transport, noCache).discover(scope, "classic sci-fi from before CGI") as MediaSearchOutcome.Results
            assertEquals(source.eligibility, outcome.discoveryEligibility)
            assertEquals(version == 1L, outcome.discoveryRequirements != null)
            if (version == 1L) {
                assertTrue(outcome.discoveryRequirements!!.contains("Science Fiction + Mystery"))
                assertTrue(outcome.discoveryRequirements!!.contains("Drama or Adventure"))
            }
            assertEquals("3210 scanned · 438 eligible · 147 considered · Partial scan", outcome.discoveryCoverage)
            assertEquals("No client-invented year for semantic intent", null, requests.single().filters.maxYear)
            assertEquals("classic sci-fi from before CGI", requests.single().prompt)
            assertEquals(encoded, Json.encodeToString(DiscoveryProposal.serializer(), proposal))
        }
        val old = Json.decodeFromString(DiscoveryProposal.serializer(), """{"choices":[],"coverage":{"scanned_works":12,"candidate_works":7,"complete":true}}""")
        assertNull(old.eligibility)
        assertNull(old.coverage.eligibleWorks)
        assertFalse(Json.encodeToString(DiscoveryHardFilters.serializer(), DiscoveryHardFilters()).contains("genres_all"))
    }

    @Test fun cancelledDiscoveryCancelsALatePreparedRun() = runTest {
        val started = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        val cancellations = mutableListOf<String>()
        val transport = object : MediaSearchTransport {
            override suspend fun queryMedia(searchText: String, limit: Int): ApiResult<List<SearchMediaWithStatus>> = error("legacy")
            override suspend fun startDiscovery(request: DiscoveryRequest): ApiResult<DiscoveryStartResponse> = withContext(NonCancellable) {
                started.complete(Unit); release.await(); ApiResult.Success(DiscoveryStartResponse("late-proposal", "run"))
            }
            override suspend fun cancelDiscovery(proposalId: String): ApiResult<kotlinx.serialization.json.JsonObject> { cancellations += proposalId; return ApiResult.Success(kotlinx.serialization.json.JsonObject(emptyMap())) }
        }
        var published: MediaSearchOutcome? = null
        val job = launch { published = MediaSearchRepository(transport, noCache).discover(scope, "quiet mysteries") }
        started.await(); job.cancel(); release.complete(Unit); job.join()
        assertNull(published)
        assertEquals(listOf("late-proposal"), cancellations)
    }

    @Test fun discoveryTransportUsesRunReadAndSlashCancelEndpoints() = runTest {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"proposal_id":"proposal","run_id":"run"}}"""))
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"status":"queued"}}"""))
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"run_id":"run","cancelled":true}}"""))
            server.start()
            val transport = OkHttpMediaSearchTransport(OkHttpClient(), ServerConfig().apply { setUrl(server.url("/").toString()) })
            assertTrue(transport.startDiscovery(DiscoveryRequest(prompt = "quiet mysteries", pipeline = DiscoveryPipelineOptions())) is ApiResult.Success)
            val start = server.takeRequest()
            assertEquals("/api/v1/discovery/runs", start.path)
            val body = Json.parseToJsonElement(start.body.readUtf8()).jsonObject
            assertEquals("false", body.getValue("use_watch_history").jsonPrimitive.content)
            val pipeline = body.getValue("pipeline").jsonObject
            assertEquals("luna", pipeline.getValue("planner_profile").jsonPrimitive.content)
            assertEquals("luna", pipeline.getValue("selector_profile").jsonPrimitive.content)
            assertEquals("true", pipeline.getValue("classifier_enabled").jsonPrimitive.content)
            assertEquals("4096", pipeline.getValue("max_evaluated_candidates").jsonPrimitive.content)
            assertTrue(transport.readDiscovery("proposal") is ApiResult.Success)
            assertEquals("/api/v1/discovery/proposals/proposal", server.takeRequest().path)
            assertTrue(transport.cancelDiscovery("proposal") is ApiResult.Success)
            assertEquals("/api/v1/discovery/proposals/proposal/cancel", server.takeRequest().path)
        }
    }

    @Test fun discoveryRequestRejectsMissingOrNullPipeline() {
        for (settings in listOf("", ",\"pipeline\":null")) {
            val encoded = """{"prompt":"quiet mysteries"$settings}"""
            val failure = runCatching { Json.decodeFromString(DiscoveryRequest.serializer(), encoded) }.exceptionOrNull()
            assertTrue("Unsupported settings must not become a discovery request", failure is kotlinx.serialization.SerializationException)
        }
    }

    @Test fun transportSendsDedicatedGroupedQueryAndCursor() = runTest {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setBody("""{"status":"success","data":{"groups":[{"id":"movie:1","card":{"id":"movie:1","media_id":{"Movie":"00000000-0000-0000-0000-000000000001"},"library_id":"$library","title":"Signal","media":{"Movie":{}}},"primary_match":{"tier":"exact","field":"title","label":"Title match"},"episodes":[],"total_matching_episodes":0}],"total_groups":1,"next_cursor":null,"policy_revision":1}}"""))
            server.start()
            val transport = OkHttpMediaSearchTransport(OkHttpClient(), ServerConfig().apply { setUrl(server.url("/").toString()) })
            val result = transport.globalSearch(GlobalSearchRequest("  Signal  ", pageSize = 999, cursor = "bound-cursor"))
            assertTrue(result is ApiResult.Success)
            val request = server.takeRequest()
            assertEquals("/api/v1/search", request.path)
            val body = request.body.readUtf8()
            assertTrue(body.contains("\"text\":\"Signal\""))
            assertTrue(body.contains("\"page_size\":100"))
            assertTrue(body.contains("\"cursor\":\"bound-cursor\""))
        }
    }
}
