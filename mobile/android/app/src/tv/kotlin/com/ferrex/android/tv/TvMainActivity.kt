package com.ferrex.android.tv

import android.os.Bundle
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewmodel.initializer
import androidx.lifecycle.viewmodel.viewModelFactory
import com.ferrex.android.ui.player.PlaybackSessionViewModel
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import com.ferrex.android.core.diagnostics.FerrexDiagnosticsApplication
import com.ferrex.android.core.diagnostics.AndroidDisplayDiagnostics
import com.ferrex.android.tv.navigation.TvFerrexNavGraph
import com.ferrex.android.ui.theme.FerrexTheme

class TvMainActivity : ComponentActivity() {
    private val dependencies by lazy {
        (application as FerrexDiagnosticsApplication).sessionRuntime.getOrStart("Ferrex Android TV")
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val dependencies = this.dependencies
        val connectedPlayback = dependencies.connectedPlayback()
        val channelFeature = com.ferrex.android.tv.ui.channels.TvChannelFeatureBindings(
            connectedPlayback.channelFeature, connectedPlayback::playChannelLocal, connectedPlayback::nextChannelTurn)
        val playbackSession = ViewModelProvider(this, viewModelFactory {
            initializer { PlaybackSessionViewModel(applicationContext, dependencies.playbackSessions, dependencies.streamingHttpClient) }
        })[PlaybackSessionViewModel::class.java]
        AndroidDisplayDiagnostics.logCurrentDisplay(this, window)
        setContent {
            FerrexTheme(tv = true) {
                TvFerrexNavGraph(
                    authManager = dependencies.authManager,
                    tvAuthorization = dependencies.tvAuthorization,
                    channelFeature = channelFeature,
                    ordinaryPlayback = connectedPlayback.ordinaryPlayback,
                    playbackSession = playbackSession,
                    layoutPreferences = dependencies.layoutPreferences,
                    collectionSaveController = dependencies.collectionSaveController,
                    collectionOccurrenceResolver = dependencies.collectionOccurrenceResolver,
                    libraryRepository = dependencies.libraryRepository,
                    libraryIndexTransport = dependencies.libraryIndexTransport,
                    imageRepository = dependencies.imageRepository,
                    imagePipeline = dependencies.imagePipeline,
                    searchRepository = dependencies.searchRepository,
                    homeController = dependencies.homeController,
                    continueWatchingRepository = dependencies.continueWatchingRepository,
                    watchRepository = dependencies.watchRepository,
                    watchStateInvalidationBus = dependencies.watchStateInvalidationBus,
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
