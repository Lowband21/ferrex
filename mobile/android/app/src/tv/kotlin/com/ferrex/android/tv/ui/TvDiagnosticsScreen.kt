package com.ferrex.android.tv.ui

import android.content.ActivityNotFoundException
import android.content.Intent
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.border
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.unit.dp
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import com.ferrex.android.core.diagnostics.AndroidDiagnosticsCore
import com.ferrex.android.core.diagnostics.AndroidDisplayDiagnostics
import com.ferrex.android.core.diagnostics.DiagnosticsActionStatus
import com.ferrex.android.core.diagnostics.DiagnosticsExportShare
import com.ferrex.android.core.diagnostics.DiagnosticsPanelEvent
import com.ferrex.android.core.diagnostics.DiagnosticsPanelReducer
import com.ferrex.android.core.diagnostics.DiagnosticsPanelState
import com.ferrex.android.core.diagnostics.DiagnosticsSnapshot
import com.ferrex.android.core.diagnostics.DiagnosticsSummaryPresenter
import com.ferrex.android.core.diagnostics.DiagnosticsSummaryRow
import com.ferrex.android.tv.ui.foundation.TvActionPanel
import com.ferrex.android.tv.ui.foundation.TvActionPanelAction
import com.ferrex.android.tv.ui.foundation.TvActionRole
import com.ferrex.android.tv.ui.foundation.TvScaffold
import com.ferrex.android.tv.ui.foundation.TvTitle
import com.ferrex.android.tv.ui.foundation.rememberTvFocusRestorer
import com.ferrex.android.ui.components.TheaterPlateDensityRole
import com.ferrex.android.ui.components.TheaterPlateText
import com.ferrex.android.ui.components.TheaterPlateTypographyRole
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theaterplate.FerrexStageSurface
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceTone
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceVariant
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.android.ui.theme.ModernBrowseTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

