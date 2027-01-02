package com.ferrex.android.ui.home

import androidx.activity.compose.BackHandler
import com.ferrex.presentation.core.BackAction
import com.ferrex.presentation.core.BackSource
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import com.ferrex.android.ui.connections.DetailCreditHost
import com.ferrex.android.ui.connections.LocalDetailCreditHost
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.key
import androidx.compose.runtime.DisposableEffect
import com.ferrex.android.core.browse.CollectionBrowseDisplayScope
import com.ferrex.android.core.browse.LibraryBrowseControls
import com.ferrex.android.core.browse.LibraryBrowseControlsState
import com.ferrex.android.core.browse.LibraryBrowseControlsCallbacks
import com.ferrex.android.core.browse.LibraryBrowseQuery
import com.ferrex.android.core.browse.LibraryBrowseSelection
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import com.ferrex.android.core.image.BackdropImageSize
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.saveable.rememberSaveable
import com.ferrex.android.ui.home.PhoneLibraryViewMode
import com.ferrex.android.core.browse.CachedBrowseProjection
import com.ferrex.android.core.browse.BrowseViewportDemand
import com.ferrex.android.core.browse.BrowseViewportIndex
import com.ferrex.android.core.browse.CollectionViewMode
import com.ferrex.android.core.browse.CollectionLayoutAnchor
import com.ferrex.android.core.browse.CollectionLayoutRetention
import com.ferrex.android.core.browse.BrowseViewMode
import com.ferrex.android.core.browse.LayoutChoice
import com.ferrex.android.core.browse.LayoutView
import com.ferrex.android.core.detail.DetailPageMapper
import com.ferrex.android.core.detail.displayTitle
import com.ferrex.android.core.detail.DetailPageActionKind
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.platform.testTag
import com.ferrex.android.core.collections.*
import com.ferrex.android.core.channels.containsProgramme
import com.ferrex.android.ui.collections.CollectionSaveDialog
import com.ferrex.android.ui.collections.PhoneCollectionsScreen
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.auth.connectionRecoveryUi
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.LibraryIndexResult
import com.ferrex.android.core.browse.LibraryIndexTransport
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.core.image.FerrexImagePipeline
import com.ferrex.android.core.image.ImageRepository
import com.ferrex.android.core.image.ImageRequestKey
import com.ferrex.android.core.detail.DetailCache
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.detail.withSourceSurface
import com.ferrex.android.core.detail.hydrationFor
import com.ferrex.android.core.detail.refreshDetailProgress
import com.ferrex.android.core.playback.PlaybackLaunchPolicy
import com.ferrex.android.core.playback.toProgressResult
import com.ferrex.android.core.playback.PlaybackProgressReporter
import com.ferrex.android.core.playback.PlaybackResumeProgressProvider
import com.ferrex.android.core.playback.PlaybackRoutePersistence
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PlaybackStreamUrlFactory
import com.ferrex.android.core.playback.PlaybackTicketTransport
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.core.library.LibraryRepository
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.MediaSearchRepository
import com.ferrex.android.core.search.SearchDetailTarget
import com.ferrex.android.core.search.SearchMediaType
import com.ferrex.android.core.watch.ContinueWatchingRepository
import com.ferrex.android.core.watch.WatchRepository
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.core.watch.WatchStateInvalidationBus
import com.ferrex.android.ui.components.rememberScopedImageLoader
import com.ferrex.android.ui.components.rememberVisibleImageResolutionState
import com.ferrex.android.navigation.rememberPhoneRouteState
import com.ferrex.android.navigation.PhoneShellViewModel
import com.ferrex.android.navigation.PhoneViewport
import com.ferrex.android.ui.recovery.PhoneLoadingScreen
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.collectLatest
import com.ferrex.android.ui.detail.PhoneDetailScreen
import com.ferrex.android.ui.player.PlayerScreen
import com.ferrex.android.ui.qa.FerrexQaTags
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.Dispatchers
import com.ferrex.android.core.home.*
import com.ferrex.android.core.api.PlaysFromTransport
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import okhttp3.OkHttpClient

/** Save only chooser presentation, scoped to the current authenticated cache authority. */
@Composable
internal fun rememberLibraryChooserRequest(
    routeScope: String,
    authorizationKey: String?,
    authorizationEpoch: Long,
): MutableState<Boolean> = key(routeScope, authorizationKey, authorizationEpoch) {
    rememberSaveable { mutableStateOf(false) }
}

