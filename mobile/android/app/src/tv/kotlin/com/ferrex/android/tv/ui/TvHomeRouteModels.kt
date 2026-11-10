package com.ferrex.android.tv.ui

import com.ferrex.android.core.browse.MediaRouteArgs

/**
 * What TvHomeScreen shows for the navigation controller's top frame (D17): Home is the Home root
 * (no child); Channels, Collections, Account, Search and the library Grid are their destinations'
 * roots, and a collection's members show under Collections; a Detail is a detail frame, named by
 * its FrameId. The frames below, their visits and the Back target are Rust's.
 */
internal sealed interface TvHomeChild {
    data object Channels : TvHomeChild
    data object Collections : TvHomeChild
    data object Account : TvHomeChild
    data object Search : TvHomeChild
    /** The Libraries root, showing the host's selected tab (browse state, Phase 2). */
    data object Grid : TvHomeChild
    data class Detail(val route: MediaRouteArgs, val frame: ULong) : TvHomeChild
}

internal sealed interface MovieIndexUiState {
    data object Idle : MovieIndexUiState
    data object Loading : MovieIndexUiState
    data class Applied(val order: com.ferrex.android.core.browse.ResolvedLibraryMovieOrder) : MovieIndexUiState {
        val filterMode get() = order.filter
        val sortMode get() = order.sort
    }
    data class Unsupported(val message: String) : MovieIndexUiState
    data class Error(val message: String) : MovieIndexUiState
    data class Unavailable(val message: String) : MovieIndexUiState
}

internal const val GRID_IMAGE_PREFETCH_LIMIT = 96
internal const val GRID_IMAGE_OVERSCAN_ITEMS = 32
