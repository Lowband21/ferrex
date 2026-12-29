package com.ferrex.android.ui.collections

import androidx.compose.foundation.layout.*
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ferrex.android.core.appearance.SelectedBackgroundHost
import com.ferrex.android.core.appearance.pageGround
import com.ferrex.android.ui.home.*
import com.ferrex.android.ui.search.PhoneSearchPanel
import com.ferrex.android.ui.search.PhoneSearchPresentation
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.theme.ModernBrowseTypography

/** Approved Home B and naming A use existing full-screen/modal primitives and Root owners. */
@Composable
internal fun PhoneApprovedAuthoringDialogs(
    feature: PhoneApprovedAuthoringBinding,
    search: PhoneSearchPresentation,
    onOpenCollections: () -> Unit,
    recoveryContent: (@Composable () -> Unit)? = null,
    channels: PhoneHomeChannelManagementActions? = null,
    channelSelection: PhoneHomeChannelSelectionBinding? = null,
    homeMessage: String? = null,
) {
    val mainVisible by rememberUpdatedState(channelSelection == null && feature.home != null && feature.name == null && !feature.adding)
    if (feature.home != null) PhoneBrowseEditorDialog(onDismissRequest = channelSelection?.onBack ?: feature.home.onCancel) {
        ModernBrowseTypography { SelectedBackgroundHost(enabled = true) {
            Box(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing)) {
                if (channelSelection != null) PhoneHomeChannelSelectionScreen(channelSelection)
                else PhoneHomeManagementScreen(feature.home.let { original -> original.copy(
                    canEdit = original.canEdit && mainVisible, message = original.message ?: homeMessage,
                    onHidden = { key, hidden -> if (mainVisible) original.onHidden(key, hidden) },
                    onPinned = { key, pinned -> if (mainVisible) original.onPinned(key, pinned) },
                    onMove = { key, delta -> if (mainVisible) original.onMove(key, delta) },
                    onSave = { if (mainVisible) original.onSave() }, onCancel = { if (mainVisible) original.onCancel() }) }, feature.choosingHome,
                    onChooseRows = { if (mainVisible) feature.chooseHomeRows() }, onSkip = { if (mainVisible) feature.skipHome() },
                    onOpenCollections = { if (mainVisible) onOpenCollections() }, onCopyName = { if (mainVisible) feature.copyHomeRow(it) },
                    canChangeCollectionRows = feature.canChangeHomeCollectionRows,
                    onAddCollection = { if (mainVisible) feature.addHomeCollection(onOpenCollections) },
                    onRemoveCollection = { if (mainVisible) feature.removeHomeCollection(it) },
                    needsReload = feature.homeNeedsReload, onReload = { if (mainVisible) feature.reloadHome() }, recovery = feature.homeRecovery,
                    channels = channels?.let { original -> original.copy(canEdit = original.canEdit && mainVisible,
                        onChoose = { if (mainVisible) original.onChoose() },
                        onRemove = original.onRemove?.let { remove -> ({ if (mainVisible) remove() }) }) })
            }
        } }
    }
    if (feature.adding) PhoneBrowseEditorDialog(onDismissRequest = feature.cancelAdd) {
        ModernBrowseTypography { SelectedBackgroundHost(enabled = true) {
            Surface(Modifier.fillMaxSize(), color = pageGround(), contentColor = ModernBrowseTheme.Text) {
                Column(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing)) {
                    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                        TextButton(onClick = feature.cancelAdd) { Text("Back") }
                        Text("Add titles", modifier = Modifier.padding(vertical = 14.dp))
                    }
                    PhoneSearchPanel(search, Modifier.weight(1f), rowActionLabel = "Add")
                }
            }
        } }
    }
    feature.name?.let { name ->
        ModernBrowseTypography {
            PhoneCollectionNameSheet(name.heading, name.title, name.error, name.canEdit, name.canConfirm, name.message,
                name.confirmLabel, name.change, name.confirm, name.cancel,
                recoveryContent = { PhoneHomeRecoveryContext(feature.homeRecovery); recoveryContent?.invoke() }, canCancel = name.canCancel,
                visitId = name.visitId)
        }
    }
}
