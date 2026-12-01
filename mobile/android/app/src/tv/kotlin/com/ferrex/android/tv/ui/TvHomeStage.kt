package com.ferrex.android.tv.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.browse.HomeBackdropModels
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
import com.ferrex.android.core.theaterplate.TheaterPlateSourceContext
import com.ferrex.android.core.theaterplate.TheaterPlateViewport
import com.ferrex.android.core.tvfocus.TvHomeFocusPolicy
import com.ferrex.android.core.watch.ContinueWatchingState
import com.ferrex.android.core.watch.ContinueWatchingStatus
import com.ferrex.android.tv.ui.foundation.TvActionPanel
import com.ferrex.android.tv.ui.foundation.TvActionPanelAction
import com.ferrex.android.tv.ui.foundation.TvActionRole
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.ui.components.TheaterPlateDensityRole
import com.ferrex.android.ui.components.TheaterPlateText
import com.ferrex.android.ui.components.TheaterPlateTypographyRole
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theaterplate.FerrexStageSurface
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceTone
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceVariant
import com.ferrex.android.ui.theaterplate.TheaterPlateResolvedBackdrop
import com.ferrex.android.ui.theaterplate.TheaterPlateStage
import com.ferrex.android.ui.theaterplate.rememberTheaterPlateResolvedBackdropState
import com.ferrex.android.ui.theaterplate.toTheaterPlateBackdropAdaptation
import com.ferrex.android.ui.theme.FerrexDesignTokens

