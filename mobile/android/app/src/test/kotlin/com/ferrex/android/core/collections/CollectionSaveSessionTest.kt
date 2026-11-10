package com.ferrex.android.core.collections

import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.presentation.core.LayerState
import com.ferrex.presentation.core.SaveActionKind
import com.ferrex.presentation.core.SaveLayer
import com.ferrex.presentation.core.SaveOutcome
import com.ferrex.presentation.core.SavePhase
import com.ferrex.presentation.core.WriteKind
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.launch
import com.ferrex.android.core.auth.AuthConnectionHealth
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** A fixed host clock; the save controller never reads time for a decision. */
private val collectionSaveTestClock = { com.ferrex.presentation.core.Now(1_000_000uL, 1_762_700_000_000L) }

/**
 * The Android host of the shared collection-save controller, driven through its real executor and
 * a fake transport whose replies are held by CompletableDeferred gates (Phase 1 rows S1–S5, S8, S9).
 */
@OptIn(ExperimentalCoroutinesApi::class)
class CollectionSaveSessionTest {
    private val authority = CollectionAuthority("https://isolated.invalid", "user", "login-a")
    private val keep = CollectionSummary(CollectionIdentity(KEEP), "Keep", "manual", CollectionOwner("user", "user"), CollectionVersion(1))
    private fun media(n: Int) = CollectionMediaId("movie", "636f6c6c-7361-7000-8000-${n.toString().padStart(12, '0')}")
    private fun target(n: Int) = CollectionSaveTarget(media(n), "Work $n",
        CollectionCaller(MediaRouteArgs(BrowseMediaType.Movie, media(n).id, null, BrowseSourceSurface.LibraryGrid), "grid:$n"))

    /** An in-memory server: one manual collection, optimistic revisions, gates on every call. */
    private class Server {
        val members = mutableListOf<CollectionMember>()
        val collections = mutableListOf<CollectionSummary>()
        var revision = 1L
        val adds = mutableListOf<CollectionAddRequest>()
        val removes = mutableListOf<CollectionRemoveRequest>()
        val creates = mutableListOf<CollectionCreateRequest>()
        val created = mutableMapOf<String, CollectionSummary>()
        var reads = 0
        var readGate: CompletableDeferred<Unit>? = null
        var addGate: CompletableDeferred<Unit>? = null
        var removeGate: CompletableDeferred<Unit>? = null
        /** The read with this one-based number fails as an incomplete paged read. */
        var failRead: Int? = null
        /** Returned before anything commits. */
        var failAdd: ApiResult<CollectionAddResponse>? = null
        var addReply: ((ApiResult<CollectionAddResponse>) -> ApiResult<CollectionAddResponse>)? = null
        var loseRemove = false
        var loseCreate = false
    }

    private inner class Transport(private val server: Server) : CollectionTransport {
        override suspend fun destinations(authority: CollectionAuthority) = ApiResult.Success(server.collections.toList())
        override suspend fun snapshot(authority: CollectionAuthority, collectionId: String): ApiResult<CollectionSnapshot> {
            server.readGate?.await()
            server.reads++
            if (server.reads == server.failRead) return ApiResult.ParseError("Partial pagination")
            return ApiResult.Success(CollectionSnapshot(collectionId, server.members.toList(), server.revision))
        }
        override suspend fun add(authority: CollectionAuthority, collectionId: String, request: CollectionAddRequest): ApiResult<CollectionAddResponse> {
            server.adds += request
            server.addGate?.await()
            server.failAdd?.let { server.failAdd = null; return it }
            if (request.expectedRevision != server.revision) return ApiResult.HttpError(409, "Conflict")
            val id = request.items.single().mediaId
            val present = server.members.any { it.mediaId == id }
            if (!present) { server.members += CollectionMember(id.itemKey, id, "Saved", position = server.members.size); server.revision++ }
            val reply: ApiResult<CollectionAddResponse> = ApiResult.Success(CollectionAddResponse(collectionId,
                listOf(CollectionAddResult(id.itemKey, if (present) "already_present" else "added")), CollectionVersion(server.revision)))
            return server.addReply?.let { server.addReply = null; it(reply) } ?: reply
        }
        override suspend fun remove(authority: CollectionAuthority, collectionId: String, request: CollectionRemoveRequest): ApiResult<CollectionRemoveResponse> {
            server.removes += request
            server.removeGate?.await()
            if (request.expectedRevision != server.revision) return ApiResult.HttpError(409, "Conflict")
            server.members.removeAll { it.itemKey in request.itemKeys }; server.revision++
            if (server.loseRemove) { server.loseRemove = false; return ApiResult.NetworkError("Response lost") }
            return ApiResult.Success(CollectionRemoveResponse(collectionId, request.itemKeys, emptyList(), CollectionVersion(server.revision)))
        }
        override suspend fun create(authority: CollectionAuthority, request: CollectionCreateRequest): ApiResult<CollectionCreateResponse> {
            server.creates += request
            val summary = server.created.getOrPut(request.requestId) {
                CollectionSummary(CollectionIdentity(CREATED), request.collection.title, "manual",
                    CollectionOwner("user", authority.userId), CollectionVersion(1),
                    mediaScope = request.collection.mediaScope).also { server.collections += it }
            }
            if (server.loseCreate) { server.loseCreate = false; return ApiResult.NetworkError("Response lost") }
            return ApiResult.Success(CollectionCreateResponse(request.requestId, CollectionCreatedDetail(summary)))
        }
    }

