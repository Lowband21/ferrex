package com.ferrex.android.tv.ui

import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed
import com.ferrex.android.tv.ui.foundation.tvCompactFocusViewport
import com.ferrex.android.tv.ui.foundation.RememberTvFocusEntry
import com.ferrex.android.tv.ui.foundation.RememberTvGridDisappearanceRecovery
import com.ferrex.android.tv.ui.foundation.cancelTvFocusEntryOnNavigation

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.material3.Surface
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import coil.ImageLoader
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.IndexedMovieCards
import com.ferrex.android.core.browse.LibraryBrowseModels
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.BrowseMediaPresentation
import com.ferrex.android.core.browse.BrowseViewMode
import com.ferrex.android.core.browse.LibraryRecoveryActionKeys
import com.ferrex.android.core.browse.MovieFilterMode
import com.ferrex.android.core.browse.MovieSortMode
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.foundation.TvActionPanel
import com.ferrex.android.tv.ui.foundation.TvActionPanelAction
import com.ferrex.android.tv.ui.foundation.TvActionRole
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theme.FerrexDesignTokens

private enum class TvGridControlPanel(val surfaceKey: String) {
    MediaType(TvGridFocusPolicy.SURFACE_MEDIA_TYPE_PANEL),
    Library(TvGridFocusPolicy.SURFACE_LIBRARY_PANEL),
    MovieControls(TvGridFocusPolicy.SURFACE_MOVIE_CONTROLS_PANEL),
    StatusMore(TvGridFocusPolicy.SURFACE_STATUS_PANEL),
}

