package com.ferrex.android.tv.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.ferrex.android.tv.ui.foundation.*

@Composable
internal fun TvAccountServerScreen(
    contentPadding: PaddingValues,
    connectionLabel: String,
    onRetryConnection: () -> Unit,
    onRetryLibrary: () -> Unit,
    onClearSelected: () -> Unit,
    onClearAll: () -> Unit,
    onSignOut: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onDiagnostics: () -> Unit,
    onBack: () -> Unit,
    requiresPinSetup: Boolean = false,
) {
    BackHandler(onBack = onBack)
    TvFullScreenSurface(contentPadding = contentPadding) {
        TvActionPanel(listOf(
            TvActionPanelAction("retry-connection", "Retry connection", TvActionRole.Retry, onSelect = onRetryConnection),
            TvActionPanelAction("retry-library", "Retry library", TvActionRole.Retry, onSelect = onRetryLibrary),
            TvActionPanelAction("clear-selected", "Clear selected cache", TvActionRole.Cache, onSelect = onClearSelected),
            TvActionPanelAction("clear-all", "Clear all cache", TvActionRole.Cache, onSelect = onClearAll),
            TvActionPanelAction("server", "Change server", TvActionRole.SettingsExit, onSelect = onChangeServer),
            TvActionPanelAction("reset", "Reset connection", TvActionRole.Recovery, onSelect = onResetConnection),
            TvActionPanelAction("diagnostics", "Diagnostics", TvActionRole.Recovery, onSelect = onDiagnostics),
            TvActionPanelAction("signout", "Sign out", TvActionRole.SettingsExit, onSelect = onSignOut),
            TvActionPanelAction("back", "Back", TvActionRole.Back, onSelect = onBack),
        ), supportingText = if (requiresPinSetup) "$connectionLabel · Password sign-in is active. PIN sign-in is not set up for this TV." else connectionLabel, presentation = TvControlPresentation.Compact)
    }
}
