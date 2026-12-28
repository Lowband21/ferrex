package com.ferrex.android.ui.connections

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.theme.ModernBrowseTheme as Colors

/** Draw from the actual portrait after scrolling or rotation. Reading the
 * live list position during draw avoids re-composing the films on a swipe. */
internal fun Modifier.creditBand(
    state: LazyListState?, portrait: DetailPortrait?, inset: Dp, gap: Dp,
): Modifier = drawBehind {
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
