package com.ferrex.android.ui

import android.app.Application
import android.view.MotionEvent.ACTION_DOWN
import android.view.MotionEvent.ACTION_MOVE
import android.view.MotionEvent.ACTION_UP
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.material3.LocalContentColor
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.admin.ServerSample
import com.ferrex.android.core.api.PlaysFrom
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.browse.BrowseFilterField
import com.ferrex.android.core.browse.BrowseSortField
import com.ferrex.android.core.browse.CollectionViewMode
import com.ferrex.android.core.browse.LibraryBrowseControlsCallbacks
import com.ferrex.android.core.browse.LibraryBrowseControlsState
import com.ferrex.android.core.browse.LibraryIndexCapabilities
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.core.channels.SampleChannels
import com.ferrex.android.core.collections.CollectionSaveController
import com.ferrex.android.core.collections.CollectionSaveState
import com.ferrex.android.core.connection.SaveServer
import com.ferrex.android.core.connection.testView
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.detail.SampleDetails
import com.ferrex.android.core.home.HomeEnrollment
import com.ferrex.android.core.home.HomePresentationActions
import com.ferrex.android.core.home.HomeRow
import com.ferrex.android.core.home.HomeRowKind
import com.ferrex.android.core.home.HomeRowState
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.ui.admin.PhoneScreen
import com.ferrex.android.ui.channels.PhoneChannelsScreen
import com.ferrex.android.ui.collections.PhoneCollectionsScreen
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FerrexStatusAction
import com.ferrex.android.ui.connections.ConnectionPosters
import com.ferrex.android.ui.connections.LibraryPage
import com.ferrex.android.ui.detail.PhoneDetailScreen
import com.ferrex.android.ui.diagnostics.PhoneDiagnosticsScreen
import com.ferrex.android.ui.home.AuthenticatedPhoneShell
import com.ferrex.android.ui.home.PhoneBrowseHeaderPresentation
import com.ferrex.android.ui.home.PhoneBrowsePanels
import com.ferrex.android.ui.home.PhoneCollectionBuilderScreen
import com.ferrex.android.ui.home.PhoneHomeManagementBinding
import com.ferrex.android.ui.home.PhoneHomeManagementRow
import com.ferrex.android.ui.home.PhoneHomeManagementScreen
import com.ferrex.android.ui.home.PhoneLibraryViewMode
import com.ferrex.android.ui.home.SearchDestinationContent
import com.ferrex.android.ui.library.PhoneBrowseQueryEditor
import com.ferrex.android.ui.player.FilmDetails
import com.ferrex.android.ui.player.FilmNote
import com.ferrex.android.ui.player.FilmSources
import com.ferrex.android.ui.player.QualityScale
import com.ferrex.android.ui.qa.FerrexVisualQaFixtures
import com.ferrex.android.ui.recovery.ConnectionActions
import com.ferrex.android.ui.recovery.ContentAccessScreen
import com.ferrex.android.ui.recovery.PhoneLoginScreen
import com.ferrex.android.ui.recovery.PhoneRecoverableScreen
import com.ferrex.android.ui.recovery.PhoneServerConnectScreen
import com.ferrex.android.ui.search.PhoneSearchActions
import com.ferrex.android.ui.search.builderScreenPresentation
import com.ferrex.android.ui.search.episodeMatches
import com.ferrex.android.ui.search.reviewing
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.connectivity.FilmDetail
import com.ferrex.connectivity.FilmQuality
import com.ferrex.connectivity.FilmScale
import com.ferrex.connectivity.FilmSource
import com.ferrex.connectivity.FilmSpeed
import com.ferrex.connectivity.FilmStep
import com.ferrex.presentation.core.ConnectionState
import com.ferrex.presentation.core.SignedOutReason
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** The phone's pages under a change of the look, see [inEveryLook]. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w360dp-h760dp-port-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
internal class PhoneLookTest {
    private val library = "00000000-0000-4000-8000-000000000002"
    private val scope = verifiedTestScope("https://fixture.invalid", "00000000-0000-4000-8000-000000000001", listOf(library))
    private val online = AuthenticatedConnectionUi(true, false, false, "", "", "Retry", false, true, null)

    private fun phone(page: @Composable () -> Unit) = RenderedScreen(1080, 2280, television = false) { FerrexTheme { page() } }

    private fun home(covers: Covers): RenderedScreen {
        val posters = ConnectionPosters(library, covers)
        val entry = posters.entry(scope)
        return phone {
            posters.Home(entry, HomePresentationActions(onDetails = { _, _ -> }, onPlay = { _, _ -> }, onSave = { _, _, _, _ -> }),
                feature = posters.watching)
        }
    }

