package com.ferrex.android.ui.channels

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.channels.*
import com.ferrex.android.ui.components.FerrexDialogSystemBars

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
internal fun UpcomingSheet(
    base: FiniteChannelSession,
    latest: FiniteChannelSession?,
    enabled: Boolean,
    dismiss: () -> Unit,
    apply: (FiniteChannelSession, List<String>) -> Boolean,
) {
    var edit by remember(base) { mutableStateOf(UpcomingEdit(base)) }
    var reviewing by remember(base) { mutableStateOf(false) }
    var rejected by remember(base) { mutableStateOf(false) }
    val stale = latest != base || rejected
    ModalBottomSheet(onDismissRequest = dismiss, containerColor = ChannelPhoneColors.Canvas,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        FerrexDialogSystemBars()
        Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp).padding(bottom = 12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(if (reviewing) "Review lineup" else "Edit upcoming", style = MaterialTheme.typography.titleLarge)
            if (stale) Text("This session changed. Close this draft and check the latest lineup.", color = MaterialTheme.colorScheme.error)
            LazyColumn(Modifier.weight(1f, fill = false), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                item {
                    Text(if (base.has_started) "Only upcoming titles change. Your current programme and saved lineup stay the same."
                        else "These changes apply to this session. The saved channel stays the same.", color = ChannelPhoneColors.Muted)
                }
                if (edit.rows.isEmpty()) item { Text(if (base.has_started) "Stop after this programme." else "This session will be empty.") }
                itemsIndexed(edit.rows, key = { _, entry -> entry.occurrence_id }) { index, entry ->
                    Column {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            val original = base.upcoming.indexOf(entry) + 1
                            Text(if (reviewing && original != index + 1) "$original → ${index + 1}" else "${index + 1}",
                                color = ChannelPhoneColors.Accent, style = MaterialTheme.typography.labelLarge)
                            Text(entry.title, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
                        }
                        if (entry.locked) Text("Required · can be moved", style = MaterialTheme.typography.bodySmall, color = ChannelPhoneColors.Muted)
                        if (!reviewing && !stale) FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            TextButton({ edit = edit.move(index, -1) }, enabled = index > 0) { Text("Move up") }
                            TextButton({ edit = edit.move(index, 1) }, enabled = index < edit.rows.lastIndex) { Text("Move down") }
                            if (!entry.locked) TextButton({ edit = edit.remove(index) }) { Text("Remove") }
                        }
                    }
                }
                if (edit.removed.isNotEmpty()) item {
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text("Removed · ${edit.removed.size}", color = ChannelPhoneColors.Accent)
                        edit.removed.forEach { Text(it.title) }
                    }
                }
            }
            HorizontalDivider(color = ChannelPhoneColors.Raised)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                TextButton(dismiss) { Text(if (edit.changed) "Discard" else "Cancel") }
                if (!stale && reviewing) {
                    TextButton({ reviewing = false }) { Text("Back to edit") }
                    ChannelButton("Apply to session", enabled = enabled, primary = true) {
                        if (apply(base, edit.ids)) dismiss() else rejected = true
                    }
                } else if (!stale) {
                    TextButton({ edit = edit.undo() }, enabled = edit.canUndo) { Text("Undo") }
                    ChannelButton("Review changes", enabled = edit.changed, primary = true) { reviewing = true }
                }
            }
        }
    }
}
