package com.ferrex.android.ui.home

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import com.ferrex.android.core.auth.AuthConnectionHealth
import com.ferrex.android.core.auth.AuthenticatedConnectionUi
import com.ferrex.android.core.auth.NoWipeRecoveryActionKind
import com.ferrex.android.core.auth.SessionState
import com.ferrex.android.core.auth.noWipeRecoveryActions
import com.ferrex.android.core.browse.PhoneShellDestination
import com.ferrex.android.core.image.FerrexImagePipeline
import com.ferrex.android.core.image.ImageRepository
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.ServerCacheScope
import com.ferrex.android.core.search.MediaSearchRepository
import com.ferrex.android.core.search.SearchDetailTarget
import com.ferrex.android.core.search.SearchMediaFilters
import com.ferrex.android.core.theaterplate.TheaterPlateAnalyzer
import com.ferrex.android.core.theaterplate.TheaterPlateViewport
import com.ferrex.android.ui.components.FerrexActionButton
import com.ferrex.android.ui.components.FerrexActionRole
import com.ferrex.android.ui.components.FerrexStatusTone
import com.ferrex.android.ui.qa.FerrexQaTags
import com.ferrex.android.ui.search.PhoneSearchPanel
import com.ferrex.android.ui.search.PhoneSearchResultTabs
import com.ferrex.android.ui.theaterplate.FerrexStageDensityFamily
import com.ferrex.android.ui.theaterplate.FerrexStageSurfaceVariant
import com.ferrex.android.ui.theaterplate.TheaterPlateBackdropAdaptation
import com.ferrex.android.ui.theaterplate.TheaterPlateStage
import com.ferrex.android.ui.theaterplate.tokens
import com.ferrex.android.ui.theme.FerrexDesignTokens

