package com.ferrex.android.ui.detail

import com.ferrex.android.core.detail.storyCatchUp

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import coil.ImageLoader
import coil.compose.AsyncImage
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.detail.DetailPageAction
import com.ferrex.android.core.detail.DetailPageActionKind
import com.ferrex.android.core.detail.DetailPageKind
import com.ferrex.android.core.detail.withBulkWatchAvailability
import com.ferrex.android.core.detail.DetailPageMapper
import com.ferrex.android.core.detail.DetailPageModel
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.detail.DetailRail
import com.ferrex.android.core.detail.DetailRailItem
import com.ferrex.android.core.detail.DetailRailActivationPolicy
import com.ferrex.android.core.detail.EpisodesAvailability
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.image.ImageResolution
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.mediaart.MediaArtFallbackPolicy
import com.ferrex.android.core.mediaart.MediaArtVisualState
import com.ferrex.android.core.mediaart.runtimeFallback
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.theaterplate.TheaterPlateAnalyzer
import com.ferrex.android.core.theaterplate.TheaterPlateViewport
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.core.watch.GlobalWatchPresentation
import com.ferrex.android.core.watch.ManualWatchOutcome
import com.ferrex.android.core.watch.ManualWatchPhase
import kotlinx.coroutines.Deferred
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.TheaterPlateText
import com.ferrex.android.ui.components.TheaterPlateTypographyRole
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theaterplate.FerrexStageSurface
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceTone
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceTreatment
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceVariant
import com.ferrex.android.ui.theaterplate.TheaterPlateStage
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.ModernBrowseTypography

