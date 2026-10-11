package com.ferrex.android.navigation

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.navigation.NavHostController
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.rememberNavController
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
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
    libraryRepository: LibraryRepository? = null,
    libraryIndexTransport: LibraryIndexTransport? = null,
    imageRepository: ImageRepository? = null,
    imagePipeline: FerrexImagePipeline? = null,
    searchRepository: MediaSearchRepository? = null,
    collectionSaveController: CollectionSaveController? = null,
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
) {
    val sessionState by authManager.sessionState.collectAsState()
    val contentAuthority by ContentAccessAuthority.state.collectAsState()
    val retryScope = rememberCoroutineScope()
    var diagnosticsOpen by remember { mutableStateOf(false) }

    if (diagnosticsOpen) {
        PhoneDiagnosticsScreen(
            diagnostics = diagnostics,
            onBack = { diagnosticsOpen = false },
        )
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
                    onSignOut = authManager::signOut,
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
            } else if (ContentAccessAuthority.snapshot(state.serverUrl, state.user.id) == null) {
                ContentAccessScreen(authManager::signOut)
            } else {
                key(contentAuthority.snapshot?.cacheKey, contentAuthority.epoch) {
                    PhoneHomeScreen(
                        state = state,
                        shell = shell,
                        libraryRepository = libraryRepository,
                        libraryIndexTransport = libraryIndexTransport,
                        imageRepository = imageRepository,
                        imagePipeline = imagePipeline,
                        searchRepository = searchRepository,
                        collectionSaveController = collectionSaveController,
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
                    )
                }
            }
        }
    }

    LaunchedEffect(sessionState) {
        navController.navigate(sessionState.routeName()) {
            popUpTo(FerrexRoutes.LOADING) { inclusive = false }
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
