package com.ferrex.android.tv.ui

import com.ferrex.android.tv.ui.foundation.LocalTvFocusAllowed

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography
import com.ferrex.android.tv.ui.foundation.TvFocusableSurface
import com.ferrex.android.tv.ui.foundation.TvActionRole
import com.ferrex.android.tv.ui.foundation.tvCompactFocusViewport
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.scale
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.disabled
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import coil.ImageLoader
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.detail.DetailActionRole
import com.ferrex.android.core.detail.DetailPageAction
import com.ferrex.android.core.detail.DetailPageActionKind
import com.ferrex.android.core.detail.DetailPageKind
import com.ferrex.android.core.detail.withBulkWatchAvailability
import com.ferrex.android.core.detail.DetailPageMapper
import com.ferrex.android.core.detail.DetailPageModel
import com.ferrex.android.core.detail.DetailRail
import com.ferrex.android.core.detail.DetailRailActivationPolicy
import com.ferrex.android.core.detail.DetailRailItem
import com.ferrex.android.core.detail.DetailRailState
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.tvfocus.TvDetailFocusPolicy
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.tv.ui.foundation.TvFocusableButton
import com.ferrex.android.tv.ui.foundation.TvFocusableStyle
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.tv.ui.foundation.TvScaffold
import com.ferrex.android.tv.ui.foundation.rememberTvFocusRestorer
import com.ferrex.android.ui.components.FerrexStatusTone
import com.ferrex.android.ui.components.TheaterPlateDensityRole
import com.ferrex.android.ui.components.TheaterPlateText
import com.ferrex.android.ui.components.TheaterPlateTypographyRole
import com.ferrex.android.ui.detail.DetailActionPresentation
import com.ferrex.android.ui.detail.DetailPrimitivePresenter
import com.ferrex.android.ui.detail.DetailRailItemPresentation
import com.ferrex.android.ui.detail.DetailRailPresentation
import com.ferrex.android.ui.detail.DetailSlabPresentation
import com.ferrex.android.ui.detail.DetailStagePresentation
import com.ferrex.android.ui.detail.DetailSurfaceInteractionMode
import com.ferrex.android.ui.detail.FerrexDetailHero
import com.ferrex.android.ui.detail.FerrexDetailMediaObject
import com.ferrex.android.ui.detail.FerrexDetailMetadataBand
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theaterplate.FerrexStageSurface
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceTone
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceVariant
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.TvFocusTreatmentRole

