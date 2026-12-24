package com.ferrex.android.tv.ui

import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed
import com.ferrex.android.tv.ui.foundation.tvCompactFocusViewport
import com.ferrex.android.tv.ui.foundation.RememberTvFocusEntry
import com.ferrex.android.tv.ui.foundation.RememberTvGridDisappearanceRecovery
import com.ferrex.android.tv.ui.foundation.cancelTvFocusEntryOnNavigation

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.gestures.LocalBringIntoViewSpec
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.background
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.Text
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.text.style.TextOverflow
import com.ferrex.android.ui.theme.ModernBrowseTheme
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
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
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import androidx.compose.runtime.derivedStateOf
import androidx.compose.material3.Surface
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.zIndex
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import coil.ImageLoader
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.IndexedMovieCards
import com.ferrex.android.core.browse.LibraryBrowseModels
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.BrowseMediaPresentation
import com.ferrex.android.core.browse.BrowseViewMode
import com.ferrex.android.core.browse.LibraryRecoveryActionKeys
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.tvfocus.TvFocusRestoreState
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.foundation.TvActionPanel
import com.ferrex.android.tv.ui.foundation.TvActionPanelAction
import com.ferrex.android.tv.ui.foundation.TvActionRole
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theme.FerrexDesignTokens

private enum class TvGridControlPanel(val surfaceKey: String) {
    Library(TvGridFocusPolicy.SURFACE_LIBRARY_PANEL),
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
    browseQuery: TvBrowseQueryPresentation,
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
    viewMode: BrowseViewMode,
    onViewModeChanged: (BrowseViewMode) -> Unit,
    presentation: (LibraryMediaCard) -> BrowseMediaPresentation?,
    onPlay: ((LibraryMediaCard) -> Unit)?,
    playable: (LibraryMediaCard) -> Boolean,
    playLabel: (LibraryMediaCard) -> String,
    contentPadding: PaddingValues = TvCompactGeometry.contentPadding,
    onNavigationInterrupted: () -> Unit = {},
    onCatalog: (() -> Unit)? = null,
) {
    RememberTvFocusEntry(focusRestorer)
    var openPanel by remember { mutableStateOf<TvGridControlPanel?>(null) }
    val toolbarEntry = remember { FocusRequester() }
    val cardEntry = remember { FocusRequester() }
    // An open control panel closes first (I6); the grid's own Back is TvHomeScreen's (D14).
    BackHandler(enabled = openPanel != null && !browseQuery.open) { openPanel = null }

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
    // Every focus record() changes the history; derive only the preferred surface so this screen
    // recomposes when that surface changes rather than on every D-pad move inside the grid.
    val restoreOpenerState = rememberUpdatedState(browseQuery.restoreOpener)
    val queryOpenState = rememberUpdatedState(browseQuery.open)
    val hasCardsState = rememberUpdatedState(cards.isNotEmpty())
    val preferredSurface = remember(focusRestorer) {
        derivedStateOf {
            if (restoreOpenerState.value && !queryOpenState.value) TvGridFocusPolicy.SURFACE_TOP_CONTROLS else TvGridFocusPolicy.preferredSurface(
                lastTarget = focusRestorer.restorationState.lastTarget(focusRestorer.screen),
                hasCards = hasCardsState.value,
                openPanelSurface = if (queryOpenState.value) TvGridFocusPolicy.SURFACE_MOVIE_CONTROLS_PANEL else openPanel?.surfaceKey,
            )
        }
    }.value

    val focusAllowed = LocalTvFocusAllowed.current
    LaunchedEffect(browseQuery.restoreOpener, browseQuery.open, focusRestorer, focusAllowed) {
        if (browseQuery.restoreOpener && !browseQuery.open && focusAllowed) {
            focusRestorer.cancelPendingFocusForNavigation()
            focusRestorer.record(TvGridFocusPolicy.SURFACE_TOP_CONTROLS, "sort-filter")
            androidx.compose.runtime.withFrameNanos { }
            if (runCatching { toolbarEntry.requestFocus(); true }.getOrDefault(false)) browseQuery.onOpenerRestored()
        }
    }
    val sharedBackground = com.ferrex.android.core.appearance.LocalSelectedBackground.current
    TvFullScreenSurface(paintBackground = !sharedBackground,
        contentPadding = PaddingValues(0.dp), edgeToEdge = true) {
        val selectedId = when (tab) {
            HomeLibraryTab.Movies -> selectedMovieLibraryId
            HomeLibraryTab.Series -> selectedSeriesLibraryId
        }

        Box(modifier = Modifier.fillMaxSize().cancelTvFocusEntryOnNavigation(focusRestorer)) {
            CompositionLocalProvider(LocalTvFocusAllowed provides (LocalTvFocusAllowed.current && !browseQuery.open && openPanel == null)) {
            Column(
                modifier = Modifier.fillMaxSize(),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                TvBrowseHeader(
                    countLabel = browseQuery.currentOrder?.counts?.let {
                        if (it.matched == it.total) "${it.total} titles" else "${it.matched} of ${it.total} titles"
                    } ?: if (browseQuery.state.loading) "Updating…" else "Unavailable",
                    actions = tvGridTopActions(
                        onCatalog = onCatalog,
                        selectedLibrary = selectedLibrary,
                        hasCards = cards.isNotEmpty(),
                        viewMode = viewMode,
                        onViewModeChanged = onViewModeChanged,
                        onSortFilter = { onNavigationInterrupted(); browseQuery.onOpen() },
                        onLibrary = { onNavigationInterrupted(); openPanel = TvGridControlPanel.Library },
                        onStatus = { onNavigationInterrupted(); openPanel = TvGridControlPanel.StatusMore },
                    ),
                    focusRestorer = focusRestorer,
                    autoFocus = preferredSurface == TvGridFocusPolicy.SURFACE_TOP_CONTROLS,
                    toolbarEntry = toolbarEntry,
                    onMoveDown = { runCatching { cardEntry.requestFocus(); true }.getOrDefault(false) },
                )
                if (cards.isEmpty()) {
                    TvGridEmptyState(
                        tab = tab,
                        selectedId = selectedId,
                        focusRestorer = focusRestorer,
                        autoFocus = preferredSurface == TvGridFocusPolicy.SURFACE_EMPTY_ACTIONS,
                        retryAllLabel = retryAllLabel,
                        query = browseQuery,
                        onSyncSelected = onSyncSelected,
                        onRetryAll = onRetryAll,
                        onClearSelected = onClearSelected,
                        onClearAll = onClearAll,
                        onChangeServer = onChangeServer,
                        onResetConnection = onResetConnection,
                        onOpenDiagnostics = onOpenDiagnostics,
                        modifier = Modifier
                            .fillMaxWidth()
                            .weight(1f).padding(contentPadding)
                            .padding(horizontal = TvCompactGeometry.gridSideInset),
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
                        // The last row's captions keep the grid's 12dp margin from the screen's bottom edge.
                        modifier = Modifier
                            .fillMaxWidth()
                            .weight(1f).padding(contentPadding).padding(bottom = TvCompactGeometry.gridSideInset),
                    )
                }
            }

            }
            if (browseQuery.open) TvBrowseQueryDialog(browseQuery.state, browseQuery.callbacks, focusRestorer,
                browseQuery.sessionKey, autoFocus = true)
            openPanel?.let { panel ->
                val libraryActions = if (panel == TvGridControlPanel.Library) {
                    HomeLibraryTab.entries.flatMap { type ->
                        val movies = type == HomeLibraryTab.Movies
                        val libraries = if (movies) movieLibraryInfos else seriesLibraryInfos
                        val cachedIds = if (movies) cachedMovieLibraryIds else cachedSeriesLibraryIds
                        val selectLibrary = if (movies) onSelectedMovieLibrary else onSelectedSeriesLibrary
                        libraries.map { library ->
                            val name = library.name.ifBlank { "Untitled library" }
                            val label = buildString {
                                append(name)
                                if (!name.equals(type.label, ignoreCase = true)) append(" · ${type.label}")
                                if (library.id !in cachedIds) append(" (not cached)")
                            }
                            TvActionPanelAction(
                                key = "${type.name}:library:${library.id}",
                                label = label,
                                role = if (type == tab && library.id == selectedId) TvActionRole.Primary else TvActionRole.Cache,
                                onSelect = { selectLibrary(library.id); onSelectedTab(type); openPanel = null },
                            )
                        }.ifEmpty {
                            listOf(TvActionPanelAction(
                                key = "${type.name}:empty",
                                label = "${type.label} (no libraries)",
                                role = if (type == tab) TvActionRole.Primary else TvActionRole.Cache,
                                onSelect = { onSelectedTab(type); openPanel = null },
                            ))
                        }
                    }
                } else emptyList()
                TvGridControlPanelOverlay(
                    panel = panel,
                    tab = tab,
                    libraryActions = libraryActions,
                    selectedId = selectedId,
                    selectedLibrary = selectedLibrary,
                    cards = cards,
                    fullCachedCount = fullCachedCount,
                    libraryFreshness = libraryFreshness,
                    retryAllLabel = retryAllLabel,
                    browseQuery = browseQuery,
                    focusRestorer = focusRestorer,
                    autoFocus = preferredSurface == panel.surfaceKey,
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

@Composable
internal fun TvBrowseHeader(
    actions: List<TvButtonAction>,
    focusRestorer: TvFocusRestorer,
    autoFocus: Boolean,
    toolbarEntry: FocusRequester,
    onMoveDown: () -> Boolean,
    countLabel: String = "",
) {
    val keys = actions.map { it.key }
    val requesters = remember(keys) { keys.associateWith { FocusRequester() } }
    val enabledKeys = actions.filter { it.enabled }.map { it.key }
    val restoredKey = enabledKeys.firstOrNull()?.let { fallback ->
        focusRestorer.restoreItem(TvGridFocusPolicy.SURFACE_TOP_CONTROLS, enabledKeys, fallback)
    }
    val focusAllowed = LocalTvFocusAllowed.current
    LaunchedEffect(focusAllowed, autoFocus, restoredKey, keys) {
        if (focusAllowed && autoFocus && restoredKey != null) runCatching { toolbarEntry.requestFocus() }
    }
    Column(Modifier.fillMaxWidth().zIndex(1f)) {
        BoxWithConstraints(Modifier.fillMaxWidth()) {
            val measurer = rememberTextMeasurer()
            val density = LocalDensity.current
            val style = tvCompactTextStyle(TvCompactTextRole.Control)
            val right = actions.filter { it.key != "library" }
            // Paddings round to whole pixels, so a label measured to the pixel can lose its last letters
            // (213 dpi showed "Vie / w", "Stat…"). A little slack keeps every label on its one line.
            val labelSlack = 2.dp
            val measured = right.map { action ->
                with(density) { measurer.measure(action.label, style, softWrap = false, maxLines = 1).size.width.toDp() } + labelSlack +
                    (if (action.key == "status-more") 28.dp else if (action.key.startsWith("browse-")) 78.dp else 56.dp)
            }
            val countWidth = with(density) { measurer.measure(countLabel, style, softWrap = false, maxLines = 1).size.width.toDp() } + labelSlack + 28.dp
            val layoutWidth = measured.take(2).maxOrNull() ?: 48.dp
            val equalMeasured = measured.mapIndexed { index, width -> if (index < 2) layoutWidth else width }
            val viewLabelWidth = with(density) { measurer.measure("View", style, softWrap = false, maxLines = 1).size.width.toDp() } + labelSlack + 28.dp
            val controlsWidth = (maxWidth - TvCompactGeometry.gridSideInset * 2).coerceAtLeast(0.dp)
            val iconOnly = equalMeasured.fold(0.dp) { sum, width -> sum + width } + countWidth + viewLabelWidth + 104.dp > controlsWidth
            val widths = if (iconOnly) right.map { 48.dp } else equalMeasured
            val libraryAction = actions.firstOrNull { it.key == "library" }
            val libraryLabelWidth = with(density) {
                measurer.measure(libraryAction?.label.orEmpty(), style.copy(fontWeight = FontWeight.SemiBold), softWrap = false, maxLines = 1).size.width.toDp()
            }
            // The cap is a ceiling, not a reserved block. Empty space belongs outside the picker.
            val desiredLibraryWidth = libraryLabelWidth + labelSlack + 14.dp + 8.dp + 28.dp
            val availableLibraryWidth = (controlsWidth - widths.fold(0.dp) { sum, width -> sum + width } - countWidth - (if (iconOnly) 0.dp else viewLabelWidth) - 8.dp).coerceAtLeast(48.dp)
            val libraryWidth = minOf(desiredLibraryWidth.coerceAtLeast(48.dp), 200.dp, availableLibraryWidth)
            Row(Modifier.fillMaxWidth().height(TvBrowseControlsHeight).zIndex(1f).tvHeaderRow(contextual = true)
                .padding(horizontal = TvCompactGeometry.gridSideInset)
                .testTag(FerrexQaTags.Tv.surface(TvGridFocusPolicy.SURFACE_TOP_CONTROLS))
                .onPreviewKeyEvent { event ->
                    event.type == KeyEventType.KeyDown && when (event.key) {
                        Key.DirectionDown -> onMoveDown()
                        else -> false
                    }
                }.focusGroup()) {
                libraryAction?.let { action ->
                    TvHeaderCell(action.label, action.onSelect, Modifier.width(libraryWidth).height(TvBrowseControlsHeight),
                        library = true, enabled = action.enabled,
                        focusRequester = if (action.key == restoredKey) toolbarEntry else requesters[action.key],
                        onFocused = { focusRestorer.record(TvGridFocusPolicy.SURFACE_TOP_CONTROLS, action.key) },
                        testTag = FerrexQaTags.Tv.action(TvGridFocusPolicy.SURFACE_TOP_CONTROLS, action.key))
                }
                Text(countLabel, Modifier.weight(1f).align(Alignment.CenterVertically).padding(horizontal = 14.dp),
                    style = style, color = ModernBrowseTheme.Muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                @Composable fun actionCell(index: Int, action: TvButtonAction) {
                    val icon = when (action.key) {
                        "browse-wide" -> "wide-layout"
                        "browse-posters" -> "poster-layout"
                        "catalog" -> "catalog"
                        "sort-filter" -> "sort-filter"
                        else -> if (iconOnly) "status" else null
                    }
                    TvHeaderCell(action.label, action.onSelect, Modifier.width(widths[index]).height(TvBrowseControlsHeight),
                        icon = icon, iconOnly = iconOnly, selected = action.selected, enabled = action.enabled,
                        layoutChoice = action.key.startsWith("browse-"), trailingDivider = !action.key.startsWith("browse-"),
                        focusRequester = if (action.key == restoredKey) toolbarEntry else requesters[action.key],
                        onFocused = { focusRestorer.record(TvGridFocusPolicy.SURFACE_TOP_CONTROLS, action.key) },
                        testTag = FerrexQaTags.Tv.action(TvGridFocusPolicy.SURFACE_TOP_CONTROLS, action.key))
                }
                Row(Modifier.background(Color(0xFF081116)).selectableGroup().drawWithContent {
                    drawContent()
                    val stroke = 1.dp.roundToPx().toFloat().coerceAtLeast(1f)
                    drawRect(Color(0xFF33434C), Offset.Zero, Size(stroke, size.height))
                    drawRect(Color(0xFF33434C), Offset(size.width - stroke, 0f), Size(stroke, size.height))
                }) {
                    if (!iconOnly) Text("View", Modifier.width(viewLabelWidth).align(Alignment.CenterVertically).padding(horizontal = 14.dp),
                        style = style, color = ModernBrowseTheme.Muted, maxLines = 1, softWrap = false)
                    right.take(2).forEachIndexed { index, action -> actionCell(index, action) }
                }
                right.drop(2).forEachIndexed { index, action -> actionCell(index + 2, action) }
            }
        }
    }
}

internal fun tvGridTopActions(
    onCatalog: (() -> Unit)?,
    selectedLibrary: LibraryInfo?,
    hasCards: Boolean,
    viewMode: BrowseViewMode,
    onViewModeChanged: (BrowseViewMode) -> Unit,
    onSortFilter: () -> Unit,
    onLibrary: () -> Unit,
    onStatus: () -> Unit,
): List<TvButtonAction> = listOfNotNull(
    TvButtonAction(
        key = "library",
        label = selectedLibrary?.name?.ifBlank { "Untitled library" } ?: "Choose library",
        role = TvActionRole.Primary,
        onSelect = onLibrary,
    ),
    TvButtonAction("browse-wide", "Wide", TvActionRole.Cache, selected = viewMode == BrowseViewMode.Wide) {
        if (viewMode != BrowseViewMode.Wide) onViewModeChanged(BrowseViewMode.Wide)
    },
    TvButtonAction("browse-posters", "Posters", TvActionRole.Cache, selected = viewMode == BrowseViewMode.Posters) {
        if (viewMode != BrowseViewMode.Posters) onViewModeChanged(BrowseViewMode.Posters)
    },
    onCatalog?.let { TvButtonAction("catalog", "Catalog", TvActionRole.Primary, onSelect = it) },
    TvButtonAction(
        key = "status-more",
        label = "Status",
        role = if (hasCards) TvActionRole.Cache else TvActionRole.Retry,
        onSelect = onStatus,
    ),
    TvButtonAction("sort-filter", "Sort & filter", TvActionRole.Cache, onSelect = onSortFilter),
)

@Composable
private fun TvGridEmptyState(
    tab: HomeLibraryTab,
    selectedId: String?,
    focusRestorer: TvFocusRestorer,
    autoFocus: Boolean,
    retryAllLabel: String,
    query: TvBrowseQueryPresentation,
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
        title = when {
            query.state.loading -> "Updating Browse…"
            query.state.error != null -> "Browse unavailable"
            query.currentOrder?.counts?.matched == 0 -> "No matching ${tab.label.lowercase()}"
            else -> "Browse results not ready"
        },
        supportingText = query.state.error ?: if (query.currentOrder?.counts?.matched == 0)
            "Try a different title or change your filters." else if (query.state.loading) "Loading your library results." else "Retry the selected library or inspect its status.",
        actions = if (query.state.loading) emptyList() else if (query.state.error == null && query.currentOrder?.counts?.matched == 0)
            listOf(TvActionPanelAction("edit-query", "Sort & filter", TvActionRole.Primary, onSelect = query.onOpen))
            else gridRecoveryActions(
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
    libraryActions: List<TvActionPanelAction>,
    selectedId: String?,
    selectedLibrary: LibraryInfo?,
    cards: List<LibraryMediaCard>,
    fullCachedCount: Int,
    libraryFreshness: LibraryFreshness,
    retryAllLabel: String,
    browseQuery: TvBrowseQueryPresentation,
    focusRestorer: TvFocusRestorer,
    autoFocus: Boolean,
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
        TvGridControlPanel.Library -> {
            title = "Choose library"
            supportingText = ""
            actions = libraryActions + closeAction
        }
        TvGridControlPanel.StatusMore -> {
            title = "Grid status and recovery"
            supportingText = gridStatusSupportingText(
                tab = tab,
                selectedLibrary = selectedLibrary,
                visibleCount = cards.size,
                fullCachedCount = fullCachedCount,
                libraryFreshness = libraryFreshness,
                browseQuery = browseQuery,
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

    TvScaledDialog(onDismissRequest = onClose, properties = DialogProperties(usePlatformDefaultWidth = false)) {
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
    browseQuery: TvBrowseQueryPresentation,
): String = buildList {
    val cacheStatus = LibraryBrowseModels.libraryStatusCopy(libraryFreshness)
    add("${selectedLibrary?.name ?: "Selected ${tab.label.lowercase()} library"}: $visibleCount displayed • $fullCachedCount cached.")
    val order = browseQuery.currentOrder
    add(when {
        browseQuery.state.loading -> "Updating the query; requested controls are not applied yet."
        browseQuery.state.error != null -> browseQuery.state.error!!
        order == null -> "Browse needs a current admitted library response."
        else -> "${order.counts.matched} of ${order.counts.total} match the applied query. ${order.query.sort.tvLabel(order.library.kind)}, ${order.query.direction.name.lowercase()}."
    })
    add("${cacheStatus.title}: ${cacheStatus.detail}")
}.joinToString(separator = "\n")

@OptIn(ExperimentalFoundationApi::class)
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
    val index = remember(cards) { TvBrowseGridIndex(cards) }
    val currentOnPlay by rememberUpdatedState(onPlay)
    val currentPlayable by rememberUpdatedState(playable)
    // Focus history changes on every D-pad move. Only this derived value reads it, so the grid body
    // and its composed cells do not recompose unless the resolved entry target itself changes.
    val restoredKeyState = remember(index, viewMode, focusRestorer) {
        derivedStateOf {
            tvBrowseEntryTarget(index, focusRestorer.restorationState, focusRestorer.screen, viewMode) {
                currentOnPlay != null && currentPlayable(it)
            }
        }
    }
    val focusAllowed = LocalTvFocusAllowed.current
    val lifetime = remember(index, scope, focusRestorer, viewMode) { TvGridCompositionLifetime() }
    val currentLifetime = rememberUpdatedState(lifetime)
    val currentAllowed = rememberUpdatedState(focusAllowed)
    val registry = remember(lifetime) { TvComposedGridFocus() }
    DisposableEffect(lifetime) { onDispose { lifetime.attached = false } }
    // One guard instance per lifetime: cell callbacks capture a stable value and stay memoized.
    val current: () -> Boolean = remember(lifetime) {
        { lifetime.attached && currentLifetime.value === lifetime && currentAllowed.value }
    }
    RestoreDerivedGridFocus(registry, gridState, focusAllowed, autoFocus, restoredKeyState, { index.indexForAction(it) }, focusRestorer)
    ObserveComposedGridFocus(registry, index.items.size, index)
    // The lazy grid still owns directional focus search and offscreen composition.
    // Positioning is resolved once from the actual focused row after it attaches.
    var focusedIndex by remember(lifetime) { mutableStateOf<Int?>(null) }
    val scrollScope = rememberCoroutineScope()
    BoxWithConstraints(modifier.fillMaxWidth()) {
        val availableWidth = (maxWidth - TvCompactGeometry.gridSideInset * 2).coerceAtLeast(0.dp)
        val columns = if (wide) tvWideColumns(availableWidth) else tvPosterColumns(availableWidth)
        val density = LocalDensity.current
        val gap = TvCompactGeometry.gridGap
        val cellWidth = ((availableWidth - gap * (columns - 1)) / columns).coerceAtLeast(1.dp)
        val caption = tvDenseCaptionHeight(density, LocalTvUiScale.current)
        val compactReading = with(density) { 69.sp.toDp() } + 54.dp
        val richReading = compactReading + with(density) { 62.sp.toDp() } + 16.dp
        val geometry = with(density) {
            if (wide) tvGridRowWindow(maxHeight.roundToPx(), gap.roundToPx(),
                (cellWidth * (9f / 16f) + richReading).roundToPx(), (compactReading + 48.dp).roundToPx())
            else tvPosterGridRowWindow(maxHeight.roundToPx(), gap.roundToPx(), cellWidth.roundToPx(), caption.roundToPx())
        }
        val cardHeight = with(density) { geometry.rowHeight.toDp() }
        val compactWide = cardHeight < richReading + 64.dp
        val wideReading = if (compactWide) compactReading else richReading
        val artworkHeight = (cellWidth * (9f / 16f)).coerceAtMost((cardHeight - wideReading).coerceAtLeast(1.dp))
        val windowHeight = with(density) { geometry.height.toDp() }
        val focusedRow = focusedIndex?.div(columns)
        LaunchedEffect(gridState, focusedRow, geometry, columns, index.items.size, focusAllowed) {
            if (!focusAllowed || focusedRow == null) return@LaunchedEffect
            val current = gridState.firstVisibleItemIndex / columns
            val totalRows = (index.items.size + columns - 1) / columns
            val first = geometry.firstRow(focusedRow, current, totalRows)
            if (first != current || gridState.firstVisibleItemScrollOffset != 0) {
                gridState.scrollToItem(first * columns)
            }
        }
        CompositionLocalProvider(LocalBringIntoViewSpec provides TvRowOwnedScroll) {
            LazyVerticalGrid(
                columns = GridCells.Fixed(columns),
                state = gridState,
                modifier = Modifier
                    .fillMaxWidth()
                    .height(windowHeight)
                    .tvCompactFocusViewport()
                    .onPreviewKeyEvent { event ->
                        val topRow = (focusedIndex ?: -1) in 0 until columns
                        if (event.type != KeyEventType.KeyDown || event.key != Key.DirectionUp || !topRow) {
                            false
                        } else if (gridState.canScrollBackward) {
                            scrollScope.launch { gridState.scrollToItem(0) }
                            true
                        } else {
                            onMoveUp?.invoke() ?: false
                        }
                    }
                    .testTag(FerrexQaTags.Tv.surface(TvGridFocusPolicy.SURFACE_CARDS)),
                // Browse owns its breathing room; headers and horizontal carousels stay edge-to-edge.
                contentPadding = PaddingValues(horizontal = TvCompactGeometry.gridSideInset),
                horizontalArrangement = Arrangement.spacedBy(TvCompactGeometry.gridGap),
                verticalArrangement = Arrangement.spacedBy(TvCompactGeometry.gridGap),
            ) {
                items(index.items.size, key = { index.items[it].second.focusKey }) { position ->
                    val (card, identity) = index.items[position]
                    fun record(target: String) {
                        if (current()) {
                            focusedIndex = position
                            focusRestorer.record(TvGridFocusPolicy.SURFACE_CARDS, target)
                        }
                    }
                    val itemKey = identity.renderKey
                    // A target move flips only the old and new cells; the entry requester stays attached to
                    // the restored cell, which toolbar onMoveDown requests directly.
                    val isEntry by remember(restoredKeyState, itemKey) { derivedStateOf { restoredKeyState.value == itemKey } }
                    val requester = rememberComposedGridRequester(registry, itemKey, true, entryFocusRequester.takeIf { isEntry })
                    // LibraryMediaCard is a value; one projection per card keeps the cell's entry param equal.
                    val entry = remember(card) { card.toPosterEntry() }
                    if (wide) {
                        val playKey = "$itemKey:play"
                        val canPlay = onPlay != null && playable(card)
                        val isPlayEntry by remember(restoredKeyState, playKey) { derivedStateOf { restoredKeyState.value == playKey } }
                        val playRequester = rememberComposedGridRequester(registry, playKey, canPlay, entryFocusRequester.takeIf { isPlayEntry })
                        // Metadata and artwork are projected only for composed cells. Browse keeps its
                        // typed route: this pure presentation never invokes a collection resolver.
                        // presentation(card) reads live cache state, so it is evaluated, not remembered.
                        TvCollectionWideCard(
                            card = entry,
                            presentation = presentation(card),
                            posterResolution = imageResolutions.posterResolution(entry),
                            backdropResolution = imageResolutions.backdropResolution(entry),
                            imageLoader = imageLoader,
                            scope = scope,
                            detailsRequester = requester,
                            playRequester = playRequester,
                            onDetailsFocused = { record(itemKey) },
                            onPlayFocused = { record(playKey) },
                            onDetails = { if (current()) onSelect(card) },
                            onPlay = onPlay?.takeIf { canPlay }?.let { play -> { if (current()) play(card) } },
                            detailsTag = FerrexQaTags.Tv.poster(TvGridFocusPolicy.SURFACE_CARDS, itemKey),
                            playTag = FerrexQaTags.Tv.action(TvGridFocusPolicy.SURFACE_CARDS, playKey),
                            modifier = Modifier.fillMaxWidth().height(cardHeight),
                            playLabel = playLabel(card),
                            artworkHeight = artworkHeight,
                            compactMetadata = compactWide,
                            semanticTitle = identity.semanticLabel(card.title),
                        )
                    } else TvPosterCard(
                        entry = entry,
                        posterResolution = imageResolutions.posterResolution(entry),
                        backdropResolution = imageResolutions.backdropResolution(entry),
                        imageLoader = imageLoader,
                        scope = scope,
                        focusRequester = requester,
                        semanticLabel = identity.semanticLabel(card.title),
                        onFocused = { record(itemKey) },
                        onSelect = { if (current()) onSelect(card) },
                        modifier = Modifier.fillMaxWidth().height(cardHeight),
                        artworkWidth = ((cardHeight - caption).coerceAtLeast(1.dp) / 1.5f),
                        density = TvPosterCardDensity.DenseGrid,
                        testTag = FerrexQaTags.Tv.poster(TvGridFocusPolicy.SURFACE_CARDS, itemKey),
                    )
                }
            }
        }
    }
}

/**
 * The cards-surface entry target: the remembered card action when it is still admitted, otherwise
 * the first card, using Wide ':play' when that card can play. Toolbar D-pad down and grid entry
 * restoration both land here; a pending entry reads its captured history via [restoration].
 */
internal fun tvBrowseEntryTarget(
    index: TvBrowseGridIndex,
    restoration: TvFocusRestoreState,
    screen: String,
    viewMode: BrowseViewMode,
    canPlay: (LibraryMediaCard) -> Boolean,
): String? = index.focusTarget(restoration.rememberedTarget(screen, TvGridFocusPolicy.SURFACE_CARDS)?.item, viewMode, canPlay)