@Composable
internal fun TvLibraryGridScreen(
    tab: HomeLibraryTab,
    selectedMovieInfo: LibraryInfo?,
    selectedSeriesInfo: LibraryInfo?,
    movieLibraryInfos: List<LibraryInfo>,
    seriesLibraryInfos: List<LibraryInfo>,
    selectedMovieLibraryId: String?,
    selectedSeriesLibraryId: String?,
    cachedMovieLibraryIds: Set<String>,
    cachedSeriesLibraryIds: Set<String>,
    onSelectedMovieLibrary: (String) -> Unit,
    onSelectedSeriesLibrary: (String) -> Unit,
    onSelectedTab: (HomeLibraryTab) -> Unit,
    movieSort: MovieSortMode,
    movieFilter: MovieFilterMode,
    onMovieSort: (MovieSortMode) -> Unit,
    onMovieFilter: (MovieFilterMode) -> Unit,
    movieIndexState: MovieIndexUiState,
    indexedMovieCards: IndexedMovieCards,
    selectedSeriesCards: List<LibraryMediaCard>,
    fullMovieCount: Int,
    fullSeriesCount: Int,
    libraryFreshness: LibraryFreshness,
    retryAllLabel: String,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    focusRestorer: TvFocusRestorer,
    gridState: LazyGridState,
    onSelect: (LibraryMediaCard) -> Unit,
    onSyncSelected: () -> Unit,
    onRetryAll: () -> Unit,
    onClearSelected: () -> Unit,
    onClearAll: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
    onBack: () -> Unit,
    viewMode: BrowseViewMode,
    onViewModeChanged: (BrowseViewMode) -> Unit,
    presentation: (LibraryMediaCard) -> BrowseMediaPresentation?,
    onPlay: ((LibraryMediaCard) -> Unit)?,
    playable: (LibraryMediaCard) -> Boolean,
    playLabel: (LibraryMediaCard) -> String,
    contentPadding: PaddingValues = TvCompactGeometry.contentPadding,
    onFocusHeader: (() -> Boolean)? = null,
    onNavigationInterrupted: () -> Unit = {},
) {
    RememberTvFocusEntry(focusRestorer)
    var openPanel by remember { mutableStateOf<TvGridControlPanel?>(null) }
    val toolbarEntry = remember { FocusRequester() }
    val cardEntry = remember { FocusRequester() }
    BackHandler {
        if (openPanel != null) {
            openPanel = null
        } else {
            onBack()
        }
    }

    val cards = when (tab) {
        HomeLibraryTab.Movies -> indexedMovieCards.cards
        HomeLibraryTab.Series -> selectedSeriesCards
    }
    RememberTvGridDisappearanceRecovery(focusRestorer, cards.isNotEmpty())
    val selectedLibrary = when (tab) {
        HomeLibraryTab.Movies -> selectedMovieInfo
        HomeLibraryTab.Series -> selectedSeriesInfo
    }
    val fullCachedCount = when (tab) {
        HomeLibraryTab.Movies -> fullMovieCount
        HomeLibraryTab.Series -> fullSeriesCount
    }
    val lastGridTarget = focusRestorer.restorationState.lastTarget(focusRestorer.screen)
    val preferredSurface = TvGridFocusPolicy.preferredSurface(
        lastTarget = lastGridTarget,
        hasCards = cards.isNotEmpty(),
        openPanelSurface = openPanel?.surfaceKey,
    )

    val sharedBackground = com.ferrex.android.core.appearance.LocalSelectedBackground.current
    TvFullScreenSurface(paintBackground = !sharedBackground,
        contentPadding = contentPadding, allowCompactFocusOverflow = sharedBackground) {
        val libraries = when (tab) {
            HomeLibraryTab.Movies -> movieLibraryInfos
            HomeLibraryTab.Series -> seriesLibraryInfos
        }
        val selectedId = when (tab) {
            HomeLibraryTab.Movies -> selectedMovieLibraryId
            HomeLibraryTab.Series -> selectedSeriesLibraryId
        }
        val cachedIds = when (tab) {
            HomeLibraryTab.Movies -> cachedMovieLibraryIds
            HomeLibraryTab.Series -> cachedSeriesLibraryIds
        }
        val onSelectedLibrary = when (tab) {
            HomeLibraryTab.Movies -> onSelectedMovieLibrary
            HomeLibraryTab.Series -> onSelectedSeriesLibrary
        }

        Box(modifier = Modifier.fillMaxSize().cancelTvFocusEntryOnNavigation(focusRestorer)) {
            Column(
                modifier = Modifier.fillMaxSize(),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                TvButtonRow(
                    actions = tvGridTopActions(
                        tab = tab,
                        selectedLibrary = selectedLibrary,
                        libraries = libraries,
                        cards = cards,
                        fullCachedCount = fullCachedCount,
                        libraryFreshness = libraryFreshness,
                        movieSort = movieSort,
                        movieFilter = movieFilter,
                        viewMode = viewMode,
                        onViewModeChanged = onViewModeChanged,
                        onOpenPanel = { onNavigationInterrupted(); openPanel = it },
                    ),
                    focusRestorer = focusRestorer,
                    surfaceKey = TvGridFocusPolicy.SURFACE_TOP_CONTROLS,
                    autoFocus = preferredSurface == TvGridFocusPolicy.SURFACE_TOP_CONTROLS,
                    compact = true,
                    entryFocusRequester = toolbarEntry,
                    onMoveDown = { runCatching { cardEntry.requestFocus(); true }.getOrDefault(false) },
                    onMoveUp = onFocusHeader,
                )
                if (cards.isEmpty()) {
                    TvGridEmptyState(
                        tab = tab,
                        selectedId = selectedId,
                        focusRestorer = focusRestorer,
                        autoFocus = preferredSurface == TvGridFocusPolicy.SURFACE_EMPTY_ACTIONS,
                        retryAllLabel = retryAllLabel,
                        onSyncSelected = onSyncSelected,
                        onRetryAll = onRetryAll,
                        onClearSelected = onClearSelected,
                        onClearAll = onClearAll,
                        onChangeServer = onChangeServer,
                        onResetConnection = onResetConnection,
                        onOpenDiagnostics = onOpenDiagnostics,
                        modifier = Modifier
                            .fillMaxWidth()
                            .weight(1f),
                    )
                } else {
                    TvBrowseMediaGrid(
                        cards = cards,
                        viewMode = viewMode,
                        imageResolutions = imageResolutions,
                        imageLoader = imageLoader,
                        scope = scope,
                        focusRestorer = focusRestorer,
                        gridState = gridState,
                        autoFocus = preferredSurface == TvGridFocusPolicy.SURFACE_CARDS,
                        onSelect = onSelect,
                        presentation = presentation,
                        onPlay = onPlay,
                        playable = playable,
                        playLabel = playLabel,
                        entryFocusRequester = cardEntry,
                        onMoveUp = { runCatching { toolbarEntry.requestFocus(); true }.getOrDefault(false) },
                        modifier = Modifier
                            .fillMaxWidth()
                            .weight(1f),
                    )
                }
            }

            openPanel?.let { panel ->
                TvGridControlPanelOverlay(
                    panel = panel,
                    tab = tab,
                    libraries = libraries,
                    selectedId = selectedId,
                    cachedIds = cachedIds,
                    selectedLibrary = selectedLibrary,
                    cards = cards,
                    fullCachedCount = fullCachedCount,
                    libraryFreshness = libraryFreshness,
                    retryAllLabel = retryAllLabel,
                    movieSort = movieSort,
                    movieFilter = movieFilter,
                    movieIndexState = movieIndexState,
                    invalidIndexCount = indexedMovieCards.invalidIndexCount,
                    appendedMissingCount = indexedMovieCards.appendedMissingCount,
                    focusRestorer = focusRestorer,
                    autoFocus = preferredSurface == panel.surfaceKey,
                    onSelectedTab = { selectedTab ->
                        onSelectedTab(selectedTab)
                        openPanel = null
                    },
                    onSelectedLibrary = { libraryId ->
                        onSelectedLibrary(libraryId)
                        openPanel = null
                    },
                    onMovieSort = onMovieSort,
                    onMovieFilter = onMovieFilter,
                    onSyncSelected = onSyncSelected,
                    onRetryAll = onRetryAll,
                    onClearSelected = onClearSelected,
                    onClearAll = onClearAll,
                    onChangeServer = onChangeServer,
                    onResetConnection = onResetConnection,
                    onOpenDiagnostics = onOpenDiagnostics,
                    onClose = { openPanel = null },
                )
            }
        }
    }
}