    private fun server() = Server().apply { collections += keep }
    private fun TestScope.controller(
        server: Server,
        store: CollectionSaveStore = InMemoryCollectionSaveStore(),
        current: (CollectionAuthority) -> Boolean = { true },
    ) = CollectionSaveController(Transport(server), backgroundScope, current, store, clock = collectionSaveTestClock).also { it.bind(authority) }

    private fun CollectionSaveController.layer(): SaveLayer = state.value.layer ?: error("no Save layer")
    private fun CollectionSaveController.offers(kind: SaveActionKind) =
        state.value.layer?.actions?.any { it.kind == kind && it.availability is com.ferrex.presentation.core.Availability.Enabled } == true
    private fun TestScope.save(controller: CollectionSaveController, n: Int) {
        controller.open(target(n)); runCurrent()
        controller.choose(controller.layer().id, KEEP); runCurrent()
    }

    @Test fun s1PendingSaveSurvivesNavigatingAwayAndBack() = runTest {
        val server = server().apply { addGate = CompletableDeferred() }
        val controller = controller(server)
        save(controller, 1)
        val op = controller.layer()
        assertEquals(LayerState.Saving, op.state)
        assertTrue(op.busy)
        controller.dismiss(op.id)
        controller.open(target(2)); runCurrent()
        assertNotEquals("another title opens its own chooser", op.id, controller.layer().id)
        controller.dismiss()
        controller.open(target(1)); runCurrent()
        assertEquals(op.id, controller.layer().id)
        server.addGate!!.complete(Unit); runCurrent()
        assertEquals(LayerState.Settled(SaveOutcome.Added), controller.layer().state)
        assertEquals(1, server.adds.size)
    }

    @Test fun s2LostAcknowledgementReadsBackPresentWithoutASecondWrite() = runTest {
        val server = server().apply { addReply = { ApiResult.NetworkError("Response lost") } }
        val controller = controller(server)
        save(controller, 1)
        assertEquals(LayerState.Settled(SaveOutcome.PresentAfterRead(WriteKind.SAVE)), controller.layer().state)
        assertFalse(controller.offers(SaveActionKind.UNDO))
        assertFalse(controller.offers(SaveActionKind.SAVE_AGAIN))
        assertEquals(listOf(1L), server.adds.map { it.expectedRevision })
        assertEquals(2, server.reads)
    }

    @Test fun s3FailedSaveIsReconciledNeverRetriedAndTryAgainReadsBeforeAdding() = runTest {
        // The add fails before committing, and the read-back after it fails too.
        val server = server().apply { failAdd = ApiResult.HttpError(503, "Unavailable"); failRead = 2 }
        val controller = controller(server)
        save(controller, 1)
        val op = controller.layer().id
        assertEquals(LayerState.Unconfirmed(WriteKind.SAVE), controller.layer().state)
        assertEquals(SavePhase.FAILED, controller.layer().phase)
        assertFalse(controller.offers(SaveActionKind.SAVE_AGAIN))
        controller.activate(op, SaveActionKind.SAVE_AGAIN); runCurrent()
        assertEquals("never retried", 1, server.adds.size)
        // D24: Try again reads first; the read finds the title absent, so it adds once.
        controller.activate(op, SaveActionKind.TRY_AGAIN); runCurrent()
        assertEquals("the same operation retries", op, controller.layer().id)
        assertEquals(LayerState.Settled(SaveOutcome.Added), controller.layer().state)
        assertEquals(2, server.adds.size)
        assertEquals(3, server.reads)
    }

