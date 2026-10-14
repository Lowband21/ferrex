package com.ferrex.android.core.collections

import com.ferrex.android.core.browse.*
import com.ferrex.android.navigation.*
import com.ferrex.android.ui.collections.applyPhoneCollectionViewQuery
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class CollectionViewQueryOwnerTest {
    @Test fun delayedApplyFromClosedEditorCannotInvokeTheReopenedVisitsCompletion() = runTest {
        val (binding, base) = fixture()
        val reader = Reader(binding.index)
        val owner = CollectionViewQueryOwner(reader, StandardTestDispatcher(testScheduler))
        owner.bind(binding, base)
        var visit: String? = "A"
        val appliedVisits = mutableListOf<String>()
        var currentPredicate: () -> Boolean = { visit == "A" }
        var currentCompletion: (CollectionViewQuerySelection) -> Unit = { appliedVisits += "A" }
        val first = async { applyPhoneCollectionViewQuery(owner, binding, base, LibraryBrowseQuery(), null,
            currentPredicate, currentCompletion) }
        runCurrent()
        val delayed = reader.calls.receive()
        visit = null // Close A, then reopen the same collection/base as B.
        visit = "B"
        currentPredicate = { visit == "B" }
        currentCompletion = { appliedVisits += "B" }
        delayed.answer.complete(LibraryIndexResult.Success(index(binding, base, LibraryBrowseQuery())))
        runCurrent()
        assertFalse(first.await())
        assertTrue(appliedVisits.isEmpty())
        val second = async { applyPhoneCollectionViewQuery(owner, binding, base, LibraryBrowseQuery(), null,
            currentPredicate, currentCompletion) }
        runCurrent()
        reader.calls.receive().answer.complete(LibraryIndexResult.Success(index(binding, base, LibraryBrowseQuery())))
        runCurrent()
        assertTrue(second.await())
        assertEquals(listOf("B"), appliedVisits)
        owner.close()
    }

    @Test fun delayedApplyCannotReplaceSavedOrderAndDetailsReturnDoesNotReadAgain() = runTest {
        val (binding, base) = fixture()
        val reader = Reader(binding.index)
        val owner = CollectionViewQueryOwner(reader, StandardTestDispatcher(testScheduler))
        owner.bind(binding, base)
        assertEquals(0, reader.reads)
        val query = LibraryBrowseQuery(sort = BrowseSortField.Title)
        val delayed = async { owner.apply(binding, base, query, null) }
        runCurrent()
        val call = reader.calls.receive()
        owner.showSavedOrder(binding, base)
        call.answer.complete(LibraryIndexResult.Success(index(binding, base, query)))
        runCurrent()
        assertFalse(delayed.await())
        assertEquals(CollectionViewOrder.SavedOrder, owner.current(binding, base).order)
        assertSame(base, owner.current(binding, base).base)
        assertEquals(listOf("available", "restricted", "available"), base.items.map { it.availability })
        val applied = async { owner.apply(binding, base, query, null) }
        runCurrent()
        reader.calls.receive().answer.complete(LibraryIndexResult.Success(index(binding, base, query)))
        runCurrent()
        assertTrue(applied.await())
        val retained = owner.current(binding, base)
        owner.bind(binding, base) // Same root owner is retained while Details hides the Library.
        assertSame(retained, owner.current(binding, base))
        assertEquals(2, reader.reads)
        val projection = requireNotNull(retained.projection)
        assertEquals(listOf(base.items.first()), projection.rows.map { it.source })
        assertEquals(base.items.drop(1), projection.unresolvedOrUnrepresented)
        assertEquals(base.items.map { it.item_key }, CollectionEditPlan(base).orderKeys)
        owner.close()
    }

    @Test fun changedMembershipOrGrantRejectsDelayedReadsAndOldCallbacks() = runTest {
        val (binding, base) = fixture()
        val reader = Reader(binding.index)
        val owner = CollectionViewQueryOwner(reader, StandardTestDispatcher(testScheduler))
        owner.bind(binding, base)
        val delayed = async { owner.apply(binding, base, LibraryBrowseQuery(), null) }
        runCurrent()
        val call = reader.calls.receive()
        val changed = base.copy(state = base.state.copy(definition_revision = 8), observation = base.observation.copy(definition_revision = 8))
        changed.validate(binding)
        owner.bind(binding, changed)
        call.answer.complete(LibraryIndexResult.Success(index(binding, base, LibraryBrowseQuery())))
        runCurrent()
        assertFalse(delayed.await())
        assertFalse(owner.apply(binding, base, LibraryBrowseQuery(), null))
        owner.showSavedOrder(binding, base)
        assertSame(changed, owner.current(binding, changed).base)
        val currentRead = async { owner.apply(binding, changed, LibraryBrowseQuery(), null) }
        runCurrent()
        reader.calls.receive().answer.complete(LibraryIndexResult.Success(index(binding, changed, LibraryBrowseQuery())))
        runCurrent()
        assertTrue(currentRead.await())
        reader.currentBinding = binding.index.copy(route = binding.index.route.copy(grantKey = "replacement"))
        assertNull(owner.current(binding, changed).base)
        assertFalse(owner.retryRequested(binding, changed))
        assertEquals(2, reader.reads)
        owner.close()
    }

    @Test fun preparingRequiresExplicitRetryAndIncompleteReplyNeverPublishesMatches() = runTest {
        val (binding, base) = fixture()
        val reader = Reader(binding.index)
        val owner = CollectionViewQueryOwner(reader, StandardTestDispatcher(testScheduler))
        owner.bind(binding, base)
        val query = LibraryBrowseQuery(search = "same title")
        val first = async { owner.apply(binding, base, query, BrowseMediaType.Movie) }
        runCurrent()
        reader.calls.receive().answer.complete(LibraryIndexResult.Preparing(1))
        runCurrent()
        assertFalse(first.await())
        owner.bind(binding, base)
        assertEquals(1, reader.reads)
        assertNull(owner.current(binding, base).projection)
        val retry = async { owner.retryRequested(binding, base) }
        runCurrent()
        val retried = reader.calls.receive()
        assertEquals(query, retried.query)
        assertEquals(BrowseMediaType.Movie, retried.mediaType)
        retried.answer.complete(LibraryIndexResult.Success(index(binding, base, query).copy(mediaType = BrowseMediaType.Movie, complete = false)))
        runCurrent()
        assertFalse(retry.await())
        assertNull(owner.current(binding, base).projection)
        assertEquals(2, reader.reads)
        owner.close()
    }

    private class Reader(var currentBinding: LibraryIndexBinding) : CollectionViewQueryReader {
        data class Call(val query: LibraryBrowseQuery, val mediaType: BrowseMediaType?,
                        val answer: CompletableDeferred<LibraryIndexResult<CollectionViewQueryIndex>> = CompletableDeferred())
        val calls = Channel<Call>(Channel.UNLIMITED)
        var reads = 0
        override fun isCurrent(binding: LibraryIndexBinding) = binding == currentBinding
        override fun admitted(index: CollectionViewQueryIndex) = isCurrent(index.binding)
        override suspend fun read(binding: LibraryIndexBinding, query: LibraryBrowseQuery, mediaType: BrowseMediaType?): LibraryIndexResult<CollectionViewQueryIndex> {
            reads++
            val call = Call(query, mediaType)
            calls.send(call)
            return call.answer.await()
        }
    }
    private fun index(binding: CollectionAuthoringBinding, base: CollectionEditableSnapshot, query: LibraryBrowseQuery) =
        CollectionViewQueryIndex(binding.index, query, null,
            LibraryIndexStamp(binding.scope.account, binding.scope.server, binding.index.policy, binding.index.corpus, 8, 9),
            listOf(LibraryCatalogEntry(base.items.first().media_id!!, uuid(3))), null, true, 9)

    private fun fixture(): Pair<CollectionAuthoringBinding, CollectionEditableSnapshot> {
        val index = LibraryIndexBinding(RouteRestoreBinding(RouteRestoreIdentity("http://localhost:7777", uuid(1), "login", uuid(2)),
            "session", "grant", 3, setOf(uuid(3))), 4, 5)
        val binding = CollectionAuthoringBinding(CollectionAuthority(index.origin, uuid(1), "session", "grant", 3), index)
        val items = listOf(CollectionEditableItem(hash("first"), 0, CollectionMediaId("movie", uuid(10)), "First", "available"),
            CollectionEditableItem(hash("restricted"), 1, null, null, "restricted"),
            CollectionEditableItem(hash("season"), 2, CollectionMediaId("season", uuid(12)), "Season", "available"))
        val state = CollectionAuthoringDefinitionState(1, uuid(20), 7, "Keeps", definition = buildJsonObject { put("kind", "manual") }, authority = binding.observationAuthority)
        val observation = CollectionEditObservation(7, state.authority, ordered_membership_hash = collectionCanonicalHash(JsonArray(items.map {
            JsonArray(listOf(JsonPrimitive(it.item_key), JsonPrimitive(it.position))) })), member_count = items.size)
        val base = CollectionEditableSnapshot(1, state, observation, items, true); base.validate(binding)
        return binding to base
    }
    private fun hash(text: String) = collectionCanonicalHash(JsonPrimitive(text))
    private fun uuid(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
}
