package com.ferrex.android.qa

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import com.ferrex.android.core.auth.AuthConnectionHealth
import com.ferrex.android.core.auth.AuthenticatedConnectionSurface
import com.ferrex.android.core.auth.connectionRecoveryUi
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.HomeShelf
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.tvfocus.TvHomeFocusPolicy
import com.ferrex.android.core.watch.ContinueWatchingState
import com.ferrex.android.tv.ui.TvDiagnosticsScreen
import com.ferrex.android.tv.ui.TvHomeContent
import com.ferrex.android.tv.ui.TvMediaDetailScreen
import com.ferrex.android.tv.ui.TvRecoverableScreen
import com.ferrex.android.tv.ui.foundation.rememberTvFocusRestorer
import com.ferrex.android.ui.qa.FerrexVisualQaFixtures
import com.ferrex.android.ui.qa.VisualQaScenario
import com.ferrex.android.ui.qa.VisualQaScenarioKind

internal fun supportsProductionDesignStory(story: VisualQaScenario): Boolean = story.kind in setOf(
    VisualQaScenarioKind.TvHomeFocus,
    VisualQaScenarioKind.TvDetailFocus,
    VisualQaScenarioKind.TvRecoveryFocus,
    VisualQaScenarioKind.TvDiagnosticsFocus,
)

/** Flavor-specific access to the real TV implementation, never copies of TV card/focus styling. */
@Composable
internal fun renderFlavorProductionStory(story: VisualQaScenario, onExit: () -> Unit): Boolean {
    when (story.kind) {
        VisualQaScenarioKind.TvHomeFocus -> ProductionTvBrowseStory(onExit)
        VisualQaScenarioKind.TvDetailFocus -> ProductionTvDetailStory(FerrexVisualQaFixtures.movieRoute, onExit)
        VisualQaScenarioKind.TvRecoveryFocus -> TvRecoverableScreen(
            state = FerrexVisualQaFixtures.recoverableFailureState,
            onRetry = {}, onSignOut = {}, onChangeServer = {}, onResetConnection = {}, onOpenDiagnostics = {},
        )
        VisualQaScenarioKind.TvDiagnosticsFocus -> TvDiagnosticsScreen(diagnostics = null, onBack = onExit)
        else -> return false
    }
    return true
}

@Composable
private fun ProductionTvBrowseStory(onExit: () -> Unit) {
    var detail by remember { mutableStateOf<MediaRouteArgs?>(null) }
    var notice by remember { mutableStateOf<String?>(null) }
    val focusRestorer = rememberTvFocusRestorer(TvHomeFocusPolicy.SCREEN_HOME)
    val state = remember { FerrexVisualQaFixtures.staleAuthenticatedState.copy(connectionHealth = AuthConnectionHealth.Online, offlineReason = null) }
    val scope = remember { ServerCacheScope.from(state.serverUrl, state.user.id) }
    val cards = remember {
        listOf(FerrexVisualQaFixtures.movieRoute, FerrexVisualQaFixtures.seriesRoute).map { route ->
            val movie = route.mediaType == BrowseMediaType.Movie
            LibraryMediaCard(
                stableKey = route.stableKey,
                title = if (movie) FerrexVisualQaFixtures.movieDetail.title else FerrexVisualQaFixtures.seriesDetail.title,
                subtitle = if (movie) "Synthetic movie" else "Synthetic series",
                libraryName = "Design preview",
                route = route,
                imageKey = null,
                publicFallbackPath = null,
                releaseDate = null,
            )
        }
    }
    val selected = detail
    if (selected != null) {
        ProductionTvDetailStory(selected, onBack = { detail = null })
    } else {
        TvHomeContent(
            state = state,
            repositoryState = null,
            continueState = ContinueWatchingState(),
            movieLibraryInfos = emptyList(), seriesLibraryInfos = emptyList(),
            movieLibraries = emptyList(), seriesLibraries = emptyList(),
            selectedTab = HomeLibraryTab.Movies, onSelectedTab = {},
            selectedMovieLibraryId = null, selectedSeriesLibraryId = null,
            selectedMovieInfo = null, selectedSeriesInfo = null,
            onSelectedMovieLibrary = {}, onSelectedSeriesLibrary = {},
            shelves = listOf(HomeShelf("Production poster rail", "Synthetic owned-library fixtures", cards.size, cards.size, cards)),
            imageResolutions = emptyMap(), imageLoader = null, scope = scope,
            focusRestorer = focusRestorer,
            searchAvailable = false,
            playbackNotice = notice,
            connectionStatus = state.connectionRecoveryUi(AuthenticatedConnectionSurface.Home),
            onRetryContinueWatching = { notice = "Preview only: no server connection" },
            onRetryConnection = { notice = "Preview only: no server connection" },
            onOpenSearch = {}, onOpenGrid = {}, onOpenDetail = { detail = it },
            onRetryLibraries = {}, onSyncSelected = {}, onClearSelected = {}, onClearAll = {},
            onSignOut = onExit, onChangeServer = {}, onResetConnection = {}, onOpenDiagnostics = {},
        )
    }
}

@Composable
private fun ProductionTvDetailStory(route: MediaRouteArgs, onBack: () -> Unit) {
    val scope = remember { ServerCacheScope.from(FerrexVisualQaFixtures.ServerLabel, FerrexVisualQaFixtures.user.id) }
    var notice by remember { mutableStateOf<String?>("Synthetic preview; playback and server mutations are unavailable.") }
    val unavailable = { notice = "Preview only: no server mutation or playback was performed." }
    // The production detail's Back is its shell's; the story is its own shell.
    androidx.activity.compose.BackHandler(onBack = onBack)
    TvMediaDetailScreen(
        detailResult = if (route.mediaType == BrowseMediaType.Series) FerrexVisualQaFixtures.seriesDetailResult else FerrexVisualQaFixtures.movieDetailResult,
        watchState = FerrexVisualQaFixtures.watchState,
        libraryFreshness = LibraryFreshness.Empty,
        imageResolutions = emptyMap(), imageLoader = null, scope = scope,
        playbackNotice = notice,
        connectionStatus = FerrexVisualQaFixtures.staleAuthenticatedState.connectionRecoveryUi(AuthenticatedConnectionSurface.Detail),
        onBack = onBack,
        onRetryConnection = unavailable, onRetryCacheSync = unavailable,
        onClearSelectedCache = unavailable, onClearAllCache = unavailable,
        onChangeServer = unavailable, onResetConnection = unavailable, onRetryWatch = unavailable,
        onClearProgress = { unavailable() }, onMarkMovieWatched = { _, _ -> unavailable() },
        onMarkEpisodeWatched = { _, _ -> unavailable() }, onMarkSeriesWatched = { _, _ -> unavailable() },
        onPlaybackContract = { unavailable() }, onOpenDetail = { unavailable() }, onOpenDiagnostics = unavailable,
    )
}
