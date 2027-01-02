package com.ferrex.android.tv.ui

import com.ferrex.android.tv.ui.channels.tvProgrammePosters
import com.ferrex.android.tv.ui.search.TvCollectionBuilder
import com.ferrex.android.tv.ui.search.TvSearchViewModel
import com.ferrex.android.ui.home.builderLabel
import com.ferrex.android.ui.home.builderSummary
import com.ferrex.android.ui.home.rememberCollectionBuilderPresentation

import com.ferrex.android.tv.ui.channels.inspectableTurn

import com.ferrex.android.tv.ui.channels.TvCollectionLayoutState

import com.ferrex.android.core.api.PlaysFromTransport
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import androidx.activity.compose.BackHandler
import androidx.lifecycle.createSavedStateHandle
import androidx.lifecycle.viewmodel.initializer
import com.ferrex.presentation.core.BackAction
import com.ferrex.presentation.core.BackSource
import com.ferrex.presentation.core.CallerToken
import com.ferrex.presentation.core.NavDestination
import com.ferrex.presentation.core.ViewportAnchor

import com.ferrex.android.navigation.restorePlaybackCallerFrame
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue


import androidx.compose.runtime.key
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.lazy.grid.LazyGridState
import com.ferrex.android.core.collections.*
import com.ferrex.android.tv.ui.foundation.*
import androidx.compose.runtime.Composable
import com.ferrex.android.ui.connections.DetailCreditHost
import com.ferrex.android.ui.connections.LocalDetailCreditHost
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalContext
import com.ferrex.android.core.image.BackdropImageSize
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.core.browse.CachedBrowseProjection
import com.ferrex.android.core.browse.BrowseViewportDemand
import com.ferrex.android.core.browse.BrowseViewportIndex
import com.ferrex.android.core.browse.BrowseViewMode
import com.ferrex.android.core.browse.LayoutView
import com.ferrex.android.core.browse.LayoutChoice
import androidx.compose.runtime.rememberUpdatedState
import com.ferrex.android.core.browse.CollectionViewMode
import com.ferrex.android.core.browse.CollectionLayoutAnchor
import com.ferrex.android.core.mediaart.MediaRailIdentityResolver
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.detail.DetailPageMapper
import com.ferrex.android.core.detail.refreshDetailProgress
import com.ferrex.android.core.detail.DetailPageActionKind
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.auth.connectionRecoveryUi
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.LibraryBrowseModels
import com.ferrex.android.core.browse.LibraryIndexTransport
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.detail.DetailCache
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.image.FerrexImagePipeline
import com.ferrex.android.core.image.ImageRepository
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.core.library.LibraryRepository
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.playback.PlaybackLaunchDecision
import com.ferrex.android.core.playback.PlaybackLaunchPolicy
import com.ferrex.android.core.playback.toProgressResult
import com.ferrex.android.core.playback.PlaybackProgressReporter
import com.ferrex.android.core.playback.PlaybackResumeProgressProvider
import com.ferrex.android.core.playback.PlaybackRoutePersistence
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PlaybackStreamUrlFactory
import com.ferrex.android.core.playback.PlaybackTicketTransport
import com.ferrex.android.core.search.MediaSearchRepository
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.core.tvfocus.TvHomeFocusPolicy
import com.ferrex.android.core.watch.ContinueWatchingRepository
import com.ferrex.android.core.watch.WatchRepository
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.core.watch.WatchStateInvalidationBus
import com.ferrex.android.tv.ui.foundation.rememberTvFocusRestorer
import com.ferrex.android.ui.components.rememberScopedImageLoader
import com.ferrex.android.ui.components.rememberVisibleImageResolutionState
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.runningFold
import kotlinx.coroutines.withContext
import kotlinx.coroutines.Dispatchers
import com.ferrex.android.core.home.*
import okhttp3.OkHttpClient


