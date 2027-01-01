package com.ferrex.android.ui.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.api.ApiResult
import com.ferrex.android.core.api.PlaysFrom
import com.ferrex.android.core.api.PlaysFromTransport
import com.ferrex.android.ui.components.BrowseIcon
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.ModernBrowseTheme

/**
 * Which source plays the [title] whose page is open. It is asked each time a page opens, and again when the page is
 * [reachable] once more: after the player and after a lost connection it can have changed. Without an answer, nobody is told.
 */
@Composable
internal fun rememberPlaysFrom(transport: PlaysFromTransport?, session: Any, title: String?, reachable: Boolean): PlaysFrom? {
    var answer by remember(transport, session, title) { mutableStateOf<PlaysFrom?>(null) }
    LaunchedEffect(transport, session, title, reachable) {
        if (transport == null || title == null || !reachable) return@LaunchedEffect
        (transport.playsFrom(title) as? ApiResult.Success)?.let { answer = it.data }
    }
    return answer
}

/** Amber while the source does not answer. */
internal fun PlaysFrom.color(otherwise: Color): Color = if (isAway) FerrexDesignTokens.Palette.Warning else otherwise

/** The last line beside a poster on the phone. */
@Composable
internal fun PlaysFromLine(from: PlaysFrom?) {
    val words = from?.words ?: return
    val color = from.color(otherwise = ModernBrowseTheme.Muted)
    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        // The sign is as large as the letters are, and stays beside the first line of them.
        val size = with(LocalDensity.current) { 14.sp.toDp() }
        if (from.isAway) BrowseIcon("warning", Modifier.alignBy { it.measuredHeight * 5 / 6 }, size, tint = color)
        Text(words, Modifier.alignByBaseline().testTag("phone-detail-plays-from"), color,
            style = MaterialTheme.typography.bodySmall.copy(fontSize = 13.sp))
    }
}
