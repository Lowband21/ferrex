package com.ferrex.android.ui.home

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexStatusAction
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.ui.connections.PhonePoster
import com.ferrex.android.ui.connections.PosterShape
import com.ferrex.android.core.collections.CollectionMediaId
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import com.ferrex.android.ui.theme.ColorToken
import com.ferrex.android.ui.theme.FerrexLayoutPolicy
import com.ferrex.android.ui.theme.Look
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.appearance.LocalSelectedBackground
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.browse.HomeBackdropModels
import com.ferrex.android.core.browse.LibraryBrowseModels
import com.ferrex.android.core.home.HomeContinueEntry
import com.ferrex.android.core.home.homeContinueEntries
import com.ferrex.android.core.home.HomeFeatureCard
import com.ferrex.android.core.home.HomeRowState
import com.ferrex.android.core.home.HomeFeatureRow
import com.ferrex.android.core.home.HomeFeatureState
import com.ferrex.android.core.home.HomePresentationActions
import com.ferrex.android.core.home.HomeRowDestination
import com.ferrex.android.core.home.HomeRowKind
import com.ferrex.android.core.home.HomeStatus
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.mediaart.MediaArtGrounding
import com.ferrex.android.core.mediaart.MediaArtObject
import com.ferrex.android.core.mediaart.MediaArtRequest
import com.ferrex.android.core.mediaart.MediaArtTargetIdentity
import com.ferrex.android.core.theaterplate.TheaterPlateColor
import com.ferrex.android.core.theaterplate.TheaterPlateImageSource
import com.ferrex.android.core.theaterplate.TheaterPlateImageSourceKind
import com.ferrex.android.core.theaterplate.TheaterPlateSourceContext
import com.ferrex.android.core.theaterplate.TheaterPlateViewport
import com.ferrex.android.core.watch.ContinueWatchingCard
import com.ferrex.android.core.watch.ContinueWatchingProgressState
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.FerrexMobileContinueCard
import com.ferrex.android.ui.components.FerrexMobileMediaCard
import com.ferrex.android.ui.components.FerrexMobileMediaRail
import com.ferrex.android.ui.components.FerrexStatusTone
import com.ferrex.android.ui.components.MobileMediaCardLayout
import com.ferrex.android.ui.components.MobileMediaCardState
import com.ferrex.android.ui.components.MobileMediaWatchState
import com.ferrex.android.ui.components.PhoneMediaColors
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceVariant
import com.ferrex.android.ui.theaterplate.TheaterPlateResolvedBackdrop
import com.ferrex.android.ui.theaterplate.TheaterPlateStage
import com.ferrex.android.ui.theaterplate.rememberTheaterPlateResolvedBackdropState
import com.ferrex.android.ui.theaterplate.stageColor
import com.ferrex.android.ui.theaterplate.stageGround
import com.ferrex.android.ui.theaterplate.stageTone
import com.ferrex.android.ui.theaterplate.toTheaterPlateBackdropAdaptation
import com.ferrex.android.ui.theaterplate.tokens

