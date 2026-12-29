package com.ferrex.android.ui.home

import com.ferrex.android.ui.components.FeedbackKind
import android.os.Bundle
import android.util.Log
import com.ferrex.android.BuildConfig
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.home.*
import kotlinx.coroutines.launch
import java.util.UUID

internal data class PhoneHomeChannelSelectionOwner(val management: PhoneHomeChannelManagementActions?,
    val selection: PhoneHomeChannelSelectionBinding?, val message: String? = null)
private data class HomeChannelSelectionVisit(val id: String, val managementVisitId: String?, val home: HomeResponse, val draft: HomeLayoutDraft,
    val managementCurrent: () -> Boolean, val directory: ChannelFeatureFence, val selected: List<String>,
    val revision: Long = 0, val applying: Boolean = false, val message: String? = null)

/** Admission keys only; never retain credentials, directory labels or an actor-owned Home draft. */
private fun ChannelBinding.homeChooserAuthority() = arrayListOf(route.identity.serverUrl, route.identity.serverId,
    route.identity.accountId, route.identity.loginGeneration, route.sessionKey, route.grantKey, route.epoch.toString(),
    policyRevision.toString(), corpusRevision.toString(), deviceId).apply { addAll(route.permittedLibraries.sorted()) }

private enum class HomeChannelEntryOutcome(val message: String? = null) {
    Eligible, Opened,
    OwnerRetired("Home choices changed. Try opening channels again."),
    HomeUnavailable("Home is unavailable. Go back and reload Home."),
    DraftUnavailable("Home choices are unavailable. Go back and reopen Manage Home."),
    AlreadyOpen("Finish channel choices before opening them again."),
    ServiceUnavailable("Channel choices are unavailable. Go back and reload Home."),
    ManagementUnavailable("Home choices are unavailable. Try opening channels again."),
    AuthorityChanged("Home access changed. Go back and reload Home."),
    LifecycleInactive("Home is not active. Return to Home and try again."),
    DraftChanged("Home choices changed. Try opening channels again."),
    HomeChanged("Home changed. Go back and reload choices."),
    ManagementChanged("Home choices changed. Try opening channels again."),
    ConfigurationUnavailable("Saved channel choices are unavailable. Go back and reload Home."),
    DirectoryUnavailable("Channel choices are unavailable. Go back and reload Home."),
    DirectoryChanged("Channel choices changed. Try opening them again."),
    DirectorySceneChanged("Channel choices could not be opened. Try again."),
}

private sealed interface HomeChannelEntryAdmission {
    val outcome: HomeChannelEntryOutcome
    data class Accepted(val home: HomeResponse, val draft: HomeLayoutDraft, val managementCurrent: () -> Boolean,
        val directory: ChannelFeatureFence, val selected: List<String>) : HomeChannelEntryAdmission {
        override val outcome = HomeChannelEntryOutcome.Eligible
    }
    data class Rejected(override val outcome: HomeChannelEntryOutcome) : HomeChannelEntryAdmission
}

/** Fixed enums/booleans only: no server, account, draft, channel or grant payload enters logcat. */
private fun recordHomeChannelEntry(stage: String, outcome: HomeChannelEntryOutcome, lifecycle: Lifecycle.State, enabled: Boolean) {
    if (BuildConfig.DEBUG) Log.i("FerrexHomeChannelEntry",
        "stage=$stage outcome=${outcome.name} lifecycle=${lifecycle.name} rendered_enabled=$enabled")
}

/** Presentation edits stay local until Use selection reaches the existing Home actor. Save remains separate. */
@Composable
internal fun rememberPhoneHomeChannelSelection(scopeKey: Any, rendered: HomeState, currentHome: () -> HomeState?,
    management: PhoneHomeManagementBinding?, controller: HomeController?, feature: ChannelFeatureAdapter?,
    authorityCurrent: () -> Boolean): PhoneHomeChannelSelectionOwner =
    key("home-channel-selection-owner", scopeKey, management?.visitId) {
        rememberHomeChannelSelectionVisit(scopeKey, rendered, currentHome, management, controller, feature, authorityCurrent)
    }

