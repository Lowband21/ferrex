package com.ferrex.android.tv.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Browse poster rows on real TV canvases, in px. Every 720p, 1080p and 4K TV is 960x540dp; the Browse
 * grid is 540dp less the 34dp bar, the 8dp gap under it and the 12dp bottom margin (486dp), with the
 * 42dp sidebar and 12dp side insets leaving 894dp for columns. The caption is one 16sp title line and
 * one 15sp details line plus 9dp.
 */
class TvPosterGridRowWindowTest {
    private fun caption(density: Float, font: Float) = ((9 + 31 * font) * density).toInt()
    private fun column(density: Float, columns: Int, width: Float = 894f) =
        ((width - 12 * (columns - 1)) / columns * density).toInt()

    private fun assertWindow(case: String, rows: Int, capacity: Int, gap: Int, column: Int, caption: Int) {
        val window = tvPosterGridRowWindow(capacity, gap, column, caption)
        assertEquals(case, rows, window.rows)
        assertEquals(case, window.height, window.rows * window.rowHeight + (window.rows - 1) * gap)
        assertTrue(case, window.height in capacity - window.rows + 1..capacity)
        val art = (window.rowHeight - caption) * 2f / 3f
        assertTrue("$case art $art column $column", art >= TvPosterGridArtShare * column)
    }

    @Test
    fun aTvCanvasFitsThreePosterRowsAtEveryDensity() {
        // 720p (tvdpi), 1080p (xhdpi, the SHIELD) and 4K (xxxhdpi): the same 960x540dp canvas.
        for (density in listOf(4f / 3f, 2f, 4f)) {
            val px = { dp: Float -> (dp * density).toInt() }
            assertWindow("density $density", 3, px(486f), px(12f), column(density, 10), caption(density, 1f))
        }
    }

    @Test
    fun largerTextKeepsThreeRowsUntilTheArtWouldLoseItsColumn() {
        // Larger text widens the details line, so fewer, wider columns are measured (TvCompactPresentation).
        val d = 2f
        assertWindow("font 1.15, 10 columns", 3, 972, 24, column(d, 10), caption(d, 1.15f))
        assertWindow("font 1.15, 9 columns", 3, 972, 24, column(d, 9), caption(d, 1.15f))
        // At 1.3 three rows would leave art at 69-78% of its column; two rows of full-width art instead.
        assertWindow("font 1.3, 8 columns", 2, 972, 24, column(d, 8), caption(d, 1.3f))
    }

    @Test
    fun aWiderCanvasStillCapsTheArtAtItsColumn() {
        // 1920x1080 at 213 dpi is 1440x810dp: ten 126.6dp columns, three rows of full-width art.
        val d = 4f / 3f
        val window = tvPosterGridRowWindow(1008, 16, column(d, 10, 1374f), caption(d, 1f))
        assertEquals(3, window.rows)
        assertTrue((window.rowHeight - caption(d, 1f)) * 2f / 3f >= column(d, 10, 1374f))
    }

    @Test
    fun aGridTooShortForTwoRowsOfArtShowsOne() {
        assertEquals(1, tvPosterGridRowWindow(capacity = 300, gap = 12, columnWidth = 145, caption = 71).rows)
    }
}
