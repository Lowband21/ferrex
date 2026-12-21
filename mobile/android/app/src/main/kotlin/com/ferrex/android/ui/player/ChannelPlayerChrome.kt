package com.ferrex.android.ui.player

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.focusable
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.ui.Alignment
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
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
@Composable
internal fun ChannelPlayerChrome(
    session: PlaybackSessionViewModel, channel: ChannelPlayerStatus, onExit: () -> Unit, tv: Boolean,
    onChangeServer: (() -> Unit)?, onSignOut: (() -> Unit)?, onDiagnostics: (() -> Unit)?,
) {
    // The live surface can stay attached during a failed checkpoint. A
    // separate window keeps touch, accessibility and remote input here.
    ChannelRecoveryDialog {
        ChannelStatusChrome(channel, { session.host.retryChannel(channel) }, { session.host.skipChannel(channel) },
            onExit, { session.host.discardChannel(channel) }, tv = tv,
            onSkipTitle = { session.host.skipFailedTitle(channel) },
            onChangeServer = onChangeServer, onSignOut = onSignOut, onDiagnostics = onDiagnostics)
    }
}

@Composable
internal fun ChannelRecoveryDialog(content: @Composable () -> Unit) {
    val density = LocalDensity.current
    Dialog(onDismissRequest = {}, properties = DialogProperties(
        dismissOnClickOutside = false, dismissOnBackPress = false, usePlatformDefaultWidth = false,
    )) {
        CompositionLocalProvider(LocalDensity provides density) {
            Box(Modifier.fillMaxSize().safeDrawingPadding(), contentAlignment = Alignment.Center) { content() }
        }
    }
}

private enum class RecoveryAction { Retry, SkipTitle, Skip, Exit, Discard, Cancel, Server, SignOut, Diagnostics }

@OptIn(ExperimentalLayoutApi::class, ExperimentalFoundationApi::class)
@Composable
internal fun ChannelStatusChrome(channel: ChannelPlayerStatus, onRetry: () -> Unit, onSkip: () -> Unit, onExit: () -> Unit,
    onDiscard: () -> Unit, modifier: Modifier = Modifier, tv: Boolean = false,
    onSkipTitle: (() -> Unit)? = null, onChangeServer: (() -> Unit)? = null,
    onSignOut: (() -> Unit)? = null, onDiagnostics: (() -> Unit)? = null) {
    val problem = channel.problem ?: return
    val skip = channel.recovery?.skip?.takeUnless { channel.pending || channel.moved }
    val focus = remember { FocusRequester() }
    var question by remember(channel.recovery, problem, channel.pending, channel.moved, channel.sending) {
        mutableStateOf<RecoveryAction?>(null)
    }
    val actions = question?.let { listOf(RecoveryAction.Cancel, it) } ?: buildList {
        if (!channel.moved) add(RecoveryAction.Retry)
        if (skip == ChannelLineupAction.Kind.NextTurn && channel.recovery?.canSkipTitle == true && onSkipTitle != null)
            add(RecoveryAction.SkipTitle)
        if (skip != null) add(RecoveryAction.Skip)
        add(RecoveryAction.Exit)
        if (channel.pending && !channel.sending && !channel.moved) add(RecoveryAction.Discard)
        if (!channel.moved) {
            if (onDiagnostics != null) add(RecoveryAction.Diagnostics)
            if (onChangeServer != null) add(RecoveryAction.Server)
            if (onSignOut != null) add(RecoveryAction.SignOut)
        }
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
            RecoveryAction.SkipTitle -> onSkipTitle?.invoke()
            RecoveryAction.Server -> onChangeServer?.invoke()
            RecoveryAction.SignOut -> onSignOut?.invoke()
            RecoveryAction.Diagnostics -> onDiagnostics?.invoke()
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
    Surface(modifier.padding(16.dp).widthIn(max = 640.dp).fillMaxWidth().then(input),
        shape = RoundedCornerShape(20.dp), color = MaterialTheme.colorScheme.surface, tonalElevation = 4.dp) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(channel.title, Modifier.semantics { heading() },
                style = if (tv) MaterialTheme.typography.headlineSmall else MaterialTheme.typography.titleLarge, maxLines = 2,
                overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            when (question) {
                RecoveryAction.Skip -> Text("Skip the last title? This ends the lineup without marking the title as watched.")
                RecoveryAction.Discard -> Text("Discard the pending action and reload? Changes already saved on the server will still apply.")
                else -> {
                    Text(problem, style = MaterialTheme.typography.bodyLarge)
                    if (!channel.pending && !channel.moved) {
                        val recovery = channel.recovery
                        recovery?.programme?.let { title ->
                            Text(title, style = MaterialTheme.typography.titleMedium,
                                color = MaterialTheme.colorScheme.primary)
                        }
                        if (recovery?.programme != null) ChannelLineupInformation(channel, recovery.savedPositionMs)
                    }
                    if (skip == ChannelLineupAction.Kind.NextTurn)
                        Text("Next turn saves the rest of this turn for later.", style = MaterialTheme.typography.bodySmall)
                }
            }
            // Detach an in-flight touch if the displayed delivery or the
            // confirmation changes between pressing and releasing a button.
            key(channel.recovery, actions) {
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    actions.forEach { action ->
                        val label = when (action) {
                            RecoveryAction.Retry -> "Retry"
                            RecoveryAction.SkipTitle -> "Skip title"
                            RecoveryAction.Server -> "Change server"
                            RecoveryAction.SignOut -> "Sign out"
                            RecoveryAction.Diagnostics -> "Diagnostics"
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
                        val bring = remember(action) { BringIntoViewRequester() }
                        LaunchedEffect(bring, tv, focused, channel.recovery) {
                            if (tv && focused == action) {
                                withFrameNanos { }
                                bring.bringIntoView()
                            }
                        }
                        if (tv) {
                            val colors = MaterialTheme.colorScheme
                            val selected = focused == action
                            Button({ activate(action) }, enabled = enabled,
                                modifier = Modifier.bringIntoViewRequester(bring).focusProperties { canFocus = false },
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = if (selected) colors.primary else colors.surfaceVariant,
                                    contentColor = if (selected) colors.onPrimary else colors.onSurfaceVariant,
                                ), contentPadding = PaddingValues(horizontal = 14.dp, vertical = 8.dp)) { Text(label) }
                        } else if (action == RecoveryAction.Retry || action == RecoveryAction.Cancel)
                            Button({ activate(action) }, enabled = enabled) { Text(label) }
                        else TextButton({ activate(action) }, enabled = enabled) { Text(label) }
                    }
                }
            }
            if (channel.sending) LinearProgressIndicator(Modifier.fillMaxWidth())
        }
    }
}

/** The same position and next title appear in the lineup and recovery views. */
@Composable
internal fun ChannelLineupInformation(channel: ChannelPlayerStatus, savedPositionMs: Long? = null) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        val index = channel.position?.let { position ->
            val place = if (channel.personal) "This turn" else "Title"
            if (channel.replaying) "Replay" else "$place  ·  $position" + (channel.total?.let { " of $it" } ?: "")
        }
        val saved = savedPositionMs?.takeIf { it >= 1000L }?.let { "Saved at " + formatTime(it) }
        if (index != null || saved != null)
            Text(listOfNotNull(index, saved).joinToString(" · "), style = MaterialTheme.typography.bodyMedium)
        channel.upNext?.takeIf { it.isNotBlank() }?.let { next ->
            Text((if (channel.nextIsPreview) "Next turn preview · " else "Up next · ") + next,
                style = MaterialTheme.typography.bodyMedium, maxLines = 2,
                overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
        }
    }
}