@Composable
internal fun PhoneHomeScreen(
    state: SignedInSession,
    shell: PhoneShellViewModel? = null,
    adminTransport: com.ferrex.android.core.admin.AdminTransport? = null,
    artworkTransport: com.ferrex.android.core.artwork.ArtworkTransport? = null,
    libraryRepository: LibraryRepository? = null,
    libraryIndexTransport: LibraryIndexTransport? = null,
    imageRepository: ImageRepository? = null,
    imagePipeline: FerrexImagePipeline? = null,
    searchRepository: MediaSearchRepository? = null,
    collectionSaveController: CollectionSaveController? = null,
    collectionAuthoringController: com.ferrex.android.core.collections.CollectionAuthoringController? = null,
    collectionViewQueryReader: com.ferrex.android.core.collections.CollectionViewQueryReader? = null,
    collectionViewQueryOwner: com.ferrex.android.core.collections.CollectionViewQueryOwner? = null,
    collectionMemberEditingApproved: Boolean = true,
    ordinaryPlayback: com.ferrex.android.core.di.AndroidOrdinaryPlaybackRoot? = null,
    connectedPlayback: com.ferrex.android.core.di.AndroidConnectedPlaybackRoot? = null,
    channelFeature: com.ferrex.android.core.channels.ChannelFeatureAdapter? = null,
    channelPlayLocal: ((com.ferrex.android.core.channels.ChannelFeatureFence) -> Boolean)? = null,
    channelNextLocal: ((com.ferrex.android.core.channels.ChannelFeatureFence) -> Boolean)? = null,
    collectionOccurrenceResolver: com.ferrex.android.core.collections.CollectionOccurrenceResolver? = null,
    homeController: com.ferrex.android.core.home.HomeController? = null,
    continueWatchingRepository: ContinueWatchingRepository? = null,
    watchRepository: WatchRepository? = null,
    watchStateInvalidationBus: WatchStateInvalidationBus? = null,
    playbackSession: com.ferrex.android.ui.player.PlaybackSessionViewModel? = null,
    playsFromTransport: PlaysFromTransport? = null,
    playbackTicketTransport: PlaybackTicketTransport? = null,
    playbackStreamUrlFactory: PlaybackStreamUrlFactory? = null,
    playbackProgressReporter: PlaybackProgressReporter? = null,
    playbackResumeProgressProvider: PlaybackResumeProgressProvider? = null,
    streamingHttpClient: OkHttpClient? = null,
    onSignOut: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onRetryConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit = {},
    /** Debug QA journals only; when null no navigation observation is composed at all. */
    onCollectionNavigationObserved: ((String) -> Unit)? = null,
    onOpenTvAuthorization: (() -> Unit)? = null,
    globalWatchPort: com.ferrex.android.core.watch.GlobalWatchPresentationPort? = watchRepository?.globalWatch,
) {
    val indexAuthority by com.ferrex.android.core.contentaccess.ContentAccessAuthority.state.collectAsState()
    val scope = remember(state.serverUrl, state.user.id, indexAuthority.snapshot?.cacheKey, indexAuthority.epoch) { ServerCacheScope.from(state.serverUrl, state.user.id) }
    val emptyRepositoryState = remember { mutableStateOf<LibraryRepositoryState?>(null) }
    val repositoryState by libraryRepository?.state?.collectAsState() ?: emptyRepositoryState
    val browseBackdropSize = BackdropImageSize.forWidth((LocalConfiguration.current.screenWidthDp - 32).coerceAtLeast(1) * LocalDensity.current.density)
    val emptyHomeState = remember { mutableStateOf(HomeState(status = HomeStatus.Unsupported)) }
    val observedHomeState by homeController?.state?.collectAsState() ?: emptyHomeState
    val homeFeature = remember(homeController, observedHomeState, indexAuthority.epoch, repositoryState, state, browseBackdropSize, channelFeature != null) {
        HomeFeatureState.project(homeController, state, repositoryState, browseBackdropSize, allowColdDetails = true,
            includeChannels = channelFeature != null)
    }
    val emptyWatchState = remember { mutableStateOf(WatchRepositoryState()) }
    val watchState by watchRepository?.state?.collectAsState() ?: emptyWatchState
    val bulkChannelState = channelFeature?.controller?.state?.collectAsState()?.value
    val bulkWatchAvailable = bulkChannelState != null && watchRepository?.bulkWatch?.freshAvailable == true
    val coroutineScope = rememberCoroutineScope()
    val emptyCollectionState = remember { mutableStateOf(CollectionSaveState()) }
    val collectionState by collectionSaveController?.state?.collectAsState() ?: emptyCollectionState
    val artworkAuthority = CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey)
    val artworkController = com.ferrex.android.ui.artwork.rememberArtworkController(artworkAuthority, artworkTransport,
        current = { CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) == artworkAuthority && shell?.isAdmitted() != false },
        changed = { entity ->
            if (entity.kind == "collection") {
                collectionSaveController?.loadDirectory()
                collectionSaveController?.refreshInspection()
            } else refreshHomeChannelArtwork(homeController, artworkAuthority, entity)
        })
    val artworkDemand = remember(artworkAuthority) { androidx.compose.runtime.mutableStateMapOf<ImageRequestKey, Int>() }
    val artworkImageKeys = artworkDemand.keys.toSet().take(96).toSet()
    val callerStateHolder = rememberSaveableStateHolder()
    // Process DI (or the direct QA caller) already owns collection authority binding.
    val routePersistenceScope = remember(state.serverUrl, state.user.id, state.sessionKey) {
        PlaybackRoutePersistence.scopeKey(state.serverUrl, state.user.id) + ":" + state.sessionKey
    }
    val routes = rememberPhoneRouteState(state, routePersistenceScope, shell, playbackSession)
    // The anchor the frame on top left with, when it is a return; a fresh visit has none.
    // Taken once per Restore of the top frame, so a frame a playback layer returns to again gets the
    // anchor Rust returned this time, not an earlier return's.
    val returningAnchor = remember(routes.navigation, routes.navigation.view.top.id, routes.navigation.restores) {
        routes.navigation.takeAnchor(routes.navigation.view.top.id) }
    val detailList = remember { mutableStateOf<androidx.compose.foundation.lazy.LazyListState?>(null) }
    val selectedDestination by routes::selectedDestination
    val selectedTab by routes::selectedTab
    val selectedMovieLibraryId by routes::selectedMovieLibraryId
    val selectedSeriesLibraryId by routes::selectedSeriesLibraryId
    val movieSort by routes::movieSort
    val movieFilter by routes::movieFilter
    val seriesSort by routes::seriesSort
    val seriesFilter by routes::seriesFilter
    val selectedDetailRoute by routes::selectedDetailRoute
    val activePlaybackContract by routes::activePlaybackContract
    val pictureOnly = com.ferrex.android.ui.player.LocalPhonePictureInPicture.current?.videoOnly == true
    val playerVisible = activePlaybackContract != null || playbackSession?.presentationVisit != null
    if (pictureOnly && !playerVisible) {
        Box(Modifier.fillMaxSize().background(androidx.compose.ui.graphics.Color.Black))
        return
    }
    val restoredPlayback = ordinaryPlayback?.restored?.collectAsState()?.value
    LaunchedEffect(restoredPlayback, shell?.admissionGeneration) {
        val restored = restoredPlayback ?: return@LaunchedEffect
        if (shell?.isAdmitted() == false || playbackSession?.launchId != restored.first || playbackSession.activeRoute == null) return@LaunchedEffect
        activePlaybackContract?.let { routes.restorePlayerCaller(restored.second, it) }
    }
    var channelPlayerRequest by remember(channelFeature, routePersistenceScope) { mutableStateOf<com.ferrex.android.core.channels.ChannelFeatureFence?>(null) }
    var homeChannelPlayerRequest by remember(channelFeature, routePersistenceScope) { mutableStateOf<PhoneHomeChannelPlayerRequest?>(null) }
    var homeChannelReturnId by rememberSaveable(routePersistenceScope) { mutableStateOf<String?>(null) }
    var channelReturnId by rememberSaveable(routePersistenceScope) { mutableStateOf<String?>(null) }
    var channelImageKeys by remember(scope) { mutableStateOf<Set<ImageRequestKey>>(emptySet()) }
    var homeChannelImageKeys by remember(scope) { mutableStateOf<Set<ImageRequestKey>>(emptySet()) }
    val channelCaller = routes.caller
    fun channelCallerCurrent(fence: com.ferrex.android.core.channels.ChannelFeatureFence): Boolean =
        routes.isCurrent(channelCaller) && routes.selectedDestination == PhoneShellDestination.Channels &&
            routes.selectedDetailRoute == null &&
            com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted() != false &&
            channelFeature?.currentFence() == fence
    LaunchedEffect(selectedDestination, activePlaybackContract) {
        if (selectedDestination != PhoneShellDestination.Channels) channelPlayerRequest = null
        if (selectedDestination != PhoneShellDestination.Home) homeChannelPlayerRequest = null
        if (selectedDestination != PhoneShellDestination.Channels) homeChannelReturnId = null
        if (selectedDestination == PhoneShellDestination.Channels && activePlaybackContract == null) {
            val id = channelReturnId
            val current = channelFeature?.snapshot()
            if (id != null && current?.authoring == null && current?.board == null && current?.fence != null)
                channelFeature?.open(current.fence, id)
            if (id != null) channelReturnId = null
        }
    }
    LaunchedEffect(playbackSession, channelFeature) {
        playbackSession?.updates?.collect {
            val fromHome = routes.selectedDestination == PhoneShellDestination.Home
            val request = (if (fromHome) homeChannelPlayerRequest?.takeIf { it.current() }?.fence else channelPlayerRequest) ?: return@collect
            val owned = (playbackSession.host.context as? com.ferrex.android.core.playback.ChannelExecutionContext)?.channel ?: return@collect
            val id = when (owned) {
                is com.ferrex.android.core.channels.ChannelPlaybackContext.Finite -> owned.ticket.channel_id
                is com.ferrex.android.core.channels.ChannelPlaybackContext.Personal -> owned.ticket.ticket.channel_id
            }
            if (owned.binding == request.binding && id == request.scene.channelId &&
                channelFeature?.currentFence() == request && routes.selectedDetailRoute == null &&
                routes.selectedDestination == (if (fromHome) PhoneShellDestination.Home else PhoneShellDestination.Channels)) {
                playbackSession.activeRoute?.let {
                    if (!fromHome) channelReturnId = id
                    channelPlayerRequest = null; homeChannelPlayerRequest = null; routes.startPlayback(it, routes.caller)
                }
            }
        }
    }
    // The frame on top names this visit (a collection's members are frames too).
    val companionOrigin = routes.caller
    val companionRoot = rememberPhoneCompanionRoot(connectedPlayback, companionOrigin) { routes.caller == companionOrigin }
    val companionPlayEntry = com.ferrex.android.navigation.PhoneDetailPlayEntry(companionOrigin) {
        companionRoot.playbackDestinationCurrent() && (!companionRoot.playbackDestination.local ||
            (com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted() != false))
    }
    val resting = playbackSession?.resting == true
    if (shell != null && !shell.isAdmitted() && activePlaybackContract == null && !resting) {
        // Catalog admission has no authority over the already authenticated live remote link.
        com.ferrex.android.ui.companion.PhoneRemotePlayerHost(companionRoot.strip, companionRoot.nowPlaying,
            { companionRoot.content(androidx.compose.foundation.layout.PaddingValues()) }) { PhoneLoadingScreen() }
        if (!pictureOnly) companionRoot.sheets()
        return
    }
    // Construct from the admitted generation, never from the early empty/loading composition.
    // Layout visits are keyed by the collection frame on top, or the directory root's visit.
    val inspectionAnchorId = shell?.collectionVisitKey()?.removePrefix("collection:")
        ?: collectionState.inspection?.navigationId ?: "directory"
    var fallbackCollectionMode by rememberSaveable(routePersistenceScope) { mutableStateOf("Wide") }
    var fallbackBrowseMode by rememberSaveable(routePersistenceScope) { mutableStateOf("Posters") }
    val collectionModeVisit = "collection:$inspectionAnchorId"
    val browseModeVisit = shell?.browseVisitKey() ?: "browse:$routePersistenceScope"
    val collectionMode = CollectionViewMode.valueOf(shell?.layoutMode(LayoutView.Collections, collectionModeVisit)?.name ?: fallbackCollectionMode)
    val browseMode = BrowseViewMode.valueOf(routes.selectedView?.layout ?: shell?.layoutMode(LayoutView.Browse, browseModeVisit)?.name ?: fallbackBrowseMode)
    val layoutBinding = shell?.actionBinding()
    val layoutGeneration = shell?.admissionGeneration ?: 0L
    SideEffect {
        if ((selectedDestination == PhoneShellDestination.Collections || collectionState.inspection != null) && selectedDetailRoute == null && activePlaybackContract == null)
            shell?.recordLayoutVisit(layoutBinding, layoutGeneration, LayoutView.Collections, collectionModeVisit, LayoutChoice.valueOf(collectionMode.name))
        if (selectedDestination == PhoneShellDestination.Libraries && collectionState.inspection == null && selectedDetailRoute == null && activePlaybackContract == null)
            shell?.recordLayoutVisit(layoutBinding, layoutGeneration, LayoutView.Browse, browseModeVisit, LayoutChoice.valueOf(browseMode.name))
    }
    var libraryChooserRequested by rememberLibraryChooserRequest(
        routePersistenceScope, scope.authorizationKey, scope.authorizationEpoch,
    )
    val collectionItemKeys = remember(collectionState.inspection?.snapshot, collectionState.destinations) {
        if (collectionState.inspection == null) collectionState.destinations.map { "directory:${it.identity.id}" }
        else buildList {
            listOf("movie", "series", "season", "episode").forEach { kind ->
                val members = collectionState.inspection?.snapshot?.members.orEmpty().filter { it.mediaId.kind == kind }
                if (members.isNotEmpty()) { add("collection-section:$kind"); addAll(members.map { it.itemKey }) }
            }
        }
    }
    val collectionLayoutKey = "collection:$inspectionAnchorId:${collectionMode.name}"
    val collectionRetentionAuthority = CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey)
        ?.takeIf { collectionState.authority == it }
    val collectionAdmissionGeneration = shell?.admissionGeneration
    val fallbackCollectionLayouts = remember(routePersistenceScope, collectionRetentionAuthority, collectionAdmissionGeneration) {
        CollectionLayoutRetention<PhoneViewport>(collectionRetentionAuthority)
    }
    val collectionVisit = if (collectionState.inspection == null) "directory" else "inspection:$inspectionAnchorId"
    val collectionGridState = rememberRetainedPhoneGrid(shell, collectionLayoutKey, collectionItemKeys,
        if (shell == null) fallbackCollectionLayouts.get(collectionRetentionAuthority, collectionVisit, collectionMode) else null,
        returning = returningAnchor)
    fun changeCollectionLayout(next: CollectionViewMode) {
        if (next == collectionMode) return
        val authority = CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) ?: return
        val live = collectionSaveController?.state?.value ?: return
        if (authority != collectionRetentionAuthority || live.authority != authority || shell?.isAdmitted() == false ||
            routes.selectedDestination != selectedDestination ||
            shell?.admissionGeneration != collectionAdmissionGeneration ||
            live.inspection?.navigationId != collectionState.inspection?.navigationId ||
            (shell?.layoutMode(LayoutView.Collections, collectionModeVisit)?.name ?: fallbackCollectionMode) != collectionMode.name ||
            routes.selectedDetailRoute != null || routes.activePlaybackContract != null || live.layer != null) return
        val firstVisible = collectionGridState.layoutInfo.visibleItemsInfo.firstOrNull { it.index == collectionGridState.firstVisibleItemIndex }
        val current = PhoneViewport(collectionLayoutKey, firstVisible?.key?.toString(), collectionGridState.firstVisibleItemIndex, collectionGridState.firstVisibleItemScrollOffset)
        if (shell != null) shell.recordViewport(current)
        else fallbackCollectionLayouts.put(authority, collectionVisit, collectionMode, current)
        val nextKey = "collection:$inspectionAnchorId:${next.name}"
        val retained = if (shell != null) shell.viewport(nextKey) else fallbackCollectionLayouts.get(authority, collectionVisit, next)
        if (retained == null) {
            // Section headings span every column; carry the first visible actual occurrence when possible.
            val member = collectionGridState.layoutInfo.visibleItemsInfo.firstOrNull {
                it.key.toString() in collectionItemKeys && !it.key.toString().startsWith("collection-section:")
            }
            CollectionLayoutAnchor(member?.key?.toString() ?: current.itemId, current.index, current.offset)
                .forUnvisitedLayout(collectionItemKeys)?.let { seed ->
                    val anchor = PhoneViewport(nextKey, seed.itemKey, seed.index, seed.offset)
                    if (shell != null) shell.recordViewport(anchor)
                    else fallbackCollectionLayouts.put(authority, collectionVisit, next, anchor)
                }
        }
        if (shell == null || shell.selectLayout(layoutBinding, layoutGeneration, LayoutView.Collections, collectionModeVisit, LayoutChoice.valueOf(next.name)))
            fallbackCollectionMode = next.name
    }
    val collectionVisibleKeys by remember(collectionGridState) { derivedStateOf { collectionGridState.layoutInfo.visibleItemsInfo.map { it.key.toString() } } }
    val indexBinding = com.ferrex.android.core.browse.LibraryIndexBinding.current(state, indexAuthority)
    var playbackNotice by remember { mutableStateOf<String?>(null) }
    var playbackNoticeVisit by remember { mutableStateOf<Any?>(null) }
    fun showPlaybackFailure(message: String?) {
        playbackNotice = message
        playbackNoticeVisit = message?.let { Any() }
    }
    // Every Play activation steps the shared Rust controller (I2, D8, D9). Before a progress
    // read's result is stepped, the session reports an authority change and, once the surface
    // where Play was pressed is no longer current, Back; so the late read is dropped inside Rust.
    val latestSession by androidx.compose.runtime.rememberUpdatedState(state)
    // The lifecycle's authority (D6): only its AuthorityChanged reaches play intent.
    fun currentPlayAuthority() = latestSession.authority
    val playIntent = remember(playbackResumeProgressProvider) {
        com.ferrex.android.core.playback.PlayIntentSession(coroutineScope, readProgress = { id ->
            playbackResumeProgressProvider?.fetchResumeProgress(id).toProgressResult()
        }, authority = ::currentPlayAuthority)
    }
    LaunchedEffect(playIntent, state.serverUrl, state.user.id, state.authority.epoch) { playIntent.authorityChanged(currentPlayAuthority()) }
    // Navigation steps also report to the play intent in the same turn (routes.navigation.restored).
    LaunchedEffect(playIntent, routes.caller) { playIntent.synchronize() }
    DisposableEffect(playIntent) { onDispose { playIntent.back() } }
    var homePlayRequest by remember(routePersistenceScope) { mutableStateOf<String?>(null) }
    val detailHydrations = remember(routePersistenceScope, scope) { DetailHydrations() }
    var detailHydrationRetry by remember(routePersistenceScope, selectedDetailRoute, routes.caller) { mutableStateOf(0) }
    var hydratedDetail by remember(routePersistenceScope, scope) { mutableStateOf<DetailLoadResult?>(null) }
    var collectionActionId by remember(routePersistenceScope) { mutableStateOf<String?>(null) }
    var collectionActionBusy by remember(routePersistenceScope) { mutableStateOf(false) }
    var collectionActionError by remember(routePersistenceScope) { mutableStateOf<String?>(null) }
    var collectionActionRetry by remember(routePersistenceScope) { mutableStateOf<(() -> Unit)?>(null) }
    val homeConnectionUi = state.connectionRecoveryUi()
    val detailConnectionUi = state.connectionRecoveryUi()
    val connectionCaller = routes.caller
    val connections = com.ferrex.android.ui.connections.rememberConnections(
        scope, state.sessionKey, searchRepository, routes.navigation.view.top.id,
        selectedDetailRoute, collectionState.inspection?.collectionId,
        !playerVisible && detailConnectionUi.networkActionsEnabled && collectionState.layer == null && collectionActionId == null,
    ) { routes.isCurrent(connectionCaller) && routes.activePlaybackContract == null && shell?.isAdmitted() != false }
    val connectionImages = connections?.let { it.images + it.detailImages }.orEmpty()
    // A film picker obscures the surface that requested a resume position.
    LaunchedEffect(playIntent, connections?.visible) { if (connections?.visible == true) playIntent.synchronize() }
    // The restorations already read back on this scope (D6 AuthorityRestored).
    val refreshed = remember(scope.directoryName) { longArrayOf(state.restorations) }

    LaunchedEffect(libraryRepository, scope) {
        libraryRepository?.refreshLibraries(scope, syncSeriesSelected = false)
    }
    val homeVisible = selectedDestination == PhoneShellDestination.Home && selectedDetailRoute == null && !playerVisible
    LaunchedEffect(homeController, state.sessionKey, indexAuthority.epoch, homeVisible,
        homeFeature.status == HomeStatus.Unbound, homeFeature.status == HomeStatus.Idle) {
        if (homeVisible && homeFeature.status == HomeStatus.Idle) homeController?.loadIfNeeded()?.await()
    }
    LaunchedEffect(watchStateInvalidationBus, homeController) {
        watchStateInvalidationBus?.events?.collect { homeController?.load()?.await() }
    }
    LaunchedEffect(selectedDetailRoute) {
        playbackNotice = null
        playbackNoticeVisit = null
    }
    // The playback layer follows the installed player: playback installed without a Play here (a
    // channel start) opens the layer over the frame on top, and a player that ended ends the layer it
    // was installed under, read when it ended; Rust drops the end of a layer no longer open (I2).
    var queueReturnOrigin by remember(playbackSession) { mutableStateOf<com.ferrex.android.ui.player.QueueReturnOrigin?>(null) }
    LaunchedEffect(playbackSession?.launchId, routes.navigation.installedLayer, activePlaybackContract, resting) {
        val layer = routes.navigation.installedLayer
        val launch = playbackSession?.launchId
        if ((activePlaybackContract != null || resting) && launch != null && layer != null && queueReturnOrigin?.launchId != launch) {
            queueReturnOrigin = com.ferrex.android.ui.player.QueueReturnOrigin(launch, routes.navigation.caller, layer)
            playbackSession?.host?.queueReturnOriginLaunch = launch
        }
    }
    val queueReturn by playbackSession?.queueReturnRequest?.collectAsState()
        ?: remember { mutableStateOf<com.ferrex.android.core.playback.QueueReturnRequest?>(null) }
    LaunchedEffect(queueReturn, queueReturnOrigin) {
        val request = queueReturn ?: return@LaunchedEffect
        val host = playbackSession?.host ?: return@LaunchedEffect
        com.ferrex.android.ui.player.completeQueueReturn(routes.navigation,queueReturnOrigin,request,host)
    }
    val endedLayer = if (!playerVisible && queueReturn == null) routes.navigation.installedLayer else null
    LaunchedEffect(playerVisible, queueReturn) {
        if (!playerVisible) endedLayer?.let(routes.navigation::installedPlaybackEnded)
        else routes.navigation.playbackInstalledHere()
    }

    val movieLibraries = repositoryState?.movieLibraries.orEmpty()
    val seriesLibraries = repositoryState?.seriesLibraries.orEmpty()
    val browseLibraries = repositoryState?.libraries.orEmpty().filter { it.kind != LibraryKind.Unknown }.distinctBy { it.id }
    val movieLibraryInfos = browseLibraries.filter { it.kind == LibraryKind.Movies }
    val seriesLibraryInfos = browseLibraries.filter { it.kind == LibraryKind.Series }

    LaunchedEffect(browseLibraries, repositoryState?.freshness, shell?.hasPendingRestore) {
        val repository = repositoryState ?: return@LaunchedEffect
        if (shell?.hasPendingRestore == true || repository.scope != scope || repository.freshness is LibraryFreshness.Syncing) return@LaunchedEffect
        if (browseLibraries.isNotEmpty() || repository.freshness is LibraryFreshness.Fresh || repository.freshness is LibraryFreshness.Empty)
            routes.reconcileLibraries(browseLibraries)
    }

    val selectedMovieLibrary = movieLibraries.firstOrNull { it.library.id == selectedMovieLibraryId }
    val selectedSeriesLibrary = seriesLibraries.firstOrNull { it.library.id == selectedSeriesLibraryId }
    val selectedMovieInfo = selectedMovieLibrary?.library ?: movieLibraryInfos.firstOrNull { it.id == selectedMovieLibraryId }
    val selectedSeriesInfo = selectedSeriesLibrary?.library ?: seriesLibraryInfos.firstOrNull { it.id == selectedSeriesLibraryId }
    val selectedMovieFreshness = repositoryState?.takeIf { it.selectedLibraryId == selectedMovieInfo?.id }?.freshness ?: LibraryFreshness.Empty
    val selectedSeriesFreshness = repositoryState?.takeIf { it.selectedLibraryId == selectedSeriesInfo?.id }?.freshness ?: LibraryFreshness.Empty

    LaunchedEffect(libraryRepository, scope, selectedDestination, selectedTab, selectedMovieInfo?.id, selectedSeriesInfo?.id) {
        if (selectedDestination != PhoneShellDestination.Libraries) return@LaunchedEffect
        when (selectedTab) {
            HomeLibraryTab.Movies -> selectedMovieInfo?.let { libraryRepository?.syncMovieLibrary(scope, it, browseLibraries) }
            HomeLibraryTab.Series -> Unit // Series Browse reads scalar identities and viewport summaries below.
        }
    }

    val activeLibraryInfo = if (selectedTab == HomeLibraryTab.Movies) selectedMovieInfo else selectedSeriesInfo
    val retainedBrowse = if (selectedTab == HomeLibraryTab.Movies) routes.movieBrowse else routes.seriesBrowse
    val browseVisible = selectedDestination == PhoneShellDestination.Libraries && selectedDetailRoute == null && activePlaybackContract == null && collectionState.inspection == null
    val discovering = (selectedDestination == PhoneShellDestination.Home || selectedDestination == PhoneShellDestination.Search) &&
        selectedDetailRoute == null && activePlaybackContract == null && collectionState.inspection == null
    val catalogs = if ((browseVisible || discovering || selectedDestination == PhoneShellDestination.Collections ||
        collectionState.inspection != null) && state.online) rememberPersonalLibraries(indexBinding, libraryIndexTransport, collectionSaveController) {
        com.ferrex.android.core.contentaccess.ContentAccessAuthority.stale(scope)
    } else null

    com.ferrex.android.ui.home.BindCatalogParty(catalogs, connectedPlayback?.remote)
    val personal = catalogs?.takeIf { browseVisible || it.screen.playback != null }
    LaunchedEffect(catalogs, browseVisible) {
        if (!browseVisible && catalogs?.screen?.selected != null) catalogs.browser.deselect()
    }
    val personalFolder = personal?.screen?.selected
    val awaitingLibrary = personalFolder == null && !personal?.screen?.browseLibraries.isNullOrEmpty() &&
        browseLibraries.isEmpty() && movieLibraries.isEmpty() && seriesLibraries.isEmpty()
    val browseQuery = rememberPhoneBrowseQuery(libraryIndexTransport, collectionOccurrenceResolver, indexBinding, activeLibraryInfo,
        retainedBrowse, selectedMovieLibrary, selectedSeriesLibrary, repositoryState?.scope, browseBackdropSize,
        state.online, browseVisible && personalFolder == null) { captured, library, selection ->
        if (captured == indexBinding && libraryIndexTransport?.isCurrent(captured) == true) when (library.kind) {
            LibraryKind.Movies -> routes.retainMovieBrowse(library.id, selection)
            LibraryKind.Series -> routes.retainSeriesBrowse(library.id, selection)
            else -> Unit
        }
    }
    val currentLibraryOrder = browseQuery.admittedOrder
    val browseSummaryState = browseQuery.summaries
    val indexedMovieCards = com.ferrex.android.core.browse.IndexedMovieCards(
        if (selectedTab == HomeLibraryTab.Movies) browseQuery.cards else emptyList(), invalidIndexCount = 0, appendedMissingCount = 0)
    val selectedSeriesCards = if (selectedTab == HomeLibraryTab.Series) browseQuery.cards else emptyList()
    var browseEditorOpen by androidx.compose.runtime.saveable.rememberSaveable(routePersistenceScope, selectedTab.name, activeLibraryInfo?.id) { mutableStateOf(false) }
    var browseEditorVisit by androidx.compose.runtime.saveable.rememberSaveable(routePersistenceScope, selectedTab.name, activeLibraryInfo?.id) { mutableStateOf("") }
    val renderedBrowseEditorVisit = browseEditorVisit
    fun browseEditorVisitCurrent() = browseEditorOpen && browseEditorVisit == renderedBrowseEditorVisit
    fun browseViewCurrent(): Boolean = personal?.browser?.state?.value?.selected == null && indexBinding != null && libraryIndexTransport?.isCurrent(indexBinding) == true &&
        routes.selectedDestination == PhoneShellDestination.Libraries && routes.selectedTab == selectedTab &&
        routes.selectedDetailRoute == null && routes.activePlaybackContract == null && activeLibraryInfo?.id ==
        (if (selectedTab == HomeLibraryTab.Movies) routes.selectedMovieLibraryId else routes.selectedSeriesLibraryId) &&
        activeLibraryInfo?.id?.let { browseQuery.controls?.isBound(indexBinding, it) } == true
    fun cancelBrowseEditor() {
        if (!browseEditorVisitCurrent()) return
        if (!browseViewCurrent()) { browseEditorOpen = false; return }
        coroutineScope.launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) { browseQuery.controls?.cancelDraft() }
        browseEditorOpen = false
    }
    val browseCallbacks = com.ferrex.android.core.browse.LibraryBrowseControlsCallbacks(
        onDraftChange = { value -> if (browseEditorVisitCurrent() && browseViewCurrent() && browseQuery.controls?.state?.value?.draft == browseQuery.state.draft)
            browseQuery.controls?.editDraft(value) },
        onInput = { intent -> if (browseEditorVisitCurrent() && browseViewCurrent()) browseQuery.controls?.editInput(intent) },
        onApply = {
            if (browseEditorVisitCurrent() && browseViewCurrent() && browseQuery.state.canApply) coroutineScope.launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) {
                val controls = browseQuery.controls ?: return@launch
                if (!controls.state.value.canApply) return@launch
                val requested = controls.state.value.selection
                controls.apply()
                val accepted = controls.state.value
                if (browseEditorVisitCurrent() && browseViewCurrent() && accepted.order?.let { controls.admitted(it) && it.query == requested.draft } == true &&
                    !accepted.draftDiffers && accepted.selection.inputs == requested.inputs) browseEditorOpen = false
            }
        },
        onCancel = ::cancelBrowseEditor,
        onClearFilters = { if (browseEditorVisitCurrent() && browseViewCurrent()) browseQuery.controls?.clearFilters() },
    )
    val collectionAuthoringBinding = indexBinding?.let { index ->
        collectionState.authority?.let { authority -> runCatching { com.ferrex.android.core.collections.CollectionAuthoringBinding(authority, index) }.getOrNull() }
    }
    val inspectedCollectionId = collectionState.inspection?.collectionId
    val inspectedCollectionSummary = collectionState.destinations.firstOrNull { it.identity.id == inspectedCollectionId }
    val collectionAuthoringAvailable = inspectedCollectionSummary?.let {
        it.owner.type == "user" && it.owner.userId == collectionState.authority?.userId
    } ?: true
    val inspectedCollectionVisit = collectionState.inspection?.navigationId
    // Capture the rendered inspection explicitly so Compose replaces this callback
    // when its collection, visit or authority changes.
    val collectionViewCurrent: () -> Boolean = {
        inspectedCollectionId != null && collectionAuthoringBinding != null &&
        libraryIndexTransport?.isCurrent(collectionAuthoringBinding.index) == true &&
        collectionAuthoringController?.state?.value?.binding == collectionAuthoringBinding &&
        collectionSaveController?.state?.value?.inspection?.collectionId == inspectedCollectionId &&
        collectionSaveController?.state?.value?.inspection?.navigationId == inspectedCollectionVisit &&
        routes.selectedDestination == selectedDestination && routes.selectedDetailRoute == null && routes.activePlaybackContract == null &&
        shell?.isAdmitted() != false
    }
    val collectionLibrary = com.ferrex.android.ui.collections.rememberPhoneCollectionLibrary(
        collectionAuthoringController, collectionAuthoringBinding, inspectedCollectionId, libraryIndexTransport, collectionOccurrenceResolver,
        browseLibraries, movieLibraries, seriesLibraries, repositoryState?.scope, browseBackdropSize,
        state.online,
        inspectedCollectionId != null && selectedDetailRoute == null && activePlaybackContract == null,
        collectionViewCurrent, onConfirmed = { id ->
            if (collectionViewCurrent() && collectionSaveController?.state?.value?.inspection?.collectionId == id)
                collectionSaveController.refreshInspection()
        }, allowMemberEditing = collectionMemberEditingApproved, authoringAvailable = collectionAuthoringAvailable,
        ownedSummary = inspectedCollectionSummary?.takeIf { it.owner.userId != null && collectionAuthoringAvailable })
    RememberBrowseMovieCacheEntry(libraryRepository, collectionAuthoringBinding?.index, collectionLibrary.library,
        visible = inspectedCollectionId != null && selectedDetailRoute == null && activePlaybackContract == null,
        online = state.online,
        cacheReady = movieLibraries.any { it.library.id == collectionLibrary.library?.id } &&
            collectionAuthoringBinding?.index?.matchesCache(repositoryState?.scope) == true) {
        val library = collectionLibrary.library
        if (collectionViewCurrent() && library?.kind == LibraryKind.Movies)
            libraryRepository?.syncMovieLibrary(scope, library, browseLibraries)
    }
    val collectionQueryKeys = remember(collectionLibrary.query.admittedOrder, collectionLibrary.query.cards) {
        val tab = if (collectionLibrary.library?.kind == LibraryKind.Series) HomeLibraryTab.Series else HomeLibraryTab.Movies
        if (collectionLibrary.query.admittedOrder == null) emptyList()
        else listOf("browse-section:${tab.name}") + collectionLibrary.query.cards.map { it.stableKey }
    }
    val collectionQueryVisit = collectionLibrary.view?.viewportKey ?: "collection-library:unavailable"
    val collectionQueryViewportKey = "$collectionQueryVisit:${collectionLibrary.query.state.applied.identityKey}:${collectionMode.name}"
    val collectionQueryGrid = rememberRetainedPhoneGrid(shell, collectionQueryViewportKey, collectionQueryKeys,
        if (shell == null) fallbackCollectionLayouts.get(collectionRetentionAuthority, collectionQueryVisit, collectionMode) else null,
        collectionLibrary.query.admittedOrder?.generation)
    val collectionQueryVisibleKeys by remember(collectionQueryGrid) { derivedStateOf { collectionQueryGrid.layoutInfo.visibleItemsInfo.map { it.key.toString() } } }
    LaunchedEffect(collectionLibrary.query.controls, collectionLibrary.query.admittedOrder, collectionQueryVisibleKeys, selectedDetailRoute, activePlaybackContract) {
        if (collectionViewCurrent()) collectionLibrary.query.loadVisible(collectionQueryVisibleKeys)
    }
    fun changeCollectionQueryLayout(next: CollectionViewMode) {
        if (!collectionViewCurrent() || next == collectionMode || collectionRetentionAuthority == null) return
        val item = collectionQueryGrid.layoutInfo.visibleItemsInfo.firstOrNull { it.index == collectionQueryGrid.firstVisibleItemIndex }
        val anchor = PhoneViewport(collectionQueryViewportKey, item?.key?.toString(), collectionQueryGrid.firstVisibleItemIndex, collectionQueryGrid.firstVisibleItemScrollOffset)
        if (shell != null) shell.recordViewport(anchor)
        else fallbackCollectionLayouts.put(collectionRetentionAuthority, collectionQueryVisit, collectionMode, anchor)
        val nextKey = "$collectionQueryVisit:${collectionLibrary.query.state.applied.identityKey}:${next.name}"
        if (shell?.viewport(nextKey) == null) CollectionLayoutAnchor(item?.key?.toString(), anchor.index, anchor.offset).forUnvisitedLayout(collectionQueryKeys)?.let { seed ->
            val viewport = PhoneViewport(nextKey, seed.itemKey, seed.index, seed.offset)
            if (shell != null) shell.recordViewport(viewport)
            else if (fallbackCollectionLayouts.get(collectionRetentionAuthority, collectionQueryVisit, next) == null)
                fallbackCollectionLayouts.put(collectionRetentionAuthority, collectionQueryVisit, next, viewport)
        }
        changeCollectionLayout(next)
    }
    val collectionEditDraft = collectionLibrary.authoring.draft as? com.ferrex.android.core.collections.CollectionAuthoringDraft.Members
    val collectionEditGrid = rememberRetainedPhoneGrid(shell, "collection-edit:$inspectedCollectionId:${collectionMode.name}", collectionEditDraft?.plan?.orderKeys.orEmpty())
    val collectionEditVisibleKeys by remember(collectionEditGrid) { derivedStateOf { collectionEditGrid.layoutInfo.visibleItemsInfo.map { it.key.toString() } } }
    val collectionEditDisplay = remember(collectionLibrary.authoring, collectionState.authority, collectionState.inspection) {
        com.ferrex.android.core.collections.collectionEditDisplayIndex(collectionLibrary.authoring, collectionState)
    }
    val collectionViewBase = collectionEditDraft?.plan?.snapshot?.takeIf {
        collectionLibrary.view == null && it.complete && it.state.collection_id == inspectedCollectionId
    }
    val collectionViewDisplay = collectionViewBase?.let { CollectionBrowseDisplayScope(it.state.collection_id, it.state.title, null) }
    var retainedCollectionSelection by key(routePersistenceScope, scope.authorizationKey, scope.authorizationEpoch, inspectedCollectionVisit) {
        rememberSaveable { mutableStateOf<String?>(null) }
    }
    val collectionViewControls = remember(libraryIndexTransport, collectionAuthoringBinding, inspectedCollectionId) {
        libraryIndexTransport?.let { transport -> LibraryBrowseControls.forCollection(transport) { binding, display, selection ->
            if(binding == collectionAuthoringBinding?.index && display.collectionId == inspectedCollectionId)
                retainedCollectionSelection = com.ferrex.android.ui.collections.encodeCollectionSelection(selection)
        } }
    }
    // This owner stages local values only (index = null). Composition replacement can
    // retain it; terminal close here would poison the restored editor. Authority-bound
    // bindCollection and the current-visit guards remain the action boundary.
    val emptyCollectionViewControls = remember { mutableStateOf(LibraryBrowseControlsState()) }
    val collectionViewControlsState by collectionViewControls?.state?.collectAsState() ?: emptyCollectionViewControls
    var collectionViewEditorVisit by key(routePersistenceScope, scope.authorizationKey, scope.authorizationEpoch, inspectedCollectionVisit) {
        rememberSaveable { mutableStateOf<String?>(null) }
    }
    var collectionViewEditorError by rememberSaveable(collectionAuthoringBinding, inspectedCollectionVisit) { mutableStateOf<String?>(null) }
    val renderedCollectionViewEditorVisit = collectionViewEditorVisit
    fun collectionOnlyViewCurrent() = collectionViewCurrent() && state.online && collectionViewBase != null && collectionViewDisplay != null &&
        collectionViewQueryReader?.isCurrent(collectionAuthoringBinding!!.index) == true &&
        (collectionAuthoringController?.state?.value?.draft as? com.ferrex.android.core.collections.CollectionAuthoringDraft.Members)?.plan?.snapshot == collectionViewBase
    val collectionOnlyView = com.ferrex.android.ui.collections.rememberPhoneCollectionViewQuery(
        collectionViewQueryOwner, collectionAuthoringBinding.takeIf { collectionViewBase != null }, collectionViewBase,
        state.online, ::collectionOnlyViewCurrent, onApplied = {})
    LaunchedEffect(collectionViewControls, collectionAuthoringBinding, collectionViewDisplay, collectionViewBase) {
        val query = collectionOnlyView.state.appliedQuery ?: LibraryBrowseQuery()
        val retained = retainedCollectionSelection?.let { com.ferrex.android.ui.collections.decodeCollectionSelection(it) }
        collectionViewControls?.bindCollection(collectionAuthoringBinding?.index, collectionViewDisplay,
            retained ?: LibraryBrowseSelection(applied = query, draft = query), collectionOnlyView.state.order == com.ferrex.android.core.collections.CollectionViewOrder.Query)
        // A restored visit reacquires capabilities for this exact collection and grant.
        val restoredVisit = collectionViewEditorVisit
        val restoredBinding = collectionAuthoringBinding
        val restoredDisplay = collectionViewDisplay
        if(restoredVisit != null && restoredBinding != null && restoredDisplay != null && collectionOnlyViewCurrent()) {
            val generation = collectionViewControls?.state?.value?.generation
            val capabilities = collectionViewQueryReader?.capabilities(restoredBinding.index)
            if(collectionViewEditorVisit == restoredVisit && collectionOnlyViewCurrent() && generation != null && capabilities is LibraryIndexResult.Success)
                collectionViewControls?.adoptCollectionCapabilities(restoredBinding.index, restoredDisplay, generation, capabilities.value)
        }
    }
    fun collectionViewEditorCurrent() = renderedCollectionViewEditorVisit != null &&
        collectionViewEditorVisit == renderedCollectionViewEditorVisit && collectionOnlyViewCurrent() &&
        collectionViewControls?.collectionBound(collectionAuthoringBinding!!.index, collectionViewDisplay!!) == true
    fun cancelCollectionViewEditor() {
        if (!collectionViewEditorCurrent()) return
        collectionViewControls?.cancelCollectionDraft(collectionAuthoringBinding!!.index, collectionViewDisplay!!)
        collectionViewEditorVisit = null
        collectionViewEditorError = null
    }
    fun openCollectionViewEditor() {
        val controls = collectionViewControls ?: return
        val binding = collectionAuthoringBinding ?: return
        val display = collectionViewDisplay ?: return
        if (!collectionOnlyViewCurrent() || !controls.collectionBound(binding.index, display)) return
        val visit = java.util.UUID.randomUUID().toString()
        collectionViewEditorVisit = visit
        collectionViewEditorError = null
        val generation = controls.state.value.generation
        coroutineScope.launch {
            val capabilities = collectionViewQueryReader?.capabilities(binding.index)
            if (collectionViewEditorVisit != visit || !collectionOnlyViewCurrent()) return@launch
            if (capabilities is LibraryIndexResult.Success)
                controls.adoptCollectionCapabilities(binding.index, display, generation, capabilities.value)
            else collectionViewEditorError = "Collection view controls could not be verified. Close and reopen to retry."
        }
    }
    val collectionViewEditorCallbacks = LibraryBrowseControlsCallbacks(
        onDraftChange = { query -> if (collectionViewEditorCurrent() && !collectionOnlyView.state.loading &&
            collectionViewControls?.state?.value?.selection == collectionViewControlsState.selection) collectionViewControls?.editDraft(query) },
        onInput = { input -> if (collectionViewEditorCurrent() && !collectionOnlyView.state.loading) collectionViewControls?.editInput(input) },
        onClearFilters = { if (collectionViewEditorCurrent() && !collectionOnlyView.state.loading) collectionViewControls?.clearFilters() },
        onCancel = ::cancelCollectionViewEditor,
        onApply = {
            val controls = collectionViewControls
            val owner = collectionViewQueryOwner
            val binding = collectionAuthoringBinding
            val base = collectionViewBase
            val display = collectionViewDisplay
            if (controls != null && owner != null && binding != null && base != null && display != null &&
                collectionViewEditorCurrent() && !owner.current(binding, base).loading && controls.state.value.canApply) {
                val requested = controls.state.value.selection
                coroutineScope.launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) {
                    com.ferrex.android.ui.collections.applyPhoneCollectionViewQuery(owner, binding, base, requested.draft, null,
                        viewCurrent = { collectionViewEditorCurrent() && controls.state.value.selection == requested },
                        onApplied = { accepted ->
                            if (collectionViewEditorCurrent() && controls.state.value.selection == requested &&
                                controls.adoptCollectionApplied(binding.index, display, accepted.query)) {
                                collectionViewEditorVisit = null
                                collectionViewEditorError = null
                            }
                        })
                }
            }
        })
    val collectionViewKeys = remember(collectionOnlyView.state.base, collectionOnlyView.state.projection, collectionOnlyView.state.order) {
        val rows = if (collectionOnlyView.state.order == com.ferrex.android.core.collections.CollectionViewOrder.SavedOrder)
            collectionOnlyView.state.base?.items.orEmpty() else collectionOnlyView.state.projection?.rows?.map { it.source }.orEmpty()
        listOf("collection-view-summary") + rows.map { it.item_key }
    }
    val collectionViewViewport = "collection-view:$inspectedCollectionVisit:${collectionOnlyView.state.order}:${collectionOnlyView.state.appliedQuery?.identityKey}:${collectionMode.name}"
    val collectionViewGrid = rememberRetainedPhoneGrid(shell, collectionViewViewport, collectionViewKeys)
    val collectionViewVisibleKeys by remember(collectionViewGrid) { derivedStateOf { collectionViewGrid.layoutInfo.visibleItemsInfo.map { it.key.toString() } } }
    val collectionViewDemandIndex = remember(collectionOnlyView.state.base, collectionOnlyView.state.projection, collectionOnlyView.state.order) {
        val rows = if (collectionOnlyView.state.order == com.ferrex.android.core.collections.CollectionViewOrder.SavedOrder)
            collectionOnlyView.state.base?.items.orEmpty() else collectionOnlyView.state.projection?.rows?.map { it.source }.orEmpty()
        BrowseViewportIndex(rows) { it.item_key }
    }
    val collectionViewDemandOccurrences = remember(collectionViewDemandIndex, collectionViewVisibleKeys) {
        collectionViewDemandIndex.window(collectionViewVisibleKeys)
    }
    val collectionViewDemand = remember(collectionViewDemandOccurrences) { collectionViewDemandOccurrences.map { it.item_key }.toSet() }
    fun changeCollectionViewLayout(next: CollectionViewMode) {
        if (!collectionOnlyViewCurrent() || collectionViewEditorVisit != null || next == collectionMode) return
        val first = collectionViewGrid.layoutInfo.visibleItemsInfo.firstOrNull { it.index == collectionViewGrid.firstVisibleItemIndex }
        val anchor = PhoneViewport(collectionViewViewport, first?.key?.toString(), collectionViewGrid.firstVisibleItemIndex, collectionViewGrid.firstVisibleItemScrollOffset)
        shell?.recordViewport(anchor)
        val nextKey = "collection-view:$inspectedCollectionVisit:${collectionOnlyView.state.order}:${collectionOnlyView.state.appliedQuery?.identityKey}:${next.name}"
        if (shell?.viewport(nextKey) == null) CollectionLayoutAnchor(anchor.itemId, anchor.index, anchor.offset).forUnvisitedLayout(collectionViewKeys)?.let { seed ->
            shell?.recordViewport(PhoneViewport(nextKey, seed.itemKey, seed.index, seed.offset))
        }
        if (shell == null || shell.selectLayout(layoutBinding, layoutGeneration, LayoutView.Collections, collectionModeVisit, LayoutChoice.valueOf(next.name)))
            fallbackCollectionMode = next.name
    }
    val collectionActiveMemberKeys = when {
        collectionLibrary.membersEditing -> collectionEditDisplay.legacyKeysFor(collectionEditVisibleKeys)
        collectionViewBase != null && collectionOnlyViewCurrent() -> collectionEditDisplay.legacyKeysFor(collectionViewDemand.toList())
        else -> collectionVisibleKeys
    }
    val cachedBrowse = remember(repositoryState, browseBackdropSize) { CachedBrowseProjection(repositoryState, browseBackdropSize) }
    val collectionDemandIndex = remember(collectionState.inspection?.snapshot) { BrowseViewportIndex(collectionState.inspection?.snapshot?.members.orEmpty()) { it.itemKey } }
    val collectionDemandMembers = remember(collectionLibrary.membersEditing, collectionViewBase, collectionViewQueryOwner,
        collectionOnlyViewCurrent(), collectionEditDisplay, collectionViewDemandOccurrences, collectionDemandIndex, collectionActiveMemberKeys) {
        if (!collectionLibrary.membersEditing && collectionViewBase != null && collectionViewQueryOwner != null) {
            if (collectionOnlyViewCurrent()) collectionEditDisplay.membersFor(collectionViewDemandOccurrences) else emptyList()
        } else collectionDemandIndex.window(collectionActiveMemberKeys)
    }
    val collectionCardBinding = collectionState.inspection?.snapshot?.let { snapshot ->
        collectionState.authority?.let { com.ferrex.android.core.collections.MediaCardBinding(it, snapshot.collectionId, snapshot.revision) }
    }
    val collectionCardController = remember(collectionOccurrenceResolver, collectionSaveController, state.sessionKey) {
        collectionOccurrenceResolver?.let { resolver -> com.ferrex.android.core.collections.MediaCardSummaryController(resolver) { captured ->
            val live = collectionSaveController?.state?.value
            live?.authority == captured.authority && live.inspection?.snapshot?.let { it.collectionId == captured.surfaceKey && it.revision == captured.revision } == true &&
                CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) == captured.authority
        } }
    }
    androidx.compose.runtime.DisposableEffect(collectionCardController) { onDispose { collectionCardController?.close() } }
    val emptyMediaCardState = remember { mutableStateOf(com.ferrex.android.core.collections.MediaCardState()) }
    val observedCollectionCards by collectionCardController?.state?.collectAsState() ?: emptyMediaCardState
    val collectionCardState = observedCollectionCards.takeIf { it.binding == collectionCardBinding } ?: com.ferrex.android.core.collections.MediaCardState()
    val collectionSummaries = collectionCardState.cards
    val summaryDemand = remember(collectionDemandMembers, collectionActiveMemberKeys) {
        collectionDemandMembers.sortedBy { if (it.itemKey in collectionActiveMemberKeys) 0 else 1 }.map { it.mediaId }.filter { it.kind in setOf("movie", "series") }.distinct().take(50)
    }
    LaunchedEffect(collectionCardController, collectionCardBinding, collectionState.inspection?.id, collectionState.inspection?.loading, selectedDetailRoute, activePlaybackContract, summaryDemand) {
        collectionCardController?.bind(collectionCardBinding)
        if (collectionCardBinding != null && collectionState.inspection?.loading == false && selectedDetailRoute == null && activePlaybackContract == null)
            collectionCardController?.load(collectionCardBinding, summaryDemand)
    }
    fun collectionCard(member: CollectionMember) = cachedBrowse.cardForMember(member, collectionSummaries)
    fun cardPresentation(card: LibraryMediaCard): com.ferrex.android.core.browse.BrowseMediaPresentation? {
        val media = runCatching { CollectionMediaId(card.route.mediaType.routeValue, card.route.mediaId) }.getOrNull()
        if (media != null && media in collectionSummaries) return cachedBrowse.presentation(card, collectionSummaries)
        return cachedBrowse.presentation(card)
            ?: media?.let { browseSummaryState.cards[it]?.presentation() ?: collectionLibrary.query.summaries.cards[it]?.presentation() }
    }
    val collectionViewRows = remember(collectionViewBase, collectionEditDisplay, collectionViewDemand, cachedBrowse, collectionSummaries,
        browseBackdropSize, browseSummaryState.cards, collectionLibrary.query.summaries.cards) {
        collectionViewBase?.items.orEmpty().map { item ->
            val member = collectionEditDisplay.memberFor(item)
            val card = member?.takeIf { item.item_key in collectionViewDemand }?.let(::collectionCard)
            com.ferrex.android.ui.collections.PhoneCollectionViewRow(item, card, card?.let(::cardPresentation), member != null)
        }
    }
    fun currentCollectionViewMember(item: com.ferrex.android.core.collections.CollectionEditableItem): CollectionMember? {
        if (!collectionOnlyViewCurrent() || collectionViewEditorVisit != null) return null
        val current = collectionViewQueryOwner?.current(collectionAuthoringBinding, collectionViewBase) ?: return null
        if (current.generation != collectionOnlyView.state.generation || current.loading || current.base?.items?.none { it == item } != false ||
            current.order == com.ferrex.android.core.collections.CollectionViewOrder.Query && current.projection?.rows?.none { it.source == item } != false) return null
        val authoring = collectionAuthoringController?.state?.value ?: return null
        if (authoring.pending != null || authoring.busy || authoring.draftNeedsReload || authoring.storageBlocked) return null
        val legacy = collectionSaveController?.state?.value ?: return null
        return com.ferrex.android.core.collections.collectionEditDisplayIndex(authoring, legacy).memberFor(item)
    }
    val collectionMemberCards = collectionDemandMembers.mapNotNull(::collectionCard)
    val collectionQueryDemand = remember(collectionLibrary.query.cards) { BrowseViewportIndex(collectionLibrary.query.cards) { it.stableKey } }
    val collectionQueryImageCards = if (collectionViewCurrent()) collectionQueryDemand.window(collectionQueryVisibleKeys) else emptyList()
    val collectionCards = collectionMemberCards + collectionQueryImageCards
    val imageLoader = rememberScopedImageLoader(imagePipeline, scope)
    val gridCards = if (selectedTab == HomeLibraryTab.Movies) indexedMovieCards.cards else selectedSeriesCards
    val libraryItemKeys = remember(selectedTab, gridCards, currentLibraryOrder) {
        if (currentLibraryOrder == null) emptyList()
        else listOf("browse-section:${selectedTab.name}") + gridCards.map { it.stableKey }
    }
    val activeLibraryId = if (selectedTab == HomeLibraryTab.Movies) selectedMovieLibraryId else selectedSeriesLibraryId
    val appliedBrowseQuery = if (browseQuery.state.library?.id == activeLibraryId) browseQuery.state.applied else retainedBrowse.applied
    val viewportKey = com.ferrex.android.navigation.concreteBrowseViewportKey(selectedTab, activeLibraryId, browseMode, appliedBrowseQuery)
    val legacyQuery = if (selectedTab == HomeLibraryTab.Movies) com.ferrex.android.core.browse.LibraryBrowseQuery.from(movieSort, movieFilter)
        else com.ferrex.android.core.browse.LibraryBrowseQuery.from(seriesSort, seriesFilter)
    val legacyAnchor = if (appliedBrowseQuery == legacyQuery) shell?.viewport(
        com.ferrex.android.navigation.concreteBrowseViewportKey(selectedTab, activeLibraryId, browseMode,
            if (selectedTab == HomeLibraryTab.Movies) movieFilter.name else seriesFilter.name,
            if (selectedTab == HomeLibraryTab.Movies) movieSort.name else seriesSort.name))?.copy(key = viewportKey) else null
    val libraryGridState = rememberRetainedPhoneGrid(shell, viewportKey,
        libraryItemKeys.takeIf { browseQuery.admittedOrder != null }.orEmpty(), legacyAnchor, browseQuery.admittedOrder?.generation,
        returning = returningAnchor)
    val homeListState = rememberRetainedPhoneList(shell, "home")
    val libraryGridVisibleKeys by remember(libraryGridState) {
        derivedStateOf { libraryGridState.layoutInfo.visibleItemsInfo.map { it.key.toString() } }
    }
    LaunchedEffect(browseQuery.controls, currentLibraryOrder, libraryGridVisibleKeys, browseVisible, personalFolder) {
        if (browseVisible && personalFolder == null) browseQuery.loadVisible(libraryGridVisibleKeys)
    }
    onCollectionNavigationObserved?.let { observer ->
        PhoneCollectionNavigationObservation(selectedDestination.name, selectedDetailRoute?.stableKey ?: "browse",
            appliedBrowseQuery.identityKey, libraryGridState, collectionGridState, selectedTab.name,
            selectedMovieLibraryId, selectedSeriesLibraryId, observer)
    }
    // A page already loaded this visit for the same media, shown on [route]: a series frame's
    // selection (season chip, sibling step, Up) changes its route but not its details.
    fun retainedDetail(route: MediaRouteArgs): DetailLoadResult? = detailHydrations.adopt(route) ?: hydratedDetail?.hydrationFor(route)
    // The result reads only this route's hydration, so that entry (not a copy of the whole map)
    // is the key; DetailCache.resolve then reruns only when one of its own inputs changes. A route
    // with no entry of its own adopts a retained page when it is selected, else it is hydrated.
    val selectedDetailHydration = selectedDetailRoute?.let { detailHydrations[it] }
    val detailResult = remember(repositoryState, selectedDetailRoute, hydratedDetail, selectedDetailHydration) {
        selectedDetailRoute?.let { route -> selectedDetailHydration ?: retainedDetail(route) ?: DetailCache.resolve(repositoryState, route) }
    }
    val seasonParentCaller = routes.caller
    LaunchedEffect(detailResult, seasonParentCaller) {
        val legacy = detailResult as? DetailLoadResult.Season ?: return@LaunchedEffect
        val series = legacy.series ?: return@LaunchedEffect
        if (routes.isCurrent(seasonParentCaller)) routes.openDetail(legacy.route.copy(mediaType = BrowseMediaType.Series,
            mediaId = series.id, seriesId = series.id, selectedSeasonId = legacy.season.id, navigateUp = true), seasonParentCaller)
    }
    val followDetailVisit = routes.caller
    val loadedSeriesFollow = com.ferrex.android.ui.detail.rememberPhoneDetailFollow(channelFeature, detailResult, followDetailVisit,
        selectedDetailRoute != null && activePlaybackContract == null, detailConnectionUi.networkActionsEnabled,
        showChannels = { routes.selectDestination(PhoneShellDestination.Channels) }) {
            routes.isCurrent(followDetailVisit) && com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted() != false &&
                detailResult?.route?.libraryId?.let { com.ferrex.android.core.contentaccess.ContentAccessAuthority.permits(scope, it) } == true
        }
    val hydrationVisit = routes.caller
    val hydrationParent = routes.selectedDetailCaller
    LaunchedEffect(selectedDetailRoute, hydrationVisit, hydrationParent, collectionOccurrenceResolver, scope, detailHydrationRetry) {
        val route = selectedDetailRoute ?: return@LaunchedEffect
        if (route.mediaType == BrowseMediaType.Unknown) return@LaunchedEffect
        val authority = CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) ?: return@LaunchedEffect
        fun current() = routes.isCurrent(hydrationVisit) && com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted() != false
        suspend fun hydrate(target: MediaRouteArgs) {
            if (!current() || target.libraryId?.let { com.ferrex.android.core.contentaccess.ContentAccessAuthority.permits(scope, it) } != true) return
            detailHydrations.put(target, DetailLoadResult.Missing(target, "Loading details…", "Loading media information.", target.libraryId), route, hydrationParent)
            val result = collectionOccurrenceResolver?.resolve(authority, CollectionMediaId(target.mediaType.routeValue, target.mediaId))
            if (!current()) return
            // The resolver answers with the bare canonical route; the frame's route keeps its series selection.
            detailHydrations.put(target, admitHydratedDetail(target, result) { com.ferrex.android.core.contentaccess.ContentAccessAuthority.permits(scope, it) },
                route, hydrationParent)
        }
        if (detailResult is DetailLoadResult.Missing || detailHydrationRetry != 0) hydrate(route)
        // The immediate caller also supplies its title after Activity/process recreation.
        // Resolving this one typed route reuses the canonical bundle cache, never a library sync.
        hydrationParent?.takeIf { it != route }?.let { parent ->
            val loaded = detailHydrations[parent] ?: retainedDetail(parent) ?: DetailCache.resolve(repositoryState, parent)
            if (loaded is DetailLoadResult.Missing) hydrate(parent)
        }
    }
    val watchDetailVisit = routes.caller
    fun detailWatchCurrent(detail: DetailLoadResult?) = routes.isCurrent(watchDetailVisit) && detail?.route == routes.selectedDetailRoute &&
        com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) &&
        shell?.isAdmitted() != false
    val typedDetailWatch = com.ferrex.android.ui.detail.rememberPhoneDetailGlobalWatch(globalWatchPort,
        com.ferrex.android.ui.detail.phoneManualWatchTarget(detailResult), watchDetailVisit,
        selectedDetailRoute != null && activePlaybackContract == null) {
            routes.isCurrent(watchDetailVisit) && com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted() != false
        }
    val detailWatchLoading = com.ferrex.android.ui.detail.rememberDetailWatchLoading(
        watchRepository, detailResult, watchDetailVisit) { detailWatchCurrent(detailResult) }
    val playsFrom = com.ferrex.android.ui.detail.rememberPlaysFrom(playsFromTransport, state.sessionKey, selectedDetailRoute?.mediaId,
        reachable = !playerVisible && detailConnectionUi.networkActionsEnabled)
    LaunchedEffect(watchStateInvalidationBus, watchRepository, detailResult, watchDetailVisit, globalWatchPort) {
        watchStateInvalidationBus?.events?.collect {
            watchRepository?.refreshDetailProgress(detailResult) { detailWatchCurrent(detailResult) }
            refreshPhoneGlobalWatchAfterInvalidation(globalWatchPort, com.ferrex.android.ui.detail.phoneManualWatchTarget(detailResult)) {
                routes.isCurrent(watchDetailVisit) && com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted() != false
            }
        }
    }
    val gridDemandIndex = remember(gridCards) { BrowseViewportIndex(gridCards) { it.stableKey } }
    val activeGridCardsForImages = remember(gridDemandIndex, libraryGridVisibleKeys, selectedDestination) {
        if (selectedDestination == PhoneShellDestination.Libraries) gridDemandIndex.window(libraryGridVisibleKeys) else emptyList()
    }
    var stagedCollectionImageKeys by remember(collectionAuthoringBinding) { mutableStateOf<Set<ImageRequestKey>>(emptySet()) }
    val imageKeys = remember(homeFeature, activeGridCardsForImages, detailResult, watchState, collectionCards, stagedCollectionImageKeys, channelImageKeys, homeChannelImageKeys, artworkImageKeys, connectionImages) {
        // Phone Home draws backdrops only on Continue Watching cards and its theater-plate stage.
        (HomeImageDemand.keys(homeFeature, includeStageCandidates = true) + BrowseViewportDemand.imageKeys(activeGridCardsForImages) +
            BrowseViewportDemand.imageKeys(collectionCards) + stagedCollectionImageKeys + DetailCache.imageKeys(detailResult, watchState) + channelImageKeys + homeChannelImageKeys + artworkImageKeys + connectionImages).toSet()
    }
    val visibleImageState = rememberVisibleImageResolutionState(
        scope = scope,
        imageRepository = imageRepository,
        visibleKeys = imageKeys,
    )
    val imageResolutions = visibleImageState.resolutions
    com.ferrex.android.ui.connections.ConnectionDialog(connections, false, imageResolutions, imageLoader, detailResult) {
        routes.openDetail(it, connectionCaller)
    }

    fun retryDetailCacheSync(route: MediaRouteArgs?) {
        if (route != null && routes.selectedDetailRoute == route && routes.activePlaybackContract == null &&
            com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted() != false) {
            detailHydrations.remove(route)
            detailHydrationRetry++
        }
    }

    fun retryDetailWatch(detail: DetailLoadResult?) {
        coroutineScope.launch {
            watchRepository?.refreshDetailProgress(detail) { detailWatchCurrent(detail) }
        }
    }

    fun runNetworkAction(action: suspend () -> Unit) {
        if (!detailConnectionUi.networkActionsEnabled) {
            playbackNotice = detailConnectionUi.networkActionMessage
            playbackNoticeVisit = null
            return
        }
        coroutineScope.launch { action() }
    }

    suspend fun refreshVisibleWatchState(detail: DetailLoadResult?, stillCurrent: () -> Boolean = { detailWatchCurrent(detail) }) {
        watchRepository?.refreshDetailProgress(detail, stillCurrent)
    }

    // The same session is usable again (D6 AuthorityRestored): the reads on screen are refreshed.
    LaunchedEffect(state.restorations, scope.directoryName) {
        if (refreshed[0] != state.restorations) {
            refreshed[0] = state.restorations
            playbackNotice = null
            playbackNoticeVisit = null
            val selectedLibraryId = when (selectedTab) {
                HomeLibraryTab.Movies -> selectedMovieInfo?.id
                HomeLibraryTab.Series -> selectedSeriesInfo?.id
            }
            visibleImageState.retryVisibleNow()
            libraryRepository?.refreshLibraries(scope, selectedLibraryId)
            homeController?.load()?.await()
            refreshVisibleWatchState(detailResult)
        }
    }

    fun soloStory() = indexAuthority.snapshot?.storySupported == true &&
        ordinaryPlayback != null && playbackSession != null &&
        !playbackSession.host.remoteControlSelected && !playbackSession.host.sharedPlayback() &&
        connectedPlayback?.remote?.party?.active != true && companionRoot.playbackDestinationCurrent()

    fun playReadiness() = PlaybackLaunchPolicy.readiness(
        networkActionsEnabled = detailConnectionUi.networkActionsEnabled,
        networkActionMessage = detailConnectionUi.networkActionMessage,
        ticketTransportReady = playbackSession != null && playbackTicketTransport != null,
        streamUrlFactoryReady = playbackStreamUrlFactory != null,
        streamingHttpClientReady = streamingHttpClient != null,
    )

    val titleFrame = routes.navigation.view.top.id
    val placeReturns = remember(scope, state.sessionKey, playbackSession, titleFrame) {
        com.ferrex.android.ui.player.StoryReturnSlot()
    }
    val placeReturn = placeReturns.present(playbackSession, ordinaryPlayback, playIntent, ::currentPlayAuthority, ::playReadiness) {
        routes.navigation.view.top.id == titleFrame && routes.navigation.playback != null &&
            routes.navigation.installedLayer == routes.navigation.playback && shell?.isAdmitted() != false && soloStory() &&
            connections?.visible != true && com.ferrex.android.core.contentaccess.ContentAccessAuthority.snapshot(scope)?.storyTools == true
    }

    fun launchPlayback(contract: PlaybackRouteContract,
        entered: com.ferrex.android.navigation.PhoneDetailPlayEntry? = null, catchUp: Boolean = false, recovered: Boolean = false,
        prior: com.ferrex.android.core.detail.StoryReturnPoint? = null) {
        val localStory = catchUp || recovered
        if (entered != null && !entered.current(routes)) return
        // The surface where Play was pressed, captured at the press (S6, D15): a progress read
        // reports Back to Rust once it is no longer current, and the launch keeps it as caller.
        val pressedCaller = entered?.caller ?: routes.caller
        val pressedAuthorized = com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope)
        val pressed = { connections?.visible != true && routes.isCurrent(pressedCaller) && entered?.current(routes) != false &&
            (!pressedAuthorized || com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope)) }
        playIntent.activate(
            route = contract,
            authority = currentPlayAuthority(),
            readiness = playReadiness(),
            current = pressed,
            launch = { route ->
                playbackNotice = null
                playbackNoticeVisit = null
                if (!companionRoot.playbackDestinationCurrent()) {
                    showPlaybackFailure("Playback destination changed")
                } else if (localStory && (!soloStory() || playbackSession?.host?.storyConnection?.invoke(route) == null)) {
                    showPlaybackFailure(if (recovered) "Find your place during solo playback on this device." else "Catch up with Story during solo playback on this device.")
                } else if (!localStory && connectedPlayback?.remote?.party?.offerMedia(route) == true) {
                    // The caller stays in the browser until the server starts the scene.
                    Unit
                } else if (ordinaryPlayback == null) {
                    if (!routes.startPlayback(route, pressedCaller)) showPlaybackFailure("Playback authorization changed")
                } else {
                    fun authorized() = companionRoot.playbackDestinationCurrent() &&
                        com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted() != false
                    val current = { connections?.visible != true && routes.isCurrent(pressedCaller) &&
                        entered?.current(routes) != false && authorized() && (!localStory || soloStory()) }
                    if (!ordinaryPlayback.request(route,
                            startPaused = catchUp,
                            installed = {
                                if (catchUp && it == route) playbackSession?.host?.armStoryEntry(it)
                                if (recovered && it == route) playbackSession?.host?.startsAtFoundPlace(it)
                                if (recovered && it == route && prior != null && playbackSession != null) {
                                    placeReturns.install(playbackSession.launchId, it, prior)
                                }
                            },
                            caller = when (routes.selectedDestination) {
                                PhoneShellDestination.Search -> com.ferrex.android.ui.player.PlaybackReturnSurface.Search
                                PhoneShellDestination.Collections -> com.ferrex.android.ui.player.PlaybackReturnSurface.Collections
                                PhoneShellDestination.Libraries -> if (routes.selectedTab == HomeLibraryTab.Movies)
                                    com.ferrex.android.ui.player.PlaybackReturnSurface.Movies else com.ferrex.android.ui.player.PlaybackReturnSurface.Series
                                else -> com.ferrex.android.ui.player.PlaybackReturnSurface.Home
                            }, frame = routes.selectedDetailRoute?.toRouteString().orEmpty(),
                            callerLibraryId = if (routes.selectedDestination == PhoneShellDestination.Libraries) {
                                if (routes.selectedTab == HomeLibraryTab.Movies) routes.selectedMovieLibraryId else routes.selectedSeriesLibraryId
                            } else null, callerCurrent = current, onPage = true) { result ->
                            // PlayStarted at admission (D15); Rust opens no layer for a stale caller (I2).
                            when (result) {
                                com.ferrex.android.core.di.OrdinaryLaunchResult.Started -> if (authorized()) routes.startPlayback(route, pressedCaller)
                                is com.ferrex.android.core.di.OrdinaryLaunchResult.Unavailable -> if (current()) showPlaybackFailure(result.message)
                            }
                        }) showPlaybackFailure("Playback needs attention")
                }
            },
            refuse = ::showPlaybackFailure,
            invalidated = { showPlaybackFailure("Your session needs attention. Sign in again to play.") },
        )
    }

    fun playResolved(detail: DetailLoadResult, entered: com.ferrex.android.navigation.PhoneDetailPlayEntry, home: HomePlayCapture? = null, fromStart: Boolean = false) {
        val page = DetailPageMapper.toPage(detail, watchState = watchRepository?.state?.value ?: watchState,
            networkActionsEnabled = detailConnectionUi.networkActionsEnabled, networkActionMessage = detailConnectionUi.networkActionMessage)
        val action = page.actions.firstOrNull { it.kind == DetailPageActionKind.Resume && it.enabled && it.playbackContract != null }
            ?: page.actions.firstOrNull { it.kind == DetailPageActionKind.Play && it.enabled && it.playbackContract != null }
        if (action?.playbackContract != null) {
            val contract = home?.start(action.playbackContract) ?: action.playbackContract
            launchPlayback(if (fromStart) contract.copy(startPositionSeconds = null, startOver = true) else contract, entered)
        }
        else showPlaybackFailure(page.actions.firstOrNull { it.kind in setOf(DetailPageActionKind.Play, DetailPageActionKind.Resume) }?.disabledReason ?: "Playback unavailable")
    }
    SideEffect {
        personal?.browser?.seriesPlayer = play@{ reference, library, file, replay, valid ->
            val authority = collectionRetentionAuthority ?: return@play false
            val entered = companionPlayEntry.takeIf { it.current(routes) } ?: return@play false
            fun current() = valid() && connections?.visible != true && entered.current(routes) &&
                shell?.isAdmitted() != false && com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope)
            val detail = com.ferrex.android.core.browse.resolveCatalogViewing(
                collectionOccurrenceResolver, authority, reference, library, file, ::current
            ) as? DetailLoadResult.Episode ?: return@play false
            refreshVisibleWatchState(detail, ::current)
            if (!current()) return@play false
            playResolved(detail, entered, fromStart = replay)
            true
        }
    }
    fun playCard(card: LibraryMediaCard) {
        val detail = hydratedDetail?.takeIf { it.route == card.route } ?: DetailCache.resolve(libraryRepository?.state?.value ?: repositoryState, card.route)
        // D15: the card's surface stays the caller; stopping playback returns to it.
        val entered = companionPlayEntry.takeIf { it.current(routes) } ?: return
        fun current() = connections?.visible != true && entered.current(routes) &&
            com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted() != false
        coroutineScope.launch {
            refreshVisibleWatchState(detail, ::current)
            if (current()) playResolved(detail, entered)
        }
    }
    // Saving from a poster only presents the existing chooser. The origin
    // checks its occurrence first, then we check the live grant and frame.
    val posterAuthority = CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey)
    val canSavePoster = posterAuthority != null && collectionState.authority == posterAuthority &&
        collectionState.layer == null && connections?.source == null && connections != null
    fun savePoster(route: MediaRouteArgs, title: String) {
        val controller = collectionSaveController ?: return
        val now = controller.state.value
        if (!canSavePoster || connections?.current() != true || connections.visible ||
            now.authority != posterAuthority || now.inspection != null || now.layer != null ||
            route.libraryId?.let { com.ferrex.android.core.contentaccess.ContentAccessAuthority.permits(scope, it) } != true) return
        val target = CollectionMediaId.saveTarget(route) ?: return
        homePlayRequest = null
        controller.open(CollectionSaveTarget(target, title, CollectionCaller(route, selectedDestination.name)))
    }
    fun openBrowseCard(card: LibraryMediaCard, play: Boolean, fromCollection: Boolean = false,
                       onAdmitted: (() -> Unit)? = null) {
        val controls = if (fromCollection) collectionLibrary.query.controls else browseQuery.controls
        val sourceOrder = controls?.state?.value?.order ?: return
        if (!(if (fromCollection) collectionViewCurrent() else browseViewCurrent()) || controls.admitted(sourceOrder) != true || sourceOrder.items.none {
            it.media_id.id == card.route.mediaId && it.media_id.kind == card.route.mediaType.routeValue && it.library_id == card.route.libraryId
        }) return
        if (onAdmitted != null) {
            onAdmitted()
            return
        }
        if (card.route.mediaType != BrowseMediaType.Series) {
            if (play) playCard(card) else routes.openDetail(card.route)
            return
        }
        val authority = CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) ?: return
        val requestId = java.util.UUID.randomUUID().toString()
        collectionActionId = requestId; collectionActionBusy = true; collectionActionError = null
        collectionActionRetry = { openBrowseCard(card, play, fromCollection) }
        fun current(): Boolean {
            val order = controls.state.value.order ?: return false
            val sourceCurrent = if (fromCollection) collectionViewCurrent() && collectionLibrary.library?.id == card.route.libraryId
                else routes.selectedDestination == PhoneShellDestination.Libraries && routes.selectedTab == HomeLibraryTab.Series && routes.selectedSeriesLibraryId == card.route.libraryId
            return collectionActionId == requestId && sourceCurrent && routes.selectedDetailRoute == null && routes.activePlaybackContract == null &&
                CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) == authority && order === sourceOrder && controls.admitted(order) &&
                order.items.any { it.media_id.id == card.route.mediaId && it.media_id.kind == "series" && it.library_id == card.route.libraryId } &&
                com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted() != false
        }
        coroutineScope.launch {
            val cachedState = libraryRepository?.state?.value
            val cached = if (sourceOrder.binding.matchesCache(cachedState?.scope)) DetailCache.resolve(cachedState, card.route) else null
            val result = if (cached != null && cached !is DetailLoadResult.Missing) com.ferrex.android.core.api.ApiResult.Success(cached)
                else collectionOccurrenceResolver?.resolve(authority, CollectionMediaId("series", card.route.mediaId))
                    ?: com.ferrex.android.core.api.ApiResult.NetworkError("Series metadata is unavailable. Check the connection and Retry.")
            if (!current()) { if (collectionActionId == requestId) { collectionActionId = null; collectionActionBusy = false }; return@launch }
            if (result is com.ferrex.android.core.api.ApiResult.Success && result.data !is DetailLoadResult.Missing) {
                val detail = result.data
                if (play) refreshVisibleWatchState(detail, ::current)
                if (!current()) { if (collectionActionId == requestId) { collectionActionId = null; collectionActionBusy = false }; return@launch }
                hydratedDetail = detail
                collectionActionId = null; collectionActionBusy = false; collectionActionRetry = null
                if (play) companionPlayEntry.takeIf { it.current(routes) }?.let { playResolved(detail, it) }
                else routes.openDetail(detail.route, companionPlayEntry.caller)
            } else {
                collectionActionBusy = false
                collectionActionError = "Couldn't load series. Check the connection and Retry."
            }
        }
    }
    fun homeActionAllowed(): Boolean {
        val collections = collectionSaveController?.state?.value
        return routes.selectedDestination == PhoneShellDestination.Home && routes.selectedDetailRoute == null &&
            routes.activePlaybackContract == null && collections?.inspection == null && collections?.layer == null && collectionActionId == null
    }
    fun playHome(rowKey: String, itemKey: String) {
        if (!homeActionAllowed()) return
        val capture = HomeFeatureState.capturePlay(homeController, state, libraryRepository?.state?.value, rowKey, itemKey) ?: return
        val request = java.util.UUID.randomUUID().toString()
        homePlayRequest = request
        fun current() = homePlayRequest == request && homeActionAllowed() &&
            HomeFeatureState.isCurrentPlay(capture, homeController, state, libraryRepository?.state?.value) &&
            com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted() != false
        coroutineScope.launch {
            val detail = withContext(Dispatchers.IO) { DetailCache.resolve(libraryRepository?.state?.value, capture.route) }
            refreshVisibleWatchState(detail, ::current)
            if (!current()) return@launch
            homePlayRequest = null
            companionPlayEntry.takeIf { it.current(routes) }?.let { playResolved(detail, it, capture) }
        }
    }
    fun resolveCollectionMember(member: CollectionMember, play: Boolean, sourceCurrent: () -> Boolean = { true }) {
        if (!sourceCurrent()) return
        val controller = collectionSaveController ?: return
        val occurrence = controller.occurrence(member) ?: return
        val destination = routes.selectedDestination
        val requestId = java.util.UUID.randomUUID().toString()
        collectionActionId = requestId; collectionActionBusy = true; collectionActionError = null
        collectionActionRetry = { resolveCollectionMember(member, play, sourceCurrent) }
        fun current() = sourceCurrent() && collectionActionId == requestId && controller.isCurrentOccurrence(occurrence) &&
            routes.selectedDestination == destination && routes.selectedDetailRoute == null && routes.activePlaybackContract == null &&
            com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted() != false
        coroutineScope.launch {
            if (member.catalog != null) {
                val title = catalogs?.browser?.collectionTitle(member)
                if (!current()) {
                    if (collectionActionId == requestId) { collectionActionId = null; collectionActionBusy = false }
                    return@launch
                }
                collectionActionBusy = false
                if (catalogs == null || title == null) {
                    collectionActionError = "Couldn't open the library title. Retry."
                    return@launch
                }
                collectionActionId = null
                collectionActionRetry = null
                controller.clearInspection()
                routes.selectDestination(PhoneShellDestination.Libraries)
                if (routes.selectedDestination == PhoneShellDestination.Libraries) catalogs.reveal(title, play)
                return@launch
            }
            val displayCard = cachedBrowse.cardForMember(member)
            val cached = withContext(Dispatchers.IO) {
                val reference = libraryRepository?.resolveCachedMedia(scope, com.ferrex.android.core.library.CachedMediaLookupKey(
                    com.ferrex.android.core.library.CachedMediaType.valueOf(member.mediaId.kind.replaceFirstChar(Char::uppercase)), member.mediaId.id))
                val route = reference?.let { MediaRouteArgs(com.ferrex.android.core.browse.BrowseMediaType.fromApi(member.mediaId.kind), member.mediaId.id, it.libraryId, com.ferrex.android.core.browse.BrowseSourceSurface.LibraryGrid) } ?: displayCard?.route
                route?.let { DetailCache.resolve(libraryRepository?.state?.value ?: repositoryState, it) }
            }
            val result = if (cached != null && cached !is DetailLoadResult.Missing) com.ferrex.android.core.api.ApiResult.Success(cached)
                else collectionOccurrenceResolver?.resolve(occurrence.authority, member.mediaId)
                    ?: com.ferrex.android.core.api.ApiResult.NetworkError("Media metadata is unavailable. Check the connection and Retry.")
            if (!current()) { if (collectionActionId == requestId) { collectionActionId = null; collectionActionBusy = false }; return@launch }
            if (result is com.ferrex.android.core.api.ApiResult.Success && result.data !is DetailLoadResult.Missing) {
                val detail = result.data
                if (play) refreshVisibleWatchState(detail, ::current)
                if (!current()) { if (collectionActionId == requestId) { collectionActionId = null; collectionActionBusy = false }; return@launch }
                hydratedDetail = detail
                collectionActionId = null; collectionActionBusy = false; collectionActionRetry = null
                if (play) companionPlayEntry.takeIf { it.current(routes) }?.let { playResolved(detail, it) }
                else routes.openDetail(detail.route, companionPlayEntry.caller)
            } else {
                collectionActionBusy = false
                collectionActionError = if (result is com.ferrex.android.core.api.ApiResult.HttpError && result.code == 404)
                    "This media is unavailable on this server." else "Couldn't load media. Check the connection and Retry."
            }
        }
    }
    suspend fun inspectChannelItem(fence: com.ferrex.android.core.channels.ChannelFeatureFence,
        item: com.ferrex.android.core.channels.ChannelItemPresentation): Boolean {
        val authority = CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) ?: return false
        fun current(): Boolean = channelCallerCurrent(fence) && routes.activePlaybackContract == null &&
            channelFeature?.snapshot()?.let { it.authoring == null && it.board?.board?.containsProgramme(item) == true } == true
        if (!current()) return false
        val id = item.mediaId
        val local = withContext(Dispatchers.IO) {
            val cache = libraryRepository ?: return@withContext null
            val key = com.ferrex.android.core.library.CachedMediaLookupKey(
                com.ferrex.android.core.library.CachedMediaType.valueOf(id.kind.replaceFirstChar(Char::uppercase)), id.id)
            val library = cache.resolveCachedMedia(scope, key)?.libraryId ?: return@withContext null
            if (library !in fence.binding.route.permittedLibraries) return@withContext null
            DetailCache.resolve(cache.state.value, MediaRouteArgs(com.ferrex.android.core.browse.BrowseMediaType.fromApi(id.kind),
                id.id, library, com.ferrex.android.core.browse.BrowseSourceSurface.LibraryGrid))
        }
        val detail = local?.takeUnless { it is DetailLoadResult.Missing } ?:
            (collectionOccurrenceResolver?.resolve(authority, id) as? com.ferrex.android.core.api.ApiResult.Success)?.data ?: return false
        if (!current() || detail is DetailLoadResult.Missing || detail.route.libraryId !in fence.binding.route.permittedLibraries) return false
        hydratedDetail = detail
        routes.openDetail(detail.route, channelCaller)
        return true
    }
    fun homeActionAllowedForRequest(requestId: String): Boolean {
        val collections = collectionSaveController?.state?.value
        return routes.selectedDestination == PhoneShellDestination.Home && routes.selectedDetailRoute == null &&
            routes.activePlaybackContract == null && collections?.inspection == null && collections?.layer == null && collectionActionId == requestId
    }
    fun openHomeDetails(row: String, item: String) {
        if (!homeActionAllowed()) return
        val route = HomeFeatureState.open(homeController, state, libraryRepository?.state?.value, row, item, allowColdDetails = true) ?: return
        val authority = CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) ?: return
        val cached = DetailCache.resolve(libraryRepository?.state?.value, route)
        if (cached !is DetailLoadResult.Missing) { routes.openDetail(cached.route); return }
        val id = runCatching { CollectionMediaId(route.mediaType.routeValue, route.mediaId) }.getOrNull() ?: return
        val requestId = java.util.UUID.randomUUID().toString()
        val homeCaller = routes.caller
        collectionActionId = requestId; collectionActionBusy = true; collectionActionError = null
        collectionActionRetry = { collectionActionId = null; openHomeDetails(row, item) }
        coroutineScope.launch {
            val result = collectionOccurrenceResolver?.resolve(authority, id)
                ?: com.ferrex.android.core.api.ApiResult.NetworkError("Media metadata is unavailable. Check the connection and Retry.")
            if (collectionActionId != requestId || !homeActionAllowedForRequest(requestId) ||
                !com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) || shell?.isAdmitted() == false ||
                CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) != authority ||
                !HomeFeatureState.isCurrentDetails(homeController, state, libraryRepository?.state?.value, row, item, route)) {
                if (collectionActionId == requestId) { collectionActionId = null; collectionActionBusy = false }
                return@launch
            }
            if (result is com.ferrex.android.core.api.ApiResult.Success && result.data !is DetailLoadResult.Missing) {
                val detail = result.data.withSourceSurface(route.sourceSurface)
                hydratedDetail = detail
                collectionActionId = null; collectionActionBusy = false; collectionActionRetry = null
                // A late open after the user left Home opens nothing (I2, in Rust).
                routes.openDetail(detail.route, homeCaller)
            } else {
                collectionActionBusy = false
                collectionActionError = if (result is com.ferrex.android.core.api.ApiResult.HttpError && result.code == 404)
                    "This media is unavailable on this server." else "Couldn't load media. Check the connection and Retry."
            }
        }
    }
    var builderOpen by rememberSaveable(scope.directoryName, state.sessionKey) { mutableStateOf(false) }
    fun selectRoot(destination: PhoneShellDestination) {
        if (destination == PhoneShellDestination.Collections) builderOpen = false
        companionRoot.close()
        homePlayRequest = null
        libraryChooserRequested = false
        collectionSaveController?.clearInspection()
        routes.selectDestination(destination)
        if (destination == PhoneShellDestination.Collections) collectionSaveController?.loadDirectory()
    }
    val suggestions = if (discovering) rememberCatalogSuggestions(catalogs,
        routes.searchQuery.takeIf { selectedDestination == PhoneShellDestination.Search }) { title ->
        selectRoot(PhoneShellDestination.Libraries)
        if (routes.selectedDestination == PhoneShellDestination.Libraries) catalogs?.reveal(title)
    } else null
    fun cardMetadata(card: LibraryMediaCard): String? = cachedBrowse.presentation(card)?.let { facts ->
        listOfNotNull(facts.year, facts.runtimeMinutes?.let { "$it min" }).joinToString(" · ").takeIf(String::isNotBlank)
    }



    val selectedBrowseLibraryId = when (selectedTab) {
        HomeLibraryTab.Movies -> selectedMovieInfo?.id
        HomeLibraryTab.Series -> selectedSeriesInfo?.id
    }

    fun syncSelectedLibrary() {
        coroutineScope.launch {
            when (selectedTab) {
                HomeLibraryTab.Movies -> selectedMovieInfo?.let {
                    libraryRepository?.syncMovieLibrary(scope, it, repositoryState?.libraries.orEmpty())
                } ?: libraryRepository?.refreshLibraries(scope)
                HomeLibraryTab.Series -> selectedSeriesInfo?.let {
                    libraryRepository?.syncSeriesLibrary(scope, it, repositoryState?.libraries.orEmpty())
                } ?: libraryRepository?.refreshLibraries(scope)
            }
        }
    }

    fun retryLibrary() {
        syncSelectedLibrary()
    }

    fun clearSelectedLibraryCache() {
        selectedBrowseLibraryId?.let { libraryRepository?.clearSelectedCache(scope, it) }
    }

    fun openSearchResult(target: SearchDetailTarget) {
        target.toMediaRouteArgs()?.let { route -> routes.openDetail(repositoryState?.let { DetailCache.seriesAtSeason(it, route) } ?: route) }
    }

    fun inspectCollection(id: String, title: String) {
        // A collection's members are a frame over the current one; its inspection follows the top frame.
        routes.navigation.openCollection(routes.caller, id, title)
    }

    fun approvedAuthorityCurrent() = indexBinding != null && libraryIndexTransport?.isCurrent(indexBinding) == true &&
        shell?.isAdmitted() != false && routes.selectedDetailRoute == null && routes.activePlaybackContract == null
    fun admittedHome() = homeController?.admittedState(state.serverUrl, state.user.id, state.sessionKey)
    val homeActorPorts = homeController?.let { home -> com.ferrex.android.ui.collections.PhoneHomeActorPorts(
        begin = { home.beginChoices() }, edit = { id, rows -> home.editChoices(rows, expectedDraftId = id) },
        save = { id, rows, action, layout, catalog ->
            val origin = home.admittedState(state.serverUrl, state.user.id, state.sessionKey).draft
            if (origin?.id == id && origin.baseRevision == layout && origin.baseCatalogRevision == catalog)
                home.saveLayout(rows, action, expectedDraftId = id)
            else kotlinx.coroutines.CompletableDeferred<com.ferrex.android.core.home.HomeActionResult>(com.ferrex.android.core.home.HomeActionResult.Rejected("Home choices changed; reload choices"))
        },
        discard = { id -> home.discardDraft(id) }, copy = { row, title, catalog -> home.copy(row, title, expectedCatalogRevision = catalog) },
        recover = { operation -> home.recover(expectedOperation = operation) },
        detach = { id, layout, catalog -> home.detach(id, com.ferrex.android.core.home.HomeSourceExpectation(layout, catalog)) }) }
    val approvedAuthoring = com.ferrex.android.ui.collections.rememberPhoneApprovedAuthoring(
        collectionAuthoringController, collectionAuthoringBinding, collectionLibrary,
        admittedHome() ?: com.ferrex.android.core.home.HomeState(), homeActorPorts, ::admittedHome, ::approvedAuthorityCurrent,
        browseQuery.admittedOrder, { browseQuery.controls?.admitted(it) == true },
        selectionCurrent = { row -> approvedAuthorityCurrent() && com.ferrex.android.core.contentaccess.ContentAccessAuthority.permits(scope, row.libraryId) },
        onSavedCollection = { id, title ->
            if (approvedAuthorityCurrent()) { collectionSaveController?.loadDirectory(); routes.selectDestination(PhoneShellDestination.Collections); inspectCollection(id, title) }
        })
    val homeChannelSelection = rememberPhoneHomeChannelSelection(scope, admittedHome() ?: HomeState(), ::admittedHome,
        approvedAuthoring.home, homeController, channelFeature, ::approvedAuthorityCurrent)
    SideEffect { stagedCollectionImageKeys = collectionEditDraft?.plan?.additions.orEmpty()
        .filter { it.clientKey in collectionEditVisibleKeys }.take(50)
        .mapNotNull { approvedAuthoring.stagedTitles[it.mediaId]?.imageKey }.toSet() }
    var initialHomeOffered by remember(state.serverUrl, state.user.id, state.sessionKey) { mutableStateOf(false) }
    LaunchedEffect(homeFeature.status, observedHomeState.home?.suggestions?.enrollment) {
        if (!initialHomeOffered && selectedDestination == PhoneShellDestination.Home && homeFeature.status == com.ferrex.android.core.home.HomeStatus.Ready &&
            observedHomeState.home?.suggestions?.enrollment == com.ferrex.android.core.home.HomeEnrollment.Pending) {
            initialHomeOffered = true; approvedAuthoring.openHome(true)
        }
    }

    val searchVisible = approvedAuthoring.adding || (selectedDestination == PhoneShellDestination.Search &&
        selectedDetailRoute == null && activePlaybackContract == null && collectionState.inspection == null)
    val searchPresentation = rememberPhoneSearchPresentation(
        shell = shell, repository = searchRepository, scope = scope, binding = indexBinding?.route,
        query = routes.searchQuery, resultTab = routes.selectedSearchResultTab,
        visible = searchVisible, online = state.online,
        imageRepository = imageRepository, imageLoader = imageLoader,
        viewCurrent = {
            approvedAuthoring.adding || (routes.selectedDestination == PhoneShellDestination.Search && routes.selectedDetailRoute == null &&
                routes.activePlaybackContract == null && collectionSaveController?.state?.value?.inspection == null &&
                shell?.isAdmitted() != false)
        },
        onQuery = routes::changeSearchQuery, onTab = routes::selectSearchResultTab,
        onOpenResult = ::openSearchResult,
        onSelectSource = if (approvedAuthoring.adding) approvedAuthoring.selectAdd else null,
        selectionVisitKey = approvedAuthoring.addVisitKey,
    )

    val builderAvailable = shell?.retainedBuilder?.review != null && collectionAuthoringController != null &&
        collectionAuthoringBinding != null
    val builderVisible = builderOpen && builderAvailable && selectedDestination == PhoneShellDestination.Collections &&
        selectedDetailRoute == null && activePlaybackContract == null && collectionState.inspection == null
    fun builderCurrent() = builderOpen && routes.selectedDestination == PhoneShellDestination.Collections &&
        routes.navigation.collection == null && collectionSaveController?.state?.value?.inspection == null &&
        !approvedAuthoring.adding && approvedAuthorityCurrent()
    val builder = rememberCollectionBuilderPresentation(
        shell?.retainedBuilder, scope, collectionAuthoringBinding, collectionAuthoringController,
        collectionSaveController, imageRepository, imageLoader, builderVisible, state.online,
        viewCurrent = ::builderCurrent,
        onOpenResult = { target ->
            target.toMediaRouteArgs()?.copy(sourceSurface = BrowseSourceSurface.LibraryGrid)?.let { routes.openDetail(it) }
        },
        directoryVisible = builderAvailable && selectedDestination == PhoneShellDestination.Collections &&
            selectedDetailRoute == null && activePlaybackContract == null && collectionState.inspection == null,
        inspectCollection = { id, title -> builderOpen = false; inspectCollection(id, title) },
        shell = shell,
    )

    fun closeCollection() {
        if (routes.navigation.collection != null) routes.navigation.back(BackSource.EXPLICIT)
    }
    fun openHomeRow(rowKey: String) {
        if (!homeActionAllowed()) return
        val controller = collectionSaveController ?: return
        val authority = CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) ?: return
        if (controller.state.value.authority != authority) return
        homePlayRequest = null
        when (val destination = HomeFeatureState.openRow(homeController, state, rowKey)) {
            HomeRowDestination.Collections -> Unit
            is HomeRowDestination.Collection -> inspectCollection(destination.collectionId, destination.title)
            null -> Unit
        }
    }
    val homeActions = HomePresentationActions(
        onSave = if (canSavePoster) { row, item, target, title ->
            if (homeActionAllowed() && HomeFeatureState.isCurrentConnection(homeController, state, scope, row, item, target)) {
                savePoster(target, title)
            }
        } else null,
        onConnections = connections?.takeIf { it.source == null }?.let { links ->
            { row, item, target ->
                if (homeActionAllowed() && links.current()) {
                    links.openHomePoster(homeController, state, row, item, target)
                    if (links.visible) homePlayRequest = null
                }
            }
        },
        onDetails = { row, item -> if (homeActionAllowed()) {
            homePlayRequest = null
            openHomeDetails(row, item)
        } },
        onPlay = if (playbackSession != null && watchRepository != null) ::playHome else null,
        onOpenRow = if (collectionSaveController != null) ::openHomeRow else null,
        onManage = homeController?.let { { approvedAuthoring.openHome(false) } },
    )
    val homeChannelVisit = routes.caller
    val homeChannelRows = rememberPhoneHomeChannelRows(admittedHome() ?: HomeState(), ::admittedHome, channelFeature,
        visible = homeVisible && !approvedAuthoring.choosingHome && !approvedAuthoring.modalVisible &&
            !companionRoot.modalVisible && !companionRoot.nowPlaying,
        refresh = 0L,
        authorityCurrent = { routes.caller == homeChannelVisit && homeActionAllowed() &&
            com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted() != false },
        onOpen = { fence, id ->
            if (homeActionAllowed() && channelFeature?.open(fence, id) == true) {
                homePlayRequest = null; homeChannelReturnId = id; routes.selectDestination(PhoneShellDestination.Channels)
            }
        },
        play = { key, card, actionCurrent, viewCurrent ->
            if (companionRoot.playbackDestination.local) {
                connectedPlayback?.let { root -> PhoneHomeChannelPlayAction("Play", actionCurrent() && companionRoot.playbackDestinationCurrent()) {
                    if (actionCurrent() && companionRoot.playbackDestinationCurrent()) root.playHomeChannel(key, card,
                        { actionCurrent() && companionRoot.playbackDestinationCurrent() },
                        onAdmitted = { fence -> homeChannelPlayerRequest = PhoneHomeChannelPlayerRequest(fence) {
                            viewCurrent() && companionRoot.playbackDestinationCurrent()
                        } },
                        onReview = {
                            homeChannelPlayerRequest = null
                            homePlayRequest = null
                            homeChannelReturnId = card.channelId
                            routes.selectDestination(PhoneShellDestination.Channels)
                        },
                        onRefused = { homeChannelPlayerRequest = null; playbackNoticeVisit = null
                            playbackNotice = "Channel changed. Open it to review playback." })
                } }
            } else {
                val target = when (card.kind) {
                    com.ferrex.android.core.channels.HomeChannelKindV1.Finite -> com.ferrex.android.core.companion.CompanionStartTarget.FiniteChannel(card.channelId)
                    com.ferrex.android.core.channels.HomeChannelKindV1.Personal -> com.ferrex.android.core.companion.CompanionStartTarget.PersonalChannel(card.channelId)
                }
                PhoneHomeChannelPlayAction("Play", actionCurrent() && companionRoot.canStagePlay(target)) {
                    if (actionCurrent() && companionRoot.playbackDestinationCurrent()) companionRoot.stagePlay?.invoke(target, card.title)
                }
            }
        }, onChoose = { approvedAuthoring.openHome(false) }, onImageDemand = { homeChannelImageKeys = it },
        onReloadHome = { coroutineScope.launch { homeController?.load()?.await() } })
    fun saveCurrentDetail(expectedRoute: MediaRouteArgs) {
        if (selectedDetailRoute != expectedRoute) return
        val detail = detailResult ?: return
        val mediaId = CollectionMediaId.saveTarget(detail.route) ?: return
        val title = when (detail) {
            is DetailLoadResult.Movie -> detail.detail.title
            is DetailLoadResult.Series -> detail.detail.series.title
            else -> return
        }
        collectionSaveController?.open(CollectionSaveTarget(mediaId, title, CollectionCaller(detail.route, selectedDestination.name)))
    }
    // The controller's effects reach this screen: a stopped layer finishes the player, and the
    // collection inspection follows the frame on top. Anchors cross only inside the discrete events
    // that carry them, read here from the visible grid (I6).
    SideEffect {
        val navigation = routes.navigation
        navigation.stopPlayback = { routes.stopPlayback() }
        navigation.restored = { frame ->
            collectionSaveController?.let { controller -> followCollectionFrame(controller, navigation, frame, navigation.view.below, routes.selectedDestination.name) }
            playIntent.synchronize()
        }
        navigation.anchorOf = anchor@{
            if (routes.selectedDetailRoute != null) return@anchor detailList.value?.let(::phoneListAnchor)
            val grid = when {
                builderVisible -> null
                navigation.collection != null || routes.selectedDestination == PhoneShellDestination.Collections -> collectionGridState
                routes.selectedDestination == PhoneShellDestination.Libraries -> libraryGridState
                else -> null
            }
            grid?.let(::gridAnchor)
        }
    }
    // Back's one decision site (D14, D15): host modal layers close first, then the shared
    // controller decides (ClosePlayback, PopFrame, ReturnHome) and its effects carry it out.
    fun handleBack(source: BackSource) {
        homePlayRequest = null
        if (collectionState.layer != null) {
            collectionSaveController?.dismiss(); return
        }
        if (builderVisible) {
            builderOpen = false
            return
        }
        routes.navigation.back(source)
    }
    fun handleExplicitBack() = handleBack(BackSource.EXPLICIT)
    // At Home with nothing playing, the system's own Back (and its predictive animation) exits.
    BackHandler(enabled = routes.navigation.view.systemBack != BackAction.EXIT_APP) { handleBack(BackSource.SYSTEM) }
    BackHandler(enabled = companionRoot.nowPlaying && !companionRoot.modalVisible) { companionRoot.back() }

    val server = adminTransport?.let { com.ferrex.android.ui.admin.rememberServerWatch(state, it) }
    if (server != null) com.ferrex.android.ui.admin.ServerGlance(server, state.online)

    com.ferrex.android.ui.watch.PhoneWatchHost(
        controller=watchRepository?.bulkWatch,
        available=bulkWatchAvailable && personalFolder == null,
        context="${scope}:${selectedDetailRoute?.mediaId ?: selectedDestination.name}:${selectedDetailRoute?.selectedSeasonId}:${selectedBrowseLibraryId.takeIf { personalFolder == null }}:${activePlaybackContract?.logicalMediaId}",
        resolve={ target ->
            val authority=requireNotNull(CollectionAuthority.fromVerifiedSession(state.serverUrl,state.user.id,state.sessionKey))
            com.ferrex.android.ui.watch.resolvePhoneWatchDetail(target,
                detailHydrations.values.toList() + listOfNotNull(hydratedDetail,DetailCache.resolve(libraryRepository?.state?.value ?: repositoryState,target)),
                collectionOccurrenceResolver,authority,
                { com.ferrex.android.core.contentaccess.ContentAccessAuthority.permits(scope,it) },
                { com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted()!=false })
        },
        stillCurrent={ com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted()!=false },
    ) {
    val sharing = remember(collectionSaveController, collectionState.authority) {
        collectionState.authority?.let { collectionSaveController?.sharingSession(it) }
    }
    val creditHost = connections?.takeIf { selectedDetailRoute != null }?.let { entry ->
        val saveSuggestion: ((MediaRouteArgs, String) -> Unit)? =
            if (collectionSaveController == null || posterAuthority == null || collectionState.authority != posterAuthority) null
            else save@{ route, title ->
                val now = collectionSaveController.state.value
                if (!entry.current() || entry.visible || now.authority != posterAuthority || now.layer != null) return@save
                val target = CollectionMediaId.saveTarget(route) ?: return@save
                collectionSaveController.open(CollectionSaveTarget(target, title, CollectionCaller(selectedDetailRoute, selectedDestination.name)))
            }
        DetailCreditHost(entry, { routes.openDetail(it, connectionCaller) }, saveSuggestion)
    }
    androidx.compose.runtime.CompositionLocalProvider(
        com.ferrex.android.ui.sharing.LocalSharingSession provides sharing,
        LocalDetailCreditHost provides creditHost,
        com.ferrex.android.ui.components.LocalImageDelivery provides visibleImageState.delivery,
    ) {
    com.ferrex.android.ui.artwork.ArtworkHost(artworkController, imageResolutions, imageLoader, artworkDemand) {
    Surface(
        modifier = Modifier
            .fillMaxSize()
            .testTag(FerrexQaTags.Phone.Shell),
        color = MaterialTheme.colorScheme.background,
    ) {
        // One persistent remote player for every surface; the phone's own player hides it.
        com.ferrex.android.ui.companion.PhoneRemotePlayerHost(companionRoot.strip.takeIf { !playerVisible },
            companionRoot.nowPlaying && !playerVisible,
            { companionRoot.content(androidx.compose.foundation.layout.PaddingValues()) }) {
        // The player and the pages of titles have pictures of their own.
        SelectedBackgroundHost(enabled = !playerVisible && selectedDetailRoute == null) {
        if (
            playerVisible && playbackSession != null &&
            playbackTicketTransport != null &&
            playbackStreamUrlFactory != null &&
            streamingHttpClient != null
        ) {
            PlayerScreen(
                session = playbackSession,
                placeReturn = placeReturn,
                onBack = { handleExplicitBack() },
                onChangeServer = {
                    routes.stopPlayback()
                    onChangeServer()
                },
                onSignOut = {
                    routes.stopPlayback()
                    onSignOut()
                },
                onOpenDiagnostics = onOpenDiagnostics,
                localDevices = companionRoot.localDevices,
            )
        } else if (detailResult != null && selectedDetailRoute != null) {
            // Saveable detail state is per visit: keyed by the frame, which survives a restore.
            callerStateHolder.SaveableStateProvider(routePersistenceScope + ":detail:frame:" + routes.navigation.view.top.id) {
            // Resolving the caller decodes its cached bundle; its title only changes with these inputs.
            // The content-access check below stays live on every composition and still runs first,
            // so a caller that is not permitted is never resolved.
            val callerRoute = routes.selectedDetailCaller
            val callerHydration = callerRoute?.let { detailHydrations[it] }
            val callerTitle = remember(callerRoute, repositoryState, hydratedDetail, callerHydration) {
                lazy(LazyThreadSafetyMode.NONE) {
                    callerRoute?.let { parent ->
                        (callerHydration ?: retainedDetail(parent) ?: DetailCache.resolve(repositoryState, parent)).displayTitle
                    }
                }
            }
            val displayedNotice = playbackNotice
            val displayedNoticeVisit = playbackNoticeVisit
            val recoveryCaller = routes.caller
            val displayedOperation = connectedPlayback?.remote?.intents?.view?.value?.id
            val openPlaybackRecovery = companionRoot.openNowPlaying?.takeIf {
                displayedNotice != null && displayedNoticeVisit != null && companionRoot.playbackDestinationCurrent()
            }?.let { open ->
                {
                    if (routes.isCurrent(recoveryCaller) && playbackNoticeVisit === displayedNoticeVisit && playbackNotice == displayedNotice && companionRoot.playbackDestinationCurrent() &&
                        connectedPlayback?.remote?.intents?.view?.value?.id == displayedOperation) open()
                }
            }
            PhoneDetailScreen(
                listState = rememberRetainedPhoneList(shell, "detail:frame:" + routes.navigation.view.top.id, returningAnchor)
                    .also { detailList.value = it },
                detailResult = detailResult,
                watchState = watchState,
                imageResolutions = imageResolutions,
                imageLoaderAvailable = imageLoader != null,
                imageLoader = imageLoader,
                scope = scope,
                preparedPlaybackContract = null,
                onPlayOn = companionRoot.stageRoute,
                connectionStatus = detailConnectionUi,
                actionNotice = playbackNotice,
                onOpenNowPlaying = openPlaybackRecovery,
                onBack = { handleExplicitBack() },
                onRetryConnection = { shell?.retryAdmission(); onRetryConnection() },
                onRetryCacheSync = { retryDetailCacheSync(selectedDetailRoute) },
                onClearSelectedCache = { selectedDetailRoute?.libraryId?.let { libraryRepository?.clearSelectedCache(scope, it) } },
                onClearAllCache = { libraryRepository?.clearAllCache(scope) },
                onChangeServer = onChangeServer,
                onResetConnection = onResetConnection,
                onRetryWatch = { if (routes.isCurrent(watchDetailVisit)) {
                    retryDetailWatch(detailResult)
                    com.ferrex.android.ui.detail.phoneManualWatchTarget(detailResult)?.let { globalWatchPort?.refresh(listOf(it)) }
                } },
                onRetryEpisodes = { retryDetailCacheSync(selectedDetailRoute) },
                onClearProgress = { mediaId -> runNetworkAction { watchRepository?.clearProgress(mediaId) } },
                // Legacy named parameters remain compatibility-only; manual actions consume this immutable typed subject.
                onMarkMovieWatched = { _, _ -> }, onMarkEpisodeWatched = { _, _ -> }, onMarkSeriesWatched = { _, _ -> },
                manualWatch = typedDetailWatch,
                onManualWatch = { original -> coroutineScope.launch {
                    if (routes.isCurrent(watchDetailVisit) && com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) && shell?.isAdmitted() != false) {
                        val outcome = original().await()
                        if (routes.isCurrent(watchDetailVisit)) {
                            playbackNoticeVisit = null
                            playbackNotice = when (outcome) {
                                is com.ferrex.android.core.watch.ManualWatchOutcome.Committed -> null
                                is com.ferrex.android.core.watch.ManualWatchOutcome.Rejected -> outcome.message
                                is com.ferrex.android.core.watch.ManualWatchOutcome.RecoveryRequired -> outcome.message
                                is com.ferrex.android.core.watch.ManualWatchOutcome.Unavailable -> outcome.message
                            }
                        }
                    }
                } },
                onPlaybackContract = { launchPlayback(it) },
                onCatchUp = if (soloStory()) ({ launchPlayback(it, catchUp = true) }) else null,
                placeHost = if (soloStory() && indexAuthority.snapshot?.storyTools == true && detailConnectionUi.networkActionsEnabled) {
                    com.ferrex.android.ui.detail.StoryPlaceHost(
                        identity = Triple(scope, state.sessionKey, watchDetailVisit),
                        progress = playbackResumeProgressProvider,
                        connection = { playbackSession?.host?.storyConnection?.invoke(it) },
                        current = {
                            routes.isCurrent(watchDetailVisit) && shell?.isAdmitted() != false && routes.activePlaybackContract == null &&
                                connections?.visible != true && soloStory() &&
                                com.ferrex.android.core.contentaccess.ContentAccessAuthority.snapshot(scope)?.storyTools == true
                        },
                        play = { route, prior -> launchPlayback(route, recovered = true, prior = prior) },
                    )
                } else null,
                onOpenDiagnostics = onOpenDiagnostics,
                libraryFreshness = repositoryState?.takeIf { it.selectedLibraryId == selectedDetailRoute?.libraryId }?.freshness,
                onOpenDetail = { routes.openDetail(it) },
                onConnections = connections?.takeIf { it.source != null }?.let { it::open },
                callerLabel = connections?.callerLabel(routes.navigation.view.below?.id) ?: callerRoute?.takeIf { parent ->
                    parent.libraryId?.let { com.ferrex.android.core.contentaccess.ContentAccessAuthority.permits(scope, it) } == true
                }?.let { callerTitle.value } ?: collectionState.inspection?.title ?: if (selectedDestination == PhoneShellDestination.Libraries) "Browse" else selectedDestination.label,
                seriesFollow = loadedSeriesFollow,
                watchLoading = detailWatchLoading,
                playsFrom = playsFrom,
                onSave = if (collectionSaveController != null && (detailResult is DetailLoadResult.Movie || detailResult is DetailLoadResult.Series)) ({ saveCurrentDetail(detailResult.route) }) else null,
            )
            }
        } else {
            callerStateHolder.SaveableStateProvider(routePersistenceScope + ":" + selectedDestination.name) {
            var personalLayout by remember(personal) { mutableStateOf<PhoneLibraryViewMode?>(null) }
            val browseLayout = personalLayout?.takeIf { personalFolder != null } ?: PhoneLibraryViewMode.valueOf(browseMode.name)
            val browsePanels = remember(activeLibraryId, browseModeVisit, personalFolder) { PhoneBrowsePanels() }
            val phoneBrowseQuery = com.ferrex.android.ui.library.PhoneBrowseQueryPresentation(browseQuery.state, browseQuery.admittedOrder) {
                if (personal?.browser?.state?.value?.selected == null && activeLibraryInfo != null && routes.selectedDestination == PhoneShellDestination.Libraries &&
                    collectionSaveController?.state?.value?.inspection == null &&
                    routes.selectedDetailRoute == null && routes.activePlaybackContract == null) {
                    browseEditorVisit = java.util.UUID.randomUUID().toString()
                    browseEditorOpen = true
                }
            }
            val browseHeader = if (browseVisible) PhoneBrowseHeaderPresentation(
                libraryName = personalFolder?.name ?: activeLibraryInfo?.name,
                countLabel = when {
                    awaitingLibrary -> ""
                    personalFolder != null -> LibraryTypeChoice.forFolder(personalFolder).label
                    else -> phoneBrowseQuery.countLabel
                },
                indexed = personalFolder == null && !awaitingLibrary,
                hasStatus = !awaitingLibrary && personal?.screen?.visit?.route !is com.ferrex.presentation.core.CatalogRoute.Detail,
                queryDescription = phoneBrowseQuery.queryDescription,
                layout = browseLayout,
                activeFilterCount = phoneBrowseQuery.activeFilterCount,
                onOpenLibraryChooser = { libraryChooserRequested = true },
                onOpenSortFilter = phoneBrowseQuery.onOpenEditor,
                onLayout = { next ->
                    if (personalFolder != null) personalLayout = next
                    else if (routes.selectedDestination == PhoneShellDestination.Libraries &&
                        collectionSaveController?.state?.value?.inspection == null &&
                        routes.selectedDetailRoute == null && routes.activePlaybackContract == null &&
                        (shell == null || shell.selectLayout(layoutBinding, layoutGeneration, LayoutView.Browse, browseModeVisit, LayoutChoice.valueOf(next.name)))) {
                        if (shell == null) routes.selectBrowseLayout(next.name)
                        fallbackBrowseMode = next.name
                    }
                },
                panels = browsePanels,
            ) else null
            AuthenticatedPhoneShell(
                selectedDestination = selectedDestination,
                onDestinationSelected = ::selectRoot,
                inspectionTitle = collectionState.inspection?.title,
                onInspectionBack = ::closeCollection,
                onConnections = connections?.takeIf { it.source != null }?.let { it::open },
                browseHeader = browseHeader,
                connection = homeConnectionUi,
                modalVisible = connections?.visible == true || approvedAuthoring.modalVisible || libraryChooserRequested || collectionState.layer != null ||
                    collectionActionId != null || companionRoot.modalVisible ||
                    (browseVisible && (browseEditorOpen || browsePanels.open != null)),
                onOpenNowPlaying = companionRoot.openNowPlaying,
                onOpenWatchParty = connectedPlayback?.remote?.party?.let { it::open },
                serverCalls = server?.calls ?: 0,
                onRefreshCollections = { collectionSaveController?.loadDirectory() },
                onManageHome = homeController?.let { { approvedAuthoring.openHome(false) } },
                onSaveBrowse = browseQuery.admittedOrder?.takeIf { personalFolder == null && !awaitingLibrary }?.let { { approvedAuthoring.createBrowse() } },
                onOpenDiagnostics = onOpenDiagnostics,
            ) { contentPadding ->
                if (collectionState.inspection != null && collectionSaveController != null) {
                    when {
                        collectionLibrary.view != null -> com.ferrex.android.ui.collections.PhoneCollectionQueryLibrary(
                            collectionLibrary, contentPadding, homeConnectionUi, movieLibraries, seriesLibraries, imageResolutions, imageLoader, scope,
                            collectionQueryGrid, repositoryState?.takeIf { it.selectedLibraryId == collectionLibrary.library?.id }?.freshness ?: LibraryFreshness.Empty,
                            collectionMode, { next -> if (next != collectionMode) changeCollectionQueryLayout(next) }, ::cardPresentation,
                            onDetails = { openBrowseCard(it, false, true) }, onPlay = { openBrowseCard(it, true, true) },
                            onRefresh = { coroutineScope.launch {
                                if (!collectionViewCurrent()) return@launch
                                val library = collectionLibrary.library
                                if (library?.kind == LibraryKind.Movies) libraryRepository?.syncMovieLibrary(scope, library, browseLibraries)
                                if (collectionViewCurrent()) collectionLibrary.query.controls?.refreshApplied()
                            } },
                            onClearSelected = { collectionLibrary.library?.id?.let { libraryRepository?.clearSelectedCache(scope, it) } },
                            onChangeServer = onChangeServer, onResetConnection = onResetConnection, onOpenDiagnostics = onOpenDiagnostics)
                        collectionMemberEditingApproved && collectionLibrary.membersEditing && collectionAuthoringController != null -> com.ferrex.android.ui.collections.PhoneCollectionMemberEditLibrary(
                            collectionLibrary, collectionAuthoringController, collectionEditGrid, collectionMode, { next -> if (next != collectionMode) changeCollectionLayout(next) },
                            onAdd = { approvedAuthoring.startAdd() }, onRename = approvedAuthoring.renameMembers,
                            stagedFor = { approvedAuthoring.stagedTitles[it] },
                            cardFor = { item -> collectionEditDisplay.memberFor(item)?.let(::collectionCard) },
                            presentationFor = ::cardPresentation,
                            onDetails = { item -> com.ferrex.android.core.collections.collectionEditDisplayIndex(collectionAuthoringController.state.value, collectionSaveController.state.value).memberFor(item)?.let { resolveCollectionMember(it, false) } },
                            onPlay = { item -> com.ferrex.android.core.collections.collectionEditDisplayIndex(collectionAuthoringController.state.value, collectionSaveController.state.value).memberFor(item)?.let { resolveCollectionMember(it, true) } },
                            canActivate = { item -> collectionEditDisplay.memberFor(item) != null },
                            actionsCurrent = { collectionViewCurrent() && collectionAuthoringController.state.value.let { it.pending == null && !it.busy && !it.draftNeedsReload && !it.storageBlocked } },
                            imageResolutions = imageResolutions, imageLoader = imageLoader, scope = scope, modifier = Modifier.padding(contentPadding))
                        collectionViewBase != null && collectionViewQueryOwner != null -> com.ferrex.android.ui.collections.PhoneCollectionViewLibrary(
                            collectionOnlyView.copy(onSavedOrder = {
                                if (collectionOnlyViewCurrent() && collectionViewEditorVisit == null) {
                                    collectionOnlyView.onSavedOrder()
                                    val controls = collectionViewControls
                                    val binding = collectionAuthoringBinding
                                    val display = collectionViewDisplay
                                    if (controls != null && binding != null && display != null) {
                                        val old = controls.state.value
                                        controls.bindCollection(binding.index, display, old.selection.copy(draft = old.applied, inputs = null), queryApplied = false)
                                        old.capabilities?.let { controls.adoptCollectionCapabilities(binding.index, display, controls.state.value.generation, it) }
                                    }
                                }
                            }), collectionViewRows, contentPadding, collectionViewGrid, collectionMode, { next -> if (next != collectionMode) changeCollectionViewLayout(next) },
                            imageResolutions, imageLoader, scope, ::openCollectionViewEditor,
                            onDetails = { item -> currentCollectionViewMember(item)?.let { member -> resolveCollectionMember(member, false) { currentCollectionViewMember(item) == member } } },
                            onPlay = { item -> currentCollectionViewMember(item)?.let { member -> resolveCollectionMember(member, true) { currentCollectionViewMember(item) == member } } },
                            contextContent = { com.ferrex.android.ui.collections.PhoneCollectionLibraryContext(collectionLibrary) })
                        else -> {
                    PhoneCollectionsScreen(collectionState, collectionSaveController, imageResolutions, imageLoader,
                        scope.canonicalServerUrl, collectionGridState, ::inspectCollection,
                        cardForMember = ::collectionCard, onMemberIdentity = { resolveCollectionMember(it, false) }, onPlayMember = { resolveCollectionMember(it, true) },
                        modifier = Modifier.padding(contentPadding), layout = collectionMode,
                        onLayout = { next -> if (next != collectionMode) changeCollectionLayout(next) },
                        metadataLoading = collectionCardState.loading, metadataError = collectionCardState.error,
                        presentationFor = ::cardPresentation, playable = { it.mediaId.kind in setOf("movie", "series", "season", "episode") }, imageScope = scope,
                        contextContent = { com.ferrex.android.ui.collections.PhoneCollectionLibraryContext(collectionLibrary) })
                        }
                    }
                } else when (selectedDestination) {
                    PhoneShellDestination.Channels -> {
                        if (channelFeature != null && channelPlayLocal != null && channelNextLocal != null) {
                            com.ferrex.android.ui.channels.PhoneChannelsScreen(channelFeature, repositoryState, imageResolutions, imageLoader,
                                broadcast = connectedPlayback?.broadcast,
                                playRecording = play@{ media, fromStart, valid ->
                                    val authority = collectionRetentionAuthority ?: return@play false
                                    val entered = companionPlayEntry.takeIf { it.current(routes) } ?: return@play false
                                    fun current() = valid() && entered.current(routes) && connections?.visible != true &&
                                        routes.selectedDestination == PhoneShellDestination.Channels && shell?.isAdmitted() != false &&
                                        com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope)
                                    val detail = com.ferrex.android.core.browse.resolveCatalogViewing(
                                        collectionOccurrenceResolver, authority, media.reference, media.library, media.file, ::current
                                    ) ?: return@play false
                                    refreshVisibleWatchState(detail, ::current)
                                    if (!current()) return@play false
                                    playResolved(detail, entered, fromStart = fromStart)
                                    true
                                },
                                onPlay = { capture -> if (channelCallerCurrent(capture)) {
                                    channelPlayerRequest = capture
                                    if (!channelPlayLocal(capture)) channelPlayerRequest = null
                                } },
                                onNextTurn = { capture -> if (channelCallerCurrent(capture)) channelNextLocal(capture) },
                                onPlayOption = connectedPlayback?.let { playback -> { capture, choice ->
                                    if (channelCallerCurrent(capture)) {
                                        channelPlayerRequest = capture
                                        if (!playback.playChannelChoice(capture, choice)) channelPlayerRequest = null
                                    }
                                } },
                                onUpdated = { choice ->
                                    if (!channelCallerCurrent(choice.fence)) false else {
                                        channelPlayerRequest = choice.fence
                                        val launched = connectedPlayback?.playUpdatedLineup(choice) == true
                                        if (!launched) channelPlayerRequest = null
                                        launched
                                    }
                                },
                                onImageDemand = { capture, keys ->
                                    if (channelFeature.currentFence()?.binding == capture && capture.route.grantKey == scope.authorizationKey && capture.route.epoch == scope.authorizationEpoch)
                                        channelImageKeys = keys
                                }, onLibraryRequested = { id ->
                                    val info = browseLibraries.find { it.id == id }
                                    if (info != null && id in channelFeature.currentFence()?.binding?.route?.permittedLibraries.orEmpty()) coroutineScope.launch {
                                        if (info.kind == LibraryKind.Movies) libraryRepository?.syncMovieLibrary(scope, info, browseLibraries)
                                        else if (info.kind == LibraryKind.Series) libraryRepository?.syncSeriesLibrary(scope, info, browseLibraries)
                                    }
                                }, modifier = Modifier.padding(contentPadding),
                                displayedRemotePlay = { shownFence, shownBoard ->
                                    companionRoot.displayedChannelPlay(shownFence, shownBoard) { channelCallerCurrent(shownFence) }
                                }, onRetryRecovery = { shownFence, pending, originalSource, visitCurrent ->
                                    connectedPlayback?.retryChannelRecovery(shownFence, pending, originalSource) {
                                        channelCallerCurrent(shownFence) && visitCurrent()
                                    } == true
                                }, onDetails = ::inspectChannelItem, onBackFromBoard = { shown ->
                                    if (homeChannelReturnId == shown.scene.channelId && channelCallerCurrent(shown)) {
                                        homeChannelReturnId = null; routes.selectDestination(PhoneShellDestination.Home); true
                                    } else false
                                })
                        } else Text("Channels unavailable.", modifier = Modifier.padding(contentPadding).padding(20.dp))
                    }
                    PhoneShellDestination.Home -> HomeDestinationContent(
                        suggestions = suggestions,
                        listState = homeListState,
                        contentPadding = contentPadding,
                        state = state,
                        connectionStatus = homeConnectionUi,
                        playbackNotice = playbackNotice,
                        freshness = repositoryState?.freshness ?: LibraryFreshness.Empty,
                        homeFeature = homeFeature,
                        imageResolutions = imageResolutions,
                        imageLoaderAvailable = imageLoader != null,
                        imageLoader = imageLoader,
                        scope = scope,
                        onRetryContinue = { coroutineScope.launch { homeController?.load()?.await() } },
                        onSelectHome = homeActions.onDetails,
                        actions = homeActions,
                        channelRows = homeChannelRows,
                        onOpenLibraries = { routes.selectDestination(PhoneShellDestination.Libraries) },
                        onOpenSearch = { routes.selectDestination(PhoneShellDestination.Search) },
                        onOpenAccountServer = { routes.selectDestination(PhoneShellDestination.AccountServer) },
                        onRetryConnection = { shell?.retryAdmission(); onRetryConnection() },
                        onOpenDiagnostics = onOpenDiagnostics,
                    )
                    PhoneShellDestination.Libraries -> LibraryDestinationContent(
                        personal = personal,
                        downloads = { DownloadsButton(state, catalogs?.browser?.network) },
                        contentPadding = contentPadding,
                        connectionStatus = homeConnectionUi,
                        selectedTab = selectedTab,
                        movieLibraries = movieLibraries,
                        seriesLibraries = seriesLibraries,
                        movieLibraryInfos = movieLibraryInfos,
                        seriesLibraryInfos = seriesLibraryInfos,
                        selectedMovieLibraryId = selectedMovieLibraryId,
                        selectedSeriesLibraryId = selectedSeriesLibraryId,
                        onSelectedMovieLibrary = { routes.selectMovieLibrary(it) },
                        onSelectedSeriesLibrary = { routes.selectSeriesLibrary(it) },
                        selectedMovieInfo = selectedMovieInfo,
                        selectedSeriesInfo = selectedSeriesInfo,
                        indexedMovieCards = indexedMovieCards,
                        selectedSeriesCards = selectedSeriesCards,
                        browseQuery = phoneBrowseQuery,
                        imageResolutions = imageResolutions,
                        imageLoaderAvailable = imageLoader != null,
                        imageLoader = imageLoader,
                        scope = scope,
                        gridState = libraryGridState,
                        freshness = when (selectedTab) {
                            HomeLibraryTab.Movies -> selectedMovieFreshness
                            HomeLibraryTab.Series -> selectedSeriesFreshness
                        },
                        selectedLibraryId = selectedBrowseLibraryId,
                        onSelect = { openBrowseCard(it, false) },
                        onConnections = connections?.takeIf { it.source == null }?.let { links ->
                            { card -> openBrowseCard(card, false) { links.openPoster(card.route, card.imageKey, card.backdropKey) } }
                        },
                        onSave = if (canSavePoster) { card ->
                            openBrowseCard(card, false) { savePoster(card.route, card.title) }
                        } else null,
                        onSyncSelected = {
                            if (selectedTab == HomeLibraryTab.Movies) syncSelectedLibrary()
                            else coroutineScope.launch { if (browseViewCurrent()) browseQuery.controls?.refreshApplied() }
                        },
                        onRepairSeriesCache = { syncSelectedLibrary() },
                        seriesMetadataLoading = browseSummaryState.loading, seriesMetadataError = browseSummaryState.error,
                        onRetryQuery = { coroutineScope.launch { if (browseViewCurrent()) browseQuery.controls?.refreshApplied() } },
                        onClearSelected = { clearSelectedLibraryCache() },
                        onChangeServer = onChangeServer,
                        onResetConnection = onResetConnection,
                        onOpenDiagnostics = onOpenDiagnostics,
                        layout = browseLayout,
                        shellPanels = browseHeader?.panels,
                        libraryChooserRequested = libraryChooserRequested, onLibraryChooserDismiss = { libraryChooserRequested = false },
                        presentationFor = { cachedBrowse.presentation(it, browseSummaryState.cards) },
                        onPlay = { openBrowseCard(it, true) },
                    )
                    PhoneShellDestination.Search -> SearchDestinationContent(
                        suggestions = suggestions,
                        contentPadding = contentPadding,
                        presentation = searchPresentation,
                        connectionStatus = homeConnectionUi,
                        onRetryConnection = { shell?.retryAdmission(); onRetryConnection() },
                        selectedLibraryId = selectedBrowseLibraryId,
                        onClearSelected = { clearSelectedLibraryCache() },
                        onClearAll = { libraryRepository?.clearAllCache(scope) },
                        onChangeServer = onChangeServer,
                        onResetConnection = onResetConnection,
                        onOpenAccountServer = { routes.selectDestination(PhoneShellDestination.AccountServer) },
                        onOpenDiagnostics = onOpenDiagnostics,
                    )
                    PhoneShellDestination.Collections -> if (builderVisible) {
                        PhoneCollectionBuilderScreen(contentPadding, builder, state.online) { builderOpen = false }
                    } else if (collectionSaveController != null) {
                        LaunchedEffect(collectionSaveController, state.sessionKey) { collectionSaveController.loadDirectory() }
                        PhoneCollectionsScreen(collectionState, collectionSaveController, imageResolutions, imageLoader,
                            scope.canonicalServerUrl, collectionGridState, ::inspectCollection,
                            cardForMember = ::collectionCard, onMemberIdentity = { resolveCollectionMember(it, false) }, onPlayMember = { resolveCollectionMember(it, true) },
                            modifier = Modifier.padding(contentPadding), layout = collectionMode,
                            onLayout = { next -> if (next != collectionMode) changeCollectionLayout(next) },
                            metadataLoading = collectionCardState.loading, metadataError = collectionCardState.error,
                        presentationFor = ::cardPresentation, playable = { it.mediaId.kind in setOf("movie", "series", "season", "episode") }, imageScope = scope,
                        contextContent = { com.ferrex.android.ui.collections.PhoneCollectionLibraryContext(collectionLibrary)
                            PhoneHomeRecoveryContext(approvedAuthoring.homeRecovery) },
                        builderEntry = if (builderAvailable) ({
                            PhoneBuilderEntry(builder) {
                                if (approvedAuthorityCurrent() && routes.selectedDestination == PhoneShellDestination.Collections &&
                                    routes.navigation.collection == null) {
                                    builderOpen = true
                                }
                            }
                        }) else null,
                        destinationContent = { selected ->
                            val destination = com.ferrex.android.ui.collections.phoneCollectionDestinationBinding(collectionState, selected,
                                { collectionSaveController.state.value }, ::admittedHome,
                                { approvedAuthorityCurrent() && routes.selectedDestination == PhoneShellDestination.Collections && collectionSaveController.state.value.inspection == null },
                                ::approvedAuthorityCurrent, { false },
                                attach = { intent -> coroutineScope.launch { homeController?.attach(intent.source.id, requireNotNull(intent.rows),
                                    com.ferrex.android.core.home.HomeSourceExpectation(intent.expectedLayoutRevision, intent.expectedCatalogRevision))?.await() } },
                                detach = { intent -> coroutineScope.launch { homeController?.detach(intent.source.id,
                                    com.ferrex.android.core.home.HomeSourceExpectation(intent.expectedLayoutRevision, intent.expectedCatalogRevision))?.await() } },
                                useInChannel = {})
                            androidx.compose.foundation.layout.Row {
                                if (destination.attachedToHome) TextButton(enabled = destination.canDetach, onClick = destination.onDetach) { Text("Remove from Home") }
                                else TextButton(enabled = destination.canAttach, onClick = { destination.source?.let { source ->
                                    admittedHome()?.home?.let { home -> destination.onAttach(com.ferrex.android.core.home.HomePreference(
                                        com.ferrex.android.core.home.HomeCommand.collectionKey(source.id), hidden = false, pinned = false, position = home.rows.size)) }
                                } }) { Text("Add to Home") }
                            }
                        })
                    } else { Text("Collections unavailable", modifier = Modifier.padding(contentPadding)) }
                    PhoneShellDestination.AccountServer -> Column(Modifier.fillMaxSize().padding(contentPadding).consumeWindowInsets(contentPadding)) {
                        Box(Modifier.weight(1f)) { AccountServerDestinationContent(
                        adminTransport = adminTransport,
                        libraryBinding = indexBinding,
                        libraryTransport = libraryIndexTransport,
                        refreshAccess = { com.ferrex.android.core.contentaccess.ContentAccessAuthority.stale(scope) },
                        onOpenTvAuthorization = onOpenTvAuthorization,
                        contentPadding = PaddingValues(0.dp),
                        state = state,
                        connectionStatus = homeConnectionUi,
                        freshness = when (selectedTab) {
                            HomeLibraryTab.Movies -> selectedMovieFreshness
                            HomeLibraryTab.Series -> selectedSeriesFreshness
                        },
                        selectedLibraryId = selectedBrowseLibraryId,
                        onRetryConnection = { shell?.retryAdmission(); onRetryConnection() },
                        onRetryLibrary = { retryLibrary() },
                        onClearSelected = { clearSelectedLibraryCache() },
                        onSignOut = onSignOut,
                        onChangeServer = onChangeServer,
                        onResetConnection = onResetConnection,
                        onOpenDiagnostics = onOpenDiagnostics,
                    )
                        }
                    }
                }
            }
            }
        }
        if (!pictureOnly) companionRoot.sheets()
        if (collectionActionId != null) {
            val dismissAction = { collectionActionId = null; collectionActionBusy = false; collectionActionError = null; collectionActionRetry = null }
            AlertDialog(onDismissRequest = dismissAction, title = { Text(if (collectionActionBusy) "Opening media" else "Couldn't open media") },
                text = { if (collectionActionBusy) CircularProgressIndicator() else Text(collectionActionError.orEmpty()) },
                confirmButton = { if (!collectionActionBusy) TextButton(onClick = { collectionActionRetry?.invoke() }) { Text("Retry") } },
                dismissButton = { TextButton(onClick = dismissAction) { Text(if (collectionActionBusy) "Cancel" else "Close") } })
        }
        com.ferrex.android.ui.collections.PhoneApprovedAuthoringDialogs(approvedAuthoring, searchPresentation,
            onOpenCollections = { approvedAuthoring.leaveHome(); routes.selectDestination(PhoneShellDestination.Collections) },
            recoveryContent = { if (collectionLibrary.authoring.pending != null || collectionLibrary.authoring.draftNeedsReload || collectionLibrary.authoring.storageBlocked)
                com.ferrex.android.ui.collections.PhoneCollectionLibraryContext(collectionLibrary) },
            channels = homeChannelSelection.management, channelSelection = homeChannelSelection.selection,
            homeMessage = homeChannelSelection.message)
        if (personal != null) PersonalPlayback(personal, connectedPlayback?.remote)
        MusicPlaybackBar()
        SavedPlayback(state, catalogs?.browser?.network)
        if (browseEditorOpen && browseVisible && personalFolder == null) {
            PhoneBrowseEditorDialog(onDismissRequest = ::cancelBrowseEditor) {
                com.ferrex.android.ui.theme.ModernBrowseTypography {
                    SelectedBackgroundHost(enabled = true) {
                        com.ferrex.android.ui.library.PhoneBrowseQueryEditor(browseQuery.state, browseCallbacks)
                    }
                }
            }
        }
        if (collectionLibrary.editorOpen && collectionViewCurrent()) {
            PhoneBrowseEditorDialog(onDismissRequest = collectionLibrary.editorCallbacks.onCancel) {
                com.ferrex.android.ui.theme.ModernBrowseTypography {
                    SelectedBackgroundHost(enabled = true) {
                        com.ferrex.android.ui.library.PhoneBrowseQueryEditor(collectionLibrary.query.state, collectionLibrary.editorCallbacks)
                    }
                }
            }
        }
        if (collectionViewEditorVisit != null && collectionOnlyViewCurrent()) {
            PhoneBrowseEditorDialog(onDismissRequest = ::cancelCollectionViewEditor) {
                com.ferrex.android.ui.theme.ModernBrowseTypography {
                    SelectedBackgroundHost(enabled = true) {
                        com.ferrex.android.ui.library.PhoneBrowseQueryEditor(collectionViewControlsState.copy(
                            loading = collectionOnlyView.state.loading,
                            error = collectionViewEditorError ?: collectionOnlyView.state.error), collectionViewEditorCallbacks)
                    }
                }
            }
        }
        if (collectionSaveController != null) {
            CollectionSaveDialog(collectionState, collectionSaveController) { request ->
                inspectCollection(request.collectionId, request.title)
            }
            com.ferrex.android.ui.collections.CollectionSaveNoticeHost(collectionSaveController, enabled = activePlaybackContract == null)
        }
        }
        }
    }
}
}

}
}