@Composable
internal fun TvHomeScreen(
    state: SignedInSession,
    adminTransport: com.ferrex.android.core.admin.AdminTransport? = null,
    layoutPreferences: com.ferrex.android.core.browse.LayoutPreferenceRepository? = null,
    libraryRepository: LibraryRepository? = null,
    libraryIndexTransport: LibraryIndexTransport? = null,
    imageRepository: ImageRepository? = null,
    imagePipeline: FerrexImagePipeline? = null,
    searchRepository: MediaSearchRepository? = null,
    artworkTransport: com.ferrex.android.core.artwork.ArtworkTransport? = null,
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
    collectionSaveController: CollectionSaveController? = null,
    collectionAuthoringController: CollectionAuthoringController? = null,
    collectionOccurrenceResolver: com.ferrex.android.core.collections.CollectionOccurrenceResolver? = null,
    /** Debug QA journals only; when null no navigation observation is composed at all. */
    onCollectionNavigationObserved: ((String) -> Unit)? = null,
    searchPresentationProvider: com.ferrex.android.tv.ui.search.TvSearchPresentationProvider? = null,
    channelFeature: com.ferrex.android.tv.ui.channels.TvChannelFeatureBindings? = null,
    ordinaryPlayback: com.ferrex.android.core.di.AndroidOrdinaryPlaybackRoot? = null,
    connectedPlayback: com.ferrex.android.core.di.AndroidConnectedPlaybackRoot? = null,
    /** The Activity's navigation owner; QA hosts without one get a screen-scoped owner. */
    shellNavigation: com.ferrex.android.tv.navigation.TvShellNavigation? = null,
) {
    key(state.serverUrl, state.user.id, state.sessionKey) {
    val indexAuthority by com.ferrex.android.core.contentaccess.ContentAccessAuthority.state.collectAsState()
    val scope = remember(state.serverUrl, state.user.id, indexAuthority.epoch, indexAuthority.snapshot?.cacheKey) { ServerCacheScope.from(state.serverUrl, state.user.id) }
    val emptyRepositoryState = remember { mutableStateOf<LibraryRepositoryState?>(null) }
    val repositoryState by libraryRepository?.state?.collectAsState() ?: emptyRepositoryState
    val browseBackdropSize = BackdropImageSize.forWidth(maxOf(200f, (LocalConfiguration.current.screenWidthDp - 96) / 3f) * LocalDensity.current.density)
    val emptyHomeState = remember { mutableStateOf(HomeState(status = HomeStatus.Unsupported)) }
    val observedHomeState by homeController?.state?.collectAsState() ?: emptyHomeState
    val canResolveHomeDetails = collectionOccurrenceResolver != null &&
        CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) != null
    val homeFeature = remember(homeController, observedHomeState, indexAuthority.epoch, repositoryState, state, browseBackdropSize, channelFeature != null, canResolveHomeDetails) {
        HomeFeatureState.project(homeController, state, repositoryState, browseBackdropSize,
            allowColdDetails = canResolveHomeDetails, includeChannels = channelFeature != null)
    }
    val emptyWatchState = remember { mutableStateOf(WatchRepositoryState()) }
    val watchState by watchRepository?.state?.collectAsState() ?: emptyWatchState
    val bulkChannelState = channelFeature?.feature?.controller?.state?.collectAsState()?.value
    val bulkWatchAvailable = bulkChannelState != null && watchRepository?.bulkWatch?.freshAvailable == true
    val coroutineScope = rememberCoroutineScope()
    val emptyCollectionState = remember { mutableStateOf(CollectionSaveState()) }
    val observedCollectionState by collectionSaveController?.state?.collectAsState() ?: emptyCollectionState
    val collectionAuthority = CollectionAuthority.fromVerifiedSession(state.serverUrl,state.user.id,state.sessionKey)
    val collectionState = observedCollectionState.takeIf { collectionAuthority != null && it.authority == collectionAuthority } ?: CollectionSaveState()
    val artworkController = com.ferrex.android.ui.artwork.rememberArtworkController(
        collectionAuthority, artworkTransport,
        current = {
            collectionAuthority != null && CollectionAuthority.fromVerifiedSession(
                state.serverUrl, state.user.id, state.sessionKey
            ) == collectionAuthority
        },
        changed = { entity ->
            com.ferrex.android.ui.home.refreshHomeChannelArtwork(homeController, collectionAuthority, entity)
        },
    )
    val artworkDemand = remember(collectionAuthority) { androidx.compose.runtime.mutableStateMapOf<com.ferrex.android.core.image.ImageRequestKey, Int>() }
    // Derived so demand-count updates that keep the same first 96 keys do not recompose the root.
    // The map itself is the SnapshotStateMap; a plain remember of its keys would freeze them.
    val artworkImageKeys by remember(artworkDemand) { derivedStateOf { artworkDemand.keys.take(96).toSet() } }
    var collectionActionId by remember { mutableStateOf<String?>(null) }
    var collectionActionBusy by remember { mutableStateOf(false) }
    var collectionActionError by remember { mutableStateOf<String?>(null) }
    var collectionActionRetry by remember { mutableStateOf<(() -> Unit)?>(null) }
    var hydratedDetail by remember(collectionAuthority) { mutableStateOf<DetailLoadResult?>(null) }
    val detailHydrations = remember(collectionAuthority) { com.ferrex.android.ui.home.DetailHydrations() }
    val headerFocus = remember { FocusRequester() }
    val emptyLayoutState = remember { mutableStateOf(com.ferrex.android.core.browse.LayoutPreferenceState()) }
    val layoutPreferenceState by layoutPreferences?.state?.collectAsState() ?: emptyLayoutState
    val collectionDirectoryList = rememberSaveable(collectionAuthority, saver = androidx.compose.foundation.lazy.LazyListState.Saver) { androidx.compose.foundation.lazy.LazyListState() }
    var collectionVisitModes by rememberSaveable(collectionAuthority) { mutableStateOf(hashMapOf<String, String>()) }
    var savedLayoutAdmission by rememberSaveable { mutableStateOf(arrayListOf<String?>()) }
    val layoutAdmission = arrayListOf(state.serverUrl, state.user.id, state.sessionKey, state.loginGeneration,
        collectionAuthority?.contentAccessKey, collectionAuthority?.contentAccessEpoch?.toString())
    var modalFocus by remember { mutableStateOf("") }
    val curationViews: com.ferrex.android.tv.ui.channels.TvCurationViewModel = androidx.lifecycle.viewmodel.compose.viewModel()
    val collectionViews = curationViews.collections(collectionAuthority)
    val collectionLayouts = collectionViews.layouts
    val visitAuthority = listOf(state.serverUrl, state.user.id, state.loginGeneration, collectionAuthority?.contentAccessKey, collectionAuthority?.contentAccessEpoch).joinToString("|")
    val directoryFocus = collectionViews.directoryFocus
    val routePersistenceScope = remember(state.serverUrl, state.user.id) {
        PlaybackRoutePersistence.scopeKey(state.serverUrl, state.user.id)
    }
    val homeVisit = rememberSaveable(visitAuthority, saver = TvHomeVisitRetention.saver(visitAuthority)) { TvHomeVisitRetention() }
    val homeStageScroll = homeVisit.scroll
    val homeRailStates = homeVisit.rails
    val homeFocusRestorer = homeVisit.focus
    // Rows on Home belong to this TV, not to the account. Only the rows preview changes them.
    val homeRowsContext = LocalContext.current
    val homeRowsStore = remember(homeRowsContext) { TvHomeRowsStore.of(homeRowsContext.applicationContext) }
    var homeRows by remember(homeRowsStore) { mutableStateOf(homeRowsStore.read()) }
    var homeRowsAdjust by remember { mutableStateOf<TvHomeRowsAdjust?>(null) }
    val searchFocusRestorer = com.ferrex.android.tv.ui.search.rememberTvSearchFocus(collectionAuthority)


    // The shared navigation controller (D17): the top frame is the child shown. Frames, visits,
    // caller tokens, the playback layer's return frame and Back are Rust's.
    val shell = shellNavigation ?: androidx.lifecycle.viewmodel.compose.viewModel(key = "tv-shell-navigation",
        factory = androidx.lifecycle.viewmodel.viewModelFactory { initializer {
            com.ferrex.android.tv.navigation.TvShellNavigation(createSavedStateHandle(), kotlinx.coroutines.flow.MutableStateFlow<SignedInSession?>(state),
                com.ferrex.android.core.contentaccess.ContentAccessAuthority.state,
                com.ferrex.android.tv.navigation.TvShellNavigation.resolver(libraryRepository))
        } })
    val nav = shell.navigation
    val childScreen by shell
    val collectionDirectoryVisit = nav.rootVisit(NavDestination.COLLECTIONS) ?: 0uL
    var homeChannelReturnId by remember(scope) { mutableStateOf<String?>(null) }
    var searchQuery by rememberSaveable(scope.directoryName) { mutableStateOf("") }
    var selectedTab by rememberSaveable { mutableStateOf(HomeLibraryTab.Movies) }
    var selectedMovieLibraryId by rememberSaveable { mutableStateOf<String?>(null) }
    var selectedSeriesLibraryId by rememberSaveable { mutableStateOf<String?>(null) }
    val indexBinding = com.ferrex.android.core.browse.LibraryIndexBinding.current(state, indexAuthority)
    val browseEditorAuthority = listOf(state.serverUrl, state.user.id, state.sessionKey, state.loginGeneration,
        indexAuthority.epoch, indexAuthority.snapshot?.cacheKey).joinToString("|")
    var browseEditorVisit by rememberSaveable(browseEditorAuthority,
        stateSaver = tvBrowseEditorVisitSaver(browseEditorAuthority)) { mutableStateOf<TvBrowseEditorVisit?>(null) }
    var browseRestoreOpener by remember { mutableStateOf(false) }
    val indexCacheCurrent = indexBinding?.matchesCache(repositoryState?.scope) == true
    var browseSelections by rememberSaveable(routePersistenceScope, indexAuthority.epoch) { mutableStateOf(hashMapOf<String, String>()) }
    val activePlaybackContract = playbackSession?.activeRoute
    val playerVisible = activePlaybackContract != null || playbackSession?.resting == true
    val playbackLaunchId = playbackSession?.launchId
    val restoredPlayerPlace = ordinaryPlayback?.restored?.collectAsState()?.value
    val restoringPlayerPlace = ordinaryPlayback?.restoringPlace?.collectAsState()?.value
    var playbackNotice by remember { mutableStateOf<String?>(null) }
    var homePlayRequest by remember(scope.directoryName) { mutableStateOf<String?>(null) }
    val homeConnectionUi = state.connectionRecoveryUi()
    val detailConnectionUi = state.connectionRecoveryUi()
    // The restorations already read back on this scope (D6 AuthorityRestored).
    val refreshed = remember(scope.directoryName) { longArrayOf(state.restorations) }

    LaunchedEffect(libraryRepository, scope) {
        libraryRepository?.refreshLibraries(scope)
    }
    val homeVisible = childScreen == null && playbackSession?.activeRoute == null
    LaunchedEffect(childScreen) { if (childScreen != TvHomeChild.Account) homeRowsAdjust = null }
    LaunchedEffect(homeController, state.sessionKey, indexAuthority.epoch, homeVisible,
        homeFeature.status == HomeStatus.Unbound, homeFeature.status == HomeStatus.Idle) {
        if (homeVisible && homeFeature.status == HomeStatus.Idle) homeController?.loadIfNeeded()?.await()
    }
    LaunchedEffect(watchStateInvalidationBus, homeController) {
        watchStateInvalidationBus?.events?.collect { homeController?.load()?.await() }
    }

    val movieLibraries = repositoryState?.movieLibraries.orEmpty()
    val seriesLibraries = repositoryState?.seriesLibraries.orEmpty()
    val movieLibraryInfos = repositoryState?.libraries.orEmpty().filter { it.kind == LibraryKind.Movies }
    val seriesLibraryInfos = repositoryState?.libraries.orEmpty().filter { it.kind == LibraryKind.Series }

    LaunchedEffect(movieLibraries, movieLibraryInfos) {
        val selectedStillExists = movieLibraries.any { it.library.id == selectedMovieLibraryId } ||
            movieLibraryInfos.any { it.id == selectedMovieLibraryId }
        if (!selectedStillExists) {
            selectedMovieLibraryId = movieLibraries.firstOrNull()?.library?.id ?: movieLibraryInfos.firstOrNull()?.id
        }
    }
    LaunchedEffect(seriesLibraries, seriesLibraryInfos) {
        val selectedStillExists = seriesLibraries.any { it.library.id == selectedSeriesLibraryId } ||
            seriesLibraryInfos.any { it.id == selectedSeriesLibraryId }
        if (!selectedStillExists) {
            selectedSeriesLibraryId = seriesLibraries.firstOrNull()?.library?.id ?: seriesLibraryInfos.firstOrNull()?.id
        }
    }

    val selectedMovieLibrary = movieLibraries.firstOrNull { it.library.id == selectedMovieLibraryId }
    val selectedSeriesLibrary = seriesLibraries.firstOrNull { it.library.id == selectedSeriesLibraryId }
    val selectedMovieInfo = selectedMovieLibrary?.library ?: movieLibraryInfos.firstOrNull { it.id == selectedMovieLibraryId }
    val selectedSeriesInfo = selectedSeriesLibrary?.library ?: seriesLibraryInfos.firstOrNull { it.id == selectedSeriesLibraryId }
    val selectedMovieFreshness = repositoryState?.takeIf { it.selectedLibraryId == selectedMovieInfo?.id }?.freshness ?: LibraryFreshness.Empty
    val selectedSeriesFreshness = repositoryState?.takeIf { it.selectedLibraryId == selectedSeriesInfo?.id }?.freshness ?: LibraryFreshness.Empty

    val accountLibrary = if (selectedTab == HomeLibraryTab.Movies) selectedMovieInfo else selectedSeriesInfo
    val accountLibraryId = if (selectedTab == HomeLibraryTab.Movies) selectedMovieLibraryId else selectedSeriesLibraryId
    val accountContext = TvAccountCacheContext(scope, state.sessionKey, selectedTab.name,
        accountLibraryId, accountLibrary?.name, nav.caller)
    val latestAccountContext by rememberUpdatedState(accountContext)
    val accountRetained: TvAccountCacheFeedbackRetained = androidx.lifecycle.viewmodel.compose.viewModel()
    val accountCacheFeedback = accountRetained.owner
    val accountAttachment = remember(scope, state.sessionKey, nav.caller, libraryRepository) { Any() }
    val accountActivity = LocalContext.current.tvAccountActivity()
    fun currentAccountCacheContext(): TvAccountCacheContext? = latestAccountContext.takeIf {
        childScreen == TvHomeChild.Account && nav.caller == it.visit &&
            com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(it.scope)
    }
    DisposableEffect(accountCacheFeedback, accountAttachment) {
        accountCacheFeedback.attach(accountAttachment, currentAccountCacheContext())
        onDispose {
            accountCacheFeedback.detach(accountAttachment, currentAccountCacheContext(), accountActivity?.isChangingConfigurations == true)
        }
    }
    SideEffect { accountCacheFeedback.observed(accountAttachment, currentAccountCacheContext()) }

    val browseTab = selectedTab
    val activeBrowseLibrary = if (browseTab == HomeLibraryTab.Movies) selectedMovieInfo else selectedSeriesInfo
    val gridVisible = childScreen is TvHomeChild.Grid && !playerVisible && collectionState.inspection == null
    // The remote party binding needs the directory on Home, even when
    // nobody is searching. It does not contribute a row or claim focus.
    val directoryVisible = (childScreen == null || childScreen == TvHomeChild.Search) &&
        !playerVisible && collectionState.inspection == null
    val catalogs = if ((gridVisible || directoryVisible || childScreen == TvHomeChild.Collections) && state.online) com.ferrex.android.ui.home.rememberPersonalLibraries(
        indexBinding, libraryIndexTransport, collectionSaveController,
    ) { com.ferrex.android.core.contentaccess.ContentAccessAuthority.stale(scope) } else null

    com.ferrex.android.ui.home.BindCatalogParty(catalogs, connectedPlayback?.remote)
    val personal = catalogs?.takeIf { gridVisible || it.screen.playback != null }
    LaunchedEffect(catalogs, gridVisible) {
        if (!gridVisible && catalogs?.screen?.selected != null) catalogs.browser.deselect()
    }
    val personalFolder = personal?.screen?.selected
    val browseVisible = gridVisible && personalFolder == null
    com.ferrex.android.ui.home.RememberBrowseMovieCacheEntry(libraryRepository, indexBinding, activeBrowseLibrary,
        visible = browseVisible, online = state.online,
        cacheReady = selectedMovieLibrary != null && indexCacheCurrent) {
        activeBrowseLibrary?.let { library ->
            libraryRepository?.syncMovieLibrary(scope, library, repositoryState?.libraries.orEmpty())
        }
    }
    val retainedBrowse = remember(browseSelections, activeBrowseLibrary?.id) {
        browseSelections[activeBrowseLibrary?.id]?.let { encoded -> runCatching {
            kotlinx.serialization.json.Json.decodeFromString(com.ferrex.android.core.browse.LibraryBrowseSelection.serializer(), encoded).canonical()
        }.getOrNull() } ?: com.ferrex.android.core.browse.LibraryBrowseSelection()
    }
    val queryOwner = com.ferrex.android.ui.home.rememberPhoneBrowseQuery(libraryIndexTransport, collectionOccurrenceResolver,
        indexBinding, activeBrowseLibrary, retainedBrowse, selectedMovieLibrary, selectedSeriesLibrary, repositoryState?.scope,
        browseBackdropSize, state.online, browseVisible) { captured, library, selection ->
        if (captured == indexBinding && libraryIndexTransport?.isCurrent(captured) == true) {
            val retained = LinkedHashMap(browseSelections)
            retained.remove(library.id)
            retained[library.id] = kotlinx.serialization.json.Json.encodeToString(com.ferrex.android.core.browse.LibraryBrowseSelection.serializer(), selection.canonical())
            while (retained.size > 16) retained.remove(retained.keys.first())
            browseSelections = HashMap(retained)
        }
    }
    fun browseViewCurrent() = personal?.browser?.state?.value?.selected == null && indexBinding != null && libraryIndexTransport?.isCurrent(indexBinding) == true &&
        childScreen == TvHomeChild.Grid && playbackSession?.activeRoute == null &&
        activeBrowseLibrary?.id == (if (browseTab == HomeLibraryTab.Movies) selectedMovieLibraryId else selectedSeriesLibraryId) &&
        activeBrowseLibrary?.id?.let { queryOwner.controls?.isBound(indexBinding, it) } == true
    val browseLibraryId = if (browseTab == HomeLibraryTab.Movies) selectedMovieLibraryId else selectedSeriesLibraryId
    LaunchedEffect(indexBinding, browseTab, browseLibraryId, browseVisible) {
        val visit = browseEditorVisit
        if (visit != null && (!browseVisible || !visit.matches(indexBinding, browseLibraryId, browseTab))) {
            browseEditorVisit = null
            browseRestoreOpener = false
        }
    }
    val deviceConnection = remember(connectedPlayback) { connectedPlayback?.let { com.ferrex.android.ui.companion.DeviceConnection(it) } }
    val watchParty = deviceConnection?.party
    val partyOpen by watchParty?.panel?.collectAsState() ?: remember { mutableStateOf(false) }
    val connectionCaller = nav.caller
    val connections = com.ferrex.android.ui.connections.rememberConnections(
        scope, state.sessionKey, searchRepository, nav.view.top.id, (childScreen as? TvHomeChild.Detail)?.route,
        collectionState.inspection?.collectionId?.takeIf { childScreen == TvHomeChild.Collections },
        detailConnectionUi.networkActionsEnabled && !partyOpen && collectionState.layer == null &&
            collectionActionId == null && playbackSession?.activeRoute == null,
    ) { nav.isCurrent(connectionCaller) && nav.playback == null }
    val connectionImages = connections?.let { it.images + it.detailImages }.orEmpty()
    val modalVisible = connections?.visible == true || partyOpen || collectionState.layer != null || collectionActionId != null || browseEditorVisit != null
    val indexedMovieCards = com.ferrex.android.core.browse.IndexedMovieCards(
        if (browseTab == HomeLibraryTab.Movies) queryOwner.cards else emptyList(), invalidIndexCount = 0, appendedMissingCount = 0)
    val selectedSeriesCards = if (browseTab == HomeLibraryTab.Series) queryOwner.cards else emptyList()
    val cachedBrowse = remember(repositoryState, browseBackdropSize) { CachedBrowseProjection(repositoryState, browseBackdropSize) }
    val inspection = collectionState.inspection
    val authoringBinding = indexBinding?.let { index ->
        collectionState.authority?.let { runCatching { CollectionAuthoringBinding(it, index) }.getOrNull() }
    }
    val builderOwner = androidx.lifecycle.viewmodel.compose.viewModel<TvSearchViewModel>(key = "collection-builder")
    val builderReader = builderOwner.attach(searchRepository, authoringBinding?.index?.route, buildCollections = true)
    val builderAvailable = authoringBinding != null && collectionAuthoringController != null && builderReader?.review != null
    var builderOpen by rememberSaveable(scope.directoryName, state.sessionKey) { mutableStateOf(false) }
    val builderShown = builderAvailable && builderOpen && childScreen == TvHomeChild.Collections && inspection == null
    val builderFocus = remember(scope, state.sessionKey) { TvFocusRestorer("collection-builder") }
    // A collection's members are keyed by their frame, so a reloaded inspection keeps its layout.
    fun collectionVisitOf(live: CollectionSaveState) = nav.collectionFrame()?.let { "inspection:frame:$it" }
        ?: live.inspection?.let { "inspection:${it.navigationId}" }
        ?: live.preview?.let { "preview:$collectionDirectoryVisit:${it.collectionId}" } ?: "directory:$collectionDirectoryVisit"
    val collectionVisit = collectionVisitOf(collectionState)
    val layoutBinding = layoutPreferenceState.binding?.takeIf {
        it.identity.serverUrl == ServerCacheScope.canonicalizeServerUrl(state.serverUrl) &&
            it.identity.accountId == state.user.id && it.identity.loginGeneration == state.loginGeneration &&
            it.sessionKey == state.sessionKey && it.grantKey == collectionAuthority?.contentAccessKey && it.epoch == collectionAuthority?.contentAccessEpoch
    }
    val admittedVisitModes = collectionVisitModes.takeIf { savedLayoutAdmission == layoutAdmission }.orEmpty()
    val collectionModeName = admittedVisitModes[collectionVisit] ?: layoutPreferenceState.choices
        .takeIf { layoutBinding != null }?.mode(com.ferrex.android.core.browse.LayoutView.Collections)?.name ?: "Wide"
    val collectionMode = CollectionViewMode.valueOf(collectionModeName)
    fun captureCollectionMode(visit: String, mode: String) {
        val modes = LinkedHashMap(admittedVisitModes)
        modes.remove(visit); modes[visit] = mode
        while (modes.size > 32) modes.remove(modes.keys.first())
        collectionVisitModes = modes
        savedLayoutAdmission = layoutAdmission
    }
    SideEffect {
        if (childScreen == TvHomeChild.Collections && collectionVisit !in admittedVisitModes)
            captureCollectionMode(collectionVisit, collectionModeName)
    }
    val collectionStateKey = "$collectionVisit:${collectionMode.name}"
    val initialCollectionLayout = remember(collectionAuthority, collectionStateKey) {
        TvCollectionLayoutState(TvFocusRestorer("collection:$collectionStateKey"), LazyGridState())
    }
    val currentCollectionLayout = collectionLayouts.get(collectionAuthority, collectionVisit, collectionMode)
        ?: initialCollectionLayout.also { collectionLayouts.put(collectionAuthority, collectionVisit, collectionMode, it) }
    val currentCollectionFocus = currentCollectionLayout.focus
    val currentCollectionGrid = currentCollectionLayout.grid
    val collectionVisibleKeys by remember(currentCollectionGrid) { derivedStateOf { currentCollectionGrid.layoutInfo.visibleItemsInfo.map { it.key.toString() } } }
    val shownSnapshot = inspection?.snapshot ?: collectionState.preview?.snapshot
    val collectionOccurrenceKeys = remember(shownSnapshot) {
        MediaRailIdentityResolver.assign(TvGridFocusPolicy.SURFACE_CARDS, shownSnapshot?.members.orEmpty().map { it.itemKey }).map { it.renderKey }
    }
    fun changeCollectionLayout(next: CollectionViewMode) {
        if (next == collectionMode) return
        val authority = CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) ?: return
        val live = collectionSaveController?.state?.value ?: return
        val liveVisit = collectionVisitOf(live)
        if (authority != collectionAuthority || live.authority != authority || liveVisit != collectionVisit || childScreen != TvHomeChild.Collections ||
            (if (savedLayoutAdmission == layoutAdmission) collectionVisitModes[collectionVisit] else null)?.let { it != collectionMode.name } == true || playbackSession?.activeRoute != null ||
            live.layer != null || collectionActionId != null) return
        val nextKey = "$collectionVisit:${next.name}"
        val nextScreen = "collection:$nextKey"
        if (collectionLayouts.get(authority, collectionVisit, next) == null) {
            val focused = currentCollectionFocus.state.rememberedTarget(currentCollectionFocus.screen, TvGridFocusPolicy.SURFACE_CARDS)?.item?.removeSuffix(":play")
            val firstKey = collectionOccurrenceKeys.getOrNull(currentCollectionGrid.firstVisibleItemIndex)
            val seed = CollectionLayoutAnchor(focused ?: firstKey, currentCollectionGrid.firstVisibleItemIndex, currentCollectionGrid.firstVisibleItemScrollOffset)
                .forUnvisitedLayout(collectionOccurrenceKeys)
            val focus = TvFocusRestorer(nextScreen, currentCollectionFocus.state.forScreen(currentCollectionFocus.screen, nextScreen))
            if (!collectionLayouts.put(authority, collectionVisit, next, TvCollectionLayoutState(focus, LazyGridState(seed?.index ?: 0, seed?.offset ?: 0)))) return
        }
        if (layoutPreferences != null && (layoutBinding == null ||
            !layoutPreferences.select(layoutBinding, com.ferrex.android.core.browse.LayoutView.Collections,
                com.ferrex.android.core.browse.LayoutChoice.valueOf(next.name)))) return
        captureCollectionMode(collectionVisit, next.name)
    }
    val collectionDemandIndex = remember(shownSnapshot) { BrowseViewportIndex(shownSnapshot?.members.orEmpty()) { "${TvGridFocusPolicy.SURFACE_CARDS}:${it.itemKey}" } }
    val collectionCards = remember(cachedBrowse, collectionDemandIndex, collectionVisibleKeys, childScreen) {
        if (childScreen == TvHomeChild.Collections) collectionDemandIndex.window(collectionVisibleKeys).mapNotNull(cachedBrowse::cardForMember) else emptyList()
    }
    val allGridCards = when (browseTab) {
        HomeLibraryTab.Movies -> indexedMovieCards.cards
        HomeLibraryTab.Series -> selectedSeriesCards
    }
    val browseBinding = indexBinding?.route
    val appliedBrowseQuery = queryOwner.state.applied
    val browseQuery = TvBrowseQuery(browseTab.name, activeBrowseLibrary?.id, appliedBrowseQuery.identityKey, "query-v1")
    val browseLayouts = rememberSaveable(visitAuthority, saver = TvBrowseLayoutRetention.saver(visitAuthority)) { TvBrowseLayoutRetention() }
    val browsePreference = layoutPreferenceState.takeIf { layoutBinding != null && layoutBinding == browseBinding }
    val browseFallback = BrowseViewMode.valueOf(browsePreference?.choices?.mode(LayoutView.Browse)?.name ?: "Posters")
    val browseMode = browseLayouts.mode(browseFallback, browsePreference?.intentRevision)
    val browseGridIndex = remember(allGridCards) { TvBrowseGridIndex(allGridCards) }
    val browseLayout = browseLayouts.layout(browseQuery, browseMode, browseGridIndex)
    val libraryGridState = browseLayout.grid
    val gridFocusRestorer = browseLayout.focus
    val libraryGridVisibleKeys by remember(libraryGridState) { derivedStateOf { libraryGridState.layoutInfo.visibleItemsInfo.map { it.key.toString() } } }
    LaunchedEffect(queryOwner.admittedOrder, libraryGridVisibleKeys, browseVisible) {
        if (browseVisible) queryOwner.loadVisible(libraryGridVisibleKeys.map { it.removePrefix("${TvGridFocusPolicy.SURFACE_CARDS}:") }.map { it.removeSuffix(":play") })
    }
    var browsePlayRequest by remember(browseBinding) { mutableStateOf<String?>(null) }
    val channelInvalidations = remember(channelFeature) {
        channelFeature?.feature?.changes?.runningFold(0L) { revision, _ -> revision + 1L }
            ?: kotlinx.coroutines.flow.flowOf(0L)
    }
    val channelInvalidation by channelInvalidations.collectAsState(initial = 0L)
    val admittedChannels = remember(channelFeature, channelInvalidation) {
        channelFeature?.feature?.controller?.admittedState() ?: com.ferrex.android.core.channels.ChannelFeatureState()
    }
    val channelVisible = childScreen == TvHomeChild.Channels && playbackSession?.activeRoute == null && !modalVisible
    LaunchedEffect(channelVisible, admittedChannels.binding, channelFeature) {
        if (channelVisible) admittedChannels.binding?.let { channelFeature?.feature?.controller?.ensureDirectory(it) }
    }
    val channelViewCaller = nav.caller
    /** Opens [route]'s detail over the frame [caller] names; a late open opens nothing (I2). */
    fun openDetail(route: MediaRouteArgs, caller: CallerToken = nav.caller) {
        browsePlayRequest = null
        playbackNotice = null
        nav.openDetail(caller, repositoryState?.let { DetailCache.seriesAtSeason(it, route) } ?: route)
    }

    fun openChannelItem(intent: com.ferrex.android.tv.ui.channels.TvChannelItemIntent) {
        val resolver = collectionOccurrenceResolver ?: return
        val authority = CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) ?: return
        fun itemCurrent(): Boolean {
            val live = channelFeature?.feature?.snapshot() ?: return false
            val turn = live.board?.board?.inspectableTurn(intent.turnKey) ?: return false
            return nav.caller == channelViewCaller && childScreen == TvHomeChild.Channels &&
                playbackSession?.activeRoute == null && live.fence == intent.fence && turn.key == intent.turnKey &&
                turn.items.any { it.canOpen(intent.item) } &&
                CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) == authority
        }
        if (!itemCurrent()) return
        val caller = nav.caller
        val request = java.util.UUID.randomUUID().toString()
        collectionActionId = request; collectionActionBusy = true; collectionActionError = null
        collectionActionRetry = { openChannelItem(intent) }
        coroutineScope.launch {
            val result = resolver.resolve(authority, intent.item.mediaId)
            if (collectionActionId != request) return@launch
            if (!itemCurrent()) { collectionActionId = null; collectionActionBusy = false; return@launch }
            if (result is com.ferrex.android.core.api.ApiResult.Success && result.data !is DetailLoadResult.Missing) {
                hydratedDetail = result.data
                collectionActionId = null; collectionActionBusy = false; collectionActionRetry = null
                openDetail(result.data.route, caller)
            } else {
                collectionActionBusy = false
                collectionActionError = if (result is com.ferrex.android.core.api.ApiResult.HttpError && result.code == 404)
                    "This media is unavailable on this server." else "Couldn't load media. Check the connection and Retry."
            }
        }
    }
    val channelPresentation = channelFeature?.let { feature ->
        val detailFeature = if (collectionOccurrenceResolver != null) feature.copy(details = ::openChannelItem) else feature
        com.ferrex.android.tv.ui.channels.tvChannelPresentation(detailFeature) {
            nav.caller == channelViewCaller && childScreen == TvHomeChild.Channels && playbackSession?.activeRoute == null && !modalVisible &&
                com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) &&
                collectionSaveController?.state?.value?.layer == null && collectionActionId == null
        }
    }
    val channelViews = curationViews.channels(admittedChannels.binding)
    val channelSceneKey = if (channelPresentation?.model?.authoring != null) "channel-editor"
        else "${admittedChannels.scene.surface}:${admittedChannels.scene.channelId}"
    val channelFocus = channelViews.focus(channelSceneKey)
    val channelDirectoryList = channelViews.directory
    val channelForecastList = channelViews.forecast(admittedChannels.scene.channelId.orEmpty())
    val channelCurrentScroll = channelViews.current(admittedChannels.scene.channelId.orEmpty())
    LaunchedEffect(channelFeature, admittedChannels.scene, admittedChannels.binding, admittedChannels.selected, channelVisible) {
        channelFeature?.feature?.controller?.setForecastVisible(channelVisible && admittedChannels.selected is com.ferrex.android.core.channels.ChannelDocument.Personal)
    }
    DisposableEffect(channelFeature) { onDispose { channelFeature?.feature?.controller?.setForecastVisible(false) } }
    LaunchedEffect(childScreen, admittedChannels.scene) {
        if (childScreen != TvHomeChild.Channels || admittedChannels.scene.surface == com.ferrex.android.core.channels.ChannelSurface.Directory)
            homeChannelReturnId = null
    }
    fun currentBrowseBinding() = com.ferrex.android.navigation.RouteRestoreBinding.current(
        state, com.ferrex.android.core.contentaccess.ContentAccessAuthority.state.value)
    fun changeBrowseLayout(next: BrowseViewMode) {
        if (next == browseMode || childScreen !is TvHomeChild.Grid || modalVisible || playbackSession?.activeRoute != null ||
            browseBinding == null || currentBrowseBinding() != browseBinding || browseLayouts.mode(browseFallback, browsePreference?.intentRevision) != browseMode) return
        val liveCollections = collectionSaveController?.state?.value
        if (liveCollections?.layer != null || collectionActionId != null) return
        if (layoutPreferences != null && (layoutBinding != browseBinding ||
            !layoutPreferences.select(browseBinding, LayoutView.Browse, LayoutChoice.valueOf(next.name)))) return
        browsePlayRequest = null
        browseLayouts.select(browseQuery, browseMode, next, browseGridIndex, layoutPreferences?.state?.value?.intentRevision)
    }
    val latestBrowseQuery by rememberUpdatedState(browseQuery)
    val latestBrowseMode by rememberUpdatedState(browseMode)
    val latestBrowseCards by rememberUpdatedState(allGridCards)
    val latestBrowseBinding by rememberUpdatedState(browseBinding)
    val latestBrowseOnline by rememberUpdatedState(detailConnectionUi.networkActionsEnabled)
    val renderedBrowseVisit = browseEditorVisit
    fun currentBrowseVisit(): Boolean {
        val collections = collectionSaveController?.state?.value
        return renderedBrowseVisit != null && browseEditorVisit == renderedBrowseVisit &&
            renderedBrowseVisit.matches(indexBinding, browseLibraryId, browseTab) && browseViewCurrent() &&
            collections?.layer == null && collectionActionId == null
    }
    fun closeBrowseEditor() {
        if (!currentBrowseVisit()) return
        val applied = queryOwner.controls?.state?.value?.applied ?: return
        // Acknowledged Apply can create a previously unvisited query scope. Seed its
        // existing focus owner before the toolbar composes its generic entry requester.
        browseLayouts.restoreOpener(TvBrowseQuery(browseTab.name, activeBrowseLibrary?.id, applied.identityKey, "query-v1"),
            browseMode, browseGridIndex)
        browseRestoreOpener = true
        browseEditorVisit = null
    }
    val browseCallbacks = com.ferrex.android.core.browse.LibraryBrowseControlsCallbacks(
        onDraftChange = { value -> if (currentBrowseVisit() && queryOwner.controls?.state?.value?.draft == queryOwner.state.draft) queryOwner.controls?.editDraft(value) },
        onInput = { if (currentBrowseVisit()) queryOwner.controls?.editInput(it) },
        onClearFilters = { if (currentBrowseVisit()) queryOwner.controls?.clearFilters() },
        onApply = {
            if (currentBrowseVisit() && queryOwner.state.canApply) coroutineScope.launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) {
                val controls = queryOwner.controls ?: return@launch
                if (!controls.state.value.canApply) return@launch
                val requested = controls.state.value.selection
                controls.apply()
                val accepted = controls.state.value
                if (currentBrowseVisit() && accepted.order?.let { controls.admitted(it) && it.query == requested.draft } == true &&
                    !accepted.draftDiffers && accepted.selection.inputs == requested.inputs) closeBrowseEditor()
            }
        },
        onCancel = {
            if (currentBrowseVisit()) coroutineScope.launch(start = kotlinx.coroutines.CoroutineStart.UNDISPATCHED) {
                queryOwner.controls?.cancelDraft()
                closeBrowseEditor()
            } else if (browseEditorVisit == renderedBrowseVisit) browseEditorVisit = null
        },
    )
    val browsePresentation = TvBrowseQueryPresentation(queryOwner.state, queryOwner.admittedOrder,
        renderedBrowseVisit != null, renderedBrowseVisit?.key.orEmpty(), browseCallbacks, onOpen = {
            if (browseVisible && activeBrowseLibrary != null && !modalVisible) {
                browsePlayRequest = null
                browseRestoreOpener = false
                browseEditorVisit = TvBrowseEditorVisit(java.util.UUID.randomUUID().toString(), indexBinding, activeBrowseLibrary.id, browseTab)
            }
        }, restoreOpener = browseRestoreOpener, onOpenerRestored = { if (browseEditorVisit == null && browseViewCurrent()) browseRestoreOpener = false })
    val imageLoader = rememberScopedImageLoader(imagePipeline, scope)

    val detailScreen = childScreen as? TvHomeChild.Detail
    val detailRoute = detailScreen?.route
    val routeHydration = detailRoute?.let { detailHydrations[it] }
    // DetailCache.resolve decodes the full cached bundle (a series includes every episode and its
    // credits). It is a pure read of the immutable repository snapshot, so it only needs to rerun
    // when the snapshot, route or a hydration for this route changes, not on every recomposition.
    val resolvedDetail = remember(repositoryState, detailRoute, hydratedDetail, routeHydration) {
        detailRoute?.let { route ->
            routeHydration ?: hydratedDetail?.takeIf { it.route == route } ?: DetailCache.resolve(repositoryState, route)
        }
    }
    var detailHydrationRetry by remember(detailScreen?.frame, collectionAuthority) { mutableStateOf(0) }
    var detailHydrationFailed by remember(detailScreen?.frame, collectionAuthority) { mutableStateOf(false) }
    val needsDetailHydration = detailScreen != null && resolvedDetail is DetailLoadResult.Missing &&
        collectionOccurrenceResolver != null && collectionAuthority != null && detailConnectionUi.networkActionsEnabled
    val detailLoading = needsDetailHydration && !detailHydrationFailed
    LaunchedEffect(detailScreen?.frame, collectionAuthority, needsDetailHydration, detailHydrationRetry) {
        if (needsDetailHydration) {
            val captured = detailScreen ?: return@LaunchedEffect
            val authority = collectionAuthority ?: return@LaunchedEffect
            val caller = nav.caller
            val result = collectionOccurrenceResolver?.resolve(authority,
                CollectionMediaId(captured.route.mediaType.routeValue, captured.route.mediaId))
            if (nav.caller != caller || childScreen != captured ||
                CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) != authority)
                return@LaunchedEffect
            if (result is com.ferrex.android.core.api.ApiResult.Success && result.data !is DetailLoadResult.Missing) {
                detailHydrations.put(captured.route, result.data.tvWithRoute(captured.route))
            } else detailHydrationFailed = true
        }
    }
    val detailResult = if (detailLoading) null else resolvedDetail
    val seasonParentCaller = nav.caller
    LaunchedEffect(detailResult, seasonParentCaller) {
        val legacy = detailResult as? DetailLoadResult.Season ?: return@LaunchedEffect
        val series = legacy.series ?: return@LaunchedEffect
        if (nav.caller == seasonParentCaller && nav.playback == null) nav.openDetail(seasonParentCaller,
            legacy.route.copy(mediaType = BrowseMediaType.Series, mediaId = series.id, seriesId = series.id,
                selectedSeasonId = legacy.season.id, navigateUp = true))
    }
    val watchDetailVisit = nav.caller
    val detailWatchAuthority = collectionAuthority
    fun watchReadAuthorityCurrent() = detailWatchAuthority != null &&
        CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) == detailWatchAuthority &&
        com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope)
    fun detailWatchCurrent(detail: DetailLoadResult?) = nav.caller == watchDetailVisit &&
        (childScreen as? TvHomeChild.Detail)?.route == detail?.route && playbackSession?.activeRoute == null && watchReadAuthorityCurrent()
    val detailWatchLoading = com.ferrex.android.ui.detail.rememberDetailWatchLoading(
        watchRepository, detailResult, watchDetailVisit) { detailWatchCurrent(detailResult) }
    val playsFrom = com.ferrex.android.ui.detail.rememberPlaysFrom(playsFromTransport, state.sessionKey, detailScreen?.route?.mediaId,
        reachable = !playerVisible && detailConnectionUi.networkActionsEnabled)
    LaunchedEffect(watchStateInvalidationBus, watchRepository, detailResult, watchDetailVisit) {
        watchStateInvalidationBus?.events?.collect {
            watchRepository?.refreshDetailProgress(detailResult) { detailWatchCurrent(detailResult) }
            com.ferrex.android.ui.home.refreshPhoneGlobalWatchAfterInvalidation(watchRepository?.globalWatch,
                com.ferrex.android.ui.detail.phoneManualWatchTarget(detailResult)) { detailWatchCurrent(detailResult) }
        }
    }
    // D11: the global watch record of the movie or episode on top, so Rust offers Undo last on TV.
    val detailManualWatch = com.ferrex.android.ui.detail.rememberPhoneDetailGlobalWatch(watchRepository?.globalWatch,
        com.ferrex.android.ui.detail.phoneManualWatchTarget(detailResult), watchDetailVisit,
        detailScreen != null && !playerVisible) { detailWatchCurrent(detailResult) }
    // Follow waits behind a series' `⋯`, as on the phone and the desktop. Its reads belong to the page and
    // the loaded series, so moving along the season tabs repeats none.
    val followFrame = (childScreen as? TvHomeChild.Detail)?.frame
    val followDetail = remember(followFrame, (detailResult as? DetailLoadResult.Series)?.detail) { detailResult }
    val detailFollow = com.ferrex.android.ui.detail.rememberPhoneDetailFollow(channelFeature?.feature, followDetail, followFrame ?: 0uL,
        followFrame != null && !playerVisible, detailConnectionUi.networkActionsEnabled,
        showChannels = { nav.selectDestination(NavDestination.CHANNELS) }) {
            (childScreen as? TvHomeChild.Detail)?.frame == followFrame && watchReadAuthorityCurrent()
        }

    val gridDemandIndex = remember(browseGridIndex) { BrowseViewportIndex(browseGridIndex.items) { it.second.focusKey } }
    val gridCardsForImages = remember(gridDemandIndex, libraryGridVisibleKeys, childScreen) {
        if (childScreen is TvHomeChild.Grid) gridDemandIndex.window(libraryGridVisibleKeys).map { it.first } else emptyList()
    }
    // Only the visible title keys matter; reading layoutInfo here would recompose the root per scrolled frame.
    val channelForecastVisibleTitles by remember(channelForecastList) {
        derivedStateOf { channelForecastList.layoutInfo.visibleItemsInfo.mapNotNull { it.key as? String }.toSet() }
    }
    var channelEditorKeys by remember(scope, admittedChannels.binding) { mutableStateOf(emptySet<com.ferrex.android.core.image.ImageRequestKey>()) }
    val channelImageKeys = remember(channelPresentation?.board, channelPresentation?.model?.authoring != null, channelEditorKeys, channelForecastVisibleTitles, channelVisible) {
        if (!channelVisible) emptySet<com.ferrex.android.core.image.ImageRequestKey>()
        else if (channelPresentation?.model?.authoring != null || channelPresentation?.board == null) channelEditorKeys else {
            channelPresentation?.board?.board?.tvProgrammePosters(channelForecastVisibleTitles).orEmpty()
        }
    }
    var homeChannelImageKeys by remember(scope) { mutableStateOf<Set<com.ferrex.android.core.image.ImageRequestKey>>(emptySet()) }
    val homeChannelVisit = nav.caller
    val homeChannelRead = com.ferrex.android.ui.home.rememberHomeChannelRowRead(
        homeController?.admittedState(state.serverUrl, state.user.id, state.sessionKey) ?: HomeState(),
        { homeController?.admittedState(state.serverUrl, state.user.id, state.sessionKey) }, channelFeature?.feature,
        visible = homeVisible && playbackSession?.activeRoute == null && !modalVisible,
        refresh = 0L,
        authorityCurrent = { nav.caller == homeChannelVisit && childScreen == null && playbackSession?.activeRoute == null &&
            !modalVisible && com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) &&
            collectionSaveController?.state?.value?.layer == null },
        onImageDemand = { homeChannelImageKeys = it }, onReloadHome = { coroutineScope.launch { homeController?.load()?.await() } }, includeContinueChannels = true)
    // Posters mode draws grid cells as posters alone, and TV Home draws backdrops only on its
    // Continue Watching rows; keys for artwork that is never drawn are not requested.
    val imageKeys = remember(homeFeature, gridCardsForImages, browseMode, collectionCards, detailResult, watchState, channelImageKeys, homeChannelImageKeys, artworkImageKeys, connectionImages) {
        HomeImageDemand.keys(homeFeature, includeStageCandidates = false) +
            BrowseViewportDemand.imageKeys(gridCardsForImages, includeBackdrops = browseMode == BrowseViewMode.Wide) +
            BrowseViewportDemand.imageKeys(collectionCards) + DetailCache.imageKeys(detailResult, watchState) + channelImageKeys + homeChannelImageKeys + artworkImageKeys + connectionImages
    }
    val visibleImageState = rememberVisibleImageResolutionState(
        scope = scope,
        imageRepository = imageRepository,
        visibleKeys = imageKeys,
    )
    val imageResolutions = visibleImageState.resolutions
    TvUiScaled(homeRows) {
        com.ferrex.android.ui.connections.ConnectionDialog(connections, true, imageResolutions, imageLoader, detailResult) {
            nav.openDetail(connectionCaller, it)
        }
    }

    suspend fun syncLibrary(library: LibraryInfo): LibraryRepositoryState? =
        when (library.kind) {
            LibraryKind.Movies -> libraryRepository?.syncMovieLibrary(scope, library, repositoryState?.libraries.orEmpty())
            LibraryKind.Series -> libraryRepository?.syncSeriesLibrary(scope, library, repositoryState?.libraries.orEmpty())
            LibraryKind.Unknown -> null
        }

    suspend fun syncSelectedLibraryReadback(tab: HomeLibraryTab): LibraryRepositoryState? {
        val selected = if (tab == HomeLibraryTab.Movies) selectedMovieInfo else selectedSeriesInfo
        return if (selected != null) syncLibrary(selected) else libraryRepository?.refreshLibraries(scope)
    }

    fun syncSelectedLibrary(tab: HomeLibraryTab) {
        coroutineScope.launch { syncSelectedLibraryReadback(tab) }
    }

    fun accountCacheAction(action: TvAccountCacheAction) {
        val context = latestAccountContext
        accountCacheFeedback.start(accountAttachment, coroutineScope, action, context, ::currentAccountCacheContext) {
            val repository = libraryRepository
            if (repository == null) TvAccountCacheOutcome(TvAccountCachePhase.Unavailable, "Downloaded library data is unavailable. Return to Browse and check library status.")
            else when (action) {
                TvAccountCacheAction.Refresh -> syncSelectedLibraryReadback(selectedTab)?.let { context.refreshReadback(it) }
                    ?: TvAccountCacheOutcome(TvAccountCachePhase.Unavailable, "Select a supported library in Browse before refreshing its data.")
                TvAccountCacheAction.ClearSelected -> context.libraryId?.let { libraryId ->
                    val result = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { repository.clearSelectedCache(context.scope, libraryId) }
                    context.clearReadback(action, result)
                } ?: TvAccountCacheOutcome(TvAccountCachePhase.Unavailable, "Select a library in Browse before clearing its cache.")
                TvAccountCacheAction.ClearAll -> {
                    val result = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { repository.clearAllCache(context.scope) }
                    context.clearReadback(action, result)
                }
            }
        }
    }

    fun retryAllLibrariesForTab(tab: HomeLibraryTab) {
        coroutineScope.launch {
            val plan = LibraryBrowseModels.retryAllTargetPlan(tab, repositoryState?.libraries.orEmpty())
            if (plan.libraries.isEmpty()) {
                val selectedLibraryId = when (tab) {
                    HomeLibraryTab.Movies -> selectedMovieInfo?.id
                    HomeLibraryTab.Series -> selectedSeriesInfo?.id
                }
                selectedLibraryId?.let { libraryRepository?.refreshLibraries(scope, it) }
            } else {
                plan.libraries.forEach { syncLibrary(it) }
            }
        }
    }

    fun retryDetailCacheSync(route: MediaRouteArgs?) {
        coroutineScope.launch {
            val libraryId = route?.libraryId
            val library = repositoryState?.libraries.orEmpty().firstOrNull { it.id == libraryId }
            when (route?.mediaType) {
                BrowseMediaType.Movie -> if (library != null) {
                    libraryRepository?.syncMovieLibrary(scope, library, repositoryState?.libraries.orEmpty())
                } else {
                    libraryRepository?.refreshLibraries(scope, libraryId)
                }
                BrowseMediaType.Series,
                BrowseMediaType.Season,
                BrowseMediaType.Episode -> if (library != null) {
                    libraryRepository?.syncSeriesLibrary(scope, library, repositoryState?.libraries.orEmpty())
                } else {
                    libraryRepository?.refreshLibraries(scope, libraryId)
                }
                BrowseMediaType.Unknown,
                null -> libraryRepository?.refreshLibraries(scope, libraryId)
            }
        }
    }

    fun retryDetailWatch(detail: DetailLoadResult?) {
        coroutineScope.launch {
            watchRepository?.refreshDetailProgress(detail) { detailWatchCurrent(detail) }
            com.ferrex.android.ui.detail.phoneManualWatchTarget(detail)?.let { watchRepository?.globalWatch?.refresh(listOf(it)) }
        }
    }

    fun runNetworkAction(action: suspend () -> Unit) {
        if (!detailConnectionUi.networkActionsEnabled) {
            playbackNotice = detailConnectionUi.networkActionMessage
            return
        }
        coroutineScope.launch { action() }
    }

    suspend fun refreshVisibleWatchState(detail: DetailLoadResult?, stillCurrent: () -> Boolean = { detailWatchCurrent(detail) }) {
        watchRepository?.refreshDetailProgress(detail) { watchReadAuthorityCurrent() && stillCurrent() }
    }

    // The same session is usable again (D6 AuthorityRestored): the reads on screen are refreshed.
    LaunchedEffect(state.restorations, scope.directoryName) {
        if (refreshed[0] != state.restorations) {
            refreshed[0] = state.restorations
            playbackNotice = null
            val selectedLibraryId = when (selectedTab) {
                HomeLibraryTab.Movies -> selectedMovieInfo?.id
                HomeLibraryTab.Series -> selectedSeriesInfo?.id
            }
            visibleImageState.retryVisibleNow()
            libraryRepository?.refreshLibraries(scope, selectedLibraryId)
            homeController?.load()?.await()
            refreshVisibleWatchState(detailResult)
            // A stored stack whose reads failed is read again (it waits in Rust until then).
            shell.retryRestore()
        }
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
    LaunchedEffect(playIntent, childScreen, selectedTab, selectedMovieLibraryId, selectedSeriesLibraryId, connections?.visible) {
        playIntent.synchronize()
    }
    DisposableEffect(playIntent) { onDispose { playIntent.back() } }

    // Back's one decision site (D14, D15): a host layer closes first (I6), then the shared
    // controller decides (ClosePlayback, PopFrame, ReturnHome) and its effects carry it out.
    fun handleBack(source: BackSource) {
        browsePlayRequest = null
        homePlayRequest = null
        if (builderShown && nav.playback == null && nav.collectionFrame() == null && !modalVisible) {
            builderOpen = false
            return
        }
        // A channel board opened from the channel directory closes back to it (Phase 2 channels).
        val scene = channelFeature?.feature?.currentFence()?.scene
        if (childScreen == TvHomeChild.Channels && nav.playback == null && homeChannelReturnId != scene?.channelId &&
            scene?.surface == com.ferrex.android.core.channels.ChannelSurface.TurnBoard) {
            channelFeature?.feature?.controller?.showDirectory()
            return
        }
        shell.back(source)
    }
    // At Home with nothing playing, the system's own Back leaves the app.
    BackHandler(enabled = nav.view.systemBack != BackAction.EXIT_APP) { handleBack(BackSource.SYSTEM) }
    // The playback layer follows the installed player: playback installed without a Play here (a
    // channel start) opens the layer over the frame on top, and a player that ended ends the layer it
    // was installed under, read when it ended; Rust drops the end of a layer no longer open (I2).
    var queueReturnOrigin by remember(playbackSession) { mutableStateOf<com.ferrex.android.ui.player.QueueReturnOrigin?>(null) }
    LaunchedEffect(playbackSession?.launchId, nav.installedLayer, playerVisible) {
        val layer = nav.installedLayer
        val launch = playbackSession?.launchId
        if (playerVisible && launch != null && layer != null && queueReturnOrigin?.launchId != launch) {
            queueReturnOrigin = com.ferrex.android.ui.player.QueueReturnOrigin(launch, nav.caller, layer)
            playbackSession?.host?.queueReturnOriginLaunch = launch
        }
    }
    val queueReturn by playbackSession?.queueReturnRequest?.collectAsState()
        ?: remember { mutableStateOf<com.ferrex.android.core.playback.QueueReturnRequest?>(null) }
    LaunchedEffect(queueReturn, queueReturnOrigin) {
        val request = queueReturn ?: return@LaunchedEffect
        val host = playbackSession?.host ?: return@LaunchedEffect
        com.ferrex.android.ui.player.completeQueueReturn(nav,queueReturnOrigin,request,host)
    }
    val endedLayer = if (!playerVisible && queueReturn == null) nav.installedLayer else null
    LaunchedEffect(activePlaybackContract, playerVisible, playbackLaunchId, restoredPlayerPlace, restoringPlayerPlace, nav.restore, queueReturn) {
        // The layer of a title that has ended stays as long as somebody rests in it.
        if (activePlaybackContract == null) {
            if (playerVisible) nav.playbackInstalledHere() else endedLayer?.let(nav::installedPlaybackEnded)
        } else if (restoredPlayerPlace != null && restoredPlayerPlace.first == playbackLaunchId) {
            if (nav.restorePlaybackCallerFrame(restoredPlayerPlace.second, activePlaybackContract) { tab, library ->
                    selectedTab = tab
                    if (tab == HomeLibraryTab.Movies) selectedMovieLibraryId = library else selectedSeriesLibraryId = library
                }) nav.playbackInstalledHere()
        } else if (restoringPlayerPlace == null) nav.playbackInstalledHere()
    }
    // A returning root's Rust anchor and focus key, mapped onto that root's native state once it is
    // shown (I6): the grid's or collection's lazy grid, Home's stage scroll, and the root's focus.
    var rootReturn by remember { mutableStateOf<Triple<TvHomeChild?, ViewportAnchor?, String?>?>(null) }
    LaunchedEffect(rootReturn, childScreen) {
        val (child, anchor, focus) = rootReturn ?: return@LaunchedEffect
        if (child != childScreen) return@LaunchedEffect
        rootReturn = null
        val restorer = when (child) {
            TvHomeChild.Grid -> gridFocusRestorer
            TvHomeChild.Collections -> currentCollectionFocus
            TvHomeChild.Search -> searchFocusRestorer
            TvHomeChild.Channels -> channelFocus
            null -> homeFocusRestorer
            else -> null
        }
        val surface = focus?.substringBefore('|', "")?.takeIf { it.isNotBlank() }
        val item = focus?.substringAfter('|')?.takeIf { it.isNotBlank() }
        if (restorer != null && surface != null && item != null) {
            val last = restorer.restorationState.lastTarget(restorer.screen)
            if (last?.surface != surface || last.item != item) restorer.record(surface, item)
        }
        if (anchor != null) when (child) {
            TvHomeChild.Grid -> libraryGridState.scrollToItem(anchor.index.toInt(), anchor.offset.toInt())
            TvHomeChild.Collections -> currentCollectionGrid.scrollToItem(anchor.index.toInt(), anchor.offset.toInt())
            null -> homeStageScroll.scrollTo(anchor.offset.toInt())
            else -> Unit
        }
    }
    // The controller's effects reach this screen: a stopped layer finishes the player, and the
    // collection inspection and play reads follow the frame on top. A root's anchor and focused
    // item are read from native state only inside the discrete events that carry them (I6).
    SideEffect {
        shell.rootRestored = { frame, anchor, focus -> if (anchor != null || focus != null) rootReturn = Triple(shell.childOf(frame), anchor, focus) }
        nav.stopPlayback = { playbackSession?.launchId?.let { playbackSession.finish(it) } }
        shell.screenRestored = { frame ->
            collectionSaveController?.let { com.ferrex.android.ui.home.followCollectionFrame(it, nav, frame, nav.view.below, "tv-current-caller") }
            playIntent.synchronize()
        }
        shell.rootAnchorOf = {
            when (childScreen) {
                TvHomeChild.Grid -> com.ferrex.android.ui.home.gridAnchor(libraryGridState)
                TvHomeChild.Collections -> com.ferrex.android.ui.home.gridAnchor(currentCollectionGrid)
                null -> ViewportAnchor(null, 0u, homeStageScroll.value.coerceAtLeast(0).toUInt())
                else -> null
            }
        }
        shell.rootFocusOf = {
            when (childScreen) {
                TvHomeChild.Grid -> gridFocusRestorer
                TvHomeChild.Collections -> currentCollectionFocus
                TvHomeChild.Search -> searchFocusRestorer
                TvHomeChild.Channels -> channelFocus
                null -> homeFocusRestorer
                else -> null
            }?.let { focus -> focus.restorationState.lastTarget(focus.screen)?.let { "${it.surface}|${it.item}" } }
        }
    }

    fun soloStory() = indexAuthority.snapshot?.storySupported == true &&
        ordinaryPlayback != null && playbackSession != null &&
        !playbackSession.host.remoteControlSelected && !playbackSession.host.sharedPlayback() &&
        watchParty?.active != true

    fun playReadiness() = PlaybackLaunchPolicy.readiness(
        networkActionsEnabled = detailConnectionUi.networkActionsEnabled,
        networkActionMessage = detailConnectionUi.networkActionMessage,
        ticketTransportReady = playbackSession != null && playbackTicketTransport != null,
        streamUrlFactoryReady = playbackStreamUrlFactory != null,
        streamingHttpClientReady = streamingHttpClient != null,
    )

    val titleFrame = nav.view.top.id
    val placeReturns = remember(scope, state.sessionKey, playbackSession, titleFrame) {
        com.ferrex.android.ui.player.StoryReturnSlot()
    }
    val placeReturn = placeReturns.present(playbackSession, ordinaryPlayback, playIntent, ::currentPlayAuthority, ::playReadiness) {
        nav.view.top.id == titleFrame && nav.playback != null &&
            nav.installedLayer == nav.playback && soloStory() &&
            connections?.visible != true && com.ferrex.android.core.contentaccess.ContentAccessAuthority.snapshot(scope)?.storyTools == true
    }

    fun launchPlayback(contract: PlaybackRouteContract, catchUp: Boolean = false, recovered: Boolean = false,
        prior: com.ferrex.android.core.detail.StoryReturnPoint? = null) {
        val localStory = catchUp || recovered
        val detailCaller = childScreen as? TvHomeChild.Detail
        if (detailCaller != null && detailCaller.route.libraryId == null &&
            com.ferrex.android.core.playback.MediaRoutePersistence.decodeRouteString(contract.sourceDetailRoute)?.libraryId != null) {
            // Fixed reason only: no media, account or server identifiers in device logs.
            android.util.Log.i("FerrexPlayback", "detail_owner_added_to_playback_route type=${contract.mediaType.routeValue}")
        }
        // The frame where Play was pressed, captured at the press (S6, D15): a progress read reports
        // Back to Rust once it is no longer current, and PlayStarted at admission keeps it as caller.
        val pressedCaller = nav.caller
        val originatingTab = selectedTab
        val originatingMovieLibrary = selectedMovieLibraryId
        val originatingSeriesLibrary = selectedSeriesLibraryId
        val pressedAuthorized = com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope)
        fun pressedSurface() = connections?.visible != true && nav.isCurrent(pressedCaller) && selectedTab == originatingTab &&
            selectedMovieLibraryId == originatingMovieLibrary && selectedSeriesLibraryId == originatingSeriesLibrary
        val pressed = { pressedSurface() &&
            (!pressedAuthorized || com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope)) }
        playIntent.activate(
            route = contract,
            authority = currentPlayAuthority(),
            readiness = playReadiness(),
            current = pressed,
            launch = { resolved ->
                playbackNotice = null
                if (localStory && (!soloStory() || playbackSession?.host?.storyConnection?.invoke(resolved) == null)) {
                    playbackNotice = if (recovered) "Find your place during solo playback on this device." else "Catch up with Story during solo playback on this device."
                } else if (!localStory && watchParty?.offerMedia(resolved) == true) {
                    // Installing the party output owns the eventual navigation.
                    Unit
                } else if (ordinaryPlayback == null) {
                    // PlayStarted at admission (D15); Rust opens no layer for a stale caller (I2). A
                    // launch that fails ends only a layer this Play opened, never the one an installed
                    // player is still playing under.
                    val open = nav.playback
                    val layer = nav.playStarted(pressedCaller)
                    if (layer != null && playbackSession?.launch(resolved, expectedSessionKey = state.sessionKey) == true) {
                        nav.playbackInstalled(layer)
                    } else {
                        layer?.takeIf { it != open }?.let(nav::playbackEnded)
                        playbackNotice = "Playback authorization changed. Reopen the media and try again."
                    }
                } else {
                    val current = { pressedSurface() && com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) &&
                        (!localStory || soloStory()) }
                    if (!ordinaryPlayback.request(resolved,
                            startPaused = catchUp,
                            installed = {
                                if (catchUp && it == resolved) playbackSession?.host?.armStoryEntry(it)
                                if (recovered && it == resolved) playbackSession?.host?.startsAtFoundPlace(it)
                                if (recovered && it == resolved && prior != null && playbackSession != null) {
                                    placeReturns.install(playbackSession.launchId, it, prior)
                                }
                            },
                            caller = when (nav.destination) {
                                com.ferrex.android.core.browse.PhoneShellDestination.Search -> com.ferrex.android.ui.player.PlaybackReturnSurface.Search
                                com.ferrex.android.core.browse.PhoneShellDestination.Collections -> com.ferrex.android.ui.player.PlaybackReturnSurface.Collections
                                com.ferrex.android.core.browse.PhoneShellDestination.Libraries -> if (originatingTab == HomeLibraryTab.Movies)
                                    com.ferrex.android.ui.player.PlaybackReturnSurface.Movies else com.ferrex.android.ui.player.PlaybackReturnSurface.Series
                                else -> com.ferrex.android.ui.player.PlaybackReturnSurface.Home
                            }, frame = detailCaller?.route?.let { detail ->
                                detail.copy(libraryId = detail.libraryId ?: com.ferrex.android.core.playback.MediaRoutePersistence
                                    .decodeRouteString(resolved.sourceDetailRoute)?.libraryId).toRouteString()
                            }.orEmpty(), callerLibraryId = if (originatingTab == HomeLibraryTab.Movies) originatingMovieLibrary else originatingSeriesLibrary,
                            callerCurrent = current, onPage = true) { result ->
                            when (result) {
                                com.ferrex.android.core.di.OrdinaryLaunchResult.Started -> nav.playStarted(pressedCaller)?.let(nav::playbackInstalled)
                                is com.ferrex.android.core.di.OrdinaryLaunchResult.Unavailable -> if (current()) playbackNotice = result.message
                            }
                        }) playbackNotice = "Playback is unavailable while another viewing request needs attention."
                }
            },
            refuse = { message -> playbackNotice = message },
            invalidated = { playbackNotice = "Your session needs attention. Sign in again to play." },
        )
    }



    val channelPlayerContext = playbackSession?.host?.context as? com.ferrex.android.core.playback.ChannelExecutionContext
    val channelPlayerLaunchId = playbackLaunchId
    val channelPlayerPresentation = channelFeature?.let { feature ->
        val context = channelPlayerContext ?: return@let null
        val launchId = channelPlayerLaunchId ?: return@let null
        com.ferrex.android.tv.ui.channels.tvChannelPlayerPresentation(
            com.ferrex.android.tv.ui.channels.tvChannelPresentation(feature) {
                com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) &&
                    playbackSession?.host?.acceptsExecution(launchId, context) == true
            }, context.channel)
    }
    val showingPlayback = TvHomePlaybackHost(
            playbackContract = activePlaybackContract,
            placeReturn = placeReturn,
            playbackSession = playbackSession,
            playbackTicketTransport = playbackTicketTransport,
            playbackStreamUrlFactory = playbackStreamUrlFactory,
            playbackProgressReporter = playbackProgressReporter,
            playbackResumeProgressProvider = playbackResumeProgressProvider,
            streamingHttpClient = streamingHttpClient,
            onBack = { handleBack(BackSource.EXPLICIT) },
            onChangeServer = {
                playbackLaunchId?.let { playbackSession?.finish(it) }
                onChangeServer()
            },
            onSignOut = {
                playbackLaunchId?.let { playbackSession?.finish(it) }
                onSignOut()
            },
            onOpenDiagnostics = onOpenDiagnostics,
            channelNext = channelPlayerPresentation,
            watchParty = watchParty,
        )
    watchParty?.let {
        TvUiScaled(homeRows) {
            com.ferrex.android.ui.companion.WatchPartyHost(it, showingPlayback, tv = true, connected = deviceConnection)
        }
    }
    // Keep the remaining composition conditional; an early return from key can
    // leave a NON_LOCAL_RETURN compiler marker that D8 cannot encode.
    if (!showingPlayback) {
    // Recheck the live grant at activation, including revocation between recompositions.
    fun admittedCollectionAuthority(): CollectionAuthority? {
        val verified = CollectionAuthority.fromVerifiedSession(state.serverUrl,state.user.id,state.sessionKey) ?: return null
        return verified.takeIf { collectionSaveController?.state?.value?.authority == it }
    }
    // A collection opens as a frame under Collections over the frame it was opened from; the
    // inspection follows the top frame (followCollectionFrame), and Back returns to that caller.
    fun inspectCollection(id: String, title: String) {
        if (collectionSaveController == null) return
        val admitted = admittedCollectionAuthority() ?: return
        if (collectionState.authority != admitted) return
        nav.openCollection(nav.caller, id, title)
    }
    fun saveDetail(screen: TvHomeChild.Detail) {
        if (childScreen != screen || !detailConnectionUi.networkActionsEnabled || admittedCollectionAuthority() == null) return
        val media = CollectionMediaId.saveTarget(screen.route) ?: return
        val title = when(val d=detailResult) { is DetailLoadResult.Movie -> d.detail.title; is DetailLoadResult.Series -> d.detail.series.title; else -> return }
        collectionSaveController?.open(CollectionSaveTarget(media,title,CollectionCaller(screen.route,"tv-detail:${screen.frame}")))
    }
    /** Names the page Back returns to: a title, a collection, or a destination. */
    fun detailBackLabel(): String = "Back to " + (connections?.callerLabel(nav.view.below?.id) ?: nav.belowRoute?.let { route -> repositoryState?.let { DetailCache.resolve(it, route) } }?.let { result ->
        when (result) {
            is DetailLoadResult.Series -> result.detail.series.title
            is DetailLoadResult.Movie -> result.detail.title
            is DetailLoadResult.Episode -> result.detail.title
            is DetailLoadResult.Season -> result.series?.title ?: result.season.title
            is DetailLoadResult.Missing -> null
        }
    } ?: nav.title(nav.view.below) ?: when (nav.view.below?.destination) {
        NavDestination.LIBRARIES -> "library"
        NavDestination.SEARCH -> "Search"
        NavDestination.COLLECTIONS -> "Collections"
        else -> "Home"
    })
    fun selectRoot(destination: String) {
        browsePlayRequest = null
        if (admittedCollectionAuthority() == null) return
        homePlayRequest = null
        collectionActionId = null; collectionActionBusy = false
        nav.selectDestination(when (destination) {
            "home" -> NavDestination.HOME
            "browse" -> NavDestination.LIBRARIES
            "collections" -> {
                builderOpen = false
                collectionSaveController?.loadDirectory()
                NavDestination.COLLECTIONS
            }
            "channels" -> if (channelFeature != null) { channelFeature.feature.controller.showDirectory(); NavDestination.CHANNELS } else return
            "search" -> NavDestination.SEARCH
            "account" -> NavDestination.ACCOUNT
            else -> return
        })
    }
    fun playResolved(detail: DetailLoadResult, home: HomePlayCapture? = null, fromStart: Boolean = false) {
        val page = DetailPageMapper.toPage(detail, watchState = watchRepository?.state?.value ?: watchState,
            networkActionsEnabled = detailConnectionUi.networkActionsEnabled, networkActionMessage = detailConnectionUi.networkActionMessage)
        val action = page.actions.firstOrNull { it.kind == DetailPageActionKind.Resume && it.enabled && it.playbackContract != null }
            ?: page.actions.firstOrNull { it.kind == DetailPageActionKind.Play && it.enabled && it.playbackContract != null }
        if (action?.playbackContract != null) {
            val contract = home?.start(action.playbackContract) ?: action.playbackContract
            launchPlayback(if (fromStart) contract.copy(startPositionSeconds = null, startOver = true) else contract)
        }
        else playbackNotice = page.actions.firstOrNull { it.kind in setOf(DetailPageActionKind.Play, DetailPageActionKind.Resume) }?.disabledReason ?: "Playback is unavailable. Use Retry in Details."
    }
    SideEffect {
        personal?.browser?.seriesPlayer = play@{ reference, library, file, replay, valid ->
            val authority = collectionAuthority ?: return@play false
            val caller = nav.caller
            fun current() = valid() && nav.isCurrent(caller) && childScreen == TvHomeChild.Grid &&
                connections?.visible != true && com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope)
            val detail = com.ferrex.android.core.browse.resolveCatalogViewing(
                collectionOccurrenceResolver, authority, reference, library, file, ::current
            ) as? DetailLoadResult.Episode ?: return@play false
            refreshVisibleWatchState(detail, ::current)
            if (!current()) return@play false
            playResolved(detail, fromStart = replay)
            true
        }
    }
    val browsePlayActions = remember(repositoryState, watchState, browseBinding, state.online,
        playbackSession, playbackTicketTransport, playbackStreamUrlFactory, streamingHttpClient) {
        object : LinkedHashMap<MediaRouteArgs, com.ferrex.android.core.detail.DetailPageAction?>(64, .75f, true) {
            override fun removeEldestEntry(eldest: MutableMap.MutableEntry<MediaRouteArgs, com.ferrex.android.core.detail.DetailPageAction?>?) = size > 128
        }
    }
    // Grid cells ask this for every playable/playLabel call; the membership is indexed once per
    // live order instance instead of scanning the whole admitted order per call.
    val browseOrderMembership = remember { TvBrowseOrderMembership() }
    fun browseCardCurrent(card: LibraryMediaCard): Boolean {
        val order = queryOwner.controls?.state?.value?.order ?: return false
        return browseOrderMembership.contains(order, card.route) {
            browseViewCurrent() && browseEditorVisit == null && queryOwner.controls.admitted(order)
        }
    }
    fun openBrowseDetail(card: LibraryMediaCard, tab: HomeLibraryTab) {
        if (!browseCardCurrent(card)) return
        if (tab == HomeLibraryTab.Movies) openDetail(card.route)
        else {
            val caller = nav.caller
            val authority = CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) ?: return
            val order = queryOwner.controls?.state?.value?.order ?: return
            val request = java.util.UUID.randomUUID().toString()
            collectionActionId = request; collectionActionBusy = true; collectionActionError = null
            collectionActionRetry = { openBrowseDetail(card, tab) }
            coroutineScope.launch {
                val cached = libraryRepository?.state?.value?.takeIf { order.binding.matchesCache(it.scope) }?.let { DetailCache.resolve(it, card.route) }
                val result = if (cached != null && cached !is DetailLoadResult.Missing) com.ferrex.android.core.api.ApiResult.Success(cached)
                    else collectionOccurrenceResolver?.resolve(authority, CollectionMediaId("series", card.route.mediaId))
                if (collectionActionId != request || !browseCardCurrent(card) || queryOwner.controls?.state?.value?.order !== order ||
                    CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) != authority) {
                    if (collectionActionId == request) { collectionActionId = null; collectionActionBusy = false }
                    return@launch
                }
                if (result is com.ferrex.android.core.api.ApiResult.Success && result.data !is DetailLoadResult.Missing) {
                    hydratedDetail = result.data
                    collectionActionId = null; collectionActionBusy = false; collectionActionRetry = null
                    openDetail(result.data.route, caller)
                } else { collectionActionBusy = false; collectionActionError = "Couldn't load series. Check the connection and Retry." }
            }
        }
    }
    fun browsePlayAction(card: LibraryMediaCard): com.ferrex.android.core.detail.DetailPageAction? {
        if (!browseCardCurrent(card)) return null
        if (watchRepository == null || !indexCacheCurrent || !detailConnectionUi.networkActionsEnabled || browseBinding == null || currentBrowseBinding() != browseBinding) return null
        if (browsePlayActions.containsKey(card.route)) return browsePlayActions[card.route]
        val detail = DetailCache.resolve(repositoryState, card.route)
        val page = DetailPageMapper.toPage(detail, watchState = watchState,
            networkActionsEnabled = detailConnectionUi.networkActionsEnabled, networkActionMessage = detailConnectionUi.networkActionMessage)
        val action = page.actions.firstOrNull { it.kind == DetailPageActionKind.Resume && it.enabled && it.playbackContract != null }
            ?: page.actions.firstOrNull { it.kind == DetailPageActionKind.Play && it.enabled && it.playbackContract != null }
        val admitted = action?.takeIf { PlaybackLaunchPolicy.tv(it.playbackContract!!,
            detailConnectionUi.networkActionsEnabled, detailConnectionUi.networkActionMessage,
            playbackSession != null && playbackTicketTransport != null, playbackStreamUrlFactory != null,
            streamingHttpClient != null) is PlaybackLaunchDecision.Launch }
        browsePlayActions[card.route] = admitted
        return admitted
    }
    fun playBrowse(card: LibraryMediaCard) {
        if (childScreen != TvHomeChild.Grid) return
        val caller = nav.caller
        val tab = selectedTab
        val binding = browseBinding ?: return
        val query = browseQuery
        val mode = browseMode
        val cards = allGridCards
        val accessor = if (tab == HomeLibraryTab.Movies) selectedMovieLibrary?.accessor else selectedSeriesLibrary?.accessor
        val capturedRepository = libraryRepository?.state?.value ?: return
        fun stillCurrent(): Boolean {
            val live = libraryRepository?.state?.value ?: return false
            val currentAccessor = if (tab == HomeLibraryTab.Movies)
                live.movieLibraries.firstOrNull { it.library.id == query.library }?.accessor
                else live.seriesLibraries.firstOrNull { it.library.id == query.library }?.accessor
            val collections = collectionSaveController?.state?.value
            return nav.isCurrent(caller) && selectedTab == tab && latestBrowseBinding == binding && currentBrowseBinding() == binding &&
                latestBrowseQuery == query && latestBrowseMode == mode && latestBrowseCards === cards &&
                currentAccessor === accessor && live.scope == capturedRepository.scope &&
                indexBinding?.matchesCache(live.scope) == true && card.route.libraryId?.let { it in binding.permittedLibraries } == true &&
                cards.any { it === card } && collections?.layer == null &&
                collectionActionId == null && playbackSession?.activeRoute == null && latestBrowseOnline
        }
        if (!browseCardCurrent(card) || mode != BrowseViewMode.Wide || !stillCurrent() || browsePlayAction(card) == null) return
        val request = java.util.UUID.randomUUID().toString()
        browsePlayRequest = request
        coroutineScope.launch {
            val detail = withContext(Dispatchers.IO) { DetailCache.resolve(capturedRepository, card.route) }
            if (browsePlayRequest != request || !stillCurrent()) return@launch
            refreshVisibleWatchState(detail) { browsePlayRequest == request && stillCurrent() }
            if (browsePlayRequest != request || !stillCurrent()) return@launch
            // Inline Play retains its actual grid, including scroll and focused occurrence.
            playResolved(detail)
        }
    }
    fun homeActionAllowed(): Boolean {
        val collections = collectionSaveController?.state?.value
        return childScreen == null && playbackSession?.activeRoute == null && collections?.inspection == null &&
            collections?.layer == null && collectionActionId == null
    }
    fun playHome(rowKey: String, itemKey: String) {
        if (!homeActionAllowed()) return
        val capture = HomeFeatureState.capturePlay(homeController, state, libraryRepository?.state?.value, rowKey, itemKey) ?: return
        val request = java.util.UUID.randomUUID().toString()
        homePlayRequest = request
        fun currentPlay() = homePlayRequest == request && homeActionAllowed() &&
            HomeFeatureState.isCurrentPlay(capture, homeController, state, libraryRepository?.state?.value)
        coroutineScope.launch {
            val detail = withContext(Dispatchers.IO) { DetailCache.resolve(libraryRepository?.state?.value, capture.route) }
            refreshVisibleWatchState(detail) { currentPlay() }
            if (!currentPlay()) return@launch
            homePlayRequest = null
            // Inline Resume keeps Home as the caller; Details is a separate explicit action.
            playResolved(detail, capture)
        }
    }
    fun openHomeRow(rowKey: String) {
        if (!homeActionAllowed() || admittedCollectionAuthority() == null) return
        homePlayRequest = null
        when (val destination = HomeFeatureState.openRow(homeController, state, rowKey)) {
            HomeRowDestination.Collections -> Unit
            is HomeRowDestination.Collection -> inspectCollection(destination.collectionId, destination.title)
            null -> Unit
        }
    }
    val homeActions = HomePresentationActions(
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
            // Details may load by the current server-owned identity; Play retains its separate cache admission.
            val canResolve = collectionOccurrenceResolver != null &&
                CollectionAuthority.fromVerifiedSession(state.serverUrl, state.user.id, state.sessionKey) != null
            HomeFeatureState.open(homeController, state, libraryRepository?.state?.value, row, item,
                allowColdDetails = canResolve)?.let { openDetail(it) }
        } },
        onPlay = if (playbackSession != null && watchRepository != null) ::playHome else null,
        onOpenRow = if (collectionSaveController != null) ::openHomeRow else null,
        onManage = null,
    )
    val homeChannelRows = homeChannelRead?.let { read ->
        val cards = read.presentation?.cards.orEmpty().associateBy { it.channelId }
        val actions = read.channelIds.associateWith { id ->
            val card = cards[id]?.takeIf(read.identityCurrent)
            fun currentSource() = homeActionAllowed() && read.current() && id in read.channelIds
            fun currentPlay() = currentSource() && card != null && read.cardCurrent(card)
            val play = card?.takeIf { it.hasProgrammeOrSources }?.let { channelFeature?.captureHomePlay?.invoke(requireNotNull(read.presentation?.key), it, ::currentPlay, {
                homePlayRequest = null
                homeChannelReturnId = id
                nav.selectDestination(NavDestination.CHANNELS)
            }) {
                if (read.current()) playbackNotice = "Channel action unavailable. Open the channel to review."
            } }
            // Off-screen shelf cards need a focus target so the D-pad can reveal them.
            // Explicitly unavailable cards have no actions.
            val available = read.presentation?.supported != false && id !in read.presentation?.unavailableChannelIds.orEmpty() &&
                (card != null || read.presentation?.failure == null)
            com.ferrex.android.tv.ui.channels.TvHomeChannelActions(onOpen = if (!available) null else ({
                val feature = channelFeature?.feature
                val fence = feature?.currentFence()
                if (currentSource() && (card == null || read.identityCurrent(card)) &&
                    feature != null && fence != null && feature.open(fence, id)) {
                    homePlayRequest = null; homeChannelReturnId = id; nav.selectDestination(NavDestination.CHANNELS)
                }
            }), play = play?.let { admitted ->
                val label = if (read.placements[id].canResume(card)) "Resume" else admitted.label
                com.ferrex.android.tv.ui.channels.TvHomeChannelPlayAction(label, currentPlay()) {
                    if (currentPlay()) admitted.onPlay()
                }
            })
        }
        buildMap {
            read.configuredRowKey?.let { key ->
                homeFeature.rows.singleOrNull { it.key == key }?.let { homeRailStates[it.surfaceKey] = read.listState }
                put(key, com.ferrex.android.tv.ui.channels.TvHomeChannelsRowBinding(scope to homeFocusRestorer,
                    read.configuredIds, read.presentation, read.listState, actions, read.current, read.onVisibleChannels, read.onRetry,
                    viewportReceiver = read.viewportReceiver, placements = read.placements))
            }
            read.continueRowKey?.takeIf { read.continueIds.isNotEmpty() }?.let { key ->
                put(key, com.ferrex.android.tv.ui.channels.TvHomeChannelsRowBinding(scope to homeFocusRestorer,
                    read.continueIds, read.presentation,
                    homeRailStates.getOrPut("continue-watching") { androidx.compose.foundation.lazy.LazyListState() },
                    actions, read.current, {}, read.onRetry, placements = read.placements))
            }
        }
    }.orEmpty()
    fun resolveCollectionMember(member: CollectionMember, play: Boolean) {
        val controller = collectionSaveController ?: return
        val occurrence = controller.occurrence(member) ?: return
        if (childScreen != TvHomeChild.Collections || admittedCollectionAuthority() != occurrence.authority) return
        val caller = nav.caller
        val requestId = java.util.UUID.randomUUID().toString()
        collectionActionId = requestId; collectionActionBusy = true; collectionActionError = null
        collectionActionRetry = { resolveCollectionMember(member, play) }
        fun current() = collectionActionId == requestId && childScreen == TvHomeChild.Collections &&
            admittedCollectionAuthority() == occurrence.authority && controller.isCurrentOccurrence(occurrence)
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
                selectRoot("browse")
                catalogs.reveal(title, play)
                return@launch
            }
            val displayCard = cachedBrowse.cardForMember(member)
            val cached = withContext(Dispatchers.IO) {
                val reference = libraryRepository?.resolveCachedMedia(scope, com.ferrex.android.core.library.CachedMediaLookupKey(
                    com.ferrex.android.core.library.CachedMediaType.valueOf(member.mediaId.kind.replaceFirstChar(Char::uppercase)), member.mediaId.id))
                val route = reference?.let { MediaRouteArgs(BrowseMediaType.fromApi(member.mediaId.kind), member.mediaId.id, it.libraryId, com.ferrex.android.core.browse.BrowseSourceSurface.LibraryGrid) } ?: displayCard?.route
                route?.let { DetailCache.resolve(libraryRepository?.state?.value ?: repositoryState, it) }
            }
            val result = if (cached != null && cached !is DetailLoadResult.Missing) com.ferrex.android.core.api.ApiResult.Success(cached)
                else collectionOccurrenceResolver?.resolve(occurrence.authority, member.mediaId)
                    ?: com.ferrex.android.core.api.ApiResult.NetworkError("Media metadata is unavailable. Check the connection and Retry.")
            if (!current()) { if (collectionActionId == requestId) { collectionActionId = null; collectionActionBusy = false }; return@launch }
            if (result is com.ferrex.android.core.api.ApiResult.Success && result.data !is DetailLoadResult.Missing) {
                val detail = result.data
                if (play) refreshVisibleWatchState(detail) { current() }
                if (!current()) { if (collectionActionId == requestId) { collectionActionId = null; collectionActionBusy = false }; return@launch }
                hydratedDetail = detail
                collectionActionId = null; collectionActionBusy = false; collectionActionRetry = null
                openDetail(detail.route, caller)
                if (play) playResolved(detail)
            } else {
                collectionActionBusy = false
                collectionActionError = if (result is com.ferrex.android.core.api.ApiResult.HttpError && result.code == 404) "This media is unavailable on this server." else "Couldn't load media. Check the connection and Retry."
            }
        }
    }
    val searchVisible = childScreen == TvHomeChild.Search && playbackSession?.activeRoute == null && !modalVisible
    val suggestions = if (searchVisible && directoryVisible) {
        com.ferrex.android.ui.home.rememberCatalogSuggestions(catalogs, searchQuery) { title ->
            if (admittedCollectionAuthority() != null) {
                selectRoot("browse")
                catalogs?.reveal(title)
            }
        }
    } else null
    val openSearchResult: (com.ferrex.android.core.search.SearchDetailTarget) -> Unit = { target ->
        if(childScreen == TvHomeChild.Search && playbackSession?.activeRoute == null && !modalVisible &&
            com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope))
            target.toMediaRouteArgs()?.let { openDetail(it) }
    }
    val controlledSearch = searchPresentationProvider?.invoke(scope, searchQuery, { searchQuery = it }, searchVisible, openSearchResult)
        ?: com.ferrex.android.tv.ui.search.rememberTvSearchPresentation(
            state, scope, searchRepository, imageRepository, imageLoader, searchQuery, { searchQuery = it }, searchVisible,
            viewCurrent = { childScreen == TvHomeChild.Search && playbackSession?.activeRoute == null && !modalVisible &&
                com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) }, onOpen = openSearchResult)
    fun builderCurrent() = builderShown && builderOpen && !modalVisible && playbackSession?.activeRoute == null &&
        nav.collectionFrame() == null && admittedCollectionAuthority() != null &&
        com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope)
    val builder = rememberCollectionBuilderPresentation(
        builderReader, scope, authoringBinding, collectionAuthoringController, collectionSaveController,
        imageRepository, imageLoader, builderCurrent(), state.online, viewCurrent = ::builderCurrent,
        onOpenResult = { target ->
            target.toMediaRouteArgs()?.copy(sourceSurface = com.ferrex.android.core.browse.BrowseSourceSurface.LibraryGrid)
                ?.let { openDetail(it) }
        },
        directoryVisible = builderAvailable && childScreen == TvHomeChild.Collections && inspection == null &&
            playbackSession?.activeRoute == null,
        inspectCollection = { id, title -> builderOpen = false; inspectCollection(id, title) },
        retainedList = builderOwner.listFor,
    )
    val currentDetail = childScreen as? TvHomeChild.Detail
    val currentDetailCouch = currentDetail?.let { shell.details.couch(it.frame) }
    val sidebarBack = remember { FocusRequester() }
    val currentDetailScroll = currentDetail?.let { shell.details.scroll(it.frame) }
    val focus = when(childScreen) { is TvHomeChild.Detail -> null; TvHomeChild.Collections -> if (builderShown) builderFocus else currentCollectionFocus; is TvHomeChild.Grid -> gridFocusRestorer; TvHomeChild.Search -> searchFocusRestorer; TvHomeChild.Channels -> channelFocus; TvHomeChild.Account -> null; null -> homeFocusRestorer }
    onCollectionNavigationObserved?.let { observer ->
        TvCollectionNavigationObservation(when(val c=childScreen) { is TvHomeChild.Detail -> "detail:${c.route.mediaType.routeValue}:${c.route.mediaId}"; TvHomeChild.Grid -> "grid:${selectedTab.name}"; TvHomeChild.Collections -> if(inspection!=null) "gallery:${inspection.collectionId}" else "collections"; TvHomeChild.Search -> "search"; TvHomeChild.Channels -> "channels"; TvHomeChild.Account -> "account"; null -> "home" },
            focus, currentDetailCouch, libraryGridState, currentCollectionGrid, currentDetailScroll, appliedBrowseQuery.identityKey,
            if (modalVisible) modalFocus else "", observer)
    }
    // The signed-in app follows the rows choice (live while the preview adjusts it); Home stays at the
    // display density inside homeStage. The player is not scaled yet.
    val sharing = remember(collectionSaveController, collectionState.authority) {
        collectionState.authority?.let { collectionSaveController?.sharingSession(it) }
    }
    androidx.compose.runtime.CompositionLocalProvider(
        com.ferrex.android.ui.sharing.LocalSharingSession provides sharing,
        com.ferrex.android.ui.components.LocalImageDelivery provides visibleImageState.delivery,
    ) {
    TvUiScaled(homeRowsAdjust?.shown ?: homeRows) {
    com.ferrex.android.ui.artwork.ArtworkHost(artworkController, imageResolutions, imageLoader, artworkDemand, remote = true) {
    SelectedBackgroundHost(enabled = childScreen == null || childScreen is TvHomeChild.Grid || childScreen == TvHomeChild.Collections ||
        homeRowsAdjust != null) {
    Box(Modifier.fillMaxSize().cancelTvFocusEntryOnNavigation(focus)) {
    // A stored stack is admitted only after its reads (I5); until then nothing on the shell can be
    // pressed, so no tap abandons it, as on the phone.
    if (nav.restore == com.ferrex.presentation.core.RestoreState.RESOLVING) {
        TvLoadingScreen()
        return@Box
    }
    val creditHost = connections?.takeIf { childScreen is TvHomeChild.Detail }?.let { entry ->
        DetailCreditHost(entry, { nav.openDetail(connectionCaller, it) })
    }
    CompositionLocalProvider(LocalTvFocusAllowed provides !modalVisible, LocalDetailCreditHost provides creditHost) {
    val rootDestination = when (childScreen) { TvHomeChild.Collections -> "collections"; TvHomeChild.Search -> "search"; TvHomeChild.Channels -> "channels"; TvHomeChild.Account -> "account"; is TvHomeChild.Grid -> "browse"
        // A details page belongs to the destination it was opened under.
        is TvHomeChild.Detail -> when (nav.view.top.destination) { NavDestination.LIBRARIES -> "browse"; NavDestination.COLLECTIONS -> "collections"
            NavDestination.SEARCH -> "search"; NavDestination.CHANNELS -> "channels"; else -> "home" }
        else -> "home" }
    TvNavigationShell(rootDestination, inspection?.title ?: when(rootDestination) { "collections" -> if (builderShown) "Build a collection" else "Collections"; "browse" -> "Browse"; "search" -> "Search"; "channels" -> channelPresentation?.board?.board?.title ?: "Channels"; "account" -> if (homeRowsAdjust != null) "Display size" else "Account & Server"; else -> "Home" },
        enabled = true, modalVisible = modalVisible,
        headerFocus = headerFocus, onDestination = ::selectRoot,
        onConnections = connections?.takeIf { childScreen == TvHomeChild.Collections && it.source != null }?.let { it::open },
        back = if (builderShown || childScreen is TvHomeChild.Detail || nav.collectionFrame() != null)
            TvSidebarBack(if (builderShown) "Back to Collections" else detailBackLabel(), sidebarBack) { handleBack(BackSource.EXPLICIT) } else null,
        visit = nav.view.top.id.takeIf { childScreen is TvHomeChild.Detail },
        onRefresh = if(!builderShown && childScreen == TvHomeChild.Collections && inspection == null) ({ collectionSaveController?.loadDirectory() }) else null,
        onDiagnostics = onOpenDiagnostics, onNavigationInterrupted = { browsePlayRequest = null }, channelsEnabled = channelFeature != null,
        modernTypography = builderShown || childScreen == TvHomeChild.Search || childScreen == TvHomeChild.Channels,
        onWatchParty = watchParty?.let { it::openDevices },
        homeFocusRestorer = homeFocusRestorer) { rootPadding ->
    // Home and its rows preview: the same stage, each with its own place and focus.
    val homeStage: @Composable (Int, TvFocusRestorer, androidx.compose.foundation.ScrollState,
        MutableMap<String, androidx.compose.foundation.lazy.LazyListState>, (() -> Boolean)?) -> Unit =
        { rows, focus, scroll, rails, focusHeader -> TvUnscaled { TvHomeContent(
                state = state,
                repositoryState = repositoryState,
                homeFeature = homeFeature,
                placedLibraries = catalogs,
                onPlacedTitle = { title, play ->
                    if (catalogs != null && !modalVisible && !playerVisible &&
                        com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) &&
                        catalogs.screen.browseLibraries.any { it.id == title.target.library && !it.isPrivate }
                    ) {
                        selectRoot("browse")
                        catalogs.reveal(title, play)
                    }
                },
                movieLibraryInfos = movieLibraryInfos,
                seriesLibraryInfos = seriesLibraryInfos,
                movieLibraries = movieLibraries,
                seriesLibraries = seriesLibraries,
                selectedTab = selectedTab,
                onSelectedTab = { selectedTab = it },
                selectedMovieLibraryId = selectedMovieLibraryId,
                selectedSeriesLibraryId = selectedSeriesLibraryId,
                selectedMovieInfo = selectedMovieInfo,
                selectedSeriesInfo = selectedSeriesInfo,
                onSelectedMovieLibrary = { browsePlayRequest = null; selectedMovieLibraryId = it },
                onSelectedSeriesLibrary = { browsePlayRequest = null; selectedSeriesLibraryId = it },
                imageResolutions = imageResolutions,
                imageLoader = imageLoader,
                scope = scope,
                focusRestorer = focus,
                searchAvailable = searchRepository != null,
                playbackNotice = playbackNotice,
                connectionStatus = homeConnectionUi,
                onRetryContinueWatching = { coroutineScope.launch { homeController?.load()?.await() } },
                onRetryConnection = onRetryConnection,
                onOpenSearch = { nav.selectDestination(NavDestination.SEARCH) },
                onOpenCollections = if (collectionSaveController != null) { { if (admittedCollectionAuthority() != null) { collectionSaveController.loadDirectory(); nav.selectDestination(NavDestination.COLLECTIONS) } } } else null,
                onOpenGrid = {
                    selectedTab = it
                    nav.selectDestination(NavDestination.LIBRARIES)
                },
                onOpenDetail = { openDetail(it) },
                onSelectHome = homeActions.onDetails,
                homeActions = homeActions,
                channelRows = homeChannelRows,
                scrollState = scroll,
                railStates = rails,
                homeHeaderKeys = tvHomeHeaderKeys(channelFeature != null, watchParty != null),
                onFocusHeader = focusHeader,
                onRetryLibraries = { syncSelectedLibrary(selectedTab) },
                onSyncSelected = { syncSelectedLibrary(selectedTab) },
                onClearSelected = {
                    val libraryId = when (selectedTab) {
                        HomeLibraryTab.Movies -> selectedMovieInfo?.id
                        HomeLibraryTab.Series -> selectedSeriesInfo?.id
                    } ?: return@TvHomeContent
                    libraryRepository?.clearSelectedCache(scope, libraryId)
                },
                onClearAll = { libraryRepository?.clearAllCache(scope) },
                onSignOut = onSignOut,
                onChangeServer = onChangeServer,
                onResetConnection = onResetConnection,
                onOpenDiagnostics = onOpenDiagnostics,
                contentPadding = rootPadding,
                rows = rows,
        ) } }
    when (val screen = childScreen) {
        TvHomeChild.Account -> TvHomeRowsHost(homeRows, homeRowsAdjust, onAdjust = { homeRowsAdjust = it }, onKeep = { kept ->
            homeRows = kept
            coroutineScope.launch(Dispatchers.IO) { runCatching { homeRowsStore.write(kept) } }
        }, home = { rows ->
            // The preview starts at the top of Home with its own place and focus, leaving Home's own untouched.
            homeStage(rows, rememberTvFocusRestorer("${TvHomeFocusPolicy.SCREEN_HOME}-rows-preview"),
                androidx.compose.foundation.rememberScrollState(), rememberTvHomeRailStates(scope), null)
        }) { focusActions, openPreview -> TvAccountServerScreen(rootPadding, state.view.status.short,
            onRetryConnection, { accountCacheAction(TvAccountCacheAction.Refresh) },
            { accountCacheAction(TvAccountCacheAction.ClearSelected) }, { accountCacheAction(TvAccountCacheAction.ClearAll) },
            onSignOut,onChangeServer,onResetConnection,onOpenDiagnostics,{ handleBack(BackSource.EXPLICIT) }, requiresPinSetup = state.requiresPinSetup,
            selectedLibraryName = accountLibrary?.name, cacheStatus = accountCacheFeedback.visibleStatus(currentAccountCacheContext()),
            adminTransport = adminTransport, preferenceIdentity = com.ferrex.android.core.admin.AdminIdentity(state.serverUrl, state.user.id, state.sessionKey),
            homeRows = homeRows, onAdjustHomeRows = openPreview, focusActions = focusActions,
            storyOnline = state.online) }
        TvHomeChild.Collections -> if (builderShown) {
            TvCollectionBuilder(builder, builderFocus, rootPadding) { handleBack(BackSource.EXPLICIT) }
        } else collectionSaveController?.let { controller -> TvCollectionsScreen(collectionState,controller,imageResolutions,imageLoader,scope,currentCollectionFocus,currentCollectionGrid,
            onInspect=::inspectCollection,onMemberOccurrence={ resolveCollectionMember(it,false) },onBack={ handleBack(BackSource.EXPLICIT) },
            cardForMember=cachedBrowse::cardForMember, contentPadding=rootPadding,wide=collectionMode==CollectionViewMode.Wide,onWideChanged={changeCollectionLayout(if(it) CollectionViewMode.Wide else CollectionViewMode.Posters)},
            builderLabel = builder.builderLabel, builderSummary = builder.builderSummary,
            onBuild = if (builderAvailable) ({
                if (admittedCollectionAuthority() == collectionState.authority && !modalVisible) builderOpen = true
            }) else null,
            onConnections = connections?.takeIf { it.source != null && inspection != null }?.let { links ->
                {
                    val live = controller.state.value.inspection
                    if (live != null && inspection != null && live.id == inspection.id && live.collectionId == inspection.collectionId &&
                        admittedCollectionAuthority() != null && !modalVisible) links.open()
                }
            },
            directoryPreview=collectionState.preview,directoryList=collectionDirectoryList,directoryRestorer=directoryFocus,
            onPreview={id,_ -> if(admittedCollectionAuthority()!=null && childScreen==TvHomeChild.Collections) controller.preview(id)},
            memberPresentation=cachedBrowse::presentation,onPlayOccurrence={resolveCollectionMember(it,true)},showHeader=false) }
        TvHomeChild.Channels -> channelPresentation?.let { p -> com.ferrex.android.tv.ui.channels.TvChannelsScreen(p,
            channelFocus, imageResolutions, imageLoader, scope, onBack={
                if (channelFeature?.feature?.currentFence() == p.model.fence) handleBack(BackSource.EXPLICIT)
            },contentPadding=rootPadding,showHeader=false,directoryList=channelDirectoryList,
            forecastList=channelForecastList,directoryAutoFocus=true,currentScroll=channelCurrentScroll,
            broadcast = connectedPlayback?.broadcast,
            playRecording = play@{ media, fromStart, valid ->
                val authority = collectionAuthority ?: return@play false
                val caller = nav.caller
                fun current() = valid() && nav.isCurrent(caller) && childScreen == TvHomeChild.Channels &&
                    connections?.visible != true && com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope)
                val detail = com.ferrex.android.core.browse.resolveCatalogViewing(
                    collectionOccurrenceResolver, authority, media.reference, media.library, media.file, ::current
                ) ?: return@play false
                refreshVisibleWatchState(detail, ::current)
                if (!current()) return@play false
                playResolved(detail, fromStart = fromStart)
                true
            },
            repository = repositoryState, editorDemand = { channelEditorKeys = it }, syncLibrary = { id ->
                val binding = p.model.fence?.binding
                if (p.management?.active() == true && binding != null && id in binding.route.permittedLibraries) {
                    repositoryState?.libraries?.singleOrNull { it.id == id }?.let { library ->
                        coroutineScope.launch { if (p.management.active()) syncLibrary(library) }
                    }
                }
            }) }
        TvHomeChild.Search -> com.ferrex.android.tv.ui.search.TvSearchPanel(
            com.ferrex.android.tv.ui.search.tvSearchPresentation(controlledSearch),searchFocusRestorer,
            suggestions = suggestions,
            onDiagnostics=onOpenDiagnostics,contentPadding=rootPadding,showHeader=false)
        TvHomeChild.Grid -> {
            var personalLayout by remember(personal) { mutableStateOf<BrowseViewMode?>(null) }
            val personalFocus = remember(personal, personalFolder) { TvFocusRestorer("personal-videos") }
            TvLibraryGridScreen(
                personal = personal,
                tab = selectedTab,
                selectedMovieInfo = selectedMovieInfo,
                selectedSeriesInfo = selectedSeriesInfo,
                movieLibraryInfos = movieLibraryInfos,
                seriesLibraryInfos = seriesLibraryInfos,
                selectedMovieLibraryId = selectedMovieLibraryId,
                selectedSeriesLibraryId = selectedSeriesLibraryId,
                cachedMovieLibraryIds = movieLibraries.map { it.library.id }.toSet(),
                cachedSeriesLibraryIds = seriesLibraries.map { it.library.id }.toSet(),
                onSelectedMovieLibrary = { browsePlayRequest = null; selectedMovieLibraryId = it },
                onSelectedSeriesLibrary = { browsePlayRequest = null; selectedSeriesLibraryId = it },
                onSelectedTab = {
                    browsePlayRequest = null
                    selectedTab = it
                },
                browseQuery = browsePresentation,
                indexedMovieCards = indexedMovieCards,
                selectedSeriesCards = selectedSeriesCards,
                fullMovieCount = selectedMovieLibrary?.accessor?.movieCount ?: 0,
                fullSeriesCount = selectedSeriesLibrary?.accessor?.seriesReferenceCount ?: 0,
                imageResolutions = imageResolutions,
                imageLoader = imageLoader,
                scope = scope,
                focusRestorer = if (personalFolder != null) personalFocus else gridFocusRestorer,
                gridState = libraryGridState,
                onSelect = { card -> if (browseCardCurrent(card)) openBrowseDetail(card, selectedTab) },
                onConnections = connections?.takeIf { it.source == null }?.let { links ->
                    { card -> if (browseCardCurrent(card)) {
                        browsePlayRequest = null
                        links.openPoster(card.route, card.imageKey, card.backdropKey)
                    } }
                },
                viewMode = if (personalFolder != null) personalLayout ?: browseMode else browseMode,
                onViewModeChanged = { if (personalFolder != null) personalLayout = it else changeBrowseLayout(it) },
                onNavigationInterrupted = { browsePlayRequest = null },
                presentation = { cachedBrowse.presentation(it, queryOwner.summaries.cards) },
                onPlay = if (playbackSession != null && watchRepository != null) ::playBrowse else null,
                playable = { browsePlayAction(it) != null }, playLabel = { browsePlayAction(it)?.label ?: "Play" },
                libraryFreshness = when (selectedTab) {
                    HomeLibraryTab.Movies -> selectedMovieFreshness
                    HomeLibraryTab.Series -> selectedSeriesFreshness
                },
                retryAllLabel = LibraryBrowseModels.retryAllTargetPlan(selectedTab, repositoryState?.libraries.orEmpty()).label,
                onSyncSelected = {
                    if (selectedTab == HomeLibraryTab.Movies) syncSelectedLibrary(selectedTab)
                    else coroutineScope.launch { if (browseViewCurrent()) queryOwner.controls?.refreshApplied() }
                },
                onRetryAll = { retryAllLibrariesForTab(selectedTab) },
                onClearSelected = {
                    val libraryId = when (selectedTab) {
                        HomeLibraryTab.Movies -> selectedMovieInfo?.id
                        HomeLibraryTab.Series -> selectedSeriesInfo?.id
                    } ?: return@TvLibraryGridScreen
                    libraryRepository?.clearSelectedCache(scope, libraryId)
                },
                onClearAll = { libraryRepository?.clearAllCache(scope) },
                onChangeServer = onChangeServer,
                onResetConnection = onResetConnection,
                onOpenDiagnostics = onOpenDiagnostics,
                contentPadding = rootPadding,
            )
            if (personal != null) com.ferrex.android.ui.home.PersonalPlayback(personal, connectedPlayback?.remote)
        }
        is TvHomeChild.Detail -> TvMediaDetailScreen(
            detailResult = detailResult,
            restoreFocus = !detailLoading,
            onConnections = connections?.takeIf { it.source != null }?.let { it::open },
            onSave = if (collectionSaveController != null && CollectionMediaId.saveTarget(screen.route) != null) { { saveDetail(screen) } } else null,
            follow = detailFollow,
            watchLoading = detailWatchLoading,
            playsFrom = playsFrom,
            retainedCouch = currentDetailCouch,
            onLeaveToSidebar = { runCatching { sidebarBack.requestFocus() } },
            retainedScrollState = currentDetailScroll,
            retainedRailStates = shell.details.rails(screen.frame),
            watchState = watchState,
            libraryFreshness = repositoryState?.takeIf { it.selectedLibraryId == screen.route.libraryId }?.freshness ?: LibraryFreshness.Empty,
            imageResolutions = imageResolutions,
            imageLoader = imageLoader,
            scope = scope,
            playbackNotice = playbackNotice,
            connectionStatus = detailConnectionUi,
            onBack = { handleBack(BackSource.EXPLICIT) },
            onRetryConnection = onRetryConnection,
            onRetryCacheSync = { if (needsDetailHydration) { detailHydrationFailed = false; detailHydrationRetry++ } else retryDetailCacheSync(screen.route) },
            onClearSelectedCache = { screen.route.libraryId?.let { libraryRepository?.clearSelectedCache(scope, it) } },
            onClearAllCache = { libraryRepository?.clearAllCache(scope) },
            onChangeServer = onChangeServer,
            onResetConnection = onResetConnection,
            onRetryWatch = { retryDetailWatch(detailResult) },
            onClearProgress = { mediaId -> runNetworkAction { watchRepository?.clearProgress(mediaId) } },
            onMarkMovieWatched = { mediaId, watched -> runNetworkAction { watchRepository?.markMovieWatched(mediaId, watched) } },
            onMarkEpisodeWatched = { mediaId, watched -> runNetworkAction { watchRepository?.markEpisodeWatched(mediaId, watched) } },
            onMarkSeriesWatched = { _, _ -> },
            bulkWatchAvailable = bulkWatchAvailable,
            onBulkWatch = { target,watched -> coroutineScope.launch { watchRepository?.bulkWatch?.request(target,watched) {com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope)} } },
            manualWatch = detailManualWatch,
            onManualWatch = { original -> coroutineScope.launch {
                if (nav.isCurrent(watchDetailVisit) && com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope)) {
                    val outcome = original().await()
                    if (nav.isCurrent(watchDetailVisit)) playbackNotice = when (outcome) {
                        is com.ferrex.android.core.watch.ManualWatchOutcome.Committed -> null
                        is com.ferrex.android.core.watch.ManualWatchOutcome.Rejected -> outcome.message
                        is com.ferrex.android.core.watch.ManualWatchOutcome.RecoveryRequired -> outcome.message
                        is com.ferrex.android.core.watch.ManualWatchOutcome.Unavailable -> outcome.message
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
                        nav.isCurrent(watchDetailVisit) && playbackSession?.activeRoute == null &&
                            connections?.visible != true && soloStory() &&
                            com.ferrex.android.core.contentaccess.ContentAccessAuthority.snapshot(scope)?.storyTools == true
                    },
                    play = { route, prior -> launchPlayback(route, recovered = true, prior = prior) },
                )
            } else null,
            onOpenDetail = { openDetail(it) },
            onOpenDiagnostics = onOpenDiagnostics,
        )
        null -> homeStage(homeRows, homeFocusRestorer, homeStageScroll, homeRailStates) {
            runCatching { headerFocus.requestFocus(); true }.getOrDefault(false)
        }
    }
    }
    }
    }
    }
    com.ferrex.android.ui.home.MusicPlaybackBar()
    com.ferrex.android.ui.watch.BulkWatchDialog(watchRepository?.bulkWatch, {com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope)})
    if (collectionActionId != null) {
        val dismissAction = { collectionActionId = null; collectionActionBusy = false; collectionActionError = null; collectionActionRetry = null }
        TvScaledDialog(onDismissRequest = dismissAction) {
            Surface(color = ModernBrowseTheme.Drawer, contentColor = ModernBrowseTheme.Text) {
                TvActionPanel(buildList {
                    if (!collectionActionBusy) add(TvActionPanelAction("retry", "Retry", TvActionRole.Retry) { collectionActionRetry?.invoke() })
                    add(TvActionPanelAction("close", if(collectionActionBusy) "Cancel" else "Close", TvActionRole.Back, onSelect=dismissAction))
                }, Modifier.padding(20.dp), title=if(collectionActionBusy) "Opening media" else "Couldn't open media",supportingText=collectionActionError,
                    presentation=TvControlPresentation.Compact)
            }
        }
    }
    collectionSaveController?.let { controller ->
        TvCollectionSaveOverlay(collectionState,controller,collectionCards,imageResolutions,imageLoader,scope,onInspect={inspectCollection(it.collectionId,it.title)},onDismissed={},onFocusObserved={modalFocus=it},
            viewCurrent={ playbackSession?.activeRoute == null &&
                com.ferrex.android.core.contentaccess.ContentAccessAuthority.isCurrent(scope) &&
                admittedCollectionAuthority() == collectionState.authority })
        com.ferrex.android.ui.collections.CollectionSaveNoticeHost(controller,
            enabled = playbackSession?.activeRoute == null && !modalVisible, tv = true)
    }
    }
    }
    }
    }
    }
}

