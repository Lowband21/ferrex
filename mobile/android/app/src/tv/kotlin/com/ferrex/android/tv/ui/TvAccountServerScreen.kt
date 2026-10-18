package com.ferrex.android.tv.ui

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import com.ferrex.android.tv.ui.foundation.*
import com.ferrex.android.ui.theme.FerrexDesignTokens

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
    var toolsVisible by rememberSaveable { mutableStateOf(false) }
    val focusRestorer = rememberTvFocusRestorer("account-server")
    val accountScroll = rememberScrollState()
    val toolsScroll = rememberScrollState()
    val goBack = { if (toolsVisible) toolsVisible = false else onBack() }

    BackHandler(onBack = goBack)
    TvFullScreenSurface(contentPadding = contentPadding) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(if (toolsVisible) toolsScroll else accountScroll)
                .padding(FerrexDesignTokens.Space.Sm),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            if (toolsVisible) {
                TvActionPanel(
                    title = "Connection tools",
                    supportingText = "Retry the connection or refresh library data. Clear caches or reset the connection when troubleshooting.",
                    actions = listOf(
                        TvActionPanelAction("retry-connection", "Retry connection", TvActionRole.Retry, onSelect = onRetryConnection),
                        TvActionPanelAction("retry-library", "Retry library", TvActionRole.Retry, onSelect = onRetryLibrary),
                        TvActionPanelAction("clear-selected", "Clear selected cache", TvActionRole.Cache, onSelect = onClearSelected),
                        TvActionPanelAction("clear-all", "Clear all cache", TvActionRole.Cache, onSelect = onClearAll),
                        TvActionPanelAction("reset", "Reset connection", TvActionRole.Recovery, onSelect = onResetConnection),
                        TvActionPanelAction("back", "Back", TvActionRole.Back, onSelect = goBack),
                    ),
                    focusRestorer = focusRestorer,
                    surfaceKey = "connection-tools",
                    presentation = TvControlPresentation.Compact,
                )
            } else {
                TvActionPanel(
                    supportingText = if (requiresPinSetup) "Connection: $connectionLabel · Password sign-in is active. PIN sign-in is not set up for this TV." else "Connection: $connectionLabel",
                    actions = listOf(
                        TvActionPanelAction("diagnostics", "Diagnostics", TvActionRole.SettingsExit, onSelect = onDiagnostics),
                        TvActionPanelAction("server", "Change server", TvActionRole.SettingsExit, onSelect = onChangeServer),
                        TvActionPanelAction("signout", "Sign out", TvActionRole.SettingsExit, onSelect = onSignOut),
                        TvActionPanelAction("tools", "Connection tools", TvActionRole.Recovery, onSelect = { toolsVisible = true }),
                        TvActionPanelAction("back", "Back", TvActionRole.Back, onSelect = onBack),
                    ),
                    focusRestorer = focusRestorer,
                    surfaceKey = "account-actions",
                    presentation = TvControlPresentation.Compact,
                )
            }
        }
    }
}