@Composable
internal fun HomeDestinationContent(
    listState: LazyListState,
    contentPadding: PaddingValues,
    state: SignedInSession,
    connectionStatus: AuthenticatedConnectionUi,
    playbackNotice: String?,
    freshness: LibraryFreshness,
    homeFeature: HomeFeatureState,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoaderAvailable: Boolean,
    imageLoader: coil.ImageLoader?,
    scope: ServerCacheScope,
    onRetryContinue: () -> Unit,
    onSelectHome: (String, String) -> Unit,
    onOpenLibraries: () -> Unit,
    onOpenSearch: () -> Unit,
    onOpenAccountServer: () -> Unit,
    onRetryConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
    actions: HomePresentationActions? = null,
    channelRows: Map<String, PhoneHomeChannelsRowBinding> = emptyMap(),
    suggestions: CatalogSuggestions? = null,
) {
    val onDetails = actions?.onDetails ?: onSelectHome
    playbackNotice?.let { FerrexFeedback("Playback", it, testTag = FerrexQaTags.Phone.HomeHeader) }
    if (phoneHomeShouldShowStatusNotices(connectionStatus.showNotice, freshness)) {
        ConnectionFeedback(connectionStatus, onRetryConnection, onOpenAccountServer)
        if (homeStageHasCacheRecoveryState(freshness) &&
            !(connectionStatus.visible && freshness is LibraryFreshness.StaleOffline)) {
            val copy = LibraryBrowseModels.libraryStatusCopy(freshness)
            FerrexFeedback(copy.title, copy.detail, FeedbackKind.WarningToast,
                action = FerrexStatusAction("Open recovery", onClick = onOpenAccountServer))
        }
    }
    if (homeFeature.rows.isNotEmpty() && homeFeature.status != HomeStatus.Ready) {
        if (homeFeature.status in listOf(HomeStatus.Idle, HomeStatus.Loading, HomeStatus.Unbound)) {
            FerrexFeedback(homeFeature.title, kind = FeedbackKind.Progress)
        } else {
            FerrexFeedback(homeFeature.title, homeFeature.message, FeedbackKind.WarningToast,
                action = FerrexStatusAction("Retry Home", onClick = onRetryContinue))
        }
    }
    BoxWithConstraints(Modifier.fillMaxSize().padding(contentPadding)) {
        val availableHeight = maxHeight
        val viewport = remember(maxWidth, maxHeight) { TheaterPlateViewport.fromLogicalSize(maxWidth.value, maxHeight.value) }
        val density = FerrexStageDensityFamily.forViewport(viewport)
        val stageContext = remember(viewport, connectionStatus.online, freshness.label, Look.colors) { homeStageSourceContext(viewport, connectionStatus, freshness) }
        val candidates = remember(homeFeature) { HomeBackdropModels.candidatesFromCards(homeFeature.cards) }
        val backdropState = remember(candidates, imageResolutions, connectionStatus.online, freshness.label) {
            HomeBackdropModels.resolveStage(candidates, imageResolutions, homeStageHasStaleOrOfflineState(connectionStatus, freshness))
        }
        val resolved = rememberTheaterPlateResolvedBackdropState(scope, backdropState, imageLoader, stageContext)
        val adaptation = backdropState.toTheaterPlateBackdropAdaptation(imageLoaderAvailable && imageLoader != null)
        TheaterPlateStage(
            showStateLabel = false, paintBackground = !LocalSelectedBackground.current,
            analysis = resolved.analysis, adaptation = adaptation, density = density,
            contentPadding = PaddingValues(0.dp), contentMaxWidth = maxWidth,
            modifier = Modifier.fillMaxSize().testTag(FerrexQaTags.Phone.Home),
            backdrop = if (resolved.canRenderBackdrop) { { TheaterPlateResolvedBackdrop(resolved) } } else null,
        ) {
            PhonePageColumn(
                state = listState, modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (suggestions != null) item("catalog-suggestions") { SuggestedMedia(suggestions) }
                if (homeFeature.rows.isEmpty() && suggestions == null) item("home-service-status") {
                    HomeEmptyState(homeFeature.title, homeFeature.message, density,
                        loading = homeFeature.status in listOf(HomeStatus.Idle, HomeStatus.Loading, HomeStatus.Unbound),
                        action = HomeStageAction("Retry Home", FerrexActionRole.Retry, onRetryContinue))
                }
                items(homeFeature.rows, key = { it.key }) { row ->
                    when {
                        row.kind == HomeRowKind.Channels && row.key in channelRows -> PhoneHomeChannelsRow(row.key, row.title, channelRows.getValue(row.key),
                            imageResolutions, imageLoader.takeIf { imageLoaderAvailable },
                            unavailableReason = row.subtitle.takeIf { row.state == HomeRowState.Unavailable })
                        row.kind == HomeRowKind.ContinueWatching -> HomeContinueSection(row, imageResolutions,
                            imageLoader.takeIf { imageLoaderAvailable }, scope, onRetryContinue,
                            onSelect = { onDetails(row.key, it.card.stableKey) },
                            onSave = actions?.onSave?.let { save -> { item ->
                                item.openRoute?.let { save(row.key, item.card.stableKey, it, item.card.title) }
                            } },
                            onConnections = actions?.onConnections?.let { links -> { item -> item.openRoute?.let { links(row.key, item.card.stableKey, it) } } }, channels = channelRows[row.key],
                            onPlay = actions?.onPlay?.let { play -> { item: HomeFeatureCard -> play(row.key, item.card.stableKey) } })
                        row.items.isEmpty() -> HomeEmptyState(row.title, row.subtitle, density,
                            variant = FerrexStageSurfaceVariant.EmptyState,
                            action = actions?.onOpenRow?.takeIf { row.destination is HomeRowDestination.Collection }?.let { open ->
                                HomeStageAction("See all", FerrexActionRole.Secondary) { open(row.key) }
                            })
                        else -> HomeShelfSection(row, imageResolutions, imageLoaderAvailable, imageLoader, scope, density, availableHeight = availableHeight,
                            onSelect = { onDetails(row.key, it.card.stableKey) },
                            onSave = actions?.onSave?.let { save -> { item ->
                                item.openRoute?.let { save(row.key, item.card.stableKey, it, item.card.title) }
                            } },
                            onConnections = actions?.onConnections?.let { links -> { item -> item.openRoute?.let { links(row.key, item.card.stableKey, it) } } },
                            onOpenRow = actions?.onOpenRow?.takeIf { row.destination is HomeRowDestination.Collection }?.let { open -> { open(row.key) } })
                    }
                }
            }
        }
    }
}

