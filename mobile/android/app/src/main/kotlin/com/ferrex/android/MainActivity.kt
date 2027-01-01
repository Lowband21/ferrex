package com.ferrex.android

import android.app.PictureInPictureUiState
import android.content.res.Configuration
import android.os.Build
import android.os.Bundle
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.snapshotFlow
import com.ferrex.android.ui.player.LocalPhonePictureInPicture
import com.ferrex.android.ui.player.PhonePictureInPicture
import kotlinx.coroutines.flow.merge
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import com.ferrex.android.core.playback.service.FerrexPlaybackService
import com.ferrex.android.ui.player.PlaybackSessionViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.createSavedStateHandle
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import com.ferrex.android.navigation.PhoneShellViewModel
import com.ferrex.android.core.contentaccess.ContentAccessAuthority
import androidx.activity.ComponentActivity
import androidx.activity.enableEdgeToEdge
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import com.ferrex.android.core.appearance.WindowInLook
import com.ferrex.android.core.appearance.awaitLook
import com.ferrex.android.core.diagnostics.FerrexDiagnosticsApplication
import com.ferrex.android.core.diagnostics.AndroidDisplayDiagnostics
import com.ferrex.android.navigation.FerrexNavGraph
import com.ferrex.android.ui.theme.FerrexTheme

internal object FerrexShellCopy {
    const val MOBILE_TITLE = "Ferrex Mobile"
    const val MOBILE_SUBTITLE = "Media-first phone shell"
    const val MOBILE_BODY = "Resume, shelves, libraries, search, and recovery exits use real server data with no-wipe account controls."

    const val TV_TITLE = "Ferrex TV"
    const val TV_SUBTITLE = "D-pad recovery-first auth"
    const val TV_BODY = "TV recovery actions keep sign-in, server changes, and reset reachable without wiping app data."
}

class MainActivity : ComponentActivity() {
    private var playbackOpen by mutableIntStateOf(0)
    private val picture by lazy { PhonePictureInPicture(this) }
    private var playbackRoot: com.ferrex.android.core.di.AndroidConnectedPlaybackRoot? = null
    private val dependencies by lazy {
        (application as FerrexDiagnosticsApplication).playbackDependencies()
    }