@Composable
internal fun TvMediaDetailScreen(
    detailResult: DetailLoadResult?,
    watchState: WatchRepositoryState,
    libraryFreshness: LibraryFreshness,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    playbackNotice: String?,
    connectionStatus: AuthenticatedConnectionUi,
    onBack: () -> Unit,
    onRetryConnection: () -> Unit,
    onRetryCacheSync: () -> Unit,
    onClearSelectedCache: () -> Unit,
    onClearAllCache: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onRetryWatch: () -> Unit,
    onClearProgress: (String) -> Unit,
    onMarkMovieWatched: (String, Boolean) -> Unit,
    onMarkEpisodeWatched: (String, Boolean) -> Unit,
    onMarkSeriesWatched: (Long, Boolean) -> Unit,
    onBulkWatch: ((com.ferrex.android.core.watch.BulkWatchScope, Boolean) -> Unit)? = null,
    bulkWatchAvailable: Boolean = false,
    onPlaybackContract: (PlaybackRouteContract) -> Unit,
    onOpenDetail: (MediaRouteArgs) -> Unit,
    onOpenDiagnostics: () -> Unit,
    backLabel: String = "Back to Home",
    onSave: (() -> Unit)? = null,
    retainedFocusRestorer: TvFocusRestorer? = null,
    retainedScrollState: ScrollState? = null,
    retainedRailStates: MutableMap<String, androidx.compose.foundation.lazy.LazyListState>? = null,
    restoreFocus: Boolean = true,
    manualWatch: com.ferrex.android.core.watch.GlobalWatchPresentation? = null,
    onManualWatch: ((() -> kotlinx.coroutines.Deferred<com.ferrex.android.core.watch.ManualWatchOutcome>) -> Unit)? = null,
) {

    val ordinaryPage = remember(
        detailResult,
        watchState,
        libraryFreshness,
        imageResolutions,
        connectionStatus.networkActionsEnabled,
        connectionStatus.networkActionMessage,
        bulkWatchAvailable,
    ) {
        detailResult?.let { result ->
            DetailPageMapper.toPage(
                result = result,
                watchState = watchState,
                libraryFreshness = libraryFreshness,
                imageResolutions = imageResolutions,
                networkActionsEnabled = connectionStatus.networkActionsEnabled,
                networkActionMessage = connectionStatus.networkActionMessage,
            ).withBulkWatchAvailability(bulkWatchAvailable)
        }
    }
    // D11: a movie's or episode's global watch record supplies the toggle, Undo last and Retry
    // watch action, from Rust with their Availability and copy, as on the phone. Keyed on what the
    // projection reads, so an image emission crosses no bridge.
    val manual = remember(ordinaryPage?.route, ordinaryPage?.kind, manualWatch, connectionStatus.networkActionsEnabled,
        connectionStatus.networkActionMessage, onManualWatch != null) {
        ordinaryPage?.takeIf { manualWatch != null }?.let { com.ferrex.android.ui.detail.phoneDetailManualWatch(it, manualWatch,
            connectionStatus.networkActionsEnabled, onManualWatch != null, connectionStatus.networkActionMessage) }
    }
    val page = remember(ordinaryPage, manual) { ordinaryPage?.withManualWatch(manual) }
    val focusPageKey = page?.stableKey ?: detailResult?.route?.stableKey ?: "loading"
    val localRestorer = rememberTvFocusRestorer(TvDetailFocusPolicy.screen(focusPageKey))
    val focusRestorer = retainedFocusRestorer ?: localRestorer
    // Retained data belongs above the route; focus/layout nodes belong to this visit.
    // Reusing a Season body for its Series caller can relocate the caller's viewport.
    key(focusRestorer.screen) {
    com.ferrex.android.tv.ui.foundation.RememberTvFocusEntry(focusRestorer)
    // This visit's DetailPage controllers (I2): the page's, and the global watch record's. Each
    // is shown the facts behind the actions it renders, so a tap carries that view's revision.
    val pageSession = remember { com.ferrex.android.core.detail.DetailPageSession() }
    val watchSession = remember { com.ferrex.android.core.detail.DetailPageSession() }
    val pageRevision = page?.detailFacts?.let(pageSession::show)
    val watchRevision = manual?.facts?.let(watchSession::show)
    val seasonSession = remember(page?.seasonSelector?.selectedSeasonId) { com.ferrex.android.core.detail.DetailPageSession() }
    val seasonRevision = page?.seasonSelector?.playbackFacts?.let(seasonSession::show)
    val seasonWatchSession = remember(page?.seasonSelector?.selectedSeasonId) { com.ferrex.android.core.detail.DetailPageSession() }
    val seasonWatchRevision = page?.seasonSelector?.watchFacts?.let(seasonWatchSession::show)
    val localRailStates = rememberTvHomeRailStates(scope to focusRestorer.screen)
    val railStates = retainedRailStates ?: localRailStates
    val stagePresentation = remember(page) { page?.let { DetailPrimitivePresenter.stage(it, DetailSurfaceInteractionMode.TvDpad) } }
    val initialBackTarget = TvDetailFocusPolicy.initialDetailTarget(focusPageKey)
    val lastFocusTarget = focusRestorer.restorationState.lastTarget(focusRestorer.screen)
    androidx.compose.runtime.SideEffect {
        lastFocusTarget?.let { focusRestorer.currentFocusEntry?.expect(it) }
    }
    val backButton = TvDetailButton(
        key = initialBackTarget.item,
        label = backLabel,
        role = DetailActionRole.Back,
        enabled = true,
        testTag = FerrexQaTags.Tv.action(TvDetailFocusPolicy.SURFACE_BACK, TvDetailFocusPolicy.ITEM_BACK),
        contentDescription = backLabel,
        onSelect = onBack,
    )
    val connectionButtons = buildList {
        if (connectionStatus.visible) {
            add(
                TvDetailButton(
                    key = "retry-connection",
                    label = connectionStatus.retryLabel,
                    role = DetailActionRole.Retry,
                    enabled = connectionStatus.retryEnabled,
                    testTag = FerrexQaTags.Tv.action(TvDetailFocusPolicy.SURFACE_CONNECTION, "retry-connection"),
                    contentDescription = connectionStatus.retryLabel,
                    onSelect = onRetryConnection,
                ),
            )
        }
    }
    val preferredSurface = tvDetailPreferredSurface(page, stagePresentation, lastFocusTarget?.surface, connectionButtons.any { it.enabled })
    val shouldAutoFocusBack = preferredSurface == initialBackTarget.surface
    val shouldAutoFocusConnection = preferredSurface == TvDetailFocusPolicy.SURFACE_CONNECTION

    androidx.compose.runtime.CompositionLocalProvider(LocalTvFocusAllowed provides (LocalTvFocusAllowed.current && restoreFocus)) {
    ModernBrowseTypography {
    Box(Modifier.fillMaxSize().background(ModernBrowseTheme.Canvas)) {
        if (page != null && page.emptyState == null && stagePresentation != null) {
            FerrexDetailMediaObject(page.hero.background, stagePresentation.heroMedia.first(), imageResolutions,
                imageLoader, scope.canonicalServerUrl, Modifier.fillMaxWidth().alpha(.20f), showPlaceholderText = false)
            Box(Modifier.fillMaxSize().background(Brush.verticalGradient(listOf(Color.Transparent, ModernBrowseTheme.Canvas))))
        }
    TvScaffold(
        paintBackground = false,
        modifier = Modifier.testTag(FerrexQaTags.Tv.Detail),
        contentMaxWidth = FerrexDesignTokens.Tv.DetailMaxWidth,
        horizontalPadding = TvCompactGeometry.horizontalMargin,
        verticalPadding = 20.dp,
        verticalArrangement = Arrangement.Top,
        scrollable = true,
        retainedScrollState = retainedScrollState,
    ) {
        Spacer(Modifier.height(5.dp))
        key(focusPageKey) {
            TvDetailActionShelf(
                buttons = listOf(backButton) + listOfNotNull(onSave?.takeIf { page != null && page.emptyState == null }?.let { save -> TvDetailButton(
                    key = "collection-save", label = "Save", role = DetailActionRole.Primary, enabled = connectionStatus.networkActionsEnabled,
                    testTag = "tv-detail-save", contentDescription = "Save ${page?.title.orEmpty()} to collection", onSelect = save) }),
                surfaceKey = TvDetailFocusPolicy.SURFACE_BACK,
                focusRestorer = focusRestorer,
                autoFocus = shouldAutoFocusBack,
                title = null,
                contentDescription = "TV detail navigation actions",
            )
            TvDetailActionShelf(
                buttons = connectionButtons,
                surfaceKey = TvDetailFocusPolicy.SURFACE_CONNECTION,
                focusRestorer = focusRestorer,
                autoFocus = shouldAutoFocusConnection,
                title = null,
                contentDescription = "TV detail connection recovery actions",
            )
        }
        TvDetailConnectionAndNotice(
            focusPageKey = focusPageKey,
            connectionStatus = connectionStatus,
            playbackNotice = playbackNotice.takeIf { page == null || page.actions.isEmpty() },
        )
        Spacer(Modifier.height(FerrexDesignTokens.Space.Md))
        if (page == null) {
            TvDetailLoadingState(onRetryCacheSync = onRetryCacheSync, autoFocus = !shouldAutoFocusBack && !shouldAutoFocusConnection)
        } else {
            TvDetailPageContent(
                page = page,
                imageResolutions = imageResolutions,
                imageLoader = imageLoader,
                scope = scope,
                focusRestorer = focusRestorer,
                preferredSurface = preferredSurface,
                presentation = stagePresentation!!,
                playbackNotice = playbackNotice,
                railStates = railStates,
                onAction = { action ->
                    // A tap steps Activate on the controller whose view showed it; only an effect
                    // Rust returns for that view's revision is carried out (a stale tap is dropped).
                    val record = manual?.actions?.any { it.first == action } == true
                    val season = action.effect is com.ferrex.presentation.core.DetailEffect.Play && page?.seasonSelector?.actions?.contains(action) == true
                    val seasonWatch = action.bulkScope != null && page?.seasonSelector?.actions?.contains(action) == true
                    val revision = if (record) watchRevision else if (seasonWatch) seasonWatchRevision else if (season) seasonRevision else pageRevision
                    if (revision != null && (if (record) watchSession else if (seasonWatch) seasonWatchSession else if (season) seasonSession else pageSession).activate(revision, action)) action.dispatchDetailAction(
                        page = page,
                        manualWatch = manual,
                        onManualWatch = onManualWatch,
                        onBack = onBack,
                        onRetryCacheSync = onRetryCacheSync,
                        onClearSelectedCache = onClearSelectedCache,
                        onClearAllCache = onClearAllCache,
                        onChangeServer = onChangeServer,
                        onResetConnection = onResetConnection,
                        onRetryWatch = onRetryWatch,
                        onClearProgress = onClearProgress,
                        onMarkMovieWatched = onMarkMovieWatched,
                        onMarkEpisodeWatched = onMarkEpisodeWatched,
                        onMarkSeriesWatched = onMarkSeriesWatched,
                        onBulkWatch = onBulkWatch,
                        onPlaybackContract = onPlaybackContract,
                        onOpenDiagnostics = onOpenDiagnostics,
                    )
                },
                onRailItemActivated = { rail, item ->
                    when (rail.activationPolicy) {
                        DetailRailActivationPolicy.Play -> item.route?.let(onOpenDetail) ?: item.playbackContract?.let(onPlaybackContract)
                        DetailRailActivationPolicy.Navigate -> item.route?.let(onOpenDetail)
                        DetailRailActivationPolicy.Disabled -> Unit
                    }
                },
            )
        }
    }
    }
    }
    }
    }
}

