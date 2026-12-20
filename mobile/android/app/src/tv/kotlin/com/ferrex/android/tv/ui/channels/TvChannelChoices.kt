package com.ferrex.android.tv.ui.channels

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.unit.dp
import com.ferrex.android.tv.ui.*
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.artwork.ChannelCover
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** Use the same order as the phone's choices. Only offered actions are focusable. */
@Composable
internal fun TvChannelChoices(actions: List<TvButtonAction>, cancel: TvButtonAction) {
    val choices = actions.filterNot { it.key == cancel.key }
    val first = choices.firstOrNull { it.enabled }?.key
    val entry = remember { FocusRequester() }
    val allowed = LocalTvFocusAllowed.current
    LaunchedEffect(allowed, first) { if (allowed) entry.requestFocus() }
    Row(Modifier.fillMaxWidth().tvCompactFocusViewport().horizontalScroll(rememberScrollState())
        .padding(TvCompactGeometry.focusViewportInset), horizontalArrangement = Arrangement.spacedBy(14.dp)) {
        choices.forEach { action ->
            val detail = when (action.key) {
                "personal" -> "Alternate series and collections. New episodes join as they arrive."
                "lineup" -> "Choose titles in order. Playback stops at the end of the list."
                "collection" -> "Turn a collection into a fixed lineup. Check the order before saving."
                "reruns" -> "Shuffle favorites and keep your regular watch progress separate."
                "following" -> "Add a series to Following. Keep up with new episodes in one place."
                else -> ""
            }
            key(action.key) {
                TvCompactButton(action.label, action.onSelect, Modifier.width(217.dp), enabled = action.enabled,
                    role = action.role, focusRequester = if (action.key == first) entry else null,
                    contentDescription = "${action.label}. $detail", containerColor = ModernBrowseTheme.DetailsAction) {
                    Column(Modifier.fillMaxWidth().padding(vertical = 6.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        ChannelCover(action.label, Modifier.fillMaxWidth().height(98.dp))
                        TvCompactText(action.label, TvCompactTextRole.Section)
                        TvCompactText(detail, TvCompactTextRole.ContinueTitle, minLines = 4, color = ModernBrowseTheme.Muted)
                    }
                }
            }
        }
    }
    TvCompactButton(cancel.label, cancel.onSelect, role = cancel.role, focusRequester = if (first == null) entry else null)
}
