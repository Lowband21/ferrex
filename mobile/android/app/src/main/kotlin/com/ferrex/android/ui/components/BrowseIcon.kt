package com.ferrex.android.ui.components

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.asComposePath
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** The approved043 24-unit stroke paths shared by the native phone and TV headers. */
@Composable
fun BrowseIcon(name: String, modifier: Modifier = Modifier, size: Dp = 20.dp, tint: Color = ModernBrowseTheme.Text) {
    val data = when (name) {
        "home" -> "M3 10 12 3l9 7v11h-6v-7H9v7H3Z"
        "browse" -> "M3 3h7v18H3ZM14 3h7v18h-7Z"
        "search" -> "M20 20l-5-5M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0"
        "collections" -> "M3 6h7l2 3h9v12H3ZM3 3h7l2 3h9"
        "image" -> "M3 3h18v18H3ZM3 17l5-5 4 4 3-3 6 6M17 7a1 1 0 1 1-2 0 1 1 0 0 1 2 0"
        "menu" -> "M3 6h18M3 12h18M3 18h18"
        "close" -> "m5 5 14 14M19 5 5 19"
        "channels" -> "M3 5h18v14H3ZM8 2l4 3 4-3"
        "account" -> "M16 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0M4 21v-3a8 8 0 0 1 16 0v3"
        "back" -> "m15 5-7 7 7 7"
        "down" -> "m5 9 7 7 7-7"
        "refresh" -> "M20 8a8 8 0 1 0 0 8M20 3v5h-5"
        else -> "M5 12h1M11 12h1M17 12h1"
    }
    val path = remember(data) { androidx.core.graphics.PathParser.createPathFromPathData(data)!!.asComposePath() }
    Canvas(modifier.size(size)) {
        scale(this.size.width / 24f, this.size.height / 24f, pivot = androidx.compose.ui.geometry.Offset.Zero) {
            drawPath(path, tint, style = Stroke(1.6f, cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
    }
}