@Composable
private fun TvDetailConnectionAndNotice(
    focusPageKey: String,
    connectionStatus: AuthenticatedConnectionUi,
    playbackNotice: String?,
) {
    if (connectionStatus.visible) {
        TvDetailStatusSurface(
            title = connectionStatus.title,
            body = connectionStatus.message,
            tone = FerrexStageSurfaceTone.StaleOffline,
            testTag = FerrexQaTags.namespaced("tv", "theater-plate", "status", focusPageKey, "connection"),
            contentDescription = "${connectionStatus.title}. ${connectionStatus.message}",
        )
    }
    if (!connectionStatus.networkActionsEnabled && connectionStatus.networkActionMessage != null) {
        TvDetailStatusSurface(
            title = "Playback and watch updates paused",
            body = connectionStatus.networkActionMessage,
            tone = FerrexStageSurfaceTone.StaleOffline,
            testTag = FerrexQaTags.namespaced("tv", "theater-plate", "status", focusPageKey, "network-actions-paused"),
            contentDescription = "Playback and watch updates paused. ${connectionStatus.networkActionMessage}",
        )
    }
    playbackNotice?.let { TvPlaybackNotice(it) }
}

@Composable
private fun TvPlaybackNotice(message: String) {
    Text(
        text = message,
        style = MaterialTheme.typography.titleMedium,
        color = MaterialTheme.colorScheme.primary,
        modifier = Modifier.fillMaxWidth().semantics { liveRegion = LiveRegionMode.Polite },
    )
}

@Composable
private fun TvDetailLoadingState(onRetryCacheSync: () -> Unit, autoFocus: Boolean) {
    TvDetailStatusSurface(
        title = "Details loading",
        body = "Loading the selected title.",
        loading = true,
        tone = FerrexStageSurfaceTone.Cache,
        testTag = FerrexQaTags.namespaced("tv", "theater-plate", "status", "loading"),
        contentDescription = "Details loading.",
    )
    TvDetailActionShelf(
        buttons = listOf(
            TvDetailButton(
                key = "retry-cache",
                label = "Retry",
                role = DetailActionRole.Retry,
                enabled = true,
                testTag = FerrexQaTags.Tv.action("detail-loading", "retry-cache"),
                contentDescription = "Retry loading details",
                onSelect = onRetryCacheSync,
            ),
        ),
        surfaceKey = "detail-loading",
        focusRestorer = null,
        autoFocus = autoFocus,
    )
}

