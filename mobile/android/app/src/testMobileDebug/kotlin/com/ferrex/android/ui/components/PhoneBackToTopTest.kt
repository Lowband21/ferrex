package com.ferrex.android.ui.components

import android.app.Application
import android.view.MotionEvent
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.RenderedScreen
import com.ferrex.android.ui.theme.FerrexTheme
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.*

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28], application = Application::class, qualifiers = "w360dp-h640dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@LooperMode(LooperMode.Mode.PAUSED)
class PhoneBackToTopTest {
    private val tag = "phone-back-to-top"

    @Test fun aDeepHorizontalRailOnAShortPageDoesNotShowTheArrow() {
        val rail = LazyListState(40)
        val page = LazyListState()
        RenderedScreen(720, 1280, television = false) {
            FerrexTheme {
                PhonePageColumn(Modifier.fillMaxSize(), page) {
                    item {
                        // Nearly fills the viewport. Extra bottom padding here
                        // would make the page itself start scrolling.
                        LazyRow(Modifier.fillMaxWidth().height(620.dp), rail) {
                            items(80) { Box(Modifier.size(120.dp)) }
                        }
                    }
                }
            }
        }.use { screen ->
            assertTrue(rail.canScrollBackward)
            assertFalse(page.canScrollForward || page.canScrollBackward)
            assertNull(screen.says(tag))
        }
    }

    @Test fun crossingBrieflyDoesNotShowAndReturningThroughTheGapDoesNotBlink() {
        var depth by mutableStateOf(PageDepth.NearTop)
        var owner by mutableIntStateOf(0)
        RenderedScreen(720, 1280, television = false) {
            FerrexTheme { Box(Modifier.fillMaxSize()) { PhoneBackToTop(owner, { snapshotFlow { depth } }) {} } }
        }.use { screen ->
            assertNull(screen.says(tag))
            depth = PageDepth.Deep
            screen.advanceFrames(4)
            assertNull(screen.says(tag))
            depth = PageDepth.Between
            screen.settle()
            assertNull(screen.says(tag))
            depth = PageDepth.Deep
            screen.settle()
            assertEquals("Back to top", screen.says(tag))
            depth = PageDepth.Between
            screen.settle()
            assertEquals("Back to top", screen.says(tag))
            owner++
            screen.settle()
            assertNull(screen.says(tag))
        }
    }

    @Test fun realTapAboveBottomBarReturnsDeepListAndRestoresTouchToThePage() {
        val list = LazyListState(55)
        var taps = 0
        RenderedScreen(720, 1280, television = false) {
            FerrexTheme {
                PhonePageColumn(Modifier.fillMaxSize().padding(bottom = 60.dp), list) {
                    items(90) { Text("Row $it", Modifier.fillMaxWidth().height(50.dp).clickable { taps++ }) }
                }
            }
        }.use { screen ->
            val button = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }.boundsInRoot
            assertEquals(96f, button.width, 1f)
            assertEquals(96f, button.height, 1f)
            assertEquals(720f - 32, button.right, 1f)
            assertEquals(1280f - 120 - 32, button.bottom, 1f)
            fun tap() {
                screen.touch(MotionEvent.ACTION_DOWN, button.center.x, button.center.y)
                screen.touch(MotionEvent.ACTION_UP, button.center.x, button.center.y)
                screen.settle()
            }
            tap()
            screen.settle()
            assertFalse(list.canScrollBackward)
            assertNull(screen.says(tag))
            assertEquals(0, taps)
            tap()
            assertEquals(1, taps)
        }
    }

    @Test fun gridUsesItsOwnStateAndLeavesTheLastCardClearOfTheButton() {
        val grid = LazyGridState(150)
        RenderedScreen(720, 1280, television = false) {
            FerrexTheme {
                PhonePageGrid(GridCells.Fixed(3), Modifier.fillMaxSize(), grid) {
                    items(153) { Text("Title $it", Modifier.height(90.dp)) }
                }
            }
        }.use { screen ->
            val button = screen.nodes().single { it.config.getOrNull(SemanticsProperties.TestTag) == tag }.boundsInRoot
            val last = grid.layoutInfo.visibleItemsInfo.last()
            assertTrue(last.offset.y + last.size.height <= button.top)
            screen.tap(tag)
            screen.settle()
            assertFalse(grid.canScrollBackward)
            assertNull(screen.says(tag))
        }
    }
}
