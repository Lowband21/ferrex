package com.ferrex.android.tv.ui

import android.app.Application
import androidx.compose.foundation.lazy.LazyListState
import androidx.lifecycle.SavedStateHandle
import androidx.lifecycle.ViewModelStore
import com.ferrex.android.core.api.CurrentUser
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.connection.testSession
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.contentaccess.ContentAccessSnapshot
import com.ferrex.android.core.contentaccess.ContentAccessState
import com.ferrex.android.tv.navigation.TvShellNavigation
import com.ferrex.presentation.core.BackAction
import com.ferrex.presentation.core.BackSource
import com.ferrex.presentation.core.BarPlace
import com.ferrex.presentation.core.CouchDirection
import com.ferrex.presentation.core.CouchRowFact
import com.ferrex.presentation.core.NavDestination
import com.ferrex.presentation.core.RestoreState
import com.ferrex.presentation.core.SectionKind
import com.ferrex.presentation.core.ViewportAnchor
import java.time.Instant
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/**
 * TV hosting the shared navigation controller (D17, S10), through the production owner
 * [TvShellNavigation] with the callbacks TvHomeScreen installs: the root anchor and focus
 * providers, the StopPlayback executor, and the detail frames' focus and scroll mapping (I6).
 * Process death is the system saving state, the owner being cleared, and a new owner built from
 * that saved state.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(manifest = Config.NONE, application = Application::class, sdk = [28])
class TvDetailReturnTest {
    private val dispatcher = StandardTestDispatcher()
    private val owners = ViewModelStore()
    private val library = "00000000-0000-4000-8000-0000000000aa"
    private val collection = "00000000-0000-4000-8000-0000000000cc"
    private fun route(type: BrowseMediaType, id: String) = MediaRouteArgs(type, id, library, BrowseSourceSurface.LibraryGrid)
    private val movie = route(BrowseMediaType.Movie, "movie-7")
    private val authenticated = testSession("http://server", CurrentUser("user", "name"), loginGeneration = "login")
    private val sessions = MutableStateFlow<SignedInSession?>(null)
    private val grant = ContentAccessSnapshot("user", "server-id", 1, 1, listOf(library),
        Instant.ofEpochMilli(0).toString(), Instant.ofEpochMilli(10000).toString())
    private val authorities = MutableStateFlow(ContentAccessState())
    /** The library grid as the user left it: its first visible card and the focused one. */
    private val gridAnchor = ViewportAnchor("cards:movie:7", 42u, 18u)

    private fun owner(handle: SavedStateHandle = SavedStateHandle(),
        resolve: suspend (com.ferrex.android.navigation.RouteRestoreBinding, List<Pair<com.ferrex.presentation.core.ItemKey, MediaRouteArgs>>) -> List<com.ferrex.presentation.core.ItemKey>? = { _, _ -> emptyList() }) =
        TvShellNavigation(handle, sessions, authorities, resolve) { 1000L }.also { owners.put("owner", it) }.apply {
            rootAnchorOf = { gridAnchor.takeIf { child == TvHomeChild.Grid } }
            rootFocusOf = { "cards|movie:7".takeIf { child == TvHomeChild.Grid } }
        }

    private fun authorize(session: SignedInSession = authenticated) {
        sessions.value = session
        authorities.value = ContentAccessState("http://server", "user", grant, 1)
    }

    /** What a user leaves on a detail frame: a focused control and a scrolled page. */
    private fun TvShellNavigation.leaveDetail(frame: ULong, focus: String, scroll: Int) {
        details.couch(frame).apply { show(rows); restore(focus) }
        runBlocking { details.scroll(frame).scrollTo(scroll) }
    }

    /** A series page's rows, as the page shows them. */
    private val rows = listOf(
        CouchRowFact.Bar(listOf(BarPlace.PRIMARY, BarPlace.START_OVER, BarPlace.SAVE, BarPlace.TOGGLE)),
        CouchRowFact.Section(SectionKind.SEASONS, 3u, 0u, null),
        CouchRowFact.Section(SectionKind.EPISODES, 12u, 0u, null),
    )

    private fun TvShellNavigation.detail(): TvHomeChild.Detail = child as TvHomeChild.Detail

    @Before fun setup() { Dispatchers.setMain(dispatcher) }
    @After fun close() { owners.clear(); Dispatchers.resetMain() }

    /**
     * S10 on TV: from a focused, scrolled library grid open a title, play it, stop, then Back.
     * Stop returns to the same Details frame with its focus and scroll; Back returns to the grid
     * frame with the anchor and focused card it was left with; then Home, then the app exits (D14).
     */
    @Test fun s10BrowseDetailPlayStopBackReturnsToTheSameCardAndViewport() = runTest(dispatcher) {
        authorize()
        val shell = owner(); runCurrent()
        val nav = shell.navigation
        var stopped: ULong? = null
        nav.stopPlayback = { stopped = it }
        var rootReturn: Triple<ULong, ViewportAnchor?, String?>? = null
        shell.rootRestored = { frame, anchor, focus -> rootReturn = Triple(frame.id, anchor, focus) }
        nav.selectDestination(NavDestination.LIBRARIES)
        assertEquals(TvHomeChild.Grid, shell.child)
        val grid = nav.view.top.id
        assertEquals("a fresh grid visit carries nothing to map", Triple(grid, null, null), rootReturn)
        assertTrue(nav.openDetail(nav.caller, movie))
        val detail = shell.detail()
        assertEquals(movie, detail.route)
        assertEquals(grid, nav.view.below?.id)
        shell.leaveDetail(detail.frame, "bar|1", 120)

        val layer = nav.playStarted(nav.caller)
        assertNotNull(layer)
        assertEquals(BackAction.CLOSE_PLAYBACK, nav.view.systemBack)
        shell.back(BackSource.SYSTEM)
        assertEquals("Back while playing stops that layer", layer, stopped)
        assertNull(nav.playback)
        assertEquals("the same Details frame", detail, shell.child)
        assertEquals(120, shell.details.scroll(detail.frame).value)
        assertEquals("bar|1", shell.details.focusKey(detail.frame))

        assertEquals(BackAction.POP_FRAME, nav.view.systemBack)
        shell.back(BackSource.SYSTEM)
        assertEquals(TvHomeChild.Grid, shell.child)
        assertEquals(grid, nav.view.top.id)
        assertEquals("the grid's Rust anchor and focus reach the screen's mapping", Triple(grid, gridAnchor, "cards|movie:7"), rootReturn)

        assertEquals(BackAction.RETURN_HOME, nav.view.systemBack)
        shell.back(BackSource.SYSTEM)
        assertNull("D14: Back at the grid goes Home", shell.child)
        assertEquals(BackAction.EXIT_APP, nav.view.systemBack)
    }

    /** D15: Play on a grid card opens no Details; a player that ends returns to the grid frame. */
    @Test fun d15CardPlayReturnsToTheGridAndALeftGridCannotPlay() = runTest(dispatcher) {
        authorize()
        val shell = owner(); runCurrent()
        val nav = shell.navigation
        var returned: ViewportAnchor? = null
        shell.rootRestored = { _, anchor, _ -> returned = anchor }
        nav.selectDestination(NavDestination.LIBRARIES)
        val grid = nav.view.top.id
        val pressed = nav.caller
        val layer = nav.playStarted(pressed)!!
        assertEquals(TvHomeChild.Grid, shell.child)
        nav.playbackEnded(layer)
        assertEquals(grid, nav.view.top.id)
        assertEquals("the grid's anchor at Play reaches the screen's mapping", gridAnchor, returned)
        nav.playbackEnded(layer)
        assertNull("an end is consumed once", nav.playback)
        nav.selectDestination(NavDestination.HOME)
        assertNull("a Play admitted for a grid visit the user left opens nothing (I2)", nav.playStarted(pressed))
    }

    /**
     * A detail opened from a detail returns to the exact visit it was opened from, with that
     * visit's focus, scroll and rails; an open taken on a frame the user already left opens nothing.
     */
    @Test fun nestedDetailsReturnThroughEachVisitWithItsFocusScrollAndRails() = runTest(dispatcher) {
        authorize()
        val shell = owner(); runCurrent()
        val nav = shell.navigation
        nav.selectDestination(NavDestination.LIBRARIES)
        assertTrue(nav.openDetail(nav.caller, route(BrowseMediaType.Series, "series")))
        val series = shell.detail()
        shell.leaveDetail(series.frame, "seasons|1", 300)
        val seriesCaller = nav.caller
        assertTrue(nav.openDetail(nav.caller, route(BrowseMediaType.Season, "season")))
        val season = shell.detail()
        shell.leaveDetail(season.frame, "episodes|8", 420)
        val rail = LazyListState(7, 19)
        shell.details.rails(season.frame)["episodes"] = rail
        assertTrue(nav.openDetail(nav.caller, route(BrowseMediaType.Episode, "episode")))
        assertTrue("a late open from the series opens nothing", !nav.openDetail(seriesCaller, movie))

        shell.back(BackSource.SYSTEM)
        assertEquals(season, shell.child)
        assertEquals("episodes|8", shell.details.focusKey(season.frame))
        assertEquals(420, shell.details.scroll(season.frame).value)
        assertSame(rail, shell.details.rails(season.frame)["episodes"])
        shell.back(BackSource.EXPLICIT)
        assertEquals(series, shell.child)
        assertEquals("seasons|1", shell.details.focusKey(series.frame))
        assertEquals(300, shell.details.scroll(series.frame).value)
        shell.back(BackSource.SYSTEM)
        assertEquals(TvHomeChild.Grid, shell.child)
    }

    /**
     * A collection opens as a frame under Collections over its caller, and Back returns to that
     * caller; TV's on-screen Back at a destination root goes Home, as the remote's Back does.
     */
    @Test fun aCollectionFrameReturnsToItsCallerAndOnScreenBackAtARootGoesHome() = runTest(dispatcher) {
        authorize()
        val shell = owner(); runCurrent()
        val nav = shell.navigation
        assertTrue(nav.openCollection(nav.caller, collection, "Keep"))
        assertEquals(TvHomeChild.Collections, shell.child)
        assertEquals(NavDestination.COLLECTIONS, nav.view.destination)
        assertEquals(nav.view.top.id, nav.collectionFrame())
        shell.back(BackSource.EXPLICIT)
        assertNull("Back to the Home frame it was opened from", shell.child)

        nav.selectDestination(NavDestination.COLLECTIONS)
        val directory = nav.view.top.id
        assertTrue(nav.openCollection(nav.caller, collection, "Keep"))
        assertTrue(nav.openDetail(nav.caller, movie))
        shell.back(BackSource.EXPLICIT)
        assertEquals("a member's Details returns to the collection", TvHomeChild.Collections, shell.child)
        assertNotNull(nav.collectionFrame())
        shell.back(BackSource.EXPLICIT)
        assertEquals(directory, nav.view.top.id)
        assertEquals("the shared rule sends TV's on-screen Back at a root Home (D14)", BackAction.RETURN_HOME, nav.view.explicitBack)
        shell.back(BackSource.EXPLICIT)
        assertNull("on-screen Back at the Collections root goes Home", shell.child)
    }

    /**
     * Process death on a detail (I5): the stack is the controller's stored bytes, admitted only
     * after the owner's reads; the same frame returns with its route, focused action, scroll and
     * rails, and Back reaches the grid it was opened from.
     */
    @Test fun processDeathRestoresTheDetailWithItsFocusAndScrollAfterTheReads() = runTest(dispatcher) {
        authorize()
        val saved = SavedStateHandle()
        val first = owner(saved); runCurrent()
        first.navigation.selectDestination(NavDestination.LIBRARIES)
        val grid = first.navigation.view.top.id
        assertTrue(first.navigation.openDetail(first.navigation.caller, movie))
        val detail = first.detail()
        first.leaveDetail(detail.frame, "episodes|7", 260)
        first.details.rails(detail.frame)["cast"] = LazyListState(3, 5)
        val state = saved.savedStateProvider().saveState()
        owners.clear() // The process dies.

        val release = CompletableDeferred<Unit>()
        val reads = mutableListOf<List<MediaRouteArgs>>()
        val second = owner(SavedStateHandle.createHandle(state, null)) { _, routes -> reads += routes.map { it.second }; release.await(); emptyList() }
        runCurrent()
        assertEquals(RestoreState.RESOLVING, second.navigation.restore)
        assertNull("Home shows while the reads run", second.child)
        assertEquals(listOf(movie), reads.single())
        release.complete(Unit); runCurrent()
        assertEquals(RestoreState.IDLE, second.navigation.restore)
        assertEquals(detail, second.child)
        assertEquals("episodes|7", second.details.focusKey(detail.frame))
        assertEquals(260, second.details.scroll(detail.frame).value)
        assertEquals(3, second.details.rails(detail.frame).getValue("cast").firstVisibleItemIndex)
        second.back(BackSource.SYSTEM)
        assertEquals(grid, second.navigation.view.top.id)
    }

    /**
     * Rails stored beside a stack return only to that stack's admitted frames: another account's
     * new frame, whatever its identity, starts with no stored rail positions.
     */
    @Test fun storedRailsReturnOnlyWithTheStackTheyWereStoredWith() = runTest(dispatcher) {
        authorize()
        val saved = SavedStateHandle()
        val first = owner(saved); runCurrent()
        first.navigation.selectDestination(NavDestination.LIBRARIES)
        assertTrue(first.navigation.openDetail(first.navigation.caller, movie))
        val frame = first.detail().frame
        first.details.rails(frame)["cast"] = LazyListState(3, 5)
        val state = saved.savedStateProvider().saveState()
        owners.clear() // The process dies.

        sessions.value = testSession("http://server", CurrentUser("other", "name"), loginGeneration = "login")
        authorities.value = ContentAccessState("http://server", "other", grant.copy(accountId = "other"), 1)
        val second = owner(SavedStateHandle.createHandle(state, null)); runCurrent()
        assertNull(second.child)
        second.navigation.selectDestination(NavDestination.LIBRARIES)
        assertTrue(second.navigation.openDetail(second.navigation.caller, movie))
        val opened = second.detail().frame
        assertTrue("a new frame has no stored rails", second.details.rails(opened).isEmpty())
    }

    /**
     * A new session of the same account keeps the frames and drops only the playback layer, so its
     * late end restores nothing; signing out drops the stack, and another account starts at Home.
     */
    @Test fun aNewSessionKeepsFramesAndSigningOutClearsTheStack() = runTest(dispatcher) {
        authorize()
        val saved = SavedStateHandle()
        val shell = owner(saved); runCurrent()
        val nav = shell.navigation
        assertTrue(nav.openDetail(nav.caller, movie))
        val detail = shell.detail()
        val layer = nav.playStarted(nav.caller)!!
        authorize(testSession("http://server", CurrentUser("user", "name"), epoch = 2uL, loginGeneration = "login")); runCurrent()
        assertEquals(detail, shell.child)
        assertNull(nav.playback)
        nav.playbackEnded(layer)
        assertEquals(detail, shell.child)
        assertNotNull(saved.get<String>(TvShellNavigation.NAVIGATION_KEY))
        sessions.value = null; runCurrent()
        assertNull(shell.child)
        assertNull("signing out clears the stored stack", saved.get<String>(TvShellNavigation.NAVIGATION_KEY))
    }

    /** A page restored from storage loads first: its Retry cannot replace the stored place, only the remote can. */
    @Test fun aStoredPlaceWaitsForItsRowAndTheRemoteOverridesIt() {
        val visits = TvDetailVisitRetention()
        visits.restore(5uL, null, "episodes|7")
        val page = visits.couch(5uL)
        page.show(listOf(CouchRowFact.Bar(emptyList()), CouchRowFact.Notices(1u)))
        assertEquals("episodes|7", visits.focusKey(5uL))
        page.show(rows)
        assertEquals("episodes|7", visits.focusKey(5uL))
        assertEquals(7u, page.view.focus?.index)

        visits.restore(6uL, null, "episodes|7")
        val moved = visits.couch(6uL)
        moved.show(listOf(CouchRowFact.Bar(listOf(BarPlace.PRIMARY, BarPlace.SAVE))))
        moved.move(CouchDirection.RIGHT)
        moved.show(rows)
        assertEquals("the remote moved on before the row came back", "bar|2", visits.focusKey(6uL))
    }

    @Test fun recreatedRootViewportsKeepCardIdentityAndRejectAnotherAuthority() {
        val scope = androidx.compose.runtime.saveable.SaverScope { true }
        val home = TvHomeVisitRetention()
        home.focus.record("continue", "movie:9")
        home.scroll = androidx.compose.foundation.ScrollState(300)
        home.rails["continue"] = LazyListState(5, 12)
        val homeSaver = TvHomeVisitRetention.saver("viewer")
        val savedHome = with(homeSaver) { scope.save(home) }!!
        val restoredHome = homeSaver.restore(savedHome)!!
        assertEquals(300, restoredHome.scroll.value)
        assertEquals("movie:9", restoredHome.focus.state.lastTarget(restoredHome.focus.screen)?.item)
        assertEquals(5, restoredHome.rails.getValue("continue").firstVisibleItemIndex)
        assertNull(TvHomeVisitRetention.saver("different-viewer").restore(savedHome))

        val query = com.ferrex.android.tv.ui.foundation.TvBrowseQuery("Series", "library", "TitleAsc", "All")
        val gridIndex = TvBrowseGridIndex(emptyList())
        val browse = com.ferrex.android.tv.ui.foundation.TvBrowseLayoutRetention()
        val layout = browse.layout(query, com.ferrex.android.core.browse.BrowseViewMode.Posters, gridIndex)
        layout.focus.record("cards", "series:12")
        val saver = com.ferrex.android.tv.ui.foundation.TvBrowseLayoutRetention.saver("viewer")
        val saved = with(saver) { scope.save(browse) }!!
        val restored = saver.restore(saved)!!.layout(query, com.ferrex.android.core.browse.BrowseViewMode.Posters, gridIndex)
        assertEquals("series:12", restored.focus.state.lastTarget(restored.focus.screen)?.item)
        assertNull(com.ferrex.android.tv.ui.foundation.TvBrowseLayoutRetention.saver("different-viewer").restore(saved))
    }
}
