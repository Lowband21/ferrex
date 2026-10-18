package com.ferrex.android.core.collections

import com.ferrex.android.core.browse.LibraryIndexBinding
import com.ferrex.android.navigation.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Test
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.TimeUnit

@OptIn(ExperimentalCoroutinesApi::class)
class CollectionProposalCreationTest {
    @Test fun existingV1PendingBytesBlockProposalCreationAndLivePendingBlocksLegacyReplacement() = runTest {
        val root = Files.createTempDirectory("proposal-v1")
        try {
            val store = FileCollectionAuthoringJournal(root)
            val old = CollectionAuthoringRecord.pending(binding().scope, legacyCommand())
            store.pending(old)
            val path = recordPath(root)
            // This is the original v1 shape, including noncanonical whitespace and no new fields.
            val original = Json { prettyPrint = true; encodeDefaults = true }.encodeToString(old).toByteArray()
            Files.write(path, original)
            val transport = Transport()
            val actor = controller(transport, store)
            actor.bind(binding()); advanceUntilIdle()
            actor.saveProposal(capture()); advanceUntilIdle()
            assertEquals(old, actor.state.value.pending)
            assertArrayEquals(original, Files.readAllBytes(path))
            assertEquals(0, transport.posts.size)
            actor.close()

            val liveRoot = Files.createDirectory(root.resolve("live"))
            val liveStore = FileCollectionAuthoringJournal(liveRoot)
            val live = CollectionAuthoringRecord.pending(binding().scope, capture().request(uuid(40)).command())
            liveStore.pending(live)
            val liveBytes = Files.readAllBytes(recordPath(liveRoot))
            assertThrows(IllegalArgumentException::class.java) { liveStore.pending(old) }
            assertArrayEquals(liveBytes, Files.readAllBytes(recordPath(liveRoot)))
        } finally { root.toFile().deleteRecursively() }
    }

    @Test fun unknownRestartReadbackAndExplicitRetryKeepExactCommandAndAcceptDeletedOriginal() = runTest {
        val root = Files.createTempDirectory("proposal-restart")
        try {
            val transport = Transport().apply { loseReply = true; hideReceipt = true }
            val first = controller(transport, FileCollectionAuthoringJournal(root))
            first.bind(binding()); advanceUntilIdle()
            first.saveProposal(capture()); advanceUntilIdle()
            val pending = first.state.value.pending!!
            val bytes = Files.readAllBytes(recordPath(root))
            first.close()
            val restored = controller(transport, FileCollectionAuthoringJournal(root))
            restored.bind(binding()); advanceUntilIdle()
            assertEquals(pending, restored.state.value.pending)
            assertArrayEquals(bytes, Files.readAllBytes(recordPath(root)))
            assertEquals(1, transport.posts.size)
            assertEquals(0, transport.gets)
            restored.checkPending(); advanceUntilIdle()
            restored.resolvePending(); advanceUntilIdle() // Never routes a live command to Browse/Edit.
            restored.saveProposal(capture().copy(reviewVisitId = "another-review")); advanceUntilIdle()
            assertEquals(pending, restored.state.value.pending)
            assertEquals(1, transport.posts.size)
            assertArrayEquals(bytes, Files.readAllBytes(recordPath(root)))
            assertEquals(0, transport.legacyCalls)

            transport.loseReply = false
            transport.transform = { it.copy(collection_available = false, replayed = true) }
            restored.retryPendingProposal(); advanceUntilIdle()
            assertEquals(listOf(pending.command, pending.command), transport.posts)
            assertNull(restored.state.value.pending)
            assertNull(restored.state.value.lastReceipt)
            val result = restored.state.value.lastProposalResult!!
            assertEquals(pending.command.operation, result.receipt.request_id)
            assertFalse(result.receipt.collection_available)
            assertNull(result.reviewVisitId)
            assertEquals(result.receipt, FileCollectionAuthoringJournal(root).read(binding().scope)?.resolution?.proposalReceipt)
            restored.close()
        } finally { root.toFile().deleteRecursively() }
    }

