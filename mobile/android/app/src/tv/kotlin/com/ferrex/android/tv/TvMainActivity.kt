package com.ferrex.android.tv

import android.content.Intent
import android.os.Bundle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.setValue
import com.ferrex.android.core.playback.service.FerrexPlaybackService
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.createSavedStateHandle
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import com.ferrex.android.ui.player.PlaybackSessionViewModel
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import com.ferrex.android.core.appearance.WindowInLook
import com.ferrex.android.core.appearance.awaitLook
import com.ferrex.android.core.diagnostics.FerrexDiagnosticsApplication
import com.ferrex.android.core.diagnostics.AndroidDisplayDiagnostics
import com.ferrex.android.tv.navigation.TvFerrexNavGraph
import com.ferrex.android.ui.theme.FerrexTheme

class TvMainActivity : ComponentActivity() {
    private var playbackOpen by mutableIntStateOf(0)

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        if (intent.action == FerrexPlaybackService.ACTION_OPEN_PLAYBACK) playbackOpen++
    }

    private val dependencies by lazy {
        (application as FerrexDiagnosticsApplication).playbackDependencies()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        awaitLook((application as FerrexDiagnosticsApplication).look)
        if (intent?.action == FerrexPlaybackService.ACTION_OPEN_PLAYBACK) playbackOpen++
        val dependencies = this.dependencies
        val connectedPlayback = dependencies.connectedPlayback()
        val channelFeature = com.ferrex.android.tv.ui.channels.TvChannelFeatureBindings(
            connectedPlayback.channelFeature, connectedPlayback::playChannelLocal, connectedPlayback::nextChannelTurn,
            playOption = connectedPlayback::playChannelChoice,
            retryRecovery = connectedPlayback::retryChannelRecovery,
            startUpdated = connectedPlayback::playUpdatedLineup,
            captureHomePlay = { key, card, callerCurrent, review, refused ->
                val destination = com.ferrex.android.ui.home.PhonePlaybackDestination.capture(
                    connectedPlayback.companion.state.value, connectedPlayback.localPlaybackSelected)
                val sdk = connectedPlayback.channelFeature.controller.admittedState()
                val loader = sdk.binding == key.binding && sdk.recoveryRestored && sdk.pending == null && !sdk.sending &&
                    sdk.capabilities?.let { if (card.kind == com.ferrex.android.core.channels.HomeChannelKindV1.Personal)
                        it.personalSupported else it.finiteSupported } == true
                if (!destination.local || !loader) null else {
                    // Runs per Home card on each recomposition: only the card whose board is open may project it.
                    val board = sdk.scene.takeIf {
                        it.surface == com.ferrex.android.core.channels.ChannelSurface.TurnBoard && it.channelId == card.channelId
                    }?.let { connectedPlayback.channelFeature.snapshot().board }
                    val resume = when (board) {
                        is com.ferrex.android.core.channels.ChannelBoardReadModel.Finite ->
                            board.definition.id == card.channelId && board.definition.revision == card.definitionRevision &&
                                board.localPlay.action == com.ferrex.android.core.channels.ChannelLocalPlayAction.Resume
                        is com.ferrex.android.core.channels.ChannelBoardReadModel.Personal ->
                            board.definition.id == card.channelId && board.definition.revision == card.definitionRevision &&
                                board.localPlay.action == com.ferrex.android.core.channels.ChannelLocalPlayAction.Resume
                        null -> false
                    }
                    com.ferrex.android.ui.home.HomeChannelLocalPlayAction(if (resume) "Resume" else "Play") {
                        fun current() = callerCurrent() && destination.isCurrent(
                            connectedPlayback.companion.state.value, connectedPlayback.localPlaybackSelected)
                        current() && connectedPlayback.playHomeChannel(key, card, ::current, onAdmitted = {}, onReview = review, onRefused = refused)
                    }
                }
            })
        val playbackSession = ViewModelProvider(this, viewModelFactory {
            initializer { PlaybackSessionViewModel(applicationContext, dependencies.playbackSessions, dependencies.streamingHttpClient) }
        })[PlaybackSessionViewModel::class.java]
        val shellNavigation = ViewModelProvider(this, viewModelFactory {
            initializer {
                com.ferrex.android.tv.navigation.TvShellNavigation(createSavedStateHandle(), dependencies.connection.session,
                    com.ferrex.android.core.contentaccess.ContentAccessAuthority.state,
                    com.ferrex.android.tv.navigation.TvShellNavigation.resolver(dependencies.libraryRepository))
            }
        })[com.ferrex.android.tv.navigation.TvShellNavigation::class.java]
        AndroidDisplayDiagnostics.logCurrentDisplay(this, window)
        setContent {
            WindowInLook(window)
            FerrexTheme(tv = true) {
                TvFerrexNavGraph(
                    authManager = dependencies.authManager,
                    adminTransport = dependencies.adminTransport,
                    connection = dependencies.connection,
                    tvAuthorization = dependencies.tvAuthorization,
                    channelFeature = channelFeature,
                    ordinaryPlayback = connectedPlayback.ordinaryPlayback,
                    connectedPlayback = connectedPlayback,
                    playbackSession = playbackSession,
                    playbackOpen = playbackOpen,
                    shellNavigation = shellNavigation,
                    layoutPreferences = dependencies.layoutPreferences,
                    collectionSaveController = dependencies.collectionSaveController,
                    collectionAuthoringController = dependencies.collectionAuthoringController,
                    collectionOccurrenceResolver = dependencies.collectionOccurrenceResolver,
                    libraryRepository = dependencies.libraryRepository,
                    libraryIndexTransport = dependencies.libraryIndexTransport,
                    imageRepository = dependencies.imageRepository,
                    imagePipeline = dependencies.imagePipeline,
                    artworkTransport = dependencies.artworkTransport,
                    searchRepository = dependencies.searchRepository,
                    homeController = dependencies.homeController,
                    continueWatchingRepository = dependencies.continueWatchingRepository,
                    watchRepository = dependencies.watchRepository,
                    watchStateInvalidationBus = dependencies.watchStateInvalidationBus,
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
