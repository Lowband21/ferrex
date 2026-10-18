package com.ferrex.android.tv.ui

import android.content.ActivityNotFoundException
import android.content.Intent
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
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
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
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

internal enum class TvDiagnosticsExportPhase { Idle, Preparing, ReportSaved, SharingRequested, SharingReturned, Failed }

internal data class TvDiagnosticsExportState(
    val phase: TvDiagnosticsExportPhase = TvDiagnosticsExportPhase.Idle,
    val fileName: String = "",
    val error: String = "",
) {
    val status: DiagnosticsActionStatus
        get() {
            val saved = "Report saved on this TV: $fileName."
            return when (phase) {
                TvDiagnosticsExportPhase.Idle -> DiagnosticsActionStatus.Idle
                TvDiagnosticsExportPhase.Preparing -> DiagnosticsActionStatus.Running
                TvDiagnosticsExportPhase.ReportSaved -> DiagnosticsActionStatus.Success(saved)
                TvDiagnosticsExportPhase.SharingRequested -> DiagnosticsActionStatus.Success("$saved Android sharing requested. Delivery is not confirmed.")
                TvDiagnosticsExportPhase.SharingReturned -> DiagnosticsActionStatus.Success("$saved Android sharing returned. Delivery is not confirmed.")
                TvDiagnosticsExportPhase.Failed -> DiagnosticsActionStatus.Failure(
                    listOfNotNull(saved.takeIf { fileName.isNotBlank() }, error).joinToString(" "),
                )
            }
        }

    // ACTION_SEND result codes do not establish delivery to another device or service.
    fun sharingReturned(): TvDiagnosticsExportState =
        if (phase == TvDiagnosticsExportPhase.SharingRequested) copy(phase = TvDiagnosticsExportPhase.SharingReturned) else this
}

internal val TvDiagnosticsExportSaver = listSaver<TvDiagnosticsExportState, String>(
    save = { listOf(it.phase.name, it.fileName, it.error) },
    restore = { saved ->
        val phase = saved.getOrNull(0)?.let { value -> TvDiagnosticsExportPhase.entries.find { it.name == value } }
        if (phase == TvDiagnosticsExportPhase.Preparing) {
            // The screen's preparation coroutine does not survive recreation.
            TvDiagnosticsExportState(TvDiagnosticsExportPhase.Failed, error = "Report preparation was interrupted. Retry or press Back.")
        } else {
            TvDiagnosticsExportState(phase ?: TvDiagnosticsExportPhase.Idle, saved.getOrElse(1) { "" }, saved.getOrElse(2) { "" })
        }
    },
)

internal fun tvDiagnosticsShareChooser(sendIntent: Intent): Intent =
    Intent.createChooser(sendIntent, "Share Ferrex diagnostics").apply {
        // A TV can advertise a single handler that cannot actually share files.
        // Keep the user in control rather than silently forwarding to that handler.
        putExtra(Intent.EXTRA_AUTO_LAUNCH_SINGLE_CHOICE, false)
    }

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
    var exportState by rememberSaveable(stateSaver = TvDiagnosticsExportSaver) { mutableStateOf(TvDiagnosticsExportState()) }
    var snapshot by remember { mutableStateOf<DiagnosticsSnapshot?>(null) }
    var retainedCrashCount by remember { mutableStateOf(0) }

    fun dispatch(event: DiagnosticsPanelEvent) {
        panelState = DiagnosticsPanelReducer.reduce(panelState, event)
    }

    fun updateExport(state: TvDiagnosticsExportState) {
        if (state.phase != TvDiagnosticsExportPhase.Idle && state.phase != TvDiagnosticsExportPhase.Preparing) {
            focusRestorer.record(surface = "diagnostics-actions", item = "export")
        }
        exportState = state
    }

    val shareLauncher = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        updateExport(exportState.sharingReturned())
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
            updateExport(TvDiagnosticsExportState(TvDiagnosticsExportPhase.Failed, error = "Diagnostics are unavailable in this build. Back and recovery exits remain available."))
            return
        }
        val shareTargetAvailable = runCatching {
            Intent(Intent.ACTION_SEND)
                .setType(DiagnosticsExportShare.MIME_TYPE)
                .resolveActivity(context.packageManager) != null
        }.getOrElse { throwable ->
            updateExport(TvDiagnosticsExportState(TvDiagnosticsExportPhase.Failed, error = throwable.safeMessage("Could not check for a sharing app. No new report was created. Retry or press Back.")))
            return
        }
        if (!shareTargetAvailable) {
            updateExport(TvDiagnosticsExportState(TvDiagnosticsExportPhase.Failed, error = "No app can share ZIP files on this TV. Install a sharing app, then retry. No new report was created or shared."))
            return
        }
        scope.launch {
            updateExport(TvDiagnosticsExportState(TvDiagnosticsExportPhase.Preparing))
            val result = runCatching {
                withContext(Dispatchers.IO) {
                    diagnostics.exportBundle(AndroidDisplayDiagnostics.snapshot(context))
                }
            }
            val file = result.getOrElse { throwable ->
                updateExport(TvDiagnosticsExportState(TvDiagnosticsExportPhase.Failed, error = throwable.safeMessage("Diagnostics export failed. Retry or go back.")))
                return@launch
            }
            updateExport(TvDiagnosticsExportState(TvDiagnosticsExportPhase.ReportSaved, fileName = file.name))
            refreshSummary()
            val shareResult = runCatching {
                val sendIntent = DiagnosticsExportShare.shareIntent(context, file)
                val chooser = tvDiagnosticsShareChooser(sendIntent)
                updateExport(exportState.copy(phase = TvDiagnosticsExportPhase.SharingRequested))
                shareLauncher.launch(chooser)
            }
            shareResult.onFailure { throwable ->
                val message = when (throwable) {
                    is ActivityNotFoundException -> "Android sharing could not open. Install a sharing app, then retry, or press Back."
                    else -> "Android sharing could not open. Retry or press Back."
                }
                updateExport(exportState.copy(phase = TvDiagnosticsExportPhase.Failed, error = message))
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
                updateExport(TvDiagnosticsExportState())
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
        DiagnosticsActionStatusRow(exportState.status, focusRequester = exportStatusFocus)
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
            val exportRunning = exportState.phase == TvDiagnosticsExportPhase.Preparing
            val busy = exportRunning || panelState.clearStatus is DiagnosticsActionStatus.Running
            TvActionPanel(
                actions = listOf(
                    TvActionPanelAction(
                        key = "export",
                        label = if (exportRunning) "Preparing export…" else "Export / Share diagnostics",
                        role = TvActionRole.Primary,
                        enabled = !busy,
                        busy = exportRunning,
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

    LaunchedEffect(exportState) {
        if (exportState.phase != TvDiagnosticsExportPhase.Idle) {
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
