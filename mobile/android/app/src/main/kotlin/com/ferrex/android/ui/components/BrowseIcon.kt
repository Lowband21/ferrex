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
    val path = remember(name) { browseIconPath(name).asComposePath() }
    Canvas(modifier.size(size)) {
        scale(this.size.width / 24f, this.size.height / 24f, pivot = androidx.compose.ui.geometry.Offset.Zero) {
            // Watched is the one solid icon: the state reads before its label does.
            if (name == "watched") drawCircle(tint, radius = 9f, center = androidx.compose.ui.geometry.Offset(12f, 12f))
            drawPath(path, if (name == "watched") ModernBrowseTheme.Canvas else tint,
                style = Stroke(1.6f, cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
    }
}

/** One of them for a view that draws by itself. */
internal fun browseIconPath(name: String): android.graphics.Path {
    val data = when (name) {
        "home" -> "M3 10 12 3l9 7v11h-6v-7H9v7H3Z"
        "browse" -> "M3 4h4v16H3ZM9 4h4v16H9ZM15 5l4-1 3 15-4 1ZM3 8h4M9 8h4"
        "search" -> "M20 20l-5-5M17 10a7 7 0 1 1-14 0 7 7 0 0 1 14 0"
        "connections" -> "M6.5 13.4 9.5 7.6M12.5 7.6 17.4 15.4M8 16.4 16 17.6M8 16a3 3 0 1 1-6 0a3 3 0 1 1 6 0M14 5a3 3 0 1 1-6 0a3 3 0 1 1 6 0M22 18a3 3 0 1 1-6 0a3 3 0 1 1 6 0"
        "bookmark" -> "M6 4h12v17l-6-4-6 4Z"
        "select" -> "M3 3h18v18H3ZM7 12l3 3 7-7"
        "collections" -> "M7 7h14v14H7ZM17 7V3H3v14h4M12 7v7l2-1.5 2 1.5V7"
        "image" -> "M3 3h18v18H3ZM3 17l5-5 4 4 3-3 6 6M17 7a1 1 0 1 1-2 0 1 1 0 0 1 2 0"
        "menu" -> "M3 6h18M3 12h18M3 18h18"
        "close" -> "m5 5 14 14M19 5 5 19"
        "channels" -> "M3 5h18v15H3ZM9 9l6 3.5-6 3.5ZM7 2h10"
        "devices" -> "M3 8V5a1 1 0 0 1 1-1h16a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1h-6M3 12a8 8 0 0 1 8 8M3 16a4 4 0 0 1 4 4M3 20h.1"
        "party" -> "M12 8a4 4 0 1 1-8 0 4 4 0 0 1 8 0M2 21v-2a6 6 0 0 1 12 0v2M16 4a4 4 0 0 1 0 8M17 14a6 6 0 0 1 5 6v1"
        "account" -> "M16 7a4 4 0 1 1-8 0 4 4 0 0 1 8 0M4 21v-3a8 8 0 0 1 16 0v3"
        "back" -> "m10 5-7 7 7 7M3 12h18"
        "back-to-top" -> "M5 3h14M12 21V7M6 13l6-6 6 6"
        "check" -> "M5 12l4 4L19 6"
        "down" -> "m5 9 7 7 7-7"
        "wide-layout" -> "M3 5h18v6H3ZM3 14h18v5H3Z"
        "poster-layout" -> "M3 4h7v16H3ZM14 4h7v16h-7Z"
        "forward" -> "m14 5 7 7-7 7M21 12H3"
        "previous" -> "m14.5 5-7 7 7 7"
        "next" -> "m9.5 5 7 7-7 7"
        "sort-filter" -> "M3 6h18M3 12h18M3 18h18M8 3v6M16 9v6M9 15v6"
        "status" -> "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18M12 7v1M12 11v6"
        "refresh" -> "M20 8a8 8 0 1 0 0 8M20 3v5h-5"
        "convert" -> "M3 12a9 9 0 0 1 15.7-6.3L21 8M21 3v5h-5M21 12a9 9 0 0 1-15.7 6.3L3 16M3 21v-5h5"
        "calendar" -> "M3 5h18v16H3ZM3 10h18M7 3v4M17 3v4M7 15h3M14 15h3"
        "added" -> "M3 5h18v16H3ZM3 10h18M7 3v4M17 3v4M9 15h6M12 12v6"
        "created" -> "M5 2h9l5 5v15H5ZM14 2v6h5M9 12h6M9 16h4"
        "rating" -> "m12 2 3 6 7 1-5 5 1 7-6-3-6 3 1-7-5-5 7-1Z"
        "clock" -> "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18M12 7v5l4 2"
        "trend" -> "m3 18 6-7 4 4 8-9M15 6h6v6"
        "wave" -> "M3 12h4l3-8 4 16 3-8h4"
        "drive" -> "M3 13l3-9h12l3 9v7H3ZM3 13h18M7 16.5h.5M11 16.5h.5"
        "shield" -> "m12 2 8 3v6q0 6-8 11-8-5-8-11V5ZM8 11l3 3 5-5"
        "display" -> "M2 4h20v14H2ZM8 21h8M12 18v3"
        "quality" -> "m12 14 4-4M3.3 19a10 10 0 1 1 17.4 0"
        "play" -> "M7 4v16l13-8Z"
        "pause" -> "M8 5v14M16 5v14"
        "previous-scene" -> "M5 5v14M19 5v14L8 12Z"
        "next-scene" -> "M19 5v14M5 5v14l11-7Z"
        "restart" -> "M4 12a8 8 0 1 0 2.5-5.8L4 8.5M4 3.5v5h5"
        "story" -> "M3 9a9 9 0 1 1 0 6M3 4v5h5M10 8v8l6-4Z"
        "undo" -> "M9 14 4 9l5-5M4 9h10a6 6 0 0 1 0 12h-3"
        "mark-watched" -> "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18M8 12.5l2.7 2.7L16 9.5"
        "watched" -> "M8 12.5l2.7 2.7L16 9.5"
        "episodes" -> "M3 5h13v10H3ZM7 19h14V8"
        "warning" -> "M12 3.5 2 20.5h20ZM12 10v5M12 17.6v.1"
        "wifi" -> "M12 20h.01M2 8.8a15 15 0 0 1 20 0M5 12.9a10 10 0 0 1 14 0M8.5 16.4a5 5 0 0 1 7 0"
        else -> "M5 12h1M11 12h1M17 12h1"
    }
    return androidx.core.graphics.PathParser.createPathFromPathData(data)!!
}
