package com.ferrex.android.ui.channels

import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FerrexFeedbackHost
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.core.channels.*
import com.ferrex.android.ui.components.FerrexDialogSystemBars

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun UpcomingSheet(
    base: FiniteChannelSession,
    latest: FiniteChannelSession?,
    enabled: Boolean,
    dismiss: () -> Unit,
    apply: (FiniteChannelSession, List<String>) -> Boolean,
) {
    val draft = remember(base) { UpcomingDraft(base) }
    var rejected by remember(base) { mutableStateOf(false) }
    val stale = latest != base || rejected
    var discarding by remember(base) { mutableStateOf(false) }
    val interceptClose by rememberUpdatedState(newValue = {
        when {
            stale -> false
            draft.moving != null -> { draft.moving = null; true }
            draft.order.changed -> { discarding = true; true }
            else -> false
        }
    })
    fun close() { if (!interceptClose()) dismiss() }
    ModalBottomSheet(onDismissRequest = ::close, containerColor = ChannelPhoneColors.Canvas,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true, confirmValueChange = { target ->
            target != SheetValue.Hidden || !interceptClose()
        })) {
        FerrexDialogSystemBars()
        FerrexFeedbackHost {
            UpcomingEditor(draft, stale, enabled, ::close) { ids ->
                if (apply(base, ids)) dismiss() else rejected = true
            }
        }
    }
    if (discarding && !stale) AlertDialog(
        onDismissRequest = { discarding = false },
        title = { Text("Discard changes to this run?") },
        dismissButton = { TextButton({ discarding = false }) { Text("Keep editing") } },
        confirmButton = { TextButton(dismiss) { Text("Discard changes") } },
    )
}

/** Bind actions to the displayed occurrences, even between taps and the next frame. */
internal class UpcomingDraft(base: FiniteChannelSession) {
    var order by mutableStateOf(UpcomingEdit(base))
        private set
    var moving by mutableStateOf<FiniteEntry?>(null)
    var reviewing by mutableStateOf(false)

