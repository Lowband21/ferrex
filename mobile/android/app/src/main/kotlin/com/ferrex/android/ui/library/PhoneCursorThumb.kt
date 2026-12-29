package com.ferrex.android.ui.library

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.MotionDurationScale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.appearance.LocalSelectedBackground
import com.ferrex.android.ui.theme.Look
import com.ferrex.android.ui.theme.ModernBrowseTheme
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlin.math.sin

/** A phone drag opens the edge itself. A swipe leaves the rail alone.
 * Keep the labels still while the outline and its reflection unfold. */
@Composable
internal fun BoxWithConstraintsScope.PhoneCursorThumb(
    cursor: LibraryCursor, thumb: Dp, scale: Float, fraction: Float, jump: (Int) -> Unit,
) {
    val expansion by animateFloatAsState(
        if (cursor.expanded) 1f else 0f, tween(if (cursor.expanded) 160 else 135), label = "Unfold",
    )
    if (expansion == 0f || cursor.toolbarLabel != null) return
    val reduced = rememberCoroutineScope().coroutineContext[MotionDurationScale]?.scaleFactor == 0f
    val groups = cursor.groups
    val active = cursor.active
    val spacing = 48.dp * scale
    val inset = 40.dp * scale
    // The 48dp shortcut is 16dp above the bottom. Only the wide part of
    // the thumb needs clearance. The grip can travel right past the button.
    val bottom = (maxHeight - 72.dp).coerceAtLeast(inset * 2)
    val center = thumb.coerceIn(inset, bottom - inset)
    fun room(space: Dp) = ((space - inset) / spacing).toInt().coerceIn(0, 2)
    val first = maxOf(0, active - room(center))
    val last = minOf(groups.last, active + room(bottom - center))
    val anchor = inset + spacing * (active - first)
    val height = inset * 2 + spacing * (last - first)
    val width = minOf((groups.field.panelWidth + 16.dp) * scale, (maxWidth - 12.dp).coerceAtLeast(80.dp * scale))
    val onPicture = LocalSelectedBackground.current
    val unit = 1.dp * scale
    val neck = ((thumb - center) / unit).coerceIn(-17f, 17f)
    val style = ThumbStyle(width / unit, active - first, last - active, neck)
    val origin = TransformOrigin(1f, anchor / height)
    Box(
        Modifier.width(width + 10.dp).height(height).offset(y = center - anchor),
        contentAlignment = Alignment.TopEnd,
    ) {
        Canvas(Modifier.matchParentSize().graphicsLayer {
            transformOrigin = origin
            scaleX = .04f + .96f * expansion
            scaleY = .24f + .76f * expansion
            alpha = expansion
        }) {
            val phase = if (reduced) 1f else cursor.sweep.value
            val gripX = size.width - 7.dp.toPx()
            val centerY = anchor.toPx()
            val pixels = unit.toPx()
            withTransform({
                translate(gripX, centerY)
                this.scale(pixels, pixels, Offset.Zero)
            }) {
                unfold(style, phase, fraction, if (onPicture) Look.picture else null)
            }
        }
        Column(
            Modifier.padding(top = 5.dp * scale, end = 17.dp)
                .graphicsLayer { alpha = ((expansion - .68f) / .32f).coerceIn(0f, 1f) }
                .then(if (cursor.expanded) Modifier else Modifier.clearAndSetSemantics { }),
            horizontalAlignment = Alignment.End,
        ) {
            for (i in first..last) key(i) {
                val distance = abs(i - active)
                val labelWidth = when (distance) {
                    0 -> style.width
                    1 -> style.near
                    else -> style.far
                }
                Box(Modifier.width(unit * (labelWidth - 13f))) {
                    CursorLabel(groups, i, distance, if (i == active) 70.dp * scale else spacing,
                        scale, cursor.expanded, jump)
                }
            }
        }
    }
}

private class ThumbStyle(val width: Float, val above: Int, val below: Int, val neck: Float) {
    val near = width - 32f
    val far = near - 16f
}

