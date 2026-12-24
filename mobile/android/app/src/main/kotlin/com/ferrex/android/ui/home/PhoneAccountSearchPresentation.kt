package com.ferrex.android.ui.home

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.unit.dp
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.connection.SignedInSession
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.theaterplate.TheaterPlateAnalyzer
import com.ferrex.android.core.theaterplate.TheaterPlateViewport
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.FerrexStatusTone
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.search.PhoneSearchPresentation
import com.ferrex.android.ui.search.PhoneSearchPanel
import com.ferrex.android.ui.search.phoneSearchNeedsCompactEditing
import com.ferrex.android.ui.search.phoneDiscoveryNeedsCompactRefinement
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceVariant
import com.ferrex.android.ui.theaterplate.TheaterPlateBackdropAdaptation
import com.ferrex.android.ui.theaterplate.TheaterPlateStage
import com.ferrex.android.ui.theaterplate.tokens
import com.ferrex.android.ui.theme.FerrexDesignTokens

@Composable
internal fun SearchDestinationContent(
    contentPadding: PaddingValues,
    presentation: PhoneSearchPresentation,
    connectionStatus: AuthenticatedConnectionUi,
    onRetryConnection: () -> Unit,
    selectedLibraryId: String?,
    onClearSelected: () -> Unit,
    onClearAll: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenAccountServer: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    val analyzer = remember { TheaterPlateAnalyzer() }
    BoxWithConstraints(
        modifier = Modifier
            .fillMaxSize()
            .padding(contentPadding),
    ) {
        val compactEditing = phoneSearchNeedsCompactEditing(maxWidth, maxHeight)
        val compactRefinement = presentation.state.mode == com.ferrex.android.core.search.PhoneSearchMode.Discovery &&
            presentation.state.review?.record?.draft != null && phoneDiscoveryNeedsCompactRefinement(maxWidth, maxHeight)
        val viewport = remember(maxWidth, maxHeight) {
            TheaterPlateViewport.fromLogicalSize(maxWidth.value, maxHeight.value)
        }
        val density = remember(viewport) { FerrexStageDensityFamily.forViewport(viewport) }
        val searchFreshness = LibraryFreshness.Empty
        val stageContext = remember(viewport, connectionStatus.online) {
            homeStageSourceContext(viewport, connectionStatus, searchFreshness)
        }
        val stageAnalysis = remember(analyzer, stageContext) { analyzer.analyzeMissingBackdrop(stageContext) }
        val adaptation = remember(connectionStatus.online) {
            if (!connectionStatus.online) {
                TheaterPlateBackdropAdaptation.StaleOffline
            } else {
                TheaterPlateBackdropAdaptation.MissingBackdrop
            }
        }

        TheaterPlateStage(
            analysis = stageAnalysis,
            adaptation = adaptation,
            density = density,
            modifier = Modifier
                .fillMaxSize()
                .testTag(FerrexQaTags.Phone.Search),
            contentDescription = "Search",
            showStateLabel = false,
            contentPadding = if (compactEditing || compactRefinement) PaddingValues(horizontal = density.tokens().outerPaddingHorizontal) else null,
        ) {
            PhoneSearchPanel(
                presentation = presentation,
                onOpenDiagnostics = onOpenDiagnostics,
                selectedLibraryId = selectedLibraryId,
                onClearSelectedCache = onClearSelected,
                onClearAllCache = onClearAll,
                onChangeServer = onChangeServer,
                onResetConnection = onResetConnection,
                density = density,
                compactEditing = compactEditing,
                compactRefinement = compactRefinement,
                leadingContent = {
                    if (connectionStatus.visible) {
                        item(key = "search:connection", contentType = "status") {
                            HomeStageStatusBand(
                                title = connectionStatus.title,
                                body = connectionStatus.message,
                                density = density,
                                tone = if (connectionStatus.retryEnabled) FerrexStatusTone.Retry else FerrexStatusTone.StaleOffline,
                                action = if (connectionStatus.retryEnabled) {
                                    HomeStageAction(
                                        label = connectionStatus.retryLabel,
                                        role = FerrexActionRole.Retry,
                                        onClick = onRetryConnection,
                                    )
                                } else {
                                    null
                                },
                            )
                        }
                    }
                },
                trailingContent = {
                    if (connectionStatus.visible) item(key = "search:account", contentType = "recovery") {
                        StateCard(
                            title = "Account and server recovery",
                            body = "Sign out, change server, reset connection, diagnostics, and cache repair stay available without wiping app data.",
                            density = density,
                            variant = FerrexStageSurfaceVariant.ControlShelf,
                            action = "Open Account" to onOpenAccountServer,
                            actionRole = FerrexActionRole.Secondary,
                        )
                    }
                },
            )
        }
    }
}

@Composable
internal fun AccountServerDestinationContent(
    libraryBinding: com.ferrex.android.core.browse.LibraryIndexBinding? = null,
    libraryTransport: com.ferrex.android.core.browse.LibraryIndexTransport? = null,
    refreshAccess: () -> Unit = {},
    adminTransport: com.ferrex.android.core.admin.AdminTransport? = null,
    onOpenTvAuthorization: (() -> Unit)? = null,
    contentPadding: PaddingValues,
    state: SignedInSession,
    connectionStatus: AuthenticatedConnectionUi,
    freshness: LibraryFreshness,
    selectedLibraryId: String?,
    onRetryConnection: () -> Unit,
    onRetryLibrary: () -> Unit,
    onClearSelected: () -> Unit,
    onSignOut: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    if (adminTransport != null) {
        com.ferrex.android.ui.admin.PhoneAccountWorkspace(state, adminTransport, contentPadding,
            onSignOut, onChangeServer, onResetConnection, onRetryConnection, onRetryLibrary,
            onClearSelected, selectedLibraryId, onOpenDiagnostics, onOpenTvAuthorization,
            connectionStatus, freshness, libraryBinding, libraryTransport, refreshAccess)
    } else {
        Column(Modifier.fillMaxSize().padding(contentPadding).padding(20.dp)) {
            Text("Account", style = MaterialTheme.typography.headlineMedium)
            Text("Account services are unavailable. Reopen the app to reconnect.")
            FerrexActionButton("Retry connection", onRetryConnection)
        }
    }
}

@Composable
internal fun DestinationHeader(
    title: String,
    body: String,
) {
    Column(verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm)) {
        Text(
            text = title,
            style = MaterialTheme.typography.headlineMedium,
            color = MaterialTheme.colorScheme.primary,
        )
        Text(body, style = MaterialTheme.typography.bodyLarge)
    }
}

internal fun PhoneShellDestination.navIcon(): String = when (this) {
    PhoneShellDestination.Home -> "H"
    PhoneShellDestination.Libraries -> "L"
    PhoneShellDestination.Search -> "S"
    PhoneShellDestination.Collections -> "C"
    PhoneShellDestination.Channels -> "CH"
    PhoneShellDestination.AccountServer -> "A"
}

internal fun phoneHomeSignedInLine(
    displayName: String?,
    username: String,
    connectionTitle: String,
    serverUrl: String,
): String = "Signed in as ${displayName?.takeIf { it.isNotBlank() } ?: username} • $connectionTitle • $serverUrl"
