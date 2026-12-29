package com.ferrex.android.ui.theaterplate

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import com.ferrex.android.core.theaterplate.TheaterPlateColor
import com.ferrex.android.ui.theme.ColorToken
import com.ferrex.android.ui.theme.Look

/** The current color of [token] in the whole channels that a stage computes with. */
internal fun stageColor(token: ColorToken): TheaterPlateColor = Look.colors[token].toStageColor()

/**
 * A tone without a token of its own. In another look it takes the hue of [near], the token closest to it,
 * and stays as much brighter or darker than that as [drawn] is in the shipped look.
 */
internal fun stageTone(drawn: TheaterPlateColor, near: ColorToken): TheaterPlateColor {
    val live = stageColor(near)
    val shipped = near.shipped.toStageColor()
    return if (live == shipped) drawn else live.scale(drawn.brightest().toFloat() / shipped.brightest())
}

/** What a stage without a picture is washed toward. */
internal fun stageGround(): TheaterPlateColor = stageTone(TheaterPlateColor.DefaultStage, ColorToken.BrowseCanvas)

private fun Color.toStageColor(): TheaterPlateColor {
    val argb = toArgb()
    return TheaterPlateColor((argb ushr 16) and 0xFF, (argb ushr 8) and 0xFF, argb and 0xFF)
}

private fun TheaterPlateColor.brightest(): Int = maxOf(r, g, b)
