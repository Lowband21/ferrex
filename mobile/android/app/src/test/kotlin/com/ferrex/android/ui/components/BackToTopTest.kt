package com.ferrex.android.ui.components

import androidx.compose.ui.unit.IntSize
import org.junit.Assert.assertEquals
import org.junit.Test

class BackToTopTest {
    @Test fun thresholdsFollowTheViewportAndLeaveAHalfPageBetweenThem() {
        assertEquals(PageDepth.NearTop, pageDepth(900f, 0))
        assertEquals(PageDepth.NearTop, pageDepth(-12f, 500))
        assertEquals(PageDepth.NearTop, pageDepth(250f, 500))
        assertEquals(PageDepth.Between, pageDepth(251f, 500))
        assertEquals(PageDepth.Between, pageDepth(499f, 500))
        assertEquals(PageDepth.Deep, pageDepth(500f, 500))
        assertEquals(PageDepth.NearTop, pageDepth(500f, 1000))
    }

    @Test fun lazyDistanceIncludesPartialRowsAndCountsGridLinesOnlyOnce() {
        // Even a single tall section can scroll by a screen.
        assertEquals(PageDepth.Deep, lazyPageDepth(0, -700, 1400, 0, -700, 640))
        assertEquals(PageDepth.NearTop, lazyPageDepth(1, 0, 200, 3, 440, 640))
        assertEquals(PageDepth.Between, lazyPageDepth(2, -80, 200, 5, 580, 640))
        assertEquals(PageDepth.Deep, lazyPageDepth(3, 0, 200, 5, 440, 640))
        assertEquals(PageDepth.Deep, lazyPageDepth(80, 0, 200, 80, 0, 640))
    }

    @Test fun shortRowsFollowingATallHeroRetainTheMeasuredDistanceUntilResize() {
        val page = PageStart()
        val size = IntSize(360, 640)
        assertEquals(PageDepth.Deep, page.depth(0, -720, 1000, 4, 580, size) { null })
        assertEquals(PageDepth.Deep, page.depth(1, 0, 100, 7, 600, size) { row -> (row - 1) * 100 })
        assertEquals(PageDepth.Deep, page.depth(5, 0, 90, 12, 630, size) { null })
        assertEquals(PageDepth.NearTop, page.depth(1, 0, 100, 7, 600, IntSize(500, 680)) { null })
    }
}
