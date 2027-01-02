package com.ferrex.android.tv.navigation

import com.ferrex.android.tv.ui.TvScaledDialog
import androidx.activity.compose.BackHandler
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import androidx.compose.ui.window.DialogProperties
import com.ferrex.android.ui.auth.tv.TvAuthorizationSurface
import com.ferrex.android.navigation.TvAuthorizationCoordinator
import com.ferrex.android.navigation.TvAuthorizationRootState
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import com.ferrex.android.core.collections.CollectionSaveController
import com.ferrex.android.core.api.PlaysFromTransport
import com.ferrex.android.core.auth.AuthManager
import com.ferrex.android.navigation.ContentAccessGate
import com.ferrex.android.core.connection.ConnectionHost
import com.ferrex.android.core.connection.TvPhoneSetup
import com.ferrex.android.core.auth.tv.TvSignInStage
import com.ferrex.android.ui.auth.tv.TvSignInAction
import com.ferrex.android.ui.auth.tv.tvSignInPresentation
import androidx.compose.runtime.DisposableEffect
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
import com.ferrex.android.tv.ui.TvDiagnosticsScreen
import com.ferrex.android.tv.ui.TvHomeScreen
import com.ferrex.android.tv.ui.TvLoadingScreen
import com.ferrex.android.ui.components.LocalRestorations
import com.ferrex.android.ui.recovery.ContentAccessScreen
import com.ferrex.android.tv.ui.TvLoginScreen
import com.ferrex.android.tv.ui.TvRecoverableScreen
import com.ferrex.android.tv.ui.TvServerConnectScreen
import com.ferrex.android.tv.ui.foundation.TvActionPanel
import com.ferrex.android.tv.ui.tvConnectionActions
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient
import java.nio.ByteBuffer
import java.security.MessageDigest

/** Same authority boundary as the live visit; raw identity/session values never enter saved state. */
internal fun diagnosticsAuthorityStamp(view: ConnectionView?, authenticated: SignedInSession?): String {
    val digest = MessageDigest.getInstance("SHA-256")
    listOf(
        "tv-diagnostics-visit-v1", authenticated?.let { "signed-in" } ?: view?.state?.javaClass?.name, view?.state?.serverOrNull,
        authenticated?.user?.id, authenticated?.sessionKey, authenticated?.loginGeneration,
    ).forEach { value ->
        val bytes = value?.toByteArray(Charsets.UTF_8)
        digest.update(ByteBuffer.allocate(Int.SIZE_BYTES).putInt(bytes?.size ?: -1).array())
        bytes?.let(digest::update)
    }
    return digest.digest().joinToString("") { "%02x".format(it) }
}

@Composable
internal fun rememberDiagnosticsOpen(authority: String): MutableState<Boolean> {
    val saver = remember(authority) {
        listSaver<Boolean, Any>(
            save = { listOf(authority, it) },
            // rememberSaveable inputs reset live changes but do not validate restored inputs.
            restore = { saved -> saved.getOrNull(0) == authority && saved.getOrNull(1) == true },
        )
    }
    return rememberSaveable(authority, stateSaver = saver) { mutableStateOf(false) }
}