    @Test fun s3D18ForbiddenSaveIsReadBackNeverRetried() = runTest {
        // D18: a 4xx is read back like any other failed save; the absent read allows a fresh Save.
        val server = server().apply { failAdd = ApiResult.HttpError(403, "Forbidden") }
        val controller = controller(server)
        save(controller, 1)
        assertEquals(LayerState.Settled(SaveOutcome.AbsentAfterRead), controller.layer().state)
        assertEquals("the read before the write and the read back", 2, server.reads)
        assertEquals("never retried", 1, server.adds.size)
        assertTrue(controller.offers(SaveActionKind.TRY_AGAIN))
    }

    @Test fun s4UndoWithALostAcknowledgementResolvesByReadBack() = runTest {
        val server = server()
        val controller = controller(server)
        save(controller, 1)
        val op = controller.layer().id
        assertTrue(controller.offers(SaveActionKind.UNDO))
        server.loseRemove = true
        controller.activate(op, SaveActionKind.UNDO); runCurrent()
        assertEquals(LayerState.Settled(SaveOutcome.Removed), controller.layer().state)
        assertFalse(controller.offers(SaveActionKind.UNDO))
        assertEquals(1, server.removes.size)
        assertTrue(server.members.isEmpty())
    }

    @Test fun s5UncertainCreationContinuesWithTheSameRequestKey() = runTest {
        val server = server().apply { loseCreate = true }
        val controller = controller(server)
        controller.open(target(3)); runCurrent()
        val chooser = controller.layer().id
        controller.activate(chooser, SaveActionKind.NEW_COLLECTION)
        assertEquals("Work 3", controller.layer().name!!.value)
        controller.nameChanged(chooser, "Weekend")
        controller.createAndSave(chooser); runCurrent()
        val op = controller.layer()
        assertEquals(LayerState.CreationUncertain, op.state)
        controller.dismiss(op.id)
        // D24: Save on the title shows the uncertain creation and continues it, never a fresh chooser.
        controller.open(target(3)); runCurrent()
        assertEquals("the uncertain creation shows again", op.id, controller.layer().id)
        assertEquals(LayerState.Settled(SaveOutcome.Added), controller.layer().state)
        assertEquals(2, server.creates.size)
        assertEquals(1, server.creates.map { it.requestId }.distinct().size)
        assertEquals(1, server.created.size)
        assertEquals("Weekend", controller.layer().destination)
        assertEquals(CollectionOwner("user", "user"), server.creates.first().collection.owner)
    }

    @Test fun s8PendingSaveRestoresAfterProcessDeathAndResolves() = runTest {
        val store = InMemoryCollectionSaveStore()
        val server = server().apply { addGate = CompletableDeferred() }
        val process = CoroutineScope(backgroundScope.coroutineContext + Job())
        val dying = CollectionSaveController(Transport(server), process, { true }, store, clock = collectionSaveTestClock).also { it.bind(authority) }
        save(dying, 1)
        assertEquals(LayerState.Saving, dying.layer().state)
        assertNotNull("the in-flight write is persisted", store.bytes)
        // The add commits but its reply is lost; the read-back is still held when the process dies.
        server.addReply = { ApiResult.NetworkError("Response lost") }
        server.readGate = CompletableDeferred()
        server.addGate!!.complete(Unit); runCurrent()
        assertEquals(LayerState.Reading(WriteKind.SAVE), dying.layer().state)
        val stored = store.bytes!!
        process.cancel()

        val restarted = CollectionSaveController(Transport(server), backgroundScope, { true }, InMemoryCollectionSaveStore().apply { bytes = stored }, clock = collectionSaveTestClock)
        restarted.bind(authority); runCurrent()
        val restored = restarted.state.value.save.recent.single()
        assertEquals(LayerState.Reading(WriteKind.SAVE), restored.state)
        restarted.open(target(1)); runCurrent()
        assertEquals(restored.op, restarted.layer().id)
        server.readGate!!.complete(Unit); runCurrent()
        assertEquals(LayerState.Settled(SaveOutcome.PresentAfterRead(WriteKind.SAVE)), restarted.layer().state)
        assertEquals("restore never re-adds", 1, server.adds.size)
    }

    @Test fun s8RestoredBytesOfAnotherAccountAreIgnored() = runTest {
        val store = InMemoryCollectionSaveStore()
        val server = server().apply { addGate = CompletableDeferred() }
        save(controller(server, store), 1)
        val stored = store.bytes!!
        val otherStore = InMemoryCollectionSaveStore().apply { bytes = stored }
        val other = CollectionSaveController(Transport(server), backgroundScope, { true }, otherStore, clock = collectionSaveTestClock)
        other.bind(authority.copy(userId = "someone-else")); runCurrent()
        assertTrue(other.state.value.save.recent.isEmpty())
        assertEquals("nothing was read back or written", 1, server.reads)
        assertArrayEquals(stored, otherStore.bytes)
    }

