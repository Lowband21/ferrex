package com.ferrex.android.navigation

import android.util.Log
import com.ferrex.android.BuildConfig
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.navigation.NavHostController
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import com.ferrex.android.core.api.PlaysFromTransport
import com.ferrex.android.core.appearance.selectedBackground
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.core.collections.CollectionSaveController
import com.ferrex.android.core.connection.ConnectionHost
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.connection.serverOrNull
import com.ferrex.presentation.core.ConnectionActionKind
import com.ferrex.presentation.core.ConnectionState
import com.ferrex.presentation.core.ConnectionView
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
import com.ferrex.android.ui.components.LocalRestorations
import com.ferrex.android.ui.diagnostics.PhoneDiagnosticsScreen
import com.ferrex.android.ui.home.PhoneHomeScreen
import com.ferrex.android.ui.recovery.PhoneLoadingScreen
import com.ferrex.android.ui.recovery.ConnectionActions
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
    connection: ConnectionHost,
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
    playsFromTransport: PlaysFromTransport? = null,
    playbackTicketTransport: PlaybackTicketTransport? = null,
    playbackStreamUrlFactory: PlaybackStreamUrlFactory? = null,
    playbackProgressReporter: PlaybackProgressReporter? = null,
    playbackResumeProgressProvider: PlaybackResumeProgressProvider? = null,
    streamingHttpClient: OkHttpClient? = null,
    diagnostics: AndroidDiagnosticsCore? = null,
    navController: NavHostController = rememberNavController(),
    tvAuthorization: TvAuthorizationCoordinator? = null,
    tvSetup: com.ferrex.android.core.connection.PhoneTvSetupCoordinator? = null,
    playbackOpen: Int = 0,
) {
    val view by connection.view.collectAsState()
    val session by connection.session.collectAsState()
    val setup by connection.setup.collectAsState()
    val picking by connection.pickerOpen.collectAsState()
    val offeredConnection by connection.offeredConnection.collectAsState()
    val lookingUp by connection.lookingUp.collectAsState()
    val notice by connection.notice.collectAsState()
    // Kept across Activity recreation (theme, font, locale or display-size change, process restore).
    var diagnosticsOpen by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(connection) { connection.diagnostics.collect { diagnosticsOpen = true } }
    LaunchedEffect(playbackOpen) { if (playbackOpen != 0) diagnosticsOpen = false }
    val route = routeOf(view, session, picking)
    val phoneTvState by tvAuthorization?.phone?.collectAsState() ?: remember { mutableStateOf(PhoneTvAuthorizationRootState()) }
    val tvSetupState by tvSetup?.state?.collectAsState()
        ?: remember { mutableStateOf(com.ferrex.android.core.connection.PhoneTvSetupCoordinator.State()) }

    if (BuildConfig.DEBUG) {
        val entry by navController.currentBackStackEntryAsState()
        val destination = when (entry?.destination?.route) {
            FerrexRoutes.LOADING -> "loading"
            FerrexRoutes.SERVER -> "server"
            FerrexRoutes.LOGIN -> "login"
            FerrexRoutes.RECOVERY -> "recovery"
            FerrexRoutes.HOME -> "home"
            null -> "none"
            else -> "other"
        }
        val sessionKind = view?.status?.key ?: "none"
        val projection = "session_kind=$sessionKind destination=$destination " +
            "route_matches=${entry?.destination?.route == route} " +
            "server_fallback=${entry?.destination?.route == FerrexRoutes.SERVER && view?.state !is ConnectionState.NoServer}"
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

    val pictureOnly = com.ferrex.android.ui.player.LocalPhonePictureInPicture.current?.videoOnly == true
    if (diagnosticsOpen && !pictureOnly) {
        PhoneDiagnosticsScreen(
            diagnostics = diagnostics,
            onBack = { diagnosticsOpen = false },
        )
        return
    }

    if (!pictureOnly && tvSetup != null && tvSetupState.visible) {
        com.ferrex.android.ui.auth.tv.PhoneTvSetupScreen(tvSetupState, onConfirm = tvSetup::confirm, onClose = tvSetup::close)
        return
    }

    if (!pictureOnly && tvAuthorization != null && session != null && phoneTvState.visible && tvAuthorization.phoneVisibleForCurrentSession()) {
        PhoneTvAuthorizationHost(tvAuthorization, phoneTvState, setup?.oidcPlayerUrl)
        return
    }

    // Pages fade into each other here, above one picture that stays as it is.
    NavHost(navController = navController, startDestination = FerrexRoutes.LOADING, modifier = Modifier.selectedBackground()) {
        composable(FerrexRoutes.LOADING) { PhoneLoadingScreen() }
        composable(FerrexRoutes.SERVER) {
            PhoneServerConnectScreen(
                view = view,
                currentServer = view?.state?.serverOrNull?.let(com.ferrex.android.core.api.ServerConfig::publicProfile),
                onConnect = connection::chooseServer,
                offered = offeredConnection,
                lookingUp = lookingUp,
                onAction = connection::activate,
                onCancel = if (picking && view?.state !is ConnectionState.NoServer) connection::pickerCancelled else null,
            )
        }
        composable(FerrexRoutes.LOGIN) {
            val current = view
            val server = current?.state?.serverOrNull
            if (current == null || server == null) {
                PhoneLoadingScreen()
            } else {
                PhoneLoginScreen(
                    view = current,
                    server = server,
                    setup = setup,
                    notice = notice,
                    onLogin = authManager::signIn,
                    proposedDeviceName = authManager.proposedDeviceName,
                    onDeviceNameChanged = { authManager.proposedDeviceName=it },
                    onRefreshSetup = connection::refreshSetup,
                    onAction = connection::activate,
                )
            }
        }
        composable(FerrexRoutes.RECOVERY) {
            val current = view
            if (current == null) {
                PhoneLoadingScreen()
            } else {
                PhoneRecoverableScreen(current, current.state.serverOrNull, connection::activate)
            }
        }
        composable(FerrexRoutes.HOME) {
            val state = session
            if (state == null) {
                PhoneLoadingScreen()
            } else CompositionLocalProvider(LocalRestorations provides state.restorations) {
                ContentAccessGate(state.serverUrl, state.user.id,
                    unavailable = { ContentAccessScreen(state.view) { ConnectionActions(state.view.actions, onAction = connection::activate) } }) {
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
                        playsFromTransport = playsFromTransport,
                        playbackTicketTransport = playbackTicketTransport,
                        playbackStreamUrlFactory = playbackStreamUrlFactory,
                        playbackProgressReporter = playbackProgressReporter,
                        playbackResumeProgressProvider = playbackResumeProgressProvider,
                        streamingHttpClient = streamingHttpClient,
                        onSignOut = { connection.activate(ConnectionActionKind.SIGN_OUT) },
                        onChangeServer = { connection.activate(ConnectionActionKind.CHANGE_SERVER) },
                        onResetConnection = { connection.activate(ConnectionActionKind.RESET_CONNECTION) },
                        onRetryConnection = { connection.activate(ConnectionActionKind.RETRY) },
                        onOpenDiagnostics = { diagnosticsOpen = true },
                        onOpenTvAuthorization = tvAuthorization?.let { owner -> { owner.openPhone() } },
                    )
                }
            }
        }
    }

    SessionNavigationEffect(route, navController)
}

/** Metadata updates keep the current entry; auth commands outlive screens that change route. */
@Composable
internal fun SessionNavigationEffect(route: String, navController: NavHostController) {
    LaunchedEffect(navController, route) {
        if (navController.currentDestination?.route == route) return@LaunchedEffect
        navController.navigate(route) {
            // Session surfaces replace one another; bootstrap Loading is not a Back destination.
            popUpTo(navController.graph.id) { inclusive = false }
            launchSingleTop = true
        }
    }
}

/** The surface for the lifecycle's view (D6): a bound session keeps Home, whose gate shows lost access. */
internal fun routeOf(view: ConnectionView?, session: SignedInSession?, picking: Boolean): String = when {
    picking -> FerrexRoutes.SERVER
    session != null -> FerrexRoutes.HOME
    else -> when (view?.state) {
        null, is ConnectionState.Connecting -> FerrexRoutes.LOADING
        is ConnectionState.NoServer -> FerrexRoutes.SERVER
        is ConnectionState.SignedOut, is ConnectionState.LoginExpired -> FerrexRoutes.LOGIN
        else -> FerrexRoutes.RECOVERY
    }
}
