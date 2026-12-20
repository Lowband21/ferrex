package com.ferrex.android.core.search

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files

@OptIn(ExperimentalCoroutinesApi::class)
class DiscoveryReviewControllerTest {
    private fun id(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
    private val authority = DiscoveryAuthority(id(1), id(2), 3, 4)
    private val access = ContentAccessSnapshot(id(1), id(2), 3, 4, listOf(id(3)), "2026-10-18T00:00:00Z", "2026-10-19T00:00:00Z")
    private val scope = ServerCacheScope.from("http://review.test", id(1))
    private val binding = PhoneSearchBinding(scope, RouteRestoreBinding(RouteRestoreIdentity(scope.canonicalServerUrl, id(1), "login", id(2)),
        "session", "grant", 1, setOf(id(3))))
    private val query = "Quiet space adventures"
    private val filters = SearchMediaFilters(genres = listOf("Adventure"))
    private fun work(n: Int) = SearchMediaId(if (n == 12) SearchMediaType.Series else SearchMediaType.Movie, id(n))
    private fun choice(n: Int) = DiscoveryChoice(work(n), "Title $n", GlobalSearchCard(id(n), work(n), id(3), "Title $n"), emptyList(), "")
    private val discoveryProposalIds = mutableMapOf<String, String>()
    private fun operation(command: DiscoveryPreparedCommand, status: String = "succeeded"): DiscoveryOperation {
        val refinement = if (command.kind == DiscoveryCommandKind.Refine) DiscoveryCommandJson.decodeFromString<DiscoveryRefinementRequest>(command.body) else null
        val request = DiscoveryRequest(command.requestId, if (refinement == null) query else "{\"original_intent\":\"private executable envelope\"}", DiscoveryPipelineOptions(),
            filters = filters.toDiscoveryFilters())
        val hard = filters.toDiscoveryFilters().copy(excludeMediaIds = refinement?.excludeMediaIds.orEmpty())
        val rule = DiscoveryRule(1, hard, request.pipeline, query, emptyList(), hard, emptyList(), 8, false)
        val proposalId = if (refinement == null) discoveryProposalIds.getOrPut(command.requestId) { id(20 + discoveryProposalIds.size * 10) } else id(21)
        return DiscoveryOperation(command.requestId, authority,
            DiscoveryRunRecord(status, if (status != "succeeded") null else DiscoveryProposal(
                listOf(choice(11), choice(12), choice(13)).filter { it.mediaId !in refinement?.excludeMediaIds.orEmpty() }, DiscoveryCoverage(3, 3, true),
                id = proposalId, runId = id(22), ownerId = id(1), serverId = id(2), policyRevision = 3, corpusRevision = 4, request = request),
                proposalId = proposalId, runId = id(22)), if (status == "succeeded") "revision-${command.requestId}" else null, rule, refinement)
    }
    private class Store : DiscoveryReviewStore {
        var record: DiscoveryReviewRecord? = null
        var failWrites = false
        override fun read(scope: DiscoveryReviewScope) = record
        override fun write(scope: DiscoveryReviewScope, record: DiscoveryReviewRecord) { check(!failWrites); record.validate(); this.record = record }
    }
    private inner class Transport(private val store: Store) : MediaSearchTransport {
        val posts = mutableListOf<DiscoveryPreparedCommand>()
        val reads = mutableListOf<String>()
        val operations = mutableMapOf<String, DiscoveryOperation>()
        var unknown = false
        var cancels = 0
        var delayedRead: CompletableDeferred<DiscoveryOperation>? = null
        var readError: Int? = null
        override suspend fun queryMedia(searchText: String, limit: Int) = ApiResult.Success(emptyList<SearchMediaWithStatus>())
        override suspend fun submitDiscoveryCommand(scope: ServerCacheScope, command: DiscoveryPreparedCommand): ApiResult<DiscoverySubmission> {
            assertEquals("intent must be durable before submission", command, store.record?.pending)
            posts += command
            if (unknown) return ApiResult.NetworkError("response lost")
            operations[command.requestId] = operation(command)
            return ApiResult.Success(DiscoverySubmission.Started(DiscoveryStartResponse(id(20), id(22))))
        }
        override suspend fun readDiscoveryOperation(scope: ServerCacheScope, requestId: String): ApiResult<DiscoveryOperation> {
            reads += requestId
            readError?.let { return ApiResult.HttpError(it, "fixture response") }
            delayedRead?.let { return ApiResult.Success(withContext(NonCancellable) { it.await() }) }
            return operations[requestId]?.let { ApiResult.Success(it) } ?: ApiResult.HttpError(404, "not found")
        }
        override suspend fun cancelReviewedDiscovery(scope: ServerCacheScope, proposalId: String): ApiResult<JsonObject> {
            assertTrue(store.record!!.cancelRequested)
            cancels++
            val pending = store.record!!.pending!!
            operations[pending.requestId] = operation(pending, "cancelled")
            return ApiResult.Success(buildJsonObject { put("cancelled", true) })
        }
    }
    private fun TestScope.owner(store: Store, transport: Transport, current: () -> Boolean = { true }) =
        DiscoveryReviewController(backgroundScope, transport, store, { current() }, { access }, StandardTestDispatcher(testScheduler), pollMillis = 1)

    @Test fun longRunningDiscoverySettlesWithoutResubmissionOrManualCheck() = runTest {
        val store = Store()
        val first = CompletableDeferred<DiscoveryOperation>()
        val transport = Transport(store).apply { delayedRead = first }
        val owner = DiscoveryReviewController(backgroundScope, transport, store, { true }, { access }, StandardTestDispatcher(testScheduler))
        owner.bind(binding); runCurrent()
        owner.start(query, filters); runCurrent()
        val command = transport.posts.single()
        val running = operation(command, "running").copy(activeStage = "evidence")
        transport.operations[command.requestId] = running
        transport.delayedRead = null
        first.complete(running)
        advanceTimeBy(300_000L)
        assertEquals("evidence", owner.state.value.activeStage)
        transport.readError = 503
        runCurrent()
        transport.readError = null
        transport.operations[command.requestId] = operation(command)
        advanceTimeBy(1500L); runCurrent()
        assertEquals(command.requestId, store.record!!.current?.requestId)
        assertEquals(DiscoveryReviewPhase.Ready, owner.state.value.phase)
        assertEquals(listOf(command), transport.posts)
        assertEquals(0, transport.cancels)
        owner.close()
    }

    @Test fun refinementKeepsHumanIntentAndDecisionsAndCancelDraftNeverSubmits() = runTest {
        val store = Store(); val transport = Transport(store); val owner = owner(store, transport)
        owner.bind(binding); runCurrent(); assertTrue(transport.posts.isEmpty())
        owner.start(query, filters); runCurrent()
        owner.toggleKeep(work(11)); runCurrent(); owner.toggleSelection(work(13)); runCurrent(); owner.exclude(work(12)); runCurrent()
        owner.refine(DiscoveryRefinementTarget.Quality(work(13), "tone"), "Less bleak"); runCurrent()
        owner.draftScope(DiscoveryDraftScope.Selection); runCurrent()
        assertNotNull(owner.state.value.draftError)
        owner.draftScope(DiscoveryDraftScope.Remaining); runCurrent(); owner.reviewDraft(); runCurrent()
        assertTrue(owner.state.value.record!!.draft!!.reviewing)
        owner.cancelDraft(); runCurrent(); assertEquals(1, transport.posts.size)
        assertEquals(listOf(work(11)), owner.state.value.record!!.kept)
        assertEquals(listOf(work(12)), owner.state.value.record!!.excluded)
        owner.refine(DiscoveryRefinementTarget.Title(work(13))); runCurrent()
        owner.editDraft("More hopeful"); owner.editDraft("More hopeful endings"); runCurrent()
        assertEquals("More hopeful endings", owner.state.value.record!!.draft!!.instruction)
        owner.reviewDraft(); runCurrent(); owner.continueRefinement(); runCurrent()
        assertEquals(2, transport.posts.size)
        val command = DiscoveryCommandJson.decodeFromString<DiscoveryRefinementRequest>(transport.posts.last().body)
        assertEquals(id(20), command.baseProposalId)
        assertEquals(listOf(work(11)), command.keepMediaIds)
        assertEquals(listOf(work(12)), command.excludeMediaIds)
        assertEquals(listOf(work(11), work(12), work(13)), command.reviewedMediaIds)
        assertEquals(query, owner.state.value.record!!.current!!.rule.prompt)
        assertEquals(query, owner.state.value.record!!.query)
        owner.reviewSave(); runCurrent()
        val save = owner.state.value.saveReview()!!
        assertEquals(listOf(work(11), work(13)), save.reviewedMediaIds)
        assertEquals(listOf(work(12)), save.excludedMediaIds)
        assertTrue(save.pinnedMediaIds.isEmpty())
        owner.toggleSavePin(work(13)); runCurrent()
        assertEquals(listOf(work(13)), owner.state.value.saveReview()!!.pinnedMediaIds)
        assertEquals(query, save.rule.prompt)
        owner.closeSave(); runCurrent()
        val posts = transport.posts.size
        owner.reconsider(work(12)); runCurrent()
        assertEquals(id(20), owner.state.value.record!!.current!!.record.proposalId)
        assertFalse(work(12) in owner.state.value.record!!.excluded)
        assertTrue(work(12) in owner.state.value.reviewedIds)
        assertEquals(posts, transport.posts.size)
        assertTrue(owner.state.value.record!!.history.any { it.operation.record.proposalId == id(21) })
    }

    @Test fun unknownRestoreReadsOnlyAndExplicitRetryUsesExactlyTheSameCommand() = runTest {
        val store = Store(); val transport = Transport(store).apply { unknown = true }
        val first = owner(store, transport)
        first.bind(binding); runCurrent(); first.start(query, filters); runCurrent()
        val original = store.record!!.pending!!
        assertEquals(DiscoveryReviewPhase.Unknown, first.state.value.phase)
        assertEquals(1, transport.posts.size)
        first.close()
        val restored = owner(store, transport)
        restored.bind(binding); runCurrent()
        assertEquals(1, transport.posts.size)
        assertEquals(original, restored.state.value.record!!.pending)
        transport.unknown = false
        restored.retryOriginal(); runCurrent(); advanceTimeBy(5); runCurrent()
        assertEquals(listOf(original, original), transport.posts)
        assertNull(store.record!!.pending)
        assertEquals(DiscoveryReviewPhase.Ready, restored.state.value.phase)
    }

    @Test fun cancelUnknownRefinementRetainsParentAndCancelsOnlyAfterKnownProposalRead() = runTest {
        val store = Store(); val transport = Transport(store); val owner = owner(store, transport)
        owner.bind(binding); runCurrent(); owner.start(query, filters); runCurrent()
        val original = owner.state.value.record!!.current!!
        owner.toggleKeep(work(11)); runCurrent()
        owner.refine(instruction = "Less bleak"); runCurrent()
        transport.unknown = true; owner.continueRefinement(); runCurrent()
        val pending = store.record!!.pending!!
        owner.cancel(); runCurrent()
        assertTrue(store.record!!.cancelRequested); assertEquals(0, transport.cancels)
        transport.operations[pending.requestId] = operation(pending, "running")
        owner.check(); runCurrent(); advanceTimeBy(5); runCurrent()
        assertEquals(1, transport.cancels)
        assertEquals(original, owner.state.value.record!!.current)
        assertEquals(listOf(work(11)), owner.state.value.record!!.kept)
        assertNull(store.record!!.pending)
        assertEquals(2, transport.posts.size)
    }

    @Test fun delayedOldEpochCannotPublishOrSettleNewAuthority() = runTest {
        val store = Store(); val transport = Transport(store)
        var current = true
        val owner = owner(store, transport) { current }
        owner.bind(binding); runCurrent()
        val delayed = CompletableDeferred<DiscoveryOperation>(); transport.delayedRead = delayed
        owner.start(query, filters); runCurrent()
        val original = store.record!!.pending!!
        current = false; owner.invalidate()
        delayed.complete(operation(original)); runCurrent()
        assertNull(owner.state.value.record)
        assertEquals(original, store.record!!.pending)
    }

    @Test fun fileJournalRestoresExactBytesAndRefusesReplacingUnresolvedIntent() {
        val directory = Files.createTempDirectory("discovery-review")
        try {
            val store = FileDiscoveryReviewStore { directory }
            val namespace = DiscoveryReviewScope(scope.canonicalServerUrl, id(2), id(1))
            val command = DiscoveryPreparedCommand.discover(DiscoveryRequest(prompt = query, pipeline = DiscoveryPipelineOptions()))
            val record = DiscoveryReviewRecord(origin = scope.canonicalServerUrl, authority = authority, query = query, filters = filters, pending = command)
            store.write(namespace, record)
            assertEquals(record, FileDiscoveryReviewStore { directory }.read(namespace))
            val other = DiscoveryPreparedCommand.discover(DiscoveryRequest(prompt = query, pipeline = DiscoveryPipelineOptions()))
            assertThrows(IllegalArgumentException::class.java) { store.write(namespace, record.copy(pending = other)) }
            assertEquals(command, store.read(namespace)!!.pending)
        } finally { directory.toFile().deleteRecursively() }
    }

    @Test fun phoneTabsDetailReattachmentAndRecreationKeepOneMixedReviewWithoutInferenceReplay() = runTest {
        val store = Store(); val transport = Transport(store)
        fun phone(review: DiscoveryReviewController) = PhoneSearchController(backgroundScope,
            search = { _, query, _, _ -> MediaSearchOutcome.NoResults(query) }, discover = { _, _, _ -> error("legacy inference must not run") },
            current = { true }, permitted = { _, _ -> true }, debounceMillis = 0, review = review)
        val review = owner(store, transport); val phone = phone(review)
        phone.bind(binding, query, PhoneSearchResultTab.Movies, filters, true); runCurrent()
        phone.discover(); runCurrent()
        assertEquals(2, phone.state.value.rows.size)
        review.toggleKeep(work(11)); review.toggleSelection(work(12)); runCurrent()
        phone.selectTab(PhoneSearchResultTab.Series); runCurrent()
        val before = phone.state.value
        assertEquals(1, before.rows.size); assertEquals(work(12), before.rows.single().row.sourceId)
        phone.bind(binding, query, PhoneSearchResultTab.Series, filters, false)
        phone.bind(binding, query, PhoneSearchResultTab.Series, filters, true); runCurrent()
        assertEquals(before.rows, phone.state.value.rows)
        phone.close()
        val restored = phone(owner(store, transport))
        restored.bind(binding, query, PhoneSearchResultTab.Series, filters, true); runCurrent()
        assertEquals(before.rows, restored.state.value.rows)
        assertEquals(listOf(work(11)), restored.state.value.review!!.record!!.kept)
        assertEquals(listOf(work(12)), restored.state.value.review!!.record!!.selected)
        assertEquals(query, restored.state.value.query)
        assertEquals(1, transport.posts.size)
        restored.close()
    }

    @Test fun freshBlankSearchCanResumeDurableReviewWithoutRestartRepeatedReadsOrWrites() = runTest {
        val directory = Files.createTempDirectory("discovery-reentry")
        try {
            val seed = Store(); val transport = Transport(seed); val original = owner(seed, transport)
            original.bind(binding); runCurrent(); original.start(query, filters); runCurrent()
            original.toggleKeep(work(11)); original.toggleSelection(work(12)); runCurrent()
            original.refine(DiscoveryRefinementTarget.Title(work(11)), "Less bleak"); runCurrent()
            original.reviewDraft(); runCurrent()
            val expected = original.state.value.record!!
            original.close(); transport.reads.clear()

            val files = FileDiscoveryReviewStore { directory }
            files.write(DiscoveryReviewScope(scope.canonicalServerUrl, id(2), id(1)), expected)
            val path = Files.walk(directory).use { paths -> paths.filter { it.fileName.toString().endsWith(".json") }.findFirst().get() }
            val bytes = Files.readAllBytes(path)
            var reads = 0; var writes = 0
            val durable = object : DiscoveryReviewStore {
                override fun read(scope: DiscoveryReviewScope): DiscoveryReviewRecord? { reads++; return files.read(scope) }
                override fun write(scope: DiscoveryReviewScope, record: DiscoveryReviewRecord) { writes++; files.write(scope, record) }
            }
            var currentAccess = access
            val review = DiscoveryReviewController(backgroundScope, transport, durable, { true }, { currentAccess },
                StandardTestDispatcher(testScheduler), pollMillis = 1)
            val phone = PhoneSearchController(backgroundScope,
                search = { _, text, _, _ -> MediaSearchOutcome.NoResults(text) }, discover = { _, _, _ -> error("legacy inference must not run") },
                current = { true }, permitted = { _, _ -> true }, debounceMillis = 0, review = review)
            phone.bind(binding, "", PhoneSearchResultTab.Movies, SearchMediaFilters(), true); runCurrent()
            assertEquals("", phone.state.value.query)
            assertEquals(PhoneSearchMode.Search, phone.state.value.mode)
            assertEquals(expected, phone.state.value.review!!.record)

            phone.editQuery("A"); runCurrent(); phone.editQuery("Alien"); runCurrent()
            phone.editFilters(SearchMediaFilters(genres = listOf("Drama"))); runCurrent()
            phone.editQuery(query); runCurrent()
            assertEquals(PhoneSearchMode.Search, phone.state.value.mode)
            assertEquals(listOf("Drama"), phone.state.value.hardFilters.genres)
            assertEquals(expected, phone.state.value.review!!.record)
            assertEquals(1, reads)
            assertEquals(listOf(expected.current!!.requestId), transport.reads)

            assertEquals(query, phone.resumeReviewedDiscovery()); runCurrent()
            assertEquals(query, phone.state.value.query)
            assertEquals(filters, phone.state.value.hardFilters)
            assertEquals(PhoneSearchMode.Discovery, phone.state.value.mode)
            assertEquals(expected, phone.state.value.review!!.record)
            assertEquals(2, phone.state.value.rows.size)
            phone.selectTab(PhoneSearchResultTab.Series); runCurrent()
            val before = phone.state.value.rows
            phone.bind(binding, query, PhoneSearchResultTab.Series, filters, false)
            phone.bind(binding, query, PhoneSearchResultTab.Series, filters, true); runCurrent()
            assertEquals(before, phone.state.value.rows)
            assertEquals(listOf(work(12)), before.map { it.row.sourceId })
            assertEquals(1, reads); assertEquals(1, transport.reads.size)
            assertEquals(1, transport.posts.size); assertEquals(0, writes)
            assertArrayEquals(bytes, Files.readAllBytes(path))

            currentAccess = access.copy(policyRevision = 5)
            phone.bind(binding.copy(route = binding.route.copy(epoch = 2)), "", PhoneSearchResultTab.Movies, SearchMediaFilters(), true); runCurrent()
            assertNull(phone.state.value.review!!.record)
            assertTrue(phone.state.value.rows.isEmpty())
            assertNull(phone.resumeReviewedDiscovery())
            assertEquals(1, transport.reads.size); assertEquals(1, transport.posts.size); assertEquals(0, writes)
            assertArrayEquals(bytes, Files.readAllBytes(path))
            phone.close()
        } finally { directory.toFile().deleteRecursively() }
    }

    @Test fun failedIntentStoragePreventsAnySubmission() = runTest {
        val store = Store(); val transport = Transport(store); val owner = owner(store, transport)
        owner.bind(binding); runCurrent(); store.failWrites = true
        owner.start(query, filters); runCurrent()
        assertTrue(transport.posts.isEmpty())
        assertEquals(DiscoveryReviewPhase.Blocked, owner.state.value.phase)
        assertNull(store.record)
    }

    @Test fun changedAccessHidesOldCardsAndCannotRetryUntilScopedRetirement() = runTest {
        val store = Store(); val transport = Transport(store).apply { unknown = true }
        val original = owner(store, transport)
        original.bind(binding); runCurrent(); original.start(query, filters); runCurrent(); original.close()
        val newer = access.copy(policyRevision = 5)
        val restored = DiscoveryReviewController(backgroundScope, transport, store, { true }, { newer }, StandardTestDispatcher(testScheduler), pollMillis = 1)
        restored.bind(binding.copy(route = binding.route.copy(epoch = 2))); runCurrent()
        assertEquals(DiscoveryReviewPhase.Blocked, restored.state.value.phase)
        assertTrue(restored.state.value.choices.isEmpty())
        restored.retryOriginal(); runCurrent(); assertEquals(1, transport.posts.size)
        transport.readError = 410; restored.check(); runCurrent()
        assertNull(store.record!!.pending)
        assertEquals(DiscoveryReviewPhase.Retired, restored.state.value.phase)
        restored.close()
    }

    @Test fun cancellingANewRunRestoresThePreviousProposalAndItsDecisions() = runTest {
        val store = Store(); val transport = Transport(store); val owner = owner(store, transport)
        owner.bind(binding); runCurrent(); owner.start(query, filters); runCurrent()
        owner.toggleKeep(work(11)); owner.toggleSelection(work(12)); runCurrent()
        val previous = owner.state.value.record!!
        transport.unknown = true
        owner.start(query, filters); runCurrent()
        val pending = store.record!!.pending!!
        assertEquals(previous.current, owner.state.value.record!!.current)
        owner.cancel(); runCurrent()
        transport.operations[pending.requestId] = operation(pending, "running")
        owner.check(); runCurrent(); advanceTimeBy(5); runCurrent()
        assertNull(owner.state.value.record!!.pending)
        assertEquals(previous.current, owner.state.value.record!!.current)
        assertEquals(previous.kept, owner.state.value.record!!.kept)
        assertEquals(previous.selected, owner.state.value.record!!.selected)
        assertEquals(2, transport.posts.size)
        assertEquals(1, transport.cancels)
        owner.close()
    }
}