    @Test fun confirmedReadbackRetainsOnlyTheCurrentMemoryVisitAndKeepsAreNeverInferredAsPins() = runTest {
        val transport = Transport().apply { loseReply = true }
        val journal = Journal()
        val actor = controller(transport, journal)
        actor.bind(binding()); advanceUntilIdle()
        actor.saveProposal(capture().copy(pinnedMediaIds = emptyList())); advanceUntilIdle()
        val command = actor.state.value.pending!!.command
        assertTrue(command.proposalRequest.pinned_media_ids.isEmpty())
        actor.checkPending(); advanceUntilIdle()
        val result = actor.state.value.lastProposalResult!!
        assertEquals("review-A", result.reviewVisitId)
        assertEquals(actor.state.value.generation, result.generation)
        assertEquals(command.proposalRequest.reviewed_media_ids, result.receipt.members)
        assertTrue(result.receipt.pinned.isEmpty())
        actor.bind(null); actor.bind(binding()); advanceUntilIdle()
        assertNull(actor.state.value.lastProposalResult!!.reviewVisitId)
        assertEquals(1, transport.posts.size)
    }

    @Test fun everyReceiptIdentityAuthorityRuleOrderAndOverlayMismatchRetainsPending() = runTest {
        val changes: List<(CollectionProposalCreationReceipt) -> CollectionProposalCreationReceipt> = listOf(
            { it.copy(request_id = uuid(99)) }, { it.copy(proposal_id = uuid(99)) },
            { it.copy(proposal_revision = "other") },
            { it.copy(authority = JsonObject(it.authority + ("owner_id" to JsonPrimitive(uuid(99))))) },
            { it.copy(authority = JsonObject(it.authority + ("server_id" to JsonPrimitive(uuid(99))))) },
            { it.copy(authority = JsonObject(it.authority + ("policy_revision" to JsonPrimitive(99)))) },
            { it.copy(authority = JsonObject(it.authority + ("corpus_revision" to JsonPrimitive(99)))) },
            { it.copy(rule = JsonObject(it.rule + ("prompt" to JsonPrimitive("changed")))) },
            { it.copy(members = it.members.reversed()) }, { it.copy(pinned = emptyList()) },
            { it.copy(excluded = emptyList()) }, { it.copy(collection_id = "not-an-id") },
            { it.copy(collection_revision = -1) }, { it.copy(version = it.version.copy(overlay = -1)) },
        )
        for (change in changes) {
            val transport = Transport().apply { transform = change }
            val journal = Journal()
            val actor = controller(transport, journal)
            actor.bind(binding()); advanceUntilIdle()
            actor.saveProposal(capture()); advanceUntilIdle()
            assertNotNull(actor.state.value.pending)
            assertNull(actor.state.value.lastProposalResult)
            assertNull(journal.read(binding().scope)!!.resolution)
            assertEquals(1, transport.posts.size)
            actor.close()
        }
    }

    @Test fun journalMustStorePendingBeforeDispatchAndResolutionBeforeSuccess() = runTest {
        val transport = Transport()
        val journal = Journal().apply { failPending = true }
        val first = controller(transport, journal)
        first.bind(binding()); advanceUntilIdle()
        first.saveProposal(capture()); advanceUntilIdle()
        assertTrue(first.state.value.storageBlocked)
        assertTrue(transport.posts.isEmpty())
        first.close()

        journal.failPending = false; journal.failResolve = true
        val second = controller(transport, journal)
        second.bind(binding()); advanceUntilIdle()
        second.saveProposal(capture()); advanceUntilIdle()
        assertTrue(second.state.value.storageBlocked)
        assertNotNull(second.state.value.pending)
        assertNull(second.state.value.lastProposalResult)
        val original = second.state.value.pending!!.command
        assertEquals(original, journal.read(binding().scope)!!.command)
        assertNull(journal.read(binding().scope)!!.resolution)
        second.retryPendingProposal(); advanceUntilIdle()
        assertEquals(1, transport.posts.size)
        second.close()
        journal.failResolve = false
        val third = controller(transport, journal)
        third.bind(binding()); advanceUntilIdle()
        third.checkPending(); advanceUntilIdle()
        assertEquals(original.operation, third.state.value.lastProposalResult!!.receipt.request_id)
        assertEquals(1, transport.posts.size)
    }