internal sealed interface MovieIndexUiState {
    data object Idle : MovieIndexUiState
    data object Loading : MovieIndexUiState
    data class Applied(val order: com.ferrex.android.core.browse.ResolvedLibraryMovieOrder) : MovieIndexUiState {
        val filterMode get() = order.filter
        val sortMode get() = order.sort
    }
    data class Unsupported(val message: String) : MovieIndexUiState
    data class Error(val message: String) : MovieIndexUiState
    data class Unavailable(val message: String) : MovieIndexUiState
}

internal sealed interface SeriesIndexUiState {
    data object Idle : SeriesIndexUiState
    data object Loading : SeriesIndexUiState
    data class Applied(val order: com.ferrex.android.core.browse.ResolvedLibrarySeriesIndex) : SeriesIndexUiState
    data class Unavailable(val message: String) : SeriesIndexUiState
}

private const val GRID_IMAGE_PREFETCH_LIMIT = 80
private const val GRID_IMAGE_OVERSCAN_ITEMS = 24


private fun SearchDetailTarget.toMediaRouteArgs(): MediaRouteArgs? {
    val browseType = when (mediaType) {
        SearchMediaType.Movie -> BrowseMediaType.Movie
        SearchMediaType.Series -> BrowseMediaType.Series
        SearchMediaType.Episode -> BrowseMediaType.Episode
        SearchMediaType.Season -> BrowseMediaType.Season
    }
    return MediaRouteArgs(
        mediaType = browseType,
        mediaId = mediaId,
        libraryId = libraryId,
        sourceSurface = BrowseSourceSurface.Search,
        selectedSeasonId = selectedSeasonId,
    )
}


