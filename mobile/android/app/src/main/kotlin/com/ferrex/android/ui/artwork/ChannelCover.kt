package com.ferrex.android.ui.artwork

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** A lettermark for channels without custom art. Its adjacent label supplies the full accessible name. */
@Composable
internal fun ChannelCover(title: String, modifier: Modifier) {
    val ink = when (Math.floorMod(title.hashCode(), 4)) {
        0 -> Color(0xFF51CEC0)
        1 -> Color(0xFF8EAFE2)
        2 -> Color(0xFFA39CDF)
        else -> Color(0xFFB0CB88)
    }
    val initials = title.trim().split(Regex("\\s+")).take(2).joinToString("") { word ->
        if (word.isEmpty()) "" else word.substring(0, word.offsetByCodePoints(0, 1))
    }.uppercase()
    BoxWithConstraints(modifier.clip(RoundedCornerShape(6.dp)).clearAndSetSemantics { }, contentAlignment = Alignment.CenterStart) {
        Canvas(Modifier.matchParentSize()) {
            drawRect(Brush.linearGradient(listOf(Color(0xFF13212C), ink.copy(alpha = .38f))))
            val center = Offset(size.width * 1.04f, size.height * .8f)
            repeat(6) { band ->
                drawCircle(ink.copy(alpha = .78f - band * .12f), size.minDimension * (.19f + .14f * band),
                    center, style = Stroke(size.minDimension * .052f))
            }
        }
        Text(initials, Modifier.padding(start = if (constraints.hasBoundedWidth) maxWidth * .12f else 8.dp), color = Color.White, fontWeight = FontWeight.Bold,
            maxLines = 1, fontSize = (minOf(maxWidth.value, maxHeight.value) * .35f).coerceIn(12f, 38f).sp)
    }
}
