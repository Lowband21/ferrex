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
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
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
import com.ferrex.connectivity.CatalogCardSort
import com.ferrex.connectivity.CatalogSort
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
import com.ferrex.android.ui.home.PhoneBrowsePanels
import com.ferrex.android.ui.home.PhoneBrowseHeaderPresentation
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.library.PhoneBrowseQueryPresentation
import com.ferrex.android.ui.theme.FerrexTheme
import com.ferrex.android.ui.theme.Look
import com.ferrex.android.ui.theme.SampleLook
import com.ferrex.android.ui.watch.BulkWatchActions
import com.ferrex.android.ui.watch.LocalBulkWatchActions
import com.ferrex.android.ui.watch.PhoneWatchSelection
import org.junit.After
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

    @After
    fun clearPicture() {
        Look.picture = null
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun grid(
        layout: PhoneLibraryViewMode,
        connected: Boolean = true,
        width: Int = 1080,
        keyboard: Boolean = false,
        grouped: BrowseSortField? = null,
        headerName: String? = null,
        withFacts: Boolean = false,
    ): RenderedScreen {
        val scope = verifiedTestScope("https://fixture.invalid", "00000000-0000-4000-8000-000000000001", listOf(library))
        val art = ConnectionPosters(library)
        val session = art.session(scope)
        // Exercise both the shared page picture and the plain canvas.
        Look.picture = if (headerName == "Films") SampleLook.Shipped.picture else null
        val cards = art.libraryCards.map { it.copy(route = it.route.copy(sourceSurface = BrowseSourceSurface.LibraryGrid)) }
            .let { rows ->
                when (grouped) {
                    BrowseSortField.Title -> rows.sortedBy { it.title.removePrefix("The ") }
                    BrowseSortField.ReleaseDate -> rows.sortedByDescending { it.subtitle }
                    else -> rows
                }
            }.mapIndexed { i, card ->
                if (withFacts && grouped == BrowseSortField.Runtime) card.copy(
                    cardSort = CatalogCardSort(CatalogSort.RUNTIME, 90L + 15L * (i / 2) + 13L * (i % 2))
                ) else card
            }
        val movies = LibraryInfo(library, "Films", LibraryKind.Movies)
        val server = "00000000-0000-4000-8000-000000000003"
        val binding = LibraryIndexBinding(RouteRestoreBinding(
            RouteRestoreIdentity(session.serverUrl, session.user.id, "grid", server),
            session.sessionKey, "local-order", 1, setOf(library)), 1, 1)
        val applied = LibraryBrowseQuery().withSelectedSort(grouped ?: BrowseSortField.Title)
        val capabilities = LibraryIndexCapabilities(true, true, listOf(applied.sort), listOf(BrowseFilterField.MediaType), 1000)
        val order = ResolvedLibraryQueryIndex(binding, movies, applied, capabilities,
            LibraryIndexStamp(session.user.id, server, 1, 1, 1, 1),
            cards.map { LibraryCatalogEntry(CollectionMediaId("movie", it.route.mediaId), library) },
            LibraryPartitionCount(cards.size, cards.size), 1,
            if (grouped == null) emptyList() else cards.mapIndexed { i, card ->
                val minutes = 90 + 15 * (i / 2)
                BrowseSortGroup(i, when (grouped) {
                    BrowseSortField.ReleaseDate -> card.subtitle
                    BrowseSortField.Runtime -> "$minutes–${minutes + 14} min"
                    else -> card.title.removePrefix("The ").take(1)
                })
            }.distinctBy { it.label })
        val query = PhoneBrowseQueryPresentation(LibraryBrowseControlsState(library = movies,
            selection = LibraryBrowseSelection(applied), capabilities = capabilities, order = order), order) {}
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
                        val mode = remember { mutableStateOf(layout) }
                        val header = headerName?.let {
                            PhoneBrowseHeaderPresentation(it, mode.value, 0, {}, {}, { next -> mode.value = next },
                                remember { PhoneBrowsePanels() }, countLabel = "${cards.size} movies")
                        }
                        AuthenticatedPhoneShell(PhoneShellDestination.Libraries, {}, connection = art.health, browseHeader = header) { padding ->
                            val gridState = key(mode.value) { rememberLazyGridState() }
                            LibraryDestinationContent(padding, art.health, HomeLibraryTab.Movies,
                                emptyList(), emptyList(), listOf(movies), emptyList(), library, null, {}, {},
                                movies, null, IndexedMovieCards(cards, 0, 0), emptyList(), query, art.images,
                                true, art.loader, scope, gridState, LibraryFreshness.Fresh(cards.size, 1), library,
                                shellPanels = header?.panels,
                                presentationFor = { card -> if (withFacts) BrowseMediaPresentation(
                                    year = card.subtitle, runtimeMinutes = card.cardSort?.value?.toInt() ?: 114,
                                    video = BrowseVideoFacts(ratingTenths = 84, contentRating = "PG-13",
                                        resolution = 1080, fileSize = 5_640_000_000, bitrate = 7_310_000,
                                        genres = listOf("Drama", "Mystery")),
                                ) else null },
                                onSelect = { commands.add("Details ${it.title}") }, onSyncSelected = {}, onClearSelected = {},
                                onChangeServer = {}, onResetConnection = {}, onOpenDiagnostics = {}, layout = mode.value, onLayout = { mode.value = it },
                                onPlay = { commands.add("Play ${it.title}") }, onSave = { commands.add("Save ${it.title}") },
                                onConnections = if (connected) ({ commands.add("Connections ${it.title}") }) else null)
                        }
                    }
                }
            }
        }
    }

    @Test
    fun contextualCaptionsFitTheExistingGridAndShowDifferentValuesWithinAGroup() {
        for (width in listOf(1080, 960)) for (mode in PhoneLibraryViewMode.entries) {
            val original = grid(mode, width = width, grouped = BrowseSortField.Runtime, headerName = "Films").use { it.card() }
            grid(mode, width = width, grouped = BrowseSortField.Runtime, headerName = "Films", withFacts = true).use { screen ->
                if (width == 1080) screen.picture("facts-phone-$mode")
                assertEquals("$mode at $width", original, screen.card())
                val lines = screen.nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }
                assertTrue(lines.toString(), lines.any { it.startsWith("1h 30m") })
                if (mode == PhoneLibraryViewMode.Wide) {
                    assertTrue(lines.toString(), lines.any { it.startsWith("1080p · 5.64 GB") })
                } else if (width == 1080) {
                    assertTrue(lines.toString(), lines.any { it.startsWith("1h 43m") })
                }
                // Text semantics retain even the ellipsized suffix. Check the actual glyph layout.
                val measured = screen.textLayouts().filter {
                    val text = it.layoutInput.text.text
                    text.startsWith("1h ") || text.startsWith("1080p")
                }
                assertTrue("No measured captions in $mode at $width", measured.isNotEmpty())
                for (line in measured) {
                    assertEquals(1, line.lineCount)
                    assertFalse(line.layoutInput.text.text, line.isLineEllipsized(0))
                }
            }
        }
        grid(PhoneLibraryViewMode.Wide, grouped = BrowseSortField.Title, headerName = "Films", withFacts = true).use { screen ->
            screen.picture("facts-phone-default")
        }
    }

    @Test
    fun cursorSwipesStayInTheHeaderInBothGridsAndLeaveTheControlsInPlace() {
        for (mode in PhoneLibraryViewMode.entries) {
            val field = if (mode == PhoneLibraryViewMode.Posters) BrowseSortField.Title else BrowseSortField.ReleaseDate
            grid(mode, grouped = field, headerName = "Films").use { screen ->
                fun tagged(tag: String) = screen.nodes().singleOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
                fun track() = requireNotNull(tagged("library-group-cursor"))
                val tabs = requireNotNull(tagged(FerrexQaTags.Phone.LibraryTabs)).boundsInRoot
                val bounds = track().boundsInRoot
                val start = track().config[SemanticsProperties.StateDescription]
                assertNull(tagged("library-scroll-group"))
                // In Wide, start just inside the artwork beside the grip's lane.
                val x = if (mode == PhoneLibraryViewMode.Wide) screen.width - 60f else bounds.left * .6f
                val y = bounds.bottom - 20
                screen.touch(ACTION_DOWN, x, y)
                for (step in 1..12) {
                    screen.advanceFrames(2)
                    screen.touch(ACTION_MOVE, x, y - step * bounds.height * .065f)
                }
                screen.advanceFrames(3)
                val hint = requireNotNull(tagged("library-scroll-group")).boundsInRoot
                assertTrue("Hint outside available toolbar space: $hint and $tabs", hint.right <= tabs.left && hint.top >= tabs.top && hint.bottom <= tabs.bottom)
                assertEquals(tabs, tagged(FerrexQaTags.Phone.LibraryTabs)?.boundsInRoot)
                assertNotEquals(start, track().config[SemanticsProperties.StateDescription])
                assertNull(tagged("library-group-0"))
                assertNull(tagged("library-group-2"))
                screen.picture("scroll-$mode")
                screen.touch(ACTION_UP, x, y - bounds.height * .78f)
                screen.advanceFrames(5)
                assertNotNull(tagged("library-scroll-group"))
                assertTrue(screen.nodes().none { it.config.getOrNull(SemanticsProperties.TestTag)?.matches(Regex("library-group-[0-9]+")) == true })
                screen.advanceFrames(130)
                assertNull(tagged("library-scroll-group"))
                assertEquals(tabs, tagged(FerrexQaTags.Phone.LibraryTabs)?.boundsInRoot)
                screen.picture("rest-$mode")
                // The same grip is still a deliberate jump affordance.
                val at = if (mode == PhoneLibraryViewMode.Posters) bounds.top + bounds.height * .4f else bounds.center.y
                screen.touch(ACTION_DOWN, bounds.center.x, at)
                screen.advanceFrames(15)
                assertNull(tagged("library-scroll-group"))
                assertNotNull(tagged("library-group-2"))
                screen.picture("picker-$mode")
                screen.touch(ACTION_UP, bounds.center.x, at)
                assertTrue(commands.isEmpty())
                assertFalse(selection.active)
            }
        }
    }

    @Test
    fun cursorReachesTheBottomBesideBackToTop() {
        for (mode in PhoneLibraryViewMode.entries) {
            val wide = mode == PhoneLibraryViewMode.Wide
            val sort = if (wide) BrowseSortField.ReleaseDate else BrowseSortField.Title
            grid(mode, grouped = sort, headerName = "Films").use { screen ->
                fun node(tag: String) = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
                fun track() = node("library-group-cursor")
                val edge = track().boundsInRoot
                val page = node(FerrexQaTags.Phone.LibraryGrid).boundsInRoot
                assertEquals(page.bottom, edge.bottom, 1f)
                val x = edge.center.x
                val y = page.bottom - 15f
                // A press in the final 5dp should still reach the last group.
                screen.touch(ACTION_DOWN, x, y)
                screen.advanceFrames(28)
                assertEquals(if (wide) "1979, 1 title" else "S, 2 titles", track().config[SemanticsProperties.StateDescription])
                val shortcut = node("phone-back-to-top").boundsInRoot
                assertTrue(shortcut.right < edge.left)
                val label = node(if (wide) "library-group-8" else "library-group-5").boundsInRoot
                assertTrue("Label $label overlaps shortcut $shortcut", label.bottom < shortcut.top)
                screen.picture("bottom-$mode")
                screen.touch(ACTION_UP, x, y)
                screen.advanceFrames(100)
                screen.picture("bottom-rest-$mode")
                screen.touch(ACTION_DOWN, shortcut.center.x, shortcut.center.y)
                screen.advanceFrames(2)
                screen.touch(ACTION_UP, shortcut.center.x, shortcut.center.y)
                screen.advanceFrames(120)
                assertEquals(if (wide) "2019, 1 title" else "A, 2 titles", track().config[SemanticsProperties.StateDescription])
                assertTrue(commands.isEmpty())
            }
        }
    }

    @Test
    @Config(sdk = [35])
    fun cursorCanBeGrabbedInsideTheGridAtTheTopMiddleAndBottom() {
        for (mode in PhoneLibraryViewMode.entries) {
            grid(mode, grouped = BrowseSortField.ReleaseDate, headerName = "Films").use { screen ->
                fun node(tag: String) = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
                fun year() = node("library-group-cursor").config[SemanticsProperties.StateDescription].take(4)
                val rail = node("library-group-cursor").boundsInRoot
                // This xxhdpi phone has three pixels per dp. Press well
                // inside the rightmost card, clear of the system back gesture.
                val x = screen.width - 45 * 3f
                fun touch(action: Int, y: Float, at: Float = x) {
                    screen.touch(action, at, y)
                    screen.advanceFrames(4)
                }
                fun release(y: Float, at: Float) {
                    touch(ACTION_UP, y, at)
                    screen.advanceFrames(100)
                    assertNull(screen.says("library-group-4"))
                }
                fun checkBackGesture(grabY: Float, freeY: Float) {
                    val reserved = screen.gestureExclusions()
                    assertTrue("Grip missing from $reserved", reserved.any { it.contains(x.toInt(), grabY.toInt()) })
                    assertFalse("Back blocked outside the grip by $reserved", reserved.any {
                        it.contains(screen.width - 4, freeY.toInt())
                    })
                }
                val top = rail.top + 52 * 3
                checkBackGesture(top, rail.center.y)
                touch(ACTION_DOWN, top)
                assertNotNull(screen.says("library-group-0"))
                assertEquals("2019", year())
                // Move left across the grid. Repositioning the grip after
                // every frame must not disturb the held finger's offset.
                val middle = rail.center.y + 38 * 3
                for (step in 1..5) touch(ACTION_MOVE, top + (middle - top) * step / 5, x - step * 130)
                assertEquals("2014", year())
                release(middle, x - 650)

                checkBackGesture(rail.center.y, top)
                touch(ACTION_DOWN, rail.center.y + 26 * 3)
                assertNotNull(screen.says("library-group-4"))
                assertEquals("2014", year())
                touch(ACTION_MOVE, rail.bottom - 1)
                assertEquals("1979", year())
                release(rail.bottom - 1, x)
                val button = node("phone-back-to-top").boundsInRoot
                assertTrue("Need room to grab the last stop beside $button", button.right < x)
                checkBackGesture(button.center.y, rail.center.y)
                touch(ACTION_DOWN, button.center.y)
                assertNotNull(screen.says("library-group-8"))
                assertEquals("1979", year())
                touch(ACTION_MOVE, rail.top + 1)
                assertEquals("2019", year())
                touch(ACTION_UP, rail.top + 1)
                assertTrue(commands.isEmpty())
                assertFalse(selection.active)
            }
        }
    }

    @Test
    fun cursorSkipsATooLongGroupInANarrowHeader() {
        grid(PhoneLibraryViewMode.Wide, width = 960, grouped = BrowseSortField.Runtime,
            headerName = "Feature films and short subjects").use { screen ->
            fun node(tag: String) = screen.nodes().singleOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == tag }
            val control = FerrexQaTags.Phone.libraryControl("sort")
            val bounds = requireNotNull(node(control)).boundsInRoot
            val track = requireNotNull(node("library-group-cursor")).boundsInRoot
            val y = track.bottom - 16f
            screen.touch(ACTION_DOWN, 380f, y)
            for (i in 1..12) {
                screen.advanceFrames(2)
                screen.touch(ACTION_MOVE, 380f, y - i * 118f)
            }
            screen.advanceFrames(4)
            assertTrue(requireNotNull(node("library-group-cursor")).config[SemanticsProperties.StateDescription].contains("min"))
            assertNull(node("library-scroll-group"))
            assertNull(node("library-group-1"))
            assertEquals(bounds, node(control)?.boundsInRoot)
            screen.picture("scroll-narrow")
            screen.touch(ACTION_UP, 380f, y - 1416f)
            assertTrue(commands.isEmpty())
        }
    }

    @Test
    fun cursorDragNeighborAndAccessibleJumpLeaveBothCardLayoutsActionable() {
        for (layout in PhoneLibraryViewMode.entries) grid(layout, grouped = BrowseSortField.Title).use { screen ->
            fun track() = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == "library-group-cursor" }
            val bounds = track().boundsInRoot
            val x = bounds.center.x
            screen.touch(ACTION_DOWN, x, bounds.top + 30f)
            screen.advanceFrames(2)
            val at = bounds.top + bounds.height * .4f
            screen.touch(ACTION_MOVE, x, at)
            screen.advanceFrames(3)
            screen.touch(ACTION_UP, x, at)
            screen.advanceFrames(14)
            assertEquals("F, 2 titles", track().config[SemanticsProperties.StateDescription])
            screen.picture("cursor-phone-$layout")
            screen.tap("library-group-3")
            assertEquals("G, 1 title", track().config[SemanticsProperties.StateDescription])
            assertTrue(track().config[SemanticsActions.SetProgress].action!!.invoke(5f))
            screen.settle()
            assertEquals("S, 2 titles", track().config[SemanticsProperties.StateDescription])
            assertTrue(commands.isEmpty())
            assertFalse(selection.active)
            screen.advanceFrames(100)
            assertNull(screen.says("library-group-5"))
            val card = screen.card()
            val y = maxOf(0f, card.top) + 40f
            screen.touch(ACTION_DOWN, card.center.x, y)
            screen.advanceFrames(2)
            screen.touch(ACTION_UP, card.center.x, y)
            screen.settle()
            assertTrue(commands.single().startsWith("Details "))
            commands.clear()
        }
    }

    @Test
    fun cursorKeepsTheSecondPosterOfAMixedRowWhenOpeningWide() {
        grid(PhoneLibraryViewMode.Posters, grouped = BrowseSortField.Title).use { screen ->
            fun track() = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == "library-group-cursor" }
            val bounds = track().boundsInRoot
            val at = bounds.top + bounds.height * .4f
            screen.touch(ACTION_DOWN, bounds.center.x, at)
            screen.touch(ACTION_UP, bounds.center.x, at)
            screen.advanceFrames(100)
            assertNull(screen.says("library-group-2"))
            assertEquals("F, 2 titles", track().config[SemanticsProperties.StateDescription])
            val wide = screen.nodes().first { node ->
                node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == "Wide" }
            }.boundsInRoot.center
            screen.touch(ACTION_DOWN, wide.x, wide.y)
            screen.advanceFrames(2)
            screen.touch(ACTION_UP, wide.x, wide.y)
            screen.settle()
            screen.picture("cursor-phone-reflow")
            assertNull(screen.says("library-group-2"))
            assertNull(screen.says("library-scroll-group"))
            // Read the actual hit target. A title can be in the merged
            // semantics of a precomposed card outside the visible window.
            val first = screen.card()
            assertTrue("Expected a full-width card, got $first", first.width > 800f)
            assertEquals("F, 2 titles", track().config[SemanticsProperties.StateDescription])
            assertTrue(commands.isEmpty())
            screen.touch(ACTION_DOWN, first.left + 100, first.top + 80)
            screen.advanceFrames(2)
            screen.touch(ACTION_UP, first.left + 100, first.top + 80)
            screen.settle()
            assertEquals(listOf("Details The Fall"), commands)
        }
    }

    @Test
    fun cursorReleasesTheWideCardAfterShowingItsNeighbors() {
        grid(PhoneLibraryViewMode.Wide, grouped = BrowseSortField.Title).use { screen ->
            fun track() = screen.nodes().single {
                it.config.getOrNull(SemanticsProperties.TestTag) == "library-group-cursor"
            }
            val edge = track().boundsInRoot
            val y = edge.top + edge.height * .4f
            var neighbor = edge.center
            screen.picture("sweep-0")
            screen.touch(ACTION_DOWN, edge.center.x, y)
            screen.advanceFrames(2)
            screen.touch(ACTION_UP, edge.center.x, y)
            // Sample the entry and the stroke, then the quiet interval in
            // which the neighbors can still be selected and the retraction.
            var previous = 2
            for (frame in (4..48 step 4) + (76..92 step 4)) {
                screen.advanceFrames(frame - previous)
                previous = frame
                screen.picture("sweep-$frame")
                if (frame == 48 || frame == 76) {
                    assertEquals("F, 2 titles", track().config[SemanticsProperties.StateDescription])
                    assertNotNull(screen.says("library-group-2"))
                    val label = screen.nodes().single {
                        it.config.getOrNull(SemanticsProperties.TestTag) == "library-group-3"
                    }
                    assertNotNull(label.config.getOrNull(SemanticsActions.OnClick))
                    neighbor = label.boundsInRoot.center
                }
            }
            assertNull(screen.says("library-group-3"))
            assertTrue(commands.isEmpty())
            // The G button was over the second backdrop. The same physical
            // point must now open that card, without jumping to G.
            screen.touch(ACTION_DOWN, neighbor.x, neighbor.y)
            screen.advanceFrames(2)
            screen.touch(ACTION_UP, neighbor.x, neighbor.y)
            screen.settle()
            assertEquals(listOf("Details Fantastic Mr. Fox"), commands)
        }
    }

    @Test
    fun cursorCancelledYearScrubYieldsToAnOrdinarySwipeInDescendingOrder() {
        grid(PhoneLibraryViewMode.Wide, grouped = BrowseSortField.ReleaseDate).use { screen ->
            fun track() = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == "library-group-cursor" }
            val bounds = track().boundsInRoot
            screen.touch(ACTION_DOWN, bounds.center.x, bounds.center.y)
            screen.advanceFrames(14)
            screen.touch(ACTION_CANCEL, bounds.center.x, bounds.center.y)
            screen.advanceFrames(4)
            assertEquals("2014, 1 title", track().config[SemanticsProperties.StateDescription])
            screen.picture("cursor-phone-year")
            // Swipe on the card side. Releasing the system gesture must leave
            // the grid in charge of the current year, never a frozen choice.
            val x = bounds.left * .25f
            val y = bounds.bottom - 20
            screen.touch(ACTION_DOWN, x, y)
            for (step in 1..12) {
                screen.advanceFrames(2)
                screen.touch(ACTION_MOVE, x, y - step * bounds.height * .075f)
            }
            screen.advanceFrames(4)
            assertNull(screen.says("library-group-2"))
            assertNotNull(screen.says("library-scroll-group"))
            screen.picture("scroll-collection")
            screen.touch(ACTION_UP, x, y - bounds.height * .9f)
            screen.settle()
            val year = track().config[SemanticsProperties.StateDescription].take(4).toInt()
            assertTrue("Still at $year after swiping down the list", year < 2014)
            assertTrue(commands.isEmpty())
            assertFalse(selection.active)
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