/**
 * Debug QA navigation journal (scripts/collection-save-qa.py and phone-detail-qa.py parse it
 * positionally by '|').
 *
 * Observe scroll in composition; reading it only inside SideEffect misses physical scroll updates.
 * Reading it in this leaf keeps scrolled frames from recomposing the PhoneHomeScreen root on its
 * behalf. It is never skipped: like the former root SideEffect, it reports again on every root
 * recomposition.
 */
@Composable
@androidx.compose.runtime.NonSkippableComposable
private fun PhoneCollectionNavigationObservation(
    destination: String,
    detailKey: String,
    queryIdentity: String,
    libraryGridState: LazyGridState,
    collectionGridState: LazyGridState,
    tab: String,
    selectedMovieLibraryId: String?,
    selectedSeriesLibraryId: String?,
    onObserved: (String) -> Unit,
) {
    val collectionNavigationObservation = "${destination}|${detailKey}|${queryIdentity}|${libraryGridState.firstVisibleItemIndex},${libraryGridState.firstVisibleItemScrollOffset}|${collectionGridState.firstVisibleItemIndex},${collectionGridState.firstVisibleItemScrollOffset}|${tab}|${selectedMovieLibraryId}|${selectedSeriesLibraryId}"
    SideEffect { onObserved(collectionNavigationObservation) }
}

