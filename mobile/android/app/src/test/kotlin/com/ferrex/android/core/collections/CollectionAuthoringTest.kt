package com.ferrex.android.core.collections

import com.ferrex.android.core.browse.*
import com.ferrex.android.core.library.*
import com.ferrex.android.navigation.*
import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.*
import java.util.concurrent.atomic.AtomicBoolean
import java.nio.file.Files
import java.util.UUID

@OptIn(ExperimentalCoroutinesApi::class)
class CollectionAuthoringTest {
    @Test fun androidDirectoryAliasAllowsSaveAndRestoresExactUnresolvedOperation() = runTest {
        val parent = Files.createTempDirectory("collection-app-directory")
        try {
            val base = Files.createDirectories(parent.resolve("data/app/no_backup"))
            val users = Files.createDirectory(parent.resolve("user"))
            Files.createSymbolicLink(users.resolve("0"), parent.resolve("data"))
            val platformBase = users.resolve("0/app/no_backup")
            val transport = FixtureTransport().apply { loseAcknowledgement = true }
            fun controller() = CollectionAuthoringController(transport,
                FileCollectionAuthoringJournal({ collectionAuthoringRoot(platformBase) }),
                this, StandardTestDispatcher(testScheduler))
            val first = controller()
            first.bind(binding()); advanceUntilIdle()
            assertFalse(first.state.value.storageBlocked)
            first.beginBrowse(capture(), "Night"); advanceUntilIdle()
            assertTrue(first.state.value.canSave)
            first.save(first.state.value.draft!!.id); advanceUntilIdle()
            val pending = first.state.value.pending!!
            val recordPath = Files.walk(base).use { entries ->
                entries.filter { it.fileName.toString() == "record.json" }.findFirst().get()
            }
            val bytes = Files.readAllBytes(recordPath)
            first.close()
            val restored = controller()
            restored.bind(binding()); advanceUntilIdle()
            assertEquals(pending, restored.state.value.pending)
            assertArrayEquals(bytes, Files.readAllBytes(recordPath))
            assertEquals(1, transport.submissions)
            restored.checkPending(); advanceUntilIdle()
            assertEquals(pending.command.operation, restored.state.value.lastReceipt?.operation_id)
            assertEquals(1, transport.submissions)
            restored.close()

            val otherBase = Files.createDirectory(parent.resolve("other_no_backup"))
            Files.createSymbolicLink(otherBase.resolve("ferrex"), base.resolve("ferrex"))
            assertThrows(IllegalArgumentException::class.java) {
                FileCollectionAuthoringJournal(collectionAuthoringRoot(otherBase)).read(binding().scope)
            }
        } finally { parent.toFile().deleteRecursively() }
    }