    @Test fun d24ReconnectAndResumeCheckAnUnresolvedSaveAgain() = runTest {
        // The add commits with its reply lost and the read-back fails: the outcome is unknown.
        val server = server().apply { addReply = { ApiResult.NetworkError("Response lost") }; failRead = 2 }
        val controller = controller(server)
        val health = MutableStateFlow(AuthConnectionHealth.Online)
        backgroundScope.launch { controller.resumeOnReconnect(health) }
        save(controller, 1)
        assertEquals(LayerState.Unconfirmed(WriteKind.SAVE), controller.layer().state)
        health.value = AuthConnectionHealth.Offline; runCurrent()
        assertEquals("going offline sends nothing", 2, server.reads)
        // The connection returns: the host sends Resumed and Rust reads once more.
        health.value = AuthConnectionHealth.Online; runCurrent()
        assertEquals(LayerState.Settled(SaveOutcome.PresentAfterRead(WriteKind.SAVE)), controller.layer().state)
        assertEquals(3, server.reads)
        // Another resume (the app came back) has nothing left to check.
        controller.resumed(); runCurrent()
        assertEquals(3, server.reads)
        assertEquals("never re-added", 1, server.adds.size)
    }

    @Test fun d24NoticeIsHandedOverOnceAndReopensItsOperation() = runTest {
        val server = server().apply { addGate = CompletableDeferred() }
        val controller = controller(server)
        val notices = mutableListOf<com.ferrex.presentation.core.SaveNotice>()
        backgroundScope.launch { controller.notices().toList(notices) }
        save(controller, 1)
        val op = controller.layer().id
        controller.dismiss(op); runCurrent()
        // The save finishes out of sight: one notice, marked shown as it is handed over.
        server.addGate!!.complete(Unit); runCurrent()
        assertEquals(listOf(op), notices.map { it.op })
        assertEquals("Saved Work 1 to Keep", notices.single().text.en)
        assertNull(controller.state.value.save.notice)
        assertNull(controller.state.value.layer)
        // Selecting the notice reopens the operation.
        controller.reopen(op); runCurrent()
        assertEquals(op, controller.layer().id)
        assertEquals(SavePhase.DONE, controller.layer().phase)
        assertEquals(1, notices.size)
    }

    @Test fun s9SameAccountRebindDropsPendingOperationsWithoutRestoringThem() = runTest {
        val store = InMemoryCollectionSaveStore()
        val server = server().apply { addGate = CompletableDeferred() }
        val controller = controller(server, store)
        save(controller, 1)
        assertNotNull(store.bytes)
        // A re-verified grant mints a new epoch for the same account and server: the write is dropped (S9),
        // and the stored copy of what was just dropped must not come back as a restore.
        controller.bind(authority.copy(contentAccessEpoch = 2))
        runCurrent()
        assertTrue(controller.state.value.save.recent.isEmpty())
        assertNull(store.bytes)
        server.addGate!!.complete(Unit); runCurrent()
        assertTrue(controller.state.value.save.recent.isEmpty())
        assertEquals(1, server.reads)
    }

    @Test fun s9AccountSwitchMidOperationDropsTheLateResult() = runTest {
        val store = InMemoryCollectionSaveStore()
        val server = server().apply { addGate = CompletableDeferred() }
        var live: CollectionAuthority? = authority
        val controller = controller(server, store) { it == live }
        save(controller, 1)
        assertNotNull(store.bytes)
        // The provider moves on before the collector binds: the late receipt is dropped in Rust.
        live = authority.copy(sessionKey = "login-b")
        server.addGate!!.complete(Unit); runCurrent()
        assertNull(controller.state.value.layer)
        assertTrue(controller.state.value.save.recent.isEmpty())
        assertNull("a dropped write is not kept for restore", store.bytes)
        controller.bind(live)
        assertTrue(controller.state.value.save.recent.isEmpty())
        // A server switch drops a chooser whose list is still loading.
        controller.open(target(2)); runCurrent()
        assertNotNull(controller.state.value.layer)
        controller.bind(authority.copy(serverUrl = "https://other.invalid", sessionKey = "login-c"))
        assertNull(controller.state.value.layer)
    }
}

private const val KEEP = "636f6c6c-0000-4000-8000-000000000001"
private const val CREATED = "636f6c6c-0000-4000-8000-0000000000c1"
