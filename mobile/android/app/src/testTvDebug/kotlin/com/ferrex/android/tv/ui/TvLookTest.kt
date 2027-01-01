package com.ferrex.android.tv.ui

import android.app.Application
import android.view.KeyEvent.KEYCODE_DPAD_CENTER
import android.view.KeyEvent.KEYCODE_DPAD_DOWN
import android.view.KeyEvent.KEYCODE_DPAD_LEFT
import android.view.KeyEvent.KEYCODE_DPAD_RIGHT
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.api.PlaysFrom
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.auth.tv.TvSignInStage
import com.ferrex.android.core.auth.tv.TvSignInState
import com.ferrex.android.core.auth.tv.server
import com.ferrex.android.core.auth.tv.status
import com.ferrex.android.core.browse.BrowseFilterField
import com.ferrex.android.core.browse.BrowseSortField
import com.ferrex.android.core.browse.BrowseSortGroup
import com.ferrex.android.core.browse.BrowseViewMode
import com.ferrex.android.core.browse.HomeLibraryTab
import com.ferrex.android.core.browse.LibraryBrowseControlsCallbacks
import com.ferrex.android.core.browse.LibraryBrowseControlsState
import com.ferrex.android.core.browse.LibraryGroups
import com.ferrex.android.core.browse.LibraryIndexCapabilities
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.channels.SampleChannels
import com.ferrex.android.core.collections.CollectionSaveController
import com.ferrex.android.core.collections.CollectionSaveState
import com.ferrex.android.core.connection.SaveServer
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.detail.SampleDetails
import com.ferrex.android.core.home.HomePresentationActions
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.LibraryInfo
import com.ferrex.android.core.library.LibraryKind
import com.ferrex.android.navigation.TvAuthorizationQr
import com.ferrex.android.tv.ui.auth.tv.TvPhoneSignInIdentity
import com.ferrex.android.tv.ui.auth.tv.TvPhoneSignInScreen
import com.ferrex.android.tv.ui.channels.TvChannelFeatureBindings
import com.ferrex.android.tv.ui.channels.TvChannelsScreen
import com.ferrex.android.tv.ui.channels.tvChannelPresentation
import com.ferrex.android.tv.ui.detail.TvCouchPage
import com.ferrex.android.tv.ui.foundation.RememberTvFocusEntry
import com.ferrex.android.tv.ui.foundation.TvActionPanel
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.tv.ui.foundation.cancelTvFocusEntryOnNavigation
import com.ferrex.android.tv.ui.search.TvSearchPanel
import com.ferrex.android.tv.ui.search.tvSearchPresentation
import com.ferrex.android.ui.Covers
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FerrexStatusAction
import com.ferrex.android.ui.connections.ConnectionPosters
import com.ferrex.android.ui.inEveryLook
import com.ferrex.android.ui.library.LibraryCursor
import com.ferrex.android.ui.qa.FerrexVisualQaFixtures
import com.ferrex.android.ui.recovery.ContentAccessScreen
import com.ferrex.android.ui.search.PhoneSearchActions
import com.ferrex.android.ui.search.builderScreenPresentation
import com.ferrex.android.ui.search.episodeMatches
import com.ferrex.android.ui.theme.FerrexTheme
import kotlinx.coroutines.runBlocking
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** The television's pages under a change of the look, see [inEveryLook]. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w960dp-h540dp-land-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
internal class TvLookTest {
    private val library = "00000000-0000-4000-8000-000000000002"
    private val scope = verifiedTestScope("https://fixture.invalid", "00000000-0000-4000-8000-000000000001", listOf(library))
    private val online = AuthenticatedConnectionUi(true, false, false, "", "", "Retry", false, true, null)
    private val films = LibraryInfo(library, "Films", LibraryKind.Movies)

    private fun television(page: @Composable () -> Unit) =
        RenderedScreen { FerrexTheme { TvUiScaled(TvUiScaleReferenceRows) { page() } } }