    @Test fun undoRestoresOpaqueOrderAndStagedAddWithoutChangingTheCompleteBase() = runTest {
        val controller = CollectionAuthoringController(FixtureTransport(), FixtureJournal(), this, StandardTestDispatcher(testScheduler))
        controller.bind(binding()); advanceUntilIdle(); controller.open(uuid(20)); advanceUntilIdle()
        val original = controller.state.value.draft as CollectionAuthoringDraft.Members
        controller.move(original.id, original.plan.orderKeys.last(), -1)
        val moved = controller.state.value.draft as CollectionAuthoringDraft.Members
        controller.remove(moved.id, moved.plan.orderKeys.first())
        val removed = controller.state.value.draft as CollectionAuthoringDraft.Members
        controller.add(removed.id, CollectionAuthoringAddTarget(binding(), uuid(3), CollectionMediaId("movie", uuid(99))))
        val added = controller.state.value.draft as CollectionAuthoringDraft.Members
        assertEquals(3, added.undoPlans.size)
        controller.undo(original.id) // A stale footer cannot undo a newer draft.
        assertEquals(added, controller.state.value.draft)
        repeat(3) { controller.undo(requireNotNull(controller.state.value.draft).id) }
        val restored = controller.state.value.draft as CollectionAuthoringDraft.Members
        assertEquals(original.plan, restored.plan)
        assertSame(original.plan.snapshot, restored.plan.snapshot)
        assertTrue(restored.undoPlans.isEmpty())
        val body = collectionAuthoringJson.parseToJsonElement(restored.plan.command(capabilities()).body).jsonObject
        assertEquals(original.plan.orderKeys, body.getValue("order").jsonArray.map { it.jsonObject.getValue("item_key").jsonPrimitive.content })
    }
    @Test fun completeBrowsePreviewRejectsChangedOrderAndAuthority() {
        val capture = capture()
        val preview = preview(capture)
        capture.validate(preview)
        assertThrows(IllegalArgumentException::class.java) { capture.validate(preview.copy(observation = preview.observation.copy(ordered_membership_hash = hash("changed")))) }
        assertThrows(IllegalArgumentException::class.java) { capture.validate(preview.copy(observation = preview.observation.copy(authority = preview.observation.authority.copy(corpus_revision = 8)))) }
        assertThrows(IllegalArgumentException::class.java) { capture.validate(preview.copy(complete = false)) }
    }
    @Test fun seriesBrowseUsesCompleteTypedQueryAndServerObservation() {
        val capture = capture(LibraryKind.Series)
        val command = collectionBrowseCommand("Series night", capture.input, preview(capture))
        val body = collectionAuthoringJson.parseToJsonElement(command.body).jsonObject
        assertEquals("series", body.getValue("input").jsonObject.getValue("filters").jsonObject.getValue("media_type").jsonPrimitive.content)
        assertEquals("descending", body.getValue("input").jsonObject.getValue("filters").jsonObject.getValue("order").jsonPrimitive.content)
        command.validateReceipt(receipt(command))
        assertThrows(IllegalArgumentException::class.java) { command.validateReceipt(receipt(command).copy(payload_hash = hash("another operation"))) }
    }
    @Test fun collectionLibraryProjectionPreservesExactSeriesControlsAndRejectsHiddenClauses() {
        val capture = capture(LibraryKind.Series)
        val raw = capture.order.query.normalizedQuery(capture.order.library.id, capture.mediaType)
        val state = CollectionAuthoringDefinitionState(1, uuid(20), 7, "Series night",
            definition = buildJsonObject { put("kind", "browse_query"); put("query", raw); put("query_hash", collectionCanonicalHash(raw)) },
            authority = binding().observationAuthority)
        val projected = state.libraryView(binding()) as CollectionLibraryProjection.Supported
        assertEquals(capture.order.query, projected.view.query)
        assertEquals(BrowseMediaType.Series, projected.view.mediaType)
        val extra = JsonObject(raw + ("expression" to buildJsonObject { put("hidden_future_clause", true) }))
        assertTrue(state.copy(definition = JsonObject(state.definition + ("query" to extra))).libraryView(binding()) is CollectionLibraryProjection.Unavailable)
        assertTrue(state.copy(authority = state.authority.copy(policy_revision = 90)).libraryView(binding()) is CollectionLibraryProjection.Unavailable)
    }
    @Test fun manualEditUsesOpaqueOccurrenceOrderAndPreservesDiscoveryMembership() {
        val snapshot = snapshot()
        val command = CollectionEditPlan(snapshot, title = "Renamed", orderKeys = snapshot.items.reversed().map { it.item_key }).command(capabilities())
        val body = collectionAuthoringJson.parseToJsonElement(command.body).jsonObject
        assertEquals(emptyList<JsonElement>(), body.getValue("edits").jsonArray)
        assertEquals(snapshot.items.reversed().map { it.item_key }, body.getValue("order").jsonArray.map { it.jsonObject.getValue("item_key").jsonPrimitive.content })
        assertEquals(JsonNull, body["duplicate_policy"])
        assertFalse(body.containsKey("input"))
        assertThrows(IllegalArgumentException::class.java) { CollectionEditPlan(snapshot, orderKeys = listOf(snapshot.items.first().item_key)).command(capabilities()) }
    }
    @Test fun liveOrderNegotiatesSurvivorsThenAppendAndNeverStrictCompleteOrder() {
        val snapshot = snapshot(live = true)
        val command = CollectionEditPlan(snapshot, orderKeys = snapshot.items.reversed().map { it.item_key }).command(capabilities())
        val body = collectionAuthoringJson.parseToJsonElement(command.body).jsonObject
        assertEquals(JsonNull, body["order"])
        assertEquals("survivors_then_append_v1", body.getValue("live_order_intent").jsonObject.getValue("kind").jsonPrimitive.content)
        assertThrows(IllegalArgumentException::class.java) { CollectionEditPlan(snapshot).command(capabilities().copy(live_order_intent_v1 = false)) }
    }
    @Test fun journalSurvivesRestartBlocksReplacementAndRetainsSettledReceipt() {
        val root = Files.createTempDirectory("phone-collection-journal")
        try {
            val command = collectionBrowseCommand("Night", capture().input, preview(capture()))
            val record = CollectionAuthoringRecord.pending(binding().scope, command)
            FileCollectionAuthoringJournal(root).pending(record)
            val reopened = FileCollectionAuthoringJournal(root)
            assertEquals(record, reopened.read(record.scope))
            assertThrows(IllegalArgumentException::class.java) { reopened.pending(record.copy(command = command.copy(operation = uuid(90)))) }
            reopened.resolve(record, CollectionAuthoringResolution(receipt = receipt(command)))
            assertEquals(receipt(command), FileCollectionAuthoringJournal(root).read(record.scope)?.resolution?.receipt)
            assertNull(reopened.read(record.scope.copy(account = uuid(91))))
        } finally { root.toFile().deleteRecursively() }
    }
    @Test fun failedDirectorySyncPoisonsWriterAndBlocksAutomaticRepair() {
        val root = Files.createTempDirectory("phone-collection-sync")
        try {
            val store = FileCollectionAuthoringJournal(root, object : CollectionAuthoringFileOps() {
                override fun sync(path: java.nio.file.Path) { error("Injected directory sync failure") }
            })
            val command = collectionBrowseCommand("Night", capture().input, preview(capture()))
            assertThrows(IllegalStateException::class.java) { store.pending(CollectionAuthoringRecord.pending(binding().scope, command)) }
            assertThrows(IllegalStateException::class.java) { store.read(binding().scope) }
        } finally { root.toFile().deleteRecursively() }
    }
    @Test fun lostAcknowledgementRestoresSameOperationAndReadbackNeverResubmits() = runTest {
        val transport = FixtureTransport().apply { loseAcknowledgement = true }
        val journal = FixtureJournal()
        val controller = CollectionAuthoringController(transport, journal, this, StandardTestDispatcher(testScheduler))
        controller.bind(binding()); advanceUntilIdle()
        controller.beginBrowse(capture(), "Night"); advanceUntilIdle()
        controller.save(controller.state.value.draft!!.id); advanceUntilIdle()
        val command = controller.state.value.pending!!.command
        assertEquals(1, transport.submissions)
        controller.close()
        val restored = CollectionAuthoringController(transport, journal, this, StandardTestDispatcher(testScheduler))
        restored.bind(binding()); advanceUntilIdle()
        assertEquals(command, restored.state.value.pending?.command)
        restored.checkPending(); advanceUntilIdle()
        assertEquals(1, transport.submissions)
        assertEquals(command.operation, restored.state.value.lastReceipt?.operation_id)
        assertNull(restored.state.value.pending)
    }
    @Test fun unavailableReadbackAndScopeChangeKeepIndependentJournal() = runTest {
        val transport = FixtureTransport().apply { loseAcknowledgement = true; hideReceipt = true }
        val journal = FixtureJournal()
        val controller = CollectionAuthoringController(transport, journal, this, StandardTestDispatcher(testScheduler))
        controller.bind(binding()); advanceUntilIdle()
        controller.beginBrowse(capture(), "Night"); advanceUntilIdle()
        controller.save(controller.state.value.draft!!.id); advanceUntilIdle()
        val record = controller.state.value.pending
        controller.checkPending(); advanceUntilIdle()
        assertEquals(record, controller.state.value.pending)
        controller.bind(null); advanceUntilIdle()
        assertNull(controller.state.value.pending)
        assertEquals(record, journal.read(binding().scope))
        controller.bind(binding()); advanceUntilIdle()
        assertEquals(record, controller.state.value.pending)
        assertEquals(1, transport.submissions)
    }
    @Test fun storageFailureSendsNothing() = runTest {
        val transport = FixtureTransport()
        val journal = FixtureJournal().apply { failWrites = true }
        val controller = CollectionAuthoringController(transport, journal, this, StandardTestDispatcher(testScheduler))
        controller.bind(binding()); advanceUntilIdle()
        controller.beginBrowse(capture(), "Night"); advanceUntilIdle()
        controller.save(controller.state.value.draft!!.id); advanceUntilIdle()
        assertEquals(0, transport.submissions)
        assertTrue(controller.state.value.storageBlocked)
    }
    @Test fun authorityLossDuringPreviewCannotPublishOrSendSave() = runTest {
        val transport = FixtureTransport().apply { previewWait = CompletableDeferred() }
        val controller = CollectionAuthoringController(transport, FixtureJournal(), this, StandardTestDispatcher(testScheduler))
        controller.bind(binding()); advanceUntilIdle()
        controller.beginBrowse(capture(), "Night"); runCurrent()
        controller.bind(null)
        transport.previewWait!!.complete(Unit); advanceUntilIdle()
        assertNull(controller.state.value.draft)
        assertEquals(0, transport.submissions)
    }
    @Test fun unsupportedTerminalResolutionNeverReplaysUnknownWrite() = runTest {
        val transport = FixtureTransport().apply { loseAcknowledgement = true; hideReceipt = true }
        val controller = CollectionAuthoringController(transport, FixtureJournal(), this, StandardTestDispatcher(testScheduler))
        controller.bind(binding()); advanceUntilIdle()
        controller.beginBrowse(capture(), "Night"); advanceUntilIdle()
        controller.save(controller.state.value.draft!!.id); advanceUntilIdle()
        controller.resolvePending(); advanceUntilIdle()
        assertEquals(0, transport.resolutions)
        assertEquals(1, transport.submissions)
        assertNotNull(controller.state.value.pending)
    }
    @Test fun terminalRejectionRequiresReloadAndRetainsEarlierDraftForReview() = runTest {
        val transport = FixtureTransport().apply { loseAcknowledgement = true; terminalSupported = true; rejectOutcome = true }
        val controller = CollectionAuthoringController(transport, FixtureJournal(), this, StandardTestDispatcher(testScheduler))
        controller.bind(binding()); advanceUntilIdle()
        controller.beginBrowse(capture(), "Night"); advanceUntilIdle()
        val draft = controller.state.value.draft!!
        controller.save(draft.id); advanceUntilIdle()
        controller.checkPending(); advanceUntilIdle()
        assertNull(controller.state.value.pending)
        assertEquals(draft, controller.state.value.draft)
        assertTrue(controller.state.value.draftNeedsReload)
        assertNull(controller.save(draft.id))
        assertEquals(1, transport.submissions)
        controller.open(uuid(20)); advanceUntilIdle()
        assertEquals(draft, controller.state.value.priorDraft)
        assertFalse(controller.state.value.draftNeedsReload)
    }
    @Test fun corruptedRecordBodyIsRejectedBeforeExactResolutionCanUseIt() {
        val command = collectionBrowseCommand("Night", capture().input, preview(capture()))
        val record = CollectionAuthoringRecord.pending(binding().scope, command)
        assertThrows(IllegalArgumentException::class.java) { record.copy(command = command.copy(body = command.body.replace("Night", "Other"))).validate() }
    }

