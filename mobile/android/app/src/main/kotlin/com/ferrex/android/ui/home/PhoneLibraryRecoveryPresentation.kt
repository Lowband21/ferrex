package com.ferrex.android.ui.home

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.LibraryBrowseModels
import com.ferrex.android.core.browse.MovieFilterMode
import com.ferrex.android.core.browse.MovieSortMode
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.FerrexStatusTone
import com.ferrex.android.ui.components.PhoneMediaColors
import com.ferrex.android.ui.library.phoneLabel
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theaterplate.FerrexStageSurface
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceVariant
import com.ferrex.android.ui.theaterplate.tokens
import com.ferrex.android.ui.theme.FerrexDesignTokens

@Composable
internal fun LibraryStatusDialog(
    statusSummary: LibraryGridStatusSummary,
    freshness: LibraryFreshness,
    selectedLibraryName: String?,
    activeCardCount: Int,
    fullCachedCount: Int,
    selectedTab: HomeLibraryTab,
    onDismiss: () -> Unit,
    onRetry: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    val cacheStatus = LibraryBrowseModels.libraryStatusCopy(freshness)
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(statusSummary.title) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm)) {
                Text("Library: ${selectedLibraryName ?: "None selected"}")
                Text(if (selectedTab == HomeLibraryTab.Series) "Grid: $activeCardCount series from the current index or retained cache." else "Grid: $activeCardCount visible of $fullCachedCount cached movies.")
                Text("Cache: ${cacheStatus.title}")
                Text(statusSummary.detail)
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    onRetry()
                    onDismiss()
                },
            ) { Text("Retry sync") }
        },
        dismissButton = {
            Row(horizontalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm)) {
                TextButton(
                    onClick = {
                        onOpenDiagnostics()
                        onDismiss()
                    },
                ) { Text("Diagnostics") }
                TextButton(onClick = onDismiss) { Text("Close") }
            }
        },
    )
}

@Composable
internal fun LibraryRecoveryDialog(
    freshness: LibraryFreshness,
    selectedLibraryId: String?,
    onDismiss: () -> Unit,
    onRetry: () -> Unit,
    onClearSelected: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
    onRepairSeriesCache: (() -> Unit)? = null,
) {
    val status = LibraryBrowseModels.libraryStatusCopy(freshness)
    val actions = LibraryBrowseModels.recoveryActionVisibility(selectedLibraryId)
    fun runAndDismiss(action: () -> Unit) {
        action()
        onDismiss()
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Library recovery") },
        text = {
            Column(
                modifier = Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm),
            ) {
                Text(status.title)
                Text(status.detail)
                if (actions.retry) {
                    FerrexActionButton(
                        label = "Retry sync",
                        role = FerrexActionRole.Retry,
                        onClick = { runAndDismiss(onRetry) },
                        modifier = Modifier.fillMaxWidth(),
                        testTag = FerrexQaTags.Phone.libraryAction("retry"),
                    )
                }
                onRepairSeriesCache?.let { repair ->
                    FerrexActionButton(label = "Repair full series cache", role = FerrexActionRole.Cache,
                        onClick = { runAndDismiss(repair) }, modifier = Modifier.fillMaxWidth(),
                        testTag = FerrexQaTags.Phone.libraryAction("repair-series-cache"))
                }
                if (actions.clearSelectedCache) {
                    FerrexActionButton(
                        label = "Clear selected cache",
                        role = FerrexActionRole.Cache,
                        onClick = { runAndDismiss(onClearSelected) },
                        modifier = Modifier.fillMaxWidth(),
                        testTag = FerrexQaTags.Phone.libraryAction("clear-selected-cache"),
                    )
                }
                if (actions.changeServer) {
                    FerrexActionButton(
                        label = "Change server",
                        role = FerrexActionRole.Secondary,
                        onClick = { runAndDismiss(onChangeServer) },
                        modifier = Modifier.fillMaxWidth(),
                        testTag = FerrexQaTags.Phone.libraryAction("change-server"),
                    )
                }
                if (actions.resetConnection) {
                    FerrexActionButton(
                        label = "Reset connection",
                        role = FerrexActionRole.DestructiveReset,
                        onClick = { runAndDismiss(onResetConnection) },
                        modifier = Modifier.fillMaxWidth(),
                        testTag = FerrexQaTags.Phone.libraryAction("reset-connection"),
                    )
                }
                FerrexActionButton(
                    label = "Diagnostics / Export diagnostics",
                    role = FerrexActionRole.Secondary,
                    onClick = { runAndDismiss(onOpenDiagnostics) },
                    modifier = Modifier.fillMaxWidth(),
                    testTag = FerrexQaTags.Phone.libraryAction("diagnostics"),
                )
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss) { Text("Close") }
        },
    )
}