@Composable
internal fun SearchDestinationContent(
    contentPadding: PaddingValues,
    scope: ServerCacheScope,
    searchRepository: MediaSearchRepository?,
    imageRepository: ImageRepository?,
    imagePipeline: FerrexImagePipeline?,
    connectionStatus: AuthenticatedConnectionUi,
    onOpenResult: (SearchDetailTarget) -> Unit,
    onRetryConnection: () -> Unit,
    selectedLibraryId: String?,
    onClearSelected: () -> Unit,
    onClearAll: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenAccountServer: () -> Unit,
    onOpenDiagnostics: () -> Unit,
    searchFilters: SearchMediaFilters = SearchMediaFilters(),
    resultTabs: PhoneSearchResultTabs? = null,
    query: String? = null,
    onQueryChange: ((String) -> Unit)? = null,
) {
    val analyzer = remember { TheaterPlateAnalyzer() }
    BoxWithConstraints(
        modifier = Modifier
            .fillMaxSize()
            .padding(contentPadding),
    ) {
        val viewport = remember(maxWidth, maxHeight) {
            TheaterPlateViewport.fromLogicalSize(maxWidth.value, maxHeight.value)
        }
        val density = remember(viewport) { FerrexStageDensityFamily.forViewport(viewport) }
        val searchFreshness = LibraryFreshness.Empty
        val stageContext = remember(viewport, connectionStatus.health) {
            homeStageSourceContext(viewport, connectionStatus, searchFreshness)
        }
        val stageAnalysis = remember(analyzer, stageContext) { analyzer.analyzeMissingBackdrop(stageContext) }
        val adaptation = remember(connectionStatus.health) {
            if (connectionStatus.health != AuthConnectionHealth.Online) {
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
            contentDescription = "Phone Search Theater Plate stage with query, retry, cache-miss, diagnostics, and open-result actions",
        ) {
            LazyColumn(
                modifier = Modifier.fillMaxSize(),
                verticalArrangement = Arrangement.spacedBy(density.tokens().contentGap),
            ) {
                if (connectionStatus.visible) {
                    item {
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
                item {
                    PhoneSearchPanel(
                        scope = scope,
                        searchRepository = searchRepository,
                        imageRepository = imageRepository,
                        imagePipeline = imagePipeline,
                        onOpenResult = onOpenResult,
                        onOpenDiagnostics = onOpenDiagnostics,
                        selectedLibraryId = null,
                        recoveryLibraryId = selectedLibraryId,
                        onClearSelectedCache = onClearSelected,
                        onClearAllCache = onClearAll,
                        onChangeServer = onChangeServer,
                        onResetConnection = onResetConnection,
                        density = density,
                        searchFilters = searchFilters,
                        resultTabs = resultTabs,
                        query = query,
                        onQueryChange = onQueryChange,
                    )
                }
                item {
                    StateCard(
                        title = "Account and server recovery",
                        body = "Sign out, change server, reset connection, diagnostics, and cache repair stay available without wiping app data.",
                        density = density,
                        variant = FerrexStageSurfaceVariant.ControlShelf,
                        action = "Open Account" to onOpenAccountServer,
                        actionRole = FerrexActionRole.Secondary,
                    )
                }
            }
        }
    }
}

@Composable
internal fun AccountServerDestinationContent(
    contentPadding: PaddingValues,
    state: SessionState.Authenticated,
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
    LazyColumn(
        modifier = Modifier
            .fillMaxSize()
            .testTag(FerrexQaTags.Phone.AccountServer)
            .padding(contentPadding)
            .padding(horizontal = FerrexDesignTokens.Space.ScreenPhoneHorizontal, vertical = FerrexDesignTokens.Space.ScreenPhoneVertical),
        verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Xxl),
    ) {
        item {
            DestinationHeader(
                title = "Account & Server",
                body = "No-wipe recovery exits stay in one place: sign out, change server, retry, reset connection, diagnostics, and cache repair.",
            )
        }
        item {
            AccountSummaryCard(
                state = state,
                connectionStatus = connectionStatus,
                onRetryConnection = onRetryConnection,
                onSignOut = onSignOut,
                onChangeServer = onChangeServer,
                onResetConnection = onResetConnection,
                onOpenDiagnostics = onOpenDiagnostics,
            )
        }
        item {
            LibraryRecoveryPanel(
                freshness = freshness,
                selectedLibraryId = selectedLibraryId,
                density = FerrexStageDensityFamily.Standard,
                onRetry = onRetryLibrary,
                onClearSelected = onClearSelected,
                onChangeServer = onChangeServer,
                onResetConnection = onResetConnection,
                onOpenDiagnostics = onOpenDiagnostics,
            )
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

@Composable
internal fun AccountSummaryCard(
    state: SessionState.Authenticated,
    connectionStatus: AuthenticatedConnectionUi,
    onRetryConnection: () -> Unit,
    onSignOut: () -> Unit,
    onChangeServer: () -> Unit,
    onResetConnection: () -> Unit,
    onOpenDiagnostics: () -> Unit,
) {
    val recoveryActions = noWipeRecoveryActions(includeCacheClear = false).associateBy { it.kind }
    val retryAction = recoveryActions.getValue(NoWipeRecoveryActionKind.Retry)
    val signOutAction = recoveryActions.getValue(NoWipeRecoveryActionKind.SignOut)
    val changeServerAction = recoveryActions.getValue(NoWipeRecoveryActionKind.ChangeServer)
    val resetConnectionAction = recoveryActions.getValue(NoWipeRecoveryActionKind.ResetConnection)
    val diagnosticsAction = recoveryActions.getValue(NoWipeRecoveryActionKind.Diagnostics)
    Column(
        modifier = Modifier.testTag(FerrexQaTags.Phone.AccountSummary),
        verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Md),
    ) {
        StateCard(
            title = "Signed in as ${state.user.displayName ?: state.user.username}",
            body = "Server: ${state.serverUrl}. ${if (connectionStatus.visible) connectionStatus.message else "Connection is online; recovery actions remain available."}",
            tone = if (connectionStatus.visible) FerrexStatusTone.StaleOffline else FerrexStatusTone.Secondary,
        )
        if (connectionStatus.visible) {
            FerrexActionButton(
                label = connectionStatus.retryLabel,
                subtitle = retryAction.subtitle,
                role = FerrexActionRole.Retry,
                enabled = connectionStatus.retryEnabled,
                onClick = onRetryConnection,
                modifier = Modifier.fillMaxWidth(),
            )
        }
        Row(horizontalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Sm)) {
            FerrexActionButton(
                label = changeServerAction.label,
                subtitle = changeServerAction.subtitle,
                role = FerrexActionRole.Secondary,
                onClick = onChangeServer,
                modifier = Modifier.weight(1f),
            )
            FerrexActionButton(
                label = signOutAction.label,
                subtitle = signOutAction.subtitle,
                role = FerrexActionRole.Secondary,
                onClick = onSignOut,
                modifier = Modifier.weight(1f),
            )
        }
        FerrexActionButton(
            label = resetConnectionAction.label,
            subtitle = resetConnectionAction.subtitle,
            role = FerrexActionRole.DestructiveReset,
            onClick = onResetConnection,
            modifier = Modifier.fillMaxWidth(),
        )
        FerrexActionButton(
            label = diagnosticsAction.label,
            subtitle = diagnosticsAction.subtitle,
            role = FerrexActionRole.Secondary,
            onClick = onOpenDiagnostics,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

internal fun PhoneShellDestination.navIcon(): String = when (this) {
    PhoneShellDestination.Home -> "H"
    PhoneShellDestination.Libraries -> "L"
    PhoneShellDestination.Search -> "S"
    PhoneShellDestination.Collections -> "C"
    PhoneShellDestination.AccountServer -> "A"
}

internal fun phoneHomeSignedInLine(
    displayName: String?,
    username: String,
    connectionTitle: String,
    serverUrl: String,
): String = "Signed in as ${displayName?.takeIf { it.isNotBlank() } ?: username} • $connectionTitle • $serverUrl"