@Composable
internal fun PhoneDetailScreen(
    detailResult: DetailLoadResult,
    watchState: WatchRepositoryState,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoaderAvailable: Boolean,
    imageLoader: ImageLoader?,
    scope: ServerCacheScope,
    preparedPlaybackContract: PlaybackRouteContract?,
    connectionStatus: AuthenticatedConnectionUi,
    actionNotice: String?,
    onBack: () -> Unit,
    onRetryConnection: () -> Unit,
    onRetryCacheSync: () -> Unit,
    onClearSelectedCache: () -> Unit,
    onClearAllCache: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onRetryWatch: () -> Unit,
    onRetryEpisodes: () -> Unit,
    onClearProgress: (String) -> Unit,
    onMarkMovieWatched: (String, Boolean) -> Unit,
    onMarkEpisodeWatched: (String, Boolean) -> Unit,
    onMarkSeriesWatched: (Long, Boolean) -> Unit,
    onPlaybackContract: (PlaybackRouteContract) -> Unit,
    onOpenDiagnostics: () -> Unit = {},
    libraryFreshness: LibraryFreshness? = null,
    onOpenDetail: (MediaRouteArgs) -> Unit = {},
    onConnections: (() -> Unit)? = null,
    onSave: (() -> Unit)? = null,
    callerLabel: String? = null,
    manualWatch: GlobalWatchPresentation? = null,
    onManualWatch: ((() -> Deferred<ManualWatchOutcome>) -> Unit)? = null,
    seriesFollow: PhoneDetailFollow? = null,
    onOpenNowPlaying: (() -> Unit)? = null,
    listState: androidx.compose.foundation.lazy.LazyListState? = null,
    onPlayOn: ((PlaybackRouteContract) -> Boolean)? = null,
    onCatchUp: ((PlaybackRouteContract) -> Unit)? = null,
    placeHost: StoryPlaceHost? = null,
) {
    val bulkActions = com.ferrex.android.ui.watch.LocalBulkWatchActions.current
    val surfacedFreshness = remember(libraryFreshness) {
        libraryFreshness?.takeUnless { it is LibraryFreshness.Fresh }
    }
    val ordinaryPage = remember(
        detailResult,
        watchState,
        imageResolutions,
        surfacedFreshness,
        connectionStatus.networkActionsEnabled,
        connectionStatus.networkActionMessage,
        bulkActions?.available,
    ) {
        DetailPageMapper.toPage(
            result = detailResult,
            watchState = watchState,
            libraryFreshness = surfacedFreshness,
            imageResolutions = imageResolutions,
            networkActionsEnabled = connectionStatus.networkActionsEnabled,
            networkActionMessage = connectionStatus.networkActionMessage,
        ).withBulkWatchAvailability(bulkActions?.available == true)
    }
    // D11: the manual record's toggle, Undo last and Retry watch action are Rust's. Keyed on what
    // the projection reads (the page's route and kind, never its artwork), so an image emission
    // crosses no bridge.
    val manual = remember(ordinaryPage.route, ordinaryPage.kind, manualWatch, connectionStatus.networkActionsEnabled,
        connectionStatus.networkActionMessage, onManualWatch != null) {
        phoneDetailManualWatch(ordinaryPage, manualWatch, connectionStatus.networkActionsEnabled, onManualWatch != null,
            connectionStatus.networkActionMessage)
    }
    val page = remember(ordinaryPage, manual) { if(manual==null) ordinaryPage else ordinaryPage.copy(actions = ordinaryPage.actions.filterNot {
        it.kind in setOf(DetailPageActionKind.MarkWatched, DetailPageActionKind.MarkUnwatched)
    } + manual?.actions.orEmpty().map { it.first }) }
    // This visit's DetailPage controllers (D17, I2): the page's, and the global watch record's. Each
    // is shown the facts behind the actions it renders, so a tap carries that view's revision and only
    // an effect Rust returns for it is carried out.
    val pageSession = remember(ordinaryPage.route) { com.ferrex.android.core.detail.DetailPageSession() }
    val watchSession = remember(ordinaryPage.route) { com.ferrex.android.core.detail.DetailPageSession() }
    val pageRevision = ordinaryPage.detailFacts?.let { facts ->
        pageSession.show(facts)
    }
    val watchRevision = manual?.facts?.let(watchSession::show)
    val seasonSession = remember(ordinaryPage.route, ordinaryPage.seasonSelector?.selectedSeasonId) { com.ferrex.android.core.detail.DetailPageSession() }
    val seasonRevision = ordinaryPage.seasonSelector?.playbackFacts?.let(seasonSession::show)
    val seasonWatchSession = remember(ordinaryPage.route, ordinaryPage.seasonSelector?.selectedSeasonId) { com.ferrex.android.core.detail.DetailPageSession() }
    val seasonWatchRevision = ordinaryPage.seasonSelector?.watchFacts?.let(seasonWatchSession::show)
    val manualRecovery = remember(manualWatch, onManualWatch != null, onRetryWatch) {
        when (manualWatch?.operation?.phase) {
            // Pending shows Rust's disabled Updating…; an unknown result offers Rust's Retry watch action.
            ManualWatchPhase.Sending -> null
            ManualWatchPhase.RecoveryRequired -> PhoneDetailRecovery("Watch change result unknown")
            ManualWatchPhase.StorageBlocked -> PhoneDetailRecovery(manualWatch?.operation?.message ?: "Watch recovery storage unavailable")
            ManualWatchPhase.Rejected -> PhoneDetailRecovery(manualWatch?.operation?.message ?: "Watch changed; reload")
            else -> manualWatch?.error?.takeIf { it.isNotBlank() }?.let { PhoneDetailRecovery(it, "Retry watch state", connectionStatus.networkActionsEnabled, onRetryWatch) }
        }
    }
    val followActions = remember(seriesFollow) { seriesFollow?.let {
        listOf(PhoneDetailSecondaryAction(com.ferrex.presentation.core.BarControl.Follow, it.label, it.enabled, it.onClick, "phone-detail-follow"))
    }.orEmpty() }
    val playOn = page.actions.firstOrNull { it.enabled && it.playbackContract != null }?.playbackContract
    val playOnDevice by rememberUpdatedState(onPlayOn)
    val secondaryActions = remember(followActions, onPlayOn != null, playOn) { followActions + if (onPlayOn != null && playOn != null)
        listOf(PhoneDetailSecondaryAction(com.ferrex.presentation.core.BarControl.PlayOn, "Play on…", true, { playOnDevice?.invoke(playOn) }, "phone-detail-play-on")) else emptyList() }
    val effectiveImageLoader = imageLoader.takeIf { imageLoaderAvailable }
    val episodeUnavailable = detailResult.episodeUnavailableNotice()
    val stageAnalyzer = remember { TheaterPlateAnalyzer() }

    ModernBrowseTypography {
        Surface(
            modifier = Modifier.fillMaxSize(),
            color = FerrexDesignTokens.Palette.SlateCanvas,
        ) {
            BoxWithConstraints(modifier = Modifier.fillMaxSize()) {
                val interactionMode = remember(maxWidth, maxHeight) {
                    if (maxWidth > maxHeight || maxWidth >= 700.dp) {
                        DetailSurfaceInteractionMode.PhoneLandscapeTouch
                    } else {
                        DetailSurfaceInteractionMode.PhoneTouch
                    }
                }
                val viewport = remember(maxWidth, maxHeight) {
                    TheaterPlateViewport.fromLogicalSize(maxWidth.value, maxHeight.value)
                }
                val stagePresentation = remember(page, imageResolutions, viewport) {
                    DetailTheaterPlateStagePresenter.stage(
                        page = page,
                        imageResolutions = imageResolutions,
                        viewport = viewport,
                    )
                }
                val stageAnalysis = remember(stageAnalyzer, stagePresentation.context) {
                    stageAnalyzer.analyzeMissingBackdrop(stagePresentation.context).copy(context = stagePresentation.context)
                }
                val callbacks = DetailPrimitiveCallbacks(
                    onAction = { action ->
                        // A tap steps Activate on the controller whose view showed it; a tap on a
                        // stale view, or on an action Rust no longer enables, does nothing (I2).
                        val record = manual?.actions?.any { it.first == action } == true
                        val season = action.effect is com.ferrex.presentation.core.DetailEffect.Play && page.seasonSelector?.actions?.contains(action) == true
                        val seasonWatch = action.bulkScope != null && page.seasonSelector?.actions?.contains(action) == true
                        val revision = if (record) watchRevision else if (seasonWatch) seasonWatchRevision else if (season) seasonRevision else pageRevision
                        if (revision != null && (if (record) watchSession else if (seasonWatch) seasonWatchSession else if (season) seasonSession else pageSession).activate(revision, action)) action.dispatchPhoneDetailAction(
                            page = page,
                            onBack = onBack,
                            onRetryCacheSync = onRetryCacheSync,
                            onClearSelectedCache = onClearSelectedCache,
                            onClearAllCache = onClearAllCache,
                            onChangeServer = onChangeServer,
                            onResetConnection = onResetConnection,
                            onRetryWatch = onRetryWatch,
                            onClearProgress = onClearProgress,
                            manualWatch = manual, onManualWatch = onManualWatch,
                            onPlaybackContract = onPlaybackContract,
                            onOpenDiagnostics = onOpenDiagnostics,
                            bulkActions = bulkActions,
                        )
                    },
                    onPlaybackContract = onPlaybackContract,
                    secondaryActions = secondaryActions,
                    onOpenDetail = onOpenDetail,
                    onRailItemActivated = { rail, item ->
                        handleRailActivation(
                            rail = rail,
                            item = item,
                            onPlaybackContract = onPlaybackContract,
                            onOpenDetail = onOpenDetail,
                        )
                    },
                )

                // One mobile composition retains expanded sections and scroll through window reflow.
                val compactPhone = page.kind in setOf(DetailPageKind.Movie, DetailPageKind.Series, DetailPageKind.Season, DetailPageKind.Episode)
                val recap = page.storyCatchUp(detailResult)
                val phoneComposition = if (compactPhone) PhoneDetailComposition(
                    onCatchUp = if (recap != null && onCatchUp != null && pageRevision != null) ({
                        if (pageSession.activate(pageRevision, recap)) recap.playbackContract?.let(onCatchUp)
                    }) else null,
                    catchUpReason = recap?.disabledReason,
                    onFindPlace = findMyPlace(placeHost, detailResult, page, pageSession, pageRevision, tv = false),
                    listState = listState,
                    onConnections = onConnections,
                    callerLabel = callerLabel,
                    genres = when (detailResult) {
                        is DetailLoadResult.Movie -> detailResult.detail.genres
                        is DetailLoadResult.Series -> detailResult.detail.series.genres
                        else -> emptyList()
                    },
                    onBack = onBack, onSave = onSave, saveEnabled = connectionStatus.networkActionsEnabled,
                    recovery = buildList {
                        if (connectionStatus.visible) add(PhoneDetailRecovery(connectionStatus.title, "Retry", connectionStatus.retryEnabled, onRetryConnection))
                        if (episodeUnavailable != null) add(PhoneDetailRecovery("Episodes unavailable", "Retry", connectionStatus.networkActionsEnabled, onRetryEpisodes))
                        manualRecovery?.let(::add)
                        seriesFollow?.recovery?.let(::add)
                    },
                    secondaryActions = secondaryActions,
                    actionNotice = actionNotice?.let { PhoneDetailRecovery(it,
                        actionLabel = onOpenNowPlaying?.let { "Now Playing" }, onAction = onOpenNowPlaying) },
                    technicalDetails = {
                        PhoneDetailChrome(preparedPlaybackContract, connectionStatus, actionNotice, episodeUnavailable, interactionMode, onRetryConnection, onRetryEpisodes)
                    },
                ) else null

                TheaterPlateStage(
                    analysis = stageAnalysis,
                    adaptation = stagePresentation.adaptation,
                    density = interactionMode.density,
                    showStateLabel = false,
                    contentPadding = if (compactPhone) PaddingValues(0.dp) else null,
                    contentMaxWidth = if (compactPhone) maxWidth else null,
                    modifier = Modifier
                        .fillMaxSize()
                        .testTag(page.phoneDetailRootTag()),
                    contentDescription = if (compactPhone) "${page.title} details" else stagePresentation.contentDescription,
                    backdrop = effectiveImageLoader?.let { loader ->
                        {
                            PhoneDetailStageBackdrop(
                                stage = stagePresentation,
                                imageResolutions = imageResolutions,
                                imageLoader = loader,
                                serverUrl = scope.canonicalServerUrl,
                            )
                        }
                    },
                ) {
                    FerrexDetailStage(
                        page = page,
                        imageResolutions = imageResolutions,
                        imageLoader = effectiveImageLoader,
                        serverUrl = scope.canonicalServerUrl,
                        interactionMode = interactionMode,
                        callbacks = callbacks,
                        contentPadding = PaddingValues(0.dp),
                        containerColor = Color.Transparent,
                        phoneComposition = phoneComposition,
                        header = {
                            onSave?.let { save ->
                                FerrexActionButton(label = "Save", role = FerrexActionRole.Primary,
                                    enabled = connectionStatus.networkActionsEnabled, onClick = save,
                                    testTag = "detail-save", modifier = Modifier.padding(horizontal = 12.dp))
                            }
                            manualRecovery?.let { PhoneDetailRecoveryNotice(it) }
                            seriesFollow?.recovery?.let { PhoneDetailRecoveryNotice(it) }
                            PhoneDetailChrome(
                                preparedPlaybackContract = preparedPlaybackContract,
                                connectionStatus = connectionStatus,
                                actionNotice = actionNotice,
                                episodeUnavailable = episodeUnavailable,
                                interactionMode = interactionMode,
                                onRetryConnection = onRetryConnection,
                                onRetryEpisodes = onRetryEpisodes,
                            )
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun PhoneDetailStageBackdrop(
    stage: DetailTheaterPlateStagePresentation,
    imageResolutions: Map<ImageRequestKey, ImageResolution>,
    imageLoader: ImageLoader,
    serverUrl: String,
) {
    val sourceArt = stage.sourceArt ?: return
    val mediaArt = sourceArt.mediaArt ?: return
    val visualState = MediaArtVisualState.from(
        art = mediaArt,
        resolution = sourceArt.requestKey?.let(imageResolutions::get),
        fallback = mediaArt.runtimeFallback(serverUrl, MediaArtFallbackPolicy()),
    )
    val loaded = visualState as? MediaArtVisualState.Loaded ?: return
    AsyncImage(
        model = loaded.url,
        imageLoader = imageLoader,
        contentDescription = null,
        contentScale = ContentScale.Crop,
        // The stage already renders its backdrop in an alpha layer. Feather
        // that image into the ambient color behind the scrolling credits.
        modifier = Modifier.fillMaxSize().drawWithCache {
            val fade = Brush.verticalGradient(.36f to Color.Black, 1f to Color.Transparent)
            onDrawWithContent {
                drawContent()
                drawRect(fade, blendMode = BlendMode.DstIn)
            }
        },
    )
}

private fun DetailPageModel.phoneDetailRootTag(): String = when (kind) {
    DetailPageKind.Movie -> FerrexQaTags.Phone.MovieDetail
    DetailPageKind.Series -> FerrexQaTags.Phone.SeriesDetail
    DetailPageKind.Season,
    DetailPageKind.Episode -> FerrexQaTags.Phone.SeasonEpisode
    DetailPageKind.MissingDetail -> FerrexQaTags.namespaced("phone", "detail", "missing")
}

@Composable
private fun PhoneDetailChrome(
    preparedPlaybackContract: PlaybackRouteContract?,
    connectionStatus: AuthenticatedConnectionUi,
    actionNotice: String?,
    episodeUnavailable: EpisodeUnavailableNotice?,
    interactionMode: DetailSurfaceInteractionMode,
    onRetryConnection: () -> Unit,
    onRetryEpisodes: () -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm)) {
        if (connectionStatus.visible) {
            PhoneDetailNotice(
                title = connectionStatus.title,
                body = connectionStatus.message,
                tone = FerrexStageSurfaceTone.StaleOffline,
                actionLabel = connectionStatus.retryLabel,
                actionEnabled = connectionStatus.retryEnabled,
                onAction = onRetryConnection,
                interactionMode = interactionMode,
                tagKey = "connection",
            )
        }
        episodeUnavailable?.let { notice ->
            PhoneDetailNotice(
                title = "Episodes unavailable",
                body = notice.message,
                tone = FerrexStageSurfaceTone.Warning,
                actionLabel = notice.retryLabel,
                actionEnabled = true,
                onAction = onRetryEpisodes,
                interactionMode = interactionMode,
                tagKey = "episodes-unavailable",
            )
        }
        actionNotice?.let { notice ->
            PhoneDetailNotice(
                title = "Action unavailable",
                body = notice,
                tone = FerrexStageSurfaceTone.Warning,
                interactionMode = interactionMode,
                tagKey = "action-unavailable",
            )
        }
        preparedPlaybackContract?.let { contract ->
            PhoneDetailNotice(
                title = "Prepared playback contract",
                body = contract.toDisplayString(),
                tone = FerrexStageSurfaceTone.Cache,
                interactionMode = interactionMode,
                tagKey = "prepared-playback",
            )
        }
    }
}

@Composable
private fun PhoneDetailNotice(
    title: String,
    body: String,
    tone: FerrexStageSurfaceTone,
    interactionMode: DetailSurfaceInteractionMode,
    tagKey: String,
    actionLabel: String? = null,
    actionEnabled: Boolean = true,
    onAction: (() -> Unit)? = null,
) {
    FerrexStageSurface(
        variant = FerrexStageSurfaceVariant.StatusSlab,
        density = interactionMode.density,
        tone = tone,
        modifier = Modifier.fillMaxWidth(),
        contentDescription = "$title. $body",
        testTag = FerrexQaTags.namespaced("phone", "detail", "notice", tagKey),
        treatment = FerrexStageSurfaceTreatment.DividerOnly,
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm)) {
            TheaterPlateText(
                text = title,
                role = TheaterPlateTypographyRole.StatusTitle,
                densityRole = interactionMode.phoneTypographyDensity(),
            )
            TheaterPlateText(
                text = body,
                role = TheaterPlateTypographyRole.StatusCopy,
                densityRole = interactionMode.phoneTypographyDensity(),
            )
            if (actionLabel != null && onAction != null) {
                FerrexActionButton(
                    label = actionLabel,
                    role = FerrexActionRole.Retry,
                    enabled = actionEnabled,
                    onClick = onAction,
                    modifier = Modifier.fillMaxWidth(),
                    contentDescription = actionLabel,
                )
            }
        }
    }
}

private fun DetailPageAction.dispatchPhoneDetailAction(
    page: DetailPageModel,
    onBack: () -> Unit,
    onRetryCacheSync: () -> Unit,
    onClearSelectedCache: () -> Unit,
    onClearAllCache: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onRetryWatch: () -> Unit,
    onClearProgress: (String) -> Unit,
    manualWatch: PhoneDetailManualWatch?,
    onManualWatch: ((() -> Deferred<ManualWatchOutcome>) -> Unit)?,
    onPlaybackContract: (PlaybackRouteContract) -> Unit,
    onOpenDiagnostics: () -> Unit,
    bulkActions: com.ferrex.android.ui.watch.BulkWatchActions?,
) {
    if (!enabled) return
    if (kind in setOf(DetailPageActionKind.MarkWatched,DetailPageActionKind.MarkUnwatched)) {
        val scope=bulkScope ?: com.ferrex.android.ui.watch.aggregateScope(page)
        if (scope!=null) { bulkActions?.request?.invoke(scope,kind==DetailPageActionKind.MarkWatched); return }
    }
    playbackContract?.let {
        onPlaybackContract(it)
        return
    }
    when (kind) {
        DetailPageActionKind.Back -> onBack()
        DetailPageActionKind.RetryCache -> onRetryCacheSync()
        DetailPageActionKind.ClearSelectedCache -> onClearSelectedCache()
        DetailPageActionKind.ClearAllCache -> onClearAllCache()
        DetailPageActionKind.ChangeServer -> onChangeServer()
        DetailPageActionKind.ResetConnection -> onResetConnection()
        DetailPageActionKind.Diagnostics -> onOpenDiagnostics()
        DetailPageActionKind.RetryWatch -> manualWatch?.dispatch(this)?.let { onManualWatch?.invoke(it) } ?: onRetryWatch()
        DetailPageActionKind.ClearProgress -> targetId?.let(onClearProgress)
        DetailPageActionKind.MarkWatched,
        DetailPageActionKind.MarkUnwatched,
        DetailPageActionKind.UndoWatch -> manualWatch?.dispatch(this)?.let { onManualWatch?.invoke(it) }
        DetailPageActionKind.Resume,
        DetailPageActionKind.Play,
        DetailPageActionKind.StartOver -> Unit
    }
}

private fun handleRailActivation(
    rail: DetailRail,
    item: DetailRailItem,
    onPlaybackContract: (PlaybackRouteContract) -> Unit,
    onOpenDetail: (MediaRouteArgs) -> Unit,
) {
    // D13: episode, sibling and season rails open the item's detail; play is one tap away there.
    when (rail.activationPolicy) {
        DetailRailActivationPolicy.Navigate -> if (rail.isAvailable) item.route?.let(onOpenDetail)
        DetailRailActivationPolicy.Play -> item.playbackContract?.let(onPlaybackContract)
            ?: if (rail.isAvailable) item.route?.let(onOpenDetail) else Unit
        DetailRailActivationPolicy.Disabled -> Unit
    }
}

private data class EpisodeUnavailableNotice(
    val message: String,
    val retryLabel: String,
)

private fun DetailLoadResult.episodeUnavailableNotice(): EpisodeUnavailableNotice? = when (this) {
    is DetailLoadResult.Series -> (detail.episodesAvailability as? EpisodesAvailability.Unavailable)?.let {
        EpisodeUnavailableNotice(message = it.message, retryLabel = it.retryLabel)
    }
    is DetailLoadResult.Season -> if (episodes.isEmpty()) {
        EpisodeUnavailableNotice(
            message = "No episodes are cached for this season. Retry episodes to refresh the current series bundle.",
            retryLabel = "Retry episodes",
        )
    } else {
        null
    }
    is DetailLoadResult.Movie,
    is DetailLoadResult.Episode,
    is DetailLoadResult.Missing -> null
}

private fun DetailSurfaceInteractionMode.phoneTypographyDensity(): com.ferrex.android.ui.components.TheaterPlateDensityRole = when (this) {
    DetailSurfaceInteractionMode.PhoneTouch -> com.ferrex.android.ui.components.TheaterPlateDensityRole.PhonePortrait
    DetailSurfaceInteractionMode.PhoneLandscapeTouch -> com.ferrex.android.ui.components.TheaterPlateDensityRole.PhoneLandscape
    DetailSurfaceInteractionMode.TvDpad -> com.ferrex.android.ui.components.TheaterPlateDensityRole.Tv1080p
}
