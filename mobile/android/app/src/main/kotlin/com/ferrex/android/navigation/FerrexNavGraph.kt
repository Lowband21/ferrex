package com.ferrex.android.navigation

import android.util.Log
import com.ferrex.android.BuildConfig
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.navigation.NavHostController
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.collections.CollectionSaveController
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.browse.LibraryIndexTransport
import com.ferrex.android.core.diagnostics.AndroidDiagnosticsCore
import com.ferrex.android.core.image.FerrexImagePipeline
import com.ferrex.android.core.image.ImageRepository
import com.ferrex.android.core.library.LibraryRepository
import com.ferrex.android.core.playback.PlaybackProgressReporter
import com.ferrex.android.core.playback.PlaybackResumeProgressProvider
import com.ferrex.android.core.playback.PlaybackStreamUrlFactory
import com.ferrex.android.core.playback.PlaybackTicketTransport
import com.ferrex.android.core.search.MediaSearchRepository
import com.ferrex.android.core.watch.ContinueWatchingRepository
import com.ferrex.android.core.watch.WatchRepository
import com.ferrex.android.core.watch.WatchStateInvalidationBus
import com.ferrex.android.ui.diagnostics.PhoneDiagnosticsScreen
import com.ferrex.android.ui.home.PhoneHomeScreen
import com.ferrex.android.ui.recovery.PhoneLoadingScreen
import com.ferrex.android.ui.recovery.ContentAccessScreen
import com.ferrex.android.ui.recovery.PhoneLoginScreen
import com.ferrex.android.ui.recovery.PhoneRecoverableScreen
import com.ferrex.android.ui.recovery.PhoneServerConnectScreen
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient

object FerrexRoutes {
    const val LOADING = "loading"
    const val SERVER = "server"
    const val LOGIN = "login"
    const val RECOVERY = "recovery"
    const val HOME = "home"
}

