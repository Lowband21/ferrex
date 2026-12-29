package com.ferrex.android.ui.home

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.ferrex.android.ui.components.PhonePageColumn
import com.ferrex.android.core.appearance.pageGround
import com.ferrex.android.core.home.*
import com.ferrex.android.ui.theme.ModernBrowseTheme

/** Approved full-height Home B. Server rows/preferences and Root intents are the only state source. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun PhoneHomeManagementScreen(
    feature: PhoneHomeManagementBinding,
    choosing: Boolean,
    contentPadding: PaddingValues = PaddingValues(0.dp),
    onChooseRows: () -> Unit,
    onSkip: () -> Unit,
    onOpenCollections: () -> Unit,
    onCopyName: (HomeRow) -> Unit,
    canChangeCollectionRows: Boolean,
    onAddCollection: () -> Unit,
    onRemoveCollection: (HomeRow) -> Unit,
    needsReload: Boolean,
    onReload: () -> Unit,
    recovery: PhoneHomeRecoveryBinding? = null,
    channels: PhoneHomeChannelManagementActions? = null,
) {
    var suggestions by rememberSaveable { mutableStateOf(choosing && feature.enrollment == HomeEnrollment.Pending) }
    // Catalog describes source ownership, not whether a row belongs to the curated choices.
    val curatedKeys = setOf("movies_up_to_90", "comedy_movies_up_to_110", "thrillers_90_to_120", "documentaries_75_to_120",
        "movies_1980s", "movies_before_1970", "science_fiction_mystery_movies", "comedy_series")
    val suggested = feature.rows.filter { it.preference.row_key in curatedKeys && it.source.source !is HomeSource.Collection }
    val basic = feature.rows.filter { it !in suggested && it.source.source !is HomeSource.Collection }
    val collections = feature.rows.filter { it.source.source is HomeSource.Collection }
    PhoneHomeRecoveryContext(recovery)
    if (recovery == null) feature.message?.let { FerrexFeedback("Manage Home", it, kind = FeedbackKind.WarningToast) }
    // Match the bounded phone/tablet workspace policy used by Account.
    Column(Modifier.fillMaxSize().padding(contentPadding).background(pageGround())
        .wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = 800.dp).fillMaxWidth().testTag("phone-home-management")) {
        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = feature.onCancel) { Text("Back") }
            Text(if (choosing) "Make Home yours" else "Manage Home", Modifier.weight(1f), fontSize = 20.sp, color = ModernBrowseTheme.Text)
            if (!choosing) TextButton(enabled = feature.canEdit, onClick = feature.onSave) { Text("Save") }
        }
        if (choosing) Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            PhoneViewSwitch("Basic rows", !suggestions) { suggestions = false }
            PhoneViewSwitch("${suggested.size} suggestions", suggestions) { suggestions = true }
        }
        PhonePageColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val shown = if (choosing) if (suggestions) suggested else basic else feature.rows.filterNot { it.preference.hidden }
            items(shown, key = { it.preference.row_key }) { row ->
                Row(Modifier.fillMaxWidth().heightIn(min = 64.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (choosing) Checkbox(checked = !row.preference.hidden, enabled = feature.canEdit,
                        onCheckedChange = { feature.onHidden(row.preference.row_key, !it) })
                    Column(Modifier.weight(1f).padding(vertical = 8.dp)) {
                        Text(row.source.title, fontSize = 15.sp, color = ModernBrowseTheme.Text)
                        row.source.reason?.takeIf { it.isNotBlank() }?.let { Text(it, fontSize = 12.sp, color = ModernBrowseTheme.Muted) }
                        if (row.preference.row_key in feature.recommendedKeys) Text("Recommended", fontSize = 11.sp, color = ModernBrowseTheme.Teal)
                        if (!choosing) FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            TextButton(enabled = feature.canEdit, onClick = { feature.onPinned(row.preference.row_key, !row.preference.pinned) }) { Text(if (row.preference.pinned) "Unpin" else "Pin") }
                            TextButton(enabled = feature.canEdit && row.preference.position > 0, onClick = { feature.onMove(row.preference.row_key, -1) }) { Text("Earlier") }
                            TextButton(enabled = feature.canEdit && row.preference.position < feature.rows.lastIndex, onClick = { feature.onMove(row.preference.row_key, 1) }) { Text("Later") }
                            TextButton(enabled = feature.canEdit, onClick = { feature.onHidden(row.preference.row_key, true) }) { Text("Hide") }
                        }
                        if (!choosing && row.source.source is HomeSource.Collection)
                            TextButton(enabled = canChangeCollectionRows, onClick = { onRemoveCollection(row.source) }) { Text("Remove row") }
                        if (!choosing && row.preference.row_key == channels?.rowKey)
                            channels?.onRemove?.let { remove ->
                                TextButton(enabled = feature.canEdit && channels.canEdit, onClick = remove) { Text("Remove row") }
                            }
                        if (!choosing && row.source.can_copy && row.preference.row_key != channels?.rowKey &&
                            row.source.source !is HomeSource.Collection && row.source.source !is HomeSource.Unsupported)
                            TextButton(enabled = feature.canEdit, onClick = { onCopyName(row.source) }) { Text("Copy as collection") }
                    }
                }
                HorizontalDivider(color = ModernBrowseTheme.Muted.copy(alpha = .15f))
            }
            if (choosing && !suggestions && collections.isNotEmpty()) {
                item { Text("Your collections", fontSize = 17.sp, color = ModernBrowseTheme.Text) }
                items(collections, key = { "attachment:${it.preference.row_key}" }) { row ->
                    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(!row.preference.hidden, { feature.onHidden(row.preference.row_key, !it) }, enabled = feature.canEdit)
                        Text(row.source.title, color = ModernBrowseTheme.Text)
                    }
                }
            }
            item {
                if (!choosing) TextButton(enabled = feature.canEdit, onClick = onChooseRows) { Text("Choose rows") }
                TextButton(enabled = canChangeCollectionRows, onClick = onAddCollection) { Text("Add collection row") }
                channels?.let { actions ->
                    TextButton(enabled = feature.canEdit && actions.canEdit, onClick = actions.onChoose) {
                        Text(if (actions.rowKey == null) "Add Channels row" else "Choose channels")
                    }
                }
                if (!canChangeCollectionRows && feature.canEdit) Text("Save choices to add or remove collection rows", fontSize = 12.sp, color = ModernBrowseTheme.Muted)
                TextButton(onClick = onOpenCollections) { Text("Browse collections") }
                if (needsReload) TextButton(onClick = onReload) { Text("Reload choices") }
            }
        }
        if (choosing) FlowRow(Modifier.fillMaxWidth().background(ModernBrowseTheme.Drawer).padding(horizontal = 16.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.SpaceBetween, verticalArrangement = Arrangement.spacedBy(4.dp)) {
            val selected = feature.rows.count { !it.preference.hidden }
            Text("$selected ${if (selected == 1) "row" else "rows"} selected", Modifier.align(Alignment.CenterVertically), fontSize = 12.sp, color = ModernBrowseTheme.Muted)
            FlowRow(Modifier.align(Alignment.CenterVertically), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (feature.enrollment != HomeEnrollment.Configured) TextButton(enabled = feature.canEdit, onClick = onSkip) { Text("Skip") }
                Button(enabled = feature.canEdit, onClick = feature.onSave) { Text("Save choices") }
            }
        }
    }
}
