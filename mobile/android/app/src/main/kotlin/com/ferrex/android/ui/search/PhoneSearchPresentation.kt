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
)
