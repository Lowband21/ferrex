package com.ferrex.android.tv.ui

import com.ferrex.android.ui.library.LibraryCursor
import com.ferrex.android.core.broadcast.BroadcastTransport
import com.ferrex.android.core.broadcast.BroadcastAccess
import com.ferrex.android.ui.broadcast.BroadcastDirectory
import com.ferrex.android.ui.broadcast.BroadcastEntry
import com.ferrex.android.core.broadcast.AirTime
import com.ferrex.android.core.broadcast.OnAir
import com.ferrex.android.ui.broadcast.LiveBanner
import com.ferrex.android.ui.broadcast.LiveVideoView
import com.ferrex.android.ui.broadcast.LiveReadout
import com.ferrex.android.core.channels.ChannelCredentials
import com.ferrex.android.core.channels.channelBinding
import com.ferrex.android.ui.channels.LocalChannelBackInShell
import com.ferrex.android.tv.ui.channels.ChannelRemoteInput
import com.ferrex.android.ui.broadcast.BroadcastScreen
import com.ferrex.android.ui.broadcast.BroadcastTab
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer

import android.app.Application
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.Box
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.ScrollState
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsOwner
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.browse.BrowseSortField
import com.ferrex.android.core.browse.BrowseSortGroup
import com.ferrex.android.core.browse.LibraryGroups
import com.ferrex.android.core.browse.BrowseMediaType
import com.ferrex.android.core.browse.BrowseSourceSurface
import com.ferrex.android.core.browse.BrowseViewMode
import com.ferrex.android.core.browse.LibraryMediaCard
import com.ferrex.android.core.browse.MediaRouteArgs
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.tvfocus.TvGridFocusPolicy
import com.ferrex.android.tv.ui.foundation.RememberTvFocusEntry
import com.ferrex.android.tv.ui.foundation.TvFocusableSurface
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.theme.FerrexTheme
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode
import java.time.Duration
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import okhttp3.mockwebserver.Dispatcher
import okhttp3.mockwebserver.RecordedRequest
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class TvRowViewportTest {
    @Test(timeout = 60_000)
    fun browseOnlyShowsTheGroupWhenTheViewportMoves() = withScreen(820, 540, 1f) { screen ->
        val cards = cursorCards()
        val scope = ServerCacheScope.from("https://example.test", "test")
        val focus = TvFocusRestorer("browse")
        val grid = LazyGridState()
        // Adjacent cards deliberately cross group boundaries, including within a row.
        val cursor = LibraryCursor(requireNotNull(LibraryGroups.create(BrowseSortField.Title,
            cards.indices.map { BrowseSortGroup(it, "G$it") }, cards.size)))
        screen.setContent {
            CompositionLocalProvider(LocalDensity provides Density(1f, 1f)) {
                FerrexTheme(tv = true) {
                    RememberTvFocusEntry(focus)
                    TvBrowseMediaGrid(cards, BrowseViewMode.Posters, emptyMap(), null,
                        scope, focus, grid, true, { error("Opened Details") }, { null },
                        null, { false }, { "Play" }, cursor = cursor)
                }
            }
        }
        screen.settle()
        val rows = grid.layoutInfo.visibleItemsInfo.map { it.row }.distinct().size
        val columns = grid.layoutInfo.visibleItemsInfo.count { it.row == 0 }
        assertTrue(rows > 1 && columns > 2)
        val index = TvBrowseGridIndex(cards)
        fun focusedPosition(): Int {
            val item = requireNotNull(focus.state.lastTarget(focus.screen)).item
            val tag = FerrexQaTags.Tv.poster(TvGridFocusPolicy.SURFACE_CARDS, item)
            assertTrue(screen.tag(tag).config.getOrNull(SemanticsProperties.Focused) == true)
            return requireNotNull(index.indexForAction(item))
        }
        val start = focusedPosition()
        screen.press(KeyEvent.KEYCODE_DPAD_RIGHT)
        assertEquals(start + 1, focusedPosition())
        repeat(rows - 1) { screen.press(KeyEvent.KEYCODE_DPAD_DOWN) }
        val beforeScroll = focusedPosition()
        assertEquals(rows - 1, beforeScroll / columns)
        assertEquals(0, grid.firstVisibleItemIndex)
        assertEquals(0, cursor.activity)
        assertFalse(cursor.expanded)

        screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
        assertEquals(columns, grid.firstVisibleItemIndex)
        assertTrue(cursor.expanded)
        val afterScroll = focusedPosition()
        assertEquals(rows, afterScroll / columns)
        assertEquals("before=$beforeScroll after=$afterScroll columns=$columns", afterScroll, cursor.active)
        val activity = cursor.activity
        val pulse = cursor.pulse
        screen.press(KeyEvent.KEYCODE_DPAD_RIGHT)
        assertEquals(afterScroll + 1, focusedPosition())
        screen.press(KeyEvent.KEYCODE_DPAD_UP)
        assertEquals(columns, grid.firstVisibleItemIndex)
        assertEquals(activity, cursor.activity)
        assertEquals(pulse, cursor.pulse)
        screen.idleCursor()
        assertFalse(cursor.expanded)
        screen.press(KeyEvent.KEYCODE_DPAD_LEFT)
        assertFalse(cursor.expanded)
        repeat(rows - 1) { screen.press(KeyEvent.KEYCODE_DPAD_UP) }
        assertEquals(0, grid.firstVisibleItemIndex)
        assertTrue(cursor.expanded)
        assertEquals(0, focusedPosition() / columns)
        assertEquals(focusedPosition(), cursor.active)
    }

    private fun cursorCards() = (1..97).map { n ->
        LibraryMediaCard("movie$n", "Movie $n", "2026", "Movies",
            MediaRouteArgs(BrowseMediaType.Movie, "movie$n", "movies", BrowseSourceSurface.LibraryGrid),
            null, null, null)
    }

    @Test(timeout = 60_000)
    fun rightEdgeCanReachAnOffscreenGroupAndReturnWithoutOpeningIt() = withScreen(820, 540, 1f) { screen ->
        val cards = cursorCards()
        val scope = ServerCacheScope.from("https://example.test", "test")
        val focus = TvFocusRestorer("browse")
        val grid = LazyGridState()
        val groups = requireNotNull(LibraryGroups.create(BrowseSortField.Title,
            listOf(BrowseSortGroup(0, "A"), BrowseSortGroup(61, "M"), BrowseSortGroup(62, "N"),
                BrowseSortGroup(96, "Z")), cards.size))
        val cursor = LibraryCursor(groups)
        val index = TvBrowseGridIndex(cards)
        var opened = false
        screen.setContent {
            CompositionLocalProvider(LocalDensity provides Density(1f, 1f)) {
                FerrexTheme {
                    RememberTvFocusEntry(focus)
                    TvBrowseMediaGrid(cards, BrowseViewMode.Posters, emptyMap(), null,
                        scope, focus, grid, true, { opened = true }, { null },
                        null, { false }, { "Play" }, cursor = cursor)
                }
            }
        }
        screen.settle()
        val columns = grid.layoutInfo.visibleItemsInfo.count { it.row == 0 }
        repeat(columns - 1) { screen.press(KeyEvent.KEYCODE_DPAD_RIGHT) }
        val edge = focus.state.lastTarget(focus.screen)
        assertEquals(index.items[columns - 1].second.renderKey, edge?.item)
        screen.press(KeyEvent.KEYCODE_DPAD_RIGHT)
        assertTrue(cursor.remote)
        val entered = cursor.activity
        screen.press(KeyEvent.KEYCODE_DPAD_UP)
        assertEquals(entered, cursor.activity)
        screen.press(KeyEvent.KEYCODE_DPAD_LEFT)
        assertFalse(cursor.remote)
        assertFalse(cursor.expanded)
        assertEquals(edge, focus.state.lastTarget(focus.screen))
        screen.press(KeyEvent.KEYCODE_DPAD_RIGHT)
        screen.idleCursor()
        assertTrue(cursor.remote && cursor.expanded)
        screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
        assertEquals("M", groups.label(cursor.active))
        assertTrue(grid.layoutInfo.visibleItemsInfo.any { it.index == 61 })
        val first = grid.firstVisibleItemIndex
        screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
        assertEquals("N", groups.label(cursor.active))
        assertEquals(first, grid.firstVisibleItemIndex)
        screen.press(KeyEvent.KEYCODE_DPAD_UP)
        assertEquals("M", groups.label(cursor.active))
        screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
        screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
        assertEquals("Z", groups.label(cursor.active))
        assertTrue(grid.layoutInfo.visibleItemsInfo.any { it.index == 96 })
        val last = cursor.activity
        screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
        assertEquals(last, cursor.activity)
        screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
        assertFalse(cursor.remote)
        assertFalse(cursor.expanded)
        assertFalse(opened)
        assertEquals(index.items.last().second.renderKey, focus.state.lastTarget(focus.screen)?.item)
        screen.press(KeyEvent.KEYCODE_DPAD_RIGHT)
        assertTrue(cursor.remote)
        assertEquals("Z", groups.label(cursor.active))
        screen.activity.onBackPressedDispatcher.onBackPressed()
        screen.settle()
        assertFalse(cursor.remote)
        assertFalse(opened)
        assertEquals(index.items.last().second.renderKey, focus.state.lastTarget(focus.screen)?.item)
        screen.press(KeyEvent.KEYCODE_DPAD_UP)
        assertNotEquals(index.items.last().second.renderKey, focus.state.lastTarget(focus.screen)?.item)
    }

    @Test(timeout = 60_000)
    fun browseDpadFitsWholeRowsAndBackRestoresTheScrolledCard() = withScreen(640, 400, 2f) { screen ->
        val cards = (1..32).map { n ->
            LibraryMediaCard("movie$n", "Movie with a longer title $n", "2026", "Movies",
                MediaRouteArgs(BrowseMediaType.Movie, "movie$n", "movies", BrowseSourceSurface.LibraryGrid),
                null, null, null)
        }
        val scope = ServerCacheScope.from("https://example.test", "test")
        val focus = TvFocusRestorer("browse")
        val grid = LazyGridState()
        val toolbar = FocusRequester()
        var details by mutableStateOf(false)
        screen.setContent {
            CompositionLocalProvider(LocalDensity provides Density(1f, 2f)) {
                FerrexTheme {
                    if (details) {
                        BackHandler { details = false }
                        TvFocusableSurface({}, "Title details", testTag = "title-details", compact = true) {}
                    } else {
                        RememberTvFocusEntry(focus)
                        Column {
                            TvFocusableSurface({}, "Browse controls", modifier = Modifier.height(100.dp),
                                focusRequester = toolbar, testTag = "toolbar", compact = true) {}
                            TvBrowseMediaGrid(cards, BrowseViewMode.Posters, emptyMap(), null,
                                scope, focus, grid, true, { details = true }, { null },
                                null, { false }, { "Play" },
                                onMoveUp = { toolbar.requestFocus(); true })
                        }
                    }
                }
            }
        }
        screen.settle()
        repeat(4) {
            screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
            val viewport = grid.layoutInfo
            assertTrue(viewport.visibleItemsInfo.isNotEmpty())
            assertTrue(viewport.visibleItemsInfo.all {
                it.offset.y >= viewport.viewportStartOffset &&
                    it.offset.y + it.size.height <= viewport.viewportEndOffset
            })
        }
        val before = focus.state.lastTarget(focus.screen)
        val item = grid.firstVisibleItemIndex
        assertTrue(item > 0)
        assertEquals(0, grid.firstVisibleItemScrollOffset)
        screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
        assertTrue(details)
        screen.activity.onBackPressedDispatcher.onBackPressed()
        screen.settle()
        assertEquals(before, focus.state.lastTarget(focus.screen))
        assertEquals(item, grid.firstVisibleItemIndex)
        val target = requireNotNull(before)
        assertTrue(screen.tag(FerrexQaTags.Tv.poster(TvGridFocusPolicy.SURFACE_CARDS, target.item))
            .config.getOrNull(SemanticsProperties.Focused) == true)
        repeat(8) { screen.press(KeyEvent.KEYCODE_DPAD_UP) }
        assertEquals(0, grid.firstVisibleItemIndex)
        assertEquals(0, grid.firstVisibleItemScrollOffset)
        assertTrue(screen.tag("toolbar").config.getOrNull(SemanticsProperties.Focused) == true)
    }

    @Test(timeout = 60_000)
    fun homeDpadRevealsLeadingContentBeforeLeavingTheFirstShelf() = withScreen(720, 380, 1f) { screen ->
        val scroll = ScrollState(0)
        val header = FocusRequester()
        val sections = listOf("notice", "first", "second", "third")
        var focused by mutableStateOf<String?>(null)
        screen.setContent {
            FerrexTheme {
                Column {
                    TvFocusableSurface({}, "Home header", focusRequester = header, testTag = "header", compact = true) {}
                    TvHomeViewport(sections, focused, "first", scroll, true,
                        onFocusHeader = { header.requestFocus(); true }) { sizes ->
                        TvHomeViewportSection("notice", sizes) {
                            androidx.compose.foundation.layout.Spacer(Modifier.height(285.dp))
                        }
                        sections.drop(1).forEach { shelf ->
                            TvHomeViewportSection(shelf, sizes) {
                                TvFocusableSurface({}, shelf, modifier = Modifier.height(154.dp), compact = true,
                                    onFocused = { focused = shelf }, testTag = shelf) {}
                            }
                        }
                    }
                }
            }
        }
        screen.settle()
        assertTrue(screen.tag("first").config[SemanticsActions.RequestFocus].action!!.invoke())
        screen.settle()
        assertEquals("first", focused)
        repeat(2) { screen.press(KeyEvent.KEYCODE_DPAD_DOWN) }
        assertEquals("third", focused)
        assertEquals("Home scroll ${scroll.value}/${scroll.maxValue}",
            154f, screen.tag("third").boundsInRoot.height, 1f)
        assertTrue(scroll.value > 0)
        repeat(3) { screen.press(KeyEvent.KEYCODE_DPAD_UP) }
        assertEquals("first", focused)
        assertEquals(0, scroll.value)
        screen.press(KeyEvent.KEYCODE_DPAD_UP)
        assertTrue(screen.tag("header").config.getOrNull(SemanticsProperties.Focused) == true)
    }

    @Test(timeout = 60_000)
    fun seeAllIsTheRailsLastCardAndARestoredPlaceRevealsIt() = withScreen(640, 400, 1f) { screen ->
        val entries = (1..12).map { n -> TvPosterEntry("movie$n", "Movie $n", "2026", null, null, null, null) }
        val surface = "home-row:shelf"
        val focus = TvFocusRestorer("home")
        focus.record(surface, TvRailSeeAllKey)
        val rail = androidx.compose.foundation.lazy.LazyListState()
        var opened = 0
        screen.setContent {
            FerrexTheme {
                TvPosterRow(null, "", entries, emptyMap(), null, ServerCacheScope.from("https://example.test", "test"),
                    focus, surface, autoFocus = true, onSelect = {}, listState = rail,
                    onSeeAll = { opened++ }, rowTitle = "Shelf")
            }
        }
        screen.settle()
        // The rail starts at its first poster; the restored place is off screen until revealed.
        val seeAll = FerrexQaTags.Tv.action(surface, "see-all")
        assertTrue(screen.tag(seeAll).config.getOrNull(SemanticsProperties.Focused) == true)
        assertEquals(entries.size, rail.layoutInfo.visibleItemsInfo.last().index)
        screen.press(KeyEvent.KEYCODE_DPAD_LEFT)
        assertEquals("movie12", focus.state.lastTarget("home")?.item)
        screen.press(KeyEvent.KEYCODE_DPAD_RIGHT)
        assertEquals(TvRailSeeAllKey, focus.state.lastTarget("home")?.item)
        assertTrue(screen.tag(seeAll).config.getOrNull(SemanticsProperties.Focused) == true)
        screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
        assertEquals(1, opened)
    }

    @Test(timeout = 60_000)
    fun broadcastRemoteOnlyReachesGrantedDestinations() = withScreen(1280, 720, 1f) { screen ->
        val directory = BroadcastDirectory(mutableStateOf(null))
        screen.setContent {
            FerrexTheme(tv = true) {
                ChannelRemoteInput()
                Column {
                    BroadcastEntry(directory)
                    androidx.compose.material3.Button({}) { androidx.compose.material3.Text("Personal channels") }
                }
            }
        }
        screen.settle()
        assertNull(screen.label("Live TV"))
        assertNull(screen.label("Recordings"))
        val personal = requireNotNull(screen.label("Personal channels"))
        assertTrue(personal.config[SemanticsActions.RequestFocus].action!!.invoke())
        screen.settle()
        screen.press(KeyEvent.KEYCODE_DPAD_UP)
        assertEquals("Personal channels", screen.focusedLabel())
        directory.update(BroadcastAccess.Recordings)
        screen.settle()
        assertNull(screen.label("Live TV"))
        screen.press(KeyEvent.KEYCODE_DPAD_UP)
        assertEquals("Recordings", screen.focusedLabel())
        screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
        assertEquals(BroadcastTab.Library, directory.tab)
        directory.update(BroadcastAccess.Live)
        screen.settle()
        screen.press(KeyEvent.KEYCODE_DPAD_LEFT)
        assertEquals("Live TV", screen.focusedLabel())
        screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
        assertEquals(BroadcastTab.Guide, directory.tab)
        directory.update(BroadcastAccess.Hidden)
        screen.settle()
        assertNull(directory.tab)
        assertNull(screen.label("Live TV"))
        assertNull(screen.label("Recordings"))
    }

    private fun enqueueGuide(server: MockWebServer) {
        server.enqueue(MockResponse().setBody("""
            {"data":{"version":1,"now":1000,"start":0,"end":14400,"total":1,
                "sources":[{"id":"a","name":"Antenna","can_record":true,"streams":1,"in_use":0}],
                "channels":[{"id":"c","source":"a","name":"Public TV","number":"12",
                    "favourite":false,"hidden":false,"programmes":[{"id":"programme",
                    "title":"Harbour","start":800,"end":3200,"genre":"series","new":true}]}]}}
        """.trimIndent()))
        server.enqueue(MockResponse().setBody("""
            {"data":{"now":1000,"storage":{"used":0,"quota":9999999,"available":9000000,"trash_hours":8},
                "rules":[],"recordings":[],"destinations":[]}}
        """.trimIndent()))
    }

    @Test(timeout = 60_000)
    fun aLateGuideKeepsTheControlChosenWhileItWasLoading() = delayedGuide { screen ->
        screen.press(KeyEvent.KEYCODE_DPAD_RIGHT)
    }

    @Test(timeout = 60_000)
    fun aLateGuideKeepsTheSearchDraftAndKeyboardFocus() = delayedGuide { screen ->
        screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
        val field = requireNotNull(screen.focusedNode())
        val type = requireNotNull(field.config.getOrNull(SemanticsActions.SetText)?.action) { screen.focusedLabel() }
        assertTrue(type(AnnotatedString("Harb")))
        screen.settle()
        assertEquals("Harb", screen.focusedNode()?.config?.getOrNull(SemanticsProperties.EditableText)?.text)
    }

    private fun delayedGuide(interact: (Screen) -> Unit) {
        val server = MockWebServer()
        val scope = CoroutineScope(Dispatchers.Default + SupervisorJob())
        try {
            val binding = channelBinding(server.url("/").toString())
            val api = BroadcastTransport(scope, { ChannelCredentials("local-session") { true } }, { true })
            withScreen(1280, 800, 1f) { screen ->
                screen.setContent {
                    FerrexTheme(tv = true) {
                        CompositionLocalProvider(LocalChannelBackInShell provides true) {
                            BroadcastScreen(api, binding, BroadcastTab.Guide, true, { _, _, _ -> false }, { fail("Left guide") })
                        }
                    }
                }
                screen.settle()
                assertNotNull(server.takeRequest(5, TimeUnit.SECONDS))
                assertTrue("Waiting on the guide. Focus is on ${screen.focusedLabel()}",
                    screen.label("Your channels")?.config?.getOrNull(SemanticsProperties.Focused) == true)
                val initial = screen.focusedNode()?.id
                interact(screen)
                val picked = requireNotNull(screen.focusedNode()) { screen.focusedLabel() }
                val draft = picked.config.getOrNull(SemanticsProperties.EditableText)
                assertNotEquals("The D-pad must move focus", initial, picked.id)
                enqueueGuide(server)
                screen.awaitListing()
                assertEquals("Loading a listing must not redirect the next remote press", picked.id, screen.focusedNode()?.id)
                assertEquals(draft, screen.focusedNode()?.config?.getOrNull(SemanticsProperties.EditableText))
            }
        } finally {
            scope.cancel()
            server.shutdown()
        }
    }

    @Test(timeout = 60_000)
    @androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
    fun broadcastPlayerCrossesBetweenVideoAndActionsByRemote() = withScreen(1280, 720, 1f) { screen ->
        val info = LiveReadout("City News", null, null, null, 600L, false, false)
        val decoder = androidx.media3.exoplayer.ExoPlayer.Builder(screen.activity).build()
        val video = LiveVideoView(screen.activity).apply {
            player = decoder
            controllerShowTimeoutMs = 0
            isFocusable = true
        }
        var headerFocus = false
        var jumped by mutableStateOf(false)
        try {
            screen.setContent {
                FerrexTheme(tv = true) {
                    CompositionLocalProvider(LocalChannelBackInShell provides true) {
                        Box(Modifier.fillMaxSize()) {
                            AndroidView(modifier = Modifier.fillMaxSize(), factory = { video })
                            LiveBanner(
                                if (jumped) info.copy(lag = 0L) else info,
                                busy = false, recordEnabled = false, retry = false,
                                jump = { jumped = true }, beginning = {},
                                switch = null, record = null, dismiss = {},
                                onFocus = { headerFocus = it }, video = video
                            )
                        }
                    }
                }
            }
            screen.settle()
            video.showController()
            screen.settle()
            assertTrue(video.focusTransport())
            screen.settle()
            assertTrue("Video controls should have focus", video.hasFocus())
            screen.press(KeyEvent.KEYCODE_DPAD_UP)
            assertTrue("Up reaches the live actions from Media3", headerFocus)
            screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
            assertTrue("Down returns to the video controls", video.hasFocus())
            screen.press(KeyEvent.KEYCODE_DPAD_UP)
            screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertTrue("The first action returns to live", jumped)
            assertNull(screen.label("Jump to live"))
            assertTrue("Focus stays usable after Jump disappears", video.hasFocus())
            // At live on a single view-only channel, Close is the only header control.
            screen.press(KeyEvent.KEYCODE_DPAD_UP)
            assertTrue("Up can still reach Close", headerFocus)
            screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
            assertTrue("Close returns to the transport", video.hasFocus())
        } finally {
            video.player = null
            decoder.release()
        }
    }

    @Test(timeout = 60_000)
    fun broadcastPlayerMovesFromReturnToLiveToRecordByRemote() = withScreen(1280, 720, 1f) { screen ->
        val earlier = AirTime(1799998200, 1800000000, "Along the Coast", "Headlands")
        val now = AirTime(1800000000, 1800003600, "Evening report")
        val air = OnAir("news", "City News", "7", 1800000300, true, false, listOf(earlier, now))
        val info = LiveReadout("News", air, 1799999700, now, 600L, false, false)
        var chosen = ""
        screen.setContent {
            FerrexTheme(tv = true) {
                CompositionLocalProvider(LocalChannelBackInShell provides true) {
                    androidx.compose.material3.Surface {
                        LiveBanner(
                            info, busy = false, recordEnabled = true, retry = false,
                            jump = { chosen = "live" }, beginning = {},
                            switch = { chosen = "step $it" }, record = { chosen = "record" },
                            dismiss = {}, onFocus = {}
                        )
                    }
                }
            }
        }
        screen.settle()
        val jump = requireNotNull(screen.label("Jump to live"))
        assertTrue(jump.config[SemanticsActions.RequestFocus].action!!.invoke())
        screen.settle()
        for (label in listOf("Channel −", "Channel +", "Record now")) {
            screen.press(KeyEvent.KEYCODE_DPAD_RIGHT)
            assertTrue("Focus on $label", screen.label(label)?.config?.getOrNull(SemanticsProperties.Focused) == true)
        }
        screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
        assertEquals("record", chosen)
    }

    @Test(timeout = 60_000)
    fun broadcastGuideLibraryStartsOnWatchAndRestoresTheSelectedEdition() {
        val server = MockWebServer()
        server.start()
        val scope = CoroutineScope(Dispatchers.Default + SupervisorJob())
        try {
            val binding = channelBinding(server.url("/").toString())
            val api = BroadcastTransport(scope, { ChannelCredentials("local-session") { true } }, { true })
            val fixture = requireNotNull(javaClass.getResourceAsStream("/broadcast/series.json"))
                .bufferedReader().use { org.json.JSONObject(it.readText()) }
            for (section in listOf("guide", "recorder")) {
                val envelope = org.json.JSONObject().put("data", fixture.getJSONObject(section))
                server.enqueue(MockResponse().setBody(envelope.toString()))
            }
            withScreen(1280, 800, 1f) { screen ->
                var left = false
                screen.setContent {
                    FerrexTheme(tv = true) {
                        CompositionLocalProvider(LocalChannelBackInShell provides true) {
                            BroadcastScreen(api, binding, BroadcastTab.Library, true, { _, _, _ -> false }, { left = true })
                        }
                    }
                }
                screen.settle()
                repeat(12) { if (screen.label("Watch from beginning") == null) screen.settle() }
                screen.settle()
                fun focused(label: String) {
                    assertTrue("Focus on $label", screen.label(label)?.config?.getOrNull(SemanticsProperties.Focused) == true)
                }
                focused("Watch from beginning")
                screen.choose("Northern Coast · S1 E1 · Sandbanks")
                focused("Resume at 12:14")
                screen.choose("Back")
                focused("Resume at 12:14")
                assertFalse(left)
                assertEquals(2, server.requestCount)
            }
        } finally {
            scope.cancel()
            server.shutdown()
        }
    }

    @Test(timeout = 60_000)
    fun broadcastGuideKeepsTimeThroughLongShowsAndGapsAndOnlyOffersFutureActions() {
        val server = MockWebServer()
        server.start()
        val scope = CoroutineScope(Dispatchers.Default + SupervisorJob())
        try {
            val binding = channelBinding(server.url("/").toString())
            val api = BroadcastTransport(scope, { ChannelCredentials("local-session") { true } }, { true })
            server.enqueue(MockResponse().setBody("""
                {"data":{"version":1,"now":1000,"start":0,"end":14400,"total":4,
                    "sources":[{"id":"a","name":"Antenna","can_record":true,"streams":1,"in_use":0}],
                    "channels":[{"id":"c","source":"a","name":"City","number":"1","favourite":false,
                        "hidden":false,"programmes":[{"id":"1","title":"Headlines","start":0,"end":1800,"genre":"news"},
                        {"id":"2","title":"Harbour","start":1800,"end":3600,"genre":"series"}]},
                        {"id":"d","source":"a","name":"Cinema","number":"2","favourite":false,
                        "hidden":false,"programmes":[{"id":"3","title":"Sunset","start":-500,"end":8000,"genre":"film"}]},
                        {"id":"e","source":"a","name":"Weather","number":"3","favourite":false,
                        "hidden":false,"programmes":[]},
                        {"id":"f","source":"a","name":"Sports","number":"4","favourite":false,
                        "hidden":false,"programmes":[{"id":"4","title":"Golf","start":0,"end":1800,"genre":"sport"},
                        {"id":"5","title":"Cycling","start":1800,"end":3600,"genre":"sport"},
                        {"id":"6","title":"Athletics","start":3600,"end":7200,"genre":"sport"}]}]}}
            """.trimIndent()))
            server.enqueue(MockResponse().setBody("""
                {"data":{"now":1000,"storage":{"used":0,"quota":9999999,"available":9000000,"trash_hours":8},
                    "rules":[],"recordings":[],"destinations":[]}}
            """.trimIndent()))
            withScreen(1280, 800, 1f) { screen ->
                var left = false
                screen.setContent {
                    FerrexTheme(tv = true) {
                        CompositionLocalProvider(LocalChannelBackInShell provides true) {
                            BroadcastScreen(api, binding, BroadcastTab.Guide, true, { _, _, _ -> false }, { left = true })
                        }
                    }
                }
                screen.settle()
                repeat(8) { if (screen.label("Headlines") == null) screen.settle() }
                screen.settle()
                fun focused(label: String) {
                    assertTrue("Focus on $label", screen.label(label)?.config?.getOrNull(SemanticsProperties.Focused) == true)
                }
                focused("Headlines")
                screen.press(KeyEvent.KEYCODE_DPAD_RIGHT)
                focused("Harbour")
                screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
                focused("Sunset")
                screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
                focused("No listings  ·  Set timer")
                screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
                focused("Cycling")
                screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
                focused("Record programme")
                assertNull(screen.label("Watch live"))
                assertNull(screen.label("Record now"))
                screen.choose("Back")
                focused("Cycling")
                screen.press(KeyEvent.KEYCODE_DPAD_UP)
                focused("No listings  ·  Set timer")
                screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
                focused("Schedule recording")
                // The gap starts at the next whole minute, 1020 on this guide.
                screen.choose("+5")
                assertNotNull(screen.label("Start minute  " + com.ferrex.android.ui.broadcast.clock(1320, "mm")))
                screen.choose("−5")
                assertNotNull(screen.label("Start minute  " + com.ferrex.android.ui.broadcast.clock(1020, "mm")))
                screen.choose("+15")
                assertNotNull(screen.label("Length 75 min"))
                screen.choose("−15")
                assertNotNull(screen.label("Length 60 min"))
                screen.choose("Back")
                focused("No listings  ·  Set timer")
                assertEquals(2, server.requestCount)
                screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
                focused("Cycling")
                screen.press(KeyEvent.KEYCODE_DPAD_RIGHT)
                focused("Athletics")

                server.enqueue(MockResponse().setBody("""
                    {"data":{"version":1,"now":1000,"start":7200,"end":14400,"total":2,
                      "sources":[{"id":"a","name":"Antenna","can_record":true,"streams":1,"in_use":0}],
                      "channels":[{"id":"c","source":"a","name":"City","number":"1","favourite":false,
                        "hidden":false,"programmes":[{"id":"7","title":"Briefing","start":7200,"end":14400,"genre":"news"}]},
                        {"id":"f","source":"a","name":"Sports","number":"4","favourite":false,
                        "hidden":false,"programmes":[{"id":"8","title":"Match replay","start":7200,"end":14400,"genre":"sport"}]}]}}
                """.trimIndent()))
                server.enqueue(MockResponse().setBody("""
                    {"data":{"now":1000,"storage":{"used":0,"quota":9999999,"available":9000000,"trash_hours":8},
                        "rules":[],"recordings":[],"destinations":[]}}
                """.trimIndent()))
                screen.press(KeyEvent.KEYCODE_DPAD_RIGHT)
                repeat(8) { if (screen.label("Match replay") == null) screen.settle() }
                screen.settle()
                focused("Match replay")
                assertFalse(left)
                assertEquals(4, server.requestCount)
                val paths = List(4) { server.takeRequest(5, java.util.concurrent.TimeUnit.SECONDS)?.requestUrl }
                assertEquals("7200", paths[2]?.queryParameter("start"))
                assertEquals("14400", paths[2]?.queryParameter("end"))
            }
        } finally {
            scope.cancel()
            server.shutdown()
        }
    }

    @Test(timeout = 60_000)
    fun broadcastGuideAndSeriesEditorReturnToTheSameStationWithoutTuning() {
        val server = MockWebServer()
        server.start()
        val scope = CoroutineScope(Dispatchers.Default + SupervisorJob())
        try {
            val binding = channelBinding(server.url("/").toString())
            val api = BroadcastTransport(scope, { ChannelCredentials("local-session") { true } }, { true })
            enqueueGuide(server)
            withScreen(1280, 800, 1f) { screen ->
                var left = false
                screen.setContent {
                    FerrexTheme(tv = true) {
                        CompositionLocalProvider(LocalChannelBackInShell provides true) {
                            BroadcastScreen(api, binding, BroadcastTab.Guide, true, { _, _, _ -> false }, { left = true })
                        }
                    }
                }
                screen.awaitListing()
                assertTrue("Select should open the first listing, but focus is on ${screen.focusedLabel()}",
                    screen.label("Harbour")?.config?.getOrNull(SemanticsProperties.Focused) == true)
                screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
                assertNotNull(screen.label("Watch live"))
                screen.choose("Back")
                val selected = requireNotNull(screen.label("Harbour"))
                assertTrue("Return to the same programme in the guide",
                    selected.config.getOrNull(SemanticsProperties.Focused) == true)
                screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
                screen.choose("Record series")
                assertNotNull(screen.label("New episodes only"))
                assertTrue("Save is the primary action, opening the editor makes no request",
                    screen.label("Record series")?.config?.getOrNull(SemanticsProperties.Focused) == true)
                screen.choose("Back")
                assertTrue("Return to the programme on the same action",
                    screen.label("Record series")?.config?.getOrNull(SemanticsProperties.Focused) == true)
                assertFalse(left)
                assertEquals(2, server.requestCount)
                // A station can be slow to answer. Leaving its detail view
                // while the request is in flight must retire the new ticket.
                val opened = CountDownLatch(1)
                val release = CountDownLatch(1)
                val closed = CountDownLatch(1)
                val id = UUID.randomUUID().toString()
                val manifest = "/api/v1/live/screens/$id/index.m3u8?key=${UUID.randomUUID()}"
                server.dispatcher = object : Dispatcher() {
                    override fun dispatch(request: RecordedRequest): MockResponse {
                        if (request.method == "DELETE" && request.path == "/api/v1/live/screens/$id") {
                            closed.countDown()
                            return MockResponse().setResponseCode(204)
                        }
                        if (request.method != "POST" || request.path != "/api/v1/live/screens") {
                            return MockResponse().setResponseCode(404)
                        }
                        opened.countDown()
                        release.await(10, TimeUnit.SECONDS)
                        return MockResponse().setBody("""
                            {"data":{"id":"$id","manifest":"$manifest",
                                "start_at_beginning":false,"window_seconds":1800}}
                        """.trimIndent())
                    }
                }
                try {
                    screen.choose("Watch live")
                    assertTrue(opened.await(5, TimeUnit.SECONDS))
                    screen.choose("Back")
                } finally {
                    release.countDown()
                }
                repeat(8) { if (closed.count > 0) screen.settle() }
                assertTrue(closed.await(5, TimeUnit.SECONDS))
                assertEquals(4, server.requestCount)
                assertFalse(left)
            }
        } finally {
            scope.cancel()
            server.shutdown()
        }
    }

    private fun withScreen(width: Int, height: Int, fontScale: Float, body: (Screen) -> Unit) {
        android.os.Trace::class.java.getDeclaredMethod("setAppTracingAllowed", Boolean::class.javaPrimitiveType)
            .apply { isAccessible = true }.invoke(null, false)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        Shadows.shadowOf(activity.packageManager).setSystemFeature(PackageManager.FEATURE_LEANBACK, true)
        val metrics = activity.resources.displayMetrics.apply {
            density = 1f
            scaledDensity = fontScale
            densityDpi = 160
            widthPixels = width
            heightPixels = height
        }
        val config = activity.resources.configuration.apply { densityDpi = 160; this.fontScale = fontScale }
        @Suppress("DEPRECATION") activity.resources.updateConfiguration(config, metrics)
        controller.visible()
        controller.windowFocusChanged(true)
        val screen = Screen(activity, width, height)
        try {
            body(screen)
        } finally {
            screen.close()
            controller.pause().stop().destroy()
        }
    }

    // Robolectric lacks continuous window vsync. Drive the same Compose
    // recomposition, focus relocation and placement phases as the device.
    private class Screen(val activity: ComponentActivity, val width: Int, val height: Int) : AutoCloseable {
        private val dispatcher = StandardTestDispatcher()
        private val clock = BroadcastFrameClock()
        private val recomposer = Recomposer(dispatcher + clock)
        private val runner = CoroutineScope(dispatcher + clock).launch { recomposer.runRecomposeAndApplyChanges() }
        private var frameTime = 0L

        fun setContent(content: @Composable () -> Unit) {
            activity.setContentView(ComposeView(activity).apply {
                setParentCompositionContext(recomposer)
                setContent(content)
            })
        }

        fun settle() {
            val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
            val canvas = Canvas(bitmap)
            val decor = activity.window.decorView
            try {
                repeat(16) {
                    Snapshot.sendApplyNotifications()
                    dispatcher.scheduler.runCurrent()
                    frameTime += 16_000_000L
                    clock.sendFrame(frameTime)
                    dispatcher.scheduler.runCurrent()
                    Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(48))
                    views(decor).forEach { it.forceLayout() }
                    decor.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                        View.MeasureSpec.makeMeasureSpec(height, View.MeasureSpec.EXACTLY))
                    decor.layout(0, 0, width, height)
                    decor.draw(canvas)
                }
            } finally {
                bitmap.recycle()
            }
        }

        fun press(code: Int) {
            activity.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
            activity.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code))
            settle()
        }

        @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
        fun idleCursor() {
            dispatcher.scheduler.advanceTimeBy(1_500)
            settle()
        }

        override fun close() {
            views(activity.window.decorView).filterIsInstance<ComposeView>().forEach { it.disposeComposition() }
            recomposer.cancel()
            runner.cancel()
            dispatcher.scheduler.runCurrent()
        }

        private fun nodes() = views(activity.window.decorView).mapNotNull { child ->
            child.javaClass.methods.firstOrNull { it.name == "getSemanticsOwner" && it.parameterCount == 0 }
                ?.invoke(child) as? SemanticsOwner
        }.flatMap { descendants(it.rootSemanticsNode) }

        fun focusedNode() = nodes().firstOrNull { it.config.getOrNull(SemanticsProperties.Focused) == true }

        fun focusedLabel(): String {
            val focus = focusedNode() ?: return "no control (window focused = ${activity.hasWindowFocus()})"
            return focus.config.getOrNull(SemanticsProperties.Text)?.joinToString { it.text } ?: "control ${focus.id}"
        }

        fun label(text: String): SemanticsNode? = nodes().firstOrNull { node ->
            node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == text } == true
        }

        fun awaitListing() {
            // Rendering virtual frames doesn't advance the HTTP and decoding threads.
            repeat(32) {
                settle()
                if (label("Harbour") != null) {
                    settle()
                    return
                }
            }
            fail("The guide never arrived. Focus was on ${focusedLabel()}")
        }

        fun choose(text: String) {
            val control = requireNotNull(label(text)) { "Missing label $text" }
            assertTrue("No action for $text", control.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke() == true)
            settle()
        }

        fun tag(tag: String): SemanticsNode =
            nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
    }

    private companion object {
        fun views(view: View): List<View> = listOf(view) + if (view is ViewGroup)
            (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()

        fun descendants(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::descendants)
    }
}