@Composable
internal fun ConnectionFeedback(
    status: AuthenticatedConnectionUi,
    retry: () -> Unit,
    account: () -> Unit,
) {
    if (status.showNotice) FerrexFeedback(status.title, status.message, FeedbackKind.WarningToast, actions = buildList {
        if (status.retryEnabled) add(FerrexStatusAction(status.retryLabel, onClick = retry))
        add(FerrexStatusAction("Open Account", onClick = account))
    })
}

internal data class HomeStageAction(
    val label: String,
    val role: FerrexActionRole,
    val onClick: () -> Unit,
)

@Composable
internal fun HomeEmptyState(
    title: String,
    body: String,
    density: FerrexStageDensityFamily,
    modifier: Modifier = Modifier,
    variant: FerrexStageSurfaceVariant = FerrexStageSurfaceVariant.StatusSlab,
    tone: FerrexStatusTone = FerrexStatusTone.Secondary,
    loading: Boolean = false,
    action: HomeStageAction? = null,
    contentDescription: String = title,
) {
    Column(
        modifier.fillMaxWidth().padding(16.dp).semantics { this.contentDescription = contentDescription },
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (loading) CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
        Text(title, style = MaterialTheme.typography.titleMedium, color = PhoneMediaColors.Primary)
        if (body.isNotBlank()) Text(body, style = MaterialTheme.typography.bodyMedium, color = PhoneMediaColors.Secondary)
        action?.let { TextButton(onClick = it.onClick) { Text(it.label, color = PhoneMediaColors.Accent) } }
    }
}

