package com.ferrex.android.tv.ui

import com.ferrex.android.core.appearance.SelectedBackgroundHost

import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue


import androidx.compose.runtime.key
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.lazy.grid.LazyGridState
import com.ferrex.android.core.collections.*
import com.ferrex.android.tv.ui.foundation.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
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
import androidx.compose.ui.window.Dialog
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
import com.ferrex.android.core.browse.CollectionLayoutRetention
import com.ferrex.android.core.mediaart.MediaRailIdentityResolver
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.detail.DetailPageMapper
import com.ferrex.android.core.detail.DetailPageActionKind
import com.ferrex.android.core.auth.AuthConnectionHealth
import com.ferrex.android.core.auth.AuthenticatedConnectionSurface
import com.ferrex.android.core.auth.ConnectionRecoveryRefreshGate
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.auth.connectionRecoveryUi
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.HomeBackdropModels
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.LibraryBrowseModels
import com.ferrex.android.core.browse.LibraryIndexResult
import com.ferrex.android.core.browse.LibraryIndexTransport
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.browse.MovieFilterMode
import com.ferrex.android.core.browse.MovieSortMode
import com.ferrex.android.core.detail.DetailCache
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.image.FerrexImagePipeline
import com.ferrex.android.core.image.ImageRepository
import com.ferrex.android.core.image.VisibleImageRequestPlanner
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.core.library.LibraryRepository
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.playback.PlaybackLaunchDecision
import com.ferrex.android.core.playback.PlaybackLaunchPolicy
import com.ferrex.android.core.playback.PlaybackProgressReporter
import com.ferrex.android.core.playback.PlaybackResumeProgressProvider
import com.ferrex.android.core.playback.PlaybackRoutePersistence
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.playback.PlaybackStreamUrlFactory
import com.ferrex.android.core.playback.PlaybackTicketTransport
import com.ferrex.android.core.search.MediaSearchRepository
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.core.tvfocus.TvHomeFocusPolicy
import com.ferrex.android.core.tvfocus.TvSearchFocusPolicy
import com.ferrex.android.core.watch.ContinueWatchingRepository
import com.ferrex.android.core.watch.ContinueWatchingState
import com.ferrex.android.core.watch.WatchRepository
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.core.watch.WatchStateInvalidationBus
import com.ferrex.android.tv.ui.foundation.rememberTvFocusRestorer
import com.ferrex.android.ui.components.rememberScopedImageLoader
import com.ferrex.android.ui.components.rememberVisibleImageResolutionState
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.Dispatchers
import com.ferrex.android.core.home.*
import okhttp3.OkHttpClient

private data class TvCollectionLayoutState(val focus: TvFocusRestorer, val grid: LazyGridState)

