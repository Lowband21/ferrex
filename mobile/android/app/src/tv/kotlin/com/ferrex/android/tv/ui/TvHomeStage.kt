package com.ferrex.android.tv.ui

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexStatusAction
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.gestures.LocalBringIntoViewSpec
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.runtime.remember
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.home.*
import com.ferrex.android.core.browse.LibraryBrowseModels
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.CachedMovieLibrary
import com.ferrex.android.core.library.CachedSeriesLibrary
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.theaterplate.TheaterPlateViewport
import com.ferrex.android.core.tvfocus.TvHomeFocusPolicy
import com.ferrex.android.core.watch.ContinueWatchingState
import com.ferrex.android.core.watch.ContinueWatchingStatus
import com.ferrex.android.tv.ui.foundation.TvActionPanelAction
import com.ferrex.android.tv.ui.foundation.TvActionRole
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.ui.components.pageDepth
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theaterplate.FerrexStageSurface
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceTone
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceVariant
import com.ferrex.android.ui.theaterplate.rememberTheaterPlateResolvedBackdropState
import com.ferrex.android.ui.theaterplate.toTheaterPlateBackdropAdaptation
import com.ferrex.android.ui.theme.FerrexDesignTokens

private val tvHomeTheaterPlateViewport = TheaterPlateViewport.of(1920, 1080)

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun TvHomeContent(
    state: SignedInSession,
    repositoryState: LibraryRepositoryState?,
    homeFeature: HomeFeatureState? = null,
    // Explicit design-story inputs only; production TvHomeScreen always supplies homeFeature.
    continueState: ContinueWatchingState = ContinueWatchingState(),
    shelves: List<com.ferrex.android.core.browse.HomeShelf> = emptyList(),
    movieLibraryInfos: List<LibraryInfo>,
    seriesLibraryInfos: List<LibraryInfo>,
    movieLibraries: List<CachedMovieLibrary>,
    seriesLibraries: List<CachedSeriesLibrary>,
    selectedTab: HomeLibraryTab,
    onSelectedTab: (HomeLibraryTab) -> Unit,
    selectedMovieLibraryId: String?,
    selectedSeriesLibraryId: String?,
    selectedMovieInfo: LibraryInfo?,
    selectedSeriesInfo: LibraryInfo?,
    onSelectedMovieLibrary: (String) -> Unit,
    onSelectedSeriesLibrary: (String) -> Unit,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    focusRestorer: TvFocusRestorer,
    searchAvailable: Boolean,
    playbackNotice: String?,
    connectionStatus: AuthenticatedConnectionUi,
    onRetryContinueWatching: () -> Unit,
    onRetryConnection: () -> Unit,
    onOpenSearch: () -> Unit,
    onOpenCollections: (() -> Unit)? = null,
    onOpenGrid: (HomeLibraryTab) -> Unit,
    onOpenDetail: (MediaRouteArgs) -> Unit,
    onSelectHome: ((String, String) -> Unit)? = null,
    onRetryLibraries: () -> Unit,
    onSyncSelected: () -> Unit,
    onClearSelected: () -> Unit,
    onClearAll: () -> Unit,
    onSignOut: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
    contentPadding: PaddingValues = TvCompactGeometry.contentPadding,
    homeActions: HomePresentationActions? = null,
    scrollState: androidx.compose.foundation.ScrollState = rememberScrollState(),
    railStates: MutableMap<String, androidx.compose.foundation.lazy.LazyListState> = rememberTvHomeRailStates(scope),
    onFocusHeader: (() -> Boolean)? = null,
    channelRows: Map<String, com.ferrex.android.tv.ui.channels.TvHomeChannelsRowBinding> = emptyMap(),
    homeHeaderKeys: List<String> = emptyList(),
    /** Shelves per Home window: the TV's rows-on-Home choice. */
    rows: Int = TvRowDensity.DefaultRows,
    placedLibraries: com.ferrex.android.ui.home.PersonalLibraries? = null,
    onPlacedTitle: (com.ferrex.connectivity.CatalogTitle, Boolean) -> Unit = { _, _ -> },
) {
    val renderedHome = homeFeature ?: previewHomeRows(continueState, shelves)
    // Rail moves record focus on every D-pad step; only a change of focused surface affects Home's
    // preferred surface, so derive that instead of recomposing every row on each move.
    val last = remember(focusRestorer) {
        androidx.compose.runtime.derivedStateOf { focusRestorer.restorationState.lastTarget(focusRestorer.screen)?.surface }
    }.value
    val statusVisible = renderedHome.rows.isEmpty()
    if (connectionStatus.showNotice) {
        FerrexFeedback(connectionStatus.title, connectionStatus.message, FeedbackKind.WarningToast,
            action = if (connectionStatus.retryEnabled) FerrexStatusAction(connectionStatus.retryLabel, onClick = onRetryConnection) else null)
    }
    playbackNotice?.let { FerrexFeedback("Playback", it) }
    if (!statusVisible && renderedHome.status != HomeStatus.Ready) {
        if (renderedHome.status in listOf(HomeStatus.Idle, HomeStatus.Loading, HomeStatus.Unbound)) {
            FerrexFeedback(renderedHome.title, kind = FeedbackKind.Progress)
        } else FerrexFeedback(renderedHome.title, renderedHome.message, FeedbackKind.WarningToast,
            action = FerrexStatusAction("Retry", onClick = onRetryContinueWatching))
    }
    val resume = renderedHome.rows.firstOrNull { it.kind == HomeRowKind.ContinueWatching }
    if (resume != null && resume.items.isNotEmpty()) {
        val issue = when (val status = resume.continueState.status) {
            is ContinueWatchingStatus.StaleOffline -> "Showing cached items. " + status.message
            is ContinueWatchingStatus.ErrorRetryable -> status.message
            else -> null
        }
        if (issue != null && !connectionStatus.visible) FerrexFeedback("Continue Watching", issue, FeedbackKind.WarningToast,
            action = FerrexStatusAction("Refresh", onClick = onRetryContinueWatching))
    }
    val channelSurfaces = renderedHome.rows.filter { row -> channelRows[row.key]?.let {
        com.ferrex.android.tv.ui.channels.tvHomeChannelFocusKeys(it).isNotEmpty() } == true }.map { it.surfaceKey }.toSet()
    val preferred = tvHomePreferredSurface(renderedHome, last,
        channelSurfaces, headerAvailable = homeHeaderKeys.isNotEmpty())
    val focusAllowed = com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed.current
    androidx.compose.runtime.LaunchedEffect(preferred, focusAllowed) {
        if (focusAllowed && preferred == null) onFocusHeader?.invoke()
    }
    val sharedBackground = com.ferrex.android.core.appearance.LocalSelectedBackground.current
    com.ferrex.android.ui.theme.ModernBrowseTypography {
    TvFullScreenSurface(paintBackground = !sharedBackground, contentPadding = contentPadding,
        allowCompactFocusOverflow = sharedBackground) {
        val sections = buildList {
            if (statusVisible) add("home-service-status")
            addAll(renderedHome.rows.map { it.surfaceKey })
        }
        val admittedShelves = buildSet {
            if (statusVisible) add("home-service-status")
            renderedHome.rows.forEach { row ->
                // Only rows with a focus target: a row's header takes no focus, so a row with no cards is passive.
                if (row.surfaceKey in channelSurfaces || row.items.isNotEmpty() || row.catalog.isNotEmpty() ||
                    row.kind == HomeRowKind.ContinueWatching &&
                    (row.continueState.status == ContinueWatchingStatus.Empty ||
                        row.continueState.status is ContinueWatchingStatus.ErrorRetryable)
                ) add(row.surfaceKey)
            }
        }
        val focusedSection = last?.takeIf { it in sections }
        TvHomeViewport(sections, focusedSection, sections.firstOrNull { it in admittedShelves },
            scrollState, focusAllowed, onFocusHeader, rows) { shelfLayout ->
            if (statusVisible) TvHomeViewportSection("home-service-status", shelfLayout, pitchAligned = false) {
                TvCompactActionPanel(title = renderedHome.title, supportingText = renderedHome.message,
                    modifier = Modifier.padding(TvCompactGeometry.homeLabelPadding),
                    actions = listOf(TvActionPanelAction("retry-home", "Retry", TvActionRole.Retry, onSelect = onRetryContinueWatching)),
                    focusRestorer = focusRestorer, surfaceKey = "home-service-status", autoFocus = preferred == "home-service-status")
            }
            renderedHome.rows.forEach { row -> key(row.key) {
                // Rows of posters and Continue Watching (whose empty and error panels fill its slot) span
                // whole pitches. The Channels row keeps its own, taller geometry, and a shelf with no items
                // is only its header line, so both keep their own height as before rows.
                val channelsRow = row.kind == HomeRowKind.Channels && channelRows[row.key] != null
                val pitchAligned = !channelsRow && (row.kind == HomeRowKind.ContinueWatching || row.items.isNotEmpty() || row.catalog.isNotEmpty())
                TvHomeViewportSection(row.surfaceKey, shelfLayout, pitchAligned = pitchAligned) {
                    val onDetails: (TvPosterEntry) -> Unit = { entry ->
                        when {
                            homeActions != null -> homeActions.onDetails(row.key, entry.stableKey)
                            onSelectHome != null -> onSelectHome(row.key, entry.stableKey)
                            else -> entry.route?.let(onOpenDetail)
                        }
                    }
                    val links: ((TvPosterEntry) -> Unit)? = homeActions?.onConnections?.let { open ->
                        { entry: TvPosterEntry ->
                            if (entry.route != null) open(row.key, entry.stableKey, entry.route)
                        }
                    }
                    val channelBinding = channelRows[row.key]
                    if (row.kind == HomeRowKind.Channels && channelBinding != null) {
                        com.ferrex.android.tv.ui.channels.TvHomeChannelsRow(row.key, row.title, channelBinding,
                            imageResolutions, imageLoader, scope, focusRestorer, preferred == row.surfaceKey,
                            row.subtitle.takeIf { row.state == HomeRowState.Unavailable })
                    } else if (row.kind == HomeRowKind.ContinueWatching) {
                        // Pure projection of the row items and action availability; equal inputs keep one list instance.
                        val entries = remember(row.items, channelBinding) { tvHomeContinueEntries(row, channelBinding) }
                        val ordinary = row.continueState
                        val continueState = if (channelBinding?.channelIds?.isNotEmpty() == true &&
                            (ordinary.status == ContinueWatchingStatus.Empty || ordinary.status is ContinueWatchingStatus.Fresh))
                            ordinary.copy(status = ContinueWatchingStatus.Fresh(entries.size)) else ordinary
                        ContinueWatchingSection(continueState, entries, imageResolutions, imageLoader, scope,
                            focusRestorer, preferred == row.surfaceKey, onRetryContinueWatching, { entry ->
                                val id = entry.channelId
                                if (id != null && channelBinding != null) {
                                    val play = channelBinding.actions[id]?.play?.enabled == true
                                    com.ferrex.android.tv.ui.channels.tvHomeActivateChannel(channelBinding, id, play)
                                } else onDetails(entry)
                            }, enabled = { entry -> entry.channelId?.let { id ->
                                channelBinding?.isCurrent?.invoke() == true && (channelBinding.actions[id]?.play?.enabled == true ||
                                    channelBinding.actions[id]?.onOpen != null)
                            } ?: true }, listState = channelBinding?.listState ?: railStates.getOrPut(row.key) { androidx.compose.foundation.lazy.LazyListState() },
                            onBrowse = { onOpenGrid(selectedTab) }, rowTitle = row.title,
                            onConnections = links,
                            onRemoteKey = { entry, event ->
                                val play = when (event.keyCode) {
                                    android.view.KeyEvent.KEYCODE_INFO -> false
                                    android.view.KeyEvent.KEYCODE_MEDIA_PLAY, android.view.KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE -> true
                                    else -> null
                                }
                                play != null && tvResumeRemoteAction(row, entry, channelBinding, homeActions, play, onDetails,
                                    dispatch = event.action == android.view.KeyEvent.ACTION_DOWN && event.repeatCount == 0)
                            })
                    } else {
                        // Only the actual collection destination can expose See all; no fixture route is promoted.
                        TvShelfSection(row, imageResolutions, imageLoader, scope, focusRestorer,
                            preferred == row.surfaceKey, onDetails, onConnections = links,
                            placedLibraries = placedLibraries, onPlacedTitle = onPlacedTitle,
                            onSeeAll = homeActions?.onOpenRow?.takeIf { row.destination is HomeRowDestination.Collection }
                                ?.let { openRow -> { openRow(row.key) } },
                            listState = railStates.getOrPut(row.key) { androidx.compose.foundation.lazy.LazyListState() })
                    }
                }
            } }
        }
    }
    }
}

