package com.ferrex.android.ui.connections

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.ui.Modifier
import androidx.compose.ui.MotionDurationScale
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import kotlin.coroutines.coroutineContext
import kotlin.math.roundToInt
import com.ferrex.android.ui.theme.ModernBrowseTheme as Colors

/** A visit has one surface. A selection may relocate it from the watch
 * controls to a portrait, or between Cast and Crew. Animate to the seam
 * before changing its slot. Cancelling an animation preserves its position. */
internal class CreditDrawer {
    private val slide = Animatable(1f)
    val progress get() = slide.value
    suspend fun retract(visible: Boolean, title: Boolean) {
        if (!visible || reduced()) slide.snapTo(0f)
        else slide.animateTo(0f, tween(if (title) 104 else 170, easing = FastOutSlowInEasing))
    }

    suspend fun extend(title: Boolean) {
        if (reduced()) slide.snapTo(1f)
        else if (progress < 1f) slide.animateTo(1f, tween(if (title) 144 else 232,
            easing = CubicBezierEasing(.2f, .76f, .24f, 1f)))
    }

    private suspend fun reduced() = coroutineContext[MotionDurationScale]?.scaleFactor == 0f
}

/** Keep the seam and the mark on the band outside the clip. The panel
 * measures its covers just once at their real size. Only its visible height
 * and the short travel from under the lip change with the frame clock. */
internal fun Modifier.creditDrawer(credits: DetailCredits): Modifier {
    val panel = testTag("credit-drawer")
    val guarded = if (credits.retiring) panel.clearAndSetSemantics { } else panel
    val reveal = guarded.clipToBounds().layout { child, constraints ->
        val full = child.measure(constraints)
        val amount = credits.drawer.progress
        val height = (full.height * amount).roundToInt()
        val shift = (12.dp.toPx() * (1 - amount)).roundToInt()
        layout(full.width, height) { full.placeRelative(0, -shift) }
    }
    // A delayed reply can add covers to the loading state. A return visit
    // instead uses the final geometry immediately to restore both axes.
    return if (credits.request == 0) reveal else reveal.animateContentSize(tween(172))
}

/** Draw from the actual portrait after scrolling or rotation. Reading the
 * live list position during draw avoids re-composing the films on a swipe. */
internal fun Modifier.creditBand(
    state: LazyListState?, portrait: DetailPortrait?, inset: Dp, gap: Dp,
): Modifier = drawBehind {
    if (size.height <= 0f) return@drawBehind
    val left = -inset.toPx()
    val right = size.width + inset.toPx()
    val seam = Colors.Muted.copy(alpha = .35f)
    val colors = listOf(Colors.Teal.copy(alpha = .14f), Colors.Drawer, Colors.Drawer.copy(alpha = .65f))
    drawRect(Brush.linearGradient(colors), Offset(left, 0f), Size(right - left, size.height))
    drawLine(seam, Offset(left, 0f), Offset(right, 0f), 1.dp.toPx())
    drawLine(seam, Offset(left, size.height), Offset(right, size.height), 1.dp.toPx())
    if (state == null || portrait == null) return@drawBehind
    val layout = state.layoutInfo
    val item = layout.visibleItemsInfo.firstOrNull { it.index == portrait.index } ?: return@drawBehind
    val center = item.offset + layout.beforeContentPadding + item.size / 2f
    val x = if (layoutDirection == LayoutDirection.Ltr) center else size.width - center
    if (x !in 4.dp.toPx()..size.width - 4.dp.toPx()) return@drawBehind
    val reach = 104.dp.toPx()
    val fade = Colors.Teal.copy(alpha = 0f)
    drawLine(Brush.horizontalGradient(listOf(fade, Colors.Teal, fade), x - reach, x + reach),
        Offset(left, 0f), Offset(right, 0f), 2.dp.toPx())
    drawLine(Colors.Teal, Offset(x, -gap.toPx()), Offset(x, 0f), 2.dp.toPx())
    drawCircle(Colors.Teal, 3.5.dp.toPx(), Offset(x, 0f))
}
