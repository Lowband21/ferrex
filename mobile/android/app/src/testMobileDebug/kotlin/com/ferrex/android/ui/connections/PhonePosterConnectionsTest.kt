package com.ferrex.android.ui.connections

import android.app.Application
import android.view.KeyEvent.KEYCODE_DPAD_UP
import android.view.KeyEvent.KEYCODE_ENTER
import android.view.KeyEvent.KEYCODE_ESCAPE
import android.view.KeyEvent.KEYCODE_MENU
import android.view.KeyEvent.KEYCODE_TAB
import android.view.MotionEvent.*
import android.view.ViewConfiguration
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.collections.CollectionMediaId
import com.ferrex.android.core.contentaccess.verifiedTestScope
import com.ferrex.android.core.home.HomePresentationActions
import com.ferrex.android.core.library.*
import com.ferrex.android.navigation.RouteRestoreBinding
import com.ferrex.android.navigation.RouteRestoreIdentity
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.home.AuthenticatedPhoneShell
import com.ferrex.android.ui.home.HomeDestinationContent
import com.ferrex.android.ui.home.LibraryDestinationContent
import com.ferrex.android.ui.home.PhoneLibraryViewMode
import com.ferrex.android.ui.library.PhoneBrowseQueryPresentation
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.android.ui.watch.BulkWatchActions
import com.ferrex.android.ui.watch.LocalBulkWatchActions
import com.ferrex.android.ui.watch.PhoneWatchSelection
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.LooperMode