/** View objects stay in composition; the retained owner stores only bounded position primitives. */
@Composable
private fun rememberRetainedPhoneGrid(shell: PhoneShellViewModel?, key: String, itemIds: List<String>, initial: PhoneViewport? = null,
    resultGeneration: Long? = null, returning: com.ferrex.presentation.core.ViewportAnchor? = null): LazyGridState {
    // A returning frame restores where Rust says it was left (by item, then index and offset), once:
    // a later re-derivation (a refreshed result, a new admission) restores the live recorded viewport.
    val returned = remember(shell, key, returning) { booleanArrayOf(returning == null) }
    val saved = remember(shell, key, shell?.admissionGeneration, resultGeneration, returning) {
        returning?.takeUnless { returned[0] }?.phone(key)?.also { returned[0] = true } ?: shell?.viewport(key) ?: initial }
    val grid = remember(shell, key, shell?.admissionGeneration) { LazyGridState(saved?.index ?: 0, saved?.offset ?: 0) }
    var restored by remember(shell, key, shell?.admissionGeneration, resultGeneration, returning) { mutableStateOf(saved == null) }
    LaunchedEffect(grid, itemIds) {
        if (!restored && itemIds.isNotEmpty() && (saved?.itemId == null || saved.itemId in itemIds || itemIds.any { !it.startsWith("browse-section:") })) {
            val stableIndex = saved?.itemId?.let(itemIds::indexOf)?.takeIf { it >= 0 }
            grid.scrollToItem(stableIndex ?: (saved?.index ?: 0).coerceAtMost(itemIds.lastIndex), saved?.offset ?: 0)
            restored = true
        }
    }
    LaunchedEffect(shell, grid, key, itemIds, restored) {
        if (shell == null || !restored || itemIds.isEmpty()) return@LaunchedEffect
        snapshotFlow {
            if (grid.layoutInfo.visibleItemsInfo.isEmpty()) null else
                PhoneViewport(key, grid.layoutInfo.visibleItemsInfo.firstOrNull { it.index == grid.firstVisibleItemIndex }?.key?.toString(), grid.firstVisibleItemIndex, grid.firstVisibleItemScrollOffset)
        }.collectLatest { it?.let(shell::recordViewport) }
    }
    return grid
}

