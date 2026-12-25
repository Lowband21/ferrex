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
        var loseCancellation = false
        var delayedRead: CompletableDeferred<DiscoveryOperation>? = null
        var checks = 0
        var support: ApiResult<Boolean> = ApiResult.Success(true)
        override suspend fun checkBuilder(scope: ServerCacheScope): ApiResult<Boolean> {
            checks++
            return support
        }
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
            if (loseCancellation) return ApiResult.NetworkError("lost response")
            val pending = store.record!!.pending!!
            operations[pending.requestId] = operation(pending, "cancelled")
            return ApiResult.Success(buildJsonObject { put("cancelled", true) })
        }
    }
    private fun TestScope.owner(store: Store, transport: Transport, current: () -> Boolean = { true }) =
        DiscoveryReviewController(backgroundScope, transport, store, { current() }, { access }, StandardTestDispatcher(testScheduler), pollMillis = 1)

    private fun measured(operation: DiscoveryOperation, sequence: Int, run: String = id(22)): DiscoveryOperation {
        val progress = Json.parseToJsonElement("""{
            "sequence": $sequence, "server_observed_at_epoch_ms": 5000,
            "snapshot": {
                "schema_version": 1, "request_id": "${operation.requestId}", "run_id": "$run",
                "execution": "planned", "state": "running", "queued_at_epoch_ms": 1000,
                "observed_at_epoch_ms": 3000, "elapsed_ms": 2000, "timing_complete": true,
                "stages": [{"stage":"evidence","started_at_epoch_ms":2500,"elapsed_ms":500,
                    "timing_complete":true,"visits":2,"reported_retries":1,
                    "finished_activities":0,"failed_activities":1,"cancelled_activities":0,"interrupted_activities":0,
                    "active":[{"activity_id":"${id(55)}","activity":"provider_request",
                        "started_at_epoch_ms":2500,"waiting_for_provider":true}]}]
            }
        }""")
        val json = DiscoveryCommandJson.encodeToJsonElement(operation).jsonObject
        return DiscoveryCommandJson.decodeFromJsonElement(JsonObject(json + ("progress" to progress)))
    }

    @Test fun anUnavailableBuilderLeavesAnEditableIdeaWithoutWritingAPendingCommand() = runTest {
        val store = Store()
        val transport = Transport(store)
        val review = owner(store, transport)
        val editor = PhoneSearchController(backgroundScope, { _, _, _, _ -> error("Unexpected title search") },
            current = { true }, permitted = { _, _ -> true }, review = review)
        editor.bind(binding, query, PhoneSearchResultTab.Movies, filters, true)
        runCurrent()
        assertEquals(0, transport.checks)
        for (response in listOf(ApiResult.Success(false), ApiResult.NetworkError("offline"), ApiResult.HttpError(401, "expired"))) {
            transport.support = response
            editor.discover()
            runCurrent()
            assertNull(store.record)
            assertTrue(transport.posts.isEmpty())
            assertTrue(transport.reads.isEmpty())
            assertFalse(review.state.value.busy)
            assertFalse(review.state.value.message.isNullOrBlank())
            assertEquals(query, editor.state.value.query)
            assertTrue(editor.state.value.canDiscover)
        }
        transport.support = ApiResult.Success(true)
        editor.discover()
        runCurrent()
        assertEquals(4, transport.checks)
        assertEquals(1, transport.posts.size)
        assertEquals(transport.posts.single().requestId, store.record?.current?.requestId)
        editor.close()
    }

    @Test fun openingAStoredReviewFromCollectionsHonorsTheDisplayedVisitAndANewIdea() = runTest {
        val store = Store()
        val transport = Transport(store)
        val initial = owner(store, transport)
        initial.bind(binding); runCurrent()
        initial.start(query, filters); runCurrent()
        val checkpoint = store.record!!
        initial.close()
        val review = owner(store, transport)
        val editor = PhoneSearchController(backgroundScope, { _, _, _, _ -> error("Unexpected title search") },
            current = { true }, permitted = { _, _ -> true }, review = review)
        editor.bind(binding, "", PhoneSearchResultTab.Movies, SearchMediaFilters(), false)
        runCurrent()
        val visit = review.state.value.visitId
        assertTrue(editor.state.value.resumeOnEntry)
        assertNull(editor.resumeOnEntry("retired-visit"))
        assertEquals(query, editor.resumeOnEntry(visit))
        assertEquals(3, editor.state.value.rows.size)
        assertFalse(editor.state.value.resumeOnEntry)
        assertTrue(editor.clear())
        editor.bind(binding, "", PhoneSearchResultTab.Movies, filters, true)
        runCurrent()
        assertFalse(editor.state.value.resumeOnEntry)
        assertNull(editor.resumeOnEntry(visit))
        assertEquals("", editor.state.value.query)
        assertEquals(checkpoint, store.record)
        assertEquals(1, transport.posts.size)
        assertEquals(1, transport.checks)
        editor.close()
    }

    @Test fun longRunningDiscoverySettlesWithoutResubmissionOrManualCheck() = runTest {
        val store = Store()
        val first = CompletableDeferred<DiscoveryOperation>()
        val transport = Transport(store).apply { delayedRead = first }
        val owner = DiscoveryReviewController(backgroundScope, transport, store, { true }, { access }, StandardTestDispatcher(testScheduler))
        owner.bind(binding); runCurrent()
        owner.start(query, filters); runCurrent()
        val command = transport.posts.single()
        val running = measured(operation(command, "running"), 9)
        assertNull(measured(running, 10, id(23)).progress)
        assertFalse(DiscoveryCommandJson.encodeToJsonElement(running).jsonObject.containsKey("progress"))
        transport.operations[command.requestId] = running
        transport.delayedRead = null
        first.complete(running)
        advanceTimeBy(300_000L)
        val progress = requireNotNull(owner.state.value.progress)
        assertEquals("Total 4s elapsed", progress.total)
        assertEquals(3, progress.stages.size)
        assertEquals("Waiting for provider · 2s", progress.stages[1].status)
        transport.operations[command.requestId] = measured(running, 8)
        advanceTimeBy(500L)
        assertEquals(9, owner.state.value.progress?.sequence)
        transport.readError = 503
        runCurrent()
        assertTrue(owner.state.value.missedStatus)
        transport.readError = null
        transport.operations[command.requestId] = operation(command)
        advanceTimeBy(1500L); runCurrent()
        assertNull(owner.state.value.progress)
        assertFalse(owner.state.value.missedStatus)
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

    @Test fun incompatibleSavedFiltersDoNotCrashRestoreOrReplayTheRequest() = runTest {
        val store = Store()
        val transport = Transport(store).apply { unknown = true }
        val first = owner(store, transport)
        first.bind(binding); runCurrent(); first.start(query, filters); runCurrent()
        first.close()
        val original = store.record!!.pending!!
        store.record = store.record!!.copy(filters = filters.copy(mediaType = "episode"))
        transport.operations[original.requestId] = operation(original)
        val restored = owner(store, transport)
        restored.bind(binding); runCurrent()
        assertEquals(DiscoveryReviewPhase.Blocked, restored.state.value.phase)
        assertFalse(restored.state.value.busy)
        restored.retryOriginal(); runCurrent()
        assertEquals(listOf(original), transport.posts)
        assertEquals(original, store.record!!.pending)
        restored.close()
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
        assertEquals(1, transport.checks)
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

    @Test fun phoneAndTvReviewPreservesMixedOrderThroughReattachmentWithoutInferenceReplay() = runTest {
        val store = Store(); val transport = Transport(store)
        fun phone(review: DiscoveryReviewController) = PhoneSearchController(backgroundScope,
            search = { _, _, _, _ -> error("A builder cannot issue title queries") },
            current = { true }, permitted = { _, _ -> true }, debounceMillis = 0, review = review)
        val review = owner(store, transport); val phone = phone(review)
        phone.bind(binding, query, PhoneSearchResultTab.Movies, filters, true); runCurrent()
        phone.discover(); runCurrent()
        assertEquals(3, phone.state.value.rows.size)
        review.toggleKeep(work(11)); review.toggleSelection(work(12)); runCurrent()
        phone.selectTab(PhoneSearchResultTab.Series); runCurrent()
        val before = phone.state.value
        assertEquals(listOf(work(11), work(12), work(13)), before.rows.map { it.row.sourceId })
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

    @Test fun blankBuilderCanResumeDurableReviewWithoutRestartRepeatedReadsOrWrites() = runTest {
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
                search = { _, _, _, _ -> error("A builder cannot issue title queries") },
                current = { true }, permitted = { _, _ -> true }, debounceMillis = 0, review = review)
            phone.bind(binding, "", PhoneSearchResultTab.Movies, SearchMediaFilters(), true); runCurrent()
            assertEquals("", phone.state.value.query)
            assertEquals(PhoneSearchMode.CollectionIdea, phone.state.value.mode)
            assertEquals(expected, phone.state.value.review!!.record)

            phone.editQuery("A"); runCurrent(); phone.editQuery("Alien"); runCurrent()
            phone.editFilters(SearchMediaFilters(genres = listOf("Drama"))); runCurrent()
            phone.editQuery(query); runCurrent()
            assertEquals(PhoneSearchMode.CollectionIdea, phone.state.value.mode)
            assertEquals(listOf("Drama"), phone.state.value.hardFilters.genres)
            assertEquals(expected, phone.state.value.review!!.record)
            // Typing a matching idea must leave the field editable until explicitly opened.
            phone.editFilters(filters); runCurrent()
            assertEquals(PhoneSearchMode.CollectionIdea, phone.state.value.mode)
            assertTrue(phone.editQuery(query + " for tonight")); runCurrent()
            assertEquals(1, reads)
            assertEquals(listOf(expected.current!!.requestId), transport.reads)

            assertEquals(query, phone.resumeReviewedDiscovery()); runCurrent()
            assertEquals(query, phone.state.value.query)
            assertEquals(filters, phone.state.value.hardFilters)
            assertEquals(PhoneSearchMode.Discovery, phone.state.value.mode)
            assertEquals(expected, phone.state.value.review!!.record)
            assertEquals(3, phone.state.value.rows.size)
            phone.selectTab(PhoneSearchResultTab.Series); runCurrent()
            val before = phone.state.value.rows
            phone.bind(binding, query, PhoneSearchResultTab.Series, filters, false)
            phone.bind(binding, query, PhoneSearchResultTab.Series, filters, true); runCurrent()
            assertEquals(before, phone.state.value.rows)
            assertEquals(listOf(work(11), work(12), work(13)), before.map { it.row.sourceId })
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

    @Test fun stalledDraftSurvivesRelaunchWithoutLockingSearchOrRepostingOnReopen() = runTest {
        val directory = Files.createTempDirectory("builder-offline")
        try {
            val files = FileDiscoveryReviewStore { directory }
            val namespace = DiscoveryReviewScope(scope.canonicalServerUrl, id(2), id(1))
            val seed = Store()
            val transport = Transport(seed).apply { unknown = true }
            val first = owner(seed, transport)
            first.bind(binding); runCurrent()
            first.start(query, filters); runCurrent()
            val original = seed.record!!
            first.close()
            files.write(namespace, original)
            val journal = Files.walk(directory).use { it.filter { path -> path.toString().endsWith(".json") }.findFirst().get() }
            val bytes = Files.readAllBytes(journal)

            val calls = mutableListOf<String>()
            val search = PhoneSearchController(backgroundScope, { _, text, _, _ ->
                calls += text
                MediaSearchOutcome.NoResults(text)
            }, current = { true }, debounceMillis = 0)
            val review = DiscoveryReviewController(backgroundScope, transport, files, { true }, { access },
                StandardTestDispatcher(testScheduler), pollMillis = 1)
            val builder = PhoneSearchController(backgroundScope, { _, _, _, _ -> error("Unexpected title search") },
                current = { true }, permitted = { _, _ -> true }, review = review)
            transport.readError = 401
            builder.bind(binding, "", PhoneSearchResultTab.Movies, SearchMediaFilters(), true)
            search.bind(binding, "one", PhoneSearchResultTab.Movies, SearchMediaFilters(), true)
            runCurrent()
            assertTrue(review.state.value.canSetAside)
            assertFalse(review.state.value.busy)
            assertEquals(query, builder.resumeReviewedDiscovery())
            assertTrue(search.editQuery("two")); runCurrent()
            assertNull(search.state.value.review)
            assertEquals(listOf("one", "two"), calls)
            assertEquals("two", search.state.value.query)
            transport.readError = 409
            review.check(); runCurrent()
            assertTrue(review.state.value.canSetAside)
            val blocked = review.state.value
            review.setAside("stale-visit"); runCurrent()
            assertEquals(original, files.read(namespace))
            review.setAside(blocked.visitId); runCurrent()
            assertTrue(review.state.value.canReopen)
            assertNull(files.read(namespace))
            assertTrue(files.paused(namespace.copy(account = id(8))).isEmpty())
            assertTrue(builder.editQuery("A new idea")); runCurrent()
            assertTrue(builder.state.value.canDiscover)
            assertTrue(builder.state.value.rows.isEmpty())
            assertEquals("two", search.state.value.query)
            assertEquals(1, transport.posts.size)
            review.reopen(review.state.value.visitId, review.state.value.paused.single().key); runCurrent()
            assertArrayEquals(bytes, Files.readAllBytes(journal))
            assertEquals(original.pending, review.state.value.record?.pending)
            assertEquals(1, transport.posts.size)

            transport.readError = null
            val command = requireNotNull(original.pending)
            transport.operations[command.requestId] = operation(command)
            review.check(); runCurrent()
            assertTrue(review.state.value.editable)
            assertEquals(query, builder.resumeReviewedDiscovery())
            review.exclude(work(11)); runCurrent()
            assertEquals(listOf(work(12), work(13)), review.state.value.reviewedIds)
            assertEquals(1, transport.posts.size)
            // Switching back from a different completed draft must preserve both files.
            val completed = requireNotNull(files.read(namespace))
            val completedBytes = Files.readAllBytes(journal)
            files.setAside(namespace, null)
            val key = files.paused(namespace).single().key
            val other = completed.copy(excluded = emptyList())
            files.write(namespace, other)
            files.reopen(namespace, key, other)
            assertArrayEquals(completedBytes, Files.readAllBytes(journal))
            files.reopen(namespace, files.paused(namespace).single().key, completed)
            assertEquals(other, files.read(namespace))
            assertNull(search.state.value.review)
            builder.close()
            search.close()
        } finally { directory.toFile().deleteRecursively() }
    }

    @Test fun runningBuildCanBeSetAsideWithoutCancellingOrPostingAgain() = runTest {
        val directory = Files.createTempDirectory("builder-running")
        try {
            val files = FileDiscoveryReviewStore { directory }
            val namespace = DiscoveryReviewScope(scope.canonicalServerUrl, id(2), id(1))
            val seed = Store()
            val transport = Transport(seed).apply { unknown = true }
            val first = owner(seed, transport)
            first.bind(binding); runCurrent()
            first.start(query, filters); runCurrent()
            first.close()
            val original = requireNotNull(seed.record)
            val command = requireNotNull(original.pending)
            files.write(namespace, original)
            transport.operations[command.requestId] = operation(command, "running")
            val restored = DiscoveryReviewController(backgroundScope, transport, files, { true }, { access },
                StandardTestDispatcher(testScheduler), pollMillis = 10)
            restored.bind(binding); runCurrent()
            assertTrue(restored.state.value.canSetAside)
            restored.setAside(restored.state.value.visitId); runCurrent()
            val before = transport.reads.size
            advanceTimeBy(1_000); runCurrent()
            assertEquals(before, transport.reads.size)
            assertEquals(0, transport.cancels)
            assertTrue(restored.state.value.canReopen)
            val key = restored.state.value.paused.single().key
            transport.operations[command.requestId] = operation(command)
            restored.reopen(restored.state.value.visitId, key); runCurrent()
            assertTrue(restored.state.value.editable)
            assertEquals(command.requestId, restored.state.value.record?.current?.requestId)
            assertEquals(1, transport.posts.size)
            restored.close()
        } finally { directory.toFile().deleteRecursively() }
    }

    @Test fun lostCancelResponseChecksOnceBeforeOfferingRecovery() = runTest {
        val store = Store()
        val transport = Transport(store).apply { unknown = true }
        val controller = owner(store, transport)
        controller.bind(binding); runCurrent()
        controller.start(query, filters); runCurrent()
        val command = transport.posts.single()
        transport.operations[command.requestId] = operation(command, "running")
        transport.loseCancellation = true
        controller.cancel(); runCurrent()
        advanceTimeBy(10); runCurrent()
        assertTrue(controller.state.value.stalled)
        assertTrue(controller.state.value.record!!.cancelRequested)
        assertEquals(1, transport.cancels)
        assertEquals(1, transport.posts.size)
        transport.operations[command.requestId] = operation(command, "cancelled")
        controller.check(); runCurrent()
        assertFalse(controller.state.value.pending)
        assertEquals(1, transport.cancels)
        controller.close()
    }

    @Test fun failedRestoreHasAReadOnlyRetryAndCancelCannotReissueAnUnconfirmedRequest() = runTest {
        val store = Store()
        val transport = Transport(store)
        val first = owner(store, transport)
        first.bind(binding); runCurrent()
        first.start(query, filters); runCurrent()
        first.close()
        val restored = owner(store, transport)
        transport.readError = 503
        restored.bind(binding); runCurrent()
        assertTrue(restored.state.value.stalled)
        transport.readError = null
        restored.check(); runCurrent()
        assertTrue(restored.state.value.editable)
        assertEquals(1, transport.posts.size)
        transport.unknown = true
        restored.start(query, filters); runCurrent()
        restored.cancel(); runCurrent()
        assertTrue(store.record!!.cancelRequested)
        restored.retryOriginal(); runCurrent()
        assertEquals(2, transport.posts.size)
        restored.close()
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
