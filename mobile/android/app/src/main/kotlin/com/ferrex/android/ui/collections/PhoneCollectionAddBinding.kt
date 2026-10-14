package com.ferrex.android.ui.collections

import androidx.compose.runtime.*
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.search.SearchResultRow

/** Source identity is independent of the Details/playback target (a Season opens its parent Series). */
internal fun collectionAddTargetFromSearch(
    binding: CollectionAuthoringBinding,
    row: SearchResultRow.Resolved,
    sourceCurrent: (SearchResultRow.Resolved) -> Boolean,
): CollectionAuthoringAddTarget? {
    if (!sourceCurrent(row) || row.libraryId !in binding.index.route.permittedLibraries ||
        runCatching { authoringUuid(row.sourceId.id) }.isFailure) return null
    return CollectionAuthoringAddTarget(binding, row.libraryId, CollectionMediaId(row.sourceId.type.routeSegment, row.sourceId.id))
}

internal fun collectionAddTargetFromLibraryIndex(
    binding: CollectionAuthoringBinding,
    order: ResolvedLibraryQueryIndex,
    entry: LibraryCatalogEntry,
    admitted: (ResolvedLibraryQueryIndex) -> Boolean,
): CollectionAuthoringAddTarget? {
    if (!admitted(order) || runCatching { CollectionBrowseCapture(binding, order) }.isFailure || entry !in order.items ||
        runCatching { authoringUuid(entry.media_id.id) }.isFailure) return null
    return CollectionAuthoringAddTarget(binding, entry.library_id, entry.media_id)
}

internal data class PhoneCollectionAddBinding(val canAdd: Boolean, val onAdd: (CollectionAuthoringAddTarget) -> Unit)

/** Stages into the complete current plan; final Save remains the only membership write owner. */
@Composable
internal fun rememberPhoneCollectionAddBinding(
    controller: CollectionAuthoringController?,
    binding: CollectionAuthoringBinding?,
    origin: CollectionEditableSnapshot,
    visitCurrent: () -> Boolean,
    targetCurrent: (CollectionAuthoringAddTarget) -> Boolean,
): PhoneCollectionAddBinding {
    val empty = remember { mutableStateOf(CollectionAuthoringState()) }
    val observed by controller?.state?.collectAsState() ?: empty
    fun current(): CollectionAuthoringDraft.Members? {
        if (binding == null || !visitCurrent()) return null
        val live = controller?.state?.value ?: return null
        if (live.binding != binding || live.busy || live.pending != null || live.storageBlocked || live.draftNeedsReload ||
            live.capabilities?.let { it.schema_version == 1 && it.atomic_edit_v1 } != true) return null
        return (live.draft as? CollectionAuthoringDraft.Members)?.takeIf { it.plan.snapshot == origin }
    }
    val editable = observed.binding == binding && current() != null
    return PhoneCollectionAddBinding(editable) { target ->
        if (target.binding == binding && target.libraryId in target.binding.index.route.permittedLibraries &&
            target.mediaId.kind in setOf("movie", "series", "season", "episode") &&
            runCatching { authoringUuid(target.mediaId.id) }.isSuccess && targetCurrent(target))
            current()?.let { controller?.add(it.id, target) }
    }
}