private fun tvGridTopActions(
    tab: HomeLibraryTab,
    selectedLibrary: LibraryInfo?,
    libraries: List<LibraryInfo>,
    cards: List<LibraryMediaCard>,
    fullCachedCount: Int,
    libraryFreshness: LibraryFreshness,
    movieSort: MovieSortMode,
    movieFilter: MovieFilterMode,
    viewMode: BrowseViewMode,
    onViewModeChanged: (BrowseViewMode) -> Unit,
    onOpenPanel: (TvGridControlPanel) -> Unit,
): List<TvButtonAction> = buildList {
    add(
        TvButtonAction(
            key = "media-type",
            label = tab.label,
            role = TvActionRole.Primary,
            onSelect = { onOpenPanel(TvGridControlPanel.MediaType) },
        ),
    )
    add(
        TvButtonAction(
            key = "library",
            label = selectedLibrary?.name?.let { "Library: $it" } ?: "Choose library",
            role = if (selectedLibrary != null) TvActionRole.Primary else TvActionRole.Cache,
            enabled = libraries.isNotEmpty(),
            onSelect = { onOpenPanel(TvGridControlPanel.Library) },
        ),
    )
    add(TvButtonAction(
        key = "browse-wide",
        label = "Wide",
        role = TvActionRole.Cache,
        selected = viewMode == BrowseViewMode.Wide,
        onSelect = { onViewModeChanged(BrowseViewMode.Wide) },
    ))
    add(TvButtonAction(
        key = "browse-posters",
        label = "Posters",
        role = TvActionRole.Cache,
        selected = viewMode == BrowseViewMode.Posters,
        onSelect = { onViewModeChanged(BrowseViewMode.Posters) },
    ))
    if (tab == HomeLibraryTab.Movies) {
        add(
            TvButtonAction(
                key = "sort-filter",
                label = "Sort & filter",
                role = TvActionRole.Cache,
                onSelect = { onOpenPanel(TvGridControlPanel.MovieControls) },
            ),
        )
    }
    add(
        TvButtonAction(
            key = "status-more",
            label = "Status · ${cards.size}/$fullCachedCount",
            role = if (cards.isEmpty()) TvActionRole.Retry else TvActionRole.Cache,
            onSelect = { onOpenPanel(TvGridControlPanel.StatusMore) },
        ),
    )
}

