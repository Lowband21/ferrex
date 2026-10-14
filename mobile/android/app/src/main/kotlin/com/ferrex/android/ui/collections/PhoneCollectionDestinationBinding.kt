package com.ferrex.android.ui.collections

import com.ferrex.android.core.collections.*
import com.ferrex.android.core.home.*

/** Same actual collection reference for Home or either server-owned Channel programming mode. */
internal data class PhoneCollectionSourceReference(val id: String, val title: String, val revision: Long)
internal data class PhoneCollectionHomeIntent(
    val source: PhoneCollectionSourceReference,
    val expectedLayoutRevision: Long,
    val expectedCatalogRevision: String,
    /** Null for detach; attach always carries every current preference plus the explicit new row. */
    val rows: List<HomePreference>? = null,
)
internal data class PhoneCollectionDestinationBinding(
    val source: PhoneCollectionSourceReference?,
    val attachedToHome: Boolean,
    val canAttach: Boolean,
    val canDetach: Boolean,
    val canUseInChannel: Boolean,
    val onAttach: (HomePreference) -> Unit,
    val onDetach: () -> Unit,
    val onUseInChannel: () -> Unit,
)

/** Explicit intents only. No default preference flags, directory reads or chained follow-up write. */
internal fun phoneCollectionDestinationBinding(
    rendered: CollectionSaveState,
    selected: CollectionSummary,
    currentCollections: () -> CollectionSaveState?,
    currentHome: () -> HomeState?,
    visitCurrent: () -> Boolean,
    homeAuthorityCurrent: () -> Boolean,
    channelSourceAllowed: () -> Boolean,
    attach: (PhoneCollectionHomeIntent) -> Unit,
    detach: (PhoneCollectionHomeIntent) -> Unit,
    useInChannel: (PhoneCollectionSourceReference) -> Unit,
): PhoneCollectionDestinationBinding {
    fun source(): PhoneCollectionSourceReference? {
        if (!visitCurrent() || rendered.authority == null) return null
        val live = currentCollections() ?: return null
        if (live.authority != rendered.authority || live.directoryGeneration != rendered.directoryGeneration ||
            live.directoryLoading || live.directoryError != null || live.destinations.none { it == selected } ||
            selected.version.revision < (live.observedRevisions[selected.identity.id] ?: -1L) ||
            runCatching { authoringUuid(selected.identity.id) }.isFailure) return null
        return PhoneCollectionSourceReference(selected.identity.id, selected.title, selected.version.revision)
    }
    fun home(): HomeResponse? {
        if (!homeAuthorityCurrent()) return null
        val state = currentHome() ?: return null
        if (state.status != HomeStatus.Ready || state.storageBlocked || state.recovery != null || state.draft != null) return null
        return state.home?.takeIf { it.row_sources?.version == 1L }
    }
    fun attached(value: HomeResponse, id: String) = value.rows.any {
        it.row_key == HomeCommand.collectionKey(id) && (it.source as? HomeSource.Collection)?.collection_id == id
    }
    fun canAttach(value: HomeResponse, id: String): Boolean {
        val support = value.row_sources ?: return false
        return !attached(value, id) && value.rows.size + 1 <= minOf(33, support.max_rows) &&
            value.rows.count { it.row_key.startsWith("collection_") } + 1 <= minOf(16, support.max_attached_collections)
    }
    val reference = source()
    val current = home()
    val onHome = reference != null && current?.let { attached(it, reference.id) } == true
    return PhoneCollectionDestinationBinding(reference, onHome,
        reference != null && current?.let { canAttach(it, reference.id) } == true, onHome,
        reference != null && channelSourceAllowed(),
        onAttach = { preference ->
            val selectedSource = source()
            val selectedHome = home()
            if (selectedSource != null && selectedHome != null && canAttach(selectedHome, selectedSource.id) &&
                preference.row_key == HomeCommand.collectionKey(selectedSource.id) && preference.position in 0..selectedHome.rows.size) {
                val rows = selectedHome.rows.sortedBy { it.position }.map { it.preference() }.toMutableList()
                rows.add(preference.position, preference)
                val ordered = rows.mapIndexed { position, row -> row.copy(position = position) }
                if (runCatching { homePreferences(ordered) }.isSuccess)
                    attach(PhoneCollectionHomeIntent(selectedSource, selectedHome.layout_revision, selectedHome.catalog_revision, ordered))
            }
        },
        onDetach = {
            val selectedSource = source()
            val selectedHome = home()
            if (selectedSource != null && selectedHome != null && attached(selectedHome, selectedSource.id))
                detach(PhoneCollectionHomeIntent(selectedSource, selectedHome.layout_revision, selectedHome.catalog_revision))
        },
        onUseInChannel = { source()?.takeIf { channelSourceAllowed() }?.let(useInChannel) },
    )
}