@Composable
internal fun LibraryEmptyStatePanel(
    selectedTab: HomeLibraryTab,
    selectedLibraryName: String?,
    freshness: LibraryFreshness,
    selectedLibraryId: String?,
    statusSummary: LibraryGridStatusSummary,
    density: FerrexStageDensityFamily,
    modifier: Modifier = Modifier,
    onRetry: () -> Unit,
    onClearSelected: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    Column(modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(vertical = 16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(selectedLibraryName?.let { "No cached ${selectedTab.label.lowercase()} for $it" } ?: "No ${selectedTab.label.lowercase()} library selected",
            style = MaterialTheme.typography.titleMedium, color = PhoneMediaColors.Primary)
        Text(LibraryBrowseModels.libraryStatusCopy(freshness).detail, style = MaterialTheme.typography.bodySmall, color = PhoneMediaColors.Secondary)
        TextButton(onClick = onRetry, modifier = Modifier.heightIn(min = 48.dp).testTag(FerrexQaTags.Phone.libraryAction("retry"))) {
            Text("Retry sync", color = PhoneMediaColors.Accent)
        }
    }
}

internal data class LibraryGridStatusSummary(
    val label: String,
    val title: String,
    val detail: String,
    val tone: FerrexStatusTone,
)

/** The bound phone path reports the admitted full query rather than legacy preset labels. */
internal fun libraryQueryStatusSummary(selectedTab: HomeLibraryTab, libraryName: String?, freshness: LibraryFreshness,
    query: com.ferrex.android.ui.library.PhoneBrowseQueryPresentation): LibraryGridStatusSummary {
    val order = query.currentOrder
    val cache = LibraryBrowseModels.libraryStatusCopy(freshness)
    val detail = when {
        query.state.loading -> "Updating the selected library query; requested controls are not applied yet."
        query.state.error != null -> query.state.error!!
        order == null -> "Browse results need a current library response. Retry the selected library."
        else -> "${order.counts.matched} of ${order.counts.total} match the applied query. " +
            "${order.query.sort.phoneLabel()}, ${order.query.direction.name.lowercase()}; ${query.activeFilterCount} filter groups."
    }
    return LibraryGridStatusSummary(
        label = if (order == null) if (query.state.loading) "Updating" else "Unavailable" else "${selectedTab.label} ${order.counts.matched}/${order.counts.total}",
        title = "${selectedTab.label} library status",
        detail = "${libraryName ?: "No library selected"} • $detail Cached archive: ${cache.detail}",
        tone = when {
            query.state.error != null || cache.isRecoverableError -> FerrexStatusTone.Error
            query.state.loading -> FerrexStatusTone.Retry
            order == null || cache.isStale -> FerrexStatusTone.StaleOffline
            else -> FerrexStatusTone.Secondary
        },
    )
}

internal fun libraryGridStatusSummary(
    selectedTab: HomeLibraryTab,
    activeLibraryName: String?,
    visibleCount: Int,
    fullCachedCount: Int,
    freshness: LibraryFreshness,
    movieIndexState: MovieIndexUiState,
    movieSort: MovieSortMode,
    movieFilter: MovieFilterMode,
    invalidIndexCount: Int,
    appendedMissingCount: Int,
    seriesIndexState: SeriesIndexUiState = SeriesIndexUiState.Idle,
    seriesSort: com.ferrex.android.core.browse.SeriesSortMode = com.ferrex.android.core.browse.SeriesSortMode.TitleAsc,
    seriesFilter: com.ferrex.android.core.browse.SeriesFilterMode = com.ferrex.android.core.browse.SeriesFilterMode.All,
): LibraryGridStatusSummary {
    val cacheStatus = LibraryBrowseModels.libraryStatusCopy(freshness)
    val gridCount = if (fullCachedCount > 0 && visibleCount != fullCachedCount) "$visibleCount/$fullCachedCount" else "$visibleCount"
    val libraryCopy = activeLibraryName ?: "No library selected"
    val indexCopy = if (selectedTab == HomeLibraryTab.Movies) {
        movieIndexStatusCopy(
            movieIndexState = movieIndexState,
            totalCards = visibleCount,
            fullCachedCount = fullCachedCount,
            invalidIndexCount = invalidIndexCount,
            appendedMissingCount = appendedMissingCount,
        )
    } else {
        when (seriesIndexState) {
            SeriesIndexUiState.Idle -> "Series index idle; showing cached order."
            SeriesIndexUiState.Loading -> "Loading series sorting and filters; showing cached order until they apply."
            is SeriesIndexUiState.Applied -> "Server applied ${seriesSort.label}; ${seriesFilter.label}."
            is SeriesIndexUiState.Unavailable -> "${seriesIndexState.message} Requested series controls are not applied."
        }
    }
    val movieControlsCopy = if (selectedTab == HomeLibraryTab.Movies) {
        " Selected movie controls: ${movieSort.label}; ${movieFilter.label}."
    } else {
        " Selected series controls: ${seriesSort.label}; ${seriesFilter.label}."
    }
    val indexTone = if (selectedTab == HomeLibraryTab.Movies) movieIndexState.statusTone() else when (seriesIndexState) {
        SeriesIndexUiState.Loading -> FerrexStatusTone.Retry
        is SeriesIndexUiState.Unavailable -> FerrexStatusTone.StaleOffline
        else -> FerrexStatusTone.Secondary
    }
    val tone = when {
        cacheStatus.isRecoverableError -> FerrexStatusTone.Error
        cacheStatus.isStale -> FerrexStatusTone.StaleOffline
        indexTone == FerrexStatusTone.Error -> FerrexStatusTone.Error
        indexTone == FerrexStatusTone.StaleOffline -> FerrexStatusTone.StaleOffline
        indexTone == FerrexStatusTone.Retry -> FerrexStatusTone.Retry
        else -> FerrexStatusTone.Cache
    }
    val label = when {
        cacheStatus.isRecoverableError -> "Recover"
        cacheStatus.isStale -> "Stale"
        selectedTab == HomeLibraryTab.Movies -> "Movies $gridCount"
        else -> "Series $gridCount"
    }
    return LibraryGridStatusSummary(
        label = label,
        title = "${selectedTab.label} library status",
        detail = "$libraryCopy • $gridCount ${if (selectedTab == HomeLibraryTab.Series) "series in the current grid" else "visible cached item(s)"}. ${cacheStatus.detail} $indexCopy$movieControlsCopy",
        tone = tone,
    )
}

internal fun movieIndexStatusCopy(
    movieIndexState: MovieIndexUiState,
    totalCards: Int,
    fullCachedCount: Int,
    invalidIndexCount: Int,
    appendedMissingCount: Int,
): String {
    val base = when (movieIndexState) {
        MovieIndexUiState.Idle -> "Movie index idle; showing cached batch order."
        MovieIndexUiState.Loading -> "Loading movie sorting and filters; showing cached order until the requested controls apply…"
        is MovieIndexUiState.Applied -> if (movieIndexState.filterMode == MovieFilterMode.All) {
            "Server sorted $totalCards movie(s) with ${movieIndexState.sortMode.label}."
        } else {
            "Server filter ${movieIndexState.filterMode.label} returned $totalCards movie(s) with ${movieIndexState.sortMode.label}."
        }
        is MovieIndexUiState.Error -> "Movie index request failed: ${movieIndexState.message}. Showing uncapped cached order; requested sorting and filters are not applied."
        is MovieIndexUiState.Unsupported -> "Unsupported movie index request: ${movieIndexState.message}. Showing uncapped cached order; requested sorting and filters are not applied."
        is MovieIndexUiState.Unavailable -> movieIndexState.message
    }
    val reconciliation = if (invalidIndexCount > 0 || appendedMissingCount > 0) {
        " Index reconciliation kept the grid complete: $invalidIndexCount invalid index value(s), $appendedMissingCount cached item(s) appended."
    } else {
        ""
    }
    return base + reconciliation
}

internal fun MovieIndexUiState.statusTone(): FerrexStatusTone = when (this) {
    is MovieIndexUiState.Error -> FerrexStatusTone.Error
    is MovieIndexUiState.Unsupported,
    is MovieIndexUiState.Unavailable -> FerrexStatusTone.StaleOffline
    MovieIndexUiState.Loading -> FerrexStatusTone.Retry
    else -> FerrexStatusTone.Cache
}

@Composable
internal fun LibraryRecoveryPanel(
    freshness: LibraryFreshness,
    selectedLibraryId: String?,
    density: FerrexStageDensityFamily,
    onRetry: () -> Unit,
    onClearSelected: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    val status = LibraryBrowseModels.libraryStatusCopy(freshness)
    val actions = LibraryBrowseModels.recoveryActionVisibility(selectedLibraryId)
    Column(verticalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap)) {
        StateCard(
            title = status.title,
            body = status.detail,
            density = density,
            tone = freshness.statusTone(),
            variant = FerrexStageSurfaceVariant.StatusSlab,
        )
        FerrexStageSurface(
            variant = FerrexStageSurfaceVariant.ControlShelf,
            density = density,
            tone = freshness.statusTone().toStageSurfaceTone(),
            modifier = Modifier.fillMaxWidth(),
            testTag = FerrexQaTags.Phone.LibraryRecovery,
            contentDescription = "Library recovery Theater Plate actions",
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm)) {
                if (actions.retry) {
                    FerrexActionButton(
                        label = "Retry",
                        role = FerrexActionRole.Retry,
                        onClick = onRetry,
                        modifier = Modifier.fillMaxWidth(),
                        testTag = FerrexQaTags.Phone.libraryAction("retry"),
                    )
                }
                if (actions.clearSelectedCache) {
                    FerrexActionButton(
                        label = "Clear selected cache",
                        role = FerrexActionRole.Cache,
                        onClick = onClearSelected,
                        modifier = Modifier.fillMaxWidth(),
                        testTag = FerrexQaTags.Phone.libraryAction("clear-selected-cache"),
                    )
                }
                if (actions.changeServer || actions.resetConnection) {
                    if (density == FerrexStageDensityFamily.Compact) {
                        Column(verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm)) {
                            if (actions.changeServer) {
                                FerrexActionButton(
                                    label = "Change server",
                                    role = FerrexActionRole.Secondary,
                                    onClick = onChangeServer,
                                    modifier = Modifier.fillMaxWidth(),
                                    testTag = FerrexQaTags.Phone.libraryAction("change-server"),
                                )
                            }
                            if (actions.resetConnection) {
                                FerrexActionButton(
                                    label = "Reset connection",
                                    role = FerrexActionRole.DestructiveReset,
                                    onClick = onResetConnection,
                                    modifier = Modifier.fillMaxWidth(),
                                    testTag = FerrexQaTags.Phone.libraryAction("reset-connection"),
                                )
                            }
                        }
                    } else {
                        Row(horizontalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm)) {
                            if (actions.changeServer) {
                                FerrexActionButton(
                                    label = "Change server",
                                    role = FerrexActionRole.Secondary,
                                    onClick = onChangeServer,
                                    modifier = Modifier.weight(1f),
                                    testTag = FerrexQaTags.Phone.libraryAction("change-server"),
                                )
                            }
                            if (actions.resetConnection) {
                                FerrexActionButton(
                                    label = "Reset connection",
                                    role = FerrexActionRole.DestructiveReset,
                                    onClick = onResetConnection,
                                    modifier = Modifier.weight(1f),
                                    testTag = FerrexQaTags.Phone.libraryAction("reset-connection"),
                                )
                            }
                        }
                    }
                }
                FerrexActionButton(
                    label = "Diagnostics / Export diagnostics",
                    role = FerrexActionRole.Secondary,
                    onClick = onOpenDiagnostics,
                    modifier = Modifier.fillMaxWidth(),
                    testTag = FerrexQaTags.Phone.libraryAction("diagnostics"),
                )
            }
        }
    }
}

internal fun LibraryFreshness.statusTone(): FerrexStatusTone = when (this) {
    LibraryFreshness.Empty,
    LibraryFreshness.Syncing,
    is LibraryFreshness.Fresh -> FerrexStatusTone.Secondary
    is LibraryFreshness.StaleOffline -> FerrexStatusTone.StaleOffline
    is LibraryFreshness.SeriesCacheIncomplete -> when { syncInProgress -> FerrexStatusTone.Retry; paused -> FerrexStatusTone.Secondary; else -> FerrexStatusTone.StaleOffline }
    is LibraryFreshness.CorruptRebuilding -> FerrexStatusTone.Cache
    is LibraryFreshness.ErrorRetryable -> FerrexStatusTone.Error
}
