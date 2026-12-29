package com.ferrex.android.tv.ui

import com.ferrex.android.ui.components.FerrexFeedback
import com.ferrex.android.ui.components.FeedbackKind
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import com.ferrex.android.tv.ui.foundation.*
import androidx.lifecycle.ViewModel
import com.ferrex.android.core.library.CacheClearReadback
import com.ferrex.android.core.library.LibraryFreshness
import com.ferrex.android.core.library.LibraryRepositoryState
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

private const val AccountFocusScreen = "account-server"
private const val AccountActionsSurface = "account-actions"
private const val ConnectionToolsSurface = "connection-tools"

internal enum class TvAccountCacheAction { Refresh, ClearSelected, ClearAll }
internal enum class TvAccountCachePhase { Pending, Completed, Partial, Failed, Unavailable, Interrupted }
internal data class TvAccountCacheOutcome(val phase: TvAccountCachePhase, val message: String)
internal data class TvAccountCacheStatus(val action: TvAccountCacheAction, val outcome: TvAccountCacheOutcome,
    val retained: Boolean = false) {
    val pending: Boolean get() = outcome.phase == TvAccountCachePhase.Pending
    val message: String get() = (if (retained && outcome.phase != TvAccountCachePhase.Interrupted) "Last action · " else "") + when (outcome.phase) {
        TvAccountCachePhase.Pending, TvAccountCachePhase.Completed -> outcome.message
        TvAccountCachePhase.Partial -> "Needs attention · ${outcome.message}"
        TvAccountCachePhase.Failed -> "Action failed · ${outcome.message.ifBlank { "Check library status and try again." }}"
        TvAccountCachePhase.Unavailable -> "Unavailable · ${outcome.message}"
        TvAccountCachePhase.Interrupted -> outcome.message
    }
}
internal data class TvAccountCacheContext(
    val scope: ServerCacheScope,
    val sessionKey: String,
    val tab: String,
    val libraryId: String?,
    val libraryName: String?,
    val visit: Any,
) {
    fun matches(other: TvAccountCacheContext?, action: TvAccountCacheAction): Boolean = other != null &&
        visit == other.visit && sameConfigurationTarget(other, action)

    fun sameConfigurationTarget(other: TvAccountCacheContext?, action: TvAccountCacheAction): Boolean = other != null &&
        scope == other.scope && sessionKey == other.sessionKey && tab == other.tab &&
        // All-cache targets the server/account. Its own clear evicts the selected
        // library metadata; that expected projection change is not another target.
        (action == TvAccountCacheAction.ClearAll ||
            (action == TvAccountCacheAction.Refresh && libraryId == null) || libraryId == other.libraryId)
}

/** Owns one Account operation; neither a callback launch nor unrelated cache state completes it. */
internal class TvAccountCacheFeedbackOwner {
    var status by mutableStateOf<TvAccountCacheStatus?>(null)
        private set
    private var active: Any? = null
    private var job: Job? = null
    private var statusContext: TvAccountCacheContext? = null
    private var attachment: Any? = null
    private var configurationHandoff = false

    fun attach(token: Any, current: TvAccountCacheContext?) {
        if (attachment === token) return
        val previous = status
        val retain = configurationHandoff && previous != null &&
            statusContext?.sameConfigurationTarget(current, previous.action) == true
        retireWork()
        configurationHandoff = false
        attachment = token
        if (retain) {
            statusContext = current
            status = previous!!.copy(retained = true)
        } else clearPresentation()
    }

    fun detach(token: Any, current: TvAccountCacheContext?, changingConfiguration: Boolean) {
        if (attachment !== token) return
        val previous = status
        val retain = changingConfiguration && previous != null && statusContext?.matches(current, previous.action) == true
        retireWork() // Invalidate before cancellation; old continuations cannot update the replacement.
        attachment = null
        configurationHandoff = retain
        if (retain) {
            if (previous!!.pending) status = TvAccountCacheStatus(previous.action,
                TvAccountCacheOutcome(TvAccountCachePhase.Interrupted, "Action interrupted. Check library status before retrying."))
        } else clearPresentation()
    }

