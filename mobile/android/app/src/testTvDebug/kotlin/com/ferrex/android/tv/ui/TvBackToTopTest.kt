package com.ferrex.android.tv.ui

import android.app.Application
import android.view.KeyEvent
import android.view.MotionEvent
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.browse.*
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.tv.ui.foundation.RememberTvFocusEntry
import com.ferrex.android.tv.ui.foundation.TvFocusRestorer
import com.ferrex.android.tv.ui.foundation.TvFocusableSurface
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.theme.FerrexTheme
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.*

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w960dp-h540dp-land-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class TvBackToTopTest {
    @Test fun returningFromALowerHomeShelfLeavesTheRemoteOnTheFirstShelf() {
        val shelves = (1..10).map { "Shelf $it" }
        var focused by mutableStateOf<String?>(null)
        val scroll = ScrollState(0)
        val last = FocusRequester()
        RenderedScreen {
            FerrexTheme {
                TvNavigationShell("home", "Home", true, false, remember { FocusRequester() },
                    onDestination = { fail("Unexpected navigation") }, onDiagnostics = {}) {
                    TvHomeViewport(listOf("notice") + shelves, focused, shelves.first(), scroll, true) { layout ->
                        TvHomeViewportSection("notice", layout, pitchAligned = false) {
                            Spacer(Modifier.height(24.dp))
                        }
                        shelves.forEach { shelf ->
                            TvHomeViewportSection(shelf, layout) {
                                TvFocusableSurface({}, shelf, Modifier.height(120.dp), compact = true,
                                    focusRequester = last.takeIf { shelf == shelves.last() },
                                    onFocused = { focused = shelf }) {}
                            }
                        }
                    }
                }
            }
        }.use { screen ->
            assertNull(screen.says("tv-sidebar:back-to-top"))
            last.requestFocus()
            screen.settle()
            assertTrue(scroll.value >= scroll.viewportSize)
            assertEquals("Back to top", screen.says("tv-sidebar:back-to-top"))
            screen.tap("tv-sidebar:back-to-top")
            assertEquals("Home focus is ${screen.focused()}", 0, scroll.value)
            assertEquals(shelves.first(), screen.focused())
            screen.press(KeyEvent.KEYCODE_DPAD_DOWN)
            assertEquals(shelves[1], screen.focused())
        }
    }

    @Test fun pointerReturnsARestoredGridWithoutMovingDestinationsOrOpeningATitle() {
        val cards = (1..200).map { n ->
            LibraryMediaCard("movie$n", "Movie $n", "2026", "Movies",
                MediaRouteArgs(BrowseMediaType.Movie, "movie$n", "movies", BrowseSourceSurface.LibraryGrid),
                null, null, null)
        }
        val grid = LazyGridState(140)
        val focus = TvFocusRestorer("browse")
        val scope = ServerCacheScope.from("https://example.test", "test")
        var modal by mutableStateOf(false)
        var selected: LibraryMediaCard? = null
        RenderedScreen {
            FerrexTheme {
                TvNavigationShell("browse", "Browse", true, modal, remember { FocusRequester() },
                    onDestination = { fail("Unexpected navigation") }, onDiagnostics = {}, channelsEnabled = true) {
                    RememberTvFocusEntry(focus)
                    TvBrowseMediaGrid(cards, BrowseViewMode.Posters, emptyMap(), null, scope, focus, grid,
                        false, { selected = it }, { null }, null, { false }, { "Play" })
                }
            }
        }.use { screen ->
            fun bounds(key: String) = screen.nodes().single {
                it.config.getOrNull(SemanticsProperties.TestTag) == "tv-sidebar:$key"
            }.boundsInRoot
            val search = bounds("search")
            assertNull(screen.says("phone-back-to-top"))
            assertTrue("grid opened at ${grid.firstVisibleItemIndex}", grid.firstVisibleItemIndex > 100)
            assertEquals("Back to top", screen.says("tv-sidebar:back-to-top"))
            modal = true
            screen.settle()
            assertNull(screen.says("tv-sidebar:back-to-top"))
            modal = false
            screen.settle()
            val button = bounds("back-to-top")
            assertTrue(button.bottom <= search.top)
            assertEquals(search.left, button.left, 1f)
            screen.touch(MotionEvent.ACTION_DOWN, button.center.x, button.center.y)
            screen.touch(MotionEvent.ACTION_UP, button.center.x, button.center.y)
            screen.settle()
            assertFalse(grid.canScrollBackward)
            assertNull(screen.says("tv-sidebar:back-to-top"))
            assertEquals(search, bounds("search"))
            assertNull(selected)
            screen.press(KeyEvent.KEYCODE_DPAD_CENTER)
            assertEquals(cards.first(), selected)
        }
    }
}
