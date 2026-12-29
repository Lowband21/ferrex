package com.ferrex.android.ui.theaterplate

import com.ferrex.android.core.theaterplate.TheaterPlateColor
import com.ferrex.android.ui.theme.ColorToken
import com.ferrex.android.ui.theme.Look
import com.ferrex.android.ui.theme.LookColors
import com.ferrex.android.ui.theme.SampleLook
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test

class StageColorsTest {
    private val series = TheaterPlateColor.rgb(23, 37, 84)

    @After
    fun usualLook() {
        Look.colors = LookColors.Shipped
    }

    @Test
    fun theShippedLookKeepsEveryTone() {
        assertEquals(series, stageTone(series, ColorToken.SlateElevated))
        assertEquals(TheaterPlateColor.DefaultStage, stageGround())
        assertEquals(TheaterPlateColor.rgb(127, 29, 29), stageColor(ColorToken.StatusErrorDim))
    }

    /** Elevated slate is 172033 as shipped and 301A20 in the warm look: the tone takes its hue and stays 84/51 as bright. */
    @Test
    fun anotherLookGivesAToneItsHueAndLeavesItsBrightness() {
        Look.colors = SampleLook.Warm.colors
        assertEquals(TheaterPlateColor.rgb(0x30, 0x1A, 0x20), stageColor(ColorToken.SlateElevated))
        assertEquals(TheaterPlateColor.rgb(79, 43, 53), stageTone(series, ColorToken.SlateElevated))
        assertEquals("a status looks alike everywhere", TheaterPlateColor.rgb(127, 29, 29), stageColor(ColorToken.StatusErrorDim))
    }
}