    fun visibleStatus(current: TvAccountCacheContext?): TvAccountCacheStatus? = status?.takeIf {
        statusContext?.matches(current, it.action) == true
    }

    fun start(
        token: Any,
        scope: CoroutineScope,
        action: TvAccountCacheAction,
        context: TvAccountCacheContext,
        current: () -> TvAccountCacheContext?,
        operation: suspend () -> TvAccountCacheOutcome,
    ): Job? {
        if (attachment !== token || active != null || !scope.isActive || !context.matches(current(), action)) return null
        val request = Any()
        active = request
        statusContext = context
        val pending = when (action) {
            TvAccountCacheAction.Refresh -> "Refreshing library data…"
            TvAccountCacheAction.ClearSelected -> "Clearing downloaded cache for ${context.libraryName ?: "the selected library"}…"
            TvAccountCacheAction.ClearAll -> "Clearing downloaded caches for this server and account…"
        }
        status = TvAccountCacheStatus(action, TvAccountCacheOutcome(TvAccountCachePhase.Pending, pending))
        fun finish(outcome: TvAccountCacheOutcome) {
            if (active === request) status = if (context.matches(current(), action)) TvAccountCacheStatus(action, outcome) else null
        }
        return scope.launch(start = CoroutineStart.UNDISPATCHED) {
            try {
                finish(operation())
            } catch (cancelled: CancellationException) {
                finish(TvAccountCacheOutcome(TvAccountCachePhase.Interrupted, "Action interrupted. Check library status before retrying."))
                throw cancelled
            } catch (_: Exception) {
                finish(TvAccountCacheOutcome(TvAccountCachePhase.Failed, "Could not finish this action. Check library status and try again."))
            } finally {
                if (active === request) active = null
            }
        }.also { job = it }
    }

    fun observed(token: Any, current: TvAccountCacheContext?) {
        if (attachment !== token) return
        val action = status?.action ?: return
        if (statusContext?.matches(current, action) != true) {
            retireWork()
            clearPresentation()
        }
    }

    private fun retireWork() {
        active = null
        val previous = job
        job = null
        previous?.cancel()
    }

    private fun clearPresentation() {
        status = null
        statusContext = null
    }

    fun close() {
        retireWork()
        clearPresentation()
        attachment = null
        configurationHandoff = false
    }
}

/** Presentation retention only. Jobs stay in the composition scope; nothing is serialized. */
internal class TvAccountCacheFeedbackRetained : ViewModel() {
    val owner = TvAccountCacheFeedbackOwner()
    override fun onCleared() { owner.close() }
}

internal fun TvAccountCacheContext.refreshReadback(state: LibraryRepositoryState): TvAccountCacheOutcome {
    if (state.scope != scope || (libraryId != null && state.selectedLibraryId != libraryId)) return TvAccountCacheOutcome(
        TvAccountCachePhase.Unavailable, "Library access or selection changed. Return to Browse and check the selected library.")
    return when (val freshness = state.freshness) {
        is LibraryFreshness.Fresh -> TvAccountCacheOutcome(TvAccountCachePhase.Completed, "Library data refreshed · ${freshness.itemCount} cached items.")
        LibraryFreshness.Empty -> if (libraryId == null && state.libraries.isNotEmpty())
            TvAccountCacheOutcome(TvAccountCachePhase.Partial, "Library list refreshed. Select a supported library in Browse to load its data.")
        else TvAccountCacheOutcome(TvAccountCachePhase.Completed, "Library refresh completed. No cached items are available.")
        LibraryFreshness.Syncing -> TvAccountCacheOutcome(TvAccountCachePhase.Partial, "Library sync is still in progress. Check library status before retrying.")
        is LibraryFreshness.ErrorRetryable -> TvAccountCacheOutcome(TvAccountCachePhase.Failed, freshness.message)
        is LibraryFreshness.StaleOffline -> TvAccountCacheOutcome(TvAccountCachePhase.Partial, "Offline · ${freshness.message}")
        is LibraryFreshness.SeriesCacheIncomplete -> TvAccountCacheOutcome(TvAccountCachePhase.Partial, freshness.message)
        is LibraryFreshness.CorruptRebuilding -> TvAccountCacheOutcome(TvAccountCachePhase.Partial, freshness.message)
    }
}

