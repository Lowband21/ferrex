package com.ferrex.android.tv.ui.search

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import coil.ImageLoader
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*
import com.ferrex.android.tv.ui.TvSearchUiState
import com.ferrex.android.tv.ui.searchStableKey
import com.ferrex.android.ui.search.PhoneSearchPresentation
import com.ferrex.android.ui.search.PhoneSearchArtwork

/** Foundation calls this above child routes so Details never becomes a second request owner. */
internal typealias TvSearchPresentationProvider = @Composable (
    scope: ServerCacheScope,
    query: String,
    onQuery: (String) -> Unit,
    visible: Boolean,
    onOpen: (SearchDetailTarget) -> Unit,
) -> PhoneSearchPresentation

internal data class TvSearchActions(
    val queryChanged: (String) -> Unit,
    val submit: () -> Unit,
    val clear: () -> Unit,
    val discoverOrCancel: () -> Unit,
    val rerunDiscovery: () -> Unit,
    val loadMore: (String) -> Unit,
    val open: (SearchDetailTarget) -> Unit,
    val visibleRows: (List<String>) -> Unit = {},
    val selectTab: (PhoneSearchResultTab) -> Unit = {},
    val openRow: ((SearchResultRow.Resolved) -> Unit)? = null,
)

/** Pure leaf inputs. Shared request/artwork/viewport ownership stays outside this composition. */
internal data class TvSearchPresentation(
    val query: String,
    val uiState: TvSearchUiState,
    val rows: List<SearchResultRow>,
    val list: LazyListState,
    val scope: ServerCacheScope,
    val imageLoader: ImageLoader?,
    val resolutionFor: (ImageRequestKey) -> ImageResolution?,
    val actions: TvSearchActions,
    val enabled: Boolean,
    val discoveryRunning: Boolean,
    val identity: String,
    val generation: Long = 0,
    val rowKey: (SearchResultRow) -> String = { it.searchStableKey() },
    val typedTab: PhoneSearchResultTab? = null,
    val canDiscover: Boolean = false,
    val canSubmit: Boolean = true,
    val canLoadMore: Boolean = true,
    val appending: Boolean = false,
    val appendError: String? = null,
    val artwork: PhoneSearchArtwork? = null,
    val materialRow: (SearchResultRow) -> PhoneSearchRow? = { null },
)

/** Phone-named shared interface is reused, never cloned into a TV request controller. */
internal fun tvSearchPresentation(shared: PhoneSearchPresentation): TvSearchPresentation {
    val state = shared.state
    // Group/context fields distinguish owner-admitted occurrences even with the same media target.
    val keyed = state.rows.associateBy { it.row }
    val displayRows = state.rows.map { it.row }
    val outcome = when (val value = state.outcome) {
        is MediaSearchOutcome.Results -> value.copy(rows = displayRows,
            nextCursor = value.nextCursor.takeIf { state.canLoadMore })
        else -> value
    }
    val ui = when (state.phase) {
        PhoneSearchPhase.Idle -> TvSearchUiState.Idle
        PhoneSearchPhase.KeepTyping -> TvSearchUiState.KeepTyping
        PhoneSearchPhase.Unavailable -> TvSearchUiState.Unavailable
        PhoneSearchPhase.LoadingFirst -> TvSearchUiState.Loading(state.query.trim())
        PhoneSearchPhase.Ready -> outcome?.let { TvSearchUiState.Loaded(it) } ?: TvSearchUiState.Idle
    }
    return TvSearchPresentation(state.query, ui, displayRows, shared.listState, shared.artwork.scope,
        shared.artwork.imageLoader, shared.artwork.resolutionFor,
        TvSearchActions(
            queryChanged = shared.actions.onQueryChange, submit = shared.actions.onRetry,
            clear = shared.actions.onClear,
            discoverOrCancel = { if (state.canCancelDiscovery) shared.actions.onCancelDiscovery() else shared.actions.onDiscover() },
            rerunDiscovery = shared.actions.onRerunDiscovery,
            loadMore = { if (state.canLoadMore && it == state.nextCursor) shared.actions.onLoadMore() },
            open = { target -> state.rows.filter { (it.row as? SearchResultRow.Resolved)?.target == target }
                .singleOrNull()?.let { shared.actions.onOpenRow(it.key) } },
            visibleRows = shared.actions.onVisibleRows, selectTab = shared.actions.onResultTab,
            openRow = { row -> keyed[row]?.let { shared.actions.onOpenRow(it.key) } },
        ),
        enabled = state.phase != PhoneSearchPhase.Unavailable,
        discoveryRunning = state.canCancelDiscovery, identity = state.identityKey, generation = state.generation,
        rowKey = { row -> keyed[row]?.key ?: row.searchStableKey() },
        typedTab = state.resultTab, canDiscover = state.canDiscover || state.canCancelDiscovery,
        canSubmit = state.canRetry, canLoadMore = state.canLoadMore,
        appending = state.appending, appendError = state.appendError?.message,
        artwork = shared.artwork, materialRow = { keyed[it] })
}