    private fun applyNativeQaWindow(intent: android.content.Intent?) {
        if (!BuildConfig.DEBUG || intent?.hasExtra("ferrex.remote.qa.keep_screen_on") != true) return
        val flag = android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON
        if (intent.getBooleanExtra("ferrex.remote.qa.keep_screen_on", false)) window.addFlags(flag)
        else window.clearFlags(flag)
    }
    /** Explicit debug diagnostics use the existing ordinary control owner. No load/runtime is created. */
    private fun applyNativeQaControl(intent: android.content.Intent) {
        if(!BuildConfig.DEBUG) return
        val root=playbackRoot ?: return
        if(intent.hasExtra("ferrex.remote.qa.fast_samples")) root.remote.qaNativeSampling=intent.getBooleanExtra("ferrex.remote.qa.fast_samples",false)
        val host=root.host
        if(host.activeRoute==null) return
        val control=when {
            intent.hasExtra("ferrex.remote.qa.rate_ppm") -> {
                val ppm=intent.getIntExtra("ferrex.remote.qa.rate_ppm",1_000_000)
                if(ppm !in setOf(970_000,1_000_000,1_030_000)) return
                com.ferrex.android.core.playback.PlaybackControl.Parameters(androidx.media3.common.PlaybackParameters(ppm/1_000_000f))
            }
            intent.hasExtra("ferrex.remote.qa.seek_ms") -> com.ferrex.android.core.playback.PlaybackControl.Seek(intent.getLongExtra("ferrex.remote.qa.seek_ms",-1))
            intent.hasExtra("ferrex.remote.qa.playing") -> com.ferrex.android.core.playback.PlaybackControl.SetPlaying(intent.getBooleanExtra("ferrex.remote.qa.playing",false))
            else -> return
        }
        val accepted=host.dispatchControl(control,origin=com.ferrex.android.core.playback.PlaybackInputOrigin.Local)
        android.util.Log.d("FerrexRemote","ordinary_qa_control control=$control accepted=$accepted local_us=${android.os.SystemClock.elapsedRealtimeNanos()/1000}")
    }
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        awaitLook((application as FerrexDiagnosticsApplication).look)
        applyNativeQaWindow(intent)
        if (intent?.action == FerrexPlaybackService.ACTION_OPEN_PLAYBACK) playbackOpen++
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT),
        )
        val dependencies = this.dependencies
        val connectedPlayback = dependencies.connectedPlayback().also { playbackRoot=it }
        // The coordinator outlives this Activity, so a recreated Activity or a Recents relaunch
        // must not replay the link it was first opened with; onNewIntent delivers each new one.
        val freshIntent = savedInstanceState == null &&
            ((intent?.flags ?: 0) and android.content.Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) == 0
        if (freshIntent) {
            dependencies.tvAuthorization.acceptLink(intent?.dataString)
            dependencies.connection.offerConnectionLink(intent?.dataString)
            dependencies.tvSetup.acceptLink(intent?.dataString)
        }
        val shell = ViewModelProvider(this, viewModelFactory {
            initializer {
                PhoneShellViewModel(createSavedStateHandle(), dependencies.connection.session,
                    ContentAccessAuthority.state, PhoneShellViewModel.resolver(dependencies.libraryRepository),
                    layoutPreferences = dependencies.layoutPreferences, searchRepository = dependencies.searchRepository)
            }
        })[PhoneShellViewModel::class.java]
        val playbackSession = ViewModelProvider(this, viewModelFactory {
            initializer { PlaybackSessionViewModel(applicationContext, dependencies.playbackSessions, dependencies.streamingHttpClient) }
        })[PlaybackSessionViewModel::class.java]
        AndroidDisplayDiagnostics.logCurrentDisplay(this, window)
        setContent {
            WindowInLook(window)
            val host = connectedPlayback.host
            LaunchedEffect(host) {
                merge(host.updates, host.controlChanges, snapshotFlow { host.presentationVisit })
                    .collect { picture.hostChanged() }
            }
            FerrexTheme {
                CompositionLocalProvider(LocalPhonePictureInPicture provides picture) {
                    FerrexNavGraph(
                        authManager = dependencies.authManager,
                        connection = dependencies.connection,
                        adminTransport = dependencies.adminTransport,
                        artworkTransport = dependencies.artworkTransport,
                        tvAuthorization = dependencies.tvAuthorization,
                        tvSetup = dependencies.tvSetup,
                        playbackSession = playbackSession,
                        playbackOpen = playbackOpen,
                        ordinaryPlayback = connectedPlayback.ordinaryPlayback,
                        connectedPlayback = connectedPlayback,
                        channelFeature = connectedPlayback.channelFeature,
                        channelPlayLocal = connectedPlayback::playChannelLocal, channelNextLocal = connectedPlayback::nextChannelTurn,
                        shell = shell,
                        libraryRepository = dependencies.libraryRepository,
                        libraryIndexTransport = dependencies.libraryIndexTransport,
                        imageRepository = dependencies.imageRepository,
                        imagePipeline = dependencies.imagePipeline,
                        homeController = dependencies.homeController,
                        continueWatchingRepository = dependencies.continueWatchingRepository,
                        watchRepository = dependencies.watchRepository,
                        watchStateInvalidationBus = dependencies.watchStateInvalidationBus,
                        searchRepository = dependencies.searchRepository,
                        collectionSaveController = dependencies.collectionSaveController,
                        collectionAuthoringController = dependencies.collectionAuthoringController,
                        collectionViewQueryReader = dependencies.collectionViewQueryReader,
                        collectionViewQueryOwner = dependencies.collectionViewQueryOwner,
                        collectionOccurrenceResolver = dependencies.collectionOccurrenceResolver,
                        playsFromTransport = dependencies.playsFromTransport,
                        playbackTicketTransport = dependencies.playbackTicketTransport,
                        playbackStreamUrlFactory = dependencies.playbackStreamUrlFactory,
                        playbackProgressReporter = dependencies.playbackProgressReporter,
                        playbackResumeProgressProvider = dependencies.playbackResumeProgressProvider,
                        streamingHttpClient = dependencies.streamingHttpClient,
                        diagnostics = dependencies.diagnostics,
                    )
                }
            }
        }
    }

    override fun onUserLeaveHint() {
        super.onUserLeaveHint()
        picture.userLeave()
    }

    override fun onPictureInPictureModeChanged(inPicture: Boolean, newConfig: Configuration) {
        super.onPictureInPictureModeChanged(inPicture, newConfig)
        picture.modeChanged(inPicture)
    }

    override fun onPictureInPictureUiStateChanged(state: PictureInPictureUiState) {
        super.onPictureInPictureUiStateChanged(state)
        if (Build.VERSION.SDK_INT >= 35 && state.isTransitioningToPip) picture.startTransition()
    }

    override fun onPause() {
        picture.paused()
        super.onPause()
    }

    override fun onResume() {
        super.onResume()
        picture.resumed()
    }

    override fun onDestroy() {
        picture.destroy()
        super.onDestroy()
    }

    override fun onNewIntent(intent: android.content.Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        if (intent.action == FerrexPlaybackService.ACTION_OPEN_PLAYBACK) playbackOpen++
        applyNativeQaWindow(intent)
        applyNativeQaControl(intent)
        dependencies.tvAuthorization.acceptLink(intent.dataString)
        dependencies.connection.offerConnectionLink(intent.dataString)
        dependencies.tvSetup.acceptLink(intent.dataString)
    }
}
