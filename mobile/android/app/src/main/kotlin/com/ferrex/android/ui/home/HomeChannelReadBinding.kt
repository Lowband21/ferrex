package com.ferrex.android.ui.home

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.*
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.ferrex.android.core.channels.*
import com.ferrex.android.core.home.*
import com.ferrex.android.core.image.BrowseImageCategory
import com.ferrex.android.core.image.ImageRequestKey
import kotlinx.coroutines.flow.collect

/** The same scoped read feeds Phone and TV; it confers no native playback authority. */
internal data class HomeChannelRowReadBinding(val row: HomeRow, val channelIds: List<String>,
    val presentation: ChannelHomePresentation?, val listState: LazyListState, val current: () -> Boolean,
    val cardCurrent: (ChannelHomeCardPresentation) -> Boolean, val identityCurrent: (ChannelHomeCardPresentation) -> Boolean,
    val onVisibleChannels: (List<String>) -> Unit, val onRetry: () -> Unit,
    val configuredRowKey: String?, val configuredIds: List<String>, val continueRowKey: String?, val continueIds: List<String>,
    val viewportReceiver: Any)
internal data class HomeChannelLocalPlayAction(val label: String, val onPlay: () -> Boolean)
internal typealias HomeChannelLocalPlayFactory =
    (ChannelHomeReadKey, ChannelHomeCardPresentation, () -> Boolean, () -> Unit) -> HomeChannelLocalPlayAction?

private data class HomeChannelSourceFrame(val server: String, val authority: HomeAuthority, val layout: Long,
    val catalog: String, val row: HomeRow, val configuredRowKey: String?, val configuredIds: List<String>,
    val continueRowKey: String?, val continueIds: List<String>)
private fun homeChannelSource(state: HomeState, includeContinueChannels: Boolean): HomeChannelSourceFrame? {
    val home = state.home?.takeIf { it.channelsSupported } ?: return null
    val configured = home.rows.singleOrNull { it.kind == HomeRowKind.Channels && it.row_key == "channels" &&
        !it.hidden && it.state != HomeRowState.Hidden && it.source is HomeSource.Channels }
    val continuing = home.rows.singleOrNull { it.kind == HomeRowKind.ContinueWatching && !it.hidden && it.state != HomeRowState.Hidden }
    val resumeIds = if (includeContinueChannels && continuing != null) home.continue_channel_ids.distinct().take(10) else emptyList()
    val row = configured ?: continuing?.takeIf { resumeIds.isNotEmpty() } ?: return null
    val configuredIds = (configured?.source as? HomeSource.Channels)?.channel_ids.orEmpty()
    val allIds = (resumeIds + configuredIds).distinct()
    return HomeChannelSourceFrame(home.server_id, home.authority, home.layout_revision, home.catalog_revision,
        row.copy(source = HomeSource.Channels(1, allIds)), configured?.row_key, configuredIds, continuing?.row_key, resumeIds)
}
private class HomeChannelReadVisit {
    var active = true
    var key: ChannelHomeReadKey? = null
}
private class HomeChannelReadLifetime(var current: HomeChannelReadVisit? = null)
private fun hideHomeChannelRead(feature: ChannelFeatureAdapter?, lifetime: HomeChannelReadLifetime, visit: HomeChannelReadVisit) {
    if (lifetime.current !== visit) return
    val expected = visit.key
    // The existing read owner can advance its generation while repairing a dirty in-flight read.
    val latest = feature?.homeSummarySnapshot()?.key?.takeIf { key -> expected != null &&
        key.binding == expected.binding && key.channelIds == expected.channelIds && key.generation >= expected.generation }
    latest?.let { feature?.hideHomeSummaries(it) }
    lifetime.current = null
}

