package com.ferrex.android.tv.ui

import androidx.compose.runtime.Composable
import coil.ImageLoader
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.MediaSearchOutcome
import com.ferrex.android.core.search.SearchDetailTarget
import com.ferrex.android.core.search.SearchMediaType
import com.ferrex.android.core.search.SearchResultRow
import com.ferrex.android.core.tvfocus.TvSearchFocusPolicy
import com.ferrex.android.tv.ui.foundation.TvActionPanelAction
import com.ferrex.android.tv.ui.foundation.TvActionRole
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.ui.components.FerrexAsyncImage
import com.ferrex.android.ui.theme.FerrexDesignTokens

@Composable
internal fun TvSearchCacheMissRow(
    row: SearchResultRow.CacheMiss,
    focusRestorer: TvFocusRestorer,
    autoFocus: Boolean,
    onRetry: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    val rowKey = row.searchStableKey()
    val surfaceKey = TvSearchFocusPolicy.cacheMissSurface(rowKey)
    TvCompactActionPanel(
        title = row.title,
        supportingText = row.message,
        actions = listOf(
            TvActionPanelAction(TvSearchFocusPolicy.cacheMissRetryAction(rowKey), "Retry search", TvActionRole.Retry, enabled = row.retryable, onSelect = onRetry),
            TvActionPanelAction(TvSearchFocusPolicy.cacheMissDiagnosticsAction(rowKey), "Diagnostics", TvActionRole.SettingsExit, onSelect = onOpenDiagnostics),
        ),
        focusRestorer = focusRestorer,
        surfaceKey = surfaceKey,
        autoFocus = autoFocus,
        buttonMaxWidth = FerrexDesignTokens.Tv.PlayerActionMaxWidth,
    )
}

@Composable
internal fun SearchResultImage(
    row: SearchResultRow.Resolved,
    resolution: ImageResolution?,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
) {
    val imageKey = row.imageKey
    if (imageLoader == null || imageKey == null) {
        PosterPlaceholder(if (imageKey == null) "No image" else "Images unavailable")
        return
    }
    FerrexAsyncImage(
        resolution = resolution,
        imageLoader = imageLoader,
        contentDescription = row.title,
        category = imageKey.category,
        fallback = if (resolution is ImageResolution.Pending || resolution is ImageResolution.Failed) {
            runtimeFallback(scope.canonicalServerUrl, imageKey, row.publicFallbackPath)
        } else {
            null
        },
    )
}

internal fun SearchDetailTarget.toMediaRouteArgs(): MediaRouteArgs? {
    val browseType = when (mediaType) {
        SearchMediaType.Movie -> BrowseMediaType.Movie
        SearchMediaType.Series -> BrowseMediaType.Series
        SearchMediaType.Episode -> BrowseMediaType.Episode
        SearchMediaType.Season -> BrowseMediaType.Season
    }
    return MediaRouteArgs(
        mediaType = browseType,
        mediaId = mediaId,
        libraryId = libraryId,
        sourceSurface = BrowseSourceSurface.Search,
        selectedSeasonId = selectedSeasonId,
    )
}

internal fun SearchResultRow.searchStableKey(): String = when (this) {
    is SearchResultRow.Resolved -> TvSearchFocusPolicy.resolvedRowKey(sourceId.type.routeSegment, sourceId.id, libraryId)
    is SearchResultRow.CacheMiss -> TvSearchFocusPolicy.cacheMissRowKey(sourceId.type.routeSegment, sourceId.id)
}

internal sealed interface TvSearchUiState {
    data object Idle : TvSearchUiState
    data object KeepTyping : TvSearchUiState
    data object Unavailable : TvSearchUiState
    data class Loading(val query: String) : TvSearchUiState
    data class Loaded(val outcome: MediaSearchOutcome) : TvSearchUiState
}