@Composable
private fun TvGridEmptyState(
    tab: HomeLibraryTab,
    selectedId: String?,
    focusRestorer: TvFocusRestorer,
    autoFocus: Boolean,
    retryAllLabel: String,
    onSyncSelected: () -> Unit,
    onRetryAll: () -> Unit,
    onClearSelected: () -> Unit,
    onClearAll: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val owner = remember(focusRestorer) { focusRestorer.currentFocusEntry }
    TvCompactActionPanel(
        modifier = modifier,
        title = "No cached ${tab.label.lowercase()} for this library",
        supportingText = "Retry cached payloads; recovery never requires clearing app data.",
        actions = gridRecoveryActions(
            selectedId = selectedId,
            retryAllLabel = retryAllLabel,
            onSyncSelected = onSyncSelected,
            onRetryAll = onRetryAll,
            onClearSelected = onClearSelected,
            onClearAll = onClearAll,
            onChangeServer = onChangeServer,
            onResetConnection = onResetConnection,
            onOpenDiagnostics = onOpenDiagnostics,
        ),
        focusRestorer = focusRestorer,
        surfaceKey = TvGridFocusPolicy.SURFACE_EMPTY_ACTIONS,
        autoFocus = autoFocus,
        onFocusWithinChanged = { focusRestorer.observeEmptyActionsFocus(owner, it) },
        buttonMaxWidth = FerrexDesignTokens.DenseLibraryGrid.tvControlPanelMaxWidth,
    )
}

@Composable
private fun TvGridControlPanelOverlay(
    panel: TvGridControlPanel,
    tab: HomeLibraryTab,
    libraries: List<LibraryInfo>,
    selectedId: String?,
    cachedIds: Set<String>,
    selectedLibrary: LibraryInfo?,
    cards: List<LibraryMediaCard>,
    fullCachedCount: Int,
    libraryFreshness: LibraryFreshness,
    retryAllLabel: String,
    movieSort: MovieSortMode,
    movieFilter: MovieFilterMode,
    movieIndexState: MovieIndexUiState,
    invalidIndexCount: Int,
    appendedMissingCount: Int,
    focusRestorer: TvFocusRestorer,
    autoFocus: Boolean,
    onSelectedTab: (HomeLibraryTab) -> Unit,
    onSelectedLibrary: (String) -> Unit,
    onMovieSort: (MovieSortMode) -> Unit,
    onMovieFilter: (MovieFilterMode) -> Unit,
    onSyncSelected: () -> Unit,
    onRetryAll: () -> Unit,
    onClearSelected: () -> Unit,
    onClearAll: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
    onClose: () -> Unit,
) {
    val closeAction = TvActionPanelAction("close", "Close panel", TvActionRole.Back, onSelect = onClose)
    val title: String
    val supportingText: String
    val actions: List<TvActionPanelAction>
    when (panel) {
        TvGridControlPanel.MediaType -> {
            title = "Choose media type"
            supportingText = "Switch between movie and series grids."
            actions = HomeLibraryTab.entries.map { entry ->
                TvActionPanelAction(
                    key = "tab-${entry.name.lowercase()}",
                    label = entry.label,
                    role = if (entry == tab) TvActionRole.Primary else TvActionRole.Cache,
                    onSelect = { onSelectedTab(entry) },
                )
            } + closeAction
        }
        TvGridControlPanel.Library -> {
            title = "Choose ${tab.label.lowercase()} library"
            supportingText = "Cached libraries open immediately; uncached selections can be retried."
            actions = libraries.map { library ->
                val cached = library.id in cachedIds
                TvActionPanelAction(
                    key = library.id,
                    label = if (cached) library.name else "${library.name} (not cached)",
                    role = if (library.id == selectedId) TvActionRole.Primary else TvActionRole.Cache,
                    onSelect = { onSelectedLibrary(library.id) },
                )
            } + closeAction
        }
        TvGridControlPanel.MovieControls -> {
            title = "Sort and filter movies"
            supportingText = movieControlsSupportingText(
                movieIndexState = movieIndexState,
                fullCachedCount = fullCachedCount,
                invalidIndexCount = invalidIndexCount,
                appendedMissingCount = appendedMissingCount,
            )
            actions = movieControlActions(
                movieSort = movieSort,
                movieFilter = movieFilter,
                onMovieSort = onMovieSort,
                onMovieFilter = onMovieFilter,
            ) + closeAction
        }
        TvGridControlPanel.StatusMore -> {
            title = "Grid status and recovery"
            supportingText = gridStatusSupportingText(
                tab = tab,
                selectedLibrary = selectedLibrary,
                visibleCount = cards.size,
                fullCachedCount = fullCachedCount,
                libraryFreshness = libraryFreshness,
                movieIndexState = movieIndexState,
                invalidIndexCount = invalidIndexCount,
                appendedMissingCount = appendedMissingCount,
            )
            actions = gridRecoveryActions(
                selectedId = selectedId,
                retryAllLabel = retryAllLabel,
                onSyncSelected = onSyncSelected,
                onRetryAll = onRetryAll,
                onClearSelected = onClearSelected,
                onClearAll = onClearAll,
                onChangeServer = onChangeServer,
                onResetConnection = onResetConnection,
                onOpenDiagnostics = onOpenDiagnostics,
            ) + closeAction
        }
    }

    Dialog(onDismissRequest = onClose, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        CompositionLocalProvider(LocalTvFocusAllowed provides true) {
        Surface(color=androidx.compose.ui.graphics.Color(0xFF102129)) {
        Box(
            modifier = Modifier
                .width(420.dp)
                .heightIn(max=480.dp)
                .verticalScroll(rememberScrollState())
                .padding(18.dp),
            contentAlignment = Alignment.Center,
        ) {
            TvCompactActionPanel(
                title = title,
                supportingText = supportingText,
                actions = actions,
                focusRestorer = focusRestorer,
                surfaceKey = panel.surfaceKey,
                autoFocus = autoFocus,
                buttonMaxWidth = 420.dp,
            )
        }
        }
        }
    }
}

