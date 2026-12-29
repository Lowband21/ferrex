package com.ferrex.android.ui.connections

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.theme.ModernBrowseTheme as Colors

/** The rule uses only the space left by the heading, even at large text sizes. */
@Composable
internal fun CreditRailHeading(title: @Composable () -> Unit) {
    Row(Modifier.fillMaxWidth().semantics(mergeDescendants = true) { heading() },
        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        title()
        val line = listOf(Colors.Muted.copy(alpha = .38f), Color.Transparent)
        val stops = if (LocalLayoutDirection.current == LayoutDirection.Ltr) line else line.reversed()
        Spacer(Modifier.weight(1f).height(1.dp).background(Brush.horizontalGradient(stops)))
    }
}

/** Keep the bevel inside the portrait. Focus is a white ring, selection a teal
 * marker that stays on the portrait when focus moves down to a film. */
internal fun Modifier.creditRim(selected: Boolean, focused: Boolean = false) = drawWithCache {
    val radius = size.minDimension / 2
    val edge = when {
        focused -> 3.dp.toPx()
        selected -> 2.5.dp.toPx()
        else -> 1.dp.toPx()
    }
    val line = when {
        focused -> listOf(Color.White, Color.White)
        selected -> listOf(Color.White, Colors.Teal, Colors.Teal)
        else -> listOf(Color.White.copy(alpha = .78f), Color.White.copy(alpha = .15f), Color.White.copy(alpha = .42f))
    }
    val rim = Brush.linearGradient(line)
    val reflection = Brush.linearGradient(listOf(Color.White.copy(alpha = .13f), Color.Transparent,
        Colors.Canvas.copy(alpha = .12f)))
    val badge = size.minDimension * .14f
    val x = if (layoutDirection == LayoutDirection.Ltr) size.width - badge else badge
    val at = Offset(x, size.height - badge)
    val shade = 1.5.dp.toPx()
    onDrawWithContent {
        drawContent()
        drawCircle(reflection, radius)
        drawCircle(rim, radius - edge / 2, style = Stroke(edge))
        if (focused || selected) {
            drawCircle(Colors.Canvas, radius - edge - shade / 2, style = Stroke(shade))
        }
        if (selected) {
            drawCircle(Colors.Canvas, badge, at)
            drawCircle(Colors.Teal, badge - shade, at)
            val tip = at + Offset(0f, badge * .18f)
            val stroke = badge * .16f
            for (side in -1..1 step 2) {
                drawLine(Colors.Canvas, tip, at + Offset(side * badge * .32f, -badge * .14f), stroke, StrokeCap.Round)
            }
        }
    }
}

/** Transmit the stage through the backing only. The top edge and the two
 * lines at the foot move with the reveal, independently of the posters. */
internal fun Modifier.creditGlass(inset: Dp) = drawWithCache {
    val width = size.width + 2 * inset.toPx()
    val start = Offset(-inset.toPx(), 0f)
    val end = Offset(size.width + inset.toPx(), 0f)
    val bounds = Size(width, size.height)
    val unit = 1.dp.toPx()
    val tint = Brush.linearGradient(listOf(Colors.Raised.copy(alpha = .60f), Colors.Drawer.copy(alpha = .48f),
        Colors.Canvas.copy(alpha = .58f)), start = start, end = end.copy(y = size.height))
    val reflection = Brush.linearGradient(
        0f to Color.White.copy(alpha = .09f), .35f to Color.White.copy(alpha = .024f),
        .36f to Color.Transparent, .68f to Color.Transparent,
        .81f to Color.White.copy(alpha = .05f), 1f to Color.Transparent,
        start = start, end = end.copy(y = size.height * .38f))
    val bevel = Brush.horizontalGradient(listOf(Color.White.copy(alpha = .38f), Color.White.copy(alpha = .80f),
        Colors.Teal.copy(alpha = .36f), Color.White.copy(alpha = .16f), Color.White.copy(alpha = .42f)),
        start.x, end.x)
    onDrawBehind {
        if (size.height <= 0f) return@onDrawBehind
        drawRect(tint, start, bounds)
        drawRect(reflection, start, bounds)
        drawRect(bevel, start, Size(width, unit))
        if (size.height >= 3 * unit) {
            drawRect(Colors.Canvas.copy(alpha = .62f), start.copy(y = size.height - 2 * unit), Size(width, unit))
            drawRect(bevel, start.copy(y = size.height - unit), Size(width, unit), alpha = .65f)
        }
    }
}
