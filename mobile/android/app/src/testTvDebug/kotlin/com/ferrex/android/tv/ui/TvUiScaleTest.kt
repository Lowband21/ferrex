package com.ferrex.android.tv.ui

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class TvUiScaleTest {
    @Test
    fun theCalibratedRowsKeepTheAuthoredSizeAndTheOthersFollowHomesTextScale() {
        assertEquals(1f, tvUiScale(TvUiScaleReferenceRows), 0f)
        assertEquals(1.15f / 0.86f, tvUiScale(2), 1e-4f)
        assertEquals(0.76f / 0.86f, tvUiScale(4), 1e-4f)
        // Fewer rows draw the app larger, more rows smaller, across every choice the setting offers.
        val scales = TvHomeRowChoices.map(::tvUiScale)
        assertEquals(scales.sortedDescending(), scales)
    }

    @Test
    fun textKeepsItsFloorWhenTheAppDrawsSmaller() {
        for (rows in TvHomeRowChoices) for (role in TvCompactTextRole.entries) {
            val scale = tvUiScale(rows)
            val drawn = role.flooredSp(scale) * scale
            assertTrue("$role at $rows rows draws $drawn sp", drawn >= minOf(role.size.toFloat(), role.floorSp) - 1e-4f)
            assertTrue("$role at $rows rows", role.flooredSp(scale) >= role.size)
        }
        // At the calibrated rows nothing changes.
        for (role in TvCompactTextRole.entries) assertEquals(role.size.toFloat(), role.flooredSp(1f), 0f)
    }

    @Test
    fun columnCapsKeepTheirPhysicalWidth() {
        assertEquals(10, tvScaledColumnCap(10, tvUiScale(3)))
        assertEquals(7, tvScaledColumnCap(10, tvUiScale(2)))
        assertEquals(11, tvScaledColumnCap(10, tvUiScale(4)))
        assertEquals(4, tvScaledColumnCap(4, tvUiScale(3)))
        assertEquals(3, tvScaledColumnCap(4, tvUiScale(2)))
    }

    @Test
    fun browsePostersShrinkAsTheRowsChoiceGrows() {
        // 1920x1080 at xhdpi under the app scale: the canvas, the 42dp sidebar, the 34dp bar, 8dp under it,
        // the 12dp bottom margin and side insets, 12dp gaps, columns at least 76dp (TvCompactPresentation).
        val widths = TvHomeRowChoices.map { rows ->
            val scale = tvUiScale(rows)
            val d = 2f * scale
            val available = 1920f / d - 42f - 24f
            val columns = minOf(tvScaledColumnCap(TvCompactGeometry.posterColumns, scale), ((available + 12f) / 88f).toInt())
            val column = ((available - 12f * (columns - 1)) / columns * d).toInt()
            val caption = ((9f + TvCompactTextRole.CardTitle.flooredLineSp(scale) + TvCompactTextRole.Metadata.flooredLineSp(scale)) * d).toInt()
            val window = tvPosterGridRowWindow(((1080f / d - 54f) * d).toInt(), (12f * d).toInt(), column, caption)
            minOf(column.toFloat(), (window.rowHeight - caption) * 2f / 3f)
        }
        assertEquals("poster widths px by rows ${TvHomeRowChoices.toList()}: $widths", widths.sortedDescending(), widths)
    }

    @Test
    fun everyTvDialogAndPopupCarriesTheAppScale() {
        val sources = listOf(File("src/tv/kotlin"), File("app/src/tv/kotlin"), File("mobile/android/app/src/tv/kotlin"))
            .firstOrNull { it.isDirectory } ?: error("TV sources not found from ${File(".").absolutePath}")
        val bare = Regex("""(?<![A-Za-z.])(Dialog|Popup)\(""")
        val offenders = sources.walkTopDown().filter { it.extension == "kt" && it.name != "TvUiScale.kt" }
            .flatMap { file -> file.readLines().mapIndexedNotNull { index, line ->
                "${file.name}:${index + 1}: ${line.trim()}".takeIf { bare.containsMatchIn(line.substringBefore("//")) }
            } }.toList()
        assertTrue("Use TvScaledDialog / TvScaledPopup:\n" + offenders.joinToString("\n"), offenders.isEmpty())
    }
}
