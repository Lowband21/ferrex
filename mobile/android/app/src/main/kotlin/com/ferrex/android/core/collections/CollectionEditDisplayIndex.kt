package com.ferrex.android.core.collections

/** Opaque edit/order identity stays separate from the legacy display/action media identity. */
internal class CollectionEditDisplayIndex internal constructor(val members: Map<String, CollectionMember>, private val sourceItems: Map<String, CollectionEditableItem> = emptyMap()) {
    fun memberFor(item: CollectionEditableItem): CollectionMember? = members[item.item_key]?.takeIf { sourceItems[item.item_key] == item }
    /** Input already belongs to the projected viewport and its overscan; never expand in Saved order. */
    fun membersFor(items: List<CollectionEditableItem>): List<CollectionMember> = items.mapNotNull(::memberFor).distinctBy { it.mediaId }
    fun legacyKeysFor(opaqueKeys: List<String>): List<String> = opaqueKeys.mapNotNull { members[it]?.itemKey }.distinct()
}

internal fun collectionEditDisplayIndex(authoring: CollectionAuthoringState, legacy: CollectionSaveState): CollectionEditDisplayIndex {
    val empty = CollectionEditDisplayIndex(emptyMap())
    val binding = authoring.binding ?: return empty
    val draft = authoring.draft as? CollectionAuthoringDraft.Members ?: return empty
    val base = draft.plan.snapshot
    val inspection = legacy.inspection ?: return empty
    val snapshot = inspection.snapshot ?: return empty
    // Both reads must still refer to this scope, collection and definition revision. Authoring's
    // complete observation was validated by its actor; a different/refreshing legacy read is inert.
    if (legacy.authority != binding.authority || authoring.definition != base.state || !base.complete ||
        base.state.authority != binding.observationAuthority || base.observation.authority != binding.observationAuthority ||
        base.observation.definition_revision != base.state.definition_revision || inspection.loading || inspection.error != null ||
        inspection.collectionId != base.state.collection_id || snapshot.collectionId != base.state.collection_id ||
        snapshot.revision != base.state.definition_revision) return empty
    // The legacy transport requires canonical media keys. Never choose an ambiguous alias.
    if (snapshot.members.any { it.itemKey != it.mediaId.itemKey } ||
        snapshot.members.map { it.mediaId }.distinct().size != snapshot.members.size) return empty
    val byMedia = snapshot.members.filter { it.availability.status == "available" }.associateBy { it.mediaId }
    val retained = draft.plan.orderKeys.toSet()
    val mapped = base.items.mapNotNull { item ->
        if (item.item_key !in retained || item.item_key in draft.plan.removedKeys || item.availability != "available") return@mapNotNull null
        val media = item.media_id ?: return@mapNotNull null
        // Restricted/unresolved and locally staged rows cannot acquire executable legacy identity.
        byMedia[media]?.let { item.item_key to it }
    }.toMap()
    return CollectionEditDisplayIndex(mapped, base.items.associateBy { it.item_key })
}
