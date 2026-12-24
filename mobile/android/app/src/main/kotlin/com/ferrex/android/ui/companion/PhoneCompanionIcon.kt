package com.ferrex.android.ui.companion

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.asComposePath
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** Companion glyphs follow the existing 24-unit native header stroke system. */
@Composable internal fun CompanionIcon(name: String, modifier: Modifier = Modifier, tint: Color = ModernBrowseTheme.Text) {
    val data = when (name) {
        "devices" -> "M3 8V5a1 1 0 0 1 1-1h16a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1h-6M3 12a8 8 0 0 1 8 8M3 16a4 4 0 0 1 4 4M3 20h.1"
        "add" -> "M5 12h14M12 5v14"
        "remove" -> "M5 12h14"
        "move" -> "M3 12h17m-7-7 7 7-7 7"
        "controls" -> "M4 7h7m4 0h5M4 17h3m4 0h9M11 4v6M7 14v6"
        "party" -> "M12 8a4 4 0 1 1-8 0 4 4 0 0 1 8 0M2 21v-2a6 6 0 0 1 12 0v2M16 4a4 4 0 0 1 0 8M17 14a6 6 0 0 1 5 6v1"
        "join" -> "M14 3h6v18h-6M3 12h12m-5-5 5 5-5 5"
        "left" -> "M21 12H3l7-7M3 12l7 7"
        "refresh" -> "M20 4v6h-6M4 20v-6h6M20 10a8 8 0 0 0-15-2M4 14a8 8 0 0 0 15 2"
        "host" -> "M3 6l5 5 4-7 4 7 5-5-2 11H5ZM6 21h12"
        "exit" -> "M8 3H4v18h4M10 12h11m-5-5 5 5-5 5"
        "info" -> "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M12 11v5M12 7h.1"
        "phone" -> "M7 2h10v20H7ZM10 18h4"
        "tv" -> "M3 5h18v14H3ZM8 2l4 3 4-3M8 22h8"
        "desktop" -> "M2 3h20v14H2ZM12 17v4M7 21h10"
        "stop" -> "M5 5h14v14H5Z"
        "pause" -> "M8 4v16M16 4v16"
        "play" -> "M7 3l13 9L7 21Z"
        "next" -> "M4 4l12 8L4 20ZM20 4v16"
        "previous" -> "M20 4 8 12l12 8ZM4 4v16"
        "right" -> "m9 5 7 7-7 7"
        "playSolid" -> "M6 4a1 1 0 0 1 1.5-.86l13 8a1 1 0 0 1 0 1.72l-13 8A1 1 0 0 1 6 20Z"
        "pauseSolid" -> "M5 4h5v16H5ZM14 4h5v16h-5Z"
        "volume" -> "M3 9h4l5-5v16l-5-5H3ZM16 8a6 6 0 0 1 0 8M19 5a10 10 0 0 1 0 14"
        "muted" -> "M3 9h4l5-5v16l-5-5H3ZM16 9l6 6M22 9l-6 6"
        "queue" -> "M4 5h16M4 11h16M4 17h10M18 15l4 3-4 3Z"
        "up" -> "m5 15 7-7 7 7"
        "down" -> "m5 9 7 7 7-7"
        "check" -> "m4 12 5 5L20 6"
        "close" -> "m5 5 14 14M19 5 5 19"
        "transfer" -> "M3 7h17l-4-4M21 17H4l4 4"
        "back" -> "M11 1.5 7 5l4 3.5M7 5h5a8.5 8.5 0 1 1-7.9 5.4"
        "forward" -> "M13 1.5 17 5l-4 3.5M17 5h-5a8.5 8.5 0 1 0 7.9 5.4"
        else -> "M4 4h16v16H4ZM8 16l3-4 3 2 2-3"
    }
    val path = remember(data) { androidx.core.graphics.PathParser.createPathFromPathData(data)!!.asComposePath() }
    Canvas(modifier.size(22.dp)) {
        scale(size.width / 24f, size.height / 24f, pivot = Offset.Zero) {
            if (name == "playSolid" || name == "pauseSolid") drawPath(path, tint)
            else drawPath(path, tint, style = Stroke(1.6f, cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
    }
}