    @Test fun realDirectorySyncFailureCannotPublishSuccessAndReopenDoesNotResend() = runTest {
        val root = Files.createTempDirectory("proposal-sync")
        try {
            var failSync = false
            val files = object : CollectionAuthoringFileOps() {
                override fun sync(path: Path) { if (failSync) error("Injected directory sync failure") else super.sync(path) }
            }
            val transport = Transport().apply { loseReply = true }
            val actor = controller(transport, FileCollectionAuthoringJournal(root, files))
            actor.bind(binding()); advanceUntilIdle()
            actor.saveProposal(capture()); advanceUntilIdle()
            val pending = actor.state.value.pending!!
            failSync = true
            actor.checkPending(); advanceUntilIdle()
            assertTrue(actor.state.value.storageBlocked)
            assertEquals(pending, actor.state.value.pending)
            assertNull(actor.state.value.lastProposalResult)
            actor.close()
            // The atomic replacement is visible in this injected failure; a new reader validates it.
            val reopened = controller(transport, FileCollectionAuthoringJournal(root))
            reopened.bind(binding()); advanceUntilIdle()
            assertEquals(pending.command.operation, reopened.state.value.lastProposalResult!!.receipt.request_id)
            assertNull(reopened.state.value.lastProposalResult!!.reviewVisitId)
            assertEquals(1, transport.posts.size)
            reopened.close()
        } finally { root.toFile().deleteRecursively() }
    }

    @Test fun completionAfterSessionChangeCannotPublishOrRestoreOldVisit() = runTest {
        val transport = Transport().apply { wait = CompletableDeferred() }
        val journal = Journal()
        val actor = controller(transport, journal)
        actor.bind(binding()); advanceUntilIdle()
        actor.saveProposal(capture()); runCurrent()
        val original = actor.state.value.pending!!
        val other = binding().let { it.copy(authority = it.authority.copy(sessionKey = "new-session"),
            index = it.index.copy(route = it.index.route.copy(sessionKey = "new-session"))) }
        actor.bind(other)
        transport.wait!!.complete(Unit); advanceUntilIdle()
        assertNull(actor.state.value.lastProposalResult?.reviewVisitId)
        assertEquals(other, actor.state.value.binding)
        assertEquals(original.command.operation, journal.read(binding().scope)!!.resolution!!.proposalReceipt!!.request_id)
        assertEquals(1, transport.posts.size)
        actor.bind(null); advanceUntilIdle()
        assertNull(actor.state.value.lastProposalResult)
        assertEquals(1, transport.posts.size)
    }

    @Test fun completionAfterAccountChangeSettlesOnlyOriginalJournalScope() = runTest {
        val transport = Transport().apply { wait = CompletableDeferred() }
        val journal = Journal(); val actor = controller(transport, journal)
        actor.bind(binding()); advanceUntilIdle()
        actor.saveProposal(capture()); runCurrent()
        val original = actor.state.value.pending!!
        val other = binding().let { it.copy(authority = it.authority.copy(userId = uuid(99)),
            index = it.index.copy(route = it.index.route.copy(identity = it.index.route.identity.copy(accountId = uuid(99))))) }
        actor.bind(other)
        transport.wait!!.complete(Unit); advanceUntilIdle()
        assertEquals(other, actor.state.value.binding)
        assertNull(actor.state.value.pending)
        assertNull(actor.state.value.lastProposalResult)
        assertNull(journal.read(other.scope))
        assertEquals(original.command.operation, journal.read(binding().scope)!!.resolution!!.proposalReceipt!!.request_id)
        actor.bind(binding()); advanceUntilIdle()
        assertEquals(original.command.operation, actor.state.value.lastProposalResult!!.receipt.request_id)
        assertNull(actor.state.value.lastProposalResult!!.reviewVisitId)
        assertEquals(1, transport.posts.size)
    }