@Composable
private fun rememberRetainedPhoneList(shell: PhoneShellViewModel?, key: String,
    returning: com.ferrex.presentation.core.ViewportAnchor? = null): LazyListState {
    // As for the grid: the returning anchor once, then the live recorded viewport.
    val returned = remember(shell, key, returning) { booleanArrayOf(returning == null) }
    val saved = remember(shell, key, shell?.admissionGeneration, returning) {
        returning?.takeUnless { returned[0] }?.phone(key)?.also { returned[0] = true } ?: shell?.viewport(key) }
    val list = remember(shell, key, shell?.admissionGeneration) { LazyListState(saved?.index ?: 0, saved?.offset ?: 0) }
    LaunchedEffect(list, saved) {
        // A new return to a list already composed moves it to the returned position.
        if (saved != null && (list.firstVisibleItemIndex != saved.index || list.firstVisibleItemScrollOffset != saved.offset))
            list.scrollToItem(saved.index, saved.offset)
    }
    LaunchedEffect(shell, list, key) {
        if (shell == null) return@LaunchedEffect
        snapshotFlow {
            if (list.layoutInfo.visibleItemsInfo.isEmpty()) null else
                PhoneViewport(key, index = list.firstVisibleItemIndex, offset = list.firstVisibleItemScrollOffset)
        }.collectLatest { it?.let(shell::recordViewport) }
    }
    return list
}

