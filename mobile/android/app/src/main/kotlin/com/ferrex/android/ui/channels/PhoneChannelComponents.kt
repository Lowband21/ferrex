package com.ferrex.android.ui.channels

import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexStatusAction
import androidx.compose.foundation.background
import androidx.compose.foundation.focusable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.Role
import androidx.compose.runtime.remember
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import com.ferrex.android.ui.components.RemoteDialogFocus
import com.ferrex.android.ui.components.remoteFocusRing
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusDirection
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.constrainHeight
import androidx.compose.ui.unit.constrainWidth
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.core.channels.*
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography

internal object ChannelPhoneColors {
    val Canvas get() = ModernBrowseTheme.Canvas
    val Surface get() = ModernBrowseTheme.Panel
    val Raised get() = ModernBrowseTheme.Raised
    val Text get() = ModernBrowseTheme.Text
    val Muted get() = ModernBrowseTheme.Muted
    val Accent get() = ModernBrowseTheme.Teal
}
@Composable
internal fun PhoneChannelTheme(content: @Composable () -> Unit) {
    ModernBrowseTypography {
        val t = MaterialTheme.typography; val c = MaterialTheme.colorScheme
        MaterialTheme(colorScheme = c.copy(background = ChannelPhoneColors.Canvas, surface = ChannelPhoneColors.Surface,
            surfaceVariant = ChannelPhoneColors.Raised, primary = ChannelPhoneColors.Accent, onPrimary = ChannelPhoneColors.Canvas,
            onSurface = ChannelPhoneColors.Text, onSurfaceVariant = ChannelPhoneColors.Muted), typography = t.copy(
            headlineSmall = t.headlineSmall.copy(fontSize = 24.sp, lineHeight = 30.sp),
            titleMedium = t.titleMedium.copy(fontSize = 16.sp, lineHeight = 22.sp),
            bodyMedium = t.bodyMedium.copy(fontSize = 15.sp, lineHeight = 21.sp)), content = content)
    }
}
/** A TV rail can already provide the current step’s Back control. */
internal val LocalChannelBackInShell = androidx.compose.runtime.staticCompositionLocalOf { false }

/** Keep the focus ring inside the scrolling viewport on TV. */
@Composable
internal fun channelListInset() = if (LocalChannelBackInShell.current) 34.dp else 20.dp

/** Single-field editing on TV keeps Left and Right for the cursor.
 * Intercept vertical D-pad moves before the editor consumes them.
 */
@Composable
internal fun Modifier.channelFieldNavigation(): Modifier {
    if (!LocalChannelBackInShell.current) return this
    val focus = LocalFocusManager.current
    return onPreviewKeyEvent { event ->
        event.type == KeyEventType.KeyDown && when (event.key) {
            Key.DirectionUp -> focus.moveFocus(FocusDirection.Up)
            Key.DirectionDown -> focus.moveFocus(FocusDirection.Down)
            else -> false
        }
    }
}

@Composable
internal fun ChannelHeading(title: String, backLabel: String? = null, onBack: () -> Unit = {}, action: (@Composable () -> Unit)? = null) {
    Column {
        if (backLabel != null && !LocalChannelBackInShell.current) TextButton(onClick = onBack, shape = RectangleShape,
            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp)) { Text("‹ $backLabel") }
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(title, style = MaterialTheme.typography.headlineSmall, modifier = Modifier.weight(1f).semantics { heading() })
            action?.invoke()
        }
    }
}
/** Selection and D-pad focus are independent, especially on a selected chip. */
@Composable
internal fun Modifier.channelFocus() = remoteFocusRing(LocalChannelBackInShell.current)

/** Give long, read-only previews a scroll path without creating fake buttons. */
@Composable
internal fun Modifier.channelReadingStop(): Modifier {
    if (!LocalChannelBackInShell.current) return this
    return remoteFocusRing(true).semantics(mergeDescendants = true) {}.focusable().padding(10.dp)
}

@Composable
internal fun ChannelTextButton(onClick: () -> Unit, enabled: Boolean = true, modifier: Modifier = Modifier, content: @Composable RowScope.() -> Unit) {
    TextButton(onClick, modifier = modifier.channelFocus(), enabled = enabled, content = content)
}