/** Keep the saved draft, callbacks and retirement effects in one editor-visit lifetime. */
@Composable
private fun rememberHomeChannelSelectionVisit(scopeKey: Any, rendered: HomeState, currentHome: () -> HomeState?,
    management: PhoneHomeManagementBinding?, controller: HomeController?, feature: ChannelFeatureAdapter?,
    authorityCurrent: () -> Boolean): PhoneHomeChannelSelectionOwner {
    val scope = rememberCoroutineScope()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    var lifecycleState by remember(lifecycle) { mutableStateOf(lifecycle.currentState) }
    val managementVisitId = management?.visitId
    val ownerActive = remember(scopeKey, controller, feature, lifecycle, managementVisitId) { booleanArrayOf(true) }
    var message by remember(scopeKey, controller, feature, managementVisitId) { mutableStateOf<String?>(null) }
    val empty = remember { mutableStateOf(ChannelFeatureState()) }
    val channelState by feature?.controller?.state?.collectAsState() ?: empty
    val latestAuthority by rememberUpdatedState(authorityCurrent)
    val latestHome by rememberUpdatedState(currentHome)
    val latestManagement by rememberUpdatedState(management)
    fun baseCurrent(origin: HomeChannelSelectionVisit): Boolean {
        val live = latestHome() ?: return false
        val home = live.home ?: return false
        return ownerActive[0] && latestAuthority() && latestManagement?.visitId == origin.managementVisitId &&
            origin.managementCurrent() && live.status == HomeStatus.Ready &&
            live.recovery == null && !live.storageBlocked && live.draft?.id == origin.draft.id &&
            home.server_id == origin.home.server_id && home.authority == origin.home.authority &&
            home.layout_revision == origin.home.layout_revision && home.catalog_revision == origin.home.catalog_revision &&
            home.channelsManagement != null && home.channelsManagement == origin.draft.savedChannels
    }
    // The outer Home editor and actor already survive configuration changes. Save
    // only this nested destination and its unapplied ordered IDs onto that exact
    // editor/draft. Restore live callbacks and directory fences from current owners.
    val visitSaver = Saver<HomeChannelSelectionVisit?, Bundle>(save = { original ->
        original?.takeIf { !it.applying && !it.managementVisitId.isNullOrBlank() && baseCurrent(it) }?.let {
            Bundle().apply {
                putString("visit", it.id); putString("management", it.managementVisitId); putString("draft", it.draft.id)
                putLong("layout", it.home.layout_revision); putString("catalog", it.home.catalog_revision)
                putStringArrayList("authority", it.directory.binding.homeChooserAuthority())
                putStringArrayList("selected", ArrayList(it.selected)); putLong("revision", it.revision)
            }
        }
    }, restore = { saved -> runCatching {
        val live = latestHome() ?: return@runCatching null
        val home = live.home ?: return@runCatching null
        val draft = live.draft ?: return@runCatching null
        val parent = management?.takeIf { !it.visitId.isNullOrBlank() && it.visitId == saved.getString("management") &&
            it.canEdit && it.isCurrent() } ?: return@runCatching null
        val directory = feature?.currentFence() ?: return@runCatching null
        if (!latestAuthority() || live.status != HomeStatus.Ready || live.recovery != null || live.storageBlocked ||
            draft.id != saved.getString("draft") || home.layout_revision != saved.getLong("layout") ||
            home.catalog_revision != saved.getString("catalog") || !home.channelsSupported ||
            home.channelsManagement == null || home.channelsManagement != draft.savedChannels ||
            directory.binding.homeChooserAuthority() != saved.getStringArrayList("authority") ||
            directory.binding.route.identity.serverId != home.server_id ||
            HomeAuthority(directory.binding.policyRevision, directory.binding.corpusRevision) != home.authority) return@runCatching null
        val id = saved.getString("visit")?.takeIf(String::isNotBlank) ?: return@runCatching null
        val selected = saved.getStringArrayList("selected")?.toList() ?: return@runCatching null
        homeChannelIds(selected)
        HomeChannelSelectionVisit(id, parent.visitId, home, draft, parent.isCurrent, directory, selected,
            saved.getLong("revision").also { require(it >= 0) })
    }.getOrNull() })
    var visit by rememberSaveable(controller, feature, stateSaver = visitSaver) { mutableStateOf<HomeChannelSelectionVisit?>(null) }
    // Render and a held click use the same admission. Reads are live, but the
    // expected Home/draft remain this rendered caller; never adopt a replacement.
    fun entry(): HomeChannelEntryAdmission {
        fun reject(outcome: HomeChannelEntryOutcome) = HomeChannelEntryAdmission.Rejected(outcome)
        if (!ownerActive[0]) return reject(HomeChannelEntryOutcome.OwnerRetired)
        val home = rendered.home ?: return reject(HomeChannelEntryOutcome.HomeUnavailable)
        val draft = rendered.draft ?: return reject(HomeChannelEntryOutcome.DraftUnavailable)
        if (visit != null) return reject(HomeChannelEntryOutcome.AlreadyOpen)
        if (controller == null || feature == null) return reject(HomeChannelEntryOutcome.ServiceUnavailable)
        if (management?.canEdit != true) return reject(HomeChannelEntryOutcome.ManagementUnavailable)
        if (!latestAuthority()) return reject(HomeChannelEntryOutcome.AuthorityChanged)
        if (!lifecycleState.isAtLeast(Lifecycle.State.RESUMED) || !lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED))
            return reject(HomeChannelEntryOutcome.LifecycleInactive)
        val live = latestHome() ?: return reject(HomeChannelEntryOutcome.HomeUnavailable)
        if (live.status != HomeStatus.Ready || live.recovery != null || live.storageBlocked)
            return reject(HomeChannelEntryOutcome.HomeUnavailable)
        if (live.draft?.id != draft.id) return reject(HomeChannelEntryOutcome.DraftChanged)
        if (live.home?.let { it.server_id == home.server_id && it.authority == home.authority &&
                it.layout_revision == home.layout_revision && it.catalog_revision == home.catalog_revision } != true)
            return reject(HomeChannelEntryOutcome.HomeChanged)
        if (!management.isCurrent()) return reject(HomeChannelEntryOutcome.ManagementChanged)
        val saved = draft.savedChannels
        if (saved == null || home.channelsManagement != saved) return reject(HomeChannelEntryOutcome.ConfigurationUnavailable)
        val selected = when (val staged = draft.channels) {
            is HomeChannelsChange.Set -> staged.channel_ids
            is HomeChannelsChange.Remove -> emptyList()
            is HomeChannelsChange.Keep -> when (saved) {
                HomeChannelsConfigState.NotConfigured -> emptyList()
                is HomeChannelsConfigState.Configured -> saved.config.channel_ids
                HomeChannelsConfigState.Unsupported -> return reject(HomeChannelEntryOutcome.ConfigurationUnavailable)
            }
        }.toList()
        val directory = feature.currentFence()?.takeIf { it.binding.route.identity.serverId == home.server_id &&
            HomeAuthority(it.binding.policyRevision, it.binding.corpusRevision) == home.authority }
            ?: return reject(HomeChannelEntryOutcome.DirectoryUnavailable)
        return HomeChannelEntryAdmission.Accepted(home, draft, management.isCurrent, directory, selected)
    }
    val renderedEntry = entry()
    val entryEnabled = renderedEntry is HomeChannelEntryAdmission.Accepted
    val lastEvidence = remember(scopeKey, controller, feature, lifecycle, managementVisitId) { arrayOf<String?>(null) }
    SideEffect {
        val evidence = "${renderedEntry.outcome.name}:${lifecycle.currentState.name}:$entryEnabled"
        if (lastEvidence[0] != evidence) {
            lastEvidence[0] = evidence
            recordHomeChannelEntry("render", renderedEntry.outcome, lifecycle.currentState, entryEnabled)
        }
    }
    fun rejectEntry(outcome: HomeChannelEntryOutcome) {
        if (ownerActive[0]) message = outcome.message
        recordHomeChannelEntry("entry", outcome, lifecycle.currentState, entryEnabled)
    }
    fun open() {
        val admitted = when (val result = entry()) {
            is HomeChannelEntryAdmission.Accepted -> result
            is HomeChannelEntryAdmission.Rejected -> { rejectEntry(result.outcome); return }
        }
        val channels = requireNotNull(feature)
        if (channels.currentFence() != admitted.directory) { rejectEntry(HomeChannelEntryOutcome.DirectoryChanged); return }
        channels.controller.showDirectory()
        val directory = channels.currentFence()?.takeIf {
            it.binding == admitted.directory.binding && it.scene.surface == ChannelSurface.Directory
        } ?: run { rejectEntry(HomeChannelEntryOutcome.DirectorySceneChanged); return }
        // Switching the shared read scene is not permission to outlive this caller.
        when (val after = entry()) {
            is HomeChannelEntryAdmission.Rejected -> { rejectEntry(after.outcome); return }
            is HomeChannelEntryAdmission.Accepted -> if (after.directory != directory) {
                rejectEntry(HomeChannelEntryOutcome.DirectoryChanged); return
            }
        }
        visit = HomeChannelSelectionVisit(UUID.randomUUID().toString(), managementVisitId, admitted.home, admitted.draft,
            admitted.managementCurrent, directory, admitted.selected)
        message = null
        recordHomeChannelEntry("entry", HomeChannelEntryOutcome.Opened, lifecycle.currentState, entryEnabled)
    }
    DisposableEffect(scopeKey, controller, feature, lifecycle, managementVisitId) {
        val observer = LifecycleEventObserver { _, event ->
            lifecycleState = lifecycle.currentState
            val original = visit
            if (event == Lifecycle.Event.ON_RESUME && original != null && !original.applying && baseCurrent(original)) {
                feature?.controller?.showDirectory()
                feature?.currentFence()?.takeIf { it.binding == original.directory.binding }?.let {
                    visit = original.copy(directory = it, revision = original.revision + 1)
                }
            }
        }
        lifecycle.addObserver(observer)
        onDispose { ownerActive[0] = false; lifecycle.removeObserver(observer) }
    }
    LaunchedEffect(management == null) {
        if (management == null && visit?.applying != true) { visit = null; message = null }
    }
    val home = rendered.home
    val draft = rendered.draft
    val supported = management != null && home?.channelsSupported == true
    val complete = home?.channelsManagement != null && draft?.savedChannels == home.channelsManagement
    val canReadDirectory = feature?.currentFence()?.binding?.let { binding -> home != null &&
        binding.route.identity.serverId == home.server_id && HomeAuthority(binding.policyRevision, binding.corpusRevision) == home.authority } == true
    val actions = if (!supported) null else PhoneHomeChannelManagementActions(
        rowKey = "channels".takeIf { draft?.rows?.any { row -> row.row_key == "channels" } == true },
        canEdit = entryEnabled,
        // A capturing local function reference compares equal across callers.
        // Give each rendered caller a lambda identity; old callbacks keep their fence.
        onChoose = remember(ownerActive, rendered, management, entryEnabled) { { open() } },
        onRemove = if (draft?.rows?.any { it.row_key == "channels" } != true) null else ({
            if (management?.canEdit == true && management.isCurrent() && latestAuthority() && complete && canReadDirectory && visit == null && controller != null) {
                val expected = requireNotNull(draft).id
                scope.launch { when (val result = controller.editChannels(HomeChannelsChange.Remove(), expected).await()) {
                    HomeActionResult.Done -> message = null
                    is HomeActionResult.Rejected -> message = result.reason
                    is HomeActionResult.RecoveryRequired -> message = result.reason
                } }
            }
        }))
    val original = visit
    if (original == null) return PhoneHomeChannelSelectionOwner(actions, null,
        message ?: renderedEntry.outcome.message.takeIf { supported })
    val admitted = remember(channelState, original.directory, scopeKey) { feature?.controller?.admittedState() }
    val model = remember(channelState, original.directory, scopeKey) { feature?.snapshot() }
    val directory = model?.directory
    val directoryReady = baseCurrent(original) && model?.fence == original.directory &&
        admitted?.status == ChannelFeatureStatus.Ready && directory != null && directory.failure == null
    val offered = directory?.items.orEmpty().takeIf { directoryReady }.orEmpty()
    val available = offered.map { it.id }.toSet()
    val saved = (original.draft.savedChannels as? HomeChannelsConfigState.Configured)?.config?.channel_ids.orEmpty().toSet()
    fun current(): Boolean = visit?.let { it.id == original.id && it.revision == original.revision && !it.applying } == true &&
        lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED) && baseCurrent(original) &&
        feature?.snapshot()?.let { live -> live.fence == original.directory && live.directory?.let {
            it.items == offered && !it.loading && it.failure == null } == true } == true &&
        feature?.controller?.admittedState()?.status == ChannelFeatureStatus.Ready
    val editable = directoryReady && current()
    val choices = offered.map { PhoneHomeChannelChoice(it.id, it.title,
        if (it.kind == ChannelProgramKind.Personal) "Personal channel" else "Finite channel", true) } +
        original.selected.filterNot(available::contains).map { PhoneHomeChannelChoice(it, null, null, false) }
    val canUse = editable && original.selected.all { it in available || it in saved } &&
        (original.selected.isNotEmpty() || original.home.rows.any { it.row_key == "channels" })
    val feedback = when {
        original.applying -> FeedbackKind.Progress to "Updating choices…"
        original.message != null -> FeedbackKind.Alert to original.message
        !baseCurrent(original) -> FeedbackKind.WarningToast to "Home changed. Go back and reload choices."
        admitted?.status == ChannelFeatureStatus.Loading -> FeedbackKind.Progress to "Loading channels…"
        !directoryReady -> FeedbackKind.WarningToast to "Channel choices could not be loaded. Go back and try again."
        original.selected.any { it !in available && it !in saved } ->
            FeedbackKind.WarningToast to "Some choices are unavailable. Remove them or go back."
        else -> null
    }
    val picker = PhoneHomeChannelSelectionBinding(choices, original.selected, editable, canUse,
        feedback?.second, feedback?.first ?: FeedbackKind.WarningToast, onSelected = { id, selected ->
            if (editable && current() && (id in available || id in original.selected || id in saved) &&
                (!selected || id in available || id in saved)) {
                val next = if (selected) (original.selected + id).distinct() else original.selected - id
                visit = original.copy(selected = next, revision = original.revision + 1, message = null)
            }
        }, onMove = { id, delta ->
            if (editable && current() && id in original.selected && delta in setOf(-1, 1)) {
                val next = original.selected.toMutableList(); val from = next.indexOf(id)
                val to = (from + delta).coerceIn(next.indices); next.add(to, next.removeAt(from))
                visit = original.copy(selected = next, revision = original.revision + 1, message = null)
            }
        }, onUseSelection = {
            if (canUse && current() && controller != null) {
                val pending = original.copy(applying = true, message = null, revision = original.revision + 1)
                visit = pending
                scope.launch {
                    val result = controller.editChannels(HomeChannelsChange.Set(original.selected), original.draft.id).await()
                    if (visit?.id == pending.id && visit?.revision == pending.revision && latestAuthority()) when (result) {
                        HomeActionResult.Done -> { visit = null; message = null }
                        is HomeActionResult.Rejected -> visit = pending.copy(applying = false, message = result.reason)
                        is HomeActionResult.RecoveryRequired -> visit = pending.copy(applying = false, message = result.reason)
                    }
                }
            }
        }, onBack = { if (visit?.id == original.id && visit?.applying != true) { visit = null; message = null } })
    return PhoneHomeChannelSelectionOwner(actions, picker, message)
}
