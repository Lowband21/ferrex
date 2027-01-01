package com.ferrex.android.tv.ui

import android.app.Application
import android.view.KeyEvent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import com.ferrex.android.core.api.PlaysFrom
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.detail.DetailLoadResult
import com.ferrex.android.core.detail.SampleDetails
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.playback.PlaybackRouteContract
import com.ferrex.android.core.watch.BulkWatchScope
import com.ferrex.android.core.watch.WatchRepositoryState
import com.ferrex.android.tv.ui.detail.TvCouchPage
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.detail.FollowingCheck
import com.ferrex.android.ui.detail.PhoneDetailFollow
import com.ferrex.android.ui.theme.FerrexTheme
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** The production details page on a 1080p television, operated by a remote. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w960dp-h540dp-land-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class TvDetailRemoteTest {
    private val sample = SampleDetails()
    private var backs = 0
    private var follows = 0
    private var following: FollowingCheck? = null
    private var watch by mutableStateOf(sample.watching())
    private var watchLoading by mutableStateOf(false)
    private var playsFrom by mutableStateOf<PlaysFrom?>(null)
    private var connections: (() -> Unit)? = null
    private var offerStory = false
    private var places: com.ferrex.android.ui.detail.StoryPlaceHost? = null
    private val catchUp = mutableListOf<PlaybackRouteContract>()
    private val opened = mutableListOf<MediaRouteArgs>()
    private val played = mutableListOf<PlaybackRouteContract>()
    private val marked = mutableListOf<Pair<BulkWatchScope, Boolean>>()
    private var shown by mutableStateOf<DetailLoadResult?>(null)
    /** The destination the title was opened under. */
    private var destination = "browse"

    /** [rows] is the Rows on Home choice, which sizes the whole app; three is the authored size. */
    private fun visit(result: DetailLoadResult, rows: Int = 3, steps: RenderedScreen.() -> Unit) {
        shown = result
        RenderedScreen { TvUiScaled(rows) { Page() } }.use(steps)
    }

    private fun RenderedScreen.go(vararg keys: Int): String { press(*keys); return requireNotNull(focused()) { "nothing has focus" } }

    @Test(timeout = 120_000) fun aLoadingTitleHasNoWarningOrRetryAndFocusArrivesOnPlay() {
        RenderedScreen { TvUiScaled(3) { Page() } }.use { screen ->
            assertTrue(screen.visible("Loading details…"))
            assertFalse(screen.visible("Loading the selected title"))
            assertFalse(screen.visible("Retry"))
            shown = sample.series()
            screen.settle()
            assertStarts("Resume S2 E3", requireNotNull(screen.focused()))
        }
    }

    /**
     * The page opens on its title with Play focused. Down lands on the season being watched, then on the
     * episode to watch next, and goes on to the last row; Up comes back the same way.
     */
    @Test(timeout = 120_000) fun theRemoteWalksASeriesFromPlayToAboutAndBack() = visit(sample.series()) {
        picture("series-open")
        assertTrue(visible("Signal Grove"))
        assertStarts("Resume S2 E3", requireNotNull(focused()))
        assertStarts("Season 2", go(DOWN)); picture("series-seasons")
        assertStarts("S2 E3", go(DOWN)); picture("series-episodes")
        assertStarts("S2 E4", go(RIGHT))
        assertStarts("Mara Vale", go(DOWN)); picture("series-cast")
        assertStarts("About", go(DOWN)); picture("series-about")
        assertStarts("About", go(DOWN))
        assertStarts("Mara Vale", go(UP))
        assertStarts("S2 E4", go(UP))
        assertStarts("Season 2", go(UP))
        assertStarts("Resume S2 E3", go(UP))
        assertTrue("the page is at its top again", visible("Signal Grove"))
    }

    @Test(timeout = 120_000) fun theSidebarReturnsToTheTitleAndHandsTheRemoteBackToPlay() = visit(sample.series(), rows = 2) {
        val shortcut = "tv-sidebar:back-to-top"
        assertEquals(null, says(shortcut))
        assertStarts("About", go(DOWN, DOWN, DOWN, DOWN))
        settle()
        assertEquals("Back to top", says(shortcut))
        assertStarts("Back to library", go(LEFT))
        assertStarts("Back to top", go(DOWN, DOWN, DOWN, DOWN, DOWN))
        assertStarts("Resume S2 E3", go(OK))
        settle()
        assertEquals(null, says(shortcut))
        assertTrue(visible("Signal Grove"))
        assertStarts("Season 2", go(DOWN))
        assertEquals(0, backs)
        assertTrue(played.isEmpty())
    }

    /** Moving along the tabs shows each season's episodes; OK on a tab opens that season's controls. */
    @Test(timeout = 120_000) fun seasonTabsShowTheirEpisodesAndHoldTheirControls() = visit(sample.series()) {
        go(DOWN)
        assertStarts("Season 3", go(RIGHT))
        assertEquals("S3", opened.last().selectedSeasonId?.last()?.let { "S$it" })
        assertStarts("S3 E1", go(DOWN)); picture("series-season-3")
        assertStarts("Season 3", go(UP))
        assertStarts("Season 2", go(LEFT))
        assertStarts("Resume S2 E3", go(OK)); picture("series-season-options")
        assertStarts("Start season over", go(DOWN))
        assertStarts("Mark season watched", go(DOWN))
        press(OK)
        assertEquals(BulkWatchScope.Season(sample.season(2)) to true, marked.single())
        assertStarts("Season 2", requireNotNull(focused()))
    }

    @Test(timeout = 120_000) fun connectionsKeepsPlayAndMoreInPlaceWithOrWithoutAMenuKey() {
        var visits = 0
        connections = { visits++ }
        visit(sample.movie()) {
            assertStarts("Resume · 42:00", requireNotNull(focused()))
            picture("design-tv-detail")
            press(KeyEvent.KEYCODE_MENU)
            assertEquals(1, visits)
            assertStarts("Resume · 42:00", requireNotNull(focused()))
            assertStarts("More options", go(RIGHT, RIGHT, RIGHT, RIGHT))
            assertStarts("Clear progress", go(OK))
            repeat(8) { if (focused()?.startsWith("Connections") != true) go(DOWN) }
            assertStarts("Connections", requireNotNull(focused()))
            press(OK)
            assertEquals(2, visits)
            assertTrue(played.isEmpty())
            assertStarts("More options", requireNotNull(focused()))
        }
    }

    /** One row holds every control: `⋯` keeps the rest, and Left from Play is Back. */
    @Test(timeout = 120_000) fun theWatchBarHoldsEveryControlAndLeftReachesBack() = visit(sample.movie()) {
        picture("movie-open")
        assertStarts("Resume · 42:00", requireNotNull(focused()))
        val bar = listOf(go(RIGHT), go(RIGHT), go(RIGHT), go(RIGHT), go(RIGHT)).map { it.substringBefore(" |") }
        assertEquals(listOf("Start over", "Save to collection", "Mark watched", "More options", "More options"), bar)
        assertStarts("Clear progress", go(OK)); picture("movie-more")
        assertStarts("More options", go(KeyEvent.KEYCODE_BACK))
        go(LEFT, LEFT, LEFT, LEFT)
        assertStarts("Back to library", go(LEFT)); picture("movie-sidebar")
        press(OK)
        assertEquals(1, backs)
        assertStarts("Resume · 42:00", go(RIGHT))
    }

    /** Collections has a header with its name; a title opened from it has the page to itself. */
    @Test(timeout = 120_000) fun aTitleOpenedFromCollectionsHasThePageToItself() {
        destination = "collections"
        visit(sample.movie()) {
            assertTrue(visible("Aurora Transit"))
            assertFalse(visible("Collections"))
        }
    }

    @Test(timeout = 120_000) fun followingReadsKeepRemoteFocusAndOnlyMoreOffersARecheck() {
        val check = FollowingCheck()
        following = check
        visit(sample.series()) {
            fun focusedBounds() = nodes().single {
                it.config.getOrNull(SemanticsProperties.Focused) == true
            }.boundsInRoot
            val before = focusedBounds()
            assertStarts("Resume S2 E3", requireNotNull(focused()))
            assertEquals(1, check.checks)
            check.succeed()
            settle()
            resumeVisit()
            assertEquals(2, check.checks)
            check.fail()
            settle()
            assertStarts("Resume S2 E3", requireNotNull(focused()))
            assertEquals(before, focusedBounds())
            picture("tv-series-following-unavailable")
            assertTrue(says("tv-sidebar:issues") == null)
            assertStarts("More options", go(RIGHT, RIGHT, RIGHT))
            assertStarts("Start series over", go(OK))
            assertStarts("Check Following", go(DOWN))
            press(OK)
            assertEquals(3, check.checks)
            assertEquals(0, check.writes)
            assertStarts("More options", requireNotNull(focused()))
            assertTrue(played.isEmpty())
        }
    }

    @Test(timeout = 120_000) fun missingProgressOnlyEntersIssuesAfterLoadingAndLeavesOnRecovery() {
        watchLoading = true
        watch = WatchRepositoryState()
        visit(sample.series()) {
            val focus = requireNotNull(focused())
            assertTrue(says("tv-sidebar:issues") == null)
            assertFalse(visible("Watch progress unavailable"))
            watchLoading = false
            settle()
            assertFalse(visible("Watch progress unavailable"))
            assertStarts("Review issues (1)", requireNotNull(says("tv-sidebar:issues")))
            assertEquals(focus, focused())
            watch = sample.watching()
            settle()
            assertTrue(says("tv-sidebar:issues") == null)
        }
    }

    /** What a series offers beyond the row, Follow among it, is one press behind `⋯` in full names. */
    @Test(timeout = 120_000) fun aSeriesKeepsTheRestBehindMore() = visit(sample.series()) {
        assertStarts("More options", go(RIGHT, RIGHT, RIGHT))
        assertStarts("Start series over", go(OK)); picture("series-more")
        assertStarts("Follow", go(DOWN))
        assertStarts("Mark series unwatched", go(DOWN))
        go(UP); press(OK)
        assertEquals(1, follows)
        assertStarts("More options", requireNotNull(focused()))
    }

    /** Larger text leaves the row less room: what it cannot hold waits behind `⋯`, and nothing is cut off. */
    @Test(timeout = 120_000) fun whatTheRowCannotHoldWaitsBehindMore() = visit(sample.movie(), rows = 2) {
        picture("movie-large")
        val bar = generateSequence(requireNotNull(focused())) { at -> if (at.startsWith("More options")) null else go(RIGHT) }
            .take(6).map { it.substringBefore(" |") }.toList()
        assertEquals(listOf("Resume · 42:00", "Start over", "Mark watched", "More options"), bar)
        for (place in listOf("primary", "start_over", "toggle")) assertFalse("$place shows its whole label", cut("tv-watch-bar:$place"))
        assertStarts("Save to collection", go(OK))
    }

    /** An episode opens with its own controls, its season one press away, and Play on a card plays it. */
    @Test(timeout = 120_000) fun anEpisodeReachesItsSeasonAndTheRemotesPlayKeyPlaysACard() = visit(sample.episodePage()) {
        picture("episode-open")
        assertStarts("Resume S2 E3", requireNotNull(focused()))
        assertStarts("Season 2", go(RIGHT, RIGHT, RIGHT, OK))
        assertEquals(sample.season(2), opened.single().selectedSeasonId)
        assertStarts("S2 E3", go(DOWN))
        press(RIGHT, KeyEvent.KEYCODE_MEDIA_PLAY)
        assertEquals(sample.episodeId(2, 4), played.single().logicalMediaId)
    }

    @Test(timeout = 120_000) fun findMyPlaceIsOnePressBelowResumeAndCancellationDoesNotMoveIt() {
        val page = sample.movie()
        val movie = page.copy(detail = page.detail.copy(fileId = "10000000-0000-4000-8000-000000000001"))
        var reads = 0
        places = com.ferrex.android.ui.detail.StoryPlaceHost("visit", null, { reads++; null }, { true }, { route, _ -> played += route })
        offerStory = true
        visit(movie) {
            assertStarts("Resume · 42:00", requireNotNull(focused()))
            assertStarts("Find my place", go(DOWN))
            assertEquals(0, reads)
            press(OK)
            assertEquals("Try again", focused())
            assertTrue(visible("Use silent previews to find the last moment you remember."))
            assertTrue(visible("Couldn’t load this moment. Your playback hasn’t moved."))
            assertTrue(visible("Hold Right to scan. Let go at the first unfamiliar picture. We’ll go back one moment."))
            picture("story-remote-help")
            press(DOWN)
            assertEquals("Cancel", focused())
            press(OK)
            assertEquals(1, reads)
            assertStarts("Find my place", requireNotNull(focused()))
            assertStarts("Resume · 42:00", go(UP))
            assertTrue(played.isEmpty())
            assertTrue(marked.isEmpty())
            assertTrue(catchUp.isEmpty())
        }
    }

    @Test(timeout = 120_000) fun storySitsUnderResumeAndUsesTheSameEpisodeWithoutStartingOrdinaryPlay() {
        offerStory = true
        var visits = 0
        connections = { visits++ }
        visit(sample.series()) {
            assertStarts("Resume S2 E3", requireNotNull(focused()))
            assertStarts("Catch me up", go(DOWN))
            press(KeyEvent.KEYCODE_MENU)
            assertEquals(1, visits)
            assertTrue(catchUp.isEmpty())
            assertStarts("Catch me up", requireNotNull(focused()))
            press(OK)
            assertEquals(1, visits)
            assertEquals(sample.episodeId(2, 3), catchUp.single().logicalMediaId)
            assertTrue(played.isEmpty())
            assertTrue(marked.isEmpty())
            assertStarts("Resume S2 E3", go(UP))
            press(OK)
            assertEquals(played.single(), catchUp.single())
        }
    }

    /** It stands last in the line under the title. Where there is too little room the genres make way, and nothing is cut. */
    @Test(timeout = 120_000) fun whichSourcePlaysATitleIsNeverCut() {
        fun RenderedScreen.isWhole(words: String) = textLayouts().single { words in it.layoutInput.text.text }
            .let { it.multiParagraph.maxIntrinsicWidth <= it.size.width }
        for ((name, page) in listOf("film" to sample.movie(), "series" to sample.series(), "episode" to sample.episodePage())) visit(page) {
            val play = requireNotNull(focused())
            playsFrom = PlaysFrom("From North TV")
            settle()
            assertTrue(isWhole("From North TV"))
            picture("source-$name")
            playsFrom = PlaysFrom("North TV does not answer", isAway = true)
            settle()
            assertTrue(isWhole("North TV does not answer"))
            assertEquals("the remote stays where it is", play, focused())
            picture("source-$name-away")
            playsFrom = null
            settle()
        }
        val long = sample.movie().let { it.copy(detail = it.detail.copy(genres = listOf("Science Fiction & Fantasy", "Action & Adventure"))) }
        visit(long, rows = 2) {
            playsFrom = PlaysFrom("From North TV and Grandma's old living room")
            settle()
            assertTrue(isWhole("From North TV and Grandma's old living room"))
            val placed = nodes().filter { it.layoutInfo.isPlaced }.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
            assertTrue("the year stays", "2024  ·  " in placed)
            assertFalse("the genres make way", "Science Fiction & Fantasy  ·  " in placed)
            picture("source-film-long")
        }
    }

    private fun assertStarts(expected: String, actual: String) = assertTrue("expected $expected, not $actual", actual.startsWith(expected))

    @Composable
    private fun Page() = FerrexTheme(tv = true) {
        val sidebar = remember { FocusRequester() }
        val couch = remember { TvCouchPage() }
        TvNavigationShell(destination, "Collections", enabled = true, modalVisible = false, headerFocus = remember { FocusRequester() }, onDestination = {},
            back = TvSidebarBack("Back to library", sidebar) { backs++ }, visit = 1uL, onDiagnostics = {}, channelsEnabled = true, onWatchParty = {}) {
            TvMediaDetailScreen(
                detailResult = shown, watchState = watch, watchLoading = watchLoading, playsFrom = playsFrom, libraryFreshness = LibraryFreshness.Fresh(26, 0L),
                imageResolutions = sample.art, imageLoader = sample.loader, scope = sample.scope, playbackNotice = null,
                connectionStatus = AuthenticatedConnectionUi(true, false, false, "", "", "Retry", false, true, null),
                onBack = {}, onRetryConnection = {}, onRetryCacheSync = {}, onClearSelectedCache = {}, onClearAllCache = {},
                onChangeServer = {}, onResetConnection = {}, onRetryWatch = {}, onClearProgress = {},
                onMarkMovieWatched = { _, _ -> }, onMarkEpisodeWatched = { _, _ -> }, onMarkSeriesWatched = { _, _ -> },
                onBulkWatch = { target, watched -> marked += target to watched }, bulkWatchAvailable = true,
                onPlaybackContract = { played += it },
                onCatchUp = if (offerStory) ({ catchUp += it }) else null,
                placeHost = places,
                onOpenDetail = { route ->
                    opened += route
                    // A season is a selection on the same page, as the navigation controller makes it.
                    (shown as? DetailLoadResult.Series)?.let { if (route.mediaType == BrowseMediaType.Season)
                        shown = it.copy(route = it.route.copy(selectedSeasonId = route.selectedSeasonId)) }
                },
                onOpenDiagnostics = {}, onSave = if (shown is DetailLoadResult.Episode) null else ({}),
                follow = if (following != null) following?.control(shown)
                    else if (shown is DetailLoadResult.Series) PhoneDetailFollow("Follow", true, { follows++ }, null) else null,
                onConnections = connections,
                onLeaveToSidebar = { sidebar.requestFocus() }, retainedCouch = couch,
            )
        }
    }

    private companion object {
        const val UP = KeyEvent.KEYCODE_DPAD_UP
        const val DOWN = KeyEvent.KEYCODE_DPAD_DOWN
        const val LEFT = KeyEvent.KEYCODE_DPAD_LEFT
        const val RIGHT = KeyEvent.KEYCODE_DPAD_RIGHT
        const val OK = KeyEvent.KEYCODE_DPAD_CENTER
    }
}