@Composable
fun TvDiagnosticsScreen(
    diagnostics: AndroidDiagnosticsCore?,
    onBack: () -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val focusRestorer = rememberTvFocusRestorer("diagnostics")
    val exportStatusFocus = remember { FocusRequester() }
    var panelState by remember { mutableStateOf(DiagnosticsPanelState()) }
    var snapshot by remember { mutableStateOf<DiagnosticsSnapshot?>(null) }
    var retainedCrashCount by remember { mutableStateOf(0) }

    fun dispatch(event: DiagnosticsPanelEvent) {
        if (event is DiagnosticsPanelEvent.ExportSucceeded || event is DiagnosticsPanelEvent.ExportFailed) {
            focusRestorer.record(surface = "diagnostics-actions", item = "export")
        }
        panelState = DiagnosticsPanelReducer.reduce(panelState, event)
    }

    fun refreshSummary() {
        scope.launch {
            val refreshed = withContext(Dispatchers.IO) {
                diagnostics?.let {
                    val display = AndroidDisplayDiagnostics.snapshot(context)
                    it.snapshot(display) to it.retainedCrashFiles().size
                }
            }
            snapshot = refreshed?.first
            retainedCrashCount = refreshed?.second ?: 0
        }
    }

    fun exportDiagnostics() {
        if (diagnostics == null) {
            dispatch(DiagnosticsPanelEvent.ExportFailed("Diagnostics are unavailable in this build. Back and recovery exits remain available."))
            return
        }
        val shareTargetAvailable = runCatching {
            Intent(Intent.ACTION_SEND)
                .setType(DiagnosticsExportShare.MIME_TYPE)
                .resolveActivity(context.packageManager) != null
        }.getOrElse { throwable ->
            dispatch(DiagnosticsPanelEvent.ExportFailed(throwable.safeMessage("Could not check for a sharing app. No new report was created. Retry or press Back.")))
            return
        }
        if (!shareTargetAvailable) {
            dispatch(DiagnosticsPanelEvent.ExportFailed("No app can share ZIP files on this TV. Install a sharing app, then retry. No new report was created or shared."))
            return
        }
        scope.launch {
            dispatch(DiagnosticsPanelEvent.ExportStarted)
            val result = runCatching {
                withContext(Dispatchers.IO) {
                    diagnostics.exportBundle(AndroidDisplayDiagnostics.snapshot(context))
                }
            }
            val file = result.getOrElse { throwable ->
                dispatch(DiagnosticsPanelEvent.ExportFailed(throwable.safeMessage("Diagnostics export failed. Retry or go back.")))
                return@launch
            }
            val shareResult = runCatching {
                val sendIntent = DiagnosticsExportShare.shareIntent(context, file)
                context.startActivity(Intent.createChooser(sendIntent, "Share Ferrex diagnostics"))
            }
            shareResult.onSuccess {
                dispatch(DiagnosticsPanelEvent.ExportSucceeded(file.name))
                refreshSummary()
            }.onFailure { throwable ->
                val message = when (throwable) {
                    is ActivityNotFoundException -> "The diagnostics export is saved locally, but no app can share it. Nothing was shared. Retry after installing a sharing app, or press Back."
                    else -> throwable.safeMessage("Diagnostics share failed. Retry or press Back.")
                }
                dispatch(DiagnosticsPanelEvent.ExportFailed(message))
            }
        }
    }

    fun clearDiagnostics() {
        if (diagnostics == null) {
            dispatch(DiagnosticsPanelEvent.ClearFailed("Diagnostics are unavailable in this build. Auth, server, cache, and playback data were not changed."))
            return
        }
        scope.launch {
            dispatch(DiagnosticsPanelEvent.ClearStarted)
            val result = runCatching {
                withContext(Dispatchers.IO) { diagnostics.clearDiagnostics() }
            }
            result.onSuccess {
                dispatch(DiagnosticsPanelEvent.ClearSucceeded)
                refreshSummary()
            }.onFailure { throwable ->
                dispatch(DiagnosticsPanelEvent.ClearFailed(throwable.safeMessage("Diagnostics clear failed. Retry or press Back.")))
            }
        }
    }

    LaunchedEffect(diagnostics) { refreshSummary() }
    BackHandler(onBack = onBack)

    TvScaffold(
        contentMaxWidth = FerrexDesignTokens.Tv.DiagnosticsMaxWidth,
        horizontalPadding = FerrexDesignTokens.Space.ScreenTvHorizontal,
        verticalPadding = FerrexDesignTokens.Space.ScreenTvVertical,
        verticalArrangement = Arrangement.Top,
        scrollable = true,
    ) {
        Text("Diagnostics", style = MaterialTheme.typography.headlineMedium, color = com.ferrex.android.ui.theme.ModernBrowseTheme.Text)
        Spacer(Modifier.height(12.dp))
        Text(
            text = "Export a redacted report or clear local diagnostic logs.",
            style = MaterialTheme.typography.bodyLarge,
            textAlign = TextAlign.Center,
        )
        Spacer(Modifier.height(FerrexDesignTokens.Space.Xxl))
        DiagnosticsActionStatusRow(panelState.exportStatus, focusRequester = exportStatusFocus)
        DiagnosticsActionStatusRow(panelState.clearStatus)
        if (panelState.clearConfirmationVisible) {
            TvActionPanel(
                title = "Clear diagnostics/logs?",
                supportingText = "This clears only local diagnostic logs, retained crash files, and previous diagnostic exports. Sign-in, server, library cache, image cache, and playback state are preserved.",
                actions = listOf(
                    TvActionPanelAction("confirm-clear", "Clear diagnostics", TvActionRole.Destructive, onSelect = { clearDiagnostics() }),
                    TvActionPanelAction("cancel-clear", "Cancel", TvActionRole.Back, onSelect = { dispatch(DiagnosticsPanelEvent.ClearCancelled) }),
                    TvActionPanelAction("back", "Back", TvActionRole.Back, onSelect = onBack),
                ),
                focusRestorer = focusRestorer,
                surfaceKey = "clear-confirmation",
                autoFocus = true,
                buttonMaxWidth = FerrexDesignTokens.Tv.DiagnosticsActionMaxWidth,
            )
        } else {
            val busy = panelState.exportStatus is DiagnosticsActionStatus.Running || panelState.clearStatus is DiagnosticsActionStatus.Running
            TvActionPanel(
                actions = listOf(
                    TvActionPanelAction(
                        key = "export",
                        label = if (panelState.exportStatus is DiagnosticsActionStatus.Running) "Preparing export…" else "Export / Share diagnostics",
                        role = TvActionRole.Primary,
                        enabled = !busy,
                        busy = panelState.exportStatus is DiagnosticsActionStatus.Running,
                        onSelect = { exportDiagnostics() },
                    ),
                    TvActionPanelAction(
                        key = "clear",
                        label = if (panelState.clearStatus is DiagnosticsActionStatus.Running) "Clearing diagnostics…" else "Clear diagnostics/logs",
                        role = TvActionRole.Destructive,
                        enabled = !busy,
                        busy = panelState.clearStatus is DiagnosticsActionStatus.Running,
                        onSelect = { dispatch(DiagnosticsPanelEvent.ClearRequested) },
                    ),
                    TvActionPanelAction("back", "Back", TvActionRole.Back, onSelect = onBack),
                ),
                focusRestorer = focusRestorer,
                surfaceKey = "diagnostics-actions",
                autoFocus = true,
                buttonMaxWidth = FerrexDesignTokens.Tv.DiagnosticsActionMaxWidth,
            )
        }
        if (diagnostics == null) {
            DiagnosticsStatusRow(
                DiagnosticsSummaryRow(
                    label = "Diagnostics unavailable",
                    value = "This build did not provide the diagnostics core. Back and recovery exits remain available.",
                ),
            )
        }
        val currentSnapshot = snapshot
        if (currentSnapshot == null) {
            DiagnosticsStatusRow(
                DiagnosticsSummaryRow(
                    label = "Loading diagnostics summary",
                    value = "Preparing safe local summaries without rendering raw credentials or device identifiers.",
                ),
            )
        } else {
            DiagnosticsSummaryPresenter.rows(currentSnapshot, retainedCrashCount).forEach { row ->
                DiagnosticsStatusRow(row)
            }
        }
        Spacer(Modifier.height(FerrexDesignTokens.Space.Xl))

    }

    LaunchedEffect(panelState.exportStatus) {
        if (panelState.exportStatus != DiagnosticsActionStatus.Idle) {
            // The busy action panel falls back to Back; reveal feedback after its row attaches.
            withFrameNanos { }
            exportStatusFocus.requestFocus()
        }
    }
}

