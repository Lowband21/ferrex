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
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import com.ferrex.android.core.playback.ChannelLineupAction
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
    ChannelStatusChrome(channel, { session.host.retryChannel(channel) }, { session.host.skipChannel(channel) },
        onExit, { session.host.discardChannel(channel) }, modifier, tv)
}

private enum class RecoveryAction { Retry, Skip, Exit, Discard, Cancel }

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ChannelStatusChrome(channel: ChannelPlayerStatus, onRetry: () -> Unit, onSkip: () -> Unit, onExit: () -> Unit,
    onDiscard: () -> Unit, modifier: Modifier = Modifier, tv: Boolean = false) {
    val problem = channel.problem ?: return
    val skip = channel.recovery?.skip?.takeUnless { channel.pending || channel.moved }
    val focus = remember { FocusRequester() }
    var question by remember(channel.recovery, problem, channel.pending, channel.moved, channel.sending) {
        mutableStateOf<RecoveryAction?>(null)
    }
    val actions = question?.let { listOf(RecoveryAction.Cancel, it) } ?: buildList {
        if (!channel.moved) add(RecoveryAction.Retry)
        if (skip != null) add(RecoveryAction.Skip)
        add(RecoveryAction.Exit)
        if (channel.pending && !channel.sending && !channel.moved) add(RecoveryAction.Discard)
    }
    val first = if (channel.sending || channel.moved) RecoveryAction.Exit else actions.first()
    var focused by remember(channel.recovery, actions, first) { mutableStateOf(first) }
    var pressed by remember(channel.recovery, actions, first) { mutableStateOf<RecoveryAction?>(null) }
    BackHandler { if (question != null) question = null else onExit() }
    LaunchedEffect(tv, channel.recovery, first) {
        if (tv) { withFrameNanos { }; focus.requestFocus() }
    }
    fun activate(action: RecoveryAction) {
        if (action !in actions || channel.sending && action != RecoveryAction.Exit) return
        when (action) {
            RecoveryAction.Cancel -> question = null
            RecoveryAction.Retry -> onRetry()
            RecoveryAction.Exit -> onExit()
            RecoveryAction.Skip -> if (skip == ChannelLineupAction.Kind.SkipLast && question == null) question = action
                else { question = null; onSkip() }
            RecoveryAction.Discard -> if (question == null) question = action else { question = null; onDiscard() }
        }
    }
    // A held OK must not answer its own question. Consume the release even when
    // the displayed ticket or available controls changed between key events.
    val input = if (!tv) Modifier else Modifier.onPreviewKeyEvent { event ->
        if (event.key == Key.DirectionCenter || event.key == Key.Enter || event.key == Key.NumPadEnter) when (event.type) {
            KeyEventType.KeyDown -> { if (event.nativeKeyEvent.repeatCount == 0) pressed = focused; true }
            KeyEventType.KeyUp -> {
                val action = pressed
                pressed = null
                if (action != null && action == focused) activate(action)
                true
            }
            else -> false
        } else if (event.type != KeyEventType.KeyDown) false else {
            val change = when (event.key) {
                Key.DirectionLeft, Key.DirectionUp -> -1
                Key.DirectionRight, Key.DirectionDown -> 1
                else -> return@onPreviewKeyEvent false
            }
            if (!channel.sending) focused = actions[(actions.indexOf(focused) + change + actions.size) % actions.size]
            true
        }
    }.focusRequester(focus).focusable()
    Surface(modifier.then(input).padding(16.dp).widthIn(max = 640.dp), color = MaterialTheme.colorScheme.surface.copy(alpha = .96f)) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(channel.title, style = MaterialTheme.typography.titleMedium, maxLines = 2,
                overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            when (question) {
                RecoveryAction.Skip -> Text("Skip the last title? This ends the lineup without marking the title as watched.")
                RecoveryAction.Discard -> Text("Discard the pending action and reload? Changes already saved on the server will still apply.")
                else -> {
                    Text(problem, style = MaterialTheme.typography.bodyMedium)
                    if (skip == ChannelLineupAction.Kind.NextTurn)
                        Text("Next turn saves the rest of this turn for later.", style = MaterialTheme.typography.bodySmall)
                }
            }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                actions.forEach { action ->
                    val label = when (action) {
                        RecoveryAction.Retry -> "Retry"
                        RecoveryAction.Exit -> "Exit channel"
                        RecoveryAction.Discard -> "Discard and reload"
                        RecoveryAction.Cancel -> "Cancel"
                        RecoveryAction.Skip -> when (skip) {
                            ChannelLineupAction.Kind.NextTurn -> "Next turn"
                            ChannelLineupAction.Kind.SkipLast -> "Skip last title"
                            else -> "Skip title"
                        }
                    }
                    val enabled = !channel.sending || action == RecoveryAction.Exit
                    val selected = if (tv) Modifier.focusProperties { canFocus = false }
                        .border(2.dp, if (focused == action) MaterialTheme.colorScheme.primary
                            else androidx.compose.ui.graphics.Color.Transparent, RoundedCornerShape(24.dp))
                        else Modifier
                    if (action == RecoveryAction.Retry || action == RecoveryAction.Cancel)
                        Button({ activate(action) }, modifier = selected, enabled = enabled) { Text(label) }
                    else TextButton({ activate(action) }, modifier = selected, enabled = enabled) { Text(label) }
                }
            }
            if (channel.sending) LinearProgressIndicator(Modifier.fillMaxWidth())
        }
    }
}

/** Invoked only inside the explicitly opened lineup surface. */
@Composable
internal fun ChannelLineupInformation(channel: ChannelPlayerStatus) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        channel.position?.let { position ->
            val place = if (channel.personal) "This turn" else "Title"
            Text(if (channel.replaying) "Replay" else "$place  ·  $position" + (channel.total?.let { " of $it" } ?: ""),
                style = MaterialTheme.typography.bodyMedium)
        }
        channel.upNext?.takeIf { it.isNotBlank() }?.let { next ->
            Text((if (channel.nextIsPreview) "Next turn preview · " else "Up next · ") + next,
                style = MaterialTheme.typography.bodyMedium, maxLines = 2,
                overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
        }
    }
}
