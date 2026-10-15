package com.ferrex.android.ui.home

import androidx.compose.runtime.*
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.home.*
import kotlinx.coroutines.launch
import java.util.UUID

internal data class PhoneHomeChannelSelectionOwner(val management: PhoneHomeChannelManagementActions?,
    val selection: PhoneHomeChannelSelectionBinding?, val message: String? = null)
private data class HomeChannelSelectionVisit(val id: String, val home: HomeResponse, val draft: HomeLayoutDraft,
    val managementCurrent: () -> Boolean, val directory: ChannelFeatureFence, val selected: List<String>,
    val revision: Long = 0, val applying: Boolean = false, val message: String? = null)

/** Presentation edits stay local until Use selection reaches the existing Home actor. Save remains separate. */
@Composable
internal fun rememberPhoneHomeChannelSelection(scopeKey: Any, rendered: HomeState, currentHome: () -> HomeState?,
    management: PhoneHomeManagementBinding?, controller: HomeController?, feature: ChannelFeatureAdapter?,
    authorityCurrent: () -> Boolean): PhoneHomeChannelSelectionOwner {
    val scope = rememberCoroutineScope()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    var visit by remember(scopeKey, controller, feature) { mutableStateOf<HomeChannelSelectionVisit?>(null) }
    var message by remember(scopeKey, controller, feature) { mutableStateOf<String?>(null) }
    val empty = remember { mutableStateOf(ChannelFeatureState()) }
    val channelState by feature?.controller?.state?.collectAsState() ?: empty
    val latestAuthority by rememberUpdatedState(authorityCurrent)
    val latestHome by rememberUpdatedState(currentHome)
    fun baseCurrent(origin: HomeChannelSelectionVisit): Boolean {
        val live = latestHome() ?: return false
        val home = live.home ?: return false
        return latestAuthority() && origin.managementCurrent() && live.status == HomeStatus.Ready &&
            live.recovery == null && !live.storageBlocked && live.draft?.id == origin.draft.id &&
            home.server_id == origin.home.server_id && home.authority == origin.home.authority &&
            home.layout_revision == origin.home.layout_revision && home.catalog_revision == origin.home.catalog_revision &&
            home.channelsManagement != null && home.channelsManagement == origin.draft.savedChannels
    }
    fun open() {
        val home = rendered.home ?: return
        val draft = rendered.draft ?: return
        val saved = draft.savedChannels ?: return
        if (visit != null || controller == null || feature == null || management?.canEdit != true || !management.isCurrent() ||
            !latestAuthority() || home.channelsManagement != saved || !lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) return
        val before = feature.snapshot().fence?.takeIf { it.binding.route.identity.serverId == home.server_id &&
            HomeAuthority(it.binding.policyRevision, it.binding.corpusRevision) == home.authority } ?: return
        val selected = when (val staged = draft.channels) {
            is HomeChannelsChange.Set -> staged.channel_ids
            is HomeChannelsChange.Remove -> emptyList()
            is HomeChannelsChange.Keep -> when (saved) {
                HomeChannelsConfigState.NotConfigured -> emptyList()
                is HomeChannelsConfigState.Configured -> saved.config.channel_ids
                HomeChannelsConfigState.Unsupported -> return
            }
        }.toList()
        if (feature.snapshot().fence != before) return
        feature.controller.showDirectory()
        val directory = feature.snapshot().fence?.takeIf { it.binding == before.binding && it.scene.surface == ChannelSurface.Directory } ?: return
        visit = HomeChannelSelectionVisit(UUID.randomUUID().toString(), home, draft, management.isCurrent, directory, selected)
        message = null
    }
    DisposableEffect(scopeKey, controller, feature, lifecycle) {
        val observer = LifecycleEventObserver { _, event ->
            val original = visit
            if (event == Lifecycle.Event.ON_RESUME && original != null && !original.applying && baseCurrent(original)) {
                feature?.controller?.showDirectory()
                feature?.snapshot()?.fence?.takeIf { it.binding == original.directory.binding }?.let {
                    visit = original.copy(directory = it, revision = original.revision + 1)
                }
            }
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    LaunchedEffect(management == null) { if (management == null && visit?.applying != true) visit = null }
    val home = rendered.home
    val draft = rendered.draft
    val supported = management != null && home?.channelsSupported == true
    val complete = home?.channelsManagement != null && draft?.savedChannels == home.channelsManagement
    val canReadDirectory = feature?.snapshot()?.fence?.binding?.let { binding -> home != null &&
        binding.route.identity.serverId == home.server_id && HomeAuthority(binding.policyRevision, binding.corpusRevision) == home.authority } == true
    val actions = if (!supported) null else PhoneHomeChannelManagementActions(
        rowKey = "channels".takeIf { draft?.rows?.any { row -> row.row_key == "channels" } == true },
        canEdit = management?.canEdit == true && complete && canReadDirectory && visit?.applying != true,
        onChoose = ::open,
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
        message ?: "Channel choices are unavailable.".takeIf { supported && (!complete || !canReadDirectory) })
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
    val picker = PhoneHomeChannelSelectionBinding(choices, original.selected, editable, canUse,
        original.message ?: when {
            original.applying -> "Updating choices…"
            !baseCurrent(original) -> "Home changed. Go back and reload choices."
            admitted?.status == ChannelFeatureStatus.Loading -> "Loading channels…"
            !directoryReady -> "Channel choices could not be loaded. Go back and try again."
            original.selected.any { it !in available && it !in saved } -> "Some choices are unavailable. Remove them or go back."
            else -> null
        }, onSelected = { id, selected ->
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
                val pending = original.copy(applying = true, revision = original.revision + 1)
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
        }, onBack = { if (visit?.id == original.id && visit?.applying != true) visit = null })
    return PhoneHomeChannelSelectionOwner(actions, picker, message)
}