@Composable
private fun TvDetailStatusSurface(
    title: String,
    body: String,
    tone: FerrexStageSurfaceTone,
    testTag: String,
    contentDescription: String,
    modifier: Modifier = Modifier,
    loading: Boolean = false,
) {
    FerrexStageSurface(
        variant = FerrexStageSurfaceVariant.StatusSlab,
        density = DetailSurfaceInteractionMode.TvDpad.density,
        tone = tone,
        modifier = modifier.fillMaxWidth(),
        contentDescription = contentDescription,
        testTag = testTag,
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm),
            ) {
                if (loading) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(FerrexDesignTokens.Space.Xl),
                        color = MaterialTheme.colorScheme.primary,
                        strokeWidth = FerrexDesignTokens.Focus.TvRestingBorder,
                    )
                }
                TheaterPlateText(
                    text = title,
                    role = TheaterPlateTypographyRole.StatusTitle,
                    densityRole = TheaterPlateDensityRole.Tv1080p,
                )
            }
            TheaterPlateText(
                text = body,
                role = TheaterPlateTypographyRole.StatusCopy,
                densityRole = TheaterPlateDensityRole.Tv1080p,
            )
        }
    }
}

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
private fun TvDetailPageContent(
    page: DetailPageModel,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    focusRestorer: TvFocusRestorer,
    preferredSurface: String,
    presentation: DetailStagePresentation,
    playbackNotice: String?,
    railStates: MutableMap<String, androidx.compose.foundation.lazy.LazyListState>,
    onAction: (DetailPageAction) -> Unit,
    onRailItemActivated: (DetailRail, DetailRailItem) -> Unit,
) {
    val interactionMode = DetailSurfaceInteractionMode.TvDpad

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .testTag(presentation.testTag)
            .semantics { contentDescription = presentation.contentDescription },
        verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Lg),
    ) {
        // An unavailable title is a recovery destination, not a blank media hero.
        // Its status slab already supplies the title and explanation.
        if (page.emptyState == null) {
            TvDetailHero(page, presentation, imageResolutions, imageLoader, scope)
        }
        if (page.actions.isNotEmpty()) {
            val feedback = remember { BringIntoViewRequester() }
            LaunchedEffect(playbackNotice) {
                if (playbackNotice != null) {
                    androidx.compose.runtime.withFrameNanos { }
                    feedback.bringIntoView()
                }
            }
            // Keep the result beside its action and reveal both without moving
            // D-pad focus away from the user's playback control.
            Column(Modifier.fillMaxWidth().bringIntoViewRequester(feedback),
                verticalArrangement = Arrangement.spacedBy(8.dp)) {
                playbackNotice?.let { TvPlaybackNotice(it) }
                TvDetailPageActionShelf(
                    actions = page.actions,
                    presentations = presentation.actionShelf.actions,
                    surfaceKey = TvDetailFocusPolicy.SURFACE_ACTIONS,
                    focusRestorer = focusRestorer,
                    autoFocus = preferredSurface == TvDetailFocusPolicy.SURFACE_ACTIONS,
                    onAction = onAction,
                    title = null,
                    testTag = presentation.actionShelf.testTag,
                    contentDescription = presentation.actionShelf.contentDescription,
                )
            }
        }
        tvDetailVisibleSlabs(page, presentation).forEach { slab ->
            val sourceActions = if (slab.actions.isEmpty()) emptyList() else page.recovery.actions
            TvDetailStatusSlab(
                slab = slab,
                sourceActions = sourceActions,
                focusRestorer = focusRestorer,
                autoFocus = preferredSurface == TvDetailFocusPolicy.recoverySurface(slab.testTag),
                onAction = onAction,
            )
        }
        if (page.parentLinks.isNotEmpty()) {
            TvDetailActionShelf(page.parentLinks.mapIndexed { index, link -> TvDetailButton("parent-$index", link.label,
                DetailActionRole.Secondary, true, "detail-parent-$index", link.label, onSelect = {
                    onRailItemActivated(DetailRail("parents", com.ferrex.android.core.detail.DetailRailKind.Seasons, "Parents",
                        com.ferrex.android.core.detail.DetailRailState.Available, com.ferrex.android.core.detail.DetailRailCardKind.Text,
                        DetailRailActivationPolicy.Navigate, emptyList()),
                        DetailRailItem("parent-$index", link.label, null, null, null, page.hero.background, link.route))
                }) }, "detail-parents", focusRestorer, false)
        }
        page.rails.zip(presentation.rails).forEach { (rail, railPresentation) ->
            if (rail.kind == com.ferrex.android.core.detail.DetailRailKind.Seasons && page.seasonSelector != null) {
                val selector = page.seasonSelector
                if (selector.entries.size > 1) TvDetailActionShelf(selector.entries.map { season ->
                    TvDetailButton(season.stableId, (if (season.stableId == selector.selectedSeasonId) "Selected · " else "") +
                        listOfNotNull(season.title, season.badge).joinToString(" · "), DetailActionRole.Secondary, true,
                        "detail-season-${season.stableId}", season.title, onSelect = { onRailItemActivated(rail, season) })
                }, TvDetailFocusPolicy.railSurface(rail.stableKey), focusRestorer, preferredSurface == TvDetailFocusPolicy.railSurface(rail.stableKey))
                if (selector.actions.isNotEmpty()) TvDetailActionShelf(selector.actions.map { action ->
                    TvDetailButton("season-${action.kind}-${action.targetId}", action.label, action.role, action.enabled,
                        "detail-season-action-${action.kind}", action.label, disabledReason = action.disabledReason,
                        onSelect = { onAction(action) })
                }, "detail-season-actions", focusRestorer, false)
                return@forEach
            }
            val surfaceKey = TvDetailFocusPolicy.railSurface(rail.stableKey)
            TvDetailRail(
                rail = rail,
                presentation = railPresentation,
                imageResolutions = imageResolutions,
                imageLoader = imageLoader,
                serverUrl = scope.canonicalServerUrl,
                focusRestorer = focusRestorer,
                surfaceKey = surfaceKey,
                autoFocus = preferredSurface == surfaceKey,
                listState = railStates.getOrPut(rail.stableKey) { androidx.compose.foundation.lazy.LazyListState() },
                onRailItemActivated = onRailItemActivated,
            )
        }
    }
}