private val tvHomeTheaterPlateViewport = TheaterPlateViewport.of(1920, 1080)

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
) {
    val renderedHome = homeFeature ?: previewHomeRows(continueState, shelves)
    // Rail moves record focus on every D-pad step; only a change of focused surface affects Home's
    // preferred surface, so derive that instead of recomposing every row on each move.
    val last = remember(focusRestorer) {
        androidx.compose.runtime.derivedStateOf { focusRestorer.restorationState.lastTarget(focusRestorer.screen)?.surface }
    }.value
    val statusVisible = renderedHome.status != HomeStatus.Ready || renderedHome.rows.isEmpty()
    val channelSurfaces = renderedHome.rows.filter { row -> channelRows[row.key]?.let {
        com.ferrex.android.tv.ui.channels.tvHomeChannelFocusKeys(it).isNotEmpty() } == true }.map { it.surfaceKey }.toSet()
    val preferred = tvHomePreferredSurface(renderedHome, last, connectionStatus.visible, homeActions?.onOpenRow != null,
        channelSurfaces, headerAvailable = homeHeaderKeys.isNotEmpty())
    val focusAllowed = com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed.current
    androidx.compose.runtime.LaunchedEffect(preferred, focusAllowed) {
        if (focusAllowed && preferred == null) onFocusHeader?.invoke()
    }
    val sharedBackground = com.ferrex.android.core.appearance.LocalSelectedBackground.current
    com.ferrex.android.ui.theme.ModernBrowseTypography {
    TvFullScreenSurface(paintBackground = !sharedBackground, contentPadding = contentPadding,
        allowCompactFocusOverflow = sharedBackground) {
        Column(
            Modifier.fillMaxSize().verticalScroll(scrollState).padding(top = 12.dp, bottom = TvCompactGeometry.pageVerticalInset),
            verticalArrangement = Arrangement.spacedBy(TvCompactGeometry.homeShelfGap),
        ) {
            if (connectionStatus.visible) TvCompactActionPanel(title = connectionStatus.title, supportingText = connectionStatus.message,
                modifier = Modifier.padding(TvCompactGeometry.homeLabelPadding),
                actions = listOf(TvActionPanelAction("retry-connection", connectionStatus.retryLabel, TvActionRole.Retry,
                    enabled = connectionStatus.retryEnabled, onSelect = onRetryConnection)), focusRestorer = focusRestorer,
                surfaceKey = "home-connection", autoFocus = preferred == "home-connection")
            playbackNotice?.let { TvCompactText(it, modifier = Modifier.padding(TvCompactGeometry.homeLabelPadding)) }
            if (statusVisible) TvCompactActionPanel(title = renderedHome.title, supportingText = renderedHome.message,
                modifier = Modifier.padding(TvCompactGeometry.homeLabelPadding),
                actions = listOf(TvActionPanelAction("retry-home", "Retry", TvActionRole.Retry, onSelect = onRetryContinueWatching)),
                focusRestorer = focusRestorer, surfaceKey = "home-service-status", autoFocus = preferred == "home-service-status")
            renderedHome.rows.forEach { row -> key(row.key) {
                val onDetails: (TvPosterEntry) -> Unit = { entry ->
                    when {
                        homeActions != null -> homeActions.onDetails(row.key, entry.stableKey)
                        onSelectHome != null -> onSelectHome(row.key, entry.stableKey)
                        else -> entry.route?.let(onOpenDetail)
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
                    val continueState = if (channelBinding?.channelIds?.isNotEmpty() == true &&
                        row.continueState.status == ContinueWatchingStatus.Empty)
                        row.continueState.copy(status = ContinueWatchingStatus.Fresh(entries.size)) else row.continueState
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
                        onBrowse = { onOpenGrid(selectedTab) }, rowTitle = row.title, description = row.subtitle,
                        headerAutoFocus = preferred == homeRowHeaderSurface(row.surfaceKey))
                } else {
                    // Only the actual collection destination can expose See all; no fixture route is promoted.
                    TvShelfSection(row, imageResolutions, imageLoader, scope, focusRestorer,
                        preferred == row.surfaceKey, onDetails,
                        onSeeAll = homeActions?.onOpenRow?.takeIf { row.destination is HomeRowDestination.Collection }
                            ?.let { openRow -> { openRow(row.key) } },
                        headerAutoFocus = preferred == homeRowHeaderSurface(row.surfaceKey),
                        listState = railStates.getOrPut(row.key) { androidx.compose.foundation.lazy.LazyListState() })
                }
            } }
        }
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
    listState: androidx.compose.foundation.lazy.LazyListState = androidx.compose.foundation.lazy.rememberLazyListState(),
    onBrowse: (() -> Unit)? = null,
    enabled: (TvPosterEntry) -> Boolean = { true },
    rowTitle: String = "Continue Watching",
    description: String = "",
    headerAutoFocus: Boolean = false,
) {
    Column(verticalArrangement = Arrangement.spacedBy(TvCompactGeometry.homeHeadingGap)) {
        TvHomeRowHeader(rowTitle, null, focusRestorer, TvHomeFocusPolicy.SURFACE_CONTINUE_WATCHING,
            headerAutoFocus, description)
        if (continueState.status !is ContinueWatchingStatus.Fresh) {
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
                listState = listState,
                enabled = enabled,
            )
        }
    }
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
    onSeeAll: (() -> Unit)? = null,
    headerAutoFocus: Boolean = false,
    listState: androidx.compose.foundation.lazy.LazyListState = androidx.compose.foundation.lazy.rememberLazyListState(),
) {
    val entries = remember(shelf.items) { shelf.items.map { it.toHomePosterEntry() } }
    Column(verticalArrangement = Arrangement.spacedBy(TvCompactGeometry.homeHeadingGap)) {
        TvHomeRowHeader(shelf.title, onSeeAll, focusRestorer, shelf.surfaceKey, headerAutoFocus, shelf.subtitle)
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
            onSelect = onSelect,
            wide = false,
            listState = listState,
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

/** TV cards open details; Play/Resume is the initially focused detail action. */
private fun HomeFeatureCard.homePlaybackLabel(actions: HomePresentationActions?): String? =
    if (playRoute != null && actions?.onPlay != null) {
        resumeLabel?.takeIf { it.isNotBlank() } ?: playLabel?.takeIf { it.isNotBlank() }
    } else null

/** Channel identity is separate from its current title, which can also have an ordinary card. */
internal fun tvHomeContinueEntries(row: HomeFeatureRow,
    channels: com.ferrex.android.tv.ui.channels.TvHomeChannelsRowBinding?): List<TvPosterEntry> = buildList {
    val cards = channels?.presentation?.cards.orEmpty().associateBy { it.channelId }
    channels?.channelIds.orEmpty().distinct().forEach { id ->
        val card = cards[id]
        val poster = card?.current?.posterId?.let { ImageRequestKey(it, com.ferrex.android.core.image.BrowseImageCategory.Poster) }
        val actions = channels?.actions?.get(id)
        val play = actions?.play?.enabled == true
        add(TvPosterEntry("channel:$id", card?.title ?: "Loading channel…",
            card?.current?.let { listOfNotNull(it.seriesTitle, it.episodeLabel, it.title).joinToString(" · ") } ?: "Channel",
            null, poster, null, null, badges = listOf("Channel"), backdropKey = poster,
            actionLabel = if (play) "Resume channel" else if (actions?.onOpen != null) "Open channel" else "Channel unavailable",
            playbackLabel = "Channel", channelId = id))
    }
    addAll(row.items.map { it.toHomePosterEntry() })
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