@Composable
internal fun HomeContinueSection(
    row: HomeFeatureRow,
    resolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: coil.ImageLoader?,
    scope: ServerCacheScope,
    onRetry: () -> Unit,
    onSelect: (HomeFeatureCard) -> Unit,
    onConnections: ((HomeFeatureCard) -> Unit)? = null,
    onSave: ((HomeFeatureCard) -> Unit)? = null,
    onPlay: ((HomeFeatureCard) -> Unit)? = null,
    channels: PhoneHomeChannelsRowBinding? = null,
) {
    Column(Modifier.fillMaxWidth().testTag(FerrexQaTags.Phone.ContinueWatching)) {
        PhoneSectionHeading(row.title)
        if (row.items.isEmpty() && channels?.channelIds.isNullOrEmpty()) {
            HomeEmptyState(if (row.state == HomeRowState.Unavailable) "Continue watching unavailable" else "Nothing in progress",
                row.subtitle, FerrexStageDensityFamily.Compact,
                action = if (row.state == HomeRowState.Unavailable) HomeStageAction("Retry", FerrexActionRole.Retry, onRetry) else null)
        } else {
            val entries = remember(row.items, channels?.channelIds, channels?.placements, channels?.presentation) {
                homeContinueEntries(row, channels?.channelIds.orEmpty(), channels?.placements.orEmpty(), channels?.presentation)
            }
            androidx.compose.foundation.lazy.LazyRow(
                state = channels?.listState ?: androidx.compose.foundation.lazy.rememberLazyListState(),
                horizontalArrangement = Arrangement.spacedBy(12.dp), contentPadding = PaddingValues(vertical = 3.dp),
            ) {
                items(entries, key = { it.key }) { entry ->
                    when (entry) {
                        is HomeContinueEntry.Channel -> {
                            val actions = channels?.actions?.get(entry.id)
                            val art = MediaArtObject.forCategory(BrowseImageCategory.Backdrop,
                                request = entry.art?.let { MediaArtRequest(it) }, fallbackLabel = "No backdrop",
                                grounding = MediaArtGrounding.Flat,
                                targetIdentity = MediaArtTargetIdentity(row.surfaceKey, entry.key, entry.title))
                            FerrexMobileContinueCard(entry.title, entry.programme, art, entry.art?.let(resolutions::get),
                                imageLoader, scope.canonicalServerUrl,
                                MobileMediaCardState(enabled = !entry.unavailable && actions?.onOpen != null, progressFraction = entry.progress),
                                onClick = { actions?.onOpen?.invoke() }, modifier = Modifier.width(180.dp),
                                testTag = "home-continue.channel.${entry.id}",
                                onPlay = actions?.play?.takeIf { it.enabled && !entry.unavailable }?.onPlay,
                                playLabel = if (entry.progress != null) "Resume channel" else actions?.play?.label ?: "Play channel",
                                channel = true, channelBackdrop = entry.backdrop, caption = null)
                        }
                        is HomeContinueEntry.Media -> {
                            val item = entry.item
                            val card = item.card
                            val artKey = card.backdropKey
                            val art = MediaArtObject.forCategory(BrowseImageCategory.Backdrop,
                                request = artKey?.let { MediaArtRequest(it, card.backdropFallbackPath) }, fallbackLabel = "No backdrop",
                                grounding = MediaArtGrounding.Flat,
                                targetIdentity = MediaArtTargetIdentity(row.surfaceKey, card.stableKey, card.title))
                            // This 180 dp backdrop fits two touch targets above the title and Play.
                            // A tap still opens Details when Save takes the first row.
                            val save = item.posterSave(onSave)
                            PhonePoster(card.title, scope to (item.openRoute ?: card.route),
                                onConnections = onConnections?.takeIf { item.openRoute != null }?.let { links -> { links(item) } },
                                onDetails = if (save == null) ({ onSelect(item) }) else null,
                                onSave = save, shape = PosterShape.Landscape,
                            ) { actions ->
                                FerrexMobileContinueCard(card.title, card.subtitle, art, artKey?.let(resolutions::get), imageLoader,
                                    scope.canonicalServerUrl, continueWatchingCardState(item.continueCard).copy(enabled = item.openRoute != null),
                                    onClick = { onSelect(item) }, modifier = actions.width(180.dp),
                                    testTag = "home-continue.${row.key}.${card.stableKey}",
                                    onPlay = onPlay?.takeIf { item.playRoute != null }?.let { play -> { play(item) } },
                                    playLabel = item.playLabel, resumeLabel = item.resumeLabel, caption = item.continueCaption)
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
internal fun HomeShelfSection(
    shelf: HomeFeatureRow,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoaderAvailable: Boolean,
    imageLoader: coil.ImageLoader?,
    scope: ServerCacheScope,
    density: FerrexStageDensityFamily,
    availableHeight: Dp,
    onSelect: (HomeFeatureCard) -> Unit,
    onConnections: ((HomeFeatureCard) -> Unit)? = null,
    onSave: ((HomeFeatureCard) -> Unit)? = null,
    onOpenRow: (() -> Unit)? = null,
) {
    BoxWithConstraints {
        val cardWidth = FerrexLayoutPolicy(maxWidth, availableHeight, LocalDensity.current.fontScale).railCardWidth()
        FerrexMobileMediaRail(shelf.key, shelf.title, shelf.items, { it.card.stableKey }, density,
            headerActionLabel = "See all", onHeaderAction = onOpenRow) { item, identity ->
            val card = item.card
            PhonePoster(card.title, scope to (item.openRoute ?: card.route),
                onConnections = onConnections?.takeIf { item.openRoute != null }?.let { links -> { links(item) } },
                onDetails = { onSelect(item) }, onSave = item.posterSave(onSave),
            ) { actions ->
                FerrexMobileMediaCard(
                    title = card.title, subtitle = card.subtitle, metadata = null,
                    art = mobilePosterArt(card.imageKey, card.publicFallbackPath, "No poster", shelf.surfaceKey, identity.renderKey, card.title),
                    resolution = card.imageKey?.let(imageResolutions::get), imageLoader = imageLoader.takeIf { imageLoaderAvailable },
                    serverUrl = scope.canonicalServerUrl, layout = MobileMediaCardLayout.Grid, alignTitleRows = true,
                    state = MobileMediaCardState(enabled = item.openRoute != null), modifier = actions.width(cardWidth),
                    onClick = { onSelect(item) },
                )
            }
        }
    }
}

private fun HomeFeatureCard.posterSave(save: ((HomeFeatureCard) -> Unit)?): (() -> Unit)? {
    val route = openRoute ?: return null
    if (save == null || route.libraryId == null || CollectionMediaId.saveTarget(route) == null) return null
    return { save(this) }
}

internal fun continueWatchingCardState(
    card: ContinueWatchingCard,
    actionRole: FerrexActionRole = FerrexActionRole.Secondary,
): MobileMediaCardState = MobileMediaCardState(
    enabled = card.route.libraryId != null,
    progressFraction = card.progressFraction,
    progressLabel = card.progressLabel,
    watchState = card.progressState.toMobileWatchState(),
    actionLabel = "Open",
    actionRole = actionRole,
)

internal fun ContinueWatchingProgressState.toMobileWatchState(): MobileMediaWatchState = when (this) {
    ContinueWatchingProgressState.Pending -> MobileMediaWatchState.Unwatched
    ContinueWatchingProgressState.InProgress -> MobileMediaWatchState.InProgress
    ContinueWatchingProgressState.Watched -> MobileMediaWatchState.Watched
}

internal fun phoneHomeShouldShowStatusNotices(
    connectionVisible: Boolean,
    freshness: LibraryFreshness,
): Boolean = connectionVisible || homeStageHasCacheRecoveryState(freshness)

internal fun homeStageSourceContext(
    viewport: TheaterPlateViewport,
    connectionStatus: AuthenticatedConnectionUi,
    freshness: LibraryFreshness,
): TheaterPlateSourceContext = TheaterPlateSourceContext(
    source = TheaterPlateImageSource.fallback(TheaterPlateImageSourceKind.GeneratedFallback),
    viewport = viewport,
    themeColor = homeStageSeedColor(connectionStatus, freshness),
    defaultColor = stageGround(),
    ground = stageGround(),
)

internal fun homeStageSeedColor(
    connectionStatus: AuthenticatedConnectionUi,
    freshness: LibraryFreshness,
): TheaterPlateColor = when {
    !connectionStatus.online -> stageColor(ColorToken.SlateLine)
    freshness is LibraryFreshness.ErrorRetryable -> stageColor(ColorToken.StatusErrorDim)
    freshness is LibraryFreshness.CorruptRebuilding -> stageColor(ColorToken.PrivateVioletDim)
    freshness is LibraryFreshness.SeriesCacheIncomplete && freshness.syncInProgress -> stageColor(ColorToken.SignalBlue)
    freshness is LibraryFreshness.StaleOffline ||
        freshness is LibraryFreshness.SeriesCacheIncomplete && !freshness.paused -> stageTone(TheaterPlateColor.rgb(71, 85, 105), near = ColorToken.SlateLine)
    freshness is LibraryFreshness.Fresh -> stageColor(ColorToken.SignalCyanDim)
    freshness is LibraryFreshness.Syncing -> stageColor(ColorToken.SignalBlue)
    LibraryFreshness.Empty == freshness -> stageColor(ColorToken.PosterFallback)
    else -> stageGround()
}

internal fun homeStageHasStaleOrOfflineState(
    connectionStatus: AuthenticatedConnectionUi,
    freshness: LibraryFreshness,
): Boolean = !connectionStatus.online || homeStageHasCacheRecoveryState(freshness)

internal fun homeStageHasCacheRecoveryState(freshness: LibraryFreshness): Boolean = when (freshness) {
    LibraryFreshness.Empty,
    LibraryFreshness.Syncing,
    is LibraryFreshness.Fresh -> false
    is LibraryFreshness.SeriesCacheIncomplete -> !freshness.syncInProgress && !freshness.paused
    is LibraryFreshness.StaleOffline,
    is LibraryFreshness.CorruptRebuilding,
    is LibraryFreshness.ErrorRetryable -> true
}