@Composable
private fun TvDetailHero(page: DetailPageModel, presentation: DetailStagePresentation,
    images: Map<ImageRequestKey, ImageResolution>, loader: ImageLoader?, scope: ServerCacheScope) {
    Box(Modifier.fillMaxWidth()) {
        val art = page.hero.foreground ?: page.hero.background
        val media = if (page.hero.foreground != null) presentation.heroMedia.getOrElse(1) { presentation.heroMedia.first() } else presentation.heroMedia.first()
        val artWidth = if (art.role == com.ferrex.android.core.detail.DetailArtRole.Poster) 144.dp else 230.dp
        Row(horizontalArrangement = Arrangement.spacedBy(24.dp), verticalAlignment = Alignment.Top) {
            FerrexDetailMediaObject(art, media.copy(sizing = media.sizing.copy(width = artWidth, minHeight = 0.dp, maxHeight = 230.dp), badges = emptyList()),
                images, loader, scope.canonicalServerUrl, Modifier.width(artWidth), showPlaceholderText = false)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(page.title, fontSize = 27.sp, lineHeight = 32.sp, fontWeight = FontWeight.SemiBold, color = ModernBrowseTheme.Text)
                page.subtitle?.takeIf { it.isNotBlank() }?.let { TvCompactText(it, TvCompactTextRole.WideTitle) }
                page.metadata.filter { it.kind in setOf(com.ferrex.android.core.detail.DetailMetadataKind.Descriptive, com.ferrex.android.core.detail.DetailMetadataKind.AudienceRating) }
                    .joinToString(" · ") { it.label }.takeIf { it.isNotBlank() }?.let { TvCompactText(it, TvCompactTextRole.Control) }
                page.overview?.takeIf { it.isNotBlank() }?.let { Text(it, color = ModernBrowseTheme.Muted, fontSize = 14.sp, lineHeight = 21.sp) }
                page.facts.filter { it.value.isNotBlank() && it.label !in setOf("Target file", "TMDB", "TMDB series", "Episode key") }.joinToString(" · ") { "${it.label}: ${it.value}" }
                    .takeIf { it.isNotBlank() }?.let { TvCompactText(it, TvCompactTextRole.Metadata) }
                page.watchState?.takeUnless { it.state in setOf(
                    com.ferrex.android.core.detail.DetailWatchStateKind.Unknown,
                    com.ferrex.android.core.detail.DetailWatchStateKind.Unavailable,
                ) }?.let { watch -> TvCompactText(watch.message, TvCompactTextRole.Metadata) }
                // D12: Rust's note beside Play from beginning.
                page.statusNote?.let { TvCompactText(it, TvCompactTextRole.Metadata) }
            }
        }
    }
}

private fun List<Pair<DetailPageAction, DetailActionPresentation>>.tvRenderableActionPairs(): List<Pair<DetailPageAction, DetailActionPresentation>> =
    filterNot { (action, _) -> action.kind == DetailPageActionKind.Back }

@Composable
private fun TvDetailPageActionShelf(
    actions: List<DetailPageAction>,
    presentations: List<DetailActionPresentation>,
    surfaceKey: String,
    focusRestorer: TvFocusRestorer,
    autoFocus: Boolean,
    onAction: (DetailPageAction) -> Unit,
    title: String?,
    testTag: String,
    contentDescription: String,
) {
    TvDetailActionShelf(
        buttons = actions.zip(presentations).tvRenderableActionPairs().map { (action, presentation) ->
            TvDetailButton(
                key = presentation.key,
                label = presentation.label,
                role = action.role,
                enabled = presentation.enabled,
                testTag = presentation.testTag,
                contentDescription = presentation.contentDescription,
                disabledReason = presentation.disabledReason,
                playback = action.kind in setOf(DetailPageActionKind.Play, DetailPageActionKind.Resume, DetailPageActionKind.StartOver),
                onSelect = { onAction(action) },
            )
        },
        surfaceKey = surfaceKey,
        focusRestorer = focusRestorer,
        autoFocus = autoFocus,
        title = title,
        testTag = testTag,
        contentDescription = contentDescription,
    )
}

@Composable
private fun TvDetailStatusSlab(
    slab: DetailSlabPresentation,
    sourceActions: List<DetailPageAction>,
    focusRestorer: TvFocusRestorer,
    autoFocus: Boolean,
    onAction: (DetailPageAction) -> Unit,
) {
    val recoveryPairs = sourceActions.zip(slab.actions).tvRenderableActionPairs()
    val recoverySurfaceKey = TvDetailFocusPolicy.recoverySurface(slab.testTag)
    FerrexStageSurface(
        variant = FerrexStageSurfaceVariant.StatusSlab,
        density = DetailSurfaceInteractionMode.TvDpad.density,
        tone = slab.tone,
        modifier = Modifier.fillMaxWidth(),
        contentDescription = slab.contentDescription,
        testTag = slab.testTag,
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm)) {
            TheaterPlateText(
                text = slab.title,
                role = TheaterPlateTypographyRole.StatusTitle,
                densityRole = TheaterPlateDensityRole.Tv1080p,
            )
            TheaterPlateText(
                text = slab.message,
                role = TheaterPlateTypographyRole.StatusCopy,
                densityRole = TheaterPlateDensityRole.Tv1080p,
            )
            if (recoveryPairs.isNotEmpty()) {
                TvDetailActionShelf(
                    buttons = recoveryPairs.map { (action, presentation) ->
                        TvDetailButton(
                            key = presentation.key,
                            label = presentation.label,
                            role = action.role,
                            enabled = presentation.enabled,
                            testTag = presentation.testTag,
                            contentDescription = presentation.contentDescription,
                            disabledReason = presentation.disabledReason,
                            onSelect = { onAction(action) },
                        )
                    },
                    surfaceKey = recoverySurfaceKey,
                    focusRestorer = focusRestorer,
                    autoFocus = autoFocus,
                    title = null,
                    testTag = "${slab.testTag}.actions",
                    contentDescription = "Recovery actions for ${slab.title}",
                )
            }
        }
    }
}

