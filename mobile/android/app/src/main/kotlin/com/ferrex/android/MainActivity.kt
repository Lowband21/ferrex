package com.ferrex.android

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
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
    private val dependencies by lazy {
        (application as FerrexDiagnosticsApplication).sessionRuntime.getOrStart("Ferrex Android")
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val dependencies = this.dependencies
        AndroidDisplayDiagnostics.logCurrentDisplay(this, window)
        setContent {
            FerrexTheme {
                FerrexNavGraph(
                    authManager = dependencies.authManager,
                    libraryRepository = dependencies.libraryRepository,
                    libraryIndexTransport = dependencies.libraryIndexTransport,
                    imageRepository = dependencies.imageRepository,
                    imagePipeline = dependencies.imagePipeline,
                    continueWatchingRepository = dependencies.continueWatchingRepository,
                    watchRepository = dependencies.watchRepository,
                    watchStateInvalidationBus = dependencies.watchStateInvalidationBus,
                    searchRepository = dependencies.searchRepository,
                    collectionSaveController = dependencies.collectionSaveController,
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