/**
 * Debug QA navigation journal (scripts/collection-save-qa.py parses it positionally by '|').
 *
 * The focus, grid scroll and detail scroll reads happen here, so a scrolled frame or a D-pad
 * move recomposes only this leaf instead of the whole TvHomeScreen root. It is never skipped:
 * like the former root SideEffect, it reports again on every root recomposition, so the QA
 * journal still records collection state that changes without a navigation change.
 */
@Composable
@androidx.compose.runtime.NonSkippableComposable
private fun TvCollectionNavigationObservation(
    destination: String,
    focus: TvFocusRestorer?,
    detail: com.ferrex.android.tv.ui.detail.TvCouchPage?,
    libraryGrid: LazyGridState,
    collectionGrid: LazyGridState,
    detailScroll: ScrollState?,
    queryIdentity: String,
    modalFocus: String,
    onObserved: (String) -> Unit,
) {
    val target = focus?.state?.lastTarget(focus.screen)
    // Read in composition, so a move on a details page is observed like one in a grid.
    val row = detail?.view?.let { detail.focusKey() }
    val navigation = listOf(destination,
        row?.substringBefore('|') ?: target?.surface.orEmpty(),row?.substringAfter('|') ?: target?.item.orEmpty(),"${libraryGrid.firstVisibleItemIndex},${libraryGrid.firstVisibleItemScrollOffset}","${collectionGrid.firstVisibleItemIndex},${collectionGrid.firstVisibleItemScrollOffset}","${detailScroll?.value ?: 0}",queryIdentity,"query-v1",modalFocus).joinToString("|")
    SideEffect { onObserved(navigation) }
}