internal fun TvAccountCacheContext.clearReadback(action: TvAccountCacheAction, result: CacheClearReadback): TvAccountCacheOutcome {
    val target = if (action == TvAccountCacheAction.ClearAll) null else libraryId
    if (result.rejected || result.scope != scope || result.libraryId != target) return TvAccountCacheOutcome(
        TvAccountCachePhase.Unavailable, "Cache access or selection changed. Return to Browse and check the selected library.")
    if (!result.complete || result.checkedTargets == 0) return TvAccountCacheOutcome(TvAccountCachePhase.Partial,
        "Cache clear incomplete. Some requested data remains. Check library status before retrying.")
    return TvAccountCacheOutcome(TvAccountCachePhase.Completed,
        if (action == TvAccountCacheAction.ClearAll) "Downloaded caches for this server and account are clear. Sync can download them again."
        else "Downloaded cache for ${libraryName ?: "the selected library"} is ${if (result.hadCachedData) "clear" else "already clear"}. Sync can download it again.")
}

/** Persist only this leaf's semantic targets; current actions still decide availability. */
internal val TvAccountFocusSaver = listSaver<TvFocusRestorer, String>(
    save = { focus ->
        val known = listOf(AccountActionsSurface, ConnectionToolsSurface)
            .mapNotNull { focus.state.rememberedTarget(AccountFocusScreen, it) }
        (known + listOfNotNull(focus.state.lastTarget(AccountFocusScreen)))
            .flatMap { listOf(it.surface, it.item) }
    },
    restore = { saved ->
        TvFocusRestorer(AccountFocusScreen).apply {
            saved.chunked(2).filter {
                it.size == 2 && it[0] in listOf(AccountActionsSurface, ConnectionToolsSurface) && it[1].isNotBlank()
            }.forEach { record(it[0], it[1]) }
        }
    },
)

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
    selectedLibraryName: String? = null,
    cacheStatus: TvAccountCacheStatus? = null,
    adminTransport: com.ferrex.android.core.admin.AdminTransport? = null,
    preferenceIdentity: com.ferrex.android.core.admin.AdminIdentity? = null,
    /** This TV's rows on Home, with the action that previews and changes them. */
    homeRows: Int = TvRowDensity.DefaultRows,
    onAdjustHomeRows: (() -> Unit)? = null,
    /** False while the rows preview covers this screen; turning true again restores the focused action. */
    focusActions: Boolean = true,
    storyOnline: Boolean = false,
) {
    var toolsVisible by rememberSaveable { mutableStateOf(false) }
    val focusRestorer = rememberSaveable(saver = TvAccountFocusSaver) { TvFocusRestorer(AccountFocusScreen) }
    val accountScroll = rememberScrollState()
    val toolsScroll = rememberScrollState()
    val scroll = if (toolsVisible) toolsScroll else accountScroll
    fun cacheActionEnabled(action: TvAccountCacheAction): Boolean = cacheStatus?.pending != true || cacheStatus.action == action

    // Connection tools close first (I6); the account root's own Back is TvHomeScreen's (D14).
    BackHandler(enabled = toolsVisible) { toolsVisible = false }
    if (toolsVisible && cacheStatus != null) {
        val kind = when (cacheStatus.outcome.phase) {
            TvAccountCachePhase.Pending -> FeedbackKind.Progress
            TvAccountCachePhase.Completed -> FeedbackKind.Toast
            else -> if (cacheStatus.retained) FeedbackKind.WarningToast else FeedbackKind.Alert
        }
        FerrexFeedback(cacheStatus.message, kind = kind, subject = cacheStatus.action)
    }
    TvFullScreenSurface(contentPadding = contentPadding) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .then(if (focusActions) Modifier.tvPageTop(scroll) else Modifier)
                .verticalScroll(scroll)
                .padding(horizontal = TvCompactGeometry.pageSideInset, vertical = TvCompactGeometry.pageVerticalInset),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            if (toolsVisible) {
                TvActionPanel(
                    title = "Connection tools",
                    supportingText = listOfNotNull(
                        "Selected library: ${selectedLibraryName ?: "None · select a library in Browse"}",
                        "Downloaded caches belong to this server and account.",
                    ).joinToString("\n"),
                    actions = listOf(
                        TvActionPanelAction("retry-connection", "Retry connection", TvActionRole.Retry, enabled = cacheStatus?.pending != true, onSelect = onRetryConnection),
                        TvActionPanelAction("retry-library", "Retry library", TvActionRole.Retry, enabled = cacheActionEnabled(TvAccountCacheAction.Refresh), onSelect = onRetryLibrary),
                        TvActionPanelAction("clear-selected", "Clear selected cache", TvActionRole.Cache, enabled = cacheActionEnabled(TvAccountCacheAction.ClearSelected), onSelect = onClearSelected),
                        TvActionPanelAction("clear-all", "Clear all cache", TvActionRole.Cache, enabled = cacheActionEnabled(TvAccountCacheAction.ClearAll), onSelect = onClearAll),
                        TvActionPanelAction("reset", "Reset connection", TvActionRole.Recovery, enabled = cacheStatus?.pending != true, onSelect = onResetConnection),
                        TvActionPanelAction("back", "Back", TvActionRole.Back, onSelect = { toolsVisible = false }),
                    ),
                    focusRestorer = focusRestorer,
                    surfaceKey = ConnectionToolsSurface,
                    presentation = TvControlPresentation.Compact,
                )
            } else {
                if (adminTransport != null && preferenceIdentity != null) {
                    val story = com.ferrex.android.ui.admin.rememberStoryPreference(
                        adminTransport, preferenceIdentity, storyOnline && focusActions)
                    if (story != null) com.ferrex.android.ui.admin.StoryPreferenceControls(story) { label, first, select ->
                        TvFocusableButton(label = label, onClick = select, focusRequester = first,
                            modifier = Modifier.fillMaxWidth(), presentation = TvControlPresentation.Compact)
                    }
                }
                if (adminTransport != null && preferenceIdentity != null)
                    com.ferrex.android.ui.admin.SubtitlePreferenceControls(adminTransport, preferenceIdentity) { label, enabled, selected, onSelect ->
                        TvFocusableButton(label = if (selected) "$label · Selected" else label, onClick = onSelect,
                            enabled = enabled, selected = selected, modifier = Modifier.fillMaxWidth(), presentation = TvControlPresentation.Compact)
                    }
                com.ferrex.android.ui.components.MetadataCredits()
                TvActionPanel(
                    supportingText = if (requiresPinSetup) "Connection: $connectionLabel · Password sign-in is active. PIN sign-in is not set up for this TV." else "Connection: $connectionLabel",
                    actions = listOfNotNull(
                        onAdjustHomeRows?.let {
                            TvActionPanelAction("home-rows", "Display size · ${tvHomeRowsLabel(homeRows)}", TvActionRole.SettingsExit, onSelect = it)
                        },
                        TvActionPanelAction("diagnostics", "Diagnostics", TvActionRole.SettingsExit, onSelect = onDiagnostics),
                        TvActionPanelAction("server", "Change server", TvActionRole.SettingsExit, onSelect = onChangeServer),
                        TvActionPanelAction("signout", "Sign out", TvActionRole.SettingsExit, onSelect = onSignOut),
                        TvActionPanelAction("tools", "Connection tools", TvActionRole.Recovery, onSelect = { toolsVisible = true }),
                        TvActionPanelAction("back", "Back", TvActionRole.Back, onSelect = onBack),
                    ),
                    focusRestorer = focusRestorer,
                    surfaceKey = AccountActionsSurface,
                    autoFocus = focusActions,
                    presentation = TvControlPresentation.Compact,
                )
            }
        }
    }
}
