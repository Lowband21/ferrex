package com.ferrex.android.core.search

import com.ferrex.android.core.browse.LibraryIndexBinding
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files

@OptIn(ExperimentalCoroutinesApi::class)
class DiscoveryConsideredControllerTest {
    private fun id(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
    private fun work(n: Int, type: SearchMediaType = SearchMediaType.Movie) = SearchMediaId(type, id(n))
    private val access = ContentAccessSnapshot(id(1), id(2), 3, 4, listOf(id(3)), "2026-10-18T00:00:00Z", "2026-10-19T00:00:00Z")
    private val authority = DiscoveryAuthority(id(1), id(2), 3, 4)
    private val scope = ServerCacheScope.from("http://considered.test", id(1))
    private val binding = PhoneSearchBinding(scope, RouteRestoreBinding(RouteRestoreIdentity(scope.canonicalServerUrl, id(1), "login", id(2)), "session", "grant", 1, setOf(id(3))))
    private val query = "An evening of mysteries"
    private val filters = SearchMediaFilters()
    private val request = DiscoveryRequest(id(4), query, DiscoveryPipelineOptions())
    private val plan = buildJsonObject { put("version", 4) }
    private val operation = DiscoveryOperation(request.requestId, authority, DiscoveryRunRecord("succeeded", DiscoveryProposal(
        listOf(work(10), work(11, SearchMediaType.Series)).map { DiscoveryChoice(it, "Title ${it.id}", GlobalSearchCard(it.id, it, id(3), "Title ${it.id}"), emptyList(), "") },
        DiscoveryCoverage(80, 80, true), queryPlan = plan, evaluation = buildJsonObject { put("version", 2); put("revision", "evidence-v1"); put("query_plan_revision", discoveryPlanHash(plan)) },
        id = id(6), runId = id(7), ownerId = id(1), serverId = id(2), policyRevision = 3, corpusRevision = 4, request = request),
        proposalId = id(6), runId = id(7)), "proposal-v1", DiscoveryRule(1, request.filters, request.pipeline, query, emptyList(), request.filters, emptyList(), 8, false))
    private val original get() = DiscoveryReviewRecord(origin = scope.canonicalServerUrl, authority = authority, query = query, filters = filters,
        current = operation, selected = listOf(work(11, SearchMediaType.Series)), kept = listOf(work(10)))
    private fun candidate(n: Int, type: SearchMediaType = SearchMediaType.Movie, judged: Boolean = true) = DiscoveryConsideredCandidate(
        work(n, type), "Candidate $n", card = GlobalSearchCard(id(n), work(n, type), id(3), "Candidate $n"), evidenceHash = "hash-$n",
        judgment = if (!judged) null else DiscoveryCandidateJudgment(1, work(n, type), "model-fixture", "rubric-v1", 4, "hash-$n", evidenceSufficient = false),
        classified = judged, inspected = false, selected = false, uncertain = true, rank = n.toLong())
    private fun page(items: List<DiscoveryConsideredCandidate> = listOf(candidate(20), candidate(21, SearchMediaType.Series)), next: String? = null,
                     op: DiscoveryOperation = operation, total: Long = 80) = DiscoveryConsideredPage(1, op.record.proposalId!!, op.proposalRevision!!,
        op.consideredBinding()!!.evidenceRevision, items, next, total)
    private class Memory(var record: DiscoveryReviewRecord) : DiscoveryReviewStore {
        var fail = false
        override fun read(scope: DiscoveryReviewScope) = record
        override fun write(scope: DiscoveryReviewScope, record: DiscoveryReviewRecord) { check(!fail); record.validate(); this.record = record }
    }
    private inner class Port : MediaSearchTransport {
        val operations = mutableMapOf(operation.requestId to operation)
        val pages = mutableListOf<Pair<String?, DiscoveryConsideredSort>>()
        val lookups = mutableListOf<List<SearchMediaId>>()
        val posts = mutableListOf<DiscoveryPreparedCommand>()
        var load: suspend (String?, DiscoveryConsideredSort) -> ApiResult<DiscoveryConsideredPage> = { _, _ -> ApiResult.Success(page()) }
        var lookup: suspend (String, List<SearchMediaId>) -> ApiResult<DiscoveryConsideredPage> = { proposal, ids ->
            ApiResult.Success(page(ids.reversed().map { candidate(it.id.takeLast(12).toInt(), it.type) }, op = operations.values.first { it.record.proposalId == proposal })) }
        override suspend fun queryMedia(searchText: String, limit: Int) = ApiResult.Success(emptyList<SearchMediaWithStatus>())
        override suspend fun readDiscoveryOperation(scope: ServerCacheScope, requestId: String) = operations[requestId]?.let { ApiResult.Success(it) } ?: ApiResult.HttpError(404, "not found")
        override suspend fun readConsidered(scope: ServerCacheScope, proposalId: String, cursor: String?, sort: DiscoveryConsideredSort): ApiResult<DiscoveryConsideredPage> {
            pages += cursor to sort; return load(cursor, sort)
        }
        override suspend fun lookupConsidered(scope: ServerCacheScope, proposalId: String, mediaIds: List<SearchMediaId>): ApiResult<DiscoveryConsideredPage> {
            lookups += mediaIds; return lookup(proposalId, mediaIds)
        }
        override suspend fun submitDiscoveryCommand(scope: ServerCacheScope, command: DiscoveryPreparedCommand): ApiResult<DiscoverySubmission> {
            posts += command; return ApiResult.NetworkError("response lost")
        }
    }
    private inner class Context(test: TestScope, val store: DiscoveryReviewStore = Memory(original), val port: Port = Port()) {
        var current = true
        var grant = access
        val owner = DiscoveryReviewController(test.backgroundScope, port, store, { current }, { grant }, StandardTestDispatcher(test.testScheduler), pollMillis = 1)
        val phone = PhoneSearchController(test.backgroundScope, { _, text, _, _ -> MediaSearchOutcome.NoResults(text) },
            current = { current }, permitted = { _, _ -> true }, debounceMillis = 0, review = owner)
        init { phone.bind(binding, query, PhoneSearchResultTab.Movies, filters, true) }
    }

    @Test fun explicitAdditionsKeepOrderAndEvidenceInExistingSaveAndRefinementPorts() = runTest {
        val c = Context(this); runCurrent(); c.owner.openConsidered(); runCurrent()
        c.owner.toggleConsidered(work(20)); runCurrent(); c.owner.toggleConsidered(work(21, SearchMediaType.Series)); runCurrent()
        c.owner.toggleKeep(work(20)); c.owner.toggleSelection(work(20)); runCurrent()
        val expected = listOf(work(10), work(11, SearchMediaType.Series), work(20), work(21, SearchMediaType.Series))
        assertEquals(expected, c.owner.state.value.reviewedIds)
        assertEquals(original.selected + work(20), c.owner.state.value.record!!.selected)
        assertEquals(original.kept + work(20), c.owner.state.value.record!!.kept)
        c.owner.reviewSave(); runCurrent()
        val save = c.owner.state.value.saveReview()!!
        assertEquals(expected, save.reviewedMediaIds); assertEquals("evidence-v1", save.evidenceRevision)
        assertEquals(operation.canonicalRule, save.canonicalRule); assertTrue(save.pinnedMediaIds.isEmpty())
        val collectionBinding = CollectionAuthoringBinding(CollectionAuthority(scope.canonicalServerUrl, id(1), "session", "grant", 1), LibraryIndexBinding(binding.route, 3, 4))
        val capture = c.owner.state.value.collectionCapture(collectionBinding)!!
        assertEquals(expected.map { CollectionMediaId(it.type.routeSegment, it.id) }, capture.reviewedMediaIds)
        assertEquals("evidence-v1", capture.evidenceRevision); assertEquals(operation.canonicalRule, capture.rule)
        assertTrue(capture.pinnedMediaIds.isEmpty())
        c.owner.toggleSavePin(work(20)); runCurrent()
        assertEquals(listOf(work(20)), c.owner.state.value.saveReview()!!.pinnedMediaIds)
        c.owner.closeSave(); runCurrent(); c.owner.refine(instruction = "More hopeful"); runCurrent(); c.owner.reviewDraft(); runCurrent()
        c.owner.continueRefinement(); runCurrent()
        val command = DiscoveryCommandJson.decodeFromString<DiscoveryRefinementRequest>(c.port.posts.single().body)
        assertEquals(expected, command.reviewedMediaIds)
        assertEquals(listOf(work(10), work(20), work(21, SearchMediaType.Series)), command.keepMediaIds)
        assertEquals(id(6), command.baseProposalId); assertEquals("proposal-v1", command.baseRevision)
        c.phone.close()
    }

    @Test fun pagesRejectDifferentRevisionAuthorityDuplicatesAndCursorCycles() = runTest {
        val good = page()
        assertFalse(operation.consideredBinding()!!.admits(good, operation, access.copy(policyRevision = 5), null))
        val bad = listOf(good.copy(proposalId = id(90)), good.copy(proposalRevision = "different"), good.copy(evidenceRevision = "different"),
            good.copy(items = listOf(candidate(20), candidate(20))), good.copy(items = listOf(candidate(20).copy(card = candidate(20).card!!.copy(libraryId = id(90))))),
            good.copy(nextCursor = "same"), good.copy(items = emptyList(), nextCursor = "next"))
        for (response in bad) {
            val c = Context(this); c.port.load = { _, _ -> ApiResult.Success(response) }; runCurrent(); c.owner.openConsidered(); runCurrent()
            if (response.nextCursor == "same") { c.owner.nextConsidered(); runCurrent() }
            assertNull(c.owner.state.value.considered.page)
            assertNotNull(c.owner.state.value.considered.error)
            assertTrue(c.owner.state.value.record!!.additions.isEmpty()); assertTrue(c.port.posts.isEmpty())
            c.phone.close()
        }
    }

    @Test fun unresolvedFactsStayHonestAndCannotBecomeJudgedAdditions() = runTest {
        val c = Context(this); c.port.load = { _, _ -> ApiResult.Success(page(listOf(candidate(20, judged = false)))) }; runCurrent()
        c.owner.openConsidered(); runCurrent()
        assertTrue(c.owner.state.value.considered.page!!.items.single().status.contains("Unresolved"))
        c.owner.toggleConsidered(work(20)); c.owner.addConsideredPage(SearchMediaType.Movie); runCurrent()
        assertEquals(original.kept, c.owner.state.value.record!!.kept)
        assertTrue(c.owner.state.value.record!!.additions.isEmpty()); assertTrue(c.port.posts.isEmpty())
        c.phone.close()
    }

    @Test fun latePagesCannotOverwriteSortCloseOrReplacementAuthority() = runTest {
        val c = Context(this); val delayed = CompletableDeferred<DiscoveryConsideredPage>()
        c.port.load = { _, sort -> if (sort == DiscoveryConsideredSort.Relevance) ApiResult.Success(withContext(NonCancellable) { delayed.await() }) else ApiResult.Success(page(listOf(candidate(30)))) }
        runCurrent(); c.owner.openConsidered(); runCurrent(); c.owner.sortConsidered(DiscoveryConsideredSort.Title); runCurrent()
        delayed.complete(page()); runCurrent()
        assertEquals(work(30), c.owner.state.value.considered.page!!.items.single().mediaId)
        c.owner.closeConsidered(); runCurrent(); c.owner.toggleConsidered(work(30)); runCurrent()
        assertNull(c.owner.state.value.record!!.consideredView); assertTrue(c.owner.state.value.record!!.additions.isEmpty())
        val late = CompletableDeferred<DiscoveryConsideredPage>(); c.port.load = { _, _ -> ApiResult.Success(withContext(NonCancellable) { late.await() }) }
        c.owner.openConsidered(); runCurrent(); c.grant = access.copy(policyRevision = 5)
        c.phone.bind(binding.copy(route = binding.route.copy(epoch = 2)), query, PhoneSearchResultTab.Movies, filters, true); runCurrent()
        late.complete(page()); runCurrent()
        assertNull(c.owner.state.value.record); assertNull(c.owner.state.value.considered.page)
        c.phone.close()
    }

    @Test fun pagingRetainsOnePageAndCanonicalDetailsReturnToTheSameContext() = runTest {
        val c = Context(this)
        c.port.load = { cursor, _ -> val index = cursor?.removePrefix("page")?.toInt() ?: 0
            ApiResult.Success(page((0 until 40).map { candidate(100 + index * 40 + it) }, if (index == 7) null else "page${index + 1}", total = 320)) }
        runCurrent(); c.owner.openConsidered(); runCurrent()
        val firstIdentity = c.phone.state.value.identityKey
        for (i in 1..7) { c.owner.nextConsidered(); runCurrent(); assertEquals(40, c.owner.state.value.considered.page!!.items.size) }
        assertEquals(8, c.port.pages.size); assertNull(c.owner.state.value.considered.page!!.nextCursor)
        assertTrue(c.owner.state.value.record!!.additions.isEmpty()); assertFalse(c.phone.accepts(firstIdentity, c.phone.state.value.generation))
        val before = c.phone.state.value
        assertEquals(SearchDetailTarget(SearchMediaType.Movie, id(380), id(3)), (before.rows.first().row as SearchResultRow.Resolved).target)
        c.phone.bind(binding, query, PhoneSearchResultTab.Movies, filters, false); c.phone.bind(binding, query, PhoneSearchResultTab.Movies, filters, true); runCurrent()
        assertEquals(before.rows, c.phone.state.value.rows); assertEquals(8, c.port.pages.size)
        c.owner.previousConsidered(); runCurrent(); assertEquals(work(340), c.phone.state.value.rows.first().row.sourceId)
        c.owner.closeConsidered(); runCurrent(); assertEquals(query, c.phone.state.value.query)
        assertEquals(original.kept, c.owner.state.value.record!!.kept); assertEquals(filters, c.phone.state.value.hardFilters)
        assertTrue(c.port.posts.isEmpty()); c.phone.close()
    }

    @Test fun durableNavigationRoundtripAndAddedLookupPreserveExactOriginalAndReviewedOrder() = runTest {
        val directory = Files.createTempDirectory("considered-recovery")
        try {
            val store = FileDiscoveryReviewStore { directory }; val namespace = DiscoveryReviewScope(scope.canonicalServerUrl, id(2), id(1)); store.write(namespace, original)
            val file = Files.walk(directory).use { it.filter { p -> p.fileName.toString().endsWith(".json") }.findFirst().get() }; val originalBytes = Files.readAllBytes(file)
            val c = Context(this, store); runCurrent(); c.owner.openConsidered(); runCurrent(); c.owner.closeConsidered(); runCurrent()
            assertArrayEquals(originalBytes, Files.readAllBytes(file))
            c.owner.openConsidered(); runCurrent(); c.owner.toggleConsidered(work(21, SearchMediaType.Series)); runCurrent(); c.owner.toggleConsidered(work(20)); runCurrent()
            val before = c.owner.state.value.record!!; val saved = Files.readAllBytes(file); c.phone.close()
            val recovered = Context(this, store); runCurrent()
            assertEquals(listOf(work(21, SearchMediaType.Series), work(20)), recovered.port.lookups.single())
            assertEquals(before.additions.map { it.mediaId }, recovered.owner.state.value.record!!.additions.map { it.mediaId })
            assertArrayEquals(saved, Files.readAllBytes(file)); assertTrue(recovered.port.posts.isEmpty())
            recovered.owner.reviewSave(); runCurrent()
            assertEquals(listOf(work(10), work(11, SearchMediaType.Series), work(21, SearchMediaType.Series), work(20)), recovered.owner.state.value.saveReview()!!.reviewedMediaIds)
            recovered.phone.close()
        } finally { directory.toFile().deleteRecursively() }
    }

    @Test fun expiredCredentialsWhileReadingAlternativesLeaveAReadOnlyWayBack() = runTest {
        val port = Port()
        val memory = Memory(original)
        val c = Context(this, memory, port)
        runCurrent()
        port.load = { _, _ -> ApiResult.HttpError(401, "expired") }
        c.owner.openConsidered()
        runCurrent()
        assertTrue(c.owner.state.value.stalled)
        assertNull(c.owner.state.value.record)
        assertTrue(c.phone.state.value.rows.isEmpty())
        val stored = memory.record
        assertNotNull(stored.consideredView)
        port.load = { _, _ -> ApiResult.Success(page()) }
        c.owner.check()
        runCurrent()
        assertTrue(c.owner.state.value.consideredOpen)
        assertEquals(page().items, c.owner.state.value.considered.page?.items)
        assertEquals(stored, memory.record)
        assertEquals(2, port.pages.size)
        assertTrue(port.posts.isEmpty())
        c.phone.close()
    }

    @Test fun checkingAnAddedTitleAfterReconnectingKeepsTheSavedOrder() = runTest {
        val port = Port()
        val stored = original.copy(additions = listOf(candidate(21), candidate(20)))
        val memory = Memory(stored)
        val read = port.lookup
        port.lookup = { _, _ -> ApiResult.HttpError(401, "expired") }
        val c = Context(this, memory, port)
        runCurrent()
        assertTrue(c.owner.state.value.stalled)
        assertNull(c.owner.state.value.record)
        assertTrue(c.phone.state.value.rows.isEmpty())
        assertFalse(c.owner.state.value.canSave)
        port.lookup = read
        c.owner.check()
        runCurrent()
        assertTrue(c.owner.state.value.canSave)
        assertEquals(stored.additions, c.owner.state.value.record?.additions)
        assertEquals(stored, memory.record)
        assertEquals(2, port.lookups.size)
        assertTrue(port.posts.isEmpty())
        c.phone.close()
    }

    @Test fun incompleteLookupBlocksSaveUntilExplicitReadRetryWithoutReplacingTheIntent() = runTest {
        val stored = original.copy(additions = listOf(candidate(20), candidate(21)))
        val memory = Memory(stored); val port = Port(); port.lookup = { _, _ -> ApiResult.Success(page(listOf(candidate(20)))) }
        val c = Context(this, memory, port); runCurrent()
        assertFalse(c.owner.state.value.additionsVerified); assertFalse(c.owner.state.value.canSave)
        assertEquals(stored, memory.record); assertTrue(port.posts.isEmpty())
        port.lookup = { _, ids -> ApiResult.Success(page(ids.map { candidate(it.id.takeLast(12).toInt()) })) }
        c.owner.retryAddedTitles(); runCurrent()
        assertTrue(c.owner.state.value.additionsVerified); assertTrue(c.owner.state.value.canSave)
        assertEquals(2, port.lookups.size); assertTrue(port.posts.isEmpty()); assertEquals(stored, memory.record)
        c.phone.close()
    }

    @Test fun failedViewPersistencePreventsReadAndNeverChangesWorkingMembership() = runTest {
        val memory = Memory(original); val c = Context(this, memory); runCurrent(); memory.fail = true
        c.owner.openConsidered(); runCurrent()
        assertTrue(c.port.pages.isEmpty()); assertEquals(original, memory.record)
        assertFalse(c.owner.state.value.canSave); c.owner.closeConsidered(); runCurrent()
        assertNull(c.owner.state.value.record!!.consideredView); c.phone.close()
    }
    @Test fun immutableSnapshotTotalCannotShiftBetweenPages() = runTest {
        val c = Context(this)
        c.port.load = { cursor, _ -> ApiResult.Success(if (cursor == null) page(next = "next") else page(total = 81)) }
        runCurrent(); c.owner.openConsidered(); runCurrent(); c.owner.nextConsidered(); runCurrent()
        assertNull(c.owner.state.value.considered.page); assertNotNull(c.owner.state.value.considered.error)
        assertTrue(c.owner.state.value.record!!.additions.isEmpty()); assertTrue(c.port.posts.isEmpty()); c.phone.close()
    }

    @Test fun pendingRefinementWithAdditionsRestoresUnknownWithoutInferenceOrCandidateReplay() = runTest {
        val ids = listOf(work(10), work(11, SearchMediaType.Series), work(20))
        val command = DiscoveryPreparedCommand.refine(DiscoveryRefinementRequest(id(30), id(6), "proposal-v1", ids,
            scope = DiscoveryRefinementScope.Remaining, steering = DiscoverySteering(DiscoveryRefinementTarget.Results, "More hopeful"), keepMediaIds = listOf(work(20))))
        val stored = original.copy(additions = listOf(candidate(20)), pending = command)
        val memory = Memory(stored); val c = Context(this, memory); runCurrent()
        assertEquals(command, c.owner.state.value.record!!.pending)
        assertEquals(DiscoveryReviewPhase.Unknown, c.owner.state.value.phase)
        c.owner.openConsidered(); c.owner.reviewSave(); runCurrent()
        assertTrue(c.port.pages.isEmpty()); assertTrue(c.port.posts.isEmpty()); assertFalse(c.owner.state.value.canSave)
        assertEquals(stored, memory.record); c.phone.close()
    }

    @Test fun reconsiderCanRestoreAnExplicitAdditionFromItsOriginalHistorySnapshot() = runTest {
        val nextRequest = request.copy(requestId = id(14))
        val nextRule = operation.rule.copy(filters = operation.rule.filters.copy(excludeMediaIds = listOf(work(20))))
        val nextOperation = DiscoveryOperation(id(14), authority, operation.record.copy(proposalId = id(15), runId = id(16),
            proposal = operation.record.proposal!!.copy(id = id(15), runId = id(16), request = nextRequest)), "proposal-v2", nextRule)
        val checkpoint = DiscoveryReviewCheckpoint(operation, original.selected, original.kept, listOf(work(20)), listOf(candidate(20)))
        val memory = Memory(original.copy(current = nextOperation, excluded = listOf(work(20)), history = listOf(checkpoint)))
        val port = Port().apply { operations[nextOperation.requestId] = nextOperation }
        val c = Context(this, memory, port); runCurrent()
        port.lookup = { _, _ -> ApiResult.HttpError(409, "snapshot unavailable") }
        c.owner.reconsider(work(20)); runCurrent()
        assertEquals(nextOperation, c.owner.state.value.record!!.current)
        assertTrue(c.owner.state.value.editable)
        assertEquals(nextOperation, memory.record.current)
        port.lookup = { _, _ -> ApiResult.Success(page(listOf(candidate(20)))) }
        c.owner.reconsider(work(20)); runCurrent()
        assertEquals(operation, c.owner.state.value.record!!.current)
        assertEquals(listOf(work(20)), c.owner.state.value.record!!.additions.map { it.mediaId })
        assertFalse(work(20) in c.owner.state.value.record!!.excluded)
        assertTrue(work(20) in c.owner.state.value.reviewedIds); assertTrue(c.owner.state.value.canSave)
        assertTrue(port.posts.isEmpty()); c.phone.close()
    }

}