/** Auth startup belongs to the application session runtime, not graph composition. */
@Composable
internal fun TvFerrexNavGraph(
    authManager: AuthManager,
    connection: ConnectionHost,
    playbackSession: com.ferrex.android.ui.player.PlaybackSessionViewModel,
    adminTransport: com.ferrex.android.core.admin.AdminTransport? = null,
    layoutPreferences: com.ferrex.android.core.browse.LayoutPreferenceRepository? = null,
    collectionSaveController: CollectionSaveController? = null,
    collectionAuthoringController: com.ferrex.android.core.collections.CollectionAuthoringController? = null,
    collectionOccurrenceResolver: com.ferrex.android.core.collections.CollectionOccurrenceResolver? = null,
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
    playsFromTransport: PlaysFromTransport? = null,
    playbackTicketTransport: PlaybackTicketTransport? = null,
    playbackStreamUrlFactory: PlaybackStreamUrlFactory? = null,
    playbackProgressReporter: PlaybackProgressReporter? = null,
    playbackResumeProgressProvider: PlaybackResumeProgressProvider? = null,
    streamingHttpClient: OkHttpClient? = null,
    diagnostics: AndroidDiagnosticsCore? = null,
    tvAuthorization: TvAuthorizationCoordinator? = null,
    channelFeature: com.ferrex.android.tv.ui.channels.TvChannelFeatureBindings? = null,
    ordinaryPlayback: com.ferrex.android.core.di.AndroidOrdinaryPlaybackRoot? = null,
    shellNavigation: TvShellNavigation? = null,
    playbackOpen: Int = 0,
    connectedPlayback: com.ferrex.android.core.di.AndroidConnectedPlaybackRoot? = null,
) {
    val view by connection.view.collectAsState()
    val session by connection.session.collectAsState()
    val setup by connection.setup.collectAsState()
    val picking by connection.pickerOpen.collectAsState()
    val lookingUp by connection.lookingUp.collectAsState()
    val notice by connection.notice.collectAsState()
    // Keep the caller composed, but never retain a diagnostic visit across authority changes.
    val diagnosticsAuthority = diagnosticsAuthorityStamp(view, session)
    var diagnosticsOpen by rememberDiagnosticsOpen(diagnosticsAuthority)
    LaunchedEffect(connection) { connection.diagnostics.collect { diagnosticsOpen = true } }
    LaunchedEffect(playbackOpen) { if (playbackOpen != 0) diagnosticsOpen = false }
    val tvAuthState by tvAuthorization?.tv?.collectAsState() ?: remember { mutableStateOf(TvAuthorizationRootState()) }
    // The lifecycle's SignedOut (or LoginExpired) is the only start of the login flow (D6).
    val loginShown = session == null && !picking && (view?.state is ConnectionState.SignedOut || view?.state is ConnectionState.LoginExpired)
    LaunchedEffect(tvAuthorization, loginShown, tvAuthState.passwordSelected) {
        if (loginShown && !tvAuthState.passwordSelected) tvAuthorization?.openTv()
    }
    fun act(kind: ConnectionActionKind) = connection.activate(kind)

    // "Set up with your phone": the chooser shows an invite; a phone's link connects like typed
    // input, then this TV's sign-in code goes back to the phone for review.
    val setupScope = rememberCoroutineScope()
    val phoneSetup = remember(connection) { TvPhoneSetup(setupScope, connection::chooseServer) }
    val phoneSetupState by phoneSetup.state.collectAsState()
    var phoneSetupStarted by remember { mutableStateOf<com.ferrex.android.core.auth.tv.TvServerBinding?>(null) }
    // Only a session that begins after the phone's request (not one held while changing server).
    val sessionAtPhoneSetup = remember(phoneSetupState.phoneActive) { session }
    LaunchedEffect(phoneSetupState.phoneActive, session) {
        if (phoneSetupState.phoneActive && session != null && session !== sessionAtPhoneSetup) phoneSetup.signedIn()
    }
    // Sign-in state left from the previous server must never reach the phone.
    val bindingAtPhoneSetup = remember(phoneSetupState.phoneActive) { tvAuthState.binding }
    LaunchedEffect(phoneSetupState.phoneActive, phoneSetupState.connected, tvAuthState) {
        if (!phoneSetupState.phoneActive) { phoneSetupStarted = null; return@LaunchedEffect }
        if (!phoneSetupState.connected) return@LaunchedEffect
        val owner = tvAuthorization ?: return@LaunchedEffect
        val binding = tvAuthState.binding?.takeIf { it != bindingAtPhoneSetup } ?: return@LaunchedEffect
        val feature = tvAuthState.feature
        val code = feature.code
        when {
            tvAuthState.passwordSelected -> phoneSetup.abandon(PHONE_SETUP_PASSWORD)
            tvAuthState.failed -> phoneSetup.abandon(PHONE_SETUP_SIGN_IN_FAILED)
            code != null && tvSignInPresentation(feature).showCode -> phoneSetup.signInCode(binding.serverId, code)
            // The phone is waiting for a code, so get one without asking on the TV.
            tvAuthState.visible && !tvAuthState.connecting && !tvAuthState.preparing &&
                feature.stage == TvSignInStage.Idle && phoneSetupStarted != binding -> {
                phoneSetupStarted = binding
                owner.tvAction(tvAuthState, TvSignInAction.Start)
            }
        }
    }

    // Auth and recovery screens keep Back; a bound session and the lifecycle's own checks do not.
    BackHandler(enabled = session == null && view != null && view?.state !is ConnectionState.Connecting) {
        // Auth and recovery screens intentionally stay on their current state-driven route.
        // Recovery actions provide explicit Sign out, Change server, and Reset connection exits.
    }

    val current = view
    val state = session
    when {
        picking || state == null && current?.state is ConnectionState.NoServer -> {
            DisposableEffect(phoneSetup) {
                phoneSetup.show()
                onDispose { phoneSetup.hide() }
            }
            TvServerConnectScreen(
                view = current,
                currentServer = current?.state?.serverOrNull?.let(com.ferrex.android.core.api.ServerConfig::publicProfile),
                onConnect = connection::chooseServer,
                lookingUp = lookingUp,
                onAction = ::act,
                onCancel = if (picking && current?.state !is ConnectionState.NoServer) connection::pickerCancelled else null,
                phoneSetup = phoneSetupState,
            )
        }
        state == null && (current == null || current.state is ConnectionState.Connecting) -> TvLoadingScreen()
        state == null && current != null && loginShown -> if (tvAuthorization != null && !tvAuthState.passwordSelected) {
            if (tvAuthState.visible) TvAuthorizationHost(tvAuthorization, tvAuthState) else TvLoadingScreen()
        } else TvLoginScreen(
            view = current,
            server = current.state.serverOrNull.orEmpty(),
            setup = setup,
            notice = notice,
            onLogin = authManager::signIn,
            proposedDeviceName = authManager.proposedDeviceName,
            onDeviceNameChanged = {authManager.proposedDeviceName=it},
            onRefreshSetup = connection::refreshSetup,
            onAction = ::act,
            onPhoneSignIn = tvAuthorization?.let { owner -> owner::openTv },
        )
        state == null && current != null -> TvRecoverableScreen(current, current.state.serverOrNull, ::act)
        state != null -> CompositionLocalProvider(LocalRestorations provides state.restorations) { ContentAccessGate(state.serverUrl, state.user.id,
            unavailable = {
                ContentAccessScreen(state.view, tv = true) {
                    TvActionPanel(actions = tvConnectionActions(state.view.actions, onAction = ::act),
                        surfaceKey = "content-access-recovery", autoFocus = true)
                }
            }) {
            TvHomeScreen(
            state = state,
            adminTransport = adminTransport,
            shellNavigation = shellNavigation,
            channelFeature = channelFeature,
            ordinaryPlayback = ordinaryPlayback,
            connectedPlayback = connectedPlayback,
            layoutPreferences = layoutPreferences,
            collectionSaveController = collectionSaveController,
            collectionAuthoringController = collectionAuthoringController,
                        collectionOccurrenceResolver = collectionOccurrenceResolver,
            libraryRepository = libraryRepository,
            libraryIndexTransport = libraryIndexTransport,
            imageRepository = imageRepository,
            imagePipeline = imagePipeline,
            artworkTransport = artworkTransport,
            searchRepository = searchRepository,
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
            onSignOut = { act(ConnectionActionKind.SIGN_OUT) },
            onChangeServer = { act(ConnectionActionKind.CHANGE_SERVER) },
            onResetConnection = { act(ConnectionActionKind.RESET_CONNECTION) },
            onRetryConnection = { act(ConnectionActionKind.RETRY) },
            onOpenDiagnostics = { diagnosticsOpen = true },
            )
        } }
    }

    if (diagnosticsOpen) {
        key(diagnosticsAuthority) {
            // A separate full-screen window owns focus/input while the exact caller stays alive.
            TvScaledDialog(
                onDismissRequest = { diagnosticsOpen = false },
                properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
            ) {
                TvAuthorizationSurface {
                    TvDiagnosticsScreen(
                        diagnostics = diagnostics,
                        onBack = { diagnosticsOpen = false },
                    )
                }
            }
        }
    }
}

private const val PHONE_SETUP_PASSWORD = "The TV is signing in with a username and password instead."
private const val PHONE_SETUP_SIGN_IN_FAILED = "The TV connected but couldn't start its sign-in. Finish signing in on the TV."