    fun update(shown: UpcomingEdit, next: UpcomingEdit): Boolean {
        if (reviewing || order !== shown || next === shown) return false
        order = next
        moving = null
        return true
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun UpcomingEditor(draft: UpcomingDraft, stale: Boolean, enabled: Boolean, close: () -> Unit, apply: (List<String>) -> Unit) {
    val edit = draft.order
    val base = edit.base
    val reviewing = draft.reviewing
    val moving = draft.moving
    val list = rememberLazyListState()
    Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp).padding(bottom = 12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (!stale && moving != null) {
            val from = edit.rows.indexOf(moving)
            UpcomingDestination(edit.rows, from, cancel = { draft.moving = null }) { to ->
                if (draft.moving == moving && draft.update(edit, edit.move(from, to - from))) {
                    list.requestScrollToItem(to + 1) // The first item explains the scope of the edit.
                }
            }
            return@Column
        }
        Text(if (reviewing) "Review lineup" else "Edit upcoming", Modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge)
        if (stale) FerrexFeedback("This session changed", "Close this draft and check the latest lineup.", FeedbackKind.WarningToast)
        PhonePageColumn(Modifier.weight(1f, fill = false), state = list, verticalArrangement = Arrangement.spacedBy(12.dp)) {
            item {
                Text(if (base.has_started) "Only upcoming titles change. Your current programme and saved lineup stay the same."
                    else "These changes apply to this session. The saved channel stays the same.", color = ChannelPhoneColors.Muted)
            }
            if (stale) return@PhonePageColumn
            if (edit.rows.isEmpty()) item { Text(if (base.has_started) "Stop after this programme." else "Undo a removal to keep at least one title.") }
            itemsIndexed(edit.rows, key = { _, entry -> entry.occurrence_id }) { index, entry ->
                Column {
                    val original = base.upcoming.indexOf(entry) + 1
                    val position = index + 1
                    Row(Modifier.semantics(mergeDescendants = true) {}, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        val changed = reviewing && original != position
                        Text(if (changed) "$original → $position" else "$position",
                            Modifier.semantics { contentDescription = if (changed) "Position $position, previously $original" else "Position $position" },
                            color = ChannelPhoneColors.Accent, style = MaterialTheme.typography.labelLarge)
                        Text(entry.title, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                    }
                    if (entry.locked) Text("Required · can be moved", style = MaterialTheme.typography.bodySmall, color = ChannelPhoneColors.Muted)
                    if (!reviewing) FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        val label = "${entry.title} at position $position"
                        fun action(text: String) = Modifier.semantics { contentDescription = "$text, $label" }
                        TextButton({ draft.update(edit, edit.move(index, -1)) }, action("Move up"), enabled = index > 0) { Text("Move up") }
                        TextButton({ draft.update(edit, edit.move(index, 1)) }, action("Move down"), enabled = index < edit.rows.lastIndex) { Text("Move down") }
                        if (edit.rows.size >= 4) TextButton({
                            if (edit === draft.order && !draft.reviewing) draft.moving = entry
                        }, action("Choose a new position")) { Text("Move to…") }
                        if (!entry.locked) TextButton({ draft.update(edit, edit.remove(index)) }, action("Remove")) { Text("Remove") }
                    }
                    HorizontalDivider(color = ChannelPhoneColors.Raised)
                }
            }
            val removed = edit.removed
            if (removed.isNotEmpty()) {
                item { Text("Removed · ${removed.size}", color = ChannelPhoneColors.Accent) }
                items(removed, key = { it.occurrence_id }) { Text("Previously ${base.upcoming.indexOf(it) + 1} · ${it.title}") }
            }
        }
        HorizontalDivider(color = ChannelPhoneColors.Raised)
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            TextButton(close) { Text(if (stale) "Close" else if (edit.changed) "Discard" else "Cancel") }
            if (!stale && reviewing) {
                TextButton({ draft.reviewing = false }) { Text("Back to edit") }
                ChannelButton("Apply to session", enabled = enabled, primary = true) {
                    if (draft.reviewing && draft.order === edit && edit.canReview) apply(edit.ids)
                }
            } else if (!stale) {
                TextButton({ draft.update(edit, edit.undo()) }, enabled = edit.canUndo) { Text("Undo") }
                ChannelButton("Review changes", enabled = edit.canReview, primary = true) {
                    if (edit.canReview && edit === draft.order && draft.moving == null) {
                        draft.reviewing = true
                        list.requestScrollToItem(0)
                    }
                }
            }
        }
    }
}

@Composable
private fun ColumnScope.UpcomingDestination(rows: List<FiniteEntry>, from: Int, cancel: () -> Unit, move: (Int) -> Unit) {
    Text("Move from position ${from + 1}", Modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge)
    Text(rows[from].title, style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
    Text("Choose a new position in this run.", color = ChannelPhoneColors.Muted)
    PhonePageColumn(Modifier.weight(1f, fill = false), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        itemsIndexed(rows, key = { _, entry -> entry.occurrence_id }) { index, entry ->
            val relation = when {
                index == from -> "Current position"
                index < from -> "Before ${entry.title}"
                else -> "After ${entry.title}"
            }
            Surface(onClick = { move(index) }, enabled = index != from, shape = RoundedCornerShape(4.dp),
                color = if (index == from) ChannelPhoneColors.Canvas else ChannelPhoneColors.Surface) {
                Row(Modifier.fillMaxWidth().heightIn(min = 52.dp).padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Text("${index + 1}", Modifier.widthIn(min = 36.dp), color = ChannelPhoneColors.Accent)
                    Text(relation, color = if (index == from) ChannelPhoneColors.Muted else ChannelPhoneColors.Text)
                }
            }
        }
    }
    TextButton(cancel) { Text("Cancel move") }
}