    @Test fun changedPolicyKeepsOldPendingReadOnlyAndNeverRebasesOriginalRequest() = runTest {
        val transport = Transport().apply { loseReply = true }
        val journal = Journal()
        val actor = controller(transport, journal)
        actor.bind(binding()); advanceUntilIdle()
        actor.saveProposal(capture()); advanceUntilIdle()
        val original = actor.state.value.pending!!
        actor.bind(binding().let { it.copy(index = it.index.copy(policy = it.index.policy + 1)) }); advanceUntilIdle()
        assertEquals(original, actor.state.value.pending)
        assertFalse(actor.state.value.canRetryPendingProposal)
        actor.retryPendingProposal(); advanceUntilIdle()
        actor.checkPending(); advanceUntilIdle()
        assertEquals(1, transport.posts.size)
        assertEquals(original, actor.state.value.pending)
        assertNull(actor.state.value.lastProposalResult)
        assertEquals(0, transport.legacyCalls)
        assertEquals(1, transport.gets)
    }

    @Test fun disallowedHistoryAuthorityLibrariesAndMembershipNeverReachStorageOrNetwork() = runTest {
        val base = capture()
        val invalid = listOf(
            base.copy(rule = JsonObject(base.rule + ("use_watch_history" to JsonPrimitive(true)))),
            base.copy(authority = JsonObject(base.authority + ("owner_id" to JsonPrimitive(uuid(99))))),
            base.copy(rule = JsonObject(base.rule + ("library_ids" to JsonArray(listOf(JsonPrimitive(uuid(99))))))),
            base.copy(reviewedMediaIds = listOf(CollectionMediaId("episode", uuid(10)))),
            base.copy(reviewedMediaIds = base.reviewedMediaIds + base.reviewedMediaIds.first()),
            base.copy(pinnedMediaIds = listOf(CollectionMediaId("movie", uuid(99)))),
            base.copy(excludedMediaIds = base.reviewedMediaIds),
            base.copy(refreshIntervalMinutes = 14), base.copy(title = "é".repeat(257)),
        )
        for (capture in invalid) {
            val transport = Transport(); val journal = Journal(); val actor = controller(transport, journal)
            actor.bind(binding()); advanceUntilIdle()
            actor.saveProposal(capture); advanceUntilIdle()
            assertTrue(transport.posts.isEmpty()); assertNull(journal.read(binding().scope))
            actor.close()
        }
    }

    @Test fun queuedCaptureCannotBeMutatedIntoAnotherReviewedOrder() = runTest {
        val reviewed = capture().reviewedMediaIds.toMutableList()
        val transport = Transport(); val actor = controller(transport, Journal())
        actor.bind(binding()); advanceUntilIdle()
        actor.saveProposal(capture().copy(reviewedMediaIds = reviewed))
        reviewed.reverse()
        advanceUntilIdle()
        assertEquals(capture().reviewedMediaIds, transport.posts.single().proposalRequest.reviewed_media_ids)
        assertEquals("review-A", actor.state.value.lastProposalResult!!.reviewVisitId)
    }

    @Test fun completeLargeOrderAndPinsSurvivePendingAndResolvedFileRoundTrip() {
        val root = Files.createTempDirectory("proposal-large")
        try {
            val ids = (1_000..22_000).map { CollectionMediaId("movie", uuid(it)) }
            val request = capture().copy(reviewedMediaIds = ids, pinnedMediaIds = ids).request(uuid(40))
            val command = request.command()
            assertTrue(command.body.toByteArray().size > 1024 * 1024)
            val record = CollectionAuthoringRecord.pending(binding().scope, command)
            val store = FileCollectionAuthoringJournal(root)
            store.pending(record)
            assertEquals(record, store.read(binding().scope))
            store.resolve(record, CollectionAuthoringResolution(proposalReceipt = receipt(command)))
            val restored = FileCollectionAuthoringJournal(root).read(binding().scope)!!
            assertEquals(ids, restored.resolution!!.proposalReceipt!!.members)
            assertEquals(ids, restored.resolution.proposalReceipt!!.pinned)
            assertEquals(command.body, restored.command.body)
        } finally { root.toFile().deleteRecursively() }
    }

