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
import com.ferrex.android.core.auth.SessionState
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
import com.ferrex.android.tv.ui.foundation.tvCompactFocusViewport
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
    state: SessionState.Authenticated,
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
) {
    val renderedHome = homeFeature ?: previewHomeRows(continueState, shelves)
    val continueEntries = renderedHome.rows.firstOrNull { it.kind == HomeRowKind.ContinueWatching }?.items.orEmpty().map { it.toHomePosterEntry() }
    val cachedIds = when (selectedTab) {
        HomeLibraryTab.Movies -> movieLibraries.map { it.library.id }.toSet()
        HomeLibraryTab.Series -> seriesLibraries.map { it.library.id }.toSet()
    }
    val selectedLibraryId = when (selectedTab) {
        HomeLibraryTab.Movies -> selectedMovieInfo?.id
        HomeLibraryTab.Series -> selectedSeriesInfo?.id
    }
    val libraryActionKeys = buildList {
        if (movieLibraryInfos.isNotEmpty() || movieLibraries.isNotEmpty()) add("browse-movies")
        if (seriesLibraryInfos.isNotEmpty() || seriesLibraries.isNotEmpty()) add("browse-series")
        if (selectedLibraryId != null) add("sync-selected")
    }
    val recoveryActionKeys = buildList {
        add("retry-cache-sync")
        if (selectedLibraryId != null) add("clear-selected-cache")
        add("clear-all-cache")
        add("change-server")
        add("reset-connection")
    }
    val homeActionKeys = buildList {
        if (searchAvailable) add(TvHomeFocusPolicy.ITEM_SEARCH)
        if (connectionStatus.visible) add("retry-connection")
        if (onOpenCollections != null) add("collections")
        add(TvHomeFocusPolicy.ITEM_DIAGNOSTICS)
    }
    val initialTarget = TvHomeFocusPolicy.initialHomeTarget(
        continueWatchingKeys = continueEntries.map { it.stableKey },
        searchAvailable = searchAvailable,
        libraryActionKeys = libraryActionKeys,
        recoveryActionKeys = recoveryActionKeys,
        homeActionKeys = homeActionKeys,
    )
    val availableSurfaces = buildSet {
        if (renderedHome.status != HomeStatus.Ready || renderedHome.rows.isEmpty()) add("home-service-status")
        if (continueEntries.isNotEmpty()) add(TvHomeFocusPolicy.SURFACE_CONTINUE_WATCHING)
        if (homeActionKeys.isNotEmpty()) add(TvHomeFocusPolicy.SURFACE_HOME_ACTIONS)
        if (movieLibraryInfos.isNotEmpty() || seriesLibraryInfos.isNotEmpty()) add("library-tabs")
        if (selectedTab == HomeLibraryTab.Movies && (movieLibraryInfos.isNotEmpty() || movieLibraries.isNotEmpty())) add("library-chooser")
        if (selectedTab == HomeLibraryTab.Series && (seriesLibraryInfos.isNotEmpty() || seriesLibraries.isNotEmpty())) add("library-chooser")
        if (libraryActionKeys.isNotEmpty()) add(TvHomeFocusPolicy.SURFACE_LIBRARY_ACTIONS)
        renderedHome.rows.forEach {
            if (it.items.isNotEmpty()) add(it.surfaceKey)
            if (it.kind != HomeRowKind.ContinueWatching &&
                it.destination is HomeRowDestination.Collection && homeActions?.onOpenRow != null) {
                add(homeRowHeaderSurface(it.surfaceKey))
            }
        }
        add(TvHomeFocusPolicy.SURFACE_RECOVERY_ACTIONS)
    }
    val lastHomeTarget = focusRestorer.state.lastTarget(TvHomeFocusPolicy.SCREEN_HOME)
    val preferredSurface = lastHomeTarget?.surface?.takeIf { it in availableSurfaces } ?: initialTarget.surface
    val stageContext = remember {
        TheaterPlateSourceContext.missingBackdrop(viewport = tvHomeTheaterPlateViewport)
    }
    val backdropCandidates = remember(renderedHome) {
        HomeBackdropModels.candidatesFromCards(renderedHome.cards)
    }
    val backdropStageState = remember(backdropCandidates, imageResolutions, connectionStatus.visible, repositoryState?.freshness?.label, renderedHome.status) {
        HomeBackdropModels.resolveStage(
            candidates = backdropCandidates,
            resolutions = imageResolutions,
            forceStaleOffline = connectionStatus.visible ||
                repositoryState?.freshness is LibraryFreshness.StaleOffline,
        )
    }
    val resolvedBackdropState = rememberTheaterPlateResolvedBackdropState(
        scope = scope,
        stageState = backdropStageState,
        imageLoader = imageLoader,
        fallbackContext = stageContext,
    )
    val stageAdaptation = backdropStageState.toTheaterPlateBackdropAdaptation(
        imageLoaderAvailable = imageLoader != null,
    )

    TheaterPlateStage(
        paintBackground = !com.ferrex.android.core.appearance.LocalSelectedBackground.current,
        modifier = Modifier.testTag(FerrexQaTags.Tv.Home),
        analysis = resolvedBackdropState.analysis,
        adaptation = stageAdaptation,
        density = FerrexStageDensityFamily.TenFoot,
        contentDescription = "Ferrex Android TV Theater Plate home stage",
        contentMaxWidth = FerrexDesignTokens.Tv.HomeMaxWidth,
        contentPadding = contentPadding,
        backdrop = if (resolvedBackdropState.canRenderBackdrop) {
            { TheaterPlateResolvedBackdrop(resolvedBackdropState) }
        } else {
            null
        },
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .windowInsetsPadding(WindowInsets.safeDrawing)
                .tvCompactFocusViewport()
                .verticalScroll(rememberScrollState())
                .padding(TvCompactGeometry.focusViewportInset),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.Top),
        ) {
            TvHomeAccountLine(
                userCopy = "Signed in as ${state.user.displayName ?: state.user.username}",
                serverCopy = "Server: ${state.serverUrl}",
                connectionCopy = if (connectionStatus.visible) connectionStatus.title else "Online",
            )
            if (connectionStatus.visible) {
                TvHomeStatusSlab(
                    title = "Connection recovery",
                    body = connectionStatus.message,
                    tone = FerrexStageSurfaceTone.Warning,
                    tagKey = "home-connection-status",
                )
            }
            if (state.requiresPinSetup) {
                TvHomeStatusSlab(
                    title = "PIN setup required",
                    body = "PIN setup is required by this server before PIN sign-in can be used. Use password sign-in or configure PIN support on the server.",
                    tone = FerrexStageSurfaceTone.Warning,
                    tagKey = "home-pin-required",
                )
            }
            playbackNotice?.let {
                TvHomeStatusSlab(
                    title = "Playback notice",
                    body = it,
                    tone = FerrexStageSurfaceTone.Primary,
                    tagKey = "home-playback-notice",
                )
            }
            TvButtonRow(
                title = "Home actions",
                actions = buildList {
                    if (searchAvailable) {
                        add(
                            TvButtonAction(
                                key = TvHomeFocusPolicy.ITEM_SEARCH,
                                label = "Search cached media",
                                role = TvActionRole.Primary,
                                onSelect = onOpenSearch,
                            ),
                        )
                    }
                    onOpenCollections?.let { add(TvButtonAction("collections", "Collections", TvActionRole.Primary, onSelect = it)) }
                    if (connectionStatus.visible) {
                        add(
                            TvButtonAction(
                                key = "retry-connection",
                                label = connectionStatus.retryLabel,
                                role = TvActionRole.Retry,
                                enabled = connectionStatus.retryEnabled,
                                onSelect = onRetryConnection,
                            ),
                        )
                    }
                    add(
                        TvButtonAction(
                            key = TvHomeFocusPolicy.ITEM_DIAGNOSTICS,
                            label = "Settings & Diagnostics",
                            role = TvActionRole.SettingsExit,
                            onSelect = onOpenDiagnostics,
                        ),
                    )
                },
                focusRestorer = focusRestorer,
                surfaceKey = TvHomeFocusPolicy.SURFACE_HOME_ACTIONS,
                autoFocus = preferredSurface == TvHomeFocusPolicy.SURFACE_HOME_ACTIONS,
                compact = true,
            )
            if (renderedHome.status != HomeStatus.Ready || renderedHome.rows.isEmpty()) {
                TvCompactActionPanel(
                    title = renderedHome.title,
                    supportingText = renderedHome.message,
                    actions = listOf(TvActionPanelAction("retry-home", "Retry Home", TvActionRole.Retry, onSelect = onRetryContinueWatching)),
                    focusRestorer = focusRestorer, surfaceKey = "home-service-status",
                    autoFocus = preferredSurface == "home-service-status",
                )
            }
            renderedHome.rows.forEach { row -> key(row.key) {
                val onDetails: (TvPosterEntry) -> Unit = { entry ->
                    when {
                        homeActions != null -> homeActions.onDetails(row.key, entry.stableKey)
                        onSelectHome != null -> onSelectHome(row.key, entry.stableKey)
                        else -> entry.route?.let(onOpenDetail)
                    }
                }
                if (row.kind == HomeRowKind.ContinueWatching) {
                    val entries = row.items.map { it.toHomePosterEntry(it.homePlaybackLabel(homeActions)) }
                    ContinueWatchingSection(row.continueState, entries, imageResolutions,
                        imageLoader, scope, focusRestorer, preferredSurface == row.surfaceKey, onRetryContinueWatching,
                        { entry ->
                            if (entry.playbackLabel != null) homeActions?.onPlay?.invoke(row.key, entry.stableKey)
                            else onDetails(entry)
                        })
                } else {
                    TvShelfSection(row, imageResolutions, imageLoader, scope, focusRestorer,
                        preferredSurface == row.surfaceKey, onDetails,
                        onSeeAll = homeActions?.onOpenRow?.takeIf { row.destination is HomeRowDestination.Collection }
                            ?.let { openRow -> { openRow(row.key) } },
                        headerAutoFocus = preferredSurface == homeRowHeaderSurface(row.surfaceKey))
                }
            } }
            TvLibraryEntrySection(
                selectedTab = selectedTab,
                onSelectedTab = onSelectedTab,
                movieLibraryInfos = movieLibraryInfos.ifEmpty { movieLibraries.map { it.library } },
                seriesLibraryInfos = seriesLibraryInfos.ifEmpty { seriesLibraries.map { it.library } },
                selectedMovieLibraryId = selectedMovieLibraryId,
                selectedSeriesLibraryId = selectedSeriesLibraryId,
                cachedIds = cachedIds,
                selectedMovieInfo = selectedMovieInfo,
                selectedSeriesInfo = selectedSeriesInfo,
                movieCount = movieLibraries.firstOrNull { it.library.id == selectedMovieLibraryId }?.accessor?.movieCount,
                seriesCount = seriesLibraries.firstOrNull { it.library.id == selectedSeriesLibraryId }?.accessor?.seriesReferenceCount,
                onSelectedMovieLibrary = onSelectedMovieLibrary,
                onSelectedSeriesLibrary = onSelectedSeriesLibrary,
                focusRestorer = focusRestorer,
                chooserAutoFocus = preferredSurface == "library-chooser",
                tabAutoFocus = preferredSurface == "library-tabs",
                actionsAutoFocus = preferredSurface == TvHomeFocusPolicy.SURFACE_LIBRARY_ACTIONS,
                onOpenGrid = onOpenGrid,
                onSyncSelected = onSyncSelected,
            )
            TvLibraryRecoveryPanel(
                freshness = repositoryState?.freshness ?: LibraryFreshness.Empty,
                selectedLibraryId = selectedLibraryId,
                focusRestorer = focusRestorer,
                autoFocus = preferredSurface == TvHomeFocusPolicy.SURFACE_RECOVERY_ACTIONS,
                onRetry = onRetryLibraries,
                onClearSelected = onClearSelected,
                onClearAll = onClearAll,
                onSignOut = onSignOut,
                onChangeServer = onChangeServer,
                onResetConnection = onResetConnection,
                onOpenDiagnostics = onOpenDiagnostics,
            )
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
) {
    TvSectionHeader("Continue Watching")
    when (val status = continueState.status) {
        ContinueWatchingStatus.Idle,
        ContinueWatchingStatus.Loading -> TvStateCopy(
            title = "Loading Continue Watching",
            body = "Loading this server Home row.",
            loading = status == ContinueWatchingStatus.Loading,
            compact = true,
        )
        ContinueWatchingStatus.Empty -> TvCompactActionPanel(
            title = "Nothing in progress",
            supportingText = "Start playback on a movie or episode and it will appear here.",
            actions = listOf(
                TvActionPanelAction("retry-continue", "Retry", TvActionRole.Retry, onSelect = onRetry),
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
        )
    }
    Spacer(Modifier.height(12.dp))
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
) {
    val entries = remember(shelf.items) { shelf.items.map { it.toHomePosterEntry() } }
    TvHomeRowHeader(shelf.title, onSeeAll, focusRestorer, shelf.surfaceKey, headerAutoFocus)
    if (entries.isEmpty()) {
        shelf.subtitle.takeIf { it.isNotBlank() }?.let { TvCompactText(it) }
        return
    }
    TvPosterRow(
        title = null,
        supportingText = shelf.subtitle,
        entries = entries,
        imageResolutions = imageResolutions,
        imageLoader = imageLoader,
        scope = scope,
        focusRestorer = focusRestorer,
        surfaceKey = shelfSurfaceKey(shelf),
        autoFocus = autoFocus,
        onSelect = onSelect,
    )
    Spacer(Modifier.height(12.dp))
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

/** Source 043 Continue cards activate the supplied playback action; ordinary posters open Details. */
private fun HomeFeatureCard.homePlaybackLabel(actions: HomePresentationActions?): String? =
    if (playRoute != null && actions?.onPlay != null) {
        resumeLabel?.takeIf { it.isNotBlank() } ?: playLabel?.takeIf { it.isNotBlank() }
    } else null

private fun HomeFeatureCard.toHomePosterEntry(playbackLabel: String? = null) = TvPosterEntry(
    stableKey = card.stableKey, title = card.title, subtitle = card.subtitle,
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