@Composable
internal fun TvHomeScreen(
    state: SessionState.Authenticated,
    layoutPreferences: com.ferrex.android.core.browse.LayoutPreferenceRepository? = null,
    libraryRepository: LibraryRepository? = null,
    libraryIndexTransport: LibraryIndexTransport? = null,
    imageRepository: ImageRepository? = null,
    imagePipeline: FerrexImagePipeline? = null,
    searchRepository: MediaSearchRepository? = null,
    homeController: com.ferrex.android.core.home.HomeController? = null,
    continueWatchingRepository: ContinueWatchingRepository? = null,
    watchRepository: WatchRepository? = null,
    watchStateInvalidationBus: WatchStateInvalidationBus? = null,
    playbackSession: com.ferrex.android.ui.player.PlaybackSessionViewModel? = null,
    playbackTicketTransport: PlaybackTicketTransport? = null,
    playbackStreamUrlFactory: PlaybackStreamUrlFactory? = null,
    playbackProgressReporter: PlaybackProgressReporter? = null,
    playbackResumeProgressProvider: PlaybackResumeProgressProvider? = null,
    streamingHttpClient: OkHttpClient? = null,
    onSignOut: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onRetryConnection: () -> Unit,
    onPlaybackSessionInvalidated: () -> Unit = {},
    onOpenDiagnostics: () -> Unit = {},
    collectionSaveController: CollectionSaveController? = null,
    collectionOccurrenceResolver: com.ferrex.android.core.collections.CollectionOccurrenceResolver? = null,
    onCollectionNavigationObserved: (String) -> Unit = {},
) {
    key(state.serverUrl, state.user.id, state.sessionKey) {
    val scope = remember(state.serverUrl, state.user.id) { ServerCacheScope.from(state.serverUrl, state.user.id) }
    val emptyRepositoryState = remember { mutableStateOf<LibraryRepositoryState?>(null) }
    val repositoryState by libraryRepository?.state?.collectAsState() ?: emptyRepositoryState
    val browseBackdropSize = BackdropImageSize.forWidth(maxOf(200f, (LocalConfiguration.current.screenWidthDp - 96) / 3f) * LocalDensity.current.density)
    val emptyHomeState = remember { mutableStateOf(HomeState(status = HomeStatus.Unsupported)) }
    val observedHomeState by homeController?.state?.collectAsState() ?: emptyHomeState
    val homeFeature = remember(observedHomeState, repositoryState, state, browseBackdropSize) {
        HomeFeatureState.project(homeController, state, repositoryState, browseBackdropSize)
    }
    val emptyWatchState = remember { mutableStateOf(WatchRepositoryState()) }
    val watchState by watchRepository?.state?.collectAsState() ?: emptyWatchState
    val coroutineScope = rememberCoroutineScope()
    val emptyCollectionState = remember { mutableStateOf(CollectionSaveState()) }
    val observedCollectionState by collectionSaveController?.state?.collectAsState() ?: emptyCollectionState
    val collectionAuthority = CollectionAuthority.fromVerifiedSession(state.serverUrl,state.user.id,state.sessionKey)
    val collectionState = observedCollectionState.takeIf { collectionAuthority != null && it.authority == collectionAuthority } ?: CollectionSaveState()
    var collectionActionId by remember { mutableStateOf<String?>(null) }
    var collectionActionBusy by remember { mutableStateOf(false) }
    var collectionActionError by remember { mutableStateOf<String?>(null) }
    var collectionActionRetry by remember { mutableStateOf<(() -> Unit)?>(null) }
    var hydratedDetail by remember { mutableStateOf<DetailLoadResult?>(null) }
    val modalVisible = collectionState.chooser != null || collectionState.visibleOperation != null || collectionActionId != null
    val headerFocus = remember { FocusRequester() }
    val emptyLayoutState = remember { mutableStateOf(com.ferrex.android.core.browse.LayoutPreferenceState()) }
    val layoutPreferenceState by layoutPreferences?.state?.collectAsState() ?: emptyLayoutState
    var collectionDirectoryVisit by rememberSaveable(collectionAuthority) { mutableStateOf(java.util.UUID.randomUUID().toString()) }
    var collectionVisitModes by rememberSaveable(collectionAuthority) { mutableStateOf(hashMapOf<String, String>()) }
    var savedLayoutAdmission by rememberSaveable { mutableStateOf(arrayListOf<String?>()) }
    val layoutAdmission = arrayListOf(state.serverUrl, state.user.id, state.sessionKey, state.loginGeneration,
        collectionAuthority?.contentAccessKey, collectionAuthority?.contentAccessEpoch?.toString())
    var modalFocus by remember { mutableStateOf("") }
    val inspectionOrigins = remember(collectionAuthority) { mutableMapOf<String,TvHomeChild?>() }
    val collectionLayouts = remember(collectionAuthority) { CollectionLayoutRetention<TvCollectionLayoutState>(collectionAuthority) }
    val detailFocus = remember { mutableMapOf<String,TvFocusRestorer>() }
    val detailScroll = remember { mutableMapOf<String,ScrollState>() }
    val directoryFocus = rememberTvFocusRestorer("collection-directory")
    val routePersistenceScope = remember(state.serverUrl, state.user.id) {
        PlaybackRoutePersistence.scopeKey(state.serverUrl, state.user.id)
    }
    val homeFocusRestorer = rememberTvFocusRestorer(TvHomeFocusPolicy.SCREEN_HOME)
    val searchFocusRestorer = rememberTvFocusRestorer(TvSearchFocusPolicy.SCREEN_SEARCH)


    var childScreen by remember {
        val source = playbackSession?.activeRoute?.sourceDetailRoute?.let(com.ferrex.android.core.playback.MediaRoutePersistence::decodeRouteString)
        val caller = when (playbackSession?.returnSurface) {
            com.ferrex.android.ui.player.PlaybackReturnSurface.Search -> TvReturnTarget.Search
            com.ferrex.android.ui.player.PlaybackReturnSurface.Collections -> TvReturnTarget.Collections
            com.ferrex.android.ui.player.PlaybackReturnSurface.Movies -> TvReturnTarget.Grid(HomeLibraryTab.Movies)
            com.ferrex.android.ui.player.PlaybackReturnSurface.Series -> TvReturnTarget.Grid(HomeLibraryTab.Series)
            else -> TvReturnTarget.Home
        }
        mutableStateOf<TvHomeChild?>(source?.let { TvHomeChild.Detail(it, caller) })
    }
    var searchQuery by rememberSaveable(scope.directoryName) { mutableStateOf("") }
    var selectedTab by rememberSaveable { mutableStateOf(HomeLibraryTab.Movies) }
    var selectedMovieLibraryId by rememberSaveable { mutableStateOf<String?>(null) }
    var selectedSeriesLibraryId by rememberSaveable { mutableStateOf<String?>(null) }
    var movieSort by rememberSaveable { mutableStateOf(MovieSortMode.TitleAsc) }
    var movieFilter by rememberSaveable { mutableStateOf(MovieFilterMode.All) }
    var pendingMovieIndexState by remember { mutableStateOf<MovieIndexUiState>(MovieIndexUiState.Idle) }
    val indexAuthority by com.ferrex.android.core.contentaccess.ContentAccessAuthority.state.collectAsState()
    val indexBinding = com.ferrex.android.core.browse.LibraryIndexBinding.current(state, indexAuthority)
    val indexCacheCurrent = indexBinding?.matchesCache(repositoryState?.scope) == true
    val indexController = remember(libraryIndexTransport, state.sessionKey) {
        libraryIndexTransport?.let { com.ferrex.android.core.browse.LibraryIndexController(it) }
    }
    androidx.compose.runtime.DisposableEffect(indexController) {
        onDispose { indexController?.close() }
    }
    val activePlaybackContract = playbackSession?.activeRoute
    val playbackLaunchId = playbackSession?.launchId
    var playbackNotice by remember { mutableStateOf<String?>(null) }
    var homePlayRequest by remember(scope.directoryName) { mutableStateOf<String?>(null) }
    val homeConnectionUi = state.connectionRecoveryUi(AuthenticatedConnectionSurface.Home)
    val detailConnectionUi = state.connectionRecoveryUi(AuthenticatedConnectionSurface.Detail)
    val recoveryRefreshGate = remember(scope.directoryName) { ConnectionRecoveryRefreshGate(state.connectionHealth) }

    LaunchedEffect(libraryRepository, scope) {
        libraryRepository?.refreshLibraries(scope)
    }
    val homeVisible = childScreen == null
    LaunchedEffect(homeController, state.sessionKey, homeVisible, homeFeature.status == HomeStatus.Unbound) {
        if (homeVisible && homeFeature.status !in listOf(HomeStatus.Unbound, HomeStatus.Loading)) homeController?.load()?.await()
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

    LaunchedEffect(libraryRepository, scope.directoryName, childScreen, selectedSeriesInfo?.id) {
        if ((childScreen as? TvHomeChild.Grid)?.tab == HomeLibraryTab.Series) {
            selectedSeriesInfo?.let { library ->
                libraryRepository?.syncSeriesLibrary(scope, library, repositoryState?.libraries.orEmpty())
            }
        }
    }

    LaunchedEffect(selectedTab, selectedMovieLibrary, movieSort, movieFilter, indexController, indexBinding, indexCacheCurrent, state.connectionHealth, browseBackdropSize) {
        indexController?.invalidate()
        if (selectedTab != HomeLibraryTab.Movies || selectedMovieLibrary == null) {
            pendingMovieIndexState = MovieIndexUiState.Idle
            return@LaunchedEffect
        }
        if (state.connectionHealth != AuthConnectionHealth.Online || indexBinding == null || !indexCacheCurrent) {
            pendingMovieIndexState = MovieIndexUiState.Unavailable("Movie sorting and filters are pending a current connection and grant; showing cached order without applying the requested controls.")
            return@LaunchedEffect
        }
        if (indexController == null) {
            pendingMovieIndexState = MovieIndexUiState.Unsupported("Movie sorting and filters are unavailable in this build")
            return@LaunchedEffect
        }
        pendingMovieIndexState = MovieIndexUiState.Loading
        val result = indexController.load(indexBinding, selectedMovieLibrary, movieSort, movieFilter, browseBackdropSize)
        if (result != null) pendingMovieIndexState = when (result) {
            is LibraryIndexResult.Success -> MovieIndexUiState.Applied(result.value)
            is LibraryIndexResult.Unsupported -> MovieIndexUiState.Unsupported(result.message)
            is LibraryIndexResult.Failure -> MovieIndexUiState.Error(result.message)
            is LibraryIndexResult.Preparing -> MovieIndexUiState.Unavailable("Ferrex is preparing titles; requested sorting and filters are pending. Retry the selected library when preparation finishes. Showing cached order.")
            is LibraryIndexResult.Incomplete -> MovieIndexUiState.Unavailable("Cached titles are incomplete: ${result.resolved} of ${result.matched} matches resolved, ${result.missing} missing. Requested sorting and filters are not applied. Retry the selected library to sync its cache. Showing cached order.")
        }
    }
    val movieIndexState = pendingMovieIndexState.let { value ->
        if (value is MovieIndexUiState.Applied && (state.connectionHealth != AuthConnectionHealth.Online || !indexCacheCurrent || value.order.binding != indexBinding ||
            value.order.library.accessor !== selectedMovieLibrary?.accessor || value.order.library.library.id != selectedMovieLibrary?.library?.id ||
            value.sortMode != movieSort || value.filterMode != movieFilter || indexController?.admitted(value.order) != true))
            MovieIndexUiState.Unavailable("Movie sorting and filters are pending a current library response; showing cached order.")
        else value
    }

    val selectedMovieCards = remember(selectedMovieLibrary, browseBackdropSize) {
        selectedMovieLibrary?.let { LibraryBrowseModels.movieGridCards(it, browseBackdropSize) }.orEmpty()
    }
    val indexedMovieCards = remember(selectedMovieCards, movieIndexState) {
        val cards = (movieIndexState as? MovieIndexUiState.Applied)?.order?.cards ?: selectedMovieCards
        com.ferrex.android.core.browse.IndexedMovieCards(cards, invalidIndexCount = 0, appendedMissingCount = 0)
    }
    val selectedSeriesCards = remember(selectedSeriesLibrary, browseBackdropSize) {
        selectedSeriesLibrary?.let { LibraryBrowseModels.seriesGridCards(it, browseBackdropSize) }.orEmpty()
    }
    val cachedBrowse = remember(repositoryState, browseBackdropSize) { CachedBrowseProjection(repositoryState, browseBackdropSize) }
    val inspection = collectionState.inspection
    val collectionVisit = inspection?.let { "inspection:${it.navigationId}" }
        ?: collectionState.preview?.let { "preview:$collectionDirectoryVisit:${it.collectionId}" } ?: "directory:$collectionDirectoryVisit"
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
        val liveVisit = live.inspection?.let { "inspection:${it.navigationId}" }
            ?: live.preview?.let { "preview:$collectionDirectoryVisit:${it.collectionId}" } ?: "directory:$collectionDirectoryVisit"
        if (authority != collectionAuthority || live.authority != authority || liveVisit != collectionVisit || childScreen != TvHomeChild.Collections ||
            (if (savedLayoutAdmission == layoutAdmission) collectionVisitModes[collectionVisit] else null)?.let { it != collectionMode.name } == true || playbackSession?.activeRoute != null ||
            live.chooser != null || live.visibleOperation != null || collectionActionId != null) return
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
    val browseTab = (childScreen as? TvHomeChild.Grid)?.tab ?: selectedTab
    val allGridCards = when (browseTab) {
        HomeLibraryTab.Movies -> indexedMovieCards.cards
        HomeLibraryTab.Series -> selectedSeriesCards
    }
    val appliedMovieOrder = movieIndexState as? MovieIndexUiState.Applied
    val browseBinding = indexBinding?.route
    val browseQuery = TvBrowseQuery(browseTab.name,
        if (browseTab == HomeLibraryTab.Movies) selectedMovieInfo?.id else selectedSeriesInfo?.id,
        if (browseTab == HomeLibraryTab.Movies) appliedMovieOrder?.sortMode?.name ?: "Cached" else "Cached",
        if (browseTab == HomeLibraryTab.Movies) appliedMovieOrder?.filterMode?.name ?: "All" else "All")
    val browseLayouts = remember(browseBinding) { TvBrowseLayoutRetention() }
    val browsePreference = layoutPreferenceState.takeIf { layoutBinding != null && layoutBinding == browseBinding }
    val browseFallback = BrowseViewMode.valueOf(browsePreference?.choices?.mode(LayoutView.Browse)?.name ?: "Posters")
    val browseMode = browseLayouts.mode(browseFallback, browsePreference?.intentRevision)
    val browseGridIndex = remember(allGridCards) { TvBrowseGridIndex(allGridCards) }
    val browseLayout = browseLayouts.layout(browseQuery, browseMode, browseGridIndex)
    val libraryGridState = browseLayout.grid
    val gridFocusRestorer = browseLayout.focus
    val libraryGridVisibleKeys by remember(libraryGridState) { derivedStateOf { libraryGridState.layoutInfo.visibleItemsInfo.map { it.key.toString() } } }
    var browsePlayRequest by remember(browseBinding) { mutableStateOf<String?>(null) }
    fun currentBrowseBinding() = com.ferrex.android.navigation.RouteRestoreBinding.current(
        state, com.ferrex.android.core.contentaccess.ContentAccessAuthority.state.value, System.currentTimeMillis())
    fun changeBrowseLayout(next: BrowseViewMode) {
        if (next == browseMode || childScreen !is TvHomeChild.Grid || modalVisible || playbackSession?.activeRoute != null ||
            browseBinding == null || currentBrowseBinding() != browseBinding || browseLayouts.mode(browseFallback, browsePreference?.intentRevision) != browseMode) return
        val liveCollections = collectionSaveController?.state?.value
        if (liveCollections?.chooser != null || liveCollections?.visibleOperation != null || collectionActionId != null) return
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
    val imageLoader = rememberScopedImageLoader(imagePipeline, scope)

    val detailScreen = childScreen as? TvHomeChild.Detail
    val detailResult = remember(repositoryState, detailScreen?.route, hydratedDetail) {
        detailScreen?.route?.let { route -> hydratedDetail?.takeIf { it.route == route } ?: DetailCache.resolve(repositoryState, route) }
    }
    LaunchedEffect(detailResult, watchRepository) {
        when (val detail = detailResult) {
            is DetailLoadResult.Movie -> watchRepository?.refreshMediaProgress(detail.detail.id)
            is DetailLoadResult.Series -> detail.detail.series.tmdbId?.let { watchRepository?.refreshSeries(it) }
            is DetailLoadResult.Season -> detail.series?.tmdbId?.let { watchRepository?.refreshSeries(it) }
            is DetailLoadResult.Episode -> watchRepository?.refreshMediaProgress(detail.detail.id)
            is DetailLoadResult.Missing,
            null -> Unit
        }
    }
    LaunchedEffect(watchStateInvalidationBus, watchRepository, detailResult) {
        watchStateInvalidationBus?.events?.collect {
            when (val detail = detailResult) {
                is DetailLoadResult.Movie -> watchRepository?.refreshMediaProgress(detail.detail.id)
                is DetailLoadResult.Series -> detail.detail.series.tmdbId?.let { watchRepository?.refreshSeries(it) }
                is DetailLoadResult.Season -> detail.series?.tmdbId?.let { watchRepository?.refreshSeries(it) }
                is DetailLoadResult.Episode -> watchRepository?.refreshMediaProgress(detail.detail.id)
                is DetailLoadResult.Missing,
                null -> Unit
            }
        }
    }

    val gridDemandIndex = remember(browseGridIndex) { BrowseViewportIndex(browseGridIndex.items) { it.second.focusKey } }
    val gridCardsForImages = remember(gridDemandIndex, libraryGridVisibleKeys, childScreen) {
        if (childScreen is TvHomeChild.Grid) gridDemandIndex.window(libraryGridVisibleKeys).map { it.first } else emptyList()
    }
    val imageKeys = remember(homeFeature, gridCardsForImages, collectionCards, detailResult) {
        BrowseViewportDemand.imageKeys(homeFeature.cards) + BrowseViewportDemand.imageKeys(gridCardsForImages) +
            BrowseViewportDemand.imageKeys(collectionCards) + DetailCache.imageKeys(detailResult)
    }
    val visibleImageState = rememberVisibleImageResolutionState(
        scope = scope,
        imageRepository = imageRepository,
        visibleKeys = imageKeys,
    )
    val imageResolutions = visibleImageState.resolutions

    fun openDetail(route: MediaRouteArgs, returnTo: TvReturnTarget) {
        browsePlayRequest = null
        playbackNotice = null
        childScreen = TvHomeChild.Detail(route, returnTo)
    }

    suspend fun syncLibrary(library: LibraryInfo) {
        when (library.kind) {
            LibraryKind.Movies -> libraryRepository?.syncMovieLibrary(scope, library, repositoryState?.libraries.orEmpty())
            LibraryKind.Series -> libraryRepository?.syncSeriesLibrary(scope, library, repositoryState?.libraries.orEmpty())
            LibraryKind.Unknown -> Unit
        }
    }

    fun syncSelectedLibrary(tab: HomeLibraryTab) {
        coroutineScope.launch {
            when (tab) {
                HomeLibraryTab.Movies -> selectedMovieInfo?.let { syncLibrary(it) } ?: libraryRepository?.refreshLibraries(scope)
                HomeLibraryTab.Series -> selectedSeriesInfo?.let { syncLibrary(it) } ?: libraryRepository?.refreshLibraries(scope)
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
            when (detail) {
                is DetailLoadResult.Movie -> watchRepository?.refreshMediaProgress(detail.detail.id)
                is DetailLoadResult.Series -> detail.detail.series.tmdbId?.let { watchRepository?.refreshSeries(it) }
                is DetailLoadResult.Season -> detail.series?.tmdbId?.let { watchRepository?.refreshSeries(it) }
                is DetailLoadResult.Episode -> watchRepository?.refreshMediaProgress(detail.detail.id)
                is DetailLoadResult.Missing,
                null -> Unit
            }
        }
    }

    fun runNetworkAction(action: suspend () -> Unit) {
        if (!detailConnectionUi.networkActionsEnabled) {
            playbackNotice = detailConnectionUi.networkActionMessage
            return
        }
        coroutineScope.launch { action() }
    }

    suspend fun refreshVisibleWatchState(detail: DetailLoadResult?) {
        when (detail) {
            is DetailLoadResult.Movie -> watchRepository?.refreshMediaProgress(detail.detail.id)
            is DetailLoadResult.Series -> detail.detail.series.tmdbId?.let { watchRepository?.refreshSeries(it) }
            is DetailLoadResult.Season -> detail.series?.tmdbId?.let { watchRepository?.refreshSeries(it) }
            is DetailLoadResult.Episode -> watchRepository?.refreshMediaProgress(detail.detail.id)
            is DetailLoadResult.Missing,
            null -> Unit
        }
    }

    LaunchedEffect(state.connectionHealth, scope.directoryName) {
        if (recoveryRefreshGate.consumeOnlineRecoveryRefresh(state.connectionHealth)) {
            playbackNotice = null
            val selectedLibraryId = when (selectedTab) {
                HomeLibraryTab.Movies -> selectedMovieInfo?.id
                HomeLibraryTab.Series -> selectedSeriesInfo?.id
            }
            libraryRepository?.refreshLibraries(scope, selectedLibraryId)
            if (imageRepository != null && imageKeys.isNotEmpty()) {
                visibleImageState.retryVisibleNow()
            }
            homeController?.load()?.await()
            refreshVisibleWatchState(detailResult)
        }
    }

    fun launchPlayback(contract: PlaybackRouteContract) {
        when (
            val decision = PlaybackLaunchPolicy.tv(
                route = contract,
                networkActionsEnabled = detailConnectionUi.networkActionsEnabled,
                networkActionMessage = detailConnectionUi.networkActionMessage,
                ticketTransportReady = playbackSession != null && playbackTicketTransport != null,
                streamUrlFactoryReady = playbackStreamUrlFactory != null,
                streamingHttpClientReady = streamingHttpClient != null,
            )
        ) {
            is PlaybackLaunchDecision.Launch -> {
                playbackNotice = null
                val caller = when (val target = (childScreen as? TvHomeChild.Detail)?.returnTo) {
                    TvReturnTarget.Search -> com.ferrex.android.ui.player.PlaybackReturnSurface.Search
                    TvReturnTarget.Collections -> com.ferrex.android.ui.player.PlaybackReturnSurface.Collections
                    is TvReturnTarget.Grid -> if (target.tab == HomeLibraryTab.Movies) com.ferrex.android.ui.player.PlaybackReturnSurface.Movies else com.ferrex.android.ui.player.PlaybackReturnSurface.Series
                    else -> com.ferrex.android.ui.player.PlaybackReturnSurface.Home
                }
                if (playbackSession?.launch(decision.route, caller, expectedSessionKey = state.sessionKey) != true) playbackNotice = "Playback authorization changed. Reopen the media and try again."
            }
            is PlaybackLaunchDecision.Blocked -> playbackNotice = decision.message
        }
    }



    val showingPlayback = TvHomePlaybackHost(
            playbackContract = activePlaybackContract,
            playbackSession = playbackSession,
            playbackTicketTransport = playbackTicketTransport,
            playbackStreamUrlFactory = playbackStreamUrlFactory,
            playbackProgressReporter = playbackProgressReporter,
            playbackResumeProgressProvider = playbackResumeProgressProvider,
            streamingHttpClient = streamingHttpClient,
            onBack = { playbackLaunchId?.let { playbackSession?.finish(it) } },
            onChangeServer = {
                playbackLaunchId?.let { playbackSession?.finish(it) }
                onChangeServer()
            },
            onSignOut = {
                playbackLaunchId?.let { playbackSession?.finish(it) }
                onSignOut()
            },
            onOpenDiagnostics = onOpenDiagnostics,
        )
    // Keep the remaining composition conditional; an early return from key can
    // leave a NON_LOCAL_RETURN compiler marker that D8 cannot encode.
    if (!showingPlayback) {
    // Recheck the live grant at activation, including revocation between recompositions.
    fun admittedCollectionAuthority(): CollectionAuthority? {
        val verified = CollectionAuthority.fromVerifiedSession(state.serverUrl,state.user.id,state.sessionKey) ?: return null
        return verified.takeIf { collectionSaveController?.state?.value?.authority == it }
    }
    fun inspectCollection(id: String, title: String) {
        val controller = collectionSaveController ?: return
        val admitted = admittedCollectionAuthority() ?: return
        if (collectionState.authority != admitted) return
        val origin = childScreen
        controller.inspect(id,title,CollectionCaller((origin as? TvHomeChild.Detail)?.route,"tv-current-caller"))
        controller.state.value.inspection?.let { inspectionOrigins[it.navigationId] = origin }
        childScreen = TvHomeChild.Collections
    }
    fun closeCollection() {
        val inspection = collectionSaveController?.state?.value?.inspection
        if (inspection == null) { childScreen = null; return }
        val original = inspectionOrigins.remove(inspection.navigationId)
        collectionSaveController.closeInspection()
        childScreen = original
    }
    fun saveDetail(screen: TvHomeChild.Detail) {
        if (childScreen != screen || !detailConnectionUi.networkActionsEnabled || admittedCollectionAuthority() == null) return
        val media = CollectionMediaId.saveTarget(screen.route) ?: return
        val title = when(val d=detailResult) { is DetailLoadResult.Movie -> d.detail.title; is DetailLoadResult.Series -> d.detail.series.title; else -> return }
        collectionSaveController?.open(CollectionSaveTarget(media,title,CollectionCaller(screen.route,"tv-detail:${screen.focusScope}")))
    }
    fun selectRoot(destination: String) {
        browsePlayRequest = null
        if (admittedCollectionAuthority() == null) return
        homePlayRequest = null
        collectionActionId = null; collectionActionBusy = false
        collectionSaveController?.clearInspection()
        inspectionOrigins.clear()
        if (destination == "collections") collectionDirectoryVisit = java.util.UUID.randomUUID().toString()
        childScreen = when (destination) {
            "home" -> null
            "browse" -> TvHomeChild.Grid(selectedTab)
            "collections" -> { collectionSaveController?.loadDirectory(); TvHomeChild.Collections }
            "search" -> TvHomeChild.Search
            "account" -> TvHomeChild.Account
            else -> childScreen
        }
    }
    fun playResolved(detail: DetailLoadResult) {
        val page = DetailPageMapper.toPage(detail, watchState = watchRepository?.state?.value ?: watchState,
            networkActionsEnabled = detailConnectionUi.networkActionsEnabled, networkActionMessage = detailConnectionUi.networkActionMessage)
        val action = page.actions.firstOrNull { it.kind == DetailPageActionKind.Resume && it.enabled && it.playbackContract != null }
            ?: page.actions.firstOrNull { it.kind == DetailPageActionKind.Play && it.enabled && it.playbackContract != null }
        if (action?.playbackContract != null) launchPlayback(action.playbackContract)
        else playbackNotice = page.actions.firstOrNull { it.kind in setOf(DetailPageActionKind.Play, DetailPageActionKind.Resume) }?.disabledReason ?: "Playback is unavailable. Use Retry in Details."
    }
    val browsePlayActions = remember(repositoryState, watchState, browseBinding, state.connectionHealth,
        playbackSession, playbackTicketTransport, playbackStreamUrlFactory, streamingHttpClient) {
        object : LinkedHashMap<MediaRouteArgs, com.ferrex.android.core.detail.DetailPageAction?>(64, .75f, true) {
            override fun removeEldestEntry(eldest: MutableMap.MutableEntry<MediaRouteArgs, com.ferrex.android.core.detail.DetailPageAction?>?) = size > 128
        }
    }
    fun browsePlayAction(card: LibraryMediaCard): com.ferrex.android.core.detail.DetailPageAction? {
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
        val caller = childScreen as? TvHomeChild.Grid ?: return
        val binding = browseBinding ?: return
        val query = browseQuery
        val mode = browseMode
        val cards = allGridCards
        val accessor = if (caller.tab == HomeLibraryTab.Movies) selectedMovieLibrary?.accessor else selectedSeriesLibrary?.accessor
        val capturedRepository = libraryRepository?.state?.value ?: return
        fun stillCurrent(): Boolean {
            val live = libraryRepository?.state?.value ?: return false
            val currentAccessor = if (caller.tab == HomeLibraryTab.Movies)
                live.movieLibraries.firstOrNull { it.library.id == query.library }?.accessor
                else live.seriesLibraries.firstOrNull { it.library.id == query.library }?.accessor
            val collections = collectionSaveController?.state?.value
            return childScreen == caller && latestBrowseBinding == binding && currentBrowseBinding() == binding &&
                latestBrowseQuery == query && latestBrowseMode == mode && latestBrowseCards === cards &&
                currentAccessor === accessor && live.scope == capturedRepository.scope &&
                indexBinding?.matchesCache(live.scope) == true && card.route.libraryId?.let { it in binding.permittedLibraries } == true &&
                cards.any { it === card } && collections?.chooser == null && collections?.visibleOperation == null &&
                collectionActionId == null && playbackSession?.activeRoute == null && latestBrowseOnline
        }
        if (mode != BrowseViewMode.Wide || !stillCurrent() || browsePlayAction(card) == null) return
        val request = java.util.UUID.randomUUID().toString()
        browsePlayRequest = request
        coroutineScope.launch {
            val detail = withContext(Dispatchers.IO) { DetailCache.resolve(capturedRepository, card.route) }
            if (browsePlayRequest != request || !stillCurrent()) return@launch
            refreshVisibleWatchState(detail)
            if (browsePlayRequest != request || !stillCurrent()) return@launch
            // Keep the exact Browse pair alive behind Details and the existing playback return route.
            openDetail(card.route, TvReturnTarget.Grid(caller.tab))
            playResolved(detail)
        }
    }
    fun homeActionAllowed(): Boolean {
        val collections = collectionSaveController?.state?.value
        return childScreen == null && playbackSession?.activeRoute == null && collections?.inspection == null &&
            collections?.chooser == null && collections?.visibleOperation == null && collectionActionId == null
    }
    fun playHome(rowKey: String, itemKey: String) {
        if (!homeActionAllowed()) return
        val capture = HomeFeatureState.capturePlay(homeController, state, libraryRepository?.state?.value, rowKey, itemKey) ?: return
        val request = java.util.UUID.randomUUID().toString()
        homePlayRequest = request
        coroutineScope.launch {
            val detail = withContext(Dispatchers.IO) { DetailCache.resolve(libraryRepository?.state?.value, capture.route) }
            refreshVisibleWatchState(detail)
            if (homePlayRequest != request || !homeActionAllowed() ||
                !HomeFeatureState.isCurrentPlay(capture, homeController, state, libraryRepository?.state?.value)) return@launch
            homePlayRequest = null
            openDetail(capture.route, TvReturnTarget.Home)
            playResolved(detail)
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
        onDetails = { row, item -> if (homeActionAllowed()) {
            homePlayRequest = null
            HomeFeatureState.open(homeController, state, libraryRepository?.state?.value, row, item)?.let { openDetail(it, TvReturnTarget.Home) }
        } },
        onPlay = if (playbackSession != null && watchRepository != null) ::playHome else null,
        onOpenRow = if (collectionSaveController != null) ::openHomeRow else null,
        onManage = null,
    )
    fun resolveCollectionMember(member: CollectionMember, play: Boolean) {
        val controller = collectionSaveController ?: return
        val occurrence = controller.occurrence(member) ?: return
        if (childScreen != TvHomeChild.Collections || admittedCollectionAuthority() != occurrence.authority) return
        val requestId = java.util.UUID.randomUUID().toString()
        collectionActionId = requestId; collectionActionBusy = true; collectionActionError = null
        collectionActionRetry = { resolveCollectionMember(member, play) }
        fun current() = collectionActionId == requestId && childScreen == TvHomeChild.Collections &&
            admittedCollectionAuthority() == occurrence.authority && controller.isCurrentOccurrence(occurrence)
        coroutineScope.launch {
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
                if (play) refreshVisibleWatchState(detail)
                if (!current()) { if (collectionActionId == requestId) { collectionActionId = null; collectionActionBusy = false }; return@launch }
                hydratedDetail = detail
                collectionActionId = null; collectionActionBusy = false; collectionActionRetry = null
                openDetail(detail.route, TvReturnTarget.Collections)
                if (play) playResolved(detail)
            } else {
                collectionActionBusy = false
                collectionActionError = if (result is com.ferrex.android.core.api.ApiResult.HttpError && result.code == 404) "This media is unavailable on this server." else "Couldn't load media. Check the connection and Retry."
            }
        }
    }
    val currentDetail = childScreen as? TvHomeChild.Detail
    val currentDetailFocus = currentDetail?.let { detailFocus.getOrPut(it.focusScope) { TvFocusRestorer("detail:${it.focusScope}") } }
    val currentDetailScroll = currentDetail?.let { detailScroll.getOrPut(it.focusScope) { ScrollState(0) } }
    val focus = when(childScreen) { is TvHomeChild.Detail -> currentDetailFocus; TvHomeChild.Collections -> currentCollectionFocus; is TvHomeChild.Grid -> gridFocusRestorer; TvHomeChild.Search -> searchFocusRestorer; TvHomeChild.Account -> null; null -> homeFocusRestorer }
    val target = focus?.state?.lastTarget(focus.screen)
    val navigation = listOf(when(val c=childScreen) { is TvHomeChild.Detail -> "detail:${c.route.mediaType.routeValue}:${c.route.mediaId}"; is TvHomeChild.Grid -> "grid:${c.tab.name}"; TvHomeChild.Collections -> if(inspection!=null) "gallery:${inspection.collectionId}" else "collections"; TvHomeChild.Search -> "search"; TvHomeChild.Account -> "account"; null -> "home" },
        target?.surface.orEmpty(),target?.item.orEmpty(),"${libraryGridState.firstVisibleItemIndex},${libraryGridState.firstVisibleItemScrollOffset}","${currentCollectionGrid.firstVisibleItemIndex},${currentCollectionGrid.firstVisibleItemScrollOffset}","${currentDetailScroll?.value ?: 0}",movieSort.name,movieFilter.name,if (modalVisible) modalFocus else "").joinToString("|")
    SideEffect { onCollectionNavigationObserved(navigation) }
    SelectedBackgroundHost(enabled = childScreen == null || childScreen is TvHomeChild.Grid || childScreen == TvHomeChild.Collections) {
    Box(Modifier.fillMaxSize().cancelTvFocusEntryOnNavigation(focus)) {
    CompositionLocalProvider(LocalTvFocusAllowed provides !modalVisible) {
    val rootDestination = when (childScreen) { TvHomeChild.Collections -> "collections"; TvHomeChild.Search -> "search"; TvHomeChild.Account -> "account"; is TvHomeChild.Grid -> "browse"; else -> "home" }
    TvNavigationShell(rootDestination, inspection?.title ?: when(rootDestination) { "collections" -> "Collections"; "browse" -> "Browse"; "search" -> "Search"; "account" -> "Account & Server"; else -> "Home" },
        enabled = childScreen !is TvHomeChild.Detail, modalVisible = modalVisible, connectionLabel = state.connectionHealth.name,
        headerFocus = headerFocus, onDestination = ::selectRoot, onBack = if(inspection != null && childScreen == TvHomeChild.Collections) ::closeCollection else null,
        onRefresh = if(childScreen == TvHomeChild.Collections && inspection == null) ({ collectionSaveController?.loadDirectory() }) else null,
        onDiagnostics = onOpenDiagnostics, onNavigationInterrupted = { browsePlayRequest = null }) { rootPadding ->
    when (val screen = childScreen) {
        TvHomeChild.Account -> TvAccountServerScreen(rootPadding, state.connectionHealth.name,
            onRetryConnection, { syncSelectedLibrary(selectedTab) },
            { (if(selectedTab == HomeLibraryTab.Movies) selectedMovieInfo?.id else selectedSeriesInfo?.id)?.let { libraryRepository?.clearSelectedCache(scope,it) } },
            { libraryRepository?.clearAllCache(scope) }, onSignOut,onChangeServer,onResetConnection,onOpenDiagnostics,{childScreen=null})
        TvHomeChild.Collections -> collectionSaveController?.let { controller -> TvCollectionsScreen(collectionState,controller,imageResolutions,imageLoader,scope,currentCollectionFocus,currentCollectionGrid,
            onInspect=::inspectCollection,onMemberOccurrence={ resolveCollectionMember(it,false) },onBack=::closeCollection,
            cardForMember=cachedBrowse::cardForMember, contentPadding=rootPadding,wide=collectionMode==CollectionViewMode.Wide,onWideChanged={changeCollectionLayout(if(it) CollectionViewMode.Wide else CollectionViewMode.Posters)},
            directoryPreview=collectionState.preview,
            onPreview={id,_ -> if(admittedCollectionAuthority()!=null && childScreen==TvHomeChild.Collections) controller.preview(id)},
            memberPresentation=cachedBrowse::presentation,onPlayOccurrence={resolveCollectionMember(it,true)},onFocusHeader={runCatching {headerFocus.requestFocus();true}.getOrDefault(false)},showHeader=false) }
        TvHomeChild.Search -> TvSearchScreen(
            scope = scope,
            searchRepository = searchRepository,
            imageRepository = imageRepository,
            imagePipeline = imagePipeline,
            query = searchQuery,
            onQueryChange = { searchQuery = it },
            focusRestorer = searchFocusRestorer,
            onOpenResult = { target ->
                target.toMediaRouteArgs()?.let { openDetail(it, TvReturnTarget.Search) }
            },
            onBack = { childScreen = null },
            onOpenDiagnostics = onOpenDiagnostics,
            contentPadding = rootPadding,
            showHeader = false,
        )
        is TvHomeChild.Grid -> TvLibraryGridScreen(
            tab = screen.tab,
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
                childScreen = TvHomeChild.Grid(it)
            },
            movieSort = movieSort,
            movieFilter = movieFilter,
            onMovieSort = { browsePlayRequest = null; movieSort = it },
            onMovieFilter = { browsePlayRequest = null; movieFilter = it },
            movieIndexState = movieIndexState,
            indexedMovieCards = indexedMovieCards,
            selectedSeriesCards = selectedSeriesCards,
            fullMovieCount = selectedMovieLibrary?.accessor?.movieCount ?: 0,
            fullSeriesCount = selectedSeriesLibrary?.accessor?.seriesReferenceCount ?: 0,
            imageResolutions = imageResolutions,
            imageLoader = imageLoader,
            scope = scope,
            focusRestorer = gridFocusRestorer,
            gridState = libraryGridState,
            onSelect = { openDetail(it.route, TvReturnTarget.Grid(screen.tab)) },
            viewMode = browseMode, onViewModeChanged = ::changeBrowseLayout,
            onNavigationInterrupted = { browsePlayRequest = null },
            presentation = cachedBrowse::presentation,
            onPlay = if (playbackSession != null && watchRepository != null) ::playBrowse else null,
            playable = { browsePlayAction(it) != null }, playLabel = { browsePlayAction(it)?.label ?: "Play" },
            libraryFreshness = when (screen.tab) {
                HomeLibraryTab.Movies -> selectedMovieFreshness
                HomeLibraryTab.Series -> selectedSeriesFreshness
            },
            retryAllLabel = LibraryBrowseModels.retryAllTargetPlan(screen.tab, repositoryState?.libraries.orEmpty()).label,
            onSyncSelected = { syncSelectedLibrary(screen.tab) },
            onRetryAll = { retryAllLibrariesForTab(screen.tab) },
            onClearSelected = {
                val libraryId = when (screen.tab) {
                    HomeLibraryTab.Movies -> selectedMovieInfo?.id
                    HomeLibraryTab.Series -> selectedSeriesInfo?.id
                } ?: return@TvLibraryGridScreen
                libraryRepository?.clearSelectedCache(scope, libraryId)
            },
            onClearAll = { libraryRepository?.clearAllCache(scope) },
            onChangeServer = onChangeServer,
            onResetConnection = onResetConnection,
            onOpenDiagnostics = onOpenDiagnostics,
            onBack = { browsePlayRequest = null; childScreen = null },
            contentPadding = rootPadding, onFocusHeader = { runCatching { headerFocus.requestFocus(); true }.getOrDefault(false) },
        )
        is TvHomeChild.Detail -> TvMediaDetailScreen(
            detailResult = detailResult,
            onSave = if (collectionSaveController != null && CollectionMediaId.saveTarget(screen.route) != null) { { saveDetail(screen) } } else null,
            retainedFocusRestorer = currentDetailFocus,
            retainedScrollState = currentDetailScroll,
            watchState = watchState,
            libraryFreshness = repositoryState?.takeIf { it.selectedLibraryId == screen.route.libraryId }?.freshness ?: LibraryFreshness.Empty,
            imageResolutions = imageResolutions,
            imageLoader = imageLoader,
            scope = scope,
            playbackNotice = playbackNotice,
            connectionStatus = detailConnectionUi,
            onBack = { childScreen = screen.returnTo.toChild(state.connectionHealth) },
            onRetryConnection = onRetryConnection,
            onRetryCacheSync = { retryDetailCacheSync(screen.route) },
            onClearSelectedCache = { screen.route.libraryId?.let { libraryRepository?.clearSelectedCache(scope, it) } },
            onClearAllCache = { libraryRepository?.clearAllCache(scope) },
            onChangeServer = onChangeServer,
            onResetConnection = onResetConnection,
            onRetryWatch = { retryDetailWatch(detailResult) },
            onClearProgress = { mediaId -> runNetworkAction { watchRepository?.clearProgress(mediaId) } },
            onMarkMovieWatched = { mediaId, watched -> runNetworkAction { watchRepository?.markMovieWatched(mediaId, watched) } },
            onMarkEpisodeWatched = { mediaId, watched -> runNetworkAction { watchRepository?.markEpisodeWatched(mediaId, watched) } },
            onMarkSeriesWatched = { tmdbId, watched -> runNetworkAction { watchRepository?.markSeriesWatched(tmdbId, watched) } },
            onPlaybackContract = { launchPlayback(it) },
            onOpenDetail = { openDetail(it, screen.returnTo) },
            onOpenDiagnostics = onOpenDiagnostics,
        )
        null -> TvHomeContent(
            state = state,
            repositoryState = repositoryState,
            homeFeature = homeFeature,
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
            focusRestorer = homeFocusRestorer,
            searchAvailable = searchRepository != null,
            playbackNotice = playbackNotice,
            connectionStatus = homeConnectionUi,
            onRetryContinueWatching = { coroutineScope.launch { homeController?.load()?.await() } },
            onRetryConnection = onRetryConnection,
            onOpenSearch = { childScreen = TvHomeChild.Search },
            onOpenCollections = if (collectionSaveController != null) { { if (admittedCollectionAuthority() != null) { collectionDirectoryVisit = java.util.UUID.randomUUID().toString(); collectionSaveController.loadDirectory(); childScreen = TvHomeChild.Collections } } } else null,
            onOpenGrid = {
                selectedTab = it
                childScreen = TvHomeChild.Grid(it)
            },
            onOpenDetail = { openDetail(it, TvReturnTarget.Home) },
            onSelectHome = homeActions.onDetails,
            homeActions = homeActions,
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
        )
    }
    }
    }
    }
    }
    if (collectionActionId != null) {
        val dismissAction = { collectionActionId = null; collectionActionBusy = false; collectionActionError = null; collectionActionRetry = null }
        Dialog(onDismissRequest = dismissAction) {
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
        TvCollectionSaveOverlay(collectionState,controller,collectionCards,imageResolutions,imageLoader,scope,onInspect={inspectCollection(it.destination.identity.id,it.destination.title)},onDismissed={},onFocusObserved={modalFocus=it})
    }
    }
    }
}