/** Save UI visit admission only; live controls/transport still authorize every action. */
internal fun tvBrowseEditorVisitSaver(authority: String) =
    androidx.compose.runtime.saveable.Saver<TvBrowseEditorVisit?, android.os.Bundle>(save = { visit ->
        visit?.binding?.let { binding -> android.os.Bundle().apply {
            putString("authority", authority); putString("visit", visit.key)
            putString("library", visit.libraryId); putString("tab", visit.tab.name)
            putString("identity", kotlinx.serialization.json.Json.encodeToString(
                com.ferrex.android.navigation.RouteRestoreIdentity.serializer(), binding.route.identity))
            putString("session", binding.route.sessionKey); putString("grant", binding.route.grantKey)
            putLong("epoch", binding.route.epoch); putLong("policy", binding.policy); putLong("corpus", binding.corpus)
            putStringArrayList("libraries", ArrayList(binding.route.permittedLibraries.sorted()))
        } }
    }, restore = { saved -> runCatching {
        if (saved.getString("authority") != authority) return@runCatching null
        val identity = kotlinx.serialization.json.Json.decodeFromString(
            com.ferrex.android.navigation.RouteRestoreIdentity.serializer(), saved.getString("identity") ?: return@runCatching null)
        if (!identity.valid()) return@runCatching null
        val session = saved.getString("session")?.takeIf { it.isNotBlank() } ?: return@runCatching null
        val grant = saved.getString("grant")?.takeIf { it.isNotBlank() } ?: return@runCatching null
        val libraries = saved.getStringArrayList("libraries")?.toSet() ?: return@runCatching null
        val library = saved.getString("library")?.takeIf { it in libraries } ?: return@runCatching null
        val key = saved.getString("visit")?.takeIf { it.isNotBlank() } ?: return@runCatching null
        val tab = HomeLibraryTab.entries.firstOrNull { it.name == saved.getString("tab") } ?: return@runCatching null
        val route = com.ferrex.android.navigation.RouteRestoreBinding(identity, session, grant, saved.getLong("epoch"), libraries)
        TvBrowseEditorVisit(key, com.ferrex.android.core.browse.LibraryIndexBinding(route,
            saved.getLong("policy"), saved.getLong("corpus")), library, tab)
    }.getOrNull() })

internal fun TvBrowseEditorVisit.matches(binding: com.ferrex.android.core.browse.LibraryIndexBinding?,
    libraryId: String?, tab: HomeLibraryTab): Boolean = this.binding == binding && this.libraryId == libraryId && this.tab == tab

private fun android.content.Context.tvAccountActivity(): android.app.Activity? = when (this) {
    is android.app.Activity -> this
    is android.content.ContextWrapper -> baseContext?.takeIf { it !== this }?.tvAccountActivity()
    else -> null
}
