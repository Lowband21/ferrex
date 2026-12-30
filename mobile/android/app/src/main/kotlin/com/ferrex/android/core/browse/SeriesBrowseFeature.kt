package com.ferrex.android.core.browse

import com.ferrex.android.core.collections.*
import com.ferrex.android.core.image.BackdropImageSize
import com.ferrex.android.core.library.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

internal data class SeriesBrowseState(
    val order: ResolvedLibrarySeriesIndex? = null,
    val loading: Boolean = false,
    val message: String? = null,
)

/** Scalar index plus bounded presentation demand; never synchronizes full season/episode archives. */
internal class SeriesBrowseFeature(transport: LibraryIndexTransport, resolver: CollectionOccurrenceResolver) {
    private val index = LibraryIndexController(transport)
    private val mutable = MutableStateFlow(SeriesBrowseState())
    val state = mutable.asStateFlow()
    val summaries = MediaCardSummaryController(resolver) { captured ->
        mutable.value.order?.let { admitted(it) && cardBinding(it) == captured } == true
    }
    fun admitted(order: ResolvedLibrarySeriesIndex) = index.admitted(order)
    fun close() { index.close(); summaries.close(); mutable.value = SeriesBrowseState() }
    fun invalidate() { index.invalidate(); mutable.value = SeriesBrowseState() }
    suspend fun load(binding: LibraryIndexBinding, library: LibraryInfo, sort: SeriesSortMode, filter: SeriesFilterMode) {
        mutable.value = SeriesBrowseState(loading = true)
        val result = index.load(binding, library, sort, filter, null) ?: return
        mutable.value = when (result) {
            is LibraryIndexResult.Success -> SeriesBrowseState(order = result.value)
            is LibraryIndexResult.Unsupported -> SeriesBrowseState(message = result.message)
            is LibraryIndexResult.Failure -> SeriesBrowseState(message = result.message)
            is LibraryIndexResult.Preparing -> SeriesBrowseState(message = "Ferrex is preparing series. Retry the selected library.")
            is LibraryIndexResult.Incomplete -> SeriesBrowseState(message = "Series index is incomplete. Retry the selected library.")
        }
    }
    suspend fun loadVisible(order: ResolvedLibrarySeriesIndex, visibleKeys: List<String>) {
        if (!admitted(order)) return
        val viewport = BrowseViewportIndex(order.items) { seriesEntryKey(it) }
        val demand = viewport.window(visibleKeys).sortedBy { if (seriesEntryKey(it) in visibleKeys) 0 else 1 }.map { it.media_id }
        summaries.load(cardBinding(order), demand)
    }
    fun currentSummaries(order: ResolvedLibrarySeriesIndex): MediaCardState = summaries.state.value
        .takeIf { admitted(order) && it.binding == cardBinding(order) } ?: MediaCardState()

    private fun cardBinding(order: ResolvedLibrarySeriesIndex) = MediaCardBinding(
        CollectionAuthority(order.binding.origin, order.binding.route.identity.accountId, order.binding.route.sessionKey,
            order.binding.route.grantKey, order.binding.route.epoch), "library:${order.library.id}", order.stamp.catalog_sequence)
}

internal fun seriesEntryKey(entry: LibraryCatalogEntry) = "series:${entry.library_id}:${entry.media_id.id}"

internal fun seriesIndexCards(order: ResolvedLibrarySeriesIndex, summaries: Map<CollectionMediaId, CollectionCardSummary>,
    cached: CachedSeriesLibrary?, backdropSize: BackdropImageSize?): List<LibraryMediaCard> =
    seriesIndexCards(order.library, order.items, summaries, cached, backdropSize)

internal fun seriesIndexCards(library: LibraryInfo, items: List<LibraryCatalogEntry>, summaries: Map<CollectionMediaId, CollectionCardSummary>,
    cached: CachedSeriesLibrary?, backdropSize: BackdropImageSize?): List<LibraryMediaCard> = items.map { entry ->
    seriesIndexCard(library, entry, summaries, cached, backdropSize)
}

/**
 * One position's card, shared by [seriesIndexCards] and [LibraryIndexCardOverlay]. It reads [summaries] only through
 * summaries[entry.media_id] (value and presence), so a per-identity summary diff covers every input change.
 */
internal fun seriesIndexCard(library: LibraryInfo, entry: LibraryCatalogEntry, summaries: Map<CollectionMediaId, CollectionCardSummary>,
    cached: CachedSeriesLibrary?, backdropSize: BackdropImageSize?): LibraryMediaCard {
    val summary = summaries[entry.media_id]?.takeIf { it.library_id == entry.library_id }
    val card = summary?.card(backdropSize)
        ?: cached?.takeIf { it.library.id == entry.library_id }?.accessor?.seriesById(entry.media_id.id)
            ?.takeIf { it.libraryId.toUuidString() == entry.library_id }?.let { LibraryBrowseModels.seriesCard(library, it, backdropSize) }
    return card?.copy(stableKey = seriesEntryKey(entry), libraryName = library.name, cardSort = entry.cardSort)
        ?: LibraryMediaCard(seriesEntryKey(entry), if (entry.media_id in summaries) "Series unavailable" else "Loading series…", "Series", library.name,
            MediaRouteArgs(BrowseMediaType.Series, entry.media_id.id, entry.library_id, BrowseSourceSurface.LibraryGrid), null, null, null)
}