    @Test(timeout = 30_000) fun liveTransportUsesRealRoutesAnd404409410NeverAuthorizeAnotherWrite() = runBlocking {
        MockWebServer().use { server ->
            val b = binding(server.url("/").toString().trimEnd('/'))
            fun transport() = OkHttpCollectionAuthoringTransport(OkHttpClient()) { CollectionAuthoringCredentials("fixture-bearer") { true } }
            val firstConnection = transport()
            val command = capture(b).request(uuid(40)).command()
            server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
            assertTrue(firstConnection.submitProposal(b, command) is CollectionAuthoringReply.Failure)
            val sent = requireNotNull(server.takeRequest(2, TimeUnit.SECONDS))
            assertEquals("POST", sent.method)
            assertEquals("/api/v1/collections/live:create-from-proposal", sent.path)
            assertEquals(command.body, sent.body.readUtf8())
            assertFalse(command.body.contains("schema_version"))
            assertFalse(command.body.contains("operation_id"))
            // The deliberately severed socket may still be in the first client's pool. Probe the
            // HTTP status contract with a fresh connection, without enabling transport retries.
            val transport = transport()
            for (code in listOf(404, 409, 410)) {
                server.enqueue(MockResponse().setResponseCode(code))
                assertTrue(transport.proposalReceipt(b, command) is CollectionAuthoringReply.Failure)
                val read = requireNotNull(server.takeRequest(2, TimeUnit.SECONDS))
                assertEquals("GET", read.method)
                assertEquals("/api/v1/collections/live-creation-requests/${command.operation}", read.path)
            }
            server.enqueue(MockResponse().setBody(buildJsonObject {
                put("status", "success"); put("data", collectionAuthoringJson.encodeToJsonElement(receipt(command)))
            }.toString()))
            val accepted = transport.submitProposal(b, command) as CollectionAuthoringReply.Success
            command.proposalRequest.validateReceipt(accepted.value)
            assertEquals(command.body, requireNotNull(server.takeRequest(2, TimeUnit.SECONDS)).body.readUtf8())
            assertEquals(5, server.requestCount)
        }
    }

    private fun TestScope.controller(transport: Transport, journal: CollectionAuthoringJournal) =
        CollectionAuthoringController(transport, journal, this, StandardTestDispatcher(testScheduler))