/** One visible viewport feeds the existing Channel read owner; saved selection is never truncated. */
@Composable
internal fun rememberHomeChannelRowRead(rendered: HomeState, currentHome: () -> HomeState?,
    feature: ChannelFeatureAdapter?, visible: Boolean, refresh: Long, authorityCurrent: () -> Boolean,
    onImageDemand: (Set<ImageRequestKey>) -> Unit, onReloadHome: () -> Unit = {},
    includeContinueChannels: Boolean = false): HomeChannelRowReadBinding? {
    val source = homeChannelSource(rendered, includeContinueChannels)
    val ids = (source?.row?.source as? HomeSource.Channels)?.channel_ids.orEmpty()
    var changes by remember(feature) { mutableLongStateOf(0) }
    LaunchedEffect(feature, visible) { if (visible) feature?.changes?.collect { changes++ } }
    val modelFence = remember(feature, changes) { feature?.currentFence() }
    val binding = modelFence?.binding?.takeIf { binding -> source?.let {
        it.server == binding.route.identity.serverId && it.authority == HomeAuthority(binding.policyRevision, binding.corpusRevision)
    } == true }
    val listState = key(feature, binding?.route?.identity) { rememberLazyListState() }
    // Viewport facts outlive temporary read rejection and source revisions, just
    // as this list state does. Intersect them with the current saved selection;
    // recording a visible ID grants no permission to read or play it.
    var configuredViewport by remember(listState) { mutableStateOf(emptyList<String>()) }
    val configuredDemand = source?.configuredIds.orEmpty().filter(configuredViewport::contains)
    // Resume cards are a bounded read independent of the optional Channels row.
    val demand = (source?.continueIds.orEmpty() + configuredDemand).distinct().take(20)
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    var foreground by remember(lifecycle) { mutableStateOf(lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) }
    var foregroundVisit by remember(lifecycle) { mutableLongStateOf(0) }
    val lifetime = remember(feature) { HomeChannelReadLifetime() }
    DisposableEffect(lifecycle, feature, lifetime) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) { foreground = true; foregroundVisit++ }
            else if (event == Lifecycle.Event.ON_PAUSE) {
                foreground = false
                lifetime.current?.let { visit -> visit.active = false; hideHomeChannelRead(feature, lifetime, visit) }
            }
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    val visit = remember(feature, source, binding, visible, foreground, foregroundVisit) { HomeChannelReadVisit() }
    fun current(): Boolean = visit.active && visible && foreground && authorityCurrent() && source != null &&
        currentHome()?.let { homeChannelSource(it, includeContinueChannels) } == source && feature?.currentFence()?.binding == binding && binding != null
    DisposableEffect(visit) {
        onDispose {
            visit.active = false
            hideHomeChannelRead(feature, lifetime, visit)
            if (lifetime.current == null) onImageDemand(emptySet())
        }
    }
    val admitted = current()
    LaunchedEffect(visit, demand, refresh, rendered.status, admitted) {
        if (current() && rendered.status == HomeStatus.Ready && demand.isNotEmpty() &&
            feature?.loadHomeSummaries(requireNotNull(binding), demand, refresh = true) == true) {
            visit.key = feature.homeSummarySnapshot().key
            lifetime.current = visit
        }
    }
    val presentation = remember(feature, changes, source, binding, demand) {
        feature?.homeSummarySnapshot()?.takeIf { it.key?.binding == binding && it.key?.channelIds == demand &&
            demand.all(ids::contains) }
    }
    // Bounded state transitions expose cold-start admission stalls without logging identities.
    if (com.ferrex.android.BuildConfig.DEBUG) {
        val diagnostic = "visible=$visible foreground=$foreground source=${source != null} " +
            "bound=${modelFence?.binding != null} bindingMatches=${binding != null} " +
            "authority=${authorityCurrent()} current=$admitted home=${rendered.status} " +
            "viewport=${configuredViewport.size} demand=${demand.size} " +
            "summary=${presentation != null} loading=${presentation?.loading} cards=${presentation?.cards?.size ?: 0} " +
            "failure=${presentation?.failure != null}"
        LaunchedEffect(diagnostic) { android.util.Log.d("FerrexHomeChannels", diagnostic) }
    }
    SideEffect {
        presentation?.key?.takeIf { visit.active && lifetime.current === visit }?.let { visit.key = it }
        val keys = if (current()) presentation?.cards.orEmpty().filter { it.channelId in ids }
            .mapNotNull { it.current?.posterId?.let { id -> ImageRequestKey(id, BrowseImageCategory.Poster) } }.toSet() else emptySet()
        onImageDemand(keys)
    }
    if (source == null || !visible) return null
    fun identityCurrent(card: ChannelHomeCardPresentation) = current() && card.channelId in ids &&
        feature?.homeSummarySnapshot()?.let {
            it.key == presentation?.key && it.supported == true &&
                it.cards.singleOrNull { candidate -> candidate.channelId == card.channelId } == card &&
                card.channelId !in it.unavailableChannelIds
        } == true
    fun cardCurrent(card: ChannelHomeCardPresentation) = identityCurrent(card) && currentHome()?.status == HomeStatus.Ready &&
        presentation?.stale == false && presentation.failure == null
    return HomeChannelRowReadBinding(source.row, ids, presentation.takeIf { current() }, listState, ::current, ::cardCurrent, ::identityCurrent,
        onVisibleChannels = { requested ->
            if (visit.active && source != null && requested.size <= 20 && requested.distinct().size == requested.size && requested.all(ids::contains))
                configuredViewport = source.configuredIds.filter(requested::contains)
        }, onRetry = { if (current() && currentHome()?.status == HomeStatus.Ready) {
            if (demand.isEmpty()) onReloadHome()
            else if (feature?.loadHomeSummaries(requireNotNull(binding), demand, refresh = true) == true) {
                visit.key = feature.homeSummarySnapshot().key; lifetime.current = visit
            }
        } }, configuredRowKey = source.configuredRowKey, configuredIds = source.configuredIds,
        continueRowKey = source.continueRowKey, continueIds = source.continueIds, viewportReceiver = visit)
}
