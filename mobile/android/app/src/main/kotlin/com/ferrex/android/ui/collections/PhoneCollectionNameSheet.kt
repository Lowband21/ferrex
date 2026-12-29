package com.ferrex.android.ui.collections

import com.ferrex.android.ui.components.FerrexFeedbackHost
import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import com.ferrex.android.ui.components.FerrexFieldGuidance
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.theme.ModernBrowseTheme
import com.ferrex.android.ui.components.FerrexDialogSystemBars

/** Approved naming sheet A: one controlled name, no second results preview. */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
internal fun PhoneCollectionNameSheet(
    heading: String,
    title: String,
    error: String?,
    canEdit: Boolean,
    canConfirm: Boolean,
    message: String?,
    confirmLabel: String,
    onChange: (String) -> Unit,
    onConfirm: () -> Unit,
    onCancel: () -> Unit,
    recoveryContent: (@Composable () -> Unit)? = null,
    canCancel: Boolean = true,
    visitId: String? = null,
) {
    // Keep caret/selection outside the bottom sheet's adaptive dialog content.
    val input = rememberPhoneCollectionNameInput(visitId, title, canEdit, onChange)
    // A recreated sheet has a new Window. Carry the caller's already-visible IME
    // into the outer measurement so its anchors use the available viewport.
    val callerIme = WindowInsets.ime
    ModalBottomSheet(onDismissRequest = { if (canCancel) onCancel() },
        modifier = Modifier.windowInsetsPadding(callerIme),
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true, confirmValueChange = { it != SheetValue.Hidden || canCancel }),
        containerColor = ModernBrowseTheme.Drawer, contentColor = ModernBrowseTheme.Text) {
        FerrexDialogSystemBars()
        FerrexFeedbackHost {
            Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp).testTag("phone-collection-name-sheet"),
                verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(heading, style = MaterialTheme.typography.titleLarge)
                    OutlinedTextField(input.value, input.change, enabled = canEdit, label = { Text("Collection name") }, singleLine = true,
                        isError = error != null, modifier = Modifier.fillMaxWidth())
                    FerrexFieldGuidance(error)
                    message?.let { FerrexFeedback(it, kind = if (canEdit) FeedbackKind.WarningToast else FeedbackKind.Toast) }
                    recoveryContent?.invoke()
                }
                FlowRow(Modifier.fillMaxWidth().padding(bottom = 16.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    TextButton(onClick = onCancel, enabled = canCancel) { Text("Cancel") }
                    Button(enabled = canConfirm, onClick = onConfirm) { Text(confirmLabel) }
                }
            }
        }
    }
}
