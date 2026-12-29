package com.ferrex.android.ui.artwork

import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.draw.drawWithCache
import androidx.compose.runtime.Composable
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** A lettermark for channels without custom art. Its adjacent label supplies the full accessible name. */
@Composable
internal fun ChannelCover(title: String, modifier: Modifier, status: String? = null) {
    val ink = when (Math.floorMod(title.hashCode(), 4)) {
        0 -> Color(0xFF51CEC0)
        1 -> Color(0xFF8EAFE2)
        2 -> Color(0xFFA39CDF)
        else -> Color(0xFFB0CB88)
    }
    val initials = title.trim().split(Regex("\\s+")).take(2).joinToString("") { word ->
        if (word.isEmpty()) "" else word.substring(0, word.offsetByCodePoints(0, 1))
    }.uppercase()
    val measurer = rememberTextMeasurer()
    // Home's wide cards use intrinsic measurement. Size the decorative
    // lettermark to its actual frame without introducing a subcomposition.
    Spacer(modifier.clip(RoundedCornerShape(6.dp)).clearAndSetSemantics {
        if (status != null) stateDescription = status
    }.drawWithCache {
        val ground = Brush.linearGradient(listOf(ModernBrowseTheme.Card, ink.copy(alpha = .38f)))
        val center = Offset(size.width * 1.04f, size.height * .8f)
        val fontSize = (size.minDimension * .35f).coerceIn(12.dp.toPx(), 38.dp.toPx()).toSp()
        val letters = measurer.measure(initials, style = TextStyle(fontSize = fontSize,
            fontWeight = FontWeight.Bold, color = Color.White), maxLines = 1)
        onDrawBehind {
            drawRect(ground)
            repeat(6) { band ->
                drawCircle(ink.copy(alpha = .78f - band * .12f), size.minDimension * (.19f + .14f * band),
                    center, style = Stroke(size.minDimension * .052f))
            }
            drawText(letters, topLeft = Offset(size.width * .12f, (size.height - letters.size.height) / 2f))
        }
    })
}