@Composable
private fun TvDetailRail(
    rail: DetailRail,
    presentation: DetailRailPresentation,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    serverUrl: String,
    focusRestorer: TvFocusRestorer,
    surfaceKey: String,
    autoFocus: Boolean,
    listState: androidx.compose.foundation.lazy.LazyListState,
    onRailItemActivated: (DetailRail, DetailRailItem) -> Unit,
) {
    Column(Modifier.fillMaxWidth().testTag(presentation.testTag)) {
        Column(verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm)) {
                TvCompactText(presentation.title, TvCompactTextRole.Section)


            }
            presentation.emptyOrUnavailableMessage?.let { message ->
                TheaterPlateText(
                    text = message,
                    role = TheaterPlateTypographyRole.RailSubtitle,
                    densityRole = TheaterPlateDensityRole.Tv1080p,
                )
            }
            if (rail.items.isNotEmpty()) {
                val selected = rail.items.indexOfFirst { it.selected }
                LaunchedEffect(rail.stableKey, selected) { if (selected >= 0) listState.scrollToItem(selected) }
                val pairs = remember(rail.items, presentation.items) { rail.items.zip(presentation.items) }
                val keys = pairs.map { (_, itemPresentation) -> itemPresentation.renderKey }
                val requesters = remember(keys) { keys.associateWith { FocusRequester() } }
                val restoredKey = keys.firstOrNull()?.let { fallback ->
                    focusRestorer.restoreItem(surfaceKey, keys, fallback)
                }
                val focusAllowed = LocalTvFocusAllowed.current
                RestoreTvHomeRailFocus(listState, keys, restoredKey, focusAllowed && autoFocus,
                    visibleKeys = { listState.layoutInfo.visibleItemsInfo.mapNotNull { it.key as? String } },
                    reveal = { listState.scrollToItem(it) },
                    request = { key -> runCatching { requesters[key]?.let { it.requestFocus(); true } ?: false }.getOrDefault(false) })
                LazyRow(
                    state = listState,
                    modifier = Modifier
                        .fillMaxWidth()
                        .focusGroup(),
                    horizontalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Md),
                    contentPadding = PaddingValues(7.dp),
                ) {
                    items(
                        items = pairs,
                        key = { (_, itemPresentation) -> itemPresentation.renderKey },
                    ) { (item, itemPresentation) ->
                        TvDetailRailItemCard(
                            rail = rail,
                            item = item,
                            presentation = if (rail.activationPolicy == DetailRailActivationPolicy.Play && item.route != null)
                                itemPresentation.copy(activationLabel = "Open episode details", contentDescription = "${item.title}. Open episode details.")
                                else itemPresentation,
                            imageResolutions = imageResolutions,
                            imageLoader = imageLoader,
                            serverUrl = serverUrl,
                            focusRequester = requesters[itemPresentation.renderKey],
                            onFocused = { focusRestorer.record(surfaceKey, itemPresentation.renderKey) },
                            onActivate = { onRailItemActivated(rail, item) },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun TvDetailRailItemCard(
    rail: DetailRail,
    item: DetailRailItem,
    presentation: DetailRailItemPresentation,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader?,
    serverUrl: String,
    focusRequester: FocusRequester?,
    onFocused: () -> Unit,
    onActivate: () -> Unit,
) {
    val poster = item.art.role == com.ferrex.android.core.detail.DetailArtRole.Poster
    val profile = item.art.role == com.ferrex.android.core.detail.DetailArtRole.Profile
    val width = if (poster) 132.dp else if (profile) 100.dp else 208.dp
    val media = presentation.media.copy(sizing = presentation.media.sizing.copy(width = width,
        minHeight = 0.dp, maxHeight = if (poster) 198.dp else if (profile) 150.dp else 117.dp), badges = emptyList())
    var focused by remember { mutableStateOf(false) }
    Surface(modifier = Modifier.width(width).testTag(presentation.testTag)
        .then(if (focusRequester != null) Modifier.focusRequester(focusRequester) else Modifier)
        .onFocusChanged { focused = it.isFocused; if (it.isFocused) onFocused() }
        .tvDetailRemoteActivation(presentation.activatable, onActivate)
        .detailRailItemSemantics(presentation, onActivate)
        .focusable(LocalTvFocusAllowed.current),
        shape = TvCompactGeometry.artShape, color = Color.Transparent,
        border = if (focused || item.selected) BorderStroke(if (focused) 2.dp else 1.dp, ModernBrowseTheme.Teal) else null) {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            FerrexDetailMediaObject(item.art, media, imageResolutions, imageLoader, serverUrl,
                showPlaceholderText = false)
            TvCompactText(item.title, TvCompactTextRole.CardTitle, maxLines = 2)
            item.subtitle?.let { TvCompactText(it, TvCompactTextRole.Metadata, maxLines = 2) }
            item.badge?.let { TvDetailTextBadge(it) }
            item.progress?.let { TvDetailProgressBar(it, presentation.progressLabel ?: "${item.title} progress") }
        }
    }
}

@Composable
private fun TvDetailProgressBar(progress: Float, label: String) {
    val coerced = progress.coerceIn(0f, 1f)
    Surface(
        modifier = Modifier
            .fillMaxWidth()
            .height(FerrexDesignTokens.Space.Xs)
            .semantics { contentDescription = label },
        shape = FerrexDesignTokens.Shapes.Pill,
        color = FerrexDesignTokens.Palette.SlateLine,
        contentColor = FerrexDesignTokens.Palette.SignalCyan,
    ) {
        Row(modifier = Modifier.fillMaxWidth()) {
            Surface(
                modifier = Modifier
                    .fillMaxWidth(coerced)
                    .height(FerrexDesignTokens.Space.Xs),
                color = FerrexDesignTokens.Palette.SignalCyan,
                contentColor = FerrexDesignTokens.Palette.SignalCyan,
            ) {}
        }
    }
}

@Composable
private fun TvDetailActionShelf(
    buttons: List<TvDetailButton>,
    surfaceKey: String,
    focusRestorer: TvFocusRestorer?,
    autoFocus: Boolean,
    modifier: Modifier = Modifier,
    title: String? = null,
    testTag: String = FerrexQaTags.Tv.surface(surfaceKey),
    contentDescription: String = "TV detail action shelf $surfaceKey",
) {
    if (buttons.isEmpty()) return
    val keys = buttons.map { it.key }
    val disabledReasons = buttons.mapNotNull { it.disabledReason }.distinct()
    val requesters = remember(keys) { keys.associateWith { FocusRequester() } }
    val enabledKeys = buttons.filter { it.enabled }.map { it.key }
    val restoredKey = enabledKeys.firstOrNull()?.let { fallback ->
        focusRestorer?.restoreItem(surfaceKey, enabledKeys, fallback) ?: fallback
    }
    val focusAllowed = LocalTvFocusAllowed.current
    LaunchedEffect(focusAllowed, autoFocus, restoredKey, keys) {
        if (focusAllowed && autoFocus && restoredKey != null) {
            runCatching { requesters[restoredKey]?.requestFocus() }
        }
    }
    Column(modifier.fillMaxWidth().testTag(testTag), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        title?.let { TvCompactText(it, TvCompactTextRole.Section) }
        LazyRow(Modifier.fillMaxWidth().tvCompactFocusViewport().focusGroup(),
            horizontalArrangement = Arrangement.spacedBy(12.dp), contentPadding = PaddingValues(5.dp)) {
            items(buttons, key = { it.key }) { button ->
                val playback = button.playback
                TvCompactButton(button.label, button.onSelect, enabled = button.enabled,
                    focusRequester = requesters[button.key], contentDescription = button.contentDescription,
                    testTag = button.testTag, onFocused = { focusRestorer?.record(surfaceKey, button.key) },
                    containerColor = if (playback) ModernBrowseTheme.PlayAction else ModernBrowseTheme.DetailsAction,
                    contentColor = if (playback) ModernBrowseTheme.Canvas else ModernBrowseTheme.Text,
                    modifier = Modifier.widthIn(min = 92.dp, max = 250.dp))
            }
        }
        disabledReasons.forEach { TvCompactText(it, TvCompactTextRole.Metadata) }
    }
}

@Composable
private fun TvDetailTextBadge(label: String) {
    Surface(
        shape = FerrexDesignTokens.Shapes.Pill,
        color = FerrexDesignTokens.Palette.SlateBlack.copy(alpha = 0.78f),
        contentColor = FerrexDesignTokens.Palette.TextPrimary,
        border = BorderStroke(FerrexDesignTokens.Focus.TvRestingBorder, FerrexDesignTokens.Palette.TextMuted.copy(alpha = 0.52f)),
        tonalElevation = FerrexDesignTokens.Space.None,
        shadowElevation = FerrexDesignTokens.Space.None,
        modifier = Modifier.semantics { contentDescription = label },
    ) {
        Text(
            modifier = Modifier.padding(horizontal = FerrexDesignTokens.Space.Sm, vertical = FerrexDesignTokens.Space.Xs),
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = FerrexDesignTokens.Palette.TextPrimary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

private fun Modifier.detailRailItemSemantics(
    presentation: DetailRailItemPresentation,
    onActivate: () -> Unit,
): Modifier = semantics(mergeDescendants = true) {
    contentDescription = presentation.contentDescription
    role = Role.Button
    if (presentation.activatable) {
        onClick(label = presentation.activationLabel) {
            onActivate()
            true
        }
    } else {
        disabled()
    }
}

private fun Modifier.tvDetailRemoteActivation(
    enabled: Boolean,
    onActivate: () -> Unit,
): Modifier = if (!enabled) {
    this
} else {
    onPreviewKeyEvent { event ->
        if (!event.key.isTvDetailActivationKey()) return@onPreviewKeyEvent false
        when (event.type) {
            KeyEventType.KeyDown -> true
            KeyEventType.KeyUp -> {
                onActivate()
                true
            }
            else -> false
        }
    }
}

private fun Key.isTvDetailActivationKey(): Boolean = this == Key.DirectionCenter || this == Key.Enter || this == Key.NumPadEnter

/** D11 on TV: a movie's or episode's global watch record supplies the toggle, Undo last and Retry. */
internal fun DetailPageModel.withManualWatch(manual: com.ferrex.android.ui.detail.PhoneDetailManualWatch?): DetailPageModel =
    if (manual == null) this else copy(actions = actions.filterNot {
        it.kind in setOf(DetailPageActionKind.MarkWatched, DetailPageActionKind.MarkUnwatched)
    } + manual.actions.map { it.first })

/** The global watch record's own actions dispatch to it, never to the page's; a disabled one does nothing. */
internal fun com.ferrex.android.ui.detail.PhoneDetailManualWatch?.claims(action: DetailPageAction,
    run: ((() -> kotlinx.coroutines.Deferred<com.ferrex.android.core.watch.ManualWatchOutcome>) -> Unit)?): Boolean {
    if (this == null || actions.none { it.first == action }) return false
    dispatch(action)?.let { run?.invoke(it) }
    return true
}

private fun DetailPageAction.dispatchDetailAction(
    page: DetailPageModel,
    manualWatch: com.ferrex.android.ui.detail.PhoneDetailManualWatch?,
    onManualWatch: ((() -> kotlinx.coroutines.Deferred<com.ferrex.android.core.watch.ManualWatchOutcome>) -> Unit)?,
    onBack: () -> Unit,
    onRetryCacheSync: () -> Unit,
    onClearSelectedCache: () -> Unit,
    onClearAllCache: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onRetryWatch: () -> Unit,
    onClearProgress: (String) -> Unit,
    onMarkMovieWatched: (String, Boolean) -> Unit,
    onMarkEpisodeWatched: (String, Boolean) -> Unit,
    onMarkSeriesWatched: (Long, Boolean) -> Unit,
    onBulkWatch: ((com.ferrex.android.core.watch.BulkWatchScope, Boolean) -> Unit)? = null,
    onPlaybackContract: (PlaybackRouteContract) -> Unit,
    onOpenDiagnostics: () -> Unit,
    onSave: (() -> Unit)? = null,
    retainedFocusRestorer: TvFocusRestorer? = null,
    retainedScrollState: ScrollState? = null,
) {
    playbackContract?.let {
        onPlaybackContract(it)
        return
    }
    if (kind in setOf(DetailPageActionKind.MarkWatched,DetailPageActionKind.MarkUnwatched)) {
        val scope=bulkScope ?: com.ferrex.android.ui.watch.aggregateScope(page)
        if (scope!=null) {onBulkWatch?.invoke(scope,kind==DetailPageActionKind.MarkWatched);return}
    }
    if (manualWatch.claims(this, onManualWatch)) return
    when (kind) {
        DetailPageActionKind.Back -> onBack()
        DetailPageActionKind.RetryCache -> onRetryCacheSync()
        DetailPageActionKind.ClearSelectedCache -> onClearSelectedCache()
        DetailPageActionKind.ClearAllCache -> onClearAllCache()
        DetailPageActionKind.ChangeServer -> onChangeServer()
        DetailPageActionKind.ResetConnection -> onResetConnection()
        DetailPageActionKind.Diagnostics -> onOpenDiagnostics()
        // Undo last is the global watch record's only (above).
        DetailPageActionKind.UndoWatch -> Unit
        DetailPageActionKind.RetryWatch -> onRetryWatch()
        DetailPageActionKind.ClearProgress -> targetId?.let(onClearProgress)
        DetailPageActionKind.MarkWatched,
        DetailPageActionKind.MarkUnwatched -> dispatchWatchToggle(
            page = page,
            onMarkMovieWatched = onMarkMovieWatched,
            onMarkEpisodeWatched = onMarkEpisodeWatched,
            onMarkSeriesWatched = onMarkSeriesWatched,
        )
        DetailPageActionKind.Resume,
        DetailPageActionKind.Play,
        DetailPageActionKind.StartOver -> Unit
    }
}

private fun DetailPageAction.dispatchWatchToggle(
    page: DetailPageModel,
    onMarkMovieWatched: (String, Boolean) -> Unit,
    onMarkEpisodeWatched: (String, Boolean) -> Unit,
    onMarkSeriesWatched: (Long, Boolean) -> Unit,
) {
    val id = targetId ?: return
    val watched = targetWatched ?: (kind == DetailPageActionKind.MarkWatched)
    when (page.kind) {
        DetailPageKind.Movie -> onMarkMovieWatched(id, watched)
        DetailPageKind.Episode -> onMarkEpisodeWatched(id, watched)
        DetailPageKind.Series,
        DetailPageKind.Season -> Unit // Season scope is handled by the atomic bulk confirmation above.
        DetailPageKind.MissingDetail -> Unit
    }
}

private fun DetailRailActivationPolicy.disabledHint(): String = when (this) {
    DetailRailActivationPolicy.Navigate -> "Open details unavailable"
    DetailRailActivationPolicy.Play -> "Playback unavailable"
    DetailRailActivationPolicy.Disabled -> "Reference only"
}

private fun DetailActionRole.focusableStyle(): TvFocusableStyle = when (this) {
    DetailActionRole.Primary,
    DetailActionRole.Retry -> TvFocusableStyle.Primary
    DetailActionRole.DestructiveReset -> TvFocusableStyle.Destructive
    DetailActionRole.Secondary,
    DetailActionRole.Cache,
    DetailActionRole.Diagnostics,
    DetailActionRole.Back -> TvFocusableStyle.Secondary
}

private fun DetailActionRole.statusTone(): FerrexStatusTone = when (this) {
    DetailActionRole.Primary -> FerrexStatusTone.Primary
    DetailActionRole.Retry -> FerrexStatusTone.Retry
    DetailActionRole.Cache -> FerrexStatusTone.Cache
    DetailActionRole.DestructiveReset -> FerrexStatusTone.DestructiveReset
    DetailActionRole.Secondary,
    DetailActionRole.Diagnostics,
    DetailActionRole.Back -> FerrexStatusTone.Secondary
}

private data class TvDetailButton(
    val key: String,
    val label: String,
    val role: DetailActionRole,
    val enabled: Boolean,
    val testTag: String,
    val contentDescription: String,
    val disabledReason: String? = null,
    val playback: Boolean = false,
    val onSelect: () -> Unit,
)