@Composable
internal fun ChannelKeepButton(label: String, onClick: () -> Unit) {
    val keep = remember { FocusRequester() }
    RemoteDialogFocus(LocalChannelBackInShell.current, keep)
    TextButton(onClick, Modifier.focusRequester(keep).channelFocus()) { Text(label) }
}

@Composable
internal fun ChannelFilterChip(selected: Boolean, onClick: () -> Unit, label: @Composable () -> Unit, enabled: Boolean = true, modifier: Modifier = Modifier) {
    FilterChip(selected, onClick, label, modifier = modifier.channelFocus(), enabled = enabled)
}

@Composable
internal fun ChannelButton(label: String, enabled: Boolean = true, primary: Boolean = false, modifier: Modifier = Modifier, onClick: () -> Unit) {
    if (primary) Button(onClick, modifier.heightIn(min = 48.dp).channelFocus(), enabled, shape = RoundedCornerShape(4.dp)) { Text(label, fontWeight = FontWeight.SemiBold) }
    else FilledTonalButton(onClick, modifier.heightIn(min = 48.dp).channelFocus(), enabled, shape = RoundedCornerShape(4.dp),
        colors = ButtonDefaults.filledTonalButtonColors(containerColor = ChannelPhoneColors.Raised, contentColor = ChannelPhoneColors.Text)) { Text(label) }
}
/** Reserve each button's full label and padding before sharing the remaining width. */
@Composable
internal fun ChannelAuthoringActions(saveLabel: String, canSave: Boolean, onCancel: () -> Unit, onSave: () -> Unit,
    cancelLabel: String = "Cancel", cancelEnabled: Boolean = true) {
    Layout(modifier = Modifier.fillMaxWidth(), content = {
        ChannelButton(cancelLabel, cancelEnabled, onClick = onCancel)
        ChannelButton(saveLabel, canSave, true, onClick = onSave)
    }) { buttons, constraints ->
        val gap = 12.dp.roundToPx()
        val naturalWidths = buttons.map { it.maxIntrinsicWidth(Constraints.Infinity) }
        val naturalRowWidth = naturalWidths.sum() + gap
        val width = constraints.constrainWidth(naturalRowWidth)
        val horizontal = naturalRowWidth <= width
        val remaining = (width - naturalRowWidth).coerceAtLeast(0)
        val placeables = buttons.mapIndexed { index, button ->
            val buttonWidth = if (horizontal) {
                naturalWidths[index] + remaining / 2 + if (index == 1) remaining % 2 else 0
            } else width
            button.measure(constraints.copy(minWidth = buttonWidth, maxWidth = buttonWidth, minHeight = 0))
        }
        val contentHeight = if (horizontal) placeables.maxOf { it.height } else placeables.sumOf { it.height } + gap
        layout(width, constraints.constrainHeight(contentHeight)) {
            if (horizontal) {
                placeables[0].placeRelative(0, (contentHeight - placeables[0].height) / 2)
                placeables[1].placeRelative(placeables[0].width + gap, (contentHeight - placeables[1].height) / 2)
            } else {
                placeables[0].placeRelative(0, 0)
                placeables[1].placeRelative(0, placeables[0].height + gap)
            }
        }
    }
}
@Composable
internal fun <T> ChannelChoices(label: String, choices: List<T>, selected: T?, enabled: Boolean, title: (T) -> String, onSelect: (T) -> Unit) {
    Column(Modifier.selectableGroup(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(label, Modifier.semantics { heading() }, style = MaterialTheme.typography.titleMedium)
        choices.forEach { choice ->
            Surface(selected = choice == selected, onClick = { onSelect(choice) }, enabled = enabled, color = if (choice == selected) ChannelPhoneColors.Raised else ChannelPhoneColors.Surface,
                shape = RoundedCornerShape(4.dp), modifier = Modifier.fillMaxWidth().channelFocus().semantics { role = Role.RadioButton }) {
                Row(Modifier.padding(horizontal = 10.dp, vertical = 4.dp).heightIn(min = 44.dp), verticalAlignment = Alignment.CenterVertically) {
                    RadioButton(selected == choice, onClick = null, enabled = enabled)
                    Text(title(choice), Modifier.padding(start = 8.dp).weight(1f), style = MaterialTheme.typography.bodyLarge)
                }
            }
        }
    }
}
@Composable
internal fun ChannelStateNotice(model: ChannelFeatureReadModel, sending: Boolean, onReload: () -> Unit, onRetry: () -> Unit, onDiscard: (() -> Unit)? = null) {
    val pending = model.recovery; val failure = model.failure
    if (pending == null && failure == null && !sending) return
    val saving = pending?.mutation?.kind in setOf(ChannelMutationKind.SaveFinite, ChannelMutationKind.SavePersonal, ChannelMutationKind.UpdateFinite, ChannelMutationKind.UpdatePersonal)
    val text = when {
        sending -> if (saving) "Saving…" else "Updating…"
        pending != null -> if (saving) "Save not confirmed." else "Channel action not confirmed."
        failure?.code == "watch_state_initialization_required" -> "Viewing progress needs setup."
        failure?.code == "channel_definition_changed" -> "This channel changed."
        failure?.code == "channel_authentication_required" -> "Sign in to continue."
        failure?.delivery == ChannelDelivery.ReadOnly && model.fence?.scene?.surface == ChannelSurface.Directory && model.authoring == null ->
            if (model.directory?.items?.isNotEmpty() == true) "Couldn’t refresh channels." else "Couldn’t load channels."
        failure?.code == "channel_access_denied" -> "This channel is unavailable."
        else -> failure?.displayMessage ?: "Channel unavailable."
    }
    if (sending) {
        FerrexFeedback(text, kind = FeedbackKind.Progress)
    } else {
        val kind = if (pending == null && failure?.delivery == ChannelDelivery.ReadOnly)
            FeedbackKind.WarningToast else FeedbackKind.Alert
        FerrexFeedback(text, kind = kind, subject = pending, actions = buildList {
            if (pending != null && pending.mutation.kind != ChannelMutationKind.Archive) {
                add(FerrexStatusAction("Retry", onClick = onRetry))
            } else add(FerrexStatusAction("Reload", onClick = onReload))
            if (pending != null && onDiscard != null) {
                add(FerrexStatusAction("Discard and reload", role = FerrexActionRole.DestructiveReset, onClick = onDiscard))
            }
        })
    }
}
// A partial turn can run out of eligible episodes, or simply reach the
// preview limit. Only the last turn of a full forecast can be cut off.
internal fun channelPartialTurnLabel(atPreviewLimit: Boolean): String = if (atPreviewLimit)
    "This turn may continue beyond the preview." else "Fewer episodes are available for this turn."

internal fun ProgressPolicy.phoneLabel() = if (this == ProgressPolicy.Ordinary) "Library history" else "Independent"
internal fun SourceOrder.phoneLabel() = if (this == SourceOrder.Ordered) "In order" else "Shuffled rounds"
internal fun CollectionProcessing.phoneLabel() = when (this) { CollectionProcessing.AfterEpisode -> "After each episode"; CollectionProcessing.AfterTurn -> "After each turn"; CollectionProcessing.AfterSeries -> "After each series" }
internal fun IndependentStart.phoneLabel() = if (this == IndependentStart.FromOrdinary) "From my place in the library" else "From the beginning"
internal fun CaughtUp.phoneLabel() = if (this == CaughtUp.Wait) "Wait for new episodes" else "Repeat"
internal fun channelTime(ms: Long): String {
    val seconds = ms.coerceAtLeast(0) / 1000
    val minutes = seconds / 60
    val prefix = if (minutes < 60) minutes.toString() else "${minutes / 60}:${(minutes % 60).toString().padStart(2, '0')}"
    return "$prefix:${(seconds % 60).toString().padStart(2, '0')}"
}

@Composable
internal fun ChannelProgress(position: Long, duration: Long?) {
    val total = duration?.takeIf { it > 0 }
    val remaining = total?.let { (it - position).coerceAtLeast(0) }
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (total != null && position > 0) {
            LinearProgressIndicator(progress = { (position.toFloat() / total).coerceIn(0f, 1f) },
                modifier = Modifier.fillMaxWidth().height(4.dp), color = ModernBrowseTheme.Progress, trackColor = ChannelPhoneColors.Raised)
        }
        if (position > 0 || remaining != null) Text(listOfNotNull(channelTime(position).takeIf { position > 0 },
            remaining?.let { "${(it / 60_000) + if (it % 60_000 > 0) 1 else 0} min" + if (position > 0) " left" else "" }).joinToString(" · "),
            color = ChannelPhoneColors.Muted, style = MaterialTheme.typography.bodySmall)
    }
}
