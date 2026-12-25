package com.ferrex.android.ui.search

import androidx.compose.foundation.lazy.LazyListState
import coil.ImageLoader
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.*

internal data class PhoneSearchActions(
    val onQueryChange: (String) -> Unit,
    val onResultTab: (PhoneSearchResultTab) -> Unit,
    val onHardFilters: (SearchMediaFilters) -> Unit,
    val onClear: () -> Unit,
    val onRetry: () -> Unit,
    val onLoadMore: () -> Unit,
    val onDiscover: () -> Unit,
    val onCancelDiscovery: () -> Unit,
    val onRerunDiscovery: () -> Unit,
    val onOpenRow: (String) -> Unit,
    val onVisibleRows: (List<String>) -> Unit,
    val onSelectDiscovery: (String) -> Unit = {},
    val onKeepDiscovery: (String) -> Unit = {},
    val onExcludeDiscovery: (String) -> Unit = {},
    val onReconsiderDiscovery: (SearchMediaId) -> Unit = {},
    val onRefineDiscovery: (String?) -> Unit = {},
    val onRefineQuality: (String, String) -> Unit = { _, _ -> },
    val onRefinementText: (String) -> Unit = {},
    val onRefinementScope: (DiscoveryDraftScope) -> Unit = {},
    val onReviewRefinement: () -> Unit = {},
    val onCancelRefinement: () -> Unit = {},
    val onContinueRefinement: () -> Unit = {},
    val onContinueEvaluation: () -> Unit = {},
    val onReviewSave: () -> Unit = {},
    val onSaveTitle: (String) -> Unit = {},
    val onSavePin: (SearchMediaId) -> Unit = {},
    val onCancelSave: () -> Unit = {},
    val onSaveProposal: () -> Unit = {},
    val onCheckDiscovery: () -> Unit = {},
    val onSetAsideDraft: () -> Unit = {},
    val onReopenDraft: (String) -> Unit = {},
    val onRetryOriginalDiscovery: () -> Unit = {},
    val onViewSavedCollection: () -> Unit = {},
    val onCheckProposalSave: () -> Unit = {},
    val onRetryProposalSave: () -> Unit = {},
    val onDiscoveryHistory: (String) -> Unit = {},
    val onResumeDiscovery: () -> Unit = {},
    val onReviewCompletedSave: () -> Unit = {},
    val onOpenConsidered: () -> Unit = {},
    val onCloseConsidered: () -> Unit = {},
    val onNextConsidered: () -> Unit = {},
    val onPreviousConsidered: () -> Unit = {},
    val onSortConsidered: (DiscoveryConsideredSort) -> Unit = {},
    val onRetryConsidered: () -> Unit = {},
    val onToggleConsidered: (String) -> Unit = {},
    val onAddConsideredPage: () -> Unit = {},
    val onRetryAddedTitles: () -> Unit = {},
)

/** Projection of the existing collection actor; Search owns no creation writer or retry slot. */
internal data class PhoneDiscoveryCollectionSaveState(
    val canSubmit: Boolean = false,
    val busy: Boolean = false,
    val message: String? = null,
    val canViewCollection: Boolean = false,
    val canCheckPending: Boolean = false,
    val canRetryPending: Boolean = false,
    val completed: Boolean = false,
    val canReviewCompleted: Boolean = false,
)

internal data class PhoneSearchArtwork(
    val identityKey: String,
    val scope: ServerCacheScope,
    val imageLoader: ImageLoader?,
    val resolutionFor: (ImageRequestKey) -> ImageResolution?,
)

internal data class PhoneSearchPresentation(
    val state: PhoneSearchState,
    val actions: PhoneSearchActions,
    val listState: LazyListState,
    val artwork: PhoneSearchArtwork,
    val proposalSave: PhoneDiscoveryCollectionSaveState = PhoneDiscoveryCollectionSaveState(),
    val queryIdentity: Any? = artwork.scope.directoryName,
    val queryCurrent: () -> Boolean = { true },
    val opensDetail: Boolean = true,
    val online: Boolean = true,
)