    private fun home(covers: Covers): RenderedScreen {
        val posters = ConnectionPosters(library, covers)
        val session = posters.session(scope)
        val visit = TvHomeVisitRetention()
        val restorer = visit.focus
        val actions = HomePresentationActions(onDetails = { _, _ -> }, onPlay = { _, _ -> }, onSave = { _, _, _, _ -> })
        return television {
            val header = remember { FocusRequester() }
            posters.HomeBackground {
                Box(Modifier.fillMaxSize().cancelTvFocusEntryOnNavigation(restorer)) {
                    TvNavigationShell("home", "Home", enabled = true, modalVisible = false, headerFocus = header,
                        onDestination = {}, onDiagnostics = {}, channelsEnabled = true, homeFocusRestorer = restorer) { padding ->
                        TvUnscaled {
                            TvHomeContent(
                                state = session, repositoryState = null, homeFeature = posters.watching,
                                movieLibraryInfos = emptyList(), seriesLibraryInfos = emptyList(),
                                movieLibraries = emptyList(), seriesLibraries = emptyList(),
                                selectedTab = HomeLibraryTab.Movies, onSelectedTab = {}, selectedMovieLibraryId = null,
                                selectedSeriesLibraryId = null, selectedMovieInfo = null, selectedSeriesInfo = null,
                                onSelectedMovieLibrary = {}, onSelectedSeriesLibrary = {}, imageResolutions = posters.images,
                                imageLoader = posters.loader, scope = scope, focusRestorer = restorer, searchAvailable = true,
                                playbackNotice = null, connectionStatus = posters.health, onRetryContinueWatching = {},
                                onRetryConnection = {}, onOpenSearch = {}, onOpenGrid = {}, onOpenDetail = {},
                                onRetryLibraries = {}, onSyncSelected = {}, onClearSelected = {}, onClearAll = {},
                                onSignOut = {}, onChangeServer = {}, onResetConnection = {}, onOpenDiagnostics = {},
                                contentPadding = padding, homeActions = actions, homeHeaderKeys = tvHomeHeaderKeys(true),
                                scrollState = visit.scroll, railStates = visit.rails,
                            )
                        }
                    }
                }
            }
        }
    }

    @Test(timeout = 300_000)
    fun home() = inEveryLook("tv-home") { covers -> home(covers) }

    @Test(timeout = 300_000)
    fun theDrawer() = inEveryLook("tv-drawer") { covers -> home(covers).apply { press(KEYCODE_DPAD_LEFT) } }

