package com.ferrex.android.ui.theme

import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlin.math.floor

/** Presentation only: measured, inset-consumed dp bounds and independent Android font scaling.
 * Never owns retrieval, selection, drafts, focus or scroll state. TV keeps its distance layout.
 */
internal data class FerrexLayoutPolicy(val width: Dp, val height: Dp, val fontScale: Float) {
    private val textScale = fontScale.coerceAtLeast(1f)
    val shortHeight: Boolean get() = height < 480.dp
    // Short windows reduce artwork, not type or the 48dp touch target.
    val posterMinimum: Dp get() = ((if (shortHeight) 104f else 112f) * textScale).dp
    val detailPosterWidth: Dp get() = when { shortHeight -> 88.dp; width >= 700.dp -> 168.dp; else -> 112.dp }
    val inlineSynopsis: Boolean get() = width >= 700.dp && !shortHeight
    val detailTextMinimum: Dp get() = (200f * textScale).dp
    val stackDetailIdentity: Boolean get() = width < detailPosterWidth + detailTextMinimum + 36.dp

    fun columns(wide: Boolean = false, gap: Dp = 10.dp): Int {
        val minimum = if (wide) (360f * textScale).dp else posterMinimum
        return floor((width.value + gap.value) / (minimum.value + gap.value)).toInt().coerceAtLeast(1)
    }

    /** Horizontal rails keep independent scrolling and bounded artwork on large windows. */
    fun railCardWidth(gap: Dp = 10.dp): Dp =
        ((width - gap * (columns() - 1)) / columns()).coerceAtMost((196f * textScale).dp)
}