private fun movieControlActions(
    movieSort: MovieSortMode,
    movieFilter: MovieFilterMode,
    onMovieSort: (MovieSortMode) -> Unit,
    onMovieFilter: (MovieFilterMode) -> Unit,
): List<TvActionPanelAction> = buildList {
    MovieSortMode.entries.forEach { mode ->
        add(
            TvActionPanelAction(
                key = "sort-${mode.name.lowercase()}",
                label = "Sort: ${mode.label}",
                role = if (mode == movieSort) TvActionRole.Primary else TvActionRole.Cache,
                onSelect = { onMovieSort(mode) },
            ),
        )
    }
    MovieFilterMode.entries.forEach { mode ->
        add(
            TvActionPanelAction(
                key = "filter-${mode.name.lowercase()}",
                label = "Filter: ${mode.label}",
                role = if (mode == movieFilter) TvActionRole.Primary else TvActionRole.Cache,
                onSelect = { onMovieFilter(mode) },
            ),
        )
    }
}

private fun gridRecoveryActions(
    selectedId: String?,
    retryAllLabel: String,
    onSyncSelected: () -> Unit,
    onRetryAll: () -> Unit,
    onClearSelected: () -> Unit,
    onClearAll: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
): List<TvActionPanelAction> = listOf(
    TvActionPanelAction(
        LibraryRecoveryActionKeys.RetrySelected,
        "Retry selected library",
        TvActionRole.Retry,
        enabled = selectedId != null,
        onSelect = onSyncSelected,
    ),
    TvActionPanelAction(LibraryRecoveryActionKeys.RetryAll, retryAllLabel, TvActionRole.Retry, onSelect = onRetryAll),
    TvActionPanelAction(
        key = LibraryRecoveryActionKeys.ClearSelectedCache,
        label = "Clear selected cache",
        role = TvActionRole.Cache,
        enabled = selectedId != null,
        onSelect = onClearSelected,
    ),
    TvActionPanelAction(LibraryRecoveryActionKeys.ClearAllCache, "Clear all cache", TvActionRole.Destructive, onSelect = onClearAll),
    TvActionPanelAction(LibraryRecoveryActionKeys.ChangeServer, "Change server", TvActionRole.SettingsExit, onSelect = onChangeServer),
    TvActionPanelAction(LibraryRecoveryActionKeys.ResetConnection, "Reset connection", TvActionRole.Destructive, onSelect = onResetConnection),
    TvActionPanelAction(LibraryRecoveryActionKeys.Diagnostics, "Diagnostics / Export diagnostics", TvActionRole.SettingsExit, onSelect = onOpenDiagnostics),
)

