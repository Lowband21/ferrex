package com.ferrex.android.tv.ui

import com.ferrex.android.core.auth.AuthConnectionHealth
import com.ferrex.android.core.browse.AuthenticatedDetailBackDestination
import com.ferrex.android.core.browse.AuthenticatedHomeBackPolicy
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.browse.MovieFilterMode
import com.ferrex.android.core.browse.MovieSortMode

internal fun TvReturnTarget.toChild(connectionHealth: AuthConnectionHealth): TvHomeChild? = if (this is TvReturnTarget.Detail) parent else if (this == TvReturnTarget.Channels) TvHomeChild.Channels else if (this == TvReturnTarget.Collections) TvHomeChild.Collections else when (
    AuthenticatedHomeBackPolicy.detailBackDestination(connectionHealth, toDetailBackDestination())
) {
    AuthenticatedDetailBackDestination.Home -> null
    AuthenticatedDetailBackDestination.Search -> TvHomeChild.Search
    AuthenticatedDetailBackDestination.MovieGrid -> TvHomeChild.Grid(HomeLibraryTab.Movies)
    AuthenticatedDetailBackDestination.SeriesGrid -> TvHomeChild.Grid(HomeLibraryTab.Series)
}

internal fun TvReturnTarget.toDetailBackDestination(): AuthenticatedDetailBackDestination = when (this) {
    is TvReturnTarget.Detail -> parent.returnTo.toDetailBackDestination()
    TvReturnTarget.Home -> AuthenticatedDetailBackDestination.Home
    TvReturnTarget.Search -> AuthenticatedDetailBackDestination.Search
    TvReturnTarget.Collections -> AuthenticatedDetailBackDestination.Home
    TvReturnTarget.Channels -> AuthenticatedDetailBackDestination.Home
    is TvReturnTarget.Grid -> when (tab) {
        HomeLibraryTab.Movies -> AuthenticatedDetailBackDestination.MovieGrid
        HomeLibraryTab.Series -> AuthenticatedDetailBackDestination.SeriesGrid
    }
}

internal sealed interface TvHomeChild {
    data object Channels : TvHomeChild
    data object Collections : TvHomeChild
    data object Account : TvHomeChild
    data object Search : TvHomeChild
    data class Grid(val tab: HomeLibraryTab) : TvHomeChild
    data class Detail(val route: MediaRouteArgs, val returnTo: TvReturnTarget, val focusScope: String = java.util.UUID.randomUUID().toString()) : TvHomeChild
}

internal sealed interface TvReturnTarget {
    data class Detail(val parent: TvHomeChild.Detail) : TvReturnTarget
    data object Channels : TvReturnTarget
    data object Collections : TvReturnTarget
    data object Home : TvReturnTarget
    data object Search : TvReturnTarget
    data class Grid(val tab: HomeLibraryTab) : TvReturnTarget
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

/** Playback stores the origin surface while the live detail chain retains each exact visit. */
internal tailrec fun TvReturnTarget.rootTarget(): TvReturnTarget = when (this) {
    is TvReturnTarget.Detail -> parent.returnTo.rootTarget()
    else -> this
}
