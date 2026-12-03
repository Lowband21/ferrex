package com.ferrex.android.tv.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class TvHomeRowsTest {
    @get:Rule val folder = TemporaryFolder()

    private fun store(name: String = "tv-home-rows-v1") = File(folder.root, "nobackup/$name").let { it to TvHomeRowsStore(it) }

    @Test
    fun aTvWithoutAChoiceShowsTheDefaultRows() {
        val (_, rows) = store()
        assertEquals(TvRowDensity.DefaultRows, rows.read())
    }

    @Test
    fun aKeptChoiceIsReadOnTheNextVisitWithNoTemporaryFileLeft() {
        val (file, rows) = store()
        rows.write(4)
        assertEquals(4, TvHomeRowsStore(file).read())
        rows.write(2)
        assertEquals(2, TvHomeRowsStore(file).read())
        assertEquals(listOf(file.name), file.parentFile!!.list()!!.toList())
    }

    @Test
    fun unreadableOrOutOfRangeChoicesFallBackInsideTheOfferedRows() {
        val (file, rows) = store()
        file.parentFile!!.mkdirs()
        file.writeText("five")
        assertEquals(TvRowDensity.DefaultRows, rows.read())
        file.writeText("5\n")
        assertEquals(TvHomeRowChoices.last, rows.read())
        file.writeText("1")
        assertEquals(TvHomeRowChoices.first, rows.read())
    }

    @Test(expected = IllegalArgumentException::class)
    fun onlyOfferedRowsAreWritten() {
        store().second.write(5)
    }

    @Test
    fun leftAndRightStepWithinTheOfferedRows() {
        var adjust = TvHomeRowsAdjust(saved = 3)
        fun press(input: TvHomeRowsInput) {
            adjust = (adjust.on(input) as TvHomeRowsStep.Adjusting).adjust
        }
        press(TvHomeRowsInput.More)
        assertEquals(4, adjust.shown)
        assertFalse(adjust.canShowMore)
        press(TvHomeRowsInput.More)
        assertEquals(4, adjust.shown)
        repeat(3) { press(TvHomeRowsInput.Fewer) }
        assertEquals(2, adjust.shown)
        assertFalse(adjust.canShowFewer)
        assertTrue(adjust.canShowMore)
        assertEquals(3, adjust.saved)
    }

    @Test
    fun okKeepsTheShownRowsAndBackRestoresTheStoredOnes() {
        val moved = TvHomeRowsAdjust(saved = 3, shown = 2)
        assertEquals(TvHomeRowsStep.Close(2, changed = true), moved.on(TvHomeRowsInput.Keep))
        assertEquals(TvHomeRowsStep.Close(3, changed = false), moved.on(TvHomeRowsInput.Cancel))
        assertEquals(TvHomeRowsStep.Close(3, changed = false), TvHomeRowsAdjust(saved = 3).on(TvHomeRowsInput.Keep))
    }
}