/** Home row geometry for the current viewport; null outside the Home viewport. */
internal val LocalTvRowMetrics = staticCompositionLocalOf<TvRowMetrics?> { null }
private val LocalFirstShelf = staticCompositionLocalOf<Pair<String, FocusRequester>?> { null }

/** Lays a section out on whole pitches (content top-aligned), so no window ends inside a shelf. */
internal fun Modifier.tvSnapToPitches(metrics: TvRowMetrics): Modifier = layout { measurable, constraints ->
    val placeable = measurable.measure(constraints.copy(minHeight = 0, maxHeight = Constraints.Infinity))
    val height = metrics.sectionHeight(metrics.sectionPitches(placeable.height))
    layout(placeable.width, height) { placeable.place(0, 0) }
}

internal class TvHomeShelfLayout(private val scroll: ScrollState) {
    private val sizes = mutableStateMapOf<String, Int>()
    private var geometry: ShelfGeometry? = null
    private var entryOffset: Int? = scroll.value
    var focused: String? = null
        private set
    var pendingStart by mutableStateOf<Int?>(null)
        private set
    private var revealingStart = false

    data class ShelfGeometry(
        val keys: List<String>,
        val edges: List<Int>,
        val capacity: Int,
        val firstFocusable: String?,
        val focusAllowed: Boolean,
    )

