package com.ferrex.android.core.collections

import com.ferrex.android.core.browse.*
import com.ferrex.android.navigation.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class CollectionViewQueryProjectionTest {
    @Test fun serverSortedFilteredViewKeepsOpaqueOccurrencesAndNeverReplacesSaveMembership() {
        val (binding, base) = fixture()
        val query = LibraryBrowseQuery(sort = BrowseSortField.Title)
        val entries = listOf(LibraryCatalogEntry(base.items[1].media_id!!, uuid(3)), LibraryCatalogEntry(base.items[0].media_id!!, uuid(3)))
        val index = CollectionViewQueryIndex(binding.index, query, null, stamp(binding), entries, null, true, 9)
        val viewed = projectCollectionViewQuery(binding, base, index, admitted = true) as CollectionViewProjection.Applied
        assertEquals(listOf(base.items[1].item_key, base.items[0].item_key, base.items[2].item_key), viewed.rows.map { it.source.item_key })
        assertEquals(listOf(base.items[3], base.items[4]), viewed.unresolvedOrUnrepresented)
        assertSame(base, viewed.base)
        val plan = CollectionEditPlan(base)
        val body = collectionAuthoringJson.parseToJsonElement(plan.command(CollectionAuthoringCapabilities(1, atomic_edit_v1 = true, max_batch_edits = 512)).body).jsonObject
        assertEquals(base.items.map { it.item_key }, body.getValue("order").jsonArray.map { it.jsonObject.getValue("item_key").jsonPrimitive.content })
        val filtered = projectCollectionViewQuery(binding, base, index.copy(items = entries.take(1)), admitted = true) as CollectionViewProjection.Applied
        assertEquals(listOf(base.items[1].item_key), filtered.rows.map { it.source.item_key })
        assertEquals(base.items.map { it.item_key }, plan.orderKeys)
        val storedOrder = projectCollectionViewQuery(binding, base, index, admitted = true, savedOrder = true) as CollectionViewProjection.Applied
        assertEquals(base.items.take(3).map { it.item_key }, storedOrder.rows.map { it.source.item_key })
    }

    @Test fun staleIncompleteForeignOrUnsupportedIndexCannotSupplyCollectionViewMatches() {
        val (binding, base) = fixture()
        val index = CollectionViewQueryIndex(binding.index, LibraryBrowseQuery(), BrowseMediaType.Movie, stamp(binding),
            listOf(LibraryCatalogEntry(base.items.first().media_id!!, uuid(3))), null, true, 9)
        val invalid = listOf(index.copy(complete = false), index.copy(stamp = index.stamp.copy(policy_revision = 99)),
            index.copy(items = index.items + index.items), index.copy(items = listOf(index.items.first().copy(library_id = uuid(99)))),
            index.copy(mediaType = BrowseMediaType.Episode, items = emptyList()))
        invalid.forEach { assertTrue(projectCollectionViewQuery(binding, base, it, admitted = true) is CollectionViewProjection.Unavailable) }
        assertTrue(projectCollectionViewQuery(binding, base, index, admitted = false) is CollectionViewProjection.Unavailable)
        assertTrue(projectCollectionViewQuery(binding, base.copy(observation = base.observation.copy(member_count = 1)), index, admitted = true) is CollectionViewProjection.Unavailable)
        assertTrue(projectCollectionViewQuery(binding, base.copy(observation = base.observation.copy(ordered_membership_hash = hash("wrong"))), index, admitted = true) is CollectionViewProjection.Unavailable)
    }

    private fun fixture(): Pair<CollectionAuthoringBinding, CollectionEditableSnapshot> {
        val index = LibraryIndexBinding(RouteRestoreBinding(RouteRestoreIdentity("http://localhost:7777", uuid(1), "login", uuid(2)),
            "session", "grant", 3, setOf(uuid(3))), 4, 5)
        val binding = CollectionAuthoringBinding(CollectionAuthority(index.origin, uuid(1), "session", "grant", 3), index)
        val first = CollectionMediaId("movie", uuid(10)); val second = CollectionMediaId("series", uuid(11))
        val items = listOf(CollectionEditableItem(hash("first"), 0, first, "First", "available"),
            CollectionEditableItem(hash("second"), 1, second, "Second", "available"),
            CollectionEditableItem(hash("alias"), 2, first, "First again", "available"),
            CollectionEditableItem(hash("restricted"), 3, null, null, "restricted"),
            CollectionEditableItem(hash("season"), 4, CollectionMediaId("season", uuid(12)), "Season", "available"))
        val state = CollectionAuthoringDefinitionState(1, uuid(20), 7, "Keeps", definition = buildJsonObject { put("kind", "manual") }, authority = binding.observationAuthority)
        val observation = CollectionEditObservation(7, state.authority, ordered_membership_hash = collectionCanonicalHash(JsonArray(items.map {
            JsonArray(listOf(JsonPrimitive(it.item_key), JsonPrimitive(it.position))) })), member_count = items.size)
        val base = CollectionEditableSnapshot(1, state, observation, items, true); base.validate(binding)
        return binding to base
    }
    private fun stamp(binding: CollectionAuthoringBinding) = LibraryIndexStamp(binding.scope.account, binding.scope.server, binding.index.policy, binding.index.corpus, 8, 9)
    private fun hash(text: String) = collectionCanonicalHash(JsonPrimitive(text))
    private fun uuid(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
}