/** In points relative to the grip. The two sides share the same curve. */
private fun DrawScope.unfold(style: ThumbStyle, phase: Float, fraction: Float, paper: ImageBitmap?) {
    val ink = ModernBrowseTheme.Drawer
    val accent = ModernBrowseTheme.Teal
    fun crest(delay: Float): Float {
        val t = ((phase - delay) / .55f).coerceIn(0f, 1f)
        val strength = 4 * t * (1 - t)
        return strength * strength
    }
    val near = style.near + 3f * crest(.12f)
    val far = style.far + 4.5f * crest(.31f)
    fun side(count: Int, sign: Float) {
        if (count == 0) return
        fun y(d: Float) = sign * (35f + d)
        val end = count * 48f
        val last = if (count == 1) near else far
        val wing = Path().apply {
            moveTo(0f, y(end + 4f))
            cubicTo(0f, y(end - 9f), -last, y(end + 9f), -last, y(end - 18f))
            if (count == 2) cubicTo(-far, y(end - 51f), -near, y(53f), -near, y(19f))
            cubicTo(-near, y(3f), -near - 7f, y(-2f), -near - 22f, y(-2f))
            lineTo(-near - 12f, y(-33f))
            lineTo(0f, y(-33f))
            close()
        }
        drawPath(wing, Brush.linearGradient(
            listOf(lerp(ink, accent, .085f + .06f * crest(.1f)), lerp(ink, ModernBrowseTheme.Canvas, .5f)),
            Offset(0f, y(0f)), Offset(0f, y(end)),
        ))
        drawPath(wing, lerp(ink, accent, .52f + .21f * crest(.24f)), style = Stroke(1f))
        repeat(count) {
            val tick = y(24f + it * 48f)
            drawLine(accent, Offset(-7f, tick), Offset(0f, tick), strokeWidth = 1.25f)
        }
    }
    side(style.above, -1f)
    side(style.below, 1f)
    val w = style.width
    val t = style.neck
    val tab = Path().apply {
        moveTo(1f, t - 9f)
        cubicTo(1f, t - 17f, -8f, -35f, -31f, -35f)
        lineTo(17f - w, -35f)
        quadraticTo(-w, -35f, -w, -18f)
        lineTo(-w, 18f)
        quadraticTo(-w, 35f, 17f - w, 35f)
        lineTo(-31f, 35f)
        cubicTo(-8f, 35f, 1f, t + 17f, 1f, t + 9f)
        close()
    }
    drawPath(tab, ink)
    clipPath(tab) {
        if (paper != null) {
            // Use the page's published bitmap, moving down one strip as the
            // grip moves. No per-frame decoding, bitmap copies or extra jobs.
            val sw = (paper.width * w * .0021f).roundToInt().coerceIn(1, paper.width)
            val sh = (paper.height * .22f).roundToInt().coerceIn(1, paper.height)
            val left = ((paper.width - sw) * .65f).roundToInt()
            val top = ((paper.height - sh) * (.1f + .8f * fraction)).roundToInt()
            drawImage(paper, IntOffset(left, top), IntSize(sw, sh),
                IntOffset(-w.roundToInt(), -35), IntSize(w.roundToInt(), 70), alpha = .67f)
        }
        drawPath(tab, Brush.horizontalGradient(
            listOf(accent.copy(alpha = .14f), accent.copy(alpha = .19f), accent.copy(alpha = .40f)), -w, 0f,
        ))
        reflection(w, phase, fraction, accent)
    }
    drawPath(tab, accent, style = Stroke(1.2f))
}

/** Quiet, curved bands in the glass, with a single travelling reflection.
 * The phase is the card sweep's clock, so a resting thumb costs no frames. */
private fun DrawScope.reflection(w: Float, phase: Float, fraction: Float, accent: Color) {
    fun fold(x: Float): Path {
        val curl = 6f * sin(.078f * x + 4f * fraction)
        return Path().apply {
            moveTo(x + curl + 9f, -50f)
            cubicTo(x - 18f, -15f, x + 19f - curl, -14f, x + 2f, 4f)
            cubicTo(x + curl - 14f, 21f, x + 6f, 22f, x + 16f + curl, 50f)
        }
    }
    repeat(6) { i ->
        val line = fold(-w * (i + .5f) / 6f)
        drawPath(line, accent.copy(alpha = .032f), style = Stroke(7f))
        drawPath(line, accent.copy(alpha = .046f), style = Stroke(1.2f))
    }
    if (phase <= 0f || phase >= 1f) return
    val light = (phase / .16f).coerceAtMost(1f) * ((1f - phase) / .32f).coerceAtMost(1f)
    val x = 26f - (w + 52f) * phase
    val front = fold(x)
    drawCircle(Brush.radialGradient(listOf(accent.copy(alpha = .19f * light), accent.copy(alpha = 0f)),
        center = Offset(x, -18f), radius = 43f), 43f, Offset(x, -18f))
    drawPath(front, accent.copy(alpha = .065f * light), style = Stroke(24f))
    drawPath(front, accent.copy(alpha = .075f * light), style = Stroke(13f))
    drawPath(fold(x + 9f), accent.copy(alpha = .15f * light), style = Stroke(4f))
}