    @Test fun backendTitleByteLimitBlocksBeforeJournalAndCanBeCorrected() = runTest {
        val transport = FixtureTransport(); val journal = FixtureJournal()
        val controller = CollectionAuthoringController(transport, journal, this, StandardTestDispatcher(testScheduler))
        controller.bind(binding()); advanceUntilIdle()
        val atLimit = "é".repeat(256) // 512 UTF-8 bytes, not 512 JVM characters.
        controller.beginBrowse(capture(), atLimit); advanceUntilIdle()
        assertTrue(controller.state.value.canSave)
        controller.rename(controller.state.value.draft!!.id, atLimit + "a")
        assertNotNull(controller.state.value.titleError)
        assertFalse(controller.state.value.canSave)
        assertNull(controller.save(controller.state.value.draft!!.id))
        assertEquals(0, transport.submissions); assertTrue(journal.records.isEmpty())
        assertThrows(IllegalArgumentException::class.java) { collectionBrowseCommand(atLimit + "a", capture().input, preview(capture())) }
        controller.rename(controller.state.value.draft!!.id, atLimit)
        assertTrue(controller.state.value.canSave)
        controller.save(controller.state.value.draft!!.id); advanceUntilIdle()
        assertEquals(1, transport.submissions)
        assertNull(controller.state.value.pending)
    }
    @Test fun alreadyPresentAndStagedAdditionsDoNotCreateCanonicalOrderAliases() = runTest {
        val controller = CollectionAuthoringController(FixtureTransport(), FixtureJournal(), this, StandardTestDispatcher(testScheduler))
        controller.bind(binding()); advanceUntilIdle(); controller.open(uuid(20)); advanceUntilIdle()
        val original = controller.state.value.draft as CollectionAuthoringDraft.Members
        val present = CollectionAuthoringAddTarget(binding(), uuid(3), original.plan.snapshot.items.first().media_id!!)
        controller.add(original.id, present)
        assertEquals(original, controller.state.value.draft)
        val target = CollectionAuthoringAddTarget(binding(), uuid(3), CollectionMediaId("movie", uuid(99)))
        controller.add(original.id, target)
        val once = controller.state.value.draft as CollectionAuthoringDraft.Members
        controller.add(once.id, target)
        assertEquals(once, controller.state.value.draft)
        assertEquals(1, once.plan.additions.size)
        val command = once.plan.command(capabilities())
        val request = collectionAuthoringJson.parseToJsonElement(command.body).jsonObject
        assertEquals(1, request.getValue("edits").jsonArray.size)
        assertEquals(3, request.getValue("order").jsonArray.size) // two opaque survivors plus one new occurrence.
        val removedKey = original.plan.snapshot.items.first().item_key
        controller.remove(once.id, removedKey)
        controller.add(controller.state.value.draft!!.id, present)
        val restored = controller.state.value.draft as CollectionAuthoringDraft.Members
        assertTrue(restored.plan.removedKeys.isEmpty())
        assertEquals(1, restored.plan.additions.size)
        restored.plan.command(capabilities())
        val alias = CollectionStagedAddition(uuid(98), present.mediaId)
        assertThrows(IllegalArgumentException::class.java) {
            original.plan.copy(additions = listOf(alias), orderKeys = original.plan.orderKeys + alias.clientKey).command(capabilities())
        }
    }
    @Test fun mutationConnectionLossSendsExactBodyOnlyOnce() = runBlocking {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setSocketPolicy(SocketPolicy.DISCONNECT_AFTER_REQUEST))
            val bound = binding(server.url("/").toString().trimEnd('/'))
            val transport = OkHttpCollectionAuthoringTransport(OkHttpClient()) { CollectionAuthoringCredentials("fixture-bearer") { true } }
            val command = collectionBrowseCommand("Night", capture().input, preview(capture()))
            assertTrue(transport.submit(bound, command) is CollectionAuthoringReply.Failure)
            assertEquals(1, server.requestCount)
            val request = server.takeRequest()
            assertEquals(command.body, request.body.readUtf8())
            assertEquals(command.method, request.method)
            assertEquals(command.endpoint, request.path)
        }
    }
    @Test fun collectionRedirectNeverForwardsBearerOrRepeatsMutation() = runBlocking {
        MockWebServer().use { first -> MockWebServer().use { other ->
            first.enqueue(MockResponse().setResponseCode(307).setHeader("Location", other.url("/capture")))
            val transport = OkHttpCollectionAuthoringTransport(OkHttpClient()) { CollectionAuthoringCredentials("fixture-bearer") { true } }
            val command = collectionBrowseCommand("Night", capture().input, preview(capture()))
            assertTrue(transport.submit(binding(first.url("/").toString().trimEnd('/')), command) is CollectionAuthoringReply.Failure)
            assertEquals(1, first.requestCount)
            assertEquals(0, other.requestCount)
        } }
    }
    @Test fun revokedAuthorityCannotAdmitAnInflightCapabilityResponse() = runBlocking {
        MockWebServer().use { server ->
            val current = AtomicBoolean(true)
            server.dispatcher = object : Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse {
                    current.set(false)
                    return MockResponse().setBody(buildJsonObject { put("status", "success"); put("data", collectionAuthoringJson.encodeToJsonElement(capabilities())) }.toString())
                }
            }
            val transport = OkHttpCollectionAuthoringTransport(OkHttpClient()) { CollectionAuthoringCredentials("fixture-bearer") { current.get() } }
            assertTrue(transport.capabilities(binding(server.url("/").toString().trimEnd('/'))) is CollectionAuthoringReply.Failure)
            assertEquals(1, server.requestCount)
        }
    }
    @Test fun ownerOnlyAuthoring404IsEditingUnavailableWithoutRecoveryOrWrites() = runBlocking {
        MockWebServer().use { server ->
            server.enqueue(MockResponse().setResponseCode(404))
            val transport = OkHttpCollectionAuthoringTransport(OkHttpClient()) { CollectionAuthoringCredentials("fixture-bearer") { true } }
            assertEquals(CollectionAuthoringReply.Unsupported,
                transport.definition(binding(server.url("/").toString().trimEnd('/')), uuid(20)))
            assertEquals("/api/v1/collections/${uuid(20)}/authoring", server.takeRequest().path)
            assertEquals(1, server.requestCount)
        }
    }

    @Test fun readOnlyCollectionKeepsBrowsingSeparateFromPrivateEditing() = runTest {
        val transport = FixtureTransport().apply { definitionUnsupported = true }
        val journal = FixtureJournal()
        val controller = CollectionAuthoringController(transport, journal, this, StandardTestDispatcher(testScheduler))
        controller.bind(binding()); advanceUntilIdle(); controller.open(uuid(20)); advanceUntilIdle()
        val current = controller.state.value.forCollection(uuid(20))
        assertEquals("Editing is unavailable for this collection", current.readNotice?.message)
        assertNull(current.message)
        assertNull(current.pending)
        assertFalse(current.storageBlocked)
        assertTrue(journal.records.isEmpty())
        assertEquals(0, transport.submissions)
        assertEquals(0, transport.recoveryReads)
    }

    @Test fun failedReadBelongsOnlyToItsCollectionAndIsNotAnUncertainSave() = runTest {
        val transport = FixtureTransport().apply { failDefinition = true }
        val journal = FixtureJournal()
        val controller = CollectionAuthoringController(transport, journal, this, StandardTestDispatcher(testScheduler))
        controller.bind(binding()); advanceUntilIdle()
        controller.open(uuid(20)); advanceUntilIdle()
        val failed = controller.state.value
        assertNull(failed.message)
        assertNull(failed.pending)
        assertEquals(uuid(20), failed.readNotice?.collectionId)
        assertNotNull(failed.forCollection(uuid(20)).readNotice)
        assertNull(failed.forCollection(uuid(21)).readNotice)
        assertEquals(0, transport.submissions)
        assertTrue(journal.records.isEmpty())
        transport.failDefinition = false
        controller.open(uuid(21)); advanceUntilIdle()
        assertNull(controller.state.value.readNotice)
        assertEquals(uuid(21), controller.state.value.definition?.collection_id)
        assertNotNull(controller.state.value.forCollection(uuid(21)).draft)
        assertNull(controller.state.value.forCollection(uuid(20)).draft)
    }

    @Test fun openingAnotherCollectionPreservesExactUnknownWriteAndItsAccountWideFence() = runTest {
        val transport = FixtureTransport().apply { loseAcknowledgement = true }
        val journal = FixtureJournal()
        val controller = CollectionAuthoringController(transport, journal, this, StandardTestDispatcher(testScheduler))
        controller.bind(binding()); advanceUntilIdle(); controller.open(uuid(20)); advanceUntilIdle()
        controller.save(requireNotNull(controller.state.value.draft).id); advanceUntilIdle()
        val original = requireNotNull(controller.state.value.pending)
        val unknownMessage = controller.state.value.message
        controller.open(uuid(21)); advanceUntilIdle()
        val normal = controller.state.value.forCollection(uuid(21))
        assertSame(original, normal.pending)
        assertEquals(original, journal.records[binding().scope])
        assertEquals(unknownMessage, normal.message)
        assertEquals(uuid(20), normal.messageCollectionId)
        assertEquals(uuid(21), normal.definition?.collection_id)
        assertFalse(normal.canSave)
        assertEquals(1, transport.submissions)
        assertEquals(0, transport.resolutions)
        assertEquals(0, transport.recoveryReads)
        controller.save(requireNotNull(normal.draft).id); advanceUntilIdle()
        assertSame(original, controller.state.value.pending)
        assertEquals(original, journal.records[binding().scope])
        assertEquals(1, transport.submissions)
    }

    @Test fun successfulOpenRetiresAnEarlierPreparationFailureWhenNoSaveIsPending() = runTest {
        val transport = FixtureTransport().apply { failDefinition = true }
        val controller = CollectionAuthoringController(transport, FixtureJournal(), this, StandardTestDispatcher(testScheduler))
        controller.bind(binding()); advanceUntilIdle()
        // An unadmitted base fails before minting any command, rather than creating an unknown Save.
        controller.beginBrowse(capture(), "Night", snapshot().state); advanceUntilIdle()
        assertEquals("Collection changes could not be prepared", controller.state.value.message)
        assertNull(controller.state.value.pending)
        transport.failDefinition = false
        controller.open(uuid(20)); advanceUntilIdle()
        assertNull(controller.state.value.message)
        assertNull(controller.state.value.readNotice)
        assertEquals(0, transport.submissions)
    }

    @Test fun oldReadFailureCannotPublishAfterActorRebinding() = runTest {
        val wait = CompletableDeferred<Unit>()
        val transport = FixtureTransport().apply { definitionWait = wait; failDefinition = true }
        val controller = CollectionAuthoringController(transport, FixtureJournal(), this, StandardTestDispatcher(testScheduler))
        controller.bind(binding()); advanceUntilIdle(); controller.open(uuid(20)); runCurrent()
        val next = binding("http://other-server:7777")
        controller.bind(next)
        wait.complete(Unit); advanceUntilIdle()
        assertEquals(next, controller.state.value.binding)
        assertNull(controller.state.value.readNotice)
        assertNull(controller.state.value.message)
        assertNull(controller.state.value.definition)
        assertFalse(controller.state.value.busy)
    }

    @Test fun presentationScopesPreparationMessagesButKeepsStorageFailureVisible() {
        val state = CollectionAuthoringState(message = "Collection changes could not be prepared", messageCollectionId = uuid(20))
        assertNotNull(state.forCollection(uuid(20)).message)
        assertNull(state.forCollection(uuid(21)).message)
        assertNull(state.forCollection(null).message)
        assertNotNull(state.copy(storageBlocked = true).forCollection(uuid(21)).message)
    }

    private class FixtureJournal : CollectionAuthoringJournal {
        val records = mutableMapOf<CollectionAuthoringScope, CollectionAuthoringRecord>()
        var failWrites = false
        override fun read(scope: CollectionAuthoringScope) = records[scope]
        override fun pending(record: CollectionAuthoringRecord) { check(!failWrites); check(records[record.scope]?.resolution != null || records[record.scope] == null); records[record.scope] = record }
        override fun resolve(record: CollectionAuthoringRecord, resolution: CollectionAuthoringResolution) { resolution.validate(record.command); records[record.scope] = record.copy(resolution = resolution) }
    }
    private class FixtureTransport : CollectionAuthoringTransport {
        var submissions = 0; var resolutions = 0; var loseAcknowledgement = false; var hideReceipt = false
        var saved: CollectionAuthoringReceipt? = null
        var terminalSupported = false; var rejectOutcome = false
        var previewWait: CompletableDeferred<Unit>? = null
        var definitionWait: CompletableDeferred<Unit>? = null
        var failDefinition = false
        var definitionUnsupported = false
        var recoveryReads = 0
        override fun isCurrent(binding: CollectionAuthoringBinding) = true
        override suspend fun capabilities(binding: CollectionAuthoringBinding) = CollectionAuthoringReply.Success(capabilities().copy(terminal_operation_resolution_v1 = terminalSupported))
        override suspend fun preview(binding: CollectionAuthoringBinding, input: JsonObject): CollectionAuthoringReply<CollectionBrowsePreview> {
            previewWait?.await(); return CollectionAuthoringReply.Success(preview(capture()))
        }
        override suspend fun definition(binding: CollectionAuthoringBinding, collectionId: String): CollectionAuthoringReply<CollectionAuthoringDefinitionState> {
            definitionWait?.await()
            if (definitionUnsupported) return CollectionAuthoringReply.Unsupported
            if (failDefinition) return CollectionAuthoringReply.Failure("HTTP 403")
            return CollectionAuthoringReply.Success(snapshot().state.copy(collection_id = collectionId))
        }
        override suspend fun members(binding: CollectionAuthoringBinding, collectionId: String) =
            CollectionAuthoringReply.Success(snapshot().let { it.copy(state = it.state.copy(collection_id = collectionId)) })
        override suspend fun submit(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringReceipt> {
            submissions++; saved = receipt(command)
            return if (loseAcknowledgement) CollectionAuthoringReply.Failure("Lost acknowledgement") else CollectionAuthoringReply.Success(saved!!)
        }
        override suspend fun receipt(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringReceipt> =
            run { recoveryReads++; if (hideReceipt || saved == null) CollectionAuthoringReply.Failure("No receipt yet") else CollectionAuthoringReply.Success(saved!!) }
        override suspend fun outcome(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringOperationResult> =
            if (rejectOutcome) CollectionAuthoringReply.Success(CollectionAuthoringOperationResult(1, binding.scope.account, binding.scope.server,
                buildJsonObject { put("kind", "rejected"); putJsonObject("rejection") { put("operation_id", command.operation)
                    put("payload_hash", command.payloadHash); put("reason", "collection_query_source_changed") } }))
            else CollectionAuthoringReply.Failure("Unsupported")
        override suspend fun resolve(binding: CollectionAuthoringBinding, command: CollectionAuthoringCommand): CollectionAuthoringReply<CollectionAuthoringOperationResult> { resolutions++; return CollectionAuthoringReply.Failure("Unsupported") }
    }
    companion object {
        private fun uuid(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
        private fun hash(text: String) = collectionCanonicalHash(JsonPrimitive(text))
        private fun binding(origin: String = "http://localhost:7777"): CollectionAuthoringBinding {
            val index = LibraryIndexBinding(RouteRestoreBinding(RouteRestoreIdentity(origin, uuid(1), "login", uuid(2)), "session", "grant", 3, setOf(uuid(3))), 4, 5)
            return CollectionAuthoringBinding(CollectionAuthority(index.origin, uuid(1), "session", "grant", 3), index)
        }
        private fun capabilities() = CollectionAuthoringCapabilities(1, true, true, true, true, false,
            listOf("movie", "series"), listOf("rating"), listOf("exact_fields_v1"), 100_000, 512)
        private fun capture(kind: LibraryKind = LibraryKind.Movies): CollectionBrowseCapture {
            val b = binding()
            val query = LibraryBrowseQuery(sort = BrowseSortField.Rating, direction = BrowseSortDirection.Descending, ratingRange = ScalarRange(70, 100))
            val entries = (10..12).map { LibraryCatalogEntry(CollectionMediaId(if (kind == LibraryKind.Movies) "movie" else "series", uuid(it)), uuid(3)) }
            return CollectionBrowseCapture(b, ResolvedLibraryQueryIndex(b.index, LibraryInfo(uuid(3), "Library", kind), query,
                LibraryIndexCapabilities(false, false, emptyList(), emptyList(), 0), LibraryIndexStamp(uuid(1), uuid(2), 4, 5, 8, 9), entries, LibraryPartitionCount(10, 3), 1))
        }
        private fun preview(capture: CollectionBrowseCapture): CollectionBrowsePreview {
            val query = capture.order.query.normalizedQuery(capture.order.library.id, capture.mediaType)
            return CollectionBrowsePreview(1, query, CollectionBrowseObservation(collectionCanonicalHash(query), capture.binding.observationAuthority,
                collectionCanonicalHash(collectionAuthoringJson.encodeToJsonElement(capture.order.items.map { it.media_id })), capture.order.items.size), true,
                capture.order.items.map { it.media_id }, emptyList())
        }
        private fun snapshot(live: Boolean = false): CollectionEditableSnapshot {
            val version = CollectionLiveVersion(1, 2, 3)
            val definition = buildJsonObject { put("kind", if (live) "live" else "manual"); if (live) put("version", collectionAuthoringJson.encodeToJsonElement(version)) }
            val items = listOf(CollectionEditableItem("opaque-a", 0, CollectionMediaId("series", uuid(10)), "Series", "available"),
                CollectionEditableItem("opaque-restricted", 1, null, null, "restricted"))
            val membership = collectionCanonicalHash(JsonArray(items.map { JsonArray(listOf(JsonPrimitive(it.item_key), JsonPrimitive(it.position))) }))
            return CollectionEditableSnapshot(1, CollectionAuthoringDefinitionState(1, uuid(20), 7, "Discovery keeps", definition = definition,
                authority = binding().observationAuthority), CollectionEditObservation(7, binding().observationAuthority, if (live) version else null, membership, 2), items, true)
        }
        private fun receipt(command: CollectionAuthoringCommand): CollectionAuthoringReceipt {
            val request = collectionAuthoringJson.parseToJsonElement(command.body).jsonObject
            return CollectionAuthoringReceipt(1, command.operation, command.payloadHash, command.collection ?: uuid(20),
                request["expected_revision"]?.jsonPrimitive?.long, 8, hash("definition"), hash("membership"), 3, available = true, replayed = false)
        }
    }
}
