package com.ferrex.android.ui.broadcast

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.broadcast.Airing

private val palettes =
    listOf(
            listOf(0x261d48, 0xd05c7c, 0xffcc89, 0x171833),
            listOf(0x114454, 0x63bfaf, 0xffe8a0, 0x0d2836),
            listOf(0x172758, 0x578cd6, 0xffad75, 0x121e38),
            listOf(0x513042, 0xec7759, 0xffdd85, 0x311e37),
            listOf(0x29205a, 0x888be0, 0xf4cccc, 0x19183c),
            listOf(0x244854, 0x91bfd5, 0xffe1b2, 0x172733),
        )
        .map { it.map { value -> Color(value or 0xff000000.toInt()) } }

/**
 * The same title and genre have the same cover on every client. Never load untrusted artwork from a
 * guide in the player's network.
 */
@Composable
internal fun BroadcastArt(p: Airing, modifier: Modifier) {
    val seed = p.title.hashCode().toUInt()
    val offset =
        when (p.genre) {
            "film" -> 0
            "series" -> 1
            "news" -> 2
            "sport" -> 3
            else -> 4
        }
    val (sky, mist, light, night) = palettes[(offset + (seed % 3u).toInt() * 2) % 6]
    Canvas(modifier.clip(RoundedCornerShape(8.dp))) {
        if (size.isEmpty()) return@Canvas
        drawRect(Brush.verticalGradient(0f to sky, .78f to mist))
        val factor = size.height / 180f
        val w = size.width / factor
        val x = w * (.55f + (seed % 23u).toFloat() / 100f)
        scale(factor, pivot = Offset.Zero) {
            fun shape(ink: Color, vararg points: Float) {
                val path = Path()
                path.moveTo(points[0], points[1])
                for (i in 2 until points.size step 2) path.lineTo(points[i], points[i + 1])
                path.close()
                drawPath(path, ink)
            }
            fun box(c: Color, left: Float, y: Float, width: Float, h: Float) =
                drawRect(c, Offset(left, y), Size(width, h))
            when (p.genre) {
                "series" -> {
                    drawCircle(light.copy(.09f), 58f, Offset(x, 76f))
                    drawCircle(light, 37f, Offset(x, 76f))
                    fun ridge(a: Float, h: Float, ink: Color) {
                        shape(
                            ink,
                            0f,
                            120f,
                            0f,
                            h + 33,
                            a - 68,
                            h + 34,
                            a - 31,
                            h + 19,
                            a - 21,
                            h + 24,
                            a,
                            h,
                            a + 36,
                            h + 33,
                            a + 44,
                            h + 30,
                            a + 92,
                            h + 51,
                            w,
                            h + 23,
                            w,
                            120f,
                        )
                    }
                    ridge(w * .26f, 35f, sky.copy(.45f))
                    ridge(w * .9f, 56f, sky.copy(.78f))
                    ridge(w * .12f, 67f, night)
                    box(mist, 0f, 112f, w, 68f)
                    repeat(15) { i ->
                        val y = 113f + i * 4.6f
                        val length = 6f + (i * 33 + 31) % 55
                        box(light.copy(.84f), x - .6f * length + (i * 87) % 21 - 9, y, length, 1.7f)
                        box(sky.copy(i / 19f), 0f, y + 1.8f, w, 1.5f)
                    }
                    shape(sky, 0f, 104f, w * .32f, 119f, 0f, 124f)
                    shape(night, w, 85f, w * .84f, 113f, w * .62f, 129f, w, 138f)
                    shape(night, 0f, 131f, w * .22f, 158f, w * .74f, 180f, 0f, 180f)
                }
                "news" -> {
                    drawCircle(light, 38f, Offset(x, 66f))
                    listOf(mist, sky, night).forEachIndexed { j, ink ->
                        var left = -4f
                        for (i in 0..23) {
                            val n = ((seed % 97u).toInt() + i * 71 + j * 49 + i * i * 7) % 97
                            val width = 10f + n % 18
                            val y = 43f + j * 28 + n % 59
                            box(ink, left, y, width, 180f - y)
                            if (n % 4 == 1) box(ink, left + width / 2, y - 17, 1.4f, 18f)
                            for (k in 1..9) if ((k + i * 3 + j) % 4 != 0)
                                box(
                                    light.copy(if (j == 2) .7f else .28f),
                                    left + 4,
                                    y + k * 7,
                                    minOf(width - 8, 8f),
                                    1.75f,
                                )
                            left += width - .25f
                            if (left > w) break
                        }
                    }
                }
                "film" -> {
                    repeat(28) { i ->
                        drawCircle(
                            light.copy(.53f),
                            .6f + i % 3 * .34f,
                            Offset(
                                ((i * 107 + 43) % 317).toFloat(),
                                ((i * 31 + i * i * 7 + 9) % 113).toFloat(),
                            ),
                        )
                    }
                    drawCircle(light, 43f, Offset(x, 72f))
                    repeat(9) { i -> box(mist, x - 47, 76f + i * 4.75f, 94f, 1f + i * .29f) }
                    shape(sky, 0f, 134f, w, 101f, w, 180f, 0f, 180f)
                    shape(night, 0f, 112f, w, 149f, w, 180f, 0f, 180f)
                    repeat(2) { n ->
                        val left = if (n == 0) 23f else w - 47
                        val rise = if (n == 0) -.29f else .21f
                        shape(
                            night,
                            left,
                            0f,
                            left + 26,
                            0f,
                            left + 26 + rise * 180,
                            180f,
                            left + rise * 180,
                            180f,
                        )
                        repeat(13) { i -> box(mist, left + 6 + rise * i * 15, i * 15f, 12f, 8f) }
                    }
                }
                "sport" -> {
                    repeat(8) { i ->
                        val center = Offset(w * .7f, -23f)
                        val radius = 74f + i * 21f
                        drawCircle(
                            if (i % 2 == 0) sky else night,
                            radius,
                            center,
                            style = Stroke(22f),
                        )
                        drawCircle(light.copy(.8f), radius, center, style = Stroke(1.9f))
                    }
                    drawLine(light.copy(.68f), Offset(x - 57, 0f), Offset(x + 31, 180f), 7f)
                    listOf(17f, -12f, 71f, -44f).forEachIndexed { i, dx ->
                        val y = 62f + i * 20
                        drawLine(mist, Offset(x + dx - 44, y), Offset(x + dx, y), 3f)
                        drawCircle(light, 6f, Offset(x + dx, y))
                    }
                }
                else -> {
                    val center = Offset(x, 89f)
                    drawCircle(light, 35f, center)
                    repeat(13) { i ->
                        drawCircle(
                            if (i % 3 == 1) light.copy(.65f) else sky,
                            45f + i * 13,
                            center,
                            style = Stroke(4f),
                        )
                    }
                    shape(night.copy(.68f), 0f, 34f, x, 89f, 0f, 156f)
                }
            }
        }
    }
}
