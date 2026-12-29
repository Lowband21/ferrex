package com.ferrex.android.ui.channels

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** New channels have no title or cover yet. The same choices appear on phone and TV. */
internal enum class ChannelStarter(val key: String, val title: String, val detail: String, val ink: Color) {
    Personal("personal", "Personal channel",
        "Take turns across series and collections. New episodes join as they arrive.", Color(0xFF72DDCC)),
    Reruns("reruns", "Favorite reruns",
        "Shuffle favorites one title at a time. Keep progress just for this channel.", Color(0xFFF3B589)),
    Lineup("lineup", "Build a lineup",
        "Pick titles or filter by genre, name and runtime. The lineup stops at the end.", Color(0xFFA8BAFF)),
    Collection("collection", "Lineup from a collection",
        "Start with an existing collection and review the play order.", Color(0xFFCBB4FF)),
    Follow("follow", "Follow a series",
        "Keep new episodes together in Following, using your regular watch progress.", Color(0xFFC3DC91));

    fun description(collections: Boolean) = if (this == Personal && !collections)
        "Take turns across series. New episodes join as they arrive." else detail
}

@Composable
internal fun StarterArtwork(choice: ChannelStarter, modifier: Modifier) {
    Canvas(modifier.clip(RoundedCornerShape(10.dp))) {
        val ink = choice.ink
        val wide = size.width > size.height * 1.5f
        val edge = size.minDimension
        drawRect(Brush.linearGradient(listOf(ModernBrowseTheme.Drawer, ink.copy(alpha = .32f))))
        if (wide) repeat(6) { band ->
            drawCircle(ink.copy(alpha = .64f - .1f * band), edge * (.19f + .14f * band),
                Offset(size.width * 1.04f, size.height * .8f), style = Stroke(edge * .052f))
        }
        val unit = edge / 64f
        withTransform({
            translate(size.width * (if (wide) .34f else .5f) - edge / 2, (size.height - edge) / 2)
            scale(unit, unit, pivot = Offset.Zero)
        }) {
            val stroke = Stroke(3.3f, cap = StrokeCap.Round, join = StrokeJoin.Round)
            fun line(x: Float, y: Float, end: Float, bottom: Float, color: Color = ink) =
                drawLine(color, Offset(x, y), Offset(end, bottom), 3.3f, StrokeCap.Round)
            fun play(x: Float, y: Float) = drawPath(Path().apply {
                moveTo(x - 5f, y - 7f)
                lineTo(x + 7f, y)
                lineTo(x - 5f, y + 7f)
                close()
            }, Color.White)
            when (choice) {
                ChannelStarter.Personal -> {
                    drawPath(Path().apply {
                        moveTo(12f, 31f); quadraticTo(12f, 18f, 24f, 18f)
                        lineTo(45f, 18f); moveTo(39f, 12f); lineTo(45f, 18f); lineTo(39f, 24f)
                        moveTo(52f, 33f); quadraticTo(52f, 46f, 40f, 46f)
                        lineTo(19f, 46f); moveTo(25f, 40f); lineTo(19f, 46f); lineTo(25f, 52f)
                    }, ink, style = stroke)
                    play(32f, 32f)
                }
                ChannelStarter.Reruns -> {
                    drawArc(ink, 216f, 303f, false, Offset(12f, 12f), Size(40f, 40f), style = stroke)
                    line(16f, 12f, 15f, 22f)
                    line(15f, 22f, 25f, 21f)
                    drawPath(Path().apply {
                        moveTo(32f, 21f); lineTo(35f, 28f); lineTo(43f, 29f); lineTo(37f, 35f)
                        lineTo(39f, 43f); lineTo(32f, 39f); lineTo(25f, 43f); lineTo(27f, 35f)
                        lineTo(21f, 29f); lineTo(29f, 28f); close()
                    }, Color.White)
                }
                ChannelStarter.Lineup -> {
                    play(17f, 18f)
                    line(32f, 18f, 51f, 18f, Color.White)
                    for (y in listOf(33f, 47f)) {
                        drawCircle(ink, 3.5f, Offset(17f, y))
                        line(32f, y, 51f, y)
                    }
                }
                ChannelStarter.Collection -> {
                    line(22f, 12f, 42f, 12f)
                    line(17f, 19f, 47f, 19f)
                    drawRoundRect(ink, Offset(12f, 26f), Size(40f, 26f), CornerRadius(5f), style = stroke)
                    play(32f, 39f)
                }
                ChannelStarter.Follow -> {
                    drawRoundRect(ink, Offset(10f, 14f), Size(42f, 30f), CornerRadius(5f), style = stroke)
                    play(29f, 29f)
                    drawCircle(ink, 12f, Offset(46f, 44f))
                    line(40f, 44f, 52f, 44f, ModernBrowseTheme.Card)
                    line(46f, 38f, 46f, 50f, ModernBrowseTheme.Card)
                }
            }
        }
    }
}