/** Auth startup belongs to the application session runtime, not graph composition. */
@Composable
internal fun FerrexNavGraph(
    authManager: AuthManager,
    playbackSession: com.ferrex.android.ui.player.PlaybackSessionViewModel,
    shell: PhoneShellViewModel,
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
    playbackTicketTransport: PlaybackTicketTransport? = null,
    playbackStreamUrlFactory: PlaybackStreamUrlFactory? = null,
    playbackProgressReporter: PlaybackProgressReporter? = null,
    playbackResumeProgressProvider: PlaybackResumeProgressProvider? = null,
    streamingHttpClient: OkHttpClient? = null,
    diagnostics: AndroidDiagnosticsCore? = null,
    navController: NavHostController = rememberNavController(),
    tvAuthorization: TvAuthorizationCoordinator? = null,
) {
    val sessionState by authManager.sessionState.collectAsState()
    val retryScope = rememberCoroutineScope()
    var diagnosticsOpen by remember { mutableStateOf(false) }
    val phoneTvState by tvAuthorization?.phone?.collectAsState() ?: remember { mutableStateOf(PhoneTvAuthorizationRootState()) }

    if (BuildConfig.DEBUG) {
        val entry by navController.currentBackStackEntryAsState()
        val route = entry?.destination?.route
        val destination = when (route) {
            FerrexRoutes.LOADING -> "loading"
            FerrexRoutes.SERVER -> "server"
            FerrexRoutes.LOGIN -> "login"
            FerrexRoutes.RECOVERY -> "recovery"
            FerrexRoutes.HOME -> "home"
            null -> "none"
            else -> "other"
        }
        val sessionKind = when (sessionState) {
            SessionState.Loading -> "loading"
            is SessionState.NoServer -> "no_server"
            is SessionState.NeedsLogin -> "needs_login"
            is SessionState.RecoverableFailure -> "recoverable_failure"
            is SessionState.Authenticated -> "authenticated"
        }
        val projection = "session_kind=$sessionKind destination=$destination " +
            "route_matches=${route == sessionState.routeName()} " +
            "server_fallback=${route == FerrexRoutes.SERVER && sessionState !is SessionState.NoServer}"
        val previous = remember { arrayOf<String?>(null) }
        val remaining = remember { intArrayOf(128) }
        SideEffect {
            if (previous[0] != projection && remaining[0] > 0) {
                previous[0] = projection
                remaining[0]--
                Log.i("FerrexBootstrap", projection)
            }
        }
    }

    if (diagnosticsOpen) {
        PhoneDiagnosticsScreen(
            diagnostics = diagnostics,
            onBack = { diagnosticsOpen = false },
        )
        return
    }

    if (tvAuthorization != null && sessionState is SessionState.Authenticated && phoneTvState.visible && tvAuthorization.phoneVisibleForCurrentSession()) {
        PhoneTvAuthorizationHost(tvAuthorization, phoneTvState)
        return
    }

    NavHost(navController = navController, startDestination = FerrexRoutes.LOADING) {
        composable(FerrexRoutes.LOADING) { PhoneLoadingScreen() }
        composable(FerrexRoutes.SERVER) {
            PhoneServerConnectScreen(
                state = sessionState as? SessionState.NoServer ?: SessionState.NoServer(),
                onConnect = authManager::connectToServer,
                onResetConnection = authManager::resetConnection,
            )
        }
        composable(FerrexRoutes.LOGIN) {
            val state = sessionState as? SessionState.NeedsLogin
            if (state == null) {
                PhoneLoadingScreen()
            } else {
                PhoneLoginScreen(
                    state = state,
                    onLogin = authManager::loginWithPassword,
                    onRetry = { retryScope.launch { authManager.retryRestoredSession() } },
                    onChangeServer = authManager::changeServer,
                    onResetConnection = authManager::resetConnection,
                    onOpenDiagnostics = { diagnosticsOpen = true },
                )
            }
        }
        composable(FerrexRoutes.RECOVERY) {
            val state = sessionState as? SessionState.RecoverableFailure
            if (state == null) {
                PhoneLoadingScreen()
            } else {
                PhoneRecoverableScreen(
                    state = state,
                    onRetry = { retryScope.launch { authManager.retryRestoredSession() } },
                    onSignOut = authManager::signOut,
                    onChangeServer = authManager::changeServer,
                    onResetConnection = authManager::resetConnection,
                    onOpenDiagnostics = { diagnosticsOpen = true },
                )
            }
        }
        composable(FerrexRoutes.HOME) {
            val state = sessionState as? SessionState.Authenticated
            if (state == null) {
                PhoneLoadingScreen()
            } else {
                ContentAccessGate(state.serverUrl, state.user.id,
                    unavailable = { ContentAccessScreen(authManager::signOut) }) {
                    PhoneHomeScreen(
                        state = state,
                        adminTransport = adminTransport,
                        artworkTransport = artworkTransport,
                        shell = shell,
                        libraryRepository = libraryRepository,
                        libraryIndexTransport = libraryIndexTransport,
                        imageRepository = imageRepository,
                        imagePipeline = imagePipeline,
                        searchRepository = searchRepository,
                        collectionSaveController = collectionSaveController,
                        collectionAuthoringController = collectionAuthoringController,
                        collectionViewQueryReader = collectionViewQueryReader,
                        collectionViewQueryOwner = collectionViewQueryOwner,
                        ordinaryPlayback = ordinaryPlayback,
                        connectedPlayback = connectedPlayback,
                        channelFeature = channelFeature, channelPlayLocal = channelPlayLocal, channelNextLocal = channelNextLocal,
                        collectionOccurrenceResolver = collectionOccurrenceResolver,
                        homeController = homeController,
                        continueWatchingRepository = continueWatchingRepository,
                        watchRepository = watchRepository,
                        watchStateInvalidationBus = watchStateInvalidationBus,
                        playbackSession = playbackSession,
                        playbackTicketTransport = playbackTicketTransport,
                        playbackStreamUrlFactory = playbackStreamUrlFactory,
                        playbackProgressReporter = playbackProgressReporter,
                        playbackResumeProgressProvider = playbackResumeProgressProvider,
                        streamingHttpClient = streamingHttpClient,
                        onSignOut = authManager::signOut,
                        onChangeServer = authManager::changeServer,
                        onResetConnection = authManager::resetConnection,
                        onRetryConnection = authManager::retryAuthenticatedConnection,
                        onPlaybackSessionInvalidated = authManager::invalidateSessionFromPlayback,
                        onOpenDiagnostics = { diagnosticsOpen = true },
                        onOpenTvAuthorization = tvAuthorization?.let { owner -> { owner.openPhone() } },
                    )
                }
            }
        }
    }

    SessionNavigationEffect(sessionState, navController)
}

/** Metadata updates keep the current entry; auth commands outlive screens that change route. */
@Composable
internal fun SessionNavigationEffect(sessionState: SessionState, navController: NavHostController) {
    val route = sessionState.routeName()
    LaunchedEffect(navController, route) {
        if (navController.currentDestination?.route == route) return@LaunchedEffect
        navController.navigate(route) {
            // Session surfaces replace one another; bootstrap Loading is not a Back destination.
            popUpTo(navController.graph.id) { inclusive = false }
            launchSingleTop = true
        }
    }
}

private fun SessionState.routeName(): String = when (this) {
    SessionState.Loading -> FerrexRoutes.LOADING
    is SessionState.NoServer -> FerrexRoutes.SERVER
    is SessionState.NeedsLogin -> FerrexRoutes.LOGIN
    is SessionState.RecoverableFailure -> FerrexRoutes.RECOVERY
    is SessionState.Authenticated -> FerrexRoutes.HOME
}