@Composable
private fun DiagnosticsActionStatusRow(
    status: DiagnosticsActionStatus,
    focusRequester: FocusRequester? = null,
) {
    when (status) {
        DiagnosticsActionStatus.Idle -> Unit
        DiagnosticsActionStatus.Running -> DiagnosticsStatusRow(
            DiagnosticsSummaryRow(
                label = "Diagnostics action in progress",
                value = "Please wait. Back remains available if you need to leave this screen.",
            ),
            focusRequester = focusRequester,
        )
        is DiagnosticsActionStatus.Success -> DiagnosticsStatusRow(
            DiagnosticsSummaryRow(label = "Diagnostics updated", value = status.message),
            focusRequester = focusRequester,
        )
        is DiagnosticsActionStatus.Failure -> DiagnosticsStatusRow(
            DiagnosticsSummaryRow(label = "Diagnostics action failed", value = status.message),
            error = true,
            focusRequester = focusRequester,
        )
    }
}

@Composable
private fun DiagnosticsStatusRow(
    row: DiagnosticsSummaryRow,
    error: Boolean = false,
    focusRequester: FocusRequester? = null,
) {
    var focused by remember { mutableStateOf(false) }

    FerrexStageSurface(
        variant = FerrexStageSurfaceVariant.StatusSlab,
        density = FerrexStageDensityFamily.TenFoot,
        tone = if (error) FerrexStageSurfaceTone.Error else FerrexStageSurfaceTone.StaleOffline,
        modifier = Modifier
            .fillMaxWidth()
            .padding(bottom = FerrexDesignTokens.Space.Md)
            .then(if (focusRequester != null) Modifier.focusRequester(focusRequester) else Modifier)
            .onFocusChanged { focused = it.isFocused }
            .border(
                width = FerrexDesignTokens.Focus.TvFocusedBorder,
                color = if (focused) ModernBrowseTheme.Teal else Color.Transparent,
                shape = FerrexDesignTokens.Shapes.Card,
            )
            // Focus brings each read-only summary into the scaffold's scroll viewport.
            .focusable(),
        contentDescription = "${row.label}. ${row.value}",
    ) {
        Column(verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm)) {
            TheaterPlateText(
                text = row.label,
                role = TheaterPlateTypographyRole.StatusTitle,
                densityRole = TheaterPlateDensityRole.Tv1080p,
            )
            TheaterPlateText(
                text = row.value,
                role = TheaterPlateTypographyRole.StatusCopy,
                densityRole = TheaterPlateDensityRole.Tv1080p,
            )
        }
    }
}

private fun Throwable.safeMessage(fallback: String): String = message?.takeIf { it.isNotBlank() } ?: fallback