/** The list's first visible item as a logical anchor with the list's own hints (I6). */
private fun phoneListAnchor(list: androidx.compose.foundation.lazy.LazyListState): com.ferrex.presentation.core.ViewportAnchor? {
    val first = list.layoutInfo.visibleItemsInfo.firstOrNull { it.index == list.firstVisibleItemIndex } ?: return null
    return com.ferrex.presentation.core.ViewportAnchor(first.key.toString().takeIf { it.length <= 1024 },
        list.firstVisibleItemIndex.coerceAtLeast(0).toUInt(), list.firstVisibleItemScrollOffset.coerceAtLeast(0).toUInt())
}

private fun com.ferrex.presentation.core.ViewportAnchor.phone(key: String) = PhoneViewport(key, item, index.toInt(), offset.toInt())

/** The grid's first visible item as a logical anchor with the grid's own hints (I6). */
/** A lazy grid's viewport as a navigation anchor: the first visible item's key, its index and offset. */
internal fun gridAnchor(grid: LazyGridState): com.ferrex.presentation.core.ViewportAnchor? {
    val first = grid.layoutInfo.visibleItemsInfo.firstOrNull { it.index == grid.firstVisibleItemIndex } ?: return null
    return com.ferrex.presentation.core.ViewportAnchor(first.key.toString().takeIf { it.length <= 1024 },
        grid.firstVisibleItemIndex.coerceAtLeast(0).toUInt(), grid.firstVisibleItemScrollOffset.coerceAtLeast(0).toUInt())
}

/**
 * The collection inspection follows the frame on top: a collection's members show its inspection,
 * a detail keeps the collection it was opened from, and any other frame closes it.
 */
internal fun followCollectionFrame(controller: CollectionSaveController, navigation: com.ferrex.android.navigation.AndroidNavigation,
    top: com.ferrex.presentation.core.NavFrame, below: com.ferrex.presentation.core.NavFrame?, surfaceKey: String) {
    val shown = (top.surface as? com.ferrex.presentation.core.Surface.CollectionMembers
        ?: below?.surface?.takeIf { top.surface is com.ferrex.presentation.core.Surface.Detail } as? com.ferrex.presentation.core.Surface.CollectionMembers)
    val frame = if (top.surface is com.ferrex.presentation.core.Surface.CollectionMembers) top else below
    val inspection = controller.state.value.inspection
    when {
        shown == null -> if (inspection != null) controller.clearInspection()
        inspection?.collectionId != shown.collection -> {
            controller.clearInspection()
            val title = navigation.title(frame)
                ?: controller.state.value.destinations.firstOrNull { it.identity.id == shown.collection }?.title ?: "Collection"
            controller.inspect(shown.collection, title, CollectionCaller(null, surfaceKey))
        }
    }
}
