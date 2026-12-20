package com.ferrex.android.ui.player

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.focusable
import androidx.compose.foundation.border
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.activity.compose.BackHandler
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.input.key.*
import com.ferrex.android.core.playback.ChannelPlayerStatus
import androidx.compose.ui.unit.dp

/** Only genuine channel failures interrupt the picture; channel information lives in the lineup. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ChannelPlayerChrome(session: PlaybackSessionViewModel, onExit: () -> Unit, modifier: Modifier = Modifier, tv: Boolean = false) {
    val status by session.host.channelStatus.collectAsState()
    val channel = status?.takeIf { it.problem != null } ?: return
    ChannelStatusChrome(channel, session.host.retryChannel, session.host.skipChannel, onExit, session.host.discardChannel, modifier, tv)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ChannelStatusChrome(channel: ChannelPlayerStatus, onRetry: () -> Unit, onSkip: () -> Unit, onExit: () -> Unit,
    onDiscard: () -> Unit, modifier: Modifier = Modifier, tv: Boolean = false) {
    val recoveryFocus = remember { FocusRequester() }
    var focused by remember { mutableIntStateOf(0) }
    var pressed by remember { mutableIntStateOf(-1) }
    val count = if (channel.pending && !channel.sending) 4 else 3
    LaunchedEffect(count) { focused = focused.coerceAtMost(count - 1) }
    BackHandler(enabled = channel.problem != null) { onExit() }
    LaunchedEffect(tv, channel.problem != null, channel.sending) {
        if (tv && channel.problem != null) { focused = if (channel.sending) 2 else 0; withFrameNanos { }; recoveryFocus.requestFocus() }
    }
    val focusColor = MaterialTheme.colorScheme.primary
    fun actionFocus(index: Int) = if (!tv) Modifier else Modifier.focusProperties { canFocus = false }
        .border(2.dp, if (focused == index) focusColor else androidx.compose.ui.graphics.Color.Transparent, RoundedCornerShape(24.dp))
    // Activation runs on the release of a press that began here on the same action, and the release is consumed;
    // acting on the press let its release reach whichever control took focus after Exit, Retry or Skip.
    val input = if (!tv || channel.problem == null) Modifier else Modifier.onPreviewKeyEvent { event ->
        if (event.key == Key.DirectionCenter || event.key == Key.Enter || event.key == Key.NumPadEnter) when (event.type) {
            KeyEventType.KeyDown -> { if (event.nativeKeyEvent.repeatCount == 0) pressed = focused; true }
            KeyEventType.KeyUp -> {
                val index = pressed; pressed = -1
                if (index == focused) when (index) { 0 -> if (!channel.sending) onRetry(); 1 -> if (!channel.sending) onSkip(); 2 -> onExit(); 3 -> if (!channel.sending) onDiscard() }
                true
            }
            else -> false
        } else if (event.type != KeyEventType.KeyDown) false else when (event.key) {
            Key.DirectionLeft, Key.DirectionUp -> { focused = (focused + count - 1) % count; true }
            Key.DirectionRight, Key.DirectionDown -> { focused = (focused + 1) % count; true }
            else -> false
        }
    }.focusRequester(recoveryFocus).focusable()
    Surface(modifier.then(input).padding(16.dp).widthIn(max = 640.dp), color = MaterialTheme.colorScheme.surface.copy(alpha = .96f)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            channel.problem?.let { problem ->
                Text(problem, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodyMedium)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Button(onClick = onRetry, enabled = !channel.sending, modifier = actionFocus(0)) { Text("Retry") }
                    TextButton(onClick = onSkip, enabled = !channel.sending, modifier = actionFocus(1)) { Text("Skip") }
                    TextButton(onClick = onExit, modifier = actionFocus(2)) { Text("Exit channel") }
                }
                if (channel.pending && !channel.sending) TextButton(onClick = onDiscard, modifier = actionFocus(3)) { Text("Discard and reload") }
            }
            if (channel.sending && channel.problem != null) LinearProgressIndicator(Modifier.fillMaxWidth())
        }
    }
}

/** Invoked only inside the explicitly opened lineup surface. */
@Composable
internal fun ChannelLineupInformation(channel: ChannelPlayerStatus) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        channel.position?.let { position ->
            val place = if (channel.replaying) "Replay" else if (channel.personal) "This turn" else "Title"
            Text("$place  ·  $position" + (channel.total?.let { " of $it" } ?: ""),
                style = MaterialTheme.typography.bodyMedium)
        }
        channel.upNext?.takeIf { it.isNotBlank() }?.let { next ->
            Text((if (channel.nextIsPreview) "Next turn preview · " else "Up next · ") + next,
                style = MaterialTheme.typography.bodyMedium, maxLines = 2,
                overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
        }
    }
}