    private class Journal : CollectionAuthoringJournal {
        val records = mutableMapOf<CollectionAuthoringScope, CollectionAuthoringRecord>()
        var failPending = false; var failResolve = false
        override fun read(scope: CollectionAuthoringScope) = records[scope]?.also { it.validate() }
        override fun pending(record: CollectionAuthoringRecord) {
            if (failPending) error("Injected pending failure")
            record.validate(); require(records[record.scope]?.resolution != null || records[record.scope] == null)
            records[record.scope] = record
        }
        override fun resolve(record: CollectionAuthoringRecord, resolution: CollectionAuthoringResolution) {
            if (failResolve) error("Injected resolution failure")
            resolution.validate(record.command)
            require(records[record.scope] == record)
            records[record.scope] = record.copy(resolution = resolution)
        }
    }
    private class Transport : CollectionAuthoringTransport {
        val posts = mutableListOf<CollectionAuthoringCommand>()
        var gets = 0; var legacyCalls = 0; var loseReply = false; var hideReceipt = false
        var wait: CompletableDeferred<Unit>? = null
        var transform: (CollectionProposalCreationReceipt) -> CollectionProposalCreationReceipt = { it }
        override fun isCurrent(binding: CollectionAuthoringBinding) = true
        override suspend fun submitProposal(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionProposalCreationReceipt> {
            posts += command; wait?.await()
            return if (loseReply) CollectionAuthoringReply.Failure("Lost acknowledgement") else CollectionAuthoringReply.Success(transform(receipt(command)))
        }
        override suspend fun proposalReceipt(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionProposalCreationReceipt> {
            gets++
            return if (hideReceipt) CollectionAuthoringReply.Failure("Not confirmed") else CollectionAuthoringReply.Success(transform(receipt(command)))
        }
        private fun unsupported(): Nothing { legacyCalls++; error("Live creation reached a legacy protocol path") }
        override suspend fun capabilities(binding: CollectionAuthoringBinding): CollectionAuthoringReply<CollectionAuthoringCapabilities> = unsupported()
        override suspend fun preview(binding: CollectionAuthoringBinding, input: JsonObject): CollectionAuthoringReply<CollectionBrowsePreview> = unsupported()
        override suspend fun definition(binding: CollectionAuthoringBinding, collectionId: String): CollectionAuthoringReply<CollectionAuthoringDefinitionState> = unsupported()
        override suspend fun members(binding: CollectionAuthoringBinding, collectionId: String): CollectionAuthoringReply<CollectionEditableSnapshot> = unsupported()
        override suspend fun submit(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringReceipt> = unsupported()
        override suspend fun receipt(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringReceipt> = unsupported()
        override suspend fun outcome(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringOperationResult> = unsupported()
        override suspend fun resolve(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringOperationResult> = unsupported()
    }
    companion object {
        private fun uuid(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
        private fun binding(origin: String = "http://localhost:7777"): CollectionAuthoringBinding {
            val index = LibraryIndexBinding(RouteRestoreBinding(RouteRestoreIdentity(origin, uuid(1), "login", uuid(2)), "session", "grant", 3, setOf(uuid(3))), 4, 5)
            return CollectionAuthoringBinding(CollectionAuthority(index.origin, uuid(1), "session", "grant", 3), index)
        }
        private fun capture(b: CollectionAuthoringBinding = binding()) = CollectionProposalSaveCapture(b, "review-A",
            buildJsonObject { put("owner_id", b.scope.account); put("server_id", b.scope.server); put("policy_revision", b.index.policy); put("corpus_revision", b.index.corpus) },
            uuid(30), "proposal-revision", "evidence-revision",
            listOf(CollectionMediaId("movie", uuid(10)), CollectionMediaId("series", uuid(11))),
            buildJsonObject {
                put("version", 1); put("pipeline", buildJsonObject {
                    put("planner_profile", "super"); put("selector_profile", "super")
                    put("classifier_enabled", true); put("max_evaluated_candidates", 4096)
                }); put("prompt", "Tonight")
                put("library_ids", JsonArray(listOf(JsonPrimitive(uuid(3))))); put("filters", JsonObject(emptyMap()))
                put("reference_media_ids", JsonArray(emptyList())); put("target_count", 2); put("use_watch_history", false)
                put("language", JsonNull); put("steering", JsonArray(emptyList()))
            }, "Reviewed night", 60, false, listOf(CollectionMediaId("movie", uuid(10))), listOf(CollectionMediaId("movie", uuid(12))))
        private fun receipt(command: CollectionAuthoringCommand): CollectionProposalCreationReceipt {
            val r = command.proposalRequest
            return CollectionProposalCreationReceipt(r.request_id, r.authority, uuid(50), 1, CollectionLiveVersion(1, 1, 1),
                r.proposal_id, r.proposal_revision, r.rule, r.reviewed_media_ids, r.pinned_media_ids, r.excluded_media_ids, false, true)
        }
        private fun legacyCommand() = CollectionAuthoringCommand("create_browse", uuid(60), null,
            buildJsonObject { put("schema_version", 1); put("operation_id", uuid(60)); put("title", "Original v1") }.toString())
        private fun recordPath(root: Path): Path = Files.walk(root).use { paths -> paths.filter { it.fileName.toString() == "record.json" }.findFirst().get() }
    }
}
