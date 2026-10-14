package com.ferrex.android.ui.collections

import androidx.compose.foundation.layout.*
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.home.*
import com.ferrex.android.ui.search.PhoneSearchPanel
import com.ferrex.android.ui.search.PhoneSearchPresentation
import com.ferrex.android.ui.theme.ModernBrowseTypography

/** Approved Home B and naming A use existing full-screen/modal primitives and Root owners. */
@Composable
internal fun PhoneApprovedAuthoringDialogs(
    feature: PhoneApprovedAuthoringBinding,
    search: PhoneSearchPresentation,
    onOpenCollections: () -> Unit,
    recoveryContent: (@Composable () -> Unit)? = null,
) {
    if (feature.home != null) PhoneBrowseEditorDialog(onDismissRequest = feature.closeHome) {
        ModernBrowseTypography {
            Box(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing)) {
                PhoneHomeManagementScreen(feature.home, feature.choosingHome,
                    onChooseRows = feature.chooseHomeRows, onSkip = feature.skipHome,
                    onOpenCollections = onOpenCollections, onCopyName = feature.copyHomeRow,
                    canChangeCollectionRows = feature.canChangeHomeCollectionRows,
                    onAddCollection = { feature.addHomeCollection(onOpenCollections) }, onRemoveCollection = feature.removeHomeCollection,
                    needsReload = feature.homeNeedsReload, onReload = feature.reloadHome, recovery = feature.homeRecovery)
            }
        }
    }
    if (feature.adding) PhoneBrowseEditorDialog(onDismissRequest = feature.cancelAdd) {
        ModernBrowseTypography {
            Column(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing)) {
                Row(Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                    TextButton(onClick = feature.cancelAdd) { Text("Back") }
                    Text("Add titles", modifier = Modifier.padding(vertical = 14.dp))
                }
                PhoneSearchPanel(search, Modifier.weight(1f), rowActionLabel = "Add", showDiscovery = false)
            }
        }
    }
    feature.name?.let { name ->
        ModernBrowseTypography {
            PhoneCollectionNameSheet(name.heading, name.title, name.error, name.canEdit, name.canConfirm, name.message,
                name.confirmLabel, name.change, name.confirm, name.cancel,
                recoveryContent = { PhoneHomeRecoveryContext(feature.homeRecovery); recoveryContent?.invoke() }, canCancel = name.canCancel)
        }
    }
}