    fun measure(key: String, height: Int) { sizes[key] = height }

    fun edges(keys: List<String>, metrics: TvRowMetrics): List<Int>? = metrics.homeEdges(keys, sizes)

    fun bind(next: ShelfGeometry?) {
        if (geometry == next) return
        geometry = next
        if (next?.focusAllowed != true) {
            pendingStart = null
        } else if (!revealingStart) {
            revealFocusedShelf()
        }
    }

    fun focus(key: String, hasFocus: Boolean) {
        if (hasFocus) {
            if (focused == key) return
            focused = key
            revealingStart = false
            revealFocusedShelf()
        } else if (focused == key) {
            focused = null
            pendingStart = null
        }
    }

    private fun revealFocusedShelf() {
        val layout = geometry?.takeIf { it.focusAllowed } ?: return
        val index = layout.keys.indexOf(focused)
        if (index < 0) return
        val offset = if (focused == layout.firstFocusable && layout.edges[index + 1] <= layout.capacity) {
            0
        } else {
            tvShelfStart(layout.edges, index, entryOffset ?: scroll.value, layout.capacity) ?: layout.edges[index]
        }
        entryOffset = null
        moveTo(offset)
    }

    /**
     * Brings a window that stopped off a section edge back to one: a restored place saved at another
     * row count, or sections above it that changed height. Moves already under way are left alone.
     */
    fun keepOnEdge() {
        val layout = geometry?.takeIf { it.focusAllowed } ?: return
        if (pendingStart != null || scroll.value in layout.edges) return
        // Never past the last full window, so a late place still fills the screen at the end of Home.
        val lastFull = layout.edges.firstOrNull { layout.edges.last() - it <= layout.capacity } ?: 0
        val from = minOf(scroll.value, lastFull)
        if (focused in layout.keys) {
            entryOffset = from
            revealFocusedShelf()
        } else {
            moveTo(layout.edges.last { it <= from })
        }
    }