    @Test(timeout = 300_000)
    fun home() = inEveryLook("phone-home") { covers -> home(covers) }

    @Test(timeout = 300_000)
    fun homeFurtherDown() = inEveryLook("phone-home-scrolled") { covers -> home(covers).apply { scroll(900f) } }

    /** With a finger that comes to rest before it leaves the screen. */
    private fun RenderedScreen.scroll(distance: Float) {
        touch(ACTION_DOWN, 540f, 1800f)
        for (step in 1..10) {
            advanceFrames(1)
            touch(ACTION_MOVE, 540f, 1800f - distance * step / 10)
        }
        advanceFrames(10)
        touch(ACTION_UP, 540f, 1800f - distance)
        settle()
    }

    private fun films(name: String, layout: PhoneLibraryViewMode, grouped: BrowseSortField? = null,
        steps: RenderedScreen.() -> Unit = {}) = inEveryLook(name) { covers ->
        val posters = ConnectionPosters(library, covers)
        val header = PhoneBrowseHeaderPresentation("Films", layout, 1, {}, {}, {}, PhoneBrowsePanels(), countLabel = "9 titles")
        phone { LibraryPage(posters, scope, library, layout, header, grouped) }.apply(steps)
    }

    @Test(timeout = 300_000)
    fun libraryOfPosters() = films("phone-library", PhoneLibraryViewMode.Posters)

    @Test(timeout = 300_000)
    fun libraryOfWideCards() = films("phone-library-wide", PhoneLibraryViewMode.Wide)