private fun gridStatusSupportingText(
    tab: HomeLibraryTab,
    selectedLibrary: LibraryInfo?,
    visibleCount: Int,
    fullCachedCount: Int,
    libraryFreshness: LibraryFreshness,
    movieIndexState: MovieIndexUiState,
    invalidIndexCount: Int,
    appendedMissingCount: Int,
): String = buildList {
    val cacheStatus = LibraryBrowseModels.libraryStatusCopy(libraryFreshness)
    add("${selectedLibrary?.name ?: "Selected ${tab.label.lowercase()} library"}: $visibleCount visible • $fullCachedCount cached • uncapped grid.")
    add("${cacheStatus.title}: ${cacheStatus.detail}")
    if (tab == HomeLibraryTab.Movies) {
        add(movieIndexStatusCopy(movieIndexState, fullCachedCount))
        movieIndexReconciliationCopy(invalidIndexCount, appendedMissingCount)?.let(::add)
    } else {
        add(LibraryBrowseModels.unsupportedSeriesControlsCopy())
    }
}.joinToString(separator = "\n")

private fun movieControlsSupportingText(
    movieIndexState: MovieIndexUiState,
    fullCachedCount: Int,
    invalidIndexCount: Int,
    appendedMissingCount: Int,
): String = buildList {
    add("Sort/filter use movie index endpoints; failures keep the full cached grid visible.")
    add(movieIndexStatusCopy(movieIndexState, fullCachedCount))
    movieIndexReconciliationCopy(invalidIndexCount, appendedMissingCount)?.let(::add)
}.joinToString(separator = "\n")

private fun movieIndexStatusCopy(movieIndexState: MovieIndexUiState, fullCachedCount: Int): String = when (movieIndexState) {
    MovieIndexUiState.Idle -> "Movie index idle. Showing cached batch order; requested sorting and filters are not applied."
    MovieIndexUiState.Loading -> "Loading movie sorting and filters; showing cached order until the requested controls apply…"
    is MovieIndexUiState.Applied -> if (movieIndexState.filterMode == MovieFilterMode.All) {
        "Server sorted ${movieIndexState.order.cards.size} movie(s) with ${movieIndexState.sortMode.label}."
    } else {
        "Server filter ${movieIndexState.filterMode.label} returned ${movieIndexState.order.cards.size} movie(s)."
    }
    is MovieIndexUiState.Error -> "Movie index request failed: ${movieIndexState.message}. Showing uncapped cached order; requested sorting and filters are not applied."
    is MovieIndexUiState.Unsupported -> "Unsupported movie index request: ${movieIndexState.message}. Showing uncapped cached order; requested sorting and filters are not applied."
    is MovieIndexUiState.Unavailable -> movieIndexState.message
}

private fun movieIndexReconciliationCopy(invalidIndexCount: Int, appendedMissingCount: Int): String? =
    if (invalidIndexCount > 0 || appendedMissingCount > 0) {
        "Index reconciliation: $invalidIndexCount invalid index value(s), $appendedMissingCount cached item(s) appended to avoid a silent cap."
    } else {
        null
    }

