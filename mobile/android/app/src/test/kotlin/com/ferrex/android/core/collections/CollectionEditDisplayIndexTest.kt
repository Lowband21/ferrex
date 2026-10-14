package com.ferrex.android.core.collections

import com.ferrex.android.core.browse.LibraryIndexBinding
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class CollectionEditDisplayIndexTest {
    @Test fun emptySparseAndReorderedProjectedDemandNeverExpandsThroughSavedOrder() {
        val (initial, originalLegacy) = fixture()
        val draft = initial.draft as CollectionAuthoringDraft.Members
        val source = draft.plan.snapshot
        val items = (0 until 60).map { position ->
            val media = CollectionMediaId("movie", uuid(100 + position))
            CollectionEditableItem(opaque(media.itemKey), position, media, "Movie $position", "available")
        }
        val base = source.copy(items = items, observation = observation(source.state, items))
        base.validate(requireNotNull(initial.binding))
        val state = initial.copy(draft = draft.copy(plan = CollectionEditPlan(base)))
        val inspection = requireNotNull(originalLegacy.inspection)
        val legacy = originalLegacy.copy(inspection = inspection.copy(snapshot = requireNotNull(inspection.snapshot).copy(
            members = items.map { CollectionMember(it.media_id!!.itemKey, it.media_id, requireNotNull(it.title), position = it.position) })))
        val display = collectionEditDisplayIndex(state, legacy)
        assertEquals(60, display.members.size)
        val emptyView = com.ferrex.android.core.browse.BrowseViewportIndex(emptyList<CollectionEditableItem>()) { it.item_key }
        assertTrue(display.membersFor(emptyView.window(emptyList())).isEmpty())
        // The query's order is sparse and different from the complete Saved-order membership.
        val projected = listOf(items[58], items[3], items[41])
        val view = com.ferrex.android.core.browse.BrowseViewportIndex(projected) { it.item_key }
        val bounded = view.window(listOf(items[3].item_key), overscan = 1)
        val members = display.membersFor(bounded)
        assertEquals(projected.map { it.media_id }, members.map { it.mediaId })
        assertEquals(3, members.size)
        assertTrue(display.membersFor(listOf(items[3].copy(media_id = items[4].media_id))).isEmpty())
        assertEquals(listOf(members[1]), display.membersFor(listOf(items[3], items[3])))
    }

    @Test fun actualServerOpaqueEditKeyMapsToCanonicalMediaForDisplayActionAndDemand() {
        val (authoring, legacy) = fixture()
        val item = (authoring.draft as CollectionAuthoringDraft.Members).plan.snapshot.items.first()
        val member = legacy.inspection!!.snapshot!!.members.first()
        assertTrue(item.item_key.startsWith("v1:"))
        assertNotEquals(member.itemKey, item.item_key)
        val mapping = collectionEditDisplayIndex(authoring, legacy)
        assertEquals(member, mapping.memberFor(item))
        assertNull(mapping.memberFor(item.copy(media_id = CollectionMediaId("movie", uuid(11)))))
        assertEquals(listOf(member.itemKey), mapping.legacyKeysFor(listOf(item.item_key)))
        val plan = (authoring.draft as CollectionAuthoringDraft.Members).plan
        val body = collectionAuthoringJson.parseToJsonElement(plan.command(CollectionAuthoringCapabilities(1, atomic_edit_v1 = true, max_batch_edits = 512)).body).jsonObject
        assertEquals(item.item_key, body.getValue("order").jsonArray.single().jsonObject.getValue("item_key").jsonPrimitive.content)
    }

    @Test fun restrictedRemovedStagedAndChangedScopeOrRevisionNeverAcquireActionIdentity() {
        val (initial, legacy) = fixture()
        val draft = initial.draft as CollectionAuthoringDraft.Members
        val inspection = requireNotNull(legacy.inspection)
        val snapshot = requireNotNull(inspection.snapshot)
        val media = snapshot.members.single().mediaId
        val restricted = CollectionEditableItem(hash("restricted"), 1, null, null, "restricted")
        val unresolved = CollectionEditableItem(hash("unresolved"), 2, media, "Unavailable", "unavailable")
        val items = draft.plan.snapshot.items + restricted + unresolved
        val base = draft.plan.snapshot.copy(items = items, observation = observation(draft.plan.snapshot.state, items))
        val state = initial.copy(draft = draft.copy(plan = CollectionEditPlan(base)))
        val mapping = collectionEditDisplayIndex(state, legacy)
        assertEquals(setOf(items.first().item_key), mapping.members.keys)
        val removed = state.copy(draft = draft.copy(plan = CollectionEditPlan(base, removedKeys = setOf(items.first().item_key),
            additions = listOf(CollectionStagedAddition("local-add", media)), orderKeys = listOf(restricted.item_key, unresolved.item_key, "local-add"))))
        assertTrue(collectionEditDisplayIndex(removed, legacy).members.isEmpty())
        assertTrue(collectionEditDisplayIndex(state, legacy.copy(authority = legacy.authority!!.copy(contentAccessEpoch = 99))).members.isEmpty())
        assertTrue(collectionEditDisplayIndex(state, legacy.copy(inspection = inspection.copy(snapshot = snapshot.copy(revision = 8)))).members.isEmpty())
        assertTrue(collectionEditDisplayIndex(state, legacy.copy(inspection = inspection.copy(loading = true))).members.isEmpty())
    }

    @Test fun distinctOpaqueOccurrencesShareOneVerifiedMediaRecordWithoutDuplicatingDemand() {
        val (state, legacy) = fixture()
        val draft = state.draft as CollectionAuthoringDraft.Members
        val first = draft.plan.snapshot.items.first()
        val second = first.copy(item_key = opaque(first.media_id!!.itemKey + ":occurrence-2"), position = 1)
        val items = listOf(first, second)
        val base = draft.plan.snapshot.copy(items = items, observation = observation(draft.plan.snapshot.state, items))
        val mapping = collectionEditDisplayIndex(state.copy(draft = draft.copy(plan = CollectionEditPlan(base))), legacy)
        assertEquals(2, mapping.members.size)
        assertEquals(1, mapping.legacyKeysFor(items.map { it.item_key }).size)
        val inspection = requireNotNull(legacy.inspection)
        val snapshot = requireNotNull(inspection.snapshot)
        val duplicateLegacy = legacy.copy(inspection = inspection.copy(snapshot = snapshot.copy(members = snapshot.members + snapshot.members)))
        assertTrue(collectionEditDisplayIndex(state, duplicateLegacy).members.isEmpty())
    }

    private fun fixture(): Pair<CollectionAuthoringState, CollectionSaveState> {
        val index = LibraryIndexBinding(RouteRestoreBinding(RouteRestoreIdentity("http://localhost:7777", uuid(1), "login", uuid(2)),
            "session", "grant", 3, setOf(uuid(3))), 4, 5)
        val binding = CollectionAuthoringBinding(CollectionAuthority(index.origin, uuid(1), "session", "grant", 3), index)
        val media = CollectionMediaId("movie", uuid(10))
        val item = CollectionEditableItem(opaque(media.itemKey), 0, media, "Movie", "available")
        val definition = CollectionAuthoringDefinitionState(1, uuid(20), 7, "Discovery keeps", definition = buildJsonObject { put("kind", "manual") }, authority = binding.observationAuthority)
        val base = CollectionEditableSnapshot(1, definition, observation(definition, listOf(item)), listOf(item), true)
        base.validate(binding)
        val member = CollectionMember(media.itemKey, media, "Movie", position = 0)
        val legacy = CollectionSaveState(binding.authority, inspection = CollectionInspection("visit", uuid(20), "Discovery keeps", CollectionCaller(null, "Collections"),
            loading = false, snapshot = CollectionSnapshot(uuid(20), listOf(member), 7)))
        return CollectionAuthoringState(binding = binding, definition = definition, draft = CollectionAuthoringDraft.Members("draft", CollectionEditPlan(base))) to legacy
    }
    private fun observation(state: CollectionAuthoringDefinitionState, items: List<CollectionEditableItem>) = CollectionEditObservation(
        state.definition_revision, state.authority, ordered_membership_hash = collectionCanonicalHash(JsonArray(items.map {
            JsonArray(listOf(JsonPrimitive(it.item_key), JsonPrimitive(it.position))) })), member_count = items.size)
    private fun opaque(key: String) = collectionCanonicalHash(JsonArray(listOf(JsonPrimitive("collection-edit-key-v1"), JsonPrimitive(uuid(20)), JsonPrimitive(key))))
    private fun hash(value: String) = collectionCanonicalHash(JsonPrimitive(value))
    private fun uuid(n: Int) = "00000000-0000-4000-8000-${n.toString().padStart(12, '0')}"
}
