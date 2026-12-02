package com.ferrex.android.tv.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class TvRowMetricsTest {
    // 720p (tvdpi), a 1.5x panel, and 1080p (xhdpi); each is a 540dp-tall Home viewport.
    private val viewports = listOf(4f / 3f to 720, 1.5f to 810, 2f to 1080)
    private val fontScales = listOf(1f, 1.15f, 1.3f)

    @Test
    fun everyRowChoiceTilesTheViewportInWholePixels() {
        for ((density, capacity) in viewports) for (font in fontScales) for (rows in TvRowDensity.Supported) {
            val m = tvRowMetrics(capacity, density, font, rows)
            val case = "rows=$rows density=$density font=$font"
            assertEquals(case, rows, m.rows)
            assertEquals(case, capacity, m.top + rows * m.shelf + (rows - 1) * m.gap + m.bottom)
            assertTrue(case, m.slack in 0 until rows)
            assertEquals(case, m.shelf, m.header + m.headingGap + m.caption + m.posterHeight)
            assertEquals(case, m.resumeSlot, m.header + m.headingGap + m.resumeReading + m.resumeHeight)
            assertTrue(case, m.posterHeight >= (48 * density).toInt())
            assertTrue(case, m.resumeHeight > 0)
        }
    }

    @Test
    fun homeWindowsHoldExactlyTheChosenShelves() {
        for ((density, capacity) in viewports) for (rows in TvRowDensity.Supported) {
            val m = tvRowMetrics(capacity, density, 1f, rows)
            val keys = listOf("resume") + (1..rows + 4).map { "shelf$it" }
            val sizes = keys.associateWith { if (it == "resume") m.resumeSlot else m.shelf }
            val edges = m.homeEdges(keys, sizes)!!
            val case = "rows=$rows density=$density"
            // The insets frame the scrolling window, so a scrolled window keeps the first window's margins.
            assertEquals(case, capacity, m.top + m.window - m.gap + m.bottom)
            // From the top: Continue Watching plus the shelves that share its screen.
            assertEquals(case, 1 + rows - m.resumePitches, edges.indexOf(tvShelfWindowEnd(edges, 0, m.window)!!))
            // Every later section edge starts a window of exactly the chosen number of shelves, on a whole pitch.
            for (start in 1 until keys.size - rows) {
                assertEquals("$case start=$start", start + rows, edges.indexOf(tvShelfWindowEnd(edges, edges[start], m.window)!!))
                assertEquals("$case start=$start", 0, edges[start] % m.pitch)
            }
            assertEquals(case, m.resumePitches, m.sectionPitches(m.resumeSlot))
            assertEquals(case, 1, m.sectionPitches(m.shelf))
            assertEquals(case, 2, m.sectionPitches(m.shelf + 1))
        }
    }

    @Test
    fun aShortViewportShowsFewerWholeRows() {
        val m = tvRowMetrics(capacity = 360, pixelsPerDp = 2f, fontScale = 1.3f, requestedRows = 5)
        assertTrue(m.rows < 5)
        assertEquals(360, m.top + m.rows * m.shelf + (m.rows - 1) * m.gap + m.bottom)
        assertTrue(m.posterHeight >= 96)
    }

    @Test
    fun moreRowsMeanSmallerPosters() {
        for ((density, capacity) in viewports) {
            val heights = TvRowDensity.Supported.map { tvRowMetrics(capacity, density, 1f, it).posterHeight }
            assertEquals(heights.sortedDescending().distinct(), heights)
        }
    }

    @Test
    fun denseRowsStopShrinkingTextAtItsFloor() {
        val dense = tvRowMetrics(1080, 2f, 1f, 5)
        assertEquals(12f, dense.textSp(TvCompactTextRole.Section), 0f)
        assertEquals(10f, dense.textSp(TvCompactTextRole.CardTitle), 0f)
        assertEquals(9f, dense.textSp(TvCompactTextRole.Metadata), 0f)
    }
}