@Composable
internal fun TvBrowseMediaGrid(
    cards: List<LibraryMediaCard>,
    viewMode: BrowseViewMode,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    focusRestorer: TvFocusRestorer,
    gridState: LazyGridState,
    autoFocus: Boolean,
    onSelect: (LibraryMediaCard) -> Unit,
    presentation: (LibraryMediaCard) -> BrowseMediaPresentation?,
    onPlay: ((LibraryMediaCard) -> Unit)?,
    playable: (LibraryMediaCard) -> Boolean,
    playLabel: (LibraryMediaCard) -> String,
    modifier: Modifier = Modifier,
    entryFocusRequester: FocusRequester? = null,
    onMoveUp: (() -> Boolean)? = null,
) {
    val wide = viewMode == BrowseViewMode.Wide
    val columns = if (wide) TvCompactGeometry.inspectionColumns else TvCompactGeometry.posterColumns
    val index = remember(cards) { TvBrowseGridIndex(cards) }
    val remembered = focusRestorer.restorationState.rememberedTarget(focusRestorer.screen, TvGridFocusPolicy.SURFACE_CARDS)?.item
    val restoredKey = index.focusTarget(remembered, viewMode) { onPlay != null && playable(it) }
    val focusAllowed = LocalTvFocusAllowed.current
    val lifetime = remember(index, scope, focusRestorer, viewMode) { TvGridCompositionLifetime() }
    val currentLifetime by rememberUpdatedState(lifetime)
    val currentAllowed by rememberUpdatedState(focusAllowed)
    val registry = remember(lifetime) { TvComposedGridFocus() }
    DisposableEffect(lifetime) { onDispose { lifetime.attached = false } }
    fun current() = lifetime.attached && currentLifetime === lifetime && currentAllowed
    RestoreComposedGridFocus(registry, gridState, focusAllowed, autoFocus, restoredKey, index.indexForAction(restoredKey), focusRestorer)
    ObserveComposedGridFocus(registry, index.items.size, index)
    LazyVerticalGrid(
        columns = GridCells.Fixed(columns),
        state = gridState,
        modifier = modifier
            .fillMaxWidth()
            .tvCompactFocusViewport()
            .onPreviewKeyEvent { event ->
                val focused = focusRestorer.state.lastTarget(focusRestorer.screen)?.item
                event.type == KeyEventType.KeyDown && event.key == Key.DirectionUp &&
                    (index.indexForAction(focused) ?: -1) in 0 until columns && (onMoveUp?.invoke() ?: false)
            }
            .testTag(FerrexQaTags.Tv.surface(TvGridFocusPolicy.SURFACE_CARDS)),
        contentPadding = PaddingValues(
            horizontal = TvCompactGeometry.focusGutter + TvCompactGeometry.focusViewportInset,
            vertical = TvCompactGeometry.focusGutter + TvCompactGeometry.focusViewportInset,
        ),
        horizontalArrangement = Arrangement.spacedBy(TvCompactGeometry.gridGap),
        verticalArrangement = Arrangement.spacedBy(TvCompactGeometry.gridGap),
    ) {
        items(index.items, key = { it.second.focusKey }) { (card, identity) ->
            val itemKey = identity.renderKey
            val requester = rememberComposedGridRequester(registry, itemKey, true, entryFocusRequester.takeIf { itemKey == restoredKey })
            if (wide) {
                val playKey = "$itemKey:play"
                val canPlay = onPlay != null && playable(card)
                val playRequester = rememberComposedGridRequester(registry, playKey, canPlay, entryFocusRequester.takeIf { playKey == restoredKey })
                // Metadata and artwork are projected only for composed cells. Browse keeps its
                // typed route: this pure presentation never invokes a collection resolver.
                TvCollectionWideCard(
                    card = card.toPosterEntry(),
                    presentation = presentation(card),
                    images = imageResolutions,
                    imageLoader = imageLoader,
                    scope = scope,
                    detailsRequester = requester,
                    playRequester = playRequester,
                    onDetailsFocused = { if (current()) focusRestorer.record(TvGridFocusPolicy.SURFACE_CARDS, itemKey) },
                    onPlayFocused = { if (current()) focusRestorer.record(TvGridFocusPolicy.SURFACE_CARDS, playKey) },
                    onDetails = { if (current()) onSelect(card) },
                    onPlay = onPlay?.takeIf { canPlay }?.let { play -> { if (current()) play(card) } },
                    detailsTag = FerrexQaTags.Tv.poster(TvGridFocusPolicy.SURFACE_CARDS, itemKey),
                    playTag = FerrexQaTags.Tv.action(TvGridFocusPolicy.SURFACE_CARDS, playKey),
                    modifier = Modifier.fillMaxWidth(),
                    playLabel = playLabel(card),
                    semanticTitle = identity.semanticLabel(card.title),
                )
            } else TvPosterCard(
                entry = card.toPosterEntry(),
                imageResolutions = imageResolutions,
                imageLoader = imageLoader,
                scope = scope,
                focusRequester = requester,
                semanticLabel = identity.semanticLabel(card.title),
                onFocused = { if (current()) focusRestorer.record(TvGridFocusPolicy.SURFACE_CARDS, itemKey) },
                onSelect = { if (current()) onSelect(card) },
                modifier = Modifier.fillMaxWidth(),
                density = TvPosterCardDensity.DenseGrid,
                testTag = FerrexQaTags.Tv.poster(TvGridFocusPolicy.SURFACE_CARDS, itemKey),
            )
        }
    }
}
