package com.ferrex.android.ui.home

import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.ui.connections.PhonePoster
import com.ferrex.android.ui.connections.PosterShape
import com.ferrex.android.core.collections.CollectionMediaId
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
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
import com.ferrex.android.ui.theme.FerrexLayoutPolicy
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
) {
    val onDetails = actions?.onDetails ?: onSelectHome
    BoxWithConstraints(Modifier.fillMaxSize().padding(contentPadding)) {
        val availableHeight = maxHeight
        val viewport = remember(maxWidth, maxHeight) { TheaterPlateViewport.fromLogicalSize(maxWidth.value, maxHeight.value) }
        val density = FerrexStageDensityFamily.forViewport(viewport)
        val stageContext = remember(viewport, connectionStatus.online, freshness.label) { homeStageSourceContext(viewport, connectionStatus, freshness) }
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
                if (playbackNotice != null) item("home-status") {
                    HomeHeader(playbackNotice, density)
                }
                if (phoneHomeShouldShowStatusNotices(connectionStatus.visible, freshness)) item("home-connection-recovery") {
                    HomeStatusBands(connectionStatus, freshness, density, onRetryConnection, onOpenAccountServer)
                }
                if (homeFeature.status != HomeStatus.Ready || homeFeature.rows.isEmpty()) item("home-service-status") {
                    HomeStageStatusBand(homeFeature.title, homeFeature.message, density,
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
                        row.items.isEmpty() -> HomeStageStatusBand(row.title, row.subtitle, density,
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
internal fun HomeStatusBands(
    connectionStatus: AuthenticatedConnectionUi,
    freshness: LibraryFreshness,
    density: FerrexStageDensityFamily,
    onRetryConnection: () -> Unit,
    onOpenAccountServer: () -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(density.tokens().surfaceGap)) {
        if (connectionStatus.visible) {
            HomeStageStatusBand(
                title = connectionStatus.title,
                body = connectionStatus.message,
                density = density,
                tone = if (connectionStatus.retryEnabled) FerrexStatusTone.Retry else FerrexStatusTone.StaleOffline,
                action = if (connectionStatus.retryEnabled) {
                    HomeStageAction(
                        label = connectionStatus.retryLabel,
                        role = FerrexActionRole.Retry,
                        onClick = onRetryConnection,
                    )
                } else {
                    null
                },
            )
        }

        if (homeStageHasCacheRecoveryState(freshness)) {
            val cacheStatus = LibraryBrowseModels.libraryStatusCopy(freshness)
            HomeStageStatusBand(
                title = "Library cache • ${cacheStatus.title}",
                body = cacheStatus.detail,
                density = density,
                variant = FerrexStageSurfaceVariant.StatusSlab,
                tone = freshness.statusTone(),
                action = HomeStageAction(
                    label = "Open recovery",
                    role = freshness.statusTone().toActionRole(),
                    onClick = onOpenAccountServer,
                ),
            )
        }
    }
}

internal data class HomeStageAction(
    val label: String,
    val role: FerrexActionRole,
    val onClick: () -> Unit,
)

@Composable
internal fun HomeStageStatusBand(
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
    Column(modifier.fillMaxWidth().semantics { this.contentDescription = contentDescription }) {
        androidx.compose.material3.HorizontalDivider(color = PhoneMediaColors.Line)
        Row(Modifier.padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (loading) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(title, style = MaterialTheme.typography.titleSmall.copy(fontSize = 13.sp, lineHeight = 18.sp), color = PhoneMediaColors.Primary)
                if (body.isNotBlank()) Text(body, style = MaterialTheme.typography.bodySmall.copy(fontSize = 11.sp, lineHeight = 16.sp), color = PhoneMediaColors.Secondary)
            }
            action?.let { TextButton(onClick = it.onClick, modifier = Modifier.heightIn(min = 48.dp)) { Text(it.label, fontSize = 12.sp, color = PhoneMediaColors.Accent) } }
        }
        androidx.compose.material3.HorizontalDivider(color = PhoneMediaColors.Line)
    }
}

@Composable
internal fun HomeHeader(
    playbackNotice: String,
    density: FerrexStageDensityFamily,
) {
    Column(Modifier.fillMaxWidth().testTag(FerrexQaTags.Phone.HomeHeader), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        HomeStageStatusBand("Playback notice", playbackNotice, density)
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
            HomeStageStatusBand(if (row.state == HomeRowState.Unavailable) "Continue watching unavailable" else "Nothing in progress",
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
    defaultColor = TheaterPlateColor.DefaultStage,
)

internal fun homeStageSeedColor(
    connectionStatus: AuthenticatedConnectionUi,
    freshness: LibraryFreshness,
): TheaterPlateColor = when {
    !connectionStatus.online -> TheaterPlateColor.rgb(51, 65, 85)
    freshness is LibraryFreshness.ErrorRetryable -> TheaterPlateColor.rgb(127, 29, 29)
    freshness is LibraryFreshness.CorruptRebuilding -> TheaterPlateColor.rgb(49, 46, 129)
    freshness is LibraryFreshness.SeriesCacheIncomplete && freshness.syncInProgress -> TheaterPlateColor.rgb(56, 189, 248)
    freshness is LibraryFreshness.StaleOffline ||
        freshness is LibraryFreshness.SeriesCacheIncomplete && !freshness.paused -> TheaterPlateColor.rgb(71, 85, 105)
    freshness is LibraryFreshness.Fresh -> TheaterPlateColor.rgb(22, 78, 99)
    freshness is LibraryFreshness.Syncing -> TheaterPlateColor.rgb(56, 189, 248)
    LibraryFreshness.Empty == freshness -> TheaterPlateColor.rgb(30, 41, 59)
    else -> TheaterPlateColor.DefaultStage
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