    fun revealStart() {
        revealingStart = true
        moveTo(0)
    }

    private fun moveTo(offset: Int) {
        pendingStart = offset
        settle()
    }

    fun settle() {
        val offset = pendingStart ?: return
        // The previous clip can have a smaller maximum. Retry only after the
        // native viewport has laid out with the destination window's height.
        if (offset > scroll.maxValue) return
        scroll.dispatchRawDelta((offset - scroll.value).toFloat())
        if (scroll.value == offset) pendingStart = null
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun TvHomeViewport(
    sections: List<String>,
    focused: String?,
    firstFocusable: String?,
    scroll: ScrollState,
    focusAllowed: Boolean,
    onFocusHeader: (() -> Boolean)? = null,
    rows: Int = TvRowDensity.DefaultRows,
    content: @Composable (TvHomeShelfLayout) -> Unit,
) {
    // Section sizes measured at another row count are stale.
    val shelfLayout = remember(scroll, rows) { TvHomeShelfLayout(scroll) }
    val current = shelfLayout.pendingStart ?: scroll.value
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val density = LocalDensity.current
        val capacity = with(density) { maxHeight.roundToPx() }.coerceAtLeast(1)
        // Whole-pixel rows: every section spans whole pitches, so each window ends on a shelf edge.
        val metrics = remember(capacity, density.density, density.fontScale, rows) {
            tvRowMetrics(capacity, density.density, density.fontScale, rows)
        }
        val gap = metrics.gap
        // The insets sit outside the scroll, so every window has the first window's margins.
        val window = metrics.window
        val topPadding = with(density) { metrics.top.toDp() }
        val edges = shelfLayout.edges(sections, metrics)
        // Allow the last shelf's top to be reached even while the previous
        // window is taller. The visible window still ends at the shelf edge.
        val tail = edges?.takeIf { it.size > 1 }?.let {
            (window - (it.last() - it[it.lastIndex - 1])).coerceAtLeast(0)
        } ?: 0
        val scrollPadding = with(density) { (gap + tail).toDp() }
        val end = edges?.takeIf { current in it }?.let { tvShelfWindowEnd(it, current, window) }
        val height = with(density) { (end?.minus(current) ?: window).toDp() }
        SideEffect {
            shelfLayout.bind(edges?.let {
                TvHomeShelfLayout.ShelfGeometry(sections, it, window, firstFocusable, focusAllowed)
            })
            // The viewport reads the scroll offset, so this runs after every scroll change too.
            shelfLayout.keepOnEdge()
        }
        // Every shelf remains composed when it scrolls out of view. Asking
        // the whole column for focus can take us back to a lower shelf.
        val first = remember(firstFocusable) { firstFocusable?.let { it to FocusRequester() } }
        CompositionLocalProvider(
            LocalBringIntoViewSpec provides TvRowOwnedScroll,
            LocalTvRowMetrics provides metrics,
            LocalFirstShelf provides first,
        ) {
            Column(
                Modifier.fillMaxWidth().padding(top = topPadding).height(height)
                    .onGloballyPositioned { shelfLayout.settle() }
                    .tvPageTop(shelfLayout to window, {
                        snapshotFlow { pageDepth(scroll.value.toFloat(), window) }
                    }, target = first?.second) {
                        shelfLayout.revealStart()
                    }
                    .verticalScroll(scroll)
                    .onPreviewKeyEvent { event ->
                        val shelf = shelfLayout.focused ?: focused
                        val target = sections.indexOf(shelf)
                        if (!focusAllowed || event.type != KeyEventType.KeyDown || event.key != Key.DirectionUp ||
                            shelf == null || shelf != firstFocusable
                        ) {
                            false
                        } else if (scroll.value > 0) {
                            shelfLayout.revealStart()
                            true
                        } else if (edges != null && target >= 0 &&
                            edges[target + 1] > (tvShelfWindowEnd(edges, 0, window) ?: window)
                        ) {
                            // The top may contain a passive section and no
                            // focus target. Route the next Up to the header.
                            onFocusHeader?.invoke() ?: false
                        } else {
                            false
                        }
                    }
                    .padding(bottom = scrollPadding),
                verticalArrangement = Arrangement.spacedBy(with(density) { gap.toDp() }),
            ) {
                content(shelfLayout)
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun TvHomeViewportSection(
    key: String,
    layout: TvHomeShelfLayout,
    // Shelves span whole pitches. Notices and status panels keep their own height, as before rows,
    // so a one-line notice never leaves a shelf-sized hole; windows past them align to shelves again.
    pitchAligned: Boolean = true,
    content: @Composable () -> Unit,
) {
    val metrics = LocalTvRowMetrics.current
    val first = LocalFirstShelf.current
    Column(
        Modifier.fillMaxWidth()
            .onSizeChanged { layout.measure(key, it.height) }
            .then(if (metrics != null && pitchAligned) Modifier.tvSnapToPitches(metrics) else Modifier)
            .then(if (first != null && first.first == key) Modifier.focusRequester(first.second) else Modifier)
            .onFocusChanged { layout.focus(key, it.hasFocus) }
            .focusGroup(),
        verticalArrangement = Arrangement.spacedBy(metrics?.headingGap?.tvPx() ?: TvCompactGeometry.homeHeadingGap),
    ) {
        CompositionLocalProvider(LocalBringIntoViewSpec provides TvDefaultFocusScroll) {
            content()
        }
    }
}

@Composable
private fun TvHomeAccountLine(
    userCopy: String,
    serverCopy: String,
    connectionCopy: String,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .testTag(FerrexQaTags.Tv.surface("home-account-line")),
        horizontalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Xl),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        TvCompactText(userCopy, TvCompactTextRole.Metadata, Modifier.weight(1f), maxLines = 1)
        TvCompactText("$connectionCopy • $serverCopy", TvCompactTextRole.Metadata, Modifier.weight(2f), maxLines = 1)
    }
}

@Composable
private fun TvHomeStatusSlab(
    title: String,
    body: String,
    tone: FerrexStageSurfaceTone,
    tagKey: String,
) {
    FerrexStageSurface(
        variant = FerrexStageSurfaceVariant.StatusSlab,
        density = FerrexStageDensityFamily.Compact,
        tone = tone,
        modifier = Modifier.fillMaxWidth(),
        contentDescription = title,
        testTag = FerrexQaTags.Tv.surface(tagKey),
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Xs)) {
            TvCompactText(title, TvCompactTextRole.Section)
            TvCompactText(body)
        }
    }
}

@Composable
private fun TvShelfStatusLine(text: String) {
    TvCompactText(text, TvCompactTextRole.Metadata)
}

@Composable
internal fun ContinueWatchingSection(
    continueState: ContinueWatchingState,
    entries: List<TvPosterEntry>,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    focusRestorer: TvFocusRestorer,
    autoFocus: Boolean,
    onRetry: () -> Unit,
    onSelect: (TvPosterEntry) -> Unit,
    onConnections: ((TvPosterEntry) -> Unit)? = null,
    listState: androidx.compose.foundation.lazy.LazyListState = androidx.compose.foundation.lazy.rememberLazyListState(),
    onBrowse: (() -> Unit)? = null,
    enabled: (TvPosterEntry) -> Boolean = { true },
    rowTitle: String = "Continue Watching",
    onRemoteKey: ((TvPosterEntry, android.view.KeyEvent) -> Boolean)? = null,
) {
    // At 4 rows the card keeps one line, so the focused card's full line moves to the header.
    val lineTier = LocalTvRowMetrics.current?.density?.resumeReading == TvResumeReading.Line
    var focusedEntry by remember { mutableStateOf<TvPosterEntry?>(null) }
    val focusedLine = focusedEntry?.takeIf { lineTier }?.let { entry ->
        entry.title to listOfNotNull(entry.subtitle, entry.tertiary).filter { it.isNotBlank() }.joinToString(" · ")
    }
    Column(verticalArrangement = Arrangement.spacedBy(LocalTvRowMetrics.current?.headingGap?.tvPx() ?: TvCompactGeometry.homeHeadingGap)) {
        TvHomeRowHeader(rowTitle, focusedLine)
        if (entries.isEmpty() && continueState.status !is ContinueWatchingStatus.Fresh) {
            Column(Modifier.padding(TvCompactGeometry.homeLabelPadding)) {
                when (val status = continueState.status) {
                    ContinueWatchingStatus.Idle,
                    ContinueWatchingStatus.Loading -> TvStateCopy(
                        title = "Loading Continue Watching",
                        body = "Your next watch is on its way.",
                        loading = status == ContinueWatchingStatus.Loading,
                        compact = true,
                    )
                    ContinueWatchingStatus.Empty -> TvCompactActionPanel(
                        title = "Nothing in progress",
                        supportingText = "Start playback on a movie or episode and it will appear here.",
                        actions = listOfNotNull(
                            onBrowse?.let { TvActionPanelAction("browse", "Browse library", TvActionRole.Primary, onSelect = it) },
                            TvActionPanelAction("retry-continue", "Refresh", TvActionRole.Retry, onSelect = onRetry),
                        ),
                        focusRestorer = focusRestorer,
                        surfaceKey = TvHomeFocusPolicy.SURFACE_CONTINUE_WATCHING,
                        autoFocus = autoFocus,
                    )
                    is ContinueWatchingStatus.ErrorRetryable -> TvCompactActionPanel(
                        title = "Continue Watching unavailable",
                        supportingText = status.message,
                        actions = listOf(
                            TvActionPanelAction("retry-continue", "Retry", TvActionRole.Retry, onSelect = onRetry),
                        ),
                        focusRestorer = focusRestorer,
                        surfaceKey = TvHomeFocusPolicy.SURFACE_CONTINUE_WATCHING,
                        autoFocus = autoFocus,
                    )
                    is ContinueWatchingStatus.StaleOffline -> TvShelfStatusLine(
                        "Stale/offline • showing ${status.itemCount} cached item(s): ${status.message}",
                    )
                    is ContinueWatchingStatus.Fresh -> Unit
                }
            }
        }
        if (entries.isNotEmpty()) {
            TvPosterRow(
                title = null,
                supportingText = "",
                entries = entries,
                imageResolutions = imageResolutions,
                imageLoader = imageLoader,
                scope = scope,
                focusRestorer = focusRestorer,
                surfaceKey = TvHomeFocusPolicy.SURFACE_CONTINUE_WATCHING,
                autoFocus = autoFocus,
                onSelect = onSelect,
                wide = true,
                onRemoteKey = onRemoteKey,
                onConnections = onConnections,
                listState = listState,
                enabled = enabled,
                onFocusedEntry = if (lineTier) ({ focusedEntry = it }) else null,
            )
        }
    }
}

internal fun tvHomePosterEntries(row: HomeFeatureRow): List<TvPosterEntry> {
    val entries = row.items.map { it.toHomePosterEntry() }.toMutableList()
    // Positions are in the complete row. The core rejects duplicate,
    // unsorted and out-of-range slots before anything reaches the UI.
    for (slot in row.catalog) {
        val title = slot.title
        val position = slot.position.toInt()
        if (position > entries.size) return emptyList()
        entries.add(position, TvPosterEntry(
            "catalog/${title.target.library}/${title.target.item}",
            title.title, title.byline.orEmpty(), null, null, null, null,
            placed = title,
        ))
    }
    return entries
}

@Composable
internal fun TvShelfSection(
    shelf: HomeFeatureRow,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    focusRestorer: TvFocusRestorer,
    autoFocus: Boolean,
    onSelect: (TvPosterEntry) -> Unit,
    onConnections: ((TvPosterEntry) -> Unit)? = null,
    /** See all, as the last card of the rail. A row with no cards has no rail, so no See all. */
    onSeeAll: (() -> Unit)? = null,
    listState: androidx.compose.foundation.lazy.LazyListState = androidx.compose.foundation.lazy.rememberLazyListState(),
    placedLibraries: com.ferrex.android.ui.home.PersonalLibraries? = null,
    onPlacedTitle: (com.ferrex.connectivity.CatalogTitle, Boolean) -> Unit = { _, _ -> },
) {
    val entries = remember(shelf.items, shelf.catalog) { tvHomePosterEntries(shelf) }
    Column(verticalArrangement = Arrangement.spacedBy(LocalTvRowMetrics.current?.headingGap?.tvPx() ?: TvCompactGeometry.homeHeadingGap)) {
        // Rows with cards keep their description off Home; a row without them says why on its header.
        TvHomeRowHeader(shelf.title, note = shelf.subtitle.takeIf { entries.isEmpty() })
        TvPosterRow(
            title = null,
            supportingText = "",
            entries = entries,
            imageResolutions = imageResolutions,
            imageLoader = imageLoader,
            scope = scope,
            focusRestorer = focusRestorer,
            surfaceKey = shelfSurfaceKey(shelf),
            autoFocus = autoFocus,
            onSelect = { entry -> entry.placed?.let { onPlacedTitle(it, false) } ?: onSelect(entry) },
            enabled = { entry -> entry.placed?.let { title ->
                placedLibraries?.screen?.browseLibraries?.any { it.id == title.target.library && !it.isPrivate } == true
            } ?: true },
            placedLibraries = placedLibraries,
            onRemoteKey = { entry, key ->
                val title = entry.placed
                val play = key.keyCode == android.view.KeyEvent.KEYCODE_MEDIA_PLAY ||
                    key.keyCode == android.view.KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE
                if (title != null && (play || key.keyCode == android.view.KeyEvent.KEYCODE_INFO)) {
                    if (key.action == android.view.KeyEvent.ACTION_DOWN && key.repeatCount == 0)
                        onPlacedTitle(title, play)
                    true
                } else false
            },
            wide = false,
            listState = listState,
            onSeeAll = onSeeAll,
            onConnections = onConnections,
            rowTitle = shelf.title,
        )
    }
}

@Composable
internal fun TvLibraryEntrySection(
    selectedTab: HomeLibraryTab,
    onSelectedTab: (HomeLibraryTab) -> Unit,
    movieLibraryInfos: List<LibraryInfo>,
    seriesLibraryInfos: List<LibraryInfo>,
    selectedMovieLibraryId: String?,
    selectedSeriesLibraryId: String?,
    cachedIds: Set<String>,
    selectedMovieInfo: LibraryInfo?,
    selectedSeriesInfo: LibraryInfo?,
    movieCount: Int?,
    seriesCount: Int?,
    onSelectedMovieLibrary: (String) -> Unit,
    onSelectedSeriesLibrary: (String) -> Unit,
    focusRestorer: TvFocusRestorer,
    chooserAutoFocus: Boolean,
    tabAutoFocus: Boolean,
    actionsAutoFocus: Boolean,
    onOpenGrid: (HomeLibraryTab) -> Unit,
    onSyncSelected: () -> Unit,
) {
    TvSectionHeader("Library")
    TvButtonRow(
        supportingText = "Choose type and library; Browse all opens the full virtualized grid.",
        actions = HomeLibraryTab.entries.map { tab ->
            TvButtonAction(
                key = "tab-${tab.name.lowercase()}",
                label = tab.label,
                role = if (tab == selectedTab) TvActionRole.Primary else TvActionRole.Cache,
                onSelect = { onSelectedTab(tab) },
            )
        },
        focusRestorer = focusRestorer,
        surfaceKey = "library-tabs",
        autoFocus = tabAutoFocus,
        compact = true,
    )
    val libraries = when (selectedTab) {
        HomeLibraryTab.Movies -> movieLibraryInfos
        HomeLibraryTab.Series -> seriesLibraryInfos
    }
    val selectedId = when (selectedTab) {
        HomeLibraryTab.Movies -> selectedMovieLibraryId
        HomeLibraryTab.Series -> selectedSeriesLibraryId
    }
    val onSelected = when (selectedTab) {
        HomeLibraryTab.Movies -> onSelectedMovieLibrary
        HomeLibraryTab.Series -> onSelectedSeriesLibrary
    }
    if (libraries.isEmpty()) {
        TvStateCopy(
            title = "No ${selectedTab.label.lowercase()} libraries reported",
            body = "Retry cache sync or change server if this server should expose ${selectedTab.label.lowercase()}.",
        )
    } else {
        TvButtonRow(
            title = "Library chooser",
            actions = libraries.map { library ->
                val cached = library.id in cachedIds
                TvButtonAction(
                    key = library.id,
                    label = if (cached) library.name else "${library.name} (not cached)",
                    role = if (library.id == selectedId) TvActionRole.Primary else TvActionRole.Cache,
                    onSelect = { onSelected(library.id) },
                )
            },
            focusRestorer = focusRestorer,
            surfaceKey = "library-chooser",
            autoFocus = chooserAutoFocus,
            compact = true,
        )
    }
    val countCopy = when (selectedTab) {
        HomeLibraryTab.Movies -> selectedMovieInfo?.let {
            "Full movie grid for ${it.name}: ${movieCount ?: 0} cached movie(s)."
        } ?: "No movie library selected."
        HomeLibraryTab.Series -> selectedSeriesInfo?.let {
            "Full series grid for ${it.name}: ${seriesCount ?: 0} cached series."
        } ?: "No series library selected."
    }
    FerrexStageSurface(
        variant = FerrexStageSurfaceVariant.FactRibbon,
        density = FerrexStageDensityFamily.Compact,
        tone = FerrexStageSurfaceTone.Cache,
        modifier = Modifier.fillMaxWidth(),
        contentDescription = "Selected library count",
    ) {
        TvCompactText(countCopy, TvCompactTextRole.Metadata)
    }
    TvButtonRow(
        actions = buildList {
            if (movieLibraryInfos.isNotEmpty()) {
                add(TvButtonAction("browse-movies", "Browse all movies", TvActionRole.Primary, onSelect = { onOpenGrid(HomeLibraryTab.Movies) }))
            }
            if (seriesLibraryInfos.isNotEmpty()) {
                add(TvButtonAction("browse-series", "Browse all series", TvActionRole.Primary, onSelect = { onOpenGrid(HomeLibraryTab.Series) }))
            }
            if (selectedId != null) {
                add(TvButtonAction("sync-selected", "Retry selected library", TvActionRole.Retry, onSelect = onSyncSelected))
            }
        },
        focusRestorer = focusRestorer,
        surfaceKey = TvHomeFocusPolicy.SURFACE_LIBRARY_ACTIONS,
        autoFocus = actionsAutoFocus,
        compact = true,
    )
    Spacer(Modifier.height(FerrexDesignTokens.Space.Xxl))
}

@Composable
internal fun TvLibraryRecoveryPanel(
    freshness: LibraryFreshness,
    selectedLibraryId: String?,
    focusRestorer: TvFocusRestorer,
    autoFocus: Boolean,
    onRetry: () -> Unit,
    onClearSelected: () -> Unit,
    onClearAll: () -> Unit,
    onSignOut: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    val status = LibraryBrowseModels.libraryStatusCopy(freshness)
    val actions = LibraryBrowseModels.recoveryActionVisibility(selectedLibraryId)
    TvCompactActionPanel(
        title = status.title,
        supportingText = status.detail,
        actions = buildList {
            if (actions.retry) {
                add(TvActionPanelAction("retry-cache-sync", "Retry", TvActionRole.Retry, onSelect = onRetry))
            }
            if (actions.clearSelectedCache) {
                add(TvActionPanelAction("clear-selected-cache", "Clear selected cache", TvActionRole.Cache, onSelect = onClearSelected))
            }
            add(TvActionPanelAction("clear-all-cache", "Clear all cache", TvActionRole.Destructive, onSelect = onClearAll))
            add(TvActionPanelAction("sign-out", "Sign out", TvActionRole.Recovery, onSelect = onSignOut))
            if (actions.changeServer) {
                add(TvActionPanelAction("change-server", "Change server", TvActionRole.SettingsExit, onSelect = onChangeServer))
            }
            if (actions.resetConnection) {
                add(TvActionPanelAction("reset-connection", "Reset connection", TvActionRole.Destructive, onSelect = onResetConnection))
            }
            add(TvActionPanelAction("diagnostics", "Diagnostics / Export diagnostics", TvActionRole.SettingsExit, onSelect = onOpenDiagnostics))
        },
        focusRestorer = focusRestorer,
        surfaceKey = TvHomeFocusPolicy.SURFACE_RECOVERY_ACTIONS,
        autoFocus = autoFocus,
        buttonMaxWidth = FerrexDesignTokens.Tv.RecoveryActionMaxWidth,
    )
}

internal fun shelfSurfaceKey(shelf: HomeFeatureRow): String = shelf.surfaceKey

/** Dedicated Play and Info keys reach the other action without adding
 * another D-pad stop. Preserve the remote's normal behavior for other keys. */
internal fun tvResumeRemoteAction(row: HomeFeatureRow, entry: TvPosterEntry,
    channels: com.ferrex.android.tv.ui.channels.TvHomeChannelsRowBinding?, home: HomePresentationActions?,
    play: Boolean, details: (TvPosterEntry) -> Unit, dispatch: Boolean): Boolean {
    val id = entry.channelId
    if (id != null) {
        val binding = channels?.takeIf { it.isCurrent() && id in it.channelIds } ?: return false
        val actions = binding.actions[id] ?: return false
        if (if (play) actions.play?.enabled != true else actions.onOpen == null) return false
        if (dispatch) com.ferrex.android.tv.ui.channels.tvHomeActivateChannel(binding, id, play)
    } else {
        val item = row.items.singleOrNull { it.card.stableKey == entry.stableKey } ?: return false
        if (play) {
            val start = home?.onPlay?.takeIf { item.playRoute != null } ?: return false
            if (dispatch) start(row.key, entry.stableKey)
        } else {
            if (item.openRoute == null) return false
            if (dispatch) details(entry)
        }
    }
    return true
}

/** TV cards open details; Play/Resume is the initially focused detail action. */
private fun HomeFeatureCard.homePlaybackLabel(actions: HomePresentationActions?): String? =
    if (playRoute != null && actions?.onPlay != null) {
        resumeLabel?.takeIf { it.isNotBlank() } ?: playLabel?.takeIf { it.isNotBlank() }
    } else null

/** Channel identity is separate from its current title, which can also have an ordinary card. */
internal fun tvHomeContinueEntries(row: HomeFeatureRow,
    channels: com.ferrex.android.tv.ui.channels.TvHomeChannelsRowBinding?): List<TvPosterEntry> =
    homeContinueEntries(row, channels?.channelIds.orEmpty(), channels?.placements.orEmpty(), channels?.presentation).map { entry ->
        when (entry) {
            is HomeContinueEntry.Media -> entry.item.toHomePosterEntry()
            is HomeContinueEntry.Channel -> {
                val actions = channels?.actions?.get(entry.id)
                val action = when {
                    entry.unavailable -> "Channel unavailable"
                    actions?.play?.enabled == true -> if (entry.progress != null || actions.play.label == "Resume") "Resume channel" else "Play channel"
                    actions?.onOpen != null -> "Open channel"
                    else -> "Loading channel"
                }
                TvPosterEntry(entry.key, entry.title, entry.programme, null, null, null, null,
                    badges = listOf("Channel"), backdropKey = entry.art, actionLabel = action,
                    progressFraction = entry.progress, channelId = entry.id, channelBackdrop = entry.backdrop)
            }
        }
    }

private fun HomeFeatureCard.toHomePosterEntry(playbackLabel: String? = null) = TvPosterEntry(
    stableKey = card.stableKey, title = card.title,
    subtitle = if (playbackLabel?.startsWith("Resume") == true) card.subtitle.removePrefix("Resume • ") else card.subtitle,
    tertiary = continueCard.progressLabel.takeIf { it.isNotBlank() }, imageKey = card.imageKey,
    publicFallbackPath = null, route = openRoute,
    badges = if (openRoute == null) listOf("Unavailable") else emptyList(),
    backdropKey = card.backdropKey,
    backdropFallbackPath = card.backdropFallbackPath,
    actionLabel = playbackLabel ?: "Details",
    playbackLabel = playbackLabel,
    progressFraction = continueCard.progressFraction,
)

/** Preserves the existing explicit fixture caller; never invoked by the native screen binding. */
private fun previewHomeRows(continueState: ContinueWatchingState, shelves: List<com.ferrex.android.core.browse.HomeShelf>): HomeFeatureState {
    val rows = buildList {
        add(HomeFeatureRow("continue_watching", "Continue Watching", "", HomeRowKind.ContinueWatching,
            if (continueState.cards.isEmpty()) HomeRowState.Empty else HomeRowState.Ready,
            continueState.cards.map { card -> HomeFeatureCard(
                com.ferrex.android.core.browse.LibraryMediaCard(card.stableKey, card.title, card.subtitle, "", card.route, card.imageKey, null, null),
                card.route, card) }))
        shelves.forEachIndexed { index, shelf -> add(HomeFeatureRow("preview-$index", shelf.title, shelf.subtitle,
            HomeRowKind.Collection, HomeRowState.Ready, shelf.items.map { card -> HomeFeatureCard(card, card.route,
                com.ferrex.android.core.watch.ContinueWatchingCard(card.stableKey, card.title, card.subtitle, "", null,
                    com.ferrex.android.core.watch.ContinueWatchingProgressState.Pending, card.imageKey, card.route)) })) }
    }
    return HomeFeatureState(HomeStatus.Ready, "Home preview", "", rows)
}