    @Test(timeout = 300_000)
    fun aFurtherRowOfHome() = inEveryLook("tv-home-rows") { covers ->
        home(covers).apply { press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_DOWN, KEYCODE_DPAD_RIGHT) }
    }

    private fun library(name: String, layout: BrowseViewMode, grouped: Boolean = false) = inEveryLook(name) { covers ->
        val posters = ConnectionPosters(library, covers)
        val cards = posters.libraryCards.sortedBy { it.title }
        val letters = if (grouped) letters(cards) else null
        val focus = TvFocusRestorer("browse")
        val grid = LazyGridState()
        val actions = tvGridTopActions(personal = null, selectedLibrary = films, awaitingSelection = false, hasCards = true,
            viewMode = layout, onViewModeChanged = {}, onSortFilter = {}, onLibrary = {}, onStatus = {})
        television {
            val header = remember { FocusRequester() }
            val toolbar = remember { FocusRequester() }
            posters.HomeBackground {
                TvNavigationShell("browse", "Browse", enabled = true, modalVisible = false, headerFocus = header,
                    onDestination = {}, onDiagnostics = {}, channelsEnabled = true) {
                    RememberTvFocusEntry(focus)
                    Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        TvBrowseHeader(actions, focus, autoFocus = false, toolbarEntry = toolbar, onMoveDown = { false },
                            countLabel = "9 titles")
                        TvBrowseMediaGrid(cards, layout, posters.images, posters.loader, scope, focus, grid,
                            autoFocus = true, onSelect = {}, presentation = { null }, onPlay = {}, playable = { true },
                            playLabel = { "Play" }, modifier = Modifier.fillMaxWidth().weight(1f), onConnections = {},
                            cursor = letters)
                    }
                }
            }
        }.apply { letters?.let { jump(it) } }
    }

    private fun letters(cards: List<LibraryMediaCard>) = LibraryCursor(requireNotNull(LibraryGroups.create(BrowseSortField.Title,
        cards.mapIndexed { index, card -> BrowseSortGroup(index, card.title.take(1)) }.distinctBy { it.label }, cards.size)))

    /** Moves the remote onto the [letters] and to the next one, whose light then stays halfway over its covers. */
    private fun RenderedScreen.jump(letters: LibraryCursor) {
        repeat(10) { if (!letters.remote) press(KEYCODE_DPAD_RIGHT) }
        check(letters.remote) { "The remote is on ${focused()}" }
        press(KEYCODE_DPAD_DOWN)
        settle()
        runBlocking { letters.sweep.snapTo(.4f) }
        settle()
    }

    @Test(timeout = 300_000)
    fun libraryOfPosters() = library("tv-library", BrowseViewMode.Posters)

    @Test(timeout = 300_000)
    fun libraryOfWideCards() = library("tv-library-wide", BrowseViewMode.Wide)

    @Test(timeout = 300_000)
    fun jumpingToALetter() = library("tv-library-cursor", BrowseViewMode.Wide, grouped = true)

    private fun collections(name: String, state: (ConnectionPosters) -> CollectionSaveState) = inEveryLook(name) { covers ->
        val posters = ConnectionPosters(library, covers)
        val shown = state(posters)
        val opened = shown.inspection?.title
        val focus = TvFocusRestorer("collections")
        television {
            val header = remember { FocusRequester() }
            val sidebar = remember { FocusRequester() }
            val jobs = rememberCoroutineScope()
            val controller = remember { CollectionSaveController(SaveServer(), jobs) }
            posters.HomeBackground {
                TvNavigationShell("collections", opened ?: "Collections", enabled = true, modalVisible = false, headerFocus = header,
                    onDestination = {}, back = opened?.let { TvSidebarBack("Back to Collections", sidebar) {} }, onDiagnostics = {},
                    channelsEnabled = true) { padding ->
                    TvCollectionsScreen(shown, controller, posters.images, posters.loader, scope, focus, rememberLazyGridState(),
                        { _, _ -> }, {}, {}, { member -> posters.cards.find { it.route.mediaId == member.mediaId.id } },
                        contentPadding = padding, wide = false, showHeader = false)
                }
            }
        }
    }

    @Test(timeout = 300_000)
    fun collections() = collections("tv-collections") { it.shelves }

    @Test(timeout = 300_000)
    fun aCollection() = collections("tv-collection") { it.shelf("00000000-0000-4000-8000-000000000003") }

    @Test(timeout = 300_000)
    fun search() = inEveryLook("tv-search") {
        val sample = builderScreenPresentation(PhoneSearchActions({}, {}, {}, {}, {}, {}, {}, {}, {}, {}, {}))
        val found = tvSearchPresentation(sample.episodeMatches())
        val focus = TvFocusRestorer("search")
        television {
            val header = remember { FocusRequester() }
            TvNavigationShell("search", "Search", enabled = true, modalVisible = false, headerFocus = header, onDestination = {},
                onDiagnostics = {}, channelsEnabled = true) { padding ->
                TvSearchPanel(found, focus, {}, padding, showHeader = false)
            }
        }.apply { press(KEYCODE_DPAD_DOWN) }
    }

    @Test(timeout = 300_000)
    fun sortAndFilter() = inEveryLook("tv-sort-filter", onPicture = false) {
        val state = LibraryBrowseControlsState(library = films, capabilities =
            LibraryIndexCapabilities(true, true, BrowseSortField.entries, BrowseFilterField.entries, 1000))
        val focus = TvFocusRestorer("browse")
        television { TvBrowseQueryDialog(state, LibraryBrowseControlsCallbacks({}, {}, {}, {}, {}), focus, "visit") }
    }

    private fun title(name: String, steps: RenderedScreen.() -> Unit = {}, title: SampleDetails.() -> DetailLoadResult) =
        inEveryLook(name, onPicture = false) { covers ->
            val sample = SampleDetails(covers)
            val shown = sample.title()
            television { TitlePage(sample, shown) }.apply(steps)
        }

    @Composable
    private fun TitlePage(sample: SampleDetails, title: DetailLoadResult) {
        val header = remember { FocusRequester() }
        val sidebar = remember { FocusRequester() }
        TvNavigationShell("browse", "Browse", enabled = true, modalVisible = false, headerFocus = header, onDestination = {},
            back = TvSidebarBack("Back to library", sidebar) {}, visit = 1uL, onDiagnostics = {}, channelsEnabled = true) {
            TvMediaDetailScreen(
                detailResult = title, watchState = sample.watching(), libraryFreshness = LibraryFreshness.Fresh(26, 0L),
                imageResolutions = sample.art, imageLoader = sample.loader, scope = sample.scope, playbackNotice = null,
                connectionStatus = online, onBack = {}, onRetryConnection = {}, onRetryCacheSync = {}, onClearSelectedCache = {},
                onClearAllCache = {}, onChangeServer = {}, onResetConnection = {}, onRetryWatch = {}, onClearProgress = {},
                onMarkMovieWatched = { _, _ -> }, onMarkEpisodeWatched = { _, _ -> }, onMarkSeriesWatched = { _, _ -> },
                onBulkWatch = { _, _ -> }, bulkWatchAvailable = true, onPlaybackContract = {}, onOpenDetail = {},
                onOpenDiagnostics = {}, onSave = {}, onConnections = {}, onLeaveToSidebar = { sidebar.requestFocus() },
                retainedCouch = remember { TvCouchPage() },
                playsFrom = if (title is DetailLoadResult.Movie) PlaysFrom("From North TV") else PlaysFrom("North TV does not answer", isAway = true),
            )
        }
    }

    @Test(timeout = 300_000)
    fun aFilm() = title("tv-film") { movie() }

    @Test(timeout = 300_000)
    fun aSeries() = title("tv-series") { series() }

    @Test(timeout = 300_000)
    fun episodes() = title("tv-episodes", { press(KEYCODE_DPAD_DOWN, KEYCODE_DPAD_DOWN) }) { series() }

    @Test(timeout = 300_000)
    fun moreOptions() = title("tv-film-options", {
        repeat(4) { press(KEYCODE_DPAD_RIGHT) }
        press(KEYCODE_DPAD_CENTER)
    }) { movie() }

    /** The covers of channels have inks of their own. */
    private val inks = listOf(0x51CEC0, 0x8EAFE2, 0xA39CDF, 0xB0CB88)

    private fun channels(name: String, visit: SampleChannels.() -> Unit) = SampleChannels().use { channels ->
        channels.visit()
        inEveryLook(name, inks) {
            val guide = tvChannelPresentation(TvChannelFeatureBindings(channels.feature, playLocal = { true }, nextTurn = { true })) { true }
            val focus = TvFocusRestorer("channels")
            television {
                val header = remember { FocusRequester() }
                TvNavigationShell("channels", "Channels", enabled = true, modalVisible = false, headerFocus = header,
                    onDestination = {}, onDiagnostics = {}, channelsEnabled = true, modernTypography = true) { padding ->
                    TvChannelsScreen(guide, focus, emptyMap(), null, channels.scope, onBack = {}, contentPadding = padding,
                        showHeader = false, directoryAutoFocus = true)
                }
            }
        }
    }

    @Test(timeout = 300_000)
    fun guide() = channels("tv-guide") {}

    @Test(timeout = 300_000)
    fun aChannel() = channels("tv-channel") { open() }

    @Test(timeout = 300_000)
    fun aNewChannel() = channels("tv-channel-editor") { begin() }

    @Test(timeout = 300_000)
    fun playerControls() = inEveryLook("tv-player", onPicture = false) {
        val focus = FocusRequester()
        television {
            Box(Modifier.fillMaxSize().background(Color.DarkGray), contentAlignment = Alignment.BottomCenter) {
                TvCompactPlayerControls(1_260_000, 7_260_000, isPlaying = true, audioSummary = "English", subtitleSummary = "Off",
                    safeFocus = focus, onBack = {}, onSeekBack = {}, onPlayPause = {}, onSeekForward = {}, onAudio = {}, onSubtitle = {},
                    bufferedPositionMs = 2_400_000, onDevices = {}, partyOpen = true, onQuality = {}, onDetails = {})
            }
        }.apply {
            focus.requestFocus()
            settle()
        }
    }

    private fun message(name: String, kind: FeedbackKind, onPicture: Boolean = true, steps: RenderedScreen.() -> Unit = {}) =
        inEveryLook(name, onPicture = onPicture) {
            RenderedScreen {
                FerrexTheme(tv = true) {
                    TvUiScaled(TvUiScaleReferenceRows) {
                        val header = remember { FocusRequester() }
                        SelectedBackgroundHost(enabled = true) {
                            TvNavigationShell("browse", "Browse", enabled = true, modalVisible = false, headerFocus = header,
                                onDestination = {}, onDiagnostics = {}, channelsEnabled = true) {
                                FerrexFeedback("Couldn’t save the channel", "The server did not answer.", kind,
                                    action = FerrexStatusAction("Try again") {})
                            }
                        }
                    }
                }
            }.apply(steps)
        }

    @Test(timeout = 300_000)
    fun aMessage() = message("tv-message", FeedbackKind.WarningToast)

    @Test(timeout = 300_000)
    fun aMessageInTheWay() = message("tv-message-dialog", FeedbackKind.Alert, onPicture = false)

    /** A sign below the pages leads back to it. */
    @Test(timeout = 300_000)
    fun aMessagePutAside() = message("tv-message-later", FeedbackKind.Alert) { tap("feedback.dismiss") }

    @Test(timeout = 300_000)
    fun signIn() = inEveryLook("tv-sign-in") {
        television {
            TvPhoneSignInScreen(TvPhoneSignInIdentity(server, "Home", "Living room"),
                TvSignInState(TvSignInStage.Waiting, code = "0123ABCD", status = status()), {},
                { payload, modifier -> TvAuthorizationQr(payload, modifier) }, remainingSeconds = 540)
        }
    }

    @Test(timeout = 300_000)
    fun withoutAccess() = inEveryLook("tv-no-access") {
        val view = FerrexVisualQaFixtures.recoverableFailureState
        television {
            ContentAccessScreen(view, tv = true) {
                TvActionPanel(tvConnectionActions(view.actions) {}, surfaceKey = "content-access-recovery", autoFocus = true)
            }
        }
    }
}
