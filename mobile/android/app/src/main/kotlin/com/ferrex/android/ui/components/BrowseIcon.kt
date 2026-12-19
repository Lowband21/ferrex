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

/** Shared 24-unit stroke icons for the native phone and TV headers. */
@Composable
fun BrowseIcon(name: String, modifier: Modifier = Modifier, size: Dp = 20.dp, tint: Color = ModernBrowseTheme.Text) {
    val data = when (name) {
        "home" -> "M3 10 12 3l9 7v11h-6v-7H9v7H3Z"
        "browse" -> "M3 4h4v16H3ZM9 4h4v16H9ZM15 5l4-1 3 15-4 1ZM3 8h4M9 8h4"
        "search" -> "M20 20l-5-5M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0"
        "collections" -> "M7 7h14v14H7ZM17 7V3H3v14h4M12 7v7l2-1.5 2 1.5V7"
        "image" -> "M3 3h18v18H3ZM3 17l5-5 4 4 3-3 6 6M17 7a1 1 0 1 1-2 0 1 1 0 0 1 2 0"
        "menu" -> "M3 6h18M3 12h18M3 18h18"
        "close" -> "m5 5 14 14M19 5 5 19"
        "channels" -> "M3 5h18v15H3ZM9 9l6 3.5-6 3.5ZM7 2h10"
        "party" -> "M12 8a4 4 0 1 1-8 0 4 4 0 0 1 8 0M2 21v-2a6 6 0 0 1 12 0v2M16 4a4 4 0 0 1 0 8M17 14a6 6 0 0 1 5 6v1"
        "account" -> "M16 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0M4 21v-3a8 8 0 0 1 16 0v3"
        "back" -> "m10 5-7 7 7 7M3 12h18"
        "check" -> "M5 12l4 4L19 6"
        "down" -> "m5 9 7 7 7-7"
        "wide-layout" -> "M3 5h18v6H3ZM3 14h18v5H3Z"
        "poster-layout" -> "M3 4h7v16H3ZM14 4h7v16h-7Z"
        "sort-filter" -> "M3 6h18M3 12h18M3 18h18M8 3v6M16 9v6M9 15v6"
        "status" -> "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18M12 7v1M12 11v6"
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