/** Exercise the composed library grid, including its existing watch selection owner. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w360dp-h760dp-port-xxhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
internal class PhonePosterConnectionsTest {
    private val commands = mutableListOf<String>()
    private val library = "00000000-0000-4000-8000-000000000002"
    private val selection = PhoneWatchSelection().apply { context(library) }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun grid(
        layout: PhoneLibraryViewMode,
        connected: Boolean = true,
        width: Int = 1080,
        keyboard: Boolean = false,
    ): RenderedScreen {
        val scope = verifiedTestScope("https://fixture.invalid", "00000000-0000-4000-8000-000000000001", listOf(library))
        val art = ConnectionPosters(library)
        val session = art.session(scope)
        val cards = art.libraryCards.map { it.copy(route = it.route.copy(sourceSurface = BrowseSourceSurface.LibraryGrid)) }
        val movies = LibraryInfo(library, "Films", LibraryKind.Movies)
        val server = "00000000-0000-4000-8000-000000000003"
        val binding = LibraryIndexBinding(RouteRestoreBinding(
            RouteRestoreIdentity(session.serverUrl, session.user.id, "grid", server),
            session.sessionKey, "local-order", 1, setOf(library)), 1, 1)
        val capabilities = LibraryIndexCapabilities(true, true, listOf(BrowseSortField.Title), listOf(BrowseFilterField.MediaType), 1000)
        val order = ResolvedLibraryQueryIndex(binding, movies, LibraryBrowseQuery(), capabilities,
            LibraryIndexStamp(session.user.id, server, 1, 1, 1, 1),
            cards.map { LibraryCatalogEntry(CollectionMediaId("movie", it.route.mediaId), library) },
            LibraryPartitionCount(cards.size, cards.size), 1)
        val query = PhoneBrowseQueryPresentation(LibraryBrowseControlsState(library = movies,
            capabilities = capabilities, order = order), order) {}
        val watch = BulkWatchActions(selection, true) { _, _ -> error("A hold must never mark a title watched") }
        return RenderedScreen(width, 2280, television = false) {
            // Robolectric dispatches keys directly to the activity. Supply
            // the keyboard input mode and initial focus that the window
            // normally requests when a hardware keyboard takes over.
            if (keyboard) {
                val input = LocalInputModeManager.current
                val focus = LocalFocusManager.current
                LaunchedEffect(input, focus) {
                    input.requestInputMode(InputMode.Keyboard)
                    androidx.compose.runtime.withFrameNanos { }
                    focus.moveFocus(FocusDirection.Next)
                }
            }
            FerrexTheme {
                art.HomeBackground {
                    CompositionLocalProvider(LocalBulkWatchActions provides watch) {
                        AuthenticatedPhoneShell(PhoneShellDestination.Libraries, {}, connection = art.health) { padding ->
                            LibraryDestinationContent(padding, art.health, HomeLibraryTab.Movies,
                                emptyList(), emptyList(), listOf(movies), emptyList(), library, null, {}, {},
                                movies, null, IndexedMovieCards(cards, 0, 0), emptyList(), query, art.images,
                                true, art.loader, scope, rememberLazyGridState(), LibraryFreshness.Fresh(cards.size, 1), library,
                                onSelect = { commands.add("Details ${it.title}") }, onSyncSelected = {}, onClearSelected = {},
                                onChangeServer = {}, onResetConnection = {}, onOpenDiagnostics = {}, layout = layout,
                                onPlay = { commands.add("Play ${it.title}") }, onSave = { commands.add("Save ${it.title}") },
                                onConnections = if (connected) ({ commands.add("Connections ${it.title}") }) else null)
                        }
                    }
                }
            }
        }
    }

    private fun RenderedScreen.card() = nodes().first {
        it.config.getOrNull(SemanticsProperties.TestTag)?.startsWith("browse-member-") == true
    }.boundsInRoot

    private fun RenderedScreen.hold(card: Rect) {
        touch(ACTION_DOWN, card.left + 60, card.top + 70)
        advanceFrames(ViewConfiguration.getLongPressTimeout() / 16 + 28)
    }

    @Test
    fun thePosterOwnsOnlyAHoldAndLetsAnEarlySwipeScroll() {
        grid(PhoneLibraryViewMode.Posters).use { screen ->
            val card = screen.card()
            val x = card.center.x
            val y = card.top + 130
            screen.touch(ACTION_DOWN, x, y)
            screen.advanceFrames(3)
            screen.touch(ACTION_UP, x, y)
            screen.settle()
            assertEquals(listOf("Details Arrival"), commands)
            screen.touch(ACTION_DOWN, x, y)
            repeat(5) { n ->
                screen.advanceFrames(2)
                screen.touch(ACTION_MOVE, x, y - (n + 1) * 52)
            }
            screen.settle()
            screen.touch(ACTION_UP, x, y - 260)
            screen.settle()
            assertTrue(screen.card().top < card.top)
            assertEquals(listOf("Details Arrival"), commands)
            assertFalse(selection.active)
        }
    }

    @Test
    fun slideToAnyRowThenSelectMoreFilmsWithATap() {
        grid(PhoneLibraryViewMode.Posters).use { screen ->
            val card = screen.card()
            screen.picture("design-phone-library")
            val menuHeight = PosterMenu(PosterShape.Portrait, PosterAction.entries).height(card.width, card.height, 144f)
            for (action in listOf(PosterAction.Details, PosterAction.Save, PosterAction.Connections, PosterAction.Select)) {
                val y = card.top + menuHeight * (action.ordinal + .5f) / 4
                screen.hold(card)
                screen.touch(ACTION_MOVE, card.right + 135, y)
                screen.settle()
                if (action == PosterAction.Select) screen.picture("design-phone-library-select")
                screen.touch(ACTION_UP, card.right + 135, y)
                screen.settle()
            }
            assertEquals(listOf("Details Arrival", "Save Arrival", "Connections Arrival"), commands)
            assertEquals(1, selection.keys.size)
            val next = screen.nodes().filter {
                it.config.getOrNull(SemanticsProperties.TestTag)?.startsWith("browse-member-") == true
            }[1]
            assertTrue(next.config[SemanticsActions.OnClick].action!!.invoke())
            screen.settle()
            assertEquals(2, selection.keys.size)
            assertEquals(3, commands.size)
        }
    }

    @Test
    fun onlyTheRowsBelowTheWideTitleCanBeChosen() {
        val menu = PosterMenu(PosterShape.Wide, PosterAction.entries)
        val heading = menu.heading(276f, 48f)
        assertEquals(84f, heading)
        assertNull(menu.at(83f, 276f, heading))
        assertEquals(PosterAction.Details, menu.at(84f, 276f, heading))
        assertEquals(PosterAction.Save, menu.at(132f, 276f, heading))
        assertEquals(PosterAction.Select, menu.at(180f, 276f, heading))
        assertEquals(PosterAction.Connections, menu.at(228f, 276f, heading))
        assertNull(menu.at(276f, 276f, heading))
        assertEquals(0f, menu.heading(220f, 48f))
    }

    @Test
    fun theWideRowStillHasPlayAndADistinctMenu() {
        grid(PhoneLibraryViewMode.Wide).use { screen ->
            val card = screen.card()
            screen.picture("design-phone-wide")
            // Travel along the action rows, then back to the title. Lifting
            // there must not choose Details or trigger a button underneath.
            screen.hold(card)
            screen.touch(ACTION_MOVE, card.center.x, card.bottom - 36)
            screen.touch(ACTION_MOVE, card.center.x, card.top + 30)
            screen.touch(ACTION_UP, card.center.x, card.top + 30)
            screen.settle()
            assertTrue(commands.isEmpty())
            screen.hold(card)
            screen.touch(ACTION_MOVE, card.right - 10, card.top + .875f * card.height)
            screen.settle()
            screen.picture("design-phone-wide-turn")
            screen.touch(ACTION_UP, card.right - 10, card.top + .875f * card.height)
            screen.settle()
            assertEquals(listOf("Connections Arrival"), commands)
            assertFalse(selection.active)
        }
    }

    @Test
    fun aKeyboardPicksTheVisibleRowAndReturnsToTheCard() {
        grid(PhoneLibraryViewMode.Posters, keyboard = true).use { screen ->
            // Traverse the header and grid. Don't assume a fixed number
            // of toolbar controls before the first poster.
            val visited = mutableListOf<String?>()
            while (visited.size < 24 && screen.focused()?.contains("Arrival") != true) {
                screen.press(KEYCODE_TAB)
                visited.add(screen.focused())
            }
            assertTrue("Tab order: $visited", screen.focused()?.contains("Arrival") == true)
            screen.press(KEYCODE_MENU)
            assertTrue(screen.visible("Details"))
            screen.press(KEYCODE_DPAD_UP, KEYCODE_DPAD_UP, KEYCODE_ENTER)
            assertEquals(listOf("Save Arrival"), commands)
            screen.press(KEYCODE_MENU, KEYCODE_ENTER)
            assertEquals("Connections Arrival", commands.last())
            screen.press(KEYCODE_MENU, KEYCODE_ESCAPE, KEYCODE_ENTER)
            assertEquals(listOf("Save Arrival", "Connections Arrival", "Details Arrival"), commands)
            assertFalse(selection.active)
        }
    }

    @Test
    @Config(qualifiers = "w392dp-h760dp-port-xxhdpi")
    fun threeColumnsKeepTheNamesAndEveryActionFits() {
        grid(PhoneLibraryViewMode.Posters, width = 1176).use { screen ->
            val card = screen.card()
            val edge = card.top + card.width * 1.5f
            assertTrue(card.width < 384)
            fun caption() = (card.left.toInt() + 6 until card.right.toInt() - 6 step 3).flatMap { x ->
                ((edge.toInt() + 6) until card.bottom.toInt() - 4 step 2).map { y -> screen.pixel(x, y) }
            }
            val original = caption()
            assertTrue(original.distinct().size > 2)
            screen.hold(card)
            screen.touch(ACTION_MOVE, card.right + 38, edge - 58)
            screen.settle()
            screen.picture("design-phone-three-columns")
            assertTrue("The reverse reached the title", caption() == original)
            screen.touch(ACTION_UP, card.right + 38, edge - 58)
            screen.settle()
            assertEquals(listOf("Connections Arrival"), commands)
        }
    }

    @Test
    fun theShortContinueCoverLeavesTheFilmNameAndPlayVisible() {
        val scope = verifiedTestScope("https://fixture.invalid", "00000000-0000-4000-8000-000000000001", listOf(library))
        val art = ConnectionPosters(library)
        val shelf = art.home.rows.first()
        val films = shelf.items.map { it.copy(playRoute = it.openRoute, playLabel = "Play") }
        val row = shelf.copy(kind = com.ferrex.android.core.home.HomeRowKind.ContinueWatching,
            title = "Continue Watching", items = films)
        val session = art.session(scope)
        val actions = HomePresentationActions(onDetails = { _, _ -> commands.add("Details") },
            onConnections = { _, _, _ -> commands.add("Connections") },
            onSave = { _, _, _, _ -> commands.add("Save") },
            onPlay = { _, _ -> commands.add("Play") })
        val home = art.home.copy(rows = listOf(row) + art.home.rows.drop(1))
        RenderedScreen(1080, 2280, television = false) {
            FerrexTheme {
                art.HomeBackground {
                    AuthenticatedPhoneShell(PhoneShellDestination.Home, {}, connection = art.health) { insets ->
                        HomeDestinationContent(rememberLazyListState(), insets, session, art.health, null,
                            LibraryFreshness.Fresh(art.libraryCards.size, 1), home, art.images, true, art.loader, scope,
                            {}, actions.onDetails, {}, {}, {}, {}, {}, actions)
                    }
                }
            }
        }.use { screen ->
            val card = screen.nodes().first { node ->
                node.config.getOrNull(SemanticsProperties.TestTag)?.startsWith("home-continue.") == true
            }.boundsInRoot
            val edge = card.top + card.width * 9 / 16
            fun caption() = (card.left.toInt() + 4 until card.right.toInt() - 4 step 3).flatMap { x ->
                ((edge.toInt() + 4) until card.bottom.toInt() - 4 step 2).map { y -> screen.pixel(x, y) }
            }
            val original = caption()
            assertTrue(original.distinct().size > 2)
            screen.hold(card)
            screen.touch(ACTION_MOVE, card.right + 80, edge - 70)
            screen.settle()
            screen.picture("design-phone-continue-turn")
            assertTrue("The menu hid a caption or Play", caption() == original)
            screen.touch(ACTION_UP, card.right + 80, edge - 70)
            screen.settle()
            assertEquals(listOf("Connections"), commands)
        }
    }

    @Test
    fun withoutConnectionsARegularHoldStillSelects() {
        grid(PhoneLibraryViewMode.Posters, connected = false).use { screen ->
            val card = screen.card()
            screen.hold(card)
            screen.touch(ACTION_UP, card.left + 60, card.top + 70)
            screen.settle()
            assertTrue(commands.isEmpty())
            assertEquals(1, selection.keys.size)
        }
    }
}