    /** The years stay open as long as a finger is on them. */
    @Test(timeout = 300_000)
    fun jumpingToAYear() = films("phone-library-cursor", PhoneLibraryViewMode.Posters, BrowseSortField.ReleaseDate) {
        val years = nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == "library-group-cursor" }.boundsInRoot
        touch(ACTION_DOWN, years.center.x, years.center.y)
        // Until the light has gone over the covers.
        repeat(2) { settle() }
    }

    private fun collections(name: String, state: (ConnectionPosters) -> CollectionSaveState) = inEveryLook(name) { covers ->
        val posters = ConnectionPosters(library, covers)
        val shown = state(posters)
        phone {
            posters.HomeBackground {
                val jobs = rememberCoroutineScope()
                val controller = remember { CollectionSaveController(SaveServer(), jobs) }
                AuthenticatedPhoneShell(PhoneShellDestination.Collections, {}, inspectionTitle = shown.inspection?.title,
                    connection = online) { padding ->
                    PhoneCollectionsScreen(shown, controller, posters.images, posters.loader, scope.canonicalServerUrl, rememberLazyGridState(),
                        { _, _ -> }, { member -> posters.cards.find { it.route.mediaId == member.mediaId.id } }, {}, {},
                        Modifier.padding(padding), CollectionViewMode.Posters, imageScope = scope)
                }
            }
        }
    }

    @Test(timeout = 300_000)
    fun collections() = collections("phone-collections") { it.shelves }

    @Test(timeout = 300_000)
    fun aCollection() = collections("phone-collection") { it.shelf("00000000-0000-4000-8000-000000000003") }

    @Test(timeout = 300_000)
    fun sortAndFilter() = inEveryLook("phone-sort-filter") {
        val state = LibraryBrowseControlsState(library = LibraryInfo(library, "Films", LibraryKind.Movies), capabilities =
            LibraryIndexCapabilities(true, true, BrowseSortField.entries, BrowseFilterField.entries, 1000))
        phone {
            SelectedBackgroundHost(enabled = true) { PhoneBrowseQueryEditor(state, LibraryBrowseControlsCallbacks({}, {}, {}, {}, {})) }
        }
    }

    private fun shell(destination: PhoneShellDestination, page: @Composable (PaddingValues) -> Unit) = phone {
        SelectedBackgroundHost(enabled = true) { AuthenticatedPhoneShell(destination, {}, connection = online, content = page) }
    }

    @Test(timeout = 300_000)
    fun homeManagement() = inEveryLook("phone-home-management") {
        val rows = listOf("Recently added", "Short movies", "Documentaries", "Thrillers").mapIndexed { index, title ->
            val row = HomeRow("row_$index", HomeRowKind.Collection, title, index, pinned = index == 0, hidden = false,
                state = HomeRowState.Ready, items = emptyList(), can_copy = true, reason = "From your libraries")
            PhoneHomeManagementRow(row, row.preference())
        }
        val feature = PhoneHomeManagementBinding(rows, HomeEnrollment.Configured, setOf("row_1"), canEdit = true, message = null,
            onHidden = { _, _ -> }, onPinned = { _, _ -> }, onMove = { _, _ -> }, onSave = {}, onCancel = {})
        shell(PhoneShellDestination.Home) { padding ->
            PhoneHomeManagementScreen(feature, choosing = false, contentPadding = padding, onChooseRows = {}, onSkip = {},
                onOpenCollections = {}, onCopyName = {}, canChangeCollectionRows = true, onAddCollection = {}, onRemoveCollection = {},
                needsReload = false, onReload = {})
        }
    }

    private val search = builderScreenPresentation(PhoneSearchActions({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}))

    @Test(timeout = 300_000)
    fun searching() = inEveryLook("phone-search") {
        val found = search.episodeMatches()
        shell(PhoneShellDestination.Search) { padding ->
            SearchDestinationContent(padding, found, online, {}, null, {}, {}, {}, {}, {}, {})
        }
    }

    @Test(timeout = 300_000)
    fun buildingACollection() = inEveryLook("phone-builder") {
        val draft = search.reviewing()
        shell(PhoneShellDestination.Collections) { padding -> PhoneCollectionBuilderScreen(padding, draft, true) {} }
    }

    private val address = "https://home.example"

    /** Without an account the pages wear the look of the last one. */
    @Test(timeout = 300_000)
    fun connecting() = inEveryLook("phone-connect") {
        phone { PhoneServerConnectScreen(null, address, onConnect = { error("nobody pressed it") }, onAction = {}) }
    }

    @Test(timeout = 300_000)
    fun signingIn() = inEveryLook("phone-sign-in") {
        val view = testView(ConnectionState.SignedOut(address, SignedOutReason.SIGNED_OUT))
        phone {
            PhoneLoginScreen(view, address, setup = null, notice = "Your account was signed out. Sign in again.",
                onLogin = { _, _, _, _ -> error("nobody pressed it") }, onRefreshSetup = {}, onAction = {})
        }
    }

    @Test(timeout = 300_000)
    fun withoutTheServer() = inEveryLook("phone-recovery") {
        phone { PhoneRecoverableScreen(FerrexVisualQaFixtures.recoverableFailureState, address) {} }
    }

    @Test(timeout = 300_000)
    fun withoutAccess() = inEveryLook("phone-no-access") {
        val view = FerrexVisualQaFixtures.recoverableFailureState
        phone { ContentAccessScreen(view) { ConnectionActions(view.actions) {} } }
    }

    @Test(timeout = 300_000)
    fun diagnostics() = inEveryLook("phone-diagnostics") { phone { PhoneDiagnosticsScreen(null) {} } }

    private fun title(name: String, title: SampleDetails.() -> DetailLoadResult) = inEveryLook(name, onPicture = false) { covers ->
        val sample = SampleDetails(covers)
        val shown = sample.title()
        phone { TitlePage(sample, shown) }
    }

    @Test(timeout = 300_000)
    fun aFilm() = title("phone-film") { movie() }

    @Test(timeout = 300_000)
    fun aSeries() = title("phone-series") { series() }

    @Composable
    private fun TitlePage(sample: SampleDetails, title: DetailLoadResult) =
        CompositionLocalProvider(LocalContentColor provides ModernBrowseTheme.Text) {
            PhoneDetailScreen(
                detailResult = title, watchState = sample.watching(), imageResolutions = sample.art, imageLoaderAvailable = true,
                imageLoader = sample.loader, scope = sample.scope, preparedPlaybackContract = null, connectionStatus = online,
                actionNotice = null, onBack = {}, onRetryConnection = {}, onRetryCacheSync = {}, onClearSelectedCache = {},
                onClearAllCache = {}, onChangeServer = {}, onResetConnection = {}, onRetryWatch = {}, onRetryEpisodes = {},
                onClearProgress = {}, onMarkMovieWatched = { _, _ -> }, onMarkEpisodeWatched = { _, _ -> },
                onMarkSeriesWatched = { _, _ -> }, onPlaybackContract = {}, onSave = {}, callerLabel = "library", onConnections = {},
                playsFrom = if (title is DetailLoadResult.Movie) PlaysFrom("From North TV") else PlaysFrom("North TV does not answer", isAway = true),
            )
        }

    /** The covers of channels have inks of their own. */
    private val inks = listOf(0x51CEC0, 0x8EAFE2, 0xA39CDF, 0xB0CB88)

    private fun channels(name: String, visit: SampleChannels.() -> Unit) = SampleChannels().use { channels ->
        channels.visit()
        inEveryLook(name, inks) {
            shell(PhoneShellDestination.Channels) { padding ->
                PhoneChannelsScreen(channels.feature, null, emptyMap(), null, {}, {}, { _, _ -> }, {}, Modifier.padding(padding))
            }
        }
    }

    @Test(timeout = 300_000)
    fun guide() = channels("phone-guide") {}

    @Test(timeout = 300_000)
    fun aChannel() = channels("phone-channel") { open() }

    @Test(timeout = 300_000)
    fun aNewChannel() = channels("phone-channel-editor") { begin() }

    @Test(timeout = 300_000)
    @Config(sdk = [35], qualifiers = "en-rGB-w411dp-h914dp-420dpi")
    fun settings() = ServerSample.troubled().use { server ->
        inEveryLook("phone-settings") { covers -> PhoneScreen(server, covers = covers).apply { until("Two things need you") } }
    }

    private fun server(name: String, onPicture: Boolean = true, steps: PhoneScreen.() -> Unit = {}) =
        ServerSample.troubled().use { server ->
            inEveryLook(name, onPicture = onPicture) { covers ->
                PhoneScreen(server, covers = covers).apply {
                    tap("Server")
                    // Each comes with an answer of its own.
                    for (words in listOf("Running. Two things need you.", "3 people are watching", "Scanning, 312 of 1,204 folders",
                        "14 jobs failed")) until(words)
                    steps()
                }
            }
        }

    @Test(timeout = 300_000)
    @Config(sdk = [35], qualifiers = "en-rGB-w411dp-h914dp-420dpi")
    fun aServer() = server("phone-server")

    @Test(timeout = 300_000)
    @Config(sdk = [35], qualifiers = "en-rGB-w411dp-h914dp-420dpi")
    fun aQuestion() = server("phone-question", onPicture = false) { tap("Stop Arrival for Anna") }

    @Test(timeout = 300_000)
    @Config(sdk = [35], qualifiers = "en-rGB-w411dp-h914dp-420dpi")
    fun whatNeedsSomebody() = server("phone-server-issues", onPicture = false) { tap("server.issues") }

    private fun message(name: String, kind: FeedbackKind, onPicture: Boolean = true, steps: RenderedScreen.() -> Unit = {}) =
        inEveryLook(name, onPicture = onPicture) {
            shell(PhoneShellDestination.Home) {
                FerrexFeedback("Couldn’t save the channel", "The server did not answer.", kind,
                    action = FerrexStatusAction("Try again") {})
            }.apply(steps)
        }

    @Test(timeout = 300_000)
    fun aMessage() = message("phone-message", FeedbackKind.WarningToast)

    @Test(timeout = 300_000)
    fun aMessageInTheWay() = message("phone-message-dialog", FeedbackKind.Alert, onPicture = false)

    /** A button in the corner leads back to it. */
    @Test(timeout = 300_000)
    fun aMessagePutAside() = message("phone-message-later", FeedbackKind.Alert) { tap("feedback.dismiss") }

    @Test(timeout = 300_000)
    @Config(qualifiers = "w760dp-h360dp-land-xxhdpi")
    fun playerOptions() = inEveryLook("phone-player", onPicture = false) {
        RenderedScreen(2280, 1080, television = false) {
            FerrexTheme {
                Box(Modifier.fillMaxSize().background(Color.DarkGray)) {
                    FilmNote("Converted to 1080p", true, Modifier.align(Alignment.TopStart).padding(8.dp))
                    FilmSources(listOf(FilmSource(file = "1", name = "This server", about = "1080p · H.264 · 12 Mb/s", plays = true),
                        FilmSource(file = "2", name = "Aunt Olive", about = "", trouble = "Does not answer"),
                        FilmSource(file = "3", name = "Uncle Bob", about = "720p · HEVC")), {}, Modifier.align(Alignment.CenterStart).width(300.dp))
                    FilmDetails(listOf(FilmDetail("Picture", "1080p H.264"), FilmDetail("Sound", "English, 5.1"),
                        FilmDetail("Speed", "2.4 times as fast as it plays")), Modifier.align(Alignment.CenterEnd))
                    QualityScale(FilmScale(listOf(
                        FilmStep(FilmQuality.P480, "480p", null, "1.5", 110u, false),
                        FilmStep(FilmQuality.P1080, "1080p", null, "10", 520u, true),
                        FilmStep(FilmQuality.ORIGINAL, "Original", "4K HDR", "62", 920u, false)),
                        FilmSpeed("18 Mb/s", 640u, 640u), FilmQuality.AUTO), {},
                        Modifier.align(Alignment.BottomCenter).padding(horizontal = 24.dp))
                }
            }
        }
    }
}
